//! Gradients: how they are declared and where their colours are.

use crate::css::color::Color;
use crate::css::value::{Unit, Value};

#[derive(Debug, Clone, PartialEq)]
pub struct Stop {
    pub color: Color,
    /// A length, or a part of the line.
    pub position: Option<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Direction {
    /// Clockwise from upwards, in radians.
    Angle(f64),
    Corner {
        is_top: bool,
        is_left: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shape {
    Circle,
    Ellipse,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Size {
    ClosestCorner,
    FarthestCorner,
    ClosestSide,
    FarthestSide,
    Explicit(Value, Value),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Line {
    Linear(Direction),
    /// The position of the centre is as for backgrounds.
    Radial {
        shape: Shape,
        size: Size,
        center: Value,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Gradient {
    pub stops: Vec<Stop>,
    pub line: Line,
    pub is_repeating: bool,
}

/// Where the colours are in a box.
#[derive(Debug, Clone, PartialEq)]
pub enum Layout {
    Solid(Color),
    Shaded {
        /// How much to stretch vertically.
        scale_y: f64,
        /// Four numbers for lines, six for circles.
        points: Vec<f64>,
        positions: Vec<f64>,
        colors: Vec<Color>,
    },
}

impl Gradient {
    pub fn linear(stops: Vec<Stop>, direction: Direction, is_repeating: bool) -> Gradient {
        Gradient { stops, line: Line::Linear(direction), is_repeating }
    }

    pub fn radial(stops: Vec<Stop>, shape: Shape, size: Size, center: Value, is_repeating: bool) -> Gradient {
        Gradient { stops, line: Line::Radial { shape, size, center }, is_repeating }
    }

    /// The gradient with other lengths.
    pub fn map_lengths(&self, mut map: impl FnMut(&Value) -> Value) -> Gradient {
        let mut gradient = self.clone();
        for stop in &mut gradient.stops {
            stop.position = stop.position.as_ref().map(&mut map);
        }
        if let Line::Radial { size, center, .. } = &mut gradient.line {
            let [origin_x, x, origin_y, y] = center.items() else { return gradient };
            *center = Value::List([origin_x.clone(), map(x), origin_y.clone(), map(y)].into());
            if let Size::Explicit(x, y) = size {
                (*x, *y) = (map(x), map(y));
            }
        }
        gradient
    }

    pub fn layout(&self, width: f64, height: f64) -> Layout {
        if let [stop] = &self.stops[..] {
            return Layout::Solid(stop.color);
        }
        match &self.line {
            Line::Linear(direction) => self.linear_layout(*direction, width, height),
            Line::Radial { shape, size, center } => self.radial_layout(*shape, size, center, width, height),
        }
    }

    fn colors(&self) -> Vec<Color> {
        self.stops.iter().map(|s| s.color).collect()
    }

    fn linear_layout(&self, direction: Direction, width: f64, height: f64) -> Layout {
        let (dx, dy) = match direction {
            Direction::Corner { is_top, is_left } => {
                // The line is perpendicular to a diagonal.
                let diagonal = width.hypot(height);
                let (x, y) = (if is_left { -1.0 } else { 1.0 }, if is_top { -1.0 } else { 1.0 });
                (x * height / diagonal, y * width / diagonal)
            }
            Direction::Angle(angle) => (angle.sin(), -angle.cos()),
        };
        let (dx, dy) = (round_9(dx), round_9(dy));
        let mut colors = self.colors();
        let length = (width * dx).abs() + (height * dy).abs();
        let mut positions = self.positions(length);
        if !self.is_repeating {
            // PDF does not extend colours that are not displayed.
            if positions[0] == positions[1] {
                positions.insert(0, positions[0] - 1.0);
                colors.insert(0, colors[0]);
            }
            extend_end(&mut positions, &mut colors);
        }
        let (mut first, mut last, mut positions) = normalize(&positions);
        if self.is_repeating {
            if first == last {
                return Layout::Solid(average(&colors, &positions));
            }
            let stop_length = last - first;
            let rounds = ((length - last).max(0.0) + first.max(0.0)) / stop_length;
            if !crate::fits(rounds as usize, colors.len() * STOP_MEMORY) {
                return Layout::Solid(colors[0]);
            }
            let steps: Vec<f64> = positions.windows(2).map(|w| w[1] - w[0]).collect();
            let original = colors.clone();
            let mut next = std::iter::once(0.0).chain(steps.iter().copied()).zip(original.iter()).collect::<Vec<_>>();
            let mut i = 0;
            while last < length {
                let (step, color) = next[i % next.len()];
                i += 1;
                colors.push(*color);
                positions.push(positions[positions.len() - 1] + step);
                last += step * stop_length;
            }
            next =
                std::iter::once(0.0).chain(steps.iter().rev().copied()).zip(original.iter().rev()).collect::<Vec<_>>();
            i = 0;
            while first > 0.0 {
                let (step, color) = next[i % next.len()];
                i += 1;
                colors.insert(0, *color);
                positions.insert(0, positions[0] - step);
                first -= step * stop_length;
            }
        }
        let start_x = (width - dx * length) / 2.0;
        let start_y = (height - dy * length) / 2.0;
        let points = vec![start_x + dx * first, start_y + dy * first, start_x + dx * last, start_y + dy * last];
        Layout::Shaded { scale_y: 1.0, points, positions, colors }
    }

    fn radial_layout(&self, shape: Shape, size: &Size, center: &Value, width: f64, height: f64) -> Layout {
        let mut center_x = part_of(center.at(1), width);
        let mut center_y = part_of(center.at(3), height);
        if center.at(0).is("right") {
            center_x = width - center_x;
        }
        if center.at(2).is("bottom") {
            center_y = height - center_y;
        }
        let (size_x, size_y) = match radial_size(shape, size, width, height, center_x, center_y) {
            (0.0, 0.0) => (1e-7, 1e-7),
            (0.0, _) => (1e-7, 1e7),
            (_, 0.0) => (1e7, 1e-7),
            size => size,
        };
        let scale_y = size_y / size_x;
        let mut colors = self.colors();
        let mut positions = self.positions(size_x);
        if !self.is_repeating {
            if positions[0] > 0.0 && positions[0] == positions[1] {
                positions.insert(0, 0.0);
                colors.insert(0, colors[0]);
            }
            extend_end(&mut positions, &mut colors);
        }
        if positions[0] < 0.0 {
            // PDF has no negative radii.
            if self.is_repeating {
                let length = positions[positions.len() - 1] - positions[0];
                let offset = length * (1.0 + (-positions[0]).div_euclid(length));
                positions.iter_mut().for_each(|p| *p += offset);
            } else {
                if positions[positions.len() - 1] <= 0.0 {
                    return Layout::Solid(self.stops[self.stops.len() - 1].color);
                }
                let at = positions.iter().position(|p| *p >= 0.0).unwrap_or(0);
                if positions[at] == 0.0 {
                    colors.drain(..at);
                    positions.drain(..at);
                } else {
                    let around = [colors[at - 1], colors[at - 1], colors[at], colors[at]];
                    let middle = average(&around, &[positions[at - 1], 0.0, 0.0, positions[at]]);
                    colors.splice(..at, [middle]);
                    positions.splice(..at, [0.0]);
                }
            }
        }
        let (first, last, positions) = normalize(&positions);
        if first == last && self.is_repeating {
            return Layout::Solid(average(&colors, &positions));
        }
        let points = [center_x, center_y / scale_y, first, center_x, center_y / scale_y, last];
        if self.is_repeating {
            return repeat_circles(width, height, scale_y, points, positions, colors);
        }
        Layout::Shaded { scale_y, points: points.to_vec(), positions, colors }
    }

    /// The positions of the colours in pixels.
    fn positions(&self, length: f64) -> Vec<f64> {
        let mut positions: Vec<Option<f64>> =
            self.stops.iter().map(|s| s.position.as_ref().map(|p| part_of(p, length))).collect();
        let end = positions.len() - 1;
        positions[0].get_or_insert(0.0);
        positions[end].get_or_insert(length);
        let mut previous = positions[0].unwrap_or_default();
        for position in positions.iter_mut().flatten() {
            *position = position.max(previous);
            previous = *position;
        }
        let mut result: Vec<f64> = Vec::with_capacity(positions.len());
        for (i, position) in positions.iter().enumerate() {
            let Some(position) = *position else { continue };
            let known = result.len();
            if known < i {
                let base = result[known - 1];
                let increment = (position - base) / (i - known + 1) as f64;
                // As in WeasyPrint, which counts from the first colour.
                result.extend((known..i).map(|j| base + j as f64 * increment));
            }
            result.push(position);
        }
        result
    }
}

fn round_9(value: f64) -> f64 {
    format!("{value:.9}").parse().unwrap_or(value)
}

fn part_of(value: &Value, whole: f64) -> f64 {
    match value {
        Value::Dim(part, Unit::Percent) => whole * part / 100.0,
        value => value.num(),
    }
}

fn extend_end(positions: &mut Vec<f64>, colors: &mut Vec<Color>) {
    let end = positions.len() - 1;
    if positions[end - 1] == positions[end] {
        positions.push(positions[end] + 1.0);
        colors.push(colors[colors.len() - 1]);
    }
}

/// The first and the last position, and all as parts of the line between.
pub fn normalize(positions: &[f64]) -> (f64, f64, Vec<f64>) {
    let (first, last) = (positions[0], positions[positions.len() - 1]);
    let length = last - first;
    let part = |p: &f64| if length == 0.0 { 0.0 } else { (p - first) / length };
    (first, last, positions.iter().map(part).collect())
}

pub fn average(colors: &[Color], positions: &[f64]) -> Color {
    let mut length = positions[positions.len() - 1] - positions[0];
    let mut positions = positions.to_vec();
    if length == 0.0 {
        positions = (0..positions.len()).map(|i| i as f64).collect();
        length = (positions.len() - 1) as f64;
    }
    let total = 2.0 * length;
    let mut sum = [0.0; 4];
    for i in 1..positions.len() {
        let weight = (positions[i] - positions[i - 1]) / total;
        for color in &colors[i - 1..=i] {
            for (sum, coordinate) in sum.iter_mut().zip(color.coordinates) {
                *sum += coordinate * color.alpha * weight;
            }
            sum[3] += color.alpha * weight;
        }
    }
    if sum[3] == 0.0 {
        return Color::TRANSPARENT;
    }
    let part = |i: usize| (sum[i] / sum[3]).clamp(0.0, 1.0);
    Color::rgb([part(0), part(1), part(2)], sum[3].clamp(0.0, 1.0))
}

fn radial_size(shape: Shape, size: &Size, width: f64, height: f64, x: f64, y: f64) -> (f64, f64) {
    let (left, right, top, bottom) = (x.abs(), (width - x).abs(), y.abs(), (height - y).abs());
    let (is_closest, is_side) = match size {
        Size::Explicit(x, y) => return (part_of(x, width), part_of(y, height)),
        Size::ClosestCorner => (true, false),
        Size::FarthestCorner => (false, false),
        Size::ClosestSide => (true, true),
        Size::FarthestSide => (false, true),
    };
    let pick = |a: f64, b: f64| if is_closest { a.min(b) } else { a.max(b) };
    if is_side {
        let (x, y) = (pick(left, right), pick(top, bottom));
        return match shape {
            Shape::Circle => (pick(x, y), pick(x, y)),
            Shape::Ellipse => (x, y),
        };
    }
    let mut corner = (left, top);
    for other in [(left, bottom), (right, top), (right, bottom)] {
        let (a, b) = (corner.0.hypot(corner.1), other.0.hypot(other.1));
        if if is_closest { b < a } else { b > a } {
            corner = other;
        }
    }
    match shape {
        Shape::Circle => (corner.0.hypot(corner.1), corner.0.hypot(corner.1)),
        Shape::Ellipse => (corner.0 * 2f64.sqrt(), corner.1 * 2f64.sqrt()),
    }
}

/// What a colour of a gradient takes up to the end, with its text in the PDF.
const STOP_MEMORY: usize = 300;

fn repeat_circles(
    width: f64,
    height: f64,
    scale_y: f64,
    mut points: [f64; 6],
    positions: Vec<f64>,
    colors: Vec<Color>,
) -> Layout {
    let (original_positions, original_colors) = (positions.clone(), colors.clone());
    let (mut positions, mut colors) = (positions, colors);
    let length = points[5] - points[2];
    let (right, bottom) = (width - points[0], height / scale_y - points[1]);
    let top = -points[1] * scale_y;
    let distance =
        right.hypot(bottom).max(right.hypot(top)).max((-points[0]).hypot(bottom)).max((-points[0]).hypot(top));
    let after = ((distance - points[5]) / length).ceil();
    if after > 0.0 {
        let count = 1 + after as usize;
        if !crate::fits(count, original_positions.len() * STOP_MEMORY) {
            return Layout::Solid(original_colors[0]);
        }
        colors = colors.repeat(count);
        positions = (0..count).flat_map(|i| original_positions.iter().map(move |p| i as f64 + p)).collect();
        points[5] += length * after;
    }
    let done =
        |points: [f64; 6], positions, colors| Layout::Shaded { scale_y, points: points.to_vec(), positions, colors };
    if points[2] == 0.0 {
        return done(points, positions, colors);
    }
    let before = points[2] / length;
    points[2] = 0.0;
    let full = before.trunc();
    if !crate::fits(full as usize, original_positions.len() * STOP_MEMORY) {
        return Layout::Solid(original_colors[0]);
    }
    if full > 0.0 {
        for _ in 0..full as usize {
            colors.extend_from_slice(&original_colors);
        }
        let mut inner: Vec<f64> =
            (0..full as usize).flat_map(|i| original_positions.iter().map(move |p| i as f64 - full + p)).collect();
        inner.append(&mut positions);
        positions = inner;
    }
    let partial = before - full;
    if partial == 0.0 {
        return done(points, positions, colors);
    }
    let ratio = 1.0 - partial;
    let Some(at) = original_positions.iter().rposition(|p| *p <= ratio) else {
        return done(points, positions, colors);
    };
    let mut inner = Vec::new();
    let mut inner_colors = Vec::new();
    let mut start = at;
    if original_positions[at] < ratio {
        // The centre is between two colours.
        start = at + 1;
        let (color, next) = (original_colors[at], original_colors[start]);
        inner_colors.push(average(
            &[color, color, next, next],
            &[original_positions[at], ratio, ratio, original_positions[start]],
        ));
        inner.push(ratio - 1.0 - full);
    }
    inner_colors.extend_from_slice(&original_colors[start..]);
    inner.extend(original_positions[start..].iter().map(|p| p - full - 1.0));
    inner.append(&mut positions);
    inner_colors.append(&mut colors);
    done(points, inner, inner_colors)
}
