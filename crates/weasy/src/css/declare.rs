//! Declarations: which properties a rule sets.

use std::rc::Rc;

use super::expand::expand;
use super::parse::{has_variable, single_keyword, without_blanks};
use super::property::Property;
use super::select::{Selector, compile};
use super::token::{Function, Item, Token, parse_block};
use super::validate;
use super::value::Value;

/// What a rule gives to a property.
#[derive(Debug, Clone)]
pub enum Specified {
    Inherit,
    Initial,
    Value(Value),
    /// Tokens with `var()`, to be read when the variables are known.
    Pending(Rc<Pending>),
}

#[derive(Debug)]
pub struct Pending {
    /// The property or the shorthand.
    pub name: String,
    pub tokens: Vec<Token>,
    pub base: Option<String>,
}

impl Pending {
    /// The value of a property, now that there are no variables.
    pub fn solve(&self, tokens: &[Token], wanted: Property) -> Option<Specified> {
        if tokens.is_empty() {
            return None;
        }
        let base = self.base.as_deref();
        let result = match expand(&self.name, tokens, base) {
            Some(longhands) => longhands?.into_iter().rev().find(|(name, _)| *name == wanted)?.1,
            None => specify(wanted, tokens, None)?,
        };
        if matches!(result, Specified::Pending(_)) { None } else { Some(result) }
    }
}

/// Reads the value of one property.
pub fn specify(property: Property, tokens: &[Token], base: Option<&str>) -> Option<Specified> {
    if tokens.iter().any(has_variable) {
        return Some(Specified::Pending(Rc::new(Pending {
            name: property.name().to_owned(),
            tokens: tokens.to_vec(),
            base: base.map(str::to_owned),
        })));
    }
    match single_keyword(tokens) {
        Some("inherit") => Some(Specified::Inherit),
        Some("initial") => Some(Specified::Initial),
        _ => validate::value(property, tokens, base).map(|value| match value.as_word() {
            Some("inherit") => Specified::Inherit,
            Some("initial") => Specified::Initial,
            _ => Specified::Value(value),
        }),
    }
}

#[derive(Debug, Clone)]
pub enum Declared {
    Property(Property, Specified),
    /// A variable: its name with `_` for `-`, and its tokens.
    Variable(Rc<str>, Rc<[Token]>),
}

#[derive(Debug, Clone)]
pub struct Declaration {
    pub declared: Declared,
    pub is_important: bool,
}

fn read(declaration: &super::token::Declaration, base: Option<&str>, out: &mut Vec<Declaration>) {
    let tokens = without_blanks(&declaration.value);
    if tokens.is_empty() {
        return;
    }
    let is_important = declaration.is_important;
    if declaration.name.starts_with("--") {
        let declared = Declared::Variable(declaration.name.replace('-', "_").into(), tokens.into());
        out.push(Declaration { declared, is_important });
        return;
    }
    let mut name = &*declaration.lower_name;
    if let Some(unprefixed) = name.strip_prefix("-weasy-") {
        if !Property::from_name(unprefixed).is_some_and(can_have_prefix) {
            return;
        }
        name = unprefixed;
    }
    let longhands = match expand(name, &tokens, base) {
        Some(longhands) => longhands,
        None => Property::from_name(name)
            .filter(|p| p.is_supported())
            .and_then(|p| Some(vec![(p, specify(p, &tokens, base)?)])),
    };
    for (property, specified) in longhands.into_iter().flatten() {
        out.push(Declaration { declared: Declared::Property(property, specified), is_important });
    }
}

/// Properties that are not in a standard, or were not.
fn can_have_prefix(property: Property) -> bool {
    use Property as P;
    matches!(
        property,
        P::Anchor
            | P::Link
            | P::Lang
            | P::ColumnRuleColor
            | P::ColumnRuleStyle
            | P::ColumnRuleWidth
            | P::Continue
            | P::MaxLines
            | P::MarginBreak
            | P::Page
            | P::BleedLeft
            | P::BleedRight
            | P::BleedTop
            | P::BleedBottom
            | P::Marks
            | P::ColumnWidth
            | P::ColumnSpan
            | P::ColumnGap
            | P::RowGap
            | P::ColumnFill
            | P::ImageResolution
            | P::ColumnCount
            | P::ImageRendering
            | P::ImageOrientation
            | P::Size
            | P::Hyphens
            | P::HyphenateCharacter
            | P::HyphenateLimitZone
            | P::HyphenateLimitChars
            | P::BookmarkLabel
            | P::BookmarkLevel
            | P::BookmarkState
            | P::FootnoteDisplay
            | P::FootnotePolicy
            | P::StringSet
    )
}

/// The declarations of a block without selectors. Rules in it are ignored.
pub fn read_block(items: &[Item], base: Option<&str>) -> Vec<Declaration> {
    let mut out = Vec::new();
    for item in items {
        if let Item::Declaration(declaration) = item {
            read(declaration, base, &mut out);
        }
    }
    out
}

/// A group of selectors, and what they declare.
pub type Group = (Rc<[Selector]>, Vec<Declaration>);

/// The declarations of a rule and of the rules in it. `None` if a selector is
/// wrong.
pub fn read_rule(prelude: &[Token], items: &[Item], base: Option<&str>) -> Option<Vec<Group>> {
    let mut out = Vec::new();
    read_nested(prelude, items, base, &mut out, 0)?;
    Some(out)
}

/// How deep rules may be in each other. Each has the selectors of all around
/// it. Python fails between 100 and 300 levels.
const MAX_DEPTH: usize = 300;

fn read_nested(
    prelude: &[Token],
    items: &[Item],
    base: Option<&str>,
    out: &mut Vec<Group>,
    depth: usize,
) -> Option<()> {
    if depth > MAX_DEPTH {
        crate::fail("rules are nested too deeply");
        return None;
    }
    let nesting = Token::Char('&');
    let mut prelude = prelude.to_vec();
    if prelude.contains(&nesting) {
        // Outside of rules it stands for the root.
        prelude = prelude
            .into_iter()
            .flat_map(|t| if t == nesting { vec![Token::Char(':'), Token::ident("root")] } else { vec![t] })
            .collect();
    }
    let selectors: Rc<[Selector]> = compile(&prelude)?.into();
    let parent = [
        Token::Char(':'),
        Token::Function(Rc::new(Function { name: "is".into(), lower_name: "is".into(), arguments: prelude.clone() })),
    ];
    for item in items {
        match item {
            Item::Declaration(declaration) => {
                let mut declarations = Vec::new();
                read(declaration, base, &mut declarations);
                if declarations.is_empty() {
                    continue;
                }
                match out.last_mut() {
                    Some((last, existing)) if Rc::ptr_eq(last, &selectors) => existing.append(&mut declarations),
                    _ => out.push((selectors.clone(), declarations)),
                }
            }
            Item::Rule(nested, content) => {
                let mut tokens: Vec<Token> = Vec::new();
                for group in nested.split(|t| t.is(",")) {
                    if !tokens.is_empty() {
                        tokens.push(Token::Char(','));
                    }
                    if group.contains(&nesting) {
                        // As in WeasyPrint, this repeats the whole list.
                        for token in nested {
                            if *token == nesting {
                                tokens.extend(parent.iter().cloned());
                            } else {
                                tokens.push(token.clone());
                            }
                        }
                    } else {
                        tokens.extend(parent.iter().cloned());
                        tokens.push(Token::Space);
                        tokens.extend_from_slice(group);
                    }
                }
                read_nested(&tokens, &parse_block(content), base, out, depth + 1)?;
            }
            Item::AtRule(..) => {}
        }
    }
    Some(())
}
