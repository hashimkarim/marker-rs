use super::simple_processor;
use crate::schema::{BlockType, Document};
use crate::{Result, settings};

settings! {
    /// Marks indented paragraphs as quotations.
    BlockquoteProcessor {
        block_types: Vec<BlockType> = vec![BlockType::Text, BlockType::TextInlineMath],
        min_x_indent: f64 = 0.1,
        x_start_tolerance: f64 = 0.01,
        x_end_tolerance: f64 = 0.01,
    }
}

simple_processor!(BlockquoteProcessor, "BlockquoteProcessor");

impl BlockquoteProcessor {
    fn process(&self, document: &mut Document) -> Result<()> {
        for id in document.all_contained(Some(&self.block_types)) {
            let page = document.page_mut(id.page);
            let block = page.block(id);
            if block.structure().len() < 2 {
                continue;
            }
            let Some(next) = page.next_block(Some(id), &[]) else { continue };
            let after = page.block(next);
            if !self.block_types.contains(&next.kind) || after.structure.is_none() || after.ignore_for_output {
                continue;
            }
            let (a, b, width) = (block.polygon.bbox(), after.polygon.bbox(), block.polygon.width());
            let is_aligned = (b[2] - a[2]).abs() < self.x_end_tolerance * width
                && (b[0] - a[0]).abs() < self.x_start_tolerance * width;
            let is_indented = b[0] > a[0] + self.min_x_indent * width && b[1] > a[3];
            let (quoted, level, lines) = (block.blockquote, block.blockquote_level, after.structure().len());
            let after = page.block_mut(next);
            if quoted {
                after.blockquote = is_aligned || is_indented;
                after.blockquote_level = level + usize::from(is_indented);
            } else if lines >= 2 && is_indented {
                after.blockquote = true;
                after.blockquote_level = 1;
            }
        }
        Ok(())
    }
}
