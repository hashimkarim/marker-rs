//! Blocks to HTML. Each block's HTML refers to its children with
//! `<content-ref>` tags, which the renderers fill in.

use std::collections::BTreeMap;

use pyext::{html_escape, strip};

use super::{Block, BlockId, BlockType, Document, Polygon, SpanFormat, SpanText, TableCell};
use crate::regex;
use crate::util::{collapse_blank_lines, unwrap_math};

/// The headings a block is under, by level.
pub type SectionHierarchy = BTreeMap<usize, BlockId>;

#[derive(Clone, Copy, Debug, Default)]
pub struct RenderConfig {
    pub keep_pageheader_in_output: bool,
    pub keep_pagefooter_in_output: bool,
    pub add_block_ids: bool,
}

#[derive(Clone, Debug)]
pub struct BlockOutput {
    pub html: String,
    pub polygon: Polygon,
    pub id: BlockId,
    pub children: Vec<BlockOutput>,
    pub section_hierarchy: SectionHierarchy,
}

#[derive(Clone, Debug)]
pub struct DocumentOutput {
    pub children: Vec<BlockOutput>,
    pub html: String,
}

fn content_refs<'a>(ids: impl IntoIterator<Item = &'a BlockId>) -> String {
    ids.into_iter().map(|id| format!("<content-ref src='{id}'></content-ref>")).collect()
}

/// The address, escaped for an attribute, if it is of a harmless kind.
pub fn sanitize_url(url: &str) -> Option<String> {
    let url = strip(url);
    regex!(SAFE, r"(?i)^(?:https?://|mailto:|#|/)");
    SAFE.is_match(url).then(|| html_escape(url))
}

/// Puts leading digits and punctuation in `<sup>`, or everything if there
/// are none.
pub(crate) fn superscript(text: &str) -> String {
    let word = |c: char| (pyext::is_alnum(c) || c == '_') && !c.is_ascii_digit();
    let end = text.find(word).unwrap_or(text.len());
    let out = if end > 0 { format!("<sup>{}</sup>{}", &text[..end], &text[end..]) } else { text.into() };
    if out.contains("<sup>") { out } else { format!("<sup>{out}</sup>") }
}

const HYPHENS: &str = r"[\-\u{2010}\u{2011}\u{ad}\u{2013}—¬]";

/// Joins a word that is split over two lines.
fn strip_trailing_hyphens(text: &str, next: &str, html: String) -> String {
    regex!(HYPHEN, &format!(r"{HYPHENS}~*"));
    regex!(HYPHEN_END, &format!(r"{HYPHENS}~*\z"));
    regex!(LOWER, r"^~*\p{Ll}");
    if !(HYPHEN_END.is_match(text) && LOWER.is_match(next)) {
        return html;
    }
    match HYPHEN.find_iter(&html).last() {
        Some(m) => format!("{}{}", &html[..m.start()], &html[m.end()..]),
        None => html,
    }
}

fn span_html(span: &SpanText) -> String {
    let newline = ['\n', '\r'];
    let trimmed = span.text.trim_end_matches(newline);
    let ends_line = trimmed.len() < span.text.len();
    let mut text = trimmed.trim_start_matches(newline).to_owned();
    if ends_line && !text.ends_with('-') {
        text.push(' ');
    }
    // Hyphens at line breaks inside the span.
    text = html_escape(&text.replace("-\n", ""));
    text = collapse_blank_lines(&text).replace('\u{a0}', " ");
    if span.has_superscript {
        text = superscript(&text);
    }
    if let Some(url) = span.url.as_deref().and_then(sanitize_url) {
        text = format!("<a href='{url}'>{text}</a>");
    }
    let mut wrap = |on: bool, tag: &str| {
        if on {
            text = format!("<{tag}>{text}</{tag}>");
        }
    };
    use SpanFormat::*;
    if span.has(Math) {
        let block = ["split", "align", "gather", "multline"].iter().any(|e| text.contains(&format!("\\begin{{{e}}}")));
        text = format!("<math display='{}'>{text}</math>", if block { "block" } else { "inline" });
    } else {
        wrap(span.has(Code), "code");
        wrap(span.has(Small), "small");
        wrap(span.has(Underline), "u");
        wrap(span.has(Subscript), "sub");
        wrap(!span.has(Subscript) && span.has(Superscript) && !span.has_superscript, "sup");
        wrap(span.has(Highlight), "mark");
        wrap(span.has(Italic), "i");
        wrap(span.has(Bold), "b");
    }
    unwrap_math(&text)
}

/// A table cell as `<td>` or `<th>`; `id` is written out if given.
pub(crate) fn cell_html(cell: &TableCell, id: Option<BlockId>) -> String {
    let tag = if cell.is_header { "th" } else { "td" };
    let mut open = tag.to_owned();
    if cell.rowspan > 1 {
        open += &format!(" rowspan={}", cell.rowspan);
    }
    if cell.colspan > 1 {
        open += &format!(" colspan={}", cell.colspan);
    }
    if let Some(id) = id {
        open += &format!(" data-block-id=\"{id}\"");
    }
    format!("<{open}>{}</{tag}>", cell.text_lines.join("<br>"))
}

/// `BaseTable.format_cells`: a table from its cells.
pub(crate) fn table_html<'a>(cells: impl IntoIterator<Item = (&'a TableCell, Option<BlockId>)>) -> String {
    let mut cells: Vec<_> = cells.into_iter().collect();
    cells.sort_by_key(|(c, _)| (c.row_id, c.col_id));
    let rows = cells.chunk_by(|a, b| a.0.row_id == b.0.row_id);
    let rows = rows.map(|r| format!("<tr>{}</tr>", r.iter().map(|(c, id)| cell_html(c, *id)).collect::<String>()));
    format!("<table><tbody>{}</tbody></table>", rows.collect::<String>())
}

/// `<p>` around the whole text, if it is one paragraph.
fn outer_paragraph(html: &str) -> Option<&str> {
    regex!(OUTER, r"(?s)^<p[^>]*>(.*)</p>\n?\z");
    OUTER.captures(html).map(|c| c.get(1).unwrap().as_str())
}

/// The template of a block that has no HTML of its own.
fn base_html(block: &Block, ignore: bool, children: &[BlockId]) -> String {
    if ignore {
        return String::new();
    }
    let template = content_refs(children);
    if block.replace_output_newlines { format!("<p>{template}</p>") } else { template }
}

/// `handle_html_output`: the block's own HTML, in a paragraph if it is not
/// already a block element, after any anchors.
fn own_html(block: &Block, ignore: bool, html: &str, anchors: &[BlockId]) -> String {
    if ignore {
        return String::new();
    }
    regex!(BLOCK_TAG, r"(?i)^<(?:p|div|h[1-6]|ul|ol|li|table|pre|blockquote|dl|figure|hr)\b");
    let body = strip(html);
    let prefix = base_html(block, false, anchors);
    if body.is_empty() || BLOCK_TAG.is_match(body) {
        return prefix + body;
    }
    format!("{prefix}<p{}>{body}</p>", attributes(block))
}

fn attributes(block: &Block) -> String {
    let class = if block.has_continuation { " class='has-continuation'" } else { "" };
    format!(" block-type='{}'{class}", block.kind())
}

impl Document {
    pub fn render(&self, config: &RenderConfig) -> DocumentOutput {
        let mut hierarchy = SectionHierarchy::new();
        let mut children: Vec<BlockOutput> = Vec::new();
        for page in &self.pages {
            let mut output = BlockOutput {
                html: String::new(),
                polygon: page.block.polygon,
                id: page.id(),
                children: Vec::new(),
                section_hierarchy: SectionHierarchy::new(),
            };
            for id in page.structure() {
                let child = self.render_block(*id, page.structure(), hierarchy, config);
                hierarchy = child.section_hierarchy.clone();
                output.children.push(child);
            }
            output.html = content_refs(output.children.iter().map(|c| &c.id));
            output.section_hierarchy = hierarchy.clone();
            children.push(output);
        }
        DocumentOutput { html: content_refs(children.iter().map(|c| &c.id)), children }
    }

    /// Renders a block below `siblings`.
    pub fn render_block(
        &self,
        id: BlockId,
        siblings: &[BlockId],
        mut hierarchy: SectionHierarchy,
        config: &RenderConfig,
    ) -> BlockOutput {
        let block = self.block(id);
        if let (BlockType::SectionHeader, Some(level @ 1..)) = (id.kind, block.heading_level) {
            hierarchy.split_off(&level);
            hierarchy.insert(level, id);
        }
        let mut children = Vec::new();
        for child in block.structure() {
            if id.kind == BlockType::Line {
                children.push(self.render_block(*child, siblings, hierarchy.clone(), config));
                continue;
            }
            let child = self.render_block(*child, block.structure(), hierarchy, config);
            hierarchy = child.section_hierarchy.clone();
            children.push(child);
        }
        let html = match id.kind {
            BlockType::Line => self.line_html(id, &children, siblings),
            _ => self.block_html(block, &mut children, config),
        };
        if id.kind == BlockType::Line {
            children.clear();
        }
        BlockOutput { html, polygon: block.polygon, id: block.id, children, section_hierarchy: hierarchy }
    }

    fn line_html(&self, id: BlockId, spans: &[BlockOutput], siblings: &[BlockId]) -> String {
        regex!(TAG, "<[^>]+>");
        let html: String = spans.iter().map(|s| s.html.as_str()).collect();
        match siblings.iter().skip_while(|s| **s != id).nth(1) {
            Some(next) => {
                let text = TAG.replace_all(&html, "").into_owned();
                strip_trailing_hyphens(strip(&text), &self.raw_text(*next), html)
            }
            None => html.trim_matches(' ').into(),
        }
    }

    fn block_html(&self, block: &Block, children: &mut [BlockOutput], config: &RenderConfig) -> String {
        use BlockType::*;
        let kind = block.kind();
        let all: Vec<BlockId> = children.iter().map(|c| c.id).collect();
        let anchors: Vec<BlockId> = all.iter().copied().filter(|id| id.kind == Reference).collect();
        let ignore = match block.class {
            PageHeader if config.keep_pageheader_in_output => false,
            PageFooter if config.keep_pagefooter_in_output => false,
            ComplexRegion if block.html().is_some() => false,
            _ => block.ignore_for_output,
        };
        let base = |ids: &[BlockId]| base_html(block, ignore, ids);
        let own = block.html().map(|html| own_html(block, ignore, html, &anchors));
        let typed = |inner: &str| format!("<p block-type='{kind}'>{inner}</p>");
        match block.class {
            Span if ignore => String::new(),
            Span => match block.html() {
                Some(html) => html.into(),
                None => span_html(block.span.as_ref().expect("a span has text")),
            },
            Line | Page | Document | Char => base(&all),
            Caption | Footnote | Handwriting | TableGroup => own.unwrap_or_else(|| base(&all)),
            FigureGroup | PictureGroup => block.html().map_or_else(|| base(&all), str::to_owned),
            PageHeader | PageFooter => own.filter(|_| !ignore).unwrap_or_else(|| base(&all)),
            ComplexRegion => own.unwrap_or_else(|| format!("<p>{}</p>", base(&all))),
            ChemicalBlock => match block.html() {
                Some(html) => base(&anchors) + &typed(html),
                None => typed(&base(&all)),
            },
            Code => match block.html() {
                Some(html) => html.into(),
                None => format!("<pre>{}</pre>", html_escape(block.code.as_deref().unwrap_or(""))),
            },
            Figure | Picture | Diagram => own.unwrap_or_else(|| {
                let id = block.id;
                let description = block.description.as_deref().filter(|d| !d.is_empty()).map_or(String::new(), |d| {
                    format!("<p role='img' data-original-image-id='{id}'>Image {id} description: {d}</p>")
                });
                let text = block.picture_text.as_deref().filter(|t| !t.is_empty());
                let text = text.map_or(String::new(), |t| format!("<p role='img'>{}</p>", html_escape(t)));
                base(&anchors) + &text + &description
            }),
            Equation => match block.html() {
                Some(html) => {
                    regex!(MATH, r"(?i)<math\b");
                    let html = strip(html);
                    let mut inner = outer_paragraph(html).filter(|i| !i.contains("<p")).unwrap_or(html).to_owned();
                    let block_mode = inner.contains("display=\"block\"") || inner.contains("display='block'");
                    if inner.contains("<math") && !block_mode {
                        inner = MATH.replace(&inner, "<math display=\"block\"").into_owned();
                    }
                    base(&anchors) + &typed(&inner)
                }
                None => typed(&base(&all)),
            },
            Bibliography if ignore => String::new(),
            Bibliography => own.unwrap_or_else(|| typed(&base(&all))),
            Text | TextInlineMath if ignore => String::new(),
            Text | TextInlineMath => own.unwrap_or_else(|| {
                let paragraph = format!("<p{}>{}</p>", attributes(block), base(&all));
                let level = if block.blockquote { block.blockquote_level } else { 0 };
                format!("{}{paragraph}{}", "<blockquote>".repeat(level), "</blockquote>".repeat(level))
            }),
            ListGroup => own.unwrap_or_else(|| format!("<p{}><ul>{}</ul></p>", attributes(block), base(&all))),
            ListItem => {
                remove_bullet(children);
                let inner = match own {
                    Some(html) => strip(&html).replace("<li>", "").replace("</li>", ""),
                    None => base(&all),
                };
                match block.list_indent_level {
                    0 => format!("<li block-type='{kind}'>{inner}</li>"),
                    n => format!("<ul><li block-type='{kind}' class='list-indent-{n}'>{inner}</li></ul>"),
                }
            }
            Reference => format!("<span id='{}'>{}</span>", block.reference, base(&all)),
            SectionHeader if ignore => String::new(),
            SectionHeader => {
                let level = block.heading_level.filter(|l| *l > 0).unwrap_or(2);
                match block.html() {
                    Some(html) => {
                        regex!(HEADING, r"(?i)<h[1-6]\b");
                        regex!(OUTER, r"(?is)^<p[^>]*>(.*)</p>\n?\z");
                        let mut body = strip(html);
                        if body.is_empty() || HEADING.is_match(body) {
                            return own.unwrap();
                        }
                        if let Some(inner) = OUTER.captures(body).map(|c| c.get(1).unwrap().as_str())
                            && !inner.to_lowercase().contains("<p")
                        {
                            body = strip(inner);
                        }
                        format!("{}<h{level}>{body}</h{level}>", base(&anchors))
                    }
                    None => format!("<h{level}>{}</h{level}>", base(&all)),
                }
            }
            Table | Form | TableOfContents => {
                let cells = all.iter().filter(|id| id.kind == TableCell).map(|id| self.block(*id));
                let cells: Vec<_> = cells.filter_map(|b| Some((&**b.cell.as_ref()?, b.id))).collect();
                match block.html() {
                    Some(html) => base(&anchors) + html,
                    None if !cells.is_empty() => {
                        let id = |id| config.add_block_ids.then_some(id);
                        base(&anchors) + &table_html(cells.iter().map(|(c, i)| (*c, id(*i))))
                    }
                    None => format!("<p>{}</p>", base(&all)),
                }
            }
            TableCell => {
                cell_html(block.cell.as_ref().expect("a table cell has text"), config.add_block_ids.then_some(block.id))
            }
        }
    }
}

/// Drops the bullet character that starts a list item's first line.
fn remove_bullet(children: &mut [BlockOutput]) {
    regex!(BULLET, r"(^|[\n ]|<[^>]*>)[•●○ഠ ം◦■▪▫–—-]( )");
    let Some(mut first) = children.first_mut() else { return };
    while !first.children.is_empty() {
        first = &mut first.children[0];
    }
    if first.id.kind == BlockType::Line {
        first.html = BULLET.replace(&first.html, "$1$2").into_owned();
    }
}
