//! Gradients.

use std::rc::Rc;

use super::bounds::{Bounds, is_valid};
use super::utils::{alpha, color, divide, invert, size, stop, transform};
use super::{Node, Outcome, Painter};
use crate::css::color::Color;
use crate::gradient::{average, normalize};
use crate::matrix::Matrix;
use crate::pdf::canvas::{interpolation, stitching};

/// Where the colours are, and the line or the circles that they are on.
type Spread = (Vec<f64>, Vec<Color>, Vec<f64>);

impl Painter<'_, '_> {
    /// Paints with a gradient from now on, if that is possible.
    pub fn draw_gradient(
        &self,
        node: &Rc<Node>,
        gradient: &Rc<Node>,
        font_size: f64,
        opacity: f64,
        is_stroke: bool,
    ) -> Outcome<bool> {
        let svg = self.svg;
        let (mut positions, mut colors): (Vec<f64>, Vec<Color>) = (Vec::new(), Vec::new());
        let stops = gradient.children();
        while let Some(child) = stops.next()? {
            let offset = size(child.get("offset").as_deref(), font_size, Some(1.0))?;
            positions.push(offset.max(positions.last().copied().unwrap_or(0.0)));
            let opacity = alpha(child.get("stop-opacity").as_deref())? * opacity;
            let mut color = color(child.get("stop-color").as_deref().unwrap_or("black"))?;
            color.alpha *= opacity;
            colors.push(color);
        }
        let canvas = self.canvas();
        if colors.len() < 2 {
            colors.first().inspect(|color| canvas.set_color(**color, false));
            return Ok(!colors.is_empty());
        }
        let Some(bounds) = svg.bounds(node, font_size, is_stroke)?.filter(|b| is_valid(*b)) else {
            return Ok(false);
        };
        let (mut width, mut height, mut matrix) = if gradient.is("gradientUnits", "userSpaceOnUse") {
            (svg.inner_width.get(), svg.inner_height.get(), Matrix::default())
        } else {
            let [x, y, w, h] = bounds;
            (1.0, 1.0, Matrix::new([w, 0.0, 0.0, h, x, y]))
        };
        let spread = gradient.get("spreadMethod").unwrap_or_else(|| "pad".into());
        let repeats = matches!(&*spread, "repeat" | "reflect");
        let is_radial = &*gradient.tag() == "radialGradient";
        let end = colors.len() - 1;
        if repeats {
            if positions[0] > 0.0 {
                positions.insert(0, 0.0);
                colors.insert(0, colors[0]);
            }
            if positions[positions.len() - 1] < 1.0 {
                positions.push(1.0);
                colors.push(colors[colors.len() - 1]);
            }
        } else {
            // Colours that have no length are not extended.
            let is_doubled = positions[end - 1] == positions[end];
            if positions[0] == positions[1] {
                // Circles cannot have negative radiuses.
                positions.insert(0, if is_radial { 0.0 } else { positions[0] - 1.0 });
                colors.insert(0, colors[0]);
            }
            if is_doubled {
                positions.push(positions[positions.len() - 1] + 1.0);
                colors.push(colors[colors.len() - 1]);
            }
        }
        let own_matrix = match gradient.get("gradientTransform") {
            Some(text) => Some(transform(&text, font_size, svg.diagonal.get())?),
            None => None,
        };
        if let Some(own) = &own_matrix {
            matrix = own.then(&matrix);
        }
        let length = |name: &str, default: &str, reference: f64| {
            size(Some(gradient.get(name).as_deref().unwrap_or(default)), font_size, Some(reference))
        };
        let (positions, colors, coordinates) = if is_radial {
            let diagonal = width.hypot(height);
            let (cx, cy) = (length("cx", "50%", width)?, length("cy", "50%", height)?);
            let r = length("r", "50%", diagonal)?;
            let focus = |name: &str, default: f64, reference: f64| match gradient.get(name) {
                Some(value) => size(Some(&value), font_size, Some(reference)),
                None => Ok(default),
            };
            let circles = [focus("fx", cx, width)?, focus("fy", cy, height)?, length("fr", "0", diagonal)?, cx, cy, r];
            spread_radial(&spread, &positions, colors, circles, (width, height), &matrix)?
        } else if &*gradient.tag() == "linearGradient" {
            let line = [
                length("x1", "0", width)?,
                length("y1", "0", height)?,
                length("x2", "100%", width)?,
                length("y2", "0", height)?,
            ];
            spread_linear(&spread, &positions, colors, line, bounds, &matrix)?
        } else {
            return stop("");
        };

        let alphas: Vec<f64> = colors.iter().map(|color| color.alpha).collect();
        let mut pairs: Vec<[[f64; 3]; 2]> = colors.windows(2).map(|w| [w[0].coordinates, w[1].coordinates]).collect();
        for (i, _) in alphas.iter().enumerate().filter(|(_, alpha)| **alpha == 0.0) {
            // Nothing shows its colour, so it must not change the others.
            if i > 0 {
                pairs[i - 1][1] = pairs[i - 1][0];
            }
            if i < pairs.len() {
                pairs[i][0] = pairs[i][1];
            }
        }
        let (mut x, mut y) = (0.0, 0.0);
        if let Some(own) = &own_matrix {
            let back = invert(own)?;
            let (x1, y1) = back.point(0.0, 0.0);
            let (x2, y2) = back.point(width, height);
            (x, width) = if x1 > x2 { (x2, x1 - x2) } else { (x1, x2 - x1) };
            (y, height) = if y1 > y2 { (y2, y1 - y2) } else { (y1, y2 - y1) };
        }
        let area = [x, y, width, height];
        let pattern = canvas.add_pattern(area, (width, height), matrix.then(&canvas.matrix()));
        let group = pattern.add_group(area);
        let domain = [positions[0], positions[positions.len() - 1]];
        let functions = pairs.iter().zip(alphas.windows(2)).map(|([from, to], alphas)| {
            let exponent = if alphas.contains(&0.0) { 1.0 } else { alphas[0] / alphas[1] };
            interpolation(domain, from, to, exponent)
        });
        let function = stitching(&positions, functions.collect());
        let shading = group.add_shading("RGB", &positions, &coordinates, !repeats, function);
        if alphas.iter().any(|alpha| *alpha != 1.0) {
            let mask = group.set_mask(area, "luminosity");
            let functions = alphas.windows(2).map(|w| interpolation([0.0, 1.0], &w[..1], &w[1..], 1.0));
            let function = stitching(&positions, functions.collect());
            let shading = mask.add_shading("Gray", &positions, &coordinates, !repeats, function);
            mask.paint_shading(&shading);
        }
        group.paint_shading(&shading);
        pattern.set_named_alpha("1", 1.0, true, false);
        pattern.draw_x_object(&group.id);
        canvas.set_pattern(&pattern, is_stroke);
        Ok(true)
    }
}

fn reversed<T: Clone>(values: &[T]) -> Vec<T> {
    values.iter().rev().cloned().collect()
}

fn spread_linear(
    spread: &str,
    positions: &[f64],
    mut colors: Vec<Color>,
    [x1, y1, x2, y2]: [f64; 4],
    bounds: Bounds,
    matrix: &Matrix,
) -> Outcome<Spread> {
    let (mut first, mut last, mut positions) = normalize(positions);
    if matches!(spread, "repeat" | "reflect") {
        if first == last {
            return stop("too many values to unpack (expected 3)");
        }
        let length = last - first;
        let steps: Vec<f64> = positions.windows(2).map(|w| w[1] - w[0]).collect();
        let forward = [&[0.0], &steps[..]].concat();
        let backward = [vec![0.0], reversed(&steps)].concat();
        let back_colors = reversed(&colors);
        let (next_steps, next_colors, previous_steps, previous_colors) = if spread == "repeat" {
            (forward, colors.clone(), backward, back_colors)
        } else {
            (
                [&backward[..], &forward].concat(),
                [&back_colors[..], &colors].concat(),
                [&forward[..], &backward].concat(),
                [&colors[..], &back_colors].concat(),
            )
        };
        // The corners of the area on the line of the gradient.
        let [left, top, w, h] = bounds;
        let (left, right) = if w > 0.0 { (left, left + w) } else { (left + w, left) };
        let (top, bottom) = if h > 0.0 { (top, top + h) } else { (top + h, top) };
        let (tx1, ty1) = matrix.point(x1, y1);
        let (tx2, ty2) = matrix.point(x2, y2);
        let (xv, yv) = (tx2 - tx1, ty2 - ty1);
        let (xa1, xa2) = if tx1 < tx2 { (left, right) } else { (right, left) };
        let (ya1, ya2) = if ty1 < ty2 { (top, bottom) } else { (bottom, top) };
        let square = xv.hypot(yv) * xv.hypot(yv);
        let start = divide((xa1 - tx1) * xv + (ya1 - ty1) * yv, square)?;
        let end = divide((xa2 - tx1) * xv + (ya2 - ty1) * yv, square)?;
        for (step, color) in next_steps.iter().cycle().zip(next_colors.iter().cycle()) {
            if last >= end {
                break;
            }
            colors.push(*color);
            positions.push(positions[positions.len() - 1] + step);
            last += step * length;
        }
        for (step, color) in previous_steps.iter().cycle().zip(previous_colors.iter().cycle()) {
            if first <= start {
                break;
            }
            colors.insert(0, *color);
            positions.insert(0, positions[0] - step);
            first -= step * length;
        }
    }
    let line = vec![x1 + (x2 - x1) * first, y1 + (y2 - y1) * first, x1 + (x2 - x1) * last, y1 + (y2 - y1) * last];
    Ok((positions, colors, line))
}

fn spread_radial(
    spread: &str,
    positions: &[f64],
    colors: Vec<Color>,
    [fx, fy, fr, cx, cy, r]: [f64; 6],
    (width, height): (f64, f64),
    matrix: &Matrix,
) -> Outcome<Spread> {
    let (first, last, positions) = normalize(positions);
    let (fr, mut r) = (fr + (r - fr) * first, fr + (r - fr) * last);
    if !matches!(spread, "repeat" | "reflect") {
        return Ok((positions, colors, vec![fx, fy, fr, cx, cy, r]));
    }
    let reflects = spread == "reflect";
    let (mut original_colors, original_positions) = (colors.clone(), positions.clone());
    let (mut colors, mut positions) = (colors, positions);

    // How often the colours are repeated outside.
    let (tw, th) = invert(matrix)?.point(width, height);
    let distance = fx.abs().max((tw - fx).abs()).hypot(fy.abs().max((th - fy).abs()));
    let length = r - fr;
    let after = divide(distance - r, length)?.ceil() as i64;
    if after > 0 {
        colors = (0..=after)
            .flat_map(|i| if reflects && i % 2 == 1 { reversed(&original_colors) } else { original_colors.clone() })
            .collect();
        positions = (0..=after).flat_map(|i| original_positions.iter().map(move |p| i as f64 + p)).collect();
        r += length * after as f64;
    }
    let circles = vec![fx, fy, if fr == 0.0 { fr } else { 0.0 }, cx, cy, r];
    if fr == 0.0 {
        return Ok((positions, colors, circles));
    }

    // And inside.
    let before = fr / length;
    let full = before.trunc();
    if full != 0.0 {
        let count = full as i64;
        for i in 0..count {
            let turns = reflects && (i + after).rem_euclid(2) == 1;
            colors.extend(if turns { reversed(&original_colors) } else { original_colors.clone() });
        }
        let inner = (0..count).flat_map(|i| original_positions.iter().map(move |p| i as f64 - full + p));
        positions = inner.chain(positions.iter().copied()).collect();
    }
    let partial = before - full;
    if partial == 0.0 {
        return Ok((positions, colors, circles));
    }
    let count = original_positions.len();
    if original_positions[0] != 0.0 || original_positions[count - 1] != 1.0 || partial <= 0.0 || partial >= 1.0 {
        return stop("");
    }
    let ratio = 1.0 - partial;
    if reflects {
        original_colors.reverse();
    }
    // The centre is in the middle of the colours.
    let Some(at) = original_positions.iter().rposition(|position| *position <= ratio) else {
        return Ok((positions, colors, circles));
    };
    let shifted = |from: usize| original_positions[from..].iter().map(move |p| p - full - 1.0);
    if original_positions[at] == ratio {
        colors = [&original_colors[at..], &colors].concat();
        positions = shifted(at).chain(positions.iter().copied()).collect();
    } else {
        let (color, next) = (original_colors[at], original_colors[at + 1]);
        let places = [original_positions[at], ratio, ratio, original_positions[at + 1]];
        let center = average(&[color, color, next, next], &places);
        colors = [&[center], &original_colors[at + 1..], &colors].concat();
        let inner = original_positions[at + 1..].iter().map(|p| p - 1.0 - full);
        positions = std::iter::once(ratio - 1.0 - full).chain(inner).chain(positions.iter().copied()).collect();
    }
    Ok((positions, colors, circles))
}
