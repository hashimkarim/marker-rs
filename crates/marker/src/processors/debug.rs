use std::path::{Path, PathBuf};

use ab_glyph::{Font, FontVec, PxScale, ScaleFont};
use imgops::Rgb;
use serde_json::{Value, json};

use super::{Context, Processor};
use crate::schema::{Block, BlockId, BlockType, Document, Page};
use crate::{Result, font, log, pyjson, settings};

settings! {
    /// Writes pictures and data that show how a document was read.
    DebugProcessor {
        debug_data_folder: String = "debug_data".into(),
        debug_layout_images: bool = false,
        debug_pdf_images: bool = false,
        debug_json: bool = false,
    }
}

const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 128, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const FONT_SIZE: f32 = 24.0;

impl Processor for DebugProcessor {
    fn name(&self) -> &'static str {
        "DebugProcessor"
    }

    fn run(&self, document: &mut Document, _: &Context) -> Result<()> {
        let name = document.filepath.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let base = name.rsplit_once('.').map_or(name.as_str(), |(base, _)| base);
        let folder = PathBuf::from(format!("{}/{base}", self.debug_data_folder.trim_end_matches('/')));
        if self.debug_layout_images || self.debug_pdf_images || self.debug_json {
            std::fs::create_dir_all(&folder)?;
        }
        document.debug_data_path = Some(folder.clone());
        let dumped = |what: &str| log::info(&format!("Dumped {what} to {}", self.debug_data_folder));
        if self.debug_layout_images {
            draw_pages(document, &folder, true)?;
            dumped("layout debug images");
        }
        if self.debug_pdf_images {
            draw_pages(document, &folder, false)?;
            dumped("PDF debug images");
        }
        if self.debug_json {
            let pages = document.pages.iter().map(page_json).collect::<Vec<_>>();
            std::fs::write(folder.join("blocks.json"), pyjson::dumps(&pages.into(), None))?;
            dumped("block debug data");
        }
        Ok(())
    }
}

/// Draws the blocks and lines of every page: the text of the lines on a white
/// page, or their numbers on the page itself.
fn draw_pages(document: &Document, folder: &Path, is_layout: bool) -> Result<()> {
    let font = FontVec::try_from_vec(std::fs::read(font::path()?)?)?;
    for page in &document.pages {
        let image = document.page_image(page, true)?;
        let size = [image.w as f64, image.h as f64];
        let mut image = if is_layout { Rgb::new(image.w, image.h, [255; 3]) } else { (*image).clone() };
        let place = |b: &Block| {
            let [x0, y0, x1, y1] = b.polygon.rescale(page.block.polygon.size(), size).bbox();
            [x0 as i64, y0 as i64, x1 as i64, y1 as i64]
        };
        for line in page.current_children().filter(|b| b.kind() == BlockType::Line) {
            let [x, y, ..] = place(line);
            if is_layout {
                label(&mut image, &font, [x + 1, y + 1], &document.raw_text(line.id), [0; 3]);
            } else {
                outline(&mut image, place(line), BLUE);
                label(&mut image, &font, [x + 1, y + 1], &line.id.index().to_string(), BLUE);
            }
        }
        let is_layout_block = |b: &&Block| !matches!(b.kind(), BlockType::Line | BlockType::Span);
        let blocks: Vec<&Block> = page.structure_blocks().filter(is_layout_block).collect();
        for block in &blocks {
            let [x, y, ..] = place(block);
            outline(&mut image, place(block), RED);
            label(&mut image, &font, [x + 1, y + 1], block.kind().name(), RED);
        }
        for (i, block) in blocks.iter().enumerate() {
            let [x, y, ..] = place(block);
            label(&mut image, &font, [x + 5, y + 5], &i.to_string(), GREEN);
        }
        let kind = if is_layout { "layout" } else { "pdf" };
        std::fs::write(folder.join(format!("{kind}_page_{}.png", page.number())), surya::encode_png(&image))?;
    }
    Ok(())
}

fn set(image: &mut Rgb, x: i64, y: i64, color: [u8; 3], share: f32) {
    if (0..image.w as i64).contains(&x) && (0..image.h as i64).contains(&y) {
        let old = &mut image.row_mut(y as usize)[x as usize];
        for (old, new) in old.iter_mut().zip(color) {
            *old = (*old as f32 + (new as f32 - *old as f32) * share).round() as u8;
        }
    }
}

fn outline(image: &mut Rgb, [x0, y0, x1, y1]: [i64; 4], color: [u8; 3]) {
    for x in x0..=x1 {
        set(image, x, y0, color, 1.0);
        set(image, x, y1, color, 1.0);
    }
    for y in y0..=y1 {
        set(image, x0, y, color, 1.0);
        set(image, x1, y, color, 1.0);
    }
}

/// Writes a text on a white ground.
fn label(image: &mut Rgb, font: &FontVec, [x, y]: [i64; 2], text: &str, color: [u8; 3]) {
    let height = font.height_unscaled() / font.units_per_em().unwrap_or(1000.0) * FONT_SIZE;
    let font = font.as_scaled(PxScale::from(height));
    let mut pen = ab_glyph::point(0.0, font.ascent().round());
    let mut glyphs = Vec::new();
    for c in text.chars().filter(|c| !c.is_control()) {
        let glyph = font.scaled_glyph(c);
        let advance = font.h_advance(glyph.id);
        glyphs.extend(font.outline_glyph(ab_glyph::Glyph { position: pen, ..glyph }));
        pen.x += advance;
    }
    let bounds = glyphs.iter().map(|g| g.px_bounds());
    let bounds = bounds.reduce(|a, b| ab_glyph::Rect {
        min: ab_glyph::point(a.min.x.min(b.min.x), a.min.y.min(b.min.y)),
        max: ab_glyph::point(a.max.x.max(b.max.x), a.max.y.max(b.max.y)),
    });
    let Some(bounds) = bounds else { return };
    // The ground starts at the corner, not where the ink does.
    for dy in 0..=(bounds.height() as i64) {
        for dx in 0..=(pen.x as i64) {
            set(image, x + dx, y + dy, [255; 3], 1.0);
        }
    }
    for glyph in glyphs {
        let at = glyph.px_bounds().min;
        glyph.draw(|dx, dy, share| {
            set(image, x + at.x as i64 + dx as i64, y + at.y as i64 + dy as i64, color, share.min(1.0));
        });
    }
}

/// The number of a type, which is what Python writes.
fn kind_json(kind: BlockType) -> String {
    let place = BlockType::ALL.iter().position(|k| *k == kind).expect("every type is listed");
    (place + 1).to_string()
}

fn id_json(id: &BlockId) -> Value {
    json!({"page_id": id.page, "block_id": id.block, "block_type": kind_json(id.kind)})
}

fn polygon_json(polygon: &crate::schema::Polygon) -> Value {
    json!({"polygon": polygon.to_json(), "bbox": polygon.bbox_json()})
}

/// What every block has.
fn common_json(block: &Block, description: &str) -> Value {
    let top_k = block.top_k.iter().map(|(kind, share)| (kind_json(*kind), json!(share)));
    let top_k: serde_json::Map<_, _> = top_k.collect();
    json!({
        "polygon": polygon_json(&block.polygon),
        "block_description": description,
        "block_type": kind_json(block.kind()),
        "block_id": block.id.block,
        "page_id": block.id.page,
        "text_extraction_method": block.method.map(|m| m.name()),
        "structure": block.structure.as_ref().map(|s| s.iter().map(id_json).collect::<Vec<_>>()),
        "ignore_for_output": block.ignore_for_output,
        "replace_output_newlines": block.replace_output_newlines,
        "source": block.source.name(),
        "top_k": if top_k.is_empty() { Value::Null } else { top_k.into() },
        "layout_token_count": block.layout_token_count,
        "metadata": block.metadata.as_ref().map(|m| m.to_json()),
        "removed": block.removed,
    })
}

fn block_json(block: &Block) -> Value {
    use BlockType::*;
    let mut out = common_json(block, block.class.description());
    let mut set = |name: &str, value: Value| out[name] = value;
    match block.class {
        Line => set("formats", if block.has_math { json!(["math"]) } else { Value::Null }),
        Span => {
            let span = block.span.as_ref().expect("a span has text");
            let formats: Vec<String> = span.formats.iter().map(|f| format!("{f:?}").to_lowercase()).collect();
            set("text", json!(span.text));
            set("font", json!(span.font));
            set("font_weight", json!(span.font_weight));
            set("font_size", json!(span.font_size));
            set("minimum_position", json!(span.minimum_position));
            set("maximum_position", json!(span.maximum_position));
            set("formats", json!(formats));
            set("has_superscript", json!(span.has_superscript));
            set("has_subscript", json!(span.has_subscript));
            set("url", json!(span.url));
        }
        Char => {
            let (c, place) = block.char.expect("a character");
            set("text", json!(c));
            set("idx", json!(place));
        }
        TableCell => {
            let cell = block.cell.as_ref().expect("a cell has text");
            set("rowspan", json!(cell.rowspan));
            set("colspan", json!(cell.colspan));
            set("row_id", json!(cell.row_id));
            set("col_id", json!(cell.col_id));
            set("is_header", json!(cell.is_header));
            set("text_lines", json!(cell.text_lines));
        }
        Reference => set("ref", json!(block.reference)),
        Code => set("code", json!(block.code)),
        Figure | Picture | Diagram => set("description", json!(block.description)),
        ListItem => set("list_indent_level", json!(block.list_indent_level)),
        SectionHeader => set("heading_level", json!(block.heading_level)),
        ListGroup | Text | TextInlineMath => {
            set("has_continuation", json!(block.has_continuation));
            if block.class != ListGroup {
                set("blockquote", json!(block.blockquote));
                set("blockquote_level", json!(block.blockquote_level));
            }
        }
        _ => {}
    }
    if !matches!(block.class, Line | Char | TableCell | Reference) {
        set("html", json!(block.html));
    }
    out
}

fn page_json(page: &Page) -> Value {
    let mut out = common_json(&page.block, BlockType::Page.description());
    let refs = page.refs.iter().map(|r| json!({"idx": r.idx, "page": r.page, "coord": r.coord}));
    let mut set = |name: &str, value: Value| out[name] = value;
    set("block_id", json!(page.id().block));
    set("children", page.children.iter().map(block_json).collect());
    set("excluded_block_types", json!([kind_json(BlockType::Line), kind_json(BlockType::Span)]));
    set("maximum_assignment_distance", json!(20));
    set("refs", refs.collect());
    set("ocr_errors_detected", json!(page.ocr_errors_detected));
    set("pdftext_page", page.pdftext_page.as_ref().map_or(Value::Null, |p| p.to_json(true)));
    // Python writes these as plain blocks.
    let plain = page.current_children().map(|b| {
        let mut out = common_json(b, b.class.description());
        out["lowres_image"] = Value::Null;
        out["highres_image"] = Value::Null;
        // The last one that Python writes.
        let removed = out["removed"].clone();
        if let Some(fields) = out.as_object_mut() {
            fields.shift_remove("removed");
            fields.insert("removed".into(), removed);
        }
        out
    });
    set("current_children", plain.collect());
    out
}
