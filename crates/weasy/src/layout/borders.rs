//! Collapsed borders of tables.
//! See <https://www.w3.org/TR/CSS21/tables.html#collapsing-borders>

use std::rc::Rc;

use crate::boxes::{BOTTOM, BorderGrid, BorderLine, BoxRef, LEFT, RIGHT, TOP};
use crate::css::color::{Color, Paint};
use crate::css::property::Property as P;
use crate::css::style::Style;

/// The colour that a property gives.
pub fn color(style: &Style, property: P) -> Color {
    let own = |property| match style.get(property).paint() {
        Some(Paint::Color(color)) => Some(color),
        _ => None,
    };
    own(property).or_else(|| own(P::Color)).unwrap_or(Color::BLACK)
}

/// Which border wins. Later ones win if they are greater.
pub type Score = (bool, f64, usize);

/// The scores of borders and what they look like, by row.
type Scored = Vec<Vec<(Score, BorderLine)>>;

/// The properties for the style, the width and the colour, by side.
pub const PROPERTIES: [(P, P, P); 4] = [
    (P::BorderTopStyle, P::BorderTopWidth, P::BorderTopColor),
    (P::BorderRightStyle, P::BorderRightWidth, P::BorderRightColor),
    (P::BorderBottomStyle, P::BorderBottomWidth, P::BorderBottomColor),
    (P::BorderLeftStyle, P::BorderLeftWidth, P::BorderLeftColor),
];

fn style_score(style: &str) -> usize {
    const WEAKEST_FIRST: [&str; 10] =
        ["none", "inset", "groove", "outset", "ridge", "dotted", "dashed", "solid", "double", "hidden"];
    WEAKEST_FIRST.iter().position(|s| *s == style).unwrap_or(0)
}

/// An index that counts from the end if it is negative.
fn wrapped(i: i64, len: usize) -> usize {
    if i < 0 { (len as i64 + i).max(0) as usize } else { i as usize }
}

fn set_one(grid: &mut Scored, style: &Style, side: usize, x: i64, y: usize) {
    let (style_property, width_property, color_property) = PROPERTIES[side];
    let line = style.get(style_property);
    let line = line.text();
    let width = style.num(width_property);
    let score = (line == "hidden", width, style_score(line));
    let Some(row) = grid.get_mut(y) else { return };
    let x = wrapped(x, row.len());
    let Some(old) = row.get_mut(x) else { return };
    // The earlier one wins if they are equal.
    if old.0 < score {
        let line: Rc<str> = match line {
            "inset" => "ridge".into(),
            "outset" => "groove".into(),
            line => line.into(),
        };
        *old = (score, (line, width, color(style, color_property)));
    }
}

/// Finds which borders win, and gives the boxes borders of these widths that
/// are not visible: the grid of borders is drawn on its own.
pub fn collapse(table: &BoxRef, grid_width: usize, grid_height: usize) -> BorderGrid {
    if grid_width == 0 || grid_height == 0 {
        return BorderGrid::default();
    }
    let weak = ((false, 0.0, 0), ("none".into(), 0.0, Color::TRANSPARENT));
    let strong: (Score, BorderLine) = ((true, 0.0, 9), ("hidden".into(), 0.0, Color::TRANSPARENT));
    let mut vertical: Scored = vec![vec![weak.clone(); grid_width + 1]; grid_height];
    let mut horizontal: Scored = vec![vec![weak; grid_width]; grid_height + 1];
    let is_ltr = table.is_ltr();

    let set = |vertical: &mut Scored, horizontal: &mut Scored, new: &BoxRef, x: usize, y: usize, w, h| {
        let style = new.style();
        let (x, w, h): (i64, i64, usize) = (x as i64, w, h);
        // Columns count from the right in tables from right to left.
        let (left, right) = if is_ltr { (x, x + w) } else { (-1 - w - x, -1 - x) };
        for row in y..y + h {
            set_one(vertical, &style, LEFT, left, row);
            set_one(vertical, &style, RIGHT, right, row);
        }
        for i in 0..w {
            let column = if is_ltr { x + i } else { -1 - x - i };
            set_one(horizontal, &style, TOP, column, y);
            set_one(horizontal, &style, BOTTOM, column, y + h);
        }
    };

    let groups = table.children();
    let rows: Vec<BoxRef> = groups.iter().flat_map(|group| group.children().to_vec()).collect();
    for (y, row) in rows.iter().enumerate() {
        for cell in row.children().iter() {
            let (x, colspan, rowspan) = (cell.grid_x.get(), cell.colspan.get() as i64, cell.rowspan.get());
            let first = x as i64;
            // No borders are in a cell.
            for i in 1..colspan {
                let column = if is_ltr { first + i } else { -1 - first - i };
                for row in &mut vertical[y..y + rowspan] {
                    let column = wrapped(column, row.len());
                    row[column] = strong.clone();
                }
            }
            for i in 0..colspan {
                let column = if is_ltr { first + i } else { -1 - first - i };
                for row in &mut horizontal[y + 1..(y + rowspan).max(y + 1)] {
                    let column = wrapped(column, row.len());
                    row[column] = strong.clone();
                }
            }
            set(&mut vertical, &mut horizontal, cell, x, y, colspan, rowspan);
        }
    }
    // Cells win over rows, then groups, columns and the table.
    let width = grid_width as i64;
    for (y, row) in rows.iter().enumerate() {
        set(&mut vertical, &mut horizontal, row, 0, y, width, 1);
    }
    let mut y = 0;
    for group in groups.iter() {
        let count = group.children().len();
        set(&mut vertical, &mut horizontal, group, 0, y, width, count);
        y += count;
    }
    let column_groups = &table.table().column_groups;
    for group in column_groups {
        for column in group.children().iter() {
            set(&mut vertical, &mut horizontal, column, column.grid_x.get(), 0, 1, grid_height);
        }
    }
    for group in column_groups {
        set(&mut vertical, &mut horizontal, group, group.grid_x.get(), 0, group.span() as i64, grid_height);
    }
    set(&mut vertical, &mut horizontal, table, 0, 0, width, grid_height);

    let widest =
        |lines: &mut dyn Iterator<Item = &(Score, BorderLine)>| lines.map(|(_, line)| line.1).fold(0.0, f64::max);
    let widest_vertical =
        |x: i64, y1: usize, y2: usize| widest(&mut vertical[y1..y2].iter().map(|row| &row[wrapped(x, row.len())]));
    let widest_horizontal = |x1: usize, y: usize, x2: usize| widest(&mut horizontal[y][x1..x2].iter());
    let remove = |new: &BoxRef| (0..4).for_each(|side| new.border.set(side, 0.0));
    groups.iter().for_each(remove);
    for (y, row) in rows.iter().enumerate() {
        remove(row);
        for cell in row.children().iter() {
            let (x, colspan, rowspan) = (cell.grid_x.get(), cell.colspan.get(), cell.rowspan.get());
            let (x1, x2) = if is_ltr { (x, x + colspan) } else { (grid_width - colspan - x, grid_width - x) };
            cell.border.set(TOP, widest_horizontal(x1, y, x2) / 2.0);
            cell.border.set(BOTTOM, widest_horizontal(x1, y + rowspan, x2) / 2.0);
            cell.border.set(LEFT, widest_vertical(x1 as i64, y, y + rowspan) / 2.0);
            cell.border.set(RIGHT, widest_vertical(x2 as i64, y, y + rowspan) / 2.0);
        }
    }
    for group in column_groups {
        remove(group);
        group.children().iter().for_each(remove);
    }
    table.border.set(TOP, widest_horizontal(0, 0, grid_width) / 2.0);
    table.border.set(BOTTOM, widest_horizontal(0, grid_height, grid_width) / 2.0);
    // Only the first row counts for the sides of the table.
    table.border.set(LEFT, widest_vertical(0, 0, 1) / 2.0);
    table.border.set(RIGHT, widest_vertical(width, 0, 1) / 2.0);

    let lines = |grid: Scored| {
        grid.into_iter().map(|row| row.into_iter().map(|(score, line)| (line, score)).collect()).collect()
    };
    BorderGrid { vertical: lines(vertical), horizontal: lines(horizontal) }
}
