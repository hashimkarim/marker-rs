//! Stages of the conversion of HTML to PDF.

use std::path::Path;

use marker::providers::WebPage;
use regex::Captures;
use serde_json::{Map, Value, json};
use weasy::Document;
use weasy::boxes::{BorderLine, BoxRef, Kind as Box, REPLACED, TABLE};
use weasy::css::color::{Paint, Space};
use weasy::css::property::Property;
use weasy::css::style::{Style, Styles};
use weasy::css::value::{Unit, Value as Css};
use weasy::dom::{Dom, Id, Kind};
use weasy::gradient::{Direction, Line, Shape, Size};
use weasy::layout::background::Background;
use weasy::layout::borders::Score;

use crate::Error;

/// What Marker adds to pages, without the font.
const EXTRA_CSS: &str = r#"
body { font-family: GoNotoCurrent-Regular, sans-serif; font-variant-ligatures: none;
  font-feature-settings: "liga" 0; text-rendering: optimizeLegibility; }
"#;

fn unit(unit: Unit) -> &'static str {
    match unit {
        Unit::None => "",
        Unit::Px => "px",
        Unit::Pt => "pt",
        Unit::Pc => "pc",
        Unit::In => "in",
        Unit::Cm => "cm",
        Unit::Mm => "mm",
        Unit::Q => "q",
        Unit::Em => "em",
        Unit::Ex => "ex",
        Unit::Ch => "ch",
        Unit::Rem => "rem",
        Unit::Percent => "%",
        Unit::Fr => "fr",
    }
}

fn paint(paint: Paint) -> Value {
    let Paint::Color(color) = paint else { return "currentcolor".into() };
    let space = match color.space {
        Space::Srgb => "srgb",
        Space::Hsl => "hsl",
        Space::Hwb => "hwb",
        space => return json!(["color", format!("{space:?}"), color.coordinates, color.alpha]),
    };
    json!(["color", space, color.coordinates[0], color.coordinates[1], color.coordinates[2], color.alpha])
}

fn css_value(property: Property, value: &Css) -> Value {
    match value {
        Css::None => Value::Null,
        Css::Word(text) => text.chars().take(80).collect::<String>().into(),
        Css::Int(number) => (*number as f64).into(),
        Css::Num(number) => (*number).into(),
        Css::Dim(number, u) => format!("{}{}", pyext::float_repr(*number), unit(*u)).into(),
        Css::Paint(color) => paint(**color),
        Css::List(items) => {
            let mut items: Vec<Value> = items.iter().map(|v| css_value(property, v)).collect();
            match property {
                Property::TextDecorationLine => items.sort_by_key(|v| v.to_string()),
                Property::ImageOrientation => items[1] = (items[1] == json!(1.0)).into(),
                _ => {}
            }
            items.into()
        }
        Css::Gradient(gradient) => {
            let colors: Vec<Value> = gradient.stops.iter().map(|s| paint(Paint::Color(s.color))).collect();
            let positions: Vec<Value> = gradient
                .stops
                .iter()
                .map(|s| s.position.as_ref().map_or(Value::Null, |p| css_value(property, p)))
                .collect();
            let (name, line) = match &gradient.line {
                Line::Linear(Direction::Angle(angle)) => ("LinearGradient", json!(["angle", angle, null, null, null])),
                Line::Linear(Direction::Corner { is_top, is_left }) => {
                    let corner = format!(
                        "{}_{}",
                        if *is_top { "top" } else { "bottom" },
                        if *is_left { "left" } else { "right" }
                    );
                    ("LinearGradient", json!(["corner", corner, null, null, null]))
                }
                Line::Radial { shape, size, center } => {
                    let shape = if *shape == Shape::Circle { "circle" } else { "ellipse" };
                    let size = match size {
                        Size::ClosestCorner => json!("closest-corner"),
                        Size::FarthestCorner => json!("farthest-corner"),
                        Size::ClosestSide => json!("closest-side"),
                        Size::FarthestSide => json!("farthest-side"),
                        Size::Explicit(x, y) => json!([css_value(property, x), css_value(property, y)]),
                    };
                    ("RadialGradient", json!([null, null, shape, size, css_value(property, center)]))
                }
            };
            json!([name, colors, positions, gradient.is_repeating, line])
        }
    }
}

fn tag(dom: &Dom, id: Id) -> String {
    let element = dom.element(id).unwrap();
    if element.namespace.is_empty() {
        element.name.to_string()
    } else {
        format!("{{{}}}{}", element.namespace, element.name)
    }
}

fn tree(dom: &Dom, id: Id) -> Value {
    match &dom.node(id).kind {
        Kind::Text(text) => text.as_str().into(),
        Kind::Element(element) => {
            let mut attributes: Vec<_> = element.attributes.iter().collect();
            attributes.sort();
            let attributes: Map<String, Value> =
                attributes.into_iter().map(|(name, value)| (name.to_string(), value.as_str().into())).collect();
            json!([tag(dom, id), attributes, dom.children(id).iter().map(|c| tree(dom, *c)).collect::<Vec<_>>()])
        }
        _ => "<!>".into(),
    }
}

fn style_values(style: &Style) -> Value {
    let mut values = Map::new();
    for property in Property::ALL {
        let value = css_value(*property, &style.get(*property));
        if value != css_value(*property, &property.initial()) {
            values.insert(property.name().replace('-', "_"), value);
        }
    }
    values.into()
}

pub fn styles(path: &Path) -> Result<Value, Error> {
    let html = String::from_utf8_lossy(&std::fs::read(path)?).into_owned();
    let styles = Styles::new(Dom::parse_html(&html), None, &[EXTRA_CSS]).ok_or("no root")?;
    let dom = &styles.context.dom;
    let mut out = Vec::new();
    for id in dom.subtree(styles.root) {
        let mut pseudos = vec![None];
        pseudos.extend(
            ["after", "before", "first-letter", "first-line", "footnote-call", "footnote-marker", "marker"].map(Some),
        );
        for pseudo in pseudos {
            if let Some(style) = styles.style(id, pseudo) {
                out.push(json!([tag(dom, id), pseudo, style_values(&style)]));
            }
        }
    }
    if let Some(failure) = weasy::take_failure() {
        return Err(failure.into());
    }
    Ok(json!({"tree": tree(dom, styles.root), "styles": out}))
}

/// The tree of a page, before its styles are read.
pub fn dom(path: &Path) -> Result<Value, Error> {
    let dom = Dom::parse_html(&source(path)?.html);
    let root = dom.root().ok_or("The page is empty.")?;
    Ok(json!({"tree": tree(&dom, root)}))
}

/// The page that a file becomes, with the styles that Marker adds.
fn source(path: &Path) -> Result<WebPage, Error> {
    if path.extension().is_none_or(|e| e != "html") {
        return WebPage::read(path);
    }
    let html = String::from_utf8_lossy(&std::fs::read(path)?).into_owned();
    Ok(WebPage { html, base_url: None, styles: vec![EXTRA_CSS.to_owned()] })
}

fn document(path: &Path) -> Result<Document, Error> {
    let page = source(path)?;
    let styles: Vec<&str> = page.styles.iter().map(String::as_str).collect();
    Ok(Document::open(&page.html, page.base_url.as_deref(), &styles)?)
}

fn class_name(new: &BoxRef) -> &'static str {
    match new.kind {
        Box::Block => "BlockBox",
        Box::Line => "LineBox",
        Box::Inline => "InlineBox",
        Box::Text => "TextBox",
        Box::InlineBlock => "InlineBlockBox",
        Box::BlockReplaced => "BlockReplacedBox",
        Box::InlineReplaced => "InlineReplacedBox",
        Box::Table => "TableBox",
        Box::InlineTable => "InlineTableBox",
        Box::RowGroup => "TableRowGroupBox",
        Box::Row => "TableRowBox",
        Box::ColumnGroup => "TableColumnGroupBox",
        Box::Column => "TableColumnBox",
        Box::Cell => "TableCellBox",
        Box::Caption => "TableCaptionBox",
        Box::Page => "PageBox",
        Box::Margin => "MarginBox",
        Box::FootnoteArea => "FootnoteAreaBox",
        Box::Flex => "FlexBox",
        Box::InlineFlex => "InlineFlexBox",
        Box::Grid => "GridBox",
        Box::InlineGrid => "InlineGridBox",
    }
}

fn border_lines(grid: &[Vec<(BorderLine, Score)>]) -> Value {
    let line = |((style, width, color), _): &(BorderLine, Score)| json!([&**style, width, paint(Paint::Color(*color))]);
    grid.iter().map(|row| row.iter().map(line).collect::<Value>()).collect()
}

/// A box and what is in it. `details` adds more to each box.
fn box_tree(new: &BoxRef, details: &dyn Fn(&BoxRef, &mut Map<String, Value>)) -> Value {
    let unwrapped = &new.real();
    let new = unwrapped;
    let mut out = Map::new();
    let is_nameless = new.tag.is_empty() || matches!(new.kind, Box::Page | Box::Margin);
    out.insert("type".into(), class_name(new).into());
    out.insert("tag".into(), if is_nameless { Value::Null } else { (&*new.tag).into() });
    let spaces = [new.has_leading_space.get(), new.has_trailing_space.get()];
    if spaces != [false; 2] {
        out.insert("spaces".into(), json!(spaces));
    }
    if new.is_text() {
        out.insert("text".into(), (&*new.text()).into());
    }
    if let Some(image) = &new.image {
        let size = image.intrinsic_size(1.0, 16.0);
        out.insert("image".into(), json!([size.width, size.height, size.ratio]));
    }
    if new.is_kind(Box::Cell) {
        out.insert("cell".into(), json!([new.grid_x.get(), new.colspan.get(), new.rowspan.get()]));
    }
    if new.is_a(TABLE) {
        let table = new.table();
        out.insert("columns".into(), table.column_groups.iter().map(|c| box_tree(c, details)).collect());
        let borders = table.borders.as_ref().map(|b| json!([border_lines(&b.vertical), border_lines(&b.horizontal)]));
        out.insert("borders".into(), borders.unwrap_or_default());
    }
    if let Some(strings) = new.string_set.borrow().as_ref().filter(|s| !s.borrow().is_empty()) {
        out.insert("strings".into(), strings.borrow().iter().map(|(name, text)| json!([&**name, text])).collect());
    }
    if let Some(label) = new.bookmark_label.borrow().as_ref().filter(|l| !l.is_empty()) {
        out.insert("bookmark".into(), (&**label).into());
    }
    details(new, &mut out);
    if !new.is_text() && !new.is_a(REPLACED) {
        out.insert("children".into(), new.children().iter().map(|c| box_tree(c, details)).collect());
    }
    out.into()
}

pub fn boxes(path: &Path) -> Result<Value, Error> {
    let document = document(path)?;
    let (root, footnotes) = document.build().ok_or("no root")?;
    let details = |new: &BoxRef, out: &mut Map<String, Value>| {
        let properties = [
            Property::Display,
            Property::Position,
            Property::Float,
            Property::WhiteSpace,
            Property::MarginTop,
            Property::Width,
            Property::BorderCollapse,
        ];
        out.insert("style".into(), properties.iter().map(|p| css_value(*p, &new.get(*p))).collect());
        if !new.border.0[0].is_auto() {
            out.insert("border".into(), new.border.0.iter().map(|b| b.get()).collect());
        }
    };
    let footnotes: Value = footnotes.iter().map(|f| box_tree(f, &details)).collect();
    let overflow = css_value(Property::Overflow, &root.viewport_overflow.borrow());
    Ok(json!({"root": box_tree(&root, &details), "footnotes": footnotes, "overflow": overflow}))
}

fn background(background: &Background) -> Value {
    let point = |(x, y): (f64, f64)| json!([x, y]);
    let layers = background.layers.iter().map(|layer| {
        let clipped = layer.clipped_boxes.iter().map(|r| {
            let mut out = vec![json!(r.x), json!(r.y), json!(r.width), json!(r.height)];
            out.extend(r.radii.iter().map(|radius| json!(radius)));
            Value::from(out)
        });
        let mut out = vec![json!(layer.painting_area), clipped.collect()];
        if let Some(image) = &layer.image {
            out.extend([point(image.size), point(image.position)]);
            out.push(css_value(Property::BackgroundRepeat, &image.repeat));
            out.push(json!(image.positioning_area));
        }
        Value::from(out)
    });
    json!([paint(Paint::Color(background.color)), layers.collect::<Value>()])
}

/// Where a box is on its page.
fn place(new: &BoxRef, out: &mut Map<String, Value>) {
    out.insert("at".into(), json!([new.position_x.get(), new.position_y.get(), new.width.get(), new.height.get()]));
    if new.is_text() {
        out.insert("baseline".into(), (new.baseline.get() + 0.0).into());
        out.insert("justified".into(), new.justification_spacing.get().into());
    } else {
        for (name, sides) in [("margin", &new.margin), ("padding", &new.padding), ("border", &new.border)] {
            out.insert(name.into(), sides.0.iter().map(|side| side.get()).collect());
        }
    }
    if new.is_kind(Box::Line) {
        out.insert("baseline".into(), (new.baseline.get() + 0.0).into());
    }
    if let Some(found) = &*new.background.borrow() {
        out.insert("background".into(), background(found));
    }
}

pub fn layout(path: &Path) -> Result<Value, Error> {
    let pages = document(path)?.layout();
    if let Some(failure) = weasy::take_failure() {
        return Err(failure.into());
    }
    let pages = pages.iter().map(|page| {
        let mut out = box_tree(page, &place);
        if let Some(canvas) = &*page.canvas_background.borrow() {
            out["canvas"] = background(canvas);
        }
        out
    });
    Ok(json!({"pages": pages.collect::<Value>()}))
}

/// The objects of the PDF file, before compression.
pub fn pdf(path: &Path) -> Result<Value, Error> {
    use weasy::pdf::md5::md5;
    use weasy::pdf::object::Object;
    let latin = |bytes: &[u8]| bytes.iter().map(|b| char::from(*b)).collect::<String>();
    let document = document(path)?;
    let pages = document.layout();
    let pdf = weasy::pdf::generate(&document, &pages);
    if let Some(failure) = weasy::take_failure() {
        return Err(failure.into());
    }
    let objects = pdf.objects.iter().skip(1).map(|object| {
        let value = object.value.borrow();
        let Some(content) = &*object.content.borrow() else {
            return latin(&value.as_ref().map(Object::to_bytes).unwrap_or_default()).into();
        };
        let Some(Object::Dict(mut dict)) = value.clone() else { return Value::Null };
        let is = |key: &str, text: &str| dict.0.iter().any(|(k, v)| k == key && v.to_bytes() == text.as_bytes());
        let is_font = dict.0.iter().any(|(k, _)| k == "Length1") || is("Subtype", "/OpenType");
        let shown: Value = if is("Subtype", "/Image") {
            let data = if is("Filter", "/DCTDecode") { jpeg_pixels(&content.data) } else { content.data.clone() };
            md5(&data).iter().map(|byte| format!("{byte:02x}")).collect::<String>().into()
        } else if is_font {
            "font".into()
        } else {
            latin(&content.data).split('\n').map(Value::from).collect()
        };
        dict.0.retain(|(key, _)| !["Filter", "Length1"].contains(&key.as_str()));
        json!([latin(&Object::Dict(dict).to_bytes()), shown])
    });
    let mut objects: Value = objects.collect();
    if path.extension().is_none_or(|e| e != "html") {
        // Names of images come from files that were compressed on the way.
        let mut names = std::collections::HashMap::new();
        let text = objects.to_string();
        let shown = regex::Regex::new(r"\bi[0-9a-f]{33}\b")?.replace_all(&text, |found: &Captures| {
            let next = format!("image{}", names.len());
            names.entry(found[0].to_owned()).or_insert(next).clone()
        });
        objects = serde_json::from_str(&shown)?;
    }
    Ok(json!({"objects": objects}))
}

/// The font files in the PDF file, for `parity/fonts.sh`.
pub fn fonts(path: &Path) -> Result<Value, Error> {
    use weasy::pdf::object::Object;
    let document = document(path)?;
    let pages = document.layout();
    let pdf = weasy::pdf::generate(&document, &pages);
    if let Some(failure) = weasy::take_failure() {
        return Err(failure.into());
    }
    let fonts = pdf.objects.iter().filter_map(|object| {
        let Some(Object::Dict(dict)) = &*object.value.borrow() else { return None };
        let is_font = |(key, value): &(String, Object)| {
            key == "Length1" || (key == "Subtype" && value.to_bytes() == b"/OpenType")
        };
        dict.0.iter().any(is_font).then_some(())?;
        let content = object.content.borrow();
        Some(content.as_ref()?.data.iter().map(|byte| format!("{byte:02x}")).collect::<String>())
    });
    Ok(json!({"fonts": fonts.collect::<Vec<_>>()}))
}

fn jpeg_pixels(file: &[u8]) -> Vec<u8> {
    use pictures::Pixels;
    match pictures::open(file).map(|picture| picture.pixels) {
        Ok(Pixels::Gray(image)) => image.data,
        Ok(Pixels::Cmyk(image)) => image.data.as_flattened().to_vec(),
        Ok(other) => other.to_rgb().data.as_flattened().to_vec(),
        Err(_) => Vec::new(),
    }
}
