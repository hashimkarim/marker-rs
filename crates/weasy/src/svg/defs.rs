//! What is defined in one place and used in another.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use pyext::{float_repr, pysum};

use super::bounds::is_valid;
use super::node::Children;
use super::utils::{alpha_name, fragment, normalize, number, size, stop, transform};
use super::{Node, Outcome, Painter, Svg};
use crate::matrix::Matrix;

impl Painter<'_, '_> {
    pub fn use_element(&self, node: &Rc<Node>, font_size: f64) -> Outcome<()> {
        let svg = self.svg;
        let (x, y) = svg.point_of(node, "x", "y", font_size)?;
        for name in ["x", "y", "viewBox", "mask"] {
            node.remove(name);
        }
        let base = svg.url.as_deref();
        let url = crate::url::split(&node.href(base).unwrap_or_default(), "");
        let own = match base {
            Some(base) if !base.starts_with("data:") => crate::url::split(base, ""),
            _ => Default::default(),
        };
        let place = |url: &crate::url::Parts| (url.scheme.clone(), url.netloc.clone(), url.path.clone());
        let is_here = place(&url) == Default::default() || place(&url) == place(&own);
        // Other files are never found.
        if url.fragment.is_empty() || !is_here {
            return Ok(());
        }
        let cached = svg.used.borrow().get(&url.fragment).map(|used| used.copy());
        let used = match cached {
            Some(used) => used,
            None => {
                let root = svg.tree.borrow().clone();
                let Ok(Some(found)) = root.find(&url.fragment) else { return Ok(()) };
                let used = found.copy();
                svg.used.borrow_mut().insert(url.fragment, used.clone());
                used
            }
        };
        if matches!(&*used.tag(), "svg" | "symbol") {
            if let (Some(width), Some(height)) = (node.get("width"), node.get("height")) {
                used.set("width", width);
                used.set("height", height);
            } else {
                used.set_tag("g");
                let [x, y, w, h] = svg.find_bounds(&used, font_size, true)?;
                if is_valid([x, y, w, h]) {
                    used.set_number("width", x + w);
                    used.set_number("height", y + h);
                }
            }
            used.set_tag("svg");
        }
        node.cascade(&used)?;
        node.set_children(Rc::new(Children::One(RefCell::new(Some(used)))));
        self.canvas().translate(x, y);
        Ok(())
    }

    /// Paints with a pattern from now on, if that is possible.
    pub fn draw_pattern(
        &self,
        node: &Rc<Node>,
        pattern: &Rc<Node>,
        font_size: f64,
        opacity: f64,
        is_stroke: bool,
    ) -> Outcome<bool> {
        let svg = self.svg;
        pattern.set_tag("svg");
        let Some([x, y, w, h]) = svg.bounds(node, font_size, is_stroke)?.filter(|b| is_valid(*b)) else {
            return Ok(false);
        };
        let (width, height);
        if pattern.is("patternUnits", "userSpaceOnUse") {
            width = size(pattern.get("width").as_deref(), font_size, Some(1.0))?;
            height = size(pattern.get("height").as_deref(), font_size, Some(1.0))?;
        } else {
            let part = |name: &str| size(Some(pattern.remove(name).as_deref().unwrap_or("1")), font_size, Some(1.0));
            width = part("width")? * w;
            height = part("height")? * h;
            // The reference means to look for a view box here, but goes
            // through the children instead.
            pattern.children().all()?;
            pattern.set_number("width", width);
            pattern.set_number("height", height);
            if pattern.is("patternContentUnits", "objectBoundingBox") {
                pattern.set("transform", format!("scale({}, {})", float_repr(w), float_repr(h)));
            }
        }
        if width == 0.0 || height == 0.0 {
            return Ok(false);
        }
        let mut matrix = Matrix::translation(x, y);
        if let Some(text) = pattern.get("patternTransform") {
            matrix = transform(&text, font_size, svg.inner_diagonal.get())?.then(&matrix);
        }
        let canvas = self.canvas();
        let area = [0.0, 0.0, width, height];
        let stream = canvas.add_pattern(area, (width, height), matrix.then(&canvas.matrix()));
        stream.set_named_alpha(&alpha_name(opacity), opacity, true, false);
        let group = stream.add_group(area);
        let drawing = Svg::of_pattern(pattern, svg)?;
        let painter =
            Painter { svg: &drawing, canvas: RefCell::new(group.clone()), depth: Cell::new(self.depth.get()) };
        painter.draw(width, height)?;
        stream.draw_x_object(&group.id);
        canvas.set_pattern(&stream, is_stroke);
        Ok(true)
    }

    pub fn apply_filters(&self, node: &Rc<Node>, filter: &Rc<Node>, font_size: f64) -> Outcome<()> {
        let children = filter.children();
        while let Some(child) = children.next()? {
            match &*child.tag() {
                "feOffset" => {
                    let (dx, dy) = if filter.is("primitiveUnits", "objectBoundingBox") {
                        match self.svg.bounds(node, font_size, true)?.filter(|b| is_valid(*b)) {
                            Some([_, _, width, height]) => (
                                size(child.get("dx").as_deref(), font_size, Some(1.0))? * width,
                                size(child.get("dy").as_deref(), font_size, Some(1.0))? * height,
                            ),
                            None => (0.0, 0.0),
                        }
                    } else {
                        self.svg.point_of(&child, "dx", "dy", font_size)?
                    };
                    self.canvas().translate(dx, dy);
                }
                "feBlend" => {
                    let mode = child.get("mode").unwrap_or_else(|| "normal".into());
                    let mut name = String::new();
                    let mut is_start = true;
                    for c in mode.chars() {
                        if c.is_alphabetic() {
                            if is_start { name.extend(c.to_uppercase()) } else { name.extend(c.to_lowercase()) }
                        } else if !matches!(c, '-' | ' ') {
                            name.push(c);
                        }
                        is_start = !c.is_alphabetic();
                    }
                    self.canvas().set_blend_mode(&name);
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub fn paint_mask(&self, node: &Rc<Node>, mask: &Rc<Node>, font_size: f64) -> Outcome<()> {
        let svg = self.svg;
        mask.set_tag("g");
        let covers_all = mask.is("maskUnits", "userSpaceOnUse");
        let (width, height) = if covers_all {
            (svg.inner_width.get(), svg.inner_height.get())
        } else {
            svg.point_of(node, "width", "height", font_size)?
        };
        let mut values = [0.0; 4];
        let sides = [
            ("x", "-10%", width, 0),
            ("y", "-10%", height, 1),
            ("height", "120%", height, 3),
            ("width", "120%", width, 2),
        ];
        for (name, default, reference, i) in sides {
            values[i] = size(Some(mask.get(name).as_deref().unwrap_or(default)), font_size, Some(reference))?;
            mask.set_number(name, values[i]);
        }
        let area = if covers_all {
            mask.set("viewBox", values.map(float_repr).join(" "));
            values
        } else {
            [0.0, 0.0, width, height]
        };
        let canvas = self.canvas();
        self.canvas.replace(canvas.set_mask(area, "luminosity"));
        self.draw_node(mask, font_size, true)?;
        self.canvas.replace(canvas);
        Ok(())
    }

    /// The lengths and the start of a dashed line.
    pub fn dashes(&self, node: &Node, font_size: f64) -> Outcome<Option<(Vec<f64>, f64)>> {
        let text = normalize(&node.get("stroke-dasharray").unwrap_or_default());
        let lengths = pyext::split_ws(&text)
            .filter(|value| *value != "none")
            .map(|value| self.svg.length(Some(value), font_size))
            .collect::<Outcome<Vec<_>>>()?;
        if lengths.iter().all(|length| *length == 0.0) || lengths.iter().any(|length| *length < 0.0) {
            return Ok(None);
        }
        let mut offset = self.svg.length(node.get("stroke-dashoffset").as_deref(), font_size)?;
        if offset < 0.0 {
            let sum = pysum(lengths.iter().copied());
            offset = sum - offset.abs() % sum;
        }
        Ok(Some((lengths, offset)))
    }

    pub fn draw_markers(&self, node: &Rc<Node>, font_size: f64, fills: bool) -> Outcome<()> {
        let svg = self.svg;
        let vertices = node.vertices.take();
        if vertices.is_empty() {
            return Ok(());
        }
        let common = fragment(node.get("marker").as_deref());
        let names = ["marker-start", "marker-mid", "marker-end"]
            .map(|name| node.get(name).map_or_else(|| common.clone(), |value| fragment(Some(&value))));
        const START: usize = 0;
        const MIDDLE: usize = 1;
        const END: usize = 2;
        let mut position = START;
        let mut last_angle: Option<f64> = None;
        for pair in vertices.chunks(2) {
            let angles = pair.get(1).copied().flatten();
            let mut angle = match (angles, last_angle) {
                (Some((before, _)), _) if position == START => Some(std::f64::consts::PI - before),
                (Some((before, _)), Some(last)) => Some((last + std::f64::consts::PI - before) / 2.0),
                (Some(_), None) => return stop("unsupported operand type(s) for +: 'NoneType' and 'float'"),
                (None, last) => {
                    position = END;
                    last
                }
            };
            if let Some((_, after)) = angles {
                last_angle = Some(after);
            }
            let next_position = if angles.is_some() { MIDDLE } else { START };
            let marker = svg.markers.borrow().get(&names[position]).cloned();
            let Some(marker) = marker else {
                position = next_position;
                continue;
            };
            let (left, top) = svg.point_of(&marker, "refX", "refY", font_size)?;
            let side = |name: &str| marker.get(name).unwrap_or_else(|| "3".into());
            let (width, height) = svg.point(Some(&side("markerWidth")), Some(&side("markerHeight")), font_size)?;
            let (mut scale_x, mut scale_y) = (1.0, 1.0);
            let mut clip = [0.0, 0.0, width, height];
            if marker.has("viewBox") {
                let ratio = self.preserve_ratio(&marker, font_size, width, height, None)?;
                (scale_x, scale_y) = (ratio.scale_x, ratio.scale_y);
                let Some([mut x, mut y, w, h]) = marker.view_box()?.and_then(|b| <[f64; 4]>::try_from(b).ok()) else {
                    return stop("not enough values to unpack");
                };
                let (clip_width, clip_height) =
                    (super::utils::divide(width, scale_x)?, super::utils::divide(height, scale_y)?);
                let ratio = marker.get("preserveAspectRatio").unwrap_or_else(|| "xMidYMid".into());
                let (x_align, y_align) = super::alignment(ratio.split(' ').next().unwrap_or_default());
                match &*x_align {
                    "mid" => x += (w - clip_width) / 2.0,
                    "max" => x += w - clip_width,
                    _ => {}
                }
                match &*y_align {
                    "mid" => y += (h - clip_height) / 2.0,
                    "max" => y += h - clip_height,
                    _ => {}
                }
                clip = [x, y, clip_width, clip_height];
            }
            if !marker.is("markerUnits", "userSpaceOnUse") {
                let width = node.get("stroke-width").unwrap_or_else(|| "1".into());
                let scale = svg.length(Some(&width), font_size)?;
                scale_x *= scale;
                scale_y *= scale;
            }
            match marker.get("orient").as_deref() {
                Some("auto") => {}
                Some("auto-start-reverse") => {
                    if position == START {
                        angle = angle.map(|angle| angle + 180f64.to_radians());
                    }
                }
                other => angle = Some(number(other.unwrap_or("0"))?.to_radians()),
            }
            let children = marker.children();
            while let Some(child) = children.next()? {
                let canvas = self.canvas();
                canvas.push_state();
                let (Some(angle), Some((x, y))) = (angle, pair[0]) else {
                    return stop("must be real number, not NoneType");
                };
                let (cos, sin) = (angle.cos(), angle.sin());
                canvas.transform(Matrix::new([scale_x * cos, scale_x * sin, -scale_y * sin, scale_y * cos, x, y]));
                canvas.translate(-left, -top);
                if matches!(marker.get("overflow").as_deref(), None | Some("hidden" | "scroll")) {
                    canvas.rectangle(clip);
                    canvas.clip(false);
                }
                self.draw_node(&child, font_size, fills)?;
                canvas.pop_state();
            }
            position = next_position;
        }
        Ok(())
    }
}
