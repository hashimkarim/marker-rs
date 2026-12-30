//! Port of indra-ocr 1.3.1: document OCR and layout on ONNX Runtime.

mod agree;
mod detect;
mod document;
mod formula;
mod layout;
mod lines;
mod lm;
mod math;
mod math_text;
mod ocr;
mod order;
mod page;
mod rot_gate;
mod rtl;
mod session;
mod skew;
mod span_img;
mod table_rel;
mod table_verify;
mod textlayer;
mod token;
mod vocab;

pub use document::{Converter, PdfFile, has_good_text};
pub use formula::{Formula, FormulaReader};
pub use layout::{Block, heads_plausible, join_lines, split_blocks, table_html, table_html_heads, table_part, union};
pub use math::read_json;
pub use ocr::{Layout, Ocr, Read, State, to_page};
pub use order::{BLOCK_CLASSES, class_of, xycut_blocks};
pub use page::{CELL_GAP, Line, Lines, Page, split_line};
pub use session::{Folder, Input, Session, Tensor, unpack, with_threads};
pub use table_rel::read_table;

/// x0, y0, x1, y1, score
pub type Box5 = [f32; 5];

pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T> = std::result::Result<T, Error>;
