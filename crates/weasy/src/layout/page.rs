//! Pages, and the boxes in their margins.
//! See <https://drafts.csswg.org/css-page-3/>

use std::cell::OnceCell;
use std::rc::Rc;

use super::absolute::{absolute_box_layout, absolute_layout};
use super::block::{Options, block_container_layout, block_level_layout};
use super::float::float_layout;
use super::percent::{limit_height, limit_width, resolve_percentages};
use super::preferred::{Extent, content_width};
use super::{Broken, Context, NextPage, Shared, Waiting};
use crate::boxes::build::{PageContent, State, create_anonymous_boxes};
use crate::boxes::whitespace::{process_text_transform, process_whitespace};
use crate::boxes::{AUTO, BOTTOM, BoxRef, Kind, LEFT, RIGHT, Skip, TOP};
use crate::css::property::Property as P;
use crate::css::style::{PageType, Style};
use crate::css::value::{Value, list, word};

/// How a page starts, and what may need another layout of it.
#[derive(Debug, Clone)]
pub struct Start {
    pub resume_at: Skip,
    pub next_page: NextPage,
    pub is_right: bool,
    pub state: State,
    pub remake: Remake,
}

#[derive(Debug, Clone, Default)]
pub struct Remake {
    pub is_content_changed: bool,
    pub wants_pages: bool,
    /// Anchors that come first on this page.
    anchors: Vec<Rc<str>>,
    /// Content with counters that comes first on this page.
    lookups: Vec<usize>,
}

/// The size of a box along one side of the page.
struct Oriented<'a> {
    context: &'a Context<'a>,
    new: &'a BoxRef,
    is_vertical: bool,
    /// The width or the height, or `auto`.
    inner: f64,
    margins: [f64; 2],
    edges: f64,
    min: OnceCell<f64>,
    max: OnceCell<f64>,
}

impl<'a> Oriented<'a> {
    fn new(context: &'a Context, new: &'a BoxRef, is_vertical: bool) -> Oriented<'a> {
        let [start, end] = if is_vertical { [TOP, BOTTOM] } else { [LEFT, RIGHT] };
        Oriented {
            context,
            new,
            is_vertical,
            inner: if is_vertical { new.height.get() } else { new.width.get() },
            margins: [new.margin.get(start), new.margin.get(end)],
            edges: new.padding.get(start) + new.padding.get(end) + new.border.get(start) + new.border.get(end),
            min: OnceCell::new(),
            max: OnceCell::new(),
        }
    }

    fn finish(&self) {
        let (size, sides) =
            if self.is_vertical { (&self.new.height, [TOP, BOTTOM]) } else { (&self.new.width, [LEFT, RIGHT]) };
        size.set(self.inner);
        sides.into_iter().zip(self.margins).for_each(|(side, margin)| self.new.margin.set(side, margin));
    }

    fn min(&self) -> f64 {
        let find = || if self.is_vertical { 0.0 } else { content_width(self.context, self.new, Extent::Min, false) };
        *self.min.get_or_init(find)
    }

    fn max(&self) -> f64 {
        let find = || if self.is_vertical { 1e6 } else { content_width(self.context, self.new, Extent::Max, false) };
        *self.max.get_or_init(find)
    }

    fn around(&self) -> f64 {
        self.edges + self.margins[0] + self.margins[1]
    }

    fn outer(&self) -> f64 {
        self.around() + self.inner
    }

    fn set_outer(&mut self, outer: f64) {
        self.inner = self.min().max(outer - self.around()).min(self.max());
    }

    fn outer_min(&self) -> f64 {
        self.around() + if self.inner.is_nan() { self.min() } else { self.inner }
    }

    fn outer_max(&self) -> f64 {
        self.around() + if self.inner.is_nan() { self.max() } else { self.inner }
    }

    fn reset_margins(&mut self) {
        self.margins.iter_mut().filter(|margin| margin.is_nan()).for_each(|margin| *margin = 0.0);
    }
}

/// The side of margin boxes that does not depend on others.
fn set_fixed_size(context: &Context, new: &BoxRef, outer: f64, is_vertical: bool, is_first: bool) {
    let mut size = Oriented::new(context, new, is_vertical);
    let known = [size.margins[0], size.margins[1], size.inner].into_iter().filter(|v| !v.is_nan());
    if size.edges + pyext::pysum(known) > outer {
        size.reset_margins();
        if size.inner.is_nan() {
            size.inner = 0.0;
        }
    }
    if size.margins.iter().all(|margin| !margin.is_nan()) && !size.inner.is_nan() {
        size.margins[usize::from(!is_first)] = AUTO;
    }
    let [start, end] = size.margins;
    match (start.is_nan(), end.is_nan(), size.inner.is_nan()) {
        (false, false, true) => size.inner = outer - size.edges - start - end,
        (true, false, false) => size.margins[0] = outer - size.edges - end - size.inner,
        (false, true, false) => size.margins[1] = outer - size.edges - start - size.inner,
        _ => {}
    }
    if size.inner.is_nan() {
        size.reset_margins();
        size.inner = outer - size.edges - size.margins[0] - size.margins[1];
    }
    if size.margins.iter().all(|margin| margin.is_nan()) {
        size.margins = [(outer - size.edges - size.inner) / 2.0; 2];
    }
    size.finish();
}

/// The part of the space that goes to a box, by its and all factors.
fn share(space: f64, factor: f64, other: f64) -> f64 {
    let sum = factor + other;
    space * factor / if sum == 0.0 { 1.0 } else { sum }
}

/// The side that three boxes share.
/// See <https://drafts.csswg.org/css-page-3/#margin-dimension>
fn set_variable_sizes(context: &Context, boxes: [(&BoxRef, bool); 3], is_vertical: bool, available: f64) {
    let [mut a, mut b, mut c] = boxes.map(|(new, _)| Oriented::new(context, new, is_vertical));
    [&mut a, &mut b, &mut c].into_iter().for_each(Oriented::reset_margins);
    if !boxes[1].1 {
        match (a.inner.is_nan(), c.inner.is_nan()) {
            (true, true) => {
                let (outer_max, outer_min) = (a.outer_max() + c.outer_max(), a.outer_min() + c.outer_min());
                let (bases, factors, space);
                if available > outer_max {
                    space = available - a.outer_max() - c.outer_max();
                    factors = [a.outer_max(), c.outer_max()];
                    bases = [a.max(), c.max()];
                } else {
                    space = available - a.outer_min() - c.outer_min();
                    bases = [a.min(), c.min()];
                    factors = if available > outer_min { [a.max() - a.min(), c.max() - c.min()] } else { bases };
                }
                a.set_outer(bases[0] + share(space, factors[0], factors[1]));
                c.set_outer(bases[1] + share(space, factors[1], factors[0]));
            }
            (true, false) => a.set_outer(available - c.outer()),
            (false, true) => c.set_outer(available - a.outer()),
            (false, false) => {}
        }
    } else {
        if b.inner.is_nan() {
            let others_max = 2.0 * a.outer_max().max(c.outer_max());
            let (base, space, factor, other);
            if available > b.outer_max() + others_max {
                space = available - b.outer_max() - others_max;
                (base, factor, other) = (b.max(), b.outer_max(), others_max);
            } else {
                let others_min = 2.0 * a.outer_min().max(c.outer_min());
                space = available - b.outer_min() - others_min;
                base = b.min();
                (factor, other) = if available > b.outer_min() + others_min {
                    (b.max() - b.min(), others_max - others_min)
                } else {
                    (b.min(), others_min)
                };
            }
            b.set_outer(base + share(space, factor, other));
        }
        for side in [&mut a, &mut c] {
            if side.inner.is_nan() {
                side.set_outer((available - b.outer()) / 2.0);
            }
        }
    }
    [a, b, c].iter().for_each(Oriented::finish);
}

/// Pages count themselves, and nothing changes the number of pages.
fn set_page_counters(style: &Style, is_page: bool) {
    let mut is_touched = false;
    for property in [P::CounterSet, P::CounterReset, P::CounterIncrement] {
        let value = style.get(property);
        is_touched |= value.items().iter().any(|pair| pair.at(0).is("page"));
        style.set(property, list(value.items().iter().filter(|pair| !pair.at(0).is("pages")).cloned()));
    }
    if is_page && !is_touched {
        let increments = style.get(P::CounterIncrement);
        let page = list([word("page"), Value::Int(1)]);
        style.set(P::CounterIncrement, list([page].into_iter().chain(increments.items().iter().cloned())));
    }
}

/// Texts and boxes that pages show in their margins.
struct Margins<'a> {
    context: &'a Context<'a>,
    page: &'a BoxRef,
}

impl Margins<'_> {
    fn find<T: Clone>(&self, all: &super::ByPage<T>, name: &str, keyword: &str) -> Option<T> {
        let all = all.borrow();
        let pages = all.get(name)?;
        let current = self.context.current_page.get();
        if let Some(values) = pages.get(&current) {
            match keyword {
                "first" => return values.first().cloned(),
                "last" => return values.last().cloned(),
                "first-except" => return None,
                _ => {
                    // Whether the first element of the page sets it.
                    let mut element = Some(self.page.clone());
                    while let Some(new) = element {
                        if new.get(P::StringSet).items().iter().any(|set| set.at(0).is(name)) {
                            return values.first().cloned();
                        }
                        element = new.children().first().cloned();
                    }
                }
            }
        }
        pages.range(..current).next_back().and_then(|(_, values)| values.last().cloned())
    }
}

impl PageContent for Margins<'_> {
    fn string(&self, name: &str, keyword: &str) -> Option<String> {
        self.find(&self.context.strings, name, keyword)
    }

    fn element(&self, name: &str, keyword: &str) -> Option<BoxRef> {
        self.find(&self.context.running_elements, name, keyword)
    }
}

/// A margin box, and whether it is there. Others only have a style.
fn margin_box(
    context: &Context,
    page: &BoxRef,
    page_type: &PageType,
    state: &State,
    name: &str,
    size: (f64, f64),
) -> (BoxRef, bool) {
    let style = context.document.styles.borrow_mut().page_style(page_type, Some(name));
    let style = style.unwrap_or_else(|| Style::anonymous(&page.style()));
    set_page_counters(&style, false);
    let mut new = BoxRef::margin_box(name, style.clone());
    let is_generated = !style.get(P::Content).is_any(&["normal", "inhibit", "none"]);
    if is_generated {
        let mut state = state.clone();
        state.scopes.push(Vec::new());
        state.update(&style);
        let content = Margins { context, page };
        let State { quote_depth, counters, .. } = &mut state;
        new.set_children(context.document.content(&style, &new, quote_depth, counters, Some(&content)));
        process_whitespace(&new, false);
        process_text_transform(&new);
        new = create_anonymous_boxes(new);
    }
    resolve_percentages(&new, size);
    if !is_generated {
        new.width.set(0.0);
        new.height.set(0.0);
        for side in [TOP, RIGHT, BOTTOM, LEFT] {
            [&new.margin, &new.padding, &new.border].into_iter().for_each(|sides| sides.set(side, 0.0));
        }
    }
    (new, is_generated)
}

/// See <https://drafts.csswg.org/css-page-3/#margin-box-dimensions>
pub fn margin_boxes(context: &Context, page: &BoxRef, state: &State) -> Vec<BoxRef> {
    let Some(page_type) = page.page_type.clone() else { return Vec::new() };
    let [top, right, bottom, left] = [TOP, RIGHT, BOTTOM, LEFT].map(|side| page.margin.get(side));
    let (width, height) = (page.border_width(), page.border_height());
    let (end_x, end_y) = (left + width, top + height);
    let make = |name: &str, size: (f64, f64)| margin_box(context, page, &page_type, state, name, size);
    let mut generated = Vec::new();
    for (prefix, is_vertical, size, x, y) in [
        ("top", false, (width, top), left, 0.0),
        ("bottom", false, (width, bottom), left, end_y),
        ("left", true, (left, height), 0.0, top),
        ("right", true, (right, height), end_x, top),
    ] {
        let suffixes = if is_vertical { ["top", "middle", "bottom"] } else { ["left", "center", "right"] };
        let (fixed, variable) = if is_vertical { size } else { (size.1, size.0) };
        let boxes = suffixes.map(|suffix| make(&format!("@{prefix}-{suffix}"), size));
        if boxes.iter().all(|(_, is_generated)| !is_generated) {
            continue;
        }
        let [a, b, c] = &boxes;
        set_variable_sizes(context, [a, b, c].map(|(new, is_generated)| (new, *is_generated)), is_vertical, variable);
        for ((new, is_generated), offset) in boxes.into_iter().zip([0.0, 0.5, 1.0]) {
            if !is_generated {
                continue;
            }
            new.position_x.set(x);
            new.position_y.set(y);
            if is_vertical {
                new.position_y.add(offset * (variable - new.margin_height()));
            } else {
                new.position_x.add(offset * (variable - new.margin_width()));
            }
            set_fixed_size(context, &new, fixed, !is_vertical, matches!(prefix, "top" | "left"));
            generated.push(new);
        }
    }
    for (name, width, height, x, y) in [
        ("@top-left-corner", left, top, 0.0, 0.0),
        ("@top-right-corner", right, top, end_x, 0.0),
        ("@bottom-left-corner", left, bottom, 0.0, end_y),
        ("@bottom-right-corner", right, bottom, end_x, end_y),
    ] {
        let (new, is_generated) = make(name, (width, height));
        if is_generated {
            new.position_x.set(x);
            new.position_y.set(y);
            set_fixed_size(context, &new, height, true, name.contains("top"));
            set_fixed_size(context, &new, width, false, name.contains("left"));
            generated.push(new);
        }
    }
    generated.iter().map(|new| margin_box_content(context, new)).collect()
}

/// Lays out all placeholders, also those that this adds.
fn layout_all(context: &Context, waiting: &Shared<BoxRef>, containing: &BoxRef) {
    let mut index = 0;
    loop {
        let Some(placeholder) = waiting.borrow().get(index).cloned() else { break };
        absolute_layout(context, &placeholder, containing, waiting, 0.0, None);
        index += 1;
    }
}

fn margin_box_content(context: &Context, new: &BoxRef) -> BoxRef {
    let positioned: Shared<BoxRef> = Shared::default();
    let waiting = Waiting { absolute: positioned.clone(), fixed: positioned.clone() };
    let options = Options { waiting, ..Options::default() };
    let laid = block_container_layout(context, new, f64::NEG_INFINITY, None, options);
    let new = laid.new.unwrap_or_else(|| new.clone());
    layout_all(context, &positioned, &new);
    let vertical_align = new.get(P::VerticalAlign);
    let children = new.children();
    if let (Some(first), Some(last)) = (children.first(), children.last())
        && vertical_align.is_any(&["middle", "bottom"])
    {
        let bottom = last.position_y.get() + last.margin_height();
        let rest = new.height.get() - (bottom - first.position_y.get());
        let offset = if vertical_align.is("middle") { rest / 2.0 } else { rest };
        children.iter().for_each(|child| child.translate(0.0, offset));
    }
    new
}

fn set_page_size(context: &Context, page: &BoxRef, is_vertical: bool, whole: f64) {
    let mut size = Oriented::new(context, page, is_vertical);
    let rest = whole - size.edges;
    let [start, end] = size.margins;
    if size.inner.is_nan() {
        size.reset_margins();
        size.inner = rest - size.margins[0] - size.margins[1];
    } else {
        match (start.is_nan(), end.is_nan()) {
            (true, true) => size.margins = [(rest - size.inner) / 2.0; 2],
            (true, false) => size.margins[0] = rest - size.inner - end,
            (false, true) => size.margins[1] = rest - size.inner - start,
            (false, false) => {}
        }
    }
    size.finish();
}

fn make_page(
    context: &Context,
    root: &BoxRef,
    page_type: PageType,
    resume_at: Skip,
    index: usize,
    state: &mut State,
) -> (BoxRef, Skip, NextPage) {
    let document = context.document;
    let page_style = |part: Option<&str>| document.styles.borrow_mut().page_style(&page_type, part);
    let style = page_style(None).unwrap_or_else(|| Style::anonymous(&root.style()));
    style.set(P::Overflow, root.viewport_overflow.borrow().clone());
    let page = BoxRef::page(page_type.clone(), style.clone());
    let size = page.get(P::Size);
    let (width, height) = (size.at(0).num(), size.at(1).num());
    resolve_percentages(&page, (width, height));
    page.position_x.set(0.0);
    page.position_y.set(0.0);
    limit_width(&page, || set_page_size(context, &page, false, width));
    limit_height(&page, || set_page_size(context, &page, true, height));
    root.position_x.set(page.content_box_x());
    root.position_y.set(page.content_box_y());
    context.page_bottom.set(root.position_y.get() + page.height.get());

    let area_style = page_style(Some("@footnote")).unwrap_or_else(|| Style::anonymous(&style));
    let area = BoxRef::new(Kind::FootnoteArea, &"".into(), area_style, None, Vec::new());
    resolve_percentages(&area, &page);
    area.position_x.set(page.content_box_x());
    area.position_y.set(context.page_bottom.get());

    let start = resume_at.clone();
    let root = if page_type.is_blank { root.copy_with_children(Vec::new()) } else { root.clone() };
    context.start_formatting_context();
    context.current_page.set(index + 1);
    context.page_footnotes.borrow_mut().clear();
    *context.footnote_area.borrow_mut() = Some(area.clone());
    *context.page.borrow_mut() = Some(page.clone());
    let reported = context.reported_footnotes.take();
    for (i, footnote) in reported.iter().enumerate() {
        context.footnotes.borrow_mut().push(footnote.clone());
        if context.layout_footnote(footnote) && i != 0 {
            context.report_footnote(footnote);
            *context.reported_footnotes.borrow_mut() = reported[i..].to_vec();
            break;
        }
    }

    // Absolute and fixed boxes refer to the page now.
    let positioned: Shared<BoxRef> = Shared::default();
    let waiting = Waiting { absolute: positioned.clone(), fixed: positioned.clone() };
    let mut children = Vec::new();
    for (_, Broken { original, containing, resume_at }) in context.broken_out_of_flow.take() {
        original.position_y.set(root.content_box_y());
        let (new, resume_at) = if original.is_floated() {
            float_layout(context, &original, &containing, &waiting, 0.0, resume_at)
        } else {
            absolute_box_layout(context, &original, &containing, &positioned, 0.0, resume_at)
        };
        children.push(new.clone());
        if resume_at.is_some() {
            context.break_out_of_flow(new, Broken { original, containing, resume_at });
        }
    }
    let options = Options { waiting: waiting.clone(), ..Options::default() };
    let laid = block_level_layout(context, &root, 0.0, resume_at, &page, options);
    let root = laid.new.unwrap_or(root);
    let (mut resume_at, mut next_page) = (laid.resume_at, laid.next_page);
    children.extend(root.children().iter().cloned());
    root.set_children(children);

    let area = create_anonymous_boxes(area.deep_copy());
    let options = Options { waiting, ..Options::default() };
    let laid = block_level_layout(context, &area, f64::NEG_INFINITY, None, &page, options);
    let area = laid.new.unwrap_or(area);
    area.translate(0.0, -area.margin_height());
    let originals: Vec<BoxRef> =
        positioned.borrow().iter().filter_map(|p| p.as_placeholder().map(|p| p.original.clone())).collect();
    *page.fixed_boxes.borrow_mut() = originals.into_iter().filter(|new| new.is(P::Position, "fixed")).collect();
    layout_all(context, &positioned, &page);
    context.finish_formatting_context(&root);
    page.set_children(vec![root, area]);

    set_page_counters(&style, true);
    state.update(&style);
    update_targets(context, &page, index, state);
    if page_type.is_blank {
        resume_at = start;
        next_page = context.starts.borrow()[index].next_page.clone();
    }
    (page, resume_at, next_page)
}

/// Tells content that refers to this page its number.
fn update_targets(context: &Context, page: &BoxRef, index: usize, state: &State) {
    let mut starts = context.starts.borrow_mut();
    let document = context.document;
    let earlier = || starts[..index].iter().map(|start| &start.remake);
    let mut anchors: Vec<Rc<str>> = earlier().flat_map(|remake| remake.anchors.clone()).collect();
    let mut lookups: Vec<usize> = earlier().flat_map(|remake| remake.lookups.clone()).collect();
    let page_counters = Rc::new(state.counters.clone());
    for child in page.descendants(true) {
        if let Some(anchor) = child.get(P::Anchor).as_word().filter(|a| !a.is_empty())
            && !anchors.iter().any(|a| &**a == anchor)
        {
            starts[index].remake.anchors.push(anchor.into());
            anchors.push(anchor.into());
            set_target_page(context, anchor, &page_counters, index, &mut starts);
        }
        if child.missing_link.get() == 0 {
            continue;
        }
        let mut targets = document.targets.borrow_mut();
        let known = targets.lookups.iter().position(|lookup| {
            lookup.source.0.address() == child.missing_link.get() && lookup.source.1.is_children()
        });
        let Some(number) = known else { continue };
        let lookup = &mut targets.lookups[number];
        let mut is_changed = false;
        let is_first = !lookups.contains(&number);
        if is_first {
            starts[index].remake.lookups.push(number);
            lookups.push(number);
            lookup.page = Some(index);
        }
        if std::mem::take(&mut lookup.is_pending) {
            lookup.page_counters = page_counters.clone();
            is_changed = true;
        }
        if !lookup.missing.is_empty() {
            if lookup.missing.iter().any(|name| &**name == "pages") {
                starts[index].remake.wants_pages = true;
            }
            if is_first && lookup.page_counters != page_counters {
                lookup.page_counters = page_counters.clone();
                is_changed |= lookup.missing.iter().any(|name| page_counters.contains_key(name));
            }
        }
        let wanting: Vec<Rc<str>> = lookup
            .missing_in_targets
            .iter()
            .filter(|(_, missing)| missing.iter().any(|name| &**name == "pages"))
            .map(|(anchor, _)| anchor.clone())
            .collect();
        let source = lookup.source.clone();
        for anchor in wanting.iter().filter(|anchor| anchors.contains(anchor)) {
            if let Some(target) = targets.anchors.get(anchor) {
                starts[target.page].remake.wants_pages = true;
            }
        }
        drop(targets);
        if is_changed {
            starts[index].remake.is_content_changed = true;
            document.make_again(&source, Some(&page_counters));
        }
    }
}

/// Keeps the page of an anchor, and changes what shows its counters.
fn set_target_page(
    context: &Context,
    anchor: &str,
    page_counters: &Rc<crate::boxes::Counters>,
    index: usize,
    starts: &mut [Start],
) {
    let document = context.document;
    let mut again = Vec::new();
    {
        let mut targets = document.targets.borrow_mut();
        let Some(target) = targets.anchors.get_mut(anchor).filter(|target| target.target.is_some()) else { return };
        target.page = index;
        if target.page_counters == *page_counters {
            return;
        }
        target.page_counters = page_counters.clone();
        for lookup in targets.lookups.iter_mut().filter(|lookup| lookup.source.1.is_children()) {
            let Some(missing) = lookup.missing_in_targets.get(anchor) else { continue };
            let Some(page) = lookup.page.filter(|page| *page < starts.len()) else {
                lookup.is_pending = true;
                continue;
            };
            if missing.iter().any(|name| page_counters.contains_key(name)) {
                starts[page].remake.is_content_changed = true;
                again.push((lookup.source.clone(), lookup.page_counters.clone()));
            }
        }
    }
    for (source, counters) in again {
        document.make_again(&source, Some(&counters));
    }
}

/// The name of the last page, and how many pages have it.
pub type Group = (Option<Rc<str>>, usize);

fn remake_page(context: &Context, root: &BoxRef, index: usize, group: &mut Group) -> (BoxRef, Skip) {
    let start = context.starts.borrow()[index].clone();
    let mut state = start.state;
    let side = match &*start.next_page.kind {
        "left" => Some(false),
        "right" => Some(true),
        "recto" => Some(root.is_ltr()),
        "verso" => Some(!root.is_ltr()),
        _ => None,
    };
    let has_only_footnotes = !context.reported_footnotes.borrow().is_empty() && start.resume_at.is_none();
    let is_blank = side.is_some_and(|side| side != start.is_right) || has_only_footnotes;
    let name = if is_blank { Some("".into()) } else { start.next_page.name.clone() };
    if group.0 != name {
        *group = (name.clone(), 0);
    }
    let page_type = PageType {
        is_right: start.is_right,
        is_blank,
        name: name.unwrap_or_default(),
        index,
        group_index: group.1,
    };
    group.1 += 1;
    let has_name = start.next_page.name.as_ref().is_some_and(|name| !name.is_empty());
    context.is_break_forced.set(&*start.next_page.kind != "any" || has_name);
    let (page, resume_at, next_page) = make_page(context, root, page_type, start.resume_at, index, &mut state);
    let is_right = !start.is_right;
    let mut starts = context.starts.borrow_mut();
    let is_same = starts.get(index + 1).is_some_and(|next| {
        next.resume_at == resume_at && next.next_page == next_page && next.is_right == is_right && next.state == state
    });
    if !is_same {
        // The next page needs another layout, unless this is the last one.
        let remake = Remake { is_content_changed: resume_at.is_some(), ..Remake::default() };
        let next = Start { resume_at: resume_at.clone(), next_page, is_right, state, remake };
        match starts.get_mut(index + 1) {
            Some(old) => *old = next,
            None => starts.push(next),
        }
    }
    (page, resume_at)
}

/// Lays out the pages that changed since the last time.
pub fn make_all_pages(context: &Context, root: &BoxRef, pages: &[BoxRef]) -> Vec<BoxRef> {
    let mut new_pages = Vec::new();
    let mut group: Group = (Some("".into()), 0);
    loop {
        let index = new_pages.len();
        let needs_layout = {
            let remake = &mut context.starts.borrow_mut()[index].remake;
            let needs_layout = pages.is_empty() || remake.is_content_changed || remake.wants_pages;
            if needs_layout {
                *remake = Remake::default();
            }
            needs_layout
        };
        let resume_at;
        let mut has_footnotes = false;
        if needs_layout {
            let page;
            (page, resume_at) = remake_page(context, root, index, &mut group);
            has_footnotes = !context.reported_footnotes.borrow().is_empty();
            new_pages.push(page);
        } else {
            resume_at = context.starts.borrow()[index + 1].resume_at.clone();
            new_pages.push(pages[index].clone());
        }
        if resume_at.is_none() && !has_footnotes {
            context.starts.borrow_mut().truncate(index + 2);
            context.broken_out_of_flow.borrow_mut().clear();
            context.reported_footnotes.borrow_mut().clear();
            return new_pages;
        }
    }
}
