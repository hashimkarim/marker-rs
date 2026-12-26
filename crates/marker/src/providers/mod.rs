//! Sources of pages: their images, their text, their links.

use imgops::Rgb;

use crate::Result;
use crate::schema::{Polygon, ProviderLine};

/// What the pipeline needs from an input file.
pub trait Provider {
    /// The pages to convert, by number.
    fn page_range(&self) -> &[usize];

    fn images(&self, pages: &[usize], dpi: f64) -> Result<Vec<Rgb>>;

    fn page_bbox(&self, page: usize) -> Polygon;

    /// The embedded text of a page, unless it is missing or unusable.
    fn page_lines(&self, page: usize) -> &[ProviderLine];

    fn page_refs(&self, page: usize) -> &[pdftext::Reference];
}
