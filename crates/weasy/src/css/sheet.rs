//! Style sheets: rules for elements, for pages, fonts and counters.

use std::collections::HashMap;
use std::rc::Rc;

use super::counters::{self, System};
use super::declare::{Declaration, read_block, read_rule};
use super::expand::font_variant;
use super::parse::{absolute_url, external, raw_url, single_keyword, split_on_comma, url, without_blanks};
use super::property::Property;
use super::select::{Matcher, Specificity};
use super::token::{Item, Token, parse_block, parse_nth, parse_rules, tokenize};
use super::validate;
use super::value::{Value, list, word};

/// Which pages a rule is for. `None` fits all.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PageSelector {
    pub side: Option<Rc<str>>,
    pub is_blank: bool,
    pub is_first: bool,
    /// `An+B`, and the group of pages where to count.
    pub index: Option<(i64, i64, Option<Rc<str>>)>,
    pub name: Option<Rc<str>>,
    pub specificity: Specificity,
}

#[derive(Debug)]
pub struct PageRule {
    pub selector: PageSelector,
    /// `@top-left` and so on, for boxes in margins.
    pub margin: Option<Rc<str>>,
    pub declarations: Vec<Declaration>,
}

/// A `@font-face` rule.
#[derive(Debug, Clone, PartialEq)]
pub struct FontFace {
    pub family: Rc<str>,
    /// `("local", name)` or `("internal" | "external", address)`
    pub sources: Vec<(Rc<str>, Rc<str>)>,
    pub style: Option<Value>,
    pub weight: Option<Value>,
    pub stretch: Option<Value>,
    pub feature_settings: Option<Value>,
    pub variants: Option<Vec<(Property, Value)>>,
}

#[derive(Default)]
pub struct Sheet {
    pub matcher: Matcher<Vec<Declaration>>,
    pub pages: Vec<PageRule>,
    pub fonts: Vec<FontFace>,
}

/// Reads a style sheet. Its counter styles join the others.
pub fn read(css: &str, base: Option<&str>, counters: &mut counters::Styles) -> Sheet {
    let mut sheet = Sheet::default();
    sheet.read_text(css, base, counters, 0);
    sheet
}

/// Reads a style sheet at an address, if it is one that can be read.
pub fn fetch(url: &str, must_be_css: bool, counters: &mut counters::Styles) -> Option<Sheet> {
    let mut sheet = Sheet::default();
    sheet.fetch(url, must_be_css, counters, 0);
    Some(sheet)
}

/// Bytes as text: by the byte order mark, `@charset` or the given name.
fn decode(data: &[u8], charset: Option<&str>) -> String {
    let declared = data.strip_prefix(b"@charset \"").and_then(|rest| {
        let end = rest.iter().take(100).position(|b| *b == b'"')?;
        if rest.get(end + 1) != Some(&b';') {
            return None;
        }
        std::str::from_utf8(&rest[..end]).ok()
    });
    let encoding = charset
        .and_then(|name| encoding_rs::Encoding::for_label(name.as_bytes()))
        .or_else(|| {
            let encoding = encoding_rs::Encoding::for_label(declared?.as_bytes())?;
            let is_wide = encoding == encoding_rs::UTF_16LE || encoding == encoding_rs::UTF_16BE;
            Some(if is_wide { encoding_rs::UTF_8 } else { encoding })
        })
        .unwrap_or(encoding_rs::UTF_8);
    encoding.decode(data).0.into_owned()
}

/// Sheets that import themselves would never end.
const MAX_DEPTH: usize = 50;

impl Sheet {
    fn fetch(&mut self, url: &str, must_be_css: bool, counters: &mut counters::Styles, depth: usize) {
        let Some(fetched) = crate::url::fetch(url) else { return };
        if depth > MAX_DEPTH || (must_be_css && fetched.mime_type != "text/css") {
            return;
        }
        self.read_text(&decode(&fetched.data, fetched.charset.as_deref()), Some(url), counters, depth);
    }

    fn read_text(&mut self, css: &str, base: Option<&str>, counters: &mut counters::Styles, depth: usize) {
        self.read_rules(parse_rules(&tokenize(css), true), base, counters, false, depth);
    }

    fn read_rules(
        &mut self,
        rules: Vec<Item>,
        base: Option<&str>,
        counters: &mut counters::Styles,
        mut ignores_imports: bool,
        depth: usize,
    ) {
        for rule in rules {
            match rule {
                Item::Declaration(_) => {}
                Item::Rule(prelude, content) => {
                    let Some(groups) = read_rule(&prelude, &parse_block(&content), base) else { continue };
                    if groups.is_empty() {
                        ignores_imports = true;
                    }
                    'groups: for (selectors, declarations) in groups {
                        let declarations = Rc::new(declarations);
                        for selector in selectors.iter() {
                            self.matcher.add(selector.clone(), declarations.clone());
                            // An unknown pseudo-element ends the rule.
                            let is_known = selector.pseudo.as_deref().is_none_or(|p| {
                                matches!(
                                    p,
                                    "before"
                                        | "after"
                                        | "marker"
                                        | "first-line"
                                        | "first-letter"
                                        | "footnote-call"
                                        | "footnote-marker"
                                )
                            });
                            if !is_known {
                                break 'groups;
                            }
                        }
                        ignores_imports = true;
                    }
                }
                Item::AtRule(name, prelude, None) => {
                    if &*name == "import" && !ignores_imports {
                        self.import(&prelude, base, counters, depth);
                    }
                }
                Item::AtRule(name, prelude, Some(content)) => match &*name {
                    "import" if !ignores_imports => self.import(&prelude, base, counters, depth),
                    "media" => {
                        let Some(media) = media(&prelude) else { continue };
                        ignores_imports = true;
                        if is_for_print(&media) {
                            self.read_rules(parse_rules(&content, false), base, counters, true, depth);
                        }
                    }
                    "page" => {
                        let Some(selectors) = page_selectors(&prelude) else { continue };
                        ignores_imports = true;
                        let items = parse_block(&content);
                        for selector in selectors {
                            let declarations = read_block(&items, base);
                            if !declarations.is_empty() {
                                self.pages.push(PageRule { selector: selector.clone(), margin: None, declarations });
                            }
                            for item in &items {
                                let Item::AtRule(name, _, Some(content)) = item else { continue };
                                let declarations = read_block(&parse_block(content), base);
                                if !declarations.is_empty() {
                                    self.pages.push(PageRule {
                                        selector: selector.clone(),
                                        margin: Some(format!("@{name}").into()),
                                        declarations,
                                    });
                                }
                            }
                        }
                    }
                    "font-face" => {
                        ignores_imports = true;
                        self.fonts.extend(font_face(&parse_block(&content), base));
                    }
                    "counter-style" => {
                        let Some(name) = counter_name(&prelude, counters) else { continue };
                        ignores_imports = true;
                        if let Some(style) = counter_style(&parse_block(&content), base) {
                            counters.styles.insert(name, style);
                        }
                    }
                    _ => {}
                },
            }
        }
    }

    fn import(&mut self, prelude: &[Token], base: Option<&str>, counters: &mut counters::Styles, depth: usize) {
        let tokens = without_blanks(prelude);
        let Some((first, rest)) = tokens.split_first() else { return };
        let address = match first {
            Token::Str(address) => absolute_url(base, address),
            token => {
                if let Some(address) = raw_url(token).filter(|a| !a.starts_with('#'))
                    && absolute_url(base, address).is_none()
                {
                    crate::fail(&format!("Relative URI reference without a base URI: {}", pyext::str_repr(address)));
                }
                url(token, base).as_ref().and_then(external).map(str::to_owned)
            }
        };
        if let Some(address) = address
            && media(rest).is_some_and(|m| is_for_print(&m))
        {
            self.fetch(&address, false, counters, depth + 1);
        }
    }
}

fn media(tokens: &[Token]) -> Option<Vec<String>> {
    let tokens = without_blanks(tokens);
    if tokens.is_empty() {
        return Some(vec!["all".to_owned()]);
    }
    split_on_comma(&tokens).into_iter().map(|part| single_keyword(part).map(str::to_owned)).collect()
}

pub fn is_for_print<T: AsRef<str>>(media: &[T]) -> bool {
    media.iter().any(|m| matches!(m.as_ref(), "all" | "print"))
}

fn page_selectors(prelude: &[Token]) -> Option<Vec<PageSelector>> {
    let tokens = without_blanks(prelude);
    let mut tokens = &tokens[..];
    let mut selectors = Vec::new();
    if tokens.is_empty() {
        return Some(vec![PageSelector::default()]);
    }
    while !tokens.is_empty() {
        let mut selector = PageSelector::default();
        if let Token::Ident(name, _) = &tokens[0] {
            selector.name = Some(name.clone());
            selector.specificity[0] = 1;
            tokens = &tokens[1..];
        }
        if tokens.len() == 1 {
            return None;
        }
        while let Some((literal, rest)) = tokens.split_first() {
            tokens = rest;
            if literal.is(":") {
                let (token, rest) = tokens.split_first()?;
                tokens = rest;
                match token {
                    Token::Ident(_, name) => match &**name {
                        "left" | "right" => {
                            if selector.side.as_ref().is_some_and(|s| s != name) {
                                return None;
                            }
                            selector.side = Some(name.clone());
                            selector.specificity[2] += 1;
                        }
                        "blank" => {
                            selector.is_blank = true;
                            selector.specificity[1] += 1;
                        }
                        "first" => {
                            selector.is_first = true;
                            selector.specificity[1] += 1;
                        }
                        _ => return None,
                    },
                    Token::Function(f) if &*f.name == "nth" => {
                        let of = f.arguments.iter().position(|t| t.as_ident().is_some_and(|n| &**n == "of"));
                        let (nth, group) = match of {
                            Some(at) => {
                                let group = without_blanks(&f.arguments[at + 1..]);
                                let [Token::Ident(name, _)] = &group[..] else { return None };
                                (&f.arguments[..at.saturating_sub(1)], Some(name.clone()))
                            }
                            None => (&f.arguments[..], None),
                        };
                        let (step, offset) = parse_nth(nth)?;
                        selector.index = Some((step, offset, group));
                        selector.specificity[1] += 1;
                    }
                    _ => return None,
                }
            } else if literal.is(",") {
                if tokens.is_empty() || selector.specificity == [0; 3] {
                    return None;
                }
                break;
            } else if !matches!(literal, Token::Literal(_) | Token::Char(_)) {
                return None;
            }
        }
        selectors.push(selector);
    }
    Some(selectors)
}

/// The descriptors of a rule that `read` can read, by name. Later ones win.
fn descriptors<T>(items: &[Item], read: impl Fn(&str, &[Token]) -> Option<T>) -> HashMap<Rc<str>, T> {
    let mut found = HashMap::new();
    for item in items {
        if let Item::Declaration(descriptor) = item
            && !descriptor.is_important
            && let Some(value) = read(&descriptor.name, &without_blanks(&descriptor.value))
        {
            found.insert(descriptor.name.clone(), value);
        }
    }
    found
}

fn font_face(items: &[Item], base: Option<&str>) -> Option<FontFace> {
    let mut found = descriptors(items, |name, tokens| match name {
        "font-family" => validate::font_family(tokens),
        "src" => super::parse::comma_separated(tokens, |tokens| font_source(tokens, base)),
        "font-style" => validate::value(Property::FontStyle, tokens, base),
        "font-weight" => match tokens {
            [token] => match token.keyword() {
                Some(keyword @ ("normal" | "bold")) => Some(word(keyword)),
                _ => validate::font_weight(token),
            },
            _ => None,
        },
        "font-stretch" => validate::value(Property::FontStretch, tokens, base),
        "font-feature-settings" => validate::value(Property::FontFeatureSettings, tokens, base),
        "font-variant" => {
            if matches!(single_keyword(tokens), Some("normal" | "none" | "inherit")) {
                return Some(list([]));
            }
            let variants = font_variant(tokens)?.into_iter().map(|(property, tokens)| {
                Some(list([word(property.name()), validate::value(property, &tokens, base)?]))
            });
            variants.collect::<Option<Vec<_>>>().map(list)
        }
        _ => None,
    });
    let sources = found.get("src")?.items().iter();
    Some(FontFace {
        family: found.get("font-family")?.text().into(),
        sources: sources.map(|s| (s.at(0).text().into(), s.at(1).text().into())).collect(),
        style: found.remove("font-style"),
        weight: found.remove("font-weight"),
        stretch: found.remove("font-stretch"),
        feature_settings: found.remove("font-feature-settings"),
        variants: found.get("font-variant").map(|variants| {
            let pair = |v: &Value| Some((Property::from_name(v.at(0).text())?, v.at(1).clone()));
            variants.items().iter().filter_map(pair).collect()
        }),
    })
}

fn font_source(tokens: &[Token], base: Option<&str>) -> Option<Value> {
    let is_function = |token: &Token, name: &str| token.as_function().is_some_and(|f| &*f.lower_name == name);
    let token = match tokens {
        [token] => token,
        [token, format] if is_function(format, "format") => token,
        [_, token] => token,
        _ => return None,
    };
    if is_function(token, "local") {
        let family = validate::font_family(&without_blanks(&token.as_function()?.arguments));
        return Some(list([word("local"), family.unwrap_or(Value::None)]));
    }
    url(token, base)?.tagged("url").cloned()
}

fn counter_name(prelude: &[Token], counters: &counters::Styles) -> Option<Rc<str>> {
    let tokens = without_blanks(prelude);
    let [Token::Ident(name, lower)] = &tokens[..] else { return None };
    match &**lower {
        "decimal" | "disc" => (!counters.styles.contains_key(lower)).then(|| name.clone()),
        "none" => None,
        _ => Some(name.clone()),
    }
}

/// A symbol: a text, or an image that is not shown.
fn symbol(token: &Token, base: Option<&str>) -> Option<String> {
    match token {
        Token::Str(text) | Token::Ident(text, _) => Some(text.to_string()),
        token => url(token, base)?.tagged("url").map(|_| String::new()),
    }
}

fn pad(tokens: &[Token], base: Option<&str>) -> Option<(i64, String)> {
    let [first, second] = tokens else { return None };
    let (mut width, mut text) = (None, None);
    for token in [first, second] {
        match token {
            Token::Number(n) => {
                if width.is_none() && n.value >= 0.0 {
                    width = n.int;
                }
            }
            token => text = symbol(token, base).or(text),
        }
    }
    Some((width?, text?))
}

fn counter_style(items: &[Item], base: Option<&str>) -> Option<counters::Style> {
    let mut style = counters::Style::default();
    for item in items {
        let Item::Declaration(descriptor) = item else { continue };
        if !descriptor.is_important {
            // What is wrong is left out.
            let _ = read_counter_descriptor(&mut style, &descriptor.name, &without_blanks(&descriptor.value), base);
        }
    }
    let least = match style.system {
        Some(System::Extends(_)) => return Some(style),
        Some(System::Alphabetic | System::Numeric) => 2,
        Some(System::Additive) => {
            return style.additive_symbols.as_ref().is_some_and(|s| s.len() >= 2).then_some(style);
        }
        _ => 1,
    };
    (style.symbols.as_ref().map_or(0, Vec::len) >= least).then_some(style)
}

fn read_counter_descriptor(
    style: &mut counters::Style,
    name: &str,
    tokens: &[Token],
    base: Option<&str>,
) -> Option<()> {
    match name {
        "system" => {
            style.system = Some(match (tokens.first()?.keyword()?, &tokens[1..]) {
                ("extends", [other]) => System::Extends(other.keyword()?.into()),
                ("fixed", []) => System::Fixed(1),
                ("fixed", [first]) => System::Fixed(first.as_int()?),
                ("cyclic", []) => System::Cyclic,
                ("numeric", []) => System::Numeric,
                ("alphabetic", []) => System::Alphabetic,
                ("symbolic", []) => System::Symbolic,
                ("additive", []) => System::Additive,
                _ => return None,
            });
        }
        "negative" => {
            if tokens.len() > 2 {
                return None;
            }
            let mut signs = tokens.iter().filter_map(|t| symbol(t, base));
            style.negative = Some((signs.next()?, signs.next().unwrap_or_default()));
        }
        "prefix" | "suffix" => {
            let [token] = tokens else { return None };
            let text = Some(symbol(token, base)?);
            if name == "prefix" { style.prefix = text } else { style.suffix = text }
        }
        "range" => {
            let range = |tokens: &&[Token]| match tokens {
                [token] if token.keyword() == Some("auto") => Some(None),
                [low, high] => {
                    let limit = |token: &Token, infinite: f64| match token {
                        Token::Ident(name, _) if &**name == "infinite" => Some(infinite),
                        token => token.as_int().map(|v| v as f64),
                    };
                    let (low, high) = (limit(low, f64::NEG_INFINITY)?, limit(high, f64::INFINITY)?);
                    (low <= high).then_some(Some((low, high)))
                }
                _ => None,
            };
            style.ranges = Some(split_on_comma(tokens).iter().map(range).collect::<Option<_>>()?);
        }
        "pad" => style.pad = Some(pad(tokens, base)?),
        "fallback" => {
            let [Token::Ident(name, _)] = tokens else { return None };
            if &**name != "none" {
                style.fallback = Some(name.clone());
            }
        }
        "symbols" => style.symbols = Some(tokens.iter().map(|t| symbol(t, base)).collect::<Option<_>>()?),
        "additive-symbols" => {
            let mut symbols: Vec<(i64, String)> = Vec::new();
            for part in split_on_comma(tokens) {
                let pad = pad(part, base)?;
                if symbols.last().is_some_and(|(last, _)| *last <= pad.0) {
                    return None;
                }
                symbols.push(pad);
            }
            style.additive_symbols = Some(symbols);
        }
        _ => {}
    }
    Some(())
}
