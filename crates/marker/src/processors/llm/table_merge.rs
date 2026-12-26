use std::sync::Arc;

use imgops::Rgb;
use serde_json::Value;
use soup::Soup;

use super::table::{cells_of, column_count, row_count, shape};
use super::{Job, count_error, html_of, run_jobs, service, text, tolerate};
use crate::processors::{Context, Processor};
use crate::schema::{BlockId, BlockType, Document};
use crate::services::{Question, Schema};
use crate::{Result, log, settings};

settings! {
    /// Joins tables that go on in another column or on the next page.
    LLMTableMergeProcessor {
        use_llm: bool = false,
        max_concurrency: usize = 3,
        block_types: Vec<BlockType> = vec![BlockType::Table, BlockType::TableOfContents],
        /// The least height of a table that may go on on the next page, as a
        /// share of the page.
        table_height_threshold: f64 = 0.6,
        vertical_table_height_threshold: f64 = 0.25,
        vertical_table_distance_threshold: f64 = 20.0,
        horizontal_table_width_threshold: f64 = 0.25,
        horizontal_table_distance_threshold: f64 = 10.0,
        column_gap_threshold: f64 = 50.0,
        no_merge_tables_across_pages: bool = false,
        table_merge_prompt: String = include_str!("prompts/table_merge.txt").into(),
    }
}

impl Processor for LLMTableMergeProcessor {
    fn name(&self) -> &'static str {
        "LLMTableMergeProcessor"
    }

    fn run(&self, document: &mut Document, context: &Context) -> Result<()> {
        let Some(service) = service(self.use_llm, context) else { return Ok(()) };
        if self.no_merge_tables_across_pages {
            log::info("Skipping table merging across pages due to --no_merge_tables_across_pages flag");
            return Ok(());
        }
        let done = self.runs(document).and_then(|runs| {
            let jobs = runs.into_iter().map(|tables| MergeJob { config: self, start: tables[0], tables, i: 1 });
            run_jobs(document, service, self.max_concurrency, jobs.collect())
        });
        tolerate(self.name(), done)
    }
}

/// `a / b`, which Python refuses for zero.
fn ratio(a: f64, b: f64) -> Result<f64> {
    if b == 0.0 { Err("float division by zero".into()) } else { Ok(a / b) }
}

impl LLMTableMergeProcessor {
    /// Groups of tables that may belong together.
    fn runs(&self, document: &Document) -> Result<Vec<Vec<BlockId>>> {
        let (mut runs, mut run) = (Vec::new(), Vec::new());
        let mut previous: Option<BlockId> = None;
        let mut previous_count = 0;
        for i in 0..document.pages.len() {
            let tables = document.page_contained(i, Some(&self.block_types));
            for &table in &tables {
                let is_alone = tables.len() == 1 || previous_count == 1;
                match previous {
                    Some(previous) if self.may_join(document, previous, table, is_alone)? => {
                        if !run.contains(&previous) {
                            run.push(previous);
                        }
                        run.push(table);
                    }
                    _ if !run.is_empty() => runs.push(std::mem::take(&mut run)),
                    _ => {}
                }
                previous = Some(table);
            }
            previous_count = tables.len();
        }
        runs.extend(Some(run).filter(|r| !r.is_empty()));
        Ok(runs)
    }

    /// Whether the places and sizes of two tables allow for one table.
    fn may_join(&self, document: &Document, first: BlockId, second: BlockId, is_alone: bool) -> Result<bool> {
        let (rows, columns) = shape(document, first)?;
        let (rows2, columns2) = shape(document, second)?;
        let rows_match = rows.abs_diff(rows2) < 5;
        let columns_match = columns.abs_diff(columns2) < 2;
        let (a, b) = (document.block(first).polygon, document.block(second).polygon);
        let page_height = document.page(second.page).block.polygon.height();
        let share = ratio(a.height(), page_height)?.max(ratio(b.height(), page_height)?);
        let height_ratio = ratio(a.height(), b.height())?;
        let width_ratio = ratio(a.width(), b.width())?;
        let ([ax0, ay0, ax1, ay1], [bx0, by0, ..]) = (a.bbox(), b.bbox());
        let is_near = |ratio: f64, tolerance: f64| 1.0 - tolerance < ratio && ratio < 1.0 + tolerance;
        if first.page != second.page {
            return Ok(first.page + 1 == second.page
                && share > self.table_height_threshold
                && is_alone
                && (rows_match || columns_match));
        }
        let beside = is_near(height_ratio, self.vertical_table_height_threshold)
            && (bx0 - ax1).abs() < self.vertical_table_distance_threshold
            && (by0 - ay0).abs() < self.vertical_table_distance_threshold
            && rows_match;
        let below = is_near(width_ratio, self.horizontal_table_width_threshold)
            && (by0 - ay1).abs() < self.horizontal_table_distance_threshold
            && (bx0 - ax0).abs() < self.horizontal_table_distance_threshold
            && columns_match;
        let tolerance = self.vertical_table_height_threshold;
        let in_new_column = (bx0 - ax1).abs() < self.column_gap_threshold
            && by0 < ay1
            && b.width() * (1.0 - tolerance) < a.width()
            && a.width() < b.width() * (1.0 + tolerance)
            && columns_match;
        Ok(beside || below || in_new_column)
    }
}

/// Goes through a run of tables, joining each with the one before.
struct MergeJob<'a> {
    config: &'a LLMTableMergeProcessor,
    tables: Vec<BlockId>,
    /// The table that others are joined to.
    start: BlockId,
    i: usize,
}

fn low_image(document: &Document, id: BlockId) -> Result<Arc<Rgb>> {
    document.block_image(id, false, [0.0; 2])
}

impl Job for MergeJob<'_> {
    fn step(&mut self, document: &mut Document, answer: Option<&Value>) -> Result<Option<(BlockId, Question)>> {
        if let Some(answer) = answer {
            let table = self.tables[self.i];
            let (Some(direction), Some(merge)) = (text(answer, "direction")?, text(answer, "merge")?) else {
                count_error(document, table);
                return Ok(None);
            };
            if !merge.contains("true") || !join(document, self.start, table, direction)? {
                self.start = table;
            }
            self.i += 1;
        }
        let Some(&table) = self.tables.get(self.i) else { return Ok(None) };
        let has_html = |id| document.block(id).html().is_some();
        let has_cells = |id| !cells_of(document, id).is_empty();
        let is_html = has_html(self.start) && has_html(table);
        if !is_html && !(has_cells(self.start) && has_cells(table)) {
            return Ok(None);
        }
        let prompt = self.config.table_merge_prompt.replace("{{table1}}", &html_of(document, self.start));
        let prompt = prompt.replace("{{table2}}", &html_of(document, table));
        let images = [self.start, table].map(|id| low_image(document, id).map(Arc::unwrap_or_clone));
        let images = images.into_iter().collect::<Result<_>>()?;
        Ok(Some((table, Question { prompt, images, schema: Schema("MergeSchema") })))
    }
}

/// Joins `second` to `first`, if they fit.
fn join(document: &mut Document, first: BlockId, second: BlockId, direction: &str) -> Result<bool> {
    let joined = join_images(&*low_image(document, first)?, &*low_image(document, second)?, direction);
    if let (Some(a), Some(b)) = (document.block(first).html(), document.block(second).html()) {
        if direction == "right" {
            log::info("Skipping right merge for html tables - not supported");
            return Ok(false);
        }
        let Some(html) = join_html(a, b) else { return Ok(false) };
        document.block_mut(first).html = Some(html);
        document.block_mut(first).lowres_image = Some(Arc::new(joined));
        let second = document.block_mut(second);
        second.html = None;
        second.structure = Some(Vec::new());
        second.ignore_for_output = true;
        return Ok(true);
    }
    let (cells, cells2) = (cells_of(document, first), cells_of(document, second));
    let (rows, columns) = (row_count(&cells), column_count(&cells));
    let fits = match direction {
        "right" => rows.abs_diff(row_count(&cells2)) < 5,
        "bottom" => columns.abs_diff(column_count(&cells2)) < 2,
        _ => false,
    };
    if !fits {
        return Ok(false);
    }
    let mut ids = document.contained(first, Some(&[BlockType::TableCell]));
    for id in document.contained(second, Some(&[BlockType::TableCell])) {
        let cell = document.block_mut(id).cell.as_mut().expect("a cell has text");
        if direction == "right" {
            cell.col_id += columns
        } else {
            cell.row_id += rows
        }
        ids.push(id);
    }
    document.block_mut(second).structure = Some(Vec::new());
    let first = document.block_mut(first);
    first.structure = Some(ids);
    first.lowres_image = Some(Arc::new(joined));
    Ok(true)
}

/// The rows of both tables, if both have a table with rows.
fn join_html(first: &str, second: &str) -> Option<String> {
    let mut soup = Soup::parse(first);
    let other = Soup::parse(second);
    let table = soup.find(0, "table")?;
    let body = soup.find(table, "tbody").unwrap_or(table);
    let rows = other.find_all(other.find(0, "table")?, &["tr"]);
    if rows.is_empty() {
        return None;
    }
    let offset = soup.absorb(other);
    rows.into_iter().for_each(|row| soup.append(body, row + offset));
    Some(soup.to_string())
}

/// Both images on a white ground.
fn join_images(a: &Rgb, b: &Rgb, direction: &str) -> Rgb {
    let (size, at) = match direction {
        "right" => ((a.w + b.w, a.h.max(b.h)), (a.w, 0)),
        _ => ((a.w.max(b.w), a.h + b.h), (0, a.h)),
    };
    let mut out = Rgb::new(size.0, size.1, [255; 3]);
    for (image, (x, y)) in [(a, (0, 0)), (b, at)] {
        for row in 0..image.h {
            out.row_mut(y + row)[x..x + image.w].copy_from_slice(image.row(row));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn joins_html() {
        let join = |a, b| super::join_html(a, b);
        let first = "<p>x</p><table><tbody><tr><td>1</td></tr></tbody></table>";
        let second = "<table><thead><tr><th>2<br></th></tr></thead><tr><td>3 &amp; 4</td></tr></table>";
        let joined = "<p>x</p><table><tbody><tr><td>1</td></tr><tr><th>2<br/></th></tr><tr><td>3 &amp; 4</td></tr></tbody></table>";
        assert_eq!(join(first, second).as_deref(), Some(joined));
        assert_eq!(join(first, "<table></table>"), None);
    }
}
