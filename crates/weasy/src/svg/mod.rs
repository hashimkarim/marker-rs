//! SVG drawings, as WeasyPrint draws them.
//!
//! WeasyPrint stops at the first exception and keeps what is drawn until
//! then, with states that are still open. So whatever would be an exception
//! there is an error here.

mod bounds;
mod css;
mod defs;
mod gradient;
mod node;
mod path;
mod shapes;
mod text;
mod utils;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use bounds::{EMPTY, is_valid};
use css::Sheets;
use node::Node;
use node::Tree;
use utils::{alpha, alpha_name, color, divide, fragment, number, size, stop, transform};

use crate::css::value::word;
use crate::dom::Dom;
use crate::images::Intrinsic;
use crate::matrix::Matrix;
use crate::pdf::canvas::Canvas;

/// Why a drawing or a part of it ends.
#[derive(Debug, Clone)]
pub enum Error {
    /// A point is incomplete, which only ends its element.
    Point,
    /// Anything else, with Python's message.
    Stop(String),
}

pub type Outcome<T> = Result<T, Error>;

/// How deep elements can be in others before Python would give up.
const MAX_DEPTH: usize = 300;

type Named = RefCell<HashMap<String, Rc<Node>>>;

/// A drawing. It changes when it is drawn, like in WeasyPrint.
pub struct Svg {
    tree: RefCell<Rc<Node>>,
    url: Option<String>,
    /// For patterns: the root of the drawing that has the pattern.
    outer: Option<Rc<Node>>,
    filters: Named,
    gradients: Named,
    markers: Named,
    masks: Named,
    patterns: Named,
    paths: Named,
    /// The elements that others have used.
    used: Named,
    cursor: Cell<(f64, f64)>,
    cursor_moved: Cell<(f64, f64)>,
    width: Cell<f64>,
    height: Cell<f64>,
    diagonal: Cell<f64>,
    inner_width: Cell<f64>,
    inner_height: Cell<f64>,
    inner_diagonal: Cell<f64>,
}

impl std::fmt::Debug for Svg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Svg({:?})", self.url)
    }
}

/// How a drawing fits into an area.
struct Ratio {
    scale_x: f64,
    scale_y: f64,
    x: f64,
    y: f64,
}

/// The names in `xMidYMid`, in lower case.
fn alignment(align: &str) -> (String, String) {
    if align == "none" {
        return ("min".to_owned(), "min".to_owned());
    }
    (pyext::slice(align, 1, 4).to_lowercase(), pyext::slice(align, 5, usize::MAX).to_lowercase())
}

fn is_text(tag: &str) -> bool {
    matches!(tag, "a" | "text" | "textPath" | "tspan")
}

/// The name of a gradient or a pattern, and the colour, in a paint.
fn paint_of(value: Option<&str>) -> (Option<String>, Option<String>) {
    let Some(value) = value.filter(|value| !matches!(*value, "" | "none")) else { return (None, None) };
    let value = pyext::strip(value);
    let some = |text: &str| Some(text.to_owned()).filter(|text| !text.is_empty());
    if let Some(start) = value.find("url(")
        && let Some(end) = value[start..].rfind(')').map(|end| start + end + 1).filter(|end| *end > start + 5)
    {
        return (Some(fragment(Some(&value[start..end]))), some(value[end..].trim_start_matches(' ')));
    }
    (None, some(value))
}

impl Svg {
    /// Reads the document of a drawing.
    pub fn new(dom: Dom, url: Option<String>) -> Outcome<Svg> {
        let Some(root) = dom.root() else { return stop("no element found") };
        let tree = Rc::new(Tree::new(dom));
        let sheets = Sheets::read(&tree.dom.borrow(), root, |id| tree.text(id))?;
        Svg::with(Node::root(tree, root, Rc::new(sheets)), url, None)
    }

    /// The content of a pattern as a drawing.
    fn of_pattern(pattern: &Rc<Node>, svg: &Svg) -> Outcome<Svg> {
        let (tree, id) = (pattern.wrapper.tree.clone(), pattern.wrapper.id);
        let sheets = Sheets::read(&tree.dom.borrow(), id, |id| tree.text(id))?;
        let root = Node::root(tree, id, Rc::new(sheets));
        let new = Svg::with(root, svg.url.clone(), Some(svg.tree.borrow().clone()))?;
        new.tree.replace(pattern.clone());
        Ok(new)
    }

    fn with(root: Rc<Node>, url: Option<String>, outer: Option<Rc<Node>>) -> Outcome<Svg> {
        let svg = Svg {
            tree: RefCell::new(root.clone()),
            url,
            outer,
            filters: Named::default(),
            gradients: Named::default(),
            markers: Named::default(),
            masks: Named::default(),
            patterns: Named::default(),
            paths: Named::default(),
            used: Named::default(),
            cursor: Cell::default(),
            cursor_moved: Cell::default(),
            width: Cell::default(),
            height: Cell::default(),
            diagonal: Cell::default(),
            inner_width: Cell::default(),
            inner_height: Cell::default(),
            inner_diagonal: Cell::default(),
        };
        root.cascade(&root)?;
        svg.find_definitions(&root)?;
        for named in [&svg.gradients, &svg.patterns] {
            let all: Vec<Rc<Node>> = named.borrow().values().cloned().collect();
            for node in all {
                svg.inherit(&node, named)?;
            }
        }
        Ok(svg)
    }

    fn find_definitions(&self, node: &Rc<Node>) -> Outcome<()> {
        if let Some(id) = node.get("id") {
            let tag = node.tag().to_lowercase();
            for (kind, named) in [
                ("filter", &self.filters),
                ("gradient", &self.gradients),
                ("marker", &self.markers),
                ("mask", &self.masks),
                ("pattern", &self.patterns),
                // Also `clipPath`.
                ("path", &self.paths),
            ] {
                if tag.contains(kind) {
                    named.borrow_mut().insert(id.to_string(), node.clone());
                }
            }
        }
        let children = node.children();
        while let Some(child) = children.next()? {
            self.find_definitions(&child)?;
        }
        Ok(())
    }

    /// Completes a gradient or a pattern with the one that it refers to.
    fn inherit(&self, node: &Rc<Node>, named: &Named) -> Outcome<()> {
        let Some(href) = node.href(self.url.as_deref()) else { return Ok(()) };
        node.remove(node::XLINK_HREF);
        node.remove("href");
        let parent = named.borrow().get(&fragment(Some(&href))).cloned();
        let Some(parent) = parent else { return Ok(()) };
        self.inherit(&parent, named)?;
        node.complete(&parent);
        if node.children().next()?.is_none() {
            node.set_children(parent.children());
        }
        Ok(())
    }

    fn intrinsic(&self, font_size: f64) -> Outcome<(Option<f64>, Option<f64>)> {
        let tree = self.tree.borrow();
        let side = |name: &str| match tree.get(name) {
            Some(value) if !value.contains('%') => size(Some(&value), font_size, None).map(Some),
            _ => Ok(None),
        };
        Ok((side("width")?, side("height")?))
    }

    pub fn intrinsic_size(&self, font_size: f64) -> Outcome<Intrinsic> {
        let (mut width, mut height) = self.intrinsic(font_size)?;
        let ratio = if let (Some(width), Some(height)) = (width, height) {
            Some(if width != 0.0 && height != 0.0 { width / height } else { 1.0 })
        } else {
            let view_box = self.tree.borrow().view_box()?;
            let ratio = match view_box.as_deref() {
                None => None,
                Some([_, _, w, h, ..]) => Some(w / h).filter(|_| *w != 0.0 && *h != 0.0),
                Some(_) => return stop("tuple index out of range"),
            };
            if let Some(ratio) = ratio {
                if let Some(width) = width.filter(|w| *w != 0.0) {
                    height = Some(width / ratio);
                } else if let Some(height) = height.filter(|h| *h != 0.0) {
                    width = Some(height * ratio);
                }
            }
            ratio
        };
        Ok(Intrinsic { width, height, ratio })
    }

    fn point(&self, x: Option<&str>, y: Option<&str>, font_size: f64) -> Outcome<(f64, f64)> {
        Ok((size(x, font_size, Some(self.inner_width.get()))?, size(y, font_size, Some(self.inner_height.get()))?))
    }

    fn point_of(&self, node: &Node, x: &str, y: &str, font_size: f64) -> Outcome<(f64, f64)> {
        self.point(node.get(x).as_deref(), node.get(y).as_deref(), font_size)
    }

    fn length(&self, text: Option<&str>, font_size: f64) -> Outcome<f64> {
        size(text, font_size, Some(self.inner_diagonal.get()))
    }

    /// Changes what percentages are of.
    fn set_size(&self, node: &Node, width: f64, height: f64) -> Outcome<()> {
        let diagonal = |w: f64, h: f64| w.hypot(h) / 2f64.sqrt();
        self.width.set(width);
        self.height.set(height);
        self.diagonal.set(diagonal(width, height));
        let (width, height) = match node.view_box()?.as_deref() {
            None => (width, height),
            Some([_, _, w, h, ..]) => (*w, *h),
            Some(_) => return stop("tuple index out of range"),
        };
        self.inner_width.set(width);
        self.inner_height.set(height);
        self.inner_diagonal.set(diagonal(width, height));
        Ok(())
    }

    /// Draws as much as possible with the corner at the origin.
    pub fn draw(&self, canvas: &Canvas, width: f64, height: f64) {
        let painter = Painter { svg: self, canvas: RefCell::new(canvas.clone()), depth: Cell::new(0) };
        let _ = painter.draw(width, height);
    }
}

struct Painter<'a, 'c> {
    svg: &'a Svg,
    canvas: RefCell<Canvas<'c>>,
    depth: Cell<usize>,
}

impl<'c> Painter<'_, 'c> {
    fn canvas(&self) -> Canvas<'c> {
        self.canvas.borrow().clone()
    }

    fn draw(&self, width: f64, height: f64) -> Outcome<()> {
        let root = self.svg.tree.borrow().clone();
        self.svg.set_size(&root, width, height)?;
        if let Some(outer) = &self.svg.outer {
            self.svg.tree.replace(outer.clone());
        }
        self.draw_node(&root, 16.0, true)
    }

    fn draw_node(&self, node: &Rc<Node>, font_size: f64, fills: bool) -> Outcome<()> {
        if &*node.tag() == "defs" {
            return Ok(());
        }
        self.depth.set(self.depth.get() + 1);
        if self.depth.get() > MAX_DEPTH {
            return stop("maximum recursion depth exceeded");
        }
        let svg = self.svg;
        let fills = fills || svg.outer.is_some();
        let font_size = size(Some(node.get("font-size").as_deref().unwrap_or("1em")), font_size, Some(font_size))?;
        if fills {
            self.canvas().push_state();
        }
        let filter = svg.filters.borrow().get(&fragment(node.get("filter").as_deref())).cloned();
        if let Some(filter) = filter {
            self.apply_filters(node, &filter, font_size)?;
        }
        if let Some(text) = node.get("transform").filter(|text| !text.is_empty()) {
            let matrix = transform(&text, font_size, svg.inner_diagonal.get())?;
            if matrix.determinant() != 0.0 {
                self.canvas().transform(matrix);
            }
        }

        // What is not opaque is drawn as a whole.
        let opacity = alpha(node.get("opacity").as_deref())?;
        let mut below = None;
        if fills && opacity < 1.0 {
            let bounds = svg.bounds(node, font_size, true)?.filter(|b| is_valid(*b));
            let area = bounds.unwrap_or([0.0, 0.0, svg.inner_width.get(), svg.inner_height.get()]);
            let canvas = self.canvas();
            self.canvas.replace(canvas.add_group(area));
            below = Some(canvas);
        }

        let clip = fragment(node.get("clip-path").as_deref());
        let clip = svg.paths.borrow().get(&clip).filter(|_| !clip.is_empty()).cloned();
        if let Some(clip) = clip {
            self.clip(node, &clip, font_size)?;
        }

        // Texts that do not start at their position are moved afterwards.
        let is_text_root = &*node.tag() == "text";
        let mut anchor = None;
        if is_text_root {
            anchor = node.get("text-anchor");
            let children = node.children().all()?;
            if let Some(first) = children.first().filter(|_| node.text().is_empty()) {
                anchor = first.get("text-anchor");
            }
        }
        let anchor = anchor.filter(|anchor| matches!(&**anchor, "middle" | "end"));
        let mut unmoved = None;
        if anchor.is_some() {
            let canvas = self.canvas();
            self.canvas.replace(canvas.add_group([0.0; 4]));
            unmoved = Some(canvas);
        }
        if node.is_displayed() && node.is_text() {
            node.text_bounds.set(Some(EMPTY));
        }

        if node.is_visible() {
            match self.draw_shape(node, font_size) {
                Err(Error::Point) => {}
                result => result?,
            }
        }
        let is_definition = matches!(
            &*node.tag(),
            "clipPath" | "filter" | "gradient" | "image" | "marker" | "mask" | "path" | "pattern" | "symbol"
        );
        if node.is_displayed() && !is_definition {
            let children = node.children();
            while let Some(child) = children.next()? {
                self.draw_node(&child, font_size, fills)?;
                if node.is_text()
                    && child.is_text()
                    && child.is_visible()
                    && let Some(bounds) = child.text_bounds.get().filter(|b| is_valid(*b))
                {
                    let all = node.text_bounds.get().unwrap_or(EMPTY);
                    node.text_bounds.set(Some(bounds::join(all, bounds)));
                }
            }
        }

        if let (Some(anchor), Some(canvas)) = (anchor, unmoved) {
            let group = self.canvas.replace(canvas.clone());
            canvas.push_state();
            let Some(bounds) = node.text_bounds.get() else {
                return stop("'Node' object has no attribute 'text_bounding_box'");
            };
            if is_valid(bounds) {
                let [x, y, width, height] = bounds;
                let area = [x - font_size, y - font_size, x + width + font_size, y + height + font_size];
                group.handle.set("BBox", area);
                canvas.translate(-if &*anchor == "middle" { width / 2.0 } else { width }, 0.0);
            }
            canvas.draw_x_object(&group.id);
            canvas.pop_state();
        }
        let mask = svg.masks.borrow().get(&fragment(node.get("mask").as_deref())).cloned();
        if let Some(mask) = mask {
            // The reference gives the opacity as the font size.
            self.paint_mask(node, &mask, opacity)?;
        }
        if fills {
            self.fill_stroke(node, font_size, false)?;
        }
        self.draw_markers(node, font_size, fills)?;
        if let Some(canvas) = below {
            let group = self.canvas.replace(canvas.clone());
            canvas.set_named_alpha(&alpha_name(opacity), opacity, true, true);
            canvas.draw_x_object(&group.id);
        }
        if is_text_root {
            svg.cursor.set((0.0, 0.0));
            svg.cursor_moved.set((0.0, 0.0));
        }
        if fills {
            self.canvas().pop_state();
        }
        self.depth.set(self.depth.get() - 1);
        Ok(())
    }

    fn draw_shape(&self, node: &Rc<Node>, font_size: f64) -> Outcome<()> {
        match &*node.tag() {
            "a" | "text" | "textPath" | "tspan" => self.text(node, font_size),
            "circle" => self.circle(node, font_size),
            "clipPath" => {
                if let Some(id) = node.get("id") {
                    self.svg.paths.borrow_mut().insert(id.to_string(), node.clone());
                }
                Ok(())
            }
            "ellipse" => self.ellipse(node, font_size),
            "image" => self.image(node, font_size),
            "line" => self.line(node, font_size),
            "path" => self.path(node, font_size),
            "polyline" => self.polyline(node, font_size),
            "polygon" => {
                self.polyline(node, font_size)?;
                self.canvas().close();
                Ok(())
            }
            "rect" => self.rectangle(node, font_size),
            "svg" => self.inner_svg(node, font_size),
            "use" => self.use_element(node, font_size),
            _ => Ok(()),
        }
    }

    fn clip(&self, node: &Rc<Node>, clip: &Rc<Node>, font_size: f64) -> Outcome<()> {
        let canvas = self.canvas();
        let old = canvas.matrix();
        if clip.is("clipPathUnits", "objectBoundingBox") {
            let (x, y) = self.svg.point_of(node, "x", "y", font_size)?;
            let (width, height) = self.svg.point_of(node, "width", "height", font_size)?;
            canvas.transform(Matrix::new([width, 0.0, 0.0, height, x, y]));
        }
        let tag = clip.tag();
        clip.set_tag("g");
        self.draw_node(clip, font_size, false)?;
        clip.set_tag(&tag);
        // An empty path hides everything.
        canvas.rectangle([0.0; 4]);
        canvas.clip(false);
        let new = canvas.matrix();
        if new.determinant() != 0.0 {
            canvas.transform(old.then(&new.invert()));
        }
        Ok(())
    }

    fn preserve_ratio(
        &self,
        node: &Rc<Node>,
        font_size: f64,
        width: f64,
        height: f64,
        view_box: Option<Vec<f64>>,
    ) -> Outcome<Ratio> {
        let svg = self.svg;
        const SAME: Ratio = Ratio { scale_x: 1.0, scale_y: 1.0, x: 0.0, y: 0.0 };
        let view_box = match view_box {
            Some(view_box) => Some(view_box),
            None => node.view_box()?,
        };
        let (view_width, view_height) = match view_box.as_deref() {
            Some([_, _, w, h]) => (*w, *h),
            Some(_) => return stop("not enough values to unpack"),
            None if Rc::ptr_eq(&*svg.tree.borrow(), node) => match svg.intrinsic(font_size)? {
                (Some(w), Some(h)) => (w, h),
                _ => return Ok(SAME),
            },
            None => return Ok(SAME),
        };
        let mut scale_x = if view_width == 0.0 { 1.0 } else { width / view_width };
        let mut scale_y = if view_height == 0.0 { 1.0 } else { height / view_height };
        let aspect = node.get("preserveAspectRatio").unwrap_or_else(|| "xMidYMid".into());
        let mut aspect = pyext::split_ws(&aspect);
        let Some(align) = aspect.next() else { return stop("list index out of range") };
        let (x_align, y_align) = alignment(align);
        if align != "none" {
            let scale = if aspect.next() == Some("slice") { scale_x.max(scale_y) } else { scale_x.min(scale_y) };
            (scale_x, scale_y) = (scale, scale);
        }
        let (mut x, mut y);
        if &*node.tag() == "marker" {
            (x, y) = svg.point_of(node, "refX", "refY", font_size)?;
        } else {
            let place = |align: &str, space: f64| match align {
                "mid" => space / 2.0,
                "max" => space,
                _ => 0.0,
            };
            x = place(&x_align, width - view_width * scale_x);
            y = place(&y_align, height - view_height * scale_y);
        }
        if let Some(view_box) = &view_box {
            x -= view_box[0] * scale_x;
            y -= view_box[1] * scale_y;
        }
        Ok(Ratio { scale_x, scale_y, x, y })
    }

    fn inner_svg(&self, node: &Rc<Node>, font_size: f64) -> Outcome<()> {
        let svg = self.svg;
        let canvas = self.canvas();
        let (x, y) = svg.point_of(node, "x", "y", font_size)?;
        canvas.translate(x, y);
        let is_root = Rc::ptr_eq(&*svg.tree.borrow(), node);
        let (width, height) = if is_root {
            (svg.width.get(), svg.height.get())
        } else if let (Some(width), Some(height)) = (node.get("width"), node.get("height")) {
            svg.point(Some(&width), Some(&height), font_size)?
        } else {
            node.set_tag("g");
            let bounds = svg.find_bounds(node, font_size, true)?;
            node.set_tag("svg");
            if is_valid(bounds) { (bounds[0] + bounds[2], bounds[1] + bounds[3]) } else { (0.0, 0.0) }
        };
        svg.set_size(node, width, height)?;
        let ratio = self.preserve_ratio(node, font_size, width, height, None)?;
        if !is_root && matches!(node.get("overflow").as_deref(), None | Some("hidden")) {
            canvas.rectangle([0.0, 0.0, width, height]);
            canvas.clip(false);
        }
        canvas.transform(Matrix::new([ratio.scale_x, 0.0, 0.0, ratio.scale_y, ratio.x, ratio.y]));
        Ok(())
    }

    fn image(&self, node: &Rc<Node>, font_size: f64) -> Outcome<()> {
        let svg = self.svg;
        let canvas = self.canvas();
        let (x, y) = svg.point_of(node, "x", "y", font_size)?;
        canvas.translate(x, y);
        let base = node.get("{http://www.w3.org/XML/1998/namespace}base").filter(|base| !base.is_empty());
        let url = node.href(base.as_deref().or(svg.url.as_deref())).unwrap_or_default();
        let Some(image) = canvas.shared.sources.get(&url, "image/*", &word("from-image")) else { return Ok(()) };
        let (width, height) = svg.point_of(node, "width", "height", font_size)?;
        let intrinsic = image.try_intrinsic_size(1.0, font_size)?;
        let (own_width, own_height) = match (intrinsic.width, intrinsic.height, intrinsic.ratio) {
            (Some(w), Some(h), _) => (w, h),
            (None, None, Some(ratio)) if width != 0.0 || height != 0.0 => {
                if width == 0.0 {
                    (ratio * height, height)
                } else {
                    (width, divide(width, ratio)?)
                }
            }
            (None, None, _) => (300.0, 150.0),
            (_, _, None) => return stop("unsupported operand type(s) for *: 'NoneType' and 'float'"),
            (None, Some(h), Some(ratio)) => (ratio * h, h),
            (Some(w), None, Some(ratio)) => (w, divide(w, ratio)?),
        };
        let width = if width == 0.0 { own_width } else { width };
        let height = if height == 0.0 { own_height } else { height };
        let area = vec![0.0, 0.0, own_width, own_height];
        let ratio = self.preserve_ratio(node, font_size, width, height, Some(area))?;
        canvas.rectangle([0.0, 0.0, width, height]);
        canvas.clip(false);
        canvas.push_state();
        canvas.transform(Matrix::new([ratio.scale_x, 0.0, 0.0, ratio.scale_y, ratio.x, ratio.y]));
        image.draw(&canvas, own_width, own_height, true);
        canvas.pop_state();
        Ok(())
    }

    /// Uses a gradient, a pattern or a colour from now on. Gives whether
    /// there is any.
    fn set_paint(&self, node: &Rc<Node>, font_size: f64, is_stroke: bool) -> Outcome<bool> {
        let name = if is_stroke { "stroke" } else { "fill" };
        let value = node.get(name).or_else(|| (!is_stroke).then(|| "black".into()));
        let (source, paint) = paint_of(value.as_deref());
        let opacity = alpha(node.get(if is_stroke { "stroke-opacity" } else { "fill-opacity" }).as_deref())?;
        if let Some(source) = source {
            let gradient = self.svg.gradients.borrow().get(&source).cloned();
            let pattern = self.svg.patterns.borrow().get(&source).cloned();
            let is_drawn = if let Some(gradient) = gradient {
                self.draw_gradient(node, &gradient, font_size, opacity, is_stroke)?
            } else if let Some(pattern) = pattern {
                self.draw_pattern(node, &pattern, font_size, opacity, is_stroke)?
            } else {
                false
            };
            if is_drawn {
                return Ok(true);
            }
        }
        if let Some(paint) = &paint {
            let mut color = color(paint)?;
            color.alpha *= opacity;
            self.canvas().set_color(color, is_stroke);
        }
        Ok(paint.is_some())
    }

    fn fill_stroke(&self, node: &Rc<Node>, font_size: f64, is_text: bool) -> Outcome<()> {
        if !is_text && matches!(&*node.tag(), "text" | "textPath" | "a") {
            return Ok(());
        }
        let has_fill = self.set_paint(node, font_size, false)?;
        let mut has_stroke = self.set_paint(node, font_size, true)?;
        let canvas = self.canvas();
        let width = self.svg.length(Some(node.get("stroke-width").as_deref().unwrap_or("1px")), font_size)?;
        if width == 0.0 {
            has_stroke = false;
        } else {
            canvas.set_line_width(width);
        }
        if let Some((lengths, offset)) = self.dashes(node, font_size)? {
            canvas.set_dash(&lengths, offset);
        }
        canvas.set_line_cap(match node.get("stroke-linecap").as_deref() {
            Some("round") => 1,
            Some("square") => 2,
            _ => 0,
        });
        canvas.set_line_join(match node.get("stroke-linejoin").as_deref() {
            Some("round") => 1,
            Some("bevel") => 2,
            _ => 0,
        });
        let limit = node.get("stroke-miterlimit").map_or(Ok(4.0), |limit| number(&limit))?;
        canvas.set_miter_limit(if limit < 0.0 { 4.0 } else { limit });
        let is_even_odd = node.is("fill-rule", "evenodd");
        match (has_fill, has_stroke) {
            (true, true) if is_text => canvas.set_text_rendering(2),
            (false, true) if is_text => canvas.set_text_rendering(1),
            (true, false) if is_text => canvas.set_text_rendering(0),
            (false, false) if is_text => canvas.set_text_rendering(3),
            (true, true) => canvas.fill_and_stroke(is_even_odd),
            (false, true) => canvas.stroke(),
            (true, false) => canvas.fill(is_even_odd),
            (false, false) => canvas.end(),
        }
        Ok(())
    }
}
