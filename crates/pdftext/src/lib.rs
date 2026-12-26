//! Port of [pdftext](https://github.com/datalab-to/pdftext) 0.7.1.

mod chars;
mod extraction;
mod links;
mod pages;
mod postprocessing;
mod schema;
mod tables;

pub use extraction::{Options, dictionary_output, paginated_plain_text_output, plain_text_output};
pub use postprocessing::{handle_hyphens, postprocess_text, sort_by_position};
pub use schema::*;
pub use tables::{TableCell, table_cell_text};
