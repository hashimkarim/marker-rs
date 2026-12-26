//! Small helpers from `marker/util.py`, and Python behaviour the port needs.

use std::sync::LazyLock;

use imgops::Rgb;
use pyext::strip;
use regex::Regex;

use crate::Result;

/// `\s` in Python's `re`, which also covers four control characters.
pub const PY_SPACE: &str = r"[\s\x1c-\x1f]";

/// Declares a lazily compiled regular expression. `\s` is written as `~`
/// where it has to mean what it does in Python.
#[macro_export]
macro_rules! regex {
    ($name:ident, $pattern:expr) => {
        static $name: std::sync::LazyLock<regex::Regex> =
            std::sync::LazyLock::new(|| regex::Regex::new(&$crate::util::pattern($pattern)).unwrap());
    };
}

/// Expands `~` for [`regex!`]; a literal tilde is `\x7e`.
pub fn pattern(p: &str) -> String {
    p.replace('~', PY_SPACE)
}

/// `int(s)`.
pub fn py_int(s: &str) -> Result<i64> {
    let t = strip(s);
    let (negative, digits) = match t.strip_prefix('-') {
        Some(d) => (true, d),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    let error = || format!("invalid literal for int() with base 10: '{s}'");
    let mut value: i64 = 0;
    let mut last = '_';
    for c in digits.chars() {
        if c == '_' && last != '_' {
            last = c;
            continue;
        }
        let digit = c.to_digit(10).ok_or_else(error)?;
        value = value.saturating_mul(10).saturating_add(digit as i64);
        last = c;
    }
    if last == '_' {
        return Err(error().into());
    }
    Ok(if negative { -value } else { value })
}

/// `parse_range_str`: `0,5-10,20` to sorted page numbers.
pub fn parse_range_str(s: &str) -> Result<Vec<i64>> {
    let mut pages = Vec::new();
    for part in s.split(',') {
        if part.contains('-') {
            let ends: Vec<&str> = part.split('-').collect();
            let [start, end] = ends[..] else {
                return Err(format!("too many values to unpack in page range {part:?}").into());
            };
            pages.extend(py_int(start)?..=py_int(end)?);
        } else {
            pages.push(py_int(part)?);
        }
    }
    pages.sort_unstable();
    pages.dedup();
    Ok(pages)
}

/// The area two boxes share.
pub fn intersection_area(a: &[f64; 4], b: &[f64; 4]) -> f64 {
    let w = (a[2].min(b[2]) - a[0].max(b[0])).max(0.0);
    let h = (a[3].min(b[3]) - a[1].max(b[1])).max(0.0);
    w * h
}

/// `unwrap_math`: drops the tags of a `<math>` that holds no maths.
pub fn unwrap_math(text: &str) -> String {
    regex!(MATH, r"(?s)^<math\b[^>]*>.*?</math>");
    regex!(TAGS, r"(?s)^~*<math\b[^>]*>|</math>~*\z");
    regex!(BREAKS, r"^~*\\\\~*|~*\\\\~*\z");
    regex!(TEXT, r"\\text[a-zA-Z]*~*\{(.*?)\}");
    if !MATH.is_match(text) {
        return text.into();
    }
    let inner = TAGS.replace_all(text, "");
    let inner = BREAKS.replace_all(&inner, "");
    let mut out = TEXT.replace_all(&inner, "$1").into_owned();
    for (from, to) in [("\\%", "%"), ("\\$", "$"), ("\\_", "_"), ("\\&", "&"), ("\\#", "#"), ("\\‰", "‰")] {
        out = out.replace(from, to);
    }
    if out.contains(['^', '_', '\\', '{', '}']) { text.into() } else { strip(&out).into() }
}

/// Collapses runs of blank lines.
pub(crate) fn collapse_blank_lines(text: &str) -> String {
    static BLANK_LINES: LazyLock<Regex> = LazyLock::new(|| Regex::new(&pattern(r"(?:\n~){3,}")).unwrap());
    BLANK_LINES.replace_all(text, "\n\n").into_owned()
}

/// Pillow's `Image.crop`: rounds the corners to whole pixels and fills what
/// lies outside the image with black.
pub fn crop(image: &Rgb, bbox: [f64; 4]) -> Rgb {
    let [x0, y0, x1, y1] = bbox.map(|v| pyext::round0(v) as i64);
    let (w, h) = ((x1 - x0).max(0) as usize, (y1 - y0).max(0) as usize);
    let mut out = Rgb::new(w, h, [0; 3]);
    let left = x0.clamp(0, image.w as i64);
    let right = x1.clamp(left, image.w as i64);
    for y in y0.max(0)..y1.min(image.h as i64) {
        let from = &image.row(y as usize)[left as usize..right as usize];
        let at = (left - x0) as usize;
        if !from.is_empty() {
            out.row_mut((y - y0) as usize)[at..at + from.len()].copy_from_slice(from);
        }
    }
    out
}
