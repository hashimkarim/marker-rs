use crate::schema::Page;
use pyext::{category, rstrip};

const HYPHEN: char = '\u{2}';

/// Normalises spaces, line breaks and ligatures, and drops control characters.
pub fn postprocess_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push('\n');
            }
            '\n' | '\t' | HYPHEN | '\u{c}' => out.push(c),
            '\u{FFFE}' | '\u{FEFF}' | '\u{A0}' => out.push(' '),
            '\u{FB00}' => out.push_str("ff"),
            '\u{FB01}' => out.push_str("fi"),
            '\u{FB02}' => out.push_str("fl"),
            '\u{FB03}' => out.push_str("ffi"),
            '\u{FB04}' => out.push_str("ffl"),
            '\u{FB05}' | '\u{FB06}' => out.push_str("st"),
            _ if !category(c).starts_with('C') => out.push(c),
            _ => {}
        }
    }
    out
}

/// Resolves PDFium's hyphen marker, either keeping the hyphen and line break
/// or joining the word.
pub fn handle_hyphens(text: &str, keep_hyphens: bool) -> String {
    if keep_hyphens {
        return text.replace(HYPHEN, "-\n");
    }
    let mut out = String::with_capacity(text.len());
    let mut found = false;
    for c in text.chars() {
        if c == HYPHEN {
            found = true;
        } else if found {
            match c {
                '\n' | '\r' => {}
                ' ' | '\u{FFFE}' | '\u{FEFF}' | '\u{A0}' => {
                    out.truncate(rstrip(&out).len());
                    out.push('\n');
                    found = false;
                }
                _ => out.push(c),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// `sort_blocks`: top to bottom in bands, left to right within a band.
pub fn sort_by_position<T>(items: Vec<T>, bbox: impl Fn(&T) -> [f64; 4]) -> Vec<T> {
    let tolerance = 1.25;
    let mut keyed: Vec<(f64, f64, T)> = items
        .into_iter()
        .map(|item| {
            let b = bbox(&item);
            ((b[1] / tolerance).round_ties_even() * tolerance, b[0], item)
        })
        .collect();
    keyed.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap().then(a.1.partial_cmp(&b.1).unwrap()));
    keyed.into_iter().map(|(_, _, item)| item).collect()
}

pub fn merge_text(page: &mut Page, sort: bool, hyphens: bool) -> String {
    if sort {
        page.blocks = sort_by_position(std::mem::take(&mut page.blocks), |b| b.bbox.0);
    }
    let mut text = String::new();
    for block in &page.blocks {
        let mut block_text = String::new();
        for line in &block.lines {
            let line_text: String = line.spans.iter().map(|s| s.text.as_str()).collect();
            block_text.push_str(rstrip(&postprocess_text(&line_text)));
            block_text.push('\n');
        }
        text.push_str(rstrip(&block_text));
        text.push_str("\n\n");
    }
    handle_hyphens(&text, hyphens)
}
