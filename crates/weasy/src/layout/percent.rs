//! Percentages as lengths, now that what they refer to is known.

use crate::boxes::{AUTO, BOTTOM, BoxRef, Kind, LEFT, Num, RIGHT, TOP};
use crate::css::property::Property as P;
use crate::css::value::{Unit, Value};

/// The block that lengths refer to.
#[derive(Debug, Clone, Copy)]
pub struct Containing {
    pub width: f64,
    pub height: f64,
    pub is_ltr: bool,
}

impl From<(f64, f64)> for Containing {
    fn from((width, height): (f64, f64)) -> Containing {
        Containing { width, height, is_ltr: true }
    }
}

impl From<&BoxRef> for Containing {
    fn from(block: &BoxRef) -> Containing {
        Containing { width: block.width.get(), height: block.height.get(), is_ltr: block.is_ltr() }
    }
}

/// A length in pixels. Other values are `auto`.
pub fn percentage(value: &Value, whole: f64) -> f64 {
    match value {
        Value::Dim(value, Unit::Percent) => whole * value / 100.0,
        Value::Dim(value, _) | Value::Num(value) => *value,
        Value::Int(value) => *value as f64,
        _ => AUTO,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    Width,
    Height,
}

pub const MARGINS: [P; 4] = [P::MarginTop, P::MarginRight, P::MarginBottom, P::MarginLeft];
pub const PADDINGS: [P; 4] = [P::PaddingTop, P::PaddingRight, P::PaddingBottom, P::PaddingLeft];
pub const BORDERS: [P; 4] = [P::BorderTopWidth, P::BorderRightWidth, P::BorderBottomWidth, P::BorderLeftWidth];

pub fn resolve_insets(new: &BoxRef, containing: impl Into<Containing>) {
    let containing = containing.into();
    for (side, property, whole) in [
        (LEFT, P::Left, containing.width),
        (RIGHT, P::Right, containing.width),
        (TOP, P::Top, containing.height),
        (BOTTOM, P::Bottom, containing.height),
    ] {
        new.inset.set(side, percentage(&new.get(property), whole));
    }
}

pub fn resolve_percentages(new: &BoxRef, containing: impl Into<Containing>) {
    resolve_flex_percentages(new, containing, None);
}

/// Sets the sizes of a box. Automatic smallest sizes stay so along the main
/// axis of flex items, and are 0 elsewhere.
pub fn resolve_flex_percentages(new: &BoxRef, containing: impl Into<Containing>, main: Option<Axis>) {
    let Containing { width, height, .. } = containing.into();
    let style = new.style();
    let vertical = if new.kind == Kind::Page { height } else { width };
    for side in [TOP, RIGHT, BOTTOM, LEFT] {
        let whole = if side == TOP || side == BOTTOM { vertical } else { width };
        new.margin.set(side, percentage(&style.get(MARGINS[side]), whole));
        new.padding.set(side, percentage(&style.get(PADDINGS[side]), whole));
    }
    let set_least = |size: &Num, property: P, whole: f64, axis: Axis| {
        size.set(percentage(&style.get(property), whole));
        if main != Some(axis) {
            size.set_if_auto(0.0);
        }
    };
    new.width.set(percentage(&style.get(P::Width), width));
    set_least(&new.min_width, P::MinWidth, width, Axis::Width);
    new.max_width.set(percentage(&style.get(P::MaxWidth), width));
    if height.is_nan() {
        // The height of the containing block depends on its content.
        new.height.set(match style.get(P::Height) {
            Value::Dim(_, Unit::Percent) => AUTO,
            height => percentage(&height, 0.0),
        });
        set_least(&new.min_height, P::MinHeight, 0.0, Axis::Height);
        new.max_height.set(percentage(&style.get(P::MaxHeight), f64::INFINITY));
    } else {
        new.height.set(percentage(&style.get(P::Height), height));
        set_least(&new.min_height, P::MinHeight, height, Axis::Height);
        new.max_height.set(percentage(&style.get(P::MaxHeight), height));
    }

    let collapses = style.is(P::BorderCollapse, "collapse");
    for side in [TOP, RIGHT, BOTTOM, LEFT] {
        // Collapsed borders have their widths already.
        if !(collapses && !new.border.0[side].is_auto()) {
            new.border.set(side, style.num(BORDERS[side]));
        }
    }
    let sizing = style.get(P::BoxSizing);
    let (dx, dy) = match sizing.text() {
        "border-box" => (
            new.padding.x() + new.border.left() + new.border.right(),
            new.padding.y() + new.border.top() + new.border.bottom(),
        ),
        "padding-box" => (new.padding.x(), new.padding.y()),
        _ => return,
    };
    let shrink = |size: &Num, delta: f64| {
        if !size.is_auto() {
            size.set((size.get() - delta).max(0.0));
        }
    };
    if dx > 0.0 {
        [&new.width, &new.max_width, &new.min_width].into_iter().for_each(|size| shrink(size, dx));
    }
    if dy > 0.0 {
        [&new.height, &new.max_height, &new.min_height].into_iter().for_each(|size| shrink(size, dy));
    }
}

pub fn resolve_radii(new: &BoxRef) {
    let corners = [
        (P::BorderTopLeftRadius, TOP, LEFT),
        (P::BorderTopRightRadius, TOP, RIGHT),
        (P::BorderBottomRightRadius, BOTTOM, RIGHT),
        (P::BorderBottomLeftRadius, BOTTOM, LEFT),
    ];
    let radii = corners.map(|(property, side, other_side)| {
        let radius = new.get(property);
        let is_zero = |value: &Value| matches!(value, Value::Dim(v, Unit::Px) if *v == 0.0);
        let (x, y) = (radius.at(0), radius.at(1));
        if is_zero(x) || is_zero(y) || new.is_side_removed(side) || new.is_side_removed(other_side) {
            return (0.0, 0.0);
        }
        (percentage(x, new.border_width()), percentage(y, new.border_height()))
    });
    new.radii.set(radii);
}

/// Finds a width, and again with the largest or the smallest one as the width
/// if it goes beyond.
pub fn limit_width<R>(new: &BoxRef, mut find: impl FnMut() -> R) -> R {
    let margins = [LEFT, RIGHT].map(|side| (side, new.margin.get(side)));
    let mut result = find();
    for (is_beyond, limit) in [(true, &new.max_width), (false, &new.min_width)] {
        let (width, limit) = (new.width.get(), limit.get());
        if if is_beyond { width > limit } else { width < limit } {
            new.width.set(limit);
            margins.into_iter().for_each(|(side, margin)| new.margin.set(side, margin));
            result = find();
        }
    }
    result
}

/// As `limit_width`, for heights.
pub fn limit_height<R>(new: &BoxRef, mut find: impl FnMut() -> R) -> R {
    let margins = [TOP, BOTTOM].map(|side| (side, new.margin.get(side)));
    let mut result = find();
    for (is_beyond, limit) in [(true, &new.max_height), (false, &new.min_height)] {
        let (height, limit) = (new.height.get(), limit.get());
        if if is_beyond { height > limit } else { height < limit } {
            new.height.set(limit);
            margins.into_iter().for_each(|(side, margin)| new.margin.set(side, margin));
            result = find();
        }
    }
    result
}
