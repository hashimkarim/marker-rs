//! Text with inline maths as HTML.

use pyext::{html_escape, is_space, split_lines, strip};

use crate::regex;

/// The next `$$...$$` or `$...$` from `from` on: its range, its LaTeX and
/// whether it is a display formula.
fn next_math(text: &[char], from: usize) -> Option<(usize, usize, String, bool)> {
    let is = |i: usize, c: char| text.get(i) == Some(&c);
    for i in (from..text.len()).filter(|&i| text[i] == '$') {
        if is(i + 1, '$')
            && let Some(end) = (i + 3..text.len()).find(|&j| is(j, '$') && is(j + 1, '$'))
        {
            return Some((i, end + 2, text[i + 2..end].iter().collect(), true));
        }
        if i > 0 && text[i - 1] == '\\' || text.get(i + 1).is_none_or(|&c| is_space(c)) {
            continue;
        }
        let end = i + 1 + text[i + 1..].iter().position(|c| matches!(c, '$' | '\n'))?;
        let last = text[end - 1];
        if text[end] == '$' && end > i + 1 && !is_space(last) && last != '\\' {
            return Some((i, end + 1, text[i + 1..end].iter().collect(), false));
        }
    }
    None
}

/// Plain text with `$` maths as HTML, its lines joined by spaces.
pub fn format_inline_html(text: &str) -> String {
    let lines: Vec<&str> = split_lines(text).into_iter().map(strip).filter(|l| !l.is_empty()).collect();
    let joined: Vec<char> = lines.join(" ").chars().collect();
    let escape = |part: &[char]| html_escape(&part.iter().collect::<String>());
    let mut out = String::new();
    let mut last = 0;
    while let Some((start, end, latex, display)) = next_math(&joined, last) {
        out += &escape(&joined[last..start]);
        out += if display { "<math display=\"block\">" } else { "<math>" };
        out += &html_escape(strip(&latex));
        out += "</math>";
        last = end;
    }
    out + &escape(&joined[last..])
}

pub(super) fn format_list_html(text: &str) -> String {
    let lines: Vec<String> =
        split_lines(text).into_iter().map(strip).filter(|l| !l.is_empty()).map(format_inline_html).collect();
    if lines.is_empty() { String::new() } else { format!("<p>{}</p>", lines.join("<br>")) }
}

pub(super) fn display_math(latex: &str) -> String {
    format!("<p><math display=\"block\">{}</math></p>", html_escape(latex))
}

/// The HTML of one region's text.
pub(super) fn format_block_html(label: &str, text: &str) -> String {
    match label {
        _ if text.is_empty() => String::new(),
        "Table" | "TableOfContents" | "Form" if pyext::lstrip(text).starts_with("<table") => text.into(),
        "SectionHeader" | "Title" => format!("<h2>{}</h2>", format_inline_html(text)),
        "ListGroup" | "ListItem" => format_list_html(text),
        "Code" => format!("<pre><code>{}</code></pre>", html_escape(text)),
        _ => format!("<p>{}</p>", format_inline_html(text)),
    }
}

/// The lines of a paragraph as one, without spaces between CJK characters.
pub(super) fn join_lines<S: AsRef<str>>(lines: &[S]) -> String {
    let cjk = |c: char| matches!(c, '\u{3000}'..='\u{9fff}' | '\u{ff00}'..='\u{ffef}');
    let text: Vec<char> = ::indra::join_lines(lines).chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        if i > 0 && cjk(text[i - 1]) && is_space(text[i]) {
            let run = text[i..].iter().take_while(|&&c| is_space(c)).count();
            if let Some(n) = (1..=run).rev().find(|n| text.get(i + n).is_some_and(|&c| cjk(c))) {
                i += n;
                continue;
            }
        }
        out.push(text[i]);
        i += 1;
    }
    out
}

/// Whether a line starts a list item.
pub(super) fn starts_item(line: &str) -> bool {
    regex!(PREFIX, r"^~*(?:[-*•·▪▸◦‣⁃]|\d+[.)]|[a-zA-Z][.)])~+");
    PREFIX.is_match(line)
}

/// Whether the text ends in a sequence that repeats too often: the usual way
/// for a model's output to go wrong.
pub fn has_repeat_loop(text: &str) -> bool {
    const WINDOW: usize = 500;
    let text: Vec<char> = text.chars().collect();
    (1..=WINDOW / 2).take_while(|_| !text.is_empty()).any(|length| {
        // Python's slice stops at the start of a short text.
        let tail = &text[text.len().saturating_sub(length)..];
        let allowed = (4.0 * (1.0 + 3.0 / length as f64)) as usize;
        let repeats = text.rchunks(length).take_while(|chunk| *chunk == tail && chunk.len() == length).count();
        repeats > allowed
    })
}
