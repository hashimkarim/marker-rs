//! `ConfigParser`: from the values of a command line to a conversion.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use marker::config::{Config, Setting};
use marker::converter::{Converter, Kind};
use marker::log;
use marker::ocr::Models;
use marker::renderers::Format;
use marker::{Error, Result};
use serde_json::{Map, Value, json};

use crate::click::parse_int;

/// Values by name, in the order Python has them.
pub type Values = Map<String, Value>;

pub fn is_set(values: &Values, key: &str) -> bool {
    values.get(key).is_some_and(|v| bool::read(v) == Some(true))
}

pub fn text<'a>(values: &'a Values, key: &str) -> Option<&'a str> {
    values.get(key).and_then(Value::as_str)
}

/// `0,5-10,20` as page numbers.
pub fn parse_range(range: &str) -> Result<Vec<i64>> {
    let number = |s: &str| parse_int(s).ok_or_else(|| format!("invalid page range {range:?}"));
    let mut pages = Vec::new();
    for part in range.split(',') {
        match part.split_once('-') {
            Some((start, end)) => pages.extend(number(start)?..=number(end)?),
            None => pages.push(number(part)?),
        }
    }
    pages.sort_unstable();
    pages.dedup();
    Ok(pages)
}

/// `generate_config_dict`
pub fn config(values: &Values) -> Result<Config> {
    let mut config = Config::new();
    for (key, value) in values.iter().filter(|(_, v)| !v.is_null()) {
        let is_true = bool::read(value) == Some(true);
        match key.as_str() {
            "debug" if is_true => {
                for name in ["debug_pdf_images", "debug_layout_images", "debug_json"] {
                    config.insert(name.into(), json!(true));
                }
                let folder = values.get("output_dir").cloned();
                config.insert(
                    "debug_data_folder".into(),
                    folder.unwrap_or_else(|| crate::options::default_output_dir().into()),
                );
            }
            "page_range" if is_true => {
                config.insert(key.clone(), parse_range(value.as_str().unwrap_or_default())?.into());
            }
            "config_json" if is_true => {
                let path = value.as_str().unwrap_or_default();
                let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
                let file: Config = serde_json::from_str(&text).map_err(|e| format!("{path}: {e}"))?;
                file.into_iter().for_each(|(k, v)| drop(config.insert(k, v)));
            }
            "disable_multiprocessing" if is_true => drop(config.insert("pdftext_workers".into(), json!(1))),
            "disable_image_extraction" if is_true => drop(config.insert("extract_images".into(), json!(false))),
            "keep_headers_footers" if is_true => {
                config.insert("keep_pageheader_in_output".into(), json!(true));
                config.insert("keep_pagefooter_in_output".into(), json!(true));
            }
            "mode" if is_true && value != "auto" => drop(config.insert(key.clone(), value.clone())),
            // `keep_server` is for the commands; the others only count when set.
            "debug"
            | "page_range"
            | "config_json"
            | "disable_multiprocessing"
            | "disable_image_extraction"
            | "keep_headers_footers"
            | "keep_server"
            | "mode" => {}
            // Python does not know it, so it is only there when set.
            name if crate::options::ADDED.contains(&name) && !is_true => {}
            _ => drop(config.insert(key.clone(), value.clone())),
        }
    }
    if let Some(key) = pyext::env::var("GOOGLE_API_KEY").filter(|k| !k.is_empty()) {
        config.insert("gemini_api_key".into(), key.into());
    }
    Ok(config)
}

/// The language model to ask, by its Python class.
pub fn llm_service(values: &Values) -> Option<&str> {
    is_set(values, "use_llm")
        .then(|| text(values, "llm_service").unwrap_or("marker.services.gemini.GoogleGeminiService"))
}

/// Names of Python classes, which must be full import paths.
fn class_path<'a>(path: &'a str, what: &str) -> Result<&'a str> {
    if !path.contains('.') {
        let message = format!("Invalid class path '{path}'; expected 'module.ClassName'");
        log::error(&format!("Error loading {what}: {path} with error: {message}"));
        return Err(message.into());
    }
    Ok(path)
}

/// The converter these values ask for. `also` changes the settings last.
pub fn converter(values: &Values, models: Rc<Models>, also: impl FnOnce(&mut Config)) -> Result<Converter> {
    let mut config = config(values)?;
    also(&mut config);
    let kind = match text(values, "converter_cls") {
        Some(path) => Kind::from_class(class_path(path, "converter")?).ok_or_else(|| {
            log::error(&format!("Error loading converter: {path}"));
            Error::from(format!("unknown converter {path}: only Marker's own classes are available"))
        })?,
        None => Kind::Document,
    };
    let format = text(values, "output_format").unwrap_or("markdown");
    let format = Format::from_name(format).ok_or("Invalid output format")?;
    let processors: Option<Vec<String>> = text(values, "processors")
        .map(|list| list.split(',').map(|p| Ok(class_path(p, "processor")?.to_owned())).collect::<Result<_>>())
        .transpose()?;
    let service = llm_service(values).map(|s| class_path(s, "service")).transpose()?;
    Converter::new(kind, config, models, format, processors.as_deref(), service)
}

/// A file's name without its last extension, as `os.path.splitext` cuts it.
pub fn base_name(file: &Path) -> String {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let start = name.len() - name.trim_start_matches('.').len();
    match name.rfind('.').filter(|i| *i > start) {
        Some(dot) => name[..dot].to_owned(),
        None => name.into_owned(),
    }
}

/// The folder for the output of a file, which is created. Below `base`, the
/// folders of the input are kept.
pub fn output_folder(values: &Values, file: &Path, base: Option<&Path>) -> Result<PathBuf> {
    let own = crate::options::default_output_dir();
    let mut folder = PathBuf::from(text(values, "output_dir").unwrap_or(&own));
    if let Some(inner) = base.and_then(|b| file.strip_prefix(b).ok()).and_then(Path::parent) {
        folder.push(inner);
    }
    folder.push(base_name(file));
    std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    Ok(folder)
}

/// Which recognizers a command line needs.
pub struct Needs {
    pub mode: String,
    /// Whether an inference server for Surya is needed.
    pub server: bool,
}

/// What the commands work out before they start.
pub fn needs(values: &Values) -> Needs {
    let mode = text(values, "mode").filter(|m| *m != "auto").unwrap_or_else(|| marker::converter::default_mode());
    let is_off = is_set(values, "disable_ocr");
    let mode = if is_off { "no_ocr" } else { mode };
    let is_fast = matches!(mode, "fast" | "indra");
    let backend = text(values, "ocr_backend").filter(|b| !b.is_empty()).unwrap_or("auto");
    let uses_indra = backend == "indra" || backend == "auto" && is_fast;
    Needs { mode: mode.to_owned(), server: !(is_off || mode == "no_ocr" || uses_indra && is_fast) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_ranges() {
        assert_eq!(parse_range("3,0-1, 1").unwrap(), [0, 1, 3]);
        assert!(parse_range("-1").is_err() && parse_range("a").is_err() && parse_range("1-2-3").is_err());
    }

    #[test]
    fn base_names() {
        let name = |s: &str| base_name(Path::new(s));
        assert_eq!([name("a/b.c.pdf"), name(".x"), name("..y.z"), name("n")], ["b.c", ".x", "..y", "n"]);
    }
}
