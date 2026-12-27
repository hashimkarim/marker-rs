use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use imgops::Rgb;

use super::{Block, BlockId, BlockType, Page};
use crate::Result;
use crate::providers::Provider;

/// An entry of the table of contents.
#[derive(Clone, Debug, PartialEq)]
pub struct TocItem {
    pub title: String,
    pub heading_level: Option<usize>,
    pub page: usize,
    pub polygon: super::Polygon,
}

pub struct Document {
    pub filepath: PathBuf,
    pub pages: Vec<Page>,
    pub table_of_contents: Option<Vec<TocItem>>,
    /// Where the debug processor wrote its data.
    pub debug_data_path: Option<PathBuf>,
    /// Renders pages at high resolution when they are first needed.
    pub provider: Option<Rc<dyn Provider>>,
    pub lowres_image_dpi: f64,
    pub highres_image_dpi: f64,
}

impl Document {
    /// The position of the page with this number.
    pub fn page_index(&self, number: usize) -> usize {
        // Pages keep the order of the source, usually without gaps.
        let first = self.pages.first().map_or(0, Page::number);
        match self.pages.get(number.wrapping_sub(first)) {
            Some(page) if page.number() == number => number - first,
            _ => self.pages.iter().position(|p| p.number() == number).expect("a block's page is in the document"),
        }
    }

    pub fn page(&self, number: usize) -> &Page {
        &self.pages[self.page_index(number)]
    }

    pub fn page_mut(&mut self, number: usize) -> &mut Page {
        let i = self.page_index(number);
        &mut self.pages[i]
    }

    pub fn block(&self, id: BlockId) -> &Block {
        self.page(id.page).block(id)
    }

    pub fn block_mut(&mut self, id: BlockId) -> &mut Block {
        self.page_mut(id.page).block_mut(id)
    }

    pub fn next_block(&self, id: BlockId, ignored: &[BlockType]) -> Option<BlockId> {
        let i = self.page_index(id.page);
        let next = self.pages[i].next_block(Some(id), ignored);
        next.or_else(|| self.pages[i + 1..].iter().find_map(|p| p.next_block(None, ignored)))
    }

    pub fn previous_block(&self, id: BlockId) -> Option<BlockId> {
        let i = self.page_index(id.page);
        let previous = self.pages[i].previous_block(id);
        previous.or_else(|| self.pages[i.checked_sub(1)?].structure_blocks().last().map(|b| b.id))
    }

    /// The blocks of the given types below `id`, in reading order; `None`
    /// for every type.
    pub fn contained(&self, id: BlockId, kinds: Option<&[BlockType]>) -> Vec<BlockId> {
        let mut out = Vec::new();
        self.collect(self.block(id).structure(), kinds, &mut out);
        out
    }

    /// [`Self::contained`] for the page at `index`.
    pub fn page_contained(&self, index: usize, kinds: Option<&[BlockType]>) -> Vec<BlockId> {
        let mut out = Vec::new();
        self.collect(self.pages[index].structure(), kinds, &mut out);
        out
    }

    /// [`Self::contained`] for the whole document.
    pub fn all_contained(&self, kinds: Option<&[BlockType]>) -> Vec<BlockId> {
        (0..self.pages.len()).flat_map(|i| self.page_contained(i, kinds)).collect()
    }

    fn collect(&self, structure: &[BlockId], kinds: Option<&[BlockType]>, out: &mut Vec<BlockId>) {
        let wanted = |kind: BlockType| kinds.is_none_or(|k| k.contains(&kind));
        for id in structure {
            let block = self.block(*id);
            if block.removed {
                continue;
            }
            if wanted(block.kind()) {
                // Not `id`: the block may have changed its type since.
                out.push(block.id);
            }
            let below = match block.kind() {
                BlockType::Line => wanted(BlockType::Span) || wanted(BlockType::Char),
                BlockType::Span => wanted(BlockType::Char),
                _ => true,
            };
            if below {
                self.collect(block.structure(), kinds, out);
            }
        }
    }

    /// The text below a block, one line per line.
    pub fn raw_text(&self, id: BlockId) -> String {
        let block = self.block(id);
        if block.structure().is_empty() {
            return if let Some(span) = &block.span {
                span.text.clone()
            } else if let Some(cell) = &block.cell {
                cell.text_lines.join("\n")
            } else {
                block.html().map_or(String::new(), |h| soup::Soup::parse(h).text(0, " ", true))
            };
        }
        let mut text = String::new();
        for id in block.structure() {
            text += &self.raw_text(*id);
            if id.kind == BlockType::Line && !text.ends_with('\n') {
                text.push('\n');
            }
        }
        text
    }

    /// The average height of a block's lines.
    pub fn line_height(&self, id: BlockId) -> f64 {
        let lines = self.contained(id, Some(&[BlockType::Line])).len();
        if lines == 0 { 0.0 } else { self.block(id).polygon.height() / lines as f64 }
    }

    /// The page's image, rendered now if it was not needed before.
    pub fn page_image(&self, page: &Page, highres: bool) -> Result<Arc<Rgb>> {
        let (image, dpi) = if highres {
            (&page.highres_image, self.highres_image_dpi)
        } else {
            (&page.lowres_image, self.lowres_image_dpi)
        };
        if let Some(image) = image.get() {
            return Ok(image.clone());
        }
        let provider = self.provider.as_ref().ok_or("the page has no image")?;
        let new = provider.images(&[page.number()], dpi)?.remove(0);
        Ok(image.get_or_init(|| new).clone())
    }

    /// The part of the page image a block covers. `expansion` grows it by a
    /// fraction of its size.
    pub fn block_image(&self, id: BlockId, highres: bool, expansion: [f64; 2]) -> Result<Arc<Rgb>> {
        let block = self.block(id);
        let own = if highres { &block.highres_image } else { &block.lowres_image };
        if let Some(image) = own {
            return Ok(image.clone());
        }
        let page = self.page(id.page);
        let image = self.page_image(page, highres)?;
        let mut polygon = block.polygon.rescale(page.block.polygon.size(), [image.w as f64, image.h as f64]);
        if expansion != [0.0, 0.0] {
            polygon = polygon.expand(expansion[0], expansion[1]);
        }
        Ok(Arc::new(crate::util::crop(&image, polygon.bbox())))
    }
}
