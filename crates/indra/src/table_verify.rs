//! A logistic model that finds false tables among the blocks the layout heads
//! call a table.

use std::collections::HashMap;
use std::sync::LazyLock;

use imgops::Gray;
use pyext::{exp_f32, mean, mean_f32, median, median_f32, pairwise_sum_f32, percentile, split_ws, std_f32, strip};
use regex::Regex;
use serde_json::Value;

use crate::layout::{Cells, block_markdown, heads_plausible, split_blocks, table_part, union};
use crate::math::numbers;
use crate::ocr::Layout;
use crate::order::{TABLE, class_of, heights};
use crate::session::Tensor;
use crate::{Box5, Result};

/// HTML of the tables read by the table model, by the block's lines.
pub type Tables = HashMap<Vec<usize>, String>;

pub struct TableVerifier {
    features: Vec<String>,
    mean: Vec<f64>,
    scale: Vec<f64>,
    weights: Vec<f64>,
    bias: f64,
    threshold: f64,
}

/// The page that blocks are checked on.
pub struct Page<'a> {
    pub boxes: &'a [Box5],
    pub texts: &'a [String],
    pub order: &'a [usize],
    pub cells: &'a [Cells],
    pub gray: Option<&'a Gray>,
}

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).unwrap()
}

fn parse_table(html: &str) -> Vec<Vec<String>> {
    static ROW: LazyLock<Regex> = LazyLock::new(|| regex(r"(?s)<tr[^>]*>(.*?)</tr>"));
    static CELL: LazyLock<Regex> = LazyLock::new(|| regex(r"(?s)<t[dh]([^>]*)>(.*?)</t[dh]>"));
    static SPAN: LazyLock<Regex> = LazyLock::new(|| regex(r#"colspan="(\d+)""#));
    ROW.captures_iter(html)
        .map(|row| {
            let mut cells = Vec::new();
            for cell in CELL.captures_iter(row.get(1).unwrap().as_str()) {
                let span = SPAN.captures(&cell[1]).map_or(1, |s| s[1].parse().unwrap_or(1));
                // cell texts are written by this crate: three entities, no tags
                let text = cell[2].replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&");
                cells.push(strip(&text).to_owned());
                cells.resize(cells.len() + span - 1, String::new());
            }
            cells
        })
        .collect()
}

/// Per row of a `w` wide 0/1 image: does opening with a rectangle `length`
/// wide keep a pixel? The border counts as ink.
fn has_run(rows: &[Vec<bool>], length: usize) -> f64 {
    let left = length - 1 - length / 2;
    let right = length / 2;
    let kept = rows.iter().filter(|row| {
        let w = row.len();
        let all = |r: &[bool]| r.iter().all(|&v| v);
        all(row)
            || (left < w && all(&row[..left + 1]))
            || (right < w && all(&row[w - right - 1..]))
            || row.split(|&v| !v).any(|run| run.len() >= length)
    });
    kept.count() as f64 / rows.len() as f64
}

/// Share of the block's height and width covered by long dark strokes.
fn ruling(gray: Option<&Gray>, b: [f32; 4]) -> (f64, f64) {
    let Some(gray) = gray else { return (0.0, 0.0) };
    let from = |v: f32| (v - 4.0).max(0.0) as usize;
    let (x0, y0) = (from(b[0]), from(b[1]));
    let x1 = (b[2] + 4.0).min(gray.w as f32) as usize;
    let y1 = (b[3] + 4.0).min(gray.h as f32) as usize;
    if x1 < x0 + 4 || y1 < y0 + 4 {
        return (0.0, 0.0);
    }
    let crop = gray.crop(x0, y0, x1, y1);
    let levels: Vec<f64> = crop.data.iter().map(|&v| v as f64).collect();
    let level = (percentile(&levels, 50.0) as i64 - 30).clamp(0, 160) as u8;
    let rows: Vec<Vec<bool>> = (0..crop.h).map(|y| crop.row(y).iter().map(|&v| v < level).collect()).collect();
    let cols: Vec<Vec<bool>> = (0..crop.w).map(|x| rows.iter().map(|r| r[x]).collect()).collect();
    (has_run(&rows, (crop.w / 3).max(8)), has_run(&cols, (crop.h / 3).max(8)))
}

fn ratio(a: f32, b: f32) -> f64 {
    (a / b.max(1e-6)) as f64
}

type Features = HashMap<String, f64>;

/// Line geometry inside the block.
fn alignment(b: &[Box5], f: &mut Features) {
    let h = match median_f32(&heights(b)) {
        0.0 => 1.0,
        h => h,
    };
    let n = b.len();
    let center: Vec<f32> = b.iter().map(|b| (b[1] + b[3]) / 2.0).collect();
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&i, &j| center[i].total_cmp(&center[j]));
    let mut rows: Vec<Vec<usize>> = Vec::new();
    for i in order {
        match rows.last_mut() {
            Some(row)
                if (center[i] - mean_f32(&row.iter().map(|&k| center[k]).collect::<Vec<_>>())).abs() < 0.5 * h =>
            {
                row.push(i)
            }
            _ => rows.push(vec![i]),
        }
    }
    let mut gaps: Vec<f32> = Vec::new();
    for row in &rows {
        let mut row = row.clone();
        row.sort_by(|&i, &j| b[i][0].total_cmp(&b[j][0]));
        gaps.extend(row.windows(2).map(|w| (b[w[1]][0] - b[w[0]][2]) / h));
    }
    let edges = |side: usize| {
        let mut v: Vec<f32> = b.iter().map(|b| b[side]).collect();
        v.sort_by(f32::total_cmp);
        1 + v.windows(2).filter(|w| w[1] - w[0] > 0.5 * h).count()
    };
    let widths: Vec<f32> = b.iter().map(|b| b[2] - b[0]).collect();
    let all = union(b.iter());
    let wide = widths.iter().filter(|&&w| w > 0.6 * (all[2] - all[0])).count();
    let multi = rows.iter().filter(|r| r.len() >= 2).count();
    let mut set = |name: &str, v: f64| f.insert(name.to_owned(), v);
    set("g_rows", (rows.len() as f64).ln_1p());
    set("g_lines_row", n as f64 / rows.len() as f64);
    set("g_multi_rows", multi as f64 / rows.len() as f64);
    set("g_gap", if gaps.is_empty() { 0.0 } else { (median_f32(&gaps) as f64).max(0.0).ln_1p() });
    let spread = gaps.iter().map(|g| g.abs()).collect::<Vec<_>>();
    set("g_gap_cv", if gaps.len() > 1 { ratio(std_f32(&gaps), mean_f32(&spread)) } else { 0.0 });
    set("g_left_edges", edges(0) as f64 / n as f64);
    set("g_right_edges", edges(2) as f64 / n as f64);
    set("g_width_cv", ratio(std_f32(&widths), mean_f32(&widths)));
    set("g_wide_lines", wide as f64 / n as f64);
}

/// The features of a block, without those of its ruling lines.
fn block_features(
    block: &[usize],
    page: &Page,
    class: &Tensor<f32>,
    html: &str,
    n_tables: usize,
    heads_ok: bool,
) -> Features {
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| regex(r"^[\s$€£¥%()+\-–.,:/0-9]+$"));
    static MATH: LazyLock<Regex> = LazyLock::new(|| regex(r"\$|\\[A-Za-z]+|[=+×÷±∑∫√∞≤≥≠≈^_{}]"));
    static WHOLE_MATH: LazyLock<Regex> = LazyLock::new(|| regex(r"^\$[^$]+\$$"));
    let b: Vec<Box5> = block.iter().map(|&i| page.boxes[i]).collect();
    let (w, h) = match page.gray {
        Some(gray) => (gray.w as f32, gray.h as f32),
        None => {
            let all = union(page.boxes.iter());
            (all[2], all[3])
        }
    };
    let bounds = union(b.iter());
    let hs = heights(&b);
    let page_height = match median_f32(&heights(page.boxes)) {
        0.0 => 1.0,
        h => h,
    };
    let rows = parse_table(html);
    let n_cols: Vec<f64> = if rows.is_empty() { vec![0.0] } else { rows.iter().map(|r| r.len() as f64).collect() };
    let max_cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    let n_cells: usize = rows.iter().map(Vec::len).sum();
    let full: Vec<&String> = rows.iter().flatten().filter(|c| !c.is_empty()).collect();
    let lines: Vec<&str> = block.iter().map(|&i| strip(&page.texts[i])).collect();
    let text = lines.join(" ");
    let share = |n: usize, of: usize| n as f64 / of.max(1) as f64;
    let is_pair = |r: &&Vec<String>| {
        r.len() == 2
            && !r[0].is_empty()
            && !r[1].is_empty()
            && (r[0].ends_with(':') || (pyext::len(&r[0]) <= 40 && !NUMBER.is_match(&r[0])))
    };
    let mut f = Features::new();
    let mut set = |name: &str, v: f64| f.insert(name.to_owned(), v);
    set("lines", (block.len() as f64).ln_1p());
    set("rows", (rows.len() as f64).ln_1p());
    set("cols", median(&n_cols).ln_1p());
    set("maxcols", (max_cols as f64).ln_1p());
    set("cells", (n_cells as f64).ln_1p());
    set("rows_le3", f64::from(rows.len() <= 3));
    set("cols_2", f64::from(max_cols == 2));
    set("fill", share(full.len(), rows.len() * max_cols));
    let words: Vec<f64> = full.iter().map(|c| split_ws(c).count() as f64).collect();
    set("words_cell", if full.is_empty() { 0.0 } else { mean(&words) }.ln_1p());
    set("num_cells", share(full.iter().filter(|c| NUMBER.is_match(c)).count(), full.len()));
    set("kv2", if max_cols == 2 { share(rows.iter().filter(is_pair).count(), rows.len()) } else { 0.0 });
    set("math_tok", share(MATH.find_iter(&text).count(), split_ws(&text).count()));
    set("whole_math", share(lines.iter().filter(|t| WHOLE_MATH.is_match(t)).count(), lines.len()));
    let is_end = |t: &&&str| t.ends_with(['.', '!', '?', '。', '！', '？']);
    set("sent_end", share(lines.iter().filter(is_end).count(), lines.len()));
    set("chars_line", mean(&lines.iter().map(|t| pyext::len(t) as f64).collect::<Vec<_>>()).ln_1p());
    set("lh_cv", ratio(std_f32(&hs), mean_f32(&hs)));
    set("lh_rel", (median_f32(&hs) / page_height) as f64);
    let page_area = (w as f64 * h as f64).max(1.0) as f32;
    set("area", ((bounds[2] - bounds[0]) * (bounds[3] - bounds[1]) / page_area) as f64);
    set("width", ((bounds[2] - bounds[0]) / w.max(1.0)) as f64);
    set("tables_page", (n_tables as f64).ln_1p());
    set("heads_ok", f64::from(heads_ok));
    let mut sum = vec![0f32; class.shape[1]];
    for &i in block {
        sum.iter_mut().zip(class.at(i)).for_each(|(s, v)| *s += v);
    }
    let highest = sum.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let e: Vec<f32> = sum.iter().map(|&v| exp_f32(v - highest)).collect();
    let total = pairwise_sum_f32(&e);
    for (k, v) in e.iter().enumerate() {
        set(&format!("cls_{k}"), (v / total) as f64);
    }
    alignment(&b, &mut f);
    f
}

impl TableVerifier {
    pub fn from_json(v: &Value) -> Result<TableVerifier> {
        let number = |key: &str| v[key].as_f64().ok_or_else(|| format!("table_verify.json: no {key}"));
        Ok(TableVerifier {
            features: v["features"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            mean: numbers(&v["mean"]),
            scale: numbers(&v["scale"]),
            weights: numbers(&v["weights"]),
            bias: number("bias")?,
            threshold: number("threshold")?,
        })
    }

    fn is_false(&self, f: &Features) -> bool {
        let terms = self.features.iter().zip(&self.mean).zip(&self.scale).zip(&self.weights);
        let z: f64 = terms
            .map(|(((name, mean), scale), weight)| {
                let v = f.get(name).copied().unwrap_or(0.0);
                (if v.is_nan() { 0.0 } else { v } - mean) / scale * weight
            })
            .sum();
        1.0 / (1.0 + (-(z + self.bias).clamp(-50.0, 50.0)).exp()) >= self.threshold
    }

    /// The class logits with every false table's lines out of the table class,
    /// or `None` when there are none; their tables are dropped.
    pub fn apply(&self, page: &Page, layout: &Layout, tables: &mut Tables) -> Option<Tensor<f32>> {
        let blocks: Vec<Vec<usize>> = split_blocks(page.order, &layout.same)
            .into_iter()
            .filter(|b| class_of(b, &layout.class) == TABLE)
            .collect();
        let mut out: Option<Tensor<f32>> = None;
        for block in &blocks {
            let read = tables.get(block);
            let html = match read {
                Some(html) => html.clone(),
                None => block_markdown(block, page.boxes, page.texts, layout, page.cells),
            };
            let line_boxes: Vec<Box5> = block.iter().map(|&i| page.boxes[i]).collect();
            let heads_ok = block.len() > 1
                && layout.table.as_ref().is_some_and(|t| heads_plausible(&line_boxes, &table_part(t, block)));
            let mut f = block_features(block, page, &layout.class, &html, blocks.len(), heads_ok);
            f.insert("tsr".to_owned(), f64::from(read.is_some()));
            let mut with_rules = |h: f64, v: f64| {
                f.insert("rule_h".to_owned(), h);
                f.insert("rule_v".to_owned(), v);
                self.is_false(&f)
            };
            // ruling lines cost the most: look for them only when they matter
            let corners = [(0.0, 0.0), (0.0, 1.0), (1.0, 0.0), (1.0, 1.0)].map(|(h, v)| with_rules(h, v));
            let is_false = if corners.iter().all(|&c| c == corners[0]) {
                corners[0]
            } else {
                let (h, v) = ruling(page.gray, union(line_boxes.iter()));
                with_rules(h, v)
            };
            if is_false {
                let class = out.get_or_insert_with(|| layout.class.clone());
                let n = class.shape[1];
                for &i in block {
                    class.data[i * n + TABLE] = -1e4;
                }
                tables.remove(block);
            }
        }
        out
    }
}
