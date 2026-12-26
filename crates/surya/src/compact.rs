//! Surya 2.5's output format. A block starts with its label and place as
//! tokens, `<|Text|><|71|><|33|><|143|><|45|>`, and ends where the next one
//! starts; `</td>`, `</th>` and `</tr>` are left out.

use crate::regex;

const ATTRIBUTES: [&str; 16] = [
    "type",
    "checked",
    "value",
    "colspan",
    "rowspan",
    "data-cs",
    "data-rs",
    "data-kind",
    "display",
    "class",
    "align",
    "style",
    "border",
    "href",
    "alt",
    "text",
];
const VOID: [&str; 4] = ["br", "hr", "img", "input"];
const LEFT_OUT: [&str; 3] = ["td", "th", "tr"];

const TOKENS: &str = concat!(
    r"(?P<header><\|(?P<label>Caption|Footnote|Equation\-Block|List\-Group|Page\-Header|Page\-Footer|Image",
    r"|Section\-Header|Table|Text|Complex\-Block|Code\-Block|Form|Table\-Of\-Contents|Figure|Chemical\-Block",
    r"|Diagram|Bibliography|Blank\-Page|Picture)\|>",
    r"<\|(?P<h0>[0-9]{1,4})\|><\|(?P<h1>[0-9]{1,4})\|><\|(?P<h2>[0-9]{1,4})\|><\|(?P<h3>[0-9]{1,4})\|>)",
    r"|(?P<box><\|box\|><\|(?P<b0>[0-9]{1,4})\|><\|(?P<b1>[0-9]{1,4})\|><\|(?P<b2>[0-9]{1,4})\|><\|(?P<b3>[0-9]{1,4})\|>)",
    r"|(?P<tag><(?P<close>/?)(?P<name>[a-zA-Z][a-zA-Z0-9-]*)",
    r"(?P<attrs>(?:[\s\x1c-\x1f]+[^<>]*?)?)[\s\x1c-\x1f]*(?P<selfclose>/?)>)",
);

/// An opening tag in its one spelling: attributes in a fixed order, in double
/// quotes.
fn canonical_tag(name: &str, attrs: &str, is_closed: bool) -> String {
    let pattern = regex!(
        r#"([a-zA-Z_:][-a-zA-Z0-9_:.]*)(?:[\s\x1c-\x1f]*=[\s\x1c-\x1f]*(?:"([^"]*)"|'([^']*)'|([^\s\x1c-\x1f"'=<>`]+)))?"#
    );
    let mut found: Vec<(String, Option<&str>)> = pattern
        .captures_iter(attrs)
        .map(|c| (c[1].to_lowercase(), (2..5).find_map(|i| c.get(i)).map(|m| m.as_str())))
        .collect();
    found.sort_by_cached_key(|(name, _)| match ATTRIBUTES.iter().position(|a| a == name) {
        Some(i) => (i, String::new()),
        None => (ATTRIBUTES.len(), name.clone()),
    });
    let mut out = format!("<{name}");
    for (name, value) in found {
        out += " ";
        out += &name;
        if name != "checked" {
            out += &format!("=\"{}\"", value.unwrap_or("").replace('"', "&quot;"));
        }
    }
    out + if VOID.contains(&name) || is_closed { "/>" } else { ">" }
}

struct Decoder {
    out: String,
    /// The open tags.
    open: Vec<String>,
    in_block: bool,
}

impl Decoder {
    /// Closes cells and rows up to the nearest other tag.
    fn close_cells(&mut self) {
        while let Some(name) = self.open.pop_if(|n| LEFT_OUT.contains(&n.as_str())) {
            self.out += &format!("</{name}>");
        }
    }

    fn close_block(&mut self) {
        if self.in_block {
            self.close_cells();
            self.open.pop_if(|n| n == "div");
            self.out += "</div>";
            self.in_block = false;
        }
    }
}

/// The compact format as HTML with `<div data-bbox data-label>` blocks. Unknown
/// markup stays as it is, and what a cut-off answer left open is closed.
pub fn decode(text: &str) -> String {
    let mut d = Decoder { out: String::with_capacity(text.len() * 2), open: Vec::new(), in_block: false };
    let mut done = 0;
    // The place of the next tag.
    let mut place: Option<String> = None;
    for found in regex!(TOKENS).captures_iter(text) {
        let whole = found.get(0).expect("a match");
        d.out += &text[done..whole.start()];
        done = whole.end();
        let numbers = |prefix: &str| {
            let number = |i: usize| found[format!("{prefix}{i}").as_str()].parse::<u32>().unwrap_or(0).to_string();
            (0..4).map(number).collect::<Vec<_>>().join(" ")
        };
        if found.name("box").is_some() {
            place = Some(numbers("b"));
            continue;
        }
        if found.name("header").is_some() {
            place = None;
            d.close_block();
            if !d.out.is_empty() && !d.out.ends_with('\n') {
                d.out += "\n";
            }
            d.out += &format!("<div data-bbox=\"{}\" data-label=\"{}\">", numbers("h"), &found["label"]);
            d.open = vec!["div".into()];
            d.in_block = true;
            continue;
        }
        let name = found["name"].to_lowercase();
        let name = name.as_str();
        let is_closed = !found["selfclose"].is_empty();
        let mut tag = whole.as_str().to_owned();
        let place = place.take();
        if found["close"].is_empty() {
            if let Some(place) = place {
                tag = canonical_tag(name, &format!("{} data-bbox=\"{place}\"", &found["attrs"]), is_closed);
            }
            match name {
                "td" | "th" => {
                    if let Some(cell) = d.open.pop_if(|n| n == "td" || n == "th") {
                        d.out += &format!("</{cell}>");
                    }
                }
                "tr" | "thead" | "tbody" => d.close_cells(),
                _ => {}
            }
            d.out += &tag;
            if !VOID.contains(&name) && !is_closed {
                d.open.push(name.to_owned());
            }
            continue;
        }
        if ["table", "thead", "tbody"].contains(&name) {
            d.close_cells();
        }
        if name == "div" && d.in_block && d.open == ["div"] {
            d.close_block();
            continue;
        }
        if d.open.iter().any(|n| n == name) {
            while let Some(inner) = d.open.pop().filter(|n| n != name) {
                if LEFT_OUT.contains(&inner.as_str()) {
                    d.out += &format!("</{inner}>");
                }
            }
        }
        d.out += &tag;
    }
    d.out += &text[done..];
    d.close_block();
    d.out
}
