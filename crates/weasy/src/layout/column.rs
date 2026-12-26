//! Text in columns.

use super::absolute::absolute_layout;
use super::block::{Options, block_layout, block_level_layout, collapse, limit_level_width, remove_placeholders};
use super::percent::{percentage, resolve_percentages};
use super::{Context, Laid, NextPage, Shared, Waiting};
use crate::boxes::{BoxRef, Skip, at, first_of};
use crate::css::property::Property as P;

/// Children that go into columns, or one that spans them all.
enum Part {
    Columns(Vec<BoxRef>),
    Block(BoxRef),
}

fn column_box(parent: &BoxRef, containing: &BoxRef, children: &[BoxRef], width: f64, position_y: f64) -> BoxRef {
    let column = BoxRef::anonymous(parent.kind, parent, children.to_vec());
    resolve_percentages(&column, containing);
    column.is_column.set(true);
    column.width.set(width);
    column.position_x.set(parent.content_box_x());
    column.position_y.set(position_y);
    column
}

pub fn columns_layout(
    context: &Context,
    original: &BoxRef,
    mut bottom_space: f64,
    skip: Skip,
    containing: &BoxRef,
    options: &Options,
) -> Laid {
    let style = original.style();
    let original_bottom_space = bottom_space;
    let mut is_page_empty = options.is_page_empty;
    let mut waiting = options.waiting.clone();
    context.is_in_column.set(true);
    let is_relative = style.is(P::Position, "relative");
    if is_relative {
        waiting.absolute = Shared::default();
    }
    let children = original.children();
    let new = original.copy_with_children(children.to_vec());
    new.position_y.add(collapse(&options.margins.borrow()) - new.margin.top());
    let height = style.get(P::Height);
    let has_height = !height.is("auto") && !height.is_percent();
    if has_height {
        let empty = context.page_bottom.get() - new.content_box_y() - height.num();
        bottom_space = bottom_space.max(empty);
    }
    limit_level_width(&new, containing.into());
    let gap = match style.get(P::ColumnGap) {
        gap if gap.is("normal") => style.num(P::FontSize),
        gap => percentage(&gap, new.width.get()),
    };
    let count = style.get(P::ColumnCount).as_int();
    let width = style.get(P::ColumnWidth);
    let (count, width) = match count {
        Some(count) if width.is("auto") => {
            (count, (new.width.get() - (count - 1) as f64 * gap).max(0.0) / count as f64)
        }
        _ => {
            let fitting = (((new.width.get() + gap) / (width.num() + gap)).floor() as i64).max(1);
            let count = count.map_or(fitting, |count| count.min(fitting).max(1));
            (count, (new.width.get() + gap) / count as f64 - gap)
        }
    };

    let (first, inner) = first_of(&skip);
    let mut parts: Vec<(usize, Part)> = Vec::new();
    for (index, child) in children.iter().enumerate().skip(first) {
        if child.is(P::ColumnSpan, "all") {
            parts.push((index, Part::Block(child.copy())));
        } else if let Some((_, Part::Columns(columns))) = parts.last_mut() {
            columns.push(child.copy());
        } else {
            parts.push((index, Part::Columns(vec![child.copy()])));
        }
    }
    let mut skip = if skip.is_some() && !children.is_empty() { at(0, inner) } else { None };
    let mut next_page = NextPage::any(None);

    // Everything goes into columns that are as high as the page. If there is
    // room for all of it, the columns get lower until the last one is not the
    // highest one.
    let mut margins: Shared<f64> = Shared::default();
    let mut position_y = new.content_box_y();
    let mut new_children: Vec<BoxRef> = Vec::new();
    let mut column_skip: Skip = None;
    let mut breaks_page = false;
    let footnotes_height = || {
        let area = context.footnote_area.borrow();
        area.as_ref().filter(|area| !area.height.is_auto()).map_or(0.0, |area| area.margin_height())
    };
    let mut area_heights = vec![footnotes_height()];
    let mut last_footnotes = 0.0;
    let mut last_index = 0;
    let last_part = parts.last().map_or(0, |(index, _)| *index);
    for (index, part) in &parts {
        last_index = *index;
        let column_children = match part {
            Part::Columns(children) => children,
            Part::Block(block) => {
                resolve_percentages(block, containing);
                block.position_x.set(new.content_box_x());
                block.position_y.set(position_y);
                let options = Options {
                    is_page_empty,
                    waiting: waiting.clone(),
                    margins: margins.clone(),
                    ..Options::default()
                };
                let laid =
                    block_level_layout(context, block, original_bottom_space, skip.take(), containing, options);
                next_page = laid.next_page;
                margins = laid.margins;
                let Some(child) = laid.new else {
                    breaks_page = true;
                    break;
                };
                position_y = child.border_height() + child.border_box_y();
                margins.borrow_mut().push(child.margin.bottom());
                new_children.push(child);
                if laid.resume_at.is_some() {
                    breaks_page = true;
                    column_skip = laid.resume_at;
                    break;
                }
                is_page_empty = false;
                continue;
            }
        };
        position_y += collapse(&margins.borrow());
        margins = Shared::default();
        let make_column = || column_box(&new, containing, column_children, width, position_y);
        let column = make_column();
        let mut max_height = context.page_bottom.get() - position_y - original_bottom_space;
        let mut height = max_height;
        let mut lost_space = f64::INFINITY;
        let shape_count = context.shapes().len();
        let was_page_empty = is_page_empty;
        let (mut stops, mut is_balancing) = (false, false);
        loop {
            context.excluded_shapes.borrow().borrow_mut().truncate(shape_count);
            column_skip = skip.clone();
            let mut heights = Vec::new();
            let mut new_boxes = Vec::new();
            let mut next_height = 0.0;
            for _ in 0..count {
                let space = context.page_bottom.get() - position_y - height;
                let options = Options { is_page_empty: !is_balancing, ..Options::default() };
                let laid = block_layout(context, &column, space, column_skip.clone(), containing, options);
                next_page = laid.next_page;
                let Some(laid_out) = laid.new else {
                    column_skip = at(0, None);
                    break;
                };
                column_skip = laid.resume_at;
                let children = laid_out.children();
                new_boxes.push(laid_out);
                let (mut consumed, mut empty) = (0.0, 0.0);
                if let Some(last) = children.iter().rfind(|child| child.is_in_flow()) {
                    consumed = last.margin_height() + last.position_y.get() - position_y;
                    empty = height - consumed;
                    if column_skip.is_some() {
                        // How much room what comes next would need.
                        let options = Options::default();
                        let skip = column_skip.clone();
                        let next = block_layout(context, &column, f64::INFINITY, skip, containing, options).new;
                        if let Some(next) = next {
                            if let Some(child) = next.children().iter().find(|child| child.is_in_flow()) {
                                next_height = child.margin_height();
                            }
                            remove_placeholders(context, &[next], &Waiting::default());
                        }
                    } else {
                        next_height = 0.0;
                    }
                } else {
                    next_height = 0.0;
                }
                heights.push(consumed);
                // Smaller differences may come from rounding.
                if next_height - empty > 1.0 {
                    lost_space = lost_space.min(next_height - empty);
                }
                if column_skip.is_none() {
                    break;
                }
            }
            last_footnotes = footnotes_height();
            remove_placeholders(context, &new_boxes, &Waiting::default());
            if is_balancing {
                if column_skip.is_none() {
                    break;
                }
                height += if lost_space == f64::INFINITY { 1.0 } else { lost_space };
                if height > max_height {
                    height = max_height;
                    stops = true;
                    break;
                }
                continue;
            }
            let last_area = area_heights.last().copied().unwrap_or(0.0);
            if !area_heights.contains(&last_footnotes) {
                // The footnotes leave less room for the columns.
                height -= last_footnotes - last_area;
                area_heights.push(last_footnotes);
                continue;
            }
            if column_skip.is_none() && heights.iter().copied().fold(f64::NEG_INFINITY, f64::max) <= max_height {
                max_height -= last_footnotes;
                if style.is(P::ColumnFill, "balance") || *index < last_part {
                    is_balancing = true;
                    height = pyext::pysum(heights) / count as f64;
                    continue;
                }
                break;
            }
            height += last_area;
            if area_heights.len() > 2 {
                last_footnotes = last_footnotes.min(last_area);
            }
            height -= last_footnotes;
            stops = true;
            break;
        }
        bottom_space = bottom_space.max(context.page_bottom.get() - position_y - height);

        let mut column_height = 0.0_f64;
        let mut columns = Vec::new();
        let mut number = 0;
        loop {
            let column = make_column();
            let offset = if style.is(P::Direction, "rtl") {
                new.width.get() - (number + 1) as f64 * width - number as f64 * gap
            } else {
                number as f64 * (width + gap)
            };
            column.position_x.add(offset);
            let options =
                Options { is_page_empty: was_page_empty, waiting: waiting.clone(), ..Options::default() };
            let laid = block_layout(context, &column, bottom_space, skip.clone(), containing, options);
            column_skip = laid.resume_at;
            let Some(child) = laid.new else {
                columns.clear();
                breaks_page = true;
                break;
            };
            next_page = laid.next_page;
            skip = column_skip.clone();
            column_height = column_height.max(child.margin_height());
            columns.push(child);
            if skip.is_none() {
                bottom_space = original_bottom_space;
                break;
            }
            number += 1;
            // Columns of a given height go on beside the box.
            if number == count && !has_height {
                break;
            }
        }
        position_y += max_height.min(column_height);
        columns.iter().for_each(|column| column.height.set(column_height));
        new_children.extend(columns);
        skip = None;
        is_page_empty = false;
        if stops {
            break;
        }
    }

    report_footnotes(context, last_footnotes);
    let laid = |new, resume_at, next_page| Laid {
        new,
        resume_at,
        next_page,
        margins: Shared::default(),
        collapses_through: false,
        max_lines: None,
    };
    if !children.is_empty() && new_children.is_empty() {
        context.is_in_column.set(false);
        return laid(None, at(0, None), NextPage::any(None));
    }
    new.set_children(new_children);
    position_y += collapse(&margins.borrow());
    let height = position_y - new.content_box_y();
    let mut difference = if new.height.is_auto() { 0.0 } else { new.height.get() - height };
    new.height.set_if_auto(height);
    if new.min_height.get() > new.height.get() {
        difference += new.min_height.get() - new.height.get();
        new.height.set(new.min_height.get());
    }
    let children = new.children();
    children.iter().rev().take_while(|child| child.is_column.get()).for_each(|child| child.height.add(difference));
    if is_relative {
        let placeholders = waiting.absolute.borrow().clone();
        for placeholder in placeholders {
            absolute_layout(context, &placeholder, &new, &waiting.fixed, bottom_space, None);
        }
    }
    if column_skip.is_some() {
        let (first, inner) = first_of(&column_skip);
        skip = at(last_index + first, inner);
    } else if breaks_page {
        skip = at(last_index, None);
    }
    let area = context.footnote_area.borrow().clone();
    if let Some(area) = area.filter(|area| !area.height.is_auto()) {
        context.page_bottom.set(context.page_bottom.get() + area_heights[0]);
        context.page_bottom.set(context.page_bottom.get() - area.margin_height());
    }
    context.is_in_column.set(false);
    laid(Some(new), skip, next_page)
}

/// Leaves footnotes beyond a height for the next page.
fn report_footnotes(context: &Context, height: f64) {
    let mut count = 0;
    loop {
        let area = context.footnote_area.borrow().clone();
        let last = context.page_footnotes.borrow().last().cloned();
        let (Some(area), Some(last)) = (area, last) else { break };
        let is_higher = area.margin_height() > height;
        if !is_higher {
            break;
        }
        context.report_footnote(&last);
        count += 1;
    }
    // The last one came first.
    let mut reported = context.reported_footnotes.borrow_mut();
    let first = reported.len().saturating_sub(count);
    reported[first..].reverse();
}
