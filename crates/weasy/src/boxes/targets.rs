//! Content that refers to other places in the document: the counters and the
//! texts there, and page numbers.

use std::collections::HashMap;
use std::rc::Rc;

use super::{BoxRef, Counters};
use crate::css::style::Style;
use crate::css::value::Value;

/// Which content of a box to make again.
#[derive(Debug, Clone)]
pub enum Content {
    Children { style: Style, quote_depth: usize },
    StringSet { name: Rc<str>, list: Value },
    BookmarkLabel { list: Value },
}

impl Content {
    fn is_same_place(&self, other: &Content) -> bool {
        match (self, other) {
            (Content::Children { .. }, Content::Children { .. })
            | (Content::BookmarkLabel { .. }, Content::BookmarkLabel { .. }) => true,
            (Content::StringSet { name, .. }, Content::StringSet { name: other, .. }) => name == other,
            _ => false,
        }
    }

    pub fn is_children(&self) -> bool {
        matches!(self, Content::Children { .. })
    }
}

/// A box and the part of its content that depends on something else.
pub type Source = (BoxRef, Content);

fn is_same(a: &Source, b: &Source) -> bool {
    a.0 == b.0 && a.1.is_same_place(&b.1)
}

/// An anchor.
#[derive(Debug, Default)]
pub struct Target {
    /// The box, once it is there.
    pub target: Option<BoxRef>,
    /// What waits for the box.
    waiting: Vec<Source>,
    /// The page where it is, from 0.
    pub page: usize,
    /// The counters of the page where it is.
    pub page_counters: Rc<Counters>,
}

/// Content whose counters were missing: page numbers, most likely.
#[derive(Debug)]
pub struct Lookup {
    pub source: Source,
    pub missing: Vec<Rc<str>>,
    /// By the name of the anchor.
    pub missing_in_targets: HashMap<Rc<str>, Vec<Rc<str>>>,
    /// The page where it was last seen.
    pub page: Option<usize>,
    pub is_pending: bool,
    pub page_counters: Rc<Counters>,
}

#[derive(Debug, Default)]
pub struct Targets {
    pub anchors: HashMap<Rc<str>, Target>,
    /// The names of anchors in the order of the document.
    order: Vec<Rc<str>>,
    pub lookups: Vec<Lookup>,
    /// Whether the boxes are still being built.
    pub is_collecting: bool,
    has_waiting: bool,
}

/// The anchor in the first argument of `target-…()`.
pub fn anchor_name(token: &Value) -> Option<&str> {
    match token.at(0).text() {
        "string" => token.at(1).text().strip_prefix('#'),
        "url" if token.at(1).at(0).is("internal") => Some(token.at(1).at(1).text()),
        _ => None,
    }
}

impl Targets {
    pub fn new(anchors: &[Rc<str>]) -> Targets {
        let mut targets = Targets { is_collecting: true, ..Targets::default() };
        for name in anchors {
            if !targets.anchors.contains_key(name) {
                targets.anchors.insert(name.clone(), Target::default());
                targets.order.push(name.clone());
            }
        }
        targets
    }

    /// The target, if its box is there. If it comes later, the content will
    /// be made again.
    pub fn find(&mut self, token: &Value, source: &Source) -> Option<&Target> {
        let target = self.anchors.get_mut(anchor_name(token)?)?;
        if target.target.is_none() {
            self.has_waiting = true;
            if !target.waiting.iter().any(|w| is_same(w, source)) {
                target.waiting.push(source.clone());
            }
            return None;
        }
        Some(target)
    }

    pub fn store(&mut self, name: &str, counters: &Counters, target_box: &BoxRef) {
        if let Some(target) = self.anchors.get_mut(name)
            && target.target.is_none()
        {
            target.target = Some(target_box.clone());
            target_box.counters.borrow_mut().get_or_insert_with(|| Rc::new(counters.clone()));
        }
    }

    pub fn collect_missing(
        &mut self,
        source: &Source,
        missing: Vec<Rc<str>>,
        missing_in_targets: HashMap<Rc<str>, Vec<Rc<str>>>,
    ) {
        if !self.is_collecting || missing.is_empty() && missing_in_targets.is_empty() {
            return;
        }
        let parent = &source.0;
        if parent.missing_link.get() == 0 {
            parent.missing_link.set(parent.address());
        }
        if !self.lookups.iter().rev().any(|lookup| is_same(&lookup.source, source)) {
            self.lookups.push(Lookup {
                source: source.clone(),
                missing,
                missing_in_targets,
                page: None,
                is_pending: false,
                page_counters: Rc::default(),
            });
        }
    }

    /// Everything that waited for a target, now that all boxes are there.
    pub fn take_waiting(&mut self) -> Vec<Source> {
        if !std::mem::take(&mut self.has_waiting) {
            return Vec::new();
        }
        let mut waiting = Vec::new();
        for name in &self.order {
            waiting.extend(self.anchors.get_mut(name).map(|t| std::mem::take(&mut t.waiting)).unwrap_or_default());
        }
        waiting
    }
}
