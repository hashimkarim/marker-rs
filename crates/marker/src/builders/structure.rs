use crate::schema::{Block, BlockId, BlockType, Document, Page};
use crate::{regex, settings};

settings! {
    /// Groups pictures and tables with their captions, and the lines of
    /// lists into items.
    StructureBuilder {
        gap_threshold: f64 = 0.05,
    }
}

const CAPTIONS: [BlockType; 2] = [BlockType::Caption, BlockType::Footnote];

impl StructureBuilder {
    pub fn build(&self, document: &mut Document) {
        for i in 0..document.pages.len() {
            self.group_captions(&mut document.pages[i]);
            split_lists(document, i);
        }
    }

    fn group_captions(&self, page: &mut Page) {
        let most = self.gap_threshold * page.block.polygon.height();
        let mut grouped: Vec<BlockId> = Vec::new();
        for id in page.structure().to_vec() {
            let group = match id.kind {
                BlockType::Table => BlockType::TableGroup,
                BlockType::Figure => BlockType::FigureGroup,
                BlockType::Picture => BlockType::PictureGroup,
                _ => continue,
            };
            if grouped.contains(&id) {
                continue;
            }
            let polygon = page.block(id).polygon;
            let is_caption = |other: &BlockId| {
                CAPTIONS.contains(&other.kind) && page.block(*other).polygon.minimum_gap(&polygon) < most
            };
            let before = page.previous_block(id).filter(is_caption).filter(|b| !grouped.contains(b));
            let after = page.next_block(Some(id), &[]).filter(is_caption);
            if before.is_none() && after.is_none() {
                continue;
            }
            let captions = [before, after].into_iter().flatten().map(|c| page.block(c).polygon);
            let outline = polygon.merge(&captions.collect::<Vec<_>>());
            let members: Vec<BlockId> = [before, Some(id), after].into_iter().flatten().collect();
            let new = page.add_block(group, outline);
            page.block_mut(new).structure = Some(members.clone());
            page.block.replace_in_structure(id, new);
            grouped.extend(members);
        }
        page.block.remove_from_structure(&grouped);
    }
}

/// Splits lists of lines into items where a bullet or number starts one.
/// Lists that were read by a model have HTML already.
fn split_lists(document: &mut Document, i: usize) {
    regex!(ITEM_START, r"^~*(?:[•●○ഠ ം◦■▪▫–—-]|\(?\p{Nd}{1,3}[.)]|\(?[a-zA-Z][.)]|\(?[ivxlcIVXLC]{1,5}[.)])~");
    for id in document.pages[i].structure().to_vec() {
        let page = &mut document.pages[i];
        if id.kind != BlockType::ListGroup || page.block(id).html().is_some() {
            continue;
        }
        let lines = page.block(id).structure().to_vec();
        if lines.is_empty() {
            page.block_mut(id).removed = true;
            page.block.remove_from_structure(&[id]);
            continue;
        }
        if lines.iter().any(|l| l.kind != BlockType::Line) {
            continue;
        }
        let mut items: Vec<Vec<BlockId>> = Vec::new();
        let mut bullets = 0;
        for line in lines {
            let starts = ITEM_START.is_match(&document.raw_text(line));
            bullets += usize::from(starts);
            match items.last_mut() {
                Some(item) if !starts => item.push(line),
                _ => items.push(vec![line]),
            }
        }
        let page = &mut document.pages[i];
        if bullets == 0 {
            // Not a list after all.
            let list = page.block(id);
            let mut text = Block::new(BlockType::Text, list.polygon);
            text.structure = list.structure.clone();
            page.replace_block(id, text);
            continue;
        }
        let mut structure = Vec::new();
        for lines in items {
            let polygons: Vec<_> = lines.iter().map(|l| page.block(*l).polygon).collect();
            let item = page.add_block(BlockType::ListItem, polygons[0].merge(&polygons));
            page.block_mut(item).structure = Some(lines);
            structure.push(item);
        }
        page.block_mut(id).structure = Some(structure);
    }
}
