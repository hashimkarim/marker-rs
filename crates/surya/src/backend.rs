//! The three servers that can run the model.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pyext::{float_repr, rstrip, str_repr, strip};
use serde_json::Value;

use crate::client::{Answer, Client, END_MARKERS, Request, encode_png, scale_to_fit, strip_end_marker};
use crate::hub::{home, hub_file};
use crate::server::{
    Server, SpawnError, Started, attach, find_or_start, first_model, split_words, start_process, state_dir, which,
};
use crate::settings::Settings;
use crate::{LOGGER, Result, http, regex, shut_down};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Vllm,
    LlamaCpp,
    Mlx,
}

/// How questions reach the model.
enum Connection {
    Server(Client),
    /// `llama-cli`, where no connection to a server is allowed.
    Pipe {
        binary: PathBuf,
        files: [PathBuf; 2],
    },
}

/// Surya's model, started when it is first asked.
pub struct Manager {
    kind: Kind,
    settings: Settings,
    connection: Mutex<Option<Arc<Connection>>>,
}

fn fail<T>(message: String) -> Result<T> {
    Err(SpawnError(message).into())
}

fn has_nvidia_gpu() -> bool {
    if Path::new("/dev/nvidia0").exists() || Path::new("/proc/driver/nvidia/version").exists() {
        return true;
    }
    let listed = which("nvidia-smi").and_then(|smi| Command::new(smi).arg("-L").output().ok());
    listed.is_some_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).contains("GPU"))
}

/// Tokens and sequences per batch for a graphics card.
fn gpu_limits(gpu: &str) -> Result<(u64, usize)> {
    const MEMORY: [(&str, f64); 14] = [
        ("b300", 270.0),
        ("b200", 180.0),
        ("h200", 141.0),
        ("h100", 80.0),
        ("a100-80", 80.0),
        ("a100", 40.0),
        ("a100-40", 40.0),
        ("l40s", 48.0),
        ("a10", 24.0),
        ("l4", 24.0),
        ("5090", 32.0),
        ("4090", 24.0),
        ("3090", 24.0),
        ("t4", 16.0),
    ];
    let Some(memory) = MEMORY.iter().find(|m| m.0 == gpu).map(|m| m.1) else {
        let mut known = MEMORY.map(|m| m.0);
        known.sort_unstable();
        return fail(format!("Unknown VLLM_GPU_TYPE {}. Available: {}", str_repr(gpu), known.join(", ")));
    };
    let ratio = memory / 24.0;
    let tokens = 1u64 << (8192.0 * ratio).log2().floor() as u32;
    Ok((tokens.max(1024), ((32.0 * ratio) as usize / 8 * 8).max(8)))
}

/// Whether the checkpoint can guess tokens ahead.
fn has_mtp_head(checkpoint: &str) -> bool {
    let read = |path: PathBuf| serde_json::from_str::<Value>(&std::fs::read_to_string(path).ok()?).ok();
    let downloaded = hub_file(checkpoint, "config.json").ok().and_then(read);
    let Some(config) = downloaded.or_else(|| read(Path::new(checkpoint).join("config.json"))) else {
        LOGGER.warning("Could not read config for MTP auto-detect; MTP off");
        return false;
    };
    let layers = |part: &Value| {
        let count = |key| part.get(key).and_then(Value::as_i64).is_some_and(|n| n > 0);
        count("num_nextn_predict_layers") || count("mtp_num_hidden_layers")
    };
    layers(&config) || config.get("text_config").is_some_and(layers)
}

fn finds_mtp_head(checkpoint: &str) -> bool {
    let has = has_mtp_head(checkpoint);
    LOGGER.info(&format!("VLLM_ENABLE_MTP auto: checkpoint {} MTP head", if has { "has" } else { "has no" }));
    has
}

fn container_runtime(settings: &Settings) -> Result<PathBuf> {
    match &settings.container_runtime {
        Some(name) => which(name)
            .ok_or_else(|| SpawnError(format!("SURYA_CONTAINER_RUNTIME={} not found in PATH.", str_repr(name))).into()),
        None => ["docker", "podman"].iter().find_map(|name| which(name)).ok_or_else(|| {
            let message = "Neither docker nor podman binary found. Install Docker (https://docs.docker.com/get-docker/) or Podman (https://podman.io/) and ensure the runtime is available.";
            SpawnError(message.into()).into()
        }),
    }
}

fn start_vllm(settings: &Settings) -> Result<Server> {
    let binary = container_runtime(settings)?;
    let is_podman = binary.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase().contains("podman"));
    let runtime = if is_podman { "podman" } else { "docker" };
    let (tokens, sequences) = gpu_limits(&settings.vllm_gpu_type)?;
    find_or_start("vllm", &settings.checkpoint, settings, |port| {
        let name = format!("surya-vllm-{port}");
        let mut args: Vec<String> = ["run", "--rm", "-d", "--name", &name].map(str::to_owned).into();
        if is_podman {
            let gpus: Vec<&str> = settings.vllm_gpus.split(',').map(str::trim).filter(|g| !g.is_empty()).collect();
            let all = gpus.is_empty() || gpus == ["all"];
            let label = "--security-opt=label=disable".to_owned();
            if all {
                args.extend(["--device".into(), "nvidia.com/gpu=all".into(), label]);
            } else {
                args.push(label);
                gpus.iter().for_each(|gpu| args.extend(["--device".into(), format!("nvidia.com/gpu={gpu}")]));
            }
        } else {
            let gpus = format!("device={}", settings.vllm_gpus);
            args.extend(["--runtime", "nvidia", "--gpus", &gpus].map(str::to_owned));
        }
        let cache = match settings.docker_hf_cache.strip_prefix("~/") {
            Some(rest) => home().join(rest).display().to_string(),
            None => settings.docker_hf_cache.clone(),
        };
        let host = if settings.host.is_empty() { "127.0.0.1" } else { &settings.host };
        let fixed = [
            "-v",
            &format!("{cache}:/root/.cache/huggingface"),
            "-p",
            &format!("{host}:{port}:8000"),
            "--ipc=host",
            &settings.vllm_image,
            "--model",
            &settings.checkpoint,
            "--no-enforce-eager",
            "--max-num-seqs",
            &sequences.to_string(),
            "--dtype",
            &settings.vllm_dtype,
            "--max-model-len",
            &settings.vllm_max_model_len.to_string(),
            "--max-num-batched-tokens",
            &tokens.to_string(),
            "--gpu-memory-utilization",
            &float_repr(settings.vllm_gpu_memory_utilization),
            "--enable-prefix-caching",
            "--mm-processor-kwargs",
            r#"{"min_pixels": 3136, "max_pixels": 6291456}"#,
            "--served-model-name",
            &settings.checkpoint,
        ];
        args.extend(fixed.map(str::to_owned));
        if settings.vllm_enable_mtp.unwrap_or_else(|| finds_mtp_head(&settings.checkpoint)) {
            let ahead = settings.vllm_mtp_tokens;
            args.push("--speculative-config".into());
            args.push(format!(r#"{{"method": "mtp", "num_speculative_tokens": {ahead}}}"#));
        }
        args.extend(split_words(settings.vllm_extra_args.as_deref().unwrap_or(""))?);
        LOGGER.info(&format!("Spawning: {} {}", binary.display(), args.join(" ")));
        let ran = Command::new(&binary).args(&args).output()?;
        if !ran.status.success() {
            let output = if ran.stderr.is_empty() { ran.stdout } else { ran.stderr };
            return fail(format!("{runtime} run failed: {}", String::from_utf8_lossy(&output)));
        }
        Ok(Started::Container { name, runtime: runtime.into() })
    })
}

/// The model's files and those for its images.
fn llama_files(settings: &Settings) -> Result<[PathBuf; 2]> {
    if let Some(files) = &settings.gguf_local {
        return Ok(files.each_ref().map(PathBuf::from));
    }
    let file = |name: &str| hub_file(&settings.gguf_repo, name);
    Ok([file(&settings.gguf_model_file)?, file(&settings.gguf_mmproj_file)?])
}

/// Whether the system forbids connections to this machine itself.
fn is_loopback_blocked() -> bool {
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], 9));
    let tried = std::net::TcpStream::connect_timeout(&address, Duration::from_millis(200));
    tried.is_err_and(|e| e.raw_os_error() == Some(libc::EPERM))
}

/// The arguments that `llama-server` and `llama-cli` share.
fn llama_args(settings: &Settings, files: &[PathBuf; 2]) -> Vec<String> {
    let [model, mmproj] = files.each_ref().map(|f| f.display().to_string());
    vec!["-m".into(), model, "--mmproj".into(), mmproj, "-ngl".into(), settings.llama_ngl.to_string()]
}

fn llama_parallel(settings: &Settings) -> usize {
    settings.parallel.filter(|p| *p > 0).unwrap_or(8)
}

fn start_llama(settings: &Settings, binary: &Path, files: &[PathBuf; 2]) -> Result<Server> {
    let parallel = llama_parallel(settings);
    let context = settings.ctx_size.unwrap_or_else(|| (parallel * settings.ctx_per_slot).max(16384));
    let share = context / parallel;
    LOGGER.info(&format!("llama-server ctx-size={context} (~{share}/slot × {parallel} parallel slots)"));
    if share < settings.ctx_per_slot {
        LOGGER.warning(&format!(
            "per-slot ctx ({share}) is below recommended {}; outputs may truncate. Raise SURYA_INFERENCE_CTX_SIZE or SURYA_INFERENCE_CTX_PER_SLOT, or lower SURYA_INFERENCE_PARALLEL.",
            settings.ctx_per_slot
        ));
    }
    find_or_start("llamacpp", &settings.checkpoint, settings, |port| {
        let mut args = llama_args(settings, files);
        let (port, parallel, context) = (port.to_string(), parallel.to_string(), context.to_string());
        let fixed = ["--host", &settings.host, "--port", &port, "--parallel", &parallel, "--ctx-size", &context];
        args.extend(fixed.map(str::to_owned));
        args.extend(settings.llama_no_mmproj_offload.then(|| "--no-mmproj-offload".to_owned()));
        args.extend(["--alias", &settings.checkpoint, "--jinja"].map(str::to_owned));
        args.extend(settings.llama_special.then(|| "--special".to_owned()));
        args.extend(split_words(settings.llama_extra_args.as_deref().unwrap_or(""))?);
        LOGGER.info(&format!("Spawning: {} {}", binary.display(), args.join(" ")));
        start_process(Command::new(binary).args(&args), "llamacpp")
    })
}

fn attach_mlx(url: &str, settings: &Settings) -> Result<Server> {
    let (base_url, model) = first_model(url, settings)?;
    let Some(model) = model else {
        return fail(format!("{base_url} did not report a model id at /v1/models; is it an mlx_vlm.server?"));
    };
    let tail = |name: &str| Path::new(name).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match &settings.mlx_model {
        // Python compares the wanted name with its own last part as well.
        Some(wanted) if *wanted != model && *wanted != tail(&model) && *wanted != tail(wanted) => fail(format!(
            "{base_url} serves {} but SURYA_MLX_MODEL={}. Unset one or restart the server.",
            str_repr(&model),
            str_repr(wanted)
        )),
        _ => Ok(Server { base_url, model }),
    }
}

/// `mlx_vlm.server` runs in the Python that `python3` names.
fn start_mlx(settings: &Settings) -> Result<Server> {
    let Some(model) = &settings.mlx_model else {
        return fail(
            "SURYA_MLX_MODEL is not set. Point it at an MLX checkpoint (a local dir or an HF repo). Build one with `python surya/scripts/build_mlx.py --checkpoint <repo-or-dir> --q-bits 8`.".into(),
        );
    };
    let python = |code: &str| Command::new("python3").args(["-c", code]).stderr(Stdio::null()).output();
    if !python("import importlib.util, sys; sys.exit(importlib.util.find_spec('mlx_vlm') is None)")
        .is_ok_and(|o| o.status.success())
    {
        return fail(
            "mlx-vlm is not installed. Install it (Apple Silicon only) with:\n  pip install mlx-vlm==0.7.10 \"transformers<5.18\"\nor point SURYA_INFERENCE_URL at a running mlx_vlm.server.".into(),
        );
    }
    if settings.stop_strings.is_some() {
        LOGGER.warning("mlx_vlm.server ignores `stop`; SURYA_STOP_STRINGS has no effect on the MLX backend. The model must end its own output (real <|im_end|>).");
    }
    find_or_start("mlx", model, settings, |port| {
        let version = python("from importlib.metadata import version; print(version('transformers'))");
        let version = version.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned()).unwrap_or_default();
        let mut parts = version.split('.').map(|p| p.parse::<u32>().ok());
        if parts.next().flatten().zip(parts.next().flatten()).is_some_and(|v| v >= (5, 18)) {
            LOGGER.warning(&format!("transformers {version} breaks Surya's tokenizer on the MLX backend (accented characters decode as U+FFFD). Install transformers 5.17 or earlier: pip install \"transformers<5.18\", then stop any mlx_vlm.server still running from before the downgrade."));
        }
        let port = port.to_string();
        let fixed = ["-m", "mlx_vlm.server", "--model", model, "--host", &settings.host, "--port", &port];
        let mut args = fixed.map(str::to_owned).to_vec();
        args.extend(split_words(settings.mlx_extra_args.as_deref().unwrap_or(""))?);
        LOGGER.info(&format!("Spawning: python3 {}", args.join(" ")));
        start_process(Command::new("python3").args(&args), "mlx")
    })
}

/// Text as a terminal shows it, where a backspace removes a character.
fn apply_backspaces(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c == '\u{8}' {
            out.pop();
        } else {
            out.push(c);
        }
    }
    out
}

/// The answers in what `llama-cli` wrote, one after each image it loaded.
pub(crate) fn read_transcript(output: &str, count: usize) -> Vec<Answer> {
    let text = apply_backspaces(output);
    let mut turns = text.split("Loaded media from ").skip(1);
    let mut next = || {
        let Some(turn) = turns.next() else { return Answer { error: true, ..Answer::default() } };
        let body = regex!(r"(?s)\n+>[\s\x1c-\x1f]+[^\n]+\n+(.*)").captures(turn);
        let body = body.map_or(turn, |c| c.get(1).expect("a group").as_str());
        let body = rstrip(body.split("\n\n[ Prompt:").next().unwrap_or(body));
        let is_done = END_MARKERS.iter().any(|m| body.ends_with(m));
        Answer {
            text: strip(strip_end_marker(body)).to_owned(),
            finish: Some(if is_done { "stop" } else { "length" }.into()),
            ..Answer::default()
        }
    };
    (0..count).map(|_| next()).collect()
}

/// Runs a command with an input, and ends it when it takes too long.
fn run(command: &mut Command, input: &str, seconds: f64) -> Result<String> {
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let (mut stdin, mut stdout) = (child.stdin.take().expect("piped"), child.stdout.take().expect("piped"));
    let input = input.to_owned();
    // The program may end without reading all of it.
    let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()).ok());
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        std::io::Read::read_to_end(&mut stdout, &mut out).map(|_| out)
    });
    let deadline = Instant::now() + Duration::from_secs_f64(seconds);
    while child.try_wait()?.is_none() {
        if Instant::now() > deadline {
            child.kill()?;
            child.wait()?;
            return Err(format!("timed out after {seconds} seconds").into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    writer.join().ok();
    Ok(String::from_utf8(reader.join().map_err(|_| "the reader failed")??)?)
}

/// `llama-cli` with one conversation turn per image.
fn ask_cli(settings: &Settings, binary: &Path, files: &[PathBuf; 2], requests: &[Request]) -> Result<Vec<Answer>> {
    let dir = state_dir().join(format!("cli_batch_{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let mut lines = Vec::new();
    for (i, request) in requests.iter().enumerate() {
        let path = dir.join(format!("img_{i}.png"));
        std::fs::write(&path, encode_png(&scale_to_fit(&request.image)))?;
        lines.extend((i > 0).then(|| "/clear".to_owned()));
        lines.push(format!("/image {}", path.display()));
        lines.push(strip(&request.prompt.text().replace('\n', " ")).to_owned());
    }
    lines.push("/exit\n".into());
    let max_tokens = requests.iter().map(|r| r.max_tokens).max().unwrap_or(2048);
    let temperature = requests.iter().find_map(|r| r.temperature).unwrap_or(0.0);
    let mut args = llama_args(settings, files);
    args.extend(["--ctx-size".into(), (max_tokens + 4096).max(16384).to_string()]);
    args.extend(settings.llama_no_mmproj_offload.then(|| "--no-mmproj-offload".to_owned()));
    args.push("--jinja".into());
    args.extend(settings.llama_special.then(|| "--special".to_owned()));
    let rest = ["--temp", &float_repr(temperature), "-n", &max_tokens.to_string(), "--no-warmup"];
    args.extend(rest.map(str::to_owned));
    let output = run(Command::new(binary).args(&args), &lines.join("\n"), settings.timeout);
    std::fs::remove_dir_all(&dir).ok();
    Ok(match output {
        Ok(output) => read_transcript(&output, requests.len()),
        Err(e) => {
            LOGGER.warning(&format!("llama-cli inference error: {e}"));
            vec![Answer { error: true, ..Answer::default() }; requests.len()]
        }
    })
}

impl Manager {
    /// `method` names the backend; without it the settings or the machine
    /// decide. Nothing is started yet.
    pub fn new(method: Option<&str>, settings: Settings) -> Result<Self> {
        let method = method.or(settings.backend.as_deref()).map(str::to_lowercase);
        let kind = match method.as_deref() {
            Some("vllm") => Kind::Vllm,
            Some("llamacpp") => Kind::LlamaCpp,
            Some("mlx") => Kind::Mlx,
            None if has_nvidia_gpu() => Kind::Vllm,
            None => Kind::LlamaCpp,
            Some(other) => {
                return Err(format!(
                    "Unknown inference backend {}. Supported: 'vllm', 'llamacpp', 'mlx'.",
                    str_repr(other)
                )
                .into());
            }
        };
        Ok(Manager { kind, settings, connection: Mutex::new(None) })
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// How many requests the server works on at a time.
    pub fn capacity(&self) -> usize {
        match self.kind {
            Kind::Vllm => gpu_limits(&self.settings.vllm_gpu_type).map_or(8, |l| l.1),
            Kind::LlamaCpp => llama_parallel(&self.settings),
            Kind::Mlx => self.settings.parallel.filter(|p| *p > 0).unwrap_or(4),
        }
    }

    fn connect(&self) -> Result<Connection> {
        let settings = &self.settings;
        let server = match (self.kind, &settings.url) {
            (Kind::Mlx, Some(url)) => attach_mlx(url, settings)?,
            (_, Some(url)) => attach(url, &settings.checkpoint, settings)?,
            (Kind::Vllm, None) => start_vllm(settings)?,
            (Kind::Mlx, None) => start_mlx(settings)?,
            (Kind::LlamaCpp, None) => {
                let Some(binary) = which(&settings.llama_binary) else {
                    return fail("llama-server binary not found. Install with:\n  macOS:  brew install llama.cpp\n  Linux:  brew install llama.cpp  OR download from\n          https://github.com/ggml-org/llama.cpp/releases\nOr set LLAMA_CPP_BINARY in your env to the binary path.".into());
                };
                let files = llama_files(settings)?;
                if let Some(binary) = which("llama-cli").filter(|_| is_loopback_blocked()) {
                    LOGGER.info("Loopback TCP sockets are blocked by OS sandbox; using llama-cli stdio backend.");
                    return Ok(Connection::Pipe { binary, files });
                }
                start_llama(settings, &binary, &files)?
            }
        };
        let is_vllm = self.kind == Kind::Vllm;
        let parallel = match settings.parallel {
            Some(parallel) if is_vllm => parallel,
            // Beyond this a server's card is busy anyway.
            None if is_vllm => self.capacity().min(96),
            _ => self.capacity(),
        };
        let list = |text: &Option<String>| -> Vec<String> {
            text.iter().flat_map(|t| t.split(',')).filter(|t| !t.is_empty()).map(str::to_owned).collect()
        };
        let ids: Option<Vec<i64>> = list(&settings.stop_token_ids)
            .iter()
            .map(|id| strip(id))
            .filter(|id| !id.is_empty())
            .map(|id| id.parse().ok())
            .collect();
        if ids.is_none() && is_vllm {
            LOGGER.warning(&format!(
                "Ignoring invalid SURYA_STOP_TOKEN_IDS={}",
                str_repr(settings.stop_token_ids.as_deref().unwrap_or(""))
            ));
        }
        Ok(Connection::Server(Client {
            agent: http::agent(Duration::from_secs_f64(settings.timeout)),
            base_url: server.base_url,
            model: server.model,
            api_key: settings.api_key.clone(),
            parallel: parallel.max(1),
            logprobs: settings.logprobs,
            stop: list(&settings.stop_strings),
            // Only vLLM knows this setting.
            stop_token_ids: ids.filter(|_| is_vllm).unwrap_or_default(),
            // The end token in `--special` answers breaks llama-server's
            // schema parser.
            allows_schema: self.kind != Kind::LlamaCpp || !settings.llama_special,
        }))
    }

    /// Finds or starts the server.
    pub fn start(&self) -> Result<()> {
        self.connection().map(drop)
    }

    fn connection(&self) -> Result<Arc<Connection>> {
        let mut connection = self.connection.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(connection) = &*connection {
            return Ok(Arc::clone(connection));
        }
        Ok(Arc::clone(connection.insert(Arc::new(self.connect()?))))
    }

    /// The address of the server, for other processes.
    pub fn url(&self) -> Result<Option<String>> {
        Ok(match &*self.connection()? {
            Connection::Server(client) => Some(client.base_url.clone()),
            Connection::Pipe { .. } => None,
        })
    }

    /// Stops the server if this process started it.
    pub fn stop(&self) {
        *self.connection.lock().unwrap_or_else(|e| e.into_inner()) = None;
        shut_down();
    }

    /// The answers in the order of the questions; an error means that there is
    /// no server.
    pub fn generate(&self, requests: &[Request]) -> Result<Vec<Answer>> {
        if requests.is_empty() {
            return Ok(Vec::new());
        }
        match &*self.connection()? {
            Connection::Server(client) => Ok(client.ask_all(requests)),
            Connection::Pipe { binary, files } => ask_cli(&self.settings, binary, files, requests),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_of_cards() {
        assert_eq!(gpu_limits("4090").unwrap(), (8192, 32));
        assert_eq!(gpu_limits("t4").unwrap(), (4096, 16));
        assert_eq!(gpu_limits("b200").unwrap(), (32768, 240));
        assert!(gpu_limits("abacus").is_err());
    }
}
