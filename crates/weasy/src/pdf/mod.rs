//! PDF files.

mod anchors;
mod bitmap;
pub mod canvas;
pub mod fonts;
pub mod md5;
pub mod object;
mod sfnt;

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use anchors::{LinkKind, Marks, Outline, add_links, destination};
use canvas::{Canvas, Resources, Shared, XObject};
use object::{Content, Dict, Handle, Object, Pdf, indirect};

use crate::boxes::BoxRef;
use crate::boxes::build::Document;
use crate::css::color::{D50, D65};
use crate::css::property::Property as P;
use crate::draw::draw_page;
use crate::matrix::Matrix;

/// Points in a pixel.
const SCALE: f64 = 0.75;

fn color_spaces() -> Dict {
    let lab = |white: [f64; 3]| {
        let range = Object::Array([-125.0, 125.0, -125.0, 125.0].map(Object::Number).to_vec());
        let dict = Dict::new([("WhitePoint", white.into()), ("Range", range)]);
        Object::Array(vec!["/Lab".into(), dict.into()])
    };
    Dict::new([("lab-d50", lab(D50)), ("lab-d65", lab(D65))])
}

/// Everything that streams refer to by name.
struct Writer<'p, 'a> {
    pdf: &'p mut Pdf,
    shared: Rc<Shared<'a>>,
    fonts: Handle,
}

impl Writer<'_, '_> {
    /// Adds what is used, and lists it.
    fn resources(&mut self, used: &Resources) -> Dict {
        let mut objects = Dict::default();
        for (name, object) in used.x_objects.borrow().iter() {
            let handle = match object {
                XObject::Group(group) => {
                    self.group(group);
                    group.handle.clone()
                }
                XObject::Image => {
                    let shared = self.shared.clone();
                    let mut images = shared.images.borrow_mut();
                    let Some(image) = images.get_mut(name) else { continue };
                    image
                        .handle
                        .get_or_insert_with(|| {
                            let (handle, mask) = image.image.x_object(image.is_smooth);
                            self.pdf.add(&handle);
                            mask.iter().for_each(|mask| self.pdf.add(mask));
                            handle
                        })
                        .clone()
                }
            };
            objects.set(name, &handle);
        }
        let mut patterns = Dict::default();
        for (name, pattern) in used.patterns.borrow().iter() {
            self.group(pattern);
            patterns.set(name, &pattern.handle);
        }
        let mut shadings = Dict::default();
        for (name, shading) in used.shadings.borrow().iter() {
            self.pdf.add(shading);
            shadings.set(name, shading);
        }
        let mut states = Dict::default();
        for (name, state) in used.states.borrow().iter() {
            states.set(name, state.clone());
        }
        Dict::new([
            ("ExtGState", states.into()),
            ("XObject", objects.into()),
            ("Pattern", patterns.into()),
            ("Shading", shadings.into()),
            ("ColorSpace", (&self.shared.color_space).into()),
            ("Font", (&self.fonts).into()),
        ])
    }

    fn group(&mut self, group: &Canvas) {
        finish(group);
        self.pdf.add(&group.handle);
        let resources = indirect(self.resources(&group.resources));
        self.pdf.add(&resources);
        group.handle.set("Resources", &resources);
    }
}

/// Gives the object of a stream its instructions.
fn finish(canvas: &Canvas) {
    *canvas.handle.content.borrow_mut() = Some(Content { data: canvas.take_content(), is_compressed: false });
}

/// The pages of a document as the objects of a file.
pub fn generate(document: &Document, pages: &[BoxRef]) -> Pdf {
    let mut pdf = Pdf::default();
    let color_space = indirect(color_spaces());
    pdf.add(&color_space);
    let resources = indirect(Dict::default());
    pdf.add(&resources);
    let shared = Rc::new(Shared {
        fonts: &document.fonts,
        sources: &document.images,
        used_fonts: RefCell::default(),
        images: RefCell::default(),
        color_space,
    });
    let used: Rc<Resources> = Rc::default();
    let marks: Vec<Marks> = pages
        .iter()
        .map(|page| {
            let mut marks = Marks::default();
            marks.gather(page, None);
            marks
        })
        .collect();
    let all: HashSet<&str> = marks.iter().flat_map(|marks| marks.anchors.iter().map(|(name, _)| &**name)).collect();
    let mut names: Vec<(Rc<str>, Object)> = Vec::new();
    let mut known: HashSet<&str> = HashSet::new();
    let mut outline = Outline::default();
    for (index, (page, marks)) in pages.iter().zip(&marks).enumerate() {
        let (width, height) = (page.margin_width(), page.margin_height());
        let matrix = Matrix::new([SCALE, 0.0, 0.0, -SCALE, 0.0, height * SCALE]);
        let bleed = [P::BleedTop, P::BleedRight, P::BleedBottom, P::BleedLeft].map(|side| page.get(side).num());
        let [bleed_top, bleed_right, bleed_bottom, bleed_left] = bleed;
        let page_width = SCALE * (width + bleed_left + bleed_right);
        let page_height = SCALE * (height + bleed_top + bleed_bottom);
        let (left, top) = (-SCALE * bleed_left, -SCALE * bleed_top);
        let (right, bottom) = (left + page_width, top + page_height);
        let area = [left / SCALE, top / SCALE, (right - left) / SCALE, (bottom - top) / SCALE];
        let canvas = Canvas::new(shared.clone(), area, used.clone());
        canvas.transform(Matrix::new([1.0, 0.0, 0.0, -1.0, 0.0, height * SCALE]));
        pdf.add(&canvas.handle);
        let page_object = indirect(Dict::new([
            ("Type", "/Page".into()),
            ("Parent", (&pdf.page_tree).into()),
            ("MediaBox", [left, top, right, bottom].into()),
            ("Contents", (&canvas.handle).into()),
            ("Resources", (&resources).into()),
        ]));
        pdf.add_page(&page_object);
        let is_known = |kind: LinkKind, target: &str| kind != LinkKind::Internal || all.contains(target);
        let links: Vec<_> = marks.links.iter().filter(|(kind, target, _)| is_known(*kind, target)).cloned().collect();
        add_links(&mut pdf, &page_object, &links, &matrix);
        for (name, (x, y)) in &marks.anchors {
            if known.insert(name) {
                names.push((name.clone(), destination(&page_object, matrix.point(*x, *y))));
            }
        }
        canvas.stacked(|| {
            canvas.scale(SCALE, SCALE);
            draw_page(page, &canvas);
        });
        finish(&canvas);
        let [bleed_top, bleed_right, bleed_bottom, bleed_left] = bleed.map(|side| side * 0.75);
        let trim = [left + bleed_left, top + bleed_top, right - bleed_right, bottom - bleed_bottom];
        page_object.set("TrimBox", trim);
        page_object.set(
            "BleedBox",
            [
                trim[0] - bleed_left.min(10.0),
                trim[1] - bleed_top.min(10.0),
                trim[2] + bleed_right.min(10.0),
                trim[3] + bleed_bottom.min(10.0),
            ],
        );
        outline.add_page(marks, index, &matrix);
    }
    outline.write(&mut pdf);
    let style = pages.first().and_then(|page| page.children().first().map(|root| root.style()));
    if let Some(style) = style
        && let Some(lang) = style.element().and_then(|root| style.context.dom.attribute(root, "lang"))
        && !lang.is_empty()
    {
        pdf.catalog.set("Lang", Object::Text(lang.to_owned()));
    }
    let fonts = fonts::add_fonts(&mut pdf, &shared);
    let mut writer = Writer { pdf: &mut pdf, shared: shared.clone(), fonts };
    let dict = writer.resources(&used);
    *resources.value.borrow_mut() = Some(dict.into());
    if !names.is_empty() {
        names.sort_by(|a, b| a.0.cmp(&b.0));
        let names: Vec<Object> =
            names.into_iter().flat_map(|(name, place)| [Object::Text(name.to_string()), place]).collect();
        let destinations = Dict::new([("Names", names.into())]);
        pdf.catalog.set("Names", Dict::new([("Dests", destinations.into())]));
    }
    pdf.info.set("Producer", Object::Text("WeasyPrint 63.1".into()));
    pdf
}

impl Document {
    /// The document as a PDF file. This needs a large stack, as `layout` does.
    pub fn to_pdf(&self) -> Result<Vec<u8>, String> {
        let pages = self.layout();
        // What fails in the layout ends it, whatever is drawn.
        let pdf = generate(self, &pages);
        match crate::take_failure() {
            Some(failure) => Err(failure),
            None => Ok(pdf.write()),
        }
    }
}
