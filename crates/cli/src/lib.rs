//! Marker's commands.

pub mod batch;
pub mod click;
pub mod config;
mod fields;
pub mod options;
mod pool;
pub mod server;
pub mod single;
mod viewer;
mod worker;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Mutex, PoisonError};

use marker::Result;

use click::{Command, Parsed, UsageError};
use config::{Values, is_set, text};

const SKILL: &str = include_str!("SKILL.md");

/// Extensions of the files that can be converted.
pub const EXTENSIONS: [&str; 15] = [
    ".pdf", ".png", ".jpg", ".jpeg", ".gif", ".webp", ".tiff", ".tif", ".bmp", ".pptx", ".docx", ".xlsx", ".html",
    ".htm", ".epub",
];

/// `os.path.splitext(name)[1].lower()`
pub fn extension(name: &str) -> String {
    let start = name.len() - name.trim_start_matches('.').len();
    name.rfind('.').filter(|i| *i > start).map_or(String::new(), |dot| name[dot..].to_lowercase())
}

/// Folders to delete if a signal ends this process.
static TEMPORARY: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Lets the allocator keep the memory of large tensors, which are made again
/// for every page. Getting it from the system each time takes a tenth of the
/// time.
pub(crate) fn keep_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: sets two numbers of the allocator.
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 1 << 30);
        libc::mallopt(libc::M_TRIM_THRESHOLD, 1 << 29);
    }
}

/// Runs a command to its end and stops what it started, or does the part of a
/// worker if this process is one.
pub fn run(command: fn() -> Command, action: fn(Option<String>, Values) -> Result<()>) -> ExitCode {
    // ONNX Runtime reports the machine to Microsoft as it loads, before its
    // interface can turn that off. No other thread runs yet.
    unsafe { std::env::set_var("ORT_DISABLE_TELEMETRY", "1") };
    // The library for Windows does not know that. It would describe the machine
    // in an event for the system, which can send it on. With this, meant for
    // ONNX Runtime's own tests, it does not even register as a source of events.
    #[cfg(windows)]
    unsafe {
        std::env::set_var("ORT_RUNNING_UNIT_TESTS", "1")
    };
    if let Some(kind) = worker::kind() {
        return match if kind == "batch" { batch::work() } else { server::work() } {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                marker::log::error(&format!("Worker stopped: {e}"));
                ExitCode::FAILURE
            }
        };
    }
    keep_memory();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |word: &str| args.iter().any(|a| a == word);
    if has("config") && has("--help") {
        print(&options::config_help());
        return ExitCode::SUCCESS;
    }
    let command = command();
    let result = match command.parse(&args) {
        Ok(Parsed::Print(text)) => {
            print(&text);
            Ok(())
        }
        Ok(Parsed::Run { argument, mut values }) => {
            if let Err(e) = limit_processor(&mut values) {
                eprintln!("{}", command.error(e));
                return ExitCode::from(2);
            }
            if is_set(&values, "keep_server") {
                // SAFETY: no other thread runs yet.
                unsafe { std::env::set_var("SURYA_INFERENCE_KEEP_ALIVE", "1") };
            }
            stop_on_signal();
            action(argument, values).map_err(|e| match e.downcast::<UsageError>() {
                Ok(e) => command.error(e.message).into(),
                Err(e) => e,
            })
        }
        Err(e) => Err(e.into()),
    };
    surya::shut_down();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.is::<UsageError>() => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
        Err(e) => {
            eprintln!("Error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Applies `--cpu_limit`, before any other thread or program runs, as those that
/// come later are kept to it too.
fn limit_processor(values: &mut Values) -> std::result::Result<(), String> {
    let Some(percent) = values.shift_remove("cpu_limit").filter(|v| !v.is_null()) else { return Ok(()) };
    let wrong = |why: String| format!("Invalid value for '--cpu_limit': {why}");
    let percent = percent.as_u64().filter(|p| (1..=100).contains(p));
    let percent = percent.ok_or_else(|| wrong("it is a percentage from 1 to 100.".into()))?;
    cores::cap(percent as usize).map(drop).map_err(|e| wrong(format!("{e}.")))
}

/// Writes to standard output; a reader that has gone is no error.
pub fn print(text: &str) {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(text.as_bytes()).and_then(|()| out.flush());
}

/// Stops an inference server and the workers of this process if a signal ends
/// it.
fn stop_on_signal() {
    let set = ctrlc::set_handler(|| {
        worker::stop_all();
        surya::shut_down();
        for folder in TEMPORARY.lock().unwrap_or_else(PoisonError::into_inner).iter() {
            let _ = std::fs::remove_dir_all(folder);
        }
        // The other threads may still convert. `exit` would take the libraries
        // apart that they are in, and crash.
        // SAFETY: ends the process at once; what was printed is written.
        #[cfg(not(windows))]
        unsafe {
            libc::_exit(130)
        }
        #[cfg(windows)]
        worker::end(std::process::id(), 130);
    });
    if let Err(e) = set {
        marker::log::warning(&format!("Cannot handle signals: {e}"));
    }
}

/// `--skill` and `--install_skill`; false if neither is given.
fn skill(values: &Values) -> Result<bool> {
    if is_set(values, "skill") {
        print(SKILL);
        return Ok(true);
    }
    let Some(dir) = text(values, "install_skill").filter(|d| !d.is_empty()) else { return Ok(false) };
    let is_separator = |c| std::path::is_separator(c);
    let rest = dir.strip_prefix('~').filter(|rest| rest.is_empty() || rest.starts_with(is_separator));
    let dir = match rest.zip(pyext::env::home()) {
        Some((rest, home)) => home.join(rest.trim_start_matches(is_separator)),
        None => PathBuf::from(dir),
    };
    std::fs::create_dir_all(&dir)?;
    let mut dir = dir.canonicalize()?;
    if dir.file_name() != Some("marker".as_ref()) {
        dir.push("marker");
        std::fs::create_dir_all(&dir)?;
    }
    let file = dir.join("SKILL.md");
    std::fs::write(&file, SKILL)?;
    // Windows marks the paths that `canonicalize` gives.
    print(&format!("Installed Marker skill to {}\n", file.display().to_string().trim_start_matches(r"\\?\")));
    Ok(true)
}

/// Seconds since `start`, at least a little.
fn seconds(start: std::time::Instant) -> f64 {
    start.elapsed().as_secs_f64().max(1e-6)
}

/// `os.path.abspath`
fn absolute(path: &str) -> Result<PathBuf> {
    let mut out = PathBuf::new();
    for part in std::path::absolute(Path::new(path))?.components() {
        if part == std::path::Component::ParentDir {
            out.pop();
        } else {
            out.push(part);
        }
    }
    Ok(out)
}
