//! Line crops for the recognizers: ink maps (0 = paper, 1 = ink) at a fixed
//! text scale and margin.

use imgops::{Gray, Image, resize_area, resize_linear, widen_linear_f32};

use crate::Box5;
use crate::session::{Tensor, allowed};

pub type Ink = Image<f32>;

const PAD_Y: f64 = 0.2;
pub const PAD_X: f64 = 0.3;
const WIDTH_MULTIPLE: usize = 8;
const MIN_BATCH_WIDTH: usize = 32;

/// `np.percentile` at 2, 50 and 98 of the pixels, from their histogram.
fn percentiles(cumulative: &[usize; 256]) -> [f64; 3] {
    let n = cumulative[255];
    let level = |i: usize| cumulative.partition_point(|&c| c <= i) as f64;
    [0.02, 0.5, 0.98].map(|q| {
        let x = q * (n - 1) as f64;
        let i = x.floor();
        let g = x - i;
        let (lo, hi) = (level(i as usize), level((i as usize + 1).min(n - 1)));
        let d = hi - lo;
        if g >= 0.5 { hi - d * (1.0 - g) } else { lo + d * g }
    })
}

/// Light text on a dark ground: the bright tail of the line box is the longer
/// one.
pub fn is_dark_line(gray: &Gray, b: &Box5) -> bool {
    let [x0, y0, x1, y1] = [b[0], b[1], b[2], b[3]].map(|v| v as f64 as i64);
    let clip = |v: i64| v.max(0) as usize;
    let (left, right) = (clip(x0), clip((x1 + 1).min(gray.w as i64)));
    let (top, bottom) = (clip(y0), clip((y1 + 1).min(gray.h as i64)));
    if left >= right || top >= bottom {
        return false;
    }
    let mut counts = [0usize; 256];
    for y in top..bottom {
        for &v in &gray.row(y)[left..right] {
            counts[v as usize] += 1;
        }
    }
    let mut total = 0;
    for c in &mut counts {
        total += *c;
        *c = total;
    }
    let [lo, median, hi] = percentiles(&counts);
    hi - median > 2.0 * (median - lo) + 8.0
}

/// Page pixels of a line's crop: left, top, width, height.
fn crop_area(b: &Box5, window: usize) -> (i64, i64, usize, usize) {
    let pad_y = (window as f64 * (1.0 + 2.0 * PAD_Y) - 1.0) / 2.0;
    let [x0, y0, x1, y1] = [b[0], b[1], b[2], b[3]].map(f64::from);
    let h = (y1 - y0).max(1.0);
    let (left, top) = ((x0 - PAD_X * h).floor() as i64, (y0 - pad_y * h).floor() as i64);
    let (right, bottom) = ((x1 + PAD_X * h).ceil() as i64, (y1 + pad_y * h).ceil() as i64);
    (left, top, (right - left).max(1) as usize, (bottom - top).max(1) as usize)
}

fn scaled_width(w: usize, h: usize, height: usize) -> usize {
    (((w * height) as f64 / h as f64).round_ties_even() as usize).clamp(WIDTH_MULTIPLE, 4096)
}

/// The width of a line's crop at `height` pixels.
pub fn crop_width(b: &Box5, height: usize) -> usize {
    let (_, _, w, h) = crop_area(b, 1);
    scaled_width(w, h, height)
}

/// One line as an ink map of `window * height` rows. `window` > 1 keeps the
/// text scale and adds the page above and below.
pub fn crop_line(gray: &Gray, b: &Box5, height: usize, window: usize, dark: Option<bool>) -> Ink {
    let height = height * window;
    let (ix0, iy0, cw, ch) = crop_area(b, window);
    let (ix1, iy1) = (ix0 + cw as i64, iy0 + ch as i64);
    let (sx0, sy0) = (ix0.max(0), iy0.max(0));
    let (sx1, sy1) = (ix1.min(gray.w as i64), iy1.min(gray.h as i64));
    let dark = dark.unwrap_or_else(|| is_dark_line(gray, b));
    let mut crop = Gray::new(cw, ch, if dark { 0 } else { 255 });
    if sx1 > sx0 && sy1 > sy0 {
        for y in sy0..sy1 {
            crop.row_mut((y - iy0) as usize)[(sx0 - ix0) as usize..(sx1 - ix0) as usize]
                .copy_from_slice(&gray.row(y as usize)[sx0 as usize..sx1 as usize]);
        }
    }
    let width = scaled_width(cw, ch, height);
    let resized = if ch > height { resize_area(&crop, width, height) } else { resize_linear(&crop, width, height) };
    let ink = |v: u8| {
        let level = v as f32 / 255.0;
        if dark { level } else { 1.0 - level }
    };
    Image::from_vec(width, height, resized.data.into_iter().map(ink).collect())
}

/// [`crop_line`] of every box, on `threads` threads.
pub fn crop_lines(
    gray: &Gray,
    boxes: &[Box5],
    height: usize,
    window: usize,
    dark: Option<&[bool]>,
    threads: usize,
) -> Vec<Ink> {
    parallel(boxes.len(), threads, |i| crop_line(gray, &boxes[i], height, window, dark.map(|d| d[i])))
}

/// `[f(0), f(1), ..., f(n - 1)]`, computed on up to `threads` threads.
pub fn parallel<T: Send>(n: usize, threads: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let threads = allowed(threads).min(n);
    if threads <= 1 {
        return (0..n).map(f).collect();
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut done: Vec<(usize, T)> = std::thread::scope(|scope| {
        let work = || {
            let mut out = Vec::new();
            loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if i >= n {
                    return out;
                }
                out.push((i, f(i)));
            }
        };
        let handles: Vec<_> = (1..threads).map(|_| scope.spawn(work)).collect();
        let mut done = work();
        for h in handles {
            done.extend(h.join().unwrap_or_else(|e| std::panic::resume_unwind(e)));
        }
        done
    });
    done.sort_by_key(|d| d.0);
    done.into_iter().map(|d| d.1).collect()
}

/// Ink maps resized to `scale` times their width.
pub fn widen(line: &Ink, scale: f64) -> Ink {
    let w = (line.w as f64 * scale).round_ties_even() as usize;
    widen_linear_f32(line, w.max(WIDTH_MULTIPLE))
}

/// Right-pads ink maps to one width: ([B, 1, H, W], widths [B]).
pub fn pad_batch(lines: &[&Ink]) -> (Tensor<f32>, Tensor<i64>) {
    let h = lines[0].h;
    let w = lines.iter().map(|l| l.w).max().unwrap().max(MIN_BATCH_WIDTH).div_ceil(WIDTH_MULTIPLE) * WIDTH_MULTIPLE;
    let mut out = Tensor::zeros(&[lines.len(), 1, h, w]);
    for (i, line) in lines.iter().enumerate() {
        for y in 0..h {
            let at = (i * h + y) * w;
            out.data[at..at + line.w].copy_from_slice(line.row(y));
        }
    }
    (out, Tensor::new(&[lines.len()], lines.iter().map(|l| l.w as i64).collect()))
}

/// Groups lines into batches of similar width, narrowest first.
pub fn width_batches(widths: &[usize], max_batch: usize, max_ratio: f64, max_area: usize) -> Vec<Vec<usize>> {
    const MIN_WIDTH: usize = 64;
    let mut order: Vec<usize> = (0..widths.len()).collect();
    order.sort_by_key(|&i| widths[i]);
    let mut batches: Vec<Vec<usize>> = Vec::new();
    for i in order {
        let width = widths[i].max(MIN_WIDTH);
        match batches.last_mut() {
            Some(b)
                if b.len() < max_batch
                    && width as f64 <= max_ratio * widths[b[0]].max(MIN_WIDTH) as f64
                    && (b.len() + 1) * width <= max_area =>
            {
                b.push(i)
            }
            _ => batches.push(vec![i]),
        }
    }
    batches
}

/// The recognizers' batches: up to 64 lines and 64 x 640 pixel columns.
pub fn line_batches(widths: &[usize]) -> Vec<Vec<usize>> {
    width_batches(widths, 64, 1.3, 64 * 640)
}
