//! White space and letters of texts, as their style asks for them.

use super::{BoxRef, Kind};
use crate::css::property::Property as P;

fn is_inline_text(child: &BoxRef) -> bool {
    child.is_text() || child.is_kind(Kind::Inline)
}

/// Collapses spaces. Tells whether a space that follows would collapse.
pub fn process_whitespace(new: &BoxRef, is_after_space: bool) -> bool {
    let mut is_after_space = is_after_space;
    if new.is_text() {
        let text = new.text();
        if text.is_empty() {
            return is_after_space;
        }
        let white_space = new.get(P::WhiteSpace);
        let mut text = text.replace("\r\n", "\n").replace('\r', "\n");
        let collapses = white_space.is_any(&["normal", "nowrap", "pre-line"]);
        if collapses {
            text = join_lines(&text);
        }
        if white_space.is_any(&["normal", "nowrap"]) {
            text = text.replace('\n', " ");
        }
        if collapses {
            text = join_spaces(&text);
            let ends_with_space = text.ends_with(' ');
            if is_after_space && text.starts_with(' ') {
                text.remove(0);
                new.has_leading_space.set(true);
            }
            is_after_space = ends_with_space;
        } else {
            is_after_space = false;
        }
        new.set_text(&text);
    } else {
        for child in new.children().iter() {
            if is_inline_text(child) {
                let is_space = process_whitespace(child, is_after_space);
                if new.is_in_flow() && child.is_in_flow() {
                    is_after_space = is_space;
                }
            } else if child.is_in_flow() {
                is_after_space = false;
            }
        }
    }
    is_after_space && !new.is_running()
}

/// Removes tabs and spaces around the ends of lines, and empty lines.
fn join_lines(text: &str) -> String {
    let mut joined = String::with_capacity(text.len());
    let mut lines = text.split('\n').peekable();
    let mut is_first = true;
    while let Some(line) = lines.next() {
        let mut line = line;
        if !is_first {
            line = line.trim_start_matches([' ', '\t']);
        }
        if lines.peek().is_some() {
            line = line.trim_end_matches([' ', '\t']);
        }
        if !is_first {
            joined.push('\n');
        }
        joined.push_str(line);
        is_first = false;
    }
    joined
}

fn join_spaces(text: &str) -> String {
    let mut joined = String::with_capacity(text.len());
    let mut is_space = false;
    for c in text.chars() {
        let was_space = std::mem::replace(&mut is_space, c == ' ' || c == '\t');
        match (was_space, is_space) {
            (true, true) => {}
            (false, true) => joined.push(' '),
            _ => joined.push(c),
        }
    }
    joined
}

pub fn process_text_transform(new: &BoxRef) {
    if new.is_text() {
        let text = new.text();
        let transform = new.get(P::TextTransform);
        let mut changed = match transform.text() {
            "uppercase" => text.to_uppercase(),
            "lowercase" => text.to_lowercase(),
            "capitalize" => capitalize(&text),
            "full-width" => text.chars().map(widen).collect(),
            _ => text.to_string(),
        };
        if new.is(P::Hyphens, "none") {
            changed = changed.replace('\u{ad}', "");
        }
        if changed != *text {
            new.set_text(&changed);
        }
    } else if !new.is_running() {
        for child in new.children().iter().filter(|c| is_inline_text(c)) {
            process_text_transform(child);
        }
    }
}

fn widen(c: char) -> char {
    match c {
        ' ' => '\u{3000}',
        '-' => '\u{2212}',
        '!'..='~' => char::from_u32(c as u32 + 0xfee0).unwrap_or(c),
        _ => c,
    }
}

fn capitalize(text: &str) -> String {
    let mut is_in_word = false;
    let mut capitalized = String::with_capacity(text.len());
    for c in text.chars() {
        let category = pyext::category(c);
        if !is_in_word && category.starts_with(['L', 'N']) {
            is_in_word = true;
            capitalized.extend(c.to_uppercase());
            continue;
        }
        if category.starts_with('Z') {
            is_in_word = false;
        }
        capitalized.push(c);
    }
    capitalized
}
