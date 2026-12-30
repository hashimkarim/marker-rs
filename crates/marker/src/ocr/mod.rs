//! Recognition models behind one interface: Indra in this process, Surya on
//! an inference server.

mod formulas;
mod html;
mod indra;
pub(crate) use indra::gray_of;
pub mod models;
mod surya;

use std::path::PathBuf;
use std::sync::Arc;

use imgops::Rgb;

use crate::Result;
use crate::schema::{BlockType, Polygon};

pub use ::surya::{SpawnError, has_repeat_loop};
pub use formulas::folders as formula_folders;
pub use html::format_inline_html;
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

/// The models of a conversion. Clones, for other threads, share them.
#[derive(Clone)]
pub struct Models {
    pub indra: Indra,
    /// The vision-language model on an inference server.
    pub surya: Arc<::surya::Manager>,
}

impl Models {
    /// The models, which are loaded or started when they are first needed.
    /// `indra_dir` holds Indra's files if they are not in the usual place.
    pub fn new(indra_dir: Option<PathBuf>) -> Result<Self> {
        let surya = ::surya::Manager::new(None, ::surya::Settings::from_env()?)?;
        Ok(Models { indra: Indra::new(indra_dir), surya: Arc::new(surya) })
    }

    pub fn surya_layout(&self, images: &[Arc<Rgb>]) -> Result<Vec<LayoutResult>> {
        surya::layout(&self.surya, images)
    }

    /// Reads with the recognizer of the mode, or with Indra if the inference
    /// server of Surya does not start.
    pub fn read(
        &self,
        reader: Reader,
        images: &[Arc<Rgb>],
        layouts: Option<&[LayoutResult]>,
        full_page: bool,
        may_fall_back: bool,
        read_formulas: bool,
    ) -> Result<Vec<PageResult>> {
        if reader == Reader::Indra {
            return self.indra.read(images, layouts, full_page, read_formulas);
        }
        match surya::read(&self.surya, images, layouts, full_page) {
            Err(e) if may_fall_back && e.is::<SpawnError>() => {
                crate::log::warning(&format!("Surya inference server unavailable ({e}); falling back to Indra."));
                self.indra.read(images, layouts, full_page, read_formulas)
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
    pub confidence: f64,
}

impl LayoutBox {
    /// A box to read a block's part of an image with.
    pub fn of_block(kind: BlockType, polygon: Polygon, count: usize) -> Self {
        LayoutBox { polygon, label: kind.layout_label().to_owned(), count, confidence: 1.0 }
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
