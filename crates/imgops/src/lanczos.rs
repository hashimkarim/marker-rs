//! `PIL.Image.resize` with the Lanczos filter, in Pillow's fixed-point
//! arithmetic.

use std::f64::consts::PI;

use crate::Rgb;

const BITS: u32 = 32 - 8 - 2;
/// Half the width of the filter.
const SUPPORT: f64 = 3.0;

fn filter(x: f64) -> f64 {
    let sinc = |x: f64| if x == 0.0 { 1.0 } else { (x * PI).sin() / (x * PI) };
    if (-SUPPORT..SUPPORT).contains(&x) { sinc(x) * sinc(x / SUPPORT) } else { 0.0 }
}

/// For each new pixel the first old one it is made of, and their weights.
fn weights(old: usize, new: usize) -> Vec<(usize, Vec<i32>)> {
    let scale = old as f64 / new as f64;
    let stretch = scale.max(1.0);
    let support = SUPPORT * stretch;
    let shrink = 1.0 / stretch;
    let one = |i: usize| {
        let center = (i as f64 + 0.5) * scale;
        let first = ((center - support + 0.5) as i64).max(0) as usize;
        let end = ((center + support + 0.5) as i64).min(old as i64) as usize;
        let mut parts: Vec<f64> = (first..end).map(|x| filter((x as f64 - center + 0.5) * shrink)).collect();
        let total: f64 = parts.iter().fold(0.0, |sum, p| sum + p);
        if total != 0.0 {
            parts.iter_mut().for_each(|p| *p /= total);
        }
        let fixed = |p: f64| (p * f64::from(1 << BITS) + if p < 0.0 { -0.5 } else { 0.5 }) as i32;
        (first, parts.into_iter().map(fixed).collect())
    };
    (0..new).map(one).collect()
}

fn mix<'a>(pixels: impl Iterator<Item = &'a [u8; 3]>, weights: &[i32]) -> [u8; 3] {
    let mut sums = [1i32 << (BITS - 1); 3];
    for (pixel, weight) in pixels.zip(weights) {
        for (sum, &value) in sums.iter_mut().zip(pixel) {
            *sum += i32::from(value) * weight;
        }
    }
    sums.map(|s| (s >> BITS).clamp(0, 255) as u8)
}

fn resize_width(image: &Rgb, w: usize) -> Rgb {
    let columns = weights(image.w, w);
    let mut out = Rgb::new(w, image.h, [0; 3]);
    for y in 0..image.h {
        let row = image.row(y);
        for (pixel, (first, parts)) in out.row_mut(y).iter_mut().zip(&columns) {
            *pixel = mix(row[*first..].iter(), parts);
        }
    }
    out
}

fn resize_height(image: &Rgb, h: usize) -> Rgb {
    let mut out = Rgb::new(image.w, h, [0; 3]);
    for (y, (first, parts)) in weights(image.h, h).iter().enumerate() {
        for (x, pixel) in out.row_mut(y).iter_mut().enumerate() {
            *pixel = mix(image.data[first * image.w + x..].iter().step_by(image.w), parts);
        }
    }
    out
}

/// `image.resize((w, h), Image.Resampling.LANCZOS)`
pub fn resize_lanczos(image: &Rgb, w: usize, h: usize) -> Rgb {
    match (w == image.w, h == image.h) {
        (true, true) => image.clone(),
        (false, true) => resize_width(image, w),
        (true, false) => resize_height(image, h),
        // Pillow starts with the height if it shrinks by more than twice as much.
        _ if h < image.h && image.h as i64 - h as i64 > 2 * (image.w as i64 - w as i64) => {
            resize_width(&resize_height(image, h), w)
        }
        _ => resize_height(&resize_width(image, w), h),
    }
}
