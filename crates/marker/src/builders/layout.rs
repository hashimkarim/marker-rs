use std::rc::Rc;

use pyext::pairwise_sum;

use crate::log;
use crate::ocr::{LayoutBox, LayoutResult, Models, is_vlm_mode};
use crate::providers::Provider;
use crate::schema::{Block, BlockType, Document, Polygon};
use crate::{Result, settings};

settings! {
    /// Finds the blocks of each page.
    LayoutBuilder {
        mode: String = "balanced".into(),
        disable_ocr: bool = false,
        force_layout_block: Option<String> = None,
        force_ocr: bool = false,
        ocr_full_page: bool = true,
        extract_images: bool = true,
        disable_image_extraction: bool = false,
        expand_block_types: Vec<BlockType> =
            vec![BlockType::Picture, BlockType::Figure, BlockType::ComplexRegion, BlockType::Diagram],
        max_expand_frac: f64 = 0.05,
    }
}

impl LayoutBuilder {
    fn disables_ocr(&self) -> bool {
        self.disable_ocr || self.mode == "no_ocr"
    }

    pub fn build(&self, document: &mut Document, provider: &dyn Provider, models: &Models) -> Result<()> {
        let force_ocr = self.force_ocr || is_vlm_mode(&self.mode);
        let empty = |document: &Document, i: usize| LayoutResult {
            size: document.pages[i].block.polygon.size(),
            ..LayoutResult::default()
        };
        let pages = 0..document.pages.len();
        let layouts = if let Some(label) = &self.force_layout_block {
            let whole = |i: usize| {
                let polygon = document.pages[i].block.polygon;
                LayoutResult {
                    boxes: vec![LayoutBox { polygon, label: label.clone(), count: 0, confidence: 1.0 }],
                    ..empty(document, i)
                }
            };
            pages.map(whole).collect()
        } else if force_ocr && self.ocr_full_page && !self.disables_ocr() {
            // Reading the whole page finds its blocks again.
            pages.map(|i| empty(document, i)).collect()
        } else if is_vlm_mode(&self.mode) {
            let images: Vec<_> = document.pages.iter().map(|p| Rc::clone(&p.lowres_image)).collect();
            models.surya_layout(&images)?
        } else {
            let is_read_whole = |i: &usize| {
                let has_text = !provider.page_lines(document.pages[*i].number()).is_empty();
                !has_text && self.ocr_full_page && !self.disables_ocr()
            };
            let (whole, rest): (Vec<usize>, Vec<usize>) = pages.partition(is_read_whole);
            let wants_images = self.extract_images && !self.disable_image_extraction;
            let detect_text = !self.disables_ocr() && (wants_images || self.mode == "balanced");
            let found = models.indra.detect_layout(document, &rest, provider, detect_text)?;
            let mut layouts: Vec<(usize, LayoutResult)> = rest.into_iter().zip(found).collect();
            layouts.extend(whole.into_iter().map(|i| (i, empty(document, i))));
            layouts.sort_by_key(|l| l.0);
            layouts.into_iter().map(|l| l.1).collect()
        };
        for (i, layout) in layouts.into_iter().enumerate() {
            add_blocks(document, i, layout);
        }
        self.expand_blocks(document);
        Ok(())
    }

    /// Grows pictures into the free space around them.
    fn expand_blocks(&self, document: &mut Document) {
        for page in &mut document.pages {
            let ids = page.structure().to_vec();
            let size = page.block.polygon.size();
            let boxes: Vec<[f64; 4]> = ids.iter().map(|id| page.block(*id).polygon.bbox()).collect();
            for (i, id) in ids.iter().enumerate().filter(|(_, id)| self.expand_block_types.contains(&id.kind)) {
                let most = self.max_expand_frac;
                let (mut x, mut y) = (most, most);
                let polygon = page.block(*id).polygon;
                if ids.len() > 1 {
                    let others = boxes.iter().enumerate().filter(|(j, _)| *j != i);
                    let gap = others.map(|(_, b)| gap(&boxes[i], b)).fold(f64::INFINITY, f64::min);
                    if gap <= 0.0 || !gap.is_finite() {
                        continue;
                    }
                    let share = |length: f64| if length > 0.0 { gap / length } else { 0.0 };
                    (x, y) = (most.min(share(polygon.width())), most.min(share(polygon.height())));
                }
                page.block_mut(*id).polygon = polygon.expand(x, y).fit_to(size);
            }
        }
    }
}

/// The distance between two boxes.
fn gap(a: &[f64; 4], b: &[f64; 4]) -> f64 {
    let dx = (b[0] - a[2]).max(a[0] - b[2]);
    let dy = (b[1] - a[3]).max(a[1] - b[3]);
    if dx > 0.0 && dy > 0.0 { dx.hypot(dy) } else { pairwise_sum(&[dx.max(0.0), dy.max(0.0)]) }
}

fn add_blocks(document: &mut Document, i: usize, layout: LayoutResult) {
    let page = &mut document.pages[i];
    if layout.error {
        log::warning(&format!("Layout inference failed for page {}; leaving page empty.", page.number()));
    }
    page.structure_mut();
    let size = page.block.polygon.size();
    for found in layout.boxes.iter().filter(|b| b.label != "BlankPage") {
        let kind = BlockType::from_layout_label(&found.label).or_else(|| found.label.parse().ok());
        let Some(kind) = kind else {
            let message = format!("Unknown layout label {} on page {}; skipping.", found.label, page.number());
            log::warning(&message);
            continue;
        };
        let polygon: Polygon = found.polygon.rescale(layout.size, size).fit_to(size);
        let mut block = Block::new(kind, polygon);
        let confidence = if found.confidence == 0.0 { 1.0 } else { found.confidence };
        block.top_k = vec![(kind, confidence)];
        block.layout_token_count = Some(found.count);
        let id = page.add(block);
        page.structure_mut().push(id);
    }
}
