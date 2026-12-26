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
