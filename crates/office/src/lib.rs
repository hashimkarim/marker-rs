//! Office files and books as HTML, the way the Python libraries that Marker
//! uses convert them.

mod archive;
mod docx;
mod epub;
mod pptx;
mod xlsx;
mod xml;

pub use docx::to_html as docx;
pub use epub::to_html as epub;
pub use pptx::to_html as pptx;
pub use xlsx::to_html as xlsx;

/// Errors carry the text that Python's exceptions have.
pub type Result<T> = std::result::Result<T, String>;

/// `int(text)`.
fn py_int(text: &str) -> Result<i64> {
    let stripped = pyext::strip(text);
    stripped.parse().map_err(|_| format!("invalid literal for int() with base 10: {}", pyext::str_repr(text)))
}
