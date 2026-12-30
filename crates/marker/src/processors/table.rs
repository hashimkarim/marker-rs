use std::sync::Arc;

use pyext::strip;
use soup::Soup;

use super::{Context, Processor};
use crate::ocr::{Indra, LayoutBox, LayoutResult, Reader, SpawnError, has_repeat_loop, is_vlm_mode};
use crate::schema::{BlockId, BlockType, Document, Method, Page, Polygon};
use crate::table_recon::{is_clean, reconstruct, table_lines};
use crate::util::{crop, intersection_area};
use crate::{Result, log, settings};

settings! {
    /// Gives tables their HTML: from the PDF's text where that is enough,
    /// from an image of the table otherwise.
    TableProcessor {
        block_types: Vec<BlockType> = vec![BlockType::Table, BlockType::TableOfContents, BlockType::Form],
        mode: String = "balanced".into(),
        ocr_backend: String = "auto".into(),
        /// The least score of a table made from text; 0.75 in balanced mode
        /// and 0.5 in others unless set.
        min_recon_score: Option<f64> = None,
        ocr_table_token_floor: usize = 8192,
        contained_block_types: Vec<BlockType> = vec![BlockType::Text, BlockType::TextInlineMath],
        disable_ocr: bool = false,
    }
}

/// How many tables were made in which way.
#[derive(Default)]
struct Stats {
    from_text: usize,
    read: usize,
    failed: usize,
}

impl Processor for TableProcessor {
    fn name(&self) -> &'static str {
        "TableProcessor"
    }

    fn run(&self, document: &mut Document, context: &Context) -> Result<()> {
        let tables: Vec<Vec<BlockId>> =
            (0..document.pages.len()).map(|i| document.page_contained(i, Some(&self.block_types))).collect();
        let total: usize = tables.iter().map(Vec::len).sum();
        if total == 0 {
            return Ok(());
        }
        let mut stats = Stats::default();
        let reader = Reader::select(&self.mode, &self.ocr_backend);
        let remakes = self.mode == "balanced" && reader == Reader::Surya && self.min_recon_score.is_some();
        let (done, open): (Vec<_>, Vec<_>) =
            tables.iter().enumerate().flat_map(|(i, ids)| ids.iter().map(move |id| (i, *id))).partition(|&(i, id)| {
                let block = document.pages[i].block(id);
                block.html().is_some() && !(remakes && block.method == Some(Method::PdfText))
            });
        stats.read += done.len();
        let (pages, indra) = (&document.pages, &context.models.indra);
        let from_text = cores::each(open.len(), 2, Ok::<_, crate::Error>, |&cores, t| {
            let (i, id) = open[t];
            indra::with_threads(cores, || self.read_from_text(&pages[i], id, indra))
        })?;
        let mut left = Vec::new();
        for (table, html) in open.into_iter().zip(from_text) {
            if let Some(html) = html {
                set_html(document, table.1, html, Method::PdfText);
                stats.from_text += 1;
            } else {
                left.push(table);
            }
        }
        if !left.is_empty() && !self.disable_ocr && self.mode != "no_ocr" {
            self.read(document, &left, reader, context, &mut stats)?;
        }
        for (i, tables) in tables.iter().enumerate() {
            self.remove_contained(document, i, tables);
        }
        for id in tables.into_iter().flatten().filter(|id| id.kind == BlockType::Table) {
            let has_cells = !document.contained(id, Some(&[BlockType::TableCell])).is_empty();
            let block = document.block_mut(id);
            if block.html().is_none() && !has_cells {
                block.id.kind = BlockType::Text;
            }
        }
        // They hold every character of the pages.
        document.pages.iter_mut().for_each(|p| p.pdftext_page = None);
        log::info(&format!(
            "Table processing stats: {total} tables, {} from text, {} read, {} failed",
            stats.from_text, stats.read, stats.failed
        ));
        Ok(())
    }
}

/// Puts HTML in the place of a table's lines.
fn set_html(document: &mut Document, id: BlockId, html: String, method: Method) {
    for child in document.contained(id, Some(&[BlockType::Line, BlockType::Span])) {
        document.block_mut(child).removed = true;
    }
    let block = document.block_mut(id);
    block.structure = Some(Vec::new());
    block.html = Some(html);
    block.method = Some(method);
}

/// A model's HTML with closed tags, or nothing if it has no table with cells.
fn clean_table(html: &str) -> Option<String> {
    if !html.contains("<table") || has_repeat_loop(html) {
        return None;
    }
    let soup = Soup::parse(html);
    let table = soup.find(0, "table")?;
    let has_cells = !soup.find_all(table, &["td", "th"]).is_empty();
    has_cells.then(|| strip(&soup.html(0)).to_owned())
}

fn clean_form(html: &str) -> Option<String> {
    let html = if html.is_empty() || has_repeat_loop(html) { String::new() } else { soup::normalize(html) };
    Some(strip(&html).to_owned()).filter(|h| !h.is_empty())
}

impl TableProcessor {
    /// A table's HTML from the text of the page.
    fn read_from_text(&self, page: &Page, id: BlockId, indra: &Indra) -> Result<Option<String>> {
        let Some(text) = page.pdftext_page.as_ref().filter(|_| !is_vlm_mode(&self.mode)) else { return Ok(None) };
        let lines = table_lines(text, page.block(id).polygon.bbox());
        if lines.is_empty() {
            return Ok(None);
        }
        let uses_model = self.mode != "balanced" && is_clean(&lines);
        let ask = || -> Result<Option<String>> {
            let html = indra.table_from_text(&lines, page.block.polygon.size())?;
            Ok(html.filter(|h| clean_table(h).is_some()))
        };
        if uses_model
            && self.min_recon_score.is_none()
            && let Some(html) = ask()?
        {
            return Ok(Some(html));
        }
        let least = self.min_recon_score.unwrap_or(if self.mode == "balanced" { 0.75 } else { 0.5 });
        if let Some((html, _)) = reconstruct(&lines).filter(|(_, score)| *score >= least) {
            return Ok(Some(html));
        }
        if uses_model { ask() } else { Ok(None) }
    }

    /// Reads tables from the page images.
    fn read(
        &self,
        document: &mut Document,
        tables: &[(usize, BlockId)],
        reader: Reader,
        context: &Context,
        stats: &mut Stats,
    ) -> Result<()> {
        let (mut images, mut layouts) = (Vec::new(), Vec::new());
        for &(i, id) in tables {
            let page = &document.pages[i];
            let block = page.block(id);
            let image = document.page_image(page, true)?;
            let polygon = block.polygon.rescale(page.block.polygon.size(), [image.w as f64, image.h as f64]);
            let image = crop(&image, polygon.bbox());
            let size = [image.w as f64, image.h as f64];
            let count = block.layout_token_count.unwrap_or(0).max(self.ocr_table_token_floor);
            let whole = LayoutBox::of_block(id.kind, Polygon::from_bbox([0.0, 0.0, size[0], size[1]]), count);
            layouts.push(LayoutResult { boxes: vec![whole], size, error: false });
            images.push(Arc::new(image));
        }
        let ask =
            |reader, may_fall_back| context.models.read(reader, &images, Some(&layouts), false, may_fall_back, false);
        let has_html = tables.iter().all(|(_, id)| document.block(*id).html().is_some());
        let read = match ask(reader, !is_vlm_mode(&self.mode) && !has_html) {
            Err(e) if e.is::<SpawnError>() && !is_vlm_mode(&self.mode) => {
                stats.read += tables.len();
                return Ok(());
            }
            read => read?,
        };
        for ((_, id), page) in tables.iter().zip(read) {
            let html = page.blocks.into_iter().next().filter(|b| !b.error).map_or(String::new(), |b| b.html);
            // Forms are rarely read as a table.
            let html = if id.kind == BlockType::Form { clean_form(&html) } else { clean_table(&html) };
            let Some(html) = html else {
                stats.failed += 1;
                log::warning(&format!("Table OCR failed for block {id}"));
                continue;
            };
            set_html(document, *id, html, Method::Surya);
            stats.read += 1;
        }
        Ok(())
    }

    /// Removes text blocks that lie inside a table.
    fn remove_contained(&self, document: &mut Document, i: usize, tables: &[BlockId]) {
        if document.pages[i].block.method == Some(Method::Surya) || tables.is_empty() {
            return;
        }
        let boxes: Vec<_> = tables.iter().map(|id| document.block(*id).polygon.bbox()).collect();
        for id in document.page_contained(i, Some(&self.contained_block_types)) {
            let polygon = document.block(id).polygon;
            let share = |table: &[f64; 4]| intersection_area(&polygon.bbox(), table) / polygon.area().max(1.0);
            if boxes.iter().any(|b| share(b) > 0.95) {
                document.pages[i].block.remove_from_structure(&[id]);
            }
        }
    }
}
