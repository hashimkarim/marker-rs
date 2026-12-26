//! Sources of pages: their images, their text, their links.

mod pdf;

use std::path::Path;
use std::rc::Rc;

use imgops::Rgb;

use crate::Result;
use crate::config::Config;
use crate::schema::{Polygon, ProviderLine};

pub use pdf::{PdfFile, PdfProvider, alphanum_ratio};

/// What the pipeline needs from an input file.
pub trait Provider {
    /// The file the pages are read from.
    fn path(&self) -> &Path;

    /// The pages to convert, by number.
    fn page_range(&self) -> &[usize];

    fn images(&self, pages: &[usize], dpi: f64) -> Result<Vec<Rgb>>;

    fn page_bbox(&self, page: usize) -> Polygon;

    /// The embedded text of a page, unless it is missing or unusable.
    fn page_lines(&self, page: usize) -> &[ProviderLine];

    fn page_refs(&self, page: usize) -> &[pdftext::Reference];

    /// The page as the text extractor saw it.
    fn pdftext_page(&self, _page: usize) -> Option<Rc<pdftext::Page>> {
        None
    }

    /// The PDF behind the pages, if there is one.
    fn pdf(&self) -> Option<&PdfFile> {
        None
    }
}

/// How many pages a file has.
pub fn page_count(path: &Path) -> Result<usize> {
    Ok(open(path, &Config::new())?.page_range().len())
}

/// Opens a file with the provider for its format.
pub fn open(path: &Path, config: &Config) -> Result<Rc<dyn Provider>> {
    Ok(Rc::new(PdfFile::open(path, config)?))
}
