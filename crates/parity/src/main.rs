//! `parity <stage> <input-dir> <output-dir>`: writes one JSON file per
//! document, in the layout `parity/reference.py` uses for Python.

mod calls;
mod ops;
mod weasy;

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};

type Error = Box<dyn std::error::Error + Send + Sync>;

fn files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_owned()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

fn pdftext(path: &Path) -> Result<Value, Error> {
    let options = pdftext::Options { keep_chars: true, flatten_pdf: true, quote_loosebox: false, ..Default::default() };
    let pages = pdftext::dictionary_output(path, &options)?;
    let tables: Vec<Value> = pages
        .iter()
        .map(|page| {
            let (w, h) = (page.width as f64, page.height as f64);
            let areas = [[0.0, 0.0, w * 2.0, h * 2.0], [0.0, h * 0.5, w, h * 1.5]];
            let cells = pdftext::table_cell_text(&areas, page, [w * 2.0, h * 2.0]);
            cells
                .iter()
                .map(|t| t.iter().map(|c| json!({"text": c.text, "bbox": c.bbox})).collect::<Vec<_>>())
                .collect::<Vec<_>>()
                .into()
        })
        .collect();
    let plain = pdftext::plain_text_output(path, false, &pdftext::Options { sort: true, ..Default::default() })?;
    Ok(json!({
        "pages": pages.iter().map(|p| p.to_json(true)).collect::<Vec<_>>(),
        "tables": tables,
        "plain": plain,
    }))
}

const OCR_PAGES: usize = 12;

/// The folder of the released models.
fn models() -> PathBuf {
    std::env::var_os("INDRA_OCR_MODEL_DIR").expect("INDRA_OCR_MODEL_DIR (see parity/stage.sh)").into()
}

fn indra(path: &Path) -> Result<Value, Error> {
    static OCR: OnceLock<indra::Ocr> = OnceLock::new();
    let ocr = OCR.get_or_init(|| indra::Ocr::load(&models(), 4, true, true).unwrap());
    let lib = &pdfium::Lib::shared()?;
    let doc = lib.open(path, None)?;
    let file = indra::PdfFile { lib, path, doc: &doc };
    let mut state = indra::State::default();
    let mut page_of = |force_ocr: bool, i: usize| {
        let p = indra::Converter { ocr, dpi: 192.0, force_ocr, table_heads: false, formulas: None }
            .page(&mut state, &file, i);
        json!({
            "source": p.source, "note": p.note, "rotation": p.rotation, "skew": p.skew, "vertical": p.vertical,
            "lines": p.lines.iter().map(|l| json!({"box": l.bbox, "text": l.text, "conf": l.conf})).collect::<Vec<_>>(),
            "blocks": p.blocks.iter()
                .map(|b| json!({"label": b.label, "bbox": b.bbox, "text": b.text})).collect::<Vec<_>>(),
            "markdown": p.markdown,
        })
    };
    let mut pages = Vec::new();
    for i in 0..doc.page_count() {
        let mut out = json!({"auto": page_of(false, i)});
        if i < OCR_PAGES {
            let page = doc.page(i)?;
            let conv = indra::Converter { ocr, dpi: 192.0, force_ocr: true, table_heads: false, formulas: None };
            let (w, h, pixels) = page.render_gray(conv.page_scale(&page))?;
            let gray = imgops::Gray::from_vec(w, h, pixels);
            let boxes = ocr.detect(&gray)?.boxes;
            let read = ocr.recognize(&mut indra::State::default(), &gray, &boxes, false)?;
            out["detect"] = json!(boxes.iter().map(|b| b.map(f64::from)).collect::<Vec<_>>());
            out["recognize"] = read.iter().map(|r| json!([r.text, r.conf])).collect();
            out["ocr"] = page_of(true, i);
        }
        pages.push(out);
    }
    Ok(pages.into())
}

/// Size and CRC-32 of an image's pixels.
fn image_sum(image: &imgops::Rgb) -> Value {
    json!([image.w, image.h, crc32(image.data.as_flattened().iter().copied())])
}

fn formats(span: &marker::schema::SpanText) -> Vec<String> {
    let mut names: Vec<String> = span.formats.iter().map(|f| format!("{f:?}").to_lowercase()).collect();
    names.sort();
    names
}

fn provider(path: &Path) -> Result<Value, Error> {
    use marker::providers::{PdfFile, Provider};
    let config = |key: &str| marker::config::Config::from_iter([(key.to_owned(), json!(true))]);
    let p = PdfFile::open(path, &config("keep_chars"))?;
    let strict = PdfFile::open(path, &config("force_ocr"))?;
    let ids = p.page_range();
    let (low, high) = (p.images(ids, 96.0)?, p.images(ids, 192.0)?);
    let page = |(i, &id): (usize, &usize)| {
        let lines = p.page_lines(id);
        let span = |b: &marker::schema::Block| {
            let s = b.span.as_ref().unwrap();
            json!({
                "polygon": b.polygon.to_json(), "text": s.text, "font": s.font, "weight": s.font_weight, "size": s.font_size,
                "from": s.minimum_position, "to": s.maximum_position, "formats": formats(s), "url": s.url,
                "sup": s.has_superscript, "sub": s.has_subscript,
            })
        };
        let char = |b: &marker::schema::Block| {
            let (c, at) = b.char.unwrap();
            json!([c, at, b.polygon.to_json()])
        };
        json!({
            "bbox": p.page_bbox(id).corners,
            "ocr_bbox": strict.page_bbox(id).corners,
            "lines": lines.iter().map(|l| json!({
                "polygon": l.line.polygon.to_json(), "spans": l.spans.iter().map(span).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "chars": lines.iter().map(|l| l.chars.iter()
                .map(|s| s.iter().map(char).collect::<Vec<_>>()).collect::<Vec<_>>()).collect::<Vec<_>>(),
            "refs": p.page_refs(id).iter()
                .map(|r| json!({"idx": r.idx, "page": r.page, "coord": r.coord})).collect::<Vec<_>>(),
            "images": [image_sum(&low[i]), image_sum(&high[i])],
        })
    };
    Ok(ids.iter().enumerate().map(page).collect())
}

fn images(path: &Path) -> Result<Value, Error> {
    let p = marker::providers::open(path, &marker::config::Config::new())?;
    let (low, high) = (p.images(&[0], 96.0)?, p.images(&[0], 192.0)?);
    Ok(json!({
        "bbox": p.page_bbox(0).corners,
        "frames": marker::providers::frame_count(path)?,
        "images": [image_sum(&low[0]), image_sum(&high[0])],
    }))
}

/// The HTML that an office file or a book becomes, with checksums for images.
fn html(path: &Path) -> Result<Value, Error> {
    let convert = match path.extension().and_then(|e| e.to_str()) {
        Some("docx") => office::docx,
        Some("pptx") => office::pptx,
        Some("xlsx") => office::xlsx,
        Some("epub") => office::epub,
        other => return Err(format!("no office format: {other:?}").into()),
    };
    let html = convert(path)?;
    let mut parts = html.split(";base64,");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let end = part.find(|c: char| !c.is_ascii_alphanumeric() && !"+/=".contains(c)).unwrap_or(part.len());
        let data = base64::Engine::decode(&base64::prelude::BASE64_STANDARD, &part[..end])?;
        let sum = match pictures::open(&data) {
            Ok(picture) => image_sum(&picture.pixels.to_rgb()),
            Err(_) => json!(crc32(data)),
        };
        out += &format!(";{sum}{}", &part[end..]);
    }
    Ok(json!({"html": out}))
}

/// CRC-32 of bytes.
fn crc32(bytes: impl IntoIterator<Item = u8>) -> u32 {
    let mut crc = !0u32;
    for byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

/// What a block is after a step, without the fields that no step has set.
fn block_state(block: &marker::schema::Block) -> Value {
    let mut out = json!({"polygon": block.polygon.to_json(), "source": block.source.name()});
    let mut set = |name: &str, on: bool, value: Value| {
        if on {
            out[name] = value;
        }
    };
    set("text_extraction_method", block.method.is_some(), json!(block.method.map(|m| m.name())));
    let ids: Vec<String> = block.structure().iter().map(|id| id.to_string()).collect();
    set("structure", block.structure.is_some(), json!(ids));
    set("ignore_for_output", block.ignore_for_output, json!(true));
    set("removed", block.removed, json!(true));
    set("html", block.html.is_some(), json!(block.html));
    set("has_continuation", block.has_continuation, json!(true));
    set("blockquote", block.blockquote, json!(true));
    set("blockquote_level", block.blockquote_level > 0, json!(block.blockquote_level));
    set("heading_level", block.heading_level.is_some(), json!(block.heading_level));
    set("list_indent_level", block.list_indent_level > 0, json!(block.list_indent_level));
    set("code", block.code.is_some(), json!(block.code));
    set("has_superscript", block.span.as_ref().is_some_and(|s| s.has_superscript), json!(true));
    set("description", block.description.is_some(), json!(block.description));
    let llm = block.metadata.as_ref().map_or([0; 3], |m| [m.llm_request_count, m.llm_error_count, m.llm_tokens_used]);
    set("llm", llm != [0; 3], json!(llm));
    set("ref", !block.reference.is_empty(), json!(block.reference));
    out
}

/// Replaces the pictures in a JSON output by checksums.
fn without_images(mut value: Value) -> Value {
    fn walk(block: &mut Value) {
        for image in block.get_mut("images").and_then(Value::as_object_mut).into_iter().flat_map(|i| i.values_mut()) {
            *image = crc32(image.as_str().unwrap().bytes()).into();
        }
        for name in ["children", "blocks"] {
            block.get_mut(name).and_then(Value::as_array_mut).into_iter().flatten().for_each(walk);
        }
    }
    walk(&mut value);
    value
}

/// Gives every second table cells in place of its HTML, which this version of
/// Marker never does itself, though its steps still handle such tables.
fn make_cells(document: &mut marker::schema::Document) {
    use marker::schema::{Block, BlockType, Polygon};
    let tables = document.all_contained(Some(&[BlockType::Table, BlockType::Form, BlockType::TableOfContents]));
    for (i, id) in tables.into_iter().enumerate().filter(|(i, _)| i % 2 == 1) {
        let block = document.block(id);
        let html = block.html.clone().unwrap_or_default();
        let Ok(cells) = marker::processors::llm::parse_table(&html, block.polygon) else { continue };
        if cells.is_empty() {
            continue;
        }
        let [x0, y0, x1, y1] = block.polygon.bbox();
        let rows = cells.iter().map(|(c, _)| c.row_id + c.rowspan).max().unwrap() as f64;
        let columns = cells.iter().map(|(c, _)| c.col_id + c.colspan).max().unwrap() as f64;
        let mut ids = Vec::new();
        for (cell, _) in cells {
            let (row, column) = (cell.row_id as f64, cell.col_id as f64);
            let bbox = if i % 4 == 1 {
                let (w, h) = ((x1 - x0) / columns, (y1 - y0) / rows);
                [x0 + column * w, y0 + row * h, x0 + (column + 1.0) * w, y0 + (row + 1.0) * h]
            } else {
                let (w, h) = ((x1 - x0) / rows / 4.0, (y1 - y0) / columns);
                let column = if i % 8 == 3 { columns - 1.0 - column } else { column };
                [x0 + row * w, y0 + column * h, x0 + (row + 1.0) * w, y0 + (column + 1.0) * h]
            };
            let mut new = Block::new(BlockType::TableCell, Polygon::from_bbox(bbox));
            new.cell = Some(Box::new(cell));
            ids.push(document.page_mut(id.page).add(new));
        }
        let block = document.block_mut(id);
        block.html = None;
        block.structure = Some(ids);
    }
}

/// The settings for the comparison of steps with language models.
fn llm_config() -> marker::config::Config {
    let text = std::env::var("LLM_CONFIG").expect("LLM_CONFIG (see parity/llm.sh)");
    serde_json::from_str(&text).expect("LLM_CONFIG is a JSON object")
}

/// The outputs with each of the settings in `parity/configs.json`.
fn configs(path: &Path) -> Result<Value, Error> {
    let all = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../parity/configs.json");
    let all: Vec<marker::config::Config> = serde_json::from_str(&std::fs::read_to_string(all)?)?;
    let run = |config: marker::config::Config| {
        let mut out = json!({"settings": config.clone()});
        match document(path, config) {
            Ok(Value::Object(result)) => {
                out.as_object_mut().unwrap().extend(result.into_iter().filter(|(name, _)| name != "steps"));
            }
            _ => out["error"] = true.into(),
        }
        out
    };
    Ok(all.into_iter().map(run).collect())
}

/// Every block with all its data, as the debug processor writes them.
fn debug(path: &Path) -> Result<Value, Error> {
    use marker::converter::{Converter, Kind};
    use marker::renderers::Format;
    let folder = std::env::temp_dir().join(format!("debug-{}-{:?}", std::process::id(), std::thread::current().id()));
    let config = json!({"mode": "no_ocr", "debug_json": true, "debug_data_folder": folder});
    let models = std::rc::Rc::new(marker::ocr::Models::new(Some(models()))?);
    let converter =
        Converter::new(Kind::Document, config.as_object().unwrap().clone(), models, Format::Markdown, None, None)?;
    let document = converter.build(path, |_, _| {})?;
    let text = std::fs::read_to_string(document.debug_data_path.ok_or("no debug data")?.join("blocks.json"))?;
    std::fs::remove_dir_all(folder)?;
    let mut pages: Value = serde_json::from_str(&text)?;
    let pages_of = pages.as_array_mut().into_iter().flatten();
    for block in pages_of.flat_map(|p| p["children"].as_array_mut().into_iter().flatten()) {
        let mut formats = block["formats"].as_array().cloned().unwrap_or_default();
        formats.sort_by_key(|f| f.to_string());
        block["formats"] = formats.into();
    }
    Ok(pages)
}

fn mode(name: &str) -> marker::config::Config {
    [("mode".to_owned(), json!(name))].into_iter().collect()
}

fn special(converter: &str, name: &str) -> marker::config::Config {
    let mut config = mode(name);
    config.insert("converter_cls".into(), format!("marker.converters.{converter}").into());
    config
}

fn document(path: &Path, config: marker::config::Config) -> Result<Value, Error> {
    use marker::converter::{Converter, Kind};
    use marker::ocr::Models;
    use marker::renderers::{Format, Renderer};
    thread_local! {
        static MODELS: std::rc::Rc<Models> =
            std::rc::Rc::new(Models::new(Some(models())).unwrap());
    }
    let service = config.get("llm_service").and_then(Value::as_str).map(str::to_owned);
    let kind =
        config.get("converter_cls").and_then(Value::as_str).map_or(Kind::Document, |c| Kind::from_class(c).unwrap());
    let part = |names: &[&str]| {
        let names: Vec<String> = names.iter().map(|n| (*n).to_owned()).collect();
        let models = MODELS.with(|m| m.clone());
        Converter::new(kind, config.clone(), models, Format::Markdown, Some(&names), service.as_deref())
    };
    let names = kind.processors();
    let (first, second) = names.split_at(names.iter().position(|p| *p == "TableProcessor").map_or(0, |i| i + 1));
    let second: Vec<&str> = second.iter().copied().filter(|p| *p != "DebugProcessor").collect();
    let (converter, rest) = (part(first)?, part(&second)?);
    let mut steps = Vec::new();
    let mut last: std::collections::HashMap<String, Value> = Default::default();
    let mut after = |name: &str, document: &marker::schema::Document| {
        if name == "LayoutBuilder" || service.is_none() && name.starts_with("LLM") {
            return;
        }
        let mut changed = serde_json::Map::new();
        for page in &document.pages {
            let own = (format!("/page/{}", page.number()), &page.block);
            for (key, block) in std::iter::once(own).chain(page.children.iter().map(|b| (b.id.to_string(), b))) {
                let state = block_state(block);
                if last.get(&key) != Some(&state) {
                    last.insert(key.clone(), state.clone());
                    changed.insert(key, state);
                }
            }
        }
        steps.push(json!({"step": name, "changed": changed}));
    };
    let mut document = converter.build(path, &mut after)?;
    if service.is_some() {
        make_cells(&mut document);
        after("cells", &document);
    }
    rest.process(&mut document, &mut after)?;
    let text = Renderer::new(Format::Markdown, &config)?.render(&mut document)?;
    let mut render = |format| Renderer::new(format, &config)?.render(&mut document);
    let images: Vec<Value> = text
        .images
        .iter()
        .map(|(name, i)| json!([name, i.w, i.h, crc32(i.data.as_flattened().iter().copied())]))
        .collect();
    let value = |r: marker::renderers::Rendered| without_images(r.value.unwrap());
    Ok(json!({
        "steps": steps,
        "markdown": text.text,
        "images": images,
        "metadata": text.metadata,
        "html": render(Format::Html)?.text,
        "json": value(render(Format::Json)?),
        "chunks": value(render(Format::Chunks)?),
        "ocr_json": value(render(Format::OcrJson)?),
    }))
}

/// A crop of a formula: what the model sees of it, and its LaTeX.
fn formula(path: &Path) -> Result<Value, Error> {
    static READER: std::sync::OnceLock<formulas::Reader> = std::sync::OnceLock::new();
    let load = || {
        let [_, dir] = marker::ocr::formula_folders().unwrap();
        formulas::Reader::load(&dir, 4).unwrap()
    };
    let image = pictures::open(&std::fs::read(path)?).map_err(|e| format!("{e:?}"))?.pixels.to_rgb();
    let image = imgops::Gray::from_vec(image.w, image.h, imgops::rgb_to_l(image.data.as_flattened()));
    let input = formulas::input(&image);
    let sum = crc32(input.data.iter().flat_map(|v| v.to_le_bytes()));
    Ok(json!({"input": sum, "latex": READER.get_or_init(load).read(&image)?}))
}

fn main() -> Result<(), Error> {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).is_some_and(|a| a == "ops") {
        return ops::replay();
    }
    if args.get(1).is_some_and(|a| a == "calls") {
        return if calls::run() { Ok(()) } else { Err("results differ".into()) };
    }
    let [_, stage, input, output] = args.as_slice() else {
        return Err("usage: parity <stage> <input-dir> <output-dir>".into());
    };
    let run = match stage.as_str() {
        "pdftext" => pdftext,
        "indra" => indra,
        "provider" => provider,
        "images" => images,
        "html" => html,
        "dom" => weasy::dom,
        "styles" => weasy::styles,
        "boxes" => weasy::boxes,
        "layout" => weasy::layout,
        "fonts" => weasy::fonts,
        "pdf" => weasy::pdf,
        "debug" => debug,
        "no_ocr" => |path: &Path| document(path, mode("no_ocr")),
        "fast" => |path: &Path| document(path, mode("fast")),
        "balanced" => |path: &Path| document(path, mode("balanced")),
        "vllm" => |path: &Path| document(path, mode("vllm")),
        "table" => |path: &Path| document(path, special("table.TableConverter", "fast")),
        "table_balanced" => |path: &Path| document(path, special("table.TableConverter", "balanced")),
        "ocr" => |path: &Path| document(path, special("ocr.OCRConverter", "fast")),
        "ocr_balanced" => |path: &Path| document(path, special("ocr.OCRConverter", "balanced")),
        "formulas" => formula,
        "configs" => configs,
        "llm" => |path: &Path| document(path, llm_config()),
        _ => return Err(format!("unknown stage {stage}").into()),
    };
    let (input, output) = (Path::new(input), Path::new(output));
    let mut paths = if input.is_file() { vec![input.to_owned()] } else { files(input) };
    paths.sort_by_key(|p| std::cmp::Reverse(p.metadata().map_or(0, |m| m.len())));
    // PDFium's answers can depend on the documents a process opened before
    let alone = std::env::var_os("PARITY_ALONE").is_some() && !input.is_file();
    let next = AtomicUsize::new(0);
    let jobs = std::env::var("PARITY_JOBS").ok().and_then(|j| j.parse().ok()).unwrap_or(4);
    std::thread::scope(|scope| {
        let start = |_| {
            // Deep pages need deep recursion.
            let thread = std::thread::Builder::new().stack_size(1 << 30);
            let run = || {
                while let Some(path) = paths.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if input.is_file() {
                        let value = run(path).unwrap_or_else(|e| json!({"error": e.to_string()}));
                        std::fs::write(output, serde_json::to_vec(&value).unwrap()).unwrap();
                        continue;
                    }
                    let name = path.strip_prefix(input).unwrap().to_string_lossy();
                    let dest = output.join(format!("{}.json", name.strip_suffix(".pdf").unwrap_or(&name)));
                    std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
                    if alone {
                        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
                        command.arg(stage).arg(path).arg(&dest).status().unwrap();
                        continue;
                    }
                    let value = run(path).unwrap_or_else(|e| json!({"error": e.to_string()}));
                    std::fs::write(dest, serde_json::to_vec(&value).unwrap()).unwrap();
                }
            };
            thread.spawn_scoped(scope, run).unwrap()
        };
        // `join` waits until a thread has gone, the end of the scope does not.
        let threads: Vec<_> = (0..jobs).map(start).collect();
        threads.into_iter().for_each(|thread| thread.join().unwrap());
    });
    Ok(())
}
