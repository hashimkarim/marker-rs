//! Documents as trees of elements and texts.

use std::borrow::Cow;
use std::cell::{Ref, RefCell};

use html5ever::interface::{ElementFlags, NodeOrText, QuirksMode, TreeSink};
use html5ever::tendril::{StrTendril, TendrilSink};
use html5ever::{Attribute, ExpandedName, ParseOpts, QualName, parse_document};

pub const SVG: &str = "http://www.w3.org/2000/svg";
const HTML: &str = "http://www.w3.org/1999/xhtml";

pub type Id = usize;

#[derive(Debug, Clone)]
pub struct Element {
    /// Empty for HTML.
    pub namespace: Box<str>,
    pub name: Box<str>,
    /// Names with a namespace are written `{namespace}name`.
    pub attributes: Vec<(Box<str>, String)>,
}

#[derive(Debug, Clone)]
pub enum Kind {
    Document,
    Element(Element),
    Text(String),
    Comment,
}

#[derive(Debug, Clone)]
pub struct Node {
    pub kind: Kind,
    pub parent: Option<Id>,
    pub children: Vec<Id>,
}

/// The first node is the document.
#[derive(Debug, Clone)]
pub struct Dom {
    nodes: Vec<Node>,
}

impl Default for Dom {
    fn default() -> Dom {
        Dom { nodes: vec![Node { kind: Kind::Document, parent: None, children: Vec::new() }] }
    }
}

impl Dom {
    /// An XML document. The root is the first child of the document.
    pub fn from_xml(root: &xml::Element) -> Dom {
        let mut dom = Dom::default();
        dom.add_xml(0, root);
        dom
    }

    fn add_xml(&mut self, parent: Id, element: &xml::Element) {
        let attributes = element.attrs.iter().map(|attribute| {
            let name = match &attribute.ns {
                Some(namespace) => format!("{{{namespace}}}{}", attribute.name).into(),
                None => (&*attribute.name).into(),
            };
            (name, attribute.value.clone())
        });
        let id = self.add(
            parent,
            Kind::Element(Element {
                namespace: element.ns.as_deref().unwrap_or_default().into(),
                name: (&*element.name).into(),
                attributes: attributes.collect(),
            }),
        );
        for node in &element.children {
            match node {
                xml::Node::Element(child) => self.add_xml(id, child),
                xml::Node::Text(text) | xml::Node::CData(text) => {
                    self.add(id, Kind::Text(text.clone()));
                }
                xml::Node::Other => {}
            }
        }
    }

    /// A document with a copy of an element and what is in it.
    pub fn part(&self, id: Id) -> Dom {
        let mut dom = Dom::default();
        dom.copy_from(self, id, 0);
        dom
    }

    fn copy_from(&mut self, other: &Dom, id: Id, parent: Id) {
        let new = self.add(parent, other.nodes[id].kind.clone());
        for child in &other.nodes[id].children {
            self.copy_from(other, *child, new);
        }
    }

    pub fn parse_html(html: &str) -> Dom {
        let builder = Builder { dom: RefCell::default(), names: RefCell::default() };
        parse_document(builder, ParseOpts::default()).one(html)
    }

    pub fn add(&mut self, parent: Id, kind: Kind) -> Id {
        let id = self.new_node(kind);
        self.append(parent, id);
        id
    }

    fn new_node(&mut self, kind: Kind) -> Id {
        self.nodes.push(Node { kind, parent: None, children: Vec::new() });
        self.nodes.len() - 1
    }

    fn append(&mut self, parent: Id, child: Id) {
        self.nodes[child].parent = Some(parent);
        self.nodes[parent].children.push(child);
    }

    fn detach(&mut self, id: Id) {
        if let Some(parent) = self.nodes[id].parent.take() {
            self.nodes[parent].children.retain(|c| *c != id);
        }
    }

    /// Adds a node that nothing contains.
    pub fn add_detached(&mut self, kind: Kind) -> Id {
        self.new_node(kind)
    }

    pub fn set_children(&mut self, parent: Id, children: Vec<Id>) {
        for child in &children {
            self.nodes[*child].parent = Some(parent);
        }
        self.nodes[parent].children = children;
    }

    pub fn rename(&mut self, id: Id, name: &str) {
        if let Kind::Element(element) = &mut self.nodes[id].kind {
            element.name = name.into();
        }
    }

    /// How many nodes there are, with the document.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.len() == 1
    }

    pub fn node(&self, id: Id) -> &Node {
        &self.nodes[id]
    }

    pub fn children(&self, id: Id) -> &[Id] {
        &self.nodes[id].children
    }

    /// The parent, unless it is the document.
    pub fn parent(&self, id: Id) -> Option<Id> {
        self.nodes[id].parent.filter(|p| *p != 0)
    }

    /// The element that all others are in.
    pub fn root(&self) -> Option<Id> {
        self.elements(0).next()
    }

    pub fn element(&self, id: Id) -> Option<&Element> {
        if let Kind::Element(element) = &self.nodes[id].kind { Some(element) } else { None }
    }

    pub fn elements(&self, id: Id) -> impl Iterator<Item = Id> + '_ {
        self.nodes[id].children.iter().copied().filter(|c| self.element(*c).is_some())
    }

    /// The name of an element of HTML, or nothing.
    pub fn tag(&self, id: Id) -> &str {
        self.element(id).filter(|e| e.namespace.is_empty()).map_or("", |e| &e.name)
    }

    pub fn is_svg(&self, id: Id, name: &str) -> bool {
        self.element(id).is_some_and(|e| &*e.namespace == SVG && &*e.name == name)
    }

    pub fn attribute(&self, id: Id, name: &str) -> Option<&str> {
        self.element(id)?.attributes.iter().find(|(n, _)| &**n == name).map(|(_, v)| v.as_str())
    }

    /// An element and what is in it, in the order of the document.
    pub fn subtree(&self, id: Id) -> Vec<Id> {
        let mut all = Vec::new();
        let mut stack = vec![id];
        while let Some(id) = stack.pop() {
            if self.element(id).is_some() {
                all.push(id);
            }
            stack.extend(self.nodes[id].children.iter().rev());
        }
        all
    }

    /// The text directly in an element.
    pub fn child_text(&self, id: Id) -> String {
        let texts = self.nodes[id].children.iter().filter_map(|c| match &self.nodes[*c].kind {
            Kind::Text(text) => Some(text.as_str()),
            _ => None,
        });
        texts.collect()
    }

    /// The address in an attribute.
    pub fn url_attribute(&self, id: Id, name: &str, base: Option<&str>, allows_relative: bool) -> Option<String> {
        let value = pyext::strip(self.attribute(id, name)?);
        if value.is_empty() {
            return None;
        }
        crate::css::parse::absolute_url(base, value).or_else(|| allows_relative.then(|| crate::url::iri_to_uri(value)))
    }
}

struct Builder {
    dom: RefCell<Dom>,
    /// The names of elements, by node.
    names: RefCell<Vec<Option<QualName>>>,
}

impl Builder {
    fn add_text(&self, parent: Id, before: Option<Id>, text: &str) {
        let mut dom = self.dom.borrow_mut();
        let at = match before {
            Some(before) => dom.nodes[parent].children.iter().position(|c| *c == before).unwrap_or(0),
            None => dom.nodes[parent].children.len(),
        };
        if at > 0 {
            let previous = dom.nodes[parent].children[at - 1];
            if let Kind::Text(existing) = &mut dom.nodes[previous].kind {
                existing.push_str(text);
                return;
            }
        }
        let id = dom.new_node(Kind::Text(text.to_owned()));
        dom.nodes[id].parent = Some(parent);
        dom.nodes[parent].children.insert(at, id);
    }
}

impl TreeSink for Builder {
    type Handle = Id;
    type Output = Dom;
    type ElemName<'a> = Ref<'a, QualName>;

    fn finish(self) -> Dom {
        self.dom.into_inner()
    }

    fn parse_error(&self, _: Cow<'static, str>) {}

    fn get_document(&self) -> Id {
        0
    }

    fn elem_name<'a>(&'a self, target: &'a Id) -> Ref<'a, QualName> {
        Ref::map(self.names.borrow(), |names| match names.get(*target) {
            Some(Some(name)) => name,
            _ => unreachable!("only elements have names"),
        })
    }

    fn create_element(&self, name: QualName, attributes: Vec<Attribute>, _: ElementFlags) -> Id {
        let element = Element {
            namespace: if &*name.ns == HTML { "".into() } else { (*name.ns).into() },
            name: (*name.local).into(),
            attributes: attributes.into_iter().map(attribute).collect(),
        };
        let id = self.dom.borrow_mut().new_node(Kind::Element(element));
        let mut names = self.names.borrow_mut();
        names.resize(id + 1, None);
        names[id] = Some(name);
        id
    }

    fn create_comment(&self, _: StrTendril) -> Id {
        self.dom.borrow_mut().new_node(Kind::Comment)
    }

    fn create_pi(&self, _: StrTendril, _: StrTendril) -> Id {
        self.dom.borrow_mut().new_node(Kind::Comment)
    }

    fn append(&self, parent: &Id, child: NodeOrText<Id>) {
        match child {
            NodeOrText::AppendNode(child) => {
                let mut dom = self.dom.borrow_mut();
                dom.detach(child);
                dom.append(*parent, child);
            }
            NodeOrText::AppendText(text) => self.add_text(*parent, None, &text),
        }
    }

    fn append_based_on_parent_node(&self, element: &Id, previous: &Id, child: NodeOrText<Id>) {
        if self.dom.borrow().nodes[*element].parent.is_some() {
            self.append_before_sibling(element, child);
        } else {
            self.append(previous, child);
        }
    }

    fn append_doctype_to_document(&self, _: StrTendril, _: StrTendril, _: StrTendril) {}

    fn get_template_contents(&self, target: &Id) -> Id {
        *target
    }

    fn same_node(&self, a: &Id, b: &Id) -> bool {
        a == b
    }

    fn set_quirks_mode(&self, _: QuirksMode) {}

    fn append_before_sibling(&self, sibling: &Id, child: NodeOrText<Id>) {
        let Some(parent) = self.dom.borrow().nodes[*sibling].parent else { return };
        match child {
            NodeOrText::AppendNode(child) => {
                let mut dom = self.dom.borrow_mut();
                dom.detach(child);
                let children = &dom.nodes[parent].children;
                let at = children.iter().position(|c| c == sibling).unwrap_or(children.len());
                dom.nodes[parent].children.insert(at, child);
                dom.nodes[child].parent = Some(parent);
            }
            NodeOrText::AppendText(text) => self.add_text(parent, Some(*sibling), &text),
        }
    }

    fn add_attrs_if_missing(&self, target: &Id, attributes: Vec<Attribute>) {
        let mut dom = self.dom.borrow_mut();
        let Kind::Element(element) = &mut dom.nodes[*target].kind else { return };
        for (name, value) in attributes.into_iter().map(attribute) {
            if !element.attributes.iter().any(|(n, _)| *n == name) {
                element.attributes.push((name, value));
            }
        }
    }

    fn remove_from_parent(&self, target: &Id) {
        self.dom.borrow_mut().detach(*target);
    }

    fn reparent_children(&self, node: &Id, new_parent: &Id) {
        let mut dom = self.dom.borrow_mut();
        for child in std::mem::take(&mut dom.nodes[*node].children) {
            dom.append(*new_parent, child);
        }
    }

    fn is_mathml_annotation_xml_integration_point(&self, _: &Id) -> bool {
        false
    }
}

fn attribute(attribute: Attribute) -> (Box<str>, String) {
    let ExpandedName { ns, local } = attribute.name.expanded();
    let name = if ns.is_empty() { (**local).into() } else { format!("{{{}}}{}", &**ns, &**local).into() };
    (name, attribute.value.into())
}
