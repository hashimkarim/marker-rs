//! Processes that convert for `marker` and for the servers. A file that ends
//! one of them, for lack of memory or by a fault, ends nothing else.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::{Mutex, PoisonError};

use marker::Result;

/// Marks a process as a worker: `batch` or `server`. It gets its work in lines
/// on standard input and answers each with a line.
const WORKER: &str = "MARKER_WORKER";

/// The workers that run now.
static WORKERS: Mutex<Vec<u32>> = Mutex::new(Vec::new());

pub fn stop_all() {
    for &id in WORKERS.lock().unwrap_or_else(PoisonError::into_inner).iter() {
        // SAFETY: the process is a child that nobody has waited for yet.
        #[cfg(not(windows))]
        unsafe {
            libc::kill(id as libc::pid_t, libc::SIGTERM)
        };
        #[cfg(windows)]
        end(id, 1);
    }
}

/// Ends a process at once. Windows has no signal that asks it to end.
#[cfg(windows)]
pub fn end(id: u32, code: u32) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};
    // SAFETY: the handle is checked, used and closed here.
    unsafe {
        let process = OpenProcess(PROCESS_TERMINATE, 0, id);
        if !process.is_null() {
            TerminateProcess(process, code);
            CloseHandle(process);
        }
    }
}

/// What kind of worker this process is, if it is one.
pub fn kind() -> Option<String> {
    let kind = std::env::var(WORKER).ok()?;
    // Where memory ends, the process aborts. That is expected and not worth a
    // copy of all its memory on the disk.
    // SAFETY: this lowers a limit of this process.
    #[cfg(unix)]
    unsafe {
        let mut limit: libc::rlimit = std::mem::zeroed();
        if libc::getrlimit(libc::RLIMIT_CORE, &mut limit) == 0 {
            limit.rlim_cur = 0;
            libc::setrlimit(libc::RLIMIT_CORE, &limit);
        }
    }
    Some(kind)
}

/// A worker ended before it answered.
#[derive(Debug)]
pub struct Ended(ExitStatus);

impl std::fmt::Display for Ended {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the worker process ended ({})", self.0)
    }
}

impl std::error::Error for Ended {}

pub struct Worker {
    process: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    /// How much work it was given.
    pub count: usize,
}

impl Worker {
    pub fn start(kind: &str) -> Result<Self> {
        let mut command = Command::new(std::env::current_exe()?);
        let mut process = command.env(WORKER, kind).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        WORKERS.lock().unwrap_or_else(PoisonError::into_inner).push(process.id());
        let input = process.stdin.take();
        let output = BufReader::new(process.stdout.take().ok_or("no output")?);
        // Where memory ends all the same, Linux is to end this process and not
        // the one that waits for it.
        #[cfg(target_os = "linux")]
        let _ = std::fs::write(format!("/proc/{}/oom_score_adj", process.id()), "800");
        Ok(Worker { process, input, output, count: 0 })
    }

    pub fn id(&self) -> u32 {
        self.process.id()
    }

    pub fn tell(&mut self, line: &str) -> Result<()> {
        let input = self.input.as_mut().ok_or("no input")?;
        // One that has ended says so when it is asked for the answer.
        let _ = writeln!(input, "{line}");
        Ok(())
    }

    /// The answer to a line, or [`Ended`].
    pub fn ask(&mut self, line: &str) -> Result<String> {
        self.count += 1;
        self.tell(line)?;
        let mut answer = String::new();
        self.output.read_line(&mut answer)?;
        if !answer.ends_with('\n') {
            return Err(Ended(self.process.wait()?).into());
        }
        answer.pop();
        Ok(answer)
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
