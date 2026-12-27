//! Whether a page is a scan, and where an image's blank border ends.

use imgops::Rgb;
use pdfium::Mark;

use crate::geometry::{Box4, area, width};
use crate::{BACKGROUND, Page};

impl Page {
    /// Whether the page is one image, whose figures are no objects.
    pub fn is_scan(&self) -> bool {
        // Some scans are cut into strips from side to side.
        // What was read from a scan is hidden. Text that can be seen, more than
        // a stamp, has a picture as its background.
        let is_read = |m: &Mark| m.texts_after[0] <= m.texts_after[1] / 2;
        let is_strip = |m: &&Mark| m.is_image && is_read(m) && width(&m.bbox) > 0.9 * self.size[0];
        self.marks.iter().filter(is_strip).map(|m| area(&m.bbox)).sum::<f64>() > BACKGROUND * self.area()
    }
}

/// The part of `bbox` that is left without its blank border. Text of the
/// page that lies over the border, in `texts`, does not count.
pub fn trim(image: &Rgb, size: [f64; 2], bbox: &Box4, texts: &[Box4]) -> Box4 {
    const SAME: i32 = 12;
    let scale = [image.w as f64 / size[0], image.h as f64 / size[1]];
    let place = |b: &Box4| {
        let at = |v: f64, k: usize, end: usize| (v * scale[k]).round().clamp(0.0, end as f64) as usize;
        [at(b[0], 0, image.w), at(b[1], 1, image.h), at(b[2], 0, image.w), at(b[3], 1, image.h)]
    };
    let [mut l, mut t, mut r, mut b] = place(bbox);
    let hidden: Vec<[usize; 4]> = texts.iter().map(place).collect();
    let is_free = |x: usize, y: usize| !hidden.iter().any(|h| x >= h[0] && x < h[2] && y >= h[1] && y < h[3]);
    let mut color: Option<[u8; 3]> = None;
    let mut is_blank = |x: std::ops::Range<usize>, y: std::ops::Range<usize>| {
        for (x, y) in y.flat_map(|y| x.clone().map(move |x| (x, y))) {
            if !is_free(x, y) {
                continue;
            }
            let pixel = image.row(y)[x];
            let known = *color.get_or_insert(pixel);
            if pixel.iter().zip(known).any(|(a, b)| (i32::from(*a) - i32::from(b)).abs() > SAME) {
                return false;
            }
        }
        true
    };
    while t < b && is_blank(l..r, t..t + 1) {
        t += 1;
    }
    while b > t && is_blank(l..r, b - 1..b) {
        b -= 1;
    }
    while l < r && is_blank(l..l + 1, t..b) {
        l += 1;
    }
    while r > l && is_blank(r - 1..r, t..b) {
        r -= 1;
    }
    if l >= r || t >= b {
        return *bbox;
    }
    let pad = 1.0;
    [
        bbox[0].max(l as f64 / scale[0] - pad),
        bbox[1].max(t as f64 / scale[1] - pad),
        bbox[2].min(r as f64 / scale[0] + pad),
        bbox[3].min(b as f64 / scale[1] + pad),
    ]
}
