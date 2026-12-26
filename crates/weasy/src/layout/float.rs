//! Floats, and what goes around them.

use super::block::{Options, block_container_layout};
use super::percent::{Containing, limit_width, resolve_insets, resolve_percentages};
use super::preferred::shrink_to_fit;
use super::{Context, Waiting, replaced};
use crate::boxes::{BLOCK_CONTAINER, BoxRef, FLEX_CONTAINER, GRID_CONTAINER, Kind, LEFT, RIGHT, Skip};
use crate::css::property::Property as P;

pub fn float_layout(
    context: &Context,
    new: &BoxRef,
    containing: &BoxRef,
    waiting: &Waiting,
    bottom_space: f64,
    skip: Skip,
) -> (BoxRef, Skip) {
    let (width, mut height) = (containing.width.get(), containing.height.get());
    resolve_percentages(new, (width, height));
    if height.is_nan() {
        height = containing.position_y.get() - containing.content_box_y();
    }
    resolve_insets(new, (width, height));
    new.margin.0.iter().for_each(|margin| margin.set_if_auto(0.0));
    if let Some(clearance) = clearance(context, new, 0.0) {
        new.position_y.add(clearance);
    }
    if new.is_kind(Kind::BlockReplaced) {
        replaced::set_size(new, Containing::from(containing));
    } else if new.width.is_auto() {
        limit_width(new, || {
            // Limits may have changed the width.
            if new.width.is_auto() {
                new.width.set(shrink_to_fit(context, new, width));
            }
        });
    }
    if new.is_table_wrapper.get() {
        super::table::set_wrapper_width(context, new, (width, height).into());
    }
    let options = Options { waiting: waiting.clone(), ..Options::default() };
    let (new, resume_at) = if new.is_a(BLOCK_CONTAINER) {
        context.start_formatting_context();
        let laid = block_container_layout(context, new, bottom_space, skip, options);
        let laid_out = laid.new.unwrap_or_else(|| new.clone());
        context.finish_formatting_context(&laid_out);
        (laid_out, laid.resume_at)
    } else if new.is_a(FLEX_CONTAINER) {
        let laid = super::flex::flex_layout(context, new, bottom_space, skip, containing, true, waiting);
        (laid.new.unwrap_or_else(|| new.clone()), laid.resume_at)
    } else if new.is_a(GRID_CONTAINER) {
        let laid = super::grid::grid_layout(context, new, bottom_space, skip, containing, true, waiting);
        (laid.new.unwrap_or_else(|| new.clone()), laid.resume_at)
    } else {
        (new.clone(), None)
    };
    find_position(context, &new, containing);
    context.excluded_shapes.borrow().borrow_mut().push(new.clone());
    (new, resume_at)
}

/// See <https://www.w3.org/TR/CSS2/visuren.html#float-position>
fn find_position(context: &Context, new: &BoxRef, containing: &BoxRef) {
    // Floats are never above earlier ones.
    if let Some(last) = context.shapes().last() {
        let highest = last.position_y.get();
        if new.position_y.get() < highest {
            new.translate(0.0, highest - new.position_y.get());
        }
    }
    let (mut x, y, available_width) = avoid_collisions(context, new, containing, true);
    if new.is(P::Float, "right") {
        x += available_width - new.margin_width();
    }
    new.translate(x - new.position_x.get(), y - new.position_y.get());
}

/// How far the box must move down to be below floats.
pub fn clearance(context: &Context, new: &BoxRef, collapsed_margin: f64) -> Option<f64> {
    let clear = new.get(P::Clear);
    if clear.is("none") {
        return None;
    }
    let position = new.position_y.get() + collapsed_margin;
    let mut clearance: Option<f64> = None;
    for shape in context.shapes() {
        if clear.is("both") || shape.get(P::Float) == clear {
            let bottom = shape.position_y.get() + shape.margin_height();
            if position < bottom {
                clearance = Some(clearance.unwrap_or(0.0).max(bottom - position));
            }
        }
    }
    clearance
}

/// Where the box can be without floats behind it, and the width there. The
/// margins of the box do not count unless `is_outer`.
pub fn avoid_collisions(context: &Context, new: &BoxRef, containing: &BoxRef, is_outer: bool) -> (f64, f64, f64) {
    let shapes = context.shapes();
    let (mut y, width, height) = if is_outer {
        (new.position_y.get(), new.margin_width(), new.margin_height())
    } else {
        (new.border_box_y(), new.border_width(), new.border_height())
    };
    if new.border_height() == 0.0 && new.is_floated() {
        return (0.0, 0.0, containing.width.get());
    }
    let (left, right) = loop {
        let colliding: Vec<&BoxRef> = shapes
            .iter()
            .filter(|shape| {
                let top = shape.position_y.get();
                let bottom = top + shape.margin_height();
                top < y && y < bottom || top < y + height && y + height < bottom || top >= y && bottom <= y + height
            })
            .collect();
        let mut left = containing.content_box_x();
        let mut right = containing.content_box_x() + containing.width.get();
        if !is_outer {
            left += new.margin.left();
            right -= new.margin.right();
        }
        let mut has_bounds = false;
        for shape in &colliding {
            let float = shape.get(P::Float);
            if float.is("left") {
                left = left.max(shape.position_x.get() + shape.margin_width());
                has_bounds = true;
            } else if float.is("right") {
                right = right.min(shape.position_x.get());
                has_bounds = true;
            }
        }
        if has_bounds && width > right - left {
            // It does not fit here, but it may fit further down.
            let bottoms = colliding.iter().map(|shape| shape.position_y.get() + shape.margin_height());
            let next = bottoms.fold(f64::INFINITY, f64::min);
            if next > y {
                y = next;
                continue;
            }
        }
        break (left, right);
    };
    let mut x = left;
    if new.is(P::Float, "none") && !containing.is_ltr() {
        // Lines from right to left start at the right.
        x = if new.is_line() { right } else { right - width };
    }
    if !is_outer {
        x -= new.margin.0[LEFT].get();
        y -= new.margin.top();
    }
    let _ = RIGHT;
    (x, y, right - left)
}
