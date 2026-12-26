//! Links and images: `LinkProcessor`, and addresses in angle brackets.

use fancy_regex::Captures;

use crate::pattern::{re, search};
use crate::{Markdown, escape_quotes};

re!(fast AUTO_LINK = r#"(?i)<((https?|ftp):[^'">\s]+)>"#);

/// Longer texts are not links.
const LONGEST_TEXT: usize = 3000;

/// A link's target.
struct Target {
    url: String,
    title: Option<String>,
    /// Where the link ends.
    end: usize,
}

/// The position after the character that closes a bracket opened before
/// `from`, or the end of the text.
fn find_balanced(text: &str, from: usize, open: char, close: char) -> usize {
    let mut depth = 1;
    for (i, c) in text[from..].char_indices() {
        depth += i32::from(c == open) - i32::from(c == close);
        if depth == 0 {
            return from + i + c.len_utf8();
        }
    }
    text.len()
}

/// Reads `(url "title")` from the bracket at `at`.
fn read_inline(text: &str, at: usize) -> Option<Target> {
    re!(fancy TITLE = r#"(?s)([ \t]+(['"])(.*?)\2)?\)(?=\n?\z)"#);
    re!(fast BRACKETS = r"<(.*)>.*");
    let inside = &text[at + 1..];
    let start = at + 1 + (inside.len() - pyext::lstrip(inside).len());
    let has_brackets = text[start..].chars().next()? == '<';
    let from = if has_brackets { find_balanced(text, start + 1, '<', '>') } else { start };
    let end = find_balanced(text, from, '(', ')');
    let found = search(&TITLE, &text[start..end], 0)?;
    let url = &text[start..start + found.get(0)?.start()];
    let url = if has_brackets { BRACKETS.replace_all(url, "$1").into_owned() } else { url.to_owned() };
    Some(Target { url, title: found.get(3).map(|t| t.as_str().to_owned()), end })
}

/// The end of the brackets around a link's text that starts after `start`.
fn find_text_end(text: &str, start: usize) -> Option<usize> {
    let mut depth = 0;
    for (i, c) in text[start + 1..].char_indices().take(LONGEST_TEXT - 1) {
        match c {
            ']' if depth == 0 => return Some(start + 1 + i),
            ']' => depth -= 1,
            '[' => depth += 1,
            _ => {}
        }
    }
    None
}

impl Markdown {
    /// Turns Markdown links and images into HTML.
    pub(crate) fn do_links(&mut self, text: &str) -> String {
        re!(fast REFERENCE = r"^[ ]?(?:\n[ ]*)?\[([^\[\]]*?)\]");
        let mut text = text.to_owned();
        // Images may stand in a link, but not links.
        let (mut at, mut links_from) = (0, 0);
        while let Some(found) = text[at..].find('[') {
            let mut start = at + found;
            at = start + 1;
            let Some(end) = find_text_end(&text, start) else { continue };
            let is_inside = |i: usize| AUTO_LINK.find_iter(&text).any(|l| l.start() < i && i < l.end());
            if is_inside(start) || is_inside(end) {
                continue;
            }
            let link_text = text[start + 1..end].to_owned();
            let target = if text[end + 1..].starts_with('(') {
                let Some(target) = read_inline(&text, end + 1) else { continue };
                target
            } else {
                let Some(found) = REFERENCE.captures(&text[end + 1..]) else { continue };
                let id = if found[1].is_empty() { link_text.to_lowercase() } else { found[1].to_lowercase() };
                let Some(url) = self.urls.get(&id).cloned() else {
                    at = end + 1;
                    continue;
                };
                Target { url, title: self.titles.get(&id).cloned(), end: end + 1 + found[0].len() }
            };
            let title = target
                .title
                .filter(|t| !t.is_empty())
                .map_or(String::new(), |title| format!(" title=\"{}\"", self.protect_marks(&escape_quotes(&title))));
            let (html, tag_length) = if text[..start].ends_with('!') {
                start -= 1;
                let alt = self.hide_span(escape_quotes(&link_text));
                let html = format!("<img src=\"{}\" alt=\"{alt}\"{title} />", self.protect_url(&target.url));
                let length = html.len();
                (html, length)
            } else if start >= links_from {
                let tag = format!("<a href=\"{}\"{title}>", self.protect_url(&target.url));
                (format!("{tag}{link_text}</a>"), tag.len())
            } else {
                continue;
            };
            at = start + tag_length;
            links_from = start + html.len();
            text.replace_range(start..target.end, &html);
        }
        text
    }

    /// Hides an address, so that nothing in it is taken for Markdown.
    fn protect_url(&mut self, url: &str) -> String {
        re!(fast DATA = r"^data:(\w+/[\w+\.-]+(?:;\w+=[\w+\.-]+)?)?(;base64)?,");
        if url.is_empty() {
            return String::new();
        }
        let url = if DATA.is_match(url) { url.to_owned() } else { self.protect_marks(&self.show_spans(url, true)) };
        let url = escape_quotes(&url);
        let hidden = self.hide(&url);
        if !self.escapes.iter().any(|(from, _)| *from == url) {
            self.escapes.push((url, hidden.clone()));
        }
        hidden
    }

    /// Turns `<http://example.com>` and `<me@example.com>` into links.
    pub(crate) fn do_auto_links(&mut self, text: &str) -> String {
        re!(fancy ADDRESS =
            r"(?i)<(?:mailto:)?([-.\w]+@[-\w]+(\.[-\w]+)*\.[a-z\u{130}\u{131}]+)>");
        let text = AUTO_LINK.replace_all(text, |m: &regex::Captures| {
            format!("<a href=\"{}\">{}</a>", self.protect_url(&m[1]), escape_quotes(&m[1]))
        });
        let encode = |m: &Captures| {
            let mut random = Random(1);
            let encoded: Vec<String> =
                format!("mailto:{}", self.show(&m[1])).chars().map(|c| random.encode(c)).collect();
            format!("<a href=\"{}\">{}</a>", encoded.concat(), encoded[7..].concat())
        };
        crate::pattern::sub(&ADDRESS, &text, encode)
    }
}

/// Picks how the characters of an address are written, against programs that
/// collect them. Python does it differently in each run.
struct Random(u32);

impl Random {
    fn encode(&mut self, c: char) -> String {
        self.0 = self.0.wrapping_mul(1_103_515_245).wrapping_add(12345) % (1 << 31);
        match self.0 % 100 {
            91.. if !"@_".contains(c) => c.into(),
            ..45 => format!("&#x{:x};", c as u32),
            _ => format!("&#{};", c as u32),
        }
    }
}
