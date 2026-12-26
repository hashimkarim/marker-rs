//! `marker_server` and `marker_gui`: the HTTP interface and the web viewer.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError, mpsc};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, FromRequest, Multipart, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use marker::ocr::Models;
use marker::{Result, log};
use serde_json::{Map, Value, json};
use tokio::sync::oneshot;

use crate::config::{Values, converter};
use crate::fields::{Field, Kind, check, error};
use crate::options::FORMATS;
use crate::viewer::{Invalid, Viewer};

/// The names of `ConversionMode`, in the order its messages have.
const MODES: [&str; 8] = ["auto", "balanced", "fast", "indra", "no_ocr", "vllm", "surya", "accurate"];
const BACKENDS: [&str; 3] = ["auto", "surya", "indra"];
const UPLOADS: &str = "./uploads";
/// How many documents are converted at a time.
const WORKERS: usize = 8;

type Job = Box<dyn FnOnce(&Rc<Models>) + Send>;

struct Server {
    viewer: Viewer,
    jobs: mpsc::Sender<Job>,
    max_upload: usize,
}

/// Threads that convert, which share the models.
fn start_workers(models: &Models) -> mpsc::Sender<Job> {
    let (sender, jobs) = mpsc::channel::<Job>();
    let jobs = Arc::new(Mutex::new(jobs));
    for _ in 0..WORKERS {
        let (jobs, models) = (jobs.clone(), models.clone());
        std::thread::spawn(move || {
            let models = Rc::new(models);
            loop {
                let job = jobs.lock().unwrap_or_else(PoisonError::into_inner).recv();
                let Ok(job) = job else { break };
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(&models)));
            }
        });
    }
    sender
}

fn reply(status: StatusCode, value: &Value) -> Response {
    (status, [(header::CONTENT_TYPE, "application/json")], value.to_string()).into_response()
}

fn detail(status: StatusCode, message: &str) -> Response {
    reply(status, &json!({"detail": message}))
}

fn unprocessable(errors: Vec<Value>) -> Response {
    reply(StatusCode::UNPROCESSABLE_ENTITY, &json!({"detail": errors}))
}

impl Server {
    /// Runs `job` on a thread that may convert.
    async fn work<T: Send + 'static>(&self, job: impl FnOnce(&Rc<Models>) -> Result<T> + Send + 'static) -> Result<T> {
        let (sender, answer) = oneshot::channel();
        let job: Job = Box::new(|models| drop(sender.send(job(models))));
        self.jobs.send(job).map_err(|_| "no thread converts")?;
        answer.await.unwrap_or_else(|_| Err("the conversion crashed".into()))
    }

    async fn convert(&self, values: Values) -> Response {
        let path = match allowed_path(values.get("filepath").and_then(Value::as_str)) {
            Ok(path) => path,
            Err((status, message)) => return detail(status, message),
        };
        match self.work(move |models| convert(values, &path, models)).await {
            Ok(value) => reply(StatusCode::OK, &value),
            Err(e) => {
                log::error(&format!("Document conversion failed: {e}"));
                reply(StatusCode::OK, &json!({"success": false, "error": "Document conversion failed."}))
            }
        }
    }
}

/// The options of a conversion.
fn common_fields() -> Vec<Field> {
    let off = |name| Field::new(name, Kind::Bool).default(json!(false));
    vec![
        Field::new("filepath", Kind::Text).nullable(),
        Field::new("page_range", Kind::Text).default(Value::Null).nullable(),
        off("force_ocr"),
        off("disable_ocr"),
        off("use_llm"),
        off("strip_existing_ocr"),
        off("keep_headers_footers"),
        off("paginate_output"),
        Field::new("output_format", Kind::OneOf(&FORMATS)).default(json!("markdown")),
        Field::new("mode", Kind::OneOf(&MODES)).default(Value::Null).nullable(),
        Field::new("ocr_backend", Kind::OneOf(&BACKENDS)).default(Value::Null).nullable(),
    ]
}

/// The absolute path without links, as far as it exists.
fn real_path(path: &Path) -> PathBuf {
    if let Ok(path) = path.canonicalize() {
        return path;
    }
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) if !parent.as_os_str().is_empty() => real_path(parent).join(name),
        _ => std::path::absolute(path).unwrap_or_else(|_| path.to_owned()),
    }
}

/// The file at `path` if the server may read it.
fn allowed_path(path: Option<&str>) -> std::result::Result<PathBuf, (StatusCode, &'static str)> {
    let path = path.filter(|p| !p.is_empty()).ok_or((StatusCode::BAD_REQUEST, "Filepath is required."))?;
    let folder = std::env::var_os("MARKER_ALLOWED_DIR").map_or_else(|| PathBuf::from(UPLOADS), PathBuf::from);
    let path = crate::absolute(path).unwrap_or_else(|_| PathBuf::from(path));
    let path = real_path(&path);
    if !path.starts_with(real_path(&folder)) {
        return Err((StatusCode::FORBIDDEN, "Access to the requested file path is not allowed."));
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    if !crate::EXTENSIONS.contains(&&*crate::extension(&name)) {
        return Err((StatusCode::BAD_REQUEST, "Unsupported file type."));
    }
    if !path.is_file() {
        return Err((StatusCode::NOT_FOUND, "File not found."));
    }
    Ok(path)
}

fn convert(mut values: Values, path: &Path, models: &Rc<Models>) -> Result<Value> {
    values.insert("filepath".into(), json!(path));
    if values.shift_remove("keep_headers_footers").is_some_and(|v| v == true) {
        values.insert("keep_pageheader_in_output".into(), json!(true));
        values.insert("keep_pagefooter_in_output".into(), json!(true));
    }
    let format = values["output_format"].clone();
    let rendered = converter(&values, models.clone(), |config| {
        config.insert("pdftext_workers".into(), json!(1));
    })?
    .convert(path)?;
    let images: Map<String, Value> = rendered
        .images
        .iter()
        .map(|(name, image)| (name.clone(), BASE64_STANDARD.encode(imgops::encode_jpeg(image)).into()))
        .collect();
    Ok(json!({
        "format": format, "output": rendered.text, "images": images, "metadata": rendered.metadata, "success": true,
    }))
}

/// The JSON object of a request with checked fields.
fn read_json(headers: &HeaderMap, body: &[u8], fields: &[Field]) -> std::result::Result<Values, Vec<Value>> {
    let kind = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let kind = kind.split(';').next().unwrap_or_default().trim().to_lowercase();
    let is_json = kind == "application/json" || kind.starts_with("application/") && kind.ends_with("+json");
    if body.is_empty() {
        return Err(vec![error("missing", json!(["body"]), "Field required", Value::Null)]);
    }
    let not_object = |input: Value| {
        let message = "Input should be a valid dictionary or object to extract fields from";
        vec![error("model_attributes_type", json!(["body"]), message, input)]
    };
    if !is_json {
        return Err(not_object(String::from_utf8_lossy(body).into()));
    }
    match serde_json::from_slice(body) {
        Ok(Value::Object(object)) => check(fields, &object),
        Ok(other) => Err(not_object(other)),
        Err(e) => {
            // The position as a count of characters.
            let text = String::from_utf8_lossy(body);
            let before = text.split_inclusive('\n').take(e.line().saturating_sub(1)).map(str::len).sum::<usize>();
            let mut report =
                error("json_invalid", json!(["body", before + e.column()]), "JSON decode error", json!({}));
            report["ctx"] = json!({"error": e.to_string()});
            Err(vec![report])
        }
    }
}

async fn marker(State(server): State<Arc<Server>>, headers: HeaderMap, body: Bytes) -> Response {
    match read_json(&headers, &body, &common_fields()) {
        Ok(values) => server.convert(values).await,
        Err(errors) => unprocessable(errors),
    }
}

/// An uploaded file, which goes when the request is done.
struct Upload(PathBuf);

impl Drop for Upload {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

async fn marker_upload(State(server): State<Arc<Server>>, request: Request) -> Response {
    let missing = |place: Value| error("missing", place, "Field required", Value::Null);
    let mut form = Map::new();
    let mut file: Option<(String, tempfile::NamedTempFile)> = None;
    let mut size = 0;
    if let Ok(mut parts) = Multipart::from_request(request, &()).await {
        loop {
            let mut part = match parts.next_field().await {
                Ok(Some(part)) => part,
                Ok(None) => break,
                Err(_) => return detail(StatusCode::BAD_REQUEST, "There was an error parsing the body"),
            };
            let name = part.name().unwrap_or_default().to_owned();
            let Some(file_name) = part.file_name().map(str::to_owned) else {
                let text = part.text().await.unwrap_or_default();
                // An empty field counts as absent.
                if !text.is_empty() {
                    form.insert(name, text.into());
                }
                continue;
            };
            if name != "file" {
                continue;
            }
            let write = || -> std::io::Result<_> {
                std::fs::create_dir_all(UPLOADS)?;
                tempfile::Builder::new().prefix("tmp").suffix(".part").tempfile_in(UPLOADS)
            };
            let Ok(mut saved) = write() else {
                return detail(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error");
            };
            size = 0;
            while let Ok(Some(chunk)) = part.chunk().await {
                size += chunk.len();
                if size <= server.max_upload && std::io::Write::write_all(&mut saved, &chunk).is_err() {
                    return detail(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error");
                }
            }
            file = Some((file_name, saved));
        }
    }
    // Errors come in the order of the form's fields.
    let mut fields = common_fields();
    fields.remove(0);
    fields.sort_by_key(|f| match f.name {
        "page_range" => 0,
        "mode" => 1,
        "ocr_backend" => 2,
        _ => 3,
    });
    let checked = check(&fields, &form);
    let (mut values, (name, saved)) = match (checked, file) {
        (Ok(values), Some(file)) => (values, file),
        (checked, file) => {
            let mut errors = checked.err().unwrap_or_default();
            errors.extend(file.is_none().then(|| missing(json!(["body", "file"]))));
            return unprocessable(errors);
        }
    };
    let name = name.rsplit('/').next().unwrap_or_default();
    let extension = match crate::extension(name) {
        ext if ext.is_empty() => ".pdf".to_owned(),
        ext => ext,
    };
    if !crate::EXTENSIONS.contains(&&*extension) {
        return detail(StatusCode::BAD_REQUEST, "Unsupported file type.");
    }
    if size > server.max_upload {
        return detail(StatusCode::PAYLOAD_TOO_LARGE, "Uploaded file exceeds maximum allowed size.");
    }
    let path = saved.path().with_extension(&extension[1..]);
    if saved.persist(&path).is_err() {
        return detail(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error");
    }
    let upload = Upload(path);
    values.insert("filepath".into(), json!(upload.0));
    server.convert(values).await
}

/// `urllib.parse.unquote`
fn unquote(text: &str) -> String {
    let bytes = text.as_bytes();
    let hex = |i: usize| bytes.get(i).and_then(|b| (*b as char).to_digit(16));
    let (mut out, mut i) = (Vec::new(), 0);
    while i < bytes.len() {
        match (bytes[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                i += 3;
            }
            (byte, ..) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

async fn upload(State(server): State<Arc<Server>>, headers: HeaderMap, body: Bytes) -> Response {
    if body.len() > server.max_upload {
        let message = "Uploaded file exceeds maximum allowed size.";
        return reply(StatusCode::PAYLOAD_TOO_LARGE, &json!({"error": message}));
    }
    // Header bytes stand for Latin-1 letters.
    let name = headers.get("X-Filename").map(|v| v.as_bytes().iter().map(|b| *b as char).collect::<String>());
    let name = unquote(&name.unwrap_or_else(|| "document.pdf".into()));
    let shared = server.clone();
    match server.work(move |_| shared.viewer.upload(&body, &name)).await {
        Ok(value) => reply(StatusCode::OK, &value),
        Err(e) if e.is::<Invalid>() => reply(StatusCode::BAD_REQUEST, &json!({"error": e.to_string()})),
        Err(e) => {
            log::error(&format!("Viewer upload failed: {e}"));
            reply(StatusCode::BAD_REQUEST, &json!({"error": "File upload failed."}))
        }
    }
}

async fn page(State(server): State<Arc<Server>>, headers: HeaderMap, body: Bytes) -> Response {
    let fields =
        [Field::new("id", Kind::Text), Field::new("n", Kind::Int), Field::new("opts", Kind::Object).default(json!({}))];
    let values = match read_json(&headers, &body, &fields) {
        Ok(values) => values,
        Err(errors) => return unprocessable(errors),
    };
    let shared = server.clone();
    let convert = move |models: &Rc<Models>| {
        let id = values["id"].as_str().unwrap_or_default();
        let options = values["opts"].as_object().cloned().unwrap_or_default();
        shared.viewer.page(id, values["n"].as_i64().unwrap_or(-1), &options, models)
    };
    match server.work(convert).await {
        Ok(value) => reply(StatusCode::OK, &value),
        Err(e) if e.is::<Invalid>() => reply(StatusCode::BAD_REQUEST, &json!({"error": e.to_string()})),
        Err(e) => {
            log::error(&format!("Viewer page conversion failed: {e}"));
            reply(StatusCode::BAD_REQUEST, &json!({"error": format!("Conversion failed: {e}")}))
        }
    }
}

fn router(server: Arc<Server>) -> Router {
    let not_allowed = || async { detail(StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed") };
    let openapi = || async { ([(header::CONTENT_TYPE, "application/json")], include_str!("web/openapi.json")) };
    let info = |State(server): State<Arc<Server>>| async move { reply(StatusCode::OK, &server.viewer.info()) };
    Router::new()
        .route("/", get(|| async { Html(crate::viewer::page()) }).fallback(not_allowed))
        .route("/info", get(info).fallback(not_allowed))
        .route("/openapi.json", get(openapi).fallback(not_allowed))
        .route("/docs", get(|| async { Html(include_str!("web/docs.html")) }).fallback(not_allowed))
        .route("/redoc", get(|| async { Html(include_str!("web/redoc.html")) }).fallback(not_allowed))
        .route("/upload", post(upload).fallback(not_allowed))
        .route("/page", post(page).fallback(not_allowed))
        .route("/marker", post(marker).fallback(not_allowed))
        .route("/marker/upload", post(marker_upload).fallback(not_allowed))
        .fallback(|| async { detail(StatusCode::NOT_FOUND, "Not Found") })
        // The handlers have limits of their own.
        .layer(DefaultBodyLimit::disable())
        .with_state(server)
}

/// Answers requests until a signal ends the process.
fn serve(host: &str, port: i64, defaults: Value, message: &str) -> Result<()> {
    let port = u16::try_from(port).map_err(|_| format!("{port} is not a port"))?;
    let max_upload = match std::env::var("MARKER_MAX_UPLOAD_BYTES") {
        Ok(text) => text.trim().parse().map_err(|_| format!("MARKER_MAX_UPLOAD_BYTES={text:?} is not a number"))?,
        Err(_) => 100 * 1024 * 1024,
    };
    let models = Models::new(None)?;
    let viewer = Viewer::new(defaults, max_upload)?;
    let server = Arc::new(Server { viewer, jobs: start_workers(&models), max_upload });
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
    runtime.block_on(async {
        let listener = tokio::net::TcpListener::bind((host, port)).await?;
        crate::print(message);
        axum::serve(listener, router(server)).await?;
        Ok(())
    })
}

fn defaults(mode: &str, dpi: i64, max_pages: i64) -> Value {
    json!({
        "mode": mode, "force_ocr": false, "use_llm": false, "strip_existing_ocr": false,
        "keep_headers_footers": false, "dpi": dpi, "max_pages": max_pages,
    })
}

fn place(values: &Values) -> (&str, i64) {
    let host = values["host"].as_str().unwrap_or("127.0.0.1");
    (host, values["port"].as_i64().unwrap_or(8000))
}

pub fn run_server(_: Option<String>, values: Values) -> Result<()> {
    let (host, port) = place(&values);
    let url = format!("http://{host}:{port}");
    let message = format!("Marker Server & Viewer running on {url} (API docs at {url}/docs)\n");
    serve(host, port, defaults("auto", 150, 20), &message)
}

pub fn run_viewer(_: Option<String>, values: Values) -> Result<()> {
    let (host, port) = place(&values);
    let number = |name: &str| values[name].as_i64().unwrap_or_default();
    let defaults = defaults(values["mode"].as_str().unwrap_or("auto"), number("dpi"), number("max-pages"));
    serve(host, port, defaults, &format!("Marker Viewer & API Server running on http://{host}:{port}\n"))
}
