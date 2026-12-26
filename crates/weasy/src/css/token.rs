//! CSS syntax: tokens, blocks, rules and declarations, as tinycss2 reads them.

use std::rc::Rc;

#[derive(Debug, Clone, PartialEq)]
pub enum Token {
    Space,
    Comment,
    /// A name, and the name in lower case.
    Ident(Rc<str>, Rc<str>),
    /// `@name`, in lower case.
    AtKeyword(Rc<str>),
    /// `#name`, and whether the name could be an identifier.
    Hash(Rc<str>, bool),
    Str(Rc<str>),
    Url(Rc<str>),
    UnicodeRange,
    Number(Number),
    Percentage(Number),
    Dimension(Number, Rc<str>),
    Literal(&'static str),
    /// Any other single character.
    Char(char),
    Function(Rc<Function>),
    Curly(Rc<[Token]>),
    Square(Rc<[Token]>),
    Round(Rc<[Token]>),
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Number {
    pub value: f64,
    /// The value, if it was written as an integer.
    pub int: Option<i64>,
    pub has_sign: bool,
}

#[derive(Debug, PartialEq)]
pub struct Function {
    pub name: Rc<str>,
    pub lower_name: Rc<str>,
    pub arguments: Vec<Token>,
}

impl Token {
    pub fn ident(name: &str) -> Token {
        Token::Ident(name.into(), name.to_ascii_lowercase().into())
    }

    pub fn number(value: f64) -> Token {
        let int = (value.fract() == 0.0).then_some(value as i64);
        Token::Number(Number { value, int, has_sign: false })
    }

    /// Whether this is the punctuation mark `text`.
    pub fn is(&self, text: &str) -> bool {
        match self {
            Token::Literal(literal) => *literal == text,
            Token::Char(c) => text.chars().eq([*c]),
            _ => false,
        }
    }

    pub fn is_blank(&self) -> bool {
        matches!(self, Token::Space | Token::Comment)
    }

    /// An identifier in lower case.
    pub fn keyword(&self) -> Option<&str> {
        if let Token::Ident(_, lower) = self { Some(lower) } else { None }
    }

    pub fn as_ident(&self) -> Option<&Rc<str>> {
        if let Token::Ident(name, _) = self { Some(name) } else { None }
    }

    pub fn as_str(&self) -> Option<&Rc<str>> {
        if let Token::Str(text) = self { Some(text) } else { None }
    }

    pub fn as_number(&self) -> Option<f64> {
        if let Token::Number(n) = self { Some(n.value) } else { None }
    }

    pub fn as_int(&self) -> Option<i64> {
        if let Token::Number(n) = self { n.int } else { None }
    }

    pub fn as_function(&self) -> Option<&Function> {
        if let Token::Function(f) = self { Some(f) } else { None }
    }
}

struct Reader<'a> {
    css: &'a str,
    at: usize,
}

/// The tokens of a text, with blocks as trees.
pub fn tokenize(css: &str) -> Vec<Token> {
    let css = css.replace('\0', "\u{fffd}").replace("\r\n", "\n").replace(['\r', '\x0c'], "\n");
    let mut reader = Reader { css: &css, at: 0 };
    // The blocks that are open: what is before them, what they are, and how
    // they end.
    enum Kind {
        Curly,
        Square,
        Round,
        Function(Rc<str>),
    }
    let mut stack: Vec<(Vec<Token>, Kind, u8)> = Vec::new();
    let mut tokens = Vec::new();
    let close = |tokens: &mut Vec<Token>, stack: &mut Vec<(Vec<Token>, Kind, u8)>| {
        let Some((outer, kind, _)) = stack.pop() else { return };
        let content = std::mem::replace(tokens, outer);
        tokens.push(match kind {
            Kind::Curly => Token::Curly(content.into()),
            Kind::Square => Token::Square(content.into()),
            Kind::Round => Token::Round(content.into()),
            Kind::Function(name) => Token::Function(Rc::new(Function {
                lower_name: name.to_ascii_lowercase().into(),
                name,
                arguments: content,
            })),
        });
    };
    while let Some(c) = reader.rest().chars().next() {
        let rest = reader.rest();
        let bytes = rest.as_bytes();
        if matches!(c, ' ' | '\n' | '\t') {
            reader.skip_space();
            tokens.push(Token::Space);
        } else if matches!(c, 'u' | 'U')
            && bytes.get(1) == Some(&b'+')
            && bytes.get(2).is_some_and(|b| b.is_ascii_hexdigit() || *b == b'?')
        {
            reader.unicode_range();
            tokens.push(Token::UnicodeRange);
        } else if rest.starts_with("-->") {
            reader.at += 3;
            tokens.push(Token::Literal("-->"));
        } else if reader.is_ident_start() {
            let name = reader.name();
            if !reader.rest().starts_with('(') {
                let lower = name.to_ascii_lowercase().into();
                tokens.push(Token::Ident(name.into(), lower));
                continue;
            }
            reader.at += 1;
            let is_quoted = reader.rest().trim_start_matches([' ', '\n', '\t']).starts_with(['"', '\'']);
            if name.eq_ignore_ascii_case("url") && !is_quoted {
                let (value, is_right) = reader.url();
                tokens.extend(value.map(|v| Token::Url(v.into())));
                if !is_right {
                    tokens.push(Token::Error);
                }
                continue;
            }
            stack.push((std::mem::take(&mut tokens), Kind::Function(name.into()), b')'));
        } else if let Some(number) = reader.number() {
            if !reader.rest().is_empty() && reader.is_ident_start() {
                tokens.push(Token::Dimension(number, reader.name().into()));
            } else if reader.rest().starts_with('%') {
                reader.at += 1;
                tokens.push(Token::Percentage(number));
            } else {
                tokens.push(Token::Number(number));
            }
        } else if c == '@' {
            reader.at += 1;
            if !reader.rest().is_empty() && reader.is_ident_start() {
                tokens.push(Token::AtKeyword(reader.name().to_ascii_lowercase().into()));
            } else {
                tokens.push(Token::Char('@'));
            }
        } else if c == '#' {
            reader.at += 1;
            let next = reader.rest().as_bytes();
            let is_name = next.first().is_some_and(|b| is_name_byte(*b))
                || (next.first() == Some(&b'\\') && next.get(1) != Some(&b'\n'));
            if is_name {
                let is_ident = reader.is_ident_start();
                tokens.push(Token::Hash(reader.name().into(), is_ident));
            } else {
                tokens.push(Token::Char('#'));
            }
        } else if let Some((kind, end)) = match c {
            '{' => Some((Kind::Curly, b'}')),
            '[' => Some((Kind::Square, b']')),
            '(' => Some((Kind::Round, b')')),
            _ => None,
        } {
            reader.at += 1;
            stack.push((std::mem::take(&mut tokens), kind, end));
        } else if stack.last().is_some_and(|(_, _, end)| char::from(*end) == c) {
            reader.at += 1;
            close(&mut tokens, &mut stack);
        } else if matches!(c, '}' | ']' | ')') {
            reader.at += 1;
            tokens.push(Token::Error);
        } else if matches!(c, '"' | '\'') {
            let (value, is_right) = reader.quoted();
            tokens.extend(value.map(|v| Token::Str(v.into())));
            if !is_right {
                tokens.push(Token::Error);
            }
        } else if let Some(comment) = rest.strip_prefix("/*") {
            tokens.push(Token::Comment);
            match comment.find("*/") {
                Some(end) => reader.at += end + 4,
                None => break,
            }
        } else if let Some(literal) =
            ["<!--", "||", "~=", "|=", "^=", "$=", "*="].into_iter().find(|l| rest.starts_with(l))
        {
            reader.at += literal.len();
            tokens.push(Token::Literal(literal));
        } else {
            reader.at += c.len_utf8();
            tokens.push(Token::Char(c));
        }
    }
    while !stack.is_empty() {
        close(&mut tokens, &mut stack);
    }
    tokens
}

fn is_name_start_byte(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b > 0x7f
}

fn is_name_byte(b: u8) -> bool {
    is_name_start_byte(b) || b.is_ascii_digit() || b == b'-'
}

impl<'a> Reader<'a> {
    fn rest(&self) -> &'a str {
        &self.css[self.at..]
    }

    fn skip_space(&mut self) {
        let rest = self.rest();
        self.at += rest.len() - rest.trim_start_matches([' ', '\n', '\t']).len();
    }

    fn unicode_range(&mut self) {
        let hex = |s: &str, most: usize| s.bytes().take(most).take_while(u8::is_ascii_hexdigit).count();
        self.at += 2;
        let digits = hex(self.rest(), 6);
        self.at += digits;
        let marks = self.rest().bytes().take(6 - digits).take_while(|b| *b == b'?').count();
        self.at += marks;
        let next = self.rest().as_bytes();
        if marks == 0 && next.first() == Some(&b'-') && next.get(1).is_some_and(u8::is_ascii_hexdigit) {
            self.at += 1;
            self.at += hex(self.rest(), 6);
        }
    }

    fn is_ident_start(&self) -> bool {
        let bytes = self.rest().as_bytes();
        let is_escape = |at: usize| bytes.get(at) == Some(&b'\\') && bytes.get(at + 1) != Some(&b'\n');
        match bytes.first() {
            Some(b'-') => bytes.get(1).is_some_and(|b| is_name_start_byte(*b) || *b == b'-') || is_escape(1),
            Some(b) => is_name_start_byte(*b) || is_escape(0),
            None => false,
        }
    }

    fn name(&mut self) -> String {
        let mut out = String::new();
        loop {
            let rest = self.rest();
            let len = rest.bytes().take_while(|b| is_name_byte(*b)).count();
            out += &rest[..len];
            self.at += len;
            let rest = self.rest();
            if !rest.starts_with('\\') || rest.starts_with("\\\n") {
                return out;
            }
            self.at += 1;
            out.push(self.escape());
        }
    }

    /// The character after a backslash.
    fn escape(&mut self) -> char {
        let rest = self.rest();
        let digits = rest.bytes().take(6).take_while(u8::is_ascii_hexdigit).count();
        if digits > 0 {
            self.at += digits;
            if self.rest().starts_with([' ', '\n', '\t']) {
                self.at += 1;
            }
            let code = u32::from_str_radix(&rest[..digits], 16).unwrap_or(0);
            return char::from_u32(code).filter(|c| *c != '\0').unwrap_or('\u{fffd}');
        }
        let c = rest.chars().next();
        self.at += c.map_or(0, char::len_utf8);
        c.unwrap_or('\u{fffd}')
    }

    fn number(&mut self) -> Option<Number> {
        let rest = self.rest();
        let bytes = rest.as_bytes();
        let digits = |at: usize| bytes[at.min(bytes.len())..].iter().take_while(|b| b.is_ascii_digit()).count();
        let sign = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
        let whole = digits(sign);
        let mut end = sign + whole;
        let mut is_int = true;
        let fraction = if bytes.get(end) == Some(&b'.') { digits(end + 1) } else { 0 };
        if fraction > 0 {
            end += 1 + fraction;
            is_int = false;
        } else if whole == 0 {
            return None;
        }
        if matches!(bytes.get(end), Some(b'e' | b'E')) {
            let sign = usize::from(matches!(bytes.get(end + 1), Some(b'+' | b'-')));
            let exponent = digits(end + 1 + sign);
            if exponent > 0 {
                end += 1 + sign + exponent;
                is_int = false;
            }
        }
        let text = &rest[..end];
        self.at += end;
        let value = text.parse().ok()?;
        let int = if is_int { text.parse().ok() } else { None };
        Some(Number { value, int, has_sign: sign > 0 })
    }

    /// A string, if it is one, and whether it ended well.
    fn quoted(&mut self) -> (Option<String>, bool) {
        let quote = self.css.as_bytes()[self.at];
        self.at += 1;
        let mut out = String::new();
        loop {
            let rest = self.rest();
            let len = rest.bytes().take_while(|b| *b != quote && *b != b'\\' && *b != b'\n').count();
            out += &rest[..len];
            self.at += len;
            match rest.as_bytes().get(len) {
                None => return (Some(out), false),
                Some(b'\n') => return (None, false),
                Some(b'\\') => {
                    self.at += 1;
                    if self.rest().starts_with('\n') {
                        self.at += 1;
                    } else if !self.rest().is_empty() {
                        out.push(self.escape());
                    }
                }
                Some(_) => {
                    self.at += 1;
                    return (Some(out), true);
                }
            }
        }
    }

    /// The address in `url(…)` without quotes, and whether it ended well.
    fn url(&mut self) -> (Option<String>, bool) {
        self.skip_space();
        let mut out = String::new();
        let mut is_good = true;
        while let Some(c) = self.rest().chars().next() {
            self.at += c.len_utf8();
            match c {
                ')' => return (Some(out), true),
                ' ' | '\n' | '\t' => break,
                '\\' if !self.rest().starts_with('\n') => out.push(self.escape()),
                '"' | '\'' | '(' | '\0'..='\x08' | '\x0b' | '\x0e'..='\x1f' | '\x7f' => {
                    is_good = false;
                    break;
                }
                c => out.push(c),
            }
        }
        if is_good {
            self.skip_space();
            match self.rest().chars().next() {
                None => return (Some(out), false),
                Some(')') => {
                    self.at += 1;
                    return (Some(out), true);
                }
                Some(_) => {}
            }
        }
        // The rest of a bad address.
        while let Some(c) = self.rest().chars().next() {
            if self.rest().starts_with("\\)") {
                self.at += 2;
                continue;
            }
            self.at += c.len_utf8();
            if c == ')' {
                break;
            }
        }
        (None, false)
    }
}

/// What a style sheet, a block or a `style` attribute consists of.
#[derive(Debug, Clone)]
pub enum Item {
    Declaration(Declaration),
    /// The prelude and the content.
    Rule(Vec<Token>, Rc<[Token]>),
    /// The name in lower case, the prelude and the content.
    AtRule(Rc<str>, Vec<Token>, Option<Rc<[Token]>>),
}

#[derive(Debug, Clone)]
pub struct Declaration {
    pub name: Rc<str>,
    pub lower_name: Rc<str>,
    pub value: Vec<Token>,
    pub is_important: bool,
}

type Tokens<'a> = std::slice::Iter<'a, Token>;

/// The rules of a whole style sheet, or of the content of a rule.
pub fn parse_rules(tokens: &[Token], is_sheet: bool) -> Vec<Item> {
    let mut out = Vec::new();
    let mut tokens = tokens.iter();
    while let Some(token) = tokens.next() {
        match token {
            Token::Space | Token::Comment => {}
            Token::AtKeyword(name) => out.push(at_rule(name, &mut tokens)),
            Token::Literal("<!--" | "-->") if is_sheet => {}
            _ => out.extend(qualified_rule(token, &mut tokens, false)),
        }
    }
    out
}

/// The declarations and rules in a block. What is wrong is left out.
pub fn parse_block(tokens: &[Token]) -> Vec<Item> {
    let mut out = Vec::new();
    let mut tokens = tokens.iter();
    while let Some(token) = tokens.next() {
        match token {
            Token::Space | Token::Comment | Token::Char(';') => {}
            Token::AtKeyword(name) => out.push(at_rule(name, &mut tokens)),
            _ => out.extend(block_content(token, &mut tokens)),
        }
    }
    out
}

fn at_rule(name: &Rc<str>, tokens: &mut Tokens) -> Item {
    let mut prelude = Vec::new();
    let mut content = None;
    for token in tokens.by_ref() {
        match token {
            Token::Curly(block) => {
                content = Some(block.clone());
                break;
            }
            Token::Char(';') => break,
            _ => prelude.push(token.clone()),
        }
    }
    Item::AtRule(name.clone(), prelude, content)
}

fn block_content(first: &Token, tokens: &mut Tokens) -> Option<Item> {
    let start = tokens.clone();
    let mut declaration = Vec::new();
    if !matches!(first, Token::Curly(_)) {
        for token in tokens.by_ref() {
            if token.is(";") {
                break;
            }
            declaration.push(token.clone());
            if matches!(token, Token::Curly(_)) {
                break;
            }
        }
    }
    if let Some(declaration) = parse_declaration(first, &declaration) {
        return Some(Item::Declaration(declaration));
    }
    *tokens = start;
    qualified_rule(first, tokens, true)
}

fn parse_declaration(first: &Token, tokens: &[Token]) -> Option<Declaration> {
    let Token::Ident(name, lower_name) = first else { return None };
    let colon = tokens.iter().position(|t| !t.is_blank())?;
    if !tokens[colon].is(":") {
        return None;
    }
    #[derive(PartialEq)]
    enum State {
        Value,
        Bang(usize),
        Important(usize),
    }
    let mut state = State::Value;
    let mut value = &tokens[colon + 1..];
    let (mut has_content, mut has_block) = (false, false);
    for (i, token) in value.iter().enumerate() {
        match (&state, token) {
            (State::Value, Token::Char('!')) => state = State::Bang(i),
            (State::Bang(at), Token::Ident(_, lower)) if &**lower == "important" => state = State::Important(*at),
            (_, Token::Space | Token::Comment) => {}
            _ => {
                state = State::Value;
                has_block |= has_content && matches!(token, Token::Curly(_));
                has_content = true;
            }
        }
    }
    if has_block {
        return None;
    }
    let is_important = matches!(state, State::Important(_));
    if let State::Important(at) = state {
        value = &value[..at];
    }
    Some(Declaration { name: name.clone(), lower_name: lower_name.clone(), value: value.to_vec(), is_important })
}

fn qualified_rule(first: &Token, tokens: &mut Tokens, is_nested: bool) -> Option<Item> {
    if let Token::Curly(content) = first {
        return Some(Item::Rule(Vec::new(), content.clone()));
    }
    if is_nested && first.is(";") {
        return None;
    }
    let mut prelude = vec![first.clone()];
    for token in tokens.by_ref() {
        match token {
            Token::Curly(content) => return Some(Item::Rule(prelude, content.clone())),
            Token::Char(';') if is_nested => return None,
            _ => prelude.push(token.clone()),
        }
    }
    None
}

/// `an+b`, as in `:nth-child()`.
pub fn parse_nth(tokens: &[Token]) -> Option<(i64, i64)> {
    let mut tokens = tokens.iter().filter(|t| !matches!(t, Token::Comment)).peekable();
    let digits = |name: &str| -> Option<i64> {
        let digits = name.strip_prefix("n-")?;
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) { None } else { name[1..].parse().ok() }
    };
    let token = tokens.find(|t| !t.is_blank())?;
    // The step, and what is known of the offset: all of it, its sign, or
    // nothing.
    enum Offset {
        Known(i64),
        Sign(i64),
        Open,
    }
    let named = |name: &str, factor: i64| -> Option<(i64, Offset)> {
        match name {
            "n" => Some((factor, Offset::Open)),
            "n-" => Some((factor, Offset::Sign(-1))),
            name => Some((factor, Offset::Known(digits(name)?))),
        }
    };
    let (step, mut offset) = match token {
        Token::Number(n) => (0, Offset::Known(n.int?)),
        Token::Dimension(n, unit) => named(&unit.to_ascii_lowercase(), n.int?)?,
        Token::Ident(_, lower) => match &**lower {
            "even" => (2, Offset::Known(0)),
            "odd" => (2, Offset::Known(1)),
            name => match name.strip_prefix('-') {
                Some(name) => named(name, -1)?,
                None => named(name, 1)?,
            },
        },
        Token::Char('+') => match tokens.next()? {
            Token::Ident(_, lower) => named(lower, 1)?,
            _ => return None,
        },
        _ => return None,
    };
    if let Offset::Open = offset {
        offset = match tokens.find(|t| !t.is_blank()) {
            None => return Some((step, 0)),
            Some(Token::Char('+')) => Offset::Sign(1),
            Some(Token::Char('-')) => Offset::Sign(-1),
            Some(Token::Number(n)) if n.has_sign => Offset::Known(n.int?),
            _ => return None,
        };
    }
    let offset = match offset {
        Offset::Known(offset) => offset,
        Offset::Sign(sign) => match tokens.find(|t| !t.is_blank())? {
            Token::Number(n) if !n.has_sign => sign * n.int?,
            _ => return None,
        },
        Offset::Open => 0,
    };
    tokens.all(Token::is_blank).then_some((step, offset))
}
