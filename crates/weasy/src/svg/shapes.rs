//! Simple shapes.

use std::f64::consts::{PI, SQRT_2};

use super::utils::{next_pair, normalize};
use super::{Node, Outcome, Painter};

impl Painter<'_, '_> {
    pub fn circle(&self, node: &Node, font_size: f64) -> Outcome<()> {
        let r = self.svg.length(node.get("r").as_deref(), font_size)?;
        if r != 0.0 {
            let (x, y) = self.svg.point_of(node, "cx", "cy", font_size)?;
            self.oval(x, y, r, r);
        }
        Ok(())
    }

    pub fn ellipse(&self, node: &Node, font_size: f64) -> Outcome<()> {
        let (rx, ry) = self.svg.point_of(node, "rx", "ry", font_size)?;
        if rx != 0.0 && ry != 0.0 {
            let (x, y) = self.svg.point_of(node, "cx", "cy", font_size)?;
            self.oval(x, y, rx, ry);
        }
        Ok(())
    }

    fn oval(&self, x: f64, y: f64, rx: f64, ry: f64) {
        let (dx, dy) = (rx / PI.sqrt(), ry / PI.sqrt());
        let canvas = self.canvas();
        canvas.move_to(x + rx, y);
        canvas.curve_to([x + rx, y + dy, x + dx, y + ry, x, y + ry]);
        canvas.curve_to([x - dx, y + ry, x - rx, y + dy, x - rx, y]);
        canvas.curve_to([x - rx, y - dy, x - dx, y - ry, x, y - ry]);
        canvas.curve_to([x + dx, y - ry, x + rx, y - dy, x + rx, y]);
        canvas.close();
    }

    pub fn rectangle(&self, node: &Node, font_size: f64) -> Outcome<()> {
        let (width, height) = self.svg.point_of(node, "width", "height", font_size)?;
        if width <= 0.0 || height <= 0.0 {
            return Ok(());
        }
        let (x, y) = self.svg.point_of(node, "x", "y", font_size)?;
        let (rx, ry) = match (node.get("rx"), node.get("ry")) {
            (Some(rx), None) => (Some(rx.clone()), Some(rx)),
            (None, Some(ry)) => (Some(ry.clone()), Some(ry)),
            radii => radii,
        };
        let (rx, ry) = self.svg.point(rx.as_deref(), ry.as_deref(), font_size)?;
        let canvas = self.canvas();
        if rx == 0.0 || ry == 0.0 {
            canvas.rectangle([x, y, width, height]);
            return Ok(());
        }
        let rx = if rx > width / 2.0 { width / 2.0 } else { rx };
        let ry = if ry > height / 2.0 { height / 2.0 } else { ry };
        let part = 4.0 * (SQRT_2 - 1.0) / 3.0;
        let (c1, c2) = (part * rx, part * ry);
        let (right, bottom) = (x + width, y + height);
        canvas.move_to(x + rx, y);
        canvas.line_to(right - rx, y);
        canvas.curve_to([right - rx + c1, y, right, y + c2, right, y + ry]);
        canvas.line_to(right, bottom - ry);
        canvas.curve_to([right, bottom - ry + c2, right + c1 - rx, bottom, right - rx, bottom]);
        canvas.line_to(x + rx, bottom);
        canvas.curve_to([x + rx - c1, bottom, x, bottom - c2, x, bottom - ry]);
        canvas.line_to(x, y + ry);
        canvas.curve_to([x, y + ry - c2, x + rx - c1, y, x + rx, y]);
        canvas.close();
        Ok(())
    }

    pub fn line(&self, node: &Node, font_size: f64) -> Outcome<()> {
        let (x1, y1) = self.svg.point_of(node, "x1", "y1", font_size)?;
        let (x2, y2) = self.svg.point_of(node, "x2", "y2", font_size)?;
        self.canvas().move_to(x1, y1);
        self.canvas().line_to(x2, y2);
        let angle = (y2 - y1).atan2(x2 - x1);
        *node.vertices.borrow_mut() = vec![Some((x1, y1)), Some((PI - angle, angle)), Some((x2, y2))];
        Ok(())
    }

    pub fn polyline(&self, node: &Node, font_size: f64) -> Outcome<()> {
        let points = normalize(&node.get("points").unwrap_or_default());
        let mut rest = points.as_str();
        let mut last = None;
        while !rest.is_empty() {
            let (x, y) = next_pair(&mut rest)?;
            let (x, y) = self.svg.point(Some(x), Some(y), font_size)?;
            match last {
                None => {
                    self.canvas().move_to(x, y);
                    *node.vertices.borrow_mut() = vec![Some((x, y))];
                }
                Some((old_x, old_y)) => {
                    // The reference swaps the axes here.
                    let angle = f64::atan2(x - old_x, y - old_y);
                    self.canvas().line_to(x, y);
                    node.vertices.borrow_mut().extend([Some((PI - angle, angle)), Some((x, y))]);
                }
            }
            last = Some((x, y));
        }
        Ok(())
    }
}
