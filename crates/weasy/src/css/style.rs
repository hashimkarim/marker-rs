//! The cascade, and the style of each element.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use super::computed::compute;
use super::counters;
use super::declare::{Declaration, Declared, Specified, read_block};
use super::parse::has_variable;
use super::property::Property as P;
use super::select::{Scope, Specificity};
use super::sheet::{self, FontFace, PageSelector, Sheet};
use super::token::{Function, Token, parse_block, tokenize};
use super::value::{Unit, Value, ZERO, list, word};
use crate::dom::{Dom, Id};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Browser,
    User,
    Author,
}

/// What wins: the origin first, then the selector.
type Weight = (u8, Specificity);

fn precedence(origin: Origin, is_important: bool) -> u8 {
    match (origin, is_important) {
        (Origin::Browser, _) => 1,
        (Origin::User, false) => 2,
        (Origin::Author, false) => 3,
        (Origin::Author, true) => 4,
        (Origin::User, true) => 5,
    }
}

/// The winning declarations for an element.
#[derive(Debug, Default)]
pub struct Cascaded {
    properties: Vec<(P, Specified, Weight)>,
    variables: Vec<(Rc<str>, Rc<[Token]>, Weight)>,
}

impl Cascaded {
    fn add(&mut self, declarations: &[Declaration], origin: Origin, specificity: Specificity) {
        for Declaration { declared, is_important } in declarations {
            let weight = (precedence(origin, *is_important), specificity);
            match declared {
                Declared::Property(property, specified) => {
                    match self.properties.iter_mut().find(|(p, ..)| p == property) {
                        Some((_, value, old)) if *old <= weight => (*value, *old) = (specified.clone(), weight),
                        Some(_) => {}
                        None => self.properties.push((*property, specified.clone(), weight)),
                    }
                }
                Declared::Variable(name, tokens) => match self.variables.iter_mut().find(|(n, ..)| n == name) {
                    Some((_, value, old)) if *old <= weight => (*value, *old) = (tokens.clone(), weight),
                    Some(_) => {}
                    None => self.variables.push((name.clone(), tokens.clone(), weight)),
                },
            }
        }
    }

    fn is_empty(&self) -> bool {
        self.properties.is_empty() && self.variables.is_empty()
    }

    fn get(&self, property: P) -> Option<&Specified> {
        self.properties.iter().find(|(p, ..)| *p == property).map(|(_, value, _)| value)
    }
}

/// Things that all styles of a document share.
pub struct Context {
    pub dom: Dom,
    pub base: Option<String>,
    /// The width of `0` and the height of `x`, by font.
    pub ratios: RefCell<HashMap<String, f64>>,
}

/// Which box of an element a style is for.
#[derive(Debug, Clone)]
pub struct Origins {
    cascaded: Rc<Cascaded>,
    /// `None` for pages.
    pub element: Option<Id>,
    pub is_pseudo: bool,
    /// The font size of the root, if this is not the root.
    root: Option<Style>,
}

#[derive(Debug, Default, Clone)]
struct Values {
    /// For each property, one more than where its value is.
    places: Vec<u8>,
    values: Vec<Value>,
}

impl Values {
    fn get(&self, property: P) -> Option<&Value> {
        let place = *self.places.get(property as usize)?;
        self.values.get(usize::from(place).checked_sub(1)?)
    }

    fn set(&mut self, property: P, value: Value) {
        if self.places.is_empty() {
            self.places = vec![0; P::ALL.len()];
        }
        let place = &mut self.places[property as usize];
        if *place == 0 {
            self.values.push(value);
            *place = self.values.len() as u8;
        } else {
            self.values[usize::from(*place) - 1] = value;
        }
    }
}

pub struct Data {
    pub parent: Option<Style>,
    /// `None` if nothing is declared.
    pub origins: Option<Origins>,
    pub context: Rc<Context>,
    values: RefCell<Values>,
    variables: RefCell<HashMap<Rc<str>, Rc<[Token]>>>,
    /// The position, the float and the display before they are computed.
    specified: RefCell<[Option<Value>; 3]>,
    /// How many variables are being read, to stop at circles.
    depth: Cell<u32>,
}

/// The values of all properties of a box. They are computed when they are
/// asked for. Clones share their values.
#[derive(Clone)]
pub struct Style(Rc<Data>);

impl std::fmt::Debug for Style {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Style({:p})", Rc::as_ptr(&self.0))
    }
}

impl std::ops::Deref for Style {
    type Target = Data;

    fn deref(&self) -> &Data {
        &self.0
    }
}

impl Style {
    fn new(parent: Option<Style>, origins: Option<Origins>, context: Rc<Context>) -> Style {
        Style(Rc::new(Data {
            parent,
            origins,
            context,
            values: RefCell::default(),
            variables: RefCell::default(),
            specified: RefCell::default(),
            depth: Cell::new(0),
        }))
    }

    /// The initial values of all properties.
    pub fn initial() -> Style {
        let context = Context { dom: Dom::default(), base: None, ratios: RefCell::default() };
        Style::new(None, None, Rc::new(context))
    }

    /// The style of a box that no element has.
    pub fn anonymous(parent: &Style) -> Style {
        let style = Style::new(Some(parent.clone()), None, parent.context.clone());
        // There are no borders, so their widths are zero.
        for property in
            [P::BorderTopWidth, P::BorderBottomWidth, P::BorderLeftWidth, P::BorderRightWidth, P::OutlineWidth]
        {
            style.set(property, Value::Int(0));
        }
        style
    }

    /// A style with the same values, that can be changed on its own.
    pub fn copy(&self) -> Style {
        Style(Rc::new(Data {
            parent: self.parent.clone(),
            origins: self.origins.clone(),
            context: self.context.clone(),
            values: self.values.clone(),
            variables: self.variables.clone(),
            specified: self.specified.clone(),
            depth: Cell::new(0),
        }))
    }

    pub fn is_same(&self, other: &Style) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    pub fn element(&self) -> Option<Id> {
        self.origins.as_ref()?.element
    }

    pub fn is_root(&self) -> bool {
        self.origins.is_some() && self.parent.is_none()
    }

    pub fn root_font_size(&self) -> f64 {
        match self.origins.as_ref().and_then(|o| o.root.as_ref()) {
            Some(root) => root.num(P::FontSize),
            None => P::FontSize.initial().num(),
        }
    }

    pub fn set(&self, property: P, value: Value) {
        self.values.borrow_mut().set(property, value);
    }

    pub fn num(&self, property: P) -> f64 {
        self.get(property).num()
    }

    pub fn is(&self, property: P, text: &str) -> bool {
        self.get(property).is(text)
    }

    /// The position, the float or the display as it was declared.
    pub fn specified(&self, property: P) -> Value {
        if self.origins.is_none() {
            return self.get(property);
        }
        self.get(property);
        let at = specified_at(property).unwrap_or_default();
        let value = self.specified.borrow()[at].clone();
        value.unwrap_or_else(|| self.get(property))
    }

    pub fn get(&self, property: P) -> Value {
        if let Some(value) = self.values.borrow().get(property) {
            return value.clone();
        }
        let value = match (&self.origins, &self.parent) {
            (None, Some(parent)) => {
                if property.is_inherited() || property == P::Page {
                    parent.get(property)
                } else if is_decoration(property) {
                    decoration(property, property.initial(), &parent.get(property), false)
                } else {
                    return property.initial();
                }
            }
            (Some(origins), parent) => self.find(property, origins, parent.as_ref()),
            (None, None) => return property.initial(),
        };
        self.set(property, value.clone());
        value
    }

    fn find(&self, property: P, origins: &Origins, parent: Option<&Style>) -> Value {
        // Values that others need are kept first.
        match property {
            P::Float => drop(self.get(P::Position)),
            P::Display => drop(self.get(P::Float)),
            _ => {}
        }
        let cascaded = origins.cascaded.get(property);
        let mut specified = match cascaded {
            Some(specified) => specified.clone(),
            None if property.is_inherited() => Specified::Inherit,
            None => Specified::Initial,
        };
        if let Specified::Pending(pending) = &specified {
            let mut tokens = Vec::new();
            for token in &pending.tokens {
                match self.resolve(token) {
                    Some(resolved) => tokens.extend(resolved),
                    None => tokens.push(token.clone()),
                }
            }
            specified = pending.solve(&tokens, property).unwrap_or(if property.is_inherited() {
                Specified::Inherit
            } else {
                Specified::Initial
            });
        }
        // Whether the value is computed already.
        let (mut value, mut is_done) = match (specified, parent) {
            (Specified::Inherit, Some(parent)) => (parent.get(property), true),
            (Specified::Inherit | Specified::Initial | Specified::Pending(_), _) => {
                (property.initial(), property.is_initial_computed())
            }
            (Specified::Value(value), _) => (value, false),
        };
        if is_decoration(property) {
            if let Some(parent) = parent {
                value = decoration(property, value, &parent.get(property), cascaded.is_some());
                is_done = false;
            }
        } else if property == P::Page && value.is("auto") {
            value = parent.map_or_else(|| word(""), |p| p.get(P::Page));
            is_done = false;
        } else if let Some(at) = specified_at(property) {
            self.specified.borrow_mut()[at] = Some(value.clone());
        }
        if is_done { value } else { compute(self, property, value) }
    }

    /// The tokens of a variable. Empty if it is not declared.
    fn variable(&self, name: &str) -> Rc<[Token]> {
        if let Some(tokens) = self.variables.borrow().get(name) {
            return tokens.clone();
        }
        let own = self.origins.as_ref().and_then(|o| {
            o.cascaded.variables.iter().find(|(n, ..)| &**n == name).map(|(_, tokens, _)| tokens.clone())
        });
        let tokens = own.or_else(|| self.parent.as_ref().map(|p| p.variable(name))).unwrap_or_else(|| [].into());
        self.variables.borrow_mut().insert(name.into(), tokens.clone());
        tokens
    }

    /// The token with its variables replaced, if there are any.
    fn resolve(&self, token: &Token) -> Option<Vec<Token>> {
        if !has_variable(token) {
            return None;
        }
        // An error ends the search everywhere, or it would go on in each branch.
        if crate::has_failed() {
            return Some(Vec::new());
        }
        // Python's 1000 calls, less those that lead here.
        if self.depth.get() > 965 {
            crate::fail("maximum recursion depth exceeded");
            return Some(Vec::new());
        }
        self.depth.set(self.depth.get() + 1);
        let resolved = self.resolve_function(token.as_function()?);
        self.depth.set(self.depth.get() - 1);
        Some(resolved)
    }

    fn resolve_function(&self, function: &Function) -> Vec<Token> {
        if &*function.lower_name != "var" {
            let mut arguments = Vec::new();
            for argument in &function.arguments {
                let is_variable = argument.as_function().is_some_and(|f| &*f.lower_name == "var");
                match self.resolve(argument).filter(|_| is_variable) {
                    Some(resolved) => arguments.extend(resolved),
                    None => arguments.push(argument.clone()),
                }
            }
            let token = Token::Function(Rc::new(Function {
                name: function.name.clone(),
                lower_name: function.lower_name.clone(),
                arguments,
            }));
            // Variables in functions in functions never end in WeasyPrint.
            return self.resolve(&token).unwrap_or_else(|| vec![token]);
        }
        let token = Token::Function(Rc::new(Function {
            name: function.name.clone(),
            lower_name: function.lower_name.clone(),
            arguments: function.arguments.clone(),
        }));
        let Some((_, arguments)) = super::parse::function(&token) else { return Vec::new() };
        let Some((name, default)) = arguments.split_first() else { return Vec::new() };
        let name = name.as_ident().map_or_else(String::new, |n| n.replace('-', "_"));
        let mut tokens = self.variable(&name).to_vec();
        if tokens.is_empty() {
            tokens = default.iter().map(|t| (*t).clone()).collect();
        }
        tokens.into_iter().flat_map(|t| self.resolve(&t).unwrap_or_else(|| vec![t])).collect()
    }
}

fn specified_at(property: P) -> Option<usize> {
    match property {
        P::Position => Some(0),
        P::Float => Some(1),
        P::Display => Some(2),
        _ => None,
    }
}

fn is_decoration(property: P) -> bool {
    matches!(property, P::TextDecorationColor | P::TextDecorationLine | P::TextDecorationStyle)
}

/// Decorations are not inherited, but go on in what is inside.
fn decoration(property: P, value: Value, parent: &Value, is_cascaded: bool) -> Value {
    if property != P::TextDecorationLine {
        return if is_cascaded { value } else { parent.clone() };
    }
    if parent.is("none") {
        value
    } else if value.is("none") {
        parent.clone()
    } else {
        let mut lines = value.items().to_vec();
        lines.extend(parent.items().iter().filter(|line| !value.items().contains(line)).cloned());
        list(lines)
    }
}

/// What makes pages different.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PageType {
    pub is_right: bool,
    pub is_blank: bool,
    pub name: Rc<str>,
    pub index: usize,
    /// The place among the pages with the same name.
    pub group_index: usize,
}

impl PageType {
    fn fits(&self, selector: &PageSelector) -> bool {
        let side = if self.is_right { "right" } else { "left" };
        if selector.side.as_deref().is_some_and(|s| s != side)
            || (selector.is_blank && !self.is_blank)
            || (selector.is_first && self.index != 0)
            || selector.name.as_ref().is_some_and(|n| *n != self.name)
        {
            return false;
        }
        let Some((step, offset, group)) = &selector.index else { return true };
        if group.as_ref().is_some_and(|g| *g != self.name) {
            return false;
        }
        let index = if group.is_some() { self.group_index } else { self.index } as i64;
        let distance = index + 1 - offset;
        if *step == 0 { distance == 0 } else { distance * step.signum() >= 0 && distance % step == 0 }
    }
}

/// Boxes of an element besides its own: `before`, `@top-left` and so on.
type Pseudo = Option<Rc<str>>;

/// The styles of all elements and pages.
pub struct Styles {
    pub context: Rc<Context>,
    sheets: Vec<(Sheet, Origin)>,
    pub root: Id,
    elements: HashMap<(Id, Pseudo), Style>,
    pages: HashMap<(PageType, Pseudo), Style>,
    pub counters: counters::Styles,
    /// The names of anchors, in the order of the document.
    pub anchors: Vec<Rc<str>>,
}

/// Browsers' own style sheet for HTML.
const BROWSER: &str = include_str!("../../data/html5_ua.css");

pub fn link_types(dom: &Dom, id: Id) -> Vec<String> {
    let rel = dom.attribute(id, "rel").unwrap_or_default();
    rel.split([' ', '\t', '\n', '\x0c', '\r']).filter(|t| !t.is_empty()).map(|t| t.to_ascii_lowercase()).collect()
}

/// Where relative addresses start.
fn base_url(dom: &Dom, root: Id, outer: Option<String>) -> Option<String> {
    let element = dom.subtree(root).into_iter().find(|id| dom.element(*id).is_some_and(|e| &*e.name == "base"));
    let address = element.map_or("", |id| pyext::strip(dom.attribute(id, "href").unwrap_or_default()));
    match outer.filter(|b| !b.is_empty()) {
        outer if address.is_empty() => outer,
        Some(outer) => Some(crate::url::join(&outer, address)),
        None => Some(address.to_owned()),
    }
}

/// The style sheets in a document.
fn own_sheets(dom: &Dom, root: Id, base: Option<&str>, counters: &mut counters::Styles) -> Vec<Sheet> {
    let mut sheets = Vec::new();
    for id in dom.subtree(root) {
        let tag = dom.element(id).map_or("", |e| &*e.name);
        if !matches!(tag, "style" | "link") {
            continue;
        }
        let kind = dom.attribute(id, "type").unwrap_or("text/css");
        if pyext::strip(kind.split(';').next().unwrap_or_default()) != "text/css" {
            continue;
        }
        let media = pyext::strip(dom.attribute(id, "media").unwrap_or_default());
        let media: Vec<&str> =
            if media.is_empty() { vec!["all"] } else { media.split(',').map(pyext::strip).collect() };
        if !sheet::is_for_print(&media) {
            continue;
        }
        if dom.tag(id) == "style" {
            sheets.push(sheet::read(&dom.child_text(id), base, counters));
        } else if dom.tag(id) == "link" && dom.attribute(id, "href").is_some_and(|h| !h.is_empty()) {
            let types = link_types(dom, id);
            if !types.iter().any(|t| t == "stylesheet") || types.iter().any(|t| t == "alternate") {
                continue;
            }
            if let Some(url) = dom.url_attribute(id, "href", base, false) {
                sheets.extend(sheet::fetch(&url, true, counters));
            }
        }
    }
    sheets
}

impl Styles {
    /// `user` are style sheets from outside of the document.
    pub fn new(dom: Dom, base: Option<String>, user: &[&str]) -> Option<Styles> {
        let mut counters = counters::Styles::default();
        // Sheets from outside do not see the counters of the document.
        let user: Vec<Sheet> = user.iter().map(|css| sheet::read(css, None, &mut counters)).collect();
        let mut counters = counters::Styles::default();
        let root = dom.root()?;
        let base = base_url(&dom, root, base);
        let mut sheets = vec![(sheet::read(BROWSER, None, &mut counters), Origin::Browser)];
        let own = own_sheets(&dom, root, base.as_deref(), &mut counters);
        sheets.extend(own.into_iter().map(|sheet| (sheet, Origin::Author)));
        sheets.extend(user.into_iter().map(|sheet| (sheet, Origin::User)));
        let context = Rc::new(Context { dom, base, ratios: RefCell::default() });
        let mut styles = Styles {
            context: context.clone(),
            sheets,
            root,
            elements: HashMap::new(),
            pages: HashMap::new(),
            counters,
            anchors: Vec::new(),
        };
        styles.cascade(&context);
        Some(styles)
    }

    /// The `@font-face` rules of the document.
    pub fn fonts(&self) -> impl Iterator<Item = &FontFace> {
        self.sheets.iter().filter(|(_, origin)| *origin == Origin::Author).flat_map(|(sheet, _)| &sheet.fonts)
    }

    fn cascade(&mut self, context: &Rc<Context>) {
        let dom = &context.dom;
        let scope = Scope { dom, root: self.root, is_html: true };
        let mut pseudos: Vec<(Id, Rc<str>, Cascaded)> = Vec::new();
        for id in dom.subtree(self.root) {
            let mut own = Cascaded::default();
            if let Some(style) = dom.attribute(id, "style").filter(|s| !s.is_empty()) {
                let items = parse_block(&tokenize(style));
                own.add(&read_block(&items, context.base.as_deref()), Origin::Author, [1, 0, 0]);
            }
            let first_pseudo = pseudos.len();
            for (sheet, origin) in &self.sheets {
                for (selector, declarations) in sheet.matcher.find(scope, id) {
                    let cascaded = match &selector.pseudo {
                        None => &mut own,
                        Some(name) => {
                            let known = pseudos[first_pseudo..].iter().position(|(_, n, _)| n == name);
                            let at = known.map_or(pseudos.len(), |at| first_pseudo + at);
                            if known.is_none() {
                                pseudos.push((id, name.clone(), Cascaded::default()));
                            }
                            &mut pseudos[at].2
                        }
                    };
                    cascaded.add(declarations, *origin, selector.specificity);
                }
            }
            let parent = if id == self.root { None } else { dom.parent(id).and_then(|p| self.of(p, None)) };
            let style = self.make(own, parent, Some(id), false);
            self.elements.insert((id, None), style);
        }
        for (id, name, cascaded) in pseudos {
            let style = self.make(cascaded, self.of(id, None), Some(id), true);
            self.elements.insert((id, Some(name)), style);
        }
    }

    fn make(&mut self, cascaded: Cascaded, parent: Option<Style>, element: Option<Id>, is_pseudo: bool) -> Style {
        if let Some(parent) = &parent
            && cascaded.is_empty()
        {
            return Style::anonymous(parent);
        }
        let root = parent.as_ref().and_then(|_| self.of(self.root, None));
        let origins = Origins { cascaded: Rc::new(cascaded), element, is_pseudo, root };
        let style = Style::new(parent, Some(origins), self.context.clone());
        if let Some(anchor) = style.get(P::Anchor).as_word()
            && !anchor.is_empty()
        {
            self.anchors.push(anchor.into());
        }
        style
    }

    fn of(&self, id: Id, pseudo: Pseudo) -> Option<Style> {
        self.elements.get(&(id, pseudo)).cloned()
    }

    /// The style of an element, or of a box that belongs to it.
    pub fn style(&self, id: Id, pseudo: Option<&str>) -> Option<Style> {
        self.of(id, pseudo.map(Rc::from)).map(without_unused_edges)
    }

    /// The style of a page, or of a box in its margins.
    pub fn page_style(&mut self, page: &PageType, margin: Option<&str>) -> Option<Style> {
        if !self.pages.contains_key(&(page.clone(), None)) {
            self.add_page(page);
        }
        self.pages.get(&(page.clone(), margin.map(Rc::from))).cloned().map(without_unused_edges)
    }

    fn add_page(&mut self, page: &PageType) {
        let mut found: Vec<(Pseudo, Cascaded)> = vec![(None, Cascaded::default())];
        for (sheet, origin) in &self.sheets {
            for rule in sheet.pages.iter().filter(|rule| page.fits(&rule.selector)) {
                let at = found.iter().position(|(name, _)| *name == rule.margin).unwrap_or(found.len());
                if at == found.len() {
                    found.push((rule.margin.clone(), Cascaded::default()));
                }
                found[at].1.add(&rule.declarations, *origin, rule.selector.specificity);
            }
        }
        let mut page_style = self.of(self.root, None);
        for (name, cascaded) in found {
            let is_page = name.is_none();
            let style = self.make(cascaded, page_style.clone(), None, !is_page);
            if is_page {
                page_style = Some(style.clone());
            }
            self.pages.insert((page.clone(), name), style);
        }
    }
}

/// Tables with collapsed borders have no padding, parts of tables no margins.
fn without_unused_edges(style: Style) -> Style {
    let display = style.get(P::Display);
    if display.has("table") && style.is(P::BorderCollapse, "collapse") {
        for property in [P::PaddingTop, P::PaddingBottom, P::PaddingLeft, P::PaddingRight] {
            style.set(property, ZERO);
        }
    }
    if let [display] = display.items()
        && display.text().starts_with("table-")
        && !display.is("table-caption")
    {
        for property in [P::MarginTop, P::MarginBottom, P::MarginLeft, P::MarginRight] {
            style.set(property, Value::Dim(0.0, Unit::Px));
        }
    }
    style
}
