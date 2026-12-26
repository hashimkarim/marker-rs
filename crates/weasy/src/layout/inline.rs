//! Lines, and the inline boxes in them.

use std::rc::Rc;

use super::absolute::absolute_layout;
use super::block::{Options, block_container_layout};
use super::float::{avoid_collisions, float_layout};
use super::leader::fill_leader;
use super::percent::{limit_width, percentage, resolve_percentages};
use super::preferred::{shrink_to_fit, smallest_first_line, trailing_whitespace};
use super::{Broken, Context, Shared, Waiting, replaced, table};
use crate::boxes::whitespace::process_text_transform;
use crate::boxes::{ATOMIC_INLINE, BoxRef, Kind, LEFT, PARENT, REPLACED, RIGHT, Skip, TABLE, TOP, at, first_of};
use crate::css::property::Property as P;
use crate::css::style::Style;
use crate::css::value::word;
use crate::text::character_ratio;
use crate::text::layout::{can_break, split_first_line};

pub const COLLAPSING: [&str; 3] = ["normal", "nowrap", "pre-line"];

/// The lines of a line box that was not split yet, one at a time.
pub struct Lines<'a> {
    context: &'a Context<'a>,
    line: &'a BoxRef,
    position_y: f64,
    bottom_space: f64,
    skip: Skip,
    containing: &'a BoxRef,
    waiting: Waiting,
    first_letter_style: Option<Style>,
    is_done: bool,
}

impl<'a> Lines<'a> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        context: &'a Context<'a>,
        line: &'a BoxRef,
        position_y: f64,
        bottom_space: f64,
        skip: Skip,
        containing: &'a BoxRef,
        waiting: &Waiting,
        first_letter_style: Option<Style>,
    ) -> Lines<'a> {
        resolve_percentages(line, containing);
        let indent = line.get(P::TextIndent);
        line.text_indent.set(if skip.is_none() { percentage(&indent, containing.width.get()) } else { 0.0 });
        let waiting = waiting.clone();
        let is_done = false;
        Lines { context, line, position_y, bottom_space, skip, containing, waiting, first_letter_style, is_done }
    }

    /// The next line, and where the one after it starts.
    pub fn next(&mut self) -> Option<(BoxRef, Skip)> {
        if self.is_done {
            return None;
        }
        self.is_done = true;
        let (line, resume_at) = self.layout()?;
        fill_leader(self.context, &line, self.containing);
        self.position_y = line.position_y.get() + line.height.get();
        self.is_done = resume_at.is_none();
        self.skip = resume_at.clone();
        self.line.text_indent.set(0.0);
        self.first_letter_style = None;
        Some((line, resume_at))
    }

    fn layout(&self) -> Option<(BoxRef, Skip)> {
        let Lines { context, line: original, containing, .. } = self;
        let skip = skip_whitespace(original, &self.skip)?;
        let skip = split_first_letter(original, skip, self.first_letter_style.as_ref());
        original.position_y.set(self.position_y);
        if context.has_shapes() {
            original.width.set(smallest_first_line(context, original, &skip));
            original.height.set(context.strut(&original.style()).0);
        } else {
            original.width.set(0.0);
            original.height.set(0.0);
        }
        let (mut x, mut y, mut available_width) = avoid_collisions(context, original, containing, false);
        let mut candidate_height = original.height.get();
        // Another attempt starts from the floats of now.
        let shapes: Shared<BoxRef> = Rc::new(context.shapes().into());
        let is_rtl = !containing.is_ltr();
        let (line, resume_at, split) = loop {
            let (original_x, original_y, original_width) = (x, y, original.width.get());
            original.position_x.set(x);
            original.position_y.set(y);
            let max_x = x + available_width;
            let mut line_state = LineState { bottom_space: self.bottom_space, ..LineState::default() };
            let waiting = Waiting::default();
            let start = x + original.text_indent.get();
            let split = line_state.split_box(context, original, start, max_x, &skip, containing, &waiting);
            let (line, resume_at) = (split.new.clone(), split.resume_at.clone());
            original.width.set(line.width.get());
            original.height.set(line.height.get());
            let state = (line_state, waiting);
            if is_phantom(&line) && !split.preserves_break {
                line.height.set(0.0);
                break (line, resume_at, state);
            }
            remove_last_whitespace(context, &line);
            let (_, _, new_width) = avoid_collisions(context, original, containing, false);
            let is_last = resume_at.is_none() || split.preserves_break;
            let mut offset = align(context, &line, new_width, is_last);
            if is_rtl {
                offset = -offset - line.width.get();
            }
            let (bottom, top) = line_verticality(&line);
            line.baseline.set(-top);
            line.position_y.set(top);
            line.height.set(bottom - top);
            line.margin.set(TOP, 0.0);
            line.margin.set(crate::boxes::BOTTOM, 0.0);
            line.translate(offset, y - top);
            // The sums above may be a bit off.
            line.position_y.set(y);
            if line.height.get() <= candidate_height {
                break (line, resume_at, state);
            }
            candidate_height = line.height.get();
            let new_shapes = context.excluded_shapes.replace(shapes.clone());
            (x, y, available_width) = avoid_collisions(context, &line, containing, false);
            let is_same = if is_rtl {
                (x + line.width.get(), y) == (original_x + original_width, original_y)
            } else {
                (x, y) == (original_x, original_y)
            };
            if is_same {
                *context.excluded_shapes.borrow_mut() = new_shapes;
                break (line, resume_at, state);
            }
        };
        let (state, waiting) = split;
        self.waiting.absolute.borrow_mut().extend(waiting.absolute.take());
        self.waiting.fixed.borrow_mut().extend(waiting.fixed.take());
        for placeholder in &state.placeholders {
            if placeholder.style().specified(P::Display).has("inline") {
                placeholder.translate(0.0, y - placeholder.position_y.get());
            } else {
                // Blocks would start at the next line.
                placeholder.translate(
                    line.position_x.get() - placeholder.position_x.get(),
                    y + line.height.get() - placeholder.position_y.get(),
                );
            }
        }
        let bottom = line.position_y.get() + line.height.get();
        for original in &state.waiting_floats {
            original.position_y.set(bottom);
            let (new, resume_at) = float_layout(context, original, containing, &self.waiting, self.bottom_space, None);
            line.edit_children(|children| children.push(new.clone()));
            if resume_at.is_some() {
                let (original, containing) = (original.clone(), (*containing).clone());
                context.break_out_of_flow(new, Broken { original, containing, resume_at });
            }
        }
        Some((line, resume_at))
    }
}

/// Goes past white space at the start of a line. `None` if nothing is left.
pub fn skip_whitespace(original: &BoxRef, skip: &Skip) -> Option<Skip> {
    let (mut index, inner) = first_of(skip);
    if original.is_text() {
        let text = original.text();
        if index == text.len() {
            return None;
        }
        if original.is_any(P::WhiteSpace, &COLLAPSING) {
            index += text.as_bytes()[index..].iter().take_while(|byte| **byte == b' ').count();
        }
        return Some(if index > 0 { at(index, None) } else { None });
    }
    if original.is_line() || original.is_kind(Kind::Inline) {
        let children = original.children();
        if index == 0 && children.is_empty() {
            return Some(None);
        }
        let mut result = skip_whitespace(children.get(index)?, &inner);
        while result.is_none() {
            index += 1;
            result = skip_whitespace(children.get(index)?, &None);
        }
        let inner = result.flatten();
        return Some(if index > 0 || inner.is_some() { at(index, inner) } else { None });
    }
    Some(None)
}

fn remove_last_whitespace(context: &Context, line: &BoxRef) {
    let mut ancestors = Vec::new();
    let mut last = line.clone();
    while last.is_line() || last.is_kind(Kind::Inline) {
        let Some(child) = last.children().last().cloned() else { return };
        ancestors.push(std::mem::replace(&mut last, child));
    }
    if !(last.is_text() && last.is_any(P::WhiteSpace, &COLLAPSING)) {
        return;
    }
    let text = last.text();
    let stripped = text.trim_end_matches(' ');
    let width = last.width.get();
    let space_width;
    if stripped.is_empty() {
        space_width = width;
        last.width.set(0.0);
        last.set_text("");
        // Lines from right to left end at the left.
        if !line.is_ltr() {
            line.move_by(-space_width, 0.0, true);
        }
    } else {
        if stripped.len() == text.len() {
            return;
        }
        last.set_text(stripped);
        let Some(new) = split_text(context, &last, None, 0, true).new else { return };
        space_width = width - new.width.get();
        last.width.set(new.width.get());
        if new.shaped.borrow().direction % 2 == 1 {
            last.position_x.add(-space_width);
            ancestors.iter().for_each(|ancestor| ancestor.position_x.add(-space_width));
        }
    }
    ancestors.iter().for_each(|ancestor| ancestor.width.add(-space_width));
}

/// Puts the first letter in a box of its own, if it has a style.
pub fn split_first_letter(parent: &BoxRef, mut skip: Skip, style: Option<&Style>) -> Skip {
    let (Some(style), Some(child)) = (style, parent.children().first().cloned()) else { return skip };
    // An absolute first letter could not stay in its line.
    style.set(P::Position, word("static"));
    if child.is_a(PARENT) {
        let (index, inner) = first_of(&skip);
        let inner = split_first_letter(&child, inner, Some(style));
        return if skip.is_some() { at(index, inner) } else { None };
    }
    if !child.is_text() {
        return skip;
    }
    let tag: Rc<str> = format!("{}::first-letter", parent.tag).into();
    let make = |kind, style: &Style, children| BoxRef::new(kind, &tag, style.clone(), parent.element, children);
    let letter_style = Style::anonymous(style);
    if child.tag.ends_with("::first-letter") {
        let letter = make(Kind::Inline, &letter_style, vec![child]);
        parent.edit_children(|children| children[0] = letter);
        return skip;
    }
    let text = child.text();
    if text.is_empty() {
        return skip;
    }
    let mut rest = &*text;
    let (_, inner) = first_of(&skip);
    if inner.is_some() {
        // As in the reference, the number of bytes counts characters.
        let start = text.char_indices().nth(first_of(&inner).0);
        rest = start.map_or("", |(start, _)| &text[start..]);
        skip = None;
    }
    let mut length = 0;
    let mut is_found = false;
    for character in rest.chars() {
        if !matches!(pyext::category(character), "Ps" | "Pe" | "Pi" | "Pf" | "Po") {
            if is_found {
                break;
            }
            is_found = true;
        }
        length += character.len_utf8();
    }
    let (letter, rest) = rest.split_at(length);
    child.set_text(rest);
    if letter.trim_start_matches('\n').is_empty() {
        return skip;
    }
    let new = make(Kind::Text, &letter_style, Vec::new());
    new.set_text(letter);
    let letter = if style.is(P::Float, "none") {
        make(Kind::Inline, style, vec![new.clone()])
    } else {
        make(Kind::Block, style, vec![make(Kind::Line, &letter_style, vec![new.clone()])])
    };
    parent.edit_children(|children| children.insert(0, letter));
    process_text_transform(&new);
    skip
}

pub fn set_inline_block_width(context: &Context, new: &BoxRef, containing: &BoxRef) {
    limit_width(new, || {
        let margins = new.margin.left() + new.margin.right();
        let borders = margins + new.border.left() + new.border.right();
        let edges = borders + new.padding.left() + new.padding.right();
        if new.width.is_auto() {
            new.width.set(shrink_to_fit(context, new, containing.width.get() - edges));
        }
    });
}

fn inline_block_layout(
    context: &Context,
    new: &BoxRef,
    position_x: f64,
    skip: &Skip,
    containing: &BoxRef,
    waiting: &Waiting,
) -> BoxRef {
    resolve_percentages(new, containing);
    new.margin.0.iter().for_each(|margin| margin.set_if_auto(0.0));
    set_inline_block_width(context, new, containing);
    new.position_x.set(position_x);
    new.position_y.set(0.0);
    let options = Options { waiting: waiting.clone(), ..Options::default() };
    let laid = block_container_layout(context, new, f64::NEG_INFINITY, skip.clone(), options);
    let new = laid.new.unwrap_or_else(|| new.clone());
    new.baseline.set(inline_block_baseline(&new));
    new
}

fn inline_block_baseline(new: &BoxRef) -> f64 {
    if new.is_table_wrapper.get() {
        for child in new.children().iter().filter(|child| child.is_a(TABLE)) {
            let first_row = child.children().first().and_then(|group| group.children().first().cloned());
            if let Some(row) = first_row {
                return row.baseline.get();
            }
        }
    } else if new.is(P::Overflow, "visible")
        && let Some(baseline) = table::in_flow_baseline(new, true).filter(|baseline| *baseline != 0.0)
    {
        return baseline;
    }
    new.position_y.get() + new.margin_height()
}

/// What decides whether a line can break before or after a box.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Edge {
    None,
    Letter(char),
    /// Anything can break here, or nothing can.
    Break(bool),
}

/// Images and the like are to lines as Chinese characters are.
const IDEOGRAPH: Edge = Edge::Letter('\u{2e80}');

/// A box, or the part of it that fits in a line.
struct Part<T = Option<BoxRef>> {
    new: T,
    resume_at: Skip,
    preserves_break: bool,
    first: Edge,
    last: Edge,
    /// The widths of floats on the left and on the right.
    float_widths: [f64; 2],
}

/// What the boxes in a line share.
#[derive(Default)]
struct LineState {
    bottom_space: f64,
    placeholders: Vec<BoxRef>,
    /// Floats that have no room beside the line.
    waiting_floats: Vec<BoxRef>,
    children: Vec<BoxRef>,
}

/// The place among the children, the new child and the original one.
type Split = (usize, BoxRef, BoxRef);

impl LineState {
    #[allow(clippy::too_many_arguments)]
    fn split_level(
        &mut self,
        context: &Context,
        new: &BoxRef,
        position_x: f64,
        max_x: f64,
        skip: &Skip,
        containing: &BoxRef,
        waiting: &Waiting,
    ) -> Part {
        resolve_percentages(new, containing);
        if new.is_text() {
            new.position_x.set(position_x);
            let (skip, _) = first_of(skip);
            let split = split_text(context, new, Some(max_x - position_x), skip, self.children.is_empty());
            let text = new.text();
            let shown = split.resume_at.map_or(&*text, |end| &text[..end]);
            let edge = |character: Option<char>| character.map_or(Edge::None, Edge::Letter);
            return Part {
                new: split.new,
                resume_at: split.resume_at.and_then(|end| at(end, None)),
                preserves_break: split.preserves_break,
                first: edge(text.chars().next()),
                last: edge(shown.chars().next_back()),
                float_widths: [0.0; 2],
            };
        }
        if new.is_kind(Kind::Inline) {
            new.margin.0[LEFT].set_if_auto(0.0);
            new.margin.0[RIGHT].set_if_auto(0.0);
            let split = self.split_box(context, new, position_x, max_x, skip, containing, waiting);
            return Part {
                new: Some(split.new),
                resume_at: split.resume_at,
                preserves_break: split.preserves_break,
                first: split.first,
                last: split.last,
                float_widths: split.float_widths,
            };
        }
        let mut resume_at = None;
        let new = if new.is_a(REPLACED) {
            let new = new.copy();
            replaced::inline_layout(&new, containing.into());
            new.baseline.set(new.margin_height());
            new.position_x.set(position_x);
            new
        } else if new.is_a(ATOMIC_INLINE) {
            if new.is_table_wrapper.get() {
                let size = (containing.width.get(), containing.height.get());
                table::set_wrapper_width(context, new, size.into());
            }
            let new = inline_block_layout(context, new, position_x, skip, containing, waiting);
            new.position_x.set(position_x);
            new
        } else {
            new.position_x.set(position_x);
            new.position_y.set(0.0);
            new.margin.0.iter().for_each(|margin| margin.set_if_auto(0.0));
            let skip = skip.clone();
            let laid = if new.is_kind(Kind::InlineFlex) {
                super::flex::flex_layout(context, new, f64::NEG_INFINITY, skip, containing, false, waiting)
            } else {
                super::grid::grid_layout(context, new, f64::NEG_INFINITY, skip, containing, false, waiting)
            };
            resume_at = laid.resume_at;
            laid.new.unwrap_or_else(|| new.clone())
        };
        Part {
            new: Some(new),
            resume_at,
            preserves_break: false,
            first: IDEOGRAPH,
            last: IDEOGRAPH,
            float_widths: [0.0; 2],
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn split_box(
        &mut self,
        context: &Context,
        parent: &BoxRef,
        mut position_x: f64,
        mut max_x: f64,
        skip: &Skip,
        containing: &BoxRef,
        waiting: &Waiting,
    ) -> Part<BoxRef> {
        // Widths that were measured before may be a bit off.
        max_x *= 1.0 + 1e-9;
        let is_start = skip.is_none();
        let is_line = parent.is_line();
        let is_ltr = parent.is_ltr();
        let start_x = position_x;
        let spacing = |side| parent.padding.get(side) + parent.margin.get(side) + parent.border.get(side);
        let left_spacing = spacing(LEFT);
        let mut children: Vec<Split> = Vec::new();
        let mut pending: Vec<Split> = Vec::new();
        let mut preserves_break = false;
        let (mut first, mut last) = (Edge::None, Edge::None);
        let mut float_widths = [0.0; 2];
        let mut after_floats = 0;
        let is_relative = parent.is(P::Position, "relative");
        let own_waiting = if is_relative {
            Waiting { absolute: Shared::default(), fixed: waiting.fixed.clone() }
        } else {
            waiting.clone()
        };
        let waiting = &own_waiting;
        let (start, mut inner) = first_of(skip);
        let originals = parent.children();
        let mut resume_at = None;
        for (index, child) in originals.iter().enumerate().skip(start) {
            child.position_y.set(parent.position_y.get());
            if !child.is_in_flow() {
                self.out_of_flow(
                    context,
                    parent,
                    containing,
                    index,
                    child,
                    &children,
                    &mut pending,
                    waiting,
                    &mut float_widths,
                    max_x,
                    position_x,
                );
                if child.is_floated() {
                    after_floats = index + 1;
                    if !self.waiting_floats.contains(child) {
                        max_x -= child.margin_width();
                    }
                }
                continue;
            }
            let mut available = max_x;
            let floats = std::mem::take(&mut self.waiting_floats);
            let mut part = self.split_level(context, child, position_x, available, &inner, containing, waiting);
            let end_spacing = if is_ltr { spacing(RIGHT) } else { left_spacing };
            max_x -= part.float_widths[usize::from(is_ltr)];
            if index + 1 == originals.len() && end_spacing != 0.0 && part.resume_at.is_none() {
                available -= end_spacing;
                part = self.split_level(context, child, position_x, available, &inner, containing, waiting);
            }
            let child_floats = std::mem::replace(&mut self.waiting_floats, floats);
            inner = None;
            preserves_break |= part.preserves_break;
            let previous = match last {
                Edge::Break(true) => Some(' '),
                Edge::Break(false) => Some('\u{a0}'),
                _ if parent.is_any(P::WhiteSpace, &["pre", "nowrap"]) => None,
                Edge::Letter(letter) => Some(letter),
                Edge::None => None,
            };
            let breaks_before = match (previous, part.first) {
                (None, _) | (_, Edge::None) => false,
                (_, Edge::Break(can_break)) => can_break,
                (Some(previous), Edge::Letter(next)) => {
                    can_break(&String::from_iter([previous, next]), language(child).as_deref().unwrap_or(""))
                }
            };
            if breaks_before {
                children.append(&mut pending);
            }
            if first == Edge::None {
                first = part.first;
            }
            last = if child.has_trailing_space.get() { Edge::Break(true) } else { part.last };
            if let Some(new) = part.new {
                if is_line {
                    self.children.push(new.clone());
                }
                let ends_with_space =
                    new.is_text() && new.text().chars().next_back().is_some_and(|c| pyext::category(c) == "Zs");
                let new_x = new.position_x.get() + new.margin_width();
                if new_x > max_x && !ends_with_space {
                    let broken = self.break_pending(context, parent, skip, waiting, &mut children, &pending);
                    if broken.is_some() {
                        resume_at = broken;
                        pending.clear();
                        break;
                    }
                }
                position_x = new_x;
                pending.push((index, new, child.clone()));
            }
            self.waiting_floats.extend(child_floats);
            if part.resume_at.is_some() {
                resume_at = at(index, part.resume_at);
                break;
            }
        }
        children.append(&mut pending);

        if !is_ltr && children.len() > 1 {
            // The first box is the last one from the left.
            let in_flow: Vec<&BoxRef> = children.iter().map(|(_, new, _)| new).filter(|c| c.is_in_flow()).collect();
            position_x = in_flow.first().map_or(position_x, |first| first.position_x.get());
            for child in in_flow.into_iter().rev() {
                child.move_by(position_x - child.position_x.get(), 0.0, true);
                position_x += child.margin_width();
            }
        }
        let is_end = resume_at.is_none();
        let new = parent.copy_with_children(children.into_iter().map(|(_, new, _)| new).collect());
        new.remove_decoration(!is_start, !is_end);
        if is_line {
            let children = new.children();
            let mut in_flow = children.iter().filter(|child| child.is_in_flow());
            let last = if is_ltr { in_flow.next_back() } else { in_flow.next() };
            let width = |last: &BoxRef| last.position_x.get() + last.margin_width() - new.position_x.get();
            new.width.set(last.map_or(0.0, width));
        } else {
            new.position_x.set(start_x);
            let has_left_edge = if is_ltr { is_start } else { is_end };
            if has_left_edge || parent.is(P::BoxDecorationBreak, "clone") {
                new.children().iter().for_each(|child| child.translate(left_spacing, 0.0));
            }
            new.width.set(position_x - start_x);
            new.move_by(float_widths[0], 0.0, true);
        }
        let (line_height, baseline) = context.strut(&parent.style());
        new.baseline.set(baseline);
        new.height.set(parent.get(P::FontSize).num());
        // The height with margins is that of the line.
        let half_leading = (line_height - new.height.get()) / 2.0;
        for side in [TOP, crate::boxes::BOTTOM] {
            new.margin.set(side, half_leading - new.border.get(side) - new.padding.get(side));
        }
        if is_relative {
            let placeholders = waiting.absolute.borrow().clone();
            for placeholder in placeholders {
                absolute_layout(context, &placeholder, &new, &waiting.fixed, self.bottom_space, None);
            }
        }
        if resume_at.is_some() && first_of(&resume_at).0 < after_floats {
            resume_at = at(after_floats, None);
        }
        if parent.is_leader.get() {
            first = Edge::Break(true);
            last = Edge::Break(false);
        }
        Part { new, resume_at, preserves_break, first, last, float_widths }
    }

    #[allow(clippy::too_many_arguments)]
    fn out_of_flow(
        &mut self,
        context: &Context,
        parent: &BoxRef,
        containing: &BoxRef,
        index: usize,
        child: &BoxRef,
        children: &[Split],
        pending: &mut Vec<Split>,
        waiting: &Waiting,
        float_widths: &mut [f64; 2],
        max_x: f64,
        position_x: f64,
    ) {
        if child.is_absolute() {
            child.position_x.set(position_x);
            let placeholder = child.clone().placeholder();
            self.placeholders.push(placeholder.clone());
            pending.push((index, placeholder.clone(), child.clone()));
            let list = if child.is(P::Position, "absolute") { &waiting.absolute } else { &waiting.fixed };
            list.borrow_mut().push(placeholder);
        } else if child.is_floated() {
            child.position_x.set(position_x);
            let mut width = shrink_to_fit(context, child, containing.width.get());
            // White space at the end does not count.
            let last = children.iter().chain(&*pending).map(|(_, new, _)| new).filter(|new| !new.is_floated());
            if let Some(last) = last.last() {
                width -= trailing_whitespace(context, last);
            }
            if width > max_x - position_x || !self.waiting_floats.is_empty() {
                self.waiting_floats.push(child.clone());
                return;
            }
            let (new, resume_at) = float_layout(context, child, containing, waiting, self.bottom_space, None);
            if resume_at.is_some() {
                let (original, containing) = (child.clone(), containing.clone());
                context.break_out_of_flow(child.clone(), Broken { original, containing, resume_at });
            }
            pending.push((index, new.clone(), child.clone()));
            let dx = new.margin_width().max(0.0);
            let is_left = new.is(P::Float, "left");
            float_widths[usize::from(!is_left)] += dx;
            // Boxes before the float move out of its way.
            if is_left == parent.is_ltr() {
                self.children.iter().filter(|c| c.is_in_flow()).for_each(|c| c.translate(dx, 0.0));
            }
        } else if child.is_running() {
            context.add_running(child);
        }
    }

    /// Finds a break in boxes that turned out to be too wide.
    fn break_pending(
        &mut self,
        context: &Context,
        parent: &BoxRef,
        skip: &Skip,
        waiting: &Waiting,
        children: &mut Vec<Split>,
        pending: &[Split],
    ) -> Skip {
        for (at_pending, (index, child, original)) in pending.iter().enumerate().rev() {
            if !child.is_in_flow() || !can_break_inside(child) {
                continue;
            }
            let skip = skip.as_ref().and_then(|skip| skip.get(*index).cloned()).flatten();
            let left = child.position_x.get();
            // Less and less room makes the box break at its last place.
            let mut max_x = left + child.margin_width() - 1.0;
            while max_x > left {
                let part = self.split_level(context, original, left, max_x, &skip, parent, waiting);
                if part.resume_at.is_some() {
                    children.extend_from_slice(&pending[..at_pending]);
                    children.extend(part.new.map(|new| (*index, new, child.clone())));
                    return at(*index, part.resume_at);
                }
                max_x -= 1.0;
            }
        }
        children.last().and_then(|(index, _, _)| at(index + 1, None))
    }
}

pub fn language(new: &BoxRef) -> Option<String> {
    new.get(P::Lang).as_word().map(str::to_owned)
}

/// A piece of a text in a line.
pub struct TextPart {
    pub new: Option<BoxRef>,
    pub resume_at: Option<usize>,
    pub preserves_break: bool,
}

pub fn split_text(
    context: &Context,
    original: &BoxRef,
    available_width: Option<f64>,
    skip: usize,
    is_line_start: bool,
) -> TextPart {
    let whole = original.text();
    let text = whole.get(skip..).unwrap_or_default();
    let style = original.style();
    if style.num(P::FontSize) == 0.0 || text.is_empty() {
        return TextPart { new: None, resume_at: None, preserves_break: false };
    }
    let spacing = original.justification_spacing.get();
    let split = split_first_line(text, &style, context.fonts, available_width, spacing, is_line_start, false);
    let new = (split.length > 0).then(|| {
        let new = original.copy_with_text(&split.shaped.text);
        new.width.set(split.width);
        new.height.set(split.height);
        // The height with margins is that of the line.
        let half_leading = (context.strut(&style).0 - split.height) / 2.0;
        new.margin.set(TOP, half_leading);
        new.margin.set(crate::boxes::BOTTOM, half_leading);
        new.baseline.set(split.baseline + half_leading);
        *new.shaped.borrow_mut() = Rc::new(split.shaped);
        new
    });
    let preserves_break = split
        .resume_at
        .is_some_and(|end| text.get(split.length..end).is_some_and(|between| !between.trim_matches(' ').is_empty()));
    TextPart { new, resume_at: split.resume_at.map(|end| end + skip), preserves_break }
}

/// The largest and the smallest position in a line whose baseline is at 0.
fn line_verticality(line: &BoxRef) -> (f64, f64) {
    let mut subtrees = Vec::new();
    let (mut max_y, min_y) = subtree_verticality(line, &mut subtrees);
    let mut extents = Vec::new();
    while let Some(subtree) = subtrees.get(extents.len()).cloned() {
        extents.push((!subtree.is_floated()).then(|| subtree_verticality(&subtree, &mut subtrees)));
    }
    let highest = extents.iter().flatten().map(|(max, min)| max - min).reduce(f64::max);
    if let Some(highest) = highest {
        max_y = max_y.max(min_y + highest);
    }
    for (subtree, extent) in subtrees.iter().zip(&extents) {
        let dy = match extent {
            None => min_y - subtree.position_y.get(),
            Some((_, sub_min)) if subtree.is(P::VerticalAlign, "top") => min_y - sub_min,
            Some((sub_max, _)) => max_y - sub_max,
        };
        translate_subtree(subtree, dy);
    }
    (max_y, min_y)
}

fn translate_subtree(new: &BoxRef, dy: f64) {
    if new.is_kind(Kind::Inline) {
        new.position_y.add(dy);
        if new.is_any(P::VerticalAlign, &["top", "bottom"]) {
            new.children().iter().for_each(|child| translate_subtree(child, dy));
        }
    } else {
        new.translate(0.0, dy);
    }
}

fn subtree_verticality(new: &BoxRef, subtrees: &mut Vec<BoxRef>) -> (f64, f64) {
    let extent = inline_verticality(new, subtrees, 0.0);
    let top = 0.0 - new.baseline.get();
    let bottom = top + new.margin_height();
    widen(extent, bottom, top)
}

fn widen(extent: Option<(f64, f64)>, bottom: f64, top: f64) -> (f64, f64) {
    extent.map_or((bottom, top), |(max, min)| {
        (if bottom > max { bottom } else { max }, if top < min { top } else { min })
    })
}

fn inline_verticality(parent: &BoxRef, subtrees: &mut Vec<BoxRef>, baseline_y: f64) -> Option<(f64, f64)> {
    let mut extent = None;
    if !parent.is_line() && !parent.is_kind(Kind::Inline) {
        return None;
    }
    for child in parent.children().iter() {
        if !child.is_in_flow() {
            if child.is_floated() {
                subtrees.push(child.clone());
            }
            continue;
        }
        let vertical_align = child.get(P::VerticalAlign);
        let content_top =
            || baseline_y - parent.baseline.get() + parent.margin.top() + parent.border.top() + parent.padding.top();
        let baseline = child.baseline.get();
        let child_baseline = match vertical_align.text() {
            "baseline" => baseline_y,
            "middle" => {
                let one_ex = parent.get(P::FontSize).num() * character_ratio(&parent.style(), 'x');
                baseline_y - (one_ex + child.margin_height()) / 2.0 + baseline
            }
            "text-top" => content_top() + baseline,
            "text-bottom" => content_top() + parent.height.get() - child.margin_height() + baseline,
            // These go to their places later.
            "top" | "bottom" => 0.0,
            _ => baseline_y - vertical_align.num(),
        };
        let top = child_baseline - baseline;
        if [Kind::InlineBlock, Kind::InlineFlex, Kind::InlineGrid].into_iter().any(|kind| child.is_kind(kind)) {
            child.translate(0.0, top - child.position_y.get());
        } else {
            child.position_y.set(top);
        }
        if vertical_align.is_any(&["top", "bottom"]) {
            subtrees.push(child.clone());
            continue;
        }
        extent = Some(widen(extent, top + child.margin_height(), top));
        if child.is_kind(Kind::Inline)
            && let Some((max, min)) = inline_verticality(child, subtrees, child_baseline)
        {
            extent = Some(widen(extent, max, min));
        }
    }
    extent
}

/// How far a line moves to be aligned. Spreads its words if they should be.
fn align(context: &Context, line: &BoxRef, available_width: f64, is_last: bool) -> f64 {
    if line.width.get() >= available_width {
        return 0.0;
    }
    let mut align = line.get(P::TextAlignAll);
    if is_last && !line.is(P::TextAlignLast, "auto") {
        align = line.get(P::TextAlignLast);
    }
    let align = match align.text() {
        "left" => {
            if line.is_ltr() {
                "start"
            } else {
                "end"
            }
        }
        "right" => {
            if line.is_ltr() {
                "end"
            } else {
                "start"
            }
        }
        align => align,
    };
    let rest = available_width - line.width.get();
    match align {
        "start" => 0.0,
        "justify" => {
            let spaces = count_spaces(line);
            if line.is_any(P::WhiteSpace, &COLLAPSING) && spaces > 0 {
                add_word_spacing(context, line, rest / spaces as f64, 0.0);
            }
            0.0
        }
        "center" => rest / 2.0,
        _ => rest,
    }
}

fn count_spaces(new: &BoxRef) -> usize {
    if new.is_text() {
        new.text().bytes().filter(|byte| *byte == b' ').count()
    } else if new.is_line() || new.is_kind(Kind::Inline) {
        new.children().iter().map(count_spaces).sum()
    } else {
        0
    }
}

fn add_word_spacing(context: &Context, new: &BoxRef, spacing: f64, mut advance: f64) -> f64 {
    if new.is_text() {
        new.justification_spacing.set(spacing);
        new.position_x.add(advance);
        let spaces = count_spaces(new);
        if spaces > 0 {
            let extra = spacing * spaces as f64;
            advance += extra;
            new.width.add(extra);
            let shaped = crate::text::layout::Shaped {
                text: new.text().to_string(),
                justification_spacing: spacing,
                max_width: None,
                direction: new.shaped.borrow().direction,
            };
            *new.shaped.borrow_mut() = Rc::new(shaped);
        }
    } else if new.is_line() || new.is_kind(Kind::Inline) {
        new.position_x.add(advance);
        let before = advance;
        for child in new.children().iter().filter(|child| child.is_in_flow()) {
            advance = add_word_spacing(context, child, spacing, advance);
        }
        new.width.add(advance - before);
    } else {
        new.translate(advance, 0.0);
    }
    advance
}

/// Whether nothing in a line can be seen.
/// See <https://www.w3.org/TR/CSS21/visuren.html#phantom-line-box>
fn is_phantom(line: &BoxRef) -> bool {
    line.children().iter().all(|child| {
        if !child.is_kind(Kind::Inline) {
            return !child.is_in_flow();
        }
        let style = child.style();
        let sides = [super::percent::MARGINS, super::percent::PADDINGS, super::percent::BORDERS];
        is_phantom(child)
            && sides.into_iter().flatten().all(|property| style.get(property).as_num().unwrap_or(0.0) == 0.0)
    })
}

fn can_break_inside(new: &BoxRef) -> bool {
    if new.is_a(ATOMIC_INLINE) || !new.is_any(P::WhiteSpace, &["normal", "pre-wrap", "pre-line"]) {
        return false;
    }
    if new.is_text() {
        return can_break(&new.text(), language(new).as_deref().unwrap_or(""));
    }
    new.is_a(PARENT) && new.children().iter().any(can_break_inside)
}
