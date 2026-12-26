//! Shorthands: properties that set several others.

use std::rc::Rc;

use super::color;
use super::declare::{Pending, Specified, specify};
use super::parse::{has_variable, position, single_keyword, split_on_comma};
use super::property::Property as P;
use super::token::Token;
use super::validate::{self, value};
use super::value::{Value, list};

pub type Longhands = Vec<(P, Specified)>;

/// The longhands of a shorthand. The outer option is whether it is one.
pub fn expand(name: &str, tokens: &[Token], base: Option<&str>) -> Option<Option<Longhands>> {
    let names: Vec<P> = match name {
        "border-color" | "border-style" | "border-width" | "margin" | "padding" | "bleed" => {
            return Some(four_sides(name, tokens, base));
        }
        "border" => {
            return Some(
                ["border-top", "border-right", "border-bottom", "border-left"]
                    .iter()
                    .map(|side| expand(side, tokens, base).flatten())
                    .collect::<Option<Vec<_>>>()
                    .map(|sides| sides.concat()),
            );
        }
        "border-radius" => {
            vec![P::BorderTopLeftRadius, P::BorderTopRightRadius, P::BorderBottomRightRadius, P::BorderBottomLeftRadius]
        }
        "list-style" => vec![P::ListStyleType, P::ListStylePosition, P::ListStyleImage],
        "border-top" | "border-right" | "border-bottom" | "border-left" | "column-rule" | "outline" => {
            suffixed(name, &["width", "color", "style"])
        }
        "border-image" => suffixed(name, &["outset", "repeat", "slice", "source", "width"]),
        "mask-border" => suffixed(name, &["outset", "repeat", "slice", "source", "width", "mode"]),
        "background" => {
            suffixed(name, &["color", "image", "repeat", "attachment", "position", "size", "clip", "origin"])
        }
        "text-decoration" => suffixed(name, &["line", "color", "style"]),
        "page-break-after" => vec![P::BreakAfter],
        "page-break-before" => vec![P::BreakBefore],
        "page-break-inside" => vec![P::BreakInside],
        "columns" => vec![P::ColumnWidth, P::ColumnCount],
        "font-variant" => suffixed(name, &["alternates", "caps", "east-asian", "ligatures", "numeric", "position"]),
        "font" => vec![
            P::FontStyle,
            P::FontVariantCaps,
            P::FontWeight,
            P::FontStretch,
            P::FontSize,
            P::LineHeight,
            P::FontFamily,
        ],
        "word-wrap" => vec![P::OverflowWrap],
        "flex" => vec![P::FlexGrow, P::FlexShrink, P::FlexBasis],
        "flex-flow" => vec![P::FlexDirection, P::FlexWrap],
        "grid-template" => vec![P::GridTemplateColumns, P::GridTemplateRows, P::GridTemplateAreas],
        "grid" => vec![
            P::GridTemplateColumns,
            P::GridTemplateRows,
            P::GridTemplateAreas,
            P::GridAutoColumns,
            P::GridAutoRows,
            P::GridAutoFlow,
        ],
        "grid-column" => vec![P::GridColumnStart, P::GridColumnEnd],
        "grid-row" => vec![P::GridRowStart, P::GridRowEnd],
        "grid-area" => vec![P::GridRowStart, P::GridRowEnd, P::GridColumnStart, P::GridColumnEnd],
        "grid-gap" | "gap" => vec![P::ColumnGap, P::RowGap],
        "grid-column-gap" => vec![P::ColumnGap],
        "grid-row-gap" => vec![P::RowGap],
        "place-content" => vec![P::AlignContent, P::JustifyContent],
        "place-items" => vec![P::AlignItems, P::JustifyItems],
        "place-self" => vec![P::AlignSelf, P::JustifySelf],
        "line-clamp" => vec![P::MaxLines, P::Continue, P::BlockEllipsis],
        "text-align" => vec![P::TextAlignAll, P::TextAlignLast],
        _ => return None,
    };
    let everywhere = |specified: Specified| Some(Some(names.iter().map(|n| (*n, specified.clone())).collect()));
    match single_keyword(tokens) {
        Some("inherit") => return everywhere(Specified::Inherit),
        Some("initial") => return everywhere(Specified::Initial),
        _ => {}
    }
    if tokens.iter().any(has_variable) {
        return everywhere(Specified::Pending(pending(name, tokens, base)));
    }
    if name == "background" {
        return Some(background(tokens, base));
    }
    let mut parts = Parts { names: &names, values: vec![None; names.len()] };
    let result = split(name, tokens, base, &mut parts).and_then(|()| {
        let values = names.iter().zip(&parts.values);
        values
            .map(|(name, tokens)| match tokens {
                Some(tokens) => Some((*name, specify(*name, tokens, base)?)),
                None => Some((*name, Specified::Initial)),
            })
            .collect()
    });
    Some(result)
}

fn pending(name: &str, tokens: &[Token], base: Option<&str>) -> Rc<Pending> {
    Rc::new(Pending { name: name.to_owned(), tokens: tokens.into(), base: base.map(str::to_owned) })
}

fn suffixed(name: &str, suffixes: &[&str]) -> Vec<P> {
    suffixes.iter().map(|suffix| named(&format!("{name}-{suffix}"))).collect()
}

fn named(name: &str) -> P {
    P::from_name(name).unwrap_or_else(|| unreachable!("no property {name}"))
}

/// The tokens for each longhand.
struct Parts<'a> {
    names: &'a [P],
    values: Vec<Option<Vec<Token>>>,
}

impl Parts<'_> {
    /// Fails if the property has a value already.
    fn set(&mut self, name: P, tokens: &[Token]) -> Option<()> {
        let at = self.names.iter().position(|n| *n == name)?;
        self.values[at].replace(tokens.to_vec()).is_none().then_some(())
    }

    fn set_named(&mut self, name: &str, tokens: &[Token]) -> Option<()> {
        self.set(named(name), tokens)
    }
}

fn four_sides(name: &str, tokens: &[Token], base: Option<&str>) -> Option<Longhands> {
    let (prefix, suffix) = name.rsplit_once('-').unwrap_or((name, ""));
    let names = ["top", "right", "bottom", "left"].map(|side| P::of_side(prefix, side, suffix));
    if tokens.iter().any(has_variable) {
        let pending = pending(name, tokens, base);
        return Some(names.map(|n| (n, Specified::Pending(pending.clone()))).to_vec());
    }
    let tokens = to_four(tokens)?;
    names.iter().zip(tokens).map(|(name, token)| Some((*name, specify(*name, &[token], base)?))).collect()
}

fn to_four(tokens: &[Token]) -> Option<[Token; 4]> {
    let at = match tokens.len() {
        1 => [0, 0, 0, 0],
        2 => [0, 1, 0, 1],
        3 => [0, 1, 2, 1],
        4 => [0, 1, 2, 3],
        _ => return None,
    };
    Some(at.map(|i| tokens[i].clone()))
}

fn split(name: &str, tokens: &[Token], base: Option<&str>, parts: &mut Parts) -> Option<()> {
    let one = std::slice::from_ref::<Token>;
    let is = |property: P, token: &Token| value(property, one(token), base).is_some();
    match name {
        "border-radius" => {
            let sides: Vec<&[Token]> = tokens.split(|t| t.is("/")).collect();
            let (horizontal, vertical) = match sides[..] {
                [both] => (both, both),
                // Nothing before the bar counts as wrong below.
                [horizontal, vertical] if !vertical.is_empty() => (horizontal, vertical),
                _ => return None,
            };
            let (horizontal, vertical) = (to_four(horizontal)?, to_four(vertical)?);
            for (i, (x, y)) in horizontal.into_iter().zip(vertical).enumerate() {
                parts.set(parts.names[i], &[x, y])?;
            }
        }
        "list-style" => {
            let mut nones = Vec::new();
            for token in tokens {
                if token.keyword() == Some("none") {
                    nones.push(token);
                    continue;
                }
                let names = [P::ListStyleImage, P::ListStylePosition, P::ListStyleType];
                parts.set(names.into_iter().find(|n| is(*n, token))?, one(token))?;
            }
            for name in [P::ListStyleType, P::ListStyleImage] {
                if parts.values[parts.names.iter().position(|n| *n == name)?].is_none()
                    && let Some(token) = nones.pop()
                {
                    parts.set(name, one(token))?;
                }
            }
            return nones.is_empty().then_some(());
        }
        "border-top" | "border-right" | "border-bottom" | "border-left" | "column-rule" | "outline" => {
            for token in tokens {
                let suffix = if color::parse(token).is_some() {
                    "color"
                } else if is(P::BorderTopWidth, token) {
                    "width"
                } else if is(P::BorderTopStyle, token) {
                    "style"
                } else {
                    return None;
                };
                parts.set_named(&format!("{name}-{suffix}"), one(token))?;
            }
        }
        "border-image" | "mask-border" => border_image(name, tokens, base, parts)?,
        "text-decoration" => {
            let mut lines = Vec::new();
            let mut has_none = false;
            for token in tokens {
                match token.keyword() {
                    Some(line @ ("none" | "underline" | "overline" | "line-through" | "blink")) => {
                        if has_none {
                            return None;
                        }
                        has_none = line == "none";
                        lines.push(token.clone());
                    }
                    Some("solid" | "double" | "dotted" | "dashed" | "wavy") => {
                        parts.set(P::TextDecorationStyle, one(token))?;
                    }
                    _ => {
                        color::parse(token)?;
                        parts.set(P::TextDecorationColor, one(token))?;
                    }
                }
            }
            if !lines.is_empty() {
                parts.set(P::TextDecorationLine, &lines)?;
            }
        }
        "page-break-after" | "page-break-before" => match single_keyword(tokens)? {
            "auto" | "left" | "right" | "avoid" => parts.set(parts.names[0], tokens)?,
            "always" => parts.set(parts.names[0], &[Token::ident("page")])?,
            _ => return None,
        },
        "page-break-inside" => match single_keyword(tokens)? {
            "auto" | "avoid" => parts.set(P::BreakInside, tokens)?,
            _ => return None,
        },
        "columns" => {
            let mut tokens = tokens.to_vec();
            if tokens.len() == 2 && tokens[0].keyword() == Some("auto") {
                tokens.reverse();
            }
            let mut name = None;
            for token in &tokens {
                let property = if is(P::ColumnWidth, token) && name != Some(P::ColumnWidth) {
                    P::ColumnWidth
                } else if is(P::ColumnCount, token) {
                    P::ColumnCount
                } else {
                    return None;
                };
                name = Some(property);
                parts.set(property, one(token))?;
            }
            if tokens.len() == 1 {
                let other = if name == Some(P::ColumnCount) { P::ColumnWidth } else { P::ColumnCount };
                parts.set(other, &[Token::ident("auto")])?;
            }
        }
        "font-variant" => {
            for (name, tokens) in font_variant(tokens)? {
                parts.set(name, &tokens)?;
            }
        }
        "font" => font(tokens, base, parts)?,
        "word-wrap" => parts.set(P::OverflowWrap, tokens)?,
        "flex" => flex(tokens, base, parts)?,
        "flex-flow" => {
            for token in tokens {
                let names = [P::FlexDirection, P::FlexWrap];
                parts.set(names.into_iter().find(|n| is(*n, token))?, one(token))?;
            }
        }
        "grid-template" => {
            for (name, tokens) in grid_template(tokens)? {
                parts.set(name, &tokens)?;
            }
        }
        "grid" => grid(tokens, parts)?,
        "grid-column" | "grid-row" => {
            let sides = ["start", "end"];
            for (tokens, side) in grid_lines(tokens, 2)?.iter().zip(sides) {
                parts.set_named(&format!("{name}-{side}"), tokens)?;
            }
        }
        "grid-area" => {
            let names = [P::GridRowStart, P::GridColumnStart, P::GridRowEnd, P::GridColumnEnd];
            for (tokens, name) in grid_lines(tokens, 4)?.iter().zip(names) {
                parts.set(name, tokens)?;
            }
        }
        "grid-gap" | "gap" => {
            let (row, column) = match tokens {
                [both] => (both, both),
                [row, column] => (row, column),
                _ => return None,
            };
            parts.set(P::RowGap, one(row))?;
            parts.set(P::ColumnGap, one(column))?;
        }
        "grid-column-gap" | "grid-row-gap" => parts.set(parts.names[0], tokens)?,
        "line-clamp" => match tokens {
            [token] if token.keyword() == Some("none") => {
                parts.set(P::MaxLines, one(token))?;
                parts.set(P::Continue, &[Token::ident("auto")])?;
                parts.set(P::BlockEllipsis, one(token))?;
            }
            [lines] => {
                lines.as_int()?;
                parts.set(P::MaxLines, one(lines))?;
                parts.set(P::Continue, &[Token::ident("discard")])?;
                parts.set(P::BlockEllipsis, &[Token::ident("auto")])?;
            }
            [lines, ellipsis] => {
                lines.as_int().filter(|n| *n != 0)?;
                parts.set(P::MaxLines, one(lines))?;
                parts.set(P::Continue, &[Token::ident("discard")])?;
                parts.set(P::BlockEllipsis, one(ellipsis))?;
            }
            _ => return None,
        },
        "text-align" => {
            let keyword = single_keyword(tokens)?;
            let everywhere = if keyword == "justify-all" { Token::ident("justify") } else { tokens[0].clone() };
            parts.set(P::TextAlignAll, one(&everywhere))?;
            let last = if keyword == "justify" { Token::ident("start") } else { everywhere };
            parts.set(P::TextAlignLast, &[last])?;
        }
        // Not supported by WeasyPrint.
        _ => return None,
    }
    Some(())
}

fn border_image(name: &str, mut tokens: &[Token], base: Option<&str>, parts: &mut Parts) -> Option<()> {
    // How many tokens from the start are good together.
    let count = |property: P, tokens: &[Token], first: usize| {
        let mut count = first;
        while count < tokens.len() && value(property, &tokens[..count + 1], base).is_some() {
            count += 1;
        }
        count
    };
    let mut take = |property: P, suffix: &str, tokens: &mut &[Token], first: usize| {
        let count = count(property, tokens, first);
        let (taken, rest) = tokens.split_at(count);
        *tokens = rest;
        if taken.is_empty() { None } else { parts.set_named(&format!("{name}-{suffix}"), taken) }
    };
    let skip_bar = |tokens: &mut &[Token]| {
        let has_bar = tokens.first().is_some_and(|t| t.is("/"));
        if has_bar {
            *tokens = &tokens[1..];
        }
        has_bar
    };
    while let Some(first) = tokens.first() {
        let one = &tokens[..1];
        if value(P::BorderImageSource, one, base).is_some() {
            take(P::BorderImageSource, "source", &mut tokens, 0)?;
        } else if name == "mask-border" && value(P::MaskBorderMode, one, base).is_some() {
            take(P::MaskBorderMode, "mode", &mut tokens, 0)?;
        } else if value(P::BorderImageRepeat, one, base).is_some() {
            // Each keyword is checked on its own, so there can be too many.
            let is_repeat = |t: &Token| value(P::BorderImageRepeat, std::slice::from_ref(t), base).is_some();
            let count = tokens.iter().take_while(|t| is_repeat(t)).count();
            take(P::BorderImageRepeat, "repeat", &mut tokens, count)?;
        } else if first.keyword() == Some("fill") || value(P::BorderImageSlice, one, base).is_some() {
            take(P::BorderImageSlice, "slice", &mut tokens, 1)?;
            if !skip_bar(&mut tokens) {
                continue;
            }
            if value(P::BorderImageWidth, tokens.get(..1)?, base).is_some() {
                take(P::BorderImageWidth, "width", &mut tokens, 1)?;
                if !skip_bar(&mut tokens) {
                    continue;
                }
            } else if !skip_bar(&mut tokens) {
                return None;
            }
            take(P::BorderImageOutset, "outset", &mut tokens, 0)?;
        } else {
            return None;
        }
    }
    Some(())
}

/// A layer of a background, or `None` for what was not given.
#[derive(Default)]
struct Layer {
    color: Option<Value>,
    image: Option<Value>,
    repeat: Option<Value>,
    attachment: Option<Value>,
    position: Option<Value>,
    size: Option<Value>,
    clip: Option<Value>,
    origin: Option<Value>,
}

/// Keeps the value if there is one. Fails if there was one before.
fn add(place: &mut Option<Value>, value: Option<Value>) -> Option<bool> {
    let is_good = value.is_some();
    if is_good {
        if place.is_some() {
            return None;
        }
        *place = value;
    }
    Some(is_good)
}

fn background_layer(mut tokens: &[Token], base: Option<&str>, is_last: bool) -> Option<Layer> {
    let mut layer = Layer::default();
    'tokens: while !tokens.is_empty() {
        let two = &tokens[..tokens.len().min(2)];
        if add(&mut layer.repeat, validate::background_repeat(two))? {
            tokens = &tokens[two.len()..];
            continue;
        }
        let one = &tokens[..1];
        if (is_last && add(&mut layer.color, value(P::BackgroundColor, one, base))?)
            || add(&mut layer.image, validate::image_or_none(one, base))?
            || add(&mut layer.repeat, validate::background_repeat(one))?
            || add(&mut layer.attachment, validate::background_attachment(one))?
        {
            tokens = &tokens[1..];
            continue;
        }
        for count in (1..=tokens.len().min(4)).rev() {
            let Some(place) = position(&tokens[..count]) else { continue };
            add(&mut layer.position, Some(place))?;
            tokens = &tokens[count..];
            if tokens.first().is_some_and(|t| t.is("/")) {
                for count in [2, 1] {
                    if let Some(size) = tokens.get(1..count + 1)
                        && let Some(size) = validate::background_size(size)
                    {
                        add(&mut layer.size, Some(size))?;
                        tokens = &tokens[count + 1..];
                    }
                }
            }
            continue 'tokens;
        }
        let origin = validate::background_box(one);
        if !add(&mut layer.origin, origin.clone())? {
            return None;
        }
        tokens = &tokens[1..];
        // One keyword sets both.
        if add(&mut layer.clip, tokens.get(..1).and_then(validate::background_box))? {
            tokens = &tokens[1..];
        } else {
            add(&mut layer.clip, origin)?;
        }
    }
    Some(layer)
}

fn background(tokens: &[Token], base: Option<&str>) -> Option<Longhands> {
    let layers = split_on_comma(tokens);
    let last = layers.len() - 1;
    let layers =
        layers.iter().enumerate().map(|(i, l)| background_layer(l, base, i == last)).collect::<Option<Vec<_>>>()?;
    let all = |name: P, get: fn(&Layer) -> &Option<Value>| {
        let default = name.initial().at(0).clone();
        let values = layers.iter().map(|l| get(l).clone().unwrap_or_else(|| default.clone()));
        (name, Specified::Value(list(values)))
    };
    let color = layers[last].color.clone().unwrap_or_else(|| P::BackgroundColor.initial());
    Some(vec![
        all(P::BackgroundImage, |l| &l.image),
        all(P::BackgroundRepeat, |l| &l.repeat),
        all(P::BackgroundAttachment, |l| &l.attachment),
        all(P::BackgroundPosition, |l| &l.position),
        all(P::BackgroundSize, |l| &l.size),
        all(P::BackgroundClip, |l| &l.clip),
        all(P::BackgroundOrigin, |l| &l.origin),
        (P::BackgroundColor, Specified::Value(color)),
    ])
}

pub fn font_variant(tokens: &[Token]) -> Option<Vec<(P, Vec<Token>)>> {
    let names = [
        P::FontVariantAlternates,
        P::FontVariantCaps,
        P::FontVariantEastAsian,
        P::FontVariantLigatures,
        P::FontVariantNumeric,
        P::FontVariantPosition,
    ];
    if let Some(keyword @ ("normal" | "none")) = single_keyword(tokens) {
        let value = |name| if name == P::FontVariantLigatures { keyword } else { "normal" };
        return Some(names.map(|name| (name, vec![Token::ident(value(name))])).to_vec());
    }
    let mut features = names.map(|name| (name, Vec::new()));
    for token in tokens {
        if token.keyword() == Some("normal") {
            return None;
        }
        let one = std::slice::from_ref(token);
        features.iter_mut().find(|(name, _)| value(*name, one, None).is_some())?.1.push(token.clone());
    }
    Some(features.into_iter().filter(|(_, tokens)| !tokens.is_empty()).collect())
}

fn font(tokens: &[Token], base: Option<&str>, parts: &mut Parts) -> Option<()> {
    let is = |property: P, token: &Token| value(property, std::slice::from_ref(token), base).is_some();
    if matches!(
        single_keyword(tokens),
        Some("caption" | "icon" | "menu" | "message-box" | "small-caption" | "status-bar")
    ) {
        return None;
    }
    let mut tokens = tokens.iter();
    // The first four are optional and in any order.
    let mut size = None;
    for _ in 0..4 {
        let token = tokens.next()?;
        if token.keyword() == Some("normal") {
            continue;
        }
        let name = if is(P::FontStyle, token) {
            P::FontStyle
        } else if token.keyword() == Some("small-caps") {
            P::FontVariantCaps
        } else if is(P::FontWeight, token) {
            P::FontWeight
        } else if is(P::FontStretch, token) {
            P::FontStretch
        } else {
            size = Some(token);
            break;
        };
        parts.set(name, std::slice::from_ref(token))?;
    }
    let size = match size {
        Some(size) => size,
        None => tokens.next()?,
    };
    parts.set(P::FontSize, std::slice::from_ref(size))?;
    let mut rest = tokens.as_slice();
    if rest.first()?.is("/") {
        parts.set(P::LineHeight, rest.get(1..2)?)?;
        rest = &rest[2..];
    }
    validate::font_family(rest).is_some().then_some(())?;
    parts.set(P::FontFamily, rest)
}

fn flex(tokens: &[Token], base: Option<&str>, parts: &mut Parts) -> Option<()> {
    let zero = Token::number(0.0);
    if single_keyword(tokens) == Some("none") {
        parts.set(P::FlexGrow, std::slice::from_ref(&zero))?;
        parts.set(P::FlexShrink, &[zero])?;
        return parts.set(P::FlexBasis, &[Token::ident("auto")]);
    }
    let (mut grow, mut shrink, mut basis) = (None, None, None);
    for token in tokens {
        // A zero without a unit is a factor, unless both are known.
        let is_factor = token.as_int() == Some(0) && !(grow.is_some() && shrink.is_some());
        if basis.is_none() && !is_factor && value(P::FlexBasis, std::slice::from_ref(token), base).is_some() {
            basis = Some(token.clone());
        } else if grow.is_none() {
            grow = Some(token.as_number()?);
        } else if shrink.is_none() {
            shrink = Some(token.as_number()?);
        } else {
            return None;
        }
    }
    parts.set(P::FlexGrow, &[Token::number(grow.unwrap_or(1.0))])?;
    parts.set(P::FlexShrink, &[Token::number(shrink.unwrap_or(1.0))])?;
    parts.set(P::FlexBasis, &[basis.unwrap_or(zero)])
}

fn grid_template(tokens: &[Token]) -> Option<Vec<(P, Vec<Token>)>> {
    let none = vec![Token::ident("none")];
    if single_keyword(tokens) == Some("none") {
        return Some(vec![
            (P::GridTemplateColumns, none.clone()),
            (P::GridTemplateRows, none.clone()),
            (P::GridTemplateAreas, none),
        ]);
    }
    // The other forms are not supported by WeasyPrint.
    let parts: Vec<&[Token]> = tokens.split(|t| t.is("/")).collect();
    let [rows, columns] = parts[..] else { return None };
    validate::grid_template(rows).filter(|v| !v.items().is_empty() || v.is("none"))?;
    validate::grid_template(columns).filter(|v| !v.items().is_empty() || v.is("none"))?;
    Some(vec![
        (P::GridTemplateColumns, columns.to_vec()),
        (P::GridTemplateRows, rows.to_vec()),
        (P::GridTemplateAreas, none),
    ])
}

fn grid(tokens: &[Token], parts: &mut Parts) -> Option<()> {
    let (auto, none) = (Token::ident("auto"), Token::ident("none"));
    if let Some(template) = grid_template(tokens) {
        for (name, tokens) in template {
            parts.set(name, &tokens)?;
        }
        parts.set(P::GridAutoColumns, std::slice::from_ref(&auto))?;
        parts.set(P::GridAutoRows, &[auto])?;
        return parts.set(P::GridAutoFlow, &[Token::ident("row")]);
    }
    let sides: Vec<&[Token]> = tokens.split(|t| t.is("/")).collect();
    if sides.len() != 2 {
        return None;
    }
    let mut auto_track = None;
    let mut dense = None;
    let mut templates = [Vec::new(), Vec::new()];
    for (track, side) in sides.iter().enumerate() {
        let mut has_flow = false;
        for (i, token) in side.iter().enumerate() {
            let is_elsewhere = auto_track.is_some_and(|t| t != track);
            match token.keyword() {
                Some("dense") => {
                    if dense.is_some() || is_elsewhere {
                        return None;
                    }
                    dense = Some(token.clone());
                    auto_track = Some(track);
                }
                Some("auto-flow") => {
                    if has_flow || is_elsewhere {
                        return None;
                    }
                    has_flow = true;
                    auto_track = Some(track);
                }
                _ if i == side.len() - 1 => templates[track].push(token.clone()),
                _ => return None,
            }
        }
    }
    let track = auto_track?;
    let names = [(P::GridAutoRows, P::GridTemplateRows), (P::GridAutoColumns, P::GridTemplateColumns)];
    let mut flow = vec![Token::ident(["row", "column"][track])];
    flow.extend(dense);
    parts.set(P::GridAutoFlow, &flow)?;
    parts.set(names[track].0, &templates[track])?;
    parts.set(names[1 - track].0, &[auto])?;
    parts.set(names[track].1, std::slice::from_ref(&none))?;
    parts.set(names[1 - track].1, &templates[1 - track])?;
    parts.set(P::GridTemplateAreas, &[none])
}

fn grid_lines(tokens: &[Token], most: usize) -> Option<Vec<Vec<Token>>> {
    let given: Vec<&[Token]> = tokens.split(|t| t.is("/")).collect();
    if given.len() > most {
        return None;
    }
    // Lines that have only a name are used again.
    let or_auto = |tokens: &[Token]| {
        let line = validate::grid_line(tokens)?;
        let is_name = line.items().len() == 3 && line.at(0).is_none() && line.at(1).is_none();
        Some(if is_name { tokens.to_vec() } else { vec![Token::ident("auto")] })
    };
    let others = given.iter().map(|tokens| or_auto(tokens)).collect::<Option<Vec<_>>>()?;
    let mut lines: Vec<Vec<Token>> = given.iter().map(|tokens| tokens.to_vec()).collect();
    if given.len() <= 1 {
        lines.push(others[0].clone());
    }
    if given.len() <= 2 && most > 2 {
        lines.push(others[0].clone());
    }
    if given.len() <= 3 && most > 2 {
        lines.push(others.get(1).unwrap_or(&others[0]).clone());
    }
    Some(lines)
}
