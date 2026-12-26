//! Pages as drawing instructions.

mod border;
mod color;
mod marks;
mod stacking;
pub mod text;

use std::rc::Rc;

use border::{draw_border, draw_line, draw_outline, rounded_box, set_mask_border};
use stacking::{Child, Context, Part};
use text::draw_text;

use crate::boxes::*;
use crate::css::color::Color;
use crate::css::property::Property as P;
use crate::css::value::Value;
use crate::layout::background::{Background, LayerImage};
use crate::layout::replaced::drawn_area;
use crate::matrix::Matrix;
use crate::pdf::canvas::Canvas;

pub fn draw_page(page: &BoxRef, canvas: &Canvas) {
    let context = Context::of_page(page);
    let background = page.background.borrow().clone();
    if let Some(background) = &background {
        draw_background(canvas, background, Some(page), true);
    }
    set_mask_border(canvas, page);
    if let Some(background) = &*page.canvas_background.borrow() {
        draw_background(canvas, background, Some(page), false);
    }
    draw_border(canvas, &Part { new: page.clone(), children: Vec::new() });
    draw_context(canvas, page, &context);
}

fn draw_context(outer: &Canvas, page: &BoxRef, context: &Context) {
    outer.stacked(|| {
        let part = &context.part;
        let new = &part.new;
        // What the page does with parts outside of it is said by the root.
        if new.is_root.get() && !page.is(P::Overflow, "visible") {
            rounded_box(outer, &page.rounded_padding_box());
            outer.clip(false);
        }
        let clip = new.get(P::Clip);
        if new.is_absolute() && !clip.items().is_empty() {
            let side = |i: usize, default: f64| clip.at(i).as_num().unwrap_or(default);
            let (top, right) = (side(0, 0.0), side(1, 0.0));
            let (bottom, left) = (side(2, new.border_height()), side(3, new.border_width()));
            // As in the reference, which takes the right side for the left.
            outer.rectangle([new.border_box_x() + right, new.border_box_y() + top, left - right, bottom - top]);
            outer.clip(false);
        }
        let opacity = new.get(P::Opacity).num();
        let group = (opacity < 1.0).then(|| outer.add_group(outer.page_rectangle));
        let canvas = group.as_ref().unwrap_or(outer);
        if let Some(matrix) = new.transformation.get() {
            if matrix.determinant() == 0.0 {
                return;
            }
            canvas.transform(matrix);
        }
        let has_own_background = new.is_a(BLOCK) // as in the text of the standard
            || matches!(new.kind, Kind::Margin | Kind::InlineBlock | Kind::Cell)
            || new.is_a(FLEX_CONTAINER)
            || new.is_a(REPLACED);
        if has_own_background {
            set_mask_border(canvas, new);
            draw_own_background(canvas, new);
            draw_border(canvas, part);
        }
        canvas.stacked(|| draw_content(canvas, page, context));
        draw_outline(canvas, part);
        if let Some(group) = &group {
            outer.stacked(|| {
                let name = if opacity <= 0.0 { "0".to_owned() } else { pyext::float_repr(opacity) };
                outer.set_named_alpha(&name, opacity, true, true);
                outer.draw_x_object(&group.id);
            });
        }
    });
}

fn draw_content(canvas: &Canvas, page: &BoxRef, context: &Context) {
    let part = &context.part;
    let new = &part.new;
    if !new.is(P::Overflow, "visible") && !new.is_kind(Kind::Page) {
        rounded_box(canvas, &new.rounded_padding_box());
        canvas.clip(false);
    }
    let [below, same, above] = context.levels();
    let draw_all = |contexts: &[Context]| contexts.iter().for_each(|context| draw_context(canvas, page, context));
    draw_all(below);
    for block in &context.blocks {
        set_mask_border(canvas, &block.new);
        if block.new.is_a(TABLE) {
            draw_table(canvas, block);
        } else {
            draw_own_background(canvas, &block.new);
            draw_border(canvas, block);
        }
    }
    draw_all(&context.floats);
    let (clip, none) = (Value::Word("clip".into()), Value::Word("none".into()));
    if new.is_kind(Kind::Inline) {
        draw_inline(canvas, page, part, 0.0, &clip, &none);
    }
    for block in std::iter::once(part).chain(&context.blocks_and_cells) {
        if block.new.is_a(REPLACED) {
            draw_replaced(canvas, &block.new);
        } else if let Some(Child::Part(last)) = block.children.last()
            && last.new.is_line()
        {
            for child in &block.children {
                match child {
                    Child::Part(line) => draw_inline(canvas, page, line, 0.0, &clip, &none),
                    Child::Context(context) => draw_context(canvas, page, context),
                }
            }
        }
    }
    draw_all(same);
    draw_all(above);
}

fn draw_own_background(canvas: &Canvas, new: &BoxRef) {
    if let Some(background) = &*new.background.borrow() {
        draw_background(canvas, background, None, false);
    }
}

/// Draws a background. `page` is given for the backgrounds of a whole page.
fn draw_background(canvas: &Canvas, background: &Background, page: Option<&BoxRef>, has_marks: bool) {
    let Some(last) = background.layers.last() else { return };
    canvas.stacked(|| {
        if page.is_none() {
            last.clipped_boxes.iter().for_each(|area| rounded_box(canvas, area));
            canvas.clip(false);
        }
        if background.color.alpha > 0.0 {
            canvas.stacked(|| {
                canvas.set_color(background.color, false);
                canvas.rectangle(last.painting_area);
                canvas.clip(false);
                canvas.rectangle(last.painting_area);
                canvas.fill(false);
            });
        }
        let is_smooth = background.image_rendering.is("auto");
        for layer in background.layers.iter().rev() {
            if let Some(image) = &layer.image {
                draw_background_image(canvas, image, layer.painting_area, is_smooth);
            }
        }
        if let Some(page) = page.filter(|_| has_marks) {
            draw_marks(canvas, page, last.painting_area);
        }
    });
}

fn draw_marks(canvas: &Canvas, page: &BoxRef, [x, y, width, height]: [f64; 4]) {
    let marks = page.get(P::Marks);
    let (has_crop, has_cross) = (marks.has("crop"), marks.has("cross"));
    if !(has_crop || has_cross) || width == 0.0 || height == 0.0 {
        return;
    }
    let bleed = [P::BleedTop, P::BleedRight, P::BleedBottom, P::BleedLeft].map(|side| page.get(side).num());
    if let Some(image) = marks::image(width, height, bleed, has_crop, has_cross) {
        let group = canvas.add_group(canvas.page_rectangle);
        group.translate(x, y);
        image.draw(&group, width, height, false);
        canvas.draw_x_object(&group.id);
    }
}

/// How far images are from each other in one direction. The position is only
/// used if there is no space between them.
fn step(repeat: &str, length: f64, painting: f64, positioning: f64, position: &mut f64) -> f64 {
    match repeat {
        // Far enough to not see it again.
        "no-repeat" => length.max(2.0 * painting),
        "space" => {
            let count = (positioning / length).floor();
            if count >= 2.0 {
                *position = 0.0;
                (positioning - length) / (count - 1.0)
            } else {
                positioning
            }
        }
        _ => length,
    }
}

fn draw_background_image(canvas: &Canvas, layer: &LayerImage, painting: [f64; 4], is_smooth: bool) {
    let (width, height) = layer.size;
    if width == 0.0 || height == 0.0 {
        return;
    }
    let [left, top, whole_width, whole_height] = layer.positioning_area;
    let (mut x, mut y) = layer.position;
    let (repeat_x, repeat_y) = (layer.repeat.at(0).text(), layer.repeat.at(1).text());
    if repeat_x == "no-repeat" && repeat_y == "no-repeat" {
        canvas.rectangle(painting);
        canvas.clip(false);
        let group = canvas.add_group(canvas.page_rectangle);
        group.translate(x + left, y + top);
        layer.image.draw(&group, width, height, is_smooth);
        canvas.draw_x_object(&group.id);
        return;
    }
    let step_x = step(repeat_x, width, painting[2], whole_width, &mut x);
    let step_y = step(repeat_y, height, painting[3], whole_height, &mut y);
    let matrix = Matrix::translation(x + left, y + top).then(&canvas.matrix());
    let pattern = canvas.add_pattern([0.0, 0.0, width, height], (step_x, step_y), matrix);
    let group = pattern.add_group([0.0, 0.0, step_x, step_y]);
    canvas.stacked(|| {
        layer.image.draw(&group, width, height, is_smooth);
        pattern.draw_x_object(&group.id);
        canvas.set_pattern(&pattern, false);
        canvas.rectangle(painting);
        canvas.fill(false);
    });
}

fn draw_table(canvas: &Canvas, part: &Rc<Part>) {
    let table = &part.new;
    draw_own_background(canvas, table);
    for group in &table.table().column_groups {
        draw_own_background(canvas, group);
        group.children().iter().for_each(|column| draw_own_background(canvas, column));
    }
    let collapses = table.is(P::BorderCollapse, "collapse");
    let is_shown = |cell: &BoxRef| cell.is(P::EmptyCells, "show") || !cell.is_empty.get();
    for group in part.parts() {
        draw_own_background(canvas, &group.new);
        for row in group.parts() {
            draw_own_background(canvas, &row.new);
            for cell in row.parts().filter(|cell| collapses || is_shown(&cell.new)) {
                draw_own_background(canvas, &cell.new);
            }
        }
    }
    if collapses {
        draw_collapsed_borders(canvas, part);
        return;
    }
    draw_border(canvas, part);
    for cell in part.parts().flat_map(|group| group.parts()).flat_map(|row| row.parts()) {
        if is_shown(&cell.new) {
            draw_border(canvas, cell);
        }
    }
}

fn draw_collapsed_borders(canvas: &Canvas, part: &Rc<Part>) {
    let table = part.new.table();
    let rows: Vec<&BoxRef> = part.parts().flat_map(|group| group.parts()).map(|row| &row.new).collect();
    let (Some(last_row), Some(last_width)) = (rows.last(), table.column_widths.last()) else { return };
    let Some(borders) = &table.borders else { return };
    let mut xs = table.column_positions.clone();
    let mut ys: Vec<f64> = rows.iter().map(|row| row.position_y.get()).collect();
    let (height, width) = (ys.len(), table.column_widths.len());
    ys.push(ys[height - 1] + last_row.height.get());
    let Some(last_x) = xs.last().copied() else { return };
    xs.push(last_x + last_width);
    let count = |group: Option<&Rc<Part>>, is_kind: fn(&BoxRef) -> bool| {
        group.filter(|group| is_kind(&group.new)).map_or(0, |group| group.parts().count())
    };
    let header = count(part.parts().next(), |group| group.is_header.get());
    let footer = count(part.parts().last(), |group| group.is_footer.get());
    let skipped = if table.skipped_rows > 0 { table.skipped_rows as i64 - header as i64 } else { 0 };
    // Where a row or a line between rows is in the grid of the whole table.
    let row_number = |y: usize, is_line: bool| {
        let line = usize::from(is_line);
        if header > 0 && y < header + line {
            y
        } else if footer > 0 && y + footer + line >= height {
            y + borders.vertical.len() - height
        } else {
            (y as i64 + skipped).max(0) as usize
        }
    };
    type Lines = [Vec<(BorderLine, crate::layout::borders::Score)>];
    let line_at = |lines: &Lines, x: usize, y: usize, is_line: bool| {
        lines.get(row_number(y, is_line)).and_then(|row| row.get(x)).cloned()
    };
    let half = |line: Option<(BorderLine, _)>| line.map_or(0.0, |((_, width, _), _): (BorderLine, _)| width);
    // Half of the widest of two lines that end at a point.
    let half_vertical = |x: usize, y: usize| {
        let above = y.checked_sub(1).and_then(|y| line_at(&borders.vertical, x, y, false));
        let below = (y < height).then(|| line_at(&borders.vertical, x, y, false)).flatten();
        half(above).max(half(below)) / 2.0
    };
    let half_horizontal = |x: usize, y: usize| {
        let before = x.checked_sub(1).and_then(|x| line_at(&borders.horizontal, x, y, true));
        let after = (x < width).then(|| line_at(&borders.horizontal, x, y, true)).flatten();
        half(before).max(half(after)) / 2.0
    };
    // The order, the style, the width, the colour, the side and the area.
    type Segment = ((bool, f64, usize), Rc<str>, f64, Color, usize, [f64; 4]);
    let mut segments: Vec<Segment> = Vec::new();
    let is_visible = |line: &(BorderLine, _)| line.0.1 != 0.0 && line.0.2.alpha != 0.0;
    let add_vertical = |segments: &mut Vec<_>, x: usize, y: usize| {
        let Some(line) = line_at(&borders.vertical, x, y, false).filter(is_visible) else { return };
        let ((style, width, color), score) = line;
        let (mut top, mut bottom) = (ys[y], ys[y + 1]);
        if y != 0 || !table.skips_border_top {
            top -= half_horizontal(x, y);
        }
        if y != height - 1 || !table.skips_border_bottom {
            bottom += half_horizontal(x, y + 1);
        }
        segments.push((score, style, width, color, LEFT, [xs[x], top, xs[x] + 0.0, top + (bottom - top)]));
    };
    let add_horizontal = |segments: &mut Vec<_>, x: usize, y: usize| {
        if y == 0 && table.skips_border_top || y == height && table.skips_border_bottom {
            return;
        }
        let Some(line) = line_at(&borders.horizontal, x, y, true).filter(is_visible) else { return };
        let ((style, width, color), score) = line;
        let left = xs[x] - half_vertical(x, y);
        let right = xs[x + 1] + half_vertical(x + 1, y);
        segments.push((score, style, width, color, TOP, [left, ys[y], left + (right - left), ys[y] + 0.0]));
    };
    for x in 0..width {
        add_horizontal(&mut segments, x, 0);
    }
    for y in 0..height {
        add_vertical(&mut segments, 0, y);
        for x in 0..width {
            add_vertical(&mut segments, x + 1, y);
            add_horizontal(&mut segments, x, y + 1);
        }
    }
    // Stronger ones are above others.
    segments.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    for (_, style, width, color, side, line) in segments {
        canvas.stacked(|| draw_line(canvas, line, width, &style, color::styled(&style, color, side), 0.0));
    }
}

fn draw_replaced(canvas: &Canvas, new: &BoxRef) {
    let Some(image) = &new.image else { return };
    if !new.is(P::Visibility, "visible") || new.width.get() == 0.0 || new.height.get() == 0.0 {
        return;
    }
    let (width, height, x, y) = drawn_area(new);
    if width <= 0.0 || height <= 0.0 {
        return;
    }
    canvas.stacked(|| {
        canvas.set_named_alpha("1", 1.0, true, false);
        canvas.translate(x, y);
        canvas.stacked(|| image.draw(canvas, width, height, new.is(P::ImageRendering, "auto")));
    });
}

fn draw_inline(
    canvas: &Canvas,
    page: &BoxRef,
    part: &Rc<Part>,
    offset_x: f64,
    text_overflow: &Value,
    block_ellipsis: &Value,
) {
    let new = &part.new;
    set_mask_border(canvas, new);
    draw_own_background(canvas, new);
    draw_border(canvas, part);
    if new.is_a(REPLACED) {
        draw_replaced(canvas, new);
        return;
    }
    if !new.is_line() && !new.is_kind(Kind::Inline) {
        crate::fail(if new.is_text() {
            "draw_text() missing 1 required positional argument: 'block_ellipsis'"
        } else {
            ""
        });
        return;
    }
    let own = (new.text_overflow.borrow().clone(), new.block_ellipsis.borrow().clone());
    let (text_overflow, block_ellipsis) =
        if new.is_line() { (&own.0, &own.1) } else { (text_overflow, block_ellipsis) };
    let none = Value::Word("none".into());
    for (i, child) in part.children.iter().enumerate() {
        // Only the last one can end with an ellipsis.
        let ellipsis = if i + 1 == part.children.len() { block_ellipsis } else { &none };
        match child {
            Child::Context(context) => draw_context(canvas, page, context),
            Child::Part(child) => {
                let offset_x = offset_x + child.new.position_x.get() - new.position_x.get();
                if child.new.is_text() {
                    draw_text(canvas, &child.new, offset_x, text_overflow, ellipsis);
                } else {
                    draw_inline(canvas, page, child, offset_x, text_overflow, ellipsis);
                }
            }
        }
    }
}
