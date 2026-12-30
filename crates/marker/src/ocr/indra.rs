//! Indra as Marker uses it: layout for pages with text, whole pages, single
//! regions, and tables from text.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use imgops::{Gray, Rgb, rgb_to_l};
use indra::{BLOCK_CLASSES, Box5, Ocr, State};
use pyext::{is_alpha, lstrip, mean_f32, median, median_f32, pairwise_sum, round_n, split_lines, split_ws, strip};

use super::formulas::Reader as FormulaReader;
use super::html::{display_math, format_block_html, format_inline_html, format_list_html, join_lines, starts_item};
use super::{BlockResult, LayoutBox, LayoutResult, PageResult};
use crate::providers::Provider;
use crate::schema::{Document, Page, Polygon, ProviderLine, SpanFormat};
use crate::table_recon::{TableLine, reconstruct, table_lines};
use crate::util::intersection_area;
use crate::{Result, regex};

const THREADS: usize = 4;
/// Font names that mean maths.
const MATH_FONTS: [&str; 11] =
    ["cmmi", "cmsy", "cmex", "msam", "msbm", "euex", "eufm", "eusm", "stix", "mathjax", "math"];
const MATH_COMMANDS: [&str; 9] =
    ["\\min", "\\max", "\\sum", "\\int", "\\mathbf", "\\mathcal", "\\mathbb", "\\frac", "$$"];

/// Indra's models, loaded when they are first needed. Clones share them.
pub struct Indra {
    dir: Option<PathBuf>,
    ocr: Arc<OnceLock<Ocr>>,
    formulas: Arc<FormulaReader>,
    /// What one page leaves for the next, which clones do not share.
    state: Mutex<State>,
}

/// Where the text of a page came from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    /// The PDF's text.
    Text,
    /// The PDF's text, with some lines read from the image.
    Hybrid,
    Image,
}

/// Indra's name of a class in Surya's vocabulary.
fn surya_label(label: &str) -> &'static str {
    match label {
        "Section-Header" => "SectionHeader",
        "Page-Header" => "PageHeader",
        "Page-Footer" => "PageFooter",
        "List-Group" => "ListGroup",
        "Table" => "Table",
        "Table-Of-Contents" => "TableOfContents",
        "Form" => "Form",
        "Caption" => "Caption",
        "Footnote" => "Footnote",
        "Picture" => "Picture",
        _ => "Text",
    }
}

pub fn gray_of(image: &Rgb) -> Gray {
    Gray::from_vec(image.w, image.h, rgb_to_l(image.data.as_flattened()))
}

/// A box on a page turned by `rotation`, on the page as it is.
fn turn_back(bbox: [f64; 4], rotation: i32, w: f64, h: f64) -> Polygon {
    if rotation == 0 || w <= 0.0 || h <= 0.0 {
        return Polygon::from_bbox(bbox);
    }
    let (uw, uh) = if rotation % 180 != 0 { (h, w) } else { (w, h) };
    let [mut x0, mut y0, mut x1, mut y1] = [bbox[0] / uw, bbox[1] / uh, bbox[2] / uw, bbox[3] / uh];
    for _ in 0..(rotation / 90).rem_euclid(4) {
        [x0, y0, x1, y1] = [y0, 1.0 - x1, y1, 1.0 - x0];
    }
    let place = |v: f64, size: f64| (v * size).max(0.0).min(size);
    Polygon::from_bbox([place(x0, w), place(y0, h), place(x1, w), place(y1, h)])
}

/// A layout block while the rules below work on it.
#[derive(Clone, PartialEq)]
struct Region {
    label: &'static str,
    bbox: [f64; 4],
    text: String,
}

/// A page's text cut into pieces that belong to one block each.
struct Pieces {
    boxes: Vec<Box5>,
    texts: Vec<String>,
    /// The line each piece is from.
    lines: Vec<usize>,
}

impl Pieces {
    fn push(&mut self, bbox: [f64; 4], text: String, line: usize) {
        let [x0, y0, x1, y1] = bbox.map(|v| v as f32);
        self.boxes.push([x0, y0, x1, y1, 0.0]);
        self.texts.push(text);
        self.lines.push(line);
    }

    /// Cuts lines at wide gaps between spans; in tables narrower gaps do.
    fn of(lines: &[ProviderLine], in_table: &[bool]) -> Self {
        let mut out = Pieces { boxes: Vec::new(), texts: Vec::new(), lines: Vec::new() };
        for (i, line) in lines.iter().enumerate() {
            let spans: Vec<([f64; 4], &str)> = line
                .spans
                .iter()
                .filter_map(|s| Some((s.polygon.bbox(), strip(&s.span.as_ref()?.text))))
                .filter(|s| !s.1.is_empty())
                .collect();
            if spans.len() <= 1 {
                out.push(line.line.polygon.bbox(), strip(&line.raw_text()).to_owned(), i);
                continue;
            }
            let heights: Vec<f64> = spans.iter().map(|(b, _)| (b[3] - b[1]).max(1.0)).collect();
            let height = median(&heights).max(1.0);
            let widest = if in_table[i] { (height * 0.8).max(6.0) } else { (height * 2.5).max(18.0) };
            let mut bbox = spans[0].0;
            let mut texts = vec![spans[0].1];
            for (b, text) in &spans[1..] {
                if b[0] - bbox[2] > widest {
                    out.push(bbox, texts.join(" "), i);
                    (bbox, texts) = (*b, Vec::new());
                }
                bbox = [bbox[0].min(b[0]), bbox[1].min(b[1]), bbox[2].max(b[2]), bbox[3].max(b[3])];
                texts.push(text);
            }
            out.push(bbox, texts.join(" "), i);
        }
        out
    }
}

impl Clone for Indra {
    fn clone(&self) -> Self {
        Indra { dir: self.dir.clone(), ocr: self.ocr.clone(), formulas: self.formulas.clone(), state: Mutex::default() }
    }
}

impl Indra {
    /// `dir` holds the models; without it they are looked up when needed.
    pub fn new(dir: Option<PathBuf>) -> Self {
        Indra { dir, ocr: Arc::default(), formulas: Arc::default(), state: Mutex::default() }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn ocr(&self) -> Result<&Ocr> {
        if let Some(ocr) = self.ocr.get() {
            return Ok(ocr);
        }
        let dir = super::models::indra_dir(self.dir.as_deref())?;
        let ocr = Ocr::load(&dir, THREADS, true, true)?;
        Ok(self.ocr.get_or_init(|| ocr))
    }

    /// The blocks of pages, from their text where they have some.
    pub fn detect_layout(
        &self,
        document: &Document,
        pages: &[usize],
        provider: &dyn Provider,
        extract_images: bool,
    ) -> Result<Vec<LayoutResult>> {
        let ocr = self.ocr()?;
        let input: Vec<(&Page, &[ProviderLine])> =
            pages.iter().map(|&i| &document.pages[i]).map(|p| (p, provider.page_lines(p.number()))).collect();
        let layout = |i: usize| {
            let (page, lines) = input[i];
            let mut state = State::default();
            let regions = if lines.is_empty() {
                Self::image_layout(ocr, &mut state, page)?
            } else {
                Self::text_layout(ocr, page, lines, extract_images)?
            };
            let boxes = regions.into_iter().map(|r| LayoutBox {
                polygon: Polygon::from_bbox(r.bbox),
                label: r.label.to_owned(),
                count: 0,
                confidence: 1.0,
            });
            let size = page.block.polygon.size();
            Ok((state, LayoutResult { boxes: boxes.collect(), size, error: false }))
        };
        self.each_page(input.len(), || Ok(()), |(), i| layout(i))
    }

    /// `f` for each page, on several threads, each with its share of the
    /// cores. What the last page leaves behind is kept.
    fn each_page<S, T: Send>(
        &self,
        n: usize,
        start: impl Fn() -> Result<S> + Sync,
        f: impl Fn(&S, usize) -> Result<(State, T)> + Sync,
    ) -> Result<Vec<T>> {
        let start = |cores: usize| Ok::<_, crate::Error>((cores, start()?));
        let done = cores::each(n, 1, start, |(cores, own), i| {
            let (state, out) = indra::with_threads(*cores, || f(own, i))?;
            Ok((state.page_rtl, out))
        })?;
        if let Some(rtl) = done.iter().rev().find_map(|d| d.0) {
            self.state().page_rtl = Some(rtl);
        }
        Ok(done.into_iter().map(|d| d.1).collect())
    }

    /// Whole points of width and height, at least 1.
    fn page_size(page: &Page) -> [f64; 2] {
        page.block.polygon.size().map(|v| v.round_ties_even().max(1.0))
    }

    fn image_layout(ocr: &Ocr, state: &mut State, page: &Page) -> Result<Vec<Region>> {
        let [w, h] = Self::page_size(page);
        let gray = gray_of(page.lowres());
        let (sx, sy) = (w / gray.w.max(1) as f64, h / gray.h.max(1) as f64);
        let read = ocr.read_page(state, &gray, false, false, None)?;
        let region = |b: indra::Block| Region {
            label: surya_label(b.label),
            bbox: [b.bbox[0] * sx, b.bbox[1] * sy, b.bbox[2] * sx, b.bbox[3] * sy].map(|v| round_n(v, 1)),
            text: String::new(),
        };
        Ok(read.blocks.into_iter().map(region).collect())
    }

    fn text_layout(ocr: &Ocr, page: &Page, lines: &[ProviderLine], extract_images: bool) -> Result<Vec<Region>> {
        let [w, h] = Self::page_size(page);
        let mut pieces = Pieces::of(lines, &vec![false; lines.len()]);
        let heights: Vec<f32> = pieces.boxes.iter().map(|b| (b[3] - b[1]).max(1.0)).collect();
        let median_height = median_f32(&heights) as f64;
        let read_order = |p: &Pieces| ocr.reading_order(&p.boxes, &p.texts, (w, h), None, true);
        let (mut order, mut layout) = read_order(&pieces)?;
        if let Some(l) = &layout {
            let mut in_table = vec![false; lines.len()];
            for (i, &line) in pieces.lines.iter().enumerate() {
                if matches!(BLOCK_CLASSES[indra::class_of(&[i], &l.class)], "Table" | "Table-Of-Contents" | "Form") {
                    in_table[line] = true;
                }
            }
            if in_table.contains(&true) {
                let finer = Pieces::of(lines, &in_table);
                if finer.boxes.len() != pieces.boxes.len() {
                    pieces = finer;
                    (order, layout) = read_order(&pieces)?;
                }
            }
        }

        let mut regions: Vec<Region> = Vec::new();
        match &layout {
            Some(layout) => {
                let blocks = indra::split_blocks(&order, &layout.same);
                let round = |b: [f32; 4]| b.map(|v| round_n(v as f64, 1));
                let boxes: Vec<[f64; 4]> =
                    blocks.iter().map(|b| round(indra::union(b.iter().map(|&i| &pieces.boxes[i])))).collect();
                for (at, block) in blocks.iter().enumerate() {
                    let joined = block.iter().map(|&i| pieces.texts[i].as_str()).collect::<Vec<_>>().join("\n");
                    let block = TextBlock {
                        page,
                        size: [w, h],
                        lines,
                        pieces: &pieces,
                        layout,
                        boxes: &boxes,
                        at,
                        block,
                        text: strip(&joined),
                        median_height,
                        after_heading: regions.iter().any(|r| r.label == "SectionHeader"),
                    };
                    regions.push(Region { label: block.label(), bbox: boxes[at], text: block.text.to_owned() });
                }
            }
            None if !pieces.boxes.is_empty() => {
                let bbox = indra::union(pieces.boxes.iter()).map(f64::from);
                regions.push(Region { label: "Text", bbox, text: String::new() });
            }
            None => {}
        }
        if lines.len() < 15 || extract_images {
            Self::add_text_in_images(ocr, page, [w, h], lines.len(), &pieces.boxes, &mut regions)?;
        }
        make_figures(&mut regions, h);
        Ok(regions)
    }

    /// Adds blocks for text that the page shows but does not contain: a scan
    /// with a stamp on it, or a table that is a picture.
    fn add_text_in_images(
        ocr: &Ocr,
        page: &Page,
        [w, h]: [f64; 2],
        lines: usize,
        known: &[Box5],
        regions: &mut Vec<Region>,
    ) -> Result<()> {
        let gray = gray_of(page.lowres());
        let (sx, sy) = ((w / gray.w.max(1) as f64) as f32, (h / gray.h.max(1) as f64) as f32);
        // The published detector finds no pictures, so only text is left.
        let found = ocr.detect(&gray)?.boxes;
        let least = if lines < 15 { 2 } else { 5 };
        let wide = |b: &Box5| [b[0], b[1], b[2], b[3]].map(f64::from);
        let known: Vec<[f64; 4]> = known.iter().map(wide).collect();
        let uncovered: Vec<Box5> = found
            .iter()
            .filter(|_| found.len() >= least)
            .map(|b| [b[0] * sx, b[1] * sy, b[2] * sx, b[3] * sy, 0.0])
            .filter(|b| pairwise_sum(&known.iter().map(|k| intersection_area(&wide(b), k)).collect::<Vec<_>>()) <= 0.05)
            .collect();
        if uncovered.len() < least {
            return Ok(());
        }
        for group in indra::xycut_blocks(&uncovered) {
            if group.len() < 2 && lines >= 15 {
                continue;
            }
            let bbox = indra::union(group.iter().map(|&i| &uncovered[i])).map(|v| round_n(v as f64, 1));
            regions.push(Region { label: "Text", bbox, text: String::new() });
        }
        Ok(())
    }

    /// Reads pages of a PDF, from their text where it is good.
    pub fn read_pdf(
        &self,
        path: &Path,
        pages: &[usize],
        force_ocr: bool,
        read_formulas: bool,
    ) -> Result<Vec<(PageResult, Source)>> {
        let formulas = |page: &Gray| self.formulas.of_page(page);
        let formulas = self.formula_reader(read_formulas, &formulas)?;
        let ocr = self.ocr()?;
        let converter = indra::Converter { ocr, dpi: 192.0, force_ocr, table_heads: false, formulas };
        // PDFium must not run on two threads at once, so each has its own.
        let open = || {
            let lib = pdfium::Lib::shared()?;
            let doc = lib.open(path, None)?;
            Ok((lib, doc))
        };
        let read = self.each_page(pages.len(), open, |(lib, doc), i| {
            let file = indra::PdfFile { lib, path, doc };
            let page = doc.page(pages[i])?;
            let scale = converter.page_scale(&page);
            let size = [page.width(), page.height()].map(|v| (v as f64 * scale).max(1.0));
            let mut state = State::default();
            let read = converter.page(&mut state, &file, pages[i]);
            let source = match read.source {
                "text" => Source::Text,
                "hybrid" => Source::Hybrid,
                _ => Source::Image,
            };
            Ok((state, (page_result(&read, size), source)))
        })?;
        self.formulas.check()?;
        Ok(read)
    }

    /// The reader of formulas, if they are to be read.
    fn formula_reader<'a>(
        &self,
        wanted: bool,
        reader: indra::FormulaReader<'a>,
    ) -> Result<Option<indra::FormulaReader<'a>>> {
        if wanted {
            self.formulas.prepare()?;
        }
        Ok(wanted.then_some(reader))
    }

    fn read_whole(&self, image: &Rgb, read_formulas: bool) -> Result<PageResult> {
        let gray = gray_of(image);
        let formulas = |page: &Gray| self.formulas.of_page(page);
        let formulas = self.formula_reader(read_formulas, &formulas)?;
        let read = self.ocr()?.read_page(&mut self.state(), &gray, true, false, formulas)?;
        self.formulas.check()?;
        Ok(page_result(&read, [gray.w as f64, gray.h as f64]))
    }

    fn read_regions(&self, image: &Rgb, boxes: &[LayoutBox]) -> PageResult {
        let gray = gray_of(image);
        let (w, h) = (gray.w as f64, gray.h as f64);
        let read = |region: &LayoutBox| {
            let bbox = region.polygon.bbox();
            let [x0, y0] = [bbox[0], bbox[1]].map(|v| v.floor().max(0.0));
            let (x1, y1) = (bbox[2].ceil().min(w), bbox[3].ceil().min(h));
            let html = if x1 - x0 < 2.0 || y1 - y0 < 2.0 {
                Ok(String::new())
            } else {
                self.read_crop(&gray.crop(x0 as usize, y0 as usize, x1 as usize, y1 as usize), &region.label)
            };
            let error = html.is_err();
            let html = html.unwrap_or_default();
            BlockResult {
                polygon: region.polygon,
                label: region.label.clone(),
                skipped: html.is_empty() && !error,
                html,
                error,
            }
        };
        PageResult { blocks: boxes.iter().map(read).collect(), size: [w, h] }
    }

    /// The HTML of one region.
    fn read_crop(&self, crop: &Gray, label: &str) -> Result<String> {
        const PAD: usize = 12;
        let ocr = self.ocr()?;
        let state = &mut *self.state();
        let mut padded = Gray::new(crop.w + 2 * PAD, crop.h + 2 * PAD, 255);
        for y in 0..crop.h {
            padded.row_mut(y + PAD)[PAD..PAD + crop.w].copy_from_slice(crop.row(y));
        }
        let (w, h) = (padded.w, padded.h);
        let side = (w.max(h).div_ceil(32) * 32).max(64).min(ocr.long_side);
        let mut found = ocr.detect_at(&padded, side)?;
        indra::to_page(&mut found.boxes, found.scale, &padded);
        let boxes = found.boxes;
        let is_formula = matches!(label, "Formula" | "Equation");

        if let Some(math) = ocr.math.as_ref().filter(|_| is_formula) {
            let targets = if crop.h > 90 && boxes.len() >= 2 {
                let mut lines = boxes.clone();
                lines.sort_by(|a, b| ((a[1] + a[3]) / 2.0).total_cmp(&((b[1] + b[3]) / 2.0)));
                lines
            } else {
                vec![[PAD as f32, PAD as f32, (w - PAD) as f32, (h - PAD) as f32, 0.0]]
            };
            let read = math.read(&padded, &targets, ocr.threads)?;
            let parts: Vec<String> = read.iter().map(|(t, _)| bare_latex(t)).filter(|t| !t.is_empty()).collect();
            if !parts.is_empty() {
                return Ok(display_math(&parts.join(" ")));
            }
        }

        if boxes.is_empty() {
            if crop.h > 160 {
                return Ok(String::new());
            }
            let whole = [[0.0, 0.0, crop.w as f32, crop.h as f32, 0.0]];
            let read = ocr.recognize(state, crop, &whole, false)?;
            let text = read.first().map_or("", |r| strip(&r.text));
            return Ok(match text {
                "" => String::new(),
                _ if is_formula => display_math(text),
                _ => format_block_html(label, text),
            });
        }

        let read = ocr.recognize(state, &padded, &boxes, false)?;
        if matches!(label, "Table" | "TableOfContents" | "Form") {
            return self.read_table(ocr, state, &padded, &boxes, &read);
        }

        let how = indra::Lines { table_heads: true, ..Default::default() };
        let page = ocr.assemble(state, (w, h), boxes, read, how)?;
        let texts: Vec<&str> = match &page.blocks[..] {
            [] => page.lines.iter().map(|l| strip(&l.text)).collect(),
            blocks => blocks.iter().map(|b| strip(&b.text)).collect(),
        };
        let text = texts.into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n");
        if text.is_empty() {
            return Ok(text);
        }
        if let Some(latex) = single_display_formula(&text) {
            return Ok(display_math(latex));
        }
        Ok(if is_formula { display_math(&text) } else { format_block_html(label, &text) })
    }

    fn read_table(
        &self,
        ocr: &Ocr,
        state: &State,
        gray: &Gray,
        boxes: &[Box5],
        read: &[indra::Read],
    ) -> Result<String> {
        if let Some(models) = ocr.tables.as_ref().filter(|_| boxes.len() >= 2) {
            let lines: Vec<_> = boxes.iter().zip(read).map(|(b, r)| (*b, r.tokens.as_slice())).collect();
            let html =
                indra::read_table(models, gray, &lines, ocr.vocab(), state.page_rtl == Some(true)).ok().flatten();
            if let Some((html, at)) = html.and_then(|h| h.find("<table").map(|at| (h, at))) {
                let (title, table) = html.split_at(at);
                return Ok(match strip(title) {
                    _ if at == 0 => html,
                    "" => strip(table).into(),
                    title => format!("<p>{}</p>\n{}", format_inline_html(title), strip(table)),
                });
            }
        }
        let mut cells: Vec<(Box5, String)> = Vec::new();
        for (b, r) in boxes.iter().zip(read) {
            for p in indra::split_line(b, &r.tokens, indra::CELL_GAP, &[], ocr.vocab(), state.page_rtl == Some(true)) {
                let text = strip(&p.text);
                if !text.is_empty() {
                    cells.push((p.b, text.to_owned()));
                }
            }
        }
        if cells.is_empty() {
            return Ok(String::new());
        }
        cells.sort_by(|(a, _), (b, _)| a[1].total_cmp(&b[1]).then(a[0].total_cmp(&b[0])));
        let (boxes, texts): (Vec<Box5>, Vec<String>) = cells.into_iter().unzip();
        if boxes.len() > 1 {
            let (_, layout) = ocr.reading_order(&boxes, &texts, (gray.w as f64, gray.h as f64), None, true)?;
            if let Some(heads) = layout.and_then(|l| l.table).filter(|t| indra::heads_plausible(&boxes, t)) {
                return Ok(indra::table_html_heads(&boxes, &texts, &heads));
            }
        }
        Ok(indra::table_html(&boxes, &texts))
    }

    /// A table's HTML from the positions of its text alone.
    pub fn table_from_text(&self, lines: &[TableLine], size: [f64; 2]) -> Result<Option<String>> {
        let (mut boxes, mut texts): (Vec<Box5>, Vec<String>) = (Vec::new(), Vec::new());
        for line in lines {
            for (text, x0, x1) in &line.tokens {
                if !strip(text).is_empty() {
                    boxes.push([*x0 as f32, line.y0 as f32, *x1 as f32, line.y1 as f32, 0.0]);
                    texts.push(strip(text).to_owned());
                }
            }
        }
        if boxes.len() < 2 {
            return Ok(None);
        }
        let size = size.map(|v| v.round_ties_even().max(1.0));
        let (_, layout) = self.ocr()?.reading_order(&boxes, &texts, (size[0], size[1]), None, true)?;
        let Some(layout) = layout else { return Ok(None) };
        if let Some(heads) = layout.table.as_ref().filter(|t| indra::heads_plausible(&boxes, t)) {
            return Ok(Some(indra::table_html_heads(&boxes, &texts, heads)));
        }
        let all: Vec<usize> = (0..boxes.len()).collect();
        let class = BLOCK_CLASSES[indra::class_of(&all, &layout.class)];
        let is_table = matches!(class, "Table" | "Table-Of-Contents" | "Form");
        Ok(is_table.then(|| indra::table_html(&boxes, &texts)))
    }
}

impl Indra {
    /// Reads page images: whole, or the regions of `layouts` one by one. With
    /// `full_page` the layouts are for the pages that cannot be read whole.
    pub fn read(
        &self,
        images: &[Arc<Rgb>],
        layouts: Option<&[LayoutResult]>,
        full_page: bool,
        read_formulas: bool,
    ) -> Result<Vec<PageResult>> {
        let boxes = |i: usize| layouts.and_then(|l| l.get(i)).map(|l| l.boxes.as_slice());
        let read = |(i, image): (usize, &Arc<Rgb>)| {
            if full_page {
                let page = self.read_whole(image, read_formulas)?;
                return Ok(match boxes(i) {
                    Some(boxes) if page.blocks.is_empty() && !boxes.is_empty() => self.read_regions(image, boxes),
                    _ => page,
                });
            }
            let whole = LayoutBox {
                polygon: Polygon::from_bbox([0.0, 0.0, image.w as f64, image.h as f64]),
                label: "Text".into(),
                count: 0,
                confidence: 1.0,
            };
            Ok(self.read_regions(image, boxes(i).unwrap_or(&[whole])))
        };
        images.iter().enumerate().map(read).collect()
    }
}

/// LaTeX without the `$` around it.
fn bare_latex(text: &str) -> String {
    regex!(INLINE, r"\$([^$]+)\$");
    let text = strip(text);
    let within = |mark: &str| {
        let long = pyext::len(text) > 2 * mark.len();
        text.strip_prefix(mark).filter(|_| long).and_then(|t| t.strip_suffix(mark))
    };
    match within("$$").or_else(|| within("$")) {
        Some(inner) => strip(inner).into(),
        None => strip(&INLINE.replace_all(text, "$1")).into(),
    }
}

/// The LaTeX of a text that is one `$$...$$`.
fn single_display_formula(text: &str) -> Option<&str> {
    let inner = text.strip_prefix("$$")?.strip_suffix("$$")?;
    (!inner.contains("$$")).then(|| strip(inner))
}

/// A page read by Indra as blocks with HTML.
fn page_result(page: &indra::Page, size: [f64; 2]) -> PageResult {
    regex!(TABLE, r"(?s)<table.*?</table>");
    regex!(TAG, "<[^>]+>");
    let whole_lines: Vec<indra::Block>;
    let mut blocks = &page.blocks;
    if blocks.is_empty() {
        let lines = page.lines.iter().filter(|l| !strip(&l.text).is_empty());
        whole_lines = lines.map(|l| indra::Block { label: "Text", bbox: l.bbox, text: l.text.clone() }).collect();
        blocks = &whole_lines;
    }
    let mut tables = TABLE.find_iter(page.markdown.as_deref().unwrap_or("")).map(|m| m.as_str());
    let mut out = Vec::new();
    for block in blocks {
        let text = strip(&block.text);
        let lines: Vec<&str> = split_lines(text).into_iter().map(strip).filter(|l| !l.is_empty()).collect();
        if lines.is_empty() {
            continue;
        }
        let mut push = |label: &str, html: String| {
            let polygon = turn_back(block.bbox, page.rotation, size[0], size[1]);
            out.push(BlockResult { polygon, label: label.into(), html, skipped: false, error: false });
        };
        let is_formula = |l: &&str| l.len() >= 2 && l.starts_with('$') && l.ends_with('$');
        if text.len() >= 4 && text.starts_with("$$") && text.ends_with("$$") || lines.iter().all(is_formula) {
            let latex = match single_display_formula(text) {
                Some(latex) => latex.to_owned(),
                None => lines.iter().map(|l| strip(l.trim_matches('$'))).collect::<Vec<_>>().join("\n"),
            };
            push("Equation", display_math(&latex));
            continue;
        }
        let is_html = text.starts_with("<table");
        let mut label = surya_label(block.label);
        if label == "Table" && lines.len() <= 1 {
            label = "Text";
        }
        if label == "Table"
            && !is_html
            && let Some(table) = tables.next()
        {
            let plain = TAG.replace_all(table, " ");
            let plain = soup::unescape(&plain);
            let mut words = split_ws(lines[0]).filter(|w| pyext::len(w) > 1);
            let html = if words.any(|w| !plain.contains(w)) {
                format!("<p>{}</p>\n{table}", format_inline_html(lines[0]))
            } else {
                table.to_owned()
            };
            push(label, html);
            continue;
        }
        let html = match label {
            "SectionHeader" => format!("<h2>{}</h2>", format_inline_html(&join_lines(&lines))),
            "ListGroup" => {
                let mut items: Vec<Vec<&str>> = Vec::new();
                for line in &lines {
                    match items.last_mut() {
                        Some(item) if !starts_item(line) => item.push(line),
                        _ => items.push(vec![line]),
                    }
                }
                format_list_html(&items.iter().map(|i| join_lines(i)).collect::<Vec<_>>().join("\n"))
            }
            _ if is_html => text.to_owned(),
            _ => {
                if label == "Table" {
                    label = "Text";
                }
                format!("<p>{}</p>", format_inline_html(&join_lines(&lines)))
            }
        };
        push(label, html);
    }
    PageResult { blocks: out, size }
}

/// A block of the order model, with what the rules that correct its label
/// look at.
struct TextBlock<'a> {
    page: &'a Page,
    size: [f64; 2],
    lines: &'a [ProviderLine],
    pieces: &'a Pieces,
    layout: &'a indra::Layout,
    /// The boxes of all blocks, and the place of this one.
    boxes: &'a [[f64; 4]],
    at: usize,
    block: &'a [usize],
    text: &'a str,
    median_height: f64,
    /// A heading comes before this block.
    after_heading: bool,
}

impl TextBlock<'_> {
    fn label(&self) -> &'static str {
        regex!(NOT_AUTHOR, r"(?i)^~*(?:abstract|\d+[.\s\x1c-\x1f])");
        regex!(CAPTION, r"(?i)^~*(?:Figure|Fig\.?|Table|Tab\.?)~+(?:\d+|[IVXLC]+)(?:\.\d+)?~*[.:]~+[^\s\x1c-\x1f]");
        let bbox = self.boxes[self.at];
        let is_first_page = self.page.number() == 0;
        let mut label = surya_label(BLOCK_CLASSES[indra::class_of(self.block, &self.layout.class)]);
        let mut line_ids: Vec<usize> = self.block.iter().map(|&i| self.pieces.lines[i]).collect();
        line_ids.sort_unstable();
        line_ids.dedup();
        let count = line_ids.len();
        let boxes: Vec<Box5> = self.block.iter().map(|&i| self.pieces.boxes[i]).collect();
        let mut has_cells = false;

        if label == "Table" {
            let heads = self.layout.table.as_ref().filter(|_| boxes.len() >= 2);
            has_cells = heads.is_some_and(|t| indra::heads_plausible(&boxes, &indra::table_part(t, self.block)));
            if boxes.len() < 2 || bbox[3] - bbox[1] < self.median_height * 1.4 {
                label = "Text";
            } else if bbox[1] < 0.26 * self.size[1] && is_first_page {
                // Authors' names and addresses look like a table.
                let grid = || self.page.pdftext_page.as_ref().and_then(|p| reconstruct(&table_lines(p, bbox)));
                if !has_cells && !self.text.to_lowercase().contains("table") && grid().is_none() {
                    label = "Text";
                }
            }
        }
        if label == "SectionHeader" && self.after_heading {
            let is_byline =
                is_first_page && bbox[1] < 0.25 * self.size[1] && count >= 2 && !NOT_AUTHOR.is_match(self.text);
            if self.text.contains('@') || is_byline {
                label = "Text";
            }
        }
        let heights: Vec<f32> = boxes.iter().map(|b| b[3] - b[1]).collect();
        if label == "Text"
            && !self.after_heading
            && (1..=4).contains(&count)
            && bbox[1] < 0.35 * self.size[1]
            && mean_f32(&heights) as f64 > self.median_height * 1.18
            && self.text.contains(is_alpha)
        {
            label = "SectionHeader";
        }
        if label == "Text" && count <= 12 && CAPTION.is_match(self.text) {
            label = "Caption";
        }
        if matches!(label, "Text" | "Table")
            && (1..=6).contains(&count)
            && (1..260).contains(&pyext::len(self.text))
            && !self.has_neighbour()
            && self.is_equation(&line_ids, has_cells)
        {
            label = "Equation";
        }
        label
    }

    /// Whether another block stands beside this one.
    fn has_neighbour(&self) -> bool {
        let a = self.boxes[self.at];
        let height = |b: &[f64; 4]| (b[3] - b[1]).max(1.0);
        self.boxes.iter().enumerate().filter(|(i, _)| *i != self.at).any(|(_, b)| {
            let shared = a[3].min(b[3]) - a[1].max(b[1]);
            shared > 0.35 * height(&a).min(height(b)) && a[2].min(b[2]) - a[0].max(b[0]) <= 0.0
        })
    }

    fn is_equation(&self, lines: &[usize], has_cells: bool) -> bool {
        regex!(COMMAND, r"\\[A-Za-z]+");
        let is_symbol = |c: char| {
            matches!(c, '\u{370}'..='\u{3ff}' | '\u{2100}'..='\u{22ff}') || "=+-*/^_<>∑∏∫√∞≈≠≤≥±×÷∈∉⊂⊃∪∩\\".contains(c)
        };
        let (mut symbols, mut in_math_font, mut total, mut words) = (0, 0, 0, 0);
        for span in lines.iter().flat_map(|&i| &self.lines[i].spans).filter_map(|s| s.span.as_ref()) {
            let visible = || span.text.chars().filter(|&c| !pyext::is_space(c));
            let count = visible().count();
            if count == 0 {
                continue;
            }
            total += count;
            let font = span.font.to_lowercase();
            if MATH_FONTS.iter().any(|f| font.contains(f)) || span.has(SpanFormat::Math) {
                symbols += count;
                in_math_font += count;
            } else {
                symbols += visible().filter(|&c| is_symbol(c)).count();
                let plain = COMMAND.replace_all(&span.text, " ");
                words += split_ws(&plain).filter(|w| pyext::len(w) >= 4 && w.chars().all(is_alpha)).count();
            }
        }
        let is_latex = MATH_COMMANDS.iter().any(|c| lstrip(self.text).starts_with(c));
        if total == 0 || words >= 4 && !is_latex {
            return false;
        }
        let symbols = symbols as f64 / total as f64;
        let in_math_font = in_math_font as f64 / total as f64;
        !has_cells && (symbols >= 0.45 || in_math_font >= 0.25) || in_math_font >= 0.35 && symbols >= 0.50 || is_latex
    }
}

/// Puts the figure next to a caption before it, or turns the labels and numbers
/// of a drawing above its caption into a figure.
fn make_figures(regions: &mut Vec<Region>, page_height: f64) {
    regex!(FIGURE, r"(?i)^~*(?:Figure|Fig\.?)\b");
    let captions: Vec<Region> =
        regions.iter().filter(|r| r.label == "Caption" && FIGURE.is_match(&r.text)).cloned().collect();
    for caption in captions {
        let [cx0, cy0, cx1, cy1] = caption.bbox;
        let width = (cx1 - cx0).max(1.0);
        // The published model finds no pictures, but this loop makes figures,
        // and one can be near the next caption, too.
        let near = 0.0..0.08 * page_height;
        let found = regions.iter().position(|r| {
            let [x0, y0, x1, y1] = r.bbox;
            matches!(r.label, "Picture" | "Figure")
                && cx1.min(x1) - cx0.max(x0) >= 0.25 * width
                && (near.contains(&(cy0 - y1)) || near.contains(&(y0 - cy1)))
        });
        if let Some(found) = found {
            let figure = Region { label: "Figure", ..regions.remove(found) };
            let at = regions.iter().position(|r| *r == caption).unwrap_or(regions.len());
            regions.insert(at, figure);
            continue;
        }
        let is_part = |r: &&Region| {
            let [x0, y0, x1, y1] = r.bbox;
            let w = (x1 - x0).max(1.0);
            let is_above = cx1.min(x1) - cx0.max(x0) >= 0.4 * width.min(w)
                && w <= width * 1.15
                && y1 <= cy0 + 4.0
                && (0.0..=0.25 * page_height).contains(&(cy0 - y0));
            is_above
                && match r.label {
                    "Table" => !r.text.to_lowercase().contains("table"),
                    "Text" => split_ws(&r.text).count() <= 12,
                    _ => false,
                }
        };
        let parts: Vec<Region> = regions.iter().filter(is_part).cloned().collect();
        if !parts.iter().any(|p| cy0 - p.bbox[3] < 0.05 * page_height) {
            continue;
        }
        let edge = |i: usize, pick: fn(f64, f64) -> f64| {
            round_n(parts.iter().map(|p| p.bbox[i]).reduce(pick).unwrap_or(0.0), 1)
        };
        let bbox = [edge(0, f64::min), edge(1, f64::min), edge(2, f64::max), edge(3, f64::max)];
        for part in &parts {
            if let Some(at) = regions.iter().position(|r| r == part) {
                regions.remove(at);
            }
        }
        let at = regions.iter().position(|r| *r == caption).unwrap_or(regions.len());
        regions.insert(at, Region { label: "Figure", bbox, text: String::new() });
    }
}
