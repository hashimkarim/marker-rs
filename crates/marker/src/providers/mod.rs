//! Sources of pages: their images, their text, their links.

mod image;
mod pdf;
mod web;

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use imgops::Rgb;
use pictures::Kind;

use soup::Soup;

use crate::Result;
use crate::config::Config;
use crate::schema::{Polygon, ProviderLine};

pub use image::ImageFile;
pub(crate) use pdf::check_page_range;
pub use pdf::{PdfFile, PdfProvider, alphanum_ratio};
pub use web::WebPage;

/// What the pipeline needs from an input file.
pub trait Provider {
    /// The file the pages are read from.
    fn path(&self) -> &Path;

    /// The pages to convert, by number.
    fn page_range(&self) -> &[usize];

    fn images(&self, pages: &[usize], dpi: f64) -> Result<Vec<Arc<Rgb>>>;

    fn page_bbox(&self, page: usize) -> Polygon;

    /// The embedded text of a page, unless it is missing or unusable.
    fn page_lines(&self, page: usize) -> &[ProviderLine];

    fn page_refs(&self, page: usize) -> &[pdftext::Reference];

    /// The page as the text extractor saw it.
    fn pdftext_page(&self, _page: usize) -> Option<Arc<pdftext::Page>> {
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

/// How many pictures an image file has.
pub fn frame_count(path: &Path) -> Result<usize> {
    Ok(image::read(path)?.frames)
}

/// What a file is converted as.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Format {
    Known(Kind),
    Html,
}

/// The format by content; the name only counts if the content says nothing.
fn format(path: &Path) -> Result<Format> {
    let mut start = Vec::new();
    File::open(path)?.take(8192).read_to_end(&mut start)?;
    if let Some(kind) = pictures::kind(&start) {
        return Ok(Format::Known(kind));
    }
    if let Ok(text) = std::fs::read_to_string(path) {
        let soup = Soup::parse(&text);
        if !soup.find_all(0, &[]).is_empty() {
            return Ok(Format::Html);
        }
    }
    let name = path.to_string_lossy();
    let extension = pyext::strip(name.rsplit('.').next().unwrap_or_default());
    Ok(match extension {
        "html" => Format::Html,
        "docx" => Format::Known(Kind::Docx),
        "xlsx" => Format::Known(Kind::Xlsx),
        "pptx" => Format::Known(Kind::Pptx),
        "epub" => Format::Known(Kind::Epub),
        e if pictures::IMAGE_EXTENSIONS.contains(&e) => Format::Known(Kind::Image),
        _ => Format::Known(Kind::Pdf),
    })
}

/// Opens a file with the provider for its format.
pub fn open(path: &Path, config: &Config) -> Result<Rc<dyn Provider>> {
    match format(path)? {
        Format::Known(Kind::Image) => Ok(Rc::new(ImageFile::open(path, config)?)),
        Format::Known(Kind::Pdf) => Ok(Rc::new(PdfFile::open(path, config)?)),
        format => {
            let pdf = web::to_pdf(path, format).and_then(|pdf| PdfFile::open_temporary(pdf, config));
            Ok(Rc::new(pdf.map_err(|error| web::failure(path, format, &*error))?))
        }
    }
}
