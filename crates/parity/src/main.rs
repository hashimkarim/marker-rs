//! `parity <stage> <input-dir> <output-dir>`: writes one JSON file per
//! document, in the layout `parity/reference.py` uses for Python.

mod ops;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};

type Error = Box<dyn std::error::Error>;

fn pdfs(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_owned()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "pdf") {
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

fn main() -> Result<(), Error> {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).is_some_and(|a| a == "ops") {
        return ops::replay();
    }
    let [_, stage, input, output] = args.as_slice() else {
        return Err("usage: parity <stage> <input-dir> <output-dir>".into());
    };
    let run = match stage.as_str() {
        "pdftext" => pdftext,
        _ => return Err(format!("unknown stage {stage}").into()),
    };
    let (input, output) = (Path::new(input), Path::new(output));
    let mut paths = pdfs(input);
    paths.sort_by_key(|p| std::cmp::Reverse(p.metadata().map_or(0, |m| m.len())));
    let next = AtomicUsize::new(0);
    let jobs = std::env::var("PARITY_JOBS").ok().and_then(|j| j.parse().ok()).unwrap_or(4);
    std::thread::scope(|scope| {
        for _ in 0..jobs {
            scope.spawn(|| {
                while let Some(path) = paths.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let dest = output.join(path.strip_prefix(input).unwrap()).with_extension("json");
                    std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
                    let value = run(path).unwrap_or_else(|e| json!({"error": e.to_string()}));
                    std::fs::write(dest, serde_json::to_vec(&value).unwrap()).unwrap();
                }
            });
        }
    });
    Ok(())
}
