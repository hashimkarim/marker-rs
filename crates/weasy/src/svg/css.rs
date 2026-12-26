//! Style sheets and `style` attributes in SVG files. Their values become
//! attributes, so they are texts here.

use std::fmt::Write;
use std::rc::Rc;

use super::Outcome;
use super::utils::stop;
use crate::css::select::{Matcher, compile};
use crate::css::token::{Item, Number, Token, parse_block, parse_rules, tokenize};
use crate::dom::{Dom, Id};

/// Names and values.
pub type Declarations = Vec<(Rc<str>, Rc<str>)>;

/// The rules for normal and for important declarations.
#[derive(Default)]
pub struct Sheets {
    pub normal: Matcher<Declarations>,
    pub important: Matcher<Declarations>,
}

impl Sheets {
    /// Reads the sheets inside an element. `texts` gives the text of a node.
    pub fn read(dom: &Dom, root: Id, text: impl Fn(Id) -> Option<Rc<str>>) -> Outcome<Sheets> {
        let mut sheets = Sheets::default();
        for id in dom.subtree(root) {
            if !dom.is_svg(id, "style") || dom.attribute(id, "type").is_some_and(|kind| kind != "text/css") {
                continue;
            }
            let Some(text) = text(id) else { continue };
            for item in parse_rules(&tokenize(&text), true) {
                match item {
                    Item::Rule(prelude, content) => {
                        let (normal, important) = split_declarations(&content);
                        // A wrong selector ends the sheet.
                        let Some(selectors) = compile(&prelude) else { break };
                        let (normal, important) = (Rc::new(normal), Rc::new(important));
                        for selector in selectors.into_iter().filter(|s| s.pseudo.is_none()) {
                            if !normal.is_empty() {
                                sheets.normal.add(selector.clone(), normal.clone());
                            }
                            if !important.is_empty() {
                                sheets.important.add(selector, important.clone());
                            }
                        }
                    }
                    Item::AtRule(name, prelude, None) if &*name == "import" => {
                        let mut values = prelude.iter().filter(|token| !token.is_blank());
                        if matches!((values.next(), values.next()), (Some(Token::Str(_) | Token::Url(_)), None)) {
                            return stop("'ElementWrapper' object has no attribute 'fetch_url'");
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(sheets)
    }
}

/// The normal and the important declarations of a block.
pub fn split_declarations(tokens: &[Token]) -> (Declarations, Declarations) {
    let (mut normal, mut important) = (Vec::new(), Vec::new());
    for item in parse_block(tokens) {
        if let Item::Declaration(declaration) = item
            && !declaration.name.starts_with('-')
        {
            let mut value = String::new();
            write_tokens(&mut value, &declaration.value);
            let list = if declaration.is_important { &mut important } else { &mut normal };
            list.push((declaration.lower_name, pyext::strip(&value).into()));
        }
    }
    (normal, important)
}

fn write_tokens(out: &mut String, tokens: &[Token]) {
    for token in tokens {
        match token {
            Token::Space => out.push(' '),
            Token::Comment => *out += "/**/",
            Token::Ident(name, _) => write_name(out, name, true),
            Token::AtKeyword(name) => {
                out.push('@');
                write_name(out, name, true);
            }
            Token::Hash(name, is_identifier) => {
                out.push('#');
                write_name(out, name, *is_identifier);
            }
            Token::Str(text) => write_string(out, text),
            Token::Url(url) => {
                *out += "url(";
                write_string(out, url);
                out.push(')');
            }
            Token::UnicodeRange | Token::Error => {}
            Token::Number(number) => write_number(out, number),
            Token::Percentage(number) => {
                write_number(out, number);
                out.push('%');
            }
            Token::Dimension(number, unit) => {
                write_number(out, number);
                write_name(out, unit, true);
            }
            Token::Literal(text) => *out += text,
            Token::Char(c) => out.push(*c),
            Token::Function(function) => {
                write_name(out, &function.name, true);
                write_block(out, '(', &function.arguments, ')');
            }
            Token::Curly(content) => write_block(out, '{', content, '}'),
            Token::Square(content) => write_block(out, '[', content, ']'),
            Token::Round(content) => write_block(out, '(', content, ')'),
        }
    }
}

fn write_block(out: &mut String, start: char, content: &[Token], end: char) {
    out.push(start);
    write_tokens(out, content);
    out.push(end);
}

fn write_number(out: &mut String, number: &Number) {
    match number.int {
        Some(value) => {
            let _ = write!(out, "{value}");
        }
        None => *out += &pyext::float_repr(number.value),
    }
}

fn write_string(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            '\n' | '\r' | '\x0c' => {
                let _ = write!(out, "\\{:X} ", u32::from(c));
            }
            _ => out.push(c),
        }
    }
    out.push('"');
}

fn write_name(out: &mut String, name: &str, is_identifier: bool) {
    if name == "-" {
        *out += "\\-";
        return;
    }
    let mut is_start = is_identifier && !name.starts_with("--");
    for (i, c) in name.chars().enumerate() {
        match c {
            '\n' | '\r' | '\x0c' => {
                let _ = write!(out, "\\{:X} ", u32::from(c));
            }
            '0'..='9' if is_start => {
                let _ = write!(out, "\\{:X} ", u32::from(c));
            }
            c if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') || c > '\x7f' => out.push(c),
            c => {
                out.push('\\');
                out.push(c);
            }
        }
        // A digit cannot come first, or second after a dash.
        is_start &= i == 0 && c == '-';
    }
}
