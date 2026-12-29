//! The web viewer: keeps uploaded files and converts one page at a time.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Instant;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use fancy_regex::{Captures, Regex};
use marker::config::Setting;
use marker::ocr::{Models, is_vlm_mode};
use marker::renderers::{Format, Renderer};
use marker::schema::{BlockId, BlockType, Document, Method, Polygon};
use marker::{Result, output, providers};
use pyext::{round_n, strip};
use serde_json::{Map, Value, json};

use crate::config::{Values, converter, is_set};
use crate::options::MODES;
use crate::pool::{Pool, task};

/// The longest side of the page image that the browser gets.
const LARGEST_SIDE: f64 = 1600.0;
const IMAGE_EXTENSIONS: [&str; 8] = [".png", ".jpg", ".jpeg", ".gif", ".webp", ".tiff", ".tif", ".bmp"];
/// Older files are forgotten beyond this many.
const MOST_FILES: usize = 24;

/// A request that asks for something impossible.
#[derive(Debug)]
pub struct Invalid(pub String);

impl std::fmt::Display for Invalid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Invalid {}

fn invalid<T>(message: impl Into<String>) -> Result<T> {
    Err(Invalid(message.into()).into())
}

/// The page that the browser shows.
pub fn html() -> String {
    include_str!("web/viewer.html")
        .replace("__LOGO__", &BASE64_STANDARD.encode(include_bytes!("../../../assets/icon.svg")))
}

struct File {
    id: String,
    path: PathBuf,
    pages: usize,
}

pub struct Viewer {
    pub defaults: Value,
    pub max_upload: usize,
    folder: PathBuf,
    files: Mutex<Vec<File>>,
}

/// `sanitize_html_for_display`: without scripts and the like.
fn sanitize(html: &str) -> String {
    static TAG: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)<\s*/?\s*(?:script|iframe|object|embed|applet|meta|link|base|form)\b[^>]*>").unwrap()
    });
    static EVENT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)\s+on[a-z]+\s*=\s*(?:"[^"]*"|'[^']*'|[^\s>]+)"#).unwrap());
    static URL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)(href|src)\s*=\s*(['"]?)\s*(?:javascript|vbscript)\s*:[^'">\s]*\2"#).unwrap()
    });
    let html = TAG.replace_all(html, "");
    let html = EVENT.replace_all(&html, "");
    URL.replace_all(&html, "$1=\"#\"").into_owned()
}

/// What is between the body tags.
fn body(html: &str) -> &str {
    static BODY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<body[^>]*>(.*)</body>").unwrap());
    let found = BODY.captures(html).ok().flatten().and_then(|c| c.get(1));
    strip(found.map_or(html, |m| m.as_str()))
}

/// Puts pictures into the HTML that names them.
fn inline_images(html: &str, images: &Map<String, Value>) -> String {
    static SRC: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"src=(['"])([^'"]+)\1"#).unwrap());
    let replace = |c: &Captures| match images.get(&c[2]).and_then(Value::as_str) {
        Some(data) => format!("src={0}{data}{0}", &c[1]),
        None => c[0].to_owned(),
    };
    SRC.replace_all(html, replace).into_owned()
}

/// The blocks of the page in reading order, those of groups in their place.
fn visit(document: &Document, id: BlockId, seen: &mut Vec<BlockId>) {
    use BlockType::*;
    let block = document.block(id);
    if block.removed || seen.contains(&id) {
        return;
    }
    if matches!(id.kind, ListGroup | FigureGroup | PictureGroup | TableGroup) && !block.structure().is_empty() {
        block.structure().iter().for_each(|child| visit(document, *child, seen));
    } else if !matches!(id.kind, Line | Span | Char) {
        seen.push(id);
    }
}

fn data_url(format: &str, image: &[u8]) -> String {
    format!("data:image/{format};base64,{}", BASE64_STANDARD.encode(image))
}

/// The resolution a request asks for.
fn dpi(options: &Values) -> Result<f64> {
    let value = options.get("dpi").filter(|v| bool::read(v) == Some(true));
    let dpi = match value {
        None => 150.0,
        Some(Value::Bool(_)) => 1.0,
        Some(Value::Number(n)) => n.as_f64().unwrap_or(150.0),
        Some(Value::String(s)) => match pyext::parse_float(s) {
            Some(dpi) => dpi,
            None => return invalid(format!("could not convert string to float: {}", pyext::str_repr(s))),
        },
        Some(_) => return Err("float() argument must be a string or a real number".into()),
    };
    Ok(dpi.clamp(72.0, 300.0).trunc())
}

impl Viewer {
    pub fn new(defaults: Value, max_upload: usize) -> Result<Self> {
        let folder = std::env::temp_dir().join(format!("marker_viewer_{}", random_id()?));
        #[cfg(not(unix))]
        // The folder for temporary files is the user's own there.
        let private = std::fs::DirBuilder::new();
        #[cfg(unix)]
        let private = {
            let mut private = std::fs::DirBuilder::new();
            std::os::unix::fs::DirBuilderExt::mode(&mut private, 0o700);
            private
        };
        private.create(&folder)?;
        crate::TEMPORARY.lock().unwrap_or_else(PoisonError::into_inner).push(folder.clone());
        Ok(Viewer { defaults, max_upload, folder, files: Mutex::default() })
    }

    pub fn info(&self) -> Value {
        json!({
            "version": env!("CARGO_PKG_VERSION"),
            "device": marker::converter::device(),
            "default_device_mode": marker::converter::default_mode(),
            "modes": &MODES[..5],
            "defaults": self.defaults,
            "api_docs": true,
        })
    }

    pub fn upload(&self, data: &[u8], name: &str, pool: &Pool) -> Result<Value> {
        if data.is_empty() {
            return invalid("Uploaded file is empty.");
        }
        if data.len() > self.max_upload {
            return invalid("Uploaded file exceeds maximum allowed size.");
        }
        let name = name.rsplit('/').next().unwrap_or_default();
        let name = if name.is_empty() { "document.pdf" } else { name };
        let is_pdf = data.starts_with(b"%PDF-");
        let extension = match crate::extension(name) {
            ext if ext.is_empty() => if is_pdf { ".pdf" } else { ".png" }.to_owned(),
            ext => ext,
        };
        if !crate::EXTENSIONS.contains(&&*extension) {
            return invalid(format!("Unsupported file type: {extension}"));
        }
        let id = random_id()?;
        let path = self.folder.join(format!("{id}{extension}"));
        std::fs::write(&path, data)?;
        let is_image = !is_pdf && IMAGE_EXTENSIONS.contains(&&*extension);
        let pages = match pool.run(task("count", json!({"path": path, "is_image": is_image})), None) {
            Ok(pages) => pages.parse::<usize>()?.max(1),
            Err(e) => {
                let _ = std::fs::remove_file(&path);
                return invalid(format!("Could not read document: {e}"));
            }
        };
        let mut files = self.files.lock().unwrap_or_else(PoisonError::into_inner);
        files.push(File { id: id.clone(), path, pages });
        while files.len() > MOST_FILES {
            let _ = std::fs::remove_file(files.remove(0).path);
        }
        Ok(json!({"id": id, "pages": pages, "filename": name}))
    }

    /// Converts page `number` of an uploaded file, to JSON.
    pub fn page(&self, id: &str, number: i64, options: &Values, pool: &Pool) -> Result<String> {
        let found = |f: &&File| f.id == id;
        let file = self.files.lock().unwrap_or_else(PoisonError::into_inner);
        let Some((path, pages)) = file.iter().find(found).map(|f| (f.path.clone(), f.pages)) else {
            return invalid("Document not found — please drop or select the file again.");
        };
        drop(file);
        if number < 0 || number >= pages as i64 {
            return invalid(format!("Page index {number} out of range (0..{}).", pages - 1));
        }
        let is_set = |name: &str| options.get(name).is_some_and(|v| bool::read(v) == Some(true));
        let mode = match options.get("mode").filter(|m| bool::read(m) == Some(true)) {
            None => "auto".to_owned(),
            Some(Value::String(mode)) => mode.to_lowercase(),
            Some(other) => other.to_string(),
        };
        if !MODES.contains(&&*mode) {
            return invalid(
                "mode must be one of ('auto', 'no_ocr', 'fast', 'indra', 'balanced', 'vllm', 'surya', 'accurate')",
            );
        }
        let keeps = if options.contains_key("keep_headers_footers") {
            is_set("keep_headers_footers")
        } else {
            is_set("furniture")
        };
        let dpi = dpi(options)?;
        let mut values = Values::new();
        for (name, value) in [
            ("page_range", json!(number.to_string())),
            ("force_ocr", json!(is_set("force_ocr"))),
            ("disable_ocr", json!(mode == "no_ocr")),
            ("use_llm", json!(is_set("use_llm"))),
            ("strip_existing_ocr", json!(is_set("strip_existing_ocr"))),
            ("keep_pageheader_in_output", json!(keeps)),
            ("keep_pagefooter_in_output", json!(keeps)),
            ("mode", if mode == "auto" { Value::Null } else { json!(mode) }),
            ("pdftext_workers", json!(1)),
        ] {
            values.insert(name.into(), value);
        }
        let parts = json!({"path": path, "number": number, "dpi": dpi, "values": values});
        pool.run(task("page", parts), Some(&values))
    }
}

/// How many pages a file has.
pub fn count(path: &Path, is_image: bool) -> Result<usize> {
    if is_image { providers::frame_count(path) } else { providers::page_count(path) }
}

/// The part of a worker in [`Viewer::page`].
pub fn page(path: &Path, number: usize, dpi: f64, values: &Values, models: &Rc<Models>) -> Result<Value> {
    let keeps = is_set(values, "keep_pageheader_in_output");
    let start = Instant::now();
    let converter = converter(values, models.clone(), |_| {})?;
    // When the layout, the reading and the other steps were done.
    let (begin, mut layout, mut read) = (Instant::now(), None, None);
    let mut document = converter.build(path, |step, _| match step {
        "LayoutBuilder" => layout = Some(begin.elapsed()),
        "DocumentBuilder" => read = Some(begin.elapsed()),
        _ => {}
    })?;
    let built = begin.elapsed();
    let (layout, read) = (layout.unwrap_or(built), read.unwrap_or(built));
    let provider = document.provider.clone().ok_or("the document has no source")?;
    let mut picture = provider.images(&[number], dpi)?.remove(0);

    let render_start = Instant::now();
    let config = crate::config::config(values)?;
    let mut render = |format| Renderer::new(format, &config)?.render(&mut document);
    let (html, markdown) = (render(Format::Html)?, render(Format::Markdown)?);
    let page_json = render(Format::Json)?.value.map_or(Value::Null, |mut v| v["children"][0].take());
    let chunks = render(Format::Chunks)?.value.map_or(Value::Null, |mut v| v["blocks"].take());
    let image_format = output::image_format().to_lowercase();
    let mut images = Map::new();
    for (name, image) in &markdown.images {
        images.insert(name.clone(), data_url(&image_format, &output::encode_image(image)?).into());
    }

    let scale = (LARGEST_SIDE / picture.w.max(picture.h).max(1) as f64).min(1.0);
    if scale < 1.0 {
        let size = |n: usize| (round_n(n as f64 * scale, 0) as usize).max(1);
        picture = Arc::new(imgops::resize_lanczos(&picture, size(picture.w), size(picture.h)));
    }
    let page = &document.pages[0];
    let from = page.block.polygon.size().map(|s| s.max(1.0));
    let to = [picture.w as f64, picture.h as f64];
    let place = |polygon: &Polygon| polygon.rescale(from, to).bbox().map(|v| round_n(v, 1));
    let method = page.block.method.map_or("pdftext", Method::name);

    let mut ids = Vec::new();
    page.structure().iter().for_each(|id| visit(&document, *id, &mut ids));
    let blocks: Vec<Value> = ids
        .iter()
        .map(|id| {
            let block = document.block(*id);
            // In Python, rendering these marks them as shown.
            let is_shown = match block.kind() {
                BlockType::PageHeader | BlockType::PageFooter => keeps,
                BlockType::ComplexRegion => block.html().is_some(),
                _ => false,
            };
            json!({
                "id": block.id.to_string(),
                "label": block.kind().name(),
                "box": place(&block.polygon),
                "text": strip(&document.raw_text(*id)),
                "html": sanitize(block.html.as_deref().unwrap_or_default()),
                "source": block.method.map_or(method, Method::name),
                "ignored": block.ignore_for_output && !is_shown,
            })
        })
        .collect();
    let line = |text: &str, polygon: &Polygon| {
        let text = strip(text);
        (!text.is_empty()).then(|| json!({"box": place(polygon), "text": text}))
    };
    let own = document.page_contained(0, Some(&[BlockType::Line]));
    let lines: Vec<Value> = if own.is_empty() {
        provider.page_lines(number).iter().filter_map(|l| line(&l.raw_text(), &l.line.polygon)).collect()
    } else {
        let own = own.iter().filter(|id| !document.block(**id).removed);
        own.filter_map(|id| line(&document.raw_text(*id), &document.block(*id).polygon)).collect()
    };

    let mode = converter.mode();
    let source = if mode == "no_ocr" {
        "no_ocr"
    } else if is_vlm_mode(mode) {
        "surya"
    } else if method == "surya" {
        if matches!(mode, "fast" | "indra") { "indra" } else { "surya" }
    } else if blocks.iter().any(|b| b["source"] == "surya") {
        "hybrid"
    } else {
        "text"
    };
    let ms = |time: std::time::Duration| round_n(time.as_secs_f64() * 1000.0, 1);
    Ok(json!({
        "page": number + 1,
        "page_index": number,
        "w": picture.w,
        "h": picture.h,
        "img": data_url("jpeg", &imgops::encode_jpeg_quality(&picture, 84)),
        "source": source,
        "mode_used": mode,
        "blocks": blocks,
        "lines": lines,
        "markdown": markdown.text,
        "preview_html": sanitize(&inline_images(body(&html.text), &images)),
        "html": sanitize(&html.text),
        "chunks": chunks,
        "json": page_json,
        "images_count": images.len(),
        "timings": {
            "layout_ms": ms(layout),
            "ocr_ms": ms(read.saturating_sub(layout)),
            "postprocess_ms": ms(built.saturating_sub(read)),
            "render_ms": ms(render_start.elapsed()),
            "total_ms": ms(start.elapsed()),
        },
    }))
}

impl Drop for Viewer {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// Twelve random hexadecimal digits.
fn random_id() -> Result<String> {
    use ring::rand::SecureRandom;
    let mut bytes = [0; 6];
    ring::rand::SystemRandom::new().fill(&mut bytes).map_err(|_| "no random numbers")?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
