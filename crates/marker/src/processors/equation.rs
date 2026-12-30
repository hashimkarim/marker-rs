use std::collections::HashSet;

use pyext::strip;
use soup::Soup;

use super::{Context, Processor};
use crate::ocr::{LayoutBox, LayoutResult, Reader, is_vlm_mode};
use crate::schema::{BlockId, BlockType, Document, Method, SpanFormat};
use crate::{Result, log, regex, settings};

settings! {
    /// Reads equations on pages that keep their own text, which cannot hold
    /// maths.
    EquationProcessor {
        block_types: Vec<BlockType> = vec![BlockType::Equation, BlockType::ChemicalBlock],
        equation_token_budget: usize = 8192,
        disable_ocr: bool = false,
        ocr_equations: bool = true,
        mode: String = "balanced".into(),
        ocr_backend: String = "auto".into(),
        /// Whether to read text with maths in it too; by default only
        /// Surya does, in balanced mode.
        ocr_inline_math: Option<bool> = None,
        inline_math_block_types: Vec<BlockType> = vec![
            BlockType::Text, BlockType::TextInlineMath, BlockType::Caption, BlockType::Footnote, BlockType::ListItem,
        ],
        inline_math_min_unicode_frac: f64 = 0.02,
        inline_math_doc_ratio: f64 = 0.3,
    }
}

impl Processor for EquationProcessor {
    fn name(&self) -> &'static str {
        "EquationProcessor"
    }

    fn run(&self, document: &mut Document, context: &Context) -> Result<()> {
        let disable_ocr = self.disable_ocr || self.mode == "no_ocr";
        if disable_ocr || !self.ocr_equations {
            return Ok(());
        }
        let reader = Reader::select(&self.mode, &self.ocr_backend);
        let reads_text = self.ocr_inline_math.unwrap_or(self.mode == "balanced" && reader == Reader::Surya);
        let with_maths = if reads_text { self.text_with_maths(document) } else { HashSet::new() };
        if self.block_types.is_empty() != self.inline_math_block_types.is_empty() && !document.pages.is_empty() {
            // One is Python's own tuple, the other a list from the config.
            return Err("block_types and inline_math_block_types can only be set together".into());
        }
        let kinds: Vec<BlockType> = self.block_types.iter().chain(&self.inline_math_block_types).copied().collect();
        let (mut images, mut layouts, mut targets) = (Vec::new(), Vec::new(), Vec::new());
        for (i, page) in document.pages.iter().enumerate() {
            let mut ids = document.page_contained(i, Some(&kinds));
            ids.retain(|id| {
                page.block(*id).html().is_none() && (self.block_types.contains(&id.kind) || with_maths.contains(id))
            });
            if ids.is_empty() {
                continue;
            }
            let image = document.page_image(page, true)?;
            let size = [image.w as f64, image.h as f64];
            let to_box = |id: &BlockId| {
                let block = page.block(*id);
                let polygon = block.polygon.rescale(page.block.polygon.size(), size).fit_to(size);
                let count = block.layout_token_count.filter(|c| *c > 0).unwrap_or(self.equation_token_budget);
                LayoutBox::of_block(id.kind, polygon, count)
            };
            layouts.push(LayoutResult { boxes: ids.iter().map(to_box).collect(), size, error: false });
            images.push(image);
            targets.push(ids);
        }
        if images.is_empty() {
            return Ok(());
        }
        let read = context.models.read(reader, &images, Some(&layouts), false, !is_vlm_mode(&self.mode), false)?;
        for (ids, page) in targets.into_iter().zip(read) {
            assert_eq!(ids.len(), page.blocks.len(), "one result per equation");
            for (id, read) in ids.into_iter().zip(page.blocks) {
                if read.error || read.html.is_empty() {
                    log::warning(&format!("Equation recognition failed for {id}"));
                    continue;
                }
                for child in document.contained(id, Some(&[BlockType::Line, BlockType::Span])) {
                    document.block_mut(child).removed = true;
                }
                let block = document.block_mut(id);
                block.structure = Some(Vec::new());
                let is_equation = id.kind == BlockType::Equation;
                block.html = Some(if is_equation { fix_latex(&read.html) } else { strip(&read.html).into() });
            }
        }
        Ok(())
    }
}

impl EquationProcessor {
    /// Text blocks with maths; all of a page's when many have some.
    fn text_with_maths(&self, document: &Document) -> HashSet<BlockId> {
        let mut out = HashSet::new();
        for (i, page) in document.pages.iter().enumerate() {
            if page.block.method != Some(Method::PdfText) {
                continue;
            }
            let mut ids = document.page_contained(i, Some(&self.inline_math_block_types));
            ids.retain(|id| page.block(*id).html().is_none());
            let found: Vec<BlockId> = ids.iter().filter(|id| self.has_maths(document, **id)).copied().collect();
            if !ids.is_empty() {
                let is_mathematical = found.len() as f64 / ids.len() as f64 > self.inline_math_doc_ratio;
                out.extend(if is_mathematical { ids } else { found });
            }
        }
        out
    }

    fn has_maths(&self, document: &Document, id: BlockId) -> bool {
        const FONTS: [&str; 9] = ["cmmi", "cmsy", "cmex", "msam", "msbm", "stix", "mathjax", "math", "symbol"];
        let mut text = String::new();
        for id in document.contained(id, Some(&[BlockType::Span])) {
            let Some(span) = &document.block(id).span else { continue };
            let font = span.font.to_lowercase();
            if FONTS.iter().any(|f| font.contains(f)) || span.has(SpanFormat::Math) {
                return true;
            }
            text += &span.text;
        }
        if strip(&text).is_empty() {
            return false;
        }
        let is_math = |c: &char| {
            matches!(c, '\u{370}'..='\u{3ff}' | '\u{2070}'..='\u{209f}' | '\u{2100}'..='\u{214f}'
                | '\u{2190}'..='\u{22ff}' | '\u{2a00}'..='\u{2aff}')
        };
        let count = text.chars().filter(is_math).count();
        count as f64 / pyext::len(&text) as f64 > self.inline_math_min_unicode_frac
    }
}

/// An equation's HTML as one display formula, or nothing without a formula.
pub fn fix_latex(html: &str) -> String {
    regex!(START, r#"^<math display="block">\\n([^a-zA-Z]|\z)"#);
    regex!(END, r"\\n</math>(\n?)\z");
    let mut soup = Soup::parse(strip(html));
    let Some(math) = soup.find(0, "math") else { return String::new() };
    for p in soup.find_all(0, &["p"]) {
        soup.unwrap(p);
    }
    soup.set_attr(math, "display", "block");
    let html = soup.html(0);
    let html = START.replace(&html, "<math display=\"block\">$1");
    let html = END.replace(&html, "</math>$1");
    ftfy::fix_text_unescaped(&html.replace("<br>", ""))
}
