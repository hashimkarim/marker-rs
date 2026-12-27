//! HTML as libxml2 2.14 reads it, and XML as it writes it.

/// The tags that end an open element when they start.
const CLOSED_BY: &[(&str, &str)] = &[
    ("a", "a fieldset table td th"),
    ("address", "dd dl dt form li ul"),
    ("b", "center p td th"),
    ("big", "p"),
    ("caption", "col colgroup tbody tfoot thead tr"),
    ("col", "col colgroup tbody tfoot thead tr"),
    ("colgroup", "colgroup tbody tfoot thead tr"),
    ("dd", "dt"),
    ("dir", "dd dl dt form ul"),
    ("dl", "form li"),
    ("dt", "dd dl"),
    ("font", "center td th"),
    ("form", "form"),
    ("h1", "fieldset form li p table"),
    ("h2", "fieldset form li p table"),
    ("h3", "fieldset form li p table"),
    ("h4", "fieldset form li p table"),
    ("h5", "fieldset form li p table"),
    ("h6", "fieldset form li p table"),
    (
        "head",
        "a abbr acronym address b bdo big blockquote body br center cite code dd dfn dir div dl dt em fieldset font \
         form frameset h1 h2 h3 h4 h5 h6 hr i iframe img kbd li listing map menu ol p pre q s samp small span strike \
         strong sub sup table tt u ul var xmp",
    ),
    ("hr", "form"),
    ("i", "center p td th"),
    ("legend", "fieldset"),
    ("li", "li"),
    ("link", "body frameset"),
    ("listing", "dd dl dt fieldset form li table ul"),
    ("menu", "dd dl dt form ul"),
    ("ol", "form"),
    ("option", "optgroup option"),
    (
        "p",
        "address blockquote body caption center col colgroup dd dir div dl dt fieldset form frameset h1 h2 h3 h4 h5 h6 \
         head hr li listing menu ol p pre table tbody td tfoot th title tr ul xmp",
    ),
    ("pre", "dd dl dt fieldset form li table ul"),
    ("s", "p"),
    ("script", "noscript"),
    ("small", "p"),
    ("span", "td th"),
    ("strike", "p"),
    ("style", "body frameset"),
    ("tbody", "tbody tfoot"),
    ("td", "tbody td tfoot th tr"),
    ("tfoot", "tbody"),
    ("th", "tbody td tfoot th tr"),
    ("thead", "tbody tfoot"),
    ("title", "body frameset"),
    ("tr", "tbody tfoot tr"),
    ("tt", "p"),
    ("u", "p td th"),
    ("ul", "address form menu pre"),
    ("xmp", "dd dl dt fieldset form li table ul"),
];

const VOID: [&str; 13] =
    ["area", "base", "basefont", "br", "col", "frame", "hr", "img", "input", "isindex", "link", "meta", "param"];

const SWITCHES: [&str; 13] = [
    "checked", "compact", "declare", "defer", "disabled", "ismap", "multiple", "nohref", "noresize", "noshade",
    "nowrap", "readonly", "selected",
];

/// End tags only close elements of at most their own rank.
fn rank(name: &str) -> u32 {
    match name {
        "div" => 150,
        "td" | "th" => 160,
        "tr" => 170,
        "thead" | "tbody" | "tfoot" => 180,
        "table" => 190,
        "head" | "body" => 200,
        "html" => 220,
        _ => 100,
    }
}

/// What the text inside an element is.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Markup,
    /// Only references count.
    References,
    Raw,
    Plain,
    Script,
    /// Inside a comment inside a script.
    Escaped,
    /// Inside a script inside such a comment.
    DoublyEscaped,
}

fn mode_of(name: &str) -> Mode {
    match name {
        "iframe" | "noembed" | "noframes" | "style" | "xmp" => Mode::Raw,
        "textarea" | "title" => Mode::References,
        "plaintext" => Mode::Plain,
        "script" => Mode::Script,
        _ => Mode::Markup,
    }
}

pub enum Node {
    Element(Element),
    Text(String),
    Comment(String),
}

#[derive(Default)]
pub struct Element {
    pub name: String,
    pub attrs: Vec<(String, Option<String>)>,
    pub children: Vec<Node>,
}

impl Element {
    pub fn elements(&self) -> impl Iterator<Item = &Element> {
        self.children.iter().filter_map(|n| if let Node::Element(e) = n { Some(e) } else { None })
    }

    pub fn child(&self, name: &str) -> Option<&Element> {
        self.elements().find(|e| e.name == name)
    }

    /// The first element inside for which this holds, in document order.
    pub fn find(&self, is_wanted: &dyn Fn(&Element) -> bool) -> Option<&Element> {
        self.elements().find_map(|e| if is_wanted(e) { Some(e) } else { e.find(is_wanted) })
    }
}

fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\x0c' | b'\r')
}

/// How many elements may be open. One more ends the document there, without
/// that element.
const MAX_DEPTH: usize = 256;

struct Parser<'a> {
    text: &'a str,
    at: usize,
    mode: Mode,
    /// The open elements; those outside the first root are not kept.
    open: Vec<Element>,
    root: Option<Element>,
    has_head: bool,
    has_body: bool,
    /// How many tags in the wrong place were left out.
    ignored: usize,
}

/// The root element of a document, if there is any.
pub fn parse(data: &[u8]) -> Option<Element> {
    let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    let mut text = String::with_capacity(data.len());
    for chunk in data.utf8_chunks() {
        text += chunk.valid();
        text.extend(chunk.invalid().iter().map(|_| '\u{fffd}'));
    }
    let text = text.replace("\r\n", "\n").replace('\r', "\n").replace('\0', "\u{fffd}");
    let mut parser = Parser {
        text: &text,
        at: 0,
        mode: Mode::Markup,
        open: Vec::new(),
        root: None,
        has_head: false,
        has_body: false,
        ignored: 0,
    };
    parser.document();
    parser.root
}

impl Parser<'_> {
    fn byte(&self, ahead: usize) -> u8 {
        self.text.as_bytes().get(self.at + ahead).copied().unwrap_or(0)
    }

    fn rest(&self) -> &str {
        &self.text[self.at..]
    }

    fn is_done(&self) -> bool {
        self.at >= self.text.len()
    }

    fn skip_space(&mut self) {
        while !self.is_done() && is_space(self.byte(0)) {
            self.at += 1;
        }
    }

    fn is_doctype(&self) -> bool {
        self.rest().as_bytes().get(..9).is_some_and(|s| s.eq_ignore_ascii_case(b"<!DOCTYPE"))
    }

    fn document(&mut self) {
        self.skip_space();
        self.leading_comments();
        if self.is_doctype() {
            self.doctype();
        }
        self.skip_space();
        self.leading_comments();
        while !self.is_done() {
            if self.mode != Mode::Markup || self.byte(0) != b'<' {
                self.characters();
            } else if self.byte(1) == b'/' {
                self.end_tag();
            } else if self.is_doctype() {
                self.doctype();
            } else if self.rest().starts_with("<!--") {
                self.at += 4;
                self.comment();
            } else if self.byte(1) == b'!' {
                self.at += 2;
                self.bogus_comment();
            } else if self.byte(1) == b'?' {
                self.at += 1;
                self.bogus_comment();
            } else if self.byte(1).is_ascii_alphabetic() {
                self.element();
            } else {
                self.prepare_text();
                self.add_text("<");
                self.at += 1;
            }
        }
        while !self.open.is_empty() {
            self.pop();
        }
    }

    fn leading_comments(&mut self) {
        loop {
            if self.rest().starts_with("<!--") {
                self.at += 4;
                self.comment();
            } else if self.rest().starts_with("<?") {
                self.at += 1;
                self.bogus_comment();
            } else {
                return;
            }
            self.skip_space();
        }
    }

    /// Goes past the end of a document type. What it says matters little:
    /// blanks are kept anyway.
    fn doctype(&mut self) {
        self.at += 9;
        self.skip_space();
        if !self.is_done() && self.byte(0) != b'>' {
            self.value(|b| is_space(b) || b == b'>', false);
            self.skip_space();
        }
        let start = self.rest().as_bytes().get(..6).map(<[u8]>::to_ascii_uppercase);
        let literals = match start.as_deref() {
            Some(b"PUBLIC") => 2,
            Some(b"SYSTEM") => 1,
            _ => 0,
        };
        for i in 0..literals {
            if i == 0 {
                self.at += 6;
            }
            self.skip_space();
            let quote = self.byte(0);
            if !matches!(quote, b'"' | b'\'') {
                break;
            }
            self.at += 1;
            self.value(|b| b == quote || b == b'>', false);
            if self.byte(0) == quote {
                self.at += 1;
            }
        }
        self.at = self.rest().find('>').map_or(self.text.len(), |n| self.at + n + 1);
    }

    fn comment(&mut self) {
        let rest = self.rest();
        let short = ["->", ">"].into_iter().find(|s| rest.starts_with(s));
        let (text, len) = match short {
            Some(short) => ("", short.len()),
            None => {
                let ends = ["-->", "--!>"].iter().filter_map(|e| Some((rest.find(e)?, e.len())));
                // An unfinished end at the end of the file is no text.
                let cut = || {
                    let tail = ["--!", "--", "-"].into_iter().find(|t| rest.ends_with(t)).map_or(0, str::len);
                    (rest.len() - tail, tail)
                };
                let (end, len) = ends.min().unwrap_or_else(cut);
                (&rest[..end], end + len)
            }
        };
        let node = Node::Comment(text.to_string());
        self.at += len;
        self.add(node);
    }

    fn bogus_comment(&mut self) {
        let text = self.value(|b| b == b'>', false);
        if self.byte(0) == b'>' {
            self.at += 1;
        }
        self.add(Node::Comment(text));
    }

    /// The name of a tag or an attribute.
    fn name(&mut self, stop: u8) -> String {
        let is_end = |b: u8| matches!(b, b'/' | b'>') || b == stop || is_space(b);
        let rest = self.rest().as_bytes();
        let len = rest.iter().skip(1).position(|b| is_end(*b)).map_or(rest.len(), |n| n + 1);
        let len = len.min(rest.len());
        let mut name = self.rest()[..len].to_ascii_lowercase();
        self.at += len;
        // Names have to fit into a buffer of 100 bytes.
        let mut end = name.len().min(100);
        while !name.is_char_boundary(end) {
            end -= 1;
        }
        name.truncate(end);
        name
    }

    /// Reads up to a byte that ends the value, resolving references if asked.
    fn value(&mut self, is_end: impl Fn(u8) -> bool, has_references: bool) -> String {
        let rest = self.rest();
        let end = rest.bytes().position(is_end).unwrap_or(rest.len());
        let raw = &rest[..end];
        let value = if has_references { resolve(raw, true) } else { raw.to_string() };
        self.at += end;
        value
    }

    fn attribute(&mut self) -> (String, Option<String>) {
        let name = self.name(b'=');
        self.skip_space();
        if self.byte(0) != b'=' {
            return (name, None);
        }
        self.at += 1;
        self.skip_space();
        let quote = self.byte(0);
        if !matches!(quote, b'"' | b'\'') {
            return (name, Some(self.value(|b| is_space(b) || b == b'>', true)));
        }
        self.at += 1;
        let value = self.value(|b| b == quote, true);
        if self.byte(0) == quote {
            self.at += 1;
        }
        (name, Some(value))
    }

    fn attributes(&mut self) -> Vec<(String, Option<String>)> {
        let mut attrs: Vec<(String, Option<String>)> = Vec::new();
        self.skip_space();
        while !self.is_done() && self.byte(0) != b'>' && !self.rest().starts_with("/>") {
            if self.byte(0) == b'/' {
                self.at += 1;
            } else {
                let (name, value) = self.attribute();
                // A switch stands for itself.
                let value = value.or_else(|| SWITCHES.contains(&name.as_str()).then(|| name.clone()));
                if attrs.iter().all(|(n, _)| *n != name) {
                    attrs.push((name, value));
                }
            }
            self.skip_space();
        }
        attrs
    }

    fn top(&self) -> Option<&str> {
        self.open.last().map(|e| e.name.as_str())
    }

    fn push(&mut self, name: &str, attrs: Vec<(String, Option<String>)>) {
        if self.open.len() == MAX_DEPTH {
            self.at = self.text.len();
            return;
        }
        self.has_head |= name == "head" || name == "body";
        self.has_body |= name == "body";
        self.open.push(Element { name: name.to_string(), attrs, children: Vec::new() });
    }

    fn pop(&mut self) {
        let Some(element) = self.open.pop() else { return };
        match self.open.last_mut() {
            Some(outer) => outer.children.push(Node::Element(element)),
            None => {
                self.root.get_or_insert(element);
            }
        }
    }

    fn add(&mut self, node: Node) {
        if let Some(element) = self.open.last_mut() {
            element.children.push(node);
        }
    }

    fn add_text(&mut self, text: &str) {
        let Some(element) = self.open.last_mut() else { return };
        match element.children.last_mut() {
            Some(Node::Text(last)) => last.push_str(text),
            _ => element.children.push(Node::Text(text.to_string())),
        }
    }

    /// Ends the elements that a new one cannot be in.
    fn auto_close(&mut self, new: &str) {
        let is_closed = |old: &str| {
            CLOSED_BY.iter().any(|(name, by)| *name == old && by.split_ascii_whitespace().any(|b| b == new))
        };
        while self.top().is_some_and(is_closed) {
            self.pop();
        }
    }

    /// Starts the html, head or body element that was left out.
    fn add_implied(&mut self, new: &str) {
        if new == "html" {
            return;
        }
        if self.open.is_empty() {
            self.push("html", Vec::new());
        }
        if new == "body" || new == "head" {
            return;
        }
        if self.open.len() <= 1 && ["script", "style", "meta", "link", "title", "base"].contains(&new) {
            if !self.has_head {
                self.push("head", Vec::new());
            }
        } else if !["noframes", "frame", "frameset"].contains(&new) {
            let is_placed = self.open.iter().any(|e| e.name == "body" || e.name == "head");
            if !self.has_body && !is_placed {
                self.push("body", Vec::new());
            }
        }
    }

    fn prepare_text(&mut self) {
        if self.top() == Some("head") {
            self.auto_close("p");
        }
        self.add_implied("p");
    }

    fn element(&mut self) {
        self.at += 1;
        let name = self.name(b' ');
        self.auto_close(&name);
        self.add_implied(&name);
        let mut is_kept = true;
        let bodies = self.open.iter().filter(|e| e.name == "body").count();
        let misplaced = usize::from(name == "html" && !self.open.is_empty())
            + usize::from(name == "head" && self.open.len() != 1)
            + if name == "body" { bodies } else { 0 };
        if misplaced > 0 {
            self.ignored += misplaced;
            is_kept = false;
        }
        let attrs = self.attributes();
        if self.is_done() {
            is_kept = false;
        }
        if is_kept {
            self.push(&name, attrs);
            if self.is_done() {
                return;
            }
        }
        // If the tag was left out, the rest applies to the element around it.
        let Some(name) = self.top().map(str::to_string) else { return };
        if self.rest().starts_with("/>") {
            self.at += 2;
            self.pop();
        } else if self.byte(0) == b'>' {
            self.at += 1;
            if VOID.contains(&name.as_str()) {
                self.pop();
            } else {
                self.mode = mode_of(&name);
            }
        }
    }

    fn end_tag(&mut self) {
        self.at += 2;
        if self.is_done() {
            self.prepare_text();
            self.add_text("</");
            return;
        }
        if self.byte(0) == b'>' {
            self.at += 1;
            return;
        }
        if !self.byte(0).is_ascii_alphabetic() {
            self.bogus_comment();
            return;
        }
        let name = self.name(b' ');
        self.attributes();
        if self.byte(0) == b'>' {
            self.at += 1;
        } else if self.rest().starts_with("/>") {
            self.at += 2;
        } else {
            return;
        }
        if self.ignored > 0 && ["html", "body", "head"].contains(&name.as_str()) {
            self.ignored -= 1;
            return;
        }
        for element in self.open.iter().rev() {
            if element.name == name {
                break;
            }
            if rank(&element.name) > rank(&name) {
                return;
            }
        }
        if self.open.iter().all(|e| e.name != name) {
            return;
        }
        while self.top().is_some_and(|top| top != name) {
            self.pop();
        }
        self.pop();
    }

    fn characters(&mut self) {
        let start_mode = self.mode;
        let rest = self.rest();
        let bytes = rest.as_bytes();
        let name = self.top().unwrap_or_default().to_string();
        let mut end = bytes.len();
        let mut mode = start_mode;
        let mut is_complete = false;
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'<' && mode == Mode::Markup {
                (end, is_complete) = (i, true);
                break;
            }
            let is_script = matches!(mode, Mode::Script | Mode::Escaped | Mode::DoublyEscaped);
            if bytes[i] == b'<' && mode != Mode::Plain {
                if mode == Mode::Script && bytes[i..].starts_with(b"<!") {
                    if bytes[i..].starts_with(b"<!--") {
                        mode = Mode::Escaped;
                    }
                } else {
                    let is_end = bytes.get(i + 1) == Some(&b'/');
                    let tag = &bytes[(i + 1 + usize::from(is_end)).min(bytes.len())..];
                    let is_own = tag.len() > name.len()
                        && tag[..name.len()].eq_ignore_ascii_case(name.as_bytes())
                        && (matches!(tag[name.len()], b'>' | b'/') || is_space(tag[name.len()]));
                    if is_own && (is_end || mode == Mode::Escaped) {
                        match mode {
                            Mode::Escaped if !is_end => mode = Mode::DoublyEscaped,
                            Mode::DoublyEscaped => mode = Mode::Escaped,
                            _ => {
                                (end, is_complete) = (i, true);
                                break;
                            }
                        }
                    }
                }
            } else if is_script && mode != Mode::Script && bytes[i..].starts_with(b"-->") {
                mode = Mode::Script;
            }
            i += 1;
        }
        let is_text = matches!(start_mode, Mode::Markup | Mode::References);
        let text = if is_text { resolve(&rest[..end], false) } else { rest[..end].to_string() };
        self.at += end;
        self.mode = if is_complete { Mode::Markup } else { mode };
        if text.is_empty() {
            return;
        }
        let is_outside = matches!(self.top(), None | Some("html" | "head"));
        if !is_text || !is_outside {
            self.add_text(&text);
            return;
        }
        // White space may be outside the body, other text may not.
        let blank = text.bytes().position(|b| !is_space(b)).unwrap_or(text.len());
        let (blank, text) = text.split_at(blank);
        if !blank.is_empty() {
            self.add_text(blank);
        }
        if !text.is_empty() {
            self.prepare_text();
            self.add_text(text);
        }
    }
}

/// Replaces character references by the characters.
fn resolve(raw: &str, is_attribute: bool) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(at) = rest.find('&') {
        out += &rest[..at];
        rest = &rest[at + 1..];
        match reference(rest, is_attribute) {
            Some((value, len)) => {
                out += &value;
                rest = &rest[len..];
            }
            None => out.push('&'),
        }
    }
    out + rest
}

/// The value of the reference at the start of the text, and its length.
fn reference(text: &str, is_attribute: bool) -> Option<(String, usize)> {
    if let Some(number) = text.strip_prefix('#') {
        let hex = number.strip_prefix(['x', 'X']);
        let (digits, radix, start) = hex.map_or((number, 10, 1), |hex| (hex, 16, 2));
        let len = digits.bytes().take_while(|b| (*b as char).is_digit(radix)).count();
        if len == 0 {
            return None;
        }
        let code = digits[..len].chars().fold(0u32, |n, c| (n * radix + c.to_digit(radix).unwrap_or(0)).min(0x11_0000));
        let code = match code {
            0x80..0xa0 => u32::from(C1[code as usize - 0x80]),
            0 => 0xfffd,
            code => code,
        };
        let value = char::from_u32(code).unwrap_or('\u{fffd}');
        let end = start + len;
        return Some((value.to_string(), end + usize::from(text[end..].starts_with(';'))));
    }
    let len = text.bytes().take(40).take_while(u8::is_ascii_alphanumeric).count();
    (2..=len).rev().find_map(|n| {
        let next = text.as_bytes().get(n).copied().unwrap_or(0);
        if next == b';'
            && let Some(value) = soup::html5(&text[..=n])
        {
            return Some((value.to_string(), n + 1));
        }
        let is_term = !is_attribute || (!next.is_ascii_alphanumeric() && next != b'=');
        let value = soup::html5(&text[..n]).filter(|_| is_term)?;
        Some((value.to_string(), n))
    })
}

const C1: [u16; 32] = [
    0x20AC, 0x0081, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0x008D,
    0x017D, 0x008F, 0x0090, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A,
    0x0153, 0x009D, 0x017E, 0x0178,
];

/// Writes nodes as indented XML; elements with text in them, and all they
/// contain, are written as they are.
pub fn write(nodes: &[Node], level: Option<usize>, out: &mut String) {
    let is_text = |n: &Node| matches!(n, Node::Text(_));
    for node in nodes {
        if let Some(level) = level.filter(|_| !is_text(node)) {
            *out += &"  ".repeat(level.min(30));
        }
        match node {
            Node::Text(text) => escape(text, false, out),
            Node::Comment(text) => *out += &format!("<!--{text}-->"),
            Node::Element(e) => {
                out.push('<');
                *out += &e.name;
                for (name, value) in &e.attrs {
                    *out += &format!(" {name}=\"");
                    escape(value.as_deref().unwrap_or_default(), true, out);
                    out.push('"');
                }
                if e.children.is_empty() {
                    *out += "/>";
                } else {
                    let inner = level.filter(|_| !e.children.iter().any(is_text));
                    out.push('>');
                    if inner.is_some() {
                        out.push('\n');
                    }
                    write(&e.children, inner.map(|l| l + 1), out);
                    if let Some(level) = inner {
                        *out += &"  ".repeat(level.min(30));
                    }
                    *out += &format!("</{}>", e.name);
                }
            }
        }
        if level.is_some() {
            out.push('\n');
        }
    }
}

fn escape(text: &str, is_attribute: bool, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if is_attribute => out.push_str("&quot;"),
            '\t' if is_attribute => out.push_str("&#9;"),
            '\n' if is_attribute => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            '\t' | '\n' => out.push(c),
            '\0'..' ' => out.push_str("&#xFFFD;"),
            c => out.push(c),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reading_stops_where_too_many_elements_are_open() {
        let written = |depth: usize, end: &str| {
            let page = format!("<html><body>{}text<i>in</i>{end}after", "<b>".repeat(depth));
            let mut out = String::new();
            write(&[Node::Element(parse(page.as_bytes()).unwrap())], None, &mut out);
            out
        };
        // html and body are open, too.
        let all = written(MAX_DEPTH - 3, &"</b>".repeat(MAX_DEPTH - 3));
        assert!(all.contains("text<i>in</i></b>") && all.contains("after"));
        assert!(written(MAX_DEPTH - 2, "").contains("<b>text</b></b>"));
        assert!(written(MAX_DEPTH - 1, "").contains("<b><b/></b>"));
        assert_eq!(written(MAX_DEPTH - 1, ""), written(300_000, "</b>"));
    }
}
