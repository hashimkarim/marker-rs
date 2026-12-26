//! Tables: the widths of their columns, and rows that go on at other pages.

use std::ops::Range;
use std::rc::Rc;

use pyext::pysum;

use super::block::{
    Options, avoids_break, block_container_layout, earlier_break, forces_break, page_break_between,
    remove_placeholders,
};
use super::percent::{Containing, percentage, resolve_percentages};
use super::preferred::table_widths;
use super::{Context, Laid, NextPage, Shared, Waiting};
use crate::boxes::{AUTO, BOTTOM, BoxRef, Kind, LEFT, Skip, Stack, TOP, at, first_of};
use crate::css::property::Property as P;
use crate::css::value::word;

/// A row group, or `None` if nothing of it fits.
type Group<T = BoxRef> = (Option<T>, Skip, NextPage);

struct Table<'a> {
    context: &'a Context<'a>,
    table: &'a BoxRef,
    waiting: &'a Waiting,
    column_widths: Rc<[f64]>,
    column_positions: Vec<f64>,
    rows_left: f64,
    rows_width: f64,
    spacing_x: f64,
    spacing_y: f64,
    collapses: bool,
    has_header: bool,
    has_footer: bool,
}

/// Whether there is more to skip. Rows that are not split skip nothing.
fn is_split(skip: &Skip) -> bool {
    skip.as_ref().is_some_and(|stack| !stack.0.is_empty())
}

impl Table<'_> {
    fn group(
        &self,
        group: &BoxRef,
        mut position_y: f64,
        bottom_space: f64,
        mut is_page_empty: bool,
        skip: Skip,
    ) -> Group {
        let Table { context, table, waiting, .. } = self;
        let was_page_empty = is_page_empty;
        let mut resume_at: Skip = None;
        let mut next_page = NextPage::any(None);
        resolve_percentages(group, *table);
        group.position_x.set(self.rows_left);
        group.position_y.set(position_y);
        group.width.set(self.rows_width);
        let mut new_rows: Vec<BoxRef> = Vec::new();
        let rows = group.children();
        // The cells that end in each row.
        let mut ending: Vec<Vec<BoxRef>> = vec![Vec::new(); rows.len()];
        let is_start = skip.is_none();
        let (first, mut skip) = first_of(&skip);
        for (row_number, (index, row)) in rows.iter().enumerate().skip(first).enumerate() {
            row.index.set(index);
            if let Some(previous) = new_rows.last() {
                let page_break = page_break_between(Some(previous), Some(row));
                if forces_break(&page_break, context) {
                    next_page.kind = page_break;
                    resume_at = at(index, None);
                    break;
                }
            }
            resolve_percentages(row, *table);
            row.position_x.set(self.rows_left);
            row.position_y.set(position_y);
            row.width.set(self.rows_width);
            let mut new_cells = Vec::new();
            let mut split_cells: Vec<(usize, Skip)> = Vec::new();
            for (cell_index, cell) in row.children().iter().enumerate() {
                let Some((new, cell_resume_at)) =
                    self.cell(row, cell, cell_index, bottom_space, is_page_empty, &skip)
                else {
                    // Rows can have more columns than the table.
                    break;
                };
                if cell_resume_at.is_some() {
                    split_cells.push((cell_index, cell_resume_at));
                }
                new_cells.push(new);
            }
            if !split_cells.is_empty() {
                resume_at = at(index, Some(Rc::new(Stack(split_cells))));
            }
            if resume_at.is_some() && !is_page_empty {
                let avoids = |b: &BoxRef| avoids_break(b.get(P::BreakInside).text(), context);
                if avoids(row) || row.children().iter().any(avoids) {
                    resume_at = at(index, None);
                    remove_placeholders(context, &new_cells, waiting);
                    break;
                }
            }
            if resume_at.is_some() {
                new_cells.iter().for_each(|cell| cell.remove_decoration(false, true));
            }
            let row = row.copy_with_children(new_cells);
            finish_row(&row, &mut ending, row_number);
            let mut next_y = row.position_y.get() + row.height.get();
            if resume_at.is_none() {
                next_y += self.spacing_y;
            }
            let mut breaks_cell = false;
            if resume_at.is_some() {
                if row.children().iter().all(|cell| cell.is_empty.get()) {
                    // Nothing of the row can be seen.
                    next_y = f64::INFINITY;
                    is_page_empty = false;
                    resume_at = None;
                } else {
                    breaks_cell = true;
                }
            }
            if !is_page_empty && context.overflows_page(bottom_space, next_y) {
                remove_placeholders(context, &row.children(), waiting);
                if let Some(previous) = new_rows.last() {
                    let page_break = page_break_between(Some(previous), Some(&row));
                    if !avoids_break(&page_break, context) {
                        resume_at = at(index, None);
                        break;
                    }
                    if let Some((rows, resume)) = earlier_break(context, &new_rows, waiting) {
                        new_rows = rows;
                        resume_at = resume;
                        break;
                    }
                }
                if !was_page_empty {
                    return (None, None, next_page);
                }
                resume_at = at(index, None);
                break;
            }
            new_rows.push(row);
            position_y = next_y;
            is_page_empty = false;
            skip = None;
            if breaks_cell && self.collapses && !self.has_footer {
                table.edit_table(|table| table.skips_border_bottom = true);
            }
            if resume_at.is_some() {
                break;
            }
        }
        let avoids = || avoids_break(group.get(P::BreakInside).text(), context);
        if resume_at.is_some() && !was_page_empty && (new_rows.is_empty() || avoids()) {
            remove_placeholders(context, &new_rows, waiting);
            return (None, None, next_page);
        }
        let new = group.copy_with_children(new_rows);
        new.remove_decoration(!is_start, resume_at.is_some());
        new.height.set(position_y - new.position_y.get());
        if new.has_children() {
            new.height.add(-self.spacing_y);
        }
        (Some(new), resume_at, next_page)
    }

    fn cell(
        &self,
        row: &BoxRef,
        cell: &BoxRef,
        index: usize,
        bottom_space: f64,
        is_page_empty: bool,
        skip: &Skip,
    ) -> Option<(BoxRef, Skip)> {
        let Table { context, table, waiting, .. } = self;
        let grid_x = cell.grid_x.get();
        let spanned = self.column_widths.get(grid_x..).unwrap_or_default();
        let spanned = &spanned[..spanned.len().min(cell.colspan.get())];
        cell.colspan.set(spanned.len());
        if spanned.is_empty() {
            return None;
        }
        resolve_percentages(cell, *table);
        let column = if table.is_ltr() { grid_x } else { grid_x + spanned.len() - 1 };
        cell.position_x.set(self.column_positions[column]);
        cell.position_y.set(row.position_y.get());
        cell.margin.set(TOP, 0.0);
        cell.margin.set(LEFT, 0.0);
        cell.width.set(0.0);
        let edges = cell.border_width();
        let spacing = self.spacing_x * (spanned.len() - 1) as f64;
        cell.width.set(pysum(spanned.iter().copied()) + spacing - edges);
        let skip = if is_split(skip) {
            let own = skip.as_ref().and_then(|stack| stack.get(index).cloned());
            own.unwrap_or_else(|| at(cell.children().len(), None))
        } else {
            None
        };
        if skip.is_some() && self.collapses {
            if self.has_header {
                // The border of the header is at the top of the cell.
                let last_row = table.children()[0].children().last().cloned();
                let borders = last_row.map(|row| row.children().iter().map(|c| c.border.bottom()).collect::<Vec<_>>());
                cell.position_y.add(borders.unwrap_or_default().into_iter().reduce(f64::max).unwrap_or(0.0));
            } else {
                table.edit_table(|table| table.skips_border_top = true);
            }
        }
        // The height is only the smallest one, for now.
        cell.computed_height.set(cell.height.get());
        cell.height.set(AUTO);
        let style = cell.style();
        if !style.is(P::Height, "auto") {
            let copy = style.copy();
            copy.set(P::Height, word("auto"));
            cell.set_style(copy);
        }
        let options = Options { is_page_empty, waiting: (*waiting).clone(), ..Options::default() };
        let laid = block_container_layout(context, cell, bottom_space, skip.clone(), options);
        cell.set_style(style);
        let is_continued = skip.is_some();
        let (new, resume_at) = match laid.new {
            Some(new) => (new, laid.resume_at),
            None => {
                let empty = cell.copy_with_children(Vec::new());
                let laid = block_container_layout(context, &empty, bottom_space, skip, Options::default());
                (laid.new.unwrap_or(empty), at(0, None))
            }
        };
        new.remove_decoration(is_continued, false);
        new.is_empty.set(!new.children().iter().any(|child| child.is_floated() || child.is_in_flow()));
        new.content_height.set(new.height.get());
        if !new.computed_height.is_auto() {
            new.height.set(new.height.get().max(new.computed_height.get()));
        }
        Some((new, resume_at))
    }

    fn body(
        &self,
        skip: Skip,
        mut position_y: f64,
        bottom_space: f64,
        mut is_page_empty: bool,
    ) -> (Group<Vec<BoxRef>>, f64) {
        let Table { context, table, waiting, .. } = self;
        let (first, mut skip) = first_of(&skip);
        let mut new_groups: Vec<BoxRef> = Vec::new();
        let mut resume_at = None;
        let mut next_page = NextPage::any(None);
        for (index, group) in table.children().iter().enumerate().skip(first) {
            if group.is_header.get() || group.is_footer.get() {
                continue;
            }
            group.index.set(index);
            if let Some(previous) = new_groups.last() {
                let page_break = page_break_between(Some(previous), Some(group));
                if forces_break(&page_break, context) {
                    next_page.kind = page_break;
                    resume_at = at(index, None);
                    break;
                }
            }
            let (new, resume, next) = self.group(group, position_y, bottom_space, is_page_empty, skip.take());
            next_page = next;
            resume_at = resume;
            let Some(new) = new else {
                let Some(previous) = new_groups.last() else {
                    return ((None, None, next_page), position_y);
                };
                resume_at = at(index, None);
                if avoids_break(&page_break_between(Some(previous), Some(group)), context)
                    && let Some((groups, resume)) = earlier_break(context, &new_groups, waiting)
                {
                    new_groups = groups;
                    resume_at = resume;
                }
                break;
            };
            position_y += new.height.get() + self.spacing_y;
            new_groups.push(new);
            is_page_empty = false;
            if resume_at.is_some() {
                resume_at = at(index, resume_at);
                break;
            }
        }
        ((Some(new_groups), resume_at, next_page), position_y)
    }

    /// Lays out the header and the footer, if there is room for them, and
    /// what is between them.
    fn groups(
        &self,
        skip: &Skip,
        position_y: f64,
        bottom_space: f64,
        is_page_empty: bool,
    ) -> (Group<Vec<BoxRef>>, f64) {
        let table = self.table;
        let children = table.children();
        let space = if is_page_empty { bottom_space } else { f64::NEG_INFINITY };
        let fixed = |group: Option<&BoxRef>| {
            let (new, resume_at, _) = self.group(group?, position_y, space, false, None);
            new.filter(|_| resume_at.is_none())
        };
        let mut header = fixed(children.first().filter(|_| self.has_header));
        let mut footer = fixed(children.last().filter(|_| self.has_footer));
        let is_body = |group: &&BoxRef| !group.is_header.get() && !group.is_footer.get();
        let has_rows = children.iter().any(|group| is_body(&group));
        let first = children.iter().skip(first_of(skip).0).find(is_body);
        let avoids = first.is_some_and(|group| avoids_break(group.get(P::BreakInside).text(), self.context));
        let height = |group: &Option<BoxRef>| group.as_ref().map_or(0.0, |g| g.height.get() + self.spacing_y);
        loop {
            let has_none = header.is_none() && footer.is_none();
            let start = if header.is_some() { position_y + height(&header) } else { position_y };
            let space = if footer.is_some() { bottom_space + height(&footer) } else { bottom_space };
            let ((body, resume_at, next_page), mut end) =
                self.body(skip.clone(), start, space, if has_none { is_page_empty } else { avoids });
            let is_empty = body.as_ref().is_none_or(Vec::is_empty);
            if !has_none && is_empty && has_rows && is_page_empty {
                // There is only room for the footer or the header, or for
                // none of them.
                match (&header, &footer) {
                    (Some(_), Some(_)) | (None, _) => footer = None,
                    (Some(_), None) => header = None,
                }
                continue;
            }
            let body = body.map(|mut groups| {
                if let Some(footer) = &footer {
                    footer.translate(0.0, end - footer.position_y.get());
                    end += height(&Some(footer.clone()));
                }
                groups.splice(0..0, header.take());
                groups.extend(footer.take());
                groups
            });
            return ((body, resume_at, next_page), end);
        }
    }
}

/// Sets the height of a row, and places what is in its cells.
/// See <https://www.w3.org/TR/CSS21/tables.html#height-layout>
fn finish_row(row: &BoxRef, ending: &mut [Vec<BoxRef>], row_number: usize) {
    let cells = row.children();
    let mut on_baseline = Vec::new();
    for cell in cells.iter() {
        let vertical_align = cell.get(P::VerticalAlign);
        if vertical_align.is_any(&["top", "middle", "bottom"]) {
            *cell.vertical_align.borrow_mut() = vertical_align;
        } else {
            *cell.vertical_align.borrow_mut() = word("baseline");
            cell.baseline.set(cell_baseline(cell));
            on_baseline.push(cell);
        }
    }
    let baseline = on_baseline.iter().map(|cell| cell.baseline.get()).reduce(f64::max);
    if let Some(baseline) = baseline {
        row.baseline.set(baseline);
        for cell in &on_baseline {
            let extra = baseline - cell.baseline.get();
            if extra != 0.0 {
                add_top_padding(cell, extra);
            }
        }
    }
    for cell in cells.iter() {
        let last = (row_number + cell.rowspan.get()).saturating_sub(1).min(ending.len() - 1);
        ending[last].push(cell.clone());
    }
    let ending = std::mem::take(&mut ending[row_number]);
    let bottom = |cell: &BoxRef| cell.position_y.get() + cell.border_height();
    let mut row_bottom = row.position_y.get();
    if ending.is_empty() {
        row.height.set(0.0);
    } else if row.height.is_auto() {
        row_bottom = ending.iter().map(bottom).fold(f64::NEG_INFINITY, f64::max);
        row.height.set((row_bottom - row.position_y.get()).max(0.0));
    } else {
        let highest = ending.iter().map(|cell| cell.border_height()).fold(f64::NEG_INFINITY, f64::max);
        row.height.set(row.height.get().max(highest));
        row_bottom += row.height.get();
    }
    if on_baseline.is_empty() {
        row.baseline.set(row_bottom);
    }
    for cell in &ending {
        let extra = row_bottom - bottom(cell);
        let vertical_align = cell.vertical_align.borrow().clone();
        if extra != 0.0 {
            match vertical_align.text() {
                "bottom" => add_top_padding(cell, extra),
                "middle" => {
                    add_top_padding(cell, extra / 2.0);
                    cell.padding.0[BOTTOM].add(extra / 2.0);
                }
                _ => cell.padding.0[BOTTOM].add(extra),
            }
        }
        if !cell.computed_height.is_auto() {
            let rest = cell.computed_height.get() - cell.content_height.get();
            let shift = match vertical_align.text() {
                "middle" => rest / 2.0,
                "bottom" => rest,
                _ => 0.0,
            };
            if shift > 0.0 {
                cell.children().iter().for_each(|child| child.translate(0.0, shift));
            }
        }
    }
}

fn add_top_padding(cell: &BoxRef, extra: f64) {
    cell.padding.0[TOP].add(extra);
    cell.children().iter().for_each(|child| child.translate(0.0, extra));
}

pub fn table_layout(
    context: &Context,
    table: &BoxRef,
    bottom_space: f64,
    skip: Skip,
    _containing: &BoxRef,
    is_page_empty: bool,
    waiting: &Waiting,
) -> Laid {
    let children = table.children();
    let has_header = children.first().is_some_and(|group| group.is_header.get());
    let has_footer = children.last().is_some_and(|group| group.is_footer.get());
    let collapses = table.is(P::BorderCollapse, "collapse");
    let loses_start = skip.is_some() && !has_header;
    table.remove_decoration(loses_start, false);
    let spacing = table.get(P::BorderSpacing);
    let (spacing_x, spacing_y) = if collapses { (0.0, 0.0) } else { (spacing.at(0).num(), spacing.at(1).num()) };

    let column_widths = table.table().column_widths.clone();
    let mut column_positions = Vec::with_capacity(column_widths.len());
    let is_ltr = table.is_ltr();
    let rows_width;
    if is_ltr {
        let mut x = table.content_box_x();
        let rows_x = x + spacing_x;
        for width in column_widths.iter() {
            x += spacing_x;
            column_positions.push(x);
            x += width;
        }
        rows_width = x - rows_x;
    } else {
        let mut x = table.content_box_x() + table.width.get();
        let rows_x = x - spacing_x;
        for width in column_widths.iter() {
            x -= spacing_x;
            x -= width;
            column_positions.push(x);
        }
        rows_width = rows_x - x;
    }
    table.edit_table(|table| table.column_positions = column_positions.clone());

    let mut skipped_rows = 0;
    if collapses {
        table.edit_table(|table| (table.skips_border_top, table.skips_border_bottom) = (false, false));
        let mut has_split_cells = false;
        if skip.is_some() {
            let (skipped_groups, inner) = first_of(&skip);
            let (rows, cells) = first_of(&inner);
            has_split_cells = is_split(&cells);
            skipped_rows = rows + children[..skipped_groups].iter().map(|group| group.children().len()).sum::<usize>();
        }
        if !has_split_cells && !has_header {
            let borders = table.table().borders.clone();
            let line = borders.as_ref().and_then(|borders| borders.horizontal.get(skipped_rows));
            if let Some(width) = line.and_then(|line| line.iter().map(|(border, _)| border.1).reduce(f64::max)) {
                table.border.set(TOP, width / 2.0);
            }
        }
    }

    let layout = Table {
        context,
        table,
        waiting,
        column_widths: column_widths.clone(),
        column_positions: column_positions.clone(),
        rows_left: table.content_box_x() + spacing_x,
        rows_width,
        spacing_x,
        spacing_y,
        collapses,
        has_header,
        has_footer,
    };
    let mut start_y = table.content_box_y();
    if skip.is_none() {
        start_y += spacing_y;
    }
    let ((groups, resume_at, next_page), end_y) = layout.groups(&skip, start_y, bottom_space, is_page_empty);
    let laid = |new, resume_at| Laid {
        new,
        resume_at,
        next_page,
        margins: Shared::default(),
        collapses_through: false,
        max_lines: None,
    };
    let Some(groups) = groups else { return laid(None, None) };
    let new = table.copy_with_children(groups);
    new.remove_decoration(loses_start, resume_at.is_some() && !has_footer);
    if collapses {
        new.edit_table(|table| table.skipped_rows = skipped_rows);
    }
    new.height.set(new.height.or(0.0).max(end_y - new.content_box_y()));

    let mut columns_height = end_y - start_y;
    if new.has_children() {
        columns_height -= spacing_y;
    }
    let rows = new.children().iter().flat_map(|group| group.children().to_vec()).collect::<Vec<_>>();
    let cells: Vec<BoxRef> = rows.iter().flat_map(|row| row.children().to_vec()).collect();
    for group in &new.table().column_groups {
        let columns = group.children();
        for column in columns.iter() {
            resolve_percentages(column, &new);
            let x = column.grid_x.get();
            let is_known = x < column_positions.len();
            column.position_x.set(if is_known { column_positions[x] } else { 0.0 });
            column.position_y.set(if is_known { start_y } else { 0.0 });
            column.width.set(if is_known { column_widths[x] } else { 0.0 });
            column.height.set(if is_known { columns_height } else { 0.0 });
            resolve_percentages(group, &new);
            *column.cells.borrow_mut() = cells.iter().filter(|cell| cell.grid_x.get() == x).cloned().collect();
        }
        if let (Some(first), Some(last)) = (columns.first(), columns.last()) {
            group.position_x.set(first.position_x.get());
            group.position_y.set(start_y);
            group.width.set(last.position_x.get() + last.width.get() - first.position_x.get());
            group.height.set(columns_height);
        }
    }
    if !is_ltr {
        // From left to right for drawing.
        let reversed: Rc<[f64]> = column_widths.iter().rev().copied().collect();
        column_positions.reverse();
        for table in [table, &new] {
            table.edit_table(|table| {
                table.column_widths = reversed.clone();
                table.column_positions = column_positions.clone();
            });
        }
    }
    if resume_at.is_some() && !is_page_empty && avoids_break(new.get(P::BreakInside).text(), context) {
        remove_placeholders(context, &[new], waiting);
        return laid(None, None);
    }
    laid(Some(new), resume_at)
}

/// See <https://www.w3.org/TR/CSS21/tables.html#fixed-table-layout>
fn set_fixed_widths(table: &BoxRef) {
    let columns: Vec<BoxRef> =
        table.table().column_groups.iter().flat_map(|group| group.children().to_vec()).collect();
    let first_row = table.children().first().and_then(|group| group.children().first().cloned());
    let first_cells = first_row.map(|row| row.children()).unwrap_or_default();
    let count = columns.len().max(first_cells.iter().map(|cell| cell.colspan.get()).sum());
    let mut widths: Vec<Option<f64>> = vec![None; count];
    for (width, column) in widths.iter_mut().zip(&columns) {
        column.width.set(percentage(&column.get(P::Width), table.width.get()));
        *width = (!column.width.is_auto()).then(|| column.width.get());
    }
    let is_separate = table.is(P::BorderCollapse, "separate");
    let spacing = if is_separate { table.get(P::BorderSpacing).at(0).num() } else { 0.0 };
    let mut x = 0;
    for cell in first_cells.iter() {
        resolve_percentages(cell, table);
        let span = cell.colspan.get();
        if !cell.width.is_auto() {
            let mut width = cell.border_width() - spacing * (span as f64 - 1.0);
            let spanned = &mut widths[x..x + span];
            for known in spanned.iter().flatten() {
                width -= known;
            }
            let missing = spanned.iter().filter(|width| width.is_none()).count();
            spanned.iter_mut().for_each(|own| *own = own.or(Some(width / missing as f64)));
        }
        x += span;
    }
    let all_spacing = spacing * (count + 1) as f64;
    let least = pysum(widths.iter().flatten().copied()) + all_spacing;
    let missing = widths.iter().filter(|width| width.is_none()).count();
    let rest = if missing > 0 && table.width.get() >= least {
        (table.width.get() - least) / missing as f64
    } else {
        0.0
    };
    let mut widths: Vec<f64> = widths.into_iter().map(|width| width.unwrap_or(rest)).collect();
    let extra = table.width.get() - pysum(widths.iter().copied()) - all_spacing;
    if extra <= 0.0 {
        table.width.add(-extra);
    } else if count > 0 {
        widths.iter_mut().for_each(|width| *width += extra / count as f64);
    }
    table.edit_table(|table| table.column_widths = widths.into());
}

/// See <https://www.w3.org/TR/css-tables-3/#width-distribution-algorithm>
fn set_automatic_widths(context: &Context, wrapper: &BoxRef, table: &BoxRef, containing: Containing) {
    let widths = table_widths(context, wrapper);
    let margins = wrapper.margin.0[LEFT].or(0.0) + wrapper.margin.0[crate::boxes::RIGHT].or(0.0);
    let paddings = table.padding.left() + table.padding.right();
    let borders = table.border.left() + table.border.right();
    let available = containing.width - margins - paddings - borders;
    if table.width.is_auto() {
        table.width.set(if available <= widths.min {
            widths.min
        } else if available < widths.max {
            available
        } else {
            widths.max
        });
    } else if table.width.get() < widths.min {
        table.width.set(widths.min);
    }
    let count = widths.columns_min.len();
    let assignable = table.width.get() - widths.spacing;
    let with_percentages = |i: usize, other: f64| {
        let percentage = widths.percentages[i];
        if percentage != 0.0 { (percentage / 100.0 * assignable).max(widths.columns_min[i]) } else { other }
    };
    let guesses: [Vec<f64>; 4] = [
        widths.columns_min.clone(),
        (0..count).map(|i| with_percentages(i, widths.columns_min[i])).collect(),
        (0..count)
            .map(|i| {
                let fixed = if widths.are_fixed[i] { widths.columns_max[i] } else { widths.columns_min[i] };
                with_percentages(i, fixed)
            })
            .collect(),
        (0..count).map(|i| with_percentages(i, widths.columns_max[i])).collect(),
    ];
    let sum = |widths: &[f64]| pysum(widths.iter().copied());
    let largest = sum(&guesses[3]);
    let mut found;
    if count == 0 {
        found = Vec::new();
    } else if assignable < largest {
        // The sums may be a bit off.
        let lower = guesses.iter().take_while(|guess| sum(guess) <= assignable * (1.0 + 1e-9)).last();
        let upper = guesses.iter().rev().take_while(|guess| sum(guess) >= assignable * (1.0 - 1e-9)).last();
        let (lower, upper) = (lower.unwrap_or(&guesses[0]), upper.unwrap_or(&guesses[3]));
        if lower == upper {
            found = upper.clone();
        } else {
            let added: Vec<f64> = upper.iter().zip(lower).map(|(upper, lower)| upper - lower).collect();
            let ratio = (assignable - sum(lower)) / sum(&added);
            found = lower.iter().zip(&added).map(|(lower, added)| lower + added * ratio).collect();
        }
    } else {
        found = guesses[3].clone();
        let excess = assignable - largest;
        distribute_excess(excess, &mut found, &widths.are_fixed, &widths.percentages, &widths.columns_max, 0..count);
    }
    table.edit_table(|table| table.column_widths = found.into());
}

/// Finds the widths of the columns of a table, and that of the box around it.
pub fn set_wrapper_width(context: &Context, wrapper: &BoxRef, containing: Containing) {
    let Some(table) = wrapper.wrapped_table() else { return };
    resolve_percentages(&table, containing);
    if table.is(P::TableLayout, "fixed") && !table.width.is_auto() {
        set_fixed_widths(&table);
    } else {
        set_automatic_widths(context, wrapper, &table, containing);
    }
    wrapper.width.set(table.border_width());
}

fn cell_baseline(cell: &BoxRef) -> f64 {
    match find_baseline(cell, false, true) {
        Some(baseline) => baseline - cell.position_y.get(),
        None => cell.border.top() + cell.padding.top() + cell.height.get(),
    }
}

/// The baseline of the first or the last line in a box.
pub fn in_flow_baseline(new: &BoxRef, is_last: bool) -> Option<f64> {
    find_baseline(new, is_last, false)
}

fn find_baseline(new: &BoxRef, is_last: bool, counts_rows: bool) -> Option<f64> {
    if new.is_line() || counts_rows && new.is_kind(Kind::Row) {
        return Some(new.position_y.get() + new.baseline.get());
    }
    if new.is_kind(Kind::Caption) {
        return None;
    }
    let children = new.children();
    let mut find = children.iter().filter(|child| child.is_in_flow()).map(|child| (child, is_last, counts_rows));
    let baseline = |(child, is_last, counts_rows): (&BoxRef, bool, bool)| find_baseline(child, is_last, counts_rows);
    if is_last { find.rev().find_map(baseline) } else { find.find_map(baseline) }
}

/// Makes columns wider, those that can grow most easily first.
/// See <https://www.w3.org/TR/css-tables-3/#distributing-width-to-columns>
pub fn distribute_excess(
    excess: f64,
    widths: &mut [f64],
    are_fixed: &[bool],
    percentages: &[f64],
    columns_max: &[f64],
    range: Range<usize>,
) {
    let find = |matches: &dyn Fn(usize) -> bool| -> Vec<usize> { range.clone().filter(|x| matches(*x)).collect() };
    let mut share = |columns: &[usize], parts: &[f64]| {
        let ratio = excess / pysum(columns.iter().map(|x| parts[*x]));
        columns.iter().for_each(|x| widths[*x] += parts[*x] * ratio);
        !columns.is_empty()
    };
    if share(&find(&|x| !are_fixed[x] && percentages[x] == 0.0 && columns_max[x] > 0.0), columns_max) {
        return;
    }
    let columns = find(&|x| !are_fixed[x] && percentages[x] == 0.0);
    if !columns.is_empty() {
        columns.iter().for_each(|x| widths[*x] += excess / columns.len() as f64);
        return;
    }
    if share(&find(&|x| are_fixed[x] && percentages[x] == 0.0 && columns_max[x] > 0.0), columns_max)
        || share(&find(&|x| percentages[x] > 0.0 && columns_max[x] > 0.0), percentages)
    {
        return;
    }
    let count = range.len() as f64;
    range.for_each(|x| widths[x] += excess / count);
}
