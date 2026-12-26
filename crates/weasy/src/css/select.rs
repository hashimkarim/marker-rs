//! Selectors, as cssselect2 reads and matches them.

use std::collections::HashMap;
use std::rc::Rc;

use super::token::{Token, parse_nth};
use crate::dom::{Dom, Id};

pub type Specificity = [u32; 3];

const PSEUDO_ELEMENTS: [&str; 20] = [
    "first-line",
    "first-letter",
    "prefix",
    "postfix",
    "selection",
    "target-text",
    "spelling-error",
    "grammar-error",
    "before",
    "after",
    "marker",
    "placeholder",
    "file-selector-button",
    "footnote-call",
    "footnote-marker",
    "note-call",
    "note-marker",
    "note-callback",
    "content",
    "shadow",
];

/// Names that never match in print.
const DYNAMIC: [&str; 21] = [
    "visited",
    "hover",
    "active",
    "focus",
    "focus-within",
    "focus-visible",
    "target",
    "target-within",
    "current",
    "past",
    "future",
    "playing",
    "paused",
    "seeking",
    "buffering",
    "stalled",
    "muted",
    "volume-locked",
    "user-valid",
    "user-invalid",
    "host",
];

/// Where to match: the elements in `root`.
#[derive(Clone, Copy)]
pub struct Scope<'a> {
    pub dom: &'a Dom,
    pub root: Id,
    pub is_html: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Combinator {
    Descendant,
    Child,
    Next,
    Later,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Operator {
    Exists,
    Equals,
    HasWord,
    HasPrefixDash,
    Starts,
    Ends,
    Contains,
}

/// What an element must be. `Never` and `Always` are known before matching.
#[derive(Debug, Clone)]
enum Test {
    Never,
    Always,
    /// The name, and the name in lower case for HTML.
    Name(Rc<str>, Rc<str>),
    Namespace(Rc<str>),
    Id(Rc<str>),
    Class(Rc<str>),
    Attribute {
        name: Rc<str>,
        lower: Rc<str>,
        operator: Operator,
        value: Rc<str>,
        ignores_case: bool,
    },
    All(Vec<Test>),
    Any(Vec<Test>),
    Not(Vec<Test>),
    Has(Vec<(Combinator, Test)>),
    Combined(Combinator, Box<Test>, Box<Test>),
    Link {
        is_local: bool,
    },
    Enabled,
    Disabled,
    Checked,
    Root,
    FirstChild,
    LastChild,
    FirstOfType,
    LastOfType,
    OnlyChild,
    OnlyOfType,
    Empty,
    Lang(Vec<String>),
    Nth {
        step: i64,
        offset: i64,
        is_from_end: bool,
        is_of_type: bool,
        of: Option<Box<Test>>,
    },
}

struct Parsed {
    test: Test,
    specificity: Specificity,
    /// What the last compound asks for, to find candidates faster.
    key: Key,
}

#[derive(Debug, Clone, Default)]
struct Key {
    id: Option<Rc<str>>,
    class: Option<Rc<str>>,
    name: Option<Rc<str>>,
}

#[derive(Debug, Clone)]
pub struct Selector {
    test: Test,
    pub specificity: Specificity,
    pub pseudo: Option<Rc<str>>,
    key: Key,
}

impl Selector {
    pub fn matches(&self, scope: Scope, id: Id) -> bool {
        self.test.matches(scope, id)
    }
}

/// `None` if one of them is wrong.
pub fn compile(prelude: &[Token]) -> Option<Vec<Selector>> {
    parse_list(prelude, false, false).map(|list| list.into_iter().map(|(_, s)| s).collect())
}

struct Stream<'a> {
    tokens: &'a [Token],
}

impl<'a> Stream<'a> {
    fn peek(&self) -> Option<&'a Token> {
        self.tokens.first()
    }

    fn next(&mut self) -> Option<&'a Token> {
        let (first, rest) = self.tokens.split_first()?;
        self.tokens = rest;
        Some(first)
    }

    fn peek_is(&self, text: &str) -> bool {
        self.peek().is_some_and(|t| t.is(text))
    }

    fn skip(&mut self, is_skipped: impl Fn(&Token) -> bool) -> bool {
        let length = self.tokens.len();
        while self.peek().is_some_and(&is_skipped) {
            self.next();
        }
        self.tokens.len() != length
    }

    fn skip_space(&mut self) -> bool {
        self.skip(|t| *t == Token::Space)
    }

    fn combinator(&mut self) -> Option<Combinator> {
        let combinator = match self.peek()? {
            t if t.is(">") => Combinator::Child,
            t if t.is("+") => Combinator::Next,
            t if t.is("~") => Combinator::Later,
            _ => return None,
        };
        self.next();
        Some(combinator)
    }
}

fn parse_list(tokens: &[Token], is_forgiving: bool, is_relative: bool) -> Option<Vec<(Combinator, Selector)>> {
    let mut stream = Stream { tokens };
    let mut selectors = Vec::new();
    match parse_selector(&mut stream, is_relative) {
        Some(selector) => selectors.push(selector),
        None => return is_forgiving.then_some(selectors),
    }
    while let Some(token) = stream.next() {
        if token.is(",") {
            match parse_selector(&mut stream, is_relative) {
                Some(selector) => selectors.push(selector),
                None if !is_forgiving => return None,
                None => {}
            }
        } else if !is_forgiving {
            return None;
        }
    }
    Some(selectors)
}

fn parse_selector(stream: &mut Stream, is_relative: bool) -> Option<(Combinator, Selector)> {
    stream.skip(Token::is_blank);
    let mut first = Combinator::Descendant;
    if is_relative {
        first = stream.combinator().unwrap_or(first);
        stream.skip(Token::is_blank);
    }
    let (mut left, mut pseudo) = parse_compound(stream)?;
    loop {
        let mut has_space = stream.skip_space();
        while stream.skip(|t| *t == Token::Comment) {
            has_space |= stream.skip_space();
        }
        let is_end = pseudo.is_some() || stream.peek().is_none_or(|t| t.is(","));
        let combinator =
            if is_end { None } else { stream.combinator().or(has_space.then_some(Combinator::Descendant)) };
        let Some(combinator) = combinator else {
            let mut specificity = left.specificity;
            specificity[2] += pseudo.is_some() as u32;
            return Some((first, Selector { test: left.test, specificity, pseudo, key: left.key }));
        };
        let (right, new_pseudo) = parse_compound(stream)?;
        pseudo = new_pseudo;
        let test = match (left.test, right.test) {
            (Test::Never, _) | (_, Test::Never) => Test::Never,
            (left, right) => Test::Combined(combinator, Box::new(left), Box::new(right)),
        };
        left = Parsed { test, specificity: sum(left.specificity, right.specificity), key: right.key };
    }
}

fn sum(a: Specificity, b: Specificity) -> Specificity {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn parse_compound(stream: &mut Stream) -> Option<(Parsed, Option<Rc<str>>)> {
    stream.skip_space();
    let mut key = Key::default();
    let mut tests = Vec::new();
    let mut specificity = [0; 3];
    let mut is_empty = true;
    if let Some((namespace, name)) = parse_name(stream, false)? {
        is_empty = false;
        if let Some((name, lower)) = name {
            specificity[2] += 1;
            key.name = Some(lower.clone());
            tests.push(Test::Name(name, lower));
        }
        if let Some(namespace) = namespace {
            tests.push(Test::Namespace(namespace));
        }
    }
    let mut pseudo = None;
    while let Some(simple) = parse_simple(stream, &mut key)? {
        is_empty = false;
        match simple {
            Simple::Test(test, simple) => {
                specificity = sum(specificity, simple);
                tests.push(test);
            }
            Simple::Pseudo(name) => {
                pseudo = Some(name);
                break;
            }
        }
    }
    if is_empty {
        return None;
    }
    Some((Parsed { test: all(tests), specificity, key }, pseudo))
}

fn all(tests: Vec<Test>) -> Test {
    let mut tests: Vec<Test> = tests.into_iter().filter(|t| !matches!(t, Test::Always)).collect();
    if tests.iter().any(|t| matches!(t, Test::Never)) {
        Test::Never
    } else if tests.len() == 1 {
        tests.remove(0)
    } else if tests.is_empty() {
        Test::Always
    } else {
        Test::All(tests)
    }
}

/// A name, and the same in lower case.
type Names = (Rc<str>, Rc<str>);

/// The namespace and the name, if there is a name. The outer option is for
/// errors.
#[allow(clippy::type_complexity)]
fn parse_name(stream: &mut Stream, is_attribute: bool) -> Option<Option<(Option<Rc<str>>, Option<Names>)>> {
    let Some(first) = stream.peek() else { return Some(None) };
    let namespace: Option<Rc<str>> = match first {
        Token::Ident(name, lower) => {
            stream.next();
            if !stream.peek_is("|") {
                let namespace = is_attribute.then(|| "".into());
                return Some(Some((namespace, Some((name.clone(), lower.clone())))));
            }
            // No prefixes are defined.
            return None;
        }
        token if token.is("*") => {
            stream.next();
            if !stream.peek_is("|") {
                return if is_attribute { None } else { Some(Some((None, None))) };
            }
            None
        }
        token if token.is("|") => Some("".into()),
        _ => return Some(None),
    };
    stream.next();
    match stream.next()? {
        Token::Ident(name, lower) => Some(Some((namespace, Some((name.clone(), lower.clone()))))),
        token if token.is("*") && !is_attribute => Some(Some((namespace, None))),
        _ => None,
    }
}

enum Simple {
    Test(Test, Specificity),
    Pseudo(Rc<str>),
}

fn parse_simple(stream: &mut Stream, key: &mut Key) -> Option<Option<Simple>> {
    let Some(token) = stream.peek() else { return Some(None) };
    let simple = match token {
        Token::Hash(name, true) => {
            stream.next();
            key.id = Some(name.clone());
            Simple::Test(Test::Id(name.clone()), [1, 0, 0])
        }
        Token::Square(content) => {
            stream.next();
            let test = parse_attribute(&mut Stream { tokens: content })?;
            Simple::Test(test, [0, 1, 0])
        }
        token if token.is(".") => {
            stream.next();
            let name = stream.next()?.as_ident()?;
            key.class = Some(name.clone());
            Simple::Test(Test::Class(name.clone()), [0, 1, 0])
        }
        token if token.is(":") => {
            stream.next();
            match stream.next()? {
                Token::Ident(_, name) => match &**name {
                    "before" | "after" | "first-line" | "first-letter" => Simple::Pseudo(name.clone()),
                    name => Simple::Test(pseudo_class(name)?, [0, 1, 0]),
                },
                Token::Function(f) => {
                    let (test, specificity) = functional(&f.lower_name, &f.arguments)?;
                    Simple::Test(test, specificity)
                }
                token if token.is(":") => {
                    let Token::Ident(_, name) = stream.next()? else { return None };
                    if !PSEUDO_ELEMENTS.contains(&&**name) {
                        return None;
                    }
                    Simple::Pseudo(name.clone())
                }
                _ => return None,
            }
        }
        _ => return Some(None),
    };
    Some(Some(simple))
}

fn parse_attribute(stream: &mut Stream) -> Option<Test> {
    stream.skip_space();
    let (namespace, name) = parse_name(stream, true)??;
    let (name, lower) = name?;
    // WeasyPrint cannot match an attribute in any namespace.
    namespace?;
    stream.skip_space();
    let mut operator = Operator::Exists;
    let mut value: Rc<str> = "".into();
    if let Some(token) = stream.next() {
        let operators = [
            ("=", Operator::Equals),
            ("~=", Operator::HasWord),
            ("|=", Operator::HasPrefixDash),
            ("^=", Operator::Starts),
            ("$=", Operator::Ends),
            ("*=", Operator::Contains),
        ];
        operator = operators.iter().find(|(text, _)| token.is(text))?.1;
        stream.skip_space();
        value = match stream.next()? {
            Token::Ident(value, _) | Token::Str(value) => value.clone(),
            _ => return None,
        };
    }
    stream.skip_space();
    let mut ignores_case = false;
    if let Some(token) = stream.next() {
        ignores_case = match token.keyword()? {
            "i" => true,
            "s" => false,
            _ => return None,
        };
    }
    if ignores_case {
        value = value.to_lowercase().into();
    }
    let cannot_match = match operator {
        Operator::HasWord => {
            value.split(char::is_whitespace).filter(|w| !w.is_empty()).count() != 1 || pyext::strip(&value) != &*value
        }
        Operator::Starts | Operator::Ends | Operator::Contains => value.is_empty(),
        _ => false,
    };
    Some(if cannot_match { Test::Never } else { Test::Attribute { name, lower, operator, value, ignores_case } })
}

fn pseudo_class(name: &str) -> Option<Test> {
    Some(match name {
        "link" | "any-link" => Test::Link { is_local: false },
        "local-link" => Test::Link { is_local: true },
        "enabled" => Test::Enabled,
        "disabled" => Test::Disabled,
        "checked" => Test::Checked,
        "root" | "scope" => Test::Root,
        "first-child" => Test::FirstChild,
        "last-child" => Test::LastChild,
        "first-of-type" => Test::FirstOfType,
        "last-of-type" => Test::LastOfType,
        "only-child" => Test::OnlyChild,
        "only-of-type" => Test::OnlyOfType,
        "empty" => Test::Empty,
        name if DYNAMIC.contains(&name) => Test::Never,
        _ => return None,
    })
}

fn functional(name: &str, arguments: &[Token]) -> Option<(Test, Specificity)> {
    if matches!(name, "is" | "where" | "not" | "has") {
        let mut list = parse_list(arguments, name != "not", name == "has")?;
        list.retain(|(_, s)| s.pseudo.is_none());
        let highest = list.iter().map(|(_, s)| s.specificity).max().unwrap_or_default();
        let tests = list.into_iter().map(|(c, s)| (c, s.test));
        let test = match name {
            "has" => {
                let tests: Vec<_> = tests.filter(|(_, t)| !matches!(t, Test::Never)).collect();
                if tests.is_empty() { Test::Never } else { Test::Has(tests) }
            }
            "not" => {
                // As in cssselect2, what always matches is not counted.
                let tests: Vec<_> = tests.map(|(_, t)| t).filter(|t| !matches!(t, Test::Always)).collect();
                if tests.is_empty() { Test::Never } else { Test::Not(tests) }
            }
            _ => {
                let tests: Vec<_> = tests.map(|(_, t)| t).filter(|t| !matches!(t, Test::Never)).collect();
                if tests.is_empty() { Test::Never } else { Test::Any(tests) }
            }
        };
        return Some((test, if name == "where" { [0; 3] } else { highest }));
    }
    if name == "lang" {
        let mut languages = Vec::new();
        for (i, token) in arguments.iter().filter(|t| !t.is_blank()).enumerate() {
            match token {
                Token::Ident(_, lower) if i % 2 == 0 => languages.push(lower.to_string()),
                Token::Str(text) if i % 2 == 0 => languages.push(text.to_ascii_lowercase()),
                Token::Ident(..) => {}
                token if i % 2 == 1 && token.is(",") => {}
                _ => return None,
            }
        }
        return Some((Test::Lang(languages), [0, 1, 0]));
    }
    let of = arguments.iter().position(|t| t.as_ident().is_some_and(|n| &**n == "of"));
    let (nth, of) = match of {
        Some(at) => {
            if at + 1 == arguments.len() {
                return None;
            }
            let selectors = compile(&arguments[at + 1..])?;
            (&arguments[..at], Some(Box::new(Test::All(selectors.into_iter().map(|s| s.test).collect()))))
        }
        None => (arguments, None),
    };
    let (is_from_end, is_of_type) = match name {
        "nth-child" => (false, false),
        "nth-last-child" => (true, false),
        "nth-of-type" => (false, true),
        "nth-last-of-type" => (true, true),
        _ => return None,
    };
    let (step, offset) = parse_nth(nth)?;
    Some((Test::Nth { step, offset: offset - 1, is_from_end, is_of_type, of }, [0, 1, 0]))
}

impl Scope<'_> {
    fn parent(self, id: Id) -> Option<Id> {
        if id == self.root { None } else { self.dom.parent(id) }
    }

    fn siblings(self, id: Id) -> Vec<Id> {
        match self.parent(id) {
            Some(parent) => self.dom.elements(parent).collect(),
            None => vec![id],
        }
    }

    fn previous(self, id: Id) -> Option<Id> {
        let parent = self.parent(id)?;
        self.dom.elements(parent).take_while(|s| *s != id).last()
    }

    fn is_html_tag(self, id: Id, names: &[&str]) -> bool {
        self.is_html && self.dom.element(id).is_some_and(|e| names.contains(&&*e.name))
    }

    fn has_same_tag(self, a: Id, b: Id) -> bool {
        match (self.dom.element(a), self.dom.element(b)) {
            (Some(a), Some(b)) => a.name == b.name && a.namespace == b.namespace,
            _ => false,
        }
    }

    fn language(self, id: Id) -> String {
        let mut id = Some(id);
        while let Some(at) = id {
            let xml = self.dom.attribute(at, "{http://www.w3.org/XML/1998/namespace}lang");
            let lang = xml.or_else(|| if self.is_html { self.dom.attribute(at, "lang") } else { None });
            if let Some(lang) = lang {
                return lang.to_ascii_lowercase();
            }
            id = self.parent(at);
        }
        String::new()
    }
}

fn is_html_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\n' | '\x0c')
}

impl Test {
    fn matches(&self, scope: Scope, id: Id) -> bool {
        let dom = scope.dom;
        let Some(element) = dom.element(id) else { return false };
        let has = |name: &str| dom.attribute(id, name).is_some();
        match self {
            Test::Never => false,
            Test::Always => true,
            Test::Name(name, lower) => *element.name == **(if scope.is_html { lower } else { name }),
            Test::Namespace(namespace) => *element.namespace == **namespace,
            Test::Id(name) => dom.attribute(id, "id") == Some(name),
            Test::Class(name) => {
                dom.attribute(id, "class").is_some_and(|c| c.split(is_html_space).any(|c| c == &**name))
            }
            Test::Attribute { name, lower, operator, value, ignores_case } => {
                let Some(found) = dom.attribute(id, if scope.is_html { lower } else { name }) else { return false };
                let lowered;
                let found = if *ignores_case {
                    lowered = found.to_lowercase();
                    &lowered
                } else {
                    found
                };
                match operator {
                    Operator::Exists => true,
                    Operator::Equals => found == &**value,
                    Operator::HasWord => found.split(is_html_space).any(|w| w == &**value),
                    Operator::HasPrefixDash => {
                        found.strip_prefix(&**value).is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
                    }
                    Operator::Starts => found.starts_with(&**value),
                    Operator::Ends => found.ends_with(&**value),
                    Operator::Contains => found.contains(&**value),
                }
            }
            Test::All(tests) => tests.iter().all(|t| t.matches(scope, id)),
            Test::Any(tests) => tests.iter().any(|t| t.matches(scope, id)),
            Test::Not(tests) => !tests.iter().any(|t| t.matches(scope, id)),
            Test::Has(tests) => tests.iter().any(|(combinator, test)| {
                let candidates = match combinator {
                    Combinator::Descendant => dom.subtree(id).split_off(1),
                    Combinator::Child => dom.elements(id).collect(),
                    Combinator::Next | Combinator::Later => {
                        let mut later = scope.siblings(id);
                        later.drain(..=later.iter().position(|s| *s == id).unwrap_or(0));
                        if *combinator == Combinator::Next {
                            later.truncate(1);
                        }
                        later
                    }
                };
                candidates.into_iter().any(|c| test.matches(scope, c))
            }),
            Test::Combined(combinator, left, right) => {
                right.matches(scope, id)
                    && match combinator {
                        Combinator::Descendant => {
                            let mut above = scope.parent(id);
                            while let Some(ancestor) = above {
                                if left.matches(scope, ancestor) {
                                    return true;
                                }
                                above = scope.parent(ancestor);
                            }
                            false
                        }
                        Combinator::Child => scope.parent(id).is_some_and(|p| left.matches(scope, p)),
                        Combinator::Next => scope.previous(id).is_some_and(|p| left.matches(scope, p)),
                        Combinator::Later => {
                            scope.siblings(id).into_iter().take_while(|s| *s != id).any(|s| left.matches(scope, s))
                        }
                    }
            }
            Test::Link { is_local } => {
                scope.is_html_tag(id, &["a", "area", "link"])
                    && dom
                        .attribute(id, "href")
                        .is_some_and(|href| !is_local || crate::url::split(href, "").scheme.is_empty())
            }
            Test::Enabled => {
                let is_disabled = has("disabled");
                (scope.is_html_tag(id, &["button", "input", "select", "textarea", "option"]) && !is_disabled)
                    || (scope.is_html_tag(id, &["optgroup", "menuitem", "fieldset"]) && !is_disabled)
                    || (scope.is_html_tag(id, &["a", "area", "link"]) && has("href"))
            }
            Test::Disabled => {
                has("disabled")
                    && scope.is_html_tag(
                        id,
                        &["button", "input", "select", "textarea", "option", "optgroup", "menuitem", "fieldset"],
                    )
            }
            Test::Checked => {
                (scope.is_html_tag(id, &["input", "menuitem"])
                    && has("checked")
                    && dom
                        .attribute(id, "type")
                        .is_some_and(|kind| ["checkbox", "radio"].contains(&kind.to_ascii_lowercase().as_str())))
                    || (scope.is_html_tag(id, &["option"]) && has("selected"))
            }
            Test::Root => scope.parent(id).is_none(),
            Test::FirstChild => scope.previous(id).is_none(),
            Test::LastChild => scope.siblings(id).last() == Some(&id),
            Test::FirstOfType => {
                !scope.siblings(id).into_iter().take_while(|s| *s != id).any(|s| scope.has_same_tag(s, id))
            }
            Test::LastOfType => {
                !scope.siblings(id).into_iter().rev().take_while(|s| *s != id).any(|s| scope.has_same_tag(s, id))
            }
            Test::OnlyChild => scope.siblings(id).len() == 1,
            Test::OnlyOfType => scope.siblings(id).into_iter().all(|s| s == id || !scope.has_same_tag(s, id)),
            Test::Empty => {
                // Text after a comment is not seen.
                dom.elements(id).next().is_none()
                    && !dom
                        .children(id)
                        .first()
                        .is_some_and(|c| matches!(&dom.node(*c).kind, crate::dom::Kind::Text(text) if !text.is_empty()))
            }
            Test::Lang(languages) => {
                let language = scope.language(id);
                languages.iter().any(|l| {
                    language.strip_prefix(l.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
                })
            }
            Test::Nth { step, offset, is_from_end, is_of_type, of } => {
                if of.as_ref().is_some_and(|of| !of.matches(scope, id)) {
                    return false;
                }
                let is_counted = |s: &Id| {
                    (!is_of_type || scope.has_same_tag(*s, id)) && of.as_ref().is_none_or(|of| of.matches(scope, *s))
                };
                let siblings = scope.siblings(id);
                let at = siblings.iter().position(|s| *s == id).unwrap_or(0);
                let others = if *is_from_end { &siblings[at + 1..] } else { &siblings[..at] };
                let distance = others.iter().filter(|s| is_counted(s)).count() as i64 - offset;
                if *step == 0 { distance == 0 } else { distance % step == 0 && distance / step >= 0 }
            }
        }
    }
}

/// Finds the selectors that match an element.
pub struct Matcher<T> {
    entries: Vec<(Selector, Rc<T>)>,
    ids: HashMap<Rc<str>, Vec<usize>>,
    classes: HashMap<Rc<str>, Vec<usize>>,
    names: HashMap<Rc<str>, Vec<usize>>,
    others: Vec<usize>,
}

impl<T> Default for Matcher<T> {
    fn default() -> Matcher<T> {
        Matcher {
            entries: Vec::new(),
            ids: HashMap::new(),
            classes: HashMap::new(),
            names: HashMap::new(),
            others: Vec::new(),
        }
    }
}

impl<T> Matcher<T> {
    pub fn add(&mut self, selector: Selector, payload: Rc<T>) {
        if matches!(selector.test, Test::Never) {
            return;
        }
        let at = self.entries.len();
        let key = &selector.key;
        if let Some(id) = &key.id {
            self.ids.entry(id.clone()).or_default().push(at);
        } else if let Some(class) = &key.class {
            self.classes.entry(class.clone()).or_default().push(at);
        } else if let Some(name) = &key.name {
            self.names.entry(name.clone()).or_default().push(at);
        } else {
            self.others.push(at);
        }
        self.entries.push((selector, payload));
    }

    /// The selectors that match, from the weakest to the strongest.
    pub fn find(&self, scope: Scope, id: Id) -> Vec<(&Selector, &Rc<T>)> {
        let Some(element) = scope.dom.element(id) else { return Vec::new() };
        let mut found: Vec<usize> = Vec::new();
        let mut look = |list: Option<&Vec<usize>>| found.extend(list.into_iter().flatten());
        look(scope.dom.attribute(id, "id").and_then(|id| self.ids.get(id)));
        for class in scope.dom.attribute(id, "class").unwrap_or_default().split(is_html_space) {
            look(self.classes.get(class));
        }
        look(self.names.get(element.name.to_ascii_lowercase().as_str()));
        look(Some(&self.others));
        found.sort_by_key(|at| (self.entries[*at].0.specificity, *at));
        found.dedup();
        found.retain(|at| self.entries[*at].0.matches(scope, id));
        found.into_iter().map(|at| (&self.entries[at].0, &self.entries[at].1)).collect()
    }
}
