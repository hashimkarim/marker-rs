//! Elements of SVG files with their attributes after styles are applied.
//!
//! WeasyPrint makes a new node each time that it looks at an element, and
//! changes elements while it draws. Some results depend on that, so this does
//! the same.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use pyext::strip;

use super::bounds::Bounds;
use super::css::{Sheets, split_declarations};
use super::utils::{normalize, number, stop};
use super::{Outcome, is_text};
use crate::css::select::Scope;
use crate::css::token::tokenize;
use crate::dom::{Dom, Element, Id, Kind, SVG};

pub const XLINK_HREF: &str = "{http://www.w3.org/1999/xlink}href";
const XML_SPACE: &str = "{http://www.w3.org/XML/1998/namespace}space";

const NOT_INHERITED: [&str; 22] = [
    "clip",
    "clip-path",
    "filter",
    "height",
    "id",
    "mask",
    "opacity",
    "overflow",
    "rotate",
    "stop-color",
    "stop-opacity",
    "style",
    "transform",
    "transform-origin",
    "viewBox",
    "width",
    "x",
    "y",
    "dx",
    "dy",
    XLINK_HREF,
    "href",
];

/// The elements of a file.
pub struct Tree {
    pub dom: RefCell<Dom>,
    parts: RefCell<Vec<Part>>,
}

/// What the document does not know about an element.
#[derive(Clone, Default)]
struct Part {
    /// The text before the first child.
    text: Option<Rc<str>>,
    /// The text after the element.
    tail: Option<Rc<str>>,
    children: Rc<[Id]>,
    /// The element that the text after this one was made into.
    anonymous: Option<Id>,
}

impl Tree {
    pub fn new(dom: Dom) -> Tree {
        let mut parts = vec![Part::default(); dom.len()];
        for id in 0..dom.len() {
            parts[id].children = dom.elements(id).collect();
            // Text after a comment is not found.
            let mut last = Some((id, true));
            for child in dom.children(id) {
                match (&dom.node(*child).kind, last) {
                    (Kind::Text(text), Some((owner, is_text))) => {
                        let part = &mut parts[owner];
                        let target = if is_text { &mut part.text } else { &mut part.tail };
                        let before = target.take();
                        *target = Some(before.map_or_else(|| text.as_str().into(), |b| format!("{b}{text}").into()));
                    }
                    (Kind::Element(_), _) => last = Some((*child, false)),
                    (Kind::Comment, _) => last = None,
                    _ => {}
                }
            }
        }
        Tree { dom: RefCell::new(dom), parts: RefCell::new(parts) }
    }

    pub fn text(&self, id: Id) -> Option<Rc<str>> {
        self.parts.borrow()[id].text.clone()
    }

    fn set_text(&self, id: Id, text: &str) {
        self.parts.borrow_mut()[id].text = Some(text.into());
    }

    fn add_anonymous(&self, text: &str) -> Id {
        let id = self.dom.borrow_mut().add_detached(Kind::Element(Element {
            namespace: SVG.into(),
            name: "tspan".into(),
            attributes: Vec::new(),
        }));
        self.parts.borrow_mut().push(Part { text: Some(text.into()), ..Part::default() });
        id
    }
}

/// An element where it was found.
pub struct Wrapper {
    pub tree: Rc<Tree>,
    pub id: Id,
    /// Where the way to the element started.
    root: Id,
    /// The children, if they are not those in the file.
    listed: RefCell<Option<Rc<[Id]>>>,
}

type Attributes = Vec<(Rc<str>, Rc<str>)>;

pub struct Node {
    pub wrapper: Rc<Wrapper>,
    sheets: Rc<Sheets>,
    attributes: RefCell<Attributes>,
    /// Points, and the angles between them.
    pub vertices: RefCell<Vec<Option<(f64, f64)>>>,
    pub bounds: Cell<Option<Bounds>>,
    pub text_bounds: Cell<Option<Bounds>>,
    children: RefCell<Option<Rc<Children>>>,
}

/// The children of a node that are left. Nodes with borrowed children share
/// them, so everything is only found once.
pub enum Children {
    Of { parent: Rc<Node>, ids: RefCell<Option<Rc<[Id]>>>, at: Cell<usize> },
    One(RefCell<Option<Rc<Node>>>),
}

impl Children {
    pub fn next(&self) -> Outcome<Option<Rc<Node>>> {
        match self {
            Children::One(node) => Ok(node.take()),
            Children::Of { parent, ids, at } => {
                let ids = ids.borrow_mut().get_or_insert_with(|| parent.wrapper.children()).clone();
                let Some(id) = ids.get(at.get()) else { return Ok(None) };
                at.set(at.get() + 1);
                let wrapper = &parent.wrapper;
                let child = Node::new(
                    Rc::new(Wrapper {
                        tree: wrapper.tree.clone(),
                        id: *id,
                        root: wrapper.root,
                        listed: RefCell::default(),
                    }),
                    parent.sheets.clone(),
                );
                parent.cascade(&child)?;
                Ok(Some(child))
            }
        }
    }

    pub fn all(&self) -> Outcome<Vec<Rc<Node>>> {
        let mut nodes = Vec::new();
        while let Some(node) = self.next()? {
            nodes.push(node);
        }
        Ok(nodes)
    }
}

impl Wrapper {
    fn children(&self) -> Rc<[Id]> {
        self.listed.borrow().clone().unwrap_or_else(|| self.tree.parts.borrow()[self.id].children.clone())
    }
}

fn process_space(text: Option<&str>, preserves: bool) -> String {
    let text = text.unwrap_or_default();
    if preserves {
        return text.replace(['\n', '\r', '\t'], " ");
    }
    let mut out = String::with_capacity(text.len());
    for c in text.chars().filter(|c| !matches!(c, '\n' | '\r')) {
        let c = if c == '\t' { ' ' } else { c };
        if c != ' ' || !out.ends_with(' ') {
            out.push(c);
        }
    }
    out
}

impl Node {
    pub fn root(tree: Rc<Tree>, root: Id, sheets: Rc<Sheets>) -> Rc<Node> {
        Node::new(Rc::new(Wrapper { tree, id: root, root, listed: RefCell::default() }), sheets)
    }

    fn new(wrapper: Rc<Wrapper>, sheets: Rc<Sheets>) -> Rc<Node> {
        let attributes = {
            let dom = wrapper.tree.dom.borrow();
            let element = dom.element(wrapper.id);
            element.map_or_else(Vec::new, |e| {
                e.attributes.iter().map(|(name, value)| ((&**name).into(), value.as_str().into())).collect()
            })
        };
        Rc::new(Node {
            wrapper,
            sheets,
            attributes: RefCell::new(attributes),
            vertices: RefCell::default(),
            bounds: Cell::default(),
            text_bounds: Cell::default(),
            children: RefCell::default(),
        })
    }

    /// The same element as it is without what it inherits.
    pub fn copy(&self) -> Rc<Node> {
        Node::new(self.wrapper.clone(), self.sheets.clone())
    }

    pub fn get(&self, name: &str) -> Option<Rc<str>> {
        self.attributes.borrow().iter().find(|(n, _)| &**n == name).map(|(_, value)| value.clone())
    }

    pub fn has(&self, name: &str) -> bool {
        self.attributes.borrow().iter().any(|(n, _)| &**n == name)
    }

    pub fn is(&self, name: &str, value: &str) -> bool {
        self.get(name).as_deref() == Some(value)
    }

    pub fn set(&self, name: &str, value: impl Into<Rc<str>>) {
        let mut attributes = self.attributes.borrow_mut();
        match attributes.iter_mut().find(|(n, _)| &**n == name) {
            Some((_, old)) => *old = value.into(),
            None => attributes.push((name.into(), value.into())),
        }
    }

    pub fn set_number(&self, name: &str, value: f64) {
        self.set(name, pyext::float_repr(value));
    }

    pub fn remove(&self, name: &str) -> Option<Rc<str>> {
        let mut attributes = self.attributes.borrow_mut();
        let at = attributes.iter().position(|(n, _)| &**n == name)?;
        Some(attributes.remove(at).1)
    }

    /// Takes the attributes that this node does not have from another one.
    pub fn complete(&self, other: &Node) {
        for (name, value) in other.attributes.borrow().iter() {
            if !self.has(name) {
                self.set(name, value.clone());
            }
        }
    }

    pub fn tag(&self) -> Box<str> {
        self.wrapper.tree.dom.borrow().element(self.wrapper.id).map_or_else(Box::default, |e| e.name.clone())
    }

    /// Changes the element itself, for all nodes that are made for it.
    pub fn set_tag(&self, tag: &str) {
        self.wrapper.tree.dom.borrow_mut().rename(self.wrapper.id, tag);
    }

    pub fn text(&self) -> Rc<str> {
        self.wrapper.tree.text(self.wrapper.id).unwrap_or_default()
    }

    pub fn is_displayed(&self) -> bool {
        !self.is("display", "none")
    }

    pub fn is_visible(&self) -> bool {
        self.is_displayed() && !self.is("visibility", "hidden")
    }

    /// Gives a child what it inherits and what styles say about it.
    pub fn cascade(&self, child: &Node) -> Outcome<()> {
        let inherited = self.attributes.borrow().clone();
        for (name, value) in inherited {
            if !NOT_INHERITED.contains(&&*name) && !child.has(&name) {
                child.set(&name, value);
            }
        }
        let own = child.get("style").filter(|style| !style.is_empty());
        let (own_normal, own_important) = own.map(|style| split_declarations(&tokenize(&style))).unwrap_or_default();
        {
            let dom = child.wrapper.tree.dom.borrow();
            let scope = Scope { dom: &dom, root: child.wrapper.root, is_html: false };
            let apply = |(name, value): &(Rc<str>, Rc<str>)| child.set(name, value.clone());
            let rules = |important: bool| {
                let matcher = if important { &self.sheets.important } else { &self.sheets.normal };
                matcher.find(scope, child.wrapper.id).into_iter().for_each(|(_, list)| list.iter().for_each(apply));
            };
            rules(false);
            own_normal.iter().for_each(apply);
            rules(true);
            own_important.iter().for_each(apply);
        }
        for name in ["fill", "flood-color", "lighting-color", "stop-color", "stroke"] {
            if child.is(name, "currentColor") {
                child.set(name, child.get("color").unwrap_or_else(|| "black".into()));
            }
        }
        let names: Vec<_> =
            child.attributes.borrow().iter().filter(|(_, v)| &**v == "inherit").map(|(n, _)| n.clone()).collect();
        for name in names {
            match self.get(&name) {
                Some(value) => child.set(&name, value),
                None => drop(child.remove(&name)),
            }
        }
        if matches!(&*child.tag(), "text" | "textPath" | "a") {
            let children = child.text_children(true, true)?;
            child.wrapper.tree.dom.borrow_mut().set_children(child.wrapper.id, children.clone());
            *child.wrapper.listed.borrow_mut() = Some(children.into());
        }
        Ok(())
    }

    /// Cleans the spaces in texts and makes elements of the texts between
    /// the children.
    fn text_children(&self, mut has_space: bool, is_root: bool) -> Outcome<Vec<Id>> {
        let tree = &self.wrapper.tree;
        let preserves = self.is(XML_SPACE, "preserve");
        let mut text = process_space(tree.text(self.wrapper.id).as_deref(), preserves);
        if has_space && !preserves {
            text.drain(..text.len() - text.trim_start_matches(' ').len());
        }
        let rotations = self.get("rotate").map(|r| normalize(&r)).unwrap_or_default();
        let rotations = rotations.split(' ').filter(|r| !r.is_empty()).map(number).collect::<Outcome<Vec<_>>>()?;
        if let Some(last) = rotations.last() {
            // Only the letters outside of children are turned.
            let count = text.chars().count();
            let own: Vec<String> = (0..count).map(|i| pyext::float_repr(*rotations.get(i).unwrap_or(last))).collect();
            self.set("rotate", own.join(" "));
        }
        if !text.is_empty() {
            has_space = text.ends_with(' ');
        }
        tree.set_text(self.wrapper.id, &text);

        let is_first_time = self.wrapper.listed.borrow().is_none();
        let ids = self.wrapper.children();
        let mut children = Vec::new();
        for (i, id) in ids.iter().enumerate() {
            let child = Node::new(
                Rc::new(Wrapper { tree: tree.clone(), id: *id, root: self.wrapper.root, listed: RefCell::default() }),
                self.sheets.clone(),
            );
            if &*child.tag() == "tref" {
                return stop("'xml.etree.ElementTree.Element' object has no attribute 'flatten'");
            }
            let child_preserves = child.is(XML_SPACE, "preserve");
            tree.set_text(*id, &process_space(tree.text(*id).as_deref(), child_preserves));
            child.text_children(has_space, false)?;
            has_space = child.text().ends_with(' ');
            if !is_root {
                // Texts between the children of children get lost.
                continue;
            }
            children.push(*id);
            let (tail, anonymous) = {
                let part = &tree.parts.borrow()[*id];
                (process_space(part.tail.as_deref(), preserves), part.anonymous)
            };
            let mut tail = tail.as_str();
            if i == ids.len() - 1 && !preserves {
                tail = tail.trim_end_matches(' ');
            }
            if tail.is_empty() {
                continue;
            }
            if has_space && !preserves {
                tail = tail.trim_start_matches(' ');
            }
            if !tail.is_empty() {
                has_space = tail.ends_with(' ');
            }
            children.push(match anonymous.filter(|_| is_first_time) {
                Some(id) => {
                    tree.set_text(id, tail);
                    id
                }
                None => {
                    let new = tree.add_anonymous(tail);
                    tree.parts.borrow_mut()[*id].anonymous.get_or_insert(new);
                    new
                }
            });
        }
        if is_root && children.is_empty() && !preserves {
            let text = tree.text(self.wrapper.id).unwrap_or_default();
            tree.set_text(self.wrapper.id, text.trim_end_matches(' '));
        }
        Ok(children)
    }

    /// The children, with their styles.
    pub fn children(self: &Rc<Node>) -> Rc<Children> {
        if let Some(children) = &*self.children.borrow() {
            return children.clone();
        }
        Rc::new(Children::Of { parent: self.clone(), ids: RefCell::default(), at: Cell::new(0) })
    }

    pub fn set_children(&self, children: Rc<Children>) {
        *self.children.borrow_mut() = Some(children);
    }

    pub fn find(self: &Rc<Node>, id: &str) -> Outcome<Option<Rc<Node>>> {
        let children = self.children();
        while let Some(child) = children.next()? {
            if child.is("id", id) {
                return Ok(Some(child));
            }
            if let Some(found) = child.find(id)? {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    pub fn view_box(&self) -> Outcome<Option<Vec<f64>>> {
        let Some(text) = self.get("viewBox") else { return Ok(None) };
        let values = pyext::split_ws(&normalize(&text)).map(number).collect::<Outcome<Vec<_>>>()?;
        Ok(Some(values).filter(|values| !values.is_empty()))
    }

    pub fn href(&self, base: Option<&str>) -> Option<String> {
        [XLINK_HREF, "href"].into_iter().find_map(|name| {
            let value = self.get(name)?;
            let value = strip(&value);
            if value.is_empty() {
                return None;
            }
            let absolute = crate::css::parse::absolute_url(base, value);
            Some(absolute.unwrap_or_else(|| crate::url::iri_to_uri(value)))
        })
    }

    pub fn is_text(&self) -> bool {
        is_text(&self.tag())
    }
}
