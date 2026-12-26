//! Boxes with absolute and fixed positions.

use super::block::{Options, block_container_layout};
use super::percent::{limit_width, resolve_insets, resolve_percentages};
use super::preferred::shrink_to_fit;
use super::{Broken, Context, Shared, Waiting, replaced};
use crate::boxes::{BLOCK, BOTTOM, BoxRef, FLEX_CONTAINER, Kind, LEFT, RIGHT, Skip, TOP};
use crate::css::property::Property as P;

/// The area that the box refers to.
#[derive(Debug, Clone, Copy)]
struct Area {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

fn parent_is_ltr(new: &BoxRef) -> bool {
    new.style().parent.as_ref().is_none_or(|parent| parent.is(P::Direction, "ltr"))
}

/// Sets the width. Returns how far to move the box, and whether by its final
/// width as well.
/// See <https://www.w3.org/TR/CSS2/visudet.html#abs-replaced-width>
fn set_width(context: &Context, new: &BoxRef, area: Area) -> (bool, f64) {
    let is_ltr = parent_is_ltr(new);
    let edges = new.padding.left() + new.padding.right() + new.border.left() + new.border.right();
    let [margin_left, margin_right] = [LEFT, RIGHT].map(|side| &new.margin.0[side]);
    let [left, right] = [LEFT, RIGHT].map(|side| &new.inset.0[side]);
    let width = &new.width;
    let to_area = area.x - new.position_x.get();
    if !left.is_auto() && !right.is_auto() && !width.is_auto() {
        let rest = area.width - (right.get() + left.get() + width.get() + edges);
        match (margin_left.is_auto(), margin_right.is_auto()) {
            (true, true) => {
                if width.get() + edges + right.get() + left.get() <= area.width {
                    margin_left.set(rest / 2.0);
                    margin_right.set(rest / 2.0);
                } else {
                    margin_left.set(if is_ltr { 0.0 } else { rest });
                    margin_right.set(if is_ltr { rest } else { 0.0 });
                }
            }
            (true, false) => margin_left.set(rest),
            (false, true) => margin_right.set(rest),
            (false, false) if is_ltr => margin_right.set(rest),
            (false, false) => margin_left.set(rest),
        }
        return (false, left.get() + to_area);
    }
    margin_left.set_if_auto(0.0);
    margin_right.set_if_auto(0.0);
    let spacing = edges + margin_left.get() + margin_right.get();
    match (left.is_auto(), width.is_auto(), right.is_auto()) {
        (true, true, true) => {
            let available = area.width - spacing;
            width.set(shrink_to_fit(context, new, available));
            if is_ltr { (false, 0.0) } else { (true, to_area + available) }
        }
        (true, true, false) => {
            width.set(shrink_to_fit(context, new, area.width - spacing - right.get()));
            (true, area.width - right.get() - spacing + to_area)
        }
        (true, false, true) if is_ltr => (false, 0.0),
        (true, false, true) => (true, to_area + (area.width - spacing)),
        (false, true, true) => {
            width.set(shrink_to_fit(context, new, area.width - spacing - left.get()));
            (false, left.get() + to_area)
        }
        (true, false, false) => (false, area.width + to_area - (right.get() + spacing + width.get())),
        (false, true, false) => {
            width.set(area.width - right.get() - left.get() - spacing);
            (false, left.get() + to_area)
        }
        (false, false, _) => (false, left.get() + to_area),
    }
}

/// As `set_width`, for the height.
/// See <https://www.w3.org/TR/CSS2/visudet.html#abs-non-replaced-height>
fn set_height(new: &BoxRef, area: Area) -> (bool, f64) {
    let edges = new.padding.top() + new.padding.bottom() + new.border.top() + new.border.bottom();
    let [margin_top, margin_bottom] = [TOP, BOTTOM].map(|side| &new.margin.0[side]);
    let [top, bottom] = [TOP, BOTTOM].map(|side| &new.inset.0[side]);
    let height = &new.height;
    let to_area = area.y - new.position_y.get();
    if !top.is_auto() && !bottom.is_auto() && !height.is_auto() {
        let rest = area.height - (top.get() + bottom.get() + height.get() + edges);
        match (margin_top.is_auto(), margin_bottom.is_auto()) {
            (true, true) => {
                margin_top.set(rest / 2.0);
                margin_bottom.set(rest / 2.0);
            }
            (true, false) => margin_top.set(rest),
            (false, _) => margin_bottom.set(rest),
        }
        return (false, top.get() + to_area);
    }
    margin_top.set_if_auto(0.0);
    margin_bottom.set_if_auto(0.0);
    let spacing = edges + margin_top.get() + margin_bottom.get();
    match (top.is_auto(), height.is_auto(), bottom.is_auto()) {
        (true, true, false) => (true, area.height - bottom.get() - spacing + to_area),
        // The box stays where it would be in the flow.
        (true, _, true) => (false, 0.0),
        (true, false, false) => (false, area.height + to_area - (bottom.get() + spacing + height.get())),
        (false, true, false) => {
            height.set(area.height - bottom.get() - top.get() - spacing);
            (false, top.get() + to_area)
        }
        (false, _, _) => (false, top.get() + to_area),
    }
}

fn block_layout(
    context: &Context,
    new: &BoxRef,
    containing: &BoxRef,
    fixed: &Shared<BoxRef>,
    mut bottom_space: f64,
    skip: Skip,
    area: Area,
) -> (BoxRef, Skip) {
    let (moves_by_width, mut x) = limit_width(new, || set_width(context, new, area));
    let (moves_by_height, mut y) = if skip.is_some() { (false, 0.0) } else { set_height(new, area) };
    bottom_space += if moves_by_height { -new.position_y.get() } else { y };
    // The box is what absolute boxes in it refer to.
    let waiting = Waiting { absolute: Shared::default(), fixed: fixed.clone() };
    if new.is_table_wrapper.get() {
        super::table::set_wrapper_width(context, new, (area.width, area.height).into());
    }
    let laid = if new.is_a(BLOCK) {
        let options = Options { waiting: waiting.clone(), ..Options::default() };
        block_container_layout(context, new, bottom_space, skip, options)
    } else if new.is_a(FLEX_CONTAINER) {
        super::flex::flex_layout(context, new, bottom_space, skip, containing, true, &waiting)
    } else {
        super::grid::grid_layout(context, new, bottom_space, skip, containing, true, &waiting)
    };
    let new = laid.new.unwrap_or_else(|| new.clone());
    let placeholders = waiting.absolute.borrow().clone();
    for child in placeholders {
        absolute_layout(context, &child, &new, fixed, bottom_space, None);
    }
    if moves_by_width {
        x -= new.width.get();
    }
    if moves_by_height {
        y -= new.height.get();
    }
    new.translate(x, y);
    (new, laid.resume_at)
}

/// Lays out the box of a placeholder, once its containing block has a size.
pub fn absolute_layout(
    context: &Context,
    placeholder: &BoxRef,
    containing: &BoxRef,
    fixed: &Shared<BoxRef>,
    bottom_space: f64,
    skip: Skip,
) {
    let Some(place) = placeholder.as_placeholder() else { return };
    let original = place.original.clone();
    let (new, resume_at) = absolute_box_layout(context, &original, containing, fixed, bottom_space, skip);
    let _ = place.laid_out.set(new);
    if resume_at.is_some() {
        let broken = Broken { original, containing: containing.clone(), resume_at };
        context.break_out_of_flow(placeholder.clone(), broken);
    }
}

pub fn absolute_box_layout(
    context: &Context,
    new: &BoxRef,
    containing: &BoxRef,
    fixed: &Shared<BoxRef>,
    bottom_space: f64,
    skip: Skip,
) -> (BoxRef, Skip) {
    let area = if containing.is_kind(Kind::Page) {
        Area {
            x: containing.content_box_x(),
            y: containing.content_box_y(),
            width: containing.width.get(),
            height: containing.height.get(),
        }
    } else {
        Area {
            x: containing.padding_box_x(),
            y: containing.padding_box_y(),
            width: containing.padding_width(),
            height: containing.padding_height(),
        }
    };
    resolve_percentages(new, (area.width, area.height));
    resolve_insets(new, (area.width, area.height));
    context.start_formatting_context();
    let (new, resume_at) = if new.is_kind(Kind::BlockReplaced) {
        replaced_layout(new, area);
        (new.clone(), None)
    } else {
        block_layout(context, new, containing, fixed, bottom_space, skip, area)
    };
    context.finish_formatting_context(&new);
    (new, resume_at)
}

fn replaced_layout(new: &BoxRef, area: Area) {
    // The reference passes the position of the area in place of its size.
    replaced::set_size(new, (area.x, area.y).into());
    let is_ltr = parent_is_ltr(new);
    let place = |sides: [usize; 2], whole: f64, border_size: f64, is_start_kept: bool, halves: bool| {
        let [start, end] = sides.map(|side| &new.inset.0[side]);
        let [margin_start, margin_end] = sides.map(|side| &new.margin.0[side]);
        if start.is_auto() || end.is_auto() {
            margin_start.set_if_auto(0.0);
            margin_end.set_if_auto(0.0);
            let rest = whole - (border_size + margin_start.get() + margin_end.get());
            if start.is_auto() {
                start.set(rest - end.get());
            }
            end.set_if_auto(rest - start.get());
        } else if margin_start.is_auto() || margin_end.is_auto() {
            let rest = whole - (border_size + start.get() + end.get());
            if margin_start.is_auto() && margin_end.is_auto() {
                if rest >= 0.0 || halves {
                    margin_start.set((rest / 2.0).floor());
                    margin_end.set((rest / 2.0).floor());
                } else {
                    margin_start.set(if is_start_kept { 0.0 } else { rest });
                    margin_end.set(if is_start_kept { rest } else { 0.0 });
                }
            } else {
                margin_start.set_if_auto(rest);
                margin_end.set_if_auto(rest);
            }
        } else {
            let size = border_size + margin_start.get() + margin_end.get();
            if is_start_kept {
                end.set(whole - (size + start.get()));
            } else {
                start.set(whole - (size + end.get()));
            }
        }
    };
    let inset = &new.inset.0;
    if inset[LEFT].is_auto() && inset[RIGHT].is_auto() {
        if is_ltr {
            inset[LEFT].set(new.position_x.get() - area.x);
        } else {
            inset[RIGHT].set(area.x + area.width - new.position_x.get());
        }
    }
    place([LEFT, RIGHT], area.width, new.border_width(), is_ltr, false);
    if inset[TOP].is_auto() && inset[BOTTOM].is_auto() {
        inset[TOP].set(new.position_y.get() - area.y);
    }
    place([TOP, BOTTOM], area.height, new.border_height(), true, true);
    new.position_x.set(area.x + inset[LEFT].get());
    new.position_y.set(area.y + inset[TOP].get());
}
