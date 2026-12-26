//! Flex containers.
//! See <https://www.w3.org/TR/css-flexbox-1/#layout-algorithm>

use pyext::pysum;

use super::absolute::absolute_layout;
use super::block::{Options, block_level_layout, block_level_switch, collapse, limit_level_width};
use super::percent::{Axis, percentage, resolve_flex_percentages, resolve_percentages};
use super::preferred::{Extent, content_width};
use super::table::in_flow_baseline;
use super::{Context, Laid, Shared, Waiting};
use crate::boxes::{BOTTOM, BoxRef, Kind, LEFT, Num, PARENT, RIGHT, Skip, TOP, at, first_of};
use crate::css::property::Property as P;
use crate::css::value::{Unit, Value, ZERO, list, word};

impl Axis {
    fn property(self) -> P {
        if self == Axis::Width { P::Width } else { P::Height }
    }

    fn sides(self) -> [usize; 2] {
        if self == Axis::Width { [LEFT, RIGHT] } else { [TOP, BOTTOM] }
    }

    fn size(self, new: &BoxRef) -> &Num {
        if self == Axis::Width { &new.width } else { &new.height }
    }

    fn limits(self, new: &BoxRef) -> (&Num, &Num) {
        if self == Axis::Width { (&new.min_width, &new.max_width) } else { (&new.min_height, &new.max_height) }
    }

    fn position(self, new: &BoxRef) -> &Num {
        if self == Axis::Width { &new.position_x } else { &new.position_y }
    }

    fn content_start(self, new: &BoxRef) -> f64 {
        if self == Axis::Width { new.content_box_x() } else { new.content_box_y() }
    }

    fn margins(self, new: &BoxRef) -> [&Num; 2] {
        self.sides().map(|side| &new.margin.0[side])
    }

    fn border_size(self, new: &BoxRef) -> f64 {
        if self == Axis::Width { new.border_width() } else { new.border_height() }
    }

    fn margin_size(self, new: &BoxRef) -> f64 {
        if self == Axis::Width { new.margin_width() } else { new.margin_height() }
    }
}

/// `base` and the margins that are known.
fn add_margins(axis: Axis, new: &BoxRef, base: f64) -> f64 {
    axis.margins(new).into_iter().filter(|margin| !margin.is_auto()).fold(base, |sum, margin| sum + margin.get())
}

fn subtract_margins(axis: Axis, new: &BoxRef, base: f64) -> f64 {
    axis.margins(new).into_iter().filter(|margin| !margin.is_auto()).fold(base, |sum, margin| sum - margin.get())
}

struct Item {
    /// The place among the children, in their order.
    index: usize,
    new: BoxRef,
    base_size: f64,
    /// The base size within the limits.
    main_size: f64,
    target: f64,
    is_frozen: bool,
    factor: f64,
    baseline: f64,
}

#[derive(Default)]
struct Line {
    items: Vec<Item>,
    cross_size: f64,
    lower_baseline: f64,
}

fn copy(new: &BoxRef) -> BoxRef {
    if new.is_a(PARENT) { new.copy_with_children(new.children().to_vec()) } else { new.copy() }
}

/// A copy whose size along the axis is that of its content.
fn copy_automatic(new: &BoxRef, axis: Axis) -> BoxRef {
    let copy = copy(new);
    let style = new.style().copy();
    let (size, min, max) = match axis {
        Axis::Width => (P::Width, P::MinWidth, P::MaxWidth),
        Axis::Height => (P::Height, P::MinHeight, P::MaxHeight),
    };
    style.set(size, word("auto"));
    style.set(min, ZERO);
    style.set(max, Value::Dim(f64::INFINITY, Unit::Px));
    copy.set_style(style);
    copy
}

/// The value of `align-*` or `justify-*`, with that of `normal`.
fn alignment(value: Value, normal: &str) -> Value {
    if value.has("normal") { list([word(normal)]) } else { value }
}

fn is_any(value: &Value, words: &[&str]) -> bool {
    words.iter().any(|word| value.has(word))
}

#[allow(clippy::too_many_arguments)]
pub fn flex_layout(
    context: &Context,
    container: &BoxRef,
    bottom_space: f64,
    skip: Skip,
    containing: &BoxRef,
    mut is_page_empty: bool,
    waiting: &Waiting,
) -> Laid {
    context.start_formatting_context();
    let style = container.style();
    let is_relative = style.is(P::Position, "relative");
    let mut waiting = waiting.clone();
    if is_relative {
        waiting.absolute = Shared::default();
    }
    let direction = style.get(P::FlexDirection);
    let is_reversed = direction.text().ends_with("-reverse");
    let is_row = direction.text().starts_with("row");
    let (main, cross) = if is_row { (Axis::Width, Axis::Height) } else { (Axis::Height, Axis::Width) };

    // 9.2.2 The space that there is.
    let without_edges = |axis: Axis, space: f64| {
        let [start, end] = axis.sides();
        let margin = |side: usize| container.margin.0[side].or(0.0);
        space
            - margin(start)
            - margin(end)
            - container.padding.get(start)
            - container.padding.get(end)
            - container.border.get(start)
            - container.border.get(end)
    };
    let available_space = |axis: Axis, start_y: f64| {
        if !axis.size(container).is_auto() {
            return axis.size(container).get();
        }
        if axis == Axis::Width {
            return without_edges(axis, containing.width.get());
        }
        let space = context.page_bottom.get() - bottom_space - start_y;
        without_edges(axis, space.min(containing.height.or(f64::INFINITY)))
    };
    let available_main = available_space(main, container.position_y.get());
    let available_cross = available_space(cross, container.content_box_y());

    // 9.2.3 The sizes that the items start with.
    let mut children = container.children().to_vec();
    let parent = container.copy_with_children(children.clone());
    resolve_percentages(&parent, containing);
    parent.margin.0.iter().for_each(|margin| margin.set_if_auto(0.0));
    if parent.is_kind(Kind::Flex) {
        limit_level_width(&parent, containing.into());
    } else {
        parent.width.set(content_width(context, &parent, Extent::Max, true));
    }
    children.sort_by_key(|child| child.get(P::Order).as_int().unwrap_or(0));
    let original_skip = skip.clone();
    let (first, skip) = first_of(&skip);
    if original_skip.is_some() {
        if is_reversed {
            children.truncate(first + 1);
        } else {
            children.drain(..first.min(children.len()));
        }
    }
    let mut child_skip = skip.clone();
    let mut items: Vec<Item> = Vec::new();
    let level_layout = |new: &BoxRef, skip: &Skip, waiting: Waiting| {
        let options = Options { is_page_empty, waiting, ..Options::default() };
        block_level_layout(context, new, f64::NEG_INFINITY, skip.clone(), &parent, options).new
    };
    for (index, child) in children.iter_mut().enumerate() {
        if !child.is_flex_item.get() {
            if child.is_absolute() {
                child.position_x.set(container.content_box_x());
                child.position_y.set(container.content_box_y());
                let is_fixed = !child.is(P::Position, "absolute");
                *child = child.clone().placeholder();
                child.index.set(index);
                let list = if is_fixed { &waiting.fixed } else { &waiting.absolute };
                list.borrow_mut().push(child.clone());
            }
            continue;
        }
        let child = child.clone();
        resolve_flex_percentages(&child, &parent, child.is(P::Overflow, "visible").then_some(main));
        child.position_x.set(parent.content_box_x());
        child.position_y.set(parent.content_box_y());
        if child.min_width.is_auto() {
            let content = content_width(context, &copy_automatic(&child, Axis::Width), Extent::Min, false);
            child.min_width.set(content.min(child.width.or(f64::INFINITY)));
        } else if child.min_height.is_auto() {
            let new = level_layout(&copy_automatic(&child, Axis::Height), &child_skip, Waiting::default());
            let content = new.map_or(0.0, |new| new.height.get());
            child.min_height.set(content.min(child.height.or(f64::INFINITY)));
        }
        let style = child.style().copy();
        child.set_style(style.clone());
        let basis = style.get(P::FlexBasis);
        let mut basis_size = percentage(&basis, available_main);
        main.size(&child).set(percentage(&style.get(main.property()), available_main));
        let is_auto = basis_size.is_nan() && !basis.is("content");
        if is_auto && !style.is(main.property(), "auto") {
            basis_size = add_margins(main, &child, main.border_size(&child));
        }
        if basis_size.is_nan() {
            style.set(main.property(), word("auto"));
            basis_size = if main == Axis::Width {
                content_width(context, &child, Extent::Max, true)
            } else {
                let copy = copy(&child);
                copy.width.set(f64::INFINITY);
                level_layout(&copy, &child_skip, waiting.clone()).map_or(0.0, |new| new.margin_height())
            };
        }
        let (min, max) = main.limits(&child);
        items.push(Item {
            index: first + index,
            base_size: basis_size,
            main_size: min.get().max(basis_size.min(max.get())),
            new: child,
            target: 0.0,
            is_frozen: false,
            factor: 0.0,
            baseline: 0.0,
        });
        child_skip = None;
    }

    // 9.2.4 The size of the container.
    if main == Axis::Width {
        limit_level_width(container, containing.into());
    } else {
        container.height.set(match style.get(P::Height) {
            Value::Dim(percent, Unit::Percent) if !containing.height.is_auto() => {
                percent / 100.0 * containing.height.get()
            }
            height if !height.is("auto") && !height.is_percent() => height.num(),
            _ => items.iter().fold(0.0, |sum, item| {
                let new = &item.new;
                let edges = [&new.border, &new.padding].map(|sides| (sides.top(), sides.bottom()));
                sum + (item.main_size + edges[0].0 + edges[0].1 + edges[1].0 + edges[1].1)
            }),
        });
    }

    // 9.3.5 Lines of items.
    let main_space = main.size(container).get();
    let wraps = !style.is(P::FlexWrap, "nowrap");
    let mut lines: Vec<Line> = Vec::new();
    let mut line = Line::default();
    let mut line_size = 0.0;
    for item in items {
        line_size += item.main_size;
        if wraps && line_size > main_space {
            if line.items.is_empty() {
                line.items.push(item);
                lines.push(std::mem::take(&mut line));
                line_size = 0.0;
            } else {
                line_size = item.main_size;
                lines.push(std::mem::replace(&mut line, Line { items: vec![item], ..Line::default() }));
            }
        } else {
            line.items.push(item);
        }
    }
    if !line.items.is_empty() {
        lines.push(line);
    }
    if style.is(P::FlexWrap, "wrap-reverse") {
        lines.reverse();
    }
    if is_reversed {
        lines.iter_mut().for_each(|line| line.items.reverse());
    }

    // 9.3.6 The sizes of the items along the lines.
    for line in &mut lines {
        resolve_lengths(&mut line.items, main_space);
        for item in &line.items {
            let new = &item.new;
            let [start, end] = main.sides();
            // As in the reference, the top border counts twice in columns.
            let end_border = if main == Axis::Width { end } else { start };
            let size = item.target
                - new.padding.get(start)
                - new.padding.get(end)
                - new.border.get(start)
                - new.border.get(end_border);
            main.size(new).set(subtract_margins(main, new, size));
        }
    }

    // 9.4.7 The sizes of the items across the lines.
    child_skip = skip.clone();
    let switch = |new: &BoxRef, space: f64, skip: &Skip, parent: &BoxRef, is_page_empty: bool| {
        let options = Options { is_page_empty, waiting: waiting.clone(), ..Options::default() };
        block_level_switch(context, new, space, skip.clone(), parent, options)
    };
    for item in lines.iter_mut().flat_map(|line| &mut line.items) {
        let child = &item.new;
        child.margin.0[TOP].set_if_auto(0.0);
        child.margin.0[BOTTOM].set_if_auto(0.0);
        let copy = copy(child);
        limit_level_width(&copy, (&parent).into());
        // The copy has the same style as the child.
        copy.style().set(main.property(), Value::Dim(main.size(child).get(), Unit::Px));
        let laid = switch(&copy, f64::NEG_INFINITY, &child_skip, &parent, is_page_empty);
        let new = laid.new.unwrap_or(copy);
        item.baseline = in_flow_baseline(&new, false).unwrap_or(0.0);
        if cross == Axis::Height {
            child.height.set(new.height.get());
            child.margin.0[BOTTOM].add(collapse(&laid.margins.borrow()));
        } else {
            child.width.set(new.width.get());
        }
        child_skip = None;
    }

    // 9.4.8 The sizes of the lines.
    let cross_size = cross.size(container).get();
    let is_single = lines.len() == 1;
    if is_single && !cross_size.is_nan() {
        lines[0].cross_size = cross_size;
    } else {
        for line in &mut lines {
            let (mut above, mut below) = (0.0_f64, 0.0_f64);
            let mut others: Option<f64> = None;
            for item in &line.items {
                let child = &item.new;
                let margins = [&child.margin.0[TOP], &child.margin.0[BOTTOM]];
                if is_row && child.get(P::AlignSelf).has("baseline") && margins.iter().all(|m| !m.is_auto()) {
                    let baseline = item.baseline - child.position_y.get();
                    above = above.max(baseline);
                    below = below.max(child.margin_height() - baseline);
                } else {
                    let size = add_margins(cross, child, cross.border_size(child));
                    others = Some(others.map_or(size, |other| other.max(size)));
                }
            }
            line.cross_size = (above + below).max(others.unwrap_or(0.0));
        }
    }
    if is_single {
        let (min, max) = cross.limits(container);
        let size = lines[0].cross_size.min(max.or(f64::INFINITY));
        lines[0].cross_size = size.max(min.or(f64::NEG_INFINITY));
    }

    // 9.4.9 Lines that fill the container.
    let align_content = alignment(style.get(P::AlignContent), "stretch");
    let sum_of = |lines: &[Line]| pysum(lines.iter().map(|line| line.cross_size));
    if align_content.has("stretch") {
        let whole = match cross {
            Axis::Height => container.height.get(),
            Axis::Width if container.is_kind(Kind::Flex) => container.width.or(available_cross),
            Axis::Width => f64::NAN,
        };
        let extra = whole - sum_of(&lines);
        if !extra.is_nan() && extra != 0.0 {
            let count = lines.len() as f64;
            lines.iter_mut().for_each(|line| line.cross_size += extra / count);
        }
    }

    // 9.4.11 Items that fill their lines.
    let align_items = alignment(style.get(P::AlignItems), "stretch");
    let align_self = |child: &BoxRef| {
        let align = alignment(child.get(P::AlignSelf), "stretch");
        if align.has("auto") { align_items.clone() } else { align }
    };
    for line in &lines {
        for child in line.items.iter().map(|item| &item.new) {
            let margins = cross.margins(child);
            if align_self(child).has("stretch")
                && child.is(cross.property(), "auto")
                && margins.iter().all(|margin| !margin.is_auto())
            {
                let [start, end] = cross.sides();
                let edges = margins[0].get()
                    + margins[1].get()
                    + child.padding.get(start)
                    + child.padding.get(end)
                    + child.border.get(start)
                    + child.border.get(end);
                cross.size(child).set(line.cross_size - edges);
            }
        }
    }

    // 9.5 The places of the items along the lines.
    let start = main.content_start(container);
    let mut justify = alignment(style.get(P::JustifyContent), "flex-start");
    if is_reversed && justify.has("flex-start") {
        justify = list([word("flex-end")]);
    }
    let is_rtl = !container.is_ltr() && main == Axis::Width;
    for line in &lines {
        let count = line.items.len() as f64;
        let news = || line.items.iter().map(|item| &item.new);
        let mut position = start;
        let mut free = news().fold(main.size(container).get(), |free, new| {
            subtract_margins(main, new, free - main.border_size(new))
        });
        let automatic: Vec<&Num> = news().flat_map(|new| main.margins(new)).filter(|m| m.is_auto()).collect();
        if !automatic.is_empty() {
            free /= automatic.len() as f64;
            automatic.iter().for_each(|margin| margin.set(free));
            free = 0.0;
        }
        if is_rtl {
            free = -free;
        }
        if is_any(&justify, &["end", "flex-end", "right"]) {
            position += free;
        } else if justify.has("center") {
            position += free / 2.0;
        } else if justify.has("space-around") {
            position += free / count / 2.0;
        } else if justify.has("space-evenly") {
            position += free / (count + 1.0);
        }
        for new in news() {
            main.position(new).set(position);
            if main == Axis::Width && justify.has("stretch") {
                new.width.add(free / count);
            }
            let size = main.margin_size(new);
            position += if is_rtl { -size } else { size };
            if justify.has("space-around") {
                position += free / count;
            } else if justify.has("space-between") {
                if count > 1.0 {
                    position += free / (count - 1.0);
                }
            } else if justify.has("space-evenly") {
                position += free / (count + 1.0);
            }
        }
    }

    // 9.6 The places of the items across the lines.
    if cross == Axis::Width {
        limit_level_width(container, containing.into());
    }
    let mut position = cross.content_start(container);
    for line in &mut lines {
        let mut lower = f64::NEG_INFINITY;
        for item in &line.items {
            let align = item.new.get(P::AlignSelf);
            let align = if align.has("auto") { align_items.clone() } else { align };
            if align.has("baseline") && main == Axis::Width {
                item.new.baseline.set(item.baseline - position);
                lower = lower.max(item.new.baseline.get());
            }
        }
        if lower == f64::NEG_INFINITY {
            lower = line.items.first().map_or(0.0, |item| item.baseline);
        }
        line.lower_baseline = lower;
        for new in line.items.iter().map(|item| &item.new) {
            align_across(new, cross, line, position, &align_self(new));
        }
        position += line.cross_size;
    }

    // 9.6.15 The size of the container across the lines.
    if cross.size(container).is_auto() {
        cross.size(container).set(sum_of(&lines));
    } else if lines.len() > 1 {
        let extra = cross.size(container).get() - sum_of(&lines);
        let count = lines.len() as f64;
        if extra > 0.0 {
            let own = if is_any(&align_content, &["flex-end", "end"]) {
                extra
            } else if align_content.has("center") {
                extra / 2.0
            } else if align_content.has("space-around") {
                extra / count / 2.0
            } else if align_content.has("space-evenly") {
                extra / (count + 1.0)
            } else {
                0.0
            };
            let mut shift = 0.0;
            for line in &lines {
                for item in &line.items {
                    let position = cross.position(&item.new);
                    position.set(position.get() + shift + own);
                }
                if align_content.has("space-between") {
                    shift += extra / (count - 1.0);
                } else if align_content.has("space-around") {
                    shift += extra / count;
                } else if align_content.has("space-evenly") {
                    shift += extra / (count + 1.0);
                }
            }
        }
    }

    // The items get their layout with these sizes.
    let others = children.into_iter().filter(|child| !child.is_flex_item.get()).collect();
    let new = container.copy_with_children(others);
    child_skip = skip;
    let mut resume_at = None;
    for item in lines.iter().flat_map(|line| &line.items) {
        let laid = switch(&item.new, bottom_space, &child_skip, &new, is_page_empty);
        match laid.new {
            None => resume_at = at(item.index, None),
            Some(child) => {
                is_page_empty = false;
                new.edit_children(|children| children.push(child));
                if laid.resume_at.is_some() {
                    // As in the reference, skipped items count twice.
                    resume_at = at(first + item.index, laid.resume_at);
                }
            }
        }
        if resume_at.is_some() {
            break;
        }
        child_skip = None;
    }
    if is_relative {
        let placeholders = waiting.absolute.borrow().clone();
        for placeholder in placeholders {
            absolute_layout(context, &placeholder, &new, &waiting.fixed, bottom_space, None);
        }
    }
    if main == Axis::Width {
        new.height.set_if_auto(sum_of(&lines));
    }
    if new.is_kind(Kind::InlineFlex) {
        new.baseline.set(if main == Axis::Width {
            lines.first().map_or(0.0, |line| line.lower_baseline)
        } else {
            new.children().first().and_then(|child| in_flow_baseline(child, false)).unwrap_or(0.0)
        });
    }
    context.finish_formatting_context(&new);
    Laid::new(new, resume_at)
}

/// Shares the space of a line between its items.
/// See <https://www.w3.org/TR/css-flexbox-1/#resolve-flexible-lengths>
fn resolve_lengths(items: &mut [Item], space: f64) {
    let grows = pysum(items.iter().map(|item| item.main_size)) < space;
    for item in items.iter_mut() {
        item.factor = item.new.get(if grows { P::FlexGrow } else { P::FlexShrink }).num();
        let is_limited =
            if grows { item.base_size > item.main_size } else { item.base_size < item.main_size };
        item.is_frozen = item.factor == 0.0 || is_limited;
        if item.is_frozen {
            item.target = item.main_size;
        }
    }
    let free_space =
        |items: &[Item]| items.iter().fold(space, |s, i| s - if i.is_frozen { i.target } else { i.base_size });
    let mut initial = free_space(items);
    while items.iter().any(|item| !item.is_frozen) {
        let mut remaining = free_space(items);
        let factors = items.iter().filter(|item| !item.is_frozen).fold(0.0, |sum, item| sum + item.factor);
        if factors < 1.0 {
            initial *= factors;
        }
        for size in [&mut initial, &mut remaining] {
            if *size == f64::INFINITY {
                *size = i64::MAX as f64;
            }
        }
        let magnitude = |size: f64| if size > 0.0 { size.log10().trunc() } else { f64::NEG_INFINITY };
        if magnitude(initial) < magnitude(remaining) {
            remaining = initial;
        }
        let part = |item: &Item| {
            if grows { item.new.get(P::FlexGrow).num() } else { item.base_size * item.new.get(P::FlexShrink).num() }
        };
        let parts = items.iter().filter(|item| !item.is_frozen).fold(0.0, |sum, item| sum + part(item));
        let mut total = 0.0;
        let mut violations = Vec::new();
        for item in items.iter_mut().filter(|item| !item.is_frozen) {
            item.target = item.base_size;
            if remaining != 0.0 && (grows || parts != 0.0) {
                item.target += remaining * (part(item) / parts);
            }
            let violation = if item.target < 0.0 { -item.target } else { 0.0 };
            if violation > 0.0 {
                item.target = 0.0;
            }
            total += violation;
            violations.push(violation);
        }
        let open = items.iter_mut().filter(|item| !item.is_frozen);
        for (item, violation) in open.zip(violations) {
            item.is_frozen = total == 0.0 || violation > 0.0;
        }
    }
}

/// 9.6.13 and 9.6.14: places an item in the height of its line.
fn align_across(new: &BoxRef, cross: Axis, line: &Line, position: f64, align: &Value) {
    let margins = cross.margins(new);
    let automatic = margins.iter().filter(|margin| margin.is_auto()).count();
    if automatic > 0 {
        let mut extra = subtract_margins(cross, new, line.cross_size - cross.border_size(new));
        if extra > 0.0 {
            extra /= automatic as f64;
            margins.iter().for_each(|margin| margin.set_if_auto(extra));
        } else {
            margins[0].set_if_auto(0.0);
            margins[1].set(extra);
        }
        return;
    }
    let place = cross.position(new);
    place.set(position);
    if is_any(align, &["end", "self-end", "flex-end"]) {
        place.add(line.cross_size - cross.margin_size(new));
    } else if align.has("center") {
        place.add((line.cross_size - cross.margin_size(new)) / 2.0);
    } else if align.has("baseline") {
        if cross == Axis::Height {
            place.add(line.lower_baseline - new.baseline.get());
        }
    } else if align.has("stretch") && new.is(cross.property(), "auto") {
        let mut edges = margins[0].get() + margins[1].get();
        if new.is(P::BoxSizing, "content-box") {
            let [start, end] = cross.sides();
            edges += new.border.get(start) + new.border.get(end) + new.padding.get(start) + new.padding.get(end);
        }
        new.style().set(cross.property(), Value::Dim(line.cross_size - edges, Unit::Px));
    }
}
