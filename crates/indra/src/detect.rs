//! Pre- and post-processing of the line detector.

use imgops::{Gray, Image, connected_components, resize_area, resize_linear};
use pyext::exp_f32;

use crate::Box5;
use crate::lines::Ink;

pub const OUT_STRIDE: usize = 2;
const CORE_X_SHRINK: f64 = 0.15;

/// `round(x)` with a floor of 1, for image sizes.
pub fn size(x: f64) -> usize {
    (x.round_ties_even() as usize).max(1)
}

/// The page at `long_side` pixels, as an ink map padded to a multiple of 32,
/// and its scale.
pub fn page_to_input(gray: &Gray, long_side: usize) -> (Ink, f64) {
    let scale = long_side as f64 / gray.w.max(gray.h) as f64;
    let (nw, nh) = (size(gray.w as f64 * scale), size(gray.h as f64 * scale));
    let resized;
    let small = if (nw, nh) == (gray.w, gray.h) {
        gray
    } else {
        resized = if scale < 1.0 { resize_area(gray, nw, nh) } else { resize_linear(gray, nw, nh) };
        &resized
    };
    let (pw, ph) = (nw.div_ceil(32) * 32, nh.div_ceil(32) * 32);
    let mut out = Image::new(pw, ph, 0f32);
    for y in 0..nh {
        for (o, &v) in out.row_mut(y).iter_mut().zip(small.row(y)) {
            *o = 1.0 - v as f32 / 255.0;
        }
    }
    (out, scale)
}

/// Boxes (x0, y0, x1, y1, score) in detector input pixels from the model's
/// core logit and its top and bottom distances.
pub fn decode(core: &Image<f32>, top: &[f32], bottom: &[f32]) -> Vec<Box5> {
    let prob: Vec<f32> = core.data.iter().map(|&v| 1.0 / (1.0 + exp_f32(-v))).collect();
    let mask = Image::from_vec(core.w, core.h, prob.iter().map(|&p| p > 0.5).collect());
    let (labels, components) = connected_components(&mask, false);
    let mut sums = vec![(0f64, 0f64, 0f64, 0u32); components.len()];
    for y in 0..core.h {
        let center = (y as f32 + 0.5) * OUT_STRIDE as f32;
        for (x, &label) in labels.row(y).iter().enumerate() {
            if label > 0 {
                let i = y * core.w + x;
                let s = &mut sums[label as usize - 1];
                s.0 += (center - top[i]) as f64;
                s.1 += (center + bottom[i]) as f64;
                s.2 += prob[i] as f64;
                s.3 += 1;
            }
        }
    }
    let stride = OUT_STRIDE as f64;
    components
        .iter()
        .zip(&sums)
        .filter(|(c, _)| c.area >= 2)
        .map(|(c, &(y0, y1, score, n))| {
            let n = n as f32 as f64;
            let (y0, y1) = (y0 / n, y1 / n);
            let height = (y1 - y0).max(1.0);
            let extra = (CORE_X_SHRINK * height).min(0.5 * height);
            let x0 = c.left as f64 * stride - extra;
            let x1 = (c.left + c.width) as f64 * stride + extra;
            [x0 as f32, y0 as f32, x1 as f32, y1 as f32, (score / n) as f32]
        })
        .collect()
}
