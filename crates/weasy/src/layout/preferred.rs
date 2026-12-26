//! How wide boxes are at least, and how wide they are without line breaks.
//! See <https://www.w3.org/TR/css-sizing-3/#intrinsic>

use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use pyext::pysum;

use super::Context;
use super::inline::{COLLAPSING, split_text};
use super::replaced::{default_sizing, intrinsic_size};
use super::table::distribute_excess;
use crate::boxes::{
    AUTO, BLOCK_CONTAINER, BoxRef, FLEX_CONTAINER, GRID_CONTAINER, Kind, LEFT, REPLACED, RIGHT, Skip, first_of,
};
use crate::css::property::Property as P;
use crate::css::value::{Unit, Value};
use crate::text::layout::split_first_line;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Extent {
    Min,
    Max,
}
use Extent::{Max, Min};

pub fn shrink_to_fit(context: &Context, new: &BoxRef, available_width: f64) -> f64 {
    let min = content_width(context, new, Min, false);
    let max = content_width(context, new, Max, false);
    max.min(min.max(available_width))
}

/// The smallest or the largest width of the content, or of the whole box.
pub fn content_width(context: &Context, new: &BoxRef, extent: Extent, is_outer: bool) -> f64 {
    if new.is_table_wrapper.get() {
        let widths = table_widths(context, new);
        return match (extent, is_outer) {
            (Min, false) => widths.min,
            (Max, false) => widths.max,
            (Min, true) => widths.outer_min,
            (Max, true) => widths.outer_max,
        };
    }
    if new.is_kind(Kind::Cell) {
        let min = cell_min_width(context, new, is_outer);
        return if extent == Min { min } else { min.max(block_width(context, new, Max, is_outer)) };
    }
    if new.is_a(BLOCK_CONTAINER)
        || new.is_kind(Kind::Column)
        || new.is_kind(Kind::Flex)
        || new.is_a(GRID_CONTAINER)
    {
        return block_width(context, new, extent, is_outer);
    }
    if new.is_kind(Kind::ColumnGroup) {
        return adjust(new, false, length(&new.get(P::Width)).unwrap_or(0.0));
    }
    if new.is_kind(Kind::Inline) || new.is_line() {
        let mut widths = line_widths(context, new, is_outer, true, extent == Min, &None, false);
        if extent == Max
            && let Some(last) = widths.last_mut()
        {
            *last -= trailing_whitespace(context, new);
        }
        return adjust(new, is_outer, largest(widths));
    }
    if new.is_a(REPLACED) {
        return adjust(new, is_outer, replaced_width(new, extent));
    }
    if new.is_a(FLEX_CONTAINER) {
        return flex_width(context, new, extent, is_outer);
    }
    block_width(context, new, extent, is_outer)
}

fn largest(widths: impl IntoIterator<Item = f64>) -> f64 {
    widths.into_iter().reduce(f64::max).unwrap_or(0.0)
}

/// A length that does not depend on another box.
fn length(value: &Value) -> Option<f64> {
    match value {
        Value::Dim(_, Unit::Percent) => None,
        Value::Dim(length, _) => Some(*length),
        value => value.as_num(),
    }
}

fn percent(value: &Value) -> Option<f64> {
    if let Value::Dim(value, Unit::Percent) = value { Some(*value) } else { None }
}

fn block_width(context: &Context, new: &BoxRef, extent: Extent, is_outer: bool) -> f64 {
    let width = length(&new.get(P::Width)).unwrap_or_else(|| {
        let children = new.children();
        let children = children.iter().filter(|child| !child.is_absolute());
        largest(children.map(|child| content_width(context, child, extent, true)))
    });
    adjust(new, is_outer, width)
}

fn cell_min_width(context: &Context, new: &BoxRef, is_outer: bool) -> f64 {
    let children = new.children();
    let children = children.iter().filter(|child| !child.is_absolute());
    adjust(new, is_outer, largest(children.map(|child| content_width(context, child, Min, true))))
}

fn limit(new: &BoxRef, width: f64) -> f64 {
    let mut min = length(&new.get(P::MinWidth)).unwrap_or(0.0);
    let mut max = length(&new.get(P::MaxWidth)).unwrap_or(f64::INFINITY);
    if let Some(image) = new.image.as_ref().filter(|_| new.is_a(REPLACED))
        && let Some(ratio) = image.intrinsic_size(1.0, new.get(P::FontSize).num()).ratio
    {
        if let Some(height) = length(&new.get(P::MinHeight)) {
            min = min.max(height * ratio);
        }
        if let Some(height) = length(&new.get(P::MaxHeight)) {
            max = max.min(height * ratio);
        }
    }
    min.max(width.min(max))
}

/// Adds the edges on these sides to a width.
pub fn with_edges(new: &BoxRef, mut width: f64, left: bool, right: bool) -> f64 {
    let style = new.style();
    let mut percentages = 0.0;
    let mut add = |property: P| match style.get(property) {
        Value::Dim(value, Unit::Percent) => percentages += value,
        value => width += value.as_num().unwrap_or(0.0),
    };
    if left {
        add(P::MarginLeft);
        add(P::PaddingLeft);
    }
    if right {
        add(P::MarginRight);
        add(P::PaddingRight);
    }
    let collapses = style.is(P::BorderCollapse, "collapse");
    let mut add_border = |side: usize, property: P| {
        let used = &new.border.0[side];
        width += if collapses && !used.is_auto() { used.get() } else { style.num(property) };
    };
    if left {
        add_border(LEFT, P::BorderLeftWidth);
    }
    if right {
        add_border(RIGHT, P::BorderRightWidth);
    }
    if percentages < 100.0 { width / (1.0 - percentages / 100.0) } else { 0.0 }
}

fn adjust(new: &BoxRef, is_outer: bool, width: f64) -> f64 {
    adjust_sides(new, is_outer, width, true, true)
}

fn adjust_sides(new: &BoxRef, is_outer: bool, width: f64, left: bool, right: bool) -> f64 {
    let width = limit(new, width);
    if is_outer { with_edges(new, width, left, right) } else { width }
}

/// How wide the next line is at least.
pub fn smallest_first_line(context: &Context, line: &BoxRef, skip: &Skip) -> f64 {
    let widths = line_widths(context, line, true, false, true, skip, true);
    adjust(line, true, widths.first().copied().unwrap_or(0.0))
}

/// The widths of the lines if all possible breaks, or only the forced ones,
/// are breaks.
fn line_widths(
    context: &Context,
    new: &BoxRef,
    is_outer: bool,
    mut is_line_start: bool,
    is_minimum: bool,
    skip: &Skip,
    is_first_only: bool,
) -> Vec<f64> {
    let mut indent = if new.is_line() { length(&new.get(P::TextIndent)).unwrap_or(0.0) } else { 0.0 };
    let mut found = Vec::new();
    let mut current = 0.0;
    let (start, mut inner) = first_of(skip);
    for child in new.children().iter().skip(start) {
        if child.is_absolute() {
            continue;
        }
        let mut lines = Vec::new();
        if child.is_kind(Kind::Inline) {
            lines = line_widths(context, child, is_outer, is_line_start, is_minimum, &inner, is_first_only);
            if is_first_only {
                lines.truncate(1);
            }
            if let [only] = &mut lines[..] {
                *only = adjust(child, is_outer, *only);
            } else if let [first, .., last] = &mut lines[..] {
                *first = adjust_sides(child, is_outer, *first, true, false);
                *last = adjust_sides(child, is_outer, *last, false, true);
            }
        } else if child.is_text() {
            let whole = child.text();
            let mut text = whole.get(first_of(&inner).0..).unwrap_or_default();
            if is_line_start && child.is_any(P::WhiteSpace, &COLLAPSING) {
                text = text.trim_start_matches(' ');
            }
            if is_minimum && text == " " {
                lines = vec![0.0, 0.0];
            } else {
                let style = child.style();
                let max_width = is_minimum.then_some(0.0);
                let spacing = child.justification_spacing.get();
                let mut resume_at = Some(0);
                while let Some(next) = resume_at {
                    text = &text[next..];
                    let split =
                        split_first_line(text, &style, context.fonts, max_width, spacing, is_line_start, true);
                    lines.push(split.width);
                    resume_at = split.resume_at;
                    if is_first_only {
                        break;
                    }
                }
                if is_first_only && resume_at.is_some_and(|at| at > 0) {
                    current += lines[0];
                    break;
                }
            }
        } else {
            // Lines can break before and after images and the like.
            let width = content_width(context, child, Max, true);
            lines = if is_minimum { vec![0.0, width, 0.0] } else { vec![width] };
        }
        let (Some(&first), Some(&last)) = (lines.first(), lines.last()) else { continue };
        current += first;
        if lines.len() > 1 {
            found.push(current + indent);
            if is_first_only {
                return found;
            }
            indent = 0.0;
            found.extend_from_slice(&lines[1..lines.len() - 1]);
            current = last;
        }
        is_line_start = last == 0.0;
        inner = None;
    }
    found.push(current + indent);
    found
}

fn replaced_width(new: &BoxRef, extent: Extent) -> f64 {
    let width = new.get(P::Width);
    if !width.is("auto") {
        return length(&width).unwrap_or(0.0);
    }
    if extent == Min && percent(&new.get(P::MaxWidth)).is_some() {
        return 0.0;
    }
    let height = length(&new.get(P::Height)).unwrap_or(AUTO);
    default_sizing(intrinsic_size(new), AUTO, height, (300.0, 150.0)).0
}

fn flex_width(context: &Context, new: &BoxRef, extent: Extent, is_outer: bool) -> f64 {
    let children = new.children();
    let items = children.iter().filter(|child| child.is_flex_item.get());
    let widths = items.map(|child| content_width(context, child, extent, true)).collect::<Vec<_>>();
    let is_row = new.get(P::FlexDirection).text().starts_with("row");
    let is_sum = is_row && (extent == Max || new.is(P::FlexWrap, "nowrap"));
    adjust(new, is_outer, if is_sum { pysum(widths) } else { largest(widths) })
}

/// How much of the width of a line comes from spaces at its end.
pub fn trailing_whitespace(context: &Context, new: &BoxRef) -> f64 {
    let mut last = new.clone();
    while last.is_kind(Kind::Inline) || last.is_line() {
        let Some(child) = last.children().last().cloned() else { return 0.0 };
        last = child;
    }
    if !last.is_text() || !last.is_any(P::WhiteSpace, &COLLAPSING) {
        return 0.0;
    }
    let text = last.text();
    let stripped = text.trim_end_matches(' ');
    let style = last.style();
    if style.num(P::FontSize) == 0.0 || stripped.len() == text.len() {
        return 0.0;
    }
    if stripped.is_empty() {
        let spacing = last.justification_spacing.get();
        return split_first_line(&text, &style, context.fonts, None, spacing, true, false).width;
    }
    let mut start = 0;
    let whole = loop {
        let part = split_text(context, &last, None, start, true);
        match part.resume_at {
            Some(next) => start = next,
            None => break part.new,
        }
    };
    let whole = whole.map_or(0.0, |new| new.width.get());
    let without = split_text(context, &last.copy_with_text(stripped), None, start, true).new;
    without.map_or(whole, |new| whole - new.width.get())
}

/// The widths of a table and of its columns.
#[derive(Debug, Default)]
pub struct TableWidths {
    pub min: f64,
    pub max: f64,
    pub outer_min: f64,
    pub outer_max: f64,
    pub columns_min: Vec<f64>,
    pub columns_max: Vec<f64>,
    pub percentages: Vec<f64>,
    /// Whether the columns have fixed widths.
    pub are_fixed: Vec<bool>,
    /// The space between and around the columns.
    pub spacing: f64,
}

fn percentage_contribution(new: &BoxRef) -> f64 {
    let min = percent(&new.get(P::MinWidth)).unwrap_or(0.0);
    let max = percent(&new.get(P::MaxWidth)).unwrap_or(f64::INFINITY);
    min.max(percent(&new.get(P::Width)).unwrap_or(0.0).min(max))
}

/// See <https://www.w3.org/TR/css-tables-3/#computing-the-table-width>
pub fn table_widths(context: &Context, wrapper: &BoxRef) -> Rc<TableWidths> {
    let Some(table) = wrapper.wrapped_table() else { return Rc::default() };
    if let Some(widths) = context.tables.borrow().get(&table) {
        return widths.clone();
    }
    let widths = Rc::new(find_table_widths(context, wrapper, &table));
    context.tables.borrow_mut().insert(table, widths.clone());
    widths
}

fn find_table_widths(context: &Context, wrapper: &BoxRef, table: &BoxRef) -> TableWidths {
    let rows: Vec<BoxRef> = table.children().iter().flat_map(|group| group.children().to_vec()).collect();
    let (mut width, mut height) = (0, 0);
    for (y, row) in rows.iter().enumerate() {
        for cell in row.children().iter() {
            width = width.max(cell.grid_x.get() + cell.colspan.get());
            height = height.max(y + cell.rowspan.get());
        }
    }
    let mut grid: Vec<Vec<Option<BoxRef>>> = vec![vec![None; width]; height];
    for (y, row) in rows.iter().enumerate() {
        for cell in row.children().iter() {
            grid[y][cell.grid_x.get()] = Some(cell.clone());
        }
    }
    let is_separate = table.is(P::BorderCollapse, "separate");
    let gap = table.get(P::BorderSpacing).at(0).num();
    let mut spacing = 0.0;
    if is_separate && width > 0 {
        let used = (0..width).filter(|x| grid.iter().any(|row| row[*x].is_some())).count();
        spacing = gap * (1 + used) as f64;
    }
    if width == 0 || height == 0 {
        table.set_children(Vec::new());
        let outer = |extent| adjust(wrapper, true, block_width(context, table, extent, true));
        return TableWidths {
            min: block_width(context, table, Min, false),
            max: block_width(context, table, Max, false),
            outer_min: outer(Min),
            outer_max: outer(Max),
            spacing,
            ..TableWidths::default()
        };
    }
    let mut groups: Vec<[Option<BoxRef>; 2]> = Vec::new();
    for group in &table.table().column_groups {
        groups.extend(group.children().iter().map(|column| [Some(group.clone()), Some(column.clone())]));
    }
    groups.resize(width, [None, None]);

    let mut columns_min = vec![0.0_f64; width];
    let mut columns_max = vec![0.0_f64; width];
    let mut percentages = vec![0.0_f64; width];
    let mut wide_cells = Vec::new();
    let mut spans = BTreeSet::new();
    for x in 0..width {
        for group in groups[x].iter().flatten() {
            columns_min[x] = columns_min[x].max(content_width(context, group, Min, true));
            columns_max[x] = columns_max[x].max(content_width(context, group, Max, true));
            percentages[x] = percentages[x].max(percentage_contribution(group));
        }
        for cell in grid.iter().filter_map(|row| row[x].as_ref()) {
            if cell.colspan.get() == 1 {
                let min = cell_min_width(context, cell, true);
                let max = min.max(block_width(context, cell, Max, true));
                columns_min[x] = columns_min[x].max(min);
                columns_max[x] = columns_max[x].max(max);
                percentages[x] = percentages[x].max(percentage_contribution(cell));
            } else {
                wide_cells.push(cell.clone());
                spans.insert(cell.colspan.get());
            }
        }
    }

    // Columns get percentages from the wider and wider cells over them.
    let origins: Vec<Vec<Option<usize>>> = grid
        .iter()
        .map(|row| {
            let mut origin = None;
            let cells = row.iter().enumerate();
            cells.map(|(x, cell)| {
                origin = cell.as_ref().map(|_| x).or(origin);
                origin
            })
            .collect()
        })
        .collect();
    let mut contributions: HashMap<(usize, u64), f64> = HashMap::new();
    for span in spans {
        let mut next = Vec::with_capacity(width);
        for x in 0..width {
            let mut contribution = percentages[x];
            if contribution == 0.0 {
                for (row, origins) in grid.iter().zip(&origins) {
                    let Some(origin) = origins[x] else { continue };
                    let Some(cell) = row[origin].as_ref().filter(|cell| cell.colspan.get() == span) else {
                        continue;
                    };
                    let max = columns_max[x];
                    let own = *contributions.entry((cell.address(), max.to_bits())).or_insert_with(|| {
                        let columns = origin..origin + span;
                        let missing = percentage_contribution(cell) - pysum(percentages[columns.clone()].iter().copied());
                        let others: Vec<f64> =
                            columns.filter(|x| percentages[*x] == 0.0).map(|x| columns_max[x]).collect();
                        let count = others.len().max(1) as f64;
                        let sum = pysum(others);
                        missing.max(0.0) * if sum == 0.0 { 1.0 / count } else { max / sum }
                    });
                    contribution = contribution.max(own);
                }
            }
            next.push(contribution);
        }
        percentages = next;
    }

    let is_fixed = |new: &BoxRef| length(&new.get(P::Width)).is_some();
    let are_fixed: Vec<bool> = (0..width)
        .map(|x| {
            let cells = grid.iter().filter_map(|row| row[x].as_ref()).filter(|cell| cell.colspan.get() == 1);
            groups[x].iter().flatten().chain(cells).any(is_fixed)
        })
        .collect();
    let percentages: Vec<f64> = (0..width)
        .map(|x| percentages[x].min(100.0 - pysum(percentages[..x].iter().copied())))
        .collect();

    for cell in &wide_cells {
        let min = content_width(context, cell, Min, true);
        let max = content_width(context, cell, Max, true);
        let columns = cell.grid_x.get()..cell.grid_x.get() + cell.colspan.get();
        let spacing = if is_separate { (cell.colspan.get() - 1) as f64 * gap } else { 0.0 };
        let sum = |widths: &[f64]| pysum(widths[columns.clone()].iter().copied());
        let (sum_min, sum_max) = (sum(&columns_min), sum(&columns_max));
        if min > sum_min + spacing {
            let excess = min - (sum_min + spacing);
            distribute_excess(excess, &mut columns_min, &are_fixed, &percentages, &columns_max, columns.clone());
        }
        if max > sum_max + spacing {
            let excess = max - (sum_max + spacing);
            let old = columns_max.clone();
            distribute_excess(excess, &mut columns_max, &are_fixed, &percentages, &old, columns);
        }
    }

    let with_percentages = |x: &usize| percentages[*x] != 0.0;
    let small = (0..width).filter(with_percentages).map(|x| columns_max[x] / (percentages[x] / 100.0));
    let rest = pysum((0..width).filter(|x| percentages[*x] == 0.0).map(|x| columns_max[x]));
    let rest_percentage = (100.0 - pysum(percentages.iter().copied())) / 100.0;
    let large = match (rest_percentage == 0.0, rest == 0.0) {
        (true, true) => 0.0,
        // As if the number were very large, but not infinite.
        (true, false) => i64::MAX as f64,
        _ => rest / rest_percentage,
    };
    let content_min = spacing + pysum(columns_min.iter().copied());
    let widest = small.fold(pysum(columns_max.iter().copied()).max(large), f64::max);
    let content_max = spacing + widest;
    let own = length(&table.get(P::Width));
    let min = content_min.max(adjust(table, false, own.unwrap_or(content_min)));
    let max = content_max.max(adjust(table, false, own.unwrap_or(content_max)));
    let outer = |width| with_edges(table, with_edges(wrapper, width, true, true), true, true);
    let (outer_min, outer_max) = (outer(min), outer(max));
    TableWidths { min, max, outer_min, outer_max, columns_min, columns_max, percentages, are_fixed, spacing }
}
