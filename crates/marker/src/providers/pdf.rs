use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use imgops::Rgb;
use pdfium::{Document, Lib, PAGEOBJ_IMAGE, PAGEOBJ_TEXT};
use pyext::{is_alnum, strip};
use tempfile::TempPath;

use super::Provider;
use crate::config::Config;
use crate::schema::{Block, BlockType, Method, Polygon, ProviderLine, SpanFormat, SpanText};
use crate::{Result, regex, settings};

settings! {
    /// A PDF file.
    PdfProvider {
        page_range: Option<Vec<i64>> = None,
        flatten_pdf: bool = true,
        force_ocr: bool = false,
        ocr_invalid_chars: Vec<String> = vec!["\u{fffd}".into()],
        ocr_space_threshold: f64 = 0.7,
        ocr_newline_threshold: f64 = 0.6,
        ocr_alphanum_threshold: f64 = 0.3,
        image_threshold: f64 = 0.65,
        strip_existing_ocr: bool = false,
        disable_links: bool = false,
        keep_chars: bool = false,
        cache_pdftext_pages: bool = true,
    }
}

/// An open PDF with the text of its pages.
pub struct PdfFile {
    pub path: PathBuf,
    pub settings: PdfProvider,
    page_range: Vec<usize>,
    bboxes: HashMap<usize, Polygon>,
    lines: HashMap<usize, Vec<ProviderLine>>,
    refs: HashMap<usize, Vec<pdftext::Reference>>,
    pdftext_pages: HashMap<usize, Arc<pdftext::Page>>,
    /// The file, if it goes when this goes.
    _temporary: Option<TempPath>,
}

/// The pages to convert, after a check that they exist.
pub(crate) fn check_page_range(wanted: &Option<Vec<i64>>, count: usize) -> Result<Vec<usize>> {
    let Some(pages) = wanted else { return Ok((0..count).collect()) };
    let (Some(&low), Some(&high)) = (pages.iter().min(), pages.iter().max()) else {
        return Err("the page range is empty".into());
    };
    if low < 0 || high >= count as i64 {
        return Err(format!(
            "Invalid page range, values must be between 0 and {}.  Min of provided page range is {low} and max is {high}.",
            count as i64 - 1
        )
        .into());
    }
    Ok(pages.iter().map(|&p| p as usize).collect())
}

fn open(path: &Path, flatten: bool) -> Result<Document> {
    let doc = Lib::shared()?.open(path, None)?;
    if flatten {
        // Before any page is loaded, or forms do not render.
        doc.init_forms()?;
    }
    Ok(doc)
}

impl PdfFile {
    pub fn open(path: &Path, config: &Config) -> Result<Self> {
        let settings = PdfProvider::new(config)?;
        let doc = open(path, settings.flatten_pdf)?;
        let page_range = check_page_range(&settings.page_range, doc.page_count())?;
        let mut out = PdfFile {
            path: path.to_owned(),
            settings,
            page_range,
            bboxes: HashMap::new(),
            lines: HashMap::new(),
            refs: HashMap::new(),
            pdftext_pages: HashMap::new(),
            _temporary: None,
        };
        if out.settings.force_ocr {
            for &i in &out.page_range {
                out.bboxes.insert(i, Polygon::from_bbox(doc.page(i)?.bbox()?));
            }
        } else {
            out.extract_text(&doc)?;
        }
        Ok(out)
    }

    pub(super) fn open_temporary(path: TempPath, config: &Config) -> Result<Self> {
        let mut file = PdfFile::open(&path, config)?;
        file._temporary = Some(path);
        Ok(file)
    }

    /// The size of pages in points, and what is drawn on them.
    pub fn marks(&self, pages: &[usize]) -> Result<Vec<([f64; 2], Vec<pdfium::Mark>)>> {
        let read = |doc: &Document, i: usize| {
            let page = doc.page(pages[i])?;
            Ok(([page.width(), page.height()].map(f64::from), page.marks()?))
        };
        cores::each(pages.len(), 4, |_| open(&self.path, self.settings.flatten_pdf), read)
    }

    fn extract_text(&mut self, doc: &Document) -> Result<()> {
        let options = pdftext::Options {
            page_range: Some(self.page_range.clone()),
            keep_chars: self.settings.keep_chars || self.settings.cache_pdftext_pages,
            flatten_pdf: self.settings.flatten_pdf,
            quote_loosebox: false,
            disable_links: self.settings.disable_links,
            ..Default::default()
        };
        for page in pdftext::dictionary_output(&self.path, &options)? {
            let number = page.page;
            self.bboxes.insert(number, Polygon::from_bbox([0.0, 0.0, page.width as f64, page.height as f64]));
            if self.check_page(doc, number)? {
                let lines: Vec<_> =
                    page.blocks.iter().flat_map(|b| &b.lines).map(|l| self.provider_line(l, number)).collect();
                if self.lines_are_good(&lines) {
                    self.lines.insert(number, lines);
                }
                self.refs.insert(number, page.refs.clone());
            }
            if self.settings.cache_pdftext_pages {
                self.pdftext_pages.insert(number, Arc::new(page));
            }
        }
        Ok(())
    }

    fn provider_line(&self, line: &pdftext::Line, page: usize) -> ProviderLine {
        let block = |kind, bbox| {
            let mut block = Block::new(kind, Polygon::from_bbox_nonzero(bbox));
            block.id.page = page;
            block
        };
        let mut out = ProviderLine { line: block(BlockType::Line, line.bbox.0), spans: Vec::new(), chars: Vec::new() };
        for span in line.spans.iter().filter(|s| !s.text.is_empty()) {
            let mut text =
                normalize_spaces(&if span.text.is_ascii() { span.text.clone() } else { ftfy::fix_text(&span.text) });
            if span.superscript || span.subscript {
                text = strip(&text).to_owned();
            }
            let font = &span.font;
            let mut new = block(BlockType::Span, span.bbox.0);
            new.method = Some(Method::PdfText);
            new.span = Some(Box::new(SpanText {
                text,
                font: if font.name.is_empty() { "Unknown".into() } else { font.name.clone() },
                font_weight: font.weight as f64,
                font_size: font.size,
                minimum_position: span.char_start_idx,
                maximum_position: span.char_end_idx,
                formats: formats(font.flags, &font.name),
                has_superscript: span.superscript,
                has_subscript: span.subscript,
                url: span.url.clone(),
            }));
            out.spans.push(new);
            let kept = span.chars.iter().filter(|_| self.settings.keep_chars);
            out.chars.push(
                kept.map(|c| {
                    let mut new = block(BlockType::Char, c.bbox.0);
                    new.char = Some((c.char, c.char_idx));
                    new
                })
                .collect(),
            );
        }
        out
    }

    /// Whether the text looks like text.
    fn lines_are_good(&self, lines: &[ProviderLine]) -> bool {
        let spans = || lines.iter().flat_map(|l| &l.spans).filter_map(|s| s.span.as_ref());
        if spans().next().is_none() {
            return false;
        }
        let mut text = spans().map(|s| format!(" {}", s.text)).collect::<Vec<_>>().join("\n");
        text.push('\n');
        !strip(&text).is_empty() && !self.is_bad_ocr(&text)
    }

    pub fn is_bad_ocr(&self, text: &str) -> bool {
        regex!(LEADERS, r"(?:[.·•…_\-]~*){3,}");
        regex!(SPACES, "~+");
        regex!(NEWLINES, r"\n+");
        if text.is_empty() {
            return true;
        }
        // Dot leaders and form lines are not garbled text.
        let text = LEADERS.replace_all(text, " ");
        let share = |runs: &regex::Regex| {
            let (mut count, mut length) = (0, 0);
            for run in runs.find_iter(&text) {
                count += 1;
                length += pyext::len(run.as_str());
            }
            count as f64 / (pyext::len(&text) - length + count) as f64
        };
        if share(&SPACES) > self.settings.ocr_space_threshold || share(&NEWLINES) > self.settings.ocr_newline_threshold
        {
            return true;
        }
        if alphanum_ratio(&text) < self.settings.ocr_alphanum_threshold {
            return true;
        }
        let invalid = |c: char| self.settings.ocr_invalid_chars.iter().any(|i| i.chars().eq([c]));
        let count = text.chars().filter(|&c| invalid(c)).count();
        count as f64 > f64::max(6.0, pyext::len(&text) as f64 * 0.03)
    }

    /// Whether a page has text of its own, rather than an earlier OCR's.
    fn check_page(&self, doc: &Document, number: usize) -> Result<bool> {
        let page = doc.page(number)?;
        let page_bbox = Polygon::from_bbox(page.bbox()?);
        let Ok(objects) = page.objects(&[PAGEOBJ_TEXT, PAGEOBJ_IMAGE], 15) else { return Ok(false) };
        let texts: Vec<_> = objects.iter().filter(|o| o.kind == PAGEOBJ_TEXT).collect();
        if texts.is_empty() {
            return Ok(false);
        }
        if !self.settings.strip_existing_ocr {
            return Ok(true);
        }
        let mut fonts: HashMap<usize, (bool, bool)> = HashMap::new();
        for text in texts {
            const UNKNOWN: i32 = -1;
            const INVISIBLE: i32 = 3;
            if matches!(text.text_render_mode(), UNKNOWN | INVISIBLE) {
                return Ok(false);
            }
            let (key, name, embedded) = text.font();
            fonts.entry(key).or_insert_with(|| (!embedded, name.to_lowercase().contains("glyphless")));
        }
        if fonts.values().all(|f| f.0) || fonts.values().all(|f| f.1) {
            return Ok(false);
        }
        for image in objects.iter().filter(|o| o.kind == PAGEOBJ_IMAGE) {
            if page_bbox.intersection_pct(&Polygon::from_bbox(image.bounds()?)) >= self.settings.image_threshold {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

impl Provider for PdfFile {
    fn path(&self) -> &Path {
        &self.path
    }

    fn page_range(&self) -> &[usize] {
        &self.page_range
    }

    fn images(&self, pages: &[usize], dpi: f64) -> Result<Vec<Rgb>> {
        let render = |doc: &Document, i: usize| {
            let mut page = doc.page(pages[i])?;
            if self.settings.flatten_pdf {
                page.flatten()?;
                page = doc.page(pages[i])?;
            }
            let bitmap = page.render(dpi / 72.0, false)?;
            Ok(Rgb::from_vec(bitmap.width, bitmap.height, bitmap.rgb.as_chunks::<3>().0.to_vec()))
        };
        cores::each(pages.len(), 2, |_| open(&self.path, self.settings.flatten_pdf), render)
    }

    fn page_bbox(&self, page: usize) -> Polygon {
        self.bboxes[&page]
    }

    fn page_lines(&self, page: usize) -> &[ProviderLine] {
        self.lines.get(&page).map_or(&[], Vec::as_slice)
    }

    fn page_refs(&self, page: usize) -> &[pdftext::Reference] {
        self.refs.get(&page).map_or(&[], Vec::as_slice)
    }

    fn pdftext_page(&self, page: usize) -> Option<Arc<pdftext::Page>> {
        self.pdftext_pages.get(&page).cloned()
    }

    fn pdf(&self) -> Option<&PdfFile> {
        Some(self)
    }
}

/// The share of letters and digits among what is not a space.
pub fn alphanum_ratio(text: &str) -> f64 {
    let chars = || text.chars().filter(|c| !matches!(c, ' ' | '\n'));
    match chars().count() {
        0 => 1.0,
        n => chars().filter(|&c| is_alnum(c)).count() as f64 / n as f64,
    }
}

fn normalize_spaces(text: &str) -> String {
    text.replace(['\u{2003}', '\u{2002}', '\u{a0}', '\u{200b}', '\u{3000}'], " ")
}

/// The formats a font's descriptor flags and name stand for.
fn formats(flags: i32, name: &str) -> Vec<SpanFormat> {
    let bit = |n: i32| 1 << (n - 1);
    let (symbolic, italic, bold, external) = (bit(3), bit(7), bit(19), bit(20));
    // fixed pitch, serif, script, non-symbolic, capitals, small capitals
    let upright = bit(1) | bit(2) | bit(4) | bit(6) | bit(17) | bit(18) | external;
    let set = flags & (upright | symbolic | italic | bold);
    let name = name.to_lowercase();
    let plain = set == 0 || set == external || set & !external == symbolic | italic;
    let mut out = Vec::new();
    if plain || set & upright != 0 {
        out.push(SpanFormat::Plain);
    }
    if !plain && set & bold != 0 || name.contains("bold") {
        out.push(SpanFormat::Bold);
    }
    if !plain && set & italic != 0 || name.contains("ital") {
        out.push(SpanFormat::Italic);
    }
    out
}
