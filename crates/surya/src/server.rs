//! Finds a running server or starts one. The notes about it, in Surya's cache
//! folder, are the ones that Python writes, so both can use the same server.

use std::fs::{self, File, TryLockError};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use pyext::str_repr;
use serde_json::{Value, json};

use crate::hub::home;
use crate::settings::Settings;
use crate::{LOGGER, Result};

/// The inference server cannot be started or reached.
#[derive(Debug)]
pub struct SpawnError(pub String);

impl std::fmt::Display for SpawnError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SpawnError {}

fn fail<T>(message: String) -> Result<T> {
    Err(SpawnError(message).into())
}

/// Where the notes about running servers and their output go.
pub fn state_dir() -> PathBuf {
    let is_writable = |dir: &Path| {
        let probe = dir.join(".write_probe");
        fs::create_dir_all(dir).and_then(|()| File::create(&probe)).and_then(|_| fs::remove_file(&probe)).is_ok()
    };
    let usual = home().join(".cache/datalab/surya");
    if is_writable(&usual) {
        return usual;
    }
    let base = std::env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty());
    let dir = base.map_or_else(std::env::temp_dir, PathBuf::from).join("datalab/surya");
    // A folder that cannot be written fails where it is used.
    fs::create_dir_all(&dir).ok();
    dir
}

/// An agent for quick questions.
fn quick(seconds: f64) -> ureq::Agent {
    let timeout = Some(Duration::from_secs_f64(seconds));
    ureq::Agent::config_builder().timeout_global(timeout).http_status_as_error(false).build().into()
}

/// Whether a server says it is ready, or the error that kept it from saying.
fn health(base: &str, timeout: f64) -> std::result::Result<bool, ureq::Error> {
    Ok(quick(timeout).get(format!("{base}/health")).call()?.status() == 200)
}

fn is_healthy(base: &str) -> bool {
    health(base, 1.0).unwrap_or(false)
}

/// The models a server offers; none if it does not say.
fn model_ids(base_url: &str, api_key: &str) -> Vec<String> {
    let ask = || -> Option<Value> {
        let mut request = quick(5.0).get(format!("{base_url}/models"));
        if api_key != "EMPTY" {
            request = request.header("Authorization", format!("Bearer {api_key}"));
        }
        let mut answer = request.call().ok().filter(|a| a.status().is_success())?;
        serde_json::from_str(&answer.body_mut().read_to_string().ok()?).ok()
    };
    let models = ask().and_then(|a| a.get("data")?.as_array().cloned()).unwrap_or_default();
    let id = |m: &Value| m.get("id")?.as_str().filter(|id| !id.is_empty()).map(str::to_owned);
    models.iter().filter_map(id).collect()
}

/// `repr` of a list of strings.
fn list_repr(names: &[String]) -> String {
    format!("[{}]", names.iter().map(|n| str_repr(n)).collect::<Vec<_>>().join(", "))
}

fn last_part(model: &str) -> &str {
    model.trim_end_matches('/').rsplit('/').next().unwrap_or(model)
}

/// The server's name for the expected model, if it offers it.
fn matching(offered: &[String], expected: &str) -> Option<String> {
    if offered.is_empty() || offered.iter().any(|m| m == expected) {
        return Some(expected.to_owned());
    }
    offered.iter().find(|m| last_part(m) == last_part(expected)).cloned()
}

/// A server that answers questions.
#[derive(Clone, Debug, PartialEq)]
pub struct Server {
    /// Up to and including `/v1`.
    pub base_url: String,
    /// The server's name for the model.
    pub model: String,
}

/// A server that this process started.
pub enum Started {
    Process(Child),
    Container { name: String, runtime: String },
}

struct Running {
    started: Started,
    backend: &'static str,
}

/// The server to stop when this process ends.
static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

impl Running {
    fn is_alive(&mut self) -> bool {
        match &mut self.started {
            Started::Process(child) => matches!(child.try_wait(), Ok(None)),
            Started::Container { name, runtime } => {
                let asked = Command::new(runtime).args(["inspect", "-f", "{{.State.Running}}", name]).output();
                asked.map_or(true, |o| {
                    o.status.success() && String::from_utf8_lossy(&o.stdout).trim().eq_ignore_ascii_case("true")
                })
            }
        }
    }

    /// The end of the server's own output.
    fn logs(&self) -> String {
        const LINES: usize = 100;
        let text = match &self.started {
            Started::Process(_) => {
                fs::read(state_dir().join(format!("{}_server.log", self.backend))).unwrap_or_default()
            }
            Started::Container { name, runtime } => {
                let asked = Command::new(runtime).args(["logs", "--tail", "100", name]).output();
                asked.map(|o| [o.stdout, o.stderr].concat()).unwrap_or_default()
            }
        };
        let text = String::from_utf8_lossy(&text);
        let lines: Vec<&str> = text.lines().collect();
        if lines.is_empty() {
            "(no logs available)".into()
        } else {
            lines[lines.len().saturating_sub(LINES)..].join("\n")
        }
    }

    fn stop(mut self) {
        match &mut self.started {
            Started::Process(child) => stop_process(child, self.backend),
            Started::Container { name, runtime } => {
                match Command::new(&*runtime).args(["stop", name]).stdout(Stdio::null()).stderr(Stdio::null()).status()
                {
                    Ok(_) => LOGGER.info(&format!("Stopped {runtime} container {name}")),
                    Err(e) => LOGGER.warning(&format!("Failed to stop {runtime} container {name}: {e}")),
                }
            }
        }
        fs::remove_file(note_path(self.backend)).ok();
    }
}

/// Asks a process to end, and makes it after ten seconds.
fn stop_process(child: &mut Child, name: &str) {
    let pid = child.id();
    if !matches!(child.try_wait(), Ok(None)) {
        return;
    }
    // SAFETY: the process is a child that was not waited for, so its number
    // still belongs to it.
    #[cfg(not(windows))]
    unsafe {
        libc::kill(pid as libc::pid_t, libc::SIGTERM)
    };
    // Windows cannot ask, and neither does Python there.
    #[cfg(windows)]
    child.kill().ok();
    for _ in 0..100 {
        if !matches!(child.try_wait(), Ok(None)) {
            LOGGER.info(&format!("Stopped {name} (pid {pid})"));
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    child.kill().and_then(|()| child.wait()).ok();
    LOGGER.warning(&format!("Force-killed {name} (pid {pid})"));
}

/// Stops the server that this process started. Call it before the process
/// ends, also when a signal ends it.
pub fn shut_down() {
    let running = RUNNING.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(running) = running {
        running.stop();
    }
}

fn note_path(backend: &str) -> PathBuf {
    state_dir().join(format!("{backend}_server.json"))
}

/// Starts a command on its own, with its output in the backend's log file.
pub fn start_process(command: &mut Command, backend: &str) -> Result<Started> {
    let log = File::options().create(true).append(true).open(state_dir().join(format!("{backend}_server.log")))?;
    command.stdin(Stdio::null()).stdout(log.try_clone()?).stderr(log);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: `setsid` may be called between fork and exec.
        unsafe {
            command.pre_exec(|| {
                libc::setsid();
                Ok(())
            })
        };
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        /// Ctrl-C in the console is for this program, which then stops it.
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x200;
        command.creation_flags(CREATE_NEW_PROCESS_GROUP);
    }
    Ok(Started::Process(command.spawn()?))
}

/// The running server that the notes speak of.
fn noted(backend: &str, expected: &str, settings: &Settings) -> Result<Option<(u64, Server)>> {
    let note = fs::read_to_string(note_path(backend)).ok();
    let note: Option<Value> = note.and_then(|n| serde_json::from_str(&n).ok());
    let Some(port) = note.and_then(|n| n.get("port")?.as_u64()).filter(|p| *p != 0) else { return Ok(None) };
    let base = format!("http://{}:{port}", settings.host);
    if !is_healthy(&base) {
        return Ok(None);
    }
    let base_url = format!("{base}/v1");
    let offered = model_ids(&base_url, &settings.api_key);
    match matching(&offered, expected) {
        Some(model) => Ok(Some((port, Server { base_url, model }))),
        None => fail(format!(
            "Existing {backend} server on port {port} serves {}, expected {}. Stop it before continuing.",
            list_repr(&offered),
            str_repr(expected)
        )),
    }
}

/// The server at `SURYA_INFERENCE_URL`.
pub fn attach(url: &str, expected: &str, settings: &Settings) -> Result<Server> {
    let base_url = url.trim_end_matches('/').to_owned();
    if !is_healthy(base_url.strip_suffix("/v1").unwrap_or(&base_url)) {
        return fail(format!(
            "SURYA_INFERENCE_URL={base_url} is not reachable at /health. Start the server or unset the variable."
        ));
    }
    let offered = model_ids(&base_url, &settings.api_key);
    match matching(&offered, expected) {
        Some(model) => Ok(Server { base_url, model }),
        None => fail(format!(
            "Model mismatch at {base_url}: expected {}, got {}. Stop the running server or unset SURYA_INFERENCE_URL.",
            str_repr(expected),
            list_repr(&offered)
        )),
    }
}

/// The first model that the server at a URL offers.
pub fn first_model(url: &str, settings: &Settings) -> Result<(String, Option<String>)> {
    let base_url = url.trim_end_matches('/').to_owned();
    if !is_healthy(base_url.strip_suffix("/v1").unwrap_or(&base_url)) {
        return fail(format!(
            "SURYA_INFERENCE_URL={base_url} is not reachable at /health. Start mlx_vlm.server or unset the variable."
        ));
    }
    let first = model_ids(&base_url, &settings.api_key).into_iter().next();
    Ok((base_url, first))
}

fn free_port() -> Result<u16> {
    Ok(std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?.port())
}

/// Waits until this process alone may start a server.
fn lock(backend: &str) -> Result<File> {
    let path = state_dir().join(format!("{backend}_server.lock"));
    let file = File::options().create(true).read(true).append(true).open(&path)?;
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return Err(format!("The file lock '{}' could not be acquired: {e}", path.display()).into()),
        }
    }
}

/// Whether the system does not allow a connection.
pub fn is_forbidden(error: &std::io::Error) -> bool {
    /// `WSAEACCES`
    const NO_ACCESS: i32 = 10013;
    error.raw_os_error() == Some(if cfg!(windows) { NO_ACCESS } else { libc::EPERM })
}

/// Whether the server got ready in time.
fn wait_for_health(base: &str, seconds: f64, running: &mut Running) -> bool {
    let deadline = Instant::now() + Duration::from_secs_f64(seconds);
    let mut forbidden = 0;
    while Instant::now() < deadline {
        match health(base, 1.0) {
            Ok(true) => return true,
            Err(ureq::Error::Io(e)) if is_forbidden(&e) => {
                forbidden += 1;
                if forbidden >= 2 {
                    let message = "blocked by OS sandbox; aborting health wait.";
                    LOGGER.warning(&format!("Outbound connection to {base} {message}"));
                    return false;
                }
            }
            _ => forbidden = 0,
        }
        if !running.is_alive() {
            return false;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    false
}

/// `attach_or_spawn`: a running server, or a new one from `start`, which gets
/// the port.
pub fn find_or_start(
    backend: &'static str,
    expected: &str,
    settings: &Settings,
    start: impl FnOnce(u16) -> Result<Started>,
) -> Result<Server> {
    if let Some((port, server)) = noted(backend, expected, settings)? {
        LOGGER.info(&format!("Attaching to existing {backend} server on port {port}"));
        return Ok(server);
    }
    if !settings.autostart {
        return fail(format!(
            "No running {backend} server and autostart is disabled. Enable autostart or start the server manually."
        ));
    }
    let _lock = lock(backend)?;
    // Another process may have started one in the meantime.
    if let Some((_, server)) = noted(backend, expected, settings)? {
        return Ok(server);
    }
    let port = settings.port.map_or_else(free_port, Ok)?;
    LOGGER.info(&format!("Spawning {backend} server on port {port}"));
    let started = start(port)?;
    let (pid, id, kind, runtime) = match &started {
        Started::Process(child) => (Some(child.id()), child.id().to_string(), "process", None),
        Started::Container { name, runtime } => (None, name.clone(), "docker", Some(runtime.clone())),
    };
    let note = json!({
        "port": port, "pid": pid, "model": expected, "backend": backend,
        "cleanup_id": id, "cleanup_kind": kind, "runtime": runtime,
    });
    fs::write(note_path(backend), note.to_string())?;
    let mut running = Running { started, backend };
    let base = format!("http://{}:{port}", settings.host);
    if !wait_for_health(&base, settings.startup_timeout, &mut running) {
        // The output is gone once the server is.
        let logs = running.logs();
        running.stop();
        let seconds = settings.startup_timeout;
        return fail(format!(
            "{backend} server failed to become healthy at {base} within {seconds:?}s.\n--- last {backend} server logs ---\n{logs}"
        ));
    }
    if settings.keep_alive {
        LOGGER.info(&format!(
            "keep-alive: {backend} server on port {port} will stay up after exit (cleanup_id={})",
            str_repr(&id)
        ));
    } else {
        *RUNNING.lock().unwrap_or_else(|e| e.into_inner()) = Some(running);
    }
    let base_url = format!("{base}/v1");
    let offered = model_ids(&base_url, &settings.api_key);
    let model = matching(&offered, expected).unwrap_or_else(|| {
        LOGGER.warning(&format!(
            "{backend} server reports models={} but expected {}; using {}.",
            list_repr(&offered),
            str_repr(expected),
            str_repr(&offered[0])
        ));
        offered[0].clone()
    });
    LOGGER.info(&format!("{backend} server ready on port {port} (model={model})"));
    Ok(Server { base_url, model })
}

/// The program of that name in `$PATH`, or at that path.
pub fn which(name: &str) -> Option<PathBuf> {
    if Path::new(name).is_file() {
        return Some(PathBuf::from(name));
    }
    let is_program = |p: &PathBuf| {
        #[cfg(unix)]
        let may_run =
            p.metadata().is_ok_and(|m| std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o111 != 0);
        #[cfg(not(unix))]
        let may_run = true;
        p.is_file() && may_run
    };
    let name = if cfg!(windows) && Path::new(name).extension().is_none() { format!("{name}.exe") } else { name.into() };
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(&name)).find(is_program)
}

/// `shlex.split`
pub fn split_words(text: &str) -> Result<Vec<String>> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (None, '"' | '\'') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (None | Some('"'), '\\') => {
                let next = chars.next().ok_or("No escaped character")?;
                let word = word.get_or_insert_default();
                if quote.is_some() && !matches!(next, '"' | '\\') {
                    word.push('\\');
                }
                word.push(next);
            }
            (None, ' ' | '\t' | '\r' | '\n') => words.extend(word.take()),
            _ => word.get_or_insert_default().push(c),
        }
    }
    if quote.is_some() {
        return Err("No closing quotation".into());
    }
    words.extend(word);
    Ok(words)
}

#[cfg(test)]
mod tests {
    #[test]
    fn words() {
        let split = super::split_words(r#"--a "b c" 'd "e"' f\ g "h\"i\n" ''"#).unwrap();
        assert_eq!(split, ["--a", "b c", "d \"e\"", "f g", "h\"i\\n", ""]);
        assert!(super::split_words("'open").is_err());
    }
}
