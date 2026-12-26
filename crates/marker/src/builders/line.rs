use std::collections::{HashMap, HashSet};

use imgops::{Gray, rgb_to_gray};
use pyext::strip;

use super::{has_non_latin_script, score_text_garble};
use crate::ocr::is_vlm_mode;
use crate::providers::Provider;
use crate::schema::{BlockId, BlockType, Document, Method, Page, ProviderLine};
use crate::util::intersection_area;
use crate::{Result, settings};

settings! {
    /// Decides for each page whether its own text is good, and gives that
    /// text to the blocks.
    LineBuilder {
        layout_coverage_min_lines: usize = 1,
        layout_coverage_threshold: f64 = 0.25,
        provider_line_provider_line_min_overlap_pct: f64 = 0.1,
        overlap_line_fraction_threshold: f64 = 0.5,
        excluded_for_coverage: Vec<BlockType> = vec![
            BlockType::Figure, BlockType::Picture, BlockType::Diagram, BlockType::Table, BlockType::FigureGroup,
            BlockType::TableGroup, BlockType::PictureGroup,
        ],
        disable_ocr: bool = false,
        keep_chars: bool = false,
        use_pdftext_reading_order: bool = false,
        mode: String = "balanced".into(),
        block_ocr_promote_fraction: f64 = 0.5,
        min_ocr_block_area_fraction: f64 = 0.01,
        empty_block_contained_threshold: f64 = 0.75,
        min_garbled_text_chars: usize = 50,
        block_garbled_check_min_page_score: f64 = 0.05,
        block_ocr_skip_types: Vec<BlockType> = vec![
            BlockType::Picture, BlockType::Figure, BlockType::Diagram, BlockType::Table, BlockType::Form,
            BlockType::TableOfContents, BlockType::Equation, BlockType::ChemicalBlock, BlockType::PageHeader,
            BlockType::PageFooter,
        ],
    }
}

/// A page's image in grey, to look for ink on.
struct Paper {
    gray: Gray,
}

impl Paper {
    fn of(page: &Page) -> Self {
        let image = page.lowres();
        Paper { gray: Gray::from_vec(image.w, image.h, rgb_to_gray(image.data.as_flattened())) }
    }

    /// `is_blank_bbox` for a block of the page.
    fn is_blank(&self, page: &Page, block: &crate::schema::Block) -> bool {
        let size = [self.gray.w as f64, self.gray.h as f64];
        let bbox = block.polygon.rescale(page.block.polygon.size(), size).fit_to(size).bbox();
        let [x0, y0, x1, y1] = bbox.map(|v| v as usize);
        x1 <= x0 || y1 <= y0 || imgops::is_blank(&self.gray.crop(x0, y0, x1, y1))
    }
}

/// The words of a page's lines.
fn page_text(lines: &[ProviderLine]) -> String {
    let line = |l: &ProviderLine| {
        l.spans.iter().filter_map(|s| s.span.as_ref()).map(|s| s.text.as_str()).collect::<Vec<_>>().join(" ")
    };
    lines.iter().map(line).collect::<Vec<_>>().join("\n")
}

impl LineBuilder {
    fn disables_ocr(&self) -> bool {
        self.disable_ocr || self.mode == "no_ocr"
    }

    pub fn build(&self, document: &mut Document, provider: &dyn Provider) -> Result<()> {
        let scores = self.choose_methods(document, provider)?;
        let input: Vec<(&Page, &[ProviderLine])> =
            document.pages.iter().map(|p| (p, provider.page_lines(p.number()))).collect();
        let visible = |i: usize| {
            let (page, lines) = input[i];
            if page.block.method != Some(Method::PdfText) || lines.is_empty() {
                return None;
            }
            // Lines without ink are invisible text, or have a wrong box.
            let paper = Paper::of(page);
            let mut visible: Vec<ProviderLine> =
                lines.iter().filter(|l| !paper.is_blank(page, &l.line)).cloned().collect();
            visible.iter_mut().for_each(|l| l.line.method = Some(Method::PdfText));
            Some(visible)
        };
        let visible = cores::each(input.len(), 2, |_| Ok::<_, crate::Error>(()), |(), i| Ok(visible(i)))?;
        for (page, visible) in document.pages.iter_mut().zip(visible) {
            if let Some(visible) = visible {
                page.merge_blocks(visible, Method::PdfText, self.keep_chars);
            }
        }
        if self.use_pdftext_reading_order {
            order_by_text(document);
        }
        if !self.disables_ocr() {
            self.flag_bad_blocks(document, &scores);
        }
        Ok(())
    }

    /// Sets how each page is read; returns how garbled each page's text is.
    fn choose_methods(&self, document: &mut Document, provider: &dyn Provider) -> Result<Vec<f64>> {
        let disable_ocr = self.disables_ocr();
        if is_vlm_mode(&self.mode) && !disable_ocr {
            for page in &mut document.pages {
                page.ocr_errors_detected = true;
                page.block.method = Some(Method::Surya);
            }
            return Ok(vec![1.0; document.pages.len()]);
        }
        if disable_ocr {
            document.pages.iter_mut().for_each(|p| p.block.method = Some(Method::PdfText));
            return Ok(vec![0.0; document.pages.len()]);
        }
        let mut distrusted = HashSet::new();
        // A PDF that PDFium cannot read here is left to the other checks.
        let _ = self.distrust(document, provider, &mut distrusted);
        let mut scores = Vec::new();
        for page in &mut document.pages {
            let lines = provider.page_lines(page.number());
            let score = score_text_garble(&page_text(lines));
            scores.push(score);
            page.ocr_errors_detected = score >= 0.5 || distrusted.contains(&page.number());
            let is_good = !lines.is_empty()
                && !page.ocr_errors_detected
                && self.is_covered(page, lines)
                && self.is_apart(page, lines);
            page.block.method = Some(if is_good { Method::PdfText } else { Method::Surya });
        }
        Ok(scores)
    }

    /// Finds the pages whose text is not what they show.
    fn distrust(&self, document: &Document, provider: &dyn Provider, bad: &mut HashSet<usize>) -> Result<()> {
        let path = provider.path();
        if !path.to_string_lossy().to_lowercase().ends_with(".pdf") {
            return Ok(());
        }
        let doc = pdfium::Lib::shared()?.open(path, None)?;
        for page in &document.pages {
            let lines = provider.page_lines(page.number());
            if lines.is_empty() {
                continue;
            }
            if self.mode == "balanced" && has_non_latin_script(&page_text(lines))
                || !indra::has_good_text(&doc.page(page.number())?)?
            {
                bad.insert(page.number());
            }
        }
        Ok(())
    }

    /// Whether the lines are on the page and do not lie over each other, as
    /// those of a second text layer do.
    fn is_apart(&self, page: &Page, lines: &[ProviderLine]) -> bool {
        let boxes: Vec<[f64; 4]> = lines.iter().map(|l| l.line.polygon.bbox()).collect();
        let limit = page.block.polygon.expand(5.0, 5.0).bbox();
        if boxes.iter().any(|b| b[0] < limit[0] || b[1] < limit[1] || b[2] > limit[2] || b[3] > limit[3]) {
            return false;
        }
        let crowded = |a: &&[f64; 4]| {
            let area = ((a[2] - a[0]) * (a[3] - a[1])).max(1.0) as f32 as f64;
            let share =
                |b: &&[f64; 4]| intersection_area(a, b) / area > self.provider_line_provider_line_min_overlap_pct;
            boxes.iter().filter(share).count() > 2
        };
        let count = boxes.iter().filter(crowded).count();
        count as f64 / lines.len() as f64 <= self.overlap_line_fraction_threshold
    }

    /// Whether the lines are where the layout has text.
    fn is_covered(&self, page: &Page, lines: &[ProviderLine]) -> bool {
        let blocks: Vec<_> =
            page.structure_blocks().filter(|b| !self.excluded_for_coverage.contains(&b.kind())).collect();
        if blocks.is_empty() {
            return true;
        }
        let boxes: Vec<[f64; 4]> = lines.iter().map(|l| l.line.polygon.bbox()).collect();
        let is_covered = |b: &[f64; 4]| {
            boxes.iter().filter(|l| intersection_area(b, l) > 0.0).count() >= self.layout_coverage_min_lines
        };
        let covered = blocks.iter().filter(|b| is_covered(&b.polygon.bbox())).count();
        if covered as f64 / blocks.len() as f64 >= self.layout_coverage_threshold {
            return true;
        }
        // One block of text over the whole page can be the layout of a blank page.
        let is_whole = blocks[0].polygon.intersection_pct(&page.block.polygon) > 0.8;
        blocks.len() == 1 && blocks[0].kind() == BlockType::Text && is_whole
    }

    /// Marks single blocks with missing or garbled text for OCR, and pages
    /// with too many of them.
    fn flag_bad_blocks(&self, document: &mut Document, scores: &[f64]) {
        for (i, score) in scores.iter().enumerate() {
            let page = &document.pages[i];
            if page.block.method != Some(Method::PdfText) {
                continue;
            }
            let texts: HashMap<BlockId, String> =
                page.structure().iter().map(|id| (*id, strip(&document.raw_text(*id)).to_owned())).collect();
            let blocks: Vec<BlockId> =
                page.structure().iter().filter(|id| !self.block_ocr_skip_types.contains(&id.kind)).copied().collect();
            if blocks.is_empty() {
                continue;
            }
            let least_area = self.min_ocr_block_area_fraction * page.block.polygon.area();
            let mut paper = None;
            let mut is_bad = |id: &&BlockId| {
                let block = page.block(**id);
                let text = &texts[id];
                if !text.is_empty() {
                    return *score >= self.block_garbled_check_min_page_score
                        && pyext::len(text) >= self.min_garbled_text_chars
                        && score_text_garble(text) >= 0.5;
                }
                // Usually a neighbour has the text; read only what is large,
                // not covered by another block, and not blank.
                let is_inside = |other: &BlockId| {
                    other != *id
                        && !texts[other].is_empty()
                        && block.polygon.intersection_pct(&page.block(*other).polygon)
                            >= self.empty_block_contained_threshold
                };
                block.polygon.area() >= least_area
                    && !page.structure().iter().any(is_inside)
                    && !paper.get_or_insert_with(|| Paper::of(page)).is_blank(page, block)
            };
            let bad: Vec<BlockId> = blocks.iter().filter(&mut is_bad).copied().collect();
            let most = if self.mode == "balanced" { 0.0 } else { self.block_ocr_promote_fraction };
            let read_whole = |bad: usize| bad as f64 / blocks.len() as f64 > most;
            let page = &mut document.pages[i];
            bad.iter().for_each(|id| page.block_mut(*id).method = Some(Method::Surya));
            let count = blocks.iter().filter(|id| page.block(**id).method == Some(Method::Surya)).count();
            if read_whole(count) {
                page.block.method = Some(Method::Surya);
            }
        }
    }
}

/// Orders the blocks by the place of their text in the PDF. A block without
/// text stays after the block it followed.
fn order_by_text(document: &mut Document) {
    for i in 0..document.pages.len() {
        if document.pages[i].block.method != Some(Method::PdfText) {
            continue;
        }
        let first = |id: BlockId| {
            let spans = document.contained(id, Some(&[BlockType::Span]));
            spans.iter().filter_map(|s| document.block(*s).span.as_ref()).map(|s| s.minimum_position as i64).min()
        };
        let mut last = -1;
        let mut order: Vec<(i64, BlockId)> = Vec::new();
        for id in document.pages[i].structure() {
            last = first(*id).unwrap_or(last);
            order.push((last, *id));
        }
        order.sort_by_key(|o| o.0);
        *document.pages[i].structure_mut() = order.into_iter().map(|o| o.1).collect();
    }
}
