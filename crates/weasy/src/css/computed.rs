//! Values that depend on the element, on other properties or on the parent.

use std::f64::consts::PI;
use std::rc::Rc;

use super::property::Property as P;
use super::style::Style;
use super::value::{Unit, Value, ZERO, list, tagged, word};
use crate::text;
use crate::url::iri_to_uri;

const FONT_SIZES: [(&str, f64); 7] = [
    ("xx-small", 16.0 * (3.0 / 5.0)),
    ("x-small", 16.0 * (3.0 / 4.0)),
    ("small", 16.0 * (8.0 / 9.0)),
    ("medium", 16.0),
    ("large", 16.0 * (6.0 / 5.0)),
    ("x-large", 16.0 * (3.0 / 2.0)),
    ("xx-large", 32.0),
];

/// A length in pixels. Percentages and keywords stay as they are.
pub fn length(style: &Style, value: &Value) -> Value {
    match pixels(style, value, None) {
        Some(0.0) => ZERO,
        Some(pixels) => Value::Dim(pixels, Unit::Px),
        None => value.clone(),
    }
}

fn pixels(style: &Style, value: &Value, font_size: Option<f64>) -> Option<f64> {
    let Value::Dim(number, unit) = value else { return None };
    if *number == 0.0 {
        return Some(0.0);
    }
    if let Some(pixels) = unit.pixels() {
        return Some(if *unit == Unit::Px { *number } else { number * pixels });
    }
    let font_size = || font_size.unwrap_or_else(|| style.num(P::FontSize));
    Some(match unit {
        Unit::Em => number * font_size(),
        Unit::Ex => number * font_size() * text::character_ratio(style, 'x'),
        Unit::Ch => number * font_size() * text::character_ratio(style, '0'),
        Unit::Rem => number * style.root_font_size(),
        _ => return None,
    })
}

/// A length as a number of pixels, or another value as it is.
fn number(style: &Style, value: &Value) -> Value {
    pixels(style, value, None).map_or_else(|| value.clone(), Value::Num)
}

fn map(value: &Value, one: impl Fn(&Value) -> Value) -> Value {
    list(value.items().iter().map(one))
}

fn four(value: &Value, one: impl Fn(&Value) -> Value) -> Vec<Value> {
    let mut values: Vec<Value> = value.items().iter().filter(|v| !v.is("fill")).map(one).collect();
    match values.len() {
        1 => values.resize(4, values[0].clone()),
        2 => values.extend_from_within(..),
        3 => values.push(values[1].clone()),
        _ => {}
    }
    values
}

/// Numbers without a unit as numbers.
fn unitless(value: &Value) -> Value {
    if let Value::Dim(number, Unit::None) = value { Value::Num(*number) } else { value.clone() }
}

pub fn compute(style: &Style, property: P, value: Value) -> Value {
    match property {
        P::BackgroundImage => map(&value, |image| match image {
            Value::Gradient(gradient) => Value::Gradient(Rc::new(gradient.map_lengths(|v| length(style, v)))),
            image => image.clone(),
        }),
        P::BackgroundPosition | P::ObjectPosition => map(&value, |position| map(position, |v| length(style, v))),
        P::TransformOrigin
        | P::BorderTopLeftRadius
        | P::BorderTopRightRadius
        | P::BorderBottomLeftRadius
        | P::BorderBottomRightRadius => map(&value, |v| length(style, v)),
        P::BorderSpacing | P::Size | P::Clip => map(&value, |v| number(style, v)),
        P::BreakAfter | P::BreakBefore if value.is("always") => word("page"),
        P::Top
        | P::Right
        | P::Left
        | P::Bottom
        | P::MarginTop
        | P::MarginRight
        | P::MarginBottom
        | P::MarginLeft
        | P::Height
        | P::Width
        | P::MinWidth
        | P::MinHeight
        | P::MaxWidth
        | P::MaxHeight
        | P::PaddingTop
        | P::PaddingRight
        | P::PaddingBottom
        | P::PaddingLeft
        | P::TextIndent
        | P::HyphenateLimitZone
        | P::FlexBasis
        | P::ColumnGap
        | P::RowGap
        | P::TabSize => length(style, &value),
        P::BleedLeft | P::BleedRight | P::BleedTop | P::BleedBottom => {
            if value.is("auto") {
                Value::Dim(if style.get(P::Marks).has("crop") { 8.0 } else { 0.0 }, Unit::Px)
            } else {
                length(style, &value)
            }
        }
        P::LetterSpacing | P::ColumnWidth => number(style, &value),
        P::WordSpacing if value.is("normal") => Value::Num(0.0),
        P::WordSpacing => number(style, &value),
        P::BackgroundSize => {
            map(&value, |size| if size.as_word().is_some() { size.clone() } else { map(size, |v| length(style, v)) })
        }
        P::ImageOrientation if value.as_word().is_none() => {
            let turns = (value.at(0).num() / PI * 2.0).round_ties_even() as i64;
            list([Value::Int(turns.rem_euclid(4) * 90), value.at(1).clone()])
        }
        P::BorderTopWidth => border_width(style, P::BorderTopStyle, &value),
        P::BorderRightWidth => border_width(style, P::BorderRightStyle, &value),
        P::BorderBottomWidth => border_width(style, P::BorderBottomStyle, &value),
        P::BorderLeftWidth => border_width(style, P::BorderLeftStyle, &value),
        P::ColumnRuleWidth => border_width(style, P::ColumnRuleStyle, &value),
        P::OutlineWidth => border_width(style, P::OutlineStyle, &value),
        P::BorderImageSlice | P::MaskBorderSlice => {
            let mut values = four(&value, unitless);
            values.push(if value.has("fill") { word("fill") } else { Value::None });
            list(values)
        }
        P::BorderImageWidth | P::MaskBorderWidth => list(four(&value, unitless)),
        P::BorderImageOutset | P::MaskBorderOutset => list(four(&value, |v| length(style, v))),
        P::BorderImageRepeat | P::MaskBorderRepeat => match value.items() {
            [both] => list([both.clone(), both.clone()]),
            _ => value,
        },
        P::BookmarkLabel => content_list(style, &value),
        P::StringSet => map(&value, |set| list([set.at(0).clone(), content_list(style, set.at(1))])),
        P::Content => match value.items() {
            [keyword] if keyword.is("normal") => word(if is_pseudo(style) { "inhibit" } else { "contents" }),
            [keyword] if keyword.is("none") => word("inhibit"),
            _ => content_list(style, &value),
        },
        P::Display => display(style, value),
        P::Float => {
            let position = style.specified(P::Position);
            if position.is_any(&["absolute", "fixed"]) || position.at(0).is("running()") { word("none") } else { value }
        }
        P::FontSize => font_size(style, &value),
        P::FontWeight => font_weight(style, value),
        P::GridTemplateColumns | P::GridTemplateRows => {
            if value.as_word().is_some() || value.at(0).is("subgrid") {
                value
            } else {
                tracks(style, &value)
            }
        }
        P::GridAutoColumns | P::GridAutoRows => map(&value, |track| track_size(style, track)),
        P::LineHeight => match &value {
            Value::Dim(number, Unit::None) => tagged("NUMBER", Value::Num(*number)),
            Value::Dim(percent, Unit::Percent) => {
                tagged("PIXELS", Value::Num(percent / 100.0 * style.num(P::FontSize)))
            }
            Value::Dim(..) => tagged("PIXELS", number(style, &value)),
            _ => value,
        },
        P::Anchor | P::Lang => match value.tagged("attr()") {
            Some(name) => attribute(style, name.text()).filter(|a| !a.is_empty()).map_or(Value::None, |a| word(&a)),
            None => value.tagged("string").cloned().unwrap_or(Value::None),
        },
        P::Link => match value.tagged("attr()") {
            Some(name) => name.as_word().and_then(|name| link(style, name)).unwrap_or(Value::None),
            None if value.is("none") => Value::None,
            None => value,
        },
        P::Transform => map(&value, |function| match function.tagged("translate") {
            Some(offsets) => tagged("translate", map(offsets, |v| length(style, v))),
            None => function.clone(),
        }),
        P::VerticalAlign => match &value {
            value if value.is("super") => Value::Num(style.num(P::FontSize) * 0.5),
            value if value.is("sub") => Value::Num(style.num(P::FontSize) * -0.5),
            Value::Dim(percent, Unit::Percent) => {
                Value::Num(text::strut(style, &text::Fonts::of_system()).0 * percent / 100.0)
            }
            value => number(style, value),
        },
        _ => value,
    }
}

fn is_pseudo(style: &Style) -> bool {
    style.origins.as_ref().is_some_and(|o| o.is_pseudo)
}

fn attribute(style: &Style, name: &str) -> Option<String> {
    style.context.dom.attribute(style.element()?, name).map(str::to_owned)
}

fn border_width(style: &Style, line: P, value: &Value) -> Value {
    if style.get(line).is_any(&["none", "hidden"]) {
        return Value::Int(0);
    }
    match value.as_word() {
        Some("thin") => Value::Int(1),
        Some("medium") => Value::Int(3),
        Some("thick") => Value::Int(5),
        _ => number(style, value),
    }
}

/// The text or the address in an attribute.
fn compute_attribute(style: &Style, value: &Value) -> Option<Value> {
    let arguments = value.tagged("attr()")?;
    let element = style.element()?;
    let found = style.context.dom.attribute(element, arguments.at(0).text());
    let found = found.or_else(|| arguments.at(2).as_word());
    match arguments.at(1).text() {
        "string" => Some(tagged("string", word(found.unwrap_or_default()))),
        "url" => Some(tagged(
            "url",
            match found?.strip_prefix('#') {
                Some(anchor) => tagged("internal", word(&pyext::unquote(anchor))),
                None => tagged("external", word(&super::parse::absolute_url(style.context.base.as_deref(), found?)?)),
            },
        )),
        _ => None,
    }
}

fn content_list(style: &Style, values: &Value) -> Value {
    let compute = |value: &Value| match value.at(0).text() {
        "attr()" => compute_attribute(style, value),
        "target-counter()" | "target-counters()" | "target-text()" if value.at(1).at(0).at(0).is("attr()") => {
            let mut arguments = value.at(1).items().to_vec();
            arguments[0] = compute_attribute(style, &arguments[0])?;
            Some(list([value.at(0).clone(), list(arguments)]))
        }
        _ => Some(value.clone()),
    };
    list(values.items().iter().filter_map(compute))
}

fn display(style: &Style, value: Value) -> Value {
    let is_out_of_flow = style.specified(P::Position).is_any(&["absolute", "fixed"])
        || !style.specified(P::Float).is("none")
        || style.is_root();
    if !is_out_of_flow {
        return value;
    }
    let block = |inside: &str| list([word("block"), word(inside)]);
    match value.items() {
        [one] if one.is("inline-table") => block("table"),
        [one] if one.text().starts_with("table-") => block("flow"),
        [first, ..] if first.is("inline") => {
            if value.has("list-item") {
                list([word("block"), word("flow"), word("list-item")])
            } else {
                block("flow")
            }
        }
        _ => value,
    }
}

fn font_size(style: &Style, value: &Value) -> Value {
    if let Some((_, size)) = FONT_SIZES.iter().find(|(name, _)| value.is(name)) {
        return Value::Num(*size);
    }
    let parent = style.parent.as_ref().map_or_else(|| P::FontSize.initial().num(), |p| p.num(P::FontSize));
    let mut sizes = FONT_SIZES.iter().map(|(_, size)| *size);
    match value {
        value if value.is("larger") => Value::Num(sizes.find(|s| *s > parent).unwrap_or(parent * 1.2)),
        value if value.is("smaller") => Value::Num(sizes.rfind(|s| *s < parent).unwrap_or(parent * 0.8)),
        Value::Dim(percent, Unit::Percent) => Value::Num(percent * parent / 100.0),
        value => pixels(style, value, Some(parent)).map_or_else(|| value.clone(), Value::Num),
    }
}

fn font_weight(style: &Style, value: Value) -> Value {
    let is_bolder = match value.as_word() {
        Some("normal") => return Value::Int(400),
        Some("bold") => return Value::Int(700),
        Some("bolder") => true,
        Some("lighter") => false,
        _ => return value,
    };
    let parent = style.parent.as_ref().map_or(400.0, |p| p.num(P::FontWeight)) as i64;
    Value::Int(match (is_bolder, parent) {
        (true, ..=300) => 400,
        (true, 400..=500) => 700,
        (true, _) => 900,
        (false, ..=500) => 100,
        (false, 600..=700) => 400,
        (false, _) => 700,
    })
}

fn track_size(style: &Style, track: &Value) -> Value {
    match track.items() {
        [name, count, sizes] if name.is("repeat()") => list([name.clone(), count.clone(), tracks(style, sizes)]),
        [name, sizes @ ..] => list(std::iter::once(name.clone()).chain(sizes.iter().map(|v| length(style, v)))),
        [] => length(style, track),
    }
}

/// Names of lines and sizes of tracks, in turn.
fn tracks(style: &Style, values: &Value) -> Value {
    let values = values.items().iter().enumerate();
    list(values.map(|(i, value)| if i % 2 == 0 { value.clone() } else { track_size(style, value) }))
}

/// Where the address in an attribute leads: `("url", ("internal", name))` or
/// `("url", ("external", address))`.
pub fn link(style: &Style, name: &str) -> Option<Value> {
    let context = &style.context;
    let value = attribute(style, name)?;
    let value = pyext::strip(&value);
    let to = |kind: &str, address: &str| Some(tagged("url", tagged(kind, word(address))));
    if let Some(anchor) = value.strip_prefix('#').filter(|a| !a.is_empty()) {
        return to("internal", &pyext::unquote(anchor));
    }
    if value.is_empty() {
        return None;
    }
    let base = context.base.as_deref().filter(|b| !b.is_empty());
    let address = super::parse::absolute_url(base, value).unwrap_or_else(|| iri_to_uri(value));
    if let Some(base) = base {
        let (mut address, mut base) = (crate::url::split(&address, ""), crate::url::split(base, ""));
        let fragment = std::mem::take(&mut address.fragment);
        base.fragment.clear();
        if !fragment.is_empty() && address == base {
            return to("internal", &pyext::unquote(&fragment));
        }
    }
    to("external", &address)
}
