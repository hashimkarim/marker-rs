//! The model's answers.

use pyext::{parse_float, split_ws, strip};
use serde_json::Value;
use soup::Soup;

use crate::compact::decode;
use crate::merged_cells::convert_merged_cells;
use crate::{LOGGER, Result, regex};

/// A block of a page's layout; the place is in thousandths of the page.
#[derive(Clone, Debug, PartialEq)]
pub struct LayoutEntry {
    pub label: String,
    pub bbox: [f64; 4],
    /// The model's estimate of the tokens in the block.
    pub count: usize,
}

/// A block of a page that was read whole.
#[derive(Clone, Debug, PartialEq)]
pub struct FullPageBlock {
    pub label: String,
    pub bbox: [f64; 4],
    pub html: String,
    /// The answer stops in the middle of this block.
    pub truncated: bool,
}

/// Text without a Markdown code fence around it.
fn strip_fences(text: &str) -> String {
    let text = strip(text);
    if !text.starts_with("```") {
        return text.to_owned();
    }
    let text = regex!(r"^```[a-zA-Z]*\n").replace(text, "");
    regex!(r"\n```[\s\x1c-\x1f]*$").replace(&text, "").into_owned()
}

/// `str(value)` of parsed JSON; only text is likely.
fn python_str(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => "None".into(),
        Value::Bool(b) => if *b { "True" } else { "False" }.into(),
        other => other.to_string(),
    }
}

/// `Ok(None)` for a place that cannot be read, an error for one that makes
/// the whole answer useless.
fn place(value: &Value) -> Result<Option<[f64; 4]>> {
    let parts: Option<Vec<f64>> = match value {
        Value::String(s) => {
            let spaced = regex!(r"<\|(\d+)\|>").replace_all(s, " $1 ").replace(',', " ");
            split_ws(&spaced).map(parse_float).collect()
        }
        Value::Array(items) => {
            let number = |item: &Value| match item {
                Value::Number(n) => Ok(n.as_f64()),
                Value::String(s) => Ok(parse_float(s)),
                Value::Bool(b) => Ok(Some(f64::from(u8::from(*b)))),
                _ => Err(format!("a place of {item}")),
            };
            // Python stops at the first one that fails, in either way.
            let mut parts = Vec::new();
            for item in items {
                match number(item)? {
                    Some(n) => parts.push(n),
                    None => return Ok(None),
                }
            }
            Some(parts)
        }
        Value::Object(_) => None,
        _ => return Err(format!("a place of {value}").into()),
    };
    Ok(parts.and_then(|p| p.try_into().ok()))
}

fn count(value: Option<&Value>) -> usize {
    match value {
        Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).unwrap_or(0).max(0) as usize,
        Some(Value::String(s)) => strip(s).replace('_', "").parse::<i64>().unwrap_or(0).max(0) as usize,
        Some(Value::Bool(true)) => 1,
        _ => 0,
    }
}

/// The blocks in the answer to the layout question.
pub fn parse_layout(text: &str) -> Result<Vec<LayoutEntry>> {
    let cleaned = strip_fences(text);
    let array = cleaned.find('[').zip(cleaned.rfind(']')).filter(|(start, end)| start < end);
    let (start, end) = array.ok_or("no JSON array found in layout output")?;
    let entries: Vec<Value> = serde_json::from_str(&cleaned[start..=end])?;
    let mut out = Vec::new();
    for entry in entries {
        let entry = entry.as_object().ok_or("a layout block that is not an object")?;
        let bbox = entry.get("bbox").map(place).transpose()?.flatten();
        let Some(bbox) = bbox else {
            LOGGER.warning(&format!("Skipping layout block with bad bbox: {:?}", entry.get("bbox")));
            continue;
        };
        let label = entry.get("label").map_or_else(|| "block".into(), python_str);
        out.push(LayoutEntry { label, bbox, count: count(entry.get("count")) });
    }
    Ok(out)
}

const JS: &str = r"(?:javascript|vbscript|data[\s\x1c-\x1f]*:[\s\x1c-\x1f]*text/html)";

/// HTML without scripts, frames, event handlers and script links.
pub fn sanitize_ocr_html(html: &str) -> String {
    use std::sync::LazyLock;
    static BLOCKS: LazyLock<regex::Regex> = LazyLock::new(|| {
        let one = |name: &str| format!(r"<{name}\b[^>]*>.*?</{name}[\s\x1c-\x1f]*>");
        let all = ["script", "iframe", "object", "embed", "style", "applet"].map(one).join("|");
        regex::Regex::new(&format!("(?is){all}")).expect("a valid pattern")
    });
    static LINKS: LazyLock<regex::Regex> = LazyLock::new(|| {
        let s = r"[\s\x1c-\x1f]*";
        let value = format!(r#""{s}{JS}[^"]*"|'{s}{JS}[^']*'|(?:{s}{JS}[^\s\x1c-\x1f"'=<>`]*)"#);
        let pattern = format!(r"(?i)[\s\x1c-\x1f]+(?:href|src|action|formaction|xlink:href){s}={s}(?:{value})");
        regex::Regex::new(&pattern).expect("a valid pattern")
    });
    let tags = regex!(r"(?i)</?(?:script|iframe|object|embed|style|link|meta|base|applet)\b[^<>]*>");
    let handlers = regex!(
        r#"(?i)[\s\x1c-\x1f]+on[a-z0-9_]+[\s\x1c-\x1f]*=[\s\x1c-\x1f]*(?:"[^"]*"|'[^']*'|[^\s\x1c-\x1f"'=<>`]+)"#
    );
    let html = BLOCKS.replace_all(html, "");
    let html = tags.replace_all(&html, "");
    let html = handlers.replace_all(&html, "");
    LINKS.replace_all(&html, "").into_owned()
}

/// The HTML in the answer for one block.
pub fn clean_block_html(html: &str) -> String {
    let mut html = strip(&strip_fences(html)).to_owned();
    let opened = regex!(r"(?i)<(?:td|th|tr)[\s\x1c-\x1f>/]").find_iter(&html).count();
    let closed = regex!(r"(?i)</(?:td|th|tr)[\s\x1c-\x1f]*>").find_iter(&html).count();
    if html.contains("<|") || opened > closed {
        html = decode(&html);
    }
    if html.contains("data-kind") {
        html = convert_merged_cells(&html);
    }
    sanitize_ocr_html(&html)
}

/// Whether the text stops within a block's header.
fn ends_in_header(html: &str) -> bool {
    regex!(r"<\|[A-Za-z-]+\|>(?:<\|\d{1,4}\|>){0,3}\n?$|<\|[^<>|]*$").is_match(html)
}

/// Whether an element or a tag is left open.
fn looks_truncated(html: &str) -> bool {
    const TAGS: [&str; 14] =
        ["div", "table", "math", "pre", "code", "p", "h1", "h2", "h3", "h4", "h5", "ul", "ol", "li"];
    let mut open = [0i64; TAGS.len()];
    for tag in regex!(r"(?i)<(/?)([a-z][a-z0-9]*)([\s\x1c-\x1f]*>|[\s\x1c-\x1f/])").captures_iter(html) {
        let Some(i) = TAGS.iter().position(|t| tag[2].eq_ignore_ascii_case(t)) else { continue };
        if tag[1].is_empty() {
            open[i] += 1;
        } else if tag[3].ends_with('>') {
            open[i] -= 1;
        }
    }
    let ends_in_tag = html.rfind('<') > html.rfind('>');
    open.iter().any(|n| *n > 0) || ends_in_tag || ends_in_header(html)
}

/// The blocks in the answer for a whole page.
pub fn parse_full_page_html(text: &str) -> Vec<FullPageBlock> {
    let mut html = strip(&strip_fences(text)).to_owned();
    let is_cut = ends_in_header(&html);
    if html.contains("<|") {
        html = decode(&html);
    }
    if html.contains("data-kind") {
        html = convert_merged_cells(&html);
    }
    let mut soup = Soup::parse(&html);
    let mut out = Vec::new();
    for div in soup.children(0).to_vec() {
        if soup.name(div) != Some("div") {
            continue;
        }
        let label = soup.attr_str(div, "data-label").unwrap_or("").to_owned();
        let place: Option<Vec<f64>> =
            split_ws(soup.attr_str(div, "data-bbox").unwrap_or("")).map(parse_float).collect();
        let Some(bbox) = place.and_then(|p| p.try_into().ok()).filter(|_| !label.is_empty()) else { continue };
        let inside: Vec<_> = soup.descendants(div).collect();
        for tag in inside {
            soup.remove_attr(tag, "data-bbox");
            soup.remove_attr(tag, "data-label");
        }
        // Python writes loose text as it reads, without escapes.
        let part = |c: &soup::Id| soup.string(*c).map_or_else(|| soup.html(*c), str::to_owned);
        let inner: String = soup.children(div).iter().map(part).collect();
        out.push(FullPageBlock { label, bbox, html: sanitize_ocr_html(strip(&inner)), truncated: false });
    }
    if let Some(last) = out.last_mut() {
        last.truncated = is_cut || looks_truncated(&html);
    }
    out
}
