//! Right-to-left text: `flip` turns logical order into the order the glyphs
//! stand in, and back.

use pyext::{Bidi, bidirectional, category};
use unicode_normalization::UnicodeNormalization;

pub fn is_rtl(c: char) -> bool {
    matches!(bidirectional(c), Bidi::R | Bidi::Al)
}

pub fn has_rtl(text: &str) -> bool {
    text.chars().any(is_rtl)
}

/// More right-to-left than left-to-right letters.
fn rtl_base(text: &str) -> bool {
    let rtl = text.chars().filter(|&c| is_rtl(c)).count();
    let ltr = text.chars().filter(|&c| bidirectional(c) == Bidi::L).count();
    rtl > ltr
}

fn is_joined_mark(c: char) -> bool {
    matches!(category(c), "Mn" | "Me")
}

/// Presentation forms to base letters; no tatweel, no mark without a base.
pub fn normalize(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if matches!(c, '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFF}') {
            out.extend(std::iter::once(c).nfkc());
        } else if c != '\u{640}' && (!out.is_empty() || !is_joined_mark(c)) {
            out.push(c);
        }
    }
    out
}

/// Each character with the combining marks after it.
fn clusters(text: &str) -> Vec<&str> {
    let mut starts: Vec<usize> = text
        .char_indices()
        .enumerate()
        .filter(|(i, (_, c))| *i == 0 || !is_joined_mark(*c))
        .map(|(_, (i, _))| i)
        .collect();
    starts.push(text.len());
    starts.windows(2).map(|w| &text[w[0]..w[1]]).collect()
}

#[derive(Clone, Copy, PartialEq)]
enum Class {
    Rtl,
    Ltr,
    Neutral,
}

fn class(cluster: &str) -> Class {
    match cluster.chars().next().map(bidirectional) {
        Some(Bidi::R | Bidi::Al) => Class::Rtl,
        Some(Bidi::L | Bidi::En | Bidi::An) => Class::Ltr,
        _ => Class::Neutral,
    }
}

/// Spans from a `strong` cluster to the last one before a cluster of `stop`.
fn runs(classes: &[Class], strong: Class, stop: Class) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut open: Option<(usize, usize)> = None;
    for (i, &c) in classes.iter().enumerate() {
        if c == strong {
            open = Some((open.map_or(i, |o| o.0), i + 1));
        } else if c == stop {
            out.extend(open.take());
        }
    }
    out.extend(open);
    out
}

fn push_mirrored(cluster: &str, out: &mut String) {
    const PAIRS: [(char, char); 10] = [
        ('(', ')'),
        (')', '('),
        ('[', ']'),
        (']', '['),
        ('{', '}'),
        ('}', '{'),
        ('<', '>'),
        ('>', '<'),
        ('«', '»'),
        ('»', '«'),
    ];
    let first = cluster.chars().next().unwrap();
    let turned = match first {
        '‹' => '›',
        '›' => '‹',
        c => PAIRS.iter().find(|p| p.0 == c).map_or(c, |p| p.1),
    };
    out.push(turned);
    out.push_str(&cluster[first.len_utf8()..]);
}

/// Logical order to visual order, and back. `base_rtl`: the paragraph's
/// direction, when known.
pub fn flip(text: &str, mirror: bool, base_rtl: Option<bool>) -> String {
    if !has_rtl(text) {
        return text.to_owned();
    }
    let clusters = clusters(text);
    let classes: Vec<Class> = clusters.iter().map(|c| class(c)).collect();
    let mut out = String::with_capacity(text.len());
    let push = |c: &str, out: &mut String| if mirror { push_mirrored(c, out) } else { out.push_str(c) };
    if base_rtl.unwrap_or_else(|| rtl_base(text)) {
        // left-to-right runs keep their order, everything else reverses
        let mut end = clusters.len();
        for (a, b) in runs(&classes, Class::Ltr, Class::Rtl).into_iter().rev() {
            clusters[b..end].iter().rev().for_each(|c| push(c, &mut out));
            clusters[a..b].iter().for_each(|c| out.push_str(c));
            end = a;
        }
        clusters[..end].iter().rev().for_each(|c| push(c, &mut out));
    } else {
        let mut start = 0;
        for (a, b) in runs(&classes, Class::Rtl, Class::Ltr) {
            clusters[start..a].iter().for_each(|c| out.push_str(c));
            clusters[a..b].iter().rev().for_each(|c| push(c, &mut out));
            start = b;
        }
        clusters[start..].iter().for_each(|c| out.push_str(c));
    }
    out
}
