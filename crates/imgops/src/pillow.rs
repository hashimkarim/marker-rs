//! `PIL.Image.resize` and what is built on it, in Pillow's fixed-point
//! arithmetic.

use std::f64::consts::PI;

use crate::{Gray, Image};

const BITS: u32 = 32 - 8 - 2;

/// `PIL.Image.Resampling`
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Filter {
    Bilinear,
    Bicubic,
    Lanczos,
}

impl Filter {
    /// Half the width of the filter.
    fn support(self) -> f64 {
        match self {
            Filter::Bilinear => 1.0,
            Filter::Bicubic => 2.0,
            Filter::Lanczos => 3.0,
        }
    }

    fn at(self, x: f64) -> f64 {
        let sinc = |x: f64| if x == 0.0 { 1.0 } else { (x * PI).sin() / (x * PI) };
        match self {
            Filter::Lanczos if (-3.0..3.0).contains(&x) => sinc(x) * sinc(x / 3.0),
            Filter::Bilinear if x.abs() < 1.0 => 1.0 - x.abs(),
            Filter::Bicubic => {
                const A: f64 = -0.5;
                match x.abs() {
                    x if x < 1.0 => ((A + 2.0) * x - (A + 3.0)) * x * x + 1.0,
                    x if x < 2.0 => (((x - 5.0) * x + 8.0) * x - 4.0) * A,
                    _ => 0.0,
                }
            }
            _ => 0.0,
        }
    }
}

/// A pixel that can be a weighted sum of others.
pub trait Sample: Copy {
    const ZERO: Self;
    type Weight: Copy;

    fn weight(part: f64) -> Self::Weight;

    fn mix<'a>(pixels: impl Iterator<Item = &'a Self>, weights: &[Self::Weight]) -> Self
    where
        Self: 'a;
}

impl<const N: usize> Sample for [u8; N] {
    const ZERO: Self = [0; N];
    type Weight = i32;

    fn weight(part: f64) -> i32 {
        (part * f64::from(1 << BITS) + if part < 0.0 { -0.5 } else { 0.5 }) as i32
    }

    #[inline]
    fn mix<'a>(pixels: impl Iterator<Item = &'a Self>, weights: &[i32]) -> Self {
        let mut sums = [1i32 << (BITS - 1); N];
        for (pixel, weight) in pixels.zip(weights) {
            for (sum, &value) in sums.iter_mut().zip(pixel) {
                *sum += i32::from(value) * weight;
            }
        }
        sums.map(|s| (s >> BITS).clamp(0, 255) as u8)
    }
}

/// The wide types use the weights as they are.
macro_rules! wide {
    ($type:ty, $finish:expr) => {
        impl Sample for $type {
            const ZERO: Self = 0 as $type;
            type Weight = f64;

            fn weight(part: f64) -> f64 {
                part
            }

            fn mix<'a>(pixels: impl Iterator<Item = &'a Self>, weights: &[f64]) -> Self {
                $finish(pixels.zip(weights).fold(0.0, |sum, (&p, w)| sum + f64::from(p) * w))
            }
        }
    };
}

fn round(sum: f64) -> i32 {
    (if sum >= 0.0 { (sum + 0.5).floor() } else { -(sum.abs() + 0.5).floor() }) as i32
}

wide!(i32, round);
wide!(f32, |sum: f64| sum as f32);
// Pillow clips each of the two bytes on its own.
wide!(u16, |sum: f64| {
    let sum = round(sum);
    let byte = |v: i32| v.clamp(0, 255) as u8;
    u16::from_le_bytes([byte(sum % 256), byte(sum >> 8)])
});

/// For each of the `new` pixels that show the first `extent` of `old` ones, the
/// first old one it is made of, and their weights.
fn weights<T: Sample>(old: usize, extent: f64, new: usize, filter: Filter) -> Vec<(usize, Vec<T::Weight>)> {
    let scale = extent / new as f64;
    let stretch = scale.max(1.0);
    let support = filter.support() * stretch;
    let shrink = 1.0 / stretch;
    let one = |i: usize| {
        let center = (i as f64 + 0.5) * scale;
        let first = ((center - support + 0.5) as i64).max(0) as usize;
        let end = ((center + support + 0.5) as i64).min(old as i64) as usize;
        let mut parts: Vec<f64> = (first..end).map(|x| filter.at((x as f64 - center + 0.5) * shrink)).collect();
        let total: f64 = parts.iter().fold(0.0, |sum, p| sum + p);
        if total != 0.0 {
            parts.iter_mut().for_each(|p| *p /= total);
        }
        (first, parts.into_iter().map(T::weight).collect())
    };
    (0..new).map(one).collect()
}

fn resize_width<T: Sample>(image: &Image<T>, extent: f64, w: usize, filter: Filter) -> Image<T> {
    let columns = weights::<T>(image.w, extent, w, filter);
    let mut out = Image::new(w, image.h, T::ZERO);
    for y in 0..image.h {
        let row = image.row(y);
        for (pixel, (first, parts)) in out.row_mut(y).iter_mut().zip(&columns) {
            *pixel = T::mix(row[*first..].iter(), parts);
        }
    }
    out
}

fn resize_height<T: Sample>(image: &Image<T>, extent: f64, h: usize, filter: Filter) -> Image<T> {
    let mut out = Image::new(image.w, h, T::ZERO);
    for (y, (first, parts)) in weights::<T>(image.h, extent, h, filter).iter().enumerate() {
        for (x, pixel) in out.row_mut(y).iter_mut().enumerate() {
            *pixel = T::mix(image.data[first * image.w + x..].iter().step_by(image.w), parts);
        }
    }
    out
}

/// `image.resize((w, h), filter, box=(0, 0, *extent))`
fn resize_part<T: Sample>(image: &Image<T>, extent: [f64; 2], w: usize, h: usize, filter: Filter) -> Image<T> {
    let wide = |image: &Image<T>| resize_width(image, extent[0], w, filter);
    let high = |image: &Image<T>| resize_height(image, extent[1], h, filter);
    match (w as f64 == extent[0] && w == image.w, h as f64 == extent[1] && h == image.h) {
        (true, true) => image.clone(),
        (false, true) => wide(image),
        (true, false) => high(image),
        // Pillow starts with the height if it shrinks by more than twice as much.
        _ if h < image.h && image.h as i64 - h as i64 > 2 * (image.w as i64 - w as i64) => wide(&high(image)),
        _ => high(&wide(image)),
    }
}

/// `image.resize((w, h), filter)`
pub fn resize_pillow<T: Sample>(image: &Image<T>, w: usize, h: usize, filter: Filter) -> Image<T> {
    resize_part(image, [image.w as f64, image.h as f64], w, h, filter)
}

/// `image.resize((w, h), Image.Resampling.LANCZOS)`
pub fn resize_lanczos<T: Sample>(image: &Image<T>, w: usize, h: usize) -> Image<T> {
    resize_pillow(image, w, h, Filter::Lanczos)
}

/// `image.reduce((fx, fy))`: the mean of each cell of `fx` by `fy` pixels.
pub fn reduce(image: &Gray, fx: usize, fy: usize) -> Gray {
    let (w, h) = (image.w.div_ceil(fx), image.h.div_ceil(fy));
    let mut out = Image::new(w, h, 0);
    for y in 0..h {
        let rows = y * fy..((y + 1) * fy).min(image.h);
        for x in 0..w {
            let columns = x * fx..((x + 1) * fx).min(image.w);
            let count = (rows.len() * columns.len()) as u32;
            let sum: u32 = rows.clone().flat_map(|r| &image.row(r)[columns.clone()]).map(|&v| u32::from(v)).sum();
            // Pillow's division by a constant, which it works out in 32-bit floats
            let factor = (4294967296f32 / (count << 8) as f32) as u32;
            out.data[y * w + x] = ((sum + count / 2).wrapping_mul(factor) >> 24) as u8;
        }
    }
    out
}

/// `image.thumbnail((side, side))`: at most `side` pixels wide and high.
pub fn thumbnail(image: &Gray, side: usize) -> Gray {
    const REDUCING_GAP: f64 = 2.0;
    if side >= image.w && side >= image.h {
        return image.clone();
    }
    let aspect = image.w as f64 / image.h as f64;
    let nearest = |size: f64, off: &dyn Fn(f64) -> f64| {
        let (low, high) = (size.floor(), size.ceil());
        (if off(high) < off(low) { high } else { low }).max(1.0) as usize
    };
    let long = side as f64;
    let (w, h) = if 1.0 >= aspect {
        (nearest(long * aspect, &|n| (aspect - n / long).abs()), side)
    } else {
        (side, nearest(long / aspect, &|n| if n == 0.0 { 0.0 } else { (aspect - long / n).abs() }))
    };
    if (w, h) == (image.w, image.h) {
        return image.clone();
    }
    let factor = |old: usize, new: usize| ((old as f64 / new as f64 / REDUCING_GAP) as usize).max(1);
    let (fx, fy) = (factor(image.w, w), factor(image.h, h));
    // Pillow passes these on as 32-bit floats
    let extent = [image.w as f64 / fx as f64, image.h as f64 / fy as f64].map(|v| f64::from(v as f32));
    let small = if fx > 1 || fy > 1 { &reduce(image, fx, fy) } else { image };
    let small = Image::from_vec(small.w, small.h, small.data.iter().map(|&v| [v]).collect());
    let out = resize_part(&small, extent, w, h, Filter::Bicubic);
    Image::from_vec(w, h, out.data.into_iter().map(|[v]| v).collect())
}
