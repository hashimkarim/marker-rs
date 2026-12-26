use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::schema::Font;
use pdfium::{Error, Result, TextPage};
use pyext::round0;

/// Name, flags, size bits, weight.
type FontKey = (Vec<u8>, i32, u64, i32);

/// Character data for one page, one entry per surviving PDFium character.
#[derive(Default)]
pub struct PageChars {
    pub codes: Vec<char>,
    pub rotations: Vec<f64>,
    pub boxes: Vec<[f64; 4]>,
    pub font_ids: Vec<usize>,
    pub fonts: Vec<Arc<Font>>,
    pub char_indices: Vec<usize>,
}

pub fn page_dimensions(page_bbox: &[f64; 4]) -> (f64, f64) {
    ((page_bbox[2] - page_bbox[0]).abs().ceil(), (page_bbox[3] - page_bbox[1]).abs().ceil())
}

/// `numpy.minimum` for non-NaN input.
fn np_min(a: f64, b: f64) -> f64 {
    if a < b { a } else { b }
}

fn np_max(a: f64, b: f64) -> f64 {
    if a > b { a } else { b }
}

pub fn get_chars(
    textpage: &TextPage,
    page_bbox: &[f64; 4],
    page_rotation: i32,
    quote_loosebox: bool,
) -> Result<PageChars> {
    let n = textpage.count_chars()?;
    let [x_start, y_start, ..] = *page_bbox;
    let (page_width, page_height) = page_dimensions(page_bbox);
    let mut out = PageChars::default();
    let mut buffer = Vec::new();
    let mut font_ids: HashMap<FontKey, usize> = HashMap::new();
    let mut previous: Option<(FontKey, usize)> = None;

    for i in 0..n {
        // Lone surrogates and out-of-range codes cannot be text
        let code = char::from_u32(textpage.unicode(i)).unwrap_or('\u{FFFD}');
        let rotation = textpage.angle(i);
        let loose = rotation == 0.0 && (code != '\'' || quote_loosebox);
        let [l, b, r, t] = if loose { textpage.loose_char_box(i) } else { textpage.char_box(i) }
            .ok_or_else(|| Error { message: "Failed to get charbox.".into(), code: None })?;

        let (name, flags) = textpage.font_info(i, &mut buffer);
        let size = textpage.font_size(i);
        let weight = textpage.font_weight(i);
        let font_id = match &previous {
            Some((key, id)) if key.0 == name && key.1 == flags && key.2 == size.to_bits() && key.3 == weight => *id,
            _ => {
                let key = (name.to_vec(), flags, size.to_bits(), weight);
                let id = *font_ids.entry(key.clone()).or_insert_with(|| {
                    out.fonts.push(Arc::new(Font {
                        name: String::from_utf8_lossy(name).into_owned(),
                        flags,
                        size,
                        weight,
                    }));
                    out.fonts.len() - 1
                });
                previous = Some((key, id));
                id
            }
        };

        let (cx_start, cx_end) = (l - x_start, r - x_start);
        let (ty_start, ty_end) = (page_height - (b - y_start), page_height - (t - y_start));
        let (x0, y0) = (np_min(cx_start, cx_end), np_min(ty_start, ty_end));
        let (x1, y1) = (np_max(cx_start, cx_end), np_max(ty_start, ty_end));
        let bbox = match page_rotation {
            90 => ordered(page_height - y1, x0, page_height - y0, x1),
            180 => ordered(page_width - x1, page_height - y1, page_width - x0, page_height - y0),
            270 => ordered(y0, page_width - x1, y1, page_width - x0),
            _ => [x0, y0, x1, y1],
        };

        out.codes.push(code);
        out.rotations.push(rotation);
        out.boxes.push(bbox);
        out.font_ids.push(font_id);
        out.char_indices.push(i);
    }
    Ok(out)
}

fn ordered(a: f64, b: f64, c: f64, d: f64) -> [f64; 4] {
    [np_min(a, c), np_min(b, d), np_max(a, c), np_max(b, d)]
}

/// Drops repeated words (same text, font and rotation at the same rounded
/// position), such as fake-bold double rendering.
pub fn deduplicate_chars(chars: PageChars) -> PageChars {
    let n = chars.codes.len();
    let mut seen = HashSet::new();
    let mut keep = vec![true; n];
    let mut all = true;
    let mut start = 0;
    while start < n {
        let mut end = start + 1;
        while end < n
            && !matches!(chars.codes[end - 1], '\u{2}' | '\n' | ' ')
            && chars.font_ids[end] == chars.font_ids[end - 1]
            && chars.rotations[end] == chars.rotations[end - 1]
        {
            end += 1;
        }
        let mut b = chars.boxes[start];
        for c in &chars.boxes[start + 1..end] {
            b = [np_min(b[0], c[0]), np_min(b[1], c[1]), np_max(b[2], c[2]), np_max(b[3], c[3])];
        }
        // `+ 0.0` folds negative zero, which Python treats as an equal key
        let key = (
            b.map(|v| (round0(v) + 0.0).to_bits()),
            chars.codes[start..end].to_vec(),
            (chars.rotations[start] + 0.0).to_bits(),
            chars.font_ids[start],
        );
        if !seen.insert(key) {
            keep[start..end].fill(false);
            all = false;
        }
        start = end;
    }
    if all {
        return chars;
    }
    fn filter<T: Clone>(values: &[T], keep: &[bool]) -> Vec<T> {
        values.iter().zip(keep).filter(|(_, k)| **k).map(|(v, _)| v.clone()).collect()
    }
    PageChars {
        codes: filter(&chars.codes, &keep),
        rotations: filter(&chars.rotations, &keep),
        boxes: filter(&chars.boxes, &keep),
        font_ids: filter(&chars.font_ids, &keep),
        char_indices: filter(&chars.char_indices, &keep),
        fonts: chars.fonts,
    }
}
