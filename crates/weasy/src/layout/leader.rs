//! Leaders, which fill lines with dots.

use super::Context;
use crate::boxes::{BoxRef, PARENT};

/// The places of the leader and of the boxes that it is in.
fn find_leader(parent: &BoxRef) -> Option<(Vec<usize>, BoxRef)> {
    for (index, child) in parent.children().iter().enumerate() {
        if child.is_leader.get() {
            return Some((vec![index], child.clone()));
        }
        if child.is_a(PARENT)
            && let Some((mut path, leader)) = find_leader(child)
        {
            path.insert(0, index);
            return Some((path, leader));
        }
    }
    None
}

pub fn fill_leader(context: &Context, line: &BoxRef, containing: &BoxRef) {
    let Some((path, leader)) = find_leader(line) else { return };
    let mut extra_width = 0.0;
    if let Some(text) = leader.children().first() {
        let text_width = text.width.get();
        if text_width.is_nan() || text_width <= 0.0 {
            return;
        }
        let in_flow = line.children().iter().filter(|c| c.is_in_flow()).map(|c| c.margin_width()).collect::<Vec<_>>();
        extra_width = containing.width.get() - pyext::pysum(in_flow);
        for shape in context.shapes() {
            if shape.position_y.get() + shape.height.get() > line.position_y.get() {
                extra_width -= shape.width.get();
            }
        }
        let available_width = extra_width + text_width;
        line.width.set(containing.width.get());
        let count = (line.width.get() / text_width).floor().max(0.0) as usize;
        let mut position_x = line.position_x.get() + line.width.get();
        let start = leader.position_x.get();
        let mut children = Vec::new();
        for _ in 0..count {
            position_x -= text_width;
            if position_x < start || position_x + text_width > start + available_width {
                continue;
            }
            let copy = text.copy();
            copy.position_x.set(position_x);
            children.push(copy);
        }
        leader.set_children(children);
        if !line.is_ltr() {
            leader.translate(-extra_width, 0.0);
        }
    }
    let mut parent = line.clone();
    for index in path {
        let children = parent.children();
        for child in children[index + 1..].iter().filter(|child| child.is_in_flow()) {
            child.translate(if line.is_ltr() { extra_width } else { -extra_width }, 0.0);
        }
        parent = children[index].clone();
        parent.width.add(extra_width);
    }
}
