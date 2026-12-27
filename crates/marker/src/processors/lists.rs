use super::simple_processor;
use crate::schema::{BlockId, BlockType, Document, Page};
use crate::{Result, settings};

settings! {
    /// Joins lists across columns and pages, and nests indented items.
    ListProcessor {
        block_types: Vec<BlockType> = vec![BlockType::ListGroup],
        ignored_block_types: Vec<BlockType> = vec![BlockType::PageHeader, BlockType::PageFooter],
        min_x_indent: f64 = 0.01,
    }
}

simple_processor!(ListProcessor, "ListProcessor");

/// Whether a block starts in the top left quarter of its page.
pub(super) fn is_in_first_quadrant(document: &Document, id: BlockId) -> bool {
    let bbox = document.block(id).polygon.bbox();
    let [w, h] = document.page(id.page).block.polygon.size();
    bbox[0] < (w / 2.0).floor() && bbox[1] < (h / 2.0).floor()
}

/// The items below `list` that are items and not lines.
fn items(page: &Page, list: BlockId) -> Vec<BlockId> {
    page.block(list).structure().iter().filter(|id| id.kind == BlockType::ListItem).copied().collect()
}

impl ListProcessor {
    fn process(&self, document: &mut Document) -> Result<()> {
        for id in document.all_contained(Some(&self.block_types)) {
            let Some(next) = document.next_block(id, &self.ignored_block_types) else { continue };
            let after = document.block(next);
            if !self.block_types.contains(&next.kind) || after.structure.is_none() || after.ignore_for_output {
                continue;
            }
            let continues = if next.page == id.page {
                after.polygon.bbox()[1] <= document.block(id).polygon.bbox()[3]
            } else {
                is_in_first_quadrant(document, next)
            };
            document.block_mut(id).has_continuation = continues;
        }
        for id in document.all_contained(Some(&self.block_types)) {
            if !document.block(id).ignore_for_output {
                self.indent(document.page_mut(id.page), id);
            }
        }
        Ok(())
    }

    fn indent(&self, page: &mut Page, list: BlockId) {
        let step = self.min_x_indent * page.block.polygon.width();
        let mut stack: Vec<BlockId> = Vec::new();
        for id in items(page, list) {
            let bbox = page.block(id).polygon.bbox();
            let left_of = |other: &BlockId| page.block(*other).polygon.bbox()[0];
            while stack.last().is_some_and(|s| bbox[0] <= left_of(s) + step) {
                stack.pop();
            }
            if let Some(parent) = stack.last().map(|s| page.block(*s))
                && bbox[1] > parent.polygon.bbox()[1]
            {
                let deeper = bbox[0] > parent.polygon.bbox()[0] + step;
                page.block_mut(id).list_indent_level = parent.list_indent_level + usize::from(deeper);
            }
            let block = page.block(list);
            let next = block.structure_index(id).and_then(|i| block.structure().get(i + 1)).copied();
            match next.filter(|n| n.kind == BlockType::ListItem && page.block(*n).polygon.bbox()[0] > bbox[2]) {
                // A new column.
                Some(next) => stack = vec![next],
                None => stack.push(id),
            }
        }
        let mut stack: Vec<BlockId> = Vec::new();
        for id in items(page, list) {
            let level = page.block(id).list_indent_level;
            while stack.last().is_some_and(|s| level <= page.block(*s).list_indent_level) {
                stack.pop();
            }
            if let Some(&parent) = stack.last() {
                let polygon = page.block(id).polygon;
                let parent = page.block_mut(parent);
                parent.add_structure(id);
                parent.polygon = parent.polygon.merge([&polygon]);
                page.block_mut(list).remove_from_structure(&[id]);
            }
            stack.push(id);
        }
    }
}
