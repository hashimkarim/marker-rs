//! Streams of drawing instructions.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use super::fonts::{Font, font_key};
use super::object::{Dict, Handle, Object, indirect, write_number};
use crate::css::color::{Color, Space};
use crate::images::{Images, Raster};
use crate::matrix::Matrix;
use crate::text::Fonts;
use crate::text::ffi::PangoFont;

/// What a document uses in all of its streams.
pub struct Shared<'a> {
    pub fonts: &'a Fonts,
    /// Where drawings find other images.
    pub sources: &'a Images,
    /// The fonts that have been drawn, by Pango's hash of their description.
    pub used_fonts: RefCell<Vec<(u32, Rc<Font>)>>,
    pub images: RefCell<HashMap<String, ImageUse>>,
    pub color_space: Handle,
}

pub struct ImageUse {
    pub image: Rc<Raster>,
    pub is_smooth: bool,
    pub handle: Option<Handle>,
}

pub enum XObject<'a> {
    Image,
    Group(Canvas<'a>),
}

/// What the instructions of a stream refer to by name.
#[derive(Default)]
pub struct Resources<'a> {
    pub states: RefCell<Vec<(String, Dict)>>,
    pub x_objects: RefCell<Vec<(String, XObject<'a>)>>,
    pub patterns: RefCell<Vec<(String, Canvas<'a>)>>,
    pub shadings: RefCell<Vec<(String, Handle)>>,
}

/// A colour as the current one is kept.
type Current = Option<(Space, [f64; 3])>;

pub struct Data<'a> {
    pub shared: Rc<Shared<'a>>,
    /// The position and the size of the page.
    pub page_rectangle: [f64; 4],
    pub resources: Rc<Resources<'a>>,
    pub handle: Handle,
    pub id: String,
    content: RefCell<Vec<u8>>,
    matrices: RefCell<Vec<Matrix>>,
    /// For filling and for strokes.
    colors: Cell<[Current; 2]>,
    alphas: RefCell<[String; 2]>,
    font: RefCell<Option<(String, f64)>>,
    old_font: RefCell<Option<(String, f64)>>,
}

/// A page, a group or a pattern.
#[derive(Clone)]
pub struct Canvas<'a>(Rc<Data<'a>>);

impl<'a> std::ops::Deref for Canvas<'a> {
    type Target = Data<'a>;

    fn deref(&self) -> &Data<'a> {
        &self.0
    }
}

/// A colour function between two colours.
pub fn interpolation(domain: [f64; 2], from: &[f64], to: &[f64], exponent: f64) -> Object {
    let dict = Dict::new([
        ("FunctionType", 2usize.into()),
        ("Domain", domain.into()),
        ("C0", from.to_vec().into()),
        ("C1", to.to_vec().into()),
        ("N", exponent.into()),
    ]);
    dict.into()
}

/// A colour function that uses others in turn.
pub fn stitching(positions: &[f64], functions: Vec<Object>) -> Object {
    let end = positions.len() - 1;
    let dict = Dict::new([
        ("FunctionType", 3usize.into()),
        ("Domain", [positions[0], positions[end]].into()),
        ("Encode", (0..end).flat_map(|_| [0.0, 1.0]).collect::<Vec<_>>().into()),
        ("Bounds", positions[1..end].to_vec().into()),
        ("Functions", functions.into()),
    ]);
    dict.into()
}

impl<'a> Canvas<'a> {
    pub fn new(shared: Rc<Shared<'a>>, page_rectangle: [f64; 4], resources: Rc<Resources<'a>>) -> Canvas<'a> {
        Canvas::with(shared, page_rectangle, resources, Dict::default(), String::new())
    }

    fn with(
        shared: Rc<Shared<'a>>,
        page_rectangle: [f64; 4],
        resources: Rc<Resources<'a>>,
        extra: Dict,
        id: String,
    ) -> Canvas<'a> {
        Canvas(Rc::new(Data {
            shared,
            page_rectangle,
            resources,
            handle: indirect(extra),
            id,
            content: RefCell::default(),
            matrices: RefCell::new(vec![Matrix::default()]),
            colors: Cell::default(),
            alphas: RefCell::default(),
            font: RefCell::default(),
            old_font: RefCell::default(),
        }))
    }

    /// The instructions, one in a line.
    pub fn take_content(&self) -> Vec<u8> {
        self.content.take()
    }

    pub fn raw(&self, instruction: &str) {
        let mut content = self.content.borrow_mut();
        if !content.is_empty() {
            content.push(b'\n');
        }
        content.extend(instruction.bytes());
    }

    /// An instruction with numbers in front.
    fn op(&self, numbers: &[f64], name: &str) {
        let mut content = self.content.borrow_mut();
        if !content.is_empty() {
            content.push(b'\n');
        }
        for number in numbers {
            write_number(&mut content, *number);
            content.push(b' ');
        }
        content.extend(name.bytes());
    }

    /// Removes the last instruction, if it is this one.
    fn undo(&self, name: &str) -> bool {
        let mut content = self.content.borrow_mut();
        let Some(before) = content.strip_suffix(name.as_bytes()) else { return false };
        let length = match before {
            [] => 0,
            [.., b'\n'] => before.len() - 1,
            _ => return false,
        };
        content.truncate(length);
        true
    }

    /// The current transformation.
    pub fn matrix(&self) -> Matrix {
        self.matrices.borrow().last().copied().unwrap_or_default()
    }

    pub fn push_state(&self) {
        self.raw("q");
        let matrix = self.matrix();
        self.matrices.borrow_mut().push(matrix);
    }

    pub fn pop_state(&self) {
        if !self.undo("q") {
            self.raw("Q");
        }
        self.colors.set([None; 2]);
        *self.alphas.borrow_mut() = Default::default();
        *self.font.borrow_mut() = None;
        self.matrices.borrow_mut().pop();
    }

    /// Draws something that does not change the state afterwards.
    pub fn stacked<T>(&self, draw: impl FnOnce() -> T) -> T {
        self.push_state();
        let result = draw();
        self.pop_state();
        result
    }

    pub fn transform(&self, matrix: Matrix) {
        self.op(&matrix.values(), "cm");
        let new = matrix.then(&self.matrix());
        if let Some(last) = self.matrices.borrow_mut().last_mut() {
            *last = new;
        }
    }

    pub fn translate(&self, x: f64, y: f64) {
        self.transform(Matrix::translation(x, y));
    }

    pub fn scale(&self, x: f64, y: f64) {
        self.transform(Matrix::scale(x, y));
    }

    // Paths.

    pub fn move_to(&self, x: f64, y: f64) {
        self.op(&[x, y], "m");
    }

    pub fn line_to(&self, x: f64, y: f64) {
        self.op(&[x, y], "l");
    }

    pub fn curve_to(&self, points: [f64; 6]) {
        self.op(&points, "c");
    }

    pub fn rectangle(&self, area: [f64; 4]) {
        self.op(&area, "re");
    }

    pub fn close(&self) {
        self.raw("h");
    }

    /// Only draws in the path from now on.
    pub fn clip(&self, is_even_odd: bool) {
        self.raw(if is_even_odd { "W*" } else { "W" });
        self.end();
    }

    pub fn end(&self) {
        self.raw("n");
    }

    pub fn fill(&self, is_even_odd: bool) {
        self.raw(if is_even_odd { "f*" } else { "f" });
    }

    pub fn stroke(&self) {
        self.raw("S");
    }

    pub fn fill_and_stroke(&self, is_even_odd: bool) {
        self.raw(if is_even_odd { "B*" } else { "B" });
    }

    // How to draw.

    pub fn set_color(&self, color: Color, is_stroke: bool) {
        self.set_alpha(color.alpha, !is_stroke, is_stroke);
        let current = Some((color.space, color.coordinates));
        let mut colors = self.colors.get();
        if colors[usize::from(is_stroke)] == current {
            return;
        }
        colors[usize::from(is_stroke)] = current;
        self.colors.set(colors);
        let (space, target) = match color.space {
            Space::Srgb | Space::Hsl | Space::Hwb => (None, Space::Srgb),
            Space::XyzD65 | Space::Oklab | Space::Oklch => (Some("lab-d65"), Space::Lab),
            Space::XyzD50 | Space::Lab | Space::Lch => (Some("lab-d50"), Space::Lab),
            // Others count as sRGB.
            other => (None, other),
        };
        let coordinates = color.to(target).unwrap_or(color).coordinates;
        match space {
            Some(space) => {
                self.set_color_space(space, is_stroke);
                self.op(&coordinates, if is_stroke { "SCN" } else { "scn" });
            }
            None => self.op(&coordinates, if is_stroke { "RG" } else { "rg" }),
        }
    }

    pub fn set_color_space(&self, space: &str, is_stroke: bool) {
        self.raw(&format!("/{space} {}", if is_stroke { "CS" } else { "cs" }));
    }

    pub fn set_pattern(&self, pattern: &Canvas, is_stroke: bool) {
        self.set_color_space("Pattern", is_stroke);
        self.raw(&format!("/{} {}", pattern.id, if is_stroke { "SCN" } else { "scn" }));
    }

    pub fn set_alpha(&self, alpha: f64, fills: bool, strokes: bool) {
        self.set_named_alpha(&pyext::float_repr(alpha), alpha, fills, strokes);
    }

    /// Sets the alpha. The name says it as Python writes it.
    pub fn set_named_alpha(&self, text: &str, alpha: f64, fills: bool, strokes: bool) {
        let mut alphas = self.alphas.borrow_mut();
        for (is_used, i, prefix, name) in [(strokes, 1, 'A', "CA"), (fills, 0, 'a', "ca")] {
            let key = format!("{prefix}{text}");
            if !is_used || alphas[i] == key {
                continue;
            }
            let mut states = self.resources.states.borrow_mut();
            if !states.iter().any(|(k, _)| *k == key) {
                states.push((key.clone(), Dict::new([(name, alpha.into())])));
            }
            self.raw(&format!("/{key} gs"));
            alphas[i] = key;
        }
    }

    fn set_state(&self, state: Dict) {
        let key = format!("s{}", self.resources.states.borrow().len());
        self.raw(&format!("/{key} gs"));
        self.resources.states.borrow_mut().push((key, state));
    }

    /// Draws only as much as a new group shows, by its light or its alpha.
    pub fn set_mask(&self, area: [f64; 4], mode: &str) -> Canvas<'a> {
        let group = self.add_group(area);
        let mode = match mode {
            "alpha" => "/Alpha",
            _ => "/Luminosity",
        };
        let mask = Dict::new([("Type", "/Mask".into()), ("S", mode.into()), ("G", (&group.handle).into())]);
        self.set_state(Dict::new([
            ("Type", "/ExtGState".into()),
            ("SMask", mask.into()),
            ("ca", 1usize.into()),
            ("AIS", "false".into()),
        ]));
        group
    }

    pub fn set_blend_mode(&self, mode: &str) {
        self.set_state(Dict::new([("Type", "/ExtGState".into()), ("BM", format!("/{mode}").into())]));
    }

    pub fn set_dash(&self, lengths: &[f64], phase: f64) {
        let mut out = vec![b'['];
        for (i, length) in lengths.iter().enumerate() {
            if i > 0 {
                out.push(b' ');
            }
            write_number(&mut out, *length);
        }
        out.extend(b"] ");
        write_number(&mut out, phase);
        self.raw(&(String::from_utf8_lossy(&out) + " d"));
    }

    pub fn set_line_width(&self, width: f64) {
        self.op(&[width], "w");
    }

    pub fn set_line_cap(&self, cap: u8) {
        self.op(&[cap.into()], "J");
    }

    pub fn set_line_join(&self, join: u8) {
        self.op(&[join.into()], "j");
    }

    pub fn set_miter_limit(&self, limit: f64) {
        self.op(&[limit], "M");
    }

    // Texts.

    /// The font as it is in the file.
    pub fn add_font(&self, font: *mut PangoFont) -> Rc<Font> {
        let key = font_key(font);
        let mut fonts = self.shared.used_fonts.borrow_mut();
        if let Some((_, font)) = fonts.iter().find(|(k, _)| *k == key) {
            return font.clone();
        }
        let font = Rc::new(Font::new(font));
        fonts.push((key, font.clone()));
        font
    }

    pub fn begin_text(&self) {
        if self.undo("ET") {
            *self.font.borrow_mut() = self.old_font.borrow().clone();
        } else {
            self.raw("BT");
        }
    }

    pub fn end_text(&self) {
        *self.old_font.borrow_mut() = self.font.take();
        self.raw("ET");
    }

    pub fn set_font(&self, name: &str, size: f64) {
        let new = Some((name.to_owned(), size));
        if *self.font.borrow() == new {
            return;
        }
        *self.font.borrow_mut() = new;
        let mut out = Vec::new();
        write_number(&mut out, size);
        self.raw(&format!("/{name} {} Tf", String::from_utf8_lossy(&out)));
    }

    pub fn set_text_matrix(&self, matrix: Matrix) {
        self.op(&matrix.values(), "Tm");
    }

    pub fn set_text_rise(&self, rise: f64) {
        self.op(&[rise], "Ts");
    }

    pub fn set_text_rendering(&self, mode: u8) {
        self.op(&[mode.into()], "Tr");
    }

    /// Glyphs in angle brackets, with distances between them.
    pub fn show_text(&self, text: &str) {
        self.raw(&format!("[{text}] TJ"));
    }

    // Parts that are drawn elsewhere.

    pub fn draw_x_object(&self, id: &str) {
        self.raw(&format!("/{id} Do"));
    }

    fn child(&self, extra: Dict, id: String) -> Canvas<'a> {
        Canvas::with(self.shared.clone(), self.page_rectangle, Rc::default(), extra, id)
    }

    /// A drawing in an area, given by its position and its size.
    pub fn add_group(&self, [x, y, width, height]: [f64; 4]) -> Canvas<'a> {
        let transparency = Dict::new([
            ("Type", "/Group".into()),
            ("S", "/Transparency".into()),
            ("I", "true".into()),
            ("CS", "/DeviceRGB".into()),
        ]);
        let extra = Dict::new([
            ("Type", "/XObject".into()),
            ("Subtype", "/Form".into()),
            ("BBox", [x, y, x + width, y + height].into()),
            ("Resources", "null".into()),
            ("Group", transparency.into()),
        ]);
        let mut objects = self.resources.x_objects.borrow_mut();
        let group = self.child(extra, format!("x{}", objects.len()));
        objects.push((group.id.clone(), XObject::Group(group.clone())));
        group
    }

    pub fn add_pattern(&self, [x, y, width, height]: [f64; 4], step: (f64, f64), matrix: Matrix) -> Canvas<'a> {
        let extra = Dict::new([
            ("Type", "/Pattern".into()),
            ("PatternType", 1usize.into()),
            ("BBox", [x, y, x + width, y + height].into()),
            ("XStep", step.0.into()),
            ("YStep", step.1.into()),
            ("TilingType", 1usize.into()),
            ("PaintType", 1usize.into()),
            ("Matrix", matrix.values().into()),
            ("Resources", "null".into()),
        ]);
        let mut patterns = self.resources.patterns.borrow_mut();
        let pattern = self.child(extra, format!("p{}", patterns.len()));
        patterns.push((pattern.id.clone(), pattern.clone()));
        pattern
    }

    /// Colours along a line (four coordinates) or between circles (six).
    pub fn add_shading(
        &self,
        space: &str,
        positions: &[f64],
        coordinates: &[f64],
        extends: bool,
        function: Object,
    ) -> String {
        let kind: usize = if coordinates.len() == 4 { 2 } else { 3 };
        let mut dict = Dict::new([
            ("ShadingType", kind.into()),
            ("ColorSpace", format!("/Device{space}").into()),
            ("Domain", [positions[0], positions[positions.len() - 1]].into()),
            ("Coords", coordinates.to_vec().into()),
            ("Function", function),
        ]);
        if extends {
            dict.set("Extend", ["true", "true"]);
        }
        let mut shadings = self.resources.shadings.borrow_mut();
        let id = format!("s{}", shadings.len());
        shadings.push((id.clone(), indirect(dict)));
        id
    }

    pub fn paint_shading(&self, id: &str) {
        self.raw(&format!("/{id} sh"));
    }

    pub fn add_image(&self, image: &Rc<Raster>, is_smooth: bool) -> String {
        let name = format!("i{}{}", image.id, u8::from(is_smooth));
        let mut objects = self.resources.x_objects.borrow_mut();
        if !objects.iter().any(|(id, _)| *id == name) {
            objects.push((name.clone(), XObject::Image));
        }
        let mut images = self.shared.images.borrow_mut();
        images.entry(name.clone()).or_insert_with(|| ImageUse { image: image.clone(), is_smooth, handle: None });
        name
    }
}
