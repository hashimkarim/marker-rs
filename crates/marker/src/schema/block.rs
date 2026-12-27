use std::fmt;
use std::sync::Arc;

use imgops::Rgb;

use super::{BlockType, Polygon};

/// Names a block: its page, its position among the page's blocks, its type.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct BlockId {
    pub page: usize,
    /// `None` for a page without blocks.
    pub block: Option<usize>,
    pub kind: BlockType,
}

impl BlockId {
    /// The position among the page's blocks.
    pub fn index(&self) -> usize {
        self.block.expect("only a page can lack a block number")
    }

    /// The id in the form file names use.
    pub fn to_path(&self) -> String {
        self.to_string().replace('/', "_")
    }
}

impl fmt::Display for BlockId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.block {
            Some(block) => write!(f, "/page/{}/{}/{block}", self.page, self.kind),
            None => write!(f, "/page/{}", self.page),
        }
    }
}

/// Where a block's text came from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Method {
    /// The PDF's own text.
    PdfText,
    /// Any OCR, whichever model did it.
    Surya,
    Gemini,
}

impl Method {
    pub fn name(self) -> &'static str {
        match self {
            Method::PdfText => "pdftext",
            Method::Surya => "surya",
            Method::Gemini => "gemini",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Source {
    #[default]
    Layout,
    Heuristics,
    Processor,
}

impl Source {
    pub fn name(self) -> &'static str {
        match self {
            Source::Layout => "layout",
            Source::Heuristics => "heuristics",
            Source::Processor => "processor",
        }
    }
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct BlockMetadata {
    pub llm_request_count: i64,
    pub llm_error_count: i64,
    pub llm_tokens_used: i64,
    pub previous_text: String,
    pub previous_type: String,
    pub previous_order: i64,
}

impl BlockMetadata {
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "llm_request_count": self.llm_request_count,
            "llm_error_count": self.llm_error_count,
            "llm_tokens_used": self.llm_tokens_used,
            "previous_text": self.previous_text,
            "previous_type": self.previous_type,
            "previous_order": self.previous_order,
        })
    }

    pub fn merge(&mut self, other: &Self) {
        self.llm_request_count += other.llm_request_count;
        self.llm_error_count += other.llm_error_count;
        self.llm_tokens_used += other.llm_tokens_used;
        self.previous_text += &other.previous_text;
        self.previous_type += &other.previous_type;
        self.previous_order += other.previous_order;
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum SpanFormat {
    Plain,
    Math,
    Chemical,
    Bold,
    Italic,
    Highlight,
    Subscript,
    Superscript,
    Small,
    Code,
    Underline,
}

/// What a span holds besides its place on the page.
#[derive(Clone, PartialEq, Debug)]
pub struct SpanText {
    pub text: String,
    pub font: String,
    pub font_weight: f64,
    pub font_size: f64,
    pub minimum_position: usize,
    pub maximum_position: usize,
    pub formats: Vec<SpanFormat>,
    pub has_superscript: bool,
    pub has_subscript: bool,
    pub url: Option<String>,
}

impl SpanText {
    pub fn has(&self, format: SpanFormat) -> bool {
        self.formats.contains(&format)
    }
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct TableCell {
    pub rowspan: usize,
    pub colspan: usize,
    pub row_id: usize,
    pub col_id: usize,
    pub is_header: bool,
    pub text_lines: Vec<String>,
}

/// Any block. Python has a class per type; the fields that only some of them
/// have keep their default on the others.
#[derive(Clone, Debug)]
pub struct Block {
    pub id: BlockId,
    /// The type it was made as, which decides how it is rendered; a table
    /// that turns out to be text gets a new type in its id only.
    pub class: BlockType,
    pub polygon: Polygon,
    pub method: Option<Method>,
    /// The blocks inside this one, in reading order.
    pub structure: Option<Vec<BlockId>>,
    pub ignore_for_output: bool,
    pub replace_output_newlines: bool,
    pub source: Source,
    /// The likely types of a layout block with their confidence.
    pub top_k: Vec<(BlockType, f64)>,
    /// The layout model's estimate of the tokens needed to read this block.
    pub layout_token_count: Option<usize>,
    pub metadata: Option<BlockMetadata>,
    pub lowres_image: Option<Arc<Rgb>>,
    pub highres_image: Option<Arc<Rgb>>,
    /// Replaced by another block.
    pub removed: bool,
    /// The block's HTML, when a model or processor wrote it.
    pub html: Option<String>,
    pub has_continuation: bool,
    pub blockquote: bool,
    pub blockquote_level: usize,
    pub heading_level: Option<usize>,
    pub list_indent_level: usize,
    /// The labels inside a picture that `FigureBuilder` found.
    pub picture_text: Option<String>,
    pub description: Option<String>,
    pub code: Option<String>,
    /// The anchor of a [`BlockType::Reference`].
    pub reference: String,
    pub span: Option<Box<SpanText>>,
    pub cell: Option<Box<TableCell>>,
    /// A line with maths, by the way its pieces lie.
    pub has_math: bool,
    /// The text and index of a [`BlockType::Char`].
    pub char: Option<(char, usize)>,
}

impl Block {
    /// A block that has not joined a page yet; [`super::Page`] numbers it.
    pub fn new(kind: BlockType, polygon: Polygon) -> Self {
        use BlockType::*;
        Block {
            id: BlockId { page: 0, block: None, kind },
            class: kind,
            polygon,
            method: None,
            structure: None,
            ignore_for_output: matches!(kind, PageHeader | PageFooter),
            replace_output_newlines: matches!(kind, Caption | Footnote | Handwriting | PageHeader | PageFooter),
            source: Source::default(),
            top_k: Vec::new(),
            layout_token_count: None,
            metadata: None,
            lowres_image: None,
            highres_image: None,
            removed: false,
            html: None,
            has_continuation: false,
            blockquote: false,
            blockquote_level: 0,
            heading_level: None,
            list_indent_level: 0,
            picture_text: None,
            description: None,
            code: None,
            reference: String::new(),
            span: None,
            cell: None,
            has_math: false,
            char: None,
        }
    }

    pub fn kind(&self) -> BlockType {
        self.id.kind
    }

    pub fn structure(&self) -> &[BlockId] {
        self.structure.as_deref().unwrap_or(&[])
    }

    /// The HTML, unless it is missing or empty.
    pub fn html(&self) -> Option<&str> {
        self.html.as_deref().filter(|h| !h.is_empty())
    }

    pub fn metadata_mut(&mut self) -> &mut BlockMetadata {
        self.metadata.get_or_insert_default()
    }

    pub fn add_structure(&mut self, id: BlockId) {
        self.structure.get_or_insert_default().push(id);
    }

    /// Puts `new` in the place of `old`.
    pub fn replace_in_structure(&mut self, old: BlockId, new: BlockId) {
        if let Some(slot) = self.structure.iter_mut().flatten().find(|id| **id == old) {
            *slot = new;
        }
    }

    pub fn remove_from_structure(&mut self, ids: &[BlockId]) {
        if let Some(structure) = &mut self.structure {
            structure.retain(|id| !ids.contains(id));
        }
    }

    pub fn structure_index(&self, id: BlockId) -> Option<usize> {
        self.structure().iter().position(|s| *s == id)
    }
}
