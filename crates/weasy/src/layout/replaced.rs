//! Sizes of images.

use super::float::avoid_collisions;
use super::percent::{Containing, limit_height, limit_width, percentage};
use super::{Context, Laid, block};
use crate::boxes::{AUTO, BoxRef, LEFT, RIGHT};
use crate::css::property::Property as P;
use crate::images::Intrinsic;

/// The size of an image from its own one and the one that it should have.
/// See <https://www.w3.org/TR/css-images-3/#default-sizing>
pub fn default_sizing(own: Intrinsic, width: f64, height: f64, default: (f64, f64)) -> (f64, f64) {
    let (width, height) = ((!width.is_nan()).then_some(width), (!height.is_nan()).then_some(height));
    match (width, height) {
        (Some(width), Some(height)) => (width, height),
        (Some(width), None) => {
            (width, own.ratio.map_or_else(|| own.height.unwrap_or(default.1), |ratio| width / ratio))
        }
        (None, Some(height)) => {
            (own.ratio.map_or_else(|| own.width.unwrap_or(default.0), |ratio| height * ratio), height)
        }
        (None, None) if own.width.is_some() || own.height.is_some() => {
            default_sizing(own, own.width.unwrap_or(AUTO), own.height.unwrap_or(AUTO), default)
        }
        (None, None) => fit(default.0, default.1, own.ratio, false),
    }
}

/// The largest size with the ratio that fits, or the smallest one that covers
/// everything.
pub fn fit(width: f64, height: f64, ratio: Option<f64>, covers: bool) -> (f64, f64) {
    match ratio {
        None => (width, height),
        Some(ratio) if covers ^ (width > height * ratio) => (height * ratio, height),
        Some(ratio) => (width, width / ratio),
    }
}

pub fn intrinsic_size(new: &BoxRef) -> Intrinsic {
    let size =
        new.image.as_ref().map(|i| i.intrinsic_size(new.get(P::ImageResolution).num(), new.get(P::FontSize).num()));
    size.unwrap_or(Intrinsic { width: None, height: None, ratio: None })
}

/// The size and the position of the image in its box.
pub fn drawn_area(new: &BoxRef) -> (f64, f64, f64, f64) {
    let own = intrinsic_size(new);
    let (width, height) = (new.width.get(), new.height.get());
    let (own_width, own_height) = match (own.width, own.height) {
        (Some(w), Some(h)) => (w, h),
        _ => fit(width, height, own.ratio, false),
    };
    let object_fit = new.get(P::ObjectFit);
    let (draw_width, draw_height) = match object_fit.text() {
        "fill" => (width, height),
        "contain" => fit(width, height, own.ratio, false),
        "scale-down" => {
            let (w, h) = fit(width, height, own.ratio, false);
            (w.min(own_width), h.min(own_height))
        }
        "cover" => fit(width, height, own.ratio, true),
        _ => (own_width, own_height),
    };
    let position = new.get(P::ObjectPosition);
    let position = position.at(0);
    let place = |origin: usize, far: &str, space: f64| {
        let offset = percentage(position.at(origin + 1), space);
        if position.at(origin).is(far) { space - offset } else { offset }
    };
    let x = place(0, "right", width - draw_width) + new.content_box_x();
    let y = place(2, "bottom", height - draw_height) + new.content_box_y();
    (draw_width, draw_height, x, y)
}

fn set_width(new: &BoxRef, containing: Containing) {
    let own = intrinsic_size(new);
    if new.height.is_auto() && new.width.is_auto() {
        if let Some(width) = own.width {
            new.width.set(width);
        } else if let Some(ratio) = own.ratio {
            match own.height {
                Some(height) => new.width.set(height * ratio),
                None => limit_width(new, || block::set_level_width(new, containing)),
            }
        }
    }
    if new.width.is_auto() {
        new.width.set(match (own.ratio, own.width) {
            (Some(ratio), _) => new.height.get() * ratio,
            (None, Some(width)) => width,
            (None, None) => 300.0,
        });
    }
}

fn set_height(new: &BoxRef) {
    let own = intrinsic_size(new);
    let ratio = own.ratio;
    if new.height.is_auto() && new.width.is_auto() {
        new.height.set(own.height.unwrap_or(AUTO));
    } else if new.height.is_auto()
        && let Some(ratio) = ratio.filter(|r| *r != 0.0)
    {
        new.height.set(new.width.get() / ratio);
    }
    if new.height.is_auto() {
        new.height.set(match (own.height, ratio) {
            (Some(height), _) if new.width.is_auto() => height,
            (_, Some(ratio)) => new.width.get() / ratio,
            (Some(height), None) => height,
            (None, None) => 150.0,
        });
    }
}

pub fn inline_layout(new: &BoxRef, containing: Containing) {
    new.margin.0.iter().for_each(|margin| margin.set_if_auto(0.0));
    set_size(new, containing);
}

fn has_automatic_size(new: &BoxRef) -> bool {
    new.is(P::Width, "auto") && new.is(P::Height, "auto")
}

pub fn set_size(new: &BoxRef, containing: Containing) {
    if has_automatic_size(new) {
        set_width(new, containing);
        set_height(new);
        limit_automatic_size(new);
    } else {
        limit_width(new, || set_width(new, containing));
        limit_height(new, || set_height(new));
    }
}

/// Keeps the ratio while the size stays in its limits.
fn limit_automatic_size(new: &BoxRef) {
    let (mut width, mut height) = (new.width.get(), new.height.get());
    let (min_width, min_height) = (new.min_width.get(), new.min_height.get());
    let (max_width, max_height) = (min_width.max(new.max_width.get()), min_height.max(new.max_height.get()));
    #[derive(PartialEq)]
    enum Limit {
        Min,
        Max,
        None,
    }
    let limit = |size: f64, min: f64, max: f64| {
        if size < min {
            Limit::Min
        } else if size > max {
            Limit::Max
        } else {
            Limit::None
        }
    };
    let limits = (limit(width, min_width, max_width), limit(height, min_height, max_height));
    if width == 0.0 {
        width = 1e-6;
    }
    if height == 0.0 {
        height = 1e-6;
    }
    let (new_width, new_height) = match limits {
        (Limit::None, Limit::None) => return,
        (Limit::Max, Limit::None) => (max_width, (max_width * height / width).max(min_height)),
        (Limit::Min, Limit::None) => (min_width, (min_width * height / width).min(max_height)),
        (Limit::None, Limit::Max) => ((max_height * width / height).max(min_width), max_height),
        (Limit::None, Limit::Min) => ((min_height * width / height).min(max_width), min_height),
        (Limit::Max, Limit::Max) => {
            if max_width / width <= max_height / height {
                (max_width, min_height.max(max_width * height / width))
            } else {
                (min_width.max(max_height * width / height), max_height)
            }
        }
        (Limit::Min, Limit::Min) => {
            if min_width / width <= min_height / height {
                (max_width.min(min_height * width / height), min_height)
            } else {
                (min_width, max_height.min(min_width * height / width))
            }
        }
        (Limit::Min, Limit::Max) => (min_width, max_height),
        (Limit::Max, Limit::Min) => (max_width, min_height),
    };
    new.width.set(new_width);
    new.height.set(new_height);
}

pub fn block_layout(context: &Context, new: &BoxRef, containing_box: &BoxRef) -> Laid {
    let new = new.copy();
    let containing = Containing::from(containing_box);
    let set_block_width = || {
        set_width(&new, containing);
        block::set_level_width(&new, containing);
    };
    if has_automatic_size(&new) {
        let margins = [LEFT, RIGHT].map(|side| (side, new.margin.get(side)));
        set_block_width();
        set_height(&new);
        limit_automatic_size(&new);
        margins.into_iter().for_each(|(side, margin)| new.margin.set(side, margin));
        block::set_level_width(&new, containing);
    } else {
        limit_width(&new, set_block_width);
        limit_height(&new, || set_height(&new));
    }
    let (x, y, _) = avoid_collisions(context, &new, containing_box, false);
    new.position_x.set(x);
    new.position_y.set(y);
    Laid::new(new, None)
}
