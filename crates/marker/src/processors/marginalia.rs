use pyext::strip;

use super::simple_processor;
use crate::schema::{Block, BlockType, Document, Method};
use crate::{Result, settings};

settings! {
    /// Hides running heads and feet that the layout model took for text:
    /// short blocks in small type, at the edge, beyond all other text.
    MarginaliaProcessor {
        header_zone: f64 = 0.08,
        footer_zone: f64 = 0.13,
        max_height_frac: f64 = 0.035,
        max_chars: i64 = 150,
        keep_pageheader_in_output: bool = false,
        keep_pagefooter_in_output: bool = false,
    }
}

simple_processor!(MarginaliaProcessor, "MarginaliaProcessor");

impl MarginaliaProcessor {
    fn process(&self, document: &mut Document) -> Result<()> {
        use BlockType::*;
        for i in 0..document.pages.len() {
            let page = &document.pages[i];
            if page.block.method == Some(Method::Surya) {
                continue;
            }
            let height = Some(page.block.polygon.height()).filter(|h| *h != 0.0).unwrap_or(1.0);
            let span = |b: &Block| {
                let bbox = b.polygon.bbox();
                (bbox[1] / height, bbox[3] / height)
            };
            let kinds = [Text, SectionHeader, Caption, ListGroup, TextInlineMath];
            let blocks: Vec<_> = page
                .structure_blocks()
                .filter(|b| kinds.contains(&b.kind()) && !b.ignore_for_output)
                .map(|b| (b.id, span(b)))
                .collect();
            let footer = 1.0 - self.footer_zone;
            let body = || blocks.iter().map(|b| b.1).filter(|(y0, y1)| *y1 > self.header_zone && *y0 < footer);
            if blocks.len() < 2 || body().next().is_none() {
                continue;
            }
            let top = body().map(|b| b.0).fold(f64::INFINITY, f64::min);
            let bottom = body().map(|b| b.1).fold(f64::NEG_INFINITY, f64::max);
            for (id, (y0, y1)) in blocks {
                if !matches!(id.kind, Text | SectionHeader | Caption) || y1 - y0 > self.max_height_frac {
                    continue;
                }
                let length = pyext::len(strip(&document.raw_text(id)));
                if length == 0 || length as i64 > self.max_chars {
                    continue;
                }
                let is_header = y1 <= self.header_zone && y1 <= top && !self.keep_pageheader_in_output;
                let is_footer = y0 >= footer && y0 >= bottom && !self.keep_pagefooter_in_output;
                if is_header || is_footer {
                    document.block_mut(id).ignore_for_output = true;
                }
            }
        }
        Ok(())
    }
}
