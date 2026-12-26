//! Images: files and drawings.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use pictures::Pixels;

use crate::css::value::Value;
use crate::dom::{Dom, Element, Id, Kind};
use crate::gradient::{Gradient, Layout};
use crate::matrix::Matrix;
use crate::pdf::canvas::{Canvas, interpolation, stitching};
use crate::pdf::md5::md5;
use crate::pdf::object::{Dict, Handle, stream};
use crate::svg::{Error, Outcome, Svg};

#[derive(Debug)]
pub enum Image {
    Raster(Rc<Raster>),
    Gradient(Rc<Gradient>),
    Svg(Rc<Svg>),
}

/// The size of an image, if it has one, and its width by its height.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Intrinsic {
    pub width: Option<f64>,
    pub height: Option<f64>,
    pub ratio: Option<f64>,
}

impl Image {
    pub fn intrinsic_size(&self, resolution: f64, font_size: f64) -> Intrinsic {
        self.try_intrinsic_size(resolution, font_size).unwrap_or_else(|error| {
            crate::fail(if let Error::Stop(message) = &error { message } else { "" });
            Intrinsic { width: None, height: None, ratio: None }
        })
    }

    pub fn try_intrinsic_size(&self, resolution: f64, font_size: f64) -> Outcome<Intrinsic> {
        Ok(match self {
            Image::Svg(image) => return image.intrinsic_size(font_size),
            Image::Raster(image) => {
                let (w, h) = (image.width as f64, image.height as f64);
                let ratio = if image.height == 0 { f64::INFINITY } else { w / h };
                Intrinsic { width: Some(w / resolution), height: Some(h / resolution), ratio: Some(ratio) }
            }
            Image::Gradient(_) => Intrinsic { width: None, height: None, ratio: None },
        })
    }
}

/// Pixels as PDF files have them.
#[derive(Debug)]
enum Data {
    Jpeg {
        file: Vec<u8>,
        /// Whether its CMYK colours are inverted, as Adobe's are.
        is_inverted: bool,
    },
    /// Rows without filters.
    Raw { colors: Vec<u8>, alpha: Option<Vec<u8>> },
}

#[derive(Debug)]
pub struct Raster {
    pub width: usize,
    pub height: usize,
    /// What it is called in PDF files.
    pub id: String,
    color_space: &'static str,
    data: Data,
}

/// The images of a document, by address.
#[derive(Default)]
pub struct Images {
    images: RefCell<HashMap<String, Option<Rc<Image>>>>,
}

impl Images {
    /// The image at an address, or `None` if it cannot be read.
    pub fn get(&self, url: &str, mime_type: &str, orientation: &Value) -> Option<Rc<Image>> {
        if let Some(image) = self.images.borrow().get(url) {
            return image.clone();
        }
        let image = crate::url::fetch(url).and_then(|file| {
            let drawing = || {
                let root = xml::parse(&file.data).ok()?;
                Some(Image::Svg(Rc::new(Svg::new(Dom::from_xml(&root), Some(url.to_owned())).ok()?)))
            };
            let mime_type = if mime_type.is_empty() { &file.mime_type } else { mime_type };
            // Types that say that it is a drawing come first.
            let is_drawing = mime_type == "image/svg+xml";
            is_drawing.then(drawing).flatten().or_else(|| {
                let id = md5(url.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect();
                let raster = Raster::read(&file.data, orientation, id);
                raster.map(|raster| Image::Raster(Rc::new(raster))).or_else(drawing)
            })
        });
        let image = image.map(Rc::new);
        self.images.borrow_mut().insert(url.to_owned(), image.clone());
        image
    }

    pub fn inline_svg(&self, dom: &Dom, element: Id, base: Option<&str>) -> Option<Rc<Image>> {
        let svg = Svg::new(dom.part(element), base.map(str::to_owned)).ok()?;
        Some(Rc::new(Image::Svg(Rc::new(svg))))
    }
}

/// Whether a JPEG file has the segment that Adobe's programs write.
fn has_adobe_segment(data: &[u8]) -> bool {
    let mut at = 2;
    while let Some([0xff, marker, high, low]) = data.get(at..at + 4) {
        match marker {
            0xee => return true,
            0xda => return false,
            0xff => at += 1,
            _ => at += 2 + usize::from(u16::from_be_bytes([*high, *low])),
        }
    }
    false
}

impl Raster {
    pub fn read(data: &[u8], orientation: &Value, id: String) -> Option<Raster> {
        let mut pixels = pictures::open(data).ok()?.pixels;
        if let Some(converted) = pictures::transparent(data, &pixels) {
            pixels = Pixels::Rgba(converted);
        }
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
        let (width, height) = pixels.size();
        let is_jpeg = matches!(pictures::format(data), Some("JPEG" | "MPO"));
        let color_space = match &pixels {
            Pixels::Gray(_) | Pixels::GrayAlpha(_) | Pixels::Gray16(_) => "/DeviceGray",
            Pixels::Cmyk(_) => "/DeviceCMYK",
            _ => "/DeviceRGB",
        };
        // Python writes a new file as soon as there is Exif data, even if the
        // image does not have to be turned.
        let is_changed = turn.is_some() || (orientation.is("from-image") && pictures::exif(data).is_some());
        let data = if is_jpeg && width > 0 && height > 0 {
            let is_inverted = matches!(pixels, Pixels::Cmyk(_)) && has_adobe_segment(data);
            let file = match &pixels {
                _ if !is_changed => data.to_vec(),
                Pixels::Gray(image) => imgops::encode_gray_jpeg(image, 75),
                Pixels::Cmyk(image) => imgops::encode_cmyk_jpeg(image, 75),
                other => imgops::encode_jpeg_quality(&other.to_rgb(), 75),
            };
            Data::Jpeg { file, is_inverted }
        } else {
            let flat = |image: &imgops::Image<[u8; 4]>| image.data.as_flattened().to_vec();
            let (colors, alpha) = match &pixels {
                Pixels::Gray(image) => (image.data.clone(), None),
                Pixels::GrayAlpha(image) => {
                    let part = |i: usize| image.data.iter().map(|pixel| pixel[i]).collect();
                    (part(0), Some(part(1)))
                }
                Pixels::Gray16(image) => (image.data.iter().map(|v| (v >> 8) as u8).collect(), None),
                Pixels::Rgba(image) => (
                    image.data.iter().flat_map(|[r, g, b, _]| [*r, *g, *b]).collect(),
                    Some(image.data.iter().map(|pixel| pixel[3]).collect()),
                ),
                Pixels::Cmyk(image) => {
                    if !is_jpeg {
                        crate::fail("cannot write mode CMYK as PNG");
                    }
                    (flat(image), None)
                }
                other => {
                    let mode = match other {
                        Pixels::YCbCr(_) => Some("YCbCr"),
                        Pixels::Lab(_) => Some("LAB"),
                        Pixels::Float(_) => Some("F"),
                        _ => None,
                    };
                    if let Some(mode) = mode {
                        crate::fail(&format!("cannot write mode {mode} as PNG"));
                    }
                    (other.to_rgb().data.as_flattened().to_vec(), None)
                }
            };
            Data::Raw { colors, alpha }
        };
        Some(Raster { width, height, id, color_space, data })
    }

    /// The image as an object, and its alpha as another one.
    pub fn x_object(&self, is_smooth: bool) -> (Handle, Option<Handle>) {
        let dict = |color_space: &str| {
            Dict::new([
                ("Type", "/XObject".into()),
                ("Subtype", "/Image".into()),
                ("Width", self.width.into()),
                ("Height", self.height.into()),
                ("ColorSpace", color_space.into()),
                ("BitsPerComponent", 8usize.into()),
                ("Interpolate", if is_smooth { "true" } else { "false" }.into()),
            ])
        };
        let mut extra = dict(self.color_space);
        match &self.data {
            Data::Jpeg { file, is_inverted } => {
                if *is_inverted {
                    extra.set("Decode", [1usize, 0, 1, 0, 1, 0, 1, 0]);
                }
                extra.set("Filter", "/DCTDecode");
                let image = stream(extra, file.clone());
                image.content.borrow_mut().iter_mut().for_each(|content| content.is_compressed = true);
                (image, None)
            }
            Data::Raw { colors, alpha } => {
                let mask = alpha.as_ref().map(|alpha| stream(dict("/DeviceGray"), alpha.clone()));
                if let Some(mask) = &mask {
                    extra.set("SMask", mask);
                }
                (stream(extra, colors.clone()), mask)
            }
        }
    }

    fn draw(self: &Rc<Raster>, canvas: &Canvas, width: f64, height: f64, is_smooth: bool) {
        if self.width == 0 || self.height == 0 {
            return;
        }
        let name = canvas.add_image(self, is_smooth);
        canvas.transform(Matrix::new([width, 0.0, 0.0, -height, 0.0, height]));
        canvas.draw_x_object(&name);
    }
}

fn draw_gradient(gradient: &Gradient, canvas: &Canvas, width: f64, height: f64) {
    let (scale_y, points, positions, colors) = match gradient.layout(width, height) {
        Layout::Solid(color) => {
            canvas.rectangle([0.0, 0.0, width, height]);
            canvas.set_color(color, false);
            canvas.fill(false);
            return;
        }
        Layout::Shaded { scale_y, points, positions, colors } => (scale_y, points, positions, colors),
    };
    let alphas: Vec<f64> = colors.iter().map(|color| color.alpha).collect();
    let mut pairs: Vec<[[f64; 3]; 2]> = colors.windows(2).map(|w| [w[0].coordinates, w[1].coordinates]).collect();
    for (i, _) in alphas.iter().enumerate().filter(|(_, alpha)| **alpha == 0.0) {
        // Nothing shows its colour, so it must not change the others.
        if i > 0 {
            pairs[i - 1][1] = pairs[i - 1][0];
        }
        if i < pairs.len() {
            pairs[i][0] = pairs[i][1];
        }
    }
    let functions = pairs.iter().zip(alphas.windows(2)).map(|([from, to], alphas)| {
        let exponent = if alphas.contains(&0.0) { 1.0 } else { alphas[0] / alphas[1] };
        interpolation([0.0, 1.0], from, to, exponent)
    });
    let extends = !gradient.is_repeating;
    let function = stitching(&positions, functions.collect());
    let shading = canvas.add_shading("RGB", &positions, &points, extends, function);
    canvas.scale(1.0, scale_y);
    if alphas.iter().any(|alpha| *alpha != 1.0) {
        let mask = canvas.set_mask([0.0, 0.0, width, height], "luminosity");
        let functions = alphas.windows(2).map(|w| interpolation([0.0, 1.0], &w[..1], &w[1..], 1.0));
        let function = stitching(&positions, functions.collect());
        let shading = mask.add_shading("Gray", &positions, &points, extends, function);
        // The reference does not scale it.
        mask.paint_shading(&shading);
    }
    canvas.paint_shading(&shading);
}

impl Image {
    /// Draws the image with its corner at the origin.
    pub fn draw(&self, canvas: &Canvas, width: f64, height: f64, is_smooth: bool) {
        match self {
            Image::Raster(image) => image.draw(canvas, width, height, is_smooth),
            Image::Gradient(gradient) => draw_gradient(gradient, canvas, width, height),
            Image::Svg(image) => image.draw(canvas, width, height),
        }
    }

    /// The drawing of a glyph in a font.
    pub fn of_glyph(data: &[u8], glyph: u32) -> Option<Image> {
        let root = match xml::parse(data) {
            Ok(root) => root,
            Err(error) => {
                crate::fail(&error);
                return None;
            }
        };
        let mut dom = Dom::from_xml(&root);
        let root = dom.root()?;
        // The file can have the drawings of many glyphs.
        let glyphs = dom.elements(root).collect();
        let element = |name: &str, attributes| {
            Kind::Element(Element { namespace: Box::default(), name: name.into(), attributes })
        };
        let definitions = dom.add_detached(element("defs", Vec::new()));
        dom.set_children(definitions, glyphs);
        let used = dom.add_detached(element("use", vec![("href".into(), format!("#glyph{glyph}"))]));
        dom.set_children(root, vec![definitions, used]);
        Image::of_drawing(dom)
    }

    /// A drawing that is part of the program or of a font.
    fn of_drawing(dom: Dom) -> Option<Image> {
        match Svg::new(dom, None) {
            Ok(svg) => Some(Image::Svg(Rc::new(svg))),
            Err(error) => {
                crate::fail(if let Error::Stop(message) = &error { message } else { "" });
                None
            }
        }
    }

    pub fn of_text(text: &str) -> Option<Image> {
        Image::of_drawing(Dom::from_xml(&xml::parse(text.as_bytes()).ok()?))
    }
}
