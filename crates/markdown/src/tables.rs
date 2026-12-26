//! Tables with `|` between the cells.

use pyext::strip;

use crate::pattern::{re, search, sub};
use crate::{CODE_SPAN, Markdown};

/// The cells of a row.
fn split_row(row: &str) -> Vec<String> {
    let row = strip(row);
    let row = row.strip_prefix('|').unwrap_or(row);
    let row = if row.ends_with("\\|") { row } else { row.strip_suffix('|').unwrap_or(row) };
    let (mut code_starts, mut code_ends) = (Vec::new(), Vec::new());
    let mut at = 0;
    while let Some(code) = search(&CODE_SPAN, row, at) {
        code_starts.push(code.get(2).expect("a code span has a text").start());
        at = code.get(0).expect("a match has a range").end();
        code_ends.push(at);
    }
    let is_border = |i: usize| {
        let is_in_code = row[..i].ends_with('`')
            && (code_starts.contains(&i) || !code_ends.contains(&i) && row[..i].matches('`').count() % 2 == 1);
        !row[..i].ends_with('\\') && !is_in_code
    };
    let mut cells = Vec::new();
    let mut start = 0;
    for (i, _) in row.match_indices('|').filter(|(i, _)| is_border(*i)) {
        cells.push(&row[start..i]);
        start = i + 1;
    }
    cells.push(&row[start..]);
    cells.into_iter().map(|cell| strip(cell).replace("\\|", "|")).collect()
}

pub fn do_tables(md: &mut Markdown, text: &str) -> String {
    re!(fancy TABLE = concat!(
        r"(?m)(?:(?<=\n)|\A\n?)^[ ]{0,3}(.*[|].*)[ ]*\n",
        r"^[ ]{0,3}((?:\| *:?-+:? *)+\|?\s?[ ]*\n|(?: *:?-+:? *\|)+(?: *:?-+:? *)?\s?[ ]*\n)",
        r"((?:^[ ]{0,3}(?! ).*\|.*[ ]*\n)*)"
    ));
    if !text.contains('|') {
        return text.into();
    }
    sub(&TABLE, text, |m| do_table(md, &m[1], &m[2], &m[3]).unwrap_or_else(|| m[0].to_owned()))
}

fn do_table(md: &mut Markdown, head: &str, underline: &str, body: &str) -> Option<String> {
    let align = |cell: String| {
        md.has_failed |= cell.is_empty();
        let side = match (cell.starts_with(':'), cell.ends_with(':')) {
            (true, true) => "center",
            (true, false) => "left",
            (false, true) => "right",
            (false, false) => return String::new(),
        };
        format!(" style=\"text-align:{side};\"")
    };
    let aligns: Vec<String> = split_row(underline).into_iter().map(align).collect();
    let head = split_row(head);
    if head.len() != aligns.len() {
        return None;
    }
    let mut row = |tag: &str, cells: Vec<String>| {
        let mut out = "<tr>\n".to_owned();
        for (cell, align) in cells.iter().map(String::as_str).chain(std::iter::repeat("")).zip(&aligns) {
            out += &format!("  <{tag}{align}>{}</{tag}>\n", md.do_spans(cell));
        }
        out + "</tr>\n"
    };
    let mut out = format!("<table>\n<thead>\n{}</thead>\n", row("th", head));
    let body = body.trim_matches('\n');
    if !body.is_empty() {
        out += "<tbody>\n";
        for line in body.split('\n') {
            out += &row("td", split_row(line));
        }
        out += "</tbody>\n";
    }
    Some(out + "</table>\n")
}
