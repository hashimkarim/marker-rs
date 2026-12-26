//! Markdown to HTML as markdown2 2.5.6 does it with its `tables` extra.
//!
//! Like the original, this rewrites the text step by step. What later steps
//! must not touch is hidden behind a name, and put back at the end.

mod emphasis;
mod html;
mod links;
mod pattern;
mod tables;

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use fancy_regex::Captures;
use pyext::{rstrip, split_lines, split_lines_keep};

use pattern::{re, search, sub};

/// What `markdown2.markdown(text, extras=["tables"])` returns, or `None`
/// where it raises an error.
pub fn markdown(text: &str) -> Option<String> {
    let mut md = Markdown::default();
    md.escapes = "\\`*_{}[]()>#+-.!".chars().map(|c| (c.to_string(), md.hide(&c.to_string()))).collect();
    let html = md.convert(text);
    (!md.has_failed).then_some(html)
}

/// The state of one conversion.
#[derive(Default)]
struct Markdown {
    /// What stands behind each name.
    hidden: HashMap<String, String>,
    /// The same for the texts of images, which are put back last.
    hidden_spans: Vec<(String, String)>,
    /// The names of HTML blocks.
    blocks: std::collections::HashSet<String>,
    /// What a backslash protects, in the order it is looked for.
    escapes: Vec<(String, String)>,
    code: Vec<(String, String)>,
    urls: HashMap<String, String>,
    titles: HashMap<String, String>,
    list_level: usize,
    item_ends_in_blank_line: bool,
    has_failed: bool,
}

fn name(text: &str) -> String {
    let half = |salt: u8| {
        let mut hasher = DefaultHasher::new();
        (salt, text).hash(&mut hasher);
        hasher.finish()
    };
    format!("md5-{:016x}{:016x}", half(0), half(1))
}

fn escape_quotes(text: &str) -> String {
    text.replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Replaces tabs up to the next multiple of four characters.
fn expand_tabs(text: &str) -> String {
    if !text.contains('\t') {
        return text.into();
    }
    let expand = |line: &str| {
        let (mut out, mut width) = (String::new(), 0);
        for c in line.chars() {
            let count = if c == '\t' { 4 - width % 4 } else { 1 };
            out.extend(std::iter::repeat_n(if c == '\t' { ' ' } else { c }, count));
            width += count;
        }
        out
    };
    split_lines(text).into_iter().map(expand).collect::<Vec<_>>().join("\n")
}

/// Removes the least indentation that lines have, within bounds.
fn outdent(text: &str, most: Option<&str>) -> String {
    let indent = |line: &str| line[..line.len() - line.trim_start_matches([' ', '\t']).len()].to_owned();
    let indents = split_lines(text).into_iter().map(|line| (!line.is_empty()).then(|| indent(line)));
    let indents: Vec<Option<String>> = indents.collect();
    if indents.iter().all(Option::is_none) {
        return text.into();
    }
    let mut common = indents.iter().flatten().filter(|i| i.as_str() >= " ").min().map_or(" ", String::as_str);
    common = most.map_or(common, |most| common.min(most));
    let mut out = String::new();
    for (line, own) in split_lines_keep(text).into_iter().zip(&indents) {
        let less = own.as_deref().filter(|own| *own < common).unwrap_or("");
        out.push_str(line.strip_prefix(common).or_else(|| line.strip_prefix(less)).unwrap_or(line));
    }
    out
}

const MARKER: &str = r"(?:[*+-]|\d+\.)";

fn list_pattern(is_ordered: bool, is_nested: bool) -> String {
    let (own, other) = if is_ordered { (r"(?:\d+\.)", "(?:[*+-])") } else { ("(?:[*+-])", r"(?:\d+\.)") };
    let start = if is_nested { "(?sm)^" } else { r"(?sm)(?:(?<=\n\n)|\A\n?)" };
    format!(
        r"{start}((([ ]{{0,3}})({own})[ \t]+(?! *\4 ))(?:.+?)(\z|\n{{2,}}(?=\S)(?![ \t]*{own}[ \t]+)|\n+(?=\3{other}[ \t]+)))"
    )
}

impl Markdown {
    /// A name that stands for `text` until the end.
    fn hide(&mut self, text: &str) -> String {
        let name = name(text);
        self.hidden.entry(name.clone()).or_insert_with(|| text.into());
        name
    }

    fn hide_span(&mut self, text: String) -> String {
        let name = name(&text);
        if !self.hidden_spans.iter().any(|(n, _)| *n == name) {
            self.hidden_spans.push((name.clone(), text));
        }
        name
    }

    fn hide_block(&mut self, html: &str) -> String {
        let name = self.hide(html);
        let out = format!("\n\n{name}\n\n");
        self.blocks.insert(name);
        out
    }

    fn hide_code(&mut self, text: &str) -> String {
        let text = pyext::html_escape_text(text);
        let name = self.hide(&text);
        if !self.code.iter().any(|(t, _)| *t == text) {
            self.code.push((text, name.clone()));
        }
        name
    }

    /// Keeps `*` and `_` from being taken for emphasis.
    fn protect_marks(&self, text: &str) -> String {
        text.replace('*', &name("*")).replace('_', &name("_"))
    }

    /// Puts everything back but the texts of images.
    fn show(&self, text: &str) -> String {
        re!(fast NAME = "md5-[0-9a-f]{32}");
        let mut text = text.to_owned();
        let mut is_done = false;
        while !is_done {
            is_done = true;
            text = NAME
                .replace_all(&text, |m: &regex::Captures| match self.hidden.get(&m[0]) {
                    Some(shown) => {
                        is_done = false;
                        shown.clone()
                    }
                    None => m[0].to_owned(),
                })
                .into_owned();
        }
        text
    }

    fn show_spans(&self, text: &str, with_code: bool) -> String {
        let mut text = text.to_owned();
        loop {
            let before = text.clone();
            for (name, shown) in &self.hidden_spans {
                text = text.replace(name, shown);
            }
            for (shown, name) in self.code.iter().filter(|_| with_code) {
                text = text.replace(name, shown);
            }
            if text == before {
                return text;
            }
        }
    }

    fn convert(&mut self, text: &str) -> String {
        let text = text.replace("\r\n", "\n").replace('\r', "\n") + "\n\n";
        let text = self.clear_blank_lines(&expand_tabs(&text));
        let text = self.hide_html(&text);
        let text = self.take_link_definitions(&text);
        let text = self.do_blocks(&text);
        let text = self.show_spans(&self.show(&text), false);
        // Python forgets what it hid in the texts of images.
        self.show(&text) + "\n"
    }

    fn clear_blank_lines(&self, text: &str) -> String {
        re!(fast BLANK = r"(?m)^[ \t]+$");
        BLANK.replace_all(text, "").into_owned()
    }

    /// Hides block-level HTML, which must not get into paragraphs.
    fn hide_html(&mut self, text: &str) -> String {
        const TAGS: &str = "blockquote|div|dl|fieldset|form|h[1-6]|head|iframe|math|noscript|ol|p|pre|script|style|table|ul|address|article|aside|canvas|figcaption|figure|footer|header|main|nav|section|video";
        re!(fancy ELEMENT = format!(r"(?m)(^<({TAGS})(?!\w)(.*\n)*?.*</\2>[ \t]*(?=\n+|\z))"));
        re!(fancy RULE = r"(?:(?<=\n\n)|\A\n?)([ ]{0,3}<hr(?!\w)[^<>]*?/?>[ \t]*(?=\n{2,}|\z))");
        re!(fast ANY_TAG = r"(?s)^.*?<\S.*?>");
        if !text.contains('<') {
            return text.into();
        }
        let text = html::replace_blocks(text, html::BLOCK_TAGS, |html| self.hide_block(html));
        let text = sub(&ELEMENT, &text, |m| self.hide_block(&m[1]));
        let mut text = html::replace_blocks(&text, html::SPAN_TAGS, |html| {
            let html = self.do_spans(html);
            self.has_failed |= !ANY_TAG.is_match(&html);
            self.hide_block(&html)
        });
        if text.contains("<hr") {
            text = sub(&RULE, &text, |m| self.hide_block(&m[1]));
        }
        html::replace_comments(&text, |html| self.hide_block(html))
    }

    /// Removes and remembers `[id]: url "title"`.
    fn take_link_definitions(&mut self, text: &str) -> String {
        re!(fancy DEFINITION = concat!(
            r"(?m)^[ ]{0,3}\[(.+)\]:[ \t]*\n?[ \t]*<?(.+?)>?[ \t]*",
            r#"(?:\n?[ \t]*(?<=\s)['"(]([^\n]*)['")][ \t]*)?(?:\n+|\z)"#
        ));
        sub(&DEFINITION, text, |m| {
            let id = m[1].to_lowercase();
            if let Some(title) = m.get(3).filter(|t| !t.as_str().is_empty()) {
                self.titles.insert(id.clone(), title.as_str().into());
            }
            self.urls.insert(id, self.escape_text(&m[2]));
            String::new()
        })
    }

    fn do_blocks(&mut self, text: &str) -> String {
        re!(fancy RULE = r"(?m)^[ ]{0,3}([-_*])[ ]{0,2}(\1[ ]{0,2}){2,}$");
        let text = self.do_headers(text);
        let text = sub(&RULE, &text, |_| "\n<hr />\n".into());
        let text = self.do_lists(&text);
        let text = self.do_code_blocks(&text);
        let text = self.do_quotes(&text);
        let text = self.hide_html(&text);
        self.do_paragraphs(&text)
    }

    fn do_headers(&mut self, text: &str) -> String {
        re!(fancy HEADER = concat!(
            r"(?m)(^(.+)[ \t]{0,99}\n(=+|-+)[ \t]*\n+)|",
            r"(^(\#{1,6})[ \t]*(.+?)[ \t]{0,99}(?<!\\)\#*\n+)"
        ));
        sub(&HEADER, text, |m| {
            let (level, title) = match m.get(3) {
                Some(line) if line.as_str() == "-" => return m[1].into(),
                Some(line) => (if line.as_str().starts_with('=') { 1 } else { 2 }, &m[2]),
                None => (m[5].len(), &m[6]),
            };
            format!("<h{level}>{}</h{level}>\n\n", self.do_spans(title))
        })
    }

    fn do_lists(&mut self, text: &str) -> String {
        re!(fancy BULLETS = list_pattern(false, false));
        re!(fancy NUMBERS = list_pattern(true, false));
        re!(fancy NESTED_BULLETS = list_pattern(false, true));
        re!(fancy NESTED_NUMBERS = list_pattern(true, true));
        let mut text = text.to_owned();
        let mut from = 0;
        loop {
            let kinds = if self.list_level > 0 { [&NESTED_BULLETS, &NESTED_NUMBERS] } else { [&BULLETS, &NUMBERS] };
            let found = kinds.into_iter().filter_map(|re| search(re, &text, from));
            let Some(found) = found.min_by_key(|m| m.get(0).map(|m| m.start())) else { break };
            let range = found.get(0).expect("a match has a range").range();
            let new = self.do_list(&found[1], &found[4]);
            from = range.start + new.len();
            text.replace_range(range, &new);
        }
        tables::do_tables(self, &text)
    }

    fn do_list(&mut self, list: &str, marker: &str) -> String {
        re!(fancy ITEM = format!(
            r"(?sm)(\n)?(^[ \t]*)({MARKER})[ \t]+((?:.*?)(\n{{1,2}}))(?=\n*(\z|\2({MARKER})[ \t]+))"
        ));
        let (tag, start) = match marker.strip_suffix('.') {
            None => ("ul", String::new()),
            Some("1") => ("ol", String::new()),
            Some(number) => ("ol", format!(" start=\"{number}\"")),
        };
        self.list_level += 1;
        self.item_ends_in_blank_line = false;
        let list = format!("{}\n", list.trim_end_matches('\n'));
        let items = sub(&ITEM, &list, |m| self.do_item(m));
        self.list_level -= 1;
        let end = if self.list_level > 0 { "\n" } else { "\n\n" };
        format!("<{tag}{start}>\n{items}</{tag}>{end}")
    }

    fn do_item(&mut self, found: &Captures) -> String {
        let item = &found[4];
        let html = if found.get(1).is_some() || item.contains("\n\n") || self.item_ends_in_blank_line {
            self.do_blocks(&outdent(item, Some("    ")))
        } else {
            let item = self.do_lists(&outdent(item, None));
            self.do_spans(item.strip_suffix('\n').unwrap_or(&item))
        };
        self.item_ends_in_blank_line = found[5].len() == 2;
        format!("<li>{html}</li>\n")
    }

    fn do_code_blocks(&mut self, text: &str) -> String {
        re!(fancy CODE = concat!(
            r"(?m)(?:\n\n|\A\n?)((?:(?:[ ]{4}|\t).*\n+)+)((?=^[ ]{0,4}\S)|\z)",
            r"(?!([^<]|<(/?)span)*</code>)"
        ));
        re!(fast INDENT = r"(?m)^(\t|[ ]{1,4})");
        sub(&CODE, text, |m| {
            let code = expand_tabs(&INDENT.replace_all(&m[1], ""));
            format!("\n<pre><code>{}\n</code></pre>\n", self.hide_code(rstrip(code.trim_start_matches('\n'))))
        })
    }

    fn do_quotes(&mut self, text: &str) -> String {
        re!(fancy QUOTE = r"(?m)((^[ \t]*>[ \t]?.+\n(.+\n)*)+)");
        re!(fast MARK = r"(?m)^[ \t]*>[ \t]?");
        re!(fast START = "(?m)^");
        re!(fast INDENT = "(?m)^  ");
        re!(fast CODE = r"(?s)\s*<pre>.+?</pre>");
        if !text.contains('>') {
            return text.into();
        }
        sub(&QUOTE, text, |m| {
            let quote = self.clear_blank_lines(&MARK.replace_all(&m[1], ""));
            let quote = self.do_blocks(&quote);
            let quote = START.replace_all(&quote, "  ");
            let quote = CODE.replace_all(&quote, |m: &regex::Captures| INDENT.replace_all(&m[0], "").into_owned());
            format!("<blockquote>\n{quote}\n</blockquote>\n\n")
        })
    }

    fn do_paragraphs(&mut self, text: &str) -> String {
        re!(fast BREAK = r"\n{2,}");
        let mut out = Vec::new();
        for paragraph in BREAK.split(text.trim_matches('\n')) {
            out.push(if self.blocks.contains(paragraph) {
                self.hidden[paragraph].clone()
            } else {
                format!("<p>{}</p>", self.do_spans(paragraph).trim_start_matches([' ', '\t']))
            });
        }
        out.join("\n\n")
    }

    /// Everything inside a block.
    fn do_spans(&mut self, text: &str) -> String {
        re!(fancy BREAK = r" {2,}\n(?!</?(ul|ol|li)>)");
        let text = self.do_code(text);
        let text = self.hide_special(&text);
        let text = if text.contains(['(', '[']) { self.do_links(&text) } else { text };
        let text = self.do_auto_links(&text);
        let text = self.escape_text(&text);
        let text = emphasis::emphasize(&text).unwrap_or(text);
        sub(&BREAK, &text, |_| "<br />\n".into())
    }

    fn do_code(&mut self, text: &str) -> String {
        if !text.contains('`') {
            return text.into();
        }
        sub(&CODE_SPAN, text, |m| format!("<code>{}</code>", self.hide_code(m[2].trim_matches([' ', '\t']))))
    }

    /// Hides characters after a backslash, and marks inside HTML tags.
    fn hide_special(&mut self, text: &str) -> String {
        re!(fast TAG = concat!(
            r#"\\*(?:</?(?:\w+)(?:\s+[^\s<>"'=/][^<>"'=/]*=(?:"[^"]*?"|'[^']*?'|[^<>"'=/\s]+))*\s*/?>"#,
            r"|<[\w~:/?#\[\]@!$&'()*+,;%=.\\-]+>|<!--.*?-->|<\?.*?\?>)"
        ));
        let mut out = String::new();
        let mut at = 0;
        for tag in TAG.find_iter(text) {
            out.push_str(&self.hide_escaped(&text[at..tag.start()]));
            let rest = tag.as_str().trim_start_matches('\\');
            let slashes = tag.len() - rest.len();
            if slashes % 2 == 0 {
                out.push_str(&name("\\").repeat(slashes / 2));
                out.push_str(&self.protect_marks(rest));
            } else {
                out.push_str(&self.hide_escaped(tag.as_str()));
            }
            at = tag.end();
        }
        out + &self.hide_escaped(&text[at..])
    }

    fn hide_escaped(&self, text: &str) -> String {
        if !text.contains('\\') {
            return text.into();
        }
        let text = text.replace("\\<", "&lt;").replace("\\>", "&gt;");
        self.escapes.iter().fold(text, |text, (from, to)| text.replace(&format!("\\{from}"), to))
    }

    /// Escapes `&`, `<` and `>` where they are not part of HTML.
    fn escape_text(&self, text: &str) -> String {
        const ENTITY: &str = r"#?[xX]?(?:[0-9a-fA-F]+|\w+);";
        re!(fancy AMPERSAND = format!(r"(?:\\\\)*\\?&(?!{ENTITY})"));
        re!(fancy ESCAPED = format!(r"(?:\\\\)*\\&({ENTITY})"));
        re!(fancy LESS = r"(?i)<(?![a-z\u{130}\u{131}/?\$!])");
        re!(fancy GREATER = r#"(?i)(?<![a-z\u{130}\u{131}0-9?!/'"-])>"#);
        let mut text = text.to_owned();
        if text.contains('&') {
            text = sub(&AMPERSAND, &text, |_| "&amp;".into());
            text = sub(&ESCAPED, &text, |m| format!("&amp;{}", &m[1]));
        }
        if text.contains(['<', '>']) {
            text = sub(&LESS, &text, |_| "&lt;".into());
            text = sub(&GREATER, &text, |_| "&gt;".into());
        }
        text
    }
}

re!(fancy CODE_SPAN = r"(?<!\\)(`+)(?!`)(.+?)(?<!`)\1(?!`)");
