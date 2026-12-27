//! Boxes for the elements of a document, and the anonymous boxes that make
//! them a tree that can be laid out.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use super::targets::{Content, Source, Targets, anchor_name};
use super::whitespace::{process_text_transform, process_whitespace};
use super::*;
use crate::css::style::Styles;
use crate::css::value::{Unit, ZERO, list, tagged, word};
use crate::dom::{Dom, Kind as Node};
use crate::images::Images;
use crate::text::{Fonts, quotes};

/// Everything about a document that does not change with its pages.
pub struct Document {
    pub styles: RefCell<Styles>,
    pub images: Images,
    pub targets: RefCell<Targets>,
    pub fonts: Fonts,
}

/// What only pages know, for the boxes in their margins.
pub trait PageContent {
    fn string(&self, name: &str, keyword: &str) -> Option<String>;
    fn element(&self, name: &str, keyword: &str) -> Option<BoxRef>;
}

/// How deep boxes may be in each other. WeasyPrint calls itself at least once
/// for each level, and Python allows 1000 calls, so it fails before that.
const MAX_DEPTH: usize = 1000;

/// Counters and quotes on the way through the document.
#[derive(Debug, Clone, PartialEq)]
pub struct State {
    pub quote_depth: usize,
    pub counters: Counters,
    /// Which counters started at each depth.
    pub scopes: Vec<Vec<Rc<str>>>,
}

impl State {
    pub fn update(&mut self, style: &Style) {
        let State { counters, scopes, .. } = self;
        let mut none = Vec::new();
        let siblings = scopes.last_mut().unwrap_or(&mut none);
        let pairs = |property: P| style.get(property);
        for reset in pairs(P::CounterReset).items() {
            let name: Rc<str> = reset.at(0).text().into();
            let values = counters.entry(name.clone()).or_default();
            if siblings.contains(&name) {
                values.pop();
            } else {
                siblings.push(name);
            }
            values.push(reset.at(1).as_int().unwrap_or(0));
        }
        let mut change = |change: &Value, is_set: bool| {
            let name: Rc<str> = change.at(0).text().into();
            let values = counters.entry(name.clone()).or_default();
            if values.is_empty() {
                siblings.push(name);
                values.push(0);
            }
            if let Some(last) = values.last_mut() {
                let value = change.at(1).as_int().unwrap_or(0);
                *last = if is_set { value } else { last.saturating_add(value) };
            }
        };
        for set in pairs(P::CounterSet).items() {
            change(set, true);
        }
        let increment = pairs(P::CounterIncrement);
        if !increment.is("auto") {
            increment.items().iter().for_each(|i| change(i, false));
        } else if style.get(P::Display).has("list-item") {
            change(&list([word("list-item"), Value::Int(1)]), false);
        }
    }

    fn leave_scope(&mut self) {
        for name in self.scopes.pop().unwrap_or_default() {
            if let Some(values) = self.counters.get_mut(&name) {
                values.pop();
                if values.is_empty() {
                    self.counters.remove(&name);
                }
            }
        }
    }
}

fn kind_of(display: &Value) -> Kind {
    match (display.at(0).text(), display.at(1).text()) {
        ("inline", "flow") => Kind::Inline,
        ("inline", "flow-root") => Kind::InlineBlock,
        ("block", "table") => Kind::Table,
        ("inline", "table") => Kind::InlineTable,
        ("block", "flex") => Kind::Flex,
        ("inline", "flex") => Kind::InlineFlex,
        ("block", "grid") => Kind::Grid,
        ("inline", "grid") => Kind::InlineGrid,
        ("table-row", _) => Kind::Row,
        ("table-row-group" | "table-header-group" | "table-footer-group", _) => Kind::RowGroup,
        ("table-column", _) => Kind::Column,
        ("table-column-group", _) => Kind::ColumnGroup,
        ("table-cell", _) => Kind::Cell,
        ("table-caption", _) => Kind::Caption,
        _ => Kind::Block,
    }
}

fn make_box(tag: &str, style: Style, element: Id) -> BoxRef {
    let kind = kind_of(&style.get(P::Display));
    BoxRef::new(kind, &tag.into(), style, Some(element), Vec::new())
}

/// How content is made from its list.
struct Request<'a> {
    source: &'a Source,
    page: Option<&'a dyn PageContent>,
    quote_depth: Option<&'a mut usize>,
    has_images: bool,
}

impl Document {
    /// Reads a page. `user` are style sheets from outside of it.
    pub fn open(html: &str, base: Option<&str>, user: &[&str]) -> Result<Document, String> {
        let fonts = Fonts::new()?;
        let dom = Dom::parse_html(html);
        if let Some(failure) = crate::take_failure() {
            return Err(failure);
        }
        let styles = Styles::new(dom, base.map(crate::url::ensure), user);
        if let Some(failure) = crate::take_failure() {
            return Err(failure);
        }
        let styles = styles.ok_or("The page is empty.")?;
        styles.fonts().for_each(|face| fonts.add_face(face));
        let targets = RefCell::new(Targets::new(&styles.anchors));
        Ok(Document { styles: RefCell::new(styles), images: Images::default(), targets, fonts })
    }

    fn style(&self, element: Id, pseudo: Option<&str>, is_root_only: bool) -> Option<Style> {
        let styles = self.styles.borrow();
        let style = styles.style(element, pseudo);
        if is_root_only && let Some(style) = &style {
            let display: &[&str] = if element == styles.root { &["block", "flow"] } else { &["none"] };
            style.set(P::Display, list(display.iter().map(|d| word(d))));
        }
        style
    }

    /// The box of the root element, and the footnotes.
    pub fn build(&self) -> Option<(BoxRef, Vec<BoxRef>)> {
        let root = self.styles.borrow().root;
        let mut footnotes = Vec::new();
        let mut boxes = self.element_boxes(root, &mut Self::start(), &mut footnotes, false);
        if boxes.is_empty() {
            boxes = self.element_boxes(root, &mut Self::start(), &mut footnotes, true);
        }
        let root = boxes.into_iter().next()?;
        let waiting = self.targets.borrow_mut().take_waiting();
        for source in waiting {
            self.make_again(&source, None);
        }
        self.targets.borrow_mut().is_collecting = false;
        root.is_root.set(true);
        let root = create_anonymous_boxes(root);
        set_viewport_overflow(&root);
        Some((root, footnotes))
    }

    fn start() -> State {
        let footnote: Rc<str> = "footnote".into();
        State { quote_depth: 0, counters: HashMap::from([(footnote.clone(), vec![0])]), scopes: vec![vec![footnote]] }
    }

    fn element_boxes(
        &self,
        element: Id,
        state: &mut State,
        footnotes: &mut Vec<BoxRef>,
        is_root_only: bool,
    ) -> Vec<BoxRef> {
        if state.scopes.len() > MAX_DEPTH {
            crate::fail("elements are nested too deeply");
            return Vec::new();
        }
        let style_for = |element, pseudo| self.style(element, pseudo, is_root_only);
        let Some(style) = style_for(element, None) else { return Vec::new() };
        if style.get(P::Display).at(0).is("none") {
            return Vec::new();
        }
        let dom = &style.context.clone().dom;
        if style.is(P::Float, "footnote") {
            let outside = if style.is(P::FootnoteDisplay, "block") { "block" } else { "inline" };
            style.set(P::Display, list([word(outside), word("flow")]));
        }
        let Some(name) = dom.element(element) else { return Vec::new() };
        let tag = if name.namespace.is_empty() {
            name.name.to_string()
        } else {
            format!("{{{}}}{}", name.namespace, name.name)
        };
        let new = make_box(&tag, style.clone(), element);
        state.update(&style);
        let mut children = Vec::new();
        // Counters that start in children end with this element.
        state.scopes.push(Vec::new());
        *new.first_letter_style.borrow_mut() = style_for(element, Some("first-letter"));
        *new.first_line_style.borrow_mut() = style_for(element, Some("first-line"));
        let mut has_marker = false;
        if style.get(P::Display).has("list-item") {
            children.extend(self.marker(&tag, element, state, &style, is_root_only));
            has_marker = !children.is_empty();
        }
        children.extend(self.pseudo_box(&tag, element, "before", state, is_root_only));
        if let Some(anchor) = style.get(P::Anchor).as_word().filter(|a| !a.is_empty()) {
            self.targets.borrow_mut().store(anchor, &state.counters, &new);
        }
        let add_text = |children: &mut Vec<BoxRef>, text: &str| {
            if text.is_empty() {
                return;
            }
            match children.last().filter(|last| last.is_text()) {
                Some(last) => last.set_text(&format!("{}{text}", last.text())),
                None => children.push(BoxRef::anonymous_text(&new, text)),
            }
        };
        // Text that goes on after comments and hidden elements is one text.
        let mut text = String::new();
        for child in dom.children(element) {
            match &dom.node(*child).kind {
                Node::Text(part) => text += part,
                Node::Element(_) => {
                    let mut boxes = self.element_boxes(*child, state, footnotes, is_root_only);
                    if boxes.is_empty() {
                        continue;
                    }
                    add_text(&mut children, &std::mem::take(&mut text));
                    if boxes[0].is(P::Float, "footnote") {
                        let footnote = boxes.swap_remove(0);
                        footnote.style().set(P::Float, word("none"));
                        footnotes.push(footnote.clone());
                        let Some(style) = style_for(element, Some("footnote-call")) else { continue };
                        let call = make_box(&format!("{tag}::footnote-call"), style.clone(), element);
                        call.set_children(self.content(&style, &call, &mut state.quote_depth, &state.counters, None));
                        *call.footnote.borrow_mut() = Some(footnote);
                        boxes = vec![call];
                    }
                    children.extend(boxes);
                }
                _ => {}
            }
        }
        add_text(&mut children, &text);
        children.extend(self.pseudo_box(&tag, element, "after", state, is_root_only));
        state.leave_scope();

        new.set_children(children);
        process_whitespace(&new, false);
        self.set_content_lists(&new, &style, &state.counters);
        process_text_transform(&new);

        if has_marker && new.children().len() == 1 && style.is(P::ListStylePosition, "outside") {
            // Markers beside the content need a line for their height.
            new.edit_children(|children| children.push(BoxRef::anonymous_text(&new, "\u{200b}")));
        }
        if style.is(P::Float, "footnote") {
            if let Some(count) = state.counters.get_mut("footnote").and_then(|c| c.last_mut()) {
                *count += 1;
            }
            if let Some(style) = style_for(element, Some("footnote-marker")) {
                let marker = make_box(&format!("{tag}::footnote-marker"), style.clone(), element);
                marker.set_children(self.content(&style, &new, &mut state.quote_depth, &state.counters, None));
                new.edit_children(|children| children.insert(0, marker));
            }
        }
        self.special_boxes(element, new)
    }

    /// Images and columns do not have the boxes of other elements.
    fn special_boxes(&self, element: Id, new: BoxRef) -> Vec<BoxRef> {
        let style = new.style();
        let context = style.context.clone();
        let (dom, base) = (&context.dom, context.base.as_deref());
        let orientation = style.get(P::ImageOrientation);
        let replaced = |image| {
            let kind = if style.get(P::Display).has("block") { Kind::BlockReplaced } else { Kind::InlineReplaced };
            let replaced = BoxRef::replaced(kind, &new.tag, style.clone(), Some(element), image);
            replaced.string_set.replace(new.string_set.borrow().clone());
            replaced.bookmark_label.replace(new.bookmark_label.borrow().clone());
            vec![replaced]
        };
        let kind = dom.attribute(element, "type").map_or("", pyext::strip);
        match dom.tag(element) {
            "img" => {
                let source = dom.url_attribute(element, "src", base, false);
                if let Some(image) = source.and_then(|url| self.images.get(&url, "", &orientation)) {
                    return replaced(image);
                }
                match dom.attribute(element, "alt").filter(|alt| !alt.is_empty()) {
                    Some(alt) => {
                        new.set_children(vec![BoxRef::anonymous_text(&new, alt)]);
                        vec![new]
                    }
                    None => Vec::new(),
                }
            }
            "embed" => {
                let source = dom.url_attribute(element, "src", base, false);
                source.and_then(|url| self.images.get(&url, kind, &orientation)).map_or_else(Vec::new, replaced)
            }
            "object" => {
                let source = dom.url_attribute(element, "data", base, false);
                match source.and_then(|url| self.images.get(&url, kind, &orientation)) {
                    Some(image) => replaced(image),
                    None => vec![new],
                }
            }
            "colgroup" if new.is_kind(Kind::ColumnGroup) => {
                if !dom.elements(element).any(|child| dom.tag(child) == "col") {
                    let columns = (0..new.span()).map(|_| BoxRef::anonymous(Kind::Column, &new, Vec::new()));
                    new.set_children(columns.collect());
                }
                vec![new]
            }
            "col" if new.is_kind(Kind::Column) && new.span() > 1 => (0..new.span()).map(|_| new.copy()).collect(),
            _ if dom.is_svg(element, "svg") => {
                self.images.inline_svg(dom, element, base).map_or_else(Vec::new, replaced)
            }
            _ => vec![new],
        }
    }

    fn pseudo_box(
        &self,
        tag: &str,
        element: Id,
        pseudo: &str,
        state: &mut State,
        is_root_only: bool,
    ) -> Option<BoxRef> {
        let style = self.style(element, Some(pseudo), is_root_only)?;
        let display = style.get(P::Display);
        if display.at(0).is("none") || style.get(P::Content).is_any(&["normal", "inhibit", "none"]) {
            return None;
        }
        let new = make_box(&format!("{tag}::{pseudo}"), style.clone(), element);
        state.update(&style);
        let mut children = Vec::new();
        if display.has("list-item") {
            children.extend(self.marker(tag, element, state, &style, is_root_only));
        }
        children.extend(self.content(&style, &new, &mut state.quote_depth, &state.counters, None));
        new.set_children(children);
        if !style.is(P::BookmarkLevel, "none") {
            self.set_bookmark_label(&new, &style.get(P::BookmarkLabel), &state.counters);
        }
        Some(new)
    }

    fn marker(
        &self,
        tag: &str,
        element: Id,
        state: &mut State,
        parent_style: &Style,
        is_root_only: bool,
    ) -> Option<BoxRef> {
        let style = self.style(element, Some("marker"), is_root_only)?;
        let mut new = make_box(&format!("{tag}::marker"), style.clone(), element);
        if style.get(P::Display).at(0).is("none") {
            return None;
        }
        let mut children = Vec::new();
        if !style.get(P::Content).is_any(&["normal", "inhibit"]) {
            children = self.content(&style, &new, &mut state.quote_depth, &state.counters, None);
        } else {
            let image = style.get(P::ListStyleImage);
            if let Some(url) = image.tagged("url")
                && let Some(image) = self.images.get(url.text(), "", &style.get(P::ImageOrientation))
            {
                new = BoxRef::anonymous_image(&new, image);
                children.push(new.clone());
            }
            let kind = style.get(P::ListStyleType);
            if children.is_empty() && !kind.is("none") {
                let number = state.counters.get("list-item").and_then(|c| c.last()).copied().unwrap_or(0);
                let text = self.styles.borrow().counters.render_marker(&kind, number);
                if !text.is_empty() {
                    new = BoxRef::anonymous_text(&new, &text);
                    new.style().set(P::WhiteSpace, word("pre-wrap"));
                    children.push(new.clone());
                }
            }
        }
        if children.is_empty() {
            return None;
        }
        if !parent_style.is(P::ListStylePosition, "outside") {
            return Some(BoxRef::anonymous(Kind::Inline, &new, children));
        }
        let marker = BoxRef::anonymous(Kind::Block, &new, children);
        let shift = if parent_style.is(P::Direction, "ltr") { -100.0 } else { 100.0 };
        marker.style().set(P::Position, word("absolute"));
        let translate = list([Value::Dim(shift, Unit::Percent), ZERO]);
        marker.style().set(P::Transform, list([tagged("translate", translate)]));
        Some(marker)
    }

    /// The boxes for the `content` of a style.
    pub fn content(
        &self,
        style: &Style,
        parent: &BoxRef,
        quote_depth: &mut usize,
        counters: &Counters,
        page: Option<&dyn PageContent>,
    ) -> Vec<BoxRef> {
        let content = style.get(P::Content);
        if content.is("inhibit") {
            return Vec::new();
        }
        let source = (parent.clone(), Content::Children { style: style.clone(), quote_depth: *quote_depth });
        let request = Request { source: &source, page, quote_depth: Some(quote_depth), has_images: true };
        self.content_list(&content, counters, style, request).unwrap_or_default()
    }

    /// Makes content again whose targets or page numbers are now known.
    pub fn make_again(&self, source: &Source, page_counters: Option<&Counters>) {
        let (parent, content) = source;
        let mut counters = page_counters.cloned().unwrap_or_default();
        if let Some(own) = &*parent.counters.borrow() {
            counters.extend(own.iter().map(|(name, values)| (name.clone(), values.clone())));
        }
        match content {
            Content::Children { style, quote_depth } => {
                let children = self.content(style, parent, &mut quote_depth.clone(), &counters, None);
                match parent.children().as_slice() {
                    [line] if line.is_line() => line.set_children(children),
                    _ => parent.set_children(children),
                }
            }
            Content::StringSet { name, list } => self.set_string(parent, name, list, &counters),
            Content::BookmarkLabel { list } => self.set_bookmark_label(parent, list, &counters),
        }
    }

    fn set_string(&self, new: &BoxRef, name: &Rc<str>, list: &Value, counters: &Counters) {
        let source = (new.clone(), Content::StringSet { name: name.clone(), list: list.clone() });
        let request = Request { source: &source, page: None, quote_depth: None, has_images: false };
        let Some(boxes) = self.content_list(list, counters, &new.style(), request) else { return };
        let text = boxes.iter().filter(|b| b.is_text()).map(|b| b.text().to_string()).collect::<String>();
        let sets = new.string_set.borrow_mut().get_or_insert_default().clone();
        let mut sets = sets.borrow_mut();
        if let Some(old) = sets.iter().position(|(n, _)| n == name) {
            sets.remove(old);
        }
        sets.push((name.clone(), text));
    }

    fn set_bookmark_label(&self, new: &BoxRef, list: &Value, counters: &Counters) {
        let source = (new.clone(), Content::BookmarkLabel { list: list.clone() });
        let request = Request { source: &source, page: None, quote_depth: None, has_images: false };
        let boxes = self.content_list(list, counters, &new.style(), request).unwrap_or_default();
        if !boxes.is_empty() {
            let label: String = boxes.iter().map(box_text).collect();
            *new.bookmark_label.borrow_mut() = Some(label.into());
        }
    }

    fn set_content_lists(&self, new: &BoxRef, style: &Style, counters: &Counters) {
        *new.string_set.borrow_mut() = Some(Rc::default());
        for set in style.get(P::StringSet).items() {
            self.set_string(new, &set.at(0).text().into(), set.at(1), counters);
        }
        if !style.is(P::BookmarkLevel, "none") {
            self.set_bookmark_label(new, &style.get(P::BookmarkLabel), counters);
        }
    }

    /// The boxes for a list of parts. `None` if nothing came of it.
    fn content_list(
        &self,
        parts: &Value,
        counters: &Counters,
        style: &Style,
        request: Request<'_>,
    ) -> Option<Vec<BoxRef>> {
        let Request { source, page, mut quote_depth, has_images } = request;
        let parent = &source.0;
        let mut boxes: Vec<BoxRef> = Vec::new();
        let mut has_text = false;
        let mut add_text = |boxes: &mut Vec<BoxRef>, text: &str| {
            has_text = true;
            if text.is_empty() {
                return;
            }
            match boxes.last().filter(|last| last.is_text()) {
                Some(last) => last.set_text(&format!("{}{text}", last.text())),
                None => boxes.push(BoxRef::anonymous_text(parent, text)),
            }
        };
        let is_collecting = self.targets.borrow().is_collecting && page.is_none();
        let mut missing: Vec<Rc<str>> = Vec::new();
        let mut missing_in_targets: HashMap<Rc<str>, Vec<Rc<str>>> = HashMap::new();
        // After content about a target, all missing counters count as its own.
        let mut last_target: Option<Rc<str>> = None;
        parent.counters.borrow_mut().get_or_insert_with(|| Rc::new(counters.clone()));
        let render = |number: i64, kind: &Value| self.styles.borrow().counters.render_value(number, kind);
        let render_all = |counters: &Counters, name: &str, separator: &str, kind: &Value| {
            let values = counters.get(name).map_or(&[0][..], Vec::as_slice);
            values.iter().map(|value| render(*value, kind)).collect::<Vec<_>>().join(separator)
        };
        let last_of = |counters: &Counters, name: &str| counters.get(name).and_then(|c| c.last()).copied().unwrap_or(0);

        for part in parts.items() {
            let value = part.at(1);
            match part.at(0).text() {
                "string" => add_text(&mut boxes, value.text()),
                "url" if has_images => {
                    if let Some(url) = value.tagged("external")
                        && let Some(image) = self.images.get(url.text(), "", &parent.get(P::ImageOrientation))
                    {
                        boxes.push(BoxRef::anonymous_image(parent, image));
                    }
                }
                "content()" => add_text(&mut boxes, pyext::strip(&extract_text(value.text(), parent))),
                "string()" => {
                    if let Some(page) = page {
                        let keyword = value.at(1).as_word().unwrap_or("first");
                        add_text(&mut boxes, &page.string(value.at(0).text(), keyword).unwrap_or_default());
                    }
                }
                function @ ("counter()" | "counters()") => {
                    let name = value.at(0).text();
                    let Some(kind) = value.items().last().filter(|kind| !kind.is("none")) else { continue };
                    if is_collecting && !counters.contains_key(name) {
                        let missing = match &last_target {
                            Some(target) => missing_in_targets.entry(target.clone()).or_default(),
                            None => &mut missing,
                        };
                        if !missing.iter().any(|m| &**m == name) {
                            missing.push(name.into());
                        }
                    }
                    if function == "counter()" {
                        add_text(&mut boxes, &render(last_of(counters, name), kind));
                    } else {
                        add_text(&mut boxes, &render_all(counters, name, value.at(1).text(), kind));
                    }
                }
                function @ ("target-counter()" | "target-counters()") => {
                    let (token, name) = (value.at(0), value.at(1).text());
                    let Some(kind) = value.items().last().filter(|kind| !kind.is("none")) else { continue };
                    let found = {
                        let mut targets = self.targets.borrow_mut();
                        targets.find(token, source).map(|t| (t.target.clone(), t.page_counters.clone()))
                    };
                    let Some((Some(target), page_counters)) = found else { break };
                    let target_counters = target.counters.borrow().clone().unwrap_or_default();
                    if is_collecting && !target_counters.contains_key(name) {
                        let anchor: Rc<str> = anchor_name(token).unwrap_or_default().into();
                        let missing = missing_in_targets.entry(anchor.clone()).or_default();
                        if !missing.iter().any(|m| &**m == name) {
                            missing.push(name.into());
                        }
                        last_target = Some(anchor);
                    }
                    let known = if target_counters.contains_key(name) { &target_counters } else { &page_counters };
                    if function == "target-counter()" {
                        add_text(&mut boxes, &render(last_of(known, name), kind));
                    } else {
                        let Some(separator) = value.at(2).tagged("string") else { break };
                        add_text(&mut boxes, &render_all(known, name, separator.text(), kind));
                    }
                }
                "target-text()" => {
                    let target = self.targets.borrow_mut().find(value.at(0), source).and_then(|t| t.target.clone());
                    let Some(target) = target else { break };
                    add_text(&mut boxes, pyext::strip(&extract_text(value.at(1).text(), &target)));
                }
                "quote" => {
                    let Some(depth) = quote_depth.as_deref_mut() else { continue };
                    let quote_style = style.get(P::Quotes);
                    let is_open = value.text().contains("open");
                    if !is_open {
                        *depth = depth.saturating_sub(1);
                    }
                    if !value.text().starts_with("no-") && !quote_style.is("none") {
                        if quote_style.is("auto") {
                            let (open, close) = quotes(style.get(P::Lang).text());
                            let quotes = if is_open { open } else { close };
                            add_text(&mut boxes, quotes[(*depth).min(quotes.len() - 1)]);
                        } else {
                            let quotes = quote_style.at(if is_open { 0 } else { 1 }).items();
                            let at = (*depth).min(quotes.len().saturating_sub(1));
                            add_text(&mut boxes, quotes.get(at).map_or("", Value::text));
                        }
                    }
                    if is_open {
                        *depth += 1;
                    }
                }
                "element()" => {
                    let Some(page) = page else { continue };
                    let keyword = value.at(1).as_word().unwrap_or("first");
                    let Some(element) = page.element(value.at(0).text(), keyword) else { continue };
                    let element = element.deep_copy();
                    element.style().set(P::Position, word("static"));
                    if element.is_a(PARENT) {
                        for child in element.descendants(false) {
                            let style = child.style();
                            if style.get(P::Content).is_any(&["normal", "none"]) {
                                continue;
                            }
                            let depth = quote_depth.as_deref_mut();
                            let mut unused = 0;
                            let depth = depth.unwrap_or(&mut unused);
                            child.set_children(self.content(&style, &child, depth, counters, Some(page)));
                        }
                    }
                    boxes.push(element);
                }
                "leader()" => {
                    let text = value.at(1).text();
                    if text.is_empty() {
                        continue;
                    }
                    let text = BoxRef::anonymous_text(parent, text);
                    let leader = BoxRef::anonymous(Kind::Inline, parent, vec![text.clone()]);
                    leader.style().set(P::WhiteSpace, word("pre"));
                    text.style().set(P::WhiteSpace, word("pre"));
                    leader.is_leader.set(true);
                    boxes.push(leader);
                }
                _ => {}
            }
        }
        if !has_text && boxes.is_empty() {
            return None;
        }
        if let Some(target) = &last_target {
            missing = missing_in_targets.get(target).cloned().unwrap_or_default();
        }
        self.targets.borrow_mut().collect_missing(source, missing, missing_in_targets);
        Some(boxes)
    }
}

/// The text in a box, without what style sheets add.
pub fn box_text(new: &BoxRef) -> String {
    if new.is_text() {
        return new.text().to_string();
    }
    let is_added = |tag: &str| ["::before", "::after", "::marker"].iter().any(|end| tag.ends_with(end));
    let texts = new.descendants(false).into_iter().filter(|child| child.is_text() && !is_added(&child.tag));
    texts.map(|child| child.text().to_string()).collect()
}

fn extract_text(part: &str, new: &BoxRef) -> String {
    match part {
        "text" | "content" => box_text(new),
        "before" | "after" => {
            let end = format!("::{part}");
            let texts = new.descendants(false).into_iter().filter(|c| c.tag.ends_with(&end) && !c.is_a(PARENT));
            if new.is_a(PARENT) { texts.map(|child| box_text(&child)).collect() } else { String::new() }
        }
        "first-letter" => {
            let mut letters = String::new();
            let mut has_letter = false;
            for c in box_text(new).chars() {
                if !matches!(pyext::category(c), "Ps" | "Pe" | "Pi" | "Pf" | "Po") {
                    if has_letter {
                        break;
                    }
                    has_letter = true;
                }
                letters.push(c);
            }
            letters
        }
        _ => String::new(),
    }
}

pub fn create_anonymous_boxes(root: BoxRef) -> BoxRef {
    let root = anonymous_table_boxes(root);
    let root = item_boxes(root, FLEX_CONTAINER);
    let root = item_boxes(root, GRID_CONTAINER);
    let root = inline_in_block(root);
    block_in_inline(root)
}

fn is_blank(child: &BoxRef) -> bool {
    child.is_text() && child.text().chars().all(pyext::is_space)
}

/// Puts the children that are not proper into anonymous boxes.
fn wrap_improper(
    parent: &BoxRef,
    children: Vec<BoxRef>,
    wrapper: Kind,
    is_proper: impl Fn(&BoxRef) -> bool,
) -> Vec<BoxRef> {
    if children.iter().all(&is_proper) {
        return children;
    }
    let wrap = |improper: Vec<BoxRef>| {
        // The rules apply to the new box, too.
        table_children(BoxRef::anonymous(wrapper, parent, Vec::new()), improper)
    };
    let mut wrapped = Vec::new();
    let mut improper = Vec::new();
    for child in children {
        if is_proper(&child) {
            if !improper.is_empty() {
                wrapped.push(wrap(std::mem::take(&mut improper)));
            }
            wrapped.push(child);
        } else if !parent.is_a(FLEX_CONTAINER) {
            improper.push(child);
        }
    }
    if !improper.is_empty() {
        wrapped.push(wrap(improper));
    }
    wrapped
}

fn anonymous_table_boxes(root: BoxRef) -> BoxRef {
    if !root.is_a(PARENT) || root.is_running() {
        return root;
    }
    let children = root.children().iter().cloned().map(anonymous_table_boxes).collect();
    table_children(root, children)
}

/// Adds the boxes that tables lack.
/// See <https://www.w3.org/TR/CSS21/tables.html#anonymous-boxes>
fn table_children(new: BoxRef, mut children: Vec<BoxRef>) -> BoxRef {
    if new.is_kind(Kind::Column) {
        children.clear();
    } else if new.is_kind(Kind::ColumnGroup) {
        children.retain(|c| c.is_kind(Kind::Column));
        if children.is_empty() {
            children = (0..new.span().max(1)).map(|_| BoxRef::anonymous(Kind::Column, &new, Vec::new())).collect();
        }
    }
    if new.is_a(TABULAR_CONTAINER) && children.len() >= 2 {
        if let [.., part, text] = children.as_slice()
            && part.is_a(TABLE_PART)
            && is_blank(text)
        {
            children.pop();
        }
        if let [text, part, ..] = children.as_slice()
            && part.is_a(TABLE_PART)
            && is_blank(text)
        {
            children.remove(0);
        }
    }
    let is_between_parts = |i: usize| {
        i > 0 && children[i - 1].is_a(TABLE_PART) && children.get(i + 1).is_some_and(|next| next.is_a(TABLE_PART))
    };
    if (0..children.len()).any(|i| is_between_parts(i) && is_blank(&children[i])) {
        let kept = (0..children.len()).filter(|&i| !(is_between_parts(i) && is_blank(&children[i])));
        children = kept.map(|i| children[i].clone()).collect();
    }
    if new.is_a(TABLE) {
        children = wrap_improper(&new, children, Kind::Row, |c| c.is_a(PROPER_TABLE_CHILD));
    } else if new.is_kind(Kind::RowGroup) {
        children = wrap_improper(&new, children, Kind::Row, |c| c.is_kind(Kind::Row));
    }
    if new.is_kind(Kind::Row) {
        children = wrap_improper(&new, children, Kind::Cell, |c| c.is_kind(Kind::Cell));
    } else {
        children = wrap_improper(&new, children, Kind::Row, |c| !c.is_kind(Kind::Cell));
    }
    if new.is_kind(Kind::Inline) {
        children = wrap_improper(&new, children, Kind::InlineTable, |c| !c.is_a(PROPER_TABLE_CHILD));
    } else {
        let kind = new.kind;
        children = wrap_improper(&new, children, Kind::Table, |c| {
            !c.is_a(PROPER_TABLE_CHILD)
                || match kind {
                    Kind::Table | Kind::InlineTable => true,
                    Kind::RowGroup => c.is_kind(Kind::Row),
                    Kind::ColumnGroup => c.is_kind(Kind::Column),
                    _ => false,
                }
        });
    }
    if new.is_a(TABLE) {
        return wrap_table(&new, children);
    }
    new.set_children(children);
    new
}

/// Stands for a table that does not fit into memory, which ends the document.
fn table_too_large(new: &BoxRef) -> BoxRef {
    BoxRef::anonymous(Kind::Block, new, Vec::new())
}

/// Puts a table with its captions into a box, and its cells into a grid.
fn wrap_table(new: &BoxRef, children: Vec<BoxRef>) -> BoxRef {
    let (mut columns, mut rows, mut top, mut bottom) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for child in children {
        match child.kind {
            Kind::Column | Kind::ColumnGroup => columns.push(child),
            Kind::Caption if child.is(P::CaptionSide, "bottom") => bottom.push(child),
            Kind::Caption => top.push(child),
            _ => rows.push(child),
        }
    }
    let column_groups = wrap_improper(new, columns, Kind::ColumnGroup, |c| c.is_kind(Kind::ColumnGroup));
    let mut grid_width = 0;
    for group in &column_groups {
        group.grid_x.set(grid_width);
        for column in group.children().iter() {
            column.grid_x.set(grid_width);
            grid_width += 1;
        }
        if !group.has_children() {
            grid_width += group.span();
        }
    }
    let mut row_groups = Vec::new();
    let (mut header, mut footer) = (None, None);
    for group in wrap_improper(new, rows, Kind::RowGroup, |c| c.is_kind(Kind::RowGroup)) {
        let display = group.get(P::Display);
        if display.at(0).is("table-header-group") && header.is_none() {
            group.is_header.set(true);
            header = Some(group);
        } else if display.at(0).is("table-footer-group") && footer.is_none() {
            group.is_footer.set(true);
            footer = Some(group);
        } else {
            row_groups.push(group);
        }
    }
    let row_groups: Vec<BoxRef> = header.into_iter().chain(row_groups).chain(footer).collect();

    let mut grid_height = 0;
    for group in &row_groups {
        let rows = group.children();
        // The cells that cells of rows above reach into. `taken` counts them.
        let mut taken = 0;
        let mut occupied: Vec<std::collections::HashSet<usize>> = vec![Default::default(); rows.len()];
        for (y, row) in rows.iter().enumerate() {
            let mut x = 0;
            for cell in row.children().iter() {
                while occupied[y].contains(&x) {
                    x += 1;
                }
                cell.grid_x.set(x);
                let end = x + cell.colspan.get();
                if cell.rowspan.get() != 1 {
                    let most = rows.len() - y;
                    let rowspan = if cell.rowspan.get() == 0 { most } else { cell.rowspan.get().min(most) };
                    cell.rowspan.set(rowspan);
                    taken += (rowspan - 1) * (end - x);
                    if !crate::fits(taken, 32) {
                        return table_too_large(new);
                    }
                    for occupied in &mut occupied[y + 1..y + rowspan] {
                        occupied.extend(x..end);
                    }
                }
                x = end;
                grid_width = grid_width.max(x);
            }
        }
        grid_height += rows.len();
    }

    // Later steps make a grid of all cells, and one of all borders.
    if !crate::fits(grid_width.saturating_mul(grid_height), 100) {
        return table_too_large(new);
    }
    let table = new.copy_with_children(row_groups);
    table.set_style(table.style().copy());
    table.edit_table(|t| t.column_groups = column_groups);
    if table.is(P::BorderCollapse, "collapse") {
        let borders = crate::layout::borders::collapse(&table, grid_width, grid_height);
        table.edit_table(|t| t.borders = Some(Rc::new(borders)));
    }
    let kind = if new.is_kind(Kind::InlineTable) { Kind::InlineBlock } else { Kind::Block };
    let children = top.into_iter().chain([table.clone()]).chain(bottom).collect();
    let wrapper = BoxRef::anonymous(kind, new, children);
    wrapper.set_style(wrapper.style().copy());
    wrapper.is_table_wrapper.set(true);
    // Some properties apply to the wrapper only.
    let (wrapper_style, table_style) = (wrapper.style(), table.style());
    for property in P::ALL.iter().filter(|p| p.is_for_table_wrapper()) {
        wrapper_style.set(*property, table_style.get(*property));
        table_style.set(*property, property.initial());
    }
    wrapper
}

/// Makes the children of flex or grid containers blocks.
fn item_boxes(new: BoxRef, container: Class) -> BoxRef {
    if !new.is_a(PARENT) || new.is_running() {
        return new;
    }
    let is_flex = container.0 == FLEX_CONTAINER.0;
    let flag = |item: &BoxRef, value| if is_flex { item.is_flex_item.set(value) } else { item.is_grid_item.set(value) };
    let mut children: Vec<BoxRef> = new.children().iter().map(|child| item_boxes(child.clone(), container)).collect();
    if new.is_a(container) {
        let items = std::mem::take(&mut children);
        for child in items {
            if !child.is_absolute() {
                flag(&child, true);
            }
            if child.is_text() && child.text().chars().all(|c| c == ' ') {
                continue;
            }
            if !child.is_a(INLINE_LEVEL) {
                children.push(child);
                continue;
            }
            let parent = if is_flex { &new } else { &child };
            let block = BoxRef::anonymous(Kind::Block, parent, vec![child.clone()]);
            if !is_flex {
                block.set_style(child.style());
                flag(&child, false);
            }
            flag(&block, true);
            children.push(block);
        }
    }
    new.set_children(children);
    new
}

/// Puts text and other inline boxes beside blocks into blocks with lines.
fn inline_in_block(new: BoxRef) -> BoxRef {
    let old = new.children();
    if old.is_empty() || new.is_running() {
        return new;
    }
    if !new.has_leading_space.get() {
        new.has_leading_space.set(old[0].has_leading_space.get());
    }
    let mut children = Vec::new();
    let mut is_after_space = false;
    for child in old.iter() {
        if is_after_space {
            child.has_leading_space.set(true);
        }
        if child.is_text() && child.text().is_empty() {
            is_after_space = child.has_leading_space.get();
        } else {
            is_after_space = false;
            children.push(inline_in_block(child.clone()));
        }
    }
    if !new.has_trailing_space.get() {
        new.has_trailing_space.set(is_after_space);
    }
    if !new.is_a(BLOCK_CONTAINER) {
        new.set_children(children);
        return new;
    }
    let mut line: Vec<BoxRef> = Vec::new();
    let mut blocks: Vec<BoxRef> = Vec::new();
    for child in children {
        let has_line = !line.is_empty();
        if has_line && child.is_absolute() {
            line.push(child);
        } else if child.is_a(INLINE_LEVEL) || has_line && !child.is_in_flow() {
            // A space at the start of a line would be removed anyway.
            let is_space = child.is_text()
                && &*child.text() == " "
                && child.is_any(P::WhiteSpace, &["normal", "nowrap", "pre-line"]);
            if has_line || !is_space {
                line.push(child);
            }
        } else {
            if has_line {
                let line = BoxRef::anonymous(Kind::Line, &new, std::mem::take(&mut line));
                blocks.push(BoxRef::anonymous(Kind::Block, &new, vec![line]));
            }
            blocks.push(child);
        }
    }
    if !line.is_empty() {
        let line = BoxRef::anonymous(Kind::Line, &new, line);
        blocks.push(if blocks.is_empty() { line } else { BoxRef::anonymous(Kind::Block, &new, vec![line]) });
    }
    new.set_children(blocks);
    new
}

/// Splits lines around the blocks that are in them.
fn block_in_inline(new: BoxRef) -> BoxRef {
    if !new.has_children() || new.is_running() {
        return new;
    }
    let mut children = Vec::new();
    let mut is_changed = false;
    for child in new.children().iter() {
        let new_child = if child.is_line() {
            let mut skip = None;
            let line = loop {
                let (line, block, next) = split_at_block(child, &skip);
                let Some(block) = block else { break line };
                skip = next;
                children.push(BoxRef::anonymous(Kind::Block, &new, vec![line]));
                children.push(block_in_inline(block));
            };
            // A line alone needs no block around it.
            if children.is_empty() { line } else { BoxRef::anonymous(Kind::Block, &new, vec![line]) }
        } else {
            block_in_inline(child.clone())
        };
        is_changed |= new_child != *child;
        children.push(new_child);
    }
    if is_changed {
        new.set_children(children);
    }
    new
}

/// The part of an inline box before the next block in it, that block, and
/// where to go on after it.
fn split_at_block(new: &BoxRef, skip: &Skip) -> (BoxRef, Option<BoxRef>, Skip) {
    let (start, mut inner) = first_of(skip);
    let mut children = Vec::new();
    let mut is_changed = false;
    for (i, child) in new.children().iter().enumerate().skip(start) {
        if child.is_a(BLOCK_LEVEL) && child.is_in_flow() {
            return (new.copy_with_children(children), Some(child.clone()), at(i + 1, None));
        }
        let (new_child, block, next) = if child.is_kind(Kind::Inline) {
            split_at_block(child, &inner.take())
        } else {
            (block_in_inline(child.clone()), None, None)
        };
        is_changed |= new_child != *child;
        children.push(new_child);
        if block.is_some() {
            return (new.copy_with_children(children), block, at(i, next));
        }
    }
    let result = if is_changed || start > 0 { new.copy_with_children(children) } else { new.clone() };
    (result, None, None)
}

/// The overflow of the root or of the body is that of the page.
fn set_viewport_overflow(root: &BoxRef) {
    let mut chosen = root.clone();
    if root.tag.eq_ignore_ascii_case("html") && root.is(P::Overflow, "visible") {
        let children = root.children();
        if let Some(body) = children.iter().find(|c| c.tag.eq_ignore_ascii_case("body")) {
            chosen = body.clone();
        }
    }
    *root.viewport_overflow.borrow_mut() = chosen.get(P::Overflow);
    chosen.style().set(P::Overflow, word("visible"));
}
