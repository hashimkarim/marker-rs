//! Text lines turned a quarter turn on an upright page (`INDRA_ROT_GATE=1`):
//! tall, narrow ink that no line covers is read on the page turned each way.

use imgops::{Gray, connected_components, dilate, open, otsu_level, resize_area, shrink_area};
use pyext::{is_alnum, median_f32, strip};

use crate::ocr::{Detection, MIN_CONF, Ocr, Read, State};
use crate::order::heights;
use crate::session::{Input, Tensor};
use crate::{Box5, Result};

const ASPECT: f64 = 2.5;
const MIN_LENGTH: f64 = 2.0;
const MAX_GROUPS: usize = 64;
const ROT_MIN_CONF: f64 = 0.9;
const MIN_CHARS: usize = 3;
const MASK_LINE_H: f64 = 8.0;
const RULE_LENGTH: f64 = 3.0;
const CLASSIFIER_MIN: f64 = 0.3;
const CLASSIFIER_SIZE: (usize, usize) = (64, 16);

fn round(x: f64) -> usize {
    x.round_ties_even() as usize
}

fn is_readable(r: &Read) -> bool {
    !strip(&r.text).is_empty() && r.conf >= MIN_CONF
}

/// Page boxes of tall, narrow ink groups that no readable line covers.
fn candidates(gray: &Gray, found: &Detection, read: &[Read], line_height: f64) -> Vec<[f64; 4]> {
    let mut f = (MASK_LINE_H / line_height.max(1.0)).min(1.0);
    let small = if found.scale >= f {
        let s = found.scale;
        let (w, h) = (round(gray.w as f64 * s).max(1), round(gray.h as f64 * s).max(1));
        let mut small = Gray::new(w, h, 0);
        for y in 0..h {
            for (o, &v) in small.row_mut(y).iter_mut().zip(found.input.row(y)) {
                *o = (255.0 * (1.0 - v)) as u8;
            }
        }
        if s > 1.5 * f {
            small = shrink_area(&small, f / s);
        }
        f = small.w as f64 / gray.w as f64;
        small
    } else {
        shrink_area(gray, f)
    };
    let level = otsu_level(&small);
    let mut ink = Gray::from_vec(small.w, small.h, small.data.iter().map(|&v| u8::from(v <= level)).collect());
    let h = line_height * f;
    let pad = (0.25 * h) as f32;
    for (b, _) in found.boxes.iter().zip(read).filter(|(_, r)| is_readable(r)) {
        let at = |v: f32, extra: f32| ((v * f as f32 + extra) as i64).max(0) as usize;
        let (x0, y0, x1, y1) = (at(b[0], -pad), at(b[1], -pad), at(b[2], pad + 1.0), at(b[3], pad + 1.0));
        for y in y0..y1.min(ink.h) {
            let to = x1.min(ink.w);
            ink.row_mut(y)[x0.min(to)..to].fill(0);
        }
    }
    if ink.data.iter().all(|&v| v == 0) {
        return Vec::new();
    }
    // rules join turned header text to the whole table grid
    let length = round(RULE_LENGTH * h).max(3);
    let (across, down) = (open(&ink, length, 1), open(&ink, 1, length));
    for (v, (a, b)) in ink.data.iter_mut().zip(across.data.iter().zip(&down.data)) {
        *v &= 1 - (a | b);
    }
    // join the glyphs of a turned line, not neighbouring columns
    let joined = dilate(&ink, 1, round(1.5 * h).max(1));
    let mask = imgops::Image::from_vec(joined.w, joined.h, joined.data.iter().map(|&v| v != 0).collect());
    let (_, components) = connected_components(&mask, true);
    let mut columns: Vec<_> = components
        .iter()
        .filter(|c| c.height as f64 >= ASPECT * c.width as f64 && c.height as f64 >= MIN_LENGTH * h)
        .collect();
    columns.sort_by_key(|c| std::cmp::Reverse(c.width * c.height));
    columns
        .iter()
        .take(MAX_GROUPS)
        .map(|c| [c.left, c.top, c.left + c.width, c.top + c.height].map(|v| v as f64 / f))
        .collect()
}

/// The columns turned upright, as the column classifier reads them.
fn column_inputs(gray: &Gray, columns: &[[f64; 4]], line_height: f64) -> Tensor<f32> {
    let (w, h) = CLASSIFIER_SIZE;
    let margin = 0.2 * line_height;
    let mut out = Tensor::zeros(&[columns.len(), 1, h, w]);
    for (b, out) in columns.iter().zip(out.data.chunks_exact_mut(w * h)) {
        let (x0, y0) = ((b[0] - margin).max(0.0) as usize, (b[1] - margin).max(0.0) as usize);
        let x1 = (b[2] + margin).min(gray.w as f64) as usize;
        let y1 = (b[3] + margin).min(gray.h as f64) as usize;
        if x1 < x0 + 2 || y1 < y0 + 2 {
            continue;
        }
        let small = resize_area(&gray.crop(x0, y0, x1, y1).rot90(1), w, h);
        for (o, &v) in out.iter_mut().zip(&small.data) {
            *o = 1.0 - v as f32 / 255.0;
        }
    }
    out
}

/// Adds the page's turned lines to its lines, in place of the fragments they
/// replace.
pub fn read_rotated(
    ocr: &Ocr,
    state: &mut State,
    gray: &Gray,
    found: &mut Detection,
    read: &mut Vec<Read>,
) -> Result<()> {
    if found.boxes.is_empty() {
        return Ok(());
    }
    let line_height = median_f32(&heights(&found.boxes)) as f64;
    let mut columns = candidates(gray, found, read, line_height);
    if let Some(classifier) = ocr.column_classifier.as_ref().filter(|_| !columns.is_empty()) {
        let logits = classifier.run(&[("x", Input::F32(&column_inputs(gray, &columns, line_height)))])?.f32(0);
        let mut worth = logits.data.iter().map(|&z| 1.0 / (1.0 + (-z as f64).exp()) >= CLASSIFIER_MIN);
        columns.retain(|_| worth.next().unwrap_or(false));
    }
    if columns.is_empty() {
        return Ok(());
    }
    let (w, h) = (gray.w as f64, gray.h as f64);
    let mut turned = |quarter: usize| {
        let boxes: Vec<Box5> = columns
            .iter()
            .map(|&[x0, y0, x1, y1]| {
                let b = if quarter == 1 { [y0, w - x1, y1, w - x0] } else { [h - y1, x0, h - y0, x1] };
                let [x0, y0, x1, y1] = b.map(|v| v as f32);
                [x0, y0, x1, y1, 0.0]
            })
            .collect();
        ocr.recognize(state, &gray.rot90(quarter as i32), &boxes, false)
    };
    let (left, right) = (turned(1)?, turned(3)?);
    let mut dropped = vec![false; read.len()];
    let mut added = Vec::new();
    for ((column, left), right) in columns.iter().zip(left).zip(right) {
        let (mut best, other) = if right.conf > left.conf { (right, left) } else { (left, right) };
        let chars = best.text.chars().filter(|&c| is_alnum(c)).count();
        // text reads in one direction only
        if chars < MIN_CHARS || best.conf < ROT_MIN_CONF || other.conf >= ROT_MIN_CONF {
            continue;
        }
        let [x0, y0, x1, y1] = column.map(|v| v as f32);
        for (i, b) in found.boxes.iter().enumerate() {
            let (cx, cy) = ((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0);
            dropped[i] |= cx >= x0 && cx < x1 && cy >= y0 && cy < y1 && !is_readable(&read[i]);
        }
        let center = (column[0] + column[2]) / 2.0;
        best.tokens.iter_mut().for_each(|t| t.x = center);
        added.push(([x0, y0, x1, y1, 1.0], best));
    }
    if added.is_empty() {
        return Ok(());
    }
    let mut keep = dropped.iter().map(|d| !d);
    found.boxes.retain(|_| keep.next().unwrap());
    let mut keep = dropped.iter().map(|d| !d);
    read.retain(|_| keep.next().unwrap());
    for (b, r) in added {
        found.boxes.push(b);
        read.push(r);
    }
    Ok(())
}
