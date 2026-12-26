//! Tilt and turns of a page image.

use imgops::{Border, Gray, resize_area, rotation_matrix, warp_affine};
use pyext::round_n;

use crate::detect::size;
use crate::lines::parallel;
use crate::session::Tensor;

const MAX_TILT: f64 = 45.0;
/// Smaller tilts are left alone.
pub const MIN_TILT: f64 = 0.3;
const PREVIEW_SIDE: usize = 1600;
const ORIENT_SIDE: usize = 768;

/// The page shrunk (or grown) to `side` pixels.
fn scaled(gray: &Gray, side: usize) -> Gray {
    let s = side as f64 / gray.w.max(gray.h) as f64;
    resize_area(gray, size(gray.w as f64 * s), size(gray.h as f64 * s))
}

/// The page at 1600 pixels at most, for the skew search and the orientation
/// model.
pub fn preview(gray: &Gray) -> Gray {
    if gray.w.max(gray.h) <= PREVIEW_SIDE { gray.clone() } else { scaled(gray, PREVIEW_SIDE) }
}

fn ink_thumb(gray: &Gray, side: usize) -> Gray {
    let mut out = scaled(gray, side);
    out.data.iter_mut().for_each(|v| *v = 255 - *v);
    out
}

/// How sharply the ink changes from row to row with the page turned by an
/// angle: highest when the text rows are level.
fn row_sharpness(ink: &Gray, degrees: f64) -> f64 {
    let m = rotation_matrix(ink.w as f32 / 2.0, ink.h as f32 / 2.0, degrees);
    let turned = warp_affine(ink, &m, Border::Zero);
    let rows: Vec<i64> = (0..ink.h).map(|y| turned.row(y).iter().map(|&v| v as i64).sum()).collect();
    rows.windows(2).map(|w| (w[1] - w[0]).pow(2)).sum::<i64>() as f64
}

/// `np.arange(start, stop, step)`
fn arange(start: f64, stop: f64, step: f64) -> Vec<f64> {
    let n = ((stop - start) / step).ceil() as usize;
    let delta = (start + step) - start;
    (0..n).map(|i| start + i as f64 * delta).collect()
}

/// Degrees counter-clockwise that straighten the page's text rows.
pub fn estimate_skew(gray: &Gray, threads: usize) -> f64 {
    let fine = ink_thumb(gray, 800);
    let total: u64 = fine.data.iter().map(|&v| v as u64).sum();
    if (total as f64 / fine.data.len() as f64) < 0.003 * 255.0 {
        return 0.0; // a blank page has no rows
    }
    let coarse = ink_thumb(gray, 150);
    let sharpness = |ink: &Gray, angles: &[f64]| parallel(angles.len(), threads, |i| row_sharpness(ink, angles[i]));
    let best = |angles: &[f64]| {
        let scores = sharpness(&fine, angles);
        let mut at = 0;
        for (i, &s) in scores.iter().enumerate() {
            if s > scores[at] {
                at = i;
            }
        }
        angles[at]
    };
    let grid = arange(-MAX_TILT, MAX_TILT + 1e-6, 2.0);
    let scores = sharpness(&coarse, &grid);
    let mut ranked: Vec<usize> = (0..grid.len()).collect();
    ranked.sort_by(|&i, &j| scores[i].total_cmp(&scores[j]));
    let mut near: Vec<f64> = Vec::new();
    for start in [0.0].into_iter().chain(ranked[ranked.len() - 2..].iter().map(|&i| grid[i])) {
        for a in arange(start - 2.0, start + 2.0 + 1e-6, 0.5) {
            if !near.contains(&a) {
                near.push(a);
            }
        }
    }
    let around = best(&near);
    best(&arange(around - 0.5, around + 0.5 + 1e-6, 0.1))
}

/// The page rotated counter-clockwise about its centre.
pub fn rotate(gray: &Gray, degrees: f64) -> Gray {
    let m = rotation_matrix(gray.w as f32 / 2.0, gray.h as f32 / 2.0, degrees);
    warp_affine(gray, &m, Border::Replicate)
}

/// A box of the page that [`rotate`] made, on the page before it.
pub fn unrotate_box(b: [f64; 4], degrees: f64, page: (usize, usize)) -> [f64; 4] {
    let (w, h) = (page.0 as f64, page.1 as f64);
    let m = rotation_matrix((w / 2.0) as f32, (h / 2.0) as f32, -degrees);
    let corners = [(b[0], b[1]), (b[2], b[1]), (b[0], b[3]), (b[2], b[3])];
    let along = |row: [f64; 3]| corners.map(|(x, y)| row[0] * x + row[1] * y + row[2]);
    let (xs, ys) = (along(m[0]), along(m[1]));
    let low = |v: [f64; 4], max: f64| round_n(v.into_iter().fold(f64::INFINITY, f64::min).clamp(0.0, max), 1);
    let high = |v: [f64; 4], max: f64| round_n(v.into_iter().fold(f64::NEG_INFINITY, f64::max).clamp(0.0, max), 1);
    [low(xs, w), low(ys, h), high(xs, w), high(ys, h)]
}

/// The orientation model's input: the page as an ink map in a padded square.
pub fn orient_input(gray: &Gray) -> Tensor<f32> {
    let small = scaled(gray, ORIENT_SIDE);
    let mut out = Tensor::zeros(&[1, 1, ORIENT_SIDE, ORIENT_SIDE]);
    for y in 0..small.h {
        for (o, &v) in out.data[y * ORIENT_SIDE..].iter_mut().zip(small.row(y)) {
            *o = 1.0 - v as f32 / 255.0;
        }
    }
    out
}
