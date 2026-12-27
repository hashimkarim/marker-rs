//! What the picture of a page shows: the drawings of a scan, and where an
//! image's blank border ends.

use imgops::{Gray, Image, Rgb, connected_components, ink};
use pdfium::Mark;

use crate::geometry::{Box4, area, height, inside, width};
use crate::{BACKGROUND, Line, Page, Role};

/// The smallest size of a connected line drawing, in points: more than any
/// letter or bracket has.
const LONG: f64 = 40.0;
const SHORT: f64 = 20.0;

impl Page {
    /// Whether the page is one image, whose figures are no objects.
    pub fn is_scan(&self) -> bool {
        // Some scans are cut into strips from side to side.
        let is_strip = |m: &&Mark| m.is_image && width(&m.bbox) > 0.9 * self.size[0];
        self.marks.iter().filter(is_strip).map(|m| area(&m.bbox)).sum::<f64>() > BACKGROUND * self.area()
    }

    /// Replaces the marks of a scan with what its image shows: connected ink
    /// larger than text as drawings, and the rest as labels.
    pub fn read_scan(&mut self, image: &Gray) {
        let scale = [self.size[0] / image.w as f64, self.size[1] / image.h as f64];
        let mask = Image::from_vec(image.w, image.h, ink(image));
        let (_, found) = connected_components(&mask, true);
        self.marks.clear();
        self.has_scan = true;
        for c in found {
            let (x, y) = (c.left as f64 * scale[0], c.top as f64 * scale[1]);
            let bbox = [x, y, x + c.width as f64 * scale[0], y + c.height as f64 * scale[1]];
            let (short, long) = (width(&bbox).min(height(&bbox)), width(&bbox).max(height(&bbox)));
            if long >= LONG && short >= SHORT {
                let fill = Some([0, 0, 0, 255]);
                self.marks.push(Mark {
                    bbox,
                    is_image: false,
                    fill,
                    stroke: None,
                    is_slanted: true,
                    is_connector: false,
                });
            } else if long >= 3.0 {
                self.specks.push(bbox);
            }
        }
        // A text that was read where a drawing is was read wrongly.
        for line in &mut self.lines {
            let is_over = |m: &Mark| inside(&m.bbox, &line.bbox).max(inside(&line.bbox, &m.bbox)) > 0.3;
            if line.role != Role::Caption && self.marks.iter().any(is_over) {
                line.role = Role::Label;
            }
        }
        let is_read = |b: &Box4, l: &Line| l.role != Role::Label && inside(b, &l.bbox) > 0.5;
        let lines = &self.lines;
        self.specks.retain(|b| !lines.iter().any(|l| is_read(b, l)));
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
