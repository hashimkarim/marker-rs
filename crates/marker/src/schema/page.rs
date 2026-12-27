use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use imgops::Rgb;

use super::{Block, BlockId, BlockMetadata, BlockType, Method, Polygon, Source};
use crate::util::intersection_area;

/// Lines further than this from every block get a block of their own.
const MAXIMUM_ASSIGNMENT_DISTANCE: f64 = 20.0;

/// A line of the document's own text, before it joins a block.
#[derive(Clone, Debug)]
pub struct ProviderLine {
    pub line: Block,
    pub spans: Vec<Block>,
    /// The characters of each span, when they are kept.
    pub chars: Vec<Vec<Block>>,
}

impl ProviderLine {
    pub fn raw_text(&self) -> String {
        self.spans.iter().filter_map(|s| s.span.as_ref()).map(|s| s.text.as_str()).collect()
    }
}

/// A page and every block on it.
#[derive(Clone, Debug)]
pub struct Page {
    /// The page as a block: its outline, its structure, how it was read.
    pub block: Block,
    /// Every block ever added, also those that were replaced; a block's
    /// number is its position here.
    pub children: Vec<Block>,
    pub refs: Vec<pdftext::Reference>,
    pub ocr_errors_detected: bool,
    /// The page as the text extractor saw it, for reading table cells.
    pub pdftext_page: Option<Arc<pdftext::Page>>,
    /// Rendered when first needed, like the next.
    pub lowres_image: OnceLock<Arc<Rgb>>,
    pub highres_image: OnceLock<Arc<Rgb>>,
}

impl Page {
    pub fn new(page: usize, polygon: Polygon) -> Self {
        let mut block = Block::new(BlockType::Page, polygon);
        block.id.page = page;
        Page {
            block,
            children: Vec::new(),
            refs: Vec::new(),
            ocr_errors_detected: false,
            pdftext_page: None,
            lowres_image: OnceLock::new(),
            highres_image: OnceLock::new(),
        }
    }

    /// The image to find the layout on, which `DocumentBuilder` rendered.
    pub fn lowres(&self) -> &Rgb {
        self.lowres_image.get().expect("the layout is found on pages with an image")
    }

    /// The page number in the source document.
    pub fn number(&self) -> usize {
        self.block.id.page
    }

    /// The page's own id, which counts the blocks added so far.
    pub fn id(&self) -> BlockId {
        BlockId { block: self.children.len().checked_sub(1), ..self.block.id }
    }

    pub fn structure(&self) -> &[BlockId] {
        self.block.structure()
    }

    pub fn structure_mut(&mut self) -> &mut Vec<BlockId> {
        self.block.structure.get_or_insert_default()
    }

    pub fn block(&self, id: BlockId) -> &Block {
        &self.children[id.index()]
    }

    pub fn block_mut(&mut self, id: BlockId) -> &mut Block {
        &mut self.children[id.index()]
    }

    pub fn structure_blocks(&self) -> impl Iterator<Item = &Block> {
        self.structure().iter().map(|id| self.block(*id))
    }

    /// The blocks that have not been replaced.
    pub fn current_children(&self) -> impl Iterator<Item = &Block> {
        self.children.iter().filter(|b| !b.removed)
    }

    /// Adds a block of its own, outside any structure.
    pub fn add(&mut self, mut block: Block) -> BlockId {
        block.id.page = self.number();
        block.id.block = Some(self.children.len());
        self.children.push(block);
        self.children[self.children.len() - 1].id
    }

    pub fn add_block(&mut self, kind: BlockType, polygon: Polygon) -> BlockId {
        self.add(Block::new(kind, polygon))
    }

    /// Adds `new` and puts it wherever `old` was.
    pub fn replace_block(&mut self, old: BlockId, new: Block) -> BlockId {
        let id = self.add(new);
        self.block.replace_in_structure(old, id);
        for child in &mut self.children {
            child.replace_in_structure(old, id);
        }
        self.block_mut(old).removed = true;
        id
    }

    /// The ids of the page's blocks as they are now. Those in the structure
    /// keep the type a block had when it was added.
    pub fn structure_ids(&self) -> Vec<BlockId> {
        self.structure_blocks().map(|b| b.id).collect()
    }

    /// The block after another one, or the first. What to ignore goes by the
    /// structure, as in Python; the id has the type that the block has now.
    pub fn next_block(&self, after: Option<BlockId>, ignored: &[BlockType]) -> Option<BlockId> {
        let start = match after {
            Some(id) => self.block.structure_index(id)? + 1,
            None => 0,
        };
        self.structure()[start..].iter().find(|id| !ignored.contains(&id.kind)).map(|id| self.block(*id).id)
    }

    pub fn previous_block(&self, before: BlockId) -> Option<BlockId> {
        let i = self.block.structure_index(before)?;
        Some(self.block(self.structure()[i.checked_sub(1)?]).id)
    }

    /// Adds up what the LLM processors noted, on top of earlier calls.
    pub fn aggregate_metadata(&mut self) -> &BlockMetadata {
        let mut total = self.block.metadata.take().unwrap_or_default();
        self.current_children().filter_map(|b| b.metadata.as_ref()).for_each(|m| total.merge(m));
        self.block.metadata.insert(total)
    }

    /// For each line, the block it shares most area with.
    fn best_blocks(&self, blocks: &[BlockId], lines: &[ProviderLine]) -> Vec<Option<BlockId>> {
        let boxes: Vec<_> = blocks.iter().map(|id| self.block(*id).polygon.bbox()).collect();
        let areas: Vec<_> = blocks.iter().map(|id| self.block(*id).polygon.area().max(1.0)).collect();
        let best = |line: &ProviderLine| {
            let line = line.line.polygon.bbox();
            let shared: Vec<f64> = boxes.iter().map(|b| intersection_area(&line, b)).collect();
            let most = shared.iter().copied().fold(0.0, f64::max);
            if most == 0.0 {
                return None;
            }
            // Among blocks that hold the line about equally well, the
            // smallest, so that a large block does not swallow its neighbours.
            let candidates = (0..blocks.len()).filter(|&i| shared[i] >= most * 0.99);
            candidates.min_by(|a, b| areas[*a].total_cmp(&areas[*b])).map(|i| blocks[i])
        };
        lines.iter().map(best).collect()
    }

    /// Gives each line to a block, making new blocks for lines that are far
    /// from all of them.
    pub fn merge_blocks(&mut self, lines: Vec<ProviderLine>, method: Method, keep_chars: bool) {
        let valid: Vec<BlockId> = self
            .current_children()
            .filter(|b| !matches!(b.kind(), BlockType::Line | BlockType::Span))
            .map(|b| b.id)
            .collect();
        let mut assigned: HashSet<usize> = HashSet::new();
        // In the order blocks get their first line.
        let mut order: Vec<BlockId> = Vec::new();
        let mut block_lines: HashMap<BlockId, Vec<usize>> = HashMap::new();
        let mut assign = |id: BlockId, line: usize| {
            block_lines.entry(id).or_insert_with(|| {
                order.push(id);
                Vec::new()
            });
            block_lines.get_mut(&id).unwrap().push(line);
        };
        for (i, best) in self.best_blocks(&valid, &lines).into_iter().enumerate() {
            if let Some(id) = best {
                assign(id, i);
                assigned.insert(i);
            }
        }

        let rest: Vec<usize> = (0..lines.len()).filter(|i| !assigned.contains(i)).collect();
        for i in pyext::set_difference_order(&rest, lines.len(), assigned.len()) {
            let polygon = &lines[i].line.polygon;
            // Blocks closer in y are preferred to blocks closer in x.
            let nearest = valid
                .iter()
                .map(|id| (polygon.center_distance(&self.block(*id).polygon, 5.0), *id))
                .reduce(|a, b| if b.0 < a.0 { b } else { a });
            if let Some((distance, id)) = nearest
                && distance < MAXIMUM_ASSIGNMENT_DISTANCE
            {
                assign(id, i);
                assigned.insert(i);
            }
        }

        let mut groups: Vec<Vec<usize>> = Vec::new();
        for i in (0..lines.len()).filter(|i| !assigned.contains(i)) {
            let polygon = &lines[i].line.polygon;
            if polygon.area() <= 1.0 && lines[i].raw_text() == "\n" {
                continue;
            }
            match groups.last_mut() {
                Some(group)
                    if group.last() == Some(&(i - 1))
                        && polygon.center_distance(&lines[i - 1].line.polygon, 1.0) < MAXIMUM_ASSIGNMENT_DISTANCE =>
                {
                    group.push(i)
                }
                _ => groups.push(vec![i]),
            }
        }
        for group in groups {
            let polygon = lines[group[0]].line.polygon;
            let id = self.add_block(BlockType::Text, polygon);
            self.block_mut(id).source = Source::Heuristics;
            let nearest = self
                .structure()
                .iter()
                .enumerate()
                .filter(|(_, id)| !matches!(id.kind, BlockType::Line | BlockType::Span))
                .map(|(i, id)| (polygon.center_distance_absolute(&self.block(*id).polygon, 5.0), i))
                .filter(|(distance, _)| *distance > 0.0)
                .reduce(|a, b| if b.0 < a.0 { b } else { a });
            let at = nearest.map_or(self.structure().len(), |(_, i)| i + 1);
            self.structure_mut().insert(at, id);
            order.push(id);
            block_lines.insert(id, group);
        }

        let mut lines: Vec<Option<ProviderLine>> = lines.into_iter().map(Some).collect();
        for id in order {
            let mut own = block_lines.remove(&id).unwrap();
            own.sort_unstable();
            let mut polygons = Vec::new();
            for i in own {
                let ProviderLine { line, spans, chars } = lines[i].take().unwrap();
                polygons.push(line.polygon);
                let line = self.add(line);
                self.block_mut(id).add_structure(line);
                self.block_mut(id).method = Some(method);
                let mut chars = chars.into_iter();
                for span in spans {
                    let span = self.add(span);
                    self.block_mut(line).add_structure(span);
                    let chars = chars.next().unwrap_or_default();
                    for char in chars.into_iter().filter(|_| keep_chars) {
                        let char = self.add(char);
                        self.block_mut(span).add_structure(char);
                    }
                }
            }
            let block = self.block_mut(id);
            block.polygon = block.polygon.merge(&polygons);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neighbours_have_the_type_that_they_have_now() {
        let bbox = Polygon::from_bbox([0.0, 0.0, 9.0, 9.0]);
        let mut page = Page::new(0, bbox);
        let ids = [BlockType::Text, BlockType::Table, BlockType::Text].map(|kind| page.add_block(kind, bbox));
        page.block.structure = Some(ids.to_vec());
        page.block_mut(ids[1]).id.kind = BlockType::Text;
        let kind = |id: Option<BlockId>| id.map(|i| i.kind);
        assert_eq!(kind(page.next_block(Some(ids[0]), &[])), Some(BlockType::Text));
        assert_eq!(kind(page.previous_block(ids[2])), Some(BlockType::Text));
        assert!(page.structure_ids().iter().all(|id| id.kind == BlockType::Text));
        // What to ignore goes by the type at the start, as in Python.
        assert_eq!(page.next_block(Some(ids[0]), &[BlockType::Table]), Some(ids[2]));
    }
}
