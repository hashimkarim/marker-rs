//! Text runs of a PDF page, and the checks that decide whether to trust them.
//! Boxes are points of the rendered page with a top-left origin.

use std::collections::HashMap;

use imgops::Gray;
use pdfium::{PAGEOBJ_TEXT, Page};
use pyext::{category, is_alpha, is_space, split_ws};

use crate::Result;
use crate::rtl::is_rtl;

const MAX_INVISIBLE: f64 = 0.05;
const MAX_BAD_CHARS: f64 = 0.005;
const MAX_NO_INK: f64 = 0.03;
const MAX_VISUAL_RTL: f64 = 0.25;
const MIN_RTL_PAIRS: usize = 20;
/// Grey level below which a pixel counts as ink.
const DARK: u8 = 224;
const INVISIBLE: i32 = 3;

/// One run between the line breaks that PDFium generates.
#[derive(Clone, Debug)]
pub struct Run {
    pub bbox: [f64; 4],
    pub text: String,
    /// in PDF order
    pub chars: Vec<(char, [f64; 4])>,
    /// quarter turns from upright
    pub quarter: usize,
    /// place in the page's content order
    pub seq: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Distrust {
    Invisible(f64),
    NoText,
    BrokenFontMap,
    VisualRtl,
    NoInk(f64),
}

impl std::fmt::Display for Distrust {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Distrust::Invisible(share) => write!(f, "invisible text {:.0}% (OCR layer)", share * 100.0),
            Distrust::NoText => f.write_str("no text layer"),
            Distrust::BrokenFontMap => f.write_str("broken font map"),
            Distrust::VisualRtl => f.write_str("right-to-left text in visual order"),
            Distrust::NoInk(share) => write!(f, "{:.0}% of text runs have no ink", share * 100.0),
        }
    }
}

/// Character counts of a page.
#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub chars: usize,
    /// not upright
    pub rotated: usize,
    bad: usize,
    quarters: [usize; 4],
    /// steps between neighbours down and to the side
    steps: (usize, usize),
    /// runs dropped for codes that are not text
    pub bad_runs: usize,
}

impl Stats {
    /// The quarter turn of most characters.
    pub fn page_turn(&self) -> usize {
        let mut k = 1;
        for i in 2..4 {
            if self.quarters[i] > self.quarters[k] {
                k = i;
            }
        }
        if self.quarters[k] as f64 > 0.5 * self.chars.max(1) as f64 { k } else { 0 }
    }

    /// Upright characters that run top to bottom.
    pub fn is_vertical(&self) -> bool {
        self.steps.0 >= 30 && self.steps.0 > 2 * self.steps.1
    }
}

/// How a page is turned to be read: its characters stand upright after `turn`
/// quarter turns, and its boxes are given after `frame` of them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Turn {
    pub turn: usize,
    pub frame: usize,
}

#[derive(Clone, Debug, Default)]
pub struct TextLayer {
    /// upright runs in content order
    pub runs: Vec<Run>,
    /// why the layer is not trusted
    pub distrust: Option<Distrust>,
    pub stats: Stats,
    pub how: Turn,
    /// runs at other quarter turns
    pub rotated: Vec<Run>,
    /// runs whose codes are not text
    pub rejected: Vec<Run>,
    /// digits that may be another symbol's glyph
    pub symbols: Vec<[f32; 4]>,
}

fn is_bad(c: char) -> bool {
    match category(c) {
        "Co" | "Cs" | "Cn" => true,
        "Cc" => c != '\t',
        _ => c == '\u{FFFD}',
    }
}

/// The rendered page's frame.
struct Frame {
    /// PDF page space to rendered points
    affine: [[f64; 3]; 2],
    size: (f64, f64),
}

impl Frame {
    fn of(page: &Page) -> Frame {
        const UNITS: f64 = 1000.0; // per point: keeps PDFium's integers precise
        let size = (page.width() as f64, page.height() as f64);
        let device = ((size.0 * UNITS).round_ties_even() as i32, (size.1 * UNITS).round_ties_even() as i32);
        let at = |x: f64, y: f64| {
            let (dx, dy) = page.to_device(device, x, y);
            [dx as f64 / UNITS, dy as f64 / UNITS]
        };
        let (o, x, y) = (at(0.0, 0.0), at(1.0, 0.0), at(0.0, 1.0));
        Frame { affine: [0, 1].map(|i| [x[i] - o[i], y[i] - o[i], o[i]]), size }
    }

    /// A page-space box (l, b, r, t) on the rendered page after `turn` quarter
    /// turns.
    fn place(&self, [l, b, r, t]: [f64; 4], turn: usize) -> [f64; 4] {
        let (w, h) = self.size;
        let mut out = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
        for (x, y) in [(l, b), (r, b), (l, t), (r, t)] {
            let [px, py] = self.affine.map(|m| m[0] * x + m[1] * y + m[2]);
            let (px, py) = match turn {
                1 => (h - py, px),
                2 => (w - px, h - py),
                3 => (py, w - px),
                _ => (px, py),
            };
            out = [out[0].min(px), out[1].min(py), out[2].max(px), out[3].max(py)];
        }
        out
    }

    /// Quarter turns counter-clockwise of a baseline at PDFium's angle.
    fn quarter(&self, angle: f64) -> Option<usize> {
        let (x, y) = (angle.cos(), angle.sin());
        let [[a, b, _], [c, d, _]] = self.affine;
        let q = (-c * x + d * y).atan2(a * x - b * y) / (std::f64::consts::PI / 2.0);
        let k = q.round_ties_even();
        ((q - k).abs() < 0.01).then(|| (k as i64).rem_euclid(4) as usize)
    }
}

fn runs_of(page: &Page, how: Turn) -> Result<(Vec<Run>, Stats)> {
    struct Char {
        c: char,
        quarter: usize,
        raw: [f64; 4],
    }
    let frame = Frame::of(page);
    let text = page.text_page()?;
    let n = text.count_chars()?;
    let mut stats = Stats::default();
    let mut chars: Vec<Char> = Vec::new();
    let mut breaks: Vec<usize> = Vec::new();
    let mut quarters: HashMap<u64, Option<usize>> = HashMap::new();
    let mut quarter = 0;
    let mut i = 0;
    while i < n {
        let at = i;
        let unit = text.unicode(i);
        let c = match unit {
            0xD800..=0xDBFF if i + 1 < n && (0xDC00..=0xDFFF).contains(&text.unicode(i + 1)) => {
                i += 1;
                char::from_u32(0x10000 + ((unit - 0xD800) << 10) + (text.unicode(i) - 0xDC00))
            }
            _ => char::from_u32(unit),
        };
        i += 1;
        let c = match c.unwrap_or('\u{FFFD}') {
            '\r' | '\n' => {
                breaks.push(chars.len());
                continue;
            }
            '\u{2}' => '-', // PDFium's mark for a hyphen at a line break
            c => c,
        };
        if !is_space(c) {
            stats.chars += 1;
            stats.bad += usize::from(is_bad(c));
            let angle = text.angle(at);
            let q = *quarters.entry(angle.to_bits()).or_insert_with(|| frame.quarter(angle));
            if let Some(q) = q {
                stats.quarters[q] += 1;
            }
            stats.rotated += usize::from(q != Some(how.turn));
            let Some(q) = q else {
                breaks.push(chars.len());
                continue;
            };
            quarter = (q + 4 - how.turn) % 4;
        }
        let raw = text.char_box(at).ok_or("Failed to get charbox.")?;
        chars.push(Char { c, quarter, raw });
    }
    if chars.is_empty() {
        return Ok((Vec::new(), stats));
    }
    let boxes: Vec<[f64; 4]> = chars.iter().map(|c| frame.place(c.raw, 0)).collect();
    let center = |b: &[f64; 4]| ((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0);
    let (w, h) = frame.size;
    // characters beyond a crop box are not on the page
    let visible: Vec<bool> = boxes
        .iter()
        .map(|b| {
            let (x, y) = center(b);
            (0.0..=w).contains(&x) && (0.0..=h).contains(&y)
        })
        .collect();
    let mut joined = vec![true; chars.len()];
    breaks.iter().filter(|&&b| b < chars.len()).for_each(|&b| joined[b] = false);
    for i in 1..chars.len() {
        let (a, b) = (&chars[i - 1], &chars[i]);
        if !joined[i] || a.quarter != 0 || b.quarter != 0 || is_space(a.c) || is_space(b.c) {
            continue;
        }
        let size = (boxes[i - 1][3] - boxes[i - 1][1]).max(1e-3);
        let (from, to) = (center(&boxes[i - 1]), center(&boxes[i]));
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        if dx.abs() > 3.0 * size || dy.abs() > 3.0 * size {
            continue; // a jump to another run
        }
        stats.steps.0 += usize::from(dy > 0.3 * size && dx.abs() < 0.3 * size);
        stats.steps.1 += usize::from(dx.abs() > 0.3 * size && dy.abs() < 0.3 * size);
    }
    let boxes: Vec<[f64; 4]> =
        if how.frame == 0 { boxes } else { chars.iter().map(|c| frame.place(c.raw, how.frame)).collect() };
    let mut cuts = breaks;
    cuts.extend((1..chars.len()).filter(|&i| chars[i].quarter != chars[i - 1].quarter));
    cuts.push(chars.len());
    cuts.sort_unstable();
    cuts.dedup();
    let mut runs: Vec<Run> = Vec::new();
    let mut start = 0;
    for end in cuts {
        let part: Vec<(char, [f64; 4])> =
            (start..end).filter(|&i| visible[i]).map(|i| (chars[i].c, boxes[i])).collect();
        let mut quarter = chars.get(start).map_or(0, |c| c.quarter);
        start = end;
        let ink: Vec<&[f64; 4]> = part.iter().filter(|(c, _)| !is_space(*c)).map(|(_, b)| b).collect();
        let (Some(first), Some(last)) = (ink.first(), ink.last()) else { continue };
        let bbox = ink.iter().fold(**first, |u, b| [u[0].min(b[0]), u[1].min(b[1]), u[2].max(b[2]), u[3].max(b[3])]);
        let text: String = part.iter().map(|c| c.0).collect();
        if how.frame != how.turn && quarter == 0 && ink.len() > 1 {
            // a horizontal run of a vertical page is a sideways line
            let (from, to) = (center(first), center(last));
            quarter = usize::from((to.1 - from.1).abs() > 2.0 * (to.0 - from.0).abs());
        }
        let text = split_ws(&text).collect::<Vec<_>>().join(" ");
        runs.push(Run { bbox, text, chars: part, quarter, seq: runs.len() });
    }
    Ok((runs, stats))
}

/// Neighbouring right-to-left letters in runs, and the share of them that step
/// left to right.
fn visual_rtl(runs: &[Run]) -> (usize, f64) {
    let (mut pairs, mut right) = (0, 0);
    for w in runs.iter().flat_map(|r| r.chars.windows(2)) {
        if is_rtl(w[0].0) && is_rtl(w[1].0) {
            pairs += 1;
            right += usize::from(w[1].1[0] + w[1].1[2] > w[0].1[0] + w[0].1[2]);
        }
    }
    (pairs, right as f64 / pairs.max(1) as f64)
}

/// Share of the runs without a dark pixel; the image has one pixel per point.
fn no_ink(gray: &Gray, runs: &[Run]) -> f64 {
    let empty = runs
        .iter()
        .filter(|r| {
            let [x0, y0, x1, y1] = r.bbox.map(|v| v as i64);
            let (left, right) = (x0.max(0) as usize, (x1 + 1).clamp(0, gray.w as i64) as usize);
            let (top, bottom) = (y0.max(0) as usize, (y1 + 1).clamp(0, gray.h as i64) as usize);
            left >= right || !(top..bottom).any(|y| gray.row(y)[left..right].iter().any(|&v| v < DARK))
        })
        .count();
    empty as f64 / runs.len().max(1) as f64
}

/// Boxes of digits that may be a symbol's glyph: in a symbolic font, or in
/// another font than the characters on both sides.
fn symbol_digits(page: &Page, frame: usize) -> Result<Vec<[f32; 4]>> {
    let text = page.text_page()?;
    let n = text.count_chars()?;
    let units: Vec<u32> = (0..n).map(|i| text.unicode(i)).collect();
    let blank = |i: usize| char::from_u32(units[i]).is_some_and(is_space);
    let mut fonts: HashMap<usize, (Vec<u8>, i32)> = HashMap::new();
    let mut buffer = Vec::new();
    let mut font = |i: usize| {
        fonts
            .entry(i)
            .or_insert_with(|| {
                let (name, flags) = text.font_info(i, &mut buffer);
                (name.to_vec(), flags)
            })
            .clone()
    };
    let height = |i: usize| text.loose_char_box(i).map_or(0.0, |b| b[3] - b[1]);
    let after = |i: usize, step: i64| usize::try_from(i as i64 + step).ok().filter(|&j| j < n);
    let place = Frame::of(page);
    let mut out = Vec::new();
    for i in (0..n).filter(|&i| (0x30..=0x39).contains(&units[i])) {
        let (name, flags) = font(i);
        // a smaller digit than its neighbours is a real super- or subscript
        let seen = |side: i64| (1..=3).map_while(|d| after(i, side * d)).find(|&j| !blank(j));
        let sized: Vec<usize> = [-1, 1].into_iter().filter_map(seen).collect();
        if !sized.is_empty() && height(i) < 0.85 * sized.iter().map(|&j| height(j)).fold(f64::MIN, f64::max) {
            continue;
        }
        let near: Vec<usize> = [-1, 1].into_iter().filter_map(|s| after(i, s)).filter(|&j| !blank(j)).collect();
        if (flags & 4 != 0 || (!near.is_empty() && near.iter().all(|&j| font(j).0 != name)))
            && let Some(raw) = text.char_box(i)
        {
            out.push(place.place(raw, frame).map(|v| v as f32));
        }
    }
    Ok(out)
}

/// The text layer of a page and the verdict on it. `check`: the page at one
/// pixel per point, turned like the runs.
pub fn read_text_layer(page: &Page, check: &Gray, how: Turn) -> Result<TextLayer> {
    let mut layer = TextLayer { how, ..TextLayer::default() };
    let objects = page.objects(&[PAGEOBJ_TEXT], 4)?;
    let invisible = objects.iter().filter(|o| o.text_render_mode() == INVISIBLE).count();
    let share = invisible as f64 / objects.len().max(1) as f64;
    if share > MAX_INVISIBLE {
        layer.distrust = Some(Distrust::Invisible(share));
        return Ok(layer);
    }
    let (runs, stats) = runs_of(page, how)?;
    layer.stats = stats;
    (layer.rotated, layer.runs) = runs.into_iter().partition(|r| r.quarter != 0);
    if layer.runs.is_empty() {
        layer.distrust = Some(Distrust::NoText);
        return Ok(layer);
    }
    if layer.stats.bad as f64 > MAX_BAD_CHARS * layer.stats.chars.max(1) as f64 {
        // a lone run of bad codes can be a symbol; words with bad codes mean
        // that the other codes are wrong too
        let (bad, sound): (Vec<Run>, Vec<Run>) = layer.runs.iter().cloned().partition(|r| r.text.chars().any(is_bad));
        layer.stats.bad_runs = bad.len();
        if sound.is_empty() || bad.iter().any(|r| r.text.contains(is_alpha)) {
            layer.distrust = Some(Distrust::BrokenFontMap);
            return Ok(layer);
        }
        (layer.rejected, layer.runs) = (bad, sound);
    }
    let (pairs, share) = if how.frame == how.turn { visual_rtl(&layer.runs) } else { (0, 0.0) };
    if pairs >= MIN_RTL_PAIRS && share > MAX_VISUAL_RTL {
        layer.distrust = Some(Distrust::VisualRtl);
    } else {
        let empty = no_ink(check, &layer.runs);
        layer.distrust = (empty > MAX_NO_INK).then_some(Distrust::NoInk(empty));
    }
    if layer.distrust.is_some() {
        layer.rejected.clear();
    } else {
        layer.symbols = symbol_digits(page, how.frame).unwrap_or_default();
    }
    Ok(layer)
}
