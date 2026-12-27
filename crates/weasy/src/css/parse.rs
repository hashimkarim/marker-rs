//! Lengths, addresses, positions, contents: the parts that values of several
//! properties share.

use std::f64::consts::PI;
use std::rc::Rc;

use super::color::{self, Color, Paint};
use super::token::{Function, Token};
use super::validate;
use super::value::{Unit, Value, list, radians, tagged, word};
use crate::gradient::{Direction, Gradient, Shape, Size, Stop};
use crate::url::{iri_to_uri, is_absolute, join};

pub const ZERO_PERCENT: Value = Value::Dim(0.0, Unit::Percent);
pub const HALF: Value = Value::Dim(50.0, Unit::Percent);
const FULL: Value = Value::Dim(100.0, Unit::Percent);

pub fn split_on_comma(tokens: &[Token]) -> Vec<&[Token]> {
    tokens.split(|t| t.is(",")).collect()
}

pub fn without_blanks(tokens: &[Token]) -> Vec<Token> {
    tokens.iter().filter(|t| !t.is_blank()).cloned().collect()
}

/// Values between commas; one that is wrong makes them all wrong.
pub fn comma_separated(tokens: &[Token], one: impl Fn(&[Token]) -> Option<Value>) -> Option<Value> {
    let parts = split_on_comma(tokens).into_iter().map(|part| one(&without_blanks(part)));
    parts.collect::<Option<Vec<_>>>().map(list)
}

/// The keyword, if that is all there is.
pub fn single_keyword(tokens: &[Token]) -> Option<&str> {
    if let [token] = tokens { token.keyword() } else { None }
}

pub fn length(token: &Token, allows_negative: bool, allows_percent: bool) -> Option<Value> {
    let is_good = |v: f64| allows_negative || v >= 0.0;
    match token {
        Token::Percentage(n) if allows_percent && is_good(n.value) => Some(Value::Dim(n.value, Unit::Percent)),
        Token::Dimension(n, unit) if is_good(n.value) => Some(Value::Dim(n.value, Unit::of_length(unit)?)),
        Token::Number(n) if n.value == 0.0 => Some(Value::Dim(0.0, Unit::None)),
        _ => None,
    }
}

pub fn angle(token: &Token) -> Option<f64> {
    if let Token::Dimension(n, unit) = token { Some(n.value * radians(unit)?) } else { None }
}

pub fn resolution(token: &Token) -> Option<f64> {
    let Token::Dimension(n, unit) = token else { return None };
    let factor = match &**unit {
        "dppx" => 1.0,
        "dpi" => 1.0 / 96.0,
        "dpcm" => 1.0 / (96.0 / 2.54),
        _ => return None,
    };
    Some(n.value * factor)
}

/// The name of a function and its arguments, without blanks and commas.
pub fn function(token: &Token) -> Option<(&str, Vec<&Token>)> {
    let Token::Function(f) = token else { return None };
    let mut arguments = Vec::new();
    let mut is_after_comma = false;
    for token in f.arguments.iter().filter(|t| !t.is_blank()) {
        let is_comma = token.is(",");
        if is_comma && is_after_comma {
            return None;
        }
        is_after_comma = is_comma;
        if !is_comma {
            if matches!(token, Token::Function(_)) {
                function(token)?;
            }
            arguments.push(token);
        }
    }
    (!is_after_comma).then_some((&*f.lower_name, arguments))
}

/// Whether there is a `var()` in the token.
pub fn has_variable(token: &Token) -> bool {
    // `function` looks at all functions in a function, so once is enough.
    function(token).is_some() && names_variable(token)
}

fn names_variable(token: &Token) -> bool {
    let Token::Function(f) = token else { return false };
    let mut arguments = f.arguments.iter().filter(|t| !t.is_blank() && !t.is(","));
    match &*f.lower_name {
        "var" => arguments.next().and_then(Token::as_ident).is_some_and(|name| name.starts_with("--")),
        _ => arguments.any(names_variable),
    }
}

/// `None` for relative addresses that have no base.
pub fn absolute_url(base: Option<&str>, url: &str) -> Option<String> {
    match base.filter(|b| !b.is_empty()) {
        _ if is_absolute(url) => Some(iri_to_uri(url)),
        Some(base) => Some(iri_to_uri(&join(base, url))),
        None => None,
    }
}

/// `("url", ("internal" | "external", address))`
fn url_value(base: Option<&str>, url: &str) -> Option<Value> {
    Some(tagged(
        "url",
        match url.strip_prefix('#') {
            Some(anchor) => tagged("internal", word(&pyext::unquote(anchor))),
            None => tagged("external", word(&absolute_url(base, url)?)),
        },
    ))
}

/// The address in `url()`, as it is written.
pub fn raw_url(token: &Token) -> Option<&str> {
    match token {
        Token::Url(url) => Some(url),
        Token::Function(f) if &*f.name == "url" && matches!(f.arguments.len(), 1 | 2) => match &f.arguments[0] {
            Token::Str(url) | Token::Ident(url, _) => Some(url),
            _ => None,
        },
        _ => None,
    }
}

pub fn url(token: &Token, base: Option<&str>) -> Option<Value> {
    match token {
        Token::Function(f) if &*f.name == "attr" => attr(token, Some("url")),
        token => url_value(base, raw_url(token)?),
    }
}

/// The address in a value that `url` gives, if it leads elsewhere.
pub fn external(value: &Value) -> Option<&str> {
    value.tagged("url")?.tagged("external")?.as_word()
}

/// `("attr()", (name, type, fallback))`
fn attr(token: &Token, allowed: Option<&str>) -> Option<Value> {
    let ("attr", args) = function(token)? else { return None };
    let name = args.first()?.as_ident()?;
    let (kind, fallback) = match args.get(1) {
        None => ("string", word("")),
        Some(kind) => {
            let kind = &**kind.as_ident()?;
            let is_known = matches!(kind, "string" | "color" | "url" | "integer" | "number" | "%")
                || Unit::of_length(kind).is_some()
                || radians(kind).is_some();
            if !is_known || args.len() > 3 {
                return None;
            }
            match args.get(2) {
                Some(fallback) => (kind, word(fallback.as_str()?)),
                // Fallbacks of other types cannot be used where attr() can be.
                None if kind == "string" => (kind, Value::None),
                None => (kind, Value::None),
            }
        }
    };
    if allowed.is_some_and(|a| a != kind) {
        return None;
    }
    Some(tagged("attr()", list([word(name), word(kind), fallback])))
}

fn counter(token: &Token) -> Option<Value> {
    let (name, args) = function(token)?;
    let has_string = match (name, args.len()) {
        ("counter", 1 | 2) => false,
        ("counters", 2 | 3) => true,
        _ => return None,
    };
    let mut args = args.into_iter();
    let mut values = vec![word(args.next()?.as_ident()?)];
    if has_string {
        values.push(word(args.next()?.as_str()?));
    }
    values.push(match args.next() {
        Some(style) => validate::list_style_type(style)?,
        None => word("decimal"),
    });
    Some(tagged(&format!("{name}()"), list(values)))
}

fn content_function(token: &Token) -> Option<Value> {
    let ("content", args) = function(token)? else { return None };
    match args[..] {
        [] => Some(tagged("content()", word("text"))),
        [part] => {
            let part = part.keyword()?;
            ["text", "before", "after", "first-letter", "marker"]
                .contains(&part)
                .then(|| tagged("content()", word(part)))
        }
        _ => None,
    }
}

fn string_or_element(wanted: &str, token: &Token) -> Option<Value> {
    let (name, args) = function(token)?;
    if name != wanted || !matches!(args.len(), 1 | 2) {
        return None;
    }
    let position = match args.get(1) {
        Some(position) => position.keyword().filter(|k| ["first", "start", "last", "first-except"].contains(k))?,
        None => "first",
    };
    Some(tagged(&format!("{name}()"), list([word(args[0].as_ident()?), word(position)])))
}

/// A text, or a function that gives one.
pub fn string(token: &Token) -> Option<Value> {
    match token {
        Token::Str(text) => Some(tagged("string", word(text))),
        Token::Function(f) => match &*f.name {
            "attr" => attr(token, Some("string")),
            "counter" | "counters" => counter(token),
            "content" => content_function(token),
            "string" => string_or_element("string", token),
            _ => None,
        },
        _ => None,
    }
}

fn target(token: &Token, base: Option<&str>) -> Option<Value> {
    let (name, args) = function(token)?;
    match (name, args.len()) {
        ("target-counter", 2 | 3) | ("target-counters", 3 | 4) | ("target-text", 1 | 2) => {}
        _ => return None,
    }
    let mut args = args.into_iter();
    let link = args.next()?;
    let mut values = vec![string(link).or_else(|| url(link, base))?];
    if name == "target-text" {
        let part = match args.next() {
            Some(part) => part.keyword().filter(|k| ["content", "before", "after", "first-letter"].contains(k))?,
            None => "content",
        };
        values.push(word(part));
    } else {
        values.push(word(args.next()?.as_ident()?));
        if name == "target-counters" {
            values.push(string(args.next()?)?);
        }
        values.push(match args.next() {
            Some(style) => style.keyword().map_or(Value::None, word),
            None => word("decimal"),
        });
    }
    Some(tagged(&format!("{name}()"), list(values)))
}

/// One part of generated content.
pub fn content_part(token: &Token, base: Option<&str>) -> Option<Value> {
    if let Some(text) = string(token) {
        return Some(text);
    }
    if token.keyword() == Some("contents") {
        return Some(tagged("content()", word("text")));
    }
    if let Some(url) = url(token, base) {
        return Some(url);
    }
    if let Some(quote) = token.keyword() {
        let is_quote = ["open-quote", "close-quote", "no-open-quote", "no-close-quote"].contains(&quote);
        return is_quote.then(|| tagged("quote", word(quote)));
    }
    if let Some(target) = target(token, base) {
        return Some(target);
    }
    match function(token)? {
        ("leader", args) => {
            let [arg] = args[..] else { return None };
            let text = match arg {
                Token::Str(text) => text,
                Token::Ident(name, _) => match &**name {
                    "dotted" => ".",
                    "solid" => "_",
                    "space" => " ",
                    _ => return None,
                },
                _ => return None,
            };
            Some(tagged("leader()", tagged("string", word(text))))
        }
        ("element", _) => string_or_element("element", token),
        _ => None,
    }
}

fn percent_of(keyword: Option<&str>, is_vertical: bool) -> Option<Value> {
    match (keyword?, is_vertical) {
        ("center", _) => Some(HALF),
        ("top", true) | ("left", false) => Some(ZERO_PERCENT),
        ("bottom", true) | ("right", false) => Some(FULL),
        _ => None,
    }
}

/// A point, as two lengths.
pub fn point(tokens: &[Token]) -> Option<[Value; 2]> {
    let center = Token::ident("center");
    let (first, second) = match tokens {
        [first] => (first, &center),
        [first, second] => (first, second),
        _ => return None,
    };
    let lengths = (length(first, true, true), length(second, true, true));
    let keywords = (first.keyword(), second.keyword());
    match lengths {
        (Some(x), Some(y)) => Some([x, y]),
        (Some(x), None) => Some([x, percent_of(keywords.1, true)?]),
        (None, Some(y)) => Some([percent_of(keywords.0, false)?, y]),
        (None, None) => match (percent_of(keywords.0, false), percent_of(keywords.1, true)) {
            (Some(x), Some(y)) => Some([x, y]),
            _ => Some([percent_of(keywords.1, false)?, percent_of(keywords.0, true)?]),
        },
    }
}

/// A position: a side, the distance from it, and the same vertically.
pub fn position(tokens: &[Token]) -> Option<Value> {
    if let Some([x, y]) = point(tokens) {
        return Some(list([word("left"), x, word("top"), y]));
    }
    let is_x = |k: Option<&str>| matches!(k, Some("left" | "right"));
    let is_y = |k: Option<&str>| matches!(k, Some("top" | "bottom"));
    let side = |k: Option<&str>| word(k.unwrap_or_default());
    match tokens {
        [a, x, b, y] => {
            let (a, b) = (a.keyword(), b.keyword());
            let (x, y) = (length(x, true, true)?, length(y, true, true)?);
            if is_x(a) && is_y(b) {
                Some(list([side(a), x, side(b), y]))
            } else if is_x(b) && is_y(a) {
                Some(list([side(b), y, side(a), x]))
            } else {
                None
            }
        }
        [a, b, c] => {
            let (length, keyword, other) = match length(c, true, true) {
                Some(length) => (length, b.keyword(), a.keyword()),
                None => (length(b, true, true)?, a.keyword(), c.keyword()),
            };
            if other == Some("center") {
                if is_y(keyword) {
                    Some(list([word("left"), HALF, side(keyword), length]))
                } else if is_x(keyword) {
                    Some(list([side(keyword), length, word("top"), HALF]))
                } else {
                    None
                }
            } else if is_x(keyword) && is_y(other) {
                Some(list([side(keyword), length, side(other), ZERO_PERCENT]))
            } else if is_y(keyword) && is_x(other) {
                Some(list([side(other), ZERO_PERCENT, side(keyword), length]))
            } else {
                None
            }
        }
        _ => None,
    }
}

fn direction(tokens: &[Token]) -> Option<Direction> {
    if let [token] = tokens {
        return angle(token).map(Direction::Angle);
    }
    let words: Vec<&str> = tokens.iter().map(|t| t.keyword().unwrap_or_default()).collect();
    Some(match words[..] {
        ["to", "top"] => Direction::Angle(0.0),
        ["to", "right"] => Direction::Angle(PI / 2.0),
        ["to", "bottom"] => Direction::Angle(PI),
        ["to", "left"] => Direction::Angle(PI * 3.0 / 2.0),
        ["to", "top", "left"] | ["to", "left", "top"] => Direction::Corner { is_top: true, is_left: true },
        ["to", "top", "right"] | ["to", "right", "top"] => Direction::Corner { is_top: true, is_left: false },
        ["to", "bottom", "left"] | ["to", "left", "bottom"] => Direction::Corner { is_top: false, is_left: true },
        ["to", "bottom", "right"] | ["to", "right", "bottom"] => Direction::Corner { is_top: false, is_left: false },
        _ => return None,
    })
}

fn stop(tokens: &[Token]) -> Option<Stop> {
    let (token, position) = match tokens {
        [token] => (token, None),
        [token, position] => (token, Some(length(position, true, true)?)),
        _ => return None,
    };
    let color = match color::parse(token)? {
        Paint::Color(color) => color,
        // Not the current colour yet.
        Paint::Current => Color::BLACK,
    };
    Some(Stop { color, position })
}

/// The shape of a radial gradient, its size and its position.
fn radial(tokens: &[Token]) -> Option<(Shape, Size, Value)> {
    let (mut shape, mut place, mut size, mut size_shape) = (None, None, None, None);
    let mut i = 0;
    while i < tokens.len() {
        let token = &tokens[i];
        i += 1;
        match token.keyword() {
            Some("at") => {
                place = Some(position(&tokens[i..])?);
                break;
            }
            Some("circle") if shape.is_none() => shape = Some(Shape::Circle),
            Some("ellipse") if shape.is_none() => shape = Some(Shape::Ellipse),
            Some("closest-corner") if size.is_none() => size = Some(Size::ClosestCorner),
            Some("farthest-corner") if size.is_none() => size = Some(Size::FarthestCorner),
            Some("closest-side") if size.is_none() => size = Some(Size::ClosestSide),
            Some("farthest-side") if size.is_none() => size = Some(Size::FarthestSide),
            _ => {
                if size.is_none()
                    && let Some(next) = tokens.get(i)
                    && let (Some(x), Some(y)) = (length(token, true, true), length(next, true, true))
                {
                    size = Some(Size::Explicit(x, y));
                    size_shape = Some(Shape::Ellipse);
                    i += 1;
                }
                if size.is_none()
                    && let Some(radius) = length(token, true, false)
                {
                    size = Some(Size::Explicit(radius.clone(), radius));
                    size_shape = Some(Shape::Circle);
                }
                size.as_ref()?;
            }
        }
    }
    if (shape, size_shape) == (Some(Shape::Circle), Some(Shape::Ellipse)) {
        return None;
    }
    Some((
        shape.or(size_shape).unwrap_or(Shape::Ellipse),
        size.unwrap_or(Size::FarthestCorner),
        place.unwrap_or_else(center),
    ))
}

fn center() -> Value {
    list([word("left"), HALF, word("top"), HALF])
}

/// An address or a gradient: `("url", address)` or the gradient.
pub fn image(token: &Token, base: Option<&str>) -> Option<Value> {
    if let Some(url) = url(token, base).as_ref().and_then(external) {
        return Some(tagged("url", word(url)));
    }
    let Token::Function(f) = token else { return None };
    let Function { lower_name, arguments, .. } = &**f;
    let arguments = without_blanks(arguments);
    let parts = split_on_comma(&arguments);
    let is_repeating = lower_name.starts_with("repeating-");
    let kind = lower_name.strip_prefix("repeating-").unwrap_or(lower_name);
    let stops = |parts: &[&[Token]]| {
        if parts.is_empty() { None } else { parts.iter().map(|p| stop(p)).collect::<Option<Vec<_>>>() }
    };
    let gradient = match kind {
        "linear-gradient" => {
            let (direction, rest) = match direction(parts[0]) {
                Some(direction) => (direction, &parts[1..]),
                None => (Direction::Angle(PI), &parts[..]),
            };
            Gradient::linear(stops(rest)?, direction, is_repeating)
        }
        "radial-gradient" => {
            let (shape, size, position, rest) = match radial(parts[0]) {
                Some((shape, size, position)) => (shape, size, position, &parts[1..]),
                None => (Shape::Ellipse, Size::FarthestCorner, center(), &parts[..]),
            };
            Gradient::radial(stops(rest)?, shape, size, position, is_repeating)
        }
        _ => return None,
    };
    Some(Value::Gradient(Rc::new(gradient)))
}
