//! A finished document as Markdown, HTML, JSON or chunks.

mod html;
mod json;
pub mod markdownify;

use std::sync::Arc;

use imgops::Rgb;
use serde_json::{Value, json};

use crate::config::Config;
use crate::schema::{BlockId, BlockType, Document, RenderConfig};
use crate::table_recon::most_common;
use crate::{Result, settings};

pub use html::unwrap_outer_tag;
pub use json::{BlockJson, json_to_html};

settings! {
    /// The settings of all renderers; each class takes those it knows.
    BaseRenderer {
        image_blocks: Vec<BlockType> = vec![BlockType::Picture, BlockType::Figure, BlockType::Diagram],
        extract_images: bool = true,
        image_extraction_mode: String = "highres".into(),
        keep_pageheader_in_output: bool = false,
        keep_pagefooter_in_output: bool = false,
        add_block_ids: bool = false,
        page_blocks: Vec<BlockType> = vec![BlockType::Page],
        paginate_output: bool = false,
        page_separator: String = "-".repeat(48),
        inline_math_delimiters: [String; 2] = ["$".into(), "$".into()],
        block_math_delimiters: [String; 2] = ["$$".into(), "$$".into()],
        html_tables_in_markdown: bool = false,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Markdown,
    Html,
    Json,
    Chunks,
    OcrJson,
}

impl Format {
    /// The Python class that writes this format.
    pub fn class(self) -> &'static str {
        match self {
            Format::Markdown => "MarkdownRenderer",
            Format::Html => "HTMLRenderer",
            Format::Json => "JSONRenderer",
            Format::Chunks => "ChunkRenderer",
            Format::OcrJson => "OCRJSONRenderer",
        }
    }

    /// The format of `--output_format`.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "markdown" => Format::Markdown,
            "html" => Format::Html,
            "json" => Format::Json,
            "chunks" => Format::Chunks,
            "ocr_json" => Format::OcrJson,
            _ => return None,
        })
    }

    /// The format of a renderer's import path.
    pub fn from_class(path: &str) -> Option<Self> {
        let class = path.rsplit('.').next()?;
        [Format::Markdown, Format::Html, Format::Json, Format::Chunks, Format::OcrJson]
            .into_iter()
            .find(|f| f.class() == class)
    }

    /// The extension of the output file.
    pub fn extension(self) -> &'static str {
        match self {
            Format::Markdown => "md",
            Format::Html => "html",
            _ => "json",
        }
    }
}

/// A converted document.
#[derive(Clone, Debug)]
pub struct Rendered {
    pub format: Format,
    /// Markdown or HTML, or the JSON of a structured format without its
    /// metadata.
    pub text: String,
    /// The structured formats as a value.
    pub value: Option<Value>,
    /// The pictures of Markdown and HTML by file name.
    pub images: Vec<(String, Arc<Rgb>)>,
    pub metadata: Value,
}

pub struct Renderer {
    format: Format,
    settings: BaseRenderer,
    /// `image_blocks` as names. Those in a config file match no block, but the
    /// chunks compare names.
    image_names: Vec<String>,
}

impl Renderer {
    pub fn new(format: Format, config: &Config) -> Result<Self> {
        let settings = BaseRenderer::named(format.class(), config)?;
        let mut image_names = settings.image_blocks.iter().map(|b| b.name().to_owned()).collect();
        for key in ["image_blocks".to_owned(), format!("{}_image_blocks", format.class())] {
            if let Some(names) = config.get(&key) {
                let names = names.as_array().into_iter().flatten();
                image_names = names.filter_map(|n| n.as_str().map(str::to_owned)).collect();
            }
        }
        Ok(Renderer { format, settings, image_names })
    }

    pub fn render(&self, document: &mut Document) -> Result<Rendered> {
        let format = self.format;
        let (text, value, images) = match format {
            Format::Markdown | Format::Html => {
                let (html, images) = self.html(document)?;
                let text = if format == Format::Html { html } else { self.markdown(&html)? };
                (text, None, images)
            }
            Format::Json => json::text(self.json(document)?)?,
            Format::Chunks => json::text(self.chunks(document)?)?,
            Format::OcrJson => json::text(self.ocr_json(document))?,
        };
        let metadata = if format == Format::OcrJson { Value::Null } else { metadata(document) };
        Ok(Rendered { format, text, value, images, metadata })
    }

    fn config(&self) -> RenderConfig {
        RenderConfig {
            keep_pageheader_in_output: self.settings.keep_pageheader_in_output,
            keep_pagefooter_in_output: self.settings.keep_pagefooter_in_output,
            add_block_ids: self.settings.add_block_ids,
        }
    }

    fn image(&self, document: &Document, id: BlockId) -> Result<Arc<Rgb>> {
        document.block_image(id, self.settings.image_extraction_mode == "highres", [0.0; 2])
    }
}

/// What the `_meta.json` file of an output contains.
pub fn metadata(document: &mut Document) -> Value {
    let toc = document.table_of_contents.as_ref().map(|items| {
        let item = |t: &crate::schema::TocItem| {
            json!({
                "title": t.title, "heading_level": t.heading_level, "page_id": t.page, "polygon": t.polygon.to_json(),
            })
        };
        items.iter().map(item).collect::<Vec<_>>()
    });
    let pages: Vec<Value> = document
        .pages
        .iter_mut()
        .map(|page| {
            let counts = most_common(page.children.iter().map(|b| b.kind()));
            let total = page.aggregate_metadata().clone();
            json!({
                "page_id": page.number(),
                "text_extraction_method": page.block.method.map(|m| m.name()),
                "block_counts": counts.iter().map(|(kind, n)| json!([kind.name(), n])).collect::<Vec<_>>(),
                "block_metadata": total.to_json(),
            })
        })
        .collect();
    let mut out = json!({"table_of_contents": toc, "page_stats": pages});
    if let Some(path) = &document.debug_data_path {
        out["debug_data_path"] = path.to_string_lossy().into();
    }
    out
}
