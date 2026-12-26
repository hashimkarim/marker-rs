//! Paths.

use std::f64::consts::PI;

use pyext::{float_repr, strip};

use super::utils::{next_pair, normalize, number, stop};
use super::{Error, Node, Outcome, Painter};
use crate::matrix::Matrix;

pub const LETTERS: &str = "achlmqstvzACHLMQSTVZ";

/// A path as numbers and letters with one space between them.
pub fn read(node: &Node) -> String {
    let data = node.get("d").unwrap_or_default();
    let mut spaced = String::with_capacity(data.len() + 16);
    for c in data.chars() {
        if LETTERS.contains(c) {
            spaced.extend([' ', c, ' ']);
        } else {
            spaced.push(c);
        }
    }
    normalize(&spaced)
}

/// Takes the letter that the text starts with.
pub fn take_letter(text: &mut &str) -> Option<char> {
    let word = text.split(' ').next()?;
    let mut letters = word.chars();
    let letter = letters.next().filter(|c| letters.next().is_none() && LETTERS.contains(*c))?;
    *text = text[1..].strip_prefix(' ').unwrap_or_default();
    Some(letter)
}

pub fn take_word<'t>(text: &mut &'t str) -> &'t str {
    let (word, rest) = text.split_once(' ').unwrap_or((text, ""));
    *text = rest;
    word
}

/// Takes the first character, which is a flag in arcs.
pub fn take_character(text: &mut &str) -> Outcome<char> {
    let Some(c) = text.chars().next() else { return stop("string index out of range") };
    *text = strip(&text[c.len_utf8()..]);
    Ok(c)
}

/// Takes the number that must be followed by a space.
pub fn take_rotation(text: &mut &str) -> Outcome<f64> {
    let Some((rotation, rest)) = text.split_once(' ') else {
        return stop("not enough values to unpack (expected 2, got 1)");
    };
    *text = rest;
    Ok(number(rotation)?.to_radians())
}

fn rotate(x: f64, y: f64, angle: f64) -> (f64, f64) {
    (x * angle.cos() - y * angle.sin(), y * angle.cos() + x * angle.sin())
}

fn known<T>(value: Option<T>) -> Outcome<T> {
    value.ok_or_else(|| Error::Stop("cannot access local variable".to_owned()))
}

/// The ends of the last curve, for the next ones.
#[derive(Default)]
struct Last {
    x: Option<f64>,
    y: Option<f64>,
    x2: Option<f64>,
    y2: Option<f64>,
    x3: Option<f64>,
    y3: Option<f64>,
}

impl Painter<'_, '_> {
    pub fn path(&self, node: &Node, font_size: f64) -> Outcome<()> {
        let canvas = self.canvas();
        let push = |vertex: Option<(f64, f64)>| node.vertices.borrow_mut().push(vertex);
        // What is left to read can change.
        let mut data = read(node);
        let mut at = 0;
        let mut current = (0.0, 0.0);
        canvas.move_to(0.0, 0.0);
        let mut last_letter: Option<char> = None;
        let mut letter: Option<char> = None;
        let mut start: Option<(f64, f64)> = None;
        let mut last = Last::default();
        while at < data.len() {
            let mut rest = strip(&data[at..]);
            let is_new = matches!(last_letter, None | Some('m' | 'M' | 'z' | 'Z'));
            if let Some(new) = take_letter(&mut rest) {
                letter = Some(new);
                if matches!(last_letter, None | Some('z' | 'Z')) && !matches!(new, 'm' | 'M') {
                    push(Some(current));
                    start = Some(current);
                }
            } else {
                letter = Some(match known(letter)? {
                    'M' => 'L',
                    'm' => 'l',
                    letter => letter,
                });
            }
            let letter = known(letter)?;
            if is_new {
                start = None;
            }
            if !matches!(letter, 'm' | 'M' | 'z' | 'Z') && start.is_none() {
                start = Some(current);
            }
            let point = |rest: &mut &str| -> Outcome<(f64, f64)> {
                let (x, y) = next_pair(rest)?;
                self.svg.point(Some(x), Some(y), font_size)
            };
            let is_relative = letter.is_ascii_lowercase();
            let (x, y) = current;
            let from = if is_relative { current } else { (0.0, 0.0) };
            match letter.to_ascii_lowercase() {
                'a' => {
                    let (rx, ry) = point(&mut rest)?;
                    let rotation = take_rotation(&mut rest)?;
                    let (large, sweep) = (take_character(&mut rest)?, take_character(&mut rest)?);
                    let (mut x3, mut y3) = point(&mut rest)?;
                    if is_relative {
                        x3 += x;
                        y3 += y;
                    }
                    (last.x3, last.y3) = (Some(x3), Some(y3));
                    let flag = |c: char| number(&c.to_string());
                    let (large, sweep) = (flag(large)?, flag(sweep)?);
                    if large > 1.0 || sweep > 1.0 {
                        at = data.len() - rest.len();
                        continue;
                    }
                    let (is_large, is_sweep) = (large == 1.0, sweep == 1.0);
                    if rx == 0.0 || ry == 0.0 {
                        // A straight line. The next arc can be without its
                        // letter.
                        let next = match rest.chars().next() {
                            Some(c) if !LETTERS.contains(c) => format!("{letter} "),
                            _ => String::new(),
                        };
                        data = format!("L {} {} {next}{rest}", float_repr(x3), float_repr(y3));
                        at = 0;
                        continue;
                    }
                    let angles = self.arc((x, y), (rx, ry), rotation, is_large, is_sweep, (x3, y3));
                    push(Some(angles));
                    current = (x3, y3);
                }
                'c' => {
                    let (x1, y1) = point(&mut rest)?;
                    let (x2, y2) = point(&mut rest)?;
                    let (x3, y3) = point(&mut rest)?;
                    let [x1, x2, x3] = [x1, x2, x3].map(|v| v + from.0);
                    let [y1, y2, y3] = [y1, y2, y3].map(|v| v + from.1);
                    if is_relative {
                        (last.x, last.y) = (Some(x), Some(y));
                    }
                    (last.x2, last.y2, last.x3, last.y3) = (Some(x2), Some(y2), Some(x3), Some(y3));
                    push(Some(((y1 - y2).atan2(x1 - x2), (y3 - y2).atan2(x3 - x2))));
                    canvas.curve_to([x1, y1, x2, y2, x3, y3]);
                    current = (x3, y3);
                }
                'h' => {
                    let (new, _) = self.svg.point(Some(take_word(&mut rest)), None, font_size)?;
                    let new = new + from.0;
                    last.x = Some(new);
                    let angle = if new > x { 0.0 } else { PI };
                    push(Some((PI - angle, angle)));
                    canvas.line_to(new, y);
                    current = (new, y);
                }
                'v' => {
                    let (_, new) = self.svg.point(None, Some(take_word(&mut rest)), font_size)?;
                    let new = new + from.1;
                    last.y = Some(new);
                    let angle = if new > y { PI / 2.0 } else { -PI / 2.0 };
                    push(Some((PI - angle, angle)));
                    canvas.line_to(x, new);
                    current = (x, new);
                }
                'l' => {
                    let (new_x, new_y) = point(&mut rest)?;
                    let (new_x, new_y) = (new_x + from.0, new_y + from.1);
                    (last.x, last.y) = (Some(new_x), Some(new_y));
                    let angle = (new_y - y).atan2(new_x - x);
                    push(Some((PI - angle, angle)));
                    canvas.line_to(new_x, new_y);
                    current = (new_x, new_y);
                }
                'm' => {
                    let (new_x, new_y) = point(&mut rest)?;
                    if last_letter.is_some_and(|c| !matches!(c, 'z' | 'Z')) {
                        push(None);
                    }
                    let (new_x, new_y) = (new_x + from.0, new_y + from.1);
                    (last.x, last.y) = (Some(new_x), Some(new_y));
                    canvas.move_to(new_x, new_y);
                    current = (new_x, new_y);
                }
                'q' | 't' => {
                    let (x2, y2) = if matches!(letter, 'q' | 'Q') {
                        let (x2, y2) = point(&mut rest)?;
                        (x2 + from.0, y2 + from.1)
                    } else {
                        let Some(before) = last_letter else {
                            return stop("'in <string>' requires string as left operand, not NoneType");
                        };
                        if !matches!(before, 'Q' | 'q' | 'T' | 't') {
                            let (x, y) = (known(last.x)?, known(last.y)?);
                            last = Last { x: last.x, y: last.y, x2: Some(x), y2: Some(y), x3: Some(x), y3: Some(y) };
                        }
                        (x + known(last.x3)? - known(last.x2)?, y + known(last.y3)? - known(last.y2)?)
                    };
                    let (x3, y3) = point(&mut rest)?;
                    let (x3, y3) = (x3 + from.0, y3 + from.1);
                    (last.x2, last.y2, last.x3, last.y3) = (Some(x2), Some(y2), Some(x3), Some(y3));
                    canvas.curve_to([
                        x2 * 2.0 / 3.0 + x / 3.0,
                        y2 * 2.0 / 3.0 + y / 3.0,
                        x2 * 2.0 / 3.0 + x3 / 3.0,
                        y2 * 2.0 / 3.0 + y3 / 3.0,
                        x3,
                        y3,
                    ]);
                    push(Some((0.0, 0.0)));
                    current = (x3, y3);
                }
                's' => {
                    (last.x, last.y) = (Some(x), Some(y));
                    let Some(before) = last_letter else {
                        return stop("'in <string>' requires string as left operand, not NoneType");
                    };
                    let (x1, y1) = if matches!(before, 'c' | 's' | 'C' | 'S') {
                        let (x3, y3) = (known(last.x3)?, known(last.y3)?);
                        (x3 + (x3 - known(last.x2)?), y3 + (y3 - known(last.y2)?))
                    } else {
                        (x, y)
                    };
                    let (x2, y2) = point(&mut rest)?;
                    let (x3, y3) = point(&mut rest)?;
                    let (x2, x3, y2, y3) = (x2 + from.0, x3 + from.0, y2 + from.1, y3 + from.1);
                    (last.x2, last.y2, last.x3, last.y3) = (Some(x2), Some(y2), Some(x3), Some(y3));
                    push(Some(((y1 - y2).atan2(x1 - x2), (y3 - y2).atan2(x3 - x2))));
                    canvas.curve_to([x1, y1, x2, y2, x3, y3]);
                    current = (x3, y3);
                }
                // The reference would read the same numbers forever.
                _ if !rest.is_empty() && !rest.starts_with(|c| LETTERS.contains(c)) => {
                    return stop("numbers after the end of a path");
                }
                _ => {
                    if let Some(start) = start {
                        push(None);
                        canvas.close();
                        current = start;
                    }
                }
            }
            if !matches!(letter, 'z' | 'Z') {
                push(Some(current));
            }
            at = data.len() - rest.len();
            // Only spaces can be left.
            if strip(rest).is_empty() {
                at = data.len();
            }
            last_letter = Some(letter);
        }
        Ok(())
    }

    /// Draws an arc and gives the angles at its ends.
    fn arc(
        &self,
        (x1, y1): (f64, f64),
        (mut rx, ry): (f64, f64),
        rotation: f64,
        is_large: bool,
        is_sweep: bool,
        (x3, y3): (f64, f64),
    ) -> (f64, f64) {
        // Without the rotation, on a circle.
        let (mut xe, mut ye) = rotate(x3 - x1, y3 - y1, -rotation);
        let y_scale = ry / rx;
        ye /= y_scale;
        // With the end on the x axis.
        let angle = ye.atan2(xe);
        xe = (xe * xe + ye * ye).sqrt();
        rx = rx.max(xe / 2.0);
        let half = xe / 2.0;
        let mut yc = (rx * rx - half * half).sqrt();
        if is_large == is_sweep {
            yc = -yc;
        }
        (xe, ye) = rotate(xe, 0.0, angle);
        let (xc, yc) = rotate(half, yc, angle);
        let mut angle1 = (-yc).atan2(-xc);
        let mut angle2 = (ye - yc).atan2(xe - xc);
        while angle1 < 0.0 || angle2 < 0.0 {
            angle1 += 2.0 * PI;
            angle2 += 2.0 * PI;
        }
        let vertex = (-angle1, -angle2);
        let difference = (angle2 - angle1).abs();
        if (difference - PI).abs() <= 1e-9 * difference.max(PI) {
            if is_sweep && angle2 < angle1 {
                angle1 -= 2.0 * PI;
            } else if !is_sweep && angle2 > angle1 {
                angle2 -= 2.0 * PI;
            }
        } else if is_large == (difference < PI) {
            if angle1 > angle2 {
                angle1 -= 2.0 * PI;
            } else {
                angle2 -= 2.0 * PI;
            }
        }
        let angles = if is_large {
            let step = (angle2 - angle1) / 3.0;
            vec![(angle1, angle1 + step), (angle1 + step, angle1 + 2.0 * step), (angle1 + 2.0 * step, angle2)]
        } else {
            vec![(angle1, angle2)]
        };
        let (sin, cos) = (rotation.sin(), rotation.cos());
        let matrix = Matrix::new([cos, sin, -sin * y_scale, cos * y_scale, x1, y1]);
        let h = 4.0 / 3.0 * ((angles[0].1 - angles[0].0) / 4.0).tan();
        for (a, b) in angles {
            let (px, py) = matrix.point(xc + rx * a.cos() - h * rx * a.sin(), yc + rx * a.sin() + h * rx * a.cos());
            let (qx, qy) = matrix.point(xc + rx * b.cos() + h * rx * b.sin(), yc + rx * b.sin() - h * rx * b.cos());
            let (x, y) = matrix.point(xc + rx * b.cos(), yc + rx * b.sin());
            self.canvas().curve_to([px, py, qx, qy, x, y]);
        }
        vertex
    }
}
