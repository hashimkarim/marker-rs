use std::path::Path;

use crate::links::add_links_and_refs;
use crate::pages::get_page;
use crate::postprocessing::{handle_hyphens, merge_text, postprocess_text, sort_by_position};
use crate::schema::Page;
use pdfium::{Document, Error, Lib, Result};
use pyext::strip;

#[derive(Debug, Clone)]
pub struct Options {
    pub sort: bool,
    pub page_range: Option<Vec<usize>>,
    pub keep_chars: bool,
    pub flatten_pdf: bool,
    pub quote_loosebox: bool,
    pub disable_links: bool,
    pub password: Option<String>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            sort: false,
            page_range: None,
            keep_chars: false,
            flatten_pdf: false,
            quote_loosebox: true,
            disable_links: false,
            password: None,
        }
    }
}

fn load(path: &Path, flatten: bool, password: Option<&str>) -> Result<Document> {
    let doc = Lib::shared()?.open(path, password).map_err(|e| {
        if e.is_password() {
            Error { message: "PDF is encrypted; pass the correct password via the password argument.".into(), ..e }
        } else {
            e
        }
    })?;
    if flatten {
        doc.init_forms()?;
    }
    Ok(doc)
}

fn get_pages(path: &Path, options: &Options, need_chars: bool) -> Result<Vec<Page>> {
    let doc = load(path, options.flatten_pdf, options.password.as_deref())?;
    let count = doc.page_count();
    let range = options.page_range.clone().unwrap_or_else(|| (0..count).collect());
    let invalid: Vec<String> = range.iter().filter(|&&p| p >= count).map(usize::to_string).collect();
    if !invalid.is_empty() {
        let message =
            format!("Invalid page number(s) [{}]; document has {count} pages (0-indexed).", invalid.join(", "));
        return Err(Error { message, code: None });
    }
    drop(doc);
    cores::each(
        range.len(),
        4,
        |_| load(path, options.flatten_pdf, options.password.as_deref()),
        |doc, i| get_page(doc, range[i], options.flatten_pdf, options.quote_loosebox, need_chars),
    )
}

/// Structured text of the selected pages.
pub fn dictionary_output(path: &Path, options: &Options) -> Result<Vec<Page>> {
    let mut pages = get_pages(path, options, options.keep_chars || !options.disable_links)?;
    if !options.disable_links {
        add_links_and_refs(&mut pages, &load(path, false, options.password.as_deref())?)?;
    }
    for page in &mut pages {
        for span in page.blocks.iter_mut().flat_map(|b| &mut b.lines).flat_map(|l| &mut l.spans) {
            span.text = handle_hyphens(&postprocess_text(&span.text), true);
            if !options.keep_chars {
                span.chars = Vec::new();
            }
        }
        if options.sort {
            page.blocks = sort_by_position(std::mem::take(&mut page.blocks), |b| b.bbox.0);
        }
        if page.rotation == 90 || page.rotation == 270 {
            std::mem::swap(&mut page.width, &mut page.height);
            let [a, b, c, d] = page.bbox;
            page.bbox = [b, a, d, c];
        }
    }
    Ok(pages)
}

/// Plain text of each selected page.
pub fn paginated_plain_text_output(path: &Path, hyphens: bool, options: &Options) -> Result<Vec<String>> {
    let mut pages = get_pages(path, options, false)?;
    Ok(pages.iter_mut().map(|p| strip(&merge_text(p, options.sort, hyphens)).to_owned()).collect())
}

/// Plain text of the selected pages.
pub fn plain_text_output(path: &Path, hyphens: bool, options: &Options) -> Result<String> {
    Ok(paginated_plain_text_output(path, hyphens, options)?.join("\n"))
}
