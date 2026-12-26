//! Borders, outlines and other lines.

use std::f64::consts::PI;

use super::color::{Colors, has_two_colors, styled};
use super::stacking::Part;
use crate::boxes::{BLOCK_CONTAINER, BOTTOM, BoxRef, LEFT, RIGHT, Rounded, TOP};
use crate::css::color::Color;
use crate::css::property::Property as P;
use crate::css::value::{Unit, Value};
use crate::images::Image;
use crate::layout::borders::{PROPERTIES, color};
use crate::layout::percent::percentage;
use crate::layout::replaced::default_sizing;
use crate::pdf::canvas::Canvas;

const RADII: [(f64, f64); 4] = [(0.0, 0.0); 4];

/// A division that Python would not do by zero.
fn divide(a: f64, b: f64) -> f64 {
    if b == 0.0 {
        crate::fail("float division by zero");
    }
    a / b
}

pub fn rounded_box(canvas: &Canvas, area: &Rounded) {
    let Rounded { x, y, width: w, height: h, radii } = *area;
    if radii.iter().all(|(rx, ry)| *rx == 0.0 || *ry == 0.0) {
        canvas.rectangle([x, y, w, h]);
        return;
    }
    const R: f64 = 0.45;
    let [tl, tr, br, bl] = radii;
    canvas.move_to(x + tl.0, y);
    canvas.line_to(x + w - tr.0, y);
    canvas.curve_to([x + w - tr.0 * R, y, x + w, y + tr.1 * R, x + w, y + tr.1]);
    canvas.line_to(x + w, y + h - br.1);
    canvas.curve_to([x + w, y + h - br.1 * R, x + w - br.0 * R, y + h, x + w - br.0, y + h]);
    canvas.line_to(x + bl.0, y + h);
    canvas.curve_to([x + bl.0 * R, y + h, x, y + h - bl.1 * R, x, y + h - bl.1]);
    canvas.line_to(x, y + tl.1);
    canvas.curve_to([x, y + tl.1 * R, x + tl.0 * R, y, x + tl.0, y]);
}

pub fn set_mask_border(canvas: &Canvas, new: &BoxRef) {
    if new.get(P::MaskBorderSource).at(0).is("none") {
        return;
    }
    let Some(image) = new.mask_border_image.borrow().clone() else { return };
    let Rounded { x, y, width, height, .. } = new.rounded_border_box();
    let mask = canvas.set_mask([x, y, width, height], new.get(P::MaskBorderMode).text());
    let properties = [P::MaskBorderSlice, P::MaskBorderRepeat, P::MaskBorderOutset, P::MaskBorderWidth];
    draw_image(new, &mask, &image, properties);
}

pub fn draw_border(canvas: &Canvas, part: &Part) {
    let new = &part.new;
    if !new.is(P::Visibility, "visible") {
        return;
    }
    let has_columns =
        new.is_a(BLOCK_CONTAINER) && !(new.is(P::ColumnWidth, "auto") && new.is(P::ColumnCount, "auto"));
    let rule_width = new.get(P::ColumnRuleWidth).num();
    if has_columns && rule_width != 0.0 {
        draw_column_rules(canvas, part, rule_width);
    }
    if !new.get(P::BorderImageSource).at(0).is("none")
        && let Some(image) = new.border_image.borrow().clone()
    {
        let properties = [P::BorderImageSlice, P::BorderImageRepeat, P::BorderImageOutset, P::BorderImageWidth];
        draw_image(new, canvas, &image, properties);
        return;
    }
    let widths = [TOP, RIGHT, BOTTOM, LEFT].map(|side| new.border.get(side));
    if widths == [0.0; 4] {
        return;
    }
    let style = new.style();
    let colors = PROPERTIES.map(|(_, _, property)| color(&style, property));
    let lines: [Value; 4] = std::array::from_fn(|side| {
        // Transparent borders have none.
        if colors[side].alpha == 0.0 { Value::None } else { style.get(PROPERTIES[side].0) }
    });
    let is_simple = lines.iter().all(|line| line.is("solid")) || lines.iter().all(|line| line.is("double"));
    if is_simple && colors.iter().all(|color| *color == colors[0]) && !widths.contains(&0.0) {
        draw_rounded_border(canvas, new, lines[0].text(), [colors[0]; 2]);
        return;
    }
    for side in [BOTTOM, LEFT, RIGHT, TOP] {
        if widths[side] == 0.0 {
            continue;
        }
        let line = lines[side].text();
        canvas.stacked(|| {
            let area = new.rounded_border_box();
            clip_segment(canvas, line, side, [area.x, area.y, area.width, area.height], widths, area.radii);
            draw_rounded_border(canvas, new, line, styled(line, colors[side], side));
        });
    }
}

fn draw_column_rules(canvas: &Canvas, part: &Part, width: f64) {
    let style = part.new.style();
    let widths = [0.0, 0.0, 0.0, width];
    let mut is_first = true;
    for child in part.parts().map(|part| &part.new) {
        if child.is(P::ColumnSpan, "all") {
            is_first = true;
            continue;
        }
        if is_first {
            is_first = false;
            continue;
        }
        canvas.stacked(|| {
            let line = style.get(P::ColumnRuleStyle);
            let line = line.text();
            let gap = match style.get(P::ColumnGap) {
                gap if gap.is("normal") => style.num(P::FontSize),
                gap => percentage(&gap, part.new.width.get()),
            };
            let x = child.position_x.get() - (width + gap) / 2.0;
            let area = [x, child.position_y.get(), width, child.height.get()];
            clip_segment(canvas, line, LEFT, area, widths, RADII);
            draw_rectangle(canvas, area, widths, line, styled(line, color(&style, P::ColumnRuleColor), LEFT));
        });
    }
}

/// How an image is repeated in one direction.
#[derive(Default)]
struct Repeat {
    count: usize,
    scale: f64,
    space: f64,
}

fn repeat(kind: &str, length: f64, slice: f64, scale: f64) -> Repeat {
    match kind {
        "repeat" => Repeat { count: (length / slice / scale).ceil().max(0.0) as usize, scale, space: 0.0 },
        "space" => {
            let count = (length / slice / scale).floor();
            // One more space than images.
            let space = (length / scale - count * slice) / (count + 1.0);
            Repeat { count: count.max(0.0) as usize, scale, space }
        }
        "round" => {
            let count = (length / slice / scale).round_ties_even().max(1.0);
            Repeat { count: count as usize, scale: length / (count * slice), space: 0.0 }
        }
        _ => Repeat { count: 1, scale: length / slice, space: 0.0 },
    }
}

/// Draws an image as a border. `properties` are how it is sliced and
/// repeated, how far it is outside, and how wide it is.
fn draw_image(new: &BoxRef, canvas: &Canvas, image: &Image, properties: [P; 4]) {
    let [slices, repeats, outsets, widths] = properties.map(|property| new.get(property));
    let own = image.intrinsic_size(new.get(P::ImageResolution).num(), new.get(P::FontSize).num());
    let default = (new.border_width(), new.border_height());
    let (own_width, own_height) = default_sizing(own, f64::NAN, f64::NAN, default);
    let is_smooth = new.is(P::ImageRendering, "auto");
    let own_size = |side: usize| if side == TOP || side == BOTTOM { own_height } else { own_width };
    let slice: [f64; 4] = std::array::from_fn(|side| match slices.at(side) {
        Value::Dim(percent, Unit::Percent) => percent.min(100.0) / 100.0 * own_size(side),
        number => number.num().min(own_size(side)),
    });
    let Rounded { mut x, mut y, width: mut w, height: mut h, .. } = new.rounded_border_box();
    let inner = new.rounded_padding_box();
    let (left, top) = (inner.x - x, inner.y - y);
    let mut border = [top, w - inner.width - left, h - inner.height - top, left];
    let outset: [f64; 4] = std::array::from_fn(|side| match outsets.at(side) {
        Value::Dim(factor, Unit::None) => factor * border[side],
        length => length.num(),
    });
    x -= outset[LEFT];
    y -= outset[TOP];
    w += outset[LEFT] + outset[RIGHT];
    h += outset[TOP] + outset[BOTTOM];
    for (side, border) in border.iter_mut().enumerate() {
        *border = match widths.at(side) {
            width if width.is("auto") => slice[side],
            Value::Dim(percent, Unit::Percent) => {
                percent / 100.0 * if side == TOP || side == BOTTOM { h } else { w }
            }
            Value::Dim(length, Unit::Px) => *length,
            factor => factor.num() * *border,
        };
    }

    let draw = |area: [f64; 4], part: [f64; 4], repeats: [&str; 2], scales: [f64; 2]| -> (f64, f64) {
        let [x, y, width, height] = area;
        let [slice_x, slice_y, slice_width, slice_height] = part;
        let scale = |given: f64, length: f64, slice: f64| {
            if given != 0.0 {
                given
            } else if length != 0.0 && slice != 0.0 {
                length / slice
            } else {
                1.0
            }
        };
        let across = if own_width == 0.0 || width == 0.0 || slice_width == 0.0 {
            None
        } else {
            Some(repeat(repeats[0], width, slice_width, scale(scales[0], height, slice_height)))
        };
        let down = if own_height == 0.0 || height == 0.0 || slice_height == 0.0 {
            None
        } else {
            Some(repeat(repeats[1], height, slice_height, scale(scales[1], width, slice_width)))
        };
        let (across, down) = (across.unwrap_or_default(), down.unwrap_or_default());
        if across.scale == 0.0 || down.scale == 0.0 {
            return (across.scale, down.scale);
        }
        let offset_x = own_width * across.scale * slice_x / own_width;
        let offset_y = own_height * down.scale * slice_y / own_height;
        canvas.stacked(|| {
            canvas.rectangle(area);
            canvas.clip(false);
            canvas.translate(x - offset_x + across.space, y - offset_y + down.space);
            canvas.scale(across.scale, down.scale);
            for i in 0..across.count {
                for j in 0..down.count {
                    canvas.stacked(|| {
                        canvas.translate(
                            i as f64 * (slice_width + across.space),
                            j as f64 * (slice_height + down.space),
                        );
                        canvas.rectangle([offset_x / across.scale, offset_y / down.scale, slice_width, slice_height]);
                        canvas.clip(false);
                        image.draw(canvas, own_width, own_height, is_smooth);
                    });
                }
            }
        });
        (across.scale, down.scale)
    };
    let stretch = ["stretch"; 2];
    let none = [0.0; 2];
    let (right_x, bottom_y) = (x + w - border[RIGHT], y + h - border[BOTTOM]);
    let (slice_right, slice_bottom) = (own_width - slice[RIGHT], own_height - slice[BOTTOM]);
    let corner = |x, y, side_x: usize, side_y: usize, slice_x, slice_y| {
        let part = [slice_x, slice_y, slice[side_x], slice[side_y]];
        draw([x, y, border[side_x], border[side_y]], part, stretch, none)
    };
    let (scale_left, scale_top) = corner(x, y, LEFT, TOP, 0.0, 0.0);
    corner(right_x, y, RIGHT, TOP, slice_right, 0.0);
    let (scale_right, scale_bottom) = corner(right_x, bottom_y, RIGHT, BOTTOM, slice_right, slice_bottom);
    corner(x, bottom_y, LEFT, BOTTOM, 0.0, slice_bottom);

    let (repeat_x, repeat_y) = (repeats.at(0).text(), repeats.at(1).text());
    let (middle_x, middle_y) = (x + border[LEFT], y + border[TOP]);
    let (middle_width, middle_height) = (w - border[LEFT] - border[RIGHT], h - border[TOP] - border[BOTTOM]);
    let part_width = own_width - slice[LEFT] - slice[RIGHT];
    let part_height = own_height - slice[TOP] - slice[BOTTOM];
    let has_middle_x = slice[LEFT] + slice[RIGHT] < own_width;
    let has_middle_y = slice[TOP] + slice[BOTTOM] < own_height;
    if has_middle_x {
        let repeats = [repeat_x, "stretch"];
        let part = [slice[LEFT], 0.0, part_width, slice[TOP]];
        draw([middle_x, y, middle_width, border[TOP]], part, repeats, none);
        let part = [slice[LEFT], slice_bottom, part_width, slice[BOTTOM]];
        draw([middle_x, bottom_y, middle_width, border[BOTTOM]], part, repeats, none);
    }
    if has_middle_y {
        let repeats = ["stretch", repeat_y];
        let part = [slice_right, slice[TOP], slice[RIGHT], part_height];
        draw([right_x, middle_y, border[RIGHT], middle_height], part, repeats, none);
        let part = [0.0, slice[TOP], slice[LEFT], part_height];
        draw([x, middle_y, border[LEFT], middle_height], part, repeats, none);
    }
    if slices.at(4).is("fill") && has_middle_x && has_middle_y {
        let first = |a: f64, b: f64| if a != 0.0 { a } else { b };
        draw(
            [middle_x, middle_y, middle_width, middle_height],
            [slice[LEFT], slice[TOP], part_width, part_height],
            [repeat_x, repeat_y],
            [first(scale_left, scale_right), first(scale_top, scale_bottom)],
        );
    }
}

/// Where the borders of two sides meet: at a rounded corner, or at the inner
/// corner.
fn meeting_point(outer: (f64, f64), inner: (f64, f64)) -> ((f64, f64), bool) {
    if outer.0.abs() > inner.0.abs() && outer.1.abs() > inner.1.abs() { (outer, true) } else { (inner, false) }
}

/// About how long half of a corner is.
fn corner_half_length(a: f64, b: f64) -> f64 {
    let x = divide(a - b, a + b);
    PI / 8.0 * (a + b) * (1.0 + 3.0 * x * x / (10.0 + (4.0 - 3.0 * x * x).sqrt()))
}

/// Restricts drawing to one side of a border, and to its dots or dashes.
fn clip_segment(
    canvas: &Canvas,
    style: &str,
    side: usize,
    area: [f64; 4],
    widths: [f64; 4],
    radii: [(f64, f64); 4],
) {
    let [x, y, w, h] = area;
    let [(tlh, tlv), (trh, trv), (brh, brv), (blh, blv)] = radii;
    let [bt, br, bb, bl] = widths;
    let width = widths[side];
    let is_horizontal = side == TOP || side == BOTTOM;
    let top_left = || meeting_point((tlh, tlv), (bl, bt));
    let top_right = || meeting_point((-trh, trv), (-br, bt));
    let bottom_left = || meeting_point((blh, -blv), (bl, -bb));
    let bottom_right = || meeting_point((-brh, -brv), (-br, -bb));
    let (first, second, way, angle, main) = match side {
        TOP => (top_left(), top_right(), 1.0, 1.0, y),
        RIGHT => (top_right(), bottom_right(), 1.0, 2.0, x + w),
        BOTTOM => (bottom_left(), bottom_right(), -1.0, 3.0, y + h),
        _ => (top_left(), bottom_left(), -1.0, 4.0, x),
    };
    let (((px1, py1), is_rounded_1), ((px2, py2), is_rounded_2)) = (first, second);
    let ((a1, b1), (a2, b2), line_length, mut length);
    if is_horizontal {
        (a1, b1) = (px1 - bl / 2.0, way * py1 - width / 2.0);
        (a2, b2) = (-px2 - br / 2.0, way * py2 - width / 2.0);
        line_length = w - px1 + px2;
        length = w;
        canvas.move_to(x + w, main);
        canvas.line_to(x, main);
        canvas.line_to(x + px1, main + py1);
        canvas.line_to(x + w + px2, main + py2);
    } else {
        (a1, b1) = (-way * px1 - width / 2.0, py1 - bt / 2.0);
        (a2, b2) = (-way * px2 - width / 2.0, -py2 - bb / 2.0);
        line_length = h - py1 + py2;
        length = h;
        canvas.move_to(main, y + h);
        canvas.line_to(main, y);
        canvas.line_to(main + px1, y + py1);
        canvas.line_to(main + px2, y + h + py2);
    }
    if matches!(style, "dotted" | "dashed") {
        let mut dash = if style == "dotted" { width } else { 3.0 * width };
        if is_rounded_1 || is_rounded_2 {
            let half_1 = corner_half_length(a1, b1);
            let half_2 = corner_half_length(a2, b2);
            length = line_length + half_1 + half_2;
            let count = divide(length, dash).round_ties_even();
            let even = count + count.rem_euclid(2.0);
            dash = divide(length, if is_rounded_1 && is_rounded_2 { even } else { even - 0.5 });
            let dashes = |half: f64| divide(half - dash / 2.0, dash).ceil() as i64;
            let line = divide(line_length, dash).floor() as i64;

            // Draws the dashes of a corner, and tells where the others start.
            let draw_dots = |dashes: i64, line: i64, way: f64, x: f64, y: f64, px: f64, py: f64, half: f64| {
                if dashes == 0 {
                    return (line + 1, 0.0);
                }
                let end = angle * PI / 2.0;
                let at = |i: f64| ((2.0 * angle - way) + i * way * dash / half) / 4.0 * PI;
                let (mut angle_1, mut angle_2) = (f64::NAN, f64::NAN);
                let mut i = 0;
                while i < dashes {
                    let from = i as f64 + 0.5;
                    angle_1 = at(from);
                    let next = at(from + 1.0);
                    angle_2 = if way > 0.0 { next.min(end) } else { next.max(end) };
                    if is_horizontal {
                        canvas.move_to(x + px, main + py);
                        canvas.line_to(x + px - way * px * 1.0 / angle_2.tan(), main);
                        canvas.line_to(x + px - way * px * 1.0 / angle_1.tan(), main);
                    } else {
                        canvas.move_to(main + px, y + py);
                        canvas.line_to(main, y + py + way * py * angle_2.tan());
                        canvas.line_to(main, y + py + way * py * angle_1.tan());
                    }
                    if angle_2 == end {
                        return (line + 1, (angle_1 - angle_2) / (next - angle_1));
                    }
                    i += 2;
                }
                (line, 1.0 - (end - angle_2) / (angle_2 - angle_1))
            };
            let (line, offset) = draw_dots(dashes(half_1), line, way, x, y, px1, py1, half_1);
            let (line, _) = draw_dots(dashes(half_2), line, -way, x + w, y + h, px2, py2, half_2);
            if line_length > 1e-6 {
                let mut i = 0;
                while i < line {
                    let from = i as f64 + offset;
                    let (x1, y1, x2, y2);
                    if is_horizontal {
                        x1 = (x + px1 + from * dash).max(x + px1);
                        x2 = (x + px1 + (from + 1.0) * dash).min(x + w + px2);
                        y1 = main - if way < 0.0 { width } else { 0.0 };
                        y2 = y1 + width;
                    } else {
                        y1 = (y + py1 + from * dash).max(y + py1);
                        y2 = (y + py1 + (from + 1.0) * dash).min(y + h + py2);
                        x1 = main - if way > 0.0 { width } else { 0.0 };
                        x2 = x1 + width;
                    }
                    canvas.rectangle([x1, y1, x2 - x1, y2 - y1]);
                    i += 2;
                }
            }
        } else {
            canvas.clip(true);
            let count = divide(length, dash).round_ties_even();
            dash = length / (count - (count + 1.0).rem_euclid(2.0));
            if dash == 0.0 {
                dash = 1.0;
            }
            for i in (0..(length / dash).round_ties_even() as i64).step_by(2) {
                let at = i as f64 * dash;
                canvas.rectangle(match side {
                    TOP => [x + at, y, dash, width],
                    RIGHT => [x + w - width, y + at, width, dash],
                    BOTTOM => [x + at, y + h - width, dash, width],
                    _ => [x, y + at, width, dash],
                });
            }
        }
    }
    canvas.clip(true);
}

fn draw_rounded_border(canvas: &Canvas, new: &BoxRef, style: &str, colors: Colors) {
    let inner = new.rounded_padding_box();
    if has_two_colors(style) {
        let middle = new.rounded_box_ratio(1.0 / 2.0);
        for (color, areas) in colors.into_iter().zip([[inner, middle], [middle, new.rounded_border_box()]]) {
            canvas.set_color(color, false);
            areas.iter().for_each(|area| rounded_box(canvas, area));
            canvas.fill(true);
        }
        return;
    }
    canvas.set_color(colors[0], false);
    rounded_box(canvas, &inner);
    if style == "double" {
        rounded_box(canvas, &new.rounded_box_ratio(1.0 / 3.0));
        rounded_box(canvas, &new.rounded_box_ratio(2.0 / 3.0));
    }
    rounded_box(canvas, &new.rounded_border_box());
    canvas.fill(true);
}

fn draw_rectangle(canvas: &Canvas, area: [f64; 4], widths: [f64; 4], style: &str, colors: Colors) {
    let [x, y, w, h] = area;
    let [bt, br, bb, bl] = widths;
    let inner = [x + bl, y + bt, w - bl - br, h - bt - bb];
    if has_two_colors(style) {
        let middle = [x + bl / 2.0, y + bt / 2.0, w - (bl + br) / 2.0, h - (bt + bb) / 2.0];
        canvas.set_color(colors[0], false);
        canvas.rectangle(area);
        canvas.rectangle(middle);
        canvas.fill(true);
        canvas.rectangle(middle);
        canvas.rectangle(inner);
        canvas.set_color(colors[1], false);
        canvas.fill(true);
        return;
    }
    canvas.set_color(colors[0], false);
    canvas.rectangle(area);
    if style == "double" {
        canvas.rectangle([x + bl / 3.0, y + bt / 3.0, w - (bl + br) / 3.0, h - (bt + bb) / 3.0]);
        canvas.rectangle([
            x + bl * 2.0 / 3.0,
            y + bt * 2.0 / 3.0,
            w - (bl + br) * 2.0 / 3.0,
            h - (bt + bb) * 2.0 / 3.0,
        ]);
    }
    canvas.rectangle(inner);
    canvas.fill(true);
}

/// Draws a horizontal or a vertical line.
pub fn draw_line(
    canvas: &Canvas,
    [x1, y1, x2, y2]: [f64; 4],
    thickness: f64,
    style: &str,
    colors: Colors,
    offset: f64,
) {
    let is_vertical = x1 == x2;
    // The same line, moved to its side.
    let line = |by: f64| {
        let (dx, dy) = if is_vertical { (by, 0.0) } else { (0.0, by) };
        canvas.move_to(x1 + dx, y1 + dy);
        canvas.line_to(x2 + dx, y2 + dy);
    };
    canvas.stacked(|| {
        if !has_two_colors(style) {
            canvas.set_color(colors[0], true);
        }
        match style {
            "dashed" => canvas.set_dash(&[5.0 * thickness], offset),
            "dotted" => canvas.set_dash(&[thickness], offset),
            _ => {}
        }
        match style {
            "double" => {
                canvas.set_line_width(thickness / 3.0);
                line(-thickness / 3.0);
                line(thickness / 3.0);
            }
            "ridge" | "groove" => {
                canvas.set_line_width(thickness / 2.0);
                canvas.set_color(colors[0], true);
                line(thickness / 4.0);
                canvas.stroke();
                canvas.set_color(colors[1], true);
                line(-thickness / 4.0);
            }
            "wavy" => {
                let radius = 0.75 * thickness;
                canvas.rectangle([x1, y1 - 2.0 * radius, x2 - x1, 4.0 * radius]);
                canvas.clip(false);
                let (mut x, mut up) = (x1 - offset, 1.0);
                canvas.move_to(x, y1);
                while x < x2 {
                    let top = y1 + up * radius;
                    canvas.curve_to([x + radius / 2.0, top, x + 3.0 * radius / 2.0, top, x + 2.0 * radius, y1]);
                    x += 2.0 * radius;
                    up *= -1.0;
                }
            }
            _ => {
                canvas.set_line_width(thickness);
                canvas.move_to(x1, y1);
                canvas.line_to(x2, y2);
            }
        }
        canvas.stroke();
    });
}

pub fn draw_outline(canvas: &Canvas, part: &Part) {
    let new = &part.new;
    let style = new.style();
    let width = style.num(P::OutlineWidth);
    if width != 0.0 && style.is(P::Visibility, "visible") {
        let color: Color = color(&style, P::OutlineColor);
        let line = style.get(P::OutlineStyle);
        let line = line.text();
        let area = [
            new.border_box_x() - width,
            new.border_box_y() - width,
            new.border_width() + 2.0 * width,
            new.border_height() + 2.0 * width,
        ];
        if color.alpha != 0.0 {
            for side in [TOP, RIGHT, BOTTOM, LEFT] {
                canvas.stacked(|| {
                    clip_segment(canvas, line, side, area, [width; 4], RADII);
                    draw_rectangle(canvas, area, [width; 4], line, styled(line, color, side));
                });
            }
        }
    }
    part.parts().for_each(|child| draw_outline(canvas, child));
}
