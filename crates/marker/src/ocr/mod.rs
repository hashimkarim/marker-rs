//! Recognition models behind one interface: Indra in this process, Surya on
//! an inference server.

mod html;
mod indra;
pub mod models;

use std::rc::Rc;

use imgops::Rgb;

use crate::Result;
use crate::schema::{BlockType, Polygon};

pub use html::{format_inline_html, has_repeat_loop};
pub use indra::{Indra, Source as PageSource};

/// Which recognizer reads for a mode: Indra or Surya.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reader {
    Indra,
    Surya,
}

/// The modes that read every page with Surya.
pub fn is_vlm_mode(mode: &str) -> bool {
    matches!(mode, "vllm" | "surya" | "accurate")
}

impl Reader {
    /// `select_recognition_model`
    pub fn select(mode: &str, backend: &str) -> Self {
        if backend == "surya" || is_vlm_mode(mode) {
            Reader::Surya
        } else if backend == "indra" || backend == "auto" && matches!(mode, "fast" | "indra" | "no_ocr") {
            Reader::Indra
        } else {
            Reader::Surya
        }
    }
}

/// The models of a conversion.
pub struct Models {
    pub indra: Indra,
    pub surya: Box<dyn Surya>,
}

/// Surya's vision-language model on an inference server.
pub trait Surya: Recognizer {
    fn layout(&self, images: &[Rc<Rgb>]) -> Result<Vec<LayoutResult>>;
}

/// Stands in for Surya where no inference server is set up.
pub struct NoSurya;

impl Recognizer for NoSurya {
    fn read(&self, _: &[Rc<Rgb>], _: Option<&[LayoutResult]>, _: bool) -> Result<Vec<PageResult>> {
        Err(SpawnError("no inference server".into()).into())
    }
}

impl Surya for NoSurya {
    fn layout(&self, _: &[Rc<Rgb>]) -> Result<Vec<LayoutResult>> {
        Err(SpawnError("no inference server".into()).into())
    }
}

/// The inference server cannot be started; Indra reads instead.
#[derive(Debug)]
pub struct SpawnError(pub String);

impl std::fmt::Display for SpawnError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SpawnError {}

impl Models {
    /// Reads with the recognizer of the mode, or with Indra if the inference
    /// server of Surya does not start.
    pub fn read(
        &self,
        reader: Reader,
        images: &[Rc<Rgb>],
        layouts: Option<&[LayoutResult]>,
        full_page: bool,
        may_fall_back: bool,
    ) -> Result<Vec<PageResult>> {
        if reader == Reader::Indra {
            return self.indra.read(images, layouts, full_page);
        }
        match self.surya.read(images, layouts, full_page) {
            Err(e) if may_fall_back && e.is::<SpawnError>() => {
                crate::log::warning(&format!("Surya inference server unavailable ({e}); falling back to Indra."));
                self.indra.read(images, layouts, full_page)
            }
            read => read,
        }
    }
}

/// A region of a page image to read.
#[derive(Clone, Debug, PartialEq)]
pub struct LayoutBox {
    pub polygon: Polygon,
    /// The label in Surya's vocabulary.
    pub label: String,
    /// An estimate of the tokens in the answer.
    pub count: usize,
}

impl LayoutBox {
    /// A box to read a block's part of an image with.
    pub fn of_block(kind: BlockType, polygon: Polygon, count: usize) -> Self {
        LayoutBox { polygon, label: kind.layout_label().to_owned(), count }
    }
}

/// The regions of a page, in reading order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayoutResult {
    pub boxes: Vec<LayoutBox>,
    /// Width and height of the image the boxes are on.
    pub size: [f64; 2],
    pub error: bool,
}

/// One region as read.
#[derive(Clone, Debug, PartialEq)]
pub struct BlockResult {
    pub polygon: Polygon,
    pub label: String,
    pub html: String,
    /// A region that is not read, such as a picture.
    pub skipped: bool,
    pub error: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageResult {
    pub blocks: Vec<BlockResult>,
    pub size: [f64; 2],
}

/// Reads page images: whole, or the regions of `layouts` one by one. With
/// `full_page` the layouts are for the pages that cannot be read whole.
pub trait Recognizer {
    fn read(&self, images: &[Rc<Rgb>], layouts: Option<&[LayoutResult]>, full_page: bool) -> Result<Vec<PageResult>>;
}
