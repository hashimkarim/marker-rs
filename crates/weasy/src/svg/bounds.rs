//! The areas that shapes cover.

use std::f64::consts::PI;
use std::rc::Rc;

use pyext::strip;

use super::path::{self, take_character, take_letter, take_rotation, take_word};
use super::utils::{divide, next_pair, normalize, stop};
use super::{Node, Outcome, Svg, paint_of};

/// The position and the size.
pub type Bounds = [f64; 4];

pub const EMPTY: Bounds = [f64::INFINITY, f64::INFINITY, 0.0, 0.0];

pub fn is_valid(bounds: Bounds) -> bool {
    !(bounds[0] + bounds[1]).is_infinite()
}

pub fn extend([mut left, mut top, width, height]: Bounds, points: &[(f64, f64)]) -> Bounds {
    let end = |start: f64, size: f64| if start.is_infinite() { f64::NEG_INFINITY } else { start + size };
    let (mut right, mut bottom) = (end(left, width), end(top, height));
    for (x, y) in points {
        left = left.min(*x);
        top = top.min(*y);
        right = right.max(*x);
        bottom = bottom.max(*y);
    }
    [left, top, right - left, bottom - top]
}

/// Adds a whole area to another one.
pub fn join(bounds: Bounds, [x, y, width, height]: Bounds) -> Bounds {
    extend(bounds, &[(x, y), (x + width, y + height)])
}

impl Svg {
    /// What a node covers, as far as it is known.
    pub fn bounds(&self, node: &Rc<Node>, font_size: f64, with_stroke: bool) -> Outcome<Option<Bounds>> {
        if with_stroke || node.bounds.get().is_none() {
            let bounds = self.find_bounds(node, font_size, with_stroke)?;
            if is_valid(bounds) && bounds[2] != 0.0 && bounds[3] != 0.0 {
                if with_stroke {
                    return Ok(Some(bounds));
                }
                node.bounds.set(Some(bounds));
            }
        }
        Ok(node.bounds.get())
    }

    pub fn find_bounds(&self, node: &Rc<Node>, font_size: f64, with_stroke: bool) -> Outcome<Bounds> {
        let tag = node.tag();
        let bounds = match &*tag {
            "rect" => {
                let (x, y) = self.point_of(node, "x", "y", font_size)?;
                let (width, height) = self.point_of(node, "width", "height", font_size)?;
                [x, y, width, height]
            }
            "circle" => {
                let (x, y) = self.point_of(node, "cx", "cy", font_size)?;
                let r = self.length(node.get("r").as_deref(), font_size)?;
                [x - r, y - r, 2.0 * r, 2.0 * r]
            }
            "ellipse" => {
                let (rx, ry) = self.point_of(node, "rx", "ry", font_size)?;
                let (x, y) = self.point_of(node, "cx", "cy", font_size)?;
                [x - rx, y - ry, 2.0 * rx, 2.0 * ry]
            }
            "line" => {
                let (x1, y1) = self.point_of(node, "x1", "y1", font_size)?;
                let (x2, y2) = self.point_of(node, "x2", "y2", font_size)?;
                let (x, y) = (x1.min(x2), y1.min(y2));
                [x, y, x1.max(x2) - x, y1.max(y2) - y]
            }
            "polyline" | "polygon" => {
                let text = normalize(&node.get("points").unwrap_or_default());
                let mut rest = text.as_str();
                let mut points = Vec::new();
                while !rest.is_empty() {
                    let (x, y) = next_pair(&mut rest)?;
                    points.push(self.point(Some(x), Some(y), font_size)?);
                }
                if points.is_empty() {
                    return stop("not enough values to unpack (expected 2, got 0)");
                }
                extend(EMPTY, &points)
            }
            "path" => self.path_bounds(node, font_size)?,
            "g" | "marker" => {
                let mut all = EMPTY;
                let children = node.children();
                while let Some(child) = children.next()? {
                    if let Some(bounds) = self.bounds(&child, font_size, true)?.filter(|b| is_valid(*b)) {
                        all = join(all, bounds);
                    }
                }
                all
            }
            // Those of texts are not known yet.
            _ => EMPTY,
        };
        if !is_valid(bounds) {
            return Ok(EMPTY);
        }
        if with_stroke && &*tag != "g" {
            let (source, color) = paint_of(node.get("stroke").as_deref());
            if color.is_some() || source.is_some_and(|s| !s.is_empty()) {
                let width = self.length(Some(node.get("stroke-width").as_deref().unwrap_or("1px")), font_size)?;
                let [x, y, w, h] = bounds;
                return Ok([x - width / 2.0, y - width / 2.0, w + width, h + width]);
            }
        }
        Ok(bounds)
    }

    fn path_bounds(&self, node: &Node, font_size: f64) -> Outcome<Bounds> {
        let data = path::read(node);
        let mut rest = data.as_str();
        let mut bounds = EMPTY;
        let (mut x, mut y) = (0.0, 0.0);
        let mut letter = 'M';
        while !rest.is_empty() {
            rest = strip(rest);
            if let Some(new) = take_letter(&mut rest) {
                letter = new;
            }
            let (from_x, from_y) = if letter.is_ascii_lowercase() { (x, y) } else { (0.0, 0.0) };
            let point = |rest: &mut &str| -> Outcome<(f64, f64)> {
                let (x, y) = next_pair(rest)?;
                let (x, y) = self.point(Some(x), Some(y), font_size)?;
                Ok((x + from_x, y + from_y))
            };
            match letter.to_ascii_lowercase() {
                'a' => {
                    let (rx, ry) = next_pair(&mut rest)?;
                    let (rx, ry) = self.point(Some(rx), Some(ry), font_size)?;
                    let rotation = take_rotation(&mut rest)?;
                    let mut flag = || loop {
                        // Until there is a digit.
                        match take_character(&mut rest) {
                            Ok(c) if c.is_ascii_digit() => return Ok(c != '0'),
                            Ok('+' | '-') => {}
                            Ok(_) => return stop("invalid literal for int()"),
                            Err(error) => return Err(error),
                        }
                    };
                    let (is_large, is_sweep) = (flag()?, flag()?);
                    let end = point(&mut rest)?;
                    let arc = arc_bounds((x, y), (rx, ry), rotation, is_large, is_sweep, end)?;
                    bounds = join(bounds, arc);
                    (x, y) = end;
                }
                'c' => {
                    let points = [point(&mut rest)?, point(&mut rest)?, point(&mut rest)?];
                    bounds = extend(bounds, &points);
                    (x, y) = points[2];
                }
                'h' => {
                    x = self.point(Some(take_word(&mut rest)), None, font_size)?.0 + from_x;
                    bounds = extend(bounds, &[(x, y)]);
                }
                'v' => {
                    y = self.point(None, Some(take_word(&mut rest)), font_size)?.1 + from_y;
                    bounds = extend(bounds, &[(x, y)]);
                }
                'l' | 'm' | 't' => {
                    (x, y) = point(&mut rest)?;
                    bounds = extend(bounds, &[(x, y)]);
                }
                'q' | 's' => {
                    let points = [point(&mut rest)?, point(&mut rest)?];
                    bounds = extend(bounds, &points);
                    (x, y) = points[1];
                }
                // Numbers after the end of a path would be read forever.
                _ if !rest.is_empty() && !rest.starts_with(|c| path::LETTERS.contains(c)) => {
                    return stop("numbers after the end of a path");
                }
                _ => {}
            }
            rest = strip(rest);
        }
        Ok(bounds)
    }
}

fn arc_bounds(
    (x1, y1): (f64, f64),
    (rx, ry): (f64, f64),
    phi: f64,
    is_large: bool,
    is_sweep: bool,
    (x, y): (f64, f64),
) -> Outcome<Bounds> {
    let (mut rx, mut ry) = (rx.abs(), ry.abs());
    let straight = [x.min(x1), y.min(y1), (x - x1).abs(), (y - y1).abs()];
    if rx == 0.0 || ry == 0.0 {
        return Ok(straight);
    }
    let (sin, cos) = (phi.sin(), phi.cos());
    let x_prime = cos * (x1 - x) / 2.0 + sin * (y1 - y) / 2.0;
    let y_prime = -sin * (x1 - x) / 2.0 + cos * (y1 - y) / 2.0;
    let square = |v: f64| v * v;
    let mut radicant = square(rx) * square(ry) - square(rx) * square(y_prime) - square(ry) * square(x_prime);
    radicant = divide(radicant, square(rx) * square(y_prime) + square(ry) * square(x_prime))?;
    let (mut cx_prime, mut cy_prime) = (0.0, 0.0);
    if radicant < 0.0 {
        let ratio = rx / ry;
        radicant = square(y_prime) + square(x_prime) / square(ratio);
        if radicant < 0.0 {
            return Ok(straight);
        }
        ry = radicant.sqrt();
        rx = ratio * ry;
    } else {
        let factor = if is_large == is_sweep { -1.0 } else { 1.0 } * radicant.sqrt();
        cx_prime = factor * rx * y_prime / ry;
        cy_prime = -factor * ry * x_prime / rx;
    }
    let cx = cx_prime * cos - cy_prime * sin + (x1 + x) / 2.0;
    let cy = cx_prime * sin + cy_prime * cos + (y1 + y) / 2.0;

    // The ends in all directions, and the angles where they are.
    let (mut left, mut right, mut top, mut bottom);
    let (left_at, right_at, top_at, bottom_at);
    if phi == 0.0 || phi == PI {
        (left, right, top, bottom) = (cx - rx, cx + rx, cy - ry, cy + ry);
        (left_at, right_at) = (0f64.atan2(-rx), 0f64.atan2(rx));
        (top_at, bottom_at) = ((-ry).atan2(0.0), ry.atan2(0.0));
    } else if phi == PI / 2.0 || phi == 3.0 * PI / 2.0 {
        (left, right, top, bottom) = (cx - ry, cx + ry, cy - rx, cy + rx);
        (left_at, right_at) = (0f64.atan2(-ry), 0f64.atan2(ry));
        (top_at, bottom_at) = ((-rx).atan2(0.0), rx.atan2(0.0));
    } else {
        let x_at = |t: f64| cx + rx * t.cos() * cos - ry * t.sin() * sin;
        let y_at = |t: f64| cy + rx * t.cos() * sin + ry * t.sin() * cos;
        let mut t1 = -(ry * phi.tan() / rx).atan();
        let mut t2 = PI - (ry * phi.tan() / rx).atan();
        (left, right) = (x_at(t1), x_at(t2));
        if left > right {
            (left, right, t1, t2) = (right, left, t2, t1);
        }
        left_at = (left - cx).atan2(y_at(t1) - cy);
        right_at = (right - cx).atan2(y_at(t2) - cy);
        let mut t1 = (ry / (phi.tan() * rx)).atan();
        let mut t2 = (ry / (phi.tan() * rx)).atan() + PI;
        (top, bottom) = (y_at(t1), y_at(t2));
        if top > bottom {
            (top, bottom, t1, t2) = (bottom, top, t2, t1);
        }
        top_at = (x_at(t1) - cx).atan2(top - cy);
        bottom_at = (bottom - cy).atan2(x_at(t2) - cx);
    }

    let mut angle1 = (y1 - cy).atan2(x1 - cx);
    let mut angle2 = (y - cy).atan2(x - cx);
    if !is_sweep {
        (angle1, angle2) = (angle2, angle1);
    }
    let is_other = angle1 > angle2;
    if is_other {
        (angle1, angle2) = (angle2, angle1);
    }
    let is_outside = |at: f64| (angle1 > at || angle2 < at) != is_other;
    if is_outside(left_at) {
        left = x.min(x1);
    }
    if is_outside(right_at) {
        right = x.max(x1);
    }
    if is_outside(top_at) {
        top = y.min(y1);
    }
    if is_outside(bottom_at) {
        bottom = y.max(y1);
    }
    Ok([left, top, right - left, bottom - top])
}
