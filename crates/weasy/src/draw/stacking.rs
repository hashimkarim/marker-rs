//! In which order boxes are drawn.
//! See <https://www.w3.org/TR/CSS2/zindex.html>

use std::rc::Rc;

use crate::boxes::{BLOCK_LEVEL, BoxRef, Kind, PARENT};
use crate::css::property::Property as P;

/// A box with what is drawn as a part of it.
pub struct Part {
    pub new: BoxRef,
    pub children: Vec<Child>,
}

pub enum Child {
    Part(Rc<Part>),
    /// An atomic box in a line.
    Context(Box<Context>),
}

/// Boxes that are drawn together.
pub struct Context {
    pub part: Rc<Part>,
    /// In the flow, not positioned.
    pub blocks: Vec<Rc<Part>>,
    pub floats: Vec<Context>,
    pub blocks_and_cells: Vec<Rc<Part>>,
    /// Contexts in this one, by z-index and then by their order.
    pub others: Vec<Context>,
    z_index: i64,
}

impl Part {
    pub fn parts(&self) -> impl Iterator<Item = &Rc<Part>> {
        self.children.iter().filter_map(|child| if let Child::Part(part) = child { Some(part) } else { None })
    }
}

impl Context {
    fn new(part: Rc<Part>, mut others: Vec<Context>) -> Context {
        others.sort_by_key(|context| context.z_index);
        let z_index = part.new.get(P::ZIndex).as_int().unwrap_or(0);
        Context { part, blocks: Vec::new(), floats: Vec::new(), blocks_and_cells: Vec::new(), others, z_index }
    }

    /// The contexts below, at and above the level of this one.
    pub fn levels(&self) -> [&[Context]; 3] {
        let start = self.others.partition_point(|context| context.z_index < 0);
        let end = self.others.partition_point(|context| context.z_index <= 0);
        [&self.others[..start], &self.others[start..end], &self.others[end..]]
    }

    pub fn of_page(page: &BoxRef) -> Context {
        let children = page.children().iter().map(|child| Context::of_box(&child.real(), None)).collect();
        Context::new(Rc::new(Part { new: page.clone(), children: Vec::new() }), children)
    }

    /// The context of a box. Contexts in it go to `outer` if there is one.
    fn of_box(new: &BoxRef, outer: Option<&mut Vec<Context>>) -> Context {
        let mut own = Vec::new();
        let mut found = Found::default();
        let part = found.part(new, outer.unwrap_or(&mut own));
        let Found { blocks, floats, blocks_and_cells } = found;
        Context { blocks, floats, blocks_and_cells, ..Context::new(part, own) }
    }
}

#[derive(Default)]
struct Found {
    blocks: Vec<Rc<Part>>,
    floats: Vec<Context>,
    blocks_and_cells: Vec<Rc<Part>>,
}

impl Found {
    fn part(&mut self, new: &BoxRef, contexts: &mut Vec<Context>) -> Rc<Part> {
        let children = if new.is_a(PARENT) { new.children() } else { Rc::default() };
        let children = children.iter().filter_map(|child| self.dispatch(&child.real(), contexts)).collect();
        Rc::new(Part { new: new.clone(), children })
    }

    fn dispatch(&mut self, new: &BoxRef, contexts: &mut Vec<Context>) -> Option<Child> {
        let is_static = new.is(P::Position, "static");
        let has_z_index = !new.is(P::ZIndex, "auto");
        let transform = new.get(P::Transform);
        if has_z_index && (!is_static || new.is_grid_item.get())
            || new.get(P::Opacity).num() < 1.0
            || !(transform.is("none") || transform.items().is_empty())
            || !new.is(P::Overflow, "visible")
        {
            contexts.push(Context::of_box(new, None));
            return None;
        }
        if !is_static {
            // Other contexts in it are drawn after it, not in it.
            let index = contexts.len();
            let context = Context::of_box(new, Some(contexts));
            contexts.insert(index, context);
            return None;
        }
        if new.is_floated() {
            let context = Context::of_box(new, Some(contexts));
            self.floats.push(context);
            return None;
        }
        if matches!(new.kind, Kind::InlineBlock | Kind::InlineFlex | Kind::InlineGrid) {
            return Some(Child::Context(Box::new(Context::of_box(new, Some(contexts)))));
        }
        let (block_at, cell_at) = (self.blocks.len(), self.blocks_and_cells.len());
        let part = self.part(new, contexts);
        if new.is_a(BLOCK_LEVEL) {
            self.blocks.insert(block_at, part.clone());
        }
        if new.is_a(BLOCK_LEVEL) || new.is_kind(Kind::Cell) {
            self.blocks_and_cells.insert(cell_at, part.clone());
        }
        Some(Child::Part(part))
    }
}
