//! From the pages of an input file to a document of blocks.

mod document;
mod figures;
mod garble;
mod layout;
mod line;
mod ocr;
mod structure;

pub use document::DocumentBuilder;
pub use figures::FigureBuilder;
pub use garble::{has_non_latin_script, score_text_garble};
pub use layout::LayoutBuilder;
pub use line::LineBuilder;
pub use ocr::{OcrBuilder, clean_html};
pub use structure::StructureBuilder;
