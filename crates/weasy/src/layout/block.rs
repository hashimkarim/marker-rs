//! Blocks, and where pages break between them.

use std::rc::Rc;

use super::float::{avoid_collisions, clearance, float_layout};
use super::inline::Lines;
use super::percent::{Containing, limit_width, resolve_insets, resolve_percentages};
use super::{Broken, Context, Laid, NextPage, Shared, Waiting, absolute, overflows, remove, replaced};
use crate::boxes::{
    BLOCK, BLOCK_LEVEL, BOTTOM, BoxRef, Kind, LEFT, PARENT, RIGHT, Skip, TABLE, TOP, at, first_of,
};
use crate::css::property::Property as P;
use crate::css::style::Style;
use crate::css::value::Value;

/// What a block has to know from the ones around it.
#[derive(Debug, Clone)]
pub struct Options {
    /// Whether nothing is on the page yet. Something must be put there then.
    pub is_page_empty: bool,
    pub waiting: Waiting,
    /// Margins before the block that collapse with its own.
    pub margins: Shared<f64>,
    /// Whether what does not fit is left out.
    pub discards: bool,
    pub max_lines: Option<i64>,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            is_page_empty: true,
            waiting: Waiting::default(),
            margins: Shared::default(),
            discards: false,
            max_lines: None,
        }
    }
}

pub fn block_level_layout(
    context: &Context,
    new: &BoxRef,
    bottom_space: f64,
    skip: Skip,
    containing: &BoxRef,
    mut options: Options,
) -> Laid {
    if !new.is_a(TABLE) {
        resolve_percentages(new, containing);
        new.margin.0[TOP].set_if_auto(0.0);
        new.margin.0[BOTTOM].set_if_auto(0.0);
        let is_after_break = context.current_page.get() > 1 && options.is_page_empty;
        if is_after_break && (containing.is_root.get() || !options.margins.borrow().is_empty()) {
            discard_margin(context, &new.style(), new);
        }
        let mut margins = options.margins.borrow().clone();
        margins.push(new.margin.top());
        let collapsed = collapse(&margins);
        let clearance = clearance(context, new, collapsed);
        new.clearance.set(clearance.unwrap_or(f64::NAN));
        if let Some(clearance) = clearance {
            let border_top = new.position_y.get() + collapsed + clearance;
            new.position_y.set(border_top - new.margin.top());
            options.margins = Shared::default();
        }
    }
    block_level_switch(context, new, bottom_space, skip, containing, options)
}

/// Margins after a break between pages may go away.
fn discard_margin(context: &Context, style: &Style, new: &BoxRef) {
    let margin_break = style.get(P::MarginBreak);
    if margin_break.is("discard") || margin_break.is("auto") && !context.is_break_forced.get() {
        new.margin.set(TOP, 0.0);
    }
}

pub fn block_level_switch(
    context: &Context,
    new: &BoxRef,
    bottom_space: f64,
    skip: Skip,
    containing: &BoxRef,
    options: Options,
) -> Laid {
    let Options { is_page_empty, waiting, .. } = &options;
    if new.is_a(TABLE) {
        super::table::table_layout(context, new, bottom_space, skip, containing, *is_page_empty, waiting)
    } else if new.is_a(BLOCK) {
        block_layout(context, new, bottom_space, skip, containing, options)
    } else if new.is_kind(Kind::BlockReplaced) {
        replaced::block_layout(context, new, containing)
    } else if new.is_kind(Kind::Flex) {
        super::flex::flex_layout(context, new, bottom_space, skip, containing, *is_page_empty, waiting)
    } else {
        super::grid::grid_layout(context, new, bottom_space, skip, containing, *is_page_empty, waiting)
    }
}

pub fn block_layout(
    context: &Context,
    new: &BoxRef,
    mut bottom_space: f64,
    skip: Skip,
    containing: &BoxRef,
    options: Options,
) -> Laid {
    if !new.is(P::ColumnWidth, "auto") || !new.is(P::ColumnCount, "auto") {
        let columns = |bottom_space| {
            super::column::columns_layout(context, new, bottom_space, skip.clone(), containing, &options)
        };
        let mut laid = columns(bottom_space);
        if laid.resume_at.is_none()
            && let Some(new) = &laid.new
        {
            let edges = new.margin.bottom() + new.padding.bottom() + new.border.bottom();
            if edges != 0.0 {
                remove_placeholders(context, std::slice::from_ref(new), &options.waiting);
                bottom_space += edges;
                laid = columns(bottom_space);
            }
        }
        laid.max_lines = None;
        return laid;
    }
    if new.is_table_wrapper.get() {
        super::table::set_wrapper_width(context, new, (containing.width.get(), containing.height.get()).into());
    }
    limit_level_width(new, containing.into());
    let laid = block_container_layout(context, new, bottom_space, skip, options);
    if let Some(new) = &laid.new
        && !new.is_column.get()
        && !new.is_flex_item.get()
        && (new.is_table_wrapper.get() || new.establishes_formatting_context())
    {
        let (x, y, _) = avoid_collisions(context, new, containing, false);
        new.translate(x - new.position_x.get(), y - new.position_y.get());
    }
    laid
}

pub fn limit_level_width(new: &BoxRef, containing: Containing) {
    limit_width(new, || set_level_width(new, containing));
}

/// See <https://www.w3.org/TR/CSS21/visudet.html#blockwidth>
pub fn set_level_width(new: &BoxRef, containing: Containing) {
    let whole = containing.width;
    let margin = |side: usize| &new.margin.0[side];
    let edges = new.padding.left() + new.padding.right() + new.border.left() + new.border.right();
    if !new.width.is_auto() {
        let mut total = edges + new.width.get();
        for side in [LEFT, RIGHT] {
            if !margin(side).is_auto() {
                total += margin(side).get();
            }
        }
        if total > whole {
            margin(LEFT).set_if_auto(0.0);
            margin(RIGHT).set_if_auto(0.0);
        }
        // Too much is given: only the direction tells which side counts.
        let is_complete = !margin(LEFT).is_auto() && !margin(RIGHT).is_auto();
        if is_complete && !containing.is_ltr && !new.is_column.get() {
            let rest = whole - edges - new.width.get() - margin(RIGHT).get() - margin(LEFT).get();
            new.position_x.add(rest);
        }
    } else {
        margin(LEFT).set_if_auto(0.0);
        margin(RIGHT).set_if_auto(0.0);
        new.width.set(whole - (edges + margin(LEFT).get() + margin(RIGHT).get()));
    }
    let rest = whole - edges - new.width.get();
    match (margin(LEFT).is_auto(), margin(RIGHT).is_auto()) {
        (true, true) => {
            margin(LEFT).set(rest / 2.0);
            margin(RIGHT).set(rest / 2.0);
        }
        (true, false) => margin(LEFT).set(rest - margin(RIGHT).get()),
        (false, true) => margin(RIGHT).set(rest - margin(LEFT).get()),
        (false, false) => {}
    }
}

pub fn relative_positioning(new: &BoxRef, containing: (f64, f64)) {
    if new.is(P::Position, "relative") {
        resolve_insets(new, containing);
        let inset = &new.inset.0;
        let (left, right) = (&inset[LEFT], &inset[RIGHT]);
        let x = if !left.is_auto() && (right.is_auto() || new.is_ltr()) { left.get() } else { -right.or(0.0) };
        let y = if inset[TOP].is_auto() { -inset[BOTTOM].or(0.0) } else { inset[TOP].get() };
        new.translate(x, y);
    }
    if new.is_kind(Kind::Inline) || new.is_line() {
        new.children().iter().for_each(|child| relative_positioning(child, containing));
    }
}

/// The state of a block while its children get their layout.
struct Flow<'a> {
    context: &'a Context<'a>,
    parent: &'a BoxRef,
    children: Vec<BoxRef>,
    waiting: Waiting,
    is_page_empty: bool,
    discards: bool,
    bottom_space: f64,
    /// Where the next child goes, without the margins that may collapse.
    position_y: f64,
    margins: Shared<f64>,
    skip: Skip,
    resume_at: Skip,
    next_page: NextPage,
    first_letter_style: Option<Style>,
    draws_bottom: bool,
    is_collapsing: bool,
    max_lines: Option<i64>,
    /// Footnotes that the last child added to the page.
    footnotes: Vec<BoxRef>,
}

/// What to do after a child.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    Continue,
    /// The rest goes to the next page.
    Stop,
    /// The whole block goes to the next page.
    Abort,
}

impl Flow<'_> {
    fn margin(&self) -> f64 {
        collapse(&self.margins.borrow())
    }

    fn remove(&self, boxes: &[BoxRef]) {
        remove_placeholders(self.context, boxes, &self.waiting);
    }

    /// Whether the page or the column has room for more.
    fn is_empty(&self) -> bool {
        self.is_page_empty && self.children.iter().all(BoxRef::is_placeholder)
    }

    fn out_of_flow(&mut self, index: usize, child: &BoxRef, broken: &mut Vec<(BoxRef, Broken)>) -> Next {
        let context = self.context;
        child.position_y.add(self.margin());
        if child.is_absolute() {
            let is_fixed = !child.is(P::Position, "absolute");
            let placeholder = child.clone().placeholder();
            placeholder.index.set(index);
            self.children.push(placeholder.clone());
            let list = if is_fixed { &self.waiting.fixed } else { &self.waiting.absolute };
            list.borrow_mut().push(placeholder);
        } else if child.is_floated() {
            let (new, resume_at) =
                float_layout(context, child, self.parent, &self.waiting, self.bottom_space, None);
            let bottom = new.position_y.get() + new.height.get();
            let fits = !context.overflows_page(self.bottom_space, bottom);
            if self.is_page_empty && self.children.is_empty() || fits || self.parent.is_monolithic() {
                new.index.set(index);
                self.children.push(new.clone());
                if resume_at.is_some() {
                    let (original, containing) = (child.clone(), self.parent.clone());
                    broken.push((new, Broken { original, containing, resume_at }));
                }
            } else {
                let page_break = page_break_between(last_in_flow(&self.children).as_ref(), Some(child));
                self.resume_at = at(index, None);
                if !self.children.is_empty()
                    && avoids_break(&page_break, context)
                    && let Some((children, resume_at)) = earlier_break(context, &self.children, &self.waiting)
                {
                    self.children = children;
                    self.resume_at = resume_at;
                }
                return Next::Stop;
            }
        } else if child.is_running() {
            context.add_running(child);
        }
        self.resume_at = None;
        Next::Continue
    }

    /// Breaks the page before a line.
    fn break_line(&mut self, line: &BoxRef, lines: &mut Lines, index: usize) -> Next {
        let number = |property| self.parent.get(property).as_int().unwrap_or(0);
        let over_orphans = self.children.len() as i64 - number(P::Orphans);
        let cancels = over_orphans < 0 && !self.is_page_empty;
        // How many more lines must go to the next page with this one.
        let mut needed = number(P::Widows) - 1;
        if !cancels {
            while needed > 0 && lines.next().is_some() {
                needed -= 1;
            }
        }
        self.remove(&line.children());
        if cancels || needed > over_orphans && !self.is_page_empty {
            return Next::Abort;
        }
        if needed != 0 && needed <= over_orphans {
            let moved = self.children.split_off(self.children.len() - needed as usize);
            moved.iter().for_each(|line| self.remove(&line.children()));
        }
        self.resume_at = at(index, self.skip.clone());
        Next::Stop
    }

    fn lines(&mut self, index: usize, child: &BoxRef) -> Next {
        let (context, parent) = (self.context, self.parent);
        let mut next = Next::Continue;
        self.resume_at = None;
        self.position_y += self.margin();
        let mut lines = Lines::new(
            context,
            child,
            self.position_y,
            self.bottom_space,
            self.skip.clone(),
            parent,
            &self.waiting,
            self.first_letter_style.clone(),
        );
        let mut draws_bottom = self.draws_bottom;
        'lines: while let Some((line, resume_at)) = lines.next() {
            self.resume_at = resume_at.clone();
            if let Some(max_lines) = &mut self.max_lines {
                if *max_lines == 0 {
                    if let Some(last) = self.children.last() {
                        *last.block_ellipsis.borrow_mut() = parent.get(P::BlockEllipsis);
                    }
                    break;
                }
                *max_lines -= 1;
            }
            *line.resume_at.borrow_mut() = resume_at.clone();
            let mut position_y = line.position_y.get() + line.height.get();
            draws_bottom |= resume_at.is_none();
            let edge = if draws_bottom { parent.border.bottom() + parent.padding.bottom() } else { 0.0 };
            let may_overflow = self.children.is_empty() && self.is_page_empty;
            if !may_overflow && context.overflows_page(self.bottom_space, position_y + edge) {
                next = self.break_line(&line, &mut lines, index);
                break;
            }
            if self.is_page_empty && context.overflows_page(self.bottom_space, position_y) {
                // The line is too high for a page: at least no margin comes
                // before it.
                position_y -= parent.margin.top();
                line.translate(0.0, -parent.margin.top());
                parent.margin.set(TOP, 0.0);
            }
            if !context.footnotes.borrow().is_empty() {
                for descendant in line.descendants(false) {
                    let Some(footnote) = descendant.footnote.borrow().clone() else { continue };
                    if !context.footnotes.borrow().contains(&footnote) {
                        continue;
                    }
                    let is_too_much = context.layout_footnote(&footnote);
                    self.footnotes.push(footnote.clone());
                    let is_too_much = is_too_much
                        || !context.reported_footnotes.borrow().is_empty()
                        || context.overflows_page(self.bottom_space, position_y + edge);
                    if !is_too_much {
                        continue;
                    }
                    context.report_footnote(&footnote);
                    // Something must be on each page.
                    if may_overflow {
                        continue;
                    }
                    if footnote.is(P::FootnotePolicy, "line") {
                        next = self.break_line(&line, &mut lines, index);
                        break 'lines;
                    } else if footnote.is(P::FootnotePolicy, "block") {
                        next = Next::Abort;
                        break 'lines;
                    }
                }
            }
            self.children.push(line);
            self.position_y = position_y;
            self.skip = resume_at;
        }
        if let Some(last) = self.children.last() {
            self.resume_at = at(index, last.resume_at.borrow().clone());
        }
        next
    }

    fn in_flow(&mut self, index: usize, child: &BoxRef) -> Next {
        let (context, parent) = (self.context, self.parent);
        self.resume_at = None;
        let last = last_in_flow(&self.children);
        let mut page_break: Rc<str> = "auto".into();
        if let Some(last) = &last {
            page_break = page_break_between(Some(last), Some(child));
            let name = page_name_between(last, child);
            if name.is_some_and(|name| !name.is_empty()) || forces_break(&page_break, context) {
                self.next_page = NextPage { kind: page_break, name: Some(child.page_values().0) };
                self.resume_at = at(index, None);
                return Next::Stop;
            }
        }
        if !parent.is_table_wrapper.get() {
            resolve_percentages(child, parent);
            if last.is_none() && self.is_collapsing {
                self.move_above_first(child);
            }
        } else if !self.margins.borrow().is_empty() {
            let margin = self.margin();
            child.position_y.add(margin);
            self.position_y += margin;
            self.margins = Shared::default();
        }
        let is_empty = self.is_empty();
        if child.first_letter_style.borrow().is_none() {
            *child.first_letter_style.borrow_mut() = self.first_letter_style.clone();
        }
        let layout = |flow: &Self, bottom_space: f64, max_lines: Option<i64>| {
            let options = Options {
                is_page_empty: is_empty,
                waiting: flow.waiting.clone(),
                margins: flow.margins.clone(),
                discards: flow.discards,
                max_lines,
            };
            block_level_layout(context, child, bottom_space, flow.skip.clone(), parent, options)
        };
        let mut laid = layout(self, self.bottom_space, self.max_lines);
        if let Some(new) = laid.new.clone() {
            if !new.is_a(BLOCK) && !new.is_a(TABLE) {
                self.margins.borrow_mut().push(new.margin.top());
                new.translate(0.0, self.margin() - new.margin.top());
            }
            let bottom = |new: &BoxRef| new.border_box_y() + new.border_height();
            if !laid.collapses_through {
                let can_break = !(is_empty || parent.is_monolithic());
                let content_bottom = new.content_box_y() + new.height.get();
                if can_break && context.overflows_page(self.bottom_space, content_bottom) {
                    self.remove(&[new]);
                    laid.new = None;
                } else if can_break && context.overflows_page(self.bottom_space, bottom(&new)) {
                    // The next layout leaves more space at the bottom.
                    self.remove(&[new.clone()]);
                    let space = self.bottom_space + (new.padding.bottom() + new.border.bottom());
                    laid = layout(self, space, laid.max_lines);
                    if let Some(new) = &laid.new {
                        self.position_y = bottom(new);
                    }
                } else {
                    self.position_y = bottom(&new);
                }
            }
            self.margins = laid.margins.clone();
            if let Some(new) = &laid.new {
                self.margins.borrow_mut().push(new.margin.bottom());
                if new.clearance.or(0.0) != 0.0 {
                    self.position_y = bottom(new);
                }
            }
        } else {
            self.margins = self.margins.clone();
        }
        self.next_page = laid.next_page;
        let old_max_lines = std::mem::replace(&mut self.max_lines, laid.max_lines);
        let Some(new) = laid.new else {
            self.keep_max_lines(old_max_lines);
            return self.break_before(index, &page_break);
        };
        new.index.set(index);
        self.children.push(new);
        self.skip = None;
        let mut next = Next::Continue;
        if laid.resume_at.is_some() {
            self.resume_at = at(index, laid.resume_at);
            next = Next::Stop;
        }
        if self.keep_max_lines(old_max_lines) && self.max_lines.is_some_and(|lines| lines <= 0) {
            next = Next::Stop;
            self.end_with_ellipsis(child);
        }
        next
    }

    /// The new number of lines only counts if there were both.
    fn keep_max_lines(&mut self, old: Option<i64>) -> bool {
        let counts = old.is_some() && self.max_lines.is_some();
        if !counts {
            self.max_lines = old;
        }
        counts
    }

    fn end_with_ellipsis(&self, child: &BoxRef) {
        if self.parent.children().last() == Some(child) {
            return;
        }
        let mut last = self.children.last().cloned();
        while let Some(new) = last {
            if new.is_line() {
                *new.block_ellipsis.borrow_mut() = self.parent.get(P::BlockEllipsis);
                break;
            }
            last = if new.is_a(PARENT) { new.children().last().cloned() } else { None };
        }
    }

    /// The margin of the first child moves what is before it.
    fn move_above_first(&mut self, child: &BoxRef) {
        let old = self.margin();
        let mut margin_top = child.margin.0[TOP].or(0.0);
        if !child.margin.0[TOP].is_auto() && self.context.current_page.get() > 1 && self.is_page_empty {
            let margin_break = self.parent.get(P::MarginBreak);
            if margin_break.is("discard") || margin_break.is("auto") && !self.context.is_break_forced.get() {
                margin_top = 0.0;
            }
        }
        let mut margins = self.margins.borrow().clone();
        margins.push(margin_top);
        let new = collapse(&margins);
        let difference = new - old;
        self.children.iter().for_each(|child| child.translate(0.0, difference));
        if clearance(self.context, child, new).is_some() {
            self.children.iter().for_each(|child| child.translate(0.0, -difference));
            self.parent.position_y.add(self.margin() - self.parent.margin.top());
            self.margins = Shared::default();
            self.position_y = self.parent.content_box_y();
        }
    }

    /// Nothing of a child fits: finds a break before it.
    fn break_before(&mut self, index: usize, page_break: &str) -> Next {
        self.skip = None;
        if avoids_break(page_break, self.context) {
            if let Some((children, resume_at)) = earlier_break(self.context, &self.children, &self.waiting) {
                self.children = children;
                self.resume_at = resume_at;
                return Next::Stop;
            }
            if !self.is_page_empty {
                // The parent may find a break.
                return Next::Abort;
            }
        }
        if self.children.iter().all(|child| child.is_absolute()) {
            // For example markers of lists, that stay with their text.
            self.remove(&self.children);
            self.children.clear();
        }
        if self.children.is_empty() {
            return Next::Abort;
        }
        self.resume_at = at(index, None);
        Next::Stop
    }
}

pub fn block_container_layout(
    context: &Context,
    parent: &BoxRef,
    mut bottom_space: f64,
    skip: Skip,
    options: Options,
) -> Laid {
    let Options { is_page_empty, mut waiting, margins, mut discards, mut max_lines } = options;
    let has_context = parent.establishes_formatting_context();
    if has_context {
        context.start_formatting_context();
    }
    let is_start = skip.is_none();
    parent.remove_decoration(!is_start, false);
    let discards_rest = parent.is(P::Continue, "discard");
    discards |= discards_rest;
    let draws_bottom = discards || parent.is(P::BoxDecorationBreak, "clone");
    let edges = parent.padding.bottom() + parent.border.bottom() + parent.margin.bottom();
    if draws_bottom {
        bottom_space += edges;
    }
    margins.borrow_mut().push(parent.margin.top());
    let own_margins = margins.clone();
    let is_collapsing = !(parent.border.top() != 0.0
        || parent.padding.top() != 0.0
        || parent.is_flex_item.get()
        || parent.is_grid_item.get()
        || has_context
        || parent.is_root.get());
    let (margins, position_y) = if is_collapsing {
        (margins, parent.position_y.get())
    } else {
        parent.position_y.add(collapse(&margins.borrow()) - parent.margin.top());
        (Shared::default(), parent.content_box_y())
    };
    let position_x = parent.content_box_x();
    let is_relative = parent.is(P::Position, "relative");
    if is_relative {
        waiting.absolute = Shared::default();
    }
    if let Some(lines) = parent.get(P::MaxLines).as_int() {
        max_lines = Some(max_lines.filter(|max| *max != 0).map_or(lines, |max| max.min(lines)));
    }
    let (first, skip) = first_of(&skip);
    let first_letter_style = if is_start { parent.first_letter_style.borrow().clone() } else { None };
    let mut flow = Flow {
        context,
        parent,
        children: Vec::new(),
        waiting,
        is_page_empty,
        discards,
        bottom_space,
        position_y,
        margins,
        skip,
        resume_at: None,
        next_page: NextPage::any(None),
        first_letter_style,
        draws_bottom,
        is_collapsing,
        max_lines,
        footnotes: Vec::new(),
    };
    let mut broken = Vec::new();
    let children = parent.children();
    let rest = children.get(first..).unwrap_or_default();
    let mut is_stopped = false;
    for (index, child) in rest.iter().enumerate() {
        let index = first + index;
        child.position_x.set(position_x);
        child.position_y.set(flow.position_y);
        flow.footnotes.clear();
        let next = if !child.is_in_flow() {
            flow.out_of_flow(index, child, &mut broken)
        } else if child.is_line() {
            let next = flow.lines(index, child);
            flow.draws_bottom |= flow.resume_at.is_none();
            flow.margins = Shared::default();
            next
        } else {
            let next = flow.in_flow(index, child);
            flow.skip = None;
            next
        };
        match next {
            Next::Continue => {}
            Next::Abort => {
                flow.remove(rest);
                flow.footnotes.iter().for_each(|footnote| context.unlayout_footnote(footnote));
                return Laid::cancelled(Some(child.page_values().0), flow.max_lines);
            }
            Next::Stop => {
                let bottom = parent.position_y.get() + parent.height.get();
                if !parent.height.is_auto() && overflows(bottom, flow.position_y) {
                    // The rest would be below the box, but still on the page.
                    flow.resume_at = None;
                }
                flow.margins = Shared::default();
                is_stopped = true;
                break;
            }
        }
    }
    let mut resume_at = if is_stopped { flow.resume_at.take() } else { None };
    let is_fragmented = resume_at.is_some();
    if discards_rest {
        resume_at = None;
    }
    if is_fragmented && avoids_break(parent.get(P::BreakInside).text(), context) && !is_page_empty {
        flow.remove(&flow.children);
        flow.remove(rest);
        return Laid::cancelled(None, flow.max_lines);
    }
    for (new, broken) in broken {
        context.break_out_of_flow(new, broken);
    }
    if is_collapsing {
        parent.position_y.add(collapse(&own_margins.borrow()) - parent.margin.top());
    }
    let mut collapses_through = false;
    if last_in_flow(&flow.children).is_none() {
        let margin = flow.margin();
        let edges = [&parent.min_height, &parent.border.0[TOP], &parent.padding.0[TOP]];
        let edges = edges.into_iter().chain([&parent.border.0[BOTTOM], &parent.padding.0[BOTTOM]]);
        if parent.height.or(0.0) == 0.0
            && clearance(context, parent, margin).is_none()
            && edges.into_iter().all(|edge| edge.get() == 0.0)
        {
            collapses_through = true;
        } else {
            flow.position_y += margin;
            flow.margins = Shared::default();
        }
    } else if !parent.height.is_auto() {
        flow.margins = Shared::default();
    }
    if parent.border.bottom() != 0.0
        || parent.padding.bottom() != 0.0
        || parent.establishes_formatting_context()
        || parent.is_root.get()
        || parent.is_table_wrapper.get()
    {
        flow.position_y += flow.margin();
        flow.margins = Shared::default();
    }
    if is_fragmented && let Some(last) = flow.children.last().filter(|last| last.is_line()) {
        *last.block_ellipsis.borrow_mut() = parent.get(P::BlockEllipsis);
    }
    let Flow { children, waiting, bottom_space, mut position_y, margins, mut next_page, max_lines, .. } = flow;
    let draws_bottom = flow.draws_bottom;
    let new = parent.copy_with_children(children);
    new.remove_decoration(!is_start, is_fragmented && !discards);
    if new.height.is_auto() {
        if context.has_shapes() && !new.is(P::Overflow, "visible") {
            let bottoms = context.shapes().into_iter().map(|shape| shape.position_y.get() + shape.margin_height());
            position_y = bottoms.fold(f64::NEG_INFINITY, f64::max).max(position_y);
        }
        new.height.set(position_y - new.content_box_y());
    }
    if is_relative {
        let placeholders = waiting.absolute.borrow().clone();
        for placeholder in placeholders {
            absolute::absolute_layout(context, &placeholder, &new, &waiting.fixed, bottom_space, None);
        }
    }
    let size = (new.width.get(), new.height.get());
    new.children().iter().for_each(|child| relative_positioning(child, size));
    if new.establishes_formatting_context() {
        context.finish_formatting_context(&new);
    }
    if discards || !is_fragmented {
        // The floats may have changed the height.
        let height = least(new.height.get(), new.max_height.get());
        new.height.set(if new.min_height.get() > height { new.min_height.get() } else { height });
    } else if bottom_space > f64::NEG_INFINITY && !new.is_column.get() {
        // The box goes down to the end of the page.
        let edge_heights = new.margin_height() - new.height.get();
        let height = context.page_bottom.get() - bottom_space - new.position_y.get() - edge_heights;
        if height > new.height.get() {
            new.height.set(height);
            if draws_bottom {
                new.height.add(edges_at_bottom(parent));
            }
        }
    }
    if next_page.name.is_none() {
        next_page.name = Some(new.page_values().1);
    }
    Laid { new: Some(new), resume_at, next_page, margins, collapses_through, max_lines }
}

fn edges_at_bottom(new: &BoxRef) -> f64 {
    new.padding.bottom() + new.border.bottom() + new.margin.bottom()
}

/// `min(a, b)` of Python: the first one if they do not compare.
fn least(a: f64, b: f64) -> f64 {
    if b < a { b } else { a }
}

/// See <https://www.w3.org/TR/CSS21/box.html#collapsing-margins>
pub fn collapse(margins: &[f64]) -> f64 {
    let most = margins.iter().copied().filter(|m| *m >= 0.0).fold(0.0, f64::max);
    let least = margins.iter().copied().filter(|m| *m <= 0.0).fold(0.0, f64::min);
    most + least
}

/// The value of `break-before` and `break-after` that counts between two
/// boxes, with those of their first and last children.
/// See <https://drafts.csswg.org/css-break-3/#possible-breaks>
pub fn page_break_between(before: Option<&BoxRef>, after: Option<&BoxRef>) -> Rc<str> {
    let is_parallel =
        |b: &BoxRef| b.is_a(BLOCK_LEVEL) || b.is_kind(Kind::RowGroup) || b.is_kind(Kind::Row);
    let values = |first: Option<&BoxRef>, property, child: fn(&[BoxRef]) -> Option<&BoxRef>| {
        let mut values: Vec<Value> = Vec::new();
        let mut current = first.cloned();
        while let Some(new) = current.filter(is_parallel) {
            values.push(new.get(property));
            current = child(&new.children()).cloned();
        }
        values
    };
    let mut all = values(before, P::BreakAfter, |children| children.last());
    all.reverse();
    all.extend(values(after, P::BreakBefore, |children| children.first()));
    let mut result = "auto".to_owned();
    for value in &all {
        let value = value.text();
        let counts = match value {
            "left" | "right" | "recto" | "verso" => true,
            "page" => matches!(&*result, "auto" | "avoid" | "avoid-page" | "avoid-column"),
            "column" => matches!(&*result, "auto" | "avoid" | "avoid-page" | "avoid-column"),
            "avoid" | "avoid-page" | "avoid-column" => result == "auto",
            _ => false,
        };
        if counts {
            result = value.to_owned();
        }
    }
    result.into()
}

/// The name of the page after a break between boxes of different pages.
pub fn page_name_between(before: &BoxRef, after: &BoxRef) -> Option<Rc<str>> {
    let name = after.page_values().0;
    (before.page_values().1 != name).then_some(name)
}

/// Finds a break between or in children that are on the page already.
pub fn earlier_break(context: &Context, children: &[BoxRef], waiting: &Waiting) -> Option<(Vec<BoxRef>, Skip)> {
    if let Some(first) = children.first().filter(|first| first.is_line()) {
        let number = |property| first.get(property).as_int().unwrap_or(0);
        let index = children.len() as i64 - number(P::Widows);
        if index < number(P::Orphans) {
            return None;
        }
        let (kept, moved) = children.split_at(index as usize);
        let resume_at = kept.last().map(|last| at(0, last.resume_at.borrow().clone())).unwrap_or_default();
        remove_placeholders(context, moved, waiting);
        return Some((kept.to_vec(), resume_at));
    }
    let mut next_in_flow: Option<&BoxRef> = None;
    for (index, child) in children.iter().enumerate().rev() {
        if child.is_kind(Kind::RowGroup) && (child.is_header.get() || child.is_footer.get()) || child.is_column.get() {
            continue;
        }
        if !child.is_in_flow() {
            continue;
        }
        if let Some(next) = next_in_flow
            && !avoids_break(&page_break_between(Some(child), Some(next)), context)
        {
            let (kept, moved) = children.split_at(index + 1);
            let resume_at = at(moved[0].index.get(), None);
            remove_placeholders(context, moved, waiting);
            return Some((kept.to_vec(), resume_at));
        }
        next_in_flow = Some(child);
        let can_break = child.is_a(BLOCK) || child.is_a(TABLE) || child.is_kind(Kind::RowGroup);
        if avoids_break(child.get(P::BreakInside).text(), context) || !can_break {
            continue;
        }
        if let Some((grandchildren, resume_at)) = earlier_break(context, &child.children(), waiting) {
            let new = child.copy_with_children(grandchildren);
            let resume_at = at(new.index.get(), resume_at);
            let mut kept = children[..index].to_vec();
            kept.push(new);
            if child.is_kind(Kind::RowGroup) {
                // The footer stays at the end of the table.
                kept.extend(children[index..].iter().filter(|c| c.is_footer.get()).cloned());
            }
            remove_placeholders(context, &children[index + 1..], waiting);
            return Some((kept, resume_at));
        }
    }
    None
}

pub fn last_in_flow(children: &[BoxRef]) -> Option<BoxRef> {
    children.iter().rev().find(|child| child.is_in_flow()).cloned()
}

/// Forgets what boxes that go to another page left to do on this one.
pub fn remove_placeholders(context: &Context, boxes: &[BoxRef], waiting: &Waiting) {
    for unwanted in boxes {
        if unwanted.is_a(PARENT) {
            remove_placeholders(context, &unwanted.children(), waiting);
        }
        let position = unwanted.get(P::Position);
        if position.is("absolute") {
            remove(&mut waiting.absolute.borrow_mut(), unwanted);
        } else if position.is("fixed") {
            remove(&mut waiting.fixed.borrow_mut(), unwanted);
        }
        if let Some(footnote) = &*unwanted.footnote.borrow() {
            context.unlayout_footnote(footnote);
        }
        context.broken_out_of_flow.borrow_mut().retain(|(new, _)| new != unwanted);
    }
}

pub fn avoids_break(page_break: &str, context: &Context) -> bool {
    matches!(page_break, "avoid" | "avoid-page") || page_break == "avoid-column" && context.is_in_column.get()
}

pub fn forces_break(page_break: &str, context: &Context) -> bool {
    matches!(page_break, "page" | "left" | "right" | "recto" | "verso")
        || page_break == "column" && context.is_in_column.get()
}
