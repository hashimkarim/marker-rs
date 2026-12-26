//! Shared formulas: Excel stores them once and shifts their references for
//! each cell.

use std::sync::OnceLock;

use regex::Regex;

use super::{column_letters, column_number, coordinate};
use crate::Result;

/// The text of a formula, and whether it is a reference.
type Token = (String, bool);

pub struct Shared {
    row: i64,
    column: i64,
    tokens: Vec<Token>,
}

impl Shared {
    pub fn new(formula: &str, origin: &str) -> Result<Shared> {
        let (row, column) = coordinate(origin)?;
        Ok(Shared { row, column, tokens: tokenize(formula)? })
    }

    /// The formula as it is in another cell.
    pub fn at(&self, cell: &str) -> Result<String> {
        let (row, column) = coordinate(cell)?;
        let mut out = "=".to_string();
        for (text, is_range) in &self.tokens {
            match is_range {
                true => out += &shift(text, row - self.row, column - self.column)?,
                false => out += text,
            }
        }
        Ok(out)
    }
}

fn shift(range: &str, rows: i64, columns: i64) -> Result<String> {
    static ROWS: OnceLock<Regex> = OnceLock::new();
    static COLUMNS: OnceLock<Regex> = OnceLock::new();
    static CELL: OnceLock<Regex> = OnceLock::new();
    let compile = |r: &str| Regex::new(r).unwrap();
    let row_range = ROWS.get_or_init(|| compile(r"^(\$?[1-9][0-9]{0,6}):(\$?[1-9][0-9]{0,6})$"));
    let column_range = COLUMNS.get_or_init(|| compile(r"^(\$?[A-Za-z]{1,3}):(\$?[A-Za-z]{1,3})$"));
    let cell = CELL.get_or_init(|| compile(r"^(\$?[A-Za-z]{1,3})(\$?[1-9][0-9]{0,6})$"));

    let out_of_range = || "Formula out of range".to_string();
    let row = |text: &str| -> Result<String> {
        if text.starts_with('$') {
            return Ok(text.to_string());
        }
        let row = text.parse::<i64>().map_err(|_| out_of_range())? + rows;
        if row > 0 { Ok(row.to_string()) } else { Err(out_of_range()) }
    };
    let column = |text: &str| -> Result<String> {
        if text.starts_with('$') {
            return Ok(text.to_string());
        }
        column_number(text).and_then(|n| column_letters(n + columns)).map_err(|_| out_of_range())
    };
    let (sheet, range) = range.rfind('!').map_or(("", range), |i| range.split_at(i + 1));
    if let Some(m) = row_range.captures(range) {
        return Ok(format!("{sheet}{}:{}", row(&m[1])?, row(&m[2])?));
    }
    if let Some(m) = column_range.captures(range) {
        return Ok(format!("{sheet}{}:{}", column(&m[1])?, column(&m[2])?));
    }
    if range.contains(':') {
        let parts: Result<Vec<String>> = range.split(':').map(|p| shift(p, rows, columns)).collect();
        return Ok(format!("{sheet}{}", parts?.join(":")));
    }
    match cell.captures(range) {
        Some(m) => Ok(format!("{sheet}{}{}", column(&m[1])?, row(&m[2])?)),
        None => Ok(range.to_string()),
    }
}

/// Numbers, texts, errors and truth values are operands but no references.
fn operand(text: String) -> Token {
    let is_range =
        !text.starts_with(['"', '#']) && text != "TRUE" && text != "FALSE" && pyext::parse_float(&text).is_none();
    (text, is_range)
}

/// The length of a text in quotes; doubled quotes do not end it.
fn quoted(text: &str) -> Option<usize> {
    let quote = text.as_bytes()[0];
    let mut i = 1;
    loop {
        i += text.as_bytes().get(i..)?.iter().position(|b| *b == quote)? + 1;
        if text.as_bytes().get(i) != Some(&quote) {
            return Some(i);
        }
        i += 1;
    }
}

fn tokenize(formula: &str) -> Result<Vec<Token>> {
    static NUMBER: OnceLock<Regex> = OnceLock::new();
    let number = NUMBER.get_or_init(|| Regex::new(r"^[1-9](\.[0-9]+)?[Ee]$").unwrap());
    const ERRORS: [&str; 8] = ["#NULL!", "#DIV/0!", "#VALUE!", "#REF!", "#NAME?", "#NUM!", "#N/A", "#GETTING_DATA"];
    let unexpected = |at: usize| {
        let at = formula[..at].chars().count();
        format!("Unexpected character at position {at} in '{formula}'")
    };

    let mut out: Vec<Token> = Vec::new();
    let mut token = String::new();
    let mut open: Vec<char> = Vec::new();
    let mut at = 1;
    while let Some(c) = formula[at..].chars().next() {
        let rest = &formula[at..];
        if matches!(c, '+' | '-') && number.is_match(&token) {
            token.push(c);
            at += 1;
            continue;
        }
        if ",;}) +-*/^&=><%".contains(c) && !token.is_empty() {
            out.push(operand(std::mem::take(&mut token)));
        }
        let mut len = c.len_utf8();
        match c {
            '"' | '\'' => {
                if !token.is_empty() && !token.ends_with(':') {
                    return Err(unexpected(at));
                }
                let kind = if c == '"' { "string" } else { "link" };
                len =
                    quoted(rest).ok_or_else(|| format!("Reached end of formula while parsing {kind} in {formula}"))?;
                if c == '"' { out.push(operand(rest[..len].to_string())) } else { token += &rest[..len] }
            }
            '[' => {
                let mut depth = 0;
                let end = rest.char_indices().find(|(_, c)| {
                    depth += i32::from(*c == '[') - i32::from(*c == ']');
                    *c == ']' && depth == 0
                });
                len = end.ok_or_else(|| format!("Encountered unmatched '[' in {formula}"))?.0 + 1;
                token += &rest[..len];
            }
            '#' => {
                if !token.is_empty() && !token.ends_with('!') {
                    return Err(unexpected(at));
                }
                let error = ERRORS.iter().find(|e| rest.starts_with(**e)).ok_or_else(|| {
                    format!("Invalid error code at position {} in '{formula}'", formula[..at].chars().count())
                })?;
                out.push(operand(std::mem::take(&mut token) + error));
                len = error.len();
            }
            ' ' | '\n' => {
                // Several spaces become one.
                out.push((c.to_string(), false));
                len = rest.len() - rest.trim_start_matches([' ', '\n']).len();
            }
            '+' | '-' | '*' | '/' | '^' | '&' | '=' | '>' | '<' | '%' => {
                len = if [">=", "<=", "<>"].iter().any(|o| rest.starts_with(o)) { 2 } else { 1 };
                out.push((rest[..len].to_string(), false));
            }
            '{' if !token.is_empty() => return Err(unexpected(at)),
            '(' | '{' => {
                open.push(if c == '{' { '}' } else { ')' });
                token.push(c);
                out.push((std::mem::take(&mut token), false));
            }
            ')' | '}' => {
                if open.pop().ok_or("pop from empty list")? != c {
                    return Err(format!("Mismatched ( and {{ pair in '{formula}'"));
                }
                out.push((c.to_string(), false));
            }
            ';' | ',' => out.push((c.to_string(), false)),
            c => token.push(c),
        }
        at += len;
    }
    if !token.is_empty() {
        out.push(operand(token));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_move() {
        let at = |f: &str, cell| Shared::new(f, "B2").unwrap().at(cell).unwrap();
        assert_eq!(at("=A1+$B$1*SUM(C3:D$4,\"A1\")", "C4"), "=B3+$B$1*SUM(D5:E$4,\"A1\")");
        assert_eq!(at("='My Sheet'!A1&Name  +1E+5", "B3"), "='My Sheet'!A2&Name +1E+5");
        assert_eq!(at("=SUM(1:2)+SUM(A:B)+T[#All]", "C3"), "=SUM(2:3)+SUM(B:C)+T[#All]");
        assert!(Shared::new("=A1", "B2").unwrap().at("A2").is_err());
    }
}
