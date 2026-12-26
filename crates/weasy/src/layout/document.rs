//! All pages of a document.

use std::rc::Rc;

use super::absolute::{absolute_box_layout, absolute_layout};
use super::background::layout_backgrounds;
use super::page::{Remake, Start, make_all_pages, margin_boxes};
use super::{Context, NextPage, Shared};
use crate::boxes::build::{Document, State};
use crate::boxes::targets::Content;
use crate::boxes::{BoxRef, Counters, REPLACED};
use crate::css::property::Property as P;

/// How often pages are laid out again for page numbers in their content.
const MAX_LOOPS: usize = 8;

fn first_page(root: &BoxRef) -> Start {
    let is_right = match root.get(P::BreakBefore).text() {
        "right" => true,
        "left" => false,
        "verso" => !root.is_ltr(),
        _ => root.is_ltr(),
    };
    let pages: Rc<str> = "pages".into();
    Start {
        resume_at: None,
        next_page: NextPage::any(Some(root.page_values().0)),
        is_right,
        state: State {
            quote_depth: 0,
            counters: Counters::from([(pages.clone(), vec![0])]),
            scopes: vec![vec![pages]],
        },
        remake: Remake::default(),
    }
}

/// Fixed boxes of other pages, which show on this one as well.
fn fixed_boxes(context: &Context, pages: &[BoxRef], containing: &BoxRef) -> Vec<BoxRef> {
    let mut found = Vec::new();
    for page in pages {
        for fixed in page.fixed_boxes.borrow().iter() {
            // The layout of images does not copy them.
            let fixed = if fixed.is_a(REPLACED) { fixed.copy() } else { fixed.clone() };
            let mut waiting: Shared<BoxRef> = Shared::default();
            let (new, _) = absolute_box_layout(context, &fixed, containing, &waiting, f64::NEG_INFINITY, None);
            found.push(new);
            while !waiting.borrow().is_empty() {
                let next: Shared<BoxRef> = Shared::default();
                for placeholder in waiting.borrow().iter() {
                    absolute_layout(context, placeholder, containing, &next, f64::NEG_INFINITY, None);
                }
                waiting = next;
            }
        }
    }
    found
}

/// The strings and the bookmarks on the pages, now that all numbers are
/// known.
fn collect_labels(context: &Context, pages: &[BoxRef]) {
    let document = context.document;
    let mut seen: [Vec<Option<crate::dom::Id>>; 3] = Default::default();
    for (index, page) in pages.iter().enumerate() {
        let counters = context.starts.borrow()[index + 1].state.counters.clone();
        for child in page.descendants(false) {
            let has_label = || child.bookmark_label.borrow().as_ref().is_some_and(|label| !label.is_empty());
            if has_label() {
                // Elements on more than one page only have one bookmark.
                let seen = &mut seen[if child.tag.ends_with("::before") {
                    0
                } else if child.tag.ends_with("::after") {
                    1
                } else {
                    2
                }];
                if seen.contains(&child.element) {
                    *child.bookmark_label.borrow_mut() = Some("".into());
                } else {
                    seen.push(child.element);
                }
            }
            if child.missing_link.get() != 0 {
                let sources: Vec<_> = {
                    let targets = document.targets.borrow();
                    let sources = targets.lookups.iter().map(|lookup| &lookup.source);
                    let own = |source: &&(BoxRef, Content)| {
                        source.0.address() == child.missing_link.get() && !source.1.is_children()
                    };
                    sources.filter(own).cloned().collect()
                };
                for source in sources {
                    let is_label = matches!(source.1, Content::BookmarkLabel { .. });
                    if is_label && !has_label() {
                        continue;
                    }
                    document.make_again(&source, Some(&counters));
                    if is_label {
                        let label = source.0.bookmark_label.borrow().clone();
                        *child.bookmark_label.borrow_mut() = label;
                    }
                }
            }
            if let Some(sets) = &*child.string_set.borrow() {
                let mut strings = context.strings.borrow_mut();
                for (name, text) in sets.borrow().iter() {
                    let pages = strings.entry(name.clone()).or_default();
                    pages.entry(index + 1).or_default().push(text.clone());
                }
            }
        }
    }
}

/// Lays out the box of the root element on pages.
pub fn layout_document(document: &Document, root: &BoxRef, footnotes: &[BoxRef]) -> Vec<BoxRef> {
    let context = &Context::new(document, footnotes.to_vec());
    context.starts.borrow_mut().push(first_page(root));
    let mut pages: Vec<BoxRef> = Vec::new();
    for round in 0..MAX_LOOPS {
        if round > 0 {
            *context.footnotes.borrow_mut() = footnotes.to_vec();
        }
        let old_count = pages.len();
        pages = make_all_pages(context, root, &pages);
        let (mut is_changed, mut wants_pages) = (false, false);
        for start in context.starts.borrow_mut().iter_mut() {
            start.state.counters.insert("pages".into(), vec![pages.len() as i64]);
            is_changed |= start.remake.is_content_changed;
            wants_pages |= start.remake.wants_pages;
        }
        if !is_changed && !(wants_pages && old_count != pages.len()) {
            break;
        }
    }
    collect_labels(context, &pages);
    for (index, page) in pages.iter().enumerate() {
        let children = page.children();
        let [root, area] = &children[..] else { continue };
        let mut on_page = fixed_boxes(context, &pages[..index], page);
        on_page.extend(root.children().iter().cloned());
        on_page.extend(fixed_boxes(context, &pages[index + 1..], page));
        root.set_children(on_page);
        context.current_page.set(index + 1);
        let state = context.starts.borrow()[index + 1].state.clone();
        let mut children = vec![root.clone()];
        if area.has_children() {
            children.push(area.clone());
        }
        page.set_children(children.clone());
        children.extend(margin_boxes(context, page, &state));
        page.set_children(children);
        layout_backgrounds(document, page);
    }
    pages
}

impl Document {
    /// Lays out the whole document. This needs a large stack for boxes in
    /// boxes.
    pub fn layout(&self) -> Vec<BoxRef> {
        let Some((root, footnotes)) = self.build() else { return Vec::new() };
        layout_document(self, &root, &footnotes)
    }
}
