//! Blocks and markdown of a page from its ordered lines and the layout heads.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use pyext::{html_escape_text, is_alpha, is_lower, mean_f32, median, median_f32, round_n, searchsorted_right, strip};
use regex::Regex;

use crate::order::{BLOCK_CLASSES, LIST, SECTION, TABLE, class_of, cluster, heights};
use crate::session::Tensor;
use crate::{Box5, ocr::Layout};

/// A list marker, followed by text or alone on its line.
static ITEM: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*([•\-–▪◦*·→]|\(?\d{1,3}[.)]|\(?[a-zA-Z][.)])(\s|$)").unwrap());

/// Characters written without spaces between them.
pub fn is_cjk(c: char) -> bool {
    matches!(c,
        '\u{3000}'..='\u{30FF}' | '\u{3400}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}'
        | '\u{FF00}'..='\u{FFEF}' | '\u{20000}'..='\u{2FA1F}')
}

/// The lines of one paragraph as one line; a word cut by a hyphen is joined.
pub fn join_lines<S: AsRef<str>>(texts: &[S]) -> String {
    let mut out = String::new();
    for t in texts {
        let t = strip(t.as_ref());
        let Some(first) = t.chars().next() else { continue };
        let mut before = out.chars().rev();
        let last = before.next();
        if last == Some('-') && before.next().is_some_and(is_alpha) && is_alpha(first) && is_lower(first) {
            out.pop();
        } else if last.is_some_and(|c| !(is_cjk(c) && is_cjk(first))) {
            out.push(' ');
        }
        out.push_str(t);
    }
    out
}

/// A formula and nothing else: `$...$`.
fn is_formula(text: &str) -> bool {
    let inner = text.strip_prefix('$').and_then(|t| t.strip_suffix('$'));
    inner.is_some_and(|t| !t.is_empty() && !t.contains('$'))
}

/// Runs of the reading order with a positive same-block logit between
/// neighbours.
pub fn split_blocks(order: &[usize], same: &Tensor<f32>) -> Vec<Vec<usize>> {
    let mut out: Vec<Vec<usize>> = Vec::new();
    for &i in order {
        match out.last_mut() {
            Some(b) if same.at(*b.last().unwrap())[i] > 0.0 => b.push(i),
            _ => out.push(vec![i]),
        }
    }
    out
}

/// Cell lines grouped into rows by vertical centre.
fn rows_of(boxes: &[Box5]) -> Vec<Vec<usize>> {
    let center: Vec<f32> = boxes.iter().map(|b| (b[1] + b[3]) / 2.0).collect();
    let reach = 0.5 * median_f32(&heights(boxes));
    let mut order: Vec<usize> = (0..boxes.len()).collect();
    order.sort_by(|&i, &j| center[i].total_cmp(&center[j]));
    let mut rows: Vec<Vec<usize>> = Vec::new();
    for i in order {
        match rows.last_mut() {
            Some(row) if (center[i] - mean_f32(&row.iter().map(|&k| center[k]).collect::<Vec<_>>())).abs() < reach => {
                row.push(i)
            }
            _ => rows.push(vec![i]),
        }
    }
    for row in &mut rows {
        row.sort_by(|&i, &j| boxes[i][0].total_cmp(&boxes[j][0]));
    }
    rows
}

/// Joins the line rows of wrapped cells into one table row.
fn merge_wrapped(rows: Vec<Vec<usize>>, boxes: &[Box5]) -> Vec<Vec<usize>> {
    if rows.len() < 3 {
        return rows;
    }
    let height = median_f32(&heights(boxes)) as f64;
    let gaps: Vec<f64> = rows
        .windows(2)
        .map(|w| {
            let top = w[1].iter().map(|&k| boxes[k][1]).fold(f32::INFINITY, f32::min);
            let bottom = w[0].iter().map(|&k| boxes[k][3]).fold(f32::NEG_INFINITY, f32::max);
            (top - bottom) as f64
        })
        .collect();
    let typical = median(&gaps);
    let mut out = vec![rows[0].clone()];
    for (gap, w) in gaps.iter().zip(rows.windows(2)) {
        if *gap < 0.5 * typical && *gap < 0.6 * height && w[1].len() < w[0].len() {
            out.last_mut().unwrap().extend(&w[1]);
        } else {
            out.push(w[1].clone());
        }
    }
    out
}

/// One row of an HTML table from cells by column: (columns spanned, text).
fn push_row(out: &mut String, header: bool, width: usize, cells: &BTreeMap<usize, (usize, String)>) {
    let tag = if header { "th" } else { "td" };
    out.push_str("\n<tr>");
    let mut c = 0;
    while c < width {
        let Some((span, text)) = cells.get(&c) else {
            *out += &format!("<{tag}></{tag}>");
            c += 1;
            continue;
        };
        let attribute = if *span > 1 { format!(" colspan=\"{span}\"") } else { String::new() };
        *out += &format!("<{tag}{attribute}>{}</{tag}>", html_escape_text(text));
        c += span;
    }
    out.push_str("</tr>");
}

/// An HTML table from cell lines, by geometry. A first row that is one line
/// across most of the table is a title, written before it.
pub fn table_html(boxes: &[Box5], texts: &[String]) -> String {
    let rows = rows_of(boxes);
    let left = boxes.iter().map(|b| b[0]).fold(f32::INFINITY, f32::min);
    let right = boxes.iter().map(|b| b[2]).fold(f32::NEG_INFINITY, f32::max);
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    let title = rows[0][0];
    if rows.len() > 2 && rows[0].len() == 1 && width > 1 && boxes[title][2] - boxes[title][0] > 0.6 * (right - left) {
        let keep: Vec<usize> = (0..texts.len()).filter(|&k| k != title).collect();
        let boxes: Vec<Box5> = keep.iter().map(|&k| boxes[k]).collect();
        let rest: Vec<String> = keep.iter().map(|&k| texts[k].clone()).collect();
        return format!("{}\n\n{}", texts[title], table_html(&boxes, &rest));
    }
    // column bands from the rows with the most cells, widened to their midpoints
    let full: Vec<&Vec<usize>> = rows.iter().filter(|r| r.len() == width).collect();
    let edge = |c: usize, side: usize| median_f32(&full.iter().map(|r| boxes[r[c]][side]).collect::<Vec<_>>());
    let bands: Vec<(f32, f32)> = (0..width).map(|c| (edge(c, 0), edge(c, 2))).collect();
    let mut limits = vec![f32::NEG_INFINITY];
    limits.extend(bands.windows(2).map(|w| (w[0].1 + w[1].0) / 2.0));
    limits.push(f32::INFINITY);
    let band_of = |x: f32| (searchsorted_right(&limits, x) - 1).min(width - 1);
    let rows = merge_wrapped(rows, boxes);
    let mut out = String::from("<table>");
    for (ri, row) in rows.iter().enumerate() {
        let mut lines = row.clone();
        lines.sort_by(|&i, &j| boxes[i][1].total_cmp(&boxes[j][1]).then(boxes[i][0].total_cmp(&boxes[j][0])));
        let mut cells: BTreeMap<usize, (usize, String)> = BTreeMap::new();
        for k in lines {
            let (x0, x1) = (boxes[k][0], boxes[k][2]);
            let (first, last) = (band_of(x0), band_of(x1));
            let covered = |c: &usize| {
                let (a, b) = bands[*c];
                x1.min(b) - x0.max(a) > 0.5 * (b - a)
            };
            let span: Vec<usize> = (first..=last).filter(covered).collect();
            let (at, n) = span.first().map_or((first, 1), |&c| (c, span.len()));
            cells
                .entry(at)
                .and_modify(|cell| {
                    cell.0 = cell.0.max(n);
                    cell.1 += " ";
                    cell.1 += &texts[k];
                })
                .or_insert_with(|| (n, texts[k].clone()));
        }
        push_row(&mut out, ri == 0 && rows.len() > 1, width, &cells);
    }
    out + "\n</table>"
}

/// `table[:, lines][:, :, lines]`
pub fn table_part(table: &Tensor<f32>, lines: &[usize]) -> Tensor<f32> {
    let (n, k) = (table.shape[1], lines.len());
    let mut data = Vec::with_capacity(3 * k * k);
    for head in 0..3 {
        for &i in lines {
            data.extend(lines.iter().map(|&j| table.data[(head * n + i) * n + j]));
        }
    }
    Tensor::new(&[3, k, k], data)
}

/// Whether the cell head joins side-by-side lines in at most 10% of its cells.
pub fn heads_plausible(boxes: &[Box5], table: &Tensor<f32>) -> bool {
    let cells = cluster(table.at(2), boxes.len());
    let bad = cells
        .iter()
        .filter(|c| {
            let right = c.iter().map(|&i| boxes[i][2]).fold(f32::INFINITY, f32::min);
            let left = c.iter().map(|&i| boxes[i][0]).fold(f32::NEG_INFINITY, f32::max);
            c.len() >= 2 && right - left < 0.0
        })
        .count();
    bad as f64 <= 0.1 * cells.len() as f64
}

/// An HTML table from the order model's row, column and cell heads.
pub fn table_html_heads(boxes: &[Box5], texts: &[String], table: &Tensor<f32>) -> String {
    let n = boxes.len();
    let cells = cluster(table.at(2), n);
    let m = cells.len();
    let extents: Vec<[f32; 4]> = cells.iter().map(|c| union(c.iter().map(|&i| &boxes[i]))).collect();
    let cell_text: Vec<String> = cells
        .iter()
        .map(|c| {
            let mut c = c.clone();
            c.sort_by(|&i, &j| boxes[i][1].total_cmp(&boxes[j][1]).then(boxes[i][0].total_cmp(&boxes[j][0])));
            c.iter().map(|&k| texts[k].as_str()).collect::<Vec<_>>().join(" ")
        })
        .collect();
    let groups = |which: usize, side: usize| {
        let logits = table.at(which);
        let mut between = vec![0f32; m * m];
        for a in 0..m {
            for b in a + 1..m {
                let pairs: Vec<f32> =
                    cells[a].iter().flat_map(|&i| cells[b].iter().map(move |&j| logits[i * n + j])).collect();
                let v = mean_f32(&pairs);
                between[a * m + b] = v;
                between[b * m + a] = v;
            }
        }
        let mut groups = cluster(&between, m);
        let start = |g: &Vec<usize>| g.iter().map(|&c| extents[c][side]).fold(f32::INFINITY, f32::min);
        groups.sort_by(|a, b| start(a).total_cmp(&start(b)));
        groups
    };
    let (rows, cols) = (groups(0, 1), groups(1, 0));
    let place = |groups: &[Vec<usize>], c: usize| groups.iter().position(|g| g.contains(&c)).unwrap();
    let centers: Vec<f32> = cols
        .iter()
        .map(|g| median_f32(&g.iter().map(|&c| (extents[c][0] + extents[c][2]) / 2.0).collect::<Vec<_>>()))
        .collect();
    let height = median_f32(&heights(boxes));
    let mut grid: Vec<BTreeMap<usize, (usize, String)>> = vec![BTreeMap::new(); rows.len()];
    for (c, text) in cell_text.iter().enumerate() {
        let col = place(&cols, c);
        let covered = |x: &&f32| extents[c][0] - height <= **x && **x <= extents[c][2] + height;
        let span = 1 + centers[col + 1..].iter().take_while(covered).count();
        grid[place(&rows, c)]
            .entry(col)
            .and_modify(|cell| {
                cell.0 = cell.0.max(span);
                cell.1 += " ";
                cell.1 += text;
            })
            .or_insert_with(|| (span, text.clone()));
    }
    let mut out = String::from("<table>");
    for (r, cells) in grid.iter().enumerate() {
        push_row(&mut out, r == 0 && rows.len() > 1, cols.len(), cells);
    }
    out + "\n</table>"
}

/// The smallest box around some boxes.
pub fn union<'a>(boxes: impl Iterator<Item = &'a Box5>) -> [f32; 4] {
    let start = [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY];
    boxes.fold(start, |u, b| [u[0].min(b[0]), u[1].min(b[1]), u[2].max(b[2]), u[3].max(b[3])])
}

/// One layout block: its class, box in page pixels and text by lines.
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub label: &'static str,
    pub bbox: [f64; 4],
    pub text: String,
}

pub fn round_box(b: [f32; 4]) -> [f64; 4] {
    b.map(|v| round_n(v as f64, 1))
}

/// The page's blocks in reading order.
pub fn page_blocks(boxes: &[Box5], texts: &[String], order: &[usize], layout: &Layout) -> Vec<Block> {
    split_blocks(order, &layout.same)
        .iter()
        .map(|b| Block {
            label: BLOCK_CLASSES[class_of(b, &layout.class)],
            bbox: round_box(union(b.iter().map(|&i| &boxes[i]))),
            text: b.iter().map(|&i| texts[i].as_str()).collect::<Vec<_>>().join("\n"),
        })
        .collect()
}

/// Cells of a table line: (box, text).
pub type Cells = Vec<(Box5, String)>;

/// The markdown of one block. `cells`: the cells of each line of a table.
pub fn block_markdown(lines: &[usize], boxes: &[Box5], texts: &[String], layout: &Layout, cells: &[Cells]) -> String {
    let own: Vec<String> = lines.iter().map(|&i| texts[i].clone()).collect();
    if own.iter().all(|t| is_formula(strip(t))) {
        return own.iter().map(|t| format!("${}$", strip(t))).collect::<Vec<_>>().join("\n");
    }
    let class = class_of(lines, &layout.class);
    if class == SECTION {
        return format!("## {}", join_lines(&own));
    }
    if class == TABLE && lines.len() > 1 {
        let line_boxes: Vec<Box5> = lines.iter().map(|&i| boxes[i]).collect();
        if let Some(table) = layout.table.as_ref().map(|t| table_part(t, lines))
            && heads_plausible(&line_boxes, &table)
        {
            return table_html_heads(&line_boxes, &own, &table);
        }
        let (mut cell_boxes, mut cell_texts) = (Vec::new(), Vec::new());
        for &i in lines {
            if cells[i].is_empty() {
                cell_boxes.push(boxes[i]);
                cell_texts.push(texts[i].clone());
            }
            for (b, t) in &cells[i] {
                cell_boxes.push(*b);
                cell_texts.push(t.clone());
            }
        }
        return table_html(&cell_boxes, &cell_texts);
    }
    if class == LIST {
        let mut items: Vec<Vec<&String>> = Vec::new();
        for t in &own {
            match items.last_mut() {
                Some(item) if !ITEM.is_match(t) => item.push(t),
                _ => items.push(vec![t]),
            }
        }
        return items.iter().map(|i| join_lines(i)).collect::<Vec<_>>().join("\n");
    }
    join_lines(&own)
}
