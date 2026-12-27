//! Short processors that work on single blocks or their order.

use std::collections::HashMap;

use imgops::{Gray, rgb_to_gray};
use pyext::{is_alnum, rstrip, strip};

use super::simple_processor;
use crate::schema::{Block, BlockId, BlockType, Document, Source, TocItem};
use crate::{Result, log, settings};

settings! {
    /// Changes the type of blocks that the layout model was unsure about.
    BlockRelabelProcessor {
        block_relabel_str: String = String::new(),
    }
}

settings! {
    /// Removes blank pages that were taken for a picture.
    BlankPageProcessor {
        full_page_block_intersection_threshold: f64 = 0.8,
        filter_blank_pages: bool = false,
    }
}

settings! {
    /// Sets code in lines with the spaces that its place on the page implies.
    CodeProcessor {
        block_types: Vec<BlockType> = vec![BlockType::Code],
    }
}

settings! {
    /// Moves footnotes and page footers to the end of their page.
    FootnoteProcessor {
        block_types: Vec<BlockType> = vec![BlockType::Footnote],
    }
}

settings! {
    /// Moves page headers to the start of their page.
    PageHeaderProcessor {
        block_types: Vec<BlockType> = vec![BlockType::PageHeader],
    }
}

settings! {
    /// Collects the headings.
    DocumentTocProcessor {
        block_types: Vec<BlockType> = vec![BlockType::SectionHeader],
    }
}

/// Adds the anchors that links point to.
#[derive(Default)]
pub struct ReferenceProcessor;

simple_processor!(BlockRelabelProcessor, "BlockRelabelProcessor");
simple_processor!(BlankPageProcessor, "BlankPageProcessor");
simple_processor!(CodeProcessor, "CodeProcessor");
simple_processor!(FootnoteProcessor, "FootnoteProcessor");
simple_processor!(PageHeaderProcessor, "PageHeaderProcessor");
simple_processor!(DocumentTocProcessor, "DocumentTOCProcessor");
simple_processor!(ReferenceProcessor, "ReferenceProcessor");

impl BlockRelabelProcessor {
    /// Reads `Table:Picture:0.85,Form:Picture:0.9`.
    fn rules(&self) -> HashMap<BlockType, (f64, BlockType)> {
        let parse = |rule: &str| -> Result<(BlockType, (f64, BlockType))> {
            let parts: Vec<&str> = rule.split(':').collect();
            let [from, to, confidence] = parts[..] else {
                return Err(format!("Expected 3 parts, got {}", parts.len()).into());
            };
            Ok((from.parse()?, (strip(confidence).parse()?, to.parse()?)))
        };
        let mut out = HashMap::new();
        for (i, rule) in self.block_relabel_str.split(',').map(strip).enumerate().filter(|r| !r.1.is_empty()) {
            match parse(rule) {
                Ok((from, to)) => drop(out.insert(from, to)),
                Err(e) => log::warning(&format!(
                    "Failed to parse relabel rule '{rule}' at index {i}: {e}. Expected format is <original_label>:<new_label>:<confidence_threshold>"
                )),
            }
        }
        out
    }

    fn process(&self, document: &mut Document) -> Result<()> {
        let rules = self.rules();
        for page in &mut document.pages {
            for id in page.structure_ids() {
                let Some(&(threshold, kind)) = rules.get(&id.kind) else { continue };
                let old = page.block(id);
                let confidence = old.top_k.iter().find(|k| k.0 == id.kind).map_or(0.0, |k| k.1);
                if confidence > threshold {
                    continue;
                }
                let mut new = Block::new(kind, old.polygon);
                new.structure = old.structure.clone();
                new.method = old.method;
                new.source = Source::Heuristics;
                new.top_k = old.top_k.clone();
                new.metadata = old.metadata.clone();
                page.replace_block(id, new);
            }
        }
        Ok(())
    }
}

impl BlankPageProcessor {
    fn process(&self, document: &mut Document) -> Result<()> {
        if !self.filter_blank_pages {
            return Ok(());
        }
        for i in 0..document.pages.len() {
            let page = &document.pages[i];
            let [id] = page.structure_ids()[..] else { continue };
            let covered = page.block.polygon.intersection_pct(&page.block(id).polygon);
            let is_picture = matches!(id.kind, BlockType::Picture | BlockType::Figure | BlockType::Table);
            if !is_picture || covered <= self.full_page_block_intersection_threshold {
                continue;
            }
            let image = document.block_image(id, false, [0.0; 2])?;
            if imgops::is_blank(&Gray::from_vec(image.w, image.h, rgb_to_gray(image.data.as_flattened()))) {
                let page = &mut document.pages[i];
                page.block.remove_from_structure(&[id]);
                page.block_mut(id).removed = true;
            }
        }
        Ok(())
    }
}

impl CodeProcessor {
    fn process(&self, document: &mut Document) -> Result<()> {
        for id in document.all_contained(Some(&self.block_types)) {
            if document.block(id).html().is_none() {
                document.block_mut(id).code = Some(code_text(document, id));
            }
        }
        Ok(())
    }
}

fn code_text(document: &Document, id: BlockId) -> String {
    let lines: Vec<([f64; 4], String)> = document
        .contained(id, Some(&[BlockType::Line]))
        .into_iter()
        .map(|l| (document.block(l).polygon.bbox(), document.raw_text(l)))
        .collect();
    let left = lines.iter().map(|l| l.0[0]).fold(9999.0, f64::min);
    let width = lines.iter().fold(0.0, |a, (b, _)| a + (b[2] - b[0]));
    let chars: usize = lines.iter().map(|l| pyext::len(&l.1)).sum();
    let char_width = width / chars.max(1) as f64;
    let mut out = String::new();
    for (bbox, text) in &lines {
        if out.ends_with('\n') && char_width != 0.0 {
            out.extend(std::iter::repeat_n(' ', ((bbox[0] - left) / char_width) as usize));
        }
        out += text;
    }
    rstrip(&out).to_owned()
}

impl FootnoteProcessor {
    fn process(&self, document: &mut Document) -> Result<()> {
        for i in 0..document.pages.len() {
            for id in document.page_contained(i, Some(&[BlockType::Footnote, BlockType::PageFooter])) {
                let structure = document.pages[i].structure_mut();
                if let Some(at) = structure.iter().position(|s| *s == id) {
                    structure.remove(at);
                    structure.push(id);
                }
            }
            for id in document.page_contained(i, Some(&self.block_types)) {
                let Some(&span) = document.contained(id, Some(&[BlockType::Span])).first() else { continue };
                if let Some(span) = &mut document.block_mut(span).span
                    && span.text.starts_with(|c: char| c.is_ascii_digit() || !is_alnum(c) && c != '_')
                {
                    span.has_superscript = true;
                }
            }
        }
        Ok(())
    }
}

impl PageHeaderProcessor {
    fn process(&self, document: &mut Document) -> Result<()> {
        for i in 0..document.pages.len() {
            let headers = document.page_contained(i, Some(&self.block_types));
            let page = &mut document.pages[i];
            page.block.remove_from_structure(&headers);
            page.structure_mut().splice(..0, headers);
        }
        Ok(())
    }
}

impl DocumentTocProcessor {
    fn process(&self, document: &mut Document) -> Result<()> {
        let headings = document.all_contained(Some(&self.block_types)).into_iter();
        let toc = headings.map(|id| {
            let block = document.block(id);
            TocItem {
                title: strip(&document.raw_text(id)).to_owned(),
                heading_level: block.heading_level,
                page: id.page,
                polygon: block.polygon,
            }
        });
        document.table_of_contents = Some(toc.collect());
        Ok(())
    }
}

impl ReferenceProcessor {
    fn process(&self, document: &mut Document) -> Result<()> {
        for page in &mut document.pages {
            let mut blocks: Vec<BlockId> = Vec::new();
            for id in page.structure() {
                match id.kind {
                    BlockType::ListGroup | BlockType::FigureGroup | BlockType::TableGroup => {
                        blocks.extend(page.block(*id).structure())
                    }
                    _ => blocks.push(*id),
                }
            }
            blocks.retain(|id| !page.block(*id).ignore_for_output);
            let starts: Vec<_> = blocks.iter().map(|id| (page.block(*id).polygon, *id)).collect();
            for reference in page.refs.clone() {
                let [x, y] = reference.coord[..] else { return Err("a link target needs two coordinates".into()) };
                let distance = |bbox: [f64; 4]| {
                    let (dx, dy) = (bbox[0] - x, bbox[1] - y);
                    (dx * dx + dy * dy).sqrt()
                };
                let nearest = starts
                    .iter()
                    .map(|(polygon, id)| (distance(polygon.bbox()), polygon, *id))
                    .reduce(|a, b| if b.0 < a.0 { b } else { a });
                let Some((_, polygon, id)) = nearest else { break };
                let mut anchor = Block::new(BlockType::Reference, *polygon);
                anchor.reference = reference.anchor();
                let anchor = page.add(anchor);
                page.block_mut(id).structure.get_or_insert_default().insert(0, anchor);
            }
        }
        Ok(())
    }
}
