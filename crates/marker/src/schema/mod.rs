//! The document model: pages of blocks that refer to each other by id.

mod block;
mod document;
mod page;
mod polygon;
pub(crate) mod render;

pub use block::{Block, BlockId, BlockMetadata, Method, Source, SpanFormat, SpanText, TableCell};
pub use document::{Document, TocItem};
pub use page::{Page, ProviderLine};
pub use polygon::Polygon;
pub use render::{BlockOutput, DocumentOutput, RenderConfig, sanitize_url};

macro_rules! block_types {
    ($($name:ident)*) => {
        /// `marker.schema.BlockTypes`.
        #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
        pub enum BlockType {
            $($name,)*
        }

        impl BlockType {
            pub const ALL: &[BlockType] = &[$(BlockType::$name,)*];

            pub fn name(self) -> &'static str {
                match self {
                    $(BlockType::$name => stringify!($name),)*
                }
            }
        }
    };
}

block_types!(
    Line Span Char FigureGroup TableGroup ListGroup
    PictureGroup Page Caption Code Figure Footnote
    Form Equation Handwriting TextInlineMath ListItem PageFooter
    PageHeader Picture SectionHeader Table Text TableOfContents
    Document ComplexRegion TableCell Reference Bibliography ChemicalBlock
    Diagram
);

impl std::fmt::Display for BlockType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

impl std::str::FromStr for BlockType {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        Self::ALL.iter().copied().find(|t| t.name() == s).ok_or_else(|| format!("unknown block type {s}"))
    }
}

impl BlockType {
    /// What such a block is, in Python's words.
    pub fn description(self) -> &'static str {
        match self {
            Self::Line => "A line of text.",
            Self::Span => "A span of text inside a line.",
            Self::Char => "A single character inside a span.",
            Self::FigureGroup => "A group that contains a figure and associated captions.",
            Self::TableGroup => "A table along with associated captions.",
            Self::ListGroup => "A group of list items that should be rendered together.",
            Self::PictureGroup => "A picture along with associated captions.",
            Self::Page => "A single page in the document.",
            Self::Caption => {
                "A text caption that is directly above or below an image or table. Only used for text describing the image or table.  "
            }
            Self::Code => "A programming code block.",
            Self::Figure => "A chart or other image that contains data.",
            Self::Footnote => "A footnote that explains a term or concept in the document.",
            Self::Form => {
                "A form, such as a tax form, that contains fields and labels.  It most likely doesn't have a table structure."
            }
            Self::Equation => "A block math equation.",
            Self::Handwriting => "A region that contains handwriting.",
            Self::TextInlineMath => {
                "A text block that contains inline math.  This is not used for italic text or references - only for text that contains math."
            }
            Self::ListItem => {
                "A list item that is part of a list.  This block is used to represent a single item in a list."
            }
            Self::PageFooter => "Text that appears at the bottom of a page, like a page number.",
            Self::PageHeader => "Text that appears at the top of a page, like a page title.",
            Self::Picture => "An image block that represents a picture.",
            Self::SectionHeader => "The header of a section of text or other blocks.",
            Self::Table => "A table of data, like a results table.  It will be in a tabular format.",
            Self::Text => "A paragraph or line of text.",
            Self::TableOfContents => "A table of contents.",
            Self::Document => "",
            Self::ComplexRegion => {
                "A complex region that can consist of multiple different types of blocks mixed with images. This block is chosen when it is difficult to categorize the region as a single block type."
            }
            Self::TableCell => "A cell in a table.",
            Self::Reference => "A reference to this block from another block.",
            Self::Bibliography => "A bibliography or list of references.",
            Self::ChemicalBlock => "A chemical structure or reaction block.",
            Self::Diagram => "A diagram block, e.g. a flowchart or schematic.",
        }
    }

    /// The block type of a layout label, or `None` to drop the box.
    pub fn from_layout_label(label: &str) -> Option<Self> {
        match label {
            "Formula" => Some(Self::Equation),
            "Text" | "SectionHeader" | "PageHeader" | "PageFooter" | "Caption" | "Footnote" | "Code"
            | "Bibliography" | "Picture" | "Figure" | "Diagram" | "Table" | "Form" | "Equation" | "ListGroup"
            | "TableOfContents" | "ChemicalBlock" => label.parse().ok(),
            _ => None,
        }
    }

    /// The label that stands for this block type in a layout request.
    pub fn layout_label(self) -> &'static str {
        match self {
            Self::Equation => "Formula",
            Self::ComplexRegion => "Figure",
            _ if Self::from_layout_label(self.name()).is_some() => self.name(),
            _ => "Text",
        }
    }
}
