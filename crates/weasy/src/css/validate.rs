//! What values each property takes.

use super::color::{self, Paint};
use super::parse::{
    self, angle, comma_separated, content_part, function, length, position, resolution, single_keyword, url,
};
use super::property::Property;
use super::token::{Token, tokenize};
use super::value::{Unit, Value, ZERO, list, paint, tagged, word};

/// The value, if it is right.
pub fn value(property: Property, tokens: &[Token], base: Option<&str>) -> Option<Value> {
    use Property as P;
    let keyword = |allowed: &[&str]| single_keyword(tokens).filter(|k| allowed.contains(k)).map(word);
    let single = if let [token] = tokens { Some(token) } else { None };
    let is_keyword = |token: &Token, wanted: &str| token.keyword() == Some(wanted);
    match property {
        P::BackgroundAttachment => comma_separated(tokens, background_attachment),
        P::BackgroundColor
        | P::BorderTopColor
        | P::BorderRightColor
        | P::BorderBottomColor
        | P::BorderLeftColor
        | P::ColumnRuleColor
        | P::TextDecorationColor => color::parse(single?).map(paint),
        P::OutlineColor => match single? {
            token if is_keyword(token, "invert") => Some(paint(Paint::Current)),
            token => color::parse(token).map(paint),
        },
        P::BorderCollapse => keyword(&["separate", "collapse"]),
        P::EmptyCells => keyword(&["show", "hide"]),
        P::Color => match color::parse(single?)? {
            Paint::Current => Some(word("inherit")),
            color => Some(paint(color)),
        },
        P::BackgroundImage => comma_separated(tokens, |tokens| image_or_none(tokens, base)),
        P::ListStyleImage => {
            let token = single?;
            if is_keyword(token, "none") {
                return Some(tagged("none", Value::None));
            }
            Some(tagged("url", word(parse::external(&url(token, base)?)?)))
        }
        P::TransformOrigin => {
            // There are only two dimensions.
            let tokens = if tokens.len() == 3 { &tokens[..2] } else { tokens };
            parse::point(tokens).map(list)
        }
        P::BackgroundPosition | P::ObjectPosition => comma_separated(tokens, position),
        P::BackgroundRepeat => comma_separated(tokens, background_repeat),
        P::BackgroundSize => comma_separated(tokens, background_size),
        P::BackgroundClip | P::BackgroundOrigin => comma_separated(tokens, background_box),
        P::BorderSpacing => pair_of_lengths(tokens, false),
        P::BorderTopLeftRadius | P::BorderTopRightRadius | P::BorderBottomLeftRadius | P::BorderBottomRightRadius => {
            pair_of_lengths(tokens, true)
        }
        P::BorderTopStyle | P::BorderRightStyle | P::BorderBottomStyle | P::BorderLeftStyle | P::ColumnRuleStyle => {
            keyword(&["none", "hidden", "dotted", "dashed", "double", "inset", "outset", "groove", "ridge", "solid"])
        }
        P::OutlineStyle => {
            keyword(&["none", "dotted", "dashed", "double", "inset", "outset", "groove", "ridge", "solid"])
        }
        P::BreakBefore | P::BreakAfter => keyword(&[
            "auto",
            "avoid",
            "avoid-page",
            "page",
            "left",
            "right",
            "recto",
            "verso",
            "avoid-column",
            "column",
            "always",
        ]),
        P::BreakInside => keyword(&["auto", "avoid", "avoid-page", "avoid-column"]),
        P::BoxDecorationBreak => keyword(&["slice", "clone"]),
        P::BlockEllipsis => match single? {
            Token::Str(text) => Some(tagged("string", word(text))),
            _ => keyword(&["none", "auto"]),
        },
        P::Continue => keyword(&["auto", "discard"]),
        P::MaxLines => positive_int(single?).or_else(|| keyword(&["none"])),
        P::MarginBreak => keyword(&["auto", "keep", "discard"]),
        P::Page => match single? {
            Token::Ident(_, lower) if &**lower == "auto" => Some(word("auto")),
            Token::Ident(name, _) => Some(word(name)),
            _ => None,
        },
        P::BleedLeft | P::BleedRight | P::BleedTop | P::BleedBottom => {
            keyword(&["auto"]).or_else(|| length(single?, true, false))
        }
        P::Marks => match tokens {
            [a, b] => match (a.keyword()?, b.keyword()?) {
                ("crop", "cross") | ("cross", "crop") => Some(list([word(a.keyword()?), word(b.keyword()?)])),
                _ => None,
            },
            [token] => match token.keyword()? {
                "none" => Some(list([])),
                mark @ ("crop" | "cross") => Some(list([word(mark)])),
                _ => None,
            },
            _ => None,
        },
        P::BorderTopWidth
        | P::BorderRightWidth
        | P::BorderBottomWidth
        | P::BorderLeftWidth
        | P::ColumnRuleWidth
        | P::OutlineWidth => length(single?, false, false).or_else(|| keyword(&["thin", "medium", "thick"])),
        P::BorderImageSource | P::MaskBorderSource => image_or_none(tokens, base),
        P::BorderImageSlice | P::MaskBorderSlice => border_image_slice(tokens),
        P::BorderImageWidth | P::MaskBorderWidth => up_to_four(tokens, |token| match token {
            Token::Ident(_, lower) if &**lower == "auto" => Some(word("auto")),
            Token::Number(n) if n.value >= 0.0 => Some(Value::Dim(n.value, Unit::None)),
            token => length(token, false, true),
        }),
        P::BorderImageOutset | P::MaskBorderOutset => up_to_four(tokens, |token| match token {
            Token::Number(n) if n.value >= 0.0 => Some(Value::Dim(n.value, Unit::None)),
            token => length(token, false, false),
        }),
        P::BorderImageRepeat | P::MaskBorderRepeat => {
            if !matches!(tokens.len(), 1 | 2) {
                return None;
            }
            keywords(tokens, &["stretch", "repeat", "round", "space"])
        }
        P::MaskBorderMode => keyword(&["luminance", "alpha"]),
        P::ColumnWidth => length(single?, false, false).or_else(|| keyword(&["auto"])),
        P::ColumnSpan => keyword(&["all", "none"]),
        P::BoxSizing => keyword(&["padding-box", "border-box", "content-box"]),
        P::CaptionSide => keyword(&["top", "bottom"]),
        P::Clear => keyword(&["left", "right", "both", "none"]),
        P::Clip => {
            let token = single?;
            if let Some(("rect", args)) = function(token)
                && args.len() == 4
            {
                let side = |arg: &Token| {
                    if is_keyword(arg, "auto") { Some(word("auto")) } else { length(arg, true, false) }
                };
                return args.into_iter().map(side).collect::<Option<Vec<_>>>().map(list);
            }
            is_keyword(token, "auto").then(|| list([]))
        }
        P::Content => content(tokens, base),
        P::CounterIncrement => counter(tokens, 1),
        P::CounterReset | P::CounterSet => counter(tokens, 0),
        P::Top | P::Right | P::Bottom | P::Left | P::MarginTop | P::MarginRight | P::MarginBottom | P::MarginLeft => {
            length(single?, true, true).or_else(|| keyword(&["auto"]))
        }
        P::Width | P::Height | P::MinWidth | P::MinHeight => {
            length(single?, false, true).or_else(|| keyword(&["auto"]))
        }
        P::ColumnGap | P::RowGap => length(single?, false, true).or_else(|| keyword(&["normal"])),
        P::ColumnFill => keyword(&["auto", "balance"]),
        P::Direction => keyword(&["ltr", "rtl"]),
        P::Display => display(tokens),
        P::Float => keyword(&["left", "right", "footnote", "none"]),
        P::FontFamily => comma_separated(tokens, font_family),
        P::FontKerning => keyword(&["auto", "normal", "none"]),
        P::FontLanguageOverride => keyword(&["normal"]).or_else(|| single?.as_str().map(|s| word(s))),
        P::FontVariantLigatures => keyword(&["normal", "none"]).or_else(|| {
            one_of_each(
                tokens,
                &[
                    &["common-ligatures", "no-common-ligatures"],
                    &["historical-ligatures", "no-historical-ligatures"],
                    &["discretionary-ligatures", "no-discretionary-ligatures"],
                    &["contextual", "no-contextual"],
                ],
            )
        }),
        P::FontVariantPosition => keyword(&["normal", "sub", "super"]),
        P::FontVariantCaps => keyword(&[
            "normal",
            "small-caps",
            "all-small-caps",
            "petite-caps",
            "all-petite-caps",
            "unicase",
            "titling-caps",
        ]),
        P::FontVariantNumeric => keyword(&["normal"]).or_else(|| {
            one_of_each(
                tokens,
                &[
                    &["lining-nums", "oldstyle-nums"],
                    &["proportional-nums", "tabular-nums"],
                    &["diagonal-fractions", "stacked-fractions"],
                    &["ordinal"],
                    &["slashed-zero"],
                ],
            )
        }),
        P::FontVariantAlternates => keyword(&["normal", "historical-forms"]),
        P::FontVariantEastAsian => keyword(&["normal"]).or_else(|| {
            one_of_each(
                tokens,
                &[
                    &["jis78", "jis83", "jis90", "jis04", "simplified", "traditional"],
                    &["full-width", "proportional-width"],
                    &["ruby"],
                ],
            )
        }),
        P::FontFeatureSettings => keyword(&["normal"]).or_else(|| comma_separated(tokens, font_feature)),
        P::FontVariationSettings => keyword(&["normal"]).or_else(|| {
            comma_separated(tokens, |tokens| match tokens {
                [Token::Str(axis), Token::Number(n)] => Some(list([word(axis), Value::Num(n.value)])),
                _ => None,
            })
        }),
        P::FontSize => length(single?, false, true).or_else(|| {
            keyword(&["smaller", "larger", "xx-small", "x-small", "small", "medium", "large", "x-large", "xx-large"])
        }),
        P::FontStyle => keyword(&["normal", "italic", "oblique"]),
        P::FontStretch => keyword(&FONT_STRETCH),
        P::FontWeight => keyword(&["normal", "bold", "bolder", "lighter"]).or_else(|| font_weight(single?)),
        P::ObjectFit => keyword(&["fill", "contain", "cover", "none", "scale-down"]),
        P::ImageResolution => resolution(single?).map(Value::Num),
        P::LetterSpacing | P::WordSpacing => keyword(&["normal"]).or_else(|| length(single?, true, false)),
        P::LineHeight => match single? {
            Token::Number(n) if n.value >= 0.0 => Some(Value::Dim(n.value, Unit::None)),
            Token::Percentage(n) if n.value >= 0.0 => Some(Value::Dim(n.value, Unit::Percent)),
            token @ Token::Dimension(..) => length(token, false, false),
            _ => keyword(&["normal"]),
        },
        P::ListStylePosition => keyword(&["inside", "outside"]),
        P::ListStyleType => list_style_type(single?),
        P::PaddingTop | P::PaddingRight | P::PaddingBottom | P::PaddingLeft => length(single?, false, true),
        P::MaxWidth | P::MaxHeight => {
            length(single?, false, true).or_else(|| keyword(&["none"]).map(|_| Value::Dim(f64::INFINITY, Unit::Px)))
        }
        P::Opacity => match single? {
            Token::Number(n) => Some(Value::Num(n.value.clamp(0.0, 1.0))),
            Token::Percentage(n) => Some(Value::Num((n.value / 100.0).clamp(0.0, 1.0))),
            _ => None,
        },
        P::ZIndex => single?.as_int().map(Value::Int).or_else(|| keyword(&["auto"])),
        P::Orphans | P::Widows => positive_int(single?),
        P::ColumnCount => positive_int(single?).or_else(|| keyword(&["auto"])),
        P::Overflow => keyword(&["auto", "visible", "hidden", "scroll"]),
        P::TextOverflow => keyword(&["clip", "ellipsis"]),
        P::Position => match single? {
            Token::Function(f) if &*f.name == "running" => match &f.arguments[..] {
                [Token::Ident(name, _)] => Some(tagged("running()", word(name))),
                _ => None,
            },
            _ => keyword(&["static", "relative", "absolute", "fixed"]),
        },
        P::Quotes => keyword(&["auto", "none"]).or_else(|| {
            if tokens.is_empty() || !tokens.len().is_multiple_of(2) {
                return None;
            }
            let texts = tokens.iter().map(|t| t.as_str().map(|s| word(s))).collect::<Option<Vec<_>>>()?;
            let every_other = |start: usize| list(texts[start..].iter().step_by(2).cloned());
            Some(list([every_other(0), every_other(1)]))
        }),
        P::TableLayout => keyword(&["fixed", "auto"]),
        P::TextAlignAll => keyword(&["left", "right", "center", "justify", "start", "end"]),
        P::TextAlignLast => keyword(&["auto", "left", "right", "center", "justify", "start", "end"]),
        P::TextDecorationLine => {
            if !tokens.is_empty() && tokens.iter().all(|t| is_keyword(t, "none")) {
                return Some(word("none"));
            }
            let lines = keywords(tokens, &["underline", "overline", "line-through", "blink"])?;
            let is_unique = lines.items().iter().enumerate().all(|(i, line)| !lines.items()[..i].contains(line));
            is_unique.then_some(lines)
        }
        P::TextDecorationStyle => keyword(&["solid", "double", "dotted", "dashed", "wavy"]),
        P::TextIndent => length(single?, true, true),
        P::TextTransform => keyword(&["none", "uppercase", "lowercase", "capitalize", "full-width"]),
        P::VerticalAlign => length(single?, true, true)
            .or_else(|| keyword(&["baseline", "middle", "sub", "super", "text-top", "text-bottom", "top", "bottom"])),
        P::Visibility => keyword(&["visible", "hidden", "collapse"]),
        P::WhiteSpace => keyword(&["normal", "pre", "nowrap", "pre-wrap", "pre-line"]),
        P::OverflowWrap => keyword(&["anywhere", "normal", "break-word"]),
        P::WordBreak => keyword(&["normal", "break-all"]),
        P::FlexBasis => length(single?, false, true).or_else(|| keyword(&["auto", "content"])),
        P::FlexDirection => keyword(&["row", "row-reverse", "column", "column-reverse"]),
        P::FlexGrow | P::FlexShrink => single?.as_number().map(Value::Num),
        P::FlexWrap => keyword(&["nowrap", "wrap", "wrap-reverse"]),
        P::GridAutoColumns | P::GridAutoRows => tokens.iter().map(track_size).collect::<Option<Vec<_>>>().map(list),
        P::GridAutoFlow => match tokens {
            [token] => match token.keyword()? {
                flow @ ("row" | "column") => Some(list([word(flow)])),
                "dense" => Some(list([word("dense"), word("row")])),
                _ => None,
            },
            [_, _] => {
                let flow = list(tokens.iter().map(|t| t.keyword().map_or(Value::None, word)));
                (flow.has("dense") && (flow.has("row") || flow.has("column"))).then_some(flow)
            }
            _ => None,
        },
        P::GridTemplateColumns | P::GridTemplateRows => grid_template(tokens),
        P::GridTemplateAreas => keyword(&["none"]).or_else(|| grid_areas(tokens)),
        P::GridRowStart | P::GridRowEnd | P::GridColumnStart | P::GridColumnEnd => grid_line(tokens),
        P::JustifyContent => alignment(
            tokens,
            &[
                "center",
                "space-between",
                "space-around",
                "space-evenly",
                "stretch",
                "normal",
                "flex-start",
                "flex-end",
                "start",
                "end",
                "left",
                "right",
            ],
            &["center", "start", "end", "flex-start", "flex-end", "left", "right"],
            false,
        ),
        P::JustifyItems => alignment(
            tokens,
            &[
                "normal",
                "stretch",
                "center",
                "start",
                "end",
                "self-start",
                "self-end",
                "flex-start",
                "flex-end",
                "left",
                "right",
                "legacy",
            ],
            &["center", "start", "end", "self-start", "self-end", "flex-start", "flex-end", "left", "right"],
            true,
        )
        .or_else(|| {
            let both = list(tokens.iter().map(|t| t.keyword().map_or(Value::None, word)));
            let is_legacy = tokens.len() == 2
                && !both.at(0).is_any(&["safe", "unsafe"])
                && !both.has("baseline")
                && both.has("legacy")
                && ["left", "right", "center"].iter().any(|side| both.has(side));
            is_legacy.then_some(both)
        }),
        P::JustifySelf => alignment(
            tokens,
            &[
                "auto",
                "normal",
                "stretch",
                "center",
                "start",
                "end",
                "self-start",
                "self-end",
                "flex-start",
                "flex-end",
                "left",
                "right",
            ],
            &["center", "start", "end", "self-start", "self-end", "flex-start", "flex-end", "left", "right"],
            true,
        ),
        P::AlignItems => alignment(
            tokens,
            &["normal", "stretch", "center", "start", "end", "self-start", "self-end", "flex-start", "flex-end"],
            &["center", "start", "end", "self-start", "self-end", "flex-start", "flex-end"],
            true,
        ),
        P::AlignSelf => alignment(
            tokens,
            &[
                "auto",
                "normal",
                "stretch",
                "center",
                "start",
                "end",
                "self-start",
                "self-end",
                "flex-start",
                "flex-end",
            ],
            &["center", "start", "end", "self-start", "self-end", "flex-start", "flex-end"],
            true,
        ),
        P::AlignContent => alignment(
            tokens,
            &[
                "center",
                "space-between",
                "space-around",
                "space-evenly",
                "stretch",
                "normal",
                "flex-start",
                "flex-end",
                "start",
                "end",
            ],
            &["center", "start", "end", "flex-start", "flex-end"],
            true,
        ),
        P::Order => single?.as_int().map(Value::Int),
        P::ImageRendering => keyword(&["auto", "crisp-edges", "pixelated"]),
        P::ImageOrientation => keyword(&["none", "from-image"]).or_else(|| {
            let (mut turn, mut is_flipped) = (None, false);
            for token in tokens {
                if is_keyword(token, "flip") {
                    if is_flipped {
                        return None;
                    }
                    is_flipped = true;
                } else if turn.is_none() {
                    turn = Some(angle(token)?);
                } else {
                    return None;
                }
            }
            Some(list([Value::Num(turn.unwrap_or(0.0)), Value::Int(is_flipped as i64)]))
        }),
        P::Size => size(tokens),
        P::Anchor => keyword(&["none"]).or_else(|| attr_name(single?)),
        P::Link => keyword(&["none"]).or_else(|| url(single?, base)).or_else(|| attr_name(single?)),
        P::TabSize => match single?.as_int() {
            Some(spaces) if spaces >= 0 => Some(Value::Int(spaces)),
            _ => length(single?, false, false),
        },
        P::Hyphens => keyword(&["none", "manual", "auto"]),
        P::HyphenateCharacter => match single? {
            Token::Str(text) => Some(word(text)),
            _ => keyword(&["auto"]).map(|_| word("‐")),
        },
        P::HyphenateLimitZone => length(single?, false, true),
        P::HyphenateLimitChars => {
            if !(1..=3).contains(&tokens.len()) {
                return None;
            }
            let defaults = [5, 2, 2];
            let mut limits = Vec::new();
            for (token, default) in tokens.iter().zip(defaults) {
                limits.push(if is_keyword(token, "auto") { default } else { token.as_int()? });
            }
            if limits.len() == 1 {
                limits.push(2);
            }
            if limits.len() == 2 {
                limits.push(limits[1]);
            }
            Some(list(limits.into_iter().map(Value::Int)))
        }
        P::Lang => match single? {
            Token::Str(text) => Some(tagged("string", word(text))),
            token => keyword(&["none"]).or_else(|| attr_name(token)),
        },
        P::BookmarkLabel => content_parts(tokens, base),
        P::BookmarkLevel => positive_int(single?).or_else(|| keyword(&["none"])),
        P::BookmarkState => keyword(&["open", "closed"]),
        P::FootnoteDisplay => keyword(&["block", "inline", "compact"]),
        P::FootnotePolicy => keyword(&["auto", "line", "block"]),
        P::StringSet => comma_separated(tokens, |tokens| match tokens {
            [] => None,
            [token] => is_keyword(token, "none").then(|| tagged("none", list([]))),
            [name, parts @ ..] => Some(list([word(name.as_ident()?), content_parts(parts, base)?])),
        }),
        P::Transform => {
            if single_keyword(tokens) == Some("none") {
                return Some(list([]));
            }
            tokens.iter().map(transform).collect::<Option<Vec<_>>>().map(list)
        }
        P::Appearance => keyword(&["none", "auto"]),
        _ => None,
    }
}

pub const FONT_STRETCH: [&str; 9] = [
    "ultra-condensed",
    "extra-condensed",
    "condensed",
    "semi-condensed",
    "normal",
    "semi-expanded",
    "expanded",
    "extra-expanded",
    "ultra-expanded",
];

fn keywords(tokens: &[Token], allowed: &[&str]) -> Option<Value> {
    let words = tokens.iter().map(|t| t.keyword().filter(|k| allowed.contains(k)).map(word));
    words.collect::<Option<Vec<_>>>().filter(|w| !w.is_empty()).map(list)
}

fn positive_int(token: &Token) -> Option<Value> {
    token.as_int().filter(|v| *v >= 1).map(Value::Int)
}

fn attr_name(token: &Token) -> Option<Value> {
    match function(token)? {
        ("attr", args) => match args[..] {
            [Token::Ident(name, _)] => Some(tagged("attr()", word(name))),
            _ => None,
        },
        _ => None,
    }
}

pub fn font_weight(token: &Token) -> Option<Value> {
    token.as_int().filter(|w| (100..=900).contains(w) && w % 100 == 0).map(Value::Int)
}

pub fn background_attachment(tokens: &[Token]) -> Option<Value> {
    single_keyword(tokens).filter(|k| ["scroll", "fixed", "local"].contains(k)).map(word)
}

pub fn background_box(tokens: &[Token]) -> Option<Value> {
    single_keyword(tokens).filter(|k| ["border-box", "padding-box", "content-box"].contains(k)).map(word)
}

pub fn image_or_none(tokens: &[Token], base: Option<&str>) -> Option<Value> {
    let [token] = tokens else { return None };
    if token.keyword() == Some("none") { Some(tagged("none", Value::None)) } else { parse::image(token, base) }
}

pub fn background_repeat(tokens: &[Token]) -> Option<Value> {
    let is_way = |k: &str| ["no-repeat", "repeat", "space", "round"].contains(&k);
    let pair = |x, y| Some(list([word(x), word(y)]));
    match tokens {
        [token] => match token.keyword()? {
            "repeat-x" => pair("repeat", "no-repeat"),
            "repeat-y" => pair("no-repeat", "repeat"),
            way if is_way(way) => pair(way, way),
            _ => None,
        },
        [x, y] => match (x.keyword()?, y.keyword()?) {
            (x, y) if is_way(x) && is_way(y) => pair(x, y),
            _ => None,
        },
        _ => None,
    }
}

pub fn background_size(tokens: &[Token]) -> Option<Value> {
    let one = |token: &Token| {
        if token.keyword() == Some("auto") { Some(word("auto")) } else { length(token, false, true) }
    };
    match tokens {
        [token] => match token.keyword() {
            Some(keyword @ ("contain" | "cover")) => Some(word(keyword)),
            _ => Some(list([one(token)?, word("auto")])),
        },
        [x, y] => Some(list([one(x)?, one(y)?])),
        _ => None,
    }
}

fn pair_of_lengths(tokens: &[Token], allows_percent: bool) -> Option<Value> {
    let one = |token| length(token, false, allows_percent);
    match tokens {
        [token] => one(token).map(|v| list([v.clone(), v])),
        [x, y] => Some(list([one(x)?, one(y)?])),
        _ => None,
    }
}

fn up_to_four(tokens: &[Token], one: impl Fn(&Token) -> Option<Value>) -> Option<Value> {
    let values = tokens.iter().map(one).collect::<Option<Vec<_>>>()?;
    (1..=4).contains(&values.len()).then(|| list(values))
}

fn border_image_slice(tokens: &[Token]) -> Option<Value> {
    let mut values = Vec::new();
    let mut has_fill = false;
    for (i, token) in tokens.iter().enumerate() {
        values.push(match token {
            Token::Percentage(n) if n.value >= 0.0 => Value::Dim(n.value, Unit::Percent),
            Token::Number(n) if n.value >= 0.0 => Value::Dim(n.value, Unit::None),
            token if token.keyword() == Some("fill") && !has_fill && (i == 0 || i == tokens.len() - 1) => {
                has_fill = true;
                word("fill")
            }
            _ => return None,
        });
    }
    (1..=4).contains(&(values.len() - has_fill as usize)).then(|| list(values))
}

fn content_parts(tokens: &[Token], base: Option<&str>) -> Option<Value> {
    tokens.iter().map(|t| content_part(t, base)).collect::<Option<Vec<_>>>().map(list)
}

fn content(mut tokens: &[Token], base: Option<&str>) -> Option<Value> {
    // Images that could be used instead.
    while tokens.len() >= 2 && tokens[1].is(",") {
        parse::image(&tokens[0], base).or_else(|| url(&tokens[0], base))?;
        tokens = &tokens[2..];
    }
    // The text for speech is not used.
    if let [rest @ .., _, slash, Token::Str(_)] = tokens
        && slash.is("/")
    {
        tokens = &tokens[..rest.len() + 1];
    }
    if tokens.is_empty() {
        return None;
    }
    match single_keyword(tokens) {
        Some(keyword @ ("normal" | "none")) => Some(list([word(keyword)])),
        _ => content_parts(tokens, base),
    }
}

fn counter(tokens: &[Token], default: i64) -> Option<Value> {
    if single_keyword(tokens) == Some("none") {
        return Some(list([]));
    }
    let mut results = Vec::new();
    let mut tokens = tokens.iter().peekable();
    while let Some(token) = tokens.next() {
        let name = token.as_ident()?;
        if matches!(&**name, "none" | "initial" | "inherit") {
            return None;
        }
        let number = tokens.peek().and_then(|t| t.as_int());
        if number.is_some() {
            tokens.next();
        }
        results.push(list([word(name), Value::Int(number.unwrap_or(default))]));
    }
    Some(list(results))
}

fn display(tokens: &[Token]) -> Option<Value> {
    let names = tokens.iter().map(|t| t.as_ident().map(|n| &**n)).collect::<Option<Vec<_>>>()?;
    if let [name] = names[..] {
        match name {
            "none" | "table-caption" | "table-row-group" | "table-cell" | "table-header-group"
            | "table-footer-group" | "table-row" | "table-column-group" | "table-column" => {
                return Some(list([word(name)]));
            }
            "inline-table" | "inline-flex" | "inline-grid" => {
                return Some(list(name.split('-').map(word)));
            }
            "inline-block" => return Some(list([word("inline"), word("flow-root")])),
            _ => {}
        }
    }
    let (mut outside, mut inside, mut is_list_item) = (None, None, false);
    for name in names {
        match name {
            "block" | "inline" if outside.is_none() => outside = Some(name),
            "flow" | "flow-root" | "table" | "flex" | "grid" if inside.is_none() => inside = Some(name),
            "list-item" if !is_list_item => is_list_item = true,
            _ => return None,
        }
    }
    let (outside, inside) = (outside.unwrap_or("block"), inside.unwrap_or("flow"));
    if !is_list_item {
        Some(list([word(outside), word(inside)]))
    } else if matches!(inside, "flow" | "flow-root") {
        Some(list([word(outside), word(inside), word("list-item")]))
    } else {
        None
    }
}

pub fn font_family(tokens: &[Token]) -> Option<Value> {
    if let [Token::Str(name)] = tokens {
        return Some(word(name));
    }
    let names = tokens.iter().map(|t| t.as_ident().map(|n| &**n)).collect::<Option<Vec<_>>>()?;
    (!names.is_empty()).then(|| word(&names.join(" ")))
}

/// Several keywords, at most one of each group.
fn one_of_each(tokens: &[Token], groups: &[&[&str]]) -> Option<Value> {
    let mut used = vec![false; groups.len()];
    let mut values = Vec::new();
    for token in tokens {
        let name = &**token.as_ident()?;
        let group = groups.iter().position(|group| group.contains(&name))?;
        if std::mem::replace(&mut used[group], true) {
            return None;
        }
        values.push(word(name));
    }
    (!values.is_empty()).then(|| list(values))
}

fn font_feature(tokens: &[Token]) -> Option<Value> {
    let (tag, value) = match tokens {
        [tag] => (tag, 1),
        [tag, Token::Ident(name, _)] => match &**name {
            "on" => (tag, 1),
            "off" => (tag, 0),
            _ => return None,
        },
        [tag, value] => (tag, value.as_int().filter(|v| *v >= 0)?),
        _ => return None,
    };
    let tag = tag.as_str().filter(|t| t.len() == 4 && t.bytes().all(|b| (0x20..=0x7f).contains(&b)))?;
    Some(list([word(tag), Value::Int(value)]))
}

pub fn list_style_type(token: &Token) -> Option<Value> {
    match token {
        Token::Ident(name, _) => Some(word(name)),
        Token::Str(text) => Some(tagged("string", word(text))),
        Token::Function(f) if &*f.name == "symbols" => {
            let arguments = parse::without_blanks(&f.arguments);
            let (system, symbols) = match arguments.first()? {
                Token::Ident(name, _) => (&**name, &arguments[1..]),
                _ => ("symbolic", &arguments[..]),
            };
            if !["cyclic", "numeric", "alphabetic", "symbolic", "fixed"].contains(&system) || symbols.is_empty() {
                return None;
            }
            let symbols = symbols.iter().map(|s| s.as_str().map(|s| word(s))).collect::<Option<Vec<_>>>()?;
            if matches!(system, "alphabetic" | "numeric") && symbols.len() < 2 {
                return None;
            }
            Some(tagged("symbols()", list(std::iter::once(word(system)).chain(symbols))))
        }
        _ => None,
    }
}

fn inflexible_breadth(token: &Token) -> Option<Value> {
    match token.keyword() {
        Some(keyword) => ["auto", "min-content", "max-content"].contains(&keyword).then(|| word(keyword)),
        None => length(token, false, true),
    }
}

fn track_breadth(token: &Token) -> Option<Value> {
    match token {
        Token::Dimension(n, unit) if n.value >= 0.0 && &**unit == "fr" => Some(Value::Dim(n.value, Unit::Fr)),
        _ => inflexible_breadth(token),
    }
}

fn minmax(min: Value, max: Value) -> Value {
    list([word("minmax()"), min, max])
}

fn track_size(token: &Token) -> Option<Value> {
    if let Some(breadth) = track_breadth(token) {
        return Some(breadth);
    }
    match function(token)? {
        ("minmax", args) => match args[..] {
            [min, max] => Some(minmax(inflexible_breadth(min)?, track_breadth(max)?)),
            _ => None,
        },
        ("fit-content", args) => match args[..] {
            [limit] => Some(tagged("fit-content()", length(limit, false, true)?)),
            _ => None,
        },
        _ => None,
    }
}

fn fixed_size(token: &Token) -> Option<Value> {
    if let Some(length) = length(token, false, true) {
        return Some(length);
    }
    let ("minmax", args) = function(token)? else { return None };
    let [min, max] = args[..] else { return None };
    match length(min, false, true) {
        Some(min) => Some(minmax(min, track_breadth(max)?)),
        None => {
            let min = min.keyword().filter(|k| ["min-content", "max-content", "auto"].contains(k))?;
            Some(minmax(word(min), length(max, false, true)?))
        }
    }
}

fn line_names(token: &Token) -> Option<Value> {
    let Token::Square(content) = token else { return None };
    let names = content.iter().filter(|t| **t != Token::Space).map(|t| t.as_ident().map(|n| word(n)));
    names.collect::<Option<Vec<_>>>().map(list)
}

/// Names of lines and sizes of tracks, in turn.
#[derive(Default)]
struct Tracks {
    values: Vec<Value>,
    is_after_names: bool,
    has_flexible: bool,
}

impl Tracks {
    fn push_names(&mut self, names: Value) -> Option<()> {
        if std::mem::replace(&mut self.is_after_names, true) {
            return None;
        }
        self.values.push(names);
        Some(())
    }

    fn push_size(&mut self, size: Value) {
        if !std::mem::replace(&mut self.is_after_names, false) {
            self.values.push(list([]));
        }
        self.values.push(size);
    }

    /// Reads names or a size. The outer option is whether it was one.
    fn read(&mut self, token: &Token) -> Option<Option<()>> {
        if let Some(names) = line_names(token) {
            return Some(self.push_names(names));
        }
        if let Some(size) = fixed_size(token) {
            self.push_size(size);
        } else {
            self.push_size(track_size(token)?);
            self.has_flexible = true;
        }
        Some(Some(()))
    }

    fn finish(mut self) -> Value {
        if !self.is_after_names {
            self.values.push(list([]));
        }
        list(self.values)
    }
}

fn repeat_count(token: &Token) -> Option<Value> {
    token.as_int().filter(|n| *n >= 1).map(Value::Int)
}

pub fn grid_template(tokens: &[Token]) -> Option<Value> {
    if single_keyword(tokens) == Some("none") {
        return Some(word("none"));
    }
    if tokens.first()?.keyword() == Some("subgrid") {
        let mut lines = Vec::new();
        for token in &tokens[1..] {
            if let Some(names) = line_names(token) {
                lines.push(names);
                continue;
            }
            let ("repeat", args) = function(token)? else { return None };
            let [count, names @ ..] = &args[..] else { return None };
            if names.is_empty() {
                return None;
            }
            let count =
                repeat_count(count).or_else(|| (count.keyword() == Some("auto-fill")).then(|| word("auto-fill")))?;
            let names = names.iter().filter_map(|t| line_names(t));
            lines.push(list([word("repeat()"), count, list(names)]));
        }
        return Some(tagged("subgrid", list(lines)));
    }
    let mut tracks = Tracks::default();
    let (mut has_auto_repeat, mut has_flexible) = (false, false);
    for token in tokens {
        if let Some(result) = tracks.read(token) {
            result?;
            continue;
        }
        let ("repeat", args) = function(token)? else { return None };
        let [count, sizes @ ..] = &args[..] else { return None };
        if sizes.is_empty() {
            return None;
        }
        let count = match repeat_count(count) {
            Some(count) => count,
            None => {
                count.keyword().filter(|k| ["auto-fill", "auto-fit"].contains(k))?;
                if std::mem::replace(&mut has_auto_repeat, true) {
                    return None;
                }
                word(count.as_ident()?)
            }
        };
        let mut repeated = Tracks::default();
        for size in sizes {
            repeated.read(size)??;
        }
        has_flexible |= repeated.has_flexible;
        tracks.push_size(list([word("repeat()"), count, repeated.finish()]));
    }
    (!(has_auto_repeat && (has_flexible || tracks.has_flexible))).then(|| tracks.finish())
}

fn grid_areas(tokens: &[Token]) -> Option<Value> {
    let mut rows: Vec<Vec<Value>> = Vec::new();
    for token in tokens {
        let mut row = Vec::new();
        let mut is_after_dot = false;
        for token in tokenize(token.as_str()?) {
            match &token {
                Token::Ident(name, _) => {
                    row.push(word(name));
                    is_after_dot = false;
                }
                Token::Space => is_after_dot = false,
                token if token.is(".") => {
                    if !std::mem::replace(&mut is_after_dot, true) {
                        row.push(Value::None);
                    }
                }
                _ => return None,
            }
        }
        if row.is_empty() {
            return None;
        }
        rows.push(row);
    }
    let width = rows.first()?.len();
    if rows.iter().any(|row| row.len() != width) {
        return None;
    }
    // Areas must be rectangles.
    let mut seen = vec![vec![false; width]; rows.len()];
    let mut areas = Vec::new();
    for y in 0..rows.len() {
        for x in 0..width {
            let area = &rows[y][x];
            if seen[y][x] || area.is_none() {
                continue;
            }
            if areas.contains(&area) {
                return None;
            }
            areas.push(area);
            seen[y][x] = true;
            // As in WeasyPrint, areas that reach the last column count one
            // column less in the rows below.
            let mut end = x + 1;
            for next in x + 1..width {
                end = next;
                if rows[y][next] != *area {
                    break;
                }
                seen[y][next] = true;
            }
            for below in y + 1..rows.len() {
                if rows[below][x..end].iter().any(|a| a != area) {
                    break;
                }
                seen[below][x..end].fill(true);
            }
        }
    }
    Some(list(rows.iter().map(|row| list(row.iter().cloned()))))
}

/// `(span, number, name)` or `auto`
pub fn grid_line(tokens: &[Token]) -> Option<Value> {
    let number_of = |token: &Token| token.as_int().filter(|n| *n != 0);
    let line = |span: bool, number: Option<i64>, name: Option<&str>| {
        let span = if span { word("span") } else { Value::None };
        Some(list([span, number.map_or(Value::None, Value::Int), name.map_or(Value::None, word)]))
    };
    if let [token] = tokens {
        return match token.keyword() {
            Some("auto") => Some(word("auto")),
            Some("span") => None,
            Some(name) => line(false, None, Some(name)),
            None => line(false, Some(number_of(token)?), None),
        };
    }
    let (mut number, mut name, mut has_span) = (None, None, false);
    for token in tokens {
        match token.keyword() {
            Some("auto") => return None,
            Some("span") if !has_span => has_span = true,
            Some("span") => return None,
            Some(keyword) if name.is_none() => name = Some(keyword),
            Some(_) => return None,
            None if number.is_none() => number = Some(number_of(token)?),
            None => return None,
        }
    }
    let is_good =
        if has_span { number.is_none_or(|n| n > 0) && (name.is_some() || number.is_some()) } else { number.is_some() };
    if is_good { line(has_span, number, name) } else { None }
}

/// `single` are the keywords that can stand alone, `safe` the ones that can
/// follow `safe` and `unsafe`.
fn alignment(tokens: &[Token], single: &[&str], safe: &[&str], has_baseline: bool) -> Option<Value> {
    match tokens {
        [token] => match token.keyword()? {
            keyword if single.contains(&keyword) => Some(list([word(keyword)])),
            "baseline" if has_baseline => Some(list([word("first"), word("baseline")])),
            _ => None,
        },
        [a, b] => {
            let (a, b) = (a.keyword()?, b.keyword()?);
            let is_good = if matches!(a, "safe" | "unsafe") {
                safe.contains(&b)
            } else {
                has_baseline && [a, b].contains(&"baseline") && ([a, b].contains(&"first") || [a, b].contains(&"last"))
            };
            is_good.then(|| list([word(a), word(b)]))
        }
        _ => None,
    }
}

fn page_size(name: &str) -> Option<(Value, Value)> {
    let (width, height, unit) = match name {
        "letter" => (8.5, 11.0, Unit::In),
        "legal" => (8.5, 14.0, Unit::In),
        "ledger" => (11.0, 17.0, Unit::In),
        name => {
            let sizes: [u16; 12] = match name.trim_end_matches(|c: char| c.is_ascii_digit()) {
                "a" => [841, 1189, 594, 420, 297, 210, 148, 105, 74, 52, 37, 26],
                "b" => [1000, 1414, 707, 500, 353, 250, 176, 125, 88, 62, 44, 31],
                "c" => [917, 1297, 648, 458, 324, 229, 162, 114, 81, 57, 40, 28],
                "jis-b" => [1030, 1456, 728, 515, 364, 257, 182, 128, 91, 64, 45, 32],
                _ => return None,
            };
            let digits = &name[name.trim_end_matches(|c: char| c.is_ascii_digit()).len()..];
            let number: usize = digits.parse().ok().filter(|n: &usize| *n <= 10 && n.to_string() == digits)?;
            // The width of each size is the height of the next one.
            let width = if number == 0 { sizes[0] } else { sizes[number + 1] };
            let height = match number {
                0 => sizes[1],
                1 => sizes[0],
                _ => sizes[number],
            };
            (f64::from(width), f64::from(height), Unit::Mm)
        }
    };
    Some((Value::Dim(width, unit), Value::Dim(height, unit)))
}

fn size(tokens: &[Token]) -> Option<Value> {
    if let Some(lengths) = pair_of_lengths(tokens, false) {
        return Some(lengths);
    }
    let (page, is_landscape) = match tokens {
        [token] => match token.keyword()? {
            "auto" | "portrait" => ("a4", false),
            "landscape" => ("a4", true),
            page => (page, false),
        },
        [a, b] => match (a.keyword()?, b.keyword()?) {
            ("portrait", page) | (page, "portrait") => (page, false),
            ("landscape", page) | (page, "landscape") => (page, true),
            _ => return None,
        },
        _ => return None,
    };
    let (width, height) = page_size(page)?;
    Some(if is_landscape { list([height, width]) } else { list([width, height]) })
}

fn transform(token: &Token) -> Option<Value> {
    let (name, args) = function(token)?;
    let numbers = || args.iter().map(|a| a.as_number().map(Value::Num)).collect::<Option<Vec<_>>>();
    match args[..] {
        [arg] => {
            let angle = || angle(arg).map(Value::Num);
            let length = || length(arg, true, true);
            let number = || arg.as_number().map(Value::Num);
            let (zero, one) = (Value::Num(0.0), Value::Num(1.0));
            let (name, value) = match name {
                "rotate" => ("rotate", angle()?),
                "skewx" | "skew" => ("skew", list([angle()?, zero])),
                "skewy" => ("skew", list([zero, angle()?])),
                "translatex" | "translate" => ("translate", list([length()?, ZERO])),
                "translatey" => ("translate", list([ZERO, length()?])),
                "scalex" => ("scale", list([number()?, one])),
                "scaley" => ("scale", list([one, number()?])),
                "scale" => ("scale", list([number()?, number()?])),
                _ => return None,
            };
            Some(tagged(name, value))
        }
        [x, y] => match name {
            "scale" => Some(tagged("scale", list(numbers()?))),
            "translate" => Some(tagged("translate", list([length(x, true, true)?, length(y, true, true)?]))),
            "skew" => Some(tagged("skew", list([Value::Num(angle(x)?), Value::Num(angle(y)?)]))),
            _ => None,
        },
        _ if args.len() == 6 && name == "matrix" => Some(tagged("matrix", list(numbers()?))),
        _ => None,
    }
}
