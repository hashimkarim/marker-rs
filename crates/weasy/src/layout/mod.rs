//! Boxes with sizes and positions, on pages.

pub mod absolute;
pub mod background;
pub mod block;
pub mod borders;
mod column;
pub mod document;
mod flex;
pub mod float;
mod grid;
pub mod inline;
mod leader;
pub mod page;
pub mod percent;
pub mod preferred;
pub mod replaced;
pub mod table;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use crate::boxes::build::{Document, create_anonymous_boxes};
use crate::boxes::{BoxRef, Skip};
use crate::css::style::Style;
use crate::text::{Fonts, strut};
use preferred::TableWidths;

/// Boxes that several parts of the layout add to.
pub type Shared<T> = Rc<RefCell<Vec<T>>>;

/// The placeholders of absolute and fixed boxes that wait for their layout.
#[derive(Debug, Clone, Default)]
pub struct Waiting {
    pub absolute: Shared<BoxRef>,
    pub fixed: Shared<BoxRef>,
}

/// What comes after a box: a break of a page, and the name of the page.
#[derive(Debug, Clone, PartialEq)]
pub struct NextPage {
    pub kind: Rc<str>,
    pub name: Option<Rc<str>>,
}

impl NextPage {
    pub fn any(name: Option<Rc<str>>) -> NextPage {
        NextPage { kind: "any".into(), name }
    }
}

/// A box after its layout.
#[derive(Debug, Clone)]
pub struct Laid {
    /// `None` if nothing of the box fits.
    pub new: Option<BoxRef>,
    pub resume_at: Skip,
    pub next_page: NextPage,
    /// The margins that collapse with the next ones.
    pub margins: Shared<f64>,
    pub collapses_through: bool,
    /// How many more lines the box may have.
    pub max_lines: Option<i64>,
}

impl Laid {
    pub fn new(new: BoxRef, resume_at: Skip) -> Laid {
        Laid {
            new: Some(new),
            resume_at,
            next_page: NextPage::any(None),
            margins: Rc::default(),
            collapses_through: false,
            max_lines: None,
        }
    }

    fn cancelled(name: Option<Rc<str>>, max_lines: Option<i64>) -> Laid {
        Laid {
            new: None,
            resume_at: None,
            next_page: NextPage::any(name),
            margins: Rc::default(),
            collapses_through: false,
            max_lines,
        }
    }
}

/// A box out of the flow that goes on at the next page.
#[derive(Debug, Clone)]
pub struct Broken {
    pub original: BoxRef,
    pub containing: BoxRef,
    pub resume_at: Skip,
}

/// Values by name, then by page.
type ByPage<T> = RefCell<HashMap<Rc<str>, BTreeMap<usize, Vec<T>>>>;

pub struct Context<'a> {
    pub document: &'a Document,
    pub fonts: &'a Fonts,
    /// The floats that lines go around, and those of the blocks around.
    pub excluded_shapes: RefCell<Shared<BoxRef>>,
    outer_excluded_shapes: RefCell<Vec<Shared<BoxRef>>>,

    /// Footnotes that were not called yet.
    pub footnotes: RefCell<Vec<BoxRef>>,
    pub page_footnotes: RefCell<Vec<BoxRef>>,
    pub reported_footnotes: RefCell<Vec<BoxRef>>,
    pub footnote_area: RefCell<Option<BoxRef>>,
    pub page: RefCell<Option<BoxRef>>,

    pub page_bottom: Cell<f64>,
    pub current_page: Cell<usize>,
    pub is_break_forced: Cell<bool>,
    pub is_in_column: Cell<bool>,
    /// By their new boxes.
    pub broken_out_of_flow: RefCell<Vec<(BoxRef, Broken)>>,

    pub strings: ByPage<String>,
    pub running_elements: ByPage<BoxRef>,
    pub tables: RefCell<HashMap<BoxRef, Rc<TableWidths>>>,
    /// How each page starts.
    pub starts: RefCell<Vec<page::Start>>,
}

/// Whether a position is below the bottom, without errors of rounding.
pub fn overflows(bottom: f64, position_y: f64) -> bool {
    position_y > bottom * (1.0 + 1e-9)
}

/// Removes a box, if it is there.
pub fn remove(boxes: &mut Vec<BoxRef>, unwanted: &BoxRef) -> bool {
    let at = boxes.iter().position(|b| b == unwanted);
    if let Some(at) = at {
        boxes.remove(at);
    }
    at.is_some()
}

impl<'a> Context<'a> {
    pub fn new(document: &'a Document, footnotes: Vec<BoxRef>) -> Context<'a> {
        Context {
            document,
            fonts: &document.fonts,
            excluded_shapes: RefCell::default(),
            outer_excluded_shapes: RefCell::default(),
            footnotes: RefCell::new(footnotes),
            page_footnotes: RefCell::default(),
            reported_footnotes: RefCell::default(),
            footnote_area: RefCell::default(),
            page: RefCell::default(),
            page_bottom: Cell::default(),
            current_page: Cell::default(),
            is_break_forced: Cell::default(),
            is_in_column: Cell::default(),
            broken_out_of_flow: RefCell::default(),
            strings: RefCell::default(),
            running_elements: RefCell::default(),
            tables: RefCell::default(),
            starts: RefCell::default(),
        }
    }

    pub fn strut(&self, style: &Style) -> (f64, f64) {
        strut(style, self.fonts)
    }

    pub fn overflows_page(&self, bottom_space: f64, position_y: f64) -> bool {
        overflows(self.page_bottom.get() - bottom_space, position_y)
    }

    pub fn shapes(&self) -> Vec<BoxRef> {
        self.excluded_shapes.borrow().borrow().clone()
    }

    pub fn has_shapes(&self) -> bool {
        !self.excluded_shapes.borrow().borrow().is_empty()
    }

    pub fn start_formatting_context(&self) {
        let shapes = Shared::default();
        *self.excluded_shapes.borrow_mut() = shapes.clone();
        self.outer_excluded_shapes.borrow_mut().push(shapes);
    }

    /// Goes back to the block around. The box gets as high as its floats.
    pub fn finish_formatting_context(&self, root: &BoxRef) {
        use crate::css::property::Property as P;
        let shapes = self.shapes();
        if root.is(P::Height, "auto") && !shapes.is_empty() {
            let bottom = root.content_box_y() + root.height.get();
            let shapes = shapes.iter().map(|shape| shape.position_y.get() + shape.margin_height());
            root.height.add(shapes.fold(f64::NEG_INFINITY, f64::max).max(bottom) - bottom);
        }
        let mut outer = self.outer_excluded_shapes.borrow_mut();
        outer.pop();
        *self.excluded_shapes.borrow_mut() = outer.last().cloned().unwrap_or_default();
    }

    pub fn break_out_of_flow(&self, new: BoxRef, broken: Broken) {
        let mut all = self.broken_out_of_flow.borrow_mut();
        match all.iter_mut().find(|(b, _)| *b == new) {
            Some((_, old)) => *old = broken,
            None => all.push((new, broken)),
        }
    }

    pub fn add_running(&self, element: &BoxRef) {
        use crate::css::property::Property as P;
        let name: Rc<str> = element.get(P::Position).at(1).text().into();
        let mut elements = self.running_elements.borrow_mut();
        let pages = elements.entry(name).or_default();
        pages.entry(self.current_page.get()).or_default().push(element.clone());
    }

    /// Puts a footnote on the page. Tells whether the area is too small.
    pub fn layout_footnote(&self, footnote: &BoxRef) -> bool {
        remove(&mut self.footnotes.borrow_mut(), footnote);
        self.page_footnotes.borrow_mut().push(footnote.clone());
        self.update_footnote_area()
    }

    pub fn unlayout_footnote(&self, footnote: &BoxRef) {
        if self.footnotes.borrow().contains(footnote) {
            return;
        }
        self.footnotes.borrow_mut().push(footnote.clone());
        if !remove(&mut self.page_footnotes.borrow_mut(), footnote) {
            remove(&mut self.reported_footnotes.borrow_mut(), footnote);
        }
        self.update_footnote_area();
    }

    /// Leaves a footnote for the next page.
    pub fn report_footnote(&self, footnote: &BoxRef) {
        remove(&mut self.page_footnotes.borrow_mut(), footnote);
        self.reported_footnotes.borrow_mut().push(footnote.clone());
        self.update_footnote_area();
    }

    fn update_footnote_area(&self) -> bool {
        let Some(area) = self.footnote_area.borrow().clone() else { return false };
        let is_in_column = self.is_in_column.get();
        let move_bottom = |height: f64| {
            if !is_in_column {
                self.page_bottom.set(self.page_bottom.get() + height);
            }
        };
        if !area.height.is_auto() {
            move_bottom(area.margin_height());
        }
        area.set_children(self.page_footnotes.borrow().clone());
        if !area.has_children() {
            area.height.set(0.0);
            move_bottom(-area.margin_height());
            return false;
        }
        let new = create_anonymous_boxes(area.deep_copy());
        let Some(page) = self.page.borrow().clone() else { return false };
        let laid = block::block_level_layout(self, &new, f64::NEG_INFINITY, None, &page, block::Options::default());
        let Some(new) = laid.new else { return false };
        area.height.set(new.height.get());
        move_bottom(-new.margin_height());
        let Some(last) = new.children().last().cloned() else { return false };
        last.position_y.get() + last.margin_height()
            > new.position_y.get() + new.margin_height() - new.margin.bottom()
    }
}
