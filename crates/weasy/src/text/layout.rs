//! Texts that Pango shapes, and how lines are split.

use std::ffi::c_uint;

use super::ffi::{self, PangoContext, PangoLanguage, PangoLayoutLine, PangoRectangle, SCALE, api};
use super::fonts::{Description, Fonts, c_text, features};
use super::{hyphenate, tables};
use crate::css::property::Property as P;
use crate::css::style::Style;
use crate::css::value::{Unit, Value};

const SOFT_HYPHEN: char = '\u{ad}';
const LINE_BREAK: u32 = 1;
const WORD_END: u32 = 1 << 6;
const WORD_BOUNDARY: u32 = 1 << 12;

/// Pango's units as pixels.
fn pixels(units: i32) -> f64 {
    f64::from(units) / SCALE
}

fn units(pixels: f64) -> i32 {
    (pixels * SCALE) as i32
}

/// Where the lines of decorations are, from the font.
#[derive(Debug, Clone, Copy, Default)]
pub struct Decoration {
    pub ascent: f64,
    pub underline_position: f64,
    pub strikethrough_position: f64,
    pub underline_thickness: f64,
    pub strikethrough_thickness: f64,
}

/// A text with a font. It mirrors the calls of WeasyPrint, because their
/// order changes what Pango does.
pub struct Layout<'a> {
    pub layout: *mut ffi::PangoLayout,
    context: *mut PangoContext,
    fonts: &'a Fonts,
    style: Style,
    pub text: String,
    justification_spacing: f64,
    pub max_width: Option<f64>,
    pub decoration: Decoration,
}

impl Drop for Layout<'_> {
    fn drop(&mut self) {
        unsafe {
            (api().g_object_unref)(self.layout.cast());
            (api().g_object_unref)(self.context.cast());
        }
    }
}

fn language(name: &str) -> *mut PangoLanguage {
    unsafe {
        if name.is_empty() {
            (api().pango_language_get_default)()
        } else {
            (api().pango_language_from_string)(c_text(name).as_ptr())
        }
    }
}

/// The first line of a layout.
#[derive(Clone, Copy)]
pub struct Line {
    pub line: *mut PangoLayoutLine,
    /// Where the second line starts, in bytes.
    pub next: Option<usize>,
}

impl Line {
    /// How many bytes it has.
    pub fn len(&self) -> usize {
        unsafe { (*self.line).length as usize }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Odd if the text goes from right to left.
    pub fn direction(&self) -> u32 {
        unsafe { (*self.line).flags >> 1 & 7 }
    }

    /// The extents of the ink and the logical ones.
    pub fn extents(&self) -> (PangoRectangle, PangoRectangle) {
        let (mut ink, mut logical) = (PangoRectangle::default(), PangoRectangle::default());
        unsafe { (api().pango_layout_line_get_extents)(self.line, &mut ink, &mut logical) };
        (ink, logical)
    }

    pub fn size(&self, style: &Style) -> (f64, f64) {
        let mut logical = PangoRectangle::default();
        unsafe { (api().pango_layout_line_get_extents)(self.line, std::ptr::null_mut(), &mut logical) };
        let spacing = style.get(P::LetterSpacing).as_num();
        (pixels(logical.width) + spacing.unwrap_or(0.0), pixels(logical.height))
    }

    fn width(&self, style: &Style) -> f64 {
        self.size(style).0
    }
}

impl<'a> Layout<'a> {
    pub fn new(fonts: &'a Fonts, style: &Style, justification_spacing: f64, max_width: Option<f64>) -> Layout<'a> {
        let api = api();
        let name = match style.get(P::FontLanguageOverride) {
            Value::Word(name) if &*name != "normal" => {
                let lower = name.to_lowercase();
                let known = tables::LANGUAGES.iter().find(|(tag, _)| *tag == lower);
                known.map_or_else(|| name.to_string(), |(_, language)| (*language).to_owned())
            }
            _ => style.get(P::Lang).text().to_owned(),
        };
        let language = language(&name);
        let font = Description::of(style);
        let mut decoration = Decoration::default();
        let (context, layout) = unsafe {
            let context = (api.pango_font_map_create_context)(fonts.map);
            (api.pango_context_set_round_glyph_positions)(context, 0);
            if !name.is_empty() {
                (api.pango_context_set_language)(context, language);
            }
            let layout = (api.pango_layout_new)(context);
            (api.pango_layout_set_font_description)(layout, font.0);
            if !style.is(P::TextDecorationLine, "none") {
                let metrics = (api.pango_context_get_metrics)(context, font.0, language);
                decoration = Decoration {
                    ascent: pixels((api.pango_font_metrics_get_ascent)(metrics)),
                    underline_position: pixels((api.pango_font_metrics_get_underline_position)(metrics)),
                    strikethrough_position: pixels((api.pango_font_metrics_get_strikethrough_position)(metrics)),
                    underline_thickness: pixels((api.pango_font_metrics_get_underline_thickness)(metrics)),
                    strikethrough_thickness: pixels((api.pango_font_metrics_get_strikethrough_thickness)(metrics)),
                };
                (api.pango_font_metrics_unref)(metrics);
            }
            (context, layout)
        };
        if fonts.has_features() {
            let features = features(|property| style.get(property));
            if !features.is_empty() {
                let features: Vec<String> = features.iter().map(|(key, value)| format!("{key} {value}")).collect();
                unsafe {
                    let attribute = (api.pango_attr_font_features_new)(c_text(&features.join(",")).as_ptr());
                    let list = (api.pango_attr_list_new)();
                    (api.pango_attr_list_insert)(list, attribute);
                    (api.pango_layout_set_attributes)(layout, list);
                    (api.pango_attr_list_unref)(list);
                }
            }
        }
        Layout {
            layout,
            context,
            fonts,
            style: style.clone(),
            text: String::new(),
            justification_spacing,
            max_width,
            decoration,
        }
    }

    /// A layout with a text whose lines are at most `max_width` wide.
    pub fn with_text(
        text: &str,
        style: &Style,
        fonts: &'a Fonts,
        max_width: Option<f64>,
        justification_spacing: f64,
    ) -> Layout<'a> {
        let mut layout = Layout::new(fonts, style, justification_spacing, max_width);
        // Wider ones do not fit into Pango's numbers.
        if let Some(width) = max_width
            && wraps(style)
            && width < 2_097_152.0
        {
            layout.set_width(Some(width.max(0.0)));
        }
        layout.set_text(text, false);
        layout
    }

    pub fn set_width(&mut self, width: Option<f64>) {
        unsafe { (api().pango_layout_set_width)(self.layout, width.map_or(-1, units)) };
    }

    pub fn first_line(&self) -> Line {
        unsafe {
            let line = (api().pango_layout_get_line_readonly)(self.layout, 0);
            let second = (api().pango_layout_get_line_readonly)(self.layout, 1);
            Line { line, next: (!second.is_null()).then(|| (*second).start_index as usize) }
        }
    }

    pub fn baseline(&self) -> f64 {
        pixels(unsafe { (api().pango_layout_get_baseline)(self.layout) })
    }

    fn give_text(&self, text: &str) -> Vec<u8> {
        let text = c_text(text);
        unsafe { (api().pango_layout_set_text)(self.layout, text.as_ptr(), -1) };
        text.into_bytes()
    }

    pub fn set_text(&mut self, text: &str, is_justified: bool) {
        let api = api();
        // One character after the first line is enough.
        let text = match text.find('\n') {
            Some(end) => &text[..end + 1 + text[end + 1..].chars().next().map_or(0, char::len_utf8)],
            None => text,
        };
        self.text = text.to_owned();
        let mut bytes = self.give_text(text);
        let mut word_spacing = self.style.num(P::WordSpacing);
        if is_justified {
            word_spacing += self.justification_spacing;
        }
        let letter_spacing = self.style.num(P::LetterSpacing);
        let breaks_words = self.style.get(P::OverflowWrap).is_any(&["anywhere", "break-word"]);
        if !text.is_empty() && (word_spacing != 0.0 || letter_spacing != 0.0 || breaks_words) {
            unsafe {
                let mut list = (api.pango_layout_get_attributes)(self.layout);
                let is_new = list.is_null();
                if is_new {
                    list = (api.pango_attr_list_new)();
                }
                let add = |start: usize, end: usize, attribute: *mut ffi::PangoAttribute| {
                    let head = attribute.cast::<ffi::PangoAttributeHead>();
                    (*head).start_index = start as c_uint;
                    (*head).end_index = end as c_uint;
                    (api.pango_attr_list_change)(list, attribute);
                };
                let letter_units = (letter_spacing * SCALE).trunc();
                if letter_spacing != 0.0 {
                    add(0, bytes.len(), (api.pango_attr_letter_spacing_new)(letter_units as i32));
                }
                if word_spacing != 0.0 {
                    if bytes == b" " {
                        // One space is not enough to have a spacing.
                        self.text = " \u{200b}".to_owned();
                        bytes = self.give_text(" \u{200b}");
                    }
                    let spacing = (word_spacing * SCALE + letter_units) as i32;
                    for (i, _) in bytes.iter().enumerate().filter(|(_, b)| **b == b' ') {
                        // Pango gives only half of it at the ends.
                        let factor = if i == 0 || i == bytes.len() - 1 { 2 } else { 1 };
                        add(i, i + 1, (api.pango_attr_letter_spacing_new)(factor * spacing));
                    }
                }
                if breaks_words {
                    add(0, bytes.len(), (api.pango_attr_insert_hyphens_new)(0));
                }
                (api.pango_layout_set_attributes)(self.layout, list);
                if is_new {
                    (api.pango_attr_list_unref)(list);
                }
            }
        }
        if bytes.contains(&b'\t') {
            self.set_tabs();
        }
    }

    fn set_tabs(&mut self) {
        let width = match self.style.get(P::TabSize) {
            // Pango needs about 200 bytes for each.
            Value::Int(count) if crate::fits(count.max(0) as usize, 200) => {
                let mut layout = Layout::new(self.fonts, &self.style, self.justification_spacing, None);
                layout.set_text(&" ".repeat(count.max(0) as usize), false);
                layout.first_line().width(&self.style).round_ties_even() as i32
            }
            width => width.num() as i32,
        };
        unsafe {
            let tabs = (api().pango_tab_array_new)(1, 1);
            // Pango cannot handle 0.
            (api().pango_tab_array_set_tab)(tabs, 0, 0, if width == 0 { 1 } else { width });
            (api().pango_layout_set_tabs)(self.layout, tabs);
            (api().pango_tab_array_free)(tabs);
        }
    }

    /// Takes what is needed to draw the line later.
    fn split(
        mut self,
        line: Line,
        text: &str,
        resume_at: Option<usize>,
        collapses: bool,
        hyphen: Option<&str>,
    ) -> Split {
        let style = self.style.clone();
        let mut line = line;
        let mut length = line.len();
        if let Some(hyphen) = hyphen {
            length = length.saturating_sub(hyphen.len());
        } else if resume_at.is_some_and(|at| at > 0) {
            // The line must not be broken again when it is drawn.
            self.set_width(None);
            let mut first = &text[..text.floor_char_boundary(length)];
            if collapses {
                first = first.trim_end_matches(' ');
            }
            self.set_text(first, false);
            line = self.first_line();
            length = line.len();
        }
        let (width, height) = line.size(&style);
        Split {
            length,
            resume_at,
            width,
            height,
            baseline: self.baseline(),
            shaped: Shaped {
                text: std::mem::take(&mut self.text),
                justification_spacing: self.justification_spacing,
                max_width: self.max_width,
                direction: line.direction(),
            },
        }
    }
}

/// What a box keeps of a layout, to make it again.
#[derive(Debug, Clone, Default)]
pub struct Shaped {
    pub text: String,
    pub justification_spacing: f64,
    pub max_width: Option<f64>,
    pub direction: u32,
}

impl Shaped {
    pub fn layout<'a>(&self, style: &Style, fonts: &'a Fonts) -> Layout<'a> {
        let mut layout = Layout::new(fonts, style, self.justification_spacing, self.max_width);
        layout.set_text(&self.text, true);
        layout
    }
}

/// The first line of a text.
#[derive(Debug, Clone)]
pub struct Split {
    pub shaped: Shaped,
    /// How many bytes of the text are in the line.
    pub length: usize,
    /// Where the next line starts, in bytes.
    pub resume_at: Option<usize>,
    pub width: f64,
    pub height: f64,
    pub baseline: f64,
}

fn wraps(style: &Style) -> bool {
    style.get(P::WhiteSpace).is_any(&["normal", "pre-wrap", "pre-line"])
}

/// The first `count` characters, or all but the last ones if it is negative.
fn first_chars(text: &str, count: i64) -> &str {
    let count = if count < 0 { text.chars().count() as i64 + count } else { count };
    let end = text.char_indices().nth(count.max(0) as usize).map_or(text.len(), |(i, _)| i);
    if count <= 0 { "" } else { &text[..end] }
}

/// Fits as much text as possible in the available width.
pub fn split_first_line(
    text: &str,
    style: &Style,
    fonts: &Fonts,
    max_width: Option<f64>,
    justification_spacing: f64,
    is_line_start: bool,
    is_minimum: bool,
) -> Split {
    let collapses = style.get(P::WhiteSpace).is_any(&["normal", "nowrap", "pre-line"]);
    let layout_of = |text: &str, width| Layout::with_text(text, style, fonts, width, justification_spacing);
    let Some(max_width) = max_width.filter(|_| wraps(style)) else {
        // The line takes all the place that it needs.
        let layout = layout_of(text, max_width);
        let line = layout.first_line();
        return layout.split(line, text, line.next, collapses, None);
    };

    // Step 1: a draft of the first line.
    let font_size = style.num(P::FontSize);
    let mut layout;
    let mut line;
    let mut resume_at;
    if max_width != f64::INFINITY && font_size != 0.0 {
        let short = if max_width == 0.0 {
            // One word and a letter are enough to find the smallest size.
            match text.find(' ') {
                Some(space) => &text[..space + 1 + text[space + 1..].chars().next().map_or(0, char::len_utf8)],
                None => text,
            }
        } else {
            first_chars(text, (max_width / font_size * 2.5) as i64)
        };
        layout = layout_of(short, Some(max_width));
        line = layout.first_line();
        if line.next.is_none() && short != text {
            layout.set_text(text, false);
            line = layout.first_line();
        }
    } else {
        layout = layout_of(text, Some(max_width));
        line = layout.first_line();
    }
    resume_at = line.next;

    // Step 2: nothing to split.
    let first_width = line.width(style);
    if resume_at.is_none() && first_width <= max_width {
        return layout.split(line, text, resume_at, collapses, None);
    }

    // Step 3: try to put the first word of the second line on the first one.
    let lang = style.get(P::Lang);
    let lang = lang.text();
    let cut = resume_at.unwrap_or(text.len());
    let (mut first_text, mut second_text) = (&text[..cut], if resume_at.is_none() { text } else { &text[cut..] });
    if !(first_width <= max_width || can_break(pyext::strip(first_text), lang)) {
        // The line cannot be split earlier: try to hyphenate the first word.
        (first_text, second_text) = ("", text);
    }
    let break_point = next_break_point(second_text, lang);
    let mut next_word = match break_point {
        Some(count) => first_chars(second_text, count as i64),
        None => second_text,
    }
    .trim_end_matches(' ');
    if !next_word.is_empty() {
        let after = match break_point.filter(|b| *b > 0) {
            Some(count) => second_text.chars().nth(count),
            None => second_text.chars().next_back(),
        };
        if collapses && after == Some(' ') {
            // The word may fit without the space after it.
            let joined = format!("{first_text}{next_word}");
            layout.set_text(&joined, false);
            line = layout.first_line();
            resume_at = line.next;
            if resume_at.is_none() {
                if !first_text.is_empty() {
                    return layout.split(line, text, Some(joined.len() + 1), collapses, None);
                }
                resume_at = Some(line.len() + 1).filter(|at| *at < text.len());
            }
        }
    } else if !first_text.is_empty() {
        return layout.split(line, text, resume_at, collapses, None);
    }

    // Step 4: try to hyphenate.
    let hyphens = style.get(P::Hyphens);
    let hyphen = style.get(P::HyphenateCharacter);
    let hyphen = hyphen.text();
    let limits = style.get(P::HyphenateLimitChars);
    let [total, left, right] = [0, 1, 2].map(|i| limits.at(i).num() as i64);
    let is_manual = !hyphens.is("none") && (first_text.contains(SOFT_HYPHEN) || second_text.contains(SOFT_HYPHEN));
    let dictionary = hyphens.is("auto").then(|| hyphenate::dictionary_name(lang)).flatten();
    let mut start_word = 0;
    let mut is_automatic = false;
    if let Some((key, _)) = dictionary
        && let Some((start, end)) = next_word_bounds(second_text, key)
    {
        start_word = start;
        let after = &second_text[first_chars(second_text, start as i64).len()..];
        next_word = first_chars(after, end as i64 - start as i64);
        if end as i64 - start as i64 >= total {
            let space = max_width - line.width(style);
            let zone = match style.get(P::HyphenateLimitZone) {
                Value::Dim(percent, Unit::Percent) => max_width * percent / 100.0,
                zone => zone.num(),
            };
            is_automatic = space > zone || space < 0.0;
        }
    }
    let mut first_parts: Vec<String> = Vec::new();
    if is_manual {
        if first_text.ends_with(SOFT_HYPHEN) {
            (first_text, second_text) = ("", first_text);
        }
        let ends = second_text.rmatch_indices(SOFT_HYPHEN);
        first_parts = ends.map(|(i, hyphen)| second_text[..i + hyphen.len()].to_owned()).collect();
        start_word = 0;
    } else if is_automatic && let Some(dictionary) = dictionary.and_then(|(_, file)| hyphenate::dictionary(file)) {
        first_parts = dictionary.first_parts(next_word, left, right);
    }
    let mut is_hyphenated = false;
    if let Some(last) = first_parts.last() {
        let mut unhyphenated = String::new();
        for part in &first_parts {
            unhyphenated = format!("{first_text}{}{part}", first_chars(second_text, start_word as i64));
            let new_layout = layout_of(&format!("{unhyphenated}{hyphen}"), Some(max_width));
            let new_line = new_layout.first_line();
            let space = max_width - new_line.width(style);
            if new_line.next.is_none() && (space >= 0.0 || part == last) {
                is_hyphenated = true;
                layout = new_layout;
                line = new_line;
                resume_at = Some(unhyphenated.len());
                break;
            }
        }
        if !is_hyphenated && first_text.is_empty() {
            // Nothing may be broken before or in the hyphen.
            is_hyphenated = true;
            layout.set_text(&format!("{unhyphenated}{hyphen}"), false);
            layout.set_width(None);
            line = layout.first_line();
            let is_at_hyphen = text.starts_with(SOFT_HYPHEN);
            resume_at = Some(unhyphenated.len() + if is_at_hyphen { SOFT_HYPHEN.len_utf8() } else { 0 });
        }
    }
    if !is_hyphenated && first_text.ends_with(SOFT_HYPHEN) {
        is_hyphenated = true;
        layout.set_text(&format!("{first_text}{hyphen}"), false);
        layout.set_width(None);
        line = layout.first_line();
        resume_at = Some(first_text.len());
    }

    // Step 5: break a word that is too long for the line.
    let wrap = style.get(P::OverflowWrap);
    let can_break = style.is(P::WordBreak, "break-all")
        || is_line_start && (wrap.is("anywhere") || wrap.is("break-word") && !is_minimum);
    if max_width - line.width(style) < 0.0 && can_break {
        const WRAP_CHAR: i32 = 1;
        is_hyphenated = false;
        layout.set_text(text, false);
        layout.set_width(Some(max_width));
        unsafe { (api().pango_layout_set_wrap)(layout.layout, WRAP_CHAR) };
        line = layout.first_line();
        let next = line.next.filter(|at| *at > 0).unwrap_or(line.len());
        resume_at = Some(next).filter(|at| *at < text.len());
    }
    layout.split(line, text, resume_at, collapses, is_hyphenated.then_some(hyphen))
}

/// What Pango knows about the places between characters.
fn log_attributes(text: &str, lang: &str) -> Vec<u32> {
    let text = text.replace(['\u{202a}', '\u{202b}', '\u{202c}', '\u{202d}', '\u{202e}'], "\u{200b}");
    let mut attributes = vec![0; text.chars().count() + 1];
    let text = c_text(&text);
    unsafe {
        (api().pango_get_log_attrs)(
            text.as_ptr(),
            text.as_bytes().len() as i32,
            -1,
            language(lang),
            attributes.as_mut_ptr(),
            attributes.len() as i32,
        );
    }
    attributes
}

fn is_short(text: &str) -> bool {
    text.chars().nth(1).is_none()
}

/// The place before the last character that fits before a break.
fn next_break_point(text: &str, lang: &str) -> Option<usize> {
    if is_short(text) {
        return None;
    }
    let attributes = log_attributes(text, lang);
    attributes[1..attributes.len() - 1].iter().position(|a| a & LINE_BREAK != 0)
}

pub fn can_break(text: &str, lang: &str) -> bool {
    next_break_point(text, lang).is_some()
}

fn next_word_bounds(text: &str, lang: &str) -> Option<(usize, usize)> {
    if is_short(text) {
        return None;
    }
    let mut start = 0;
    for (i, attribute) in log_attributes(text, lang).into_iter().enumerate() {
        if attribute & WORD_END != 0 {
            return Some((start, i));
        }
        if attribute & WORD_BOUNDARY != 0 {
            start = i;
        }
    }
    None
}

/// Where the last word before the end of the text ends, in characters.
pub fn last_word_end(text: &str, lang: &str) -> Option<usize> {
    if is_short(text) {
        return None;
    }
    let attributes = log_attributes(text, lang);
    let last = attributes.iter().rev().enumerate().find(|(i, a)| *i > 0 && **a & WORD_END != 0);
    last.map(|(i, _)| attributes.len() - 1 - i)
}
