//! The boxes of the CSS box model.
//!
//! Layout changes boxes while others hold them, so they are shared and their
//! values are in cells. Lengths that are `auto` or not known yet are NaN.

pub mod build;
pub mod targets;
pub(crate) mod whitespace;

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::ops::Deref;
use std::rc::Rc;

use crate::css::property::Property as P;
use crate::css::style::{PageType, Style};
use crate::css::value::Value;
use crate::dom::Id;
use crate::images::Image;
use crate::layout::borders::Score;
use crate::matrix::Matrix;
use crate::text::layout::Shaped;

/// The names of counters and their values, the innermost last.
pub type Counters = HashMap<Rc<str>, Vec<i64>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Kind {
    Block,
    Line,
    Inline,
    Text,
    InlineBlock,
    BlockReplaced,
    InlineReplaced,
    Table,
    InlineTable,
    RowGroup,
    Row,
    ColumnGroup,
    Column,
    Cell,
    Caption,
    Page,
    Margin,
    FootnoteArea,
    Flex,
    InlineFlex,
    Grid,
    InlineGrid,
}

/// Kinds of boxes that share something.
#[derive(Debug, Clone, Copy)]
pub struct Class(u32);

const fn class(kinds: &[Kind]) -> Class {
    let (mut bits, mut i) = (0, 0);
    while i < kinds.len() {
        bits |= 1 << kinds[i] as u32;
        i += 1;
    }
    Class(bits)
}

pub const PARENT: Class = Class(!class(&[Kind::Text, Kind::BlockReplaced, Kind::InlineReplaced]).0);
pub const BLOCK_CONTAINER: Class =
    class(&[Kind::Block, Kind::InlineBlock, Kind::Cell, Kind::Caption, Kind::Margin, Kind::FootnoteArea]);
pub const BLOCK: Class = class(&[Kind::Block, Kind::Caption, Kind::FootnoteArea]);
pub const BLOCK_LEVEL: Class = class(&[
    Kind::Block,
    Kind::Caption,
    Kind::FootnoteArea,
    Kind::BlockReplaced,
    Kind::Table,
    Kind::InlineTable,
    Kind::Flex,
    Kind::Grid,
]);
pub const INLINE_LEVEL: Class =
    class(&[Kind::Inline, Kind::Text, Kind::InlineBlock, Kind::InlineReplaced, Kind::InlineFlex, Kind::InlineGrid]);
pub const ATOMIC_INLINE: Class = class(&[Kind::InlineBlock, Kind::InlineReplaced]);
pub const REPLACED: Class = class(&[Kind::BlockReplaced, Kind::InlineReplaced]);
pub const TABLE: Class = class(&[Kind::Table, Kind::InlineTable]);
pub const FLEX_CONTAINER: Class = class(&[Kind::Flex, Kind::InlineFlex]);
pub const GRID_CONTAINER: Class = class(&[Kind::Grid, Kind::InlineGrid]);
const PROPER_TABLE_CHILD: Class = class(&[Kind::RowGroup, Kind::Row, Kind::ColumnGroup, Kind::Column, Kind::Caption]);
const TABLE_PART: Class =
    class(&[Kind::RowGroup, Kind::Row, Kind::ColumnGroup, Kind::Column, Kind::Caption, Kind::Cell]);
const TABULAR_CONTAINER: Class = class(&[Kind::Table, Kind::InlineTable, Kind::RowGroup, Kind::Row]);

/// Stands for `auto`, and for what is not known.
pub const AUTO: f64 = f64::NAN;

/// A length that layout finds out.
#[derive(Debug, Clone)]
pub struct Num(Cell<f64>);

impl Default for Num {
    fn default() -> Num {
        Num(Cell::new(AUTO))
    }
}

impl Num {
    pub fn get(&self) -> f64 {
        self.0.get()
    }

    pub fn set(&self, value: f64) {
        self.0.set(value);
    }

    pub fn add(&self, value: f64) {
        self.0.set(self.0.get() + value);
    }

    pub fn is_auto(&self) -> bool {
        self.0.get().is_nan()
    }

    /// Sets `auto` to a value.
    pub fn set_if_auto(&self, value: f64) {
        if self.is_auto() {
            self.0.set(value);
        }
    }

    pub fn or(&self, value: f64) -> f64 {
        if self.is_auto() { value } else { self.get() }
    }
}

pub const TOP: usize = 0;
pub const RIGHT: usize = 1;
pub const BOTTOM: usize = 2;
pub const LEFT: usize = 3;

/// Four lengths, in the order of CSS.
#[derive(Debug, Clone, Default)]
pub struct Sides(pub [Num; 4]);

impl Sides {
    pub fn top(&self) -> f64 {
        self.0[TOP].get()
    }

    pub fn right(&self) -> f64 {
        self.0[RIGHT].get()
    }

    pub fn bottom(&self) -> f64 {
        self.0[BOTTOM].get()
    }

    pub fn left(&self) -> f64 {
        self.0[LEFT].get()
    }

    /// Left and right.
    pub fn x(&self) -> f64 {
        self.left() + self.right()
    }

    /// Top and bottom.
    pub fn y(&self) -> f64 {
        self.top() + self.bottom()
    }

    pub fn set(&self, side: usize, value: f64) {
        self.0[side].set(value);
    }

    pub fn get(&self, side: usize) -> f64 {
        self.0[side].get()
    }

    fn zero() -> Sides {
        let sides = Sides::default();
        for side in &sides.0 {
            side.set(0.0);
        }
        sides
    }
}

/// Where to go on with a box that is split: the children, and where to go on
/// in each of them.
pub type Skip = Option<Rc<Stack>>;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stack(pub Vec<(usize, Skip)>);

/// To go on at one child.
pub fn at(index: usize, inner: Skip) -> Skip {
    Some(Rc::new(Stack(vec![(index, inner)])))
}

/// The child to go on with, and where in it.
pub fn first_of(skip: &Skip) -> (usize, Skip) {
    skip.as_ref().and_then(|s| s.0.first().cloned()).unwrap_or_default()
}

impl Stack {
    pub fn get(&self, index: usize) -> Option<&Skip> {
        self.0.iter().find(|(i, _)| *i == index).map(|(_, skip)| skip)
    }
}

/// A line of a border: its style, width and colour.
pub type BorderLine = (Rc<str>, f64, crate::css::color::Color);

/// The borders between the cells of a table: the vertical and the horizontal
/// ones, by row.
#[derive(Debug, Clone, Default)]
pub struct BorderGrid {
    pub vertical: Vec<Vec<(BorderLine, Score)>>,
    pub horizontal: Vec<Vec<(BorderLine, Score)>>,
}

pub type StringSets = Rc<RefCell<Vec<(Rc<str>, String)>>>;

#[derive(Debug, Clone, Default)]
pub struct Table {
    pub column_groups: Vec<BoxRef>,
    pub borders: Option<Rc<BorderGrid>>,
    pub column_widths: Rc<[f64]>,
    pub column_positions: Vec<f64>,
    pub skipped_rows: usize,
    pub skips_border_top: bool,
    pub skips_border_bottom: bool,
}

#[derive(Debug, Clone)]
pub struct BoxData {
    pub kind: Kind,
    /// The name of the element, and of the part of it that this is.
    pub tag: Rc<str>,
    /// Pages have none.
    pub element: Option<Id>,
    style: RefCell<Style>,
    children: RefCell<Rc<Vec<BoxRef>>>,
    pub text: RefCell<Rc<str>>,
    pub image: Option<Rc<Image>>,

    /// The sides without margins, paddings and borders, because the box goes
    /// on elsewhere. Copies share them.
    removed_sides: RefCell<Rc<Cell<u8>>>,
    pub has_leading_space: Cell<bool>,
    pub has_trailing_space: Cell<bool>,
    pub is_table_wrapper: Cell<bool>,
    pub is_flex_item: Cell<bool>,
    pub is_grid_item: Cell<bool>,
    pub is_root: Cell<bool>,
    pub is_column: Cell<bool>,
    pub is_leader: Cell<bool>,
    pub is_header: Cell<bool>,
    pub is_footer: Cell<bool>,

    pub bookmark_label: RefCell<Option<Rc<str>>>,
    pub string_set: RefCell<Option<StringSets>>,
    pub footnote: RefCell<Option<BoxRef>>,
    pub counters: RefCell<Option<Rc<Counters>>>,
    /// The address of the box whose counters are missing.
    pub missing_link: Cell<usize>,
    pub first_letter_style: RefCell<Option<Style>>,
    pub first_line_style: RefCell<Option<Style>>,

    pub position_x: Num,
    pub position_y: Num,
    pub width: Num,
    pub height: Num,
    pub min_width: Num,
    pub min_height: Num,
    pub max_width: Num,
    pub max_height: Num,
    pub margin: Sides,
    pub padding: Sides,
    pub border: Sides,
    pub inset: Sides,
    /// The radii of the corners, from the top left one clockwise. NaN until
    /// backgrounds are laid out.
    pub radii: Cell<[(f64, f64); 4]>,
    pub baseline: Num,
    pub text_indent: Num,
    pub clearance: Num,

    /// The place in the parent before layout.
    pub index: Cell<usize>,
    pub resume_at: RefCell<Skip>,
    pub shaped: RefCell<Rc<Shaped>>,
    pub justification_spacing: Cell<f64>,
    /// `clip` or `ellipsis`, for lines.
    pub text_overflow: RefCell<Value>,
    pub block_ellipsis: RefCell<Value>,

    pub grid_x: Cell<usize>,
    pub colspan: Cell<usize>,
    pub rowspan: Cell<usize>,
    pub table: RefCell<Rc<Table>>,
    pub content_height: Num,
    pub computed_height: Num,
    pub is_empty: Cell<bool>,
    pub vertical_align: RefCell<Value>,

    pub page_type: Option<Rc<PageType>>,
    /// The name of a margin box.
    pub at_keyword: Option<Rc<str>>,
    pub fixed_boxes: RefCell<Vec<BoxRef>>,
    pub viewport_overflow: RefCell<Value>,
    pub background: RefCell<Option<Rc<crate::layout::background::Background>>>,
    pub canvas_background: RefCell<Option<Rc<crate::layout::background::Background>>>,
    pub border_image: RefCell<Option<Rc<Image>>>,
    pub mask_border_image: RefCell<Option<Rc<Image>>>,
    /// The cells that start in a column.
    pub cells: RefCell<Vec<BoxRef>>,
    /// How `transform` moves it on its page.
    pub transformation: Cell<Option<Matrix>>,
}

/// A box, or the place of one that is out of the flow. Such a place looks
/// like its box, but is of no kind.
#[derive(Debug, Clone)]
pub enum BoxRef {
    Box(Rc<BoxData>),
    Placeholder(Rc<Placeholder>),
}

#[derive(Debug)]
pub struct Placeholder {
    pub original: BoxRef,
    pub laid_out: OnceCell<BoxRef>,
}

impl Deref for BoxRef {
    type Target = BoxData;

    fn deref(&self) -> &BoxData {
        match self {
            BoxRef::Box(data) => data,
            BoxRef::Placeholder(placeholder) => placeholder.laid_out.get().unwrap_or(&placeholder.original),
        }
    }
}

/// Boxes are equal if they are the same.
impl PartialEq for BoxRef {
    fn eq(&self, other: &BoxRef) -> bool {
        self.address() == other.address()
    }
}

impl Eq for BoxRef {}

impl std::hash::Hash for BoxRef {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.address().hash(state);
    }
}

impl BoxData {
    pub fn style(&self) -> Style {
        self.style.borrow().clone()
    }

    pub fn set_style(&self, style: Style) {
        *self.style.borrow_mut() = style;
    }

    pub fn get(&self, property: P) -> Value {
        self.style.borrow().get(property)
    }

    pub fn is(&self, property: P, text: &str) -> bool {
        self.style.borrow().is(property, text)
    }

    pub fn is_any(&self, property: P, texts: &[&str]) -> bool {
        self.style.borrow().get(property).is_any(texts)
    }

    /// All children, that later changes do not touch.
    pub fn children(&self) -> Rc<Vec<BoxRef>> {
        self.children.borrow().clone()
    }

    pub fn has_children(&self) -> bool {
        !self.children.borrow().is_empty()
    }

    pub fn set_children(&self, children: Vec<BoxRef>) {
        *self.children.borrow_mut() = Rc::new(children);
    }

    pub fn edit_children(&self, edit: impl FnOnce(&mut Vec<BoxRef>)) {
        edit(Rc::make_mut(&mut self.children.borrow_mut()));
    }

    pub fn text(&self) -> Rc<str> {
        self.text.borrow().clone()
    }

    pub fn set_text(&self, text: &str) {
        *self.text.borrow_mut() = text.into();
    }

    pub fn table(&self) -> Rc<Table> {
        self.table.borrow().clone()
    }

    pub fn edit_table(&self, edit: impl FnOnce(&mut Table)) {
        edit(Rc::make_mut(&mut self.table.borrow_mut()));
    }

    pub fn is_ltr(&self) -> bool {
        self.is(P::Direction, "ltr")
    }

    // Widths and heights.

    pub fn padding_width(&self) -> f64 {
        self.width.get() + self.padding.left() + self.padding.right()
    }

    pub fn padding_height(&self) -> f64 {
        self.height.get() + self.padding.top() + self.padding.bottom()
    }

    pub fn border_width(&self) -> f64 {
        self.padding_width() + self.border.left() + self.border.right()
    }

    pub fn border_height(&self) -> f64 {
        self.padding_height() + self.border.top() + self.border.bottom()
    }

    pub fn margin_width(&self) -> f64 {
        self.border_width() + self.margin.left() + self.margin.right()
    }

    pub fn margin_height(&self) -> f64 {
        self.border_height() + self.margin.top() + self.margin.bottom()
    }

    // Where the parts start.

    pub fn content_box_x(&self) -> f64 {
        self.position_x.get() + self.margin.left() + self.padding.left() + self.border.left()
    }

    pub fn content_box_y(&self) -> f64 {
        self.position_y.get() + self.margin.top() + self.padding.top() + self.border.top()
    }

    pub fn padding_box_x(&self) -> f64 {
        self.position_x.get() + self.margin.left() + self.border.left()
    }

    pub fn padding_box_y(&self) -> f64 {
        self.position_y.get() + self.margin.top() + self.border.top()
    }

    pub fn border_box_x(&self) -> f64 {
        self.position_x.get() + self.margin.left()
    }

    pub fn border_box_y(&self) -> f64 {
        self.position_y.get() + self.margin.top()
    }

    /// The area for links.
    pub fn hit_area(&self) -> [f64; 4] {
        if self.kind == Kind::Inline {
            [self.border_box_x(), self.position_y.get(), self.border_width(), self.margin_height()]
        } else {
            [self.border_box_x(), self.border_box_y(), self.border_width(), self.border_height()]
        }
    }

    // How the box takes part in the layout.

    pub fn is_floated(&self) -> bool {
        self.is_any(P::Float, &["left", "right"])
    }

    pub fn is_footnote(&self) -> bool {
        self.is(P::Float, "footnote")
    }

    pub fn is_absolute(&self) -> bool {
        self.is_any(P::Position, &["absolute", "fixed"])
    }

    pub fn is_running(&self) -> bool {
        self.get(P::Position).at(0).is("running()")
    }

    pub fn is_in_flow(&self) -> bool {
        !(self.is_floated() || self.is_absolute() || self.is_running() || self.is_footnote())
    }

    fn reset_side(&self, side: usize) {
        let removed = self.removed_sides.borrow();
        removed.set(removed.get() | 1 << side);
        for sides in [&self.margin, &self.padding, &self.border] {
            sides.set(side, 0.0);
        }
    }

    pub fn is_side_removed(&self, side: usize) -> bool {
        self.removed_sides.borrow().get() & 1 << side != 0
    }

    pub fn removed_sides(&self) -> u8 {
        self.removed_sides.borrow().get()
    }

    /// Removes the edges where the box goes on from before or goes on later.
    pub fn remove_decoration(&self, start: bool, end: bool) {
        if !(start || end) || self.is(P::BoxDecorationBreak, "clone") {
            return;
        }
        let (first, last) = match self.kind {
            Kind::Inline | Kind::Text | Kind::InlineBlock | Kind::InlineReplaced => {
                if self.is_ltr() {
                    (LEFT, RIGHT)
                } else {
                    (RIGHT, LEFT)
                }
            }
            _ => (TOP, BOTTOM),
        };
        if start {
            self.reset_side(first);
        }
        if end {
            self.reset_side(last);
        }
    }

    /// How many columns a column or a group of them stands for.
    pub fn span(&self) -> usize {
        if self.kind == Kind::ColumnGroup && self.has_children() {
            return self.children.borrow().len();
        }
        self.span_attribute("span").map_or(1, |span| span.max(1)) as usize
    }

    fn span_attribute(&self, name: &str) -> Option<i64> {
        let style = self.style();
        let text = style.context.dom.attribute(self.element?, name)?;
        parse_int(pyext::strip(text)).map(|span| span.min(100_000))
    }
}

/// `int(text)` for stripped text. Large numbers are limited.
fn parse_int(text: &str) -> Option<i64> {
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    let is_number = digits.split('_').all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()));
    if !is_number {
        return None;
    }
    let number = digits.replace('_', "").parse::<i64>().unwrap_or(i64::MAX);
    Some(if text.starts_with('-') { -number } else { number })
}

impl BoxRef {
    pub fn new(kind: Kind, tag: &Rc<str>, style: Style, element: Option<Id>, children: Vec<BoxRef>) -> BoxRef {
        BoxRef::Box(Rc::new(BoxRef::data(kind, tag, style, element, children)))
    }

    fn data(kind: Kind, tag: &Rc<str>, style: Style, element: Option<Id>, children: Vec<BoxRef>) -> BoxData {
        let word = |text: &str| RefCell::new(Value::Word(text.into()));
        let is_column = matches!(kind, Kind::Column | Kind::ColumnGroup);
        let sides = || if is_column { Sides::zero() } else { Sides::default() };
        let mut data = BoxData {
            kind,
            tag: tag.clone(),
            element,
            style: RefCell::new(style),
            children: RefCell::new(Rc::new(children)),
            text: RefCell::new("".into()),
            image: None,
            removed_sides: RefCell::default(),
            has_leading_space: Cell::default(),
            has_trailing_space: Cell::default(),
            is_table_wrapper: Cell::default(),
            is_flex_item: Cell::default(),
            is_grid_item: Cell::default(),
            is_root: Cell::default(),
            is_column: Cell::default(),
            is_leader: Cell::default(),
            is_header: Cell::default(),
            is_footer: Cell::default(),
            bookmark_label: RefCell::default(),
            string_set: RefCell::default(),
            footnote: RefCell::default(),
            counters: RefCell::default(),
            missing_link: Cell::default(),
            first_letter_style: RefCell::default(),
            first_line_style: RefCell::default(),
            position_x: Num::default(),
            position_y: Num::default(),
            width: Num::default(),
            height: Num::default(),
            min_width: Num::default(),
            min_height: Num::default(),
            max_width: Num::default(),
            max_height: Num::default(),
            margin: sides(),
            padding: sides(),
            border: Sides::default(),
            inset: Sides::default(),
            radii: Cell::new([(f64::NAN, 0.0); 4]),
            baseline: Num::default(),
            text_indent: Num::default(),
            clearance: Num::default(),
            index: Cell::default(),
            resume_at: RefCell::default(),
            shaped: RefCell::default(),
            justification_spacing: Cell::default(),
            text_overflow: word("clip"),
            block_ellipsis: word("none"),
            grid_x: Cell::default(),
            colspan: Cell::new(1),
            rowspan: Cell::new(1),
            table: RefCell::default(),
            content_height: Num::default(),
            computed_height: Num::default(),
            is_empty: Cell::default(),
            vertical_align: word(""),
            page_type: None,
            at_keyword: None,
            fixed_boxes: RefCell::default(),
            viewport_overflow: word("visible"),
            background: RefCell::default(),
            canvas_background: RefCell::default(),
            border_image: RefCell::default(),
            mask_border_image: RefCell::default(),
            cells: RefCell::default(),
            transformation: Cell::default(),
        };
        if kind == Kind::Cell {
            data.colspan = Cell::new(data.span_attribute("colspan").map_or(1, |s| s.max(1)) as usize);
            data.rowspan = Cell::new(data.span_attribute("rowspan").map_or(1, |s| s.max(0)) as usize);
        }
        data
    }

    pub fn page(page_type: PageType, style: Style) -> BoxRef {
        let mut data = BoxRef::data(Kind::Page, &"".into(), style, None, Vec::new());
        data.page_type = Some(Rc::new(page_type));
        BoxRef::Box(Rc::new(data))
    }

    pub fn margin_box(at_keyword: &str, style: Style) -> BoxRef {
        let mut data = BoxRef::data(Kind::Margin, &"".into(), style, None, Vec::new());
        data.at_keyword = Some(at_keyword.into());
        BoxRef::Box(Rc::new(data))
    }

    pub fn replaced(kind: Kind, tag: &Rc<str>, style: Style, element: Option<Id>, image: Rc<Image>) -> BoxRef {
        let mut data = BoxRef::data(kind, tag, style, element, Vec::new());
        data.image = Some(image);
        BoxRef::Box(Rc::new(data))
    }

    /// A box that no element asked for.
    pub fn anonymous(kind: Kind, parent: &BoxRef, children: Vec<BoxRef>) -> BoxRef {
        let new = BoxRef::new(kind, &parent.tag, Style::anonymous(&parent.style()), parent.element, children);
        if kind == Kind::Line && !parent.is(P::Overflow, "visible") {
            *new.text_overflow.borrow_mut() = parent.get(P::TextOverflow);
        }
        new
    }

    pub fn anonymous_text(parent: &BoxRef, text: &str) -> BoxRef {
        let new = BoxRef::anonymous(Kind::Text, parent, Vec::new());
        new.set_text(text);
        new
    }

    pub fn anonymous_image(parent: &BoxRef, image: Rc<Image>) -> BoxRef {
        let style = Style::anonymous(&parent.style());
        BoxRef::replaced(Kind::InlineReplaced, &parent.tag, style, parent.element, image)
    }

    pub fn placeholder(self) -> BoxRef {
        BoxRef::Placeholder(Rc::new(Placeholder { original: self, laid_out: OnceCell::new() }))
    }

    pub fn is_placeholder(&self) -> bool {
        matches!(self, BoxRef::Placeholder(_))
    }

    pub fn as_placeholder(&self) -> Option<&Rc<Placeholder>> {
        if let BoxRef::Placeholder(placeholder) = self { Some(placeholder) } else { None }
    }

    /// The box itself, or the one that a placeholder stands for.
    pub fn real(&self) -> BoxRef {
        match self {
            BoxRef::Box(_) => self.clone(),
            BoxRef::Placeholder(placeholder) => placeholder.laid_out.get().unwrap_or(&placeholder.original).clone(),
        }
    }

    pub fn address(&self) -> usize {
        match self {
            BoxRef::Box(data) => Rc::as_ptr(data) as usize,
            BoxRef::Placeholder(placeholder) => Rc::as_ptr(placeholder) as usize,
        }
    }

    pub fn is_a(&self, class: Class) -> bool {
        match self {
            BoxRef::Box(data) => class.0 & 1 << data.kind as u32 != 0,
            BoxRef::Placeholder(_) => false,
        }
    }

    pub fn is_kind(&self, kind: Kind) -> bool {
        matches!(self, BoxRef::Box(data) if data.kind == kind)
    }

    pub fn is_line(&self) -> bool {
        self.is_kind(Kind::Line)
    }

    pub fn is_text(&self) -> bool {
        self.is_kind(Kind::Text)
    }

    pub fn copy(&self) -> BoxRef {
        match self {
            BoxRef::Box(data) => BoxRef::Box(Rc::new(BoxData::clone(data))),
            BoxRef::Placeholder(placeholder) => {
                let is_done = placeholder.laid_out.get().is_some();
                let inner = self.real().copy();
                let new = inner.clone().placeholder();
                if is_done && let BoxRef::Placeholder(new) = &new {
                    let _ = new.laid_out.set(inner);
                }
                new
            }
        }
    }

    pub fn copy_with_children(&self, children: Vec<BoxRef>) -> BoxRef {
        let new = self.copy();
        new.set_children(children);
        // The new box keeps the sides that were removed.
        *self.removed_sides.borrow_mut() = Rc::default();
        new
    }

    pub fn copy_with_text(&self, text: &str) -> BoxRef {
        let new = self.copy();
        new.set_text(text);
        new
    }

    /// Copies the box and what is in it.
    pub fn deep_copy(&self) -> BoxRef {
        // Placeholders give way to what they stand for.
        let real = self.real();
        let new = real.copy();
        if real.is_a(PARENT) {
            new.set_children(real.children().iter().map(BoxRef::deep_copy).collect());
        }
        new
    }

    /// The box and all that are in it. What placeholders stand for has no
    /// more boxes in it, unless `with_placeholders`.
    pub fn descendants(&self, with_placeholders: bool) -> Vec<BoxRef> {
        let mut all = vec![self.clone()];
        let mut stack: Vec<BoxRef> = self.children().iter().rev().cloned().collect();
        while let Some(child) = stack.pop() {
            if with_placeholders || !child.is_placeholder() {
                stack.extend(child.children().iter().rev().cloned());
                all.push(child.real());
            } else {
                all.push(child);
            }
        }
        all
    }

    pub fn translate(&self, dx: f64, dy: f64) {
        self.move_by(dx, dy, false);
    }

    /// Moves the box and what is in it.
    pub fn move_by(&self, dx: f64, dy: f64, ignores_floats: bool) {
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        if let BoxRef::Placeholder(placeholder) = self {
            match placeholder.laid_out.get() {
                Some(new) => new.move_by(dx, dy, ignores_floats),
                None => {
                    // What is in it has no position yet.
                    self.position_x.add(dx);
                    self.position_y.add(dy);
                }
            }
            return;
        }
        if self.is_a(TABLE) {
            self.edit_table(|table| table.column_positions.iter_mut().for_each(|x| *x += dx));
        }
        self.position_x.add(dx);
        self.position_y.add(dy);
        for child in self.all_children() {
            if !(ignores_floats && child.is_floated()) {
                child.move_by(dx, dy, ignores_floats);
            }
        }
    }

    /// The children, and the columns of tables.
    pub fn all_children(&self) -> Vec<BoxRef> {
        let mut children = self.children().to_vec();
        if self.is_a(TABLE) {
            children.extend(self.table().column_groups.iter().cloned());
        }
        children
    }

    /// Whether it cannot be split between pages.
    pub fn is_monolithic(&self) -> bool {
        self.is_a(ATOMIC_INLINE)
            || self.is_a(REPLACED)
            || self.is_any(P::Overflow, &["auto", "scroll"])
            || self.is(P::Overflow, "hidden") && !self.is(P::Height, "auto")
    }

    pub fn establishes_formatting_context(&self) -> bool {
        self.is_floated()
            || self.is_absolute()
            || self.is_column.get()
            || self.is_a(BLOCK_CONTAINER) && !self.is_a(BLOCK)
            || self.is_a(BLOCK) && !self.is(P::Overflow, "visible")
            || self.get(P::Display).has("flow-root")
    }

    /// The names of the first and of the last page of the box.
    pub fn page_values(&self) -> (Rc<str>, Rc<str>) {
        let own: Rc<str> = self.get(P::Page).text().into();
        let (mut start, mut end) = (own.clone(), own);
        if !self.is_a(PARENT) || self.is_a(TABLE) {
            return (start, end);
        }
        let children = self.children();
        let mut in_flow = children.iter().filter(|c| c.is_in_flow());
        if let Some(first) = in_flow.next() {
            let (first, only) = first.page_values();
            let last = in_flow.next_back().map_or(only, |last| last.page_values().1);
            if !first.is_empty() {
                start = first;
            }
            if !last.is_empty() {
                end = last;
            }
        }
        (start, end)
    }

    /// The table in the box that wraps it.
    pub fn wrapped_table(&self) -> Option<BoxRef> {
        self.children().iter().find(|c| c.is_a(TABLE)).cloned()
    }

    /// The box with rounded corners, less these widths of its edges.
    pub fn rounded_box(&self, [top, right, bottom, left]: [f64; 4]) -> Rounded {
        let [tl, tr, br, bl] = self.radii.get();
        let less = |(x, y): (f64, f64), dx: f64, dy: f64| ((x - dx).max(0.0), (y - dy).max(0.0));
        let mut radii = [less(tl, left, top), less(tr, right, top), less(br, right, bottom), less(bl, left, bottom)];
        let width = self.border_width() - left - right;
        let height = self.border_height() - top - bottom;
        let [tl, tr, br, bl] = radii;
        let mut ratio = 1.0_f64;
        for (extent, sum) in [(width, tl.0 + tr.0), (width, bl.0 + br.0), (height, tl.1 + bl.1), (height, tr.1 + br.1)]
        {
            if sum > 0.0 {
                ratio = ratio.min(extent / sum);
            }
        }
        for radius in &mut radii {
            *radius = (radius.0 * ratio, radius.1 * ratio);
        }
        Rounded { x: self.border_box_x() + left, y: self.border_box_y() + top, width, height, radii }
    }

    pub fn rounded_box_ratio(&self, ratio: f64) -> Rounded {
        self.rounded_box([TOP, RIGHT, BOTTOM, LEFT].map(|side| self.border.get(side) * ratio))
    }

    pub fn rounded_padding_box(&self) -> Rounded {
        self.rounded_box_ratio(1.0)
    }

    pub fn rounded_border_box(&self) -> Rounded {
        self.rounded_box([0.0; 4])
    }

    pub fn rounded_content_box(&self) -> Rounded {
        self.rounded_box([TOP, RIGHT, BOTTOM, LEFT].map(|side| self.border.get(side) + self.padding.get(side)))
    }
}

/// A rectangle with rounded corners.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rounded {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub radii: [(f64, f64); 4],
}
