//! markdownify 1.2.4 with Marker's `Markdownify` overrides.

use std::collections::HashMap;

use pyext::{rstrip, strip};
use soup::{Id, Soup, StrKind};

use crate::Result;
use crate::regex;
use crate::util::{collapse_blank_lines, py_int};

/// What Marker's renderer sets on the converter.
#[derive(Clone, Debug)]
pub struct Options {
    pub paginate_output: bool,
    pub page_separator: String,
    pub inline_math_delimiters: [String; 2],
    pub block_math_delimiters: [String; 2],
    pub html_tables_in_markdown: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            paginate_output: false,
            page_separator: "-".repeat(48),
            inline_math_delimiters: ["$".into(), "$".into()],
            block_math_delimiters: ["$$".into(), "$$".into()],
            html_tables_in_markdown: false,
        }
    }
}

/// The enclosing tags that change how text is written.
#[derive(Clone, Copy, Default)]
struct Context {
    /// In a heading or a table cell.
    inline: bool,
    /// In preformatted text or code.
    no_format: bool,
    /// In a list item.
    item: bool,
}

regex!(HEADING, r"^h(\d+)");
regex!(BLANKS, r"[\t ]+");
regex!(ALL_BLANKS, r"[\t \r\n]+");
regex!(PRE_START, r"^[ \n]*\n");
regex!(BACKTICKS, "`+");
regex!(BRACKETS, r"[\[\]()]");

const HYPHENS: &str = "-—¬";
regex!(HYPHEN_END, &format!(r"(?s)[\p{{Ll}}|\d][{HYPHENS}]~?\n?\z"));
regex!(HYPHEN_SPLIT, &format!(r"[{HYPHENS}]~?\n?\z"));

fn heading(name: &str) -> Option<usize> {
    HEADING.captures(name).map(|c| c[1].parse().unwrap_or(usize::MAX))
}

fn strips_inside(name: Option<&str>) -> bool {
    let Some(name) = name else { return false };
    heading(name).is_some()
        || matches!(
            name,
            "p" | "blockquote"
                | "article"
                | "div"
                | "section"
                | "ol"
                | "ul"
                | "li"
                | "dl"
                | "dt"
                | "dd"
                | "table"
                | "thead"
                | "tbody"
                | "tfoot"
                | "tr"
                | "td"
                | "th"
        )
}

fn strips_outside(name: Option<&str>) -> bool {
    strips_inside(name) || name == Some("pre")
}

/// Leading blank, trailing blank, and the text between.
fn chomp(text: &str) -> (&'static str, &'static str, &str) {
    let blank = |yes| if yes { " " } else { "" };
    (blank(text.starts_with(' ')), blank(text.ends_with(' ')), strip(text))
}

fn wrap(text: String, cx: Context, open: &str, close: &str) -> String {
    if cx.no_format {
        return text;
    }
    let (prefix, suffix, body) = chomp(&text);
    if body.is_empty() { String::new() } else { format!("{prefix}{open}{body}{close}{suffix}") }
}

fn indent(text: &str, with: &str) -> String {
    let line = |l: &str| if l.is_empty() { String::new() } else { format!("{with}{l}") };
    text.split('\n').map(line).collect::<Vec<_>>().join("\n")
}

/// `strip(" \t\r\n")`.
fn trim_blanks(text: &str) -> &str {
    text.trim_matches([' ', '\t', '\r', '\n'])
}

fn title_part(title: &str) -> String {
    if title.is_empty() { String::new() } else { format!(" \"{}\"", title.replace('"', "\\\"")) }
}

fn escape_dollars(text: &str) -> String {
    text.replace('$', "\\$")
}

/// Marker escapes the same way everywhere.
fn escape(text: &str) -> String {
    escape_dollars(&text.replace('*', "\\*").replace('_', "\\_"))
}

struct Converter<'a> {
    soup: &'a Soup,
    options: &'a Options,
}

/// `MarkdownConverter.convert`.
pub fn convert(html: &str, options: &Options) -> Result<String> {
    let soup = Soup::parse(html);
    Converter { soup: &soup, options }.tag(0, Context::default())
}

impl Converter<'_> {
    fn name(&self, id: Id) -> &str {
        self.soup.name(id).unwrap_or("")
    }

    fn attr(&self, id: Id, name: &str) -> &str {
        self.soup.attr_str(id, name).unwrap_or("")
    }

    fn has_class(&self, id: Id, test: impl Fn(&[String]) -> bool) -> bool {
        matches!(self.soup.attr(id, "class"), Some(soup::AttrValue::List(l)) if test(l))
    }

    /// Whether white space at this node is dropped.
    fn ignored(&self, siblings: &[Id], i: usize, inside: bool) -> bool {
        let Some(text) = self.soup.string(siblings[i]) else { return false };
        if matches!(self.soup.string_kind(siblings[i]), Some(StrKind::Comment | StrKind::Doctype)) {
            return true;
        }
        if !strip(text).is_empty() {
            return false;
        }
        // An empty string counts as no sibling.
        let some = |id: Option<&Id>| id.is_some_and(|id| self.soup.string(*id) != Some(""));
        let (before, after) = (i.checked_sub(1).map(|i| &siblings[i]), siblings.get(i + 1));
        let outside = |id: Option<&Id>| strips_outside(id.and_then(|id| self.soup.name(*id)));
        inside && (!some(before) || !some(after)) || outside(before) || outside(after)
    }

    fn tag(&self, id: Id, cx: Context) -> Result<String> {
        let name = self.name(id);
        let inside = strips_inside(Some(name));
        let inner = Context {
            inline: cx.inline || heading(name).is_some() || matches!(name, "td" | "th"),
            no_format: cx.no_format || matches!(name, "pre" | "code" | "kbd" | "samp"),
            item: cx.item || name == "li",
        };
        let children = self.soup.children(id);
        let mut parts = Vec::new();
        for (i, child) in children.iter().enumerate() {
            if self.ignored(children, i, inside) {
                continue;
            }
            let part = match self.soup.string(*child) {
                Some(text) => self.text(text, id, children.get(i + 1)),
                None => self.tag(*child, inner)?,
            };
            if !part.is_empty() {
                parts.push(part);
            }
        }
        let text = if name == "pre" || self.soup.has_ancestor(id, &["pre"]) { parts.concat() } else { join(&parts) };
        self.convert(id, name, text, cx)
    }

    /// `process_text`, as Marker overrides it.
    fn text(&self, text: &str, parent: Id, next: Option<&Id>) -> String {
        let within = |names: &[&str]| names.contains(&self.name(parent)) || self.soup.has_ancestor(parent, names);
        let mut out = text.to_owned();
        if !within(&["pre"]) {
            out = BLANKS.replace_all(&out, " ").into_owned();
        }
        if !within(&["pre", "code", "kbd", "samp", "math"]) {
            out = escape(&out);
        }
        let ends_item =
            next.is_none_or(|n| self.soup.string(*n) == Some("") || matches!(self.soup.name(*n), Some("ul" | "ol")));
        if self.name(parent) == "li" && ends_item {
            out.truncate(rstrip(&out).len());
        }
        out
    }

    fn convert(&self, id: Id, name: &str, text: String, cx: Context) -> Result<String> {
        let function: String = name.to_lowercase().chars().map(|c| if "[]:-".contains(c) { '_' } else { c }).collect();
        Ok(match function.as_str() {
            "_document_" => text.trim_matches('\n').into(),
            "a" => self.link(id, &text, cx),
            "b" | "strong" => wrap(text, cx, "**", "**"),
            "em" | "i" => wrap(text, cx, "*", "*"),
            "del" | "s" => wrap(text, cx, "~~", "~~"),
            "sub" => wrap(text, cx, "<sub>", "</sub>"),
            "sup" => wrap(text, cx, "<sup>", "</sup>"),
            "blockquote" => {
                let text = trim_blanks(&text);
                if cx.inline {
                    format!(" {text} ")
                } else if text.is_empty() {
                    "\n".into()
                } else {
                    let quote = |l: &str| if l.is_empty() { ">".into() } else { format!("> {l}") };
                    format!("\n{}\n\n", text.split('\n').map(quote).collect::<Vec<_>>().join("\n"))
                }
            }
            "br" if cx.inline => text + " ",
            "br" => format!("  \n{text}"),
            "code" | "kbd" | "samp" => code(text, cx),
            "div" => {
                let is_page = self.has_class(id, |c| c.first().is_some_and(|c| c == "page"));
                if self.options.paginate_output && is_page {
                    let page = self.attr(id, "data-page-id");
                    format!("\n\n{{{page}}}{}\n\n{text}", self.options.page_separator)
                } else {
                    text
                }
            }
            "article" | "section" | "dl" => match strip(&text) {
                text if cx.inline => format!(" {text} "),
                "" => String::new(),
                text => format!("\n\n{text}\n\n"),
            },
            "dd" => match strip(&text) {
                text if cx.inline => format!(" {text} "),
                "" => "\n".into(),
                text => format!(":{}\n", &indent(text, "    ")[1..]),
            },
            "dt" => {
                let text = ALL_BLANKS.replace_all(strip(&text), " ");
                if cx.inline {
                    format!(" {text} ")
                } else if text.is_empty() {
                    "\n".into()
                } else {
                    format!("\n\n{text}\n")
                }
            }
            "hr" => "\n\n---\n\n".into(),
            "img" if cx.inline => self.attr(id, "alt").into(),
            "img" => {
                let title = title_part(self.attr(id, "title"));
                format!("![{}]({}{title})", self.attr(id, "alt"), self.attr(id, "src"))
            }
            "video" => self.video(id, text, cx),
            "list" | "ul" | "ol" => {
                let siblings = self.soup.parent(id).map_or(&[][..], |p| self.soup.children(p));
                let own = siblings.iter().position(|s| *s == id).map_or(0, |i| i + 1);
                let content = siblings[own..].iter().find(|s| match self.soup.string(**s) {
                    Some(t) => {
                        !matches!(self.soup.string_kind(**s), Some(StrKind::Comment | StrKind::Doctype))
                            && !strip(t).is_empty()
                    }
                    None => true,
                });
                let before_paragraph = content.is_some_and(|c| !matches!(self.soup.name(*c), Some("ul" | "ol")));
                if cx.item {
                    format!("\n{}", rstrip(&text))
                } else {
                    format!("\n\n{text}{}", if before_paragraph { "\n" } else { "" })
                }
            }
            "li" => self.item(id, &text)?,
            "p" => self.paragraph(id, text)?,
            "pre" => match text.as_str() {
                "" => text,
                _ => {
                    let body = PRE_START.replace(&text, "");
                    format!("\n\n```\n{}\n```\n\n", body.trim_end_matches([' ', '\n']))
                }
            },
            "q" => format!("\"{text}\""),
            "script" | "style" => String::new(),
            "table" => self.table(id)?,
            "caption" => format!("{}\n\n", strip(&text)),
            "figcaption" => format!("\n\n{}\n\n", strip(&text)),
            "td" | "th" => {
                format!(" {}{}", strip(&text).replace('\n', " "), " |".repeat(self.colspan(id)?))
            }
            "tr" => self.row(id, &text)?,
            "chem" => match strip(&text) {
                "" => String::new(),
                body => format!("\n```chem\n{body}\n```\n"),
            },
            "math" => {
                let body = strip(&text);
                if self.attr(id, "display") == "block" {
                    let [open, close] = &self.options.block_math_delimiters;
                    format!("\n{open}{body}{close}\n")
                } else {
                    let [open, close] = &self.options.inline_math_delimiters;
                    format!(" {open}{body}{close} ")
                }
            }
            "span" => match self.attr(id, "id") {
                "" => text,
                anchor => format!("<span id=\"{anchor}\">{text}</span>"),
            },
            _ => match heading(&function) {
                Some(_) if cx.inline => text,
                Some(n) => {
                    let hashes = "#".repeat(n.clamp(1, 6));
                    format!("\n\n{hashes} {}\n\n", ALL_BLANKS.replace_all(strip(&text), " "))
                }
                None => text,
            },
        })
    }

    fn link(&self, id: Id, text: &str, cx: Context) -> String {
        // The text was escaped as text already; Marker escapes it again here.
        let text = BRACKETS.replace_all(&escape(text), "\\$0").into_owned();
        if cx.no_format {
            return text;
        }
        let (prefix, suffix, body) = chomp(&text);
        let (href, title) = (self.soup.attr_str(id, "href"), self.attr(id, "title"));
        if body.is_empty() {
            return String::new();
        }
        if title.is_empty() && Some(body.replace("\\_", "_").as_str()) == href {
            return format!("<{body}>", body = href.unwrap());
        }
        match href {
            Some(href) if !href.is_empty() => format!("{prefix}[{body}]({href}{}){suffix}", title_part(title)),
            _ => body.into(),
        }
    }

    fn video(&self, id: Id, text: String, cx: Context) -> String {
        if cx.inline {
            return text;
        }
        let mut src = self.attr(id, "src");
        if src.is_empty() {
            let source = self.soup.find_all(id, &["source"]).into_iter().find(|s| self.soup.attr(*s, "src").is_some());
            src = source.map_or("", |s| self.attr(s, "src"));
        }
        match (src, self.attr(id, "poster")) {
            ("", "") => text,
            ("", poster) => format!("![{text}]({poster})"),
            (src, "") => format!("[{text}]({src})"),
            (src, poster) => format!("[![{text}]({poster})]({src})"),
        }
    }

    fn item(&self, id: Id, text: &str) -> Result<String> {
        let text = strip(text);
        if text.is_empty() {
            return Ok("\n".into());
        }
        let bullet = match self.soup.parent(id) {
            Some(list) if self.name(list) == "ol" => {
                let start = self.attr(list, "start");
                let numeric = !start.is_empty() && start.chars().all(pyext::is_numeric);
                let start = if numeric { py_int(start)? } else { 1 };
                let before = self.soup.children(list).iter().take_while(|c| **c != id);
                format!("{}. ", start + before.filter(|c| self.name(**c) == "li").count() as i64)
            }
            _ => "- ".into(),
        };
        Ok(format!("{bullet}{}\n", &indent(text, &" ".repeat(bullet.len()))[bullet.len()..]))
    }

    fn paragraph(&self, id: Id, text: String) -> Result<String> {
        if self.has_class(id, |c| c.iter().any(|c| c == "has-continuation")) {
            match self.soup.attr_str(id, "block-type") {
                Some("Text" | "TextInlineMath") => {
                    return Ok(if HYPHEN_END.is_match(&text) {
                        text[..HYPHEN_SPLIT.find(&text).map_or(text.len(), |m| m.start())].into()
                    } else {
                        text + " "
                    });
                }
                Some("ListGroup") => return Ok(text),
                Some(name) if name.parse::<crate::schema::BlockType>().is_ok() => {}
                other => return Err(format!("unknown block type {other:?}").into()),
            }
        }
        Ok(if text.is_empty() { text } else { text + "\n\n" })
    }

    /// `colspan` as markdownify reads it, which is only used outside tables.
    fn colspan(&self, id: Id) -> Result<usize> {
        let value = self.attr(id, "colspan");
        let digits = !value.is_empty() && value.chars().all(pyext::is_digit);
        Ok(if digits { py_int(value)?.clamp(1, 1000) as usize } else { 1 })
    }

    fn row(&self, id: Id, text: &str) -> Result<String> {
        let cells = self.soup.find_all(id, &["td", "th"]);
        let parent = self.soup.parent(id).unwrap_or(0);
        let kind = self.name(parent);
        let first_tag = |id: Id| {
            let siblings = self.soup.parent(id).map_or(&[][..], |p| self.soup.children(p));
            siblings.iter().find(|s| self.soup.name(**s).is_some()) == Some(&id)
        };
        let first = first_tag(id);
        let head = cells.iter().all(|c| self.name(*c) == "th")
            || kind == "thead" && self.soup.find_all(parent, &["tr"]).len() == 1;
        let table = self.soup.parent(parent).unwrap_or(0);
        let head_missing = first && (kind != "tbody" || self.soup.find_all(table, &["thead"]).is_empty());
        let mut columns = 0;
        for cell in &cells {
            columns += self.colspan(*cell)?;
        }
        let line = |cell: &str| format!("| {} |\n", vec![cell; columns].join(" | "));
        let (mut over, mut under) = (String::new(), String::new());
        if head && first {
            under = line("---");
        } else if head_missing || first && (kind == "table" || kind == "tbody" && first_tag(parent)) {
            over = line("") + &line("---");
        }
        Ok(format!("{over}|{text}\n{under}"))
    }

    fn table(&self, id: Id) -> Result<String> {
        if self.options.html_tables_in_markdown {
            return Ok(format!("\n\n{}\n\n", self.soup.html(id)));
        }
        let span = |cell: Id, name: &str| self.soup.attr_str(cell, name).map_or(Ok(1), py_int);
        let mut rows = Vec::new();
        for row in self.soup.find_all(id, &["tr"]) {
            let mut cells = Vec::new();
            for cell in self.soup.find_all(row, &["td", "th"]) {
                cells.push((cell, span(cell, "colspan")?, span(cell, "rowspan")?));
            }
            rows.push(cells);
        }
        let total_rows = rows.len();
        let mut from_above: HashMap<usize, i64> = HashMap::new();
        let mut total_cols = i64::MIN;
        for (i, cells) in rows.iter().enumerate() {
            let mut columns = from_above.get(&i).copied().unwrap_or(0);
            for (_, colspan, rowspan) in cells {
                columns = columns.saturating_add(*colspan);
                for r in i as i64 + 1..((i as i64).saturating_add(*rowspan)).min(total_rows as i64) {
                    let above = from_above.entry(r as usize).or_default();
                    *above = above.saturating_add(*colspan);
                }
            }
            total_cols = total_cols.max(columns);
        }
        let total_cols = total_cols.max(0) as usize;

        cores::memory::check(total_cols.saturating_mul(total_rows).saturating_mul(size_of::<Option<String>>()))?;
        let mut grid: Vec<Vec<Option<String>>> = vec![vec![None; total_cols]; total_rows];
        for (y, cells) in rows.iter().enumerate() {
            let mut x = 0;
            for &(cell, colspan, rowspan) in cells {
                while x < total_cols && grid[y][x].is_some() {
                    x += 1;
                }
                if x >= total_cols {
                    continue;
                }
                let value = self.cell_text(cell).replace(['\n', '|'], " ");
                let right = x.saturating_add(colspan.max(0) as usize).min(total_cols);
                for row in grid.iter_mut().skip(y).take(rowspan.max(0) as usize) {
                    row[x..right].fill(Some(String::new()));
                }
                if colspan > 0 && rowspan > 0 {
                    grid[y][x] = Some(strip(&value).into());
                }
                x = right;
            }
        }

        let mut widths = vec![0; total_cols];
        for row in &grid {
            for (width, cell) in widths.iter_mut().zip(row) {
                *width = (*width).max(cell.as_deref().map_or(0, pyext::len));
            }
        }
        let rule = format!("|{}|", widths.iter().map(|w| "-".repeat(w + 2)).collect::<Vec<_>>().join("|"));
        let mut lines = Vec::new();
        for row in &grid {
            let cell = |c: &Option<String>| c.clone().unwrap_or_default();
            if lines.is_empty() && row.iter().all(|c| cell(c).is_empty()) {
                continue;
            }
            let padded: Vec<String> = row
                .iter()
                .zip(&widths)
                .map(|(c, w)| format!(" {}{} ", cell(c), " ".repeat(w - pyext::len(&cell(c)))))
                .collect();
            lines.push(format!("|{}|", padded.join("|")));
            if lines.len() == 1 {
                lines.push(rule.clone());
            }
        }
        if total_rows == 1 {
            lines.push(rule);
        }
        Ok(format!("\n\n{}\n\n", lines.join("\n")))
    }

    /// `get_formatted_table_text`.
    fn cell_text(&self, cell: Id) -> String {
        let mut out = String::new();
        let mut after_break = true;
        for &child in self.soup.children(cell) {
            let part = match (self.soup.string(child), self.soup.name(child)) {
                (Some(text), _) if strip(text).is_empty() => continue,
                (Some(text), _) => escape_dollars(strip(text)),
                (_, Some("br")) => "<br>".into(),
                (_, Some("math")) => format!("${}$", self.soup.text(child, "", false)),
                _ => escape_dollars(&self.soup.html(child)),
            };
            let is_break = part == "<br>";
            if !is_break && !after_break {
                out.push(' ');
            }
            out.push_str(&part);
            after_break = is_break;
        }
        out
    }
}

/// Joins the parts, with at most one blank line between them.
fn join(parts: &[String]) -> String {
    let mut out = String::new();
    // Newlines at the end of `out` that came from the last part.
    let mut trailing = 0;
    for part in parts {
        let content = part.trim_start_matches('\n');
        let mut leading = part.len() - content.len();
        if trailing > 0 && leading > 0 {
            out.truncate(out.len() - trailing);
            leading = trailing.max(leading).min(2);
        }
        out.extend(std::iter::repeat_n('\n', leading));
        out.push_str(content);
        trailing = content.len() - content.trim_end_matches('\n').len();
    }
    out
}

fn code(text: String, cx: Context) -> String {
    if cx.no_format {
        return text;
    }
    let (prefix, suffix, body) = chomp(&text);
    if body.is_empty() {
        return String::new();
    }
    let longest = BACKTICKS.find_iter(body).map(|m| m.len()).max().unwrap_or(0);
    let fence = "`".repeat(longest + 1);
    let pad = if longest > 0 { " " } else { "" };
    format!("{prefix}{fence}{pad}{body}{pad}{fence}{suffix}")
}

/// `cleanup_text`.
pub fn cleanup(text: &str) -> String {
    regex!(CONTROLS, r"[\x00-\x08\x0b\x0c\x0e-\x1f]");
    regex!(NEWLINES, r"\n{3,}");
    let text = CONTROLS.replace_all(text, "");
    let text = NEWLINES.replace_all(&text, "\n\n");
    strip(&collapse_blank_lines(&text)).into()
}
