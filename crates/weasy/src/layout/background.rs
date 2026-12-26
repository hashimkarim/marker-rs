//! What is behind boxes.

use std::rc::Rc;

use super::borders::color;
use super::percent::{percentage, resolve_radii};
use super::replaced::{default_sizing, fit};
use crate::boxes::build::Document;
use crate::boxes::{BoxRef, Kind, Rounded};
use crate::css::color::Color;
use crate::css::property::Property as P;
use crate::css::style::Style;
use crate::css::value::Value;
use crate::images::Image;

/// A position and a size.
pub type Area = [f64; 4];

#[derive(Debug, Clone)]
pub struct Background {
    pub color: Color,
    pub layers: Vec<Layer>,
    pub image_rendering: Value,
}

#[derive(Debug, Clone)]
pub struct Layer {
    /// The image and where it goes, unless there is nothing to see.
    pub image: Option<LayerImage>,
    pub painting_area: Area,
    /// If there are any, only these parts are painted.
    pub clipped_boxes: Vec<Rounded>,
}

#[derive(Debug, Clone)]
pub struct LayerImage {
    pub image: Rc<Image>,
    pub size: (f64, f64),
    pub position: (f64, f64),
    pub repeat: Value,
    pub positioning_area: Area,
}

/// `border-box` and the like.
pub fn box_rectangle(new: &BoxRef, which: &str) -> Area {
    match which {
        "border-box" => [new.border_box_x(), new.border_box_y(), new.border_width(), new.border_height()],
        "padding-box" => [new.padding_box_x(), new.padding_box_y(), new.padding_width(), new.padding_height()],
        _ => [new.content_box_x(), new.content_box_y(), new.width.get(), new.height.get()],
    }
}

/// The cells of a column or a group of columns.
fn cells_of(column: &BoxRef) -> Vec<BoxRef> {
    if column.is_kind(Kind::ColumnGroup) {
        return column.children().iter().flat_map(cells_of).collect();
    }
    column.cells.borrow().clone()
}

/// The image of a value such as `url(…)`.
fn image_of(document: &Document, value: &Value, orientation: &Value) -> Option<Rc<Image>> {
    match value {
        Value::Gradient(gradient) => Some(Rc::new(Image::Gradient(gradient.clone()))),
        _ if value.at(0).is("url") => document.images.get(value.at(1).text(), "", orientation),
        _ => None,
    }
}

fn layout_box(document: &Document, page: &BoxRef, new: &BoxRef, has_children: bool, style: &Style) {
    resolve_radii(new);
    if has_children {
        for child in new.all_children() {
            layout_box(document, page, &child, true, &child.style());
        }
    }
    let upright = Value::Word("from-image".into());
    for (property, place) in
        [(P::BorderImageSource, &new.border_image), (P::MaskBorderSource, &new.mask_border_image)]
    {
        let source = style.get(property);
        if !source.at(0).is("none") {
            *place.borrow_mut() = image_of(document, &source, &upright);
        }
    }
    let is_hidden = style.is(P::Visibility, "hidden");
    let mut images = Vec::new();
    if !is_hidden {
        let orientation = style.get(P::ImageOrientation);
        images.extend(style.get(P::BackgroundImage).items().iter().map(|i| image_of(document, i, &orientation)));
    }
    let color = if is_hidden { Color::TRANSPARENT } else { color(style, P::BackgroundColor) };
    if color.alpha == 0.0 && images.iter().all(Option::is_none) && new != page {
        *new.background.borrow_mut() = None;
        return;
    }
    let of_layer = |property: P, index: usize| {
        let values = style.get(property);
        values.items().get(index % values.items().len().max(1)).cloned().unwrap_or(Value::None)
    };
    let layers = images.into_iter().enumerate().map(|(i, image)| {
        layout_layer(new, page, style.num(P::ImageResolution), image, |property| of_layer(property, i))
    });
    let background =
        Background { color, layers: layers.collect(), image_rendering: style.get(P::ImageRendering) };
    *new.background.borrow_mut() = Some(Rc::new(background));
}

fn layout_layer(
    new: &BoxRef,
    page: &BoxRef,
    resolution: f64,
    image: Option<Rc<Image>>,
    get: impl Fn(P) -> Value,
) -> Layer {
    let highest = |cells: &[BoxRef]| cells.iter().map(|cell| cell.border_height()).fold(0.0, f64::max);
    let mut clipped_boxes = Vec::new();
    let mut painting_area = [0.0; 4];
    if new == page {
        let bleed = |property| page.get(property).num();
        let (left, top) = (bleed(P::BleedLeft), bleed(P::BleedTop));
        let width = page.margin_width() + left + bleed(P::BleedRight);
        painting_area = [-left, -top, width, page.margin_height() + top + bleed(P::BleedBottom)];
    } else if new.is_kind(Kind::RowGroup) || new.is_kind(Kind::Row) {
        let is_row = new.is_kind(Kind::Row);
        let rows = if is_row { Rc::new(vec![new.clone()]) } else { new.children() };
        let mut height = 0.0;
        for row in rows.iter() {
            let cells = row.children();
            clipped_boxes.extend(cells.iter().map(BoxRef::rounded_border_box));
            height = highest(&cells).max(height);
        }
        if !is_row || !clipped_boxes.is_empty() {
            painting_area = [new.border_box_x(), new.border_box_y(), new.border_width(), height];
        }
    } else if new.is_kind(Kind::ColumnGroup) || new.is_kind(Kind::Column) {
        let cells = cells_of(new);
        if cells.iter().any(|cell| cell.radii.get()[0].0.is_nan()) {
            // The columns know the cells of the last page only.
            crate::fail("'TableCellBox' object has no attribute 'border_top_left_radius'");
        } else if !cells.is_empty() {
            clipped_boxes.extend(cells.iter().map(BoxRef::rounded_border_box));
            let left = cells.iter().map(|cell| cell.border_box_x()).fold(f64::INFINITY, f64::min);
            let ends = cells.iter().map(|cell| cell.border_box_x() + cell.border_width());
            let right = ends.fold(f64::NEG_INFINITY, f64::max);
            painting_area = [left, new.border_box_y(), right - left, new.border_height()];
        }
    } else {
        let clip = get(P::BackgroundClip);
        painting_area = box_rectangle(new, clip.text());
        clipped_boxes.push(match clip.text() {
            "border-box" => new.rounded_border_box(),
            "padding-box" => new.rounded_padding_box(),
            _ => new.rounded_content_box(),
        });
    }
    let own = image.map(|image| (image.intrinsic_size(resolution, new.get(P::FontSize).num()), image));
    let own = own.filter(|(own, _)| own.width != Some(0.0) && own.height != Some(0.0));
    let Some((own, image)) = own else { return Layer { image: None, painting_area, clipped_boxes } };

    let positioning_area = if !get(P::BackgroundAttachment).is("fixed") {
        box_rectangle(new, get(P::BackgroundOrigin).text())
    } else if new.is_kind(Kind::Page) {
        [0.0, 0.0, new.margin_width(), new.margin_height()]
    } else {
        box_rectangle(page, "content-box")
    };
    let [_, _, whole_width, whole_height] = positioning_area;
    let size = get(P::BackgroundSize);
    let (mut width, mut height) = match size.text() {
        "cover" => fit(whole_width, whole_height, own.ratio, true),
        "contain" => fit(whole_width, whole_height, own.ratio, false),
        _ => {
            let (width, height) = (percentage(size.at(0), whole_width), percentage(size.at(1), whole_height));
            default_sizing(own, width, height, (whole_width, whole_height))
        }
    };
    let position = get(P::BackgroundPosition);
    let place = |origin: usize, far: &str, space: f64| {
        let offset = percentage(position.at(origin + 1), space);
        if position.at(origin).is(far) { space - offset } else { offset }
    };
    let mut x = place(0, "right", whole_width - width);
    let mut y = place(2, "bottom", whole_height - height);
    let repeat = get(P::BackgroundRepeat);
    let (rounds_x, rounds_y) = (repeat.at(0).is("round"), repeat.at(1).is("round"));
    if rounds_x {
        let new_width = whole_width / (whole_width / width).round_ties_even().max(1.0);
        x = 0.0;
        if !rounds_y && size.at(1).is("auto") {
            height *= new_width / width;
        }
        width = new_width;
    }
    if rounds_y {
        let new_height = whole_height / (whole_height / height).round_ties_even().max(1.0);
        y = 0.0;
        if !rounds_x && size.at(0).is("auto") {
            width *= new_height / height;
        }
        height = new_height;
    }
    let image = LayerImage { image, size: (width, height), position: (x, y), repeat, positioning_area };
    Layer { image: Some(image), painting_area, clipped_boxes }
}

/// Finds the backgrounds of a page. That of the root or the body covers it.
pub fn layout_backgrounds(document: &Document, page: &BoxRef) {
    layout_box(document, page, page, true, &page.style());
    let Some(root) = page.children().first().cloned() else { return };
    let mut chosen = root.clone();
    if root.tag.eq_ignore_ascii_case("html") && root.background.borrow().is_none() {
        let children = root.children();
        if let Some(body) = children.iter().find(|child| child.tag.eq_ignore_ascii_case("body")) {
            chosen = body.clone();
        }
    }
    let mut canvas = None;
    if chosen.background.borrow().is_some() {
        let own = page.background.borrow().clone();
        layout_box(document, page, page, false, &chosen.style());
        canvas = page.background.replace(own).map(|background| {
            let mut background = Background::clone(&background);
            let area = box_rectangle(page, "border-box");
            background.layers.iter_mut().for_each(|layer| layer.painting_area = area);
            Rc::new(background)
        });
        *chosen.background.borrow_mut() = None;
    }
    *page.canvas_background.borrow_mut() = canvas;
}
