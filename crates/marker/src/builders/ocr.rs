use std::sync::Arc;

use imgops::Rgb;
use pyext::strip;
use soup::Soup;

use super::has_non_latin_script;
use crate::ocr::{
    BlockResult, LayoutBox, LayoutResult, Models, PageResult, PageSource, Reader, has_repeat_loop, is_vlm_mode,
};
use crate::providers::Provider;
use crate::schema::{BlockId, BlockType, Document, Method, Page};
use crate::{Result, log, settings};

settings! {
    /// Reads the pages and blocks whose own text is missing or bad.
    OcrBuilder {
        ocr_full_page: bool = true,
        skip_ocr_blocks: Vec<BlockType> = vec![
            BlockType::Figure, BlockType::Picture, BlockType::Diagram, BlockType::Table, BlockType::Form,
            BlockType::TableOfContents,
        ],
        default_token_budget: usize = 8192,
        mode: String = "balanced".into(),
        ocr_backend: String = "auto".into(),
        /// Not in Marker: formulas are read by a model made for them where
        /// Indra reads whole pages.
        read_formulas: bool = false,
    }
}

/// What to read: images, the boxes on each, and the blocks they stand for.
#[derive(Default)]
struct Requests {
    images: Vec<Arc<Rgb>>,
    layouts: Vec<LayoutResult>,
    blocks: Vec<Vec<BlockId>>,
}

/// Whether HTML may hold maths that Indra read badly.
fn has_math(html: &str) -> bool {
    html.contains("<math")
        || html.contains(|c| {
            matches!(
                c,
                '∫' | '∑'
                    | '∏'
                    | '√'
                    | '≤'
                    | '≥'
                    | '≠'
                    | '±'
                    | '∞'
                    | '∂'
                    | '∇'
                    | '∈'
                    | '∉'
                    | '⊂'
                    | '⊆'
                    | '∪'
                    | '∩'
                    | '≈'
                    | '≡'
            )
        })
}

/// A model's HTML without debugging attributes and with every tag closed;
/// nothing when the model repeated itself.
pub fn clean_html(html: &str) -> String {
    if html.is_empty() {
        return String::new();
    }
    if has_repeat_loop(html) {
        log::warning("Dropping OCR block output due to repetition loop");
        return String::new();
    }
    let mut soup = Soup::parse(html);
    let tags: Vec<_> = soup.descendants(0).filter(|t| soup.name(*t).is_some()).collect();
    for tag in tags {
        soup.remove_attr(tag, "data-bbox");
        soup.remove_attr(tag, "data-label");
    }
    strip(&soup.html(0)).to_owned()
}

/// Gives a page the blocks of a result instead of its own.
fn replace_structure(page: &mut Page, read: PageResult, size: [f64; 2], method: Method, mark_math: bool) {
    let page_size = page.block.polygon.size();
    let mut structure = Vec::new();
    for BlockResult { polygon, label, html, skipped, error } in read.blocks {
        let Some(kind) = BlockType::from_layout_label(&label) else { continue };
        if error {
            log::warning(&format!("OCR failed for a {label} block on page {}", page.number()));
            continue;
        }
        let id = page.add_block(kind, polygon.rescale(size, page_size).fit_to(page_size));
        let block = page.block_mut(id);
        block.structure = Some(Vec::new());
        block.method = Some(method);
        if !skipped {
            let html = clean_html(&html);
            if !html.is_empty() {
                let is_math = matches!(kind, BlockType::Equation | BlockType::TextInlineMath) || has_math(&html);
                if mark_math && is_math {
                    block.method = Some(Method::Surya);
                }
                block.html = Some(html);
            }
        }
        structure.push(id);
    }
    for old in page.structure().to_vec() {
        page.block_mut(old).removed = true;
    }
    page.block.structure = Some(structure);
}

impl OcrBuilder {
    fn reader(&self) -> Reader {
        Reader::select(&self.mode, &self.ocr_backend)
    }

    fn reads_formulas(&self) -> bool {
        self.read_formulas && matches!(&*self.mode, "indra" | "fast")
    }

    fn is_pdf(provider: &dyn Provider) -> bool {
        provider.pdf().is_some() && provider.path().to_string_lossy().to_lowercase().ends_with(".pdf")
    }

    /// Whether Indra can convert the PDF itself instead of page images.
    pub fn reads_pdf_with_indra(&self, provider: &dyn Provider) -> bool {
        matches!(&*self.mode, "indra" | "fast")
            && self.ocr_full_page
            && self.reader() == Reader::Indra
            && Self::is_pdf(provider)
    }

    /// Whether Indra reads the pages of a balanced conversion that have good
    /// text.
    fn reads_text_with_indra(&self, provider: &dyn Provider) -> bool {
        self.mode == "balanced"
            && self.ocr_full_page
            && Self::is_pdf(provider)
            && !provider.pdf().is_some_and(|p| p.settings.force_ocr)
    }

    /// Converts pages from the PDF file with Indra.
    pub fn read_pdf(&self, document: &mut Document, provider: &dyn Provider, models: &Models) -> Result<()> {
        let is_balanced = self.mode == "balanced" && self.reader() == Reader::Surya;
        let is_target = |p: &&mut Page| !is_balanced || p.block.method == Some(Method::PdfText);
        let mut pages: Vec<&mut Page> = document.pages.iter_mut().filter(is_target).collect();
        if pages.is_empty() {
            return Ok(());
        }
        let numbers: Vec<usize> = pages.iter().map(|p| p.number()).collect();
        let force_ocr = provider.pdf().is_some_and(|p| p.settings.force_ocr);
        let read = models.indra.read_pdf(provider.path(), &numbers, force_ocr, self.reads_formulas())?;
        for (page, (read, source)) in pages.iter_mut().zip(read) {
            if is_balanced {
                let html = read.blocks.iter().map(|b| b.html.as_str()).collect::<Vec<_>>().join(" ");
                if source != PageSource::Text || has_non_latin_script(&html) {
                    page.block.method = Some(Method::Surya);
                    continue;
                }
            }
            let method = if source == PageSource::Image { Method::Surya } else { Method::PdfText };
            page.block.method = Some(method);
            let size = read.size.map(|v| v.max(1.0));
            replace_structure(page, read, size, method, is_balanced);
        }
        Ok(())
    }

    pub fn build(&self, document: &mut Document, provider: &dyn Provider, models: &Models) -> Result<()> {
        if self.reads_pdf_with_indra(provider) {
            return self.read_pdf(document, provider, models);
        }
        if self.reads_text_with_indra(provider) {
            self.read_pdf(document, provider, models)?;
        }
        let bad: Vec<usize> =
            (0..document.pages.len()).filter(|&i| document.pages[i].block.method == Some(Method::Surya)).collect();
        if !bad.is_empty() {
            let requests = self.requests(document, &bad, |_| true)?;
            if self.ocr_full_page {
                // The boxes are for pages that cannot be read whole. Without
                // any, the model finds its own.
                let has_boxes = requests.layouts.iter().any(|l| !l.boxes.is_empty());
                let layouts = has_boxes.then_some(&requests.layouts[..]);
                let read = models.read(
                    self.reader(),
                    &requests.images,
                    layouts,
                    true,
                    !is_vlm_mode(&self.mode),
                    self.reads_formulas(),
                )?;
                for ((&i, image), read) in bad.iter().zip(&requests.images).zip(read) {
                    let size = [image.w as f64, image.h as f64];
                    replace_structure(&mut document.pages[i], read, size, Method::Surya, false);
                }
            } else {
                let read =
                    models.read(self.reader(), &requests.images, Some(&requests.layouts), false, false, false)?;
                apply_html(document, read, &requests.blocks, false);
            }
        }
        self.read_flagged_blocks(document, models)
    }

    /// Reads single blocks with bad text on pages that are otherwise good.
    fn read_flagged_blocks(&self, document: &mut Document, models: &Models) -> Result<()> {
        let is_flagged = |id: &BlockId, document: &Document| document.block(*id).method == Some(Method::Surya);
        let has_flagged = |page: &Page| {
            page.block.method == Some(Method::PdfText)
                && page
                    .structure()
                    .iter()
                    .any(|id| is_flagged(id, document) && !self.skip_ocr_blocks.contains(&id.kind))
        };
        let pages: Vec<usize> = (0..document.pages.len()).filter(|&i| has_flagged(&document.pages[i])).collect();
        if pages.is_empty() {
            return Ok(());
        }
        let requests = self.requests(document, &pages, |id| is_flagged(id, document))?;
        let has_html = |id: &BlockId| document.block(*id).html().is_some();
        let read = match models.read(self.reader(), &requests.images, Some(&requests.layouts), false, false, false) {
            Err(e) if e.is::<crate::ocr::SpawnError>() => {
                if requests.blocks.iter().flatten().all(has_html) {
                    return Ok(());
                }
                models.read(Reader::Indra, &requests.images, Some(&requests.layouts), false, false, false)?
            }
            read => read?,
        };
        apply_html(document, read, &requests.blocks, true);
        Ok(())
    }

    fn requests(&self, document: &Document, pages: &[usize], wanted: impl Fn(&BlockId) -> bool) -> Result<Requests> {
        let mut out = Requests::default();
        for &i in pages {
            let page = &document.pages[i];
            let image = document.page_image(page, true)?;
            let size = [image.w as f64, image.h as f64];
            let ids: Vec<BlockId> = page
                .structure()
                .iter()
                .filter(|id| !self.skip_ocr_blocks.contains(&id.kind) && wanted(id))
                .copied()
                .collect();
            let to_box = |id: &BlockId| {
                let block = page.block(*id);
                let polygon = block.polygon.rescale(page.block.polygon.size(), size).fit_to(size);
                let count = block.layout_token_count.filter(|c| *c > 0).unwrap_or(self.default_token_budget);
                LayoutBox::of_block(id.kind, polygon, count)
            };
            out.layouts.push(LayoutResult { boxes: ids.iter().map(to_box).collect(), size, error: false });
            out.images.push(image);
            out.blocks.push(ids);
        }
        Ok(out)
    }
}

/// Gives blocks the HTML that was read for them.
fn apply_html(document: &mut Document, read: Vec<PageResult>, blocks: &[Vec<BlockId>], clear_lines: bool) {
    for (ids, page) in blocks.iter().zip(read) {
        assert_eq!(ids.len(), page.blocks.len(), "one result per box");
        for (id, read) in ids.iter().zip(page.blocks) {
            if read.error {
                log::warning(&format!("OCR failed for block {id}"));
                continue;
            }
            let html = if read.skipped { String::new() } else { clean_html(&read.html) };
            if html.is_empty() {
                continue;
            }
            if clear_lines {
                for line in document.contained(*id, Some(&[BlockType::Line])) {
                    document.block_mut(line).removed = true;
                }
            }
            let block = document.block_mut(*id);
            block.html = Some(html);
            block.structure = Some(Vec::new());
            block.method = Some(Method::Surya);
        }
    }
}
