//! `marker`: converts a folder of files, several at a time in processes of
//! their own.

use std::io::{BufRead, BufReader, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError, mpsc};
use std::time::Instant;

use marker::ocr::Models;
use marker::{Result, log, output};
use serde_json::{Value, json};

use crate::click::UsageError;
use crate::config::{Values, base_name, converter, is_set, needs, output_folder, text};

/// Marks a process as a worker, which gets its files on standard input.
const WORKER: &str = "MARKER_BATCH_WORKER";

/// The workers that run now.
static WORKERS: Mutex<Vec<u32>> = Mutex::new(Vec::new());

pub fn stop_workers() {
    for &id in WORKERS.lock().unwrap_or_else(PoisonError::into_inner).iter() {
        // SAFETY: the process is a child that nobody has waited for yet.
        unsafe { libc::kill(id as libc::pid_t, libc::SIGTERM) };
    }
}

/// The files to convert, sorted by name in each folder.
fn discover(path: &Path, recursive: bool) -> Result<Vec<PathBuf>> {
    if path.is_file() {
        return Ok(vec![path.to_owned()]);
    }
    if !path.is_dir() {
        return Err(format!("Input path does not exist: {}", path.display()).into());
    }
    let mut entries: Vec<PathBuf> = std::fs::read_dir(path)?.map(|e| Ok(e?.path())).collect::<Result<_>>()?;
    entries.retain(|p| !name(p).starts_with('.'));
    entries.sort();
    let mut files: Vec<PathBuf> = entries
        .iter()
        .filter(|p| crate::EXTENSIONS.contains(&&*crate::extension(&name(p))) && p.is_file())
        .cloned()
        .collect();
    // Like `os.walk`, without following links to folders.
    for folder in entries.iter().filter(|p| recursive && p.is_dir() && !p.is_symlink()) {
        // A folder that cannot be read has no files.
        files.extend(discover(folder, true).unwrap_or_default());
    }
    Ok(files)
}

fn name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// The processor cores, without those that hyper-threading adds.
fn physical_cores() -> Option<usize> {
    #[cfg(target_os = "macos")]
    {
        let output = Command::new("sysctl").args(["-n", "hw.physicalcpu"]).output().ok()?;
        String::from_utf8_lossy(&output.stdout).trim().parse().ok()
    }
    #[cfg(not(target_os = "macos"))]
    {
        let mut cores = std::collections::HashSet::new();
        for entry in std::fs::read_dir("/sys/devices/system/cpu").ok()?.flatten() {
            let topology = entry.path().join("topology");
            let list = std::fs::read(topology.join("core_cpus_list"));
            cores.extend(list.or_else(|_| std::fs::read(topology.join("thread_siblings_list"))));
        }
        Some(cores.len()).filter(|n| *n > 0)
    }
}

/// How many files to convert at a time. More would not help a server that
/// answers `parallel` questions at a time.
fn worker_count(parallel: Option<usize>) -> usize {
    let cores = physical_cores().unwrap_or(4).saturating_sub(2).max(1);
    parallel.map_or(cores, |p| cores.min((p as f64 * 1.5).ceil() as usize))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Status {
    Converted(usize),
    Skipped,
    Failed,
}

/// Converts one file and writes its output.
fn convert(file: &Path, base: Option<&Path>, values: &Values, models: &Rc<Models>) -> Status {
    let run = || -> Result<Status> {
        let (folder, name) = (output_folder(values, file, base)?, base_name(file));
        if is_set(values, "skip_existing") && output::exists(&folder, &name) {
            return Ok(Status::Skipped);
        }
        let says = is_set(values, "debug_print");
        if says {
            log::debug(&format!("Converting {}", file.display()));
        }
        let converter = converter(values, models.clone(), |config| {
            config.insert("pdftext_workers".into(), json!(1));
        })?;
        let mut document = converter.build(file, |_, _| {})?;
        output::save(&converter.render(&mut document)?, &folder, &name)?;
        let pages = document.pages.len();
        if says {
            log::debug(&format!("Converted {} ({pages} pages)", file.display()));
        }
        Ok(Status::Converted(pages))
    };
    run().unwrap_or_else(|e| {
        log::error(&format!("Error converting {}: {e}", file.display()));
        Status::Failed
    })
}

/// The part of a worker: the first line has the settings, each other one a
/// file; each file is answered with a line.
fn work() -> Result<()> {
    let mut lines = std::io::stdin().lock().lines();
    let job: Value = serde_json::from_str(&lines.next().ok_or("no settings")??)?;
    let values = job["values"].as_object().ok_or("no settings")?;
    let base = job["base"].as_str().map(Path::new);
    let models = Rc::new(Models::new(None)?);
    for line in lines {
        let file: String = serde_json::from_str(&line?)?;
        let answer = match convert(Path::new(&file), base, values, &models) {
            Status::Converted(pages) => json!({"pages": pages}),
            Status::Skipped => json!("skipped"),
            Status::Failed => json!("error"),
        };
        println!("{answer}");
    }
    Ok(())
}

/// A process that converts files one after another.
struct Worker {
    process: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    files: usize,
}

impl Worker {
    fn start(job: &str) -> Result<Self> {
        let mut command = Command::new(std::env::current_exe()?);
        let mut process = command.env(WORKER, "1").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        WORKERS.lock().unwrap_or_else(PoisonError::into_inner).push(process.id());
        let mut input = process.stdin.take().ok_or("no input")?;
        let output = BufReader::new(process.stdout.take().ok_or("no output")?);
        writeln!(input, "{job}")?;
        Ok(Worker { process, input: Some(input), output, files: 0 })
    }

    fn convert(&mut self, file: &Path) -> Result<Status> {
        self.files += 1;
        let input = self.input.as_mut().ok_or("no input")?;
        writeln!(input, "{}", json!(file))?;
        let mut line = String::new();
        self.output.read_line(&mut line)?;
        if line.is_empty() {
            let end = self.process.wait()?;
            return Err(format!("the worker process ended ({end})").into());
        }
        let answer: Value = serde_json::from_str(&line)?;
        Ok(match answer["pages"].as_u64() {
            Some(pages) => Status::Converted(pages as usize),
            None if answer == "skipped" => Status::Skipped,
            None => Status::Failed,
        })
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        drop(self.input.take());
        let id = self.process.id();
        WORKERS.lock().unwrap_or_else(PoisonError::into_inner).retain(|w| *w != id);
        let _ = self.process.wait();
    }
}

/// Converts files until none is left. A worker that crashes only fails the
/// file it had.
fn drive(job: &str, files: &[PathBuf], next: &AtomicUsize, most: usize, done: &mpsc::Sender<Status>) {
    let mut worker: Option<Worker> = None;
    while let Some(file) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
        worker.take_if(|w| w.files >= most);
        let mut run = || {
            if worker.is_none() {
                worker = Some(Worker::start(job)?);
            }
            worker.as_mut().ok_or("no worker")?.convert(file)
        };
        let status = run().unwrap_or_else(|e| {
            log::error(&format!("Error converting {}: {e}", file.display()));
            worker = None;
            Status::Failed
        });
        let _ = done.send(status);
    }
}

/// What has been done so far.
#[derive(Default)]
struct Tally {
    all: usize,
    done: usize,
    converted: usize,
    failed: usize,
    pages: usize,
}

impl Tally {
    fn add(&mut self, status: Status) {
        self.done += 1;
        match status {
            Status::Converted(pages) => {
                self.converted += 1;
                self.pages += pages;
            }
            Status::Failed => self.failed += 1,
            Status::Skipped => {}
        }
        self.show();
    }

    fn show(&self) {
        if std::io::stderr().is_terminal() {
            let filled = self.done * 30 / self.all.max(1);
            let bar = "#".repeat(filled) + &" ".repeat(30 - filled);
            let end = if self.done == self.all { "\n" } else { "" };
            eprint!("\rProcessing documents: |{bar}| {}/{}{end}", self.done, self.all);
        }
    }
}

pub fn run(folder: Option<String>, mut values: Values) -> Result<()> {
    if crate::skill(&values)? {
        return Ok(());
    }
    for name in ["skill", "install_skill"] {
        values.shift_remove(name);
    }
    let folder = folder.filter(|f| !f.is_empty()).ok_or_else(|| UsageError::plain("Missing argument 'IN_FOLDER'."))?;
    let folder = crate::absolute(&folder)?;
    let recursive = values.shift_remove("recursive").is_some_and(|v| v == true);
    let is_alone = is_set(&values, "disable_multiprocessing");
    let mut files = discover(&folder, recursive)?;
    if files.is_empty() {
        log::info(&format!("No supported documents found in {}.", folder.display()));
        return Ok(());
    }
    let base = (recursive && folder.is_dir()).then_some(folder.as_path());

    let number = |name: &str| values.get(name).and_then(Value::as_i64);
    let chunks = number("num_chunks").unwrap_or(1).max(1) as usize;
    let chunk = number("chunk_idx").unwrap_or(0);
    let size = files.len().div_ceil(chunks);
    let start = usize::try_from(chunk).unwrap_or(usize::MAX).saturating_mul(size).min(files.len());
    files = files.drain(start..(start + size).min(files.len())).collect();
    if let Some(most) = number("max_files").filter(|m| *m > 0) {
        files.truncate(most as usize);
    }

    let mut skipped = 0;
    if is_set(&values, "skip_existing") {
        let all = files.len();
        let mut left = Vec::new();
        for file in files {
            if !output::exists(&output_folder(&values, &file, base)?, &base_name(&file)) {
                left.push(file);
            }
        }
        files = left;
        skipped = all - files.len();
        if skipped > 0 {
            log::info(&format!("Skipping {skipped} already-converted file(s)."));
        }
    }
    if files.is_empty() {
        log::info("No files left to convert in this chunk.");
        return Ok(());
    }

    let given = number("workers").filter(|w| *w != 0).map(|w| w.max(1) as usize);
    let most = number("max_tasks_per_worker").unwrap_or(200).max(1) as usize;
    values.insert("disable_multiprocessing".into(), json!(true));
    let needs = needs(&values);
    let count = |parallel| if is_alone { 1 } else { given.unwrap_or_else(|| worker_count(parallel)) }.min(files.len());
    let workers = if needs.server {
        // The workers use the server of this process.
        let settings = surya::Settings::from_env()?;
        let parallel = settings.parallel;
        let manager = surya::Manager::new(None, settings)?;
        let url = manager.url()?;
        let workers = count(parallel);
        let mut set = vec![("SURYA_INFERENCE_URL", url)];
        if pyext::env::var("SURYA_INFERENCE_PARALLEL").is_none() {
            let capacity = manager.capacity();
            let each = (capacity as f64 * 1.5 / workers as f64).ceil().max(1.0);
            set.push(("SURYA_INFERENCE_PARALLEL", Some(each.to_string())));
            log::info(&format!(
                "Server capacity {capacity}; using {each} concurrent requests per worker across {workers} workers"
            ));
        }
        for (name, value) in set.into_iter().filter_map(|(n, v)| Some((n, v?))) {
            // SAFETY: only the signal handler's thread runs, which reads no
            // environment variables.
            unsafe { std::env::set_var(name, value) };
        }
        workers
    } else {
        count(None)
    };
    log::info(&format!(
        "Converting {} document(s) in chunk {}/{chunks} (mode={}) with {workers} process(es) -> {}",
        files.len(),
        chunk + 1,
        needs.mode,
        text(&values, "output_dir").unwrap_or_default()
    ));

    let begin = Instant::now();
    let mut tally = Tally { all: files.len(), ..Tally::default() };
    tally.show();
    if workers == 1 {
        let models = Rc::new(Models::new(None)?);
        files.iter().for_each(|file| tally.add(convert(file, base, &values, &models)));
    } else {
        let job = json!({"values": values, "base": base}).to_string();
        let next = AtomicUsize::new(0);
        let (sender, done) = mpsc::channel();
        std::thread::scope(|scope| {
            for sender in std::iter::repeat_n(sender, workers) {
                scope.spawn(|| {
                    let sender = sender;
                    drive(&job, &files, &next, most, &sender);
                });
            }
            done.iter().for_each(|status| tally.add(status));
        });
    }
    let time = crate::seconds(begin);
    let Tally { converted, failed, pages, .. } = tally;
    let mut summary = format!(
        "Converted {converted} file(s) ({pages} pages) in {time:.2}s ({:.2} pages/sec) for chunk {}/{chunks}",
        pages as f64 / time,
        chunk + 1
    );
    for (n, what) in [(skipped, "skipped"), (failed, "failed")] {
        if n > 0 {
            summary += &format!(" [{n} {what}]");
        }
    }
    crate::print(&(summary + "\n"));
    Ok(())
}

/// The command, or the part of a worker if this process is one.
pub fn main() -> std::process::ExitCode {
    if std::env::var_os(WORKER).is_none() {
        return crate::run(crate::options::marker, run);
    }
    match work() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            log::error(&format!("Worker stopped: {e}"));
            std::process::ExitCode::FAILURE
        }
    }
}
