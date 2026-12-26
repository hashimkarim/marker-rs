//! Images: files and drawings.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use pictures::Pixels;

use crate::css::value::Value;
use crate::dom::{Dom, Id};
use crate::gradient::Gradient;

#[derive(Debug)]
pub enum Image {
    Raster(Raster),
    Gradient(Rc<Gradient>),
}

/// The size of an image, if it has one, and its width by its height.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Intrinsic {
    pub width: Option<f64>,
    pub height: Option<f64>,
    pub ratio: Option<f64>,
}

impl Image {
    pub fn intrinsic_size(&self, resolution: f64, _font_size: f64) -> Intrinsic {
        match self {
            Image::Raster(image) => {
                let (w, h) = (image.width as f64, image.height as f64);
                let ratio = if image.height == 0 { f64::INFINITY } else { w / h };
                Intrinsic { width: Some(w / resolution), height: Some(h / resolution), ratio: Some(ratio) }
            }
            Image::Gradient(_) => Intrinsic { width: None, height: None, ratio: None },
        }
    }
}

#[derive(Debug)]
pub struct Raster {
    pub width: usize,
    pub height: usize,
    pub pixels: Pixels,
    /// The file, if it is a JPEG file that is used as it is.
    pub jpeg: Option<Vec<u8>>,
}

/// The images of a document, by address.
#[derive(Default)]
pub struct Images {
    images: RefCell<HashMap<String, Option<Rc<Image>>>>,
}

impl Images {
    /// The image at an address, or `None` if it cannot be read.
    pub fn get(&self, url: &str, _mime_type: &str, orientation: &Value) -> Option<Rc<Image>> {
        if let Some(image) = self.images.borrow().get(url) {
            return image.clone();
        }
        let image = crate::url::fetch(url).and_then(|file| Raster::read(&file.data, orientation));
        let image = image.map(|raster| Rc::new(Image::Raster(raster)));
        self.images.borrow_mut().insert(url.to_owned(), image.clone());
        image
    }

    pub fn inline_svg(&self, _dom: &Dom, _element: Id, _base: Option<&str>) -> Option<Rc<Image>> {
        None
    }
}

impl Raster {
    fn read(data: &[u8], orientation: &Value) -> Option<Raster> {
        let mut pixels = pictures::open(data).ok()?.pixels;
        let turn = if orientation.is("from-image") {
            pictures::exif_orientation(data).filter(|o| (2..=8).contains(o))
        } else if let [angle, flips] = orientation.items() {
            // How Exif names the same turns.
            Some(match (angle.num() as i64, flips.num() != 0.0) {
                (0, false) => 1,
                (0, true) => 2,
                (180, false) => 3,
                (180, true) => 4,
                (90, false) => 8,
                (90, true) => 7,
                (_, false) => 6,
                (_, true) => 5,
            })
            .filter(|turn| *turn != 1)
        } else {
            None
        };
        if let Some(turn) = turn {
            pixels = pixels.turned(turn);
        }
        let is_jpeg = matches!(pictures::format(data), Some("JPEG" | "MPO")) && turn.is_none();
        let (width, height) = pixels.size();
        Some(Raster { width, height, pixels, jpeg: is_jpeg.then(|| data.to_vec()) })
    }
}
