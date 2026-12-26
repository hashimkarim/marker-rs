//! Reading order: line features for the order model, blocks by clustering,
//! and the order of blocks and of the lines inside them.

use pyext::{is_digit, is_upper, is_wide, log_f32, logaddexp_f32, median_f32, pairwise_sum_f32, slice, strip};

use crate::Box5;
use crate::session::Tensor;

/// Block classes of the layout heads.
pub const BLOCK_CLASSES: [&str; 10] = [
    "Text",
    "Section-Header",
    "Page-Header",
    "Page-Footer",
    "List-Group",
    "Table",
    "Caption",
    "Footnote",
    "Table-Of-Contents",
    "Form",
];
pub const SECTION: usize = 1;
pub const LIST: usize = 4;
pub const TABLE: usize = 5;
/// Classes whose lines go row by row.
pub const GRID: [usize; 3] = [TABLE, 8, 9];

/// The class with the highest sum over some lines.
pub fn class_of(lines: &[usize], class: &Tensor<f32>) -> usize {
    let mut sum = vec![0f32; class.shape[1]];
    for &i in lines {
        for (s, v) in sum.iter_mut().zip(class.at(i)) {
            *s += v;
        }
    }
    let mut best = 0;
    for (i, &v) in sum.iter().enumerate() {
        if v > sum[best] {
            best = i;
        }
    }
    best
}

pub fn heights(boxes: &[Box5]) -> Vec<f32> {
    boxes.iter().map(|b| b[3] - b[1]).collect()
}

/// [1, N, 16] features of the lines: geometry, then text.
pub fn line_features(boxes: &[Box5], size: (f64, f64), texts: &[String]) -> Tensor<f32> {
    const N: usize = 16;
    let (w, h) = (size.0 as f32, size.1 as f32);
    let widths: Vec<f32> = boxes.iter().map(|b| (b[2] - b[0]).max(1e-3)).collect();
    let line_heights: Vec<f32> = boxes.iter().map(|b| (b[3] - b[1]).max(1e-3)).collect();
    let median = median_f32(&line_heights);
    let mut out = Tensor::zeros(&[1, boxes.len(), N]);
    for (i, f) in out.data.as_chunks_mut::<N>().0.iter_mut().enumerate() {
        let b = boxes[i];
        f[0] = b[0] / w;
        f[1] = b[1] / h;
        f[2] = b[2] / w;
        f[3] = b[3] / h;
        f[4] = (b[0] + b[2]) / (2.0 * size.0) as f32;
        f[5] = (b[1] + b[3]) / (2.0 * size.1) as f32;
        f[6] = widths[i] / w;
        f[7] = log_f32(line_heights[i] / median);
        f[8] = log_f32(widths[i] / line_heights[i]) / 4.0;
        f[9] = (median as f64 / size.1 * 20.0) as f32;
        let text = strip(&texts[i]);
        let (Some(first), Some(last)) = (text.chars().next(), text.chars().next_back()) else { continue };
        let length = pyext::len(text);
        let wide = text.chars().filter(|&c| is_wide(c)).count();
        let digits = text.chars().filter(|&c| is_digit(c)).count();
        let number = slice(text, 0, 3).trim_end_matches(['.', ')']);
        let numbered = !number.is_empty() && number.chars().all(is_digit) && length > 3;
        f[10] = (((length + wide) as f64).ln_1p() / 5.0) as f32;
        f[11] = (digits as f64 / length as f64) as f32;
        f[12] = f32::from(u8::from("•-–▪◦*·→".contains(first) || numbered));
        f[13] = f32::from(u8::from(last == '-'));
        f[14] = f32::from(u8::from(".!?:;。！？：；．".contains(last)));
        f[15] = f32::from(u8::from(is_upper(first)));
    }
    out
}

/// Order from pairwise logits (a[i, j] > 0: i before j): the row-sum ranking,
/// improved by moving one item at a time to its best place.
fn decode_order(a: &[f32], n: usize) -> Vec<usize> {
    if n <= 1 {
        return (0..n).collect();
    }
    let lp: Vec<f32> = a.iter().map(|&v| -logaddexp_f32(0.0, -v)).collect();
    let mut key = vec![0f32; n];
    for row in lp.chunks_exact(n) {
        for (k, v) in key.iter_mut().zip(row) {
            *k += v;
        }
    }
    for (k, row) in key.iter_mut().zip(lp.chunks_exact(n)) {
        *k += -pairwise_sum_f32(row);
    }
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&i, &j| key[i].total_cmp(&key[j]));
    for _ in 0..4 {
        let mut improved = false;
        for x in order.clone() {
            let current = order.iter().position(|&o| o == x).unwrap();
            let rest: Vec<usize> = order.iter().copied().filter(|&o| o != x).collect();
            // gains[k]: the relations of x with the others when k of them come first
            let mut gains = vec![0f64; n];
            let mut sum = 0f32;
            for (k, &o) in rest.iter().enumerate() {
                sum += lp[o * n + x];
                gains[k + 1] = sum as f64;
            }
            let mut sum = 0f32;
            for (k, &o) in rest.iter().enumerate().rev() {
                sum += lp[x * n + o];
                gains[k] += sum as f64;
            }
            let mut best = 0;
            for (k, &g) in gains.iter().enumerate() {
                if g > gains[best] {
                    best = k;
                }
            }
            if gains[best] > gains[current] + 1e-6 {
                order = rest;
                order.insert(best, x);
                improved = true;
            }
        }
        if !improved {
            break;
        }
    }
    order
}

/// Rows top to bottom, left to right inside a row.
fn top_down(boxes: &[Box5]) -> Vec<usize> {
    if boxes.is_empty() {
        return Vec::new();
    }
    let half = (median_f32(&heights(boxes)) * 0.5).max(1e-3);
    let row = |b: &Box5| ((b[1] + b[3]) / 2.0 / half).round_ties_even();
    let mut out: Vec<usize> = (0..boxes.len()).collect();
    out.sort_by(|&i, &j| {
        let (a, b) = (&boxes[i], &boxes[j]);
        row(a).total_cmp(&row(b)).then(a[0].total_cmp(&b[0]))
    });
    out
}

/// The widest gap between boxes along an axis (0: x, 1: y): its size, and the
/// boxes before and after it.
fn best_cut(boxes: &[Box5], axis: usize) -> (f32, usize, Vec<usize>) {
    let mut by_start: Vec<usize> = (0..boxes.len()).collect();
    by_start.sort_by(|&i, &j| boxes[i][axis].total_cmp(&boxes[j][axis]));
    let mut end = boxes[by_start[0]][axis + 2];
    let (mut widest, mut at) = (0.0, 0);
    for (k, &i) in by_start.iter().enumerate().skip(1) {
        let gap = boxes[i][axis] - end;
        if gap > widest {
            (widest, at) = (gap, k);
        }
        end = end.max(boxes[i][axis + 2]);
    }
    (widest, at, by_start)
}

fn pick(boxes: &[Box5], ids: &[usize]) -> Vec<Box5> {
    ids.iter().map(|&i| boxes[i]).collect()
}

/// Recursive XY-cut at the widest whitespace gap; top-down order without one.
pub fn xycut(boxes: &[Box5]) -> Vec<usize> {
    fn cut(boxes: &[Box5], ids: Vec<usize>, out: &mut Vec<usize>) {
        if ids.len() <= 1 {
            out.extend(ids);
            return;
        }
        let part = pick(boxes, &ids);
        let (y, x) = (best_cut(&part, 1), best_cut(&part, 0));
        if y.1 == 0 && x.1 == 0 {
            out.extend(top_down(&part).into_iter().map(|i| ids[i]));
            return;
        }
        let (_, k, order) = if y.0 >= x.0 { y } else { x };
        cut(boxes, order[..k].iter().map(|&i| ids[i]).collect(), out);
        cut(boxes, order[k..].iter().map(|&i| ids[i]).collect(), out);
    }
    let mut out = Vec::with_capacity(boxes.len());
    cut(boxes, (0..boxes.len()).collect(), &mut out);
    out
}

/// Blocks in reading order by XY-cut at gaps of a median line height or more.
pub fn xycut_blocks(boxes: &[Box5]) -> Vec<Vec<usize>> {
    fn cut(boxes: &[Box5], ids: Vec<usize>, min_gap: f32, out: &mut Vec<Vec<usize>>) {
        let part = pick(boxes, &ids);
        if ids.len() > 1 {
            let (y, x) = (best_cut(&part, 1), best_cut(&part, 0));
            let (gap, k, order) = if y.0 >= x.0 { y } else { x };
            if k > 0 && gap >= min_gap {
                cut(boxes, order[..k].iter().map(|&i| ids[i]).collect(), min_gap, out);
                cut(boxes, order[k..].iter().map(|&i| ids[i]).collect(), min_gap, out);
                return;
            }
        }
        out.push(xycut(&part).into_iter().map(|i| ids[i]).collect());
    }
    let mut out = Vec::new();
    if !boxes.is_empty() {
        cut(boxes, (0..boxes.len()).collect(), median_f32(&heights(boxes)), &mut out);
    }
    out
}

/// Average-linkage clustering of [n, n] "same group" logits: the two groups
/// with the highest mean logit merge while that mean is positive.
pub fn cluster(logits: &[f32], n: usize) -> Vec<Vec<usize>> {
    const NONE: f64 = f64::NEG_INFINITY;
    if n == 0 {
        return Vec::new();
    }
    let mut sum: Vec<f64> = logits.iter().map(|&v| v as f64).collect();
    let mut mean = sum.clone();
    for i in 0..n {
        sum[i * n + i] = 0.0;
        mean[i * n + i] = NONE;
    }
    let argmax = |row: &[f64]| {
        let mut at = 0;
        for (i, &v) in row.iter().enumerate() {
            if v > row[at] {
                at = i;
            }
        }
        at
    };
    let mut size = vec![1f64; n];
    let mut members: Vec<Vec<usize>> = (0..n).map(|i| vec![i]).collect();
    let mut alive = vec![true; n];
    let mut best: Vec<usize> = (0..n).map(|i| argmax(&mean[i * n..(i + 1) * n])).collect();
    let mut best_v: Vec<f64> = (0..n).map(|i| mean[i * n + best[i]]).collect();
    for _ in 1..n {
        let first = argmax(&best_v);
        if best_v[first] <= 0.0 {
            break;
        }
        let (a, b) = (first.min(best[first]), first.max(best[first]));
        for i in 0..n {
            sum[a * n + i] += sum[b * n + i];
        }
        for i in 0..n {
            sum[i * n + a] += sum[i * n + b];
        }
        sum[a * n + a] = 0.0;
        size[a] += size[b];
        alive[b] = false;
        let moved = std::mem::take(&mut members[b]);
        members[a].extend(moved);
        let row: Vec<f64> =
            (0..n).map(|i| if alive[i] && i != a { sum[a * n + i] / (size[a] * size[i]) } else { NONE }).collect();
        for i in 0..n {
            mean[a * n + i] = row[i];
            mean[i * n + a] = row[i];
        }
        for i in 0..n {
            mean[b * n + i] = NONE;
            mean[i * n + b] = NONE;
        }
        best_v[b] = NONE;
        best[a] = argmax(&row);
        best_v[a] = row[best[a]];
        for j in (0..n).filter(|&j| alive[j] && j != a) {
            if best[j] == a || best[j] == b {
                best[j] = argmax(&mean[j * n..(j + 1) * n]);
                best_v[j] = mean[j * n + best[j]];
            }
            if row[j] > best_v[j] {
                (best[j], best_v[j]) = (a, row[j]);
            }
        }
    }
    members.retain(|m| !m.is_empty());
    members.iter_mut().for_each(|m| m.sort_unstable());
    members
}

/// Reading order from the layout heads: blocks by clustering, lines inside a
/// block by geometry, blocks by the mean order logit between them.
pub fn blocks_order(before: &Tensor<f32>, same: &Tensor<f32>, boxes: &[Box5], class: &Tensor<f32>) -> Vec<usize> {
    let n = boxes.len();
    if n <= 1 {
        return (0..n).collect();
    }
    let blocks = cluster(&same.data, n);
    let inner: Vec<Vec<usize>> = blocks
        .iter()
        .map(|b| {
            let part = pick(boxes, b);
            let local = if GRID.contains(&class_of(b, class)) { top_down(&part) } else { xycut(&part) };
            local.into_iter().map(|k| b[k]).collect()
        })
        .collect();
    let m = blocks.len();
    // block rows first, then block columns
    let mut rows = vec![0f64; m * n];
    for (row, b) in rows.chunks_exact_mut(n).zip(&blocks) {
        let share = 1.0 / b.len() as f64;
        for &i in b {
            for (r, &v) in row.iter_mut().zip(before.at(i)) {
                *r += share * v as f64;
            }
        }
    }
    let mut mean = vec![0f32; m * m];
    for p in 0..m {
        for q in p + 1..m {
            let share = 1.0 / blocks[q].len() as f64;
            let v: f64 = blocks[q].iter().map(|&j| rows[p * n + j] * share).sum();
            mean[p * m + q] = v as f32;
            mean[q * m + p] = -v as f32;
        }
    }
    decode_order(&mean, m).into_iter().flat_map(|k| inner[k].iter().copied()).collect()
}
