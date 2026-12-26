use std::collections::BTreeSet;
use std::sync::Arc;

use imgops::Rgb;
use pyext::strip;
use serde_json::Value;
use soup::Soup;

use super::{Job, count_error, field, is_fine, run_jobs, service, text, tolerate, unfence};
use crate::processors::{Context, Processor};
use crate::schema::render::table_html;
use crate::schema::{Block, BlockId, BlockType, Document, Polygon, TableCell};
use crate::services::{Question, Schema};
use crate::util::{crop, py_int};
use crate::{Result, log, settings};

settings! {
    /// Corrects the cells of tables.
    LLMTableProcessor {
        use_llm: bool = false,
        max_concurrency: usize = 3,
        image_expansion_ratio: f64 = 0.01,
        block_types: Vec<BlockType> = vec![BlockType::Table, BlockType::TableOfContents],
        /// Longer tables are corrected in parts.
        max_rows_per_batch: usize = 60,
        /// Even longer ones are left as they are.
        max_table_rows: usize = 175,
        /// Cells that are all narrower than this, for their height, are taken
        /// for rotated.
        rotation_max_wh_ratio: f64 = 0.6,
        max_table_iterations: usize = 2,
        table_rewriting_prompt: String = include_str!("prompts/table.txt").into(),
    }
}

impl Processor for LLMTableProcessor {
    fn name(&self) -> &'static str {
        "LLMTableProcessor"
    }

    fn run(&self, document: &mut Document, context: &Context) -> Result<()> {
        let Some(service) = service(self.use_llm, context) else { return Ok(()) };
        let tables = document.all_contained(Some(&self.block_types));
        let jobs = tables.into_iter().map(|id| TableJob { config: self, id, work: Work::Unknown }).collect();
        tolerate(self.name(), run_jobs(document, service, self.max_concurrency, jobs))
    }
}

struct TableJob<'a> {
    config: &'a LLMTableProcessor,
    id: BlockId,
    work: Work,
}

enum Work {
    Unknown,
    /// A table that has only HTML.
    Html {
        html: String,
        image: Arc<Rgb>,
        tries: usize,
    },
    /// A table with cells, some rows at a time.
    Cells(Cells),
}

struct Cells {
    /// The cells to correct, by batch.
    batches: std::vec::IntoIter<Batch>,
    batch: Batch,
    tries: usize,
    /// The corrected cells so far.
    done: Vec<Block>,
    rows_done: usize,
}

struct Batch {
    html: String,
    image: Rgb,
}

/// The score a model gives itself; 5 is best.
fn score(answer: &Value) -> Result<f64> {
    match field(answer, "score")? {
        None => Ok(5.0),
        Some(Value::Bool(b)) => Ok(*b as u8 as f64),
        Some(v) => v.as_f64().ok_or_else(|| format!("the score is not a number: {v}").into()),
    }
}

impl Job for TableJob<'_> {
    fn step(&mut self, document: &mut Document, answer: Option<&Value>) -> Result<Option<(BlockId, Question)>> {
        let (id, config) = (self.id, self.config);
        let ask = |html: &str, image: &Rgb| {
            let prompt = config.table_rewriting_prompt.replace("{block_html}", html);
            Ok(Some((id, Question { prompt, images: vec![image.clone()], schema: Schema("TableSchema") })))
        };
        let Some(answer) = answer else {
            return match self.start(document)? {
                false => Ok(None),
                true => match &self.work {
                    Work::Html { html, image, .. } => ask(html, image),
                    Work::Cells(cells) => ask(&cells.batch.html, &cells.batch.image),
                    Work::Unknown => unreachable!("the job has started"),
                },
            };
        };
        let Some(corrected) = text(answer, "corrected_html")? else {
            count_error(document, id);
            return Ok(None);
        };
        if is_fine(corrected) {
            return Ok(None);
        }
        let corrected = unfence(corrected, "html");
        let parse = || parse_table(corrected, document.block(id).polygon);
        match &mut self.work {
            Work::Html { html, image, tries } => {
                if !corrected.ends_with("</table>") || parse()?.len() <= 1 {
                    count_error(document, id);
                    return Ok(None);
                }
                *html = corrected.to_owned();
                *tries += 1;
                if score(answer)? < 4.0 && *tries < config.max_table_iterations {
                    return ask(html, image);
                }
                document.block_mut(id).html = Some(std::mem::take(html));
                Ok(None)
            }
            Work::Cells(cells) => {
                cells.tries += 1;
                if cells.tries < config.max_table_iterations && score(answer)? < 4.0 {
                    log::info(&format!("Table rewriting low score, on iteration {}", cells.tries));
                    return ask(corrected, &cells.batch.image);
                }
                let parsed = parse()?;
                if parsed.len() <= 1 || !corrected.ends_with("</table>") {
                    log::debug("Table parsing issue");
                    count_error(document, id);
                    return Ok(None);
                }
                let rows = parsed.iter().map(|c| c.0.row_id + 1).max().unwrap_or(0);
                for (mut cell, polygon) in parsed {
                    cell.row_id += cells.rows_done;
                    let mut block = Block::new(BlockType::TableCell, polygon);
                    block.cell = Some(Box::new(cell));
                    cells.done.push(block);
                }
                cells.rows_done += rows;
                if let Some(batch) = cells.batches.next() {
                    (cells.batch, cells.tries) = (batch, 0);
                    return ask(&cells.batch.html, &cells.batch.image);
                }
                let page = document.page_mut(id.page);
                let ids = std::mem::take(&mut cells.done).into_iter().map(|c| page.add(c)).collect();
                page.block_mut(id).structure = Some(ids);
                Ok(None)
            }
            Work::Unknown => unreachable!("an answer comes after a question"),
        }
    }
}

impl TableJob<'_> {
    /// Finds out what there is to correct.
    fn start(&mut self, document: &Document) -> Result<bool> {
        let (id, config) = (self.id, self.config);
        let block_image = || document.block_image(id, true, [config.image_expansion_ratio; 2]);
        let cells = document.contained(id, Some(&[BlockType::TableCell]));
        if cells.is_empty() {
            let Some(html) = document.block(id).html() else { return Ok(false) };
            if html.matches("<tr").count() > config.max_table_rows || config.max_table_iterations == 0 {
                return Ok(false);
            }
            self.work = Work::Html { html: html.to_owned(), image: block_image()?, tries: 0 };
            return Ok(true);
        }
        let cells: Vec<(&TableCell, Polygon)> =
            cells.iter().map(|c| document.block(*c)).filter_map(|b| Some((b.cell.as_deref()?, b.polygon))).collect();
        let rows: Vec<usize> = BTreeSet::from_iter(cells.iter().map(|c| c.0.row_id)).into_iter().collect();
        if rows.len() > config.max_table_rows {
            return Ok(false);
        }
        let image = block_image()?;
        let page = document.page(id.page);
        let highres = document.page_image(page, true)?;
        let scale = |p: &Polygon| p.rescale(page.block.polygon.size(), [highres.w as f64, highres.h as f64]).bbox();
        let table = scale(&document.block(id).polygon);
        let mut batches = Vec::new();
        for (i, rows_here) in rows.chunks(config.max_rows_per_batch.max(1)).enumerate() {
            let first = i * config.max_rows_per_batch;
            let own: Vec<_> = cells.iter().filter(|c| rows_here.contains(&c.0.row_id)).copied().collect();
            let boxes: Vec<[f64; 4]> = own.iter().map(|c| scale(&c.1)).collect();
            let least = |i: usize| boxes.iter().map(|b| b[i]).fold(f64::INFINITY, f64::min) - table[i];
            let most = |i: usize| boxes.iter().map(|b| b[i]).fold(f64::NEG_INFINITY, f64::max) - table[i - 2];
            let mut bbox = [least(0), least(1), most(2), most(3)];
            if first == 0 {
                (bbox[0], bbox[1]) = (0.0, 0.0);
            } else if first + config.max_rows_per_batch > rows.len() + 1 {
                (bbox[2], bbox[3]) = (image.w as f64, image.h as f64);
            }
            let image = self.turn_upright(&own, crop(&image, bbox))?;
            batches.push(Batch { html: table_html(own.iter().map(|c| (c.0, None))), image });
        }
        let mut batches = batches.into_iter();
        let batch = batches.next().expect("a table with cells has rows");
        self.work = Work::Cells(Cells { batches, batch, tries: 0, done: Vec::new(), rows_done: 0 });
        Ok(true)
    }

    /// Turns the image of a rotated table, which has tall and narrow cells.
    fn turn_upright(&self, cells: &[(&TableCell, Polygon)], image: Rgb) -> Result<Rgb> {
        if cells.iter().any(|c| c.1.height() == 0.0) {
            return Err("float division by zero".into());
        }
        let is_narrow = |c: &(&TableCell, Polygon)| c.1.width() / c.1.height() < self.config.rotation_max_wh_ratio;
        if cells.len() < 2 || !cells.iter().all(is_narrow) {
            return Ok(image);
        }
        let column = |c: &&(&TableCell, Polygon)| c.0.col_id;
        // Both give the first of several cells.
        let first = cells.iter().min_by_key(column).expect("there are cells");
        let last = cells.iter().rev().max_by_key(column).expect("there are cells");
        if first.0.col_id == last.0.col_id {
            return Ok(image);
        }
        let difference = first.1.bbox()[1] - last.1.bbox()[1];
        Ok(match difference {
            0.0 => image,
            d if d > 0.0 => image.rot90(3),
            _ => image.rot90(1),
        })
    }
}

/// The text of a cell with only a few tags kept.
fn cell_text(soup: &mut Soup, cell: usize) -> String {
    for tag in soup.find_all(cell, &[]) {
        if !matches!(soup.name(tag), Some("br" | "i" | "b" | "span" | "math")) {
            soup.unwrap(tag);
        }
    }
    soup.children(cell).iter().map(|child| soup.html(*child)).collect()
}

/// The cells of the first table, with places on a grid instead of the page.
pub fn parse_table(html: &str, block: Polygon) -> Result<Vec<(TableCell, Polygon)>> {
    let mut soup = Soup::parse(html);
    let Some(table) = soup.find(0, "table") else { return Ok(Vec::new()) };
    let span = |soup: &Soup, cell: usize, name: &str| match soup.attr(cell, name) {
        Some(value) => py_int(&value.joined()),
        None => Ok(1),
    };
    let rows = soup.find_all(table, &["tr"]);
    let mut width = 0;
    for row in &rows {
        let cells = soup.find_all(*row, &["td", "th"]);
        let spans: Vec<i64> = cells.iter().map(|c| span(&soup, *c, "colspan")).collect::<Result<_>>()?;
        width = width.max(spans.iter().sum());
    }
    let [left, top, ..] = block.bbox();
    // The columns that are taken, by row.
    let mut taken: Vec<Vec<std::ops::Range<i64>>> = vec![Vec::new(); rows.len()];
    let mut out = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let mut column = 0;
        for cell in soup.find_all(*row, &["td", "th"]) {
            while let Some(range) = taken[i].iter().find(|r| r.contains(&column) && column < width) {
                column = range.end;
            }
            if column >= width {
                log::info("Table parsing warning: too many columns found");
                break;
            }
            let text = strip(&cell_text(&mut soup, cell)).to_owned();
            let rowspan = span(&soup, cell, "rowspan")?.min((rows.len() - i) as i64);
            let colspan = span(&soup, cell, "colspan")?.min(width - column);
            if colspan == 0 || rowspan == 0 {
                log::info("Table parsing issue: invalid colspan or rowspan");
                continue;
            }
            for row in taken.iter_mut().skip(i).take(rowspan.max(0) as usize) {
                row.push(column..column + colspan);
            }
            let (x, y) = (left + column as f64, top + i as f64);
            let polygon = Polygon::from_bbox([x, y, x + colspan as f64, y + rowspan as f64]);
            out.push((
                TableCell {
                    rowspan: rowspan.max(0) as usize,
                    colspan: colspan.max(0) as usize,
                    row_id: i,
                    col_id: column.max(0) as usize,
                    is_header: soup.name(cell) == Some("th"),
                    text_lines: vec![text],
                },
                polygon,
            ));
            column += colspan;
        }
    }
    Ok(out)
}

/// Rows and columns of a table.
pub(super) fn shape(document: &Document, id: BlockId) -> Result<(usize, usize)> {
    let cells = cells_of(document, id);
    if !cells.is_empty() {
        return Ok((row_count(&cells), column_count(&cells)));
    }
    let Some(html) = document.block(id).html() else { return Ok((0, 0)) };
    let soup = Soup::parse(html);
    let rows = soup.find_all(0, &["tr"]);
    let mut most = 0;
    for row in &rows {
        let mut columns = 0;
        for cell in soup.find_all(*row, &["td", "th"]) {
            columns += soup.attr(cell, "colspan").map_or(Ok(1), |v| py_int(&v.joined()))?;
        }
        most = most.max(columns);
    }
    Ok((rows.len(), most as usize))
}

pub(super) fn cells_of(document: &Document, id: BlockId) -> Vec<&TableCell> {
    let cells = document.contained(id, Some(&[BlockType::TableCell]));
    cells.into_iter().filter_map(|c| document.block(c).cell.as_deref()).collect()
}

/// The most rows that any column has.
pub(super) fn row_count(cells: &[&TableCell]) -> usize {
    largest_sum(cells.iter().map(|c| (c.col_id, c.rowspan)))
}

/// The most columns that any row has.
pub(super) fn column_count(cells: &[&TableCell]) -> usize {
    largest_sum(cells.iter().map(|c| (c.row_id, c.colspan)))
}

fn largest_sum(cells: impl Iterator<Item = (usize, usize)>) -> usize {
    let mut sums = std::collections::HashMap::<usize, usize>::new();
    cells.for_each(|(line, span)| *sums.entry(line).or_default() += span);
    sums.into_values().max().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_spans() {
        let html =
            "<table><tr><th rowspan=2>a</th><th colspan=9>b <u>c</u></th></tr><tr><td>d</td><td>e</td></tr></table>";
        let cells = parse_table(html, Polygon::from_bbox([10.0, 20.0, 30.0, 40.0])).unwrap();
        let places: Vec<_> = cells.iter().map(|(c, _)| (c.row_id, c.col_id, c.rowspan, c.colspan)).collect();
        assert_eq!(places, [(0, 0, 2, 1), (0, 1, 1, 9), (1, 1, 1, 1), (1, 2, 1, 1)]);
        assert_eq!(cells[1].0.text_lines, ["b c"]);
        assert_eq!(cells[1].1.bbox(), [11.0, 20.0, 20.0, 21.0]);
        assert!(parse_table("<table><tr><td colspan=x></table>", Polygon::from_bbox([0.0; 4])).is_err());
    }
}
