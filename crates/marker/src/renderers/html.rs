//! The HTML of a whole document, and Markdown from it.

use std::sync::Arc;

use imgops::Rgb;
use pyext::html_escape;
use regex::Regex;
use soup::Soup;

use super::Renderer;
use super::markdownify::{self, Options};
use crate::output::image_format;
use crate::schema::{BlockId, BlockOutput, BlockType, Document};
use crate::{Result, regex};

regex!(CONTENT_REF, "<content-ref src='([^']*)'></content-ref>");

/// Pictures by file name.
pub(super) type Images = Vec<(String, Arc<Rgb>)>;

/// Replaces every `<content-ref>` by what `fill` gives for its id, or keeps it
/// for `None`.
pub(super) fn fill_refs(html: &str, mut fill: impl FnMut(&str) -> Result<Option<String>>) -> Result<String> {
    let mut out = String::with_capacity(html.len());
    let mut last = 0;
    for found in CONTENT_REF.captures_iter(html) {
        let whole = found.get(0).expect("group 0 is the match");
        out += &html[last..whole.start()];
        out += &fill(&found[1])?.unwrap_or_else(|| whole.as_str().into());
        last = whole.end();
    }
    out += &html[last..];
    Ok(out)
}

/// Joins what several adjacent `tag` elements hold into one.
fn merge_tags(html: String, tag: &str) -> String {
    let between = Regex::new(&crate::util::pattern(&format!("</{tag}>(~*)<{tag}>"))).expect("a valid pattern");
    let mut html = html;
    loop {
        let merged = between.replace_all(&html, |c: &regex::Captures| if c[1].is_empty() { "" } else { " " });
        if merged == html {
            return html;
        }
        html = merged.into_owned();
    }
}

/// Joins inline formulas that a hyphen connects.
fn merge_math(html: &str) -> String {
    regex!(PLAIN, "-</math>~*<math>");
    regex!(INLINE, "-</math>~*<math display=\"inline\">");
    INLINE.replace_all(&PLAIN.replace_all(html, " "), " ").into_owned()
}

/// `textwrap.dedent`
fn dedent(text: &str) -> String {
    regex!(BLANK, r"(?m)^[ \t]+$");
    let text = BLANK.replace_all(text, "");
    let indent = |line: &'_ str| line.len() - line.trim_start_matches([' ', '\t']).len();
    let mut margin: Option<&str> = None;
    for line in text.split('\n').filter(|l| indent(l) < l.len()) {
        let own = &line[..indent(line)];
        margin = Some(match margin {
            Some(m) => &m[..m.bytes().zip(own.bytes()).take_while(|(a, b)| a == b).count()],
            None => own,
        });
    }
    let margin = margin.unwrap_or("");
    let lines: Vec<&str> = text.split('\n').map(|l| l.strip_prefix(margin).unwrap_or(l)).collect();
    lines.join("\n")
}

/// Marks the outermost element of a block's HTML with the block's id.
fn insert_block_id(html: &str, id: BlockId) -> String {
    let mut soup = Soup::parse(html);
    let contents = soup.children(0).to_vec();
    if let Some(&outer) = contents.iter().find(|c| soup.name(**c).is_some()) {
        soup.set_attr(outer, "data-block-id", &id.to_string());
    } else if !contents.is_empty() {
        let span = soup.new_tag("span", vec![("data-block-id".into(), id.to_string())]);
        for child in contents {
            soup.extract(child);
            soup.append(span, child);
        }
        soup.append(0, span);
    }
    soup.html(0)
}

/// HTML without the paragraph around all of it.
pub fn unwrap_outer_tag(html: &str) -> String {
    let mut soup = Soup::parse(html);
    if let &[only] = soup.children(0)
        && soup.name(only) == Some("p")
    {
        soup.unwrap(only);
    }
    soup.html(0)
}

impl Renderer {
    /// The document as an HTML file, with its pictures.
    pub(super) fn html(&self, document: &Document) -> Result<(String, Images)> {
        let output = document.render(&self.config());
        let mut images = Images::new();
        let body = self.fill(document, &output.html, &output.children, &mut images)?;
        let body = merge_math(&merge_tags(merge_tags(body, "b"), "i"));
        let html = dedent(&format!(
            r#"
            <!DOCTYPE html>
            <html>
                <head>
                    <meta charset="utf-8" />
                </head>
                <body>
                    {body}
                </body>
            </html>
"#
        ));
        Ok((html, images))
    }

    fn fill(&self, document: &Document, html: &str, children: &[BlockOutput], images: &mut Images) -> Result<String> {
        let settings = &self.settings;
        // Children mostly come in the order of their references.
        let ids: Vec<String> = children.iter().map(|c| c.id.to_string()).collect();
        let mut next = 0;
        fill_refs(html, |id| {
            let ahead = ids.get(next).is_some_and(|i| i == id).then_some(next);
            let Some(at) = ahead.or_else(|| ids.iter().rposition(|i| i == id)) else { return Ok(Some(String::new())) };
            next = at + 1;
            let child = &children[at];
            let kind = child.id.kind;
            let is_image = settings.image_blocks.contains(&kind);
            // Pictures inside a picture are part of it.
            let mut inner = Images::new();
            let into = if is_image { &mut inner } else { &mut *images };
            let mut content = self.fill(document, &child.html, &child.children, into)?;
            if is_image {
                if settings.extract_images {
                    let name = format!("{}.{}", child.id.to_path(), image_format().to_lowercase());
                    let image = self.image(document, child.id)?;
                    content = match document.block(child.id).picture_text.as_deref() {
                        Some(text) => format!("<p><img src='{name}' alt=\"{}\"></p>", html_escape(text)),
                        None => format!("<p>{content}<img src='{name}'></p>"),
                    };
                    match images.iter_mut().find(|i| i.0 == name) {
                        Some(known) => known.1 = image,
                        None => images.push((name, image)),
                    }
                }
            } else if settings.page_blocks.contains(&kind) && settings.paginate_output {
                content = format!("<div class='page' data-page-id='{}'>{content}</div>", child.id.page);
            }
            if settings.add_block_ids && !matches!(kind, BlockType::Line | BlockType::Span) {
                content = insert_block_id(&content, child.id);
            }
            Ok(Some(content))
        })
    }

    pub(super) fn markdown(&self, html: &str) -> Result<String> {
        let settings = &self.settings;
        let options = Options {
            paginate_output: settings.paginate_output,
            page_separator: settings.page_separator.clone(),
            inline_math_delimiters: settings.inline_math_delimiters.clone(),
            block_math_delimiters: settings.block_math_delimiters.clone(),
            html_tables_in_markdown: settings.html_tables_in_markdown,
        };
        let mut markdown = markdownify::cleanup(&markdownify::convert(html, &options)?);
        if settings.paginate_output {
            if !markdown.starts_with("\n\n") {
                markdown.insert_str(0, "\n\n");
            }
            if markdown.ends_with(&settings.page_separator) {
                markdown += "\n\n";
            }
        }
        Ok(markdown)
    }
}
