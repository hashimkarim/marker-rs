//! Lines of text.

use std::fmt::Write;
use std::rc::Rc;

use pyext::float_repr;

use super::border::draw_line;
use super::color::styled;
use crate::boxes::{BoxRef, TOP};
use crate::css::property::Property as P;
use crate::css::value::Value;
use crate::images::{Image, Raster};
use crate::layout::borders::color;
use crate::matrix::Matrix;
use crate::pdf::canvas::Canvas;
use crate::pdf::fonts::{Font, blob_data};
use crate::text::ffi::{PangoRectangle, SCALE, api};
use crate::text::layout::{Layout, last_word_end};

/// Flags of the numbers that Pango gives to characters without glyphs.
const EMPTY_GLYPH: u32 = 0x0fff_ffff;
const UNKNOWN_GLYPH: u32 = 0x1000_0000;
const ELLIPSIZE_END: i32 = 3;

/// A glyph that is drawn as an image.
pub struct Emoji {
    image: Rc<Image>,
    scale_x: f64,
    scale_y: f64,
    x: f64,
    y: f64,
}

pub fn draw_text(canvas: &Canvas, new: &BoxRef, offset_x: f64, text_overflow: &Value, block_ellipsis: &Value) {
    let style = new.style();
    if style.num(P::FontSize) == 0.0 {
        crate::fail("");
    }
    if !style.is(P::Visibility, "visible") {
        return;
    }
    let shaped = new.shaped.borrow().clone();
    let mut layout = shaped.layout(&style, canvas.shared.fonts);
    let decoration = layout.decoration;
    let lines = style.get(P::TextDecorationLine);
    let line_color = color(&style, P::TextDecorationColor);
    let line_style = style.get(P::TextDecorationStyle);
    let baseline = new.baseline.get();
    let draw_decoration = |offset_y: f64, thickness: f64| {
        let (x, y) = (new.position_x.get(), new.position_y.get() + offset_y);
        let line = [x, y, x + new.width.get(), y];
        // Only the lines of text decorations: no ridges.
        draw_line(canvas, line, thickness, line_style.text(), styled("solid", line_color, TOP), offset_x);
    };
    if lines.has("overline") {
        let thickness = decoration.underline_thickness;
        draw_decoration(baseline - decoration.ascent + thickness / 2.0, thickness);
    }
    if lines.has("underline") {
        let thickness = decoration.underline_thickness;
        draw_decoration(baseline - decoration.underline_position + thickness / 2.0, thickness);
    }
    let (x, y) = (new.position_x.get(), new.position_y.get() + baseline);
    canvas.set_color(color(&style, P::Color), false);
    canvas.begin_text();
    let matrix = Matrix::new([1.0, 0.0, 0.0, -1.0, x, y]);
    let emojis = draw_first_line(canvas, new, &mut layout, text_overflow, block_ellipsis, matrix);
    canvas.end_text();
    draw_emojis(canvas, style.num(P::FontSize), x, y, &emojis);
    if lines.has("line-through") {
        draw_decoration(baseline - decoration.strikethrough_position, decoration.strikethrough_thickness);
    }
}

pub fn draw_emojis(canvas: &Canvas, font_size: f64, x: f64, y: f64, emojis: &[Emoji]) {
    for emoji in emojis {
        canvas.stacked(|| {
            let (x, y) = (x + emoji.x * font_size, y + emoji.y);
            canvas.transform(Matrix::new([emoji.scale_x, 0.0, 0.0, emoji.scale_y, x, y]));
            emoji.image.draw(canvas, font_size, font_size, false);
        });
    }
}

/// `text[:-len(end)]`, in characters. Without an end nothing is left.
fn without_end<'t>(text: &'t str, end: &str) -> &'t str {
    let count = end.chars().count();
    if count == 0 {
        return "";
    }
    text.char_indices().rev().nth(count - 1).map_or("", |(at, _)| &text[..at])
}

fn first_characters(text: &str, count: usize) -> &str {
    text.char_indices().nth(count).map_or(text, |(at, _)| &text[..at])
}

/// Shortens a text to one line with an ellipsis at its end.
fn add_block_ellipsis(layout: &mut Layout, new: &BoxRef, ellipsis: &str) {
    let hyphen = new.get(P::HyphenateCharacter);
    let lang = new.get(P::Lang);
    let mut text = layout.text.clone();
    if text.ends_with(hyphen.text())
        && let Some(end) = last_word_end(without_end(&text, hyphen.text()), lang.text()).filter(|end| *end > 0)
    {
        text = first_characters(&text, end).to_owned();
    }
    layout.set_text(&(text + ellipsis), false);
    while layout.first_line().next.is_some_and(|next| next > 0) {
        let Some(end) = last_word_end(without_end(&layout.text, ellipsis), lang.text()) else { break };
        let text = first_characters(&layout.text, end).to_owned();
        layout.set_text(&(text + ellipsis), false);
    }
}

fn draw_first_line(
    canvas: &Canvas,
    new: &BoxRef,
    layout: &mut Layout,
    text_overflow: &Value,
    block_ellipsis: &Value,
    matrix: Matrix,
) -> Vec<Emoji> {
    let font_size = new.get(P::FontSize).num();
    if pyext::strip(&new.text()).is_empty() || font_size < 1e-6 {
        return Vec::new();
    }
    let is_cut = text_overflow.is("ellipsis");
    let has_block_ellipsis = !block_ellipsis.is("none");
    if is_cut || has_block_ellipsis {
        let Some(max_width) = layout.max_width else {
            crate::fail("");
            return Vec::new();
        };
        layout.set_width(Some(max_width));
        if is_cut {
            unsafe { (api().pango_layout_set_ellipsize)(layout.layout, ELLIPSIZE_END) };
            if has_block_ellipsis && layout.first_line().next.is_some_and(|next| next > 0) {
                crate::fail("cannot access local variable 'ellipsis' where it is not associated with a value");
            }
        } else {
            let ellipsis = if block_ellipsis.is("auto") { "…" } else { block_ellipsis.at(1).text() };
            add_block_ellipsis(layout, new, ellipsis);
        }
    }
    draw_plain_line(canvas, layout, font_size, matrix)
}

/// Draws the first line of a layout as it is.
pub fn draw_plain_line(canvas: &Canvas, layout: &Layout, font_size: f64, matrix: Matrix) -> Vec<Emoji> {
    if pyext::strip(&layout.text).is_empty() || font_size < 1e-6 {
        return Vec::new();
    }
    unsafe { (api().pango_layout_set_single_paragraph_mode)(layout.layout, 1) };
    canvas.set_text_matrix(matrix);
    draw_runs(canvas, layout, font_size)
}

/// Draws the runs of glyphs in the first line of a layout.
fn draw_runs(canvas: &Canvas, layout: &Layout, font_size: f64) -> Vec<Emoji> {
    let line = layout.first_line();
    let text = layout.text.as_bytes();
    let mut previous = 0;
    let mut last_font: Option<Rc<Font>> = None;
    // Glyphs in angle brackets, and distances between them.
    let mut out = String::new();
    let mut advance = 0.0;
    let mut emojis = Vec::new();
    let mut run = unsafe { (*line.line).runs };
    while !run.is_null() {
        // The line belongs to the layout, which stays as it is.
        let (item, string) = unsafe {
            let data = &*(*run).data;
            run = (*run).next;
            (&*data.item, &*data.glyphs)
        };
        let count = string.num_glyphs as usize;
        let (glyphs, clusters) = unsafe {
            (std::slice::from_raw_parts(string.glyphs, count), std::slice::from_raw_parts(string.log_clusters, count))
        };
        let pango_font = item.analysis.font;
        let font = canvas.add_font(pango_font);
        if last_font.as_ref().is_none_or(|last| !Rc::ptr_eq(last, &font)) {
            if !out.is_empty() {
                canvas.show_text(&out);
            }
            out.clear();
            canvas.set_font(&font.hash, if font.is_bitmap { 1.0 } else { font_size });
            last_font = Some(font.clone());
        }
        out.push('<');
        for (i, info) in glyphs.iter().enumerate() {
            let glyph = info.glyph;
            if glyph == EMPTY_GLYPH || glyph & UNKNOWN_GLYPH != 0 {
                let _ = write!(out, ">{}<", float_repr(f64::from(-info.width) / font_size));
                continue;
            }
            let end = item.offset + clusters.get(i + 1).copied().unwrap_or(item.length);
            let offset = f64::from(info.x_offset) / font_size;
            let rise = f64::from(info.y_offset) / 1000.0;
            let write_glyph = |out: &mut String| {
                let _ = if font.is_bitmap { write!(out, "{glyph:02x}") } else { write!(out, "{glyph:04x}") };
            };
            if rise != 0.0 {
                if out.ends_with('<') {
                    out.pop();
                } else {
                    out.push('>');
                }
                canvas.show_text(&out);
                canvas.set_text_rise(-rise);
                out.clear();
                if offset != 0.0 {
                    out += &float_repr(-offset);
                }
                out.push('<');
                write_glyph(&mut out);
                out.push('>');
                canvas.show_text(&out);
                canvas.set_text_rise(0.0);
                out.clear();
                out.push('<');
            } else {
                if offset != 0.0 {
                    let _ = write!(out, ">{}<", float_repr(-offset));
                }
                write_glyph(&mut out);
            }
            let extents = || {
                let (mut ink, mut logical) = (PangoRectangle::default(), PangoRectangle::default());
                unsafe { (api().pango_font_get_glyph_extents)(pango_font, glyph, &mut ink, &mut logical) };
                logical
            };
            let width = *font.widths.borrow_mut().entry(glyph).or_insert_with(|| {
                (f64::from(extents().width) * 1000.0 * (1.0 / SCALE) / font_size).round_ties_even() as i64
            }) as f64;
            let kerning = (width + offset - f64::from(info.width) * 1000.0 * (1.0 / SCALE) / font_size).trunc();
            if kerning != 0.0 {
                let _ = write!(out, ">{kerning}<");
            }
            font.texts.borrow_mut().add(glyph, || {
                let part = text.get(previous as usize..end.max(previous) as usize).unwrap_or_default();
                String::from_utf8_lossy(part).into_owned()
            });
            previous = end;
            if font.has_svg {
                let data = blob_data(unsafe { (api().hb_ot_color_glyph_reference_svg)(font.face, glyph) });
                if !data.is_empty()
                    && let Some(image) = Image::of_glyph(&data, glyph)
                {
                    let scale = width / 1000.0 / font.units_per_em * font_size;
                    emojis.push(Emoji { image: Rc::new(image), scale_x: scale, scale_y: scale, x: advance, y: 0.0 });
                }
            } else if font.has_png {
                let hb_font = unsafe { (api().pango_font_get_hb_font)(pango_font) };
                let data = blob_data(unsafe { (api().hb_ot_color_glyph_reference_png)(hb_font, glyph) });
                if !data.is_empty() {
                    match Raster::read(&data, &Value::Word("none".into()), format!("{}{glyph}", font.hash)) {
                        Some(raster) => {
                            let scale_y = width / 1000.0;
                            let logical = extents();
                            let y = f64::from(-logical.y - logical.height) / SCALE / font_size - font_size;
                            emojis.push(Emoji {
                                scale_x: raster.width as f64 / raster.height as f64 * scale_y,
                                scale_y,
                                x: advance,
                                y,
                                image: Rc::new(Image::Raster(Rc::new(raster))),
                            });
                        }
                        None => crate::fail("cannot identify image file"),
                    }
                }
            }
            advance += (width + offset - kerning) / 1000.0;
        }
        if out.ends_with('<') {
            out.pop();
        } else {
            out.push('>');
        }
    }
    canvas.show_text(&out);
    emojis
}
