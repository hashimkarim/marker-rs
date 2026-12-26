//! The structured formats: a tree of blocks, a flat list, or lines.

use pyext::html_escape;
use serde_json::{Map, Value, json};
use soup::{Soup, StrKind};

use super::Renderer;
use super::html::fill_refs;
use crate::Result;
use crate::schema::render::{SectionHierarchy, superscript};
use crate::schema::{Block, BlockId, BlockOutput, BlockType, Document, Polygon, sanitize_url};

/// A block of the JSON output.
#[derive(Clone, Debug)]
pub struct BlockJson {
    pub id: BlockId,
    pub html: String,
    pub polygon: Polygon,
    /// `None` for a block whose HTML is complete.
    pub children: Option<Vec<BlockJson>>,
    pub section_hierarchy: SectionHierarchy,
    /// JPEG files in base 64, by block.
    pub images: Option<Map<String, Value>>,
}

/// The text of a structured output, and the output.
pub(super) fn text(value: Value) -> Result<(String, Option<Value>, super::html::Images)> {
    Ok((serde_json::to_string_pretty(&value)?, Some(value), Vec::new()))
}

/// Blocks that keep their children apart.
fn has_parts(kind: BlockType) -> bool {
    use BlockType::*;
    matches!(kind, FigureGroup | TableGroup | ListGroup | PictureGroup | Page | Table | Form | TableOfContents)
}

fn hierarchy_json(hierarchy: &SectionHierarchy) -> Value {
    hierarchy.iter().map(|(level, id)| (level.to_string(), id.to_string().into())).collect::<Map<_, _>>().into()
}

/// The HTML of a block with that of its children filled in.
pub fn json_to_html(block: &BlockOutput) -> String {
    fn splice(block: &BlockOutput) -> String {
        let fill = |id: &str| Ok(block.children.iter().rev().find(|c| c.id.to_string() == id).map(splice));
        fill_refs(&block.html, fill).expect("filling in HTML does not fail")
    }
    if block.children.is_empty() { block.html.clone() } else { soup::normalize(&splice(block)) }
}

fn encode_base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let bits = chunk.iter().fold(0u32, |a, b| a << 8 | *b as u32) << (8 * (3 - chunk.len()));
        for i in 0..4 {
            let digit = DIGITS[(bits >> (18 - 6 * i) & 63) as usize] as char;
            out.push(if i <= chunk.len() { digit } else { '=' });
        }
    }
    out
}

impl BlockJson {
    fn to_json(&self) -> Value {
        json!({
            "id": self.id.to_string(),
            "block_type": self.id.kind.name(),
            "html": self.html,
            "polygon": self.polygon.0,
            "bbox": self.polygon.bbox(),
            "children": self.children.as_ref().map(|c| c.iter().map(Self::to_json).collect::<Vec<_>>()),
            "section_hierarchy": hierarchy_json(&self.section_hierarchy),
            "images": self.images,
        })
    }

    fn all_images(&self) -> Map<String, Value> {
        let mut images = self.images.clone().unwrap_or_default();
        self.children.iter().flatten().for_each(|c| images.extend(c.all_images()));
        images
    }

    /// The HTML of a block with that of its children, and its pictures.
    fn whole_html(&self, image_blocks: &[BlockType]) -> String {
        let children = self.children.as_deref().unwrap_or(&[]);
        if children.is_empty() {
            return if image_blocks.contains(&self.id.kind) {
                format!("<p>{}<img src='{}'></p>", self.html, self.id)
            } else {
                self.html.clone()
            };
        }
        let html: Vec<(String, String)> =
            children.iter().map(|c| (c.id.to_string(), c.whole_html(image_blocks))).collect();
        let mut soup = Soup::parse(&self.html);
        for tag in soup.find_all(0, &["content-ref"]) {
            let id = soup.attr_str(tag, "src").unwrap_or_default();
            if let Some((_, html)) = html.iter().find(|h| h.0 == id) {
                let text = soup.new_string(StrKind::Text, html.clone());
                soup.replace_with(tag, text);
            }
        }
        // The children were put in as text, with their tags escaped.
        soup::unescape(&soup.html(0))
    }
}

impl Renderer {
    fn block_json(&self, document: &Document, block: &BlockOutput) -> Result<BlockJson> {
        let mut out = BlockJson {
            id: block.id,
            html: block.html.clone(),
            polygon: block.polygon,
            children: None,
            section_hierarchy: block.section_hierarchy.clone(),
            images: None,
        };
        if has_parts(block.id.kind) {
            let children = block.children.iter().map(|c| self.block_json(document, c));
            out.children = Some(children.collect::<Result<_>>()?);
        } else {
            let mut images = Map::new();
            out.html = soup::normalize(&self.splice(document, block, &mut images)?);
            out.images = Some(images);
        }
        Ok(out)
    }

    /// The HTML below a block in one piece; pictures stay a reference.
    fn splice(&self, document: &Document, block: &BlockOutput, images: &mut Map<String, Value>) -> Result<String> {
        let is_image = |id: BlockId| self.settings.extract_images && self.settings.image_blocks.contains(&id.kind);
        let base64 = |id: BlockId| -> Result<Value> {
            let image = self.image(document, id)?;
            if image.w == 0 || image.h == 0 {
                return Err(format!("the picture {id} has no area").into());
            }
            Ok(encode_base64(&imgops::encode_jpeg(&image)).into())
        };
        let html = fill_refs(&block.html, |id| {
            let Some(child) = block.children.iter().rev().find(|c| c.id.to_string() == id) else { return Ok(None) };
            if is_image(child.id) {
                images.insert(id.into(), base64(child.id)?);
                return Ok(None);
            }
            self.splice(document, child, images).map(Some)
        })?;
        if is_image(block.id) {
            images.insert(block.id.to_string(), base64(block.id)?);
        }
        Ok(html)
    }

    fn pages(&self, document: &Document) -> Result<Vec<BlockJson>> {
        document.render(&self.config()).children.iter().map(|p| self.block_json(document, p)).collect()
    }

    pub(super) fn json(&self, document: &Document) -> Result<Value> {
        let pages: Vec<Value> = self.pages(document)?.iter().map(BlockJson::to_json).collect();
        Ok(json!({"children": pages, "block_type": "Document"}))
    }

    pub(super) fn chunks(&self, document: &Document) -> Result<Value> {
        let mut blocks = Vec::new();
        for page in self.pages(document)? {
            // Python takes the last number of the page's id, which counts its
            // blocks unless there are none.
            let number = page.id.block.unwrap_or(page.id.page);
            for block in page.children.iter().flatten() {
                blocks.push(json!({
                    "id": block.id.to_string(),
                    "block_type": block.id.kind.name(),
                    "html": block.whole_html(&self.settings.image_blocks),
                    "page": number,
                    "polygon": block.polygon.0,
                    "bbox": block.polygon.bbox(),
                    "section_hierarchy": hierarchy_json(&block.section_hierarchy),
                    "images": block.all_images(),
                }));
            }
        }
        let outline = |polygon: &Polygon| json!({"bbox": polygon.bbox(), "polygon": polygon.0});
        let pages = document.pages.iter().map(|p| (p.number().to_string(), outline(&p.block.polygon)));
        Ok(json!({"blocks": blocks, "page_info": pages.collect::<Map<_, _>>()}))
    }

    pub(super) fn ocr_json(&self, document: &Document) -> Value {
        use BlockType::*;
        let outline = |block: &Block, id: BlockId| {
            let mut out = json!({"id": id.to_string(), "block_type": id.kind.name()});
            out["polygon"] = json!(block.polygon.0);
            out["bbox"] = json!(block.polygon.bbox());
            out
        };
        let entry = |block: &Block, html: Option<&str>, children: Option<Vec<Value>>| {
            json!({
                "id": block.id.to_string(), "block_type": block.kind().name(), "html": html,
                "polygon": block.polygon.0, "bbox": block.polygon.bbox(), "children": children,
            })
        };
        let char = |id: &BlockId| {
            let block = document.block(*id);
            json!({
                "id": id.to_string(), "block_type": id.kind.name(), "text": block.char.map(|c| c.0),
                "polygon": block.polygon.0, "bbox": block.polygon.bbox(),
            })
        };
        let page = |page: &crate::schema::Page| {
            let equations: Vec<&Block> = page.current_children().filter(|b| b.kind() == Equation).collect();
            let in_equation: Vec<BlockId> = equations.iter().flat_map(|e| e.structure()).copied().collect();
            let mut lines: Vec<Value> = page
                .current_children()
                .filter(|b| !matches!(b.kind(), Line | Span | Char | Equation) && b.structure().is_empty())
                .filter_map(|b| Some(entry(b, Some(b.html()?), None)))
                .collect();
            for line in page.current_children().filter(|b| b.kind() == Line && !in_equation.contains(&b.id)) {
                let chars = line.structure().iter().flat_map(|s| document.block(*s).structure());
                lines.push(entry(line, Some(&formatted_text(document, line.id)), Some(chars.map(char).collect())));
            }
            lines.extend(equations.iter().map(|e| entry(e, e.html.as_deref(), None)));
            let mut out = outline(&page.block, page.id());
            out["children"] = lines.into();
            out
        };
        json!({"children": document.pages.iter().map(page).collect::<Vec<_>>(), "block_type": "Document"})
    }
}

/// `Line.formatted_text`: a line's spans as simple HTML.
pub(crate) fn formatted_text(document: &Document, line: BlockId) -> String {
    use crate::schema::SpanFormat;
    let mut out = String::new();
    for id in document.contained(line, Some(&[BlockType::Span])) {
        let Some(span) = &document.block(id).span else { continue };
        let mut text = html_escape(&span.text);
        if span.has_superscript {
            text = superscript(&text);
        }
        if let Some(url) = span.url.as_deref().and_then(sanitize_url) {
            text = format!("<a href='{url}'>{text}</a>");
        }
        if span.has(SpanFormat::Math) {
            text = format!("<math display='inline'>{text}</math>");
        } else {
            for (format, tag) in [(SpanFormat::Italic, "i"), (SpanFormat::Bold, "b")] {
                if span.has(format) {
                    text = format!("<{tag}>{text}</{tag}>");
                }
            }
        }
        out += &text;
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn base64() {
        for (bytes, text) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foobar", "Zm9vYmFy")] {
            assert_eq!(super::encode_base64(bytes.as_bytes()), text);
        }
    }
}
