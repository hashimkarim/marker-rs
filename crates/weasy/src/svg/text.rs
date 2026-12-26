//! Texts. Each letter is drawn on its own.

use super::bounds::extend;
use super::utils::{divide, normalize, number, size, stop};
use super::{Node, Outcome, Painter};
use crate::css::property::Property as P;
use crate::css::style::Style;
use crate::css::value::{Value, list, word};
use crate::draw::text::{draw_emojis, draw_plain_line};
use crate::matrix::Matrix;
use crate::text::layout::split_first_line;

fn style_of(node: &Node, font_size: f64) -> Outcome<Style> {
    let style = Style::initial();
    let families = node.get("font-family").unwrap_or_else(|| "sans-serif".into());
    style.set(P::FontFamily, list(families.split(',').map(|f| word(f.trim_matches(['"', '\''])))));
    let slant = node.get("font-style").unwrap_or_else(|| "normal".into());
    if !matches!(&*slant, "normal" | "oblique" | "italic") {
        return stop(pyext::str_repr(&slant));
    }
    style.set(P::FontStyle, Value::Word(slant));
    let weight = match node.get("font-weight").as_deref() {
        Some("bold") => 700,
        Some(weight) => pyext::strip(weight).parse().unwrap_or(400),
        None => 400,
    };
    style.set(P::FontWeight, Value::Int(weight));
    style.set(P::FontSize, Value::Num(font_size));
    Ok(style)
}

impl Painter<'_, '_> {
    pub fn text(&self, node: &std::rc::Rc<Node>, font_size: f64) -> Outcome<()> {
        let svg = self.svg;
        let style = style_of(node, font_size)?;
        let fonts = self.canvas().shared.fonts;
        let split = |text: &str| split_first_line(text, &style, fonts, Some(f64::INFINITY), 0.0, true, false);
        let text = node.text();
        let whole = split(&text);

        let numbers = |name: &str| node.get(name).map(|value| normalize(&value));
        let places = |name: &str, reference: f64| -> Outcome<Vec<f64>> {
            let Some(values) = numbers(name) else { return Ok(Vec::new()) };
            values.split(' ').map(|v| size(Some(v), font_size, Some(reference))).collect()
        };
        let (inner_width, inner_height) = (svg.inner_width.get(), svg.inner_height.get());
        let (x, dx) = (places("x", inner_width)?, places("dx", inner_width)?);
        let (y, dy) = (places("y", inner_height)?, places("dy", inner_height)?);
        let rotations = match numbers("rotate") {
            Some(values) => values
                .split(' ')
                .map(|v| if v.is_empty() { Ok(0.0) } else { Ok(number(v)?.to_radians()) })
                .collect::<Outcome<Vec<_>>>()?,
            None => vec![0.0],
        };

        let mut spacing = svg.length(node.get("letter-spacing").as_deref(), font_size)?;
        let length = svg.length(node.get("textLength").as_deref(), font_size)?;
        let mut scale_x = 1.0;
        let count = text.chars().count();
        if length != 0.0 && count > 0 {
            let spaces = (count - 1) as f64;
            if numbers("lengthAdjust").as_deref() == Some("spacingAndGlyphs") {
                spacing *= divide(length, whole.width + spaces * spacing)?;
                scale_x = divide(length - spaces * spacing, whole.width)?;
            } else if spaces > 0.0 {
                spacing = (length - whole.width) / spaces;
            }
        }

        let (ascent, descent) = (font_size * 0.8, font_size * 0.2);
        let baseline = node.get("dominant-baseline").or_else(|| node.get("alignment-baseline"));
        let y_align = match (node.get("display-anchor").as_deref(), baseline.as_deref()) {
            (Some("middle"), _) => -whole.height / 2.0,
            (Some("top"), _) => 0.0,
            (Some("bottom"), _) => -whole.height,
            (_, Some("central" | "middle")) => (ascent + descent) / 2.0 - descent,
            (_, Some("text-before-edge" | "before_edge" | "top" | "hanging" | "text-top")) => ascent,
            (_, Some("text-after-edge" | "after_edge" | "bottom" | "text-bottom")) => -descent,
            _ => 0.0,
        };

        let first = |values: &[f64]| values.first().copied();
        if count == 0 {
            let (cursor_x, cursor_y) = svg.cursor.get();
            svg.cursor.set((
                first(&x).unwrap_or(cursor_x) + first(&dx).unwrap_or(0.0),
                first(&y).unwrap_or(cursor_y) + first(&dy).unwrap_or(0.0),
            ));
            return Ok(());
        }

        let canvas = self.canvas();
        canvas.push_state();
        canvas.begin_text();
        let mut all_emojis = Vec::new();
        for (i, letter) in text.chars().enumerate() {
            let at = |values: &[f64]| values.get(i).copied();
            let (mut moved_x, mut moved_y) = svg.cursor_moved.get();
            if at(&x).is_some_and(|x| x != 0.0) {
                moved_x = 0.0;
            }
            if at(&y).is_some_and(|y| y != 0.0) {
                moved_y = 0.0;
            }
            moved_x += at(&dx).unwrap_or(0.0);
            moved_y += at(&dy).unwrap_or(0.0);
            svg.cursor_moved.set((moved_x, moved_y));
            let line = split(letter.encode_utf8(&mut [0; 4]));
            let (cursor_x, cursor_y) = svg.cursor.get();
            let (mut x, y) = (at(&x).unwrap_or(cursor_x), at(&y).unwrap_or(cursor_y));
            let width = line.width * scale_x;
            if i > 0 {
                x += spacing;
            }
            svg.cursor.set((x + width, y));
            let (left, bottom) = (x + moved_x, y + moved_y + y_align);
            let bounds = node.text_bounds.get().unwrap_or(super::bounds::EMPTY);
            node.text_bounds.set(Some(extend(bounds, &[(left, bottom), (left + width, bottom - line.height)])));

            let layout = line.shaped.layout(&style, fonts);
            self.fill_stroke(node, font_size, true)?;
            let mut matrix = Matrix::new([scale_x, 0.0, 0.0, -1.0, left, bottom]);
            let angle = at(&rotations).or(rotations.last().copied()).unwrap_or(0.0);
            if angle != 0.0 {
                let (cos, sin) = (angle.cos(), angle.sin());
                matrix = Matrix::new([cos, -sin, sin, cos, 0.0, 0.0]).then(&matrix);
            }
            all_emojis.push((x, y, draw_plain_line(&canvas, &layout, font_size, matrix)));
        }
        canvas.end_text();
        canvas.pop_state();
        for (x, y, emojis) in all_emojis {
            draw_emojis(&canvas, font_size, x, y, &emojis);
        }
        Ok(())
    }
}
