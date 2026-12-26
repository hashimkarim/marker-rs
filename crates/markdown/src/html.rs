//! Finding HTML in Markdown.

use pyext::{is_alnum, split_lines, split_lines_keep};

use crate::pattern::re;

pub const BLOCK_TAGS: &str = "blockquote body dd del div dl dt fieldset form h1 h2 h3 h4 h5 h6 head hr html iframe ins li math noscript ol p pre script style table tfoot ul address article aside canvas figcaption figure footer header main nav section video";
pub const SPAN_TAGS: &str = "a abbr acronym b bdo big br button cite code dfn em i img input kbd label map object output q samp script select small span strong sub sup textarea time tt var";
const VOID_TAGS: [&str; 14] =
    ["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"];

/// The word at the start of `text`.
fn word(text: &str) -> &str {
    let end = text.find(|c: char| !is_alnum(c) && c != '_');
    &text[..end.unwrap_or(text.len())]
}

/// The tag at the start of a line, if it is one of `tags`, and whether it is
/// a closing tag.
fn leading_tag<'t>(line: &'t str, tags: &str) -> Option<(bool, &'t str)> {
    let read = |text: &'t str| {
        let text = text.strip_prefix('<')?;
        let (is_closing, text) = text.strip_prefix('/').map_or((false, text), |t| (true, t));
        let name = word(text);
        tags.split(' ').any(|t| t == name).then_some((is_closing, name))
    };
    let after_code = line.strip_prefix("</code>").filter(|rest| rest.starts_with("</pre>"));
    after_code.and_then(read).or_else(|| read(line))
}

fn is_void(tag: &str) -> bool {
    VOID_TAGS.iter().any(|void| tag.starts_with(void))
}

/// Whether as many tags are closed as opened, and in that order.
fn is_closed(tag: &str, text: &str) -> bool {
    if is_void(tag) {
        return true;
    }
    let open = format!("<{tag}");
    let mut count = 0;
    for line in split_lines(text) {
        let mut rest = line;
        while let Some(at) = rest.find(&open) {
            let Some(end) = rest[at..].find('>') else { break };
            count += 1;
            rest = &rest[at + end + 1..];
        }
    }
    if count != text.matches(&format!("</{tag}>")).count() {
        return false;
    }
    let first_close = text.find(&format!("</{tag}"));
    text.find(&open).is_some_and(|open| first_close.is_some_and(|close| open < close))
}

/// How many more tags are opened than closed.
fn imbalance(tag: &str, text: &str) -> i64 {
    if is_void(tag) {
        return 0;
    }
    let count = |start: &str| {
        let found = text.match_indices(start).filter(|(i, _)| word(&text[i + start.len()..]).is_empty());
        found.count() as i64
    };
    count(&format!("<{tag}")) - count(&format!("</{tag}"))
}

/// Whether text between two marks opens or closes a tag on one side only.
pub fn crosses_span(text: &str) -> bool {
    re!(fast TAG = format!("</?({})", SPAN_TAGS.replace(' ', "|")));
    text.contains('<') && pyext::len(text) >= 7 && TAG.captures_iter(text).any(|m| !is_closed(&m[1], text))
}

/// Replaces elements whose lines start with one of `tags`, with everything
/// nested in them.
pub fn replace_blocks(text: &str, tags: &str, mut new: impl FnMut(&str) -> String) -> String {
    let (mut open, mut current) = (0, None);
    let (mut block, mut out) = (String::new(), String::new());
    for line in split_lines_keep(text) {
        block.push_str(line);
        let mut is_element = false;
        if let Some((is_closing, tag)) = leading_tag(line, current.unwrap_or(tags)) {
            if !(is_closed(tag, line) || open == 0 && is_closing) {
                is_element = true;
                current = Some(tag);
                open += imbalance(tag, line);
            }
        } else if let Some(tag) = current.filter(|tag| line.contains(*tag)) {
            open += imbalance(tag, line);
        }
        if open == 0 {
            out.push_str(&if is_element { new(block.trim_end_matches('\n')) } else { std::mem::take(&mut block) });
            block.clear();
            current = None;
        }
    }
    out + &block
}

/// Replaces comments that stand between blank lines.
pub fn replace_comments(text: &str, mut new: impl FnMut(&str) -> String) -> String {
    let mut text = text.to_owned();
    let mut from = 0;
    while let Some(at) = text.get(from..).and_then(|t| t.find("<!--")) {
        let mut start = from + at;
        let Some(length) = text[start..].find("-->") else { break };
        let mut end = start + length + 3;
        from = end;
        let bytes = text.as_bytes();
        let spaces = bytes[..start].iter().rev().take(3).take_while(|b| **b == b' ').count();
        start -= spaces;
        if start == 1 && bytes[0] == b'\n' {
            start = 0;
        } else if start > 0 && !text[..start].ends_with("\n\n") {
            break;
        }
        end += bytes[end..].iter().take_while(|b| matches!(b, b' ' | b'\t')).count();
        let after = &text[end..];
        if !(after.is_empty() || after == "\n" || after.starts_with("\n\n")) {
            continue;
        }
        // The search goes on at the same count of characters as before.
        let position = pyext::len(&text[..from]);
        text = format!("{}{}{}", &text[..start], new(&text[start..end]), &text[end..]);
        from = text.char_indices().nth(position).map_or(text.len(), |(i, _)| i);
    }
    text
}
