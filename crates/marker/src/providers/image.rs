use std::path::{Path, PathBuf};
use std::sync::Arc;

use imgops::Rgb;
use pictures::{Picture, Pixels};

use super::{Provider, check_page_range};
use crate::config::Config;
use crate::schema::{Polygon, ProviderLine};
use crate::{Result, settings};

settings! {
    /// A picture of a page.
    ImageProvider {
        page_range: Option<Vec<i64>> = None,
    }
}

/// An image file, as a document of one page.
pub struct ImageFile {
    path: PathBuf,
    page_range: Vec<usize>,
    size: (usize, usize),
    pixels: Kept,
}

/// What pages are made from.
enum Kept {
    /// A picture that is enlarged for a higher resolution.
    Small(Pixels),
    /// One that is taken as it is. All its pages share the pixels.
    Large(Arc<Rgb>),
}

/// From this length of its longer side a picture is large enough to be read.
const LARGE: usize = 1000;

pub(crate) fn read(path: &Path) -> Result<Picture> {
    pictures::open(&std::fs::read(path)?).map_err(|e| match e {
        pictures::Error::Unknown => format!("{e} {}", pyext::str_repr(&path.to_string_lossy())).into(),
        pictures::Error::Broken(_) => e.into(),
    })
}

impl ImageFile {
    pub fn open(path: &Path, config: &Config) -> Result<Self> {
        let settings = ImageProvider::new(config)?;
        let picture = read(path)?;
        let page_range = check_page_range(&settings.page_range, 1)?;
        let size = picture.size();
        let is_large = size.0.max(size.1) >= LARGE;
        let pixels = picture.pixels;
        let pixels = if is_large { Kept::Large(Arc::new(pixels.into_rgb())) } else { Kept::Small(pixels) };
        Ok(ImageFile { path: path.to_owned(), page_range, size, pixels })
    }
}

impl Provider for ImageFile {
    fn path(&self) -> &Path {
        &self.path
    }

    fn page_range(&self) -> &[usize] {
        &self.page_range
    }

    /// Small pictures are taken for 96 dpi and enlarged for a higher one.
    fn images(&self, pages: &[usize], dpi: f64) -> Result<Vec<Arc<Rgb>>> {
        let scale = dpi / 96.0;
        let (w, h) = self.size;
        let image = match &self.pixels {
            Kept::Large(image) => image.clone(),
            Kept::Small(pixels) if scale <= 1.0 => Arc::new(pixels.to_rgb()),
            Kept::Small(pixels) => {
                Arc::new(pixels.resize((w as f64 * scale) as usize, (h as f64 * scale) as usize).into_rgb())
            }
        };
        Ok(vec![image; pages.len()])
    }

    fn page_bbox(&self, _page: usize) -> Polygon {
        let (w, h) = self.size;
        Polygon::from_bbox([0.0, 0.0, w as f64, h as f64])
    }

    fn page_lines(&self, _page: usize) -> &[ProviderLine] {
        &[]
    }

    fn page_refs(&self, _page: usize) -> &[pdftext::Reference] {
        &[]
    }
}
