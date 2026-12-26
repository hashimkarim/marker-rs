//! Stages of the conversion of HTML to PDF.

use std::path::Path;

use serde_json::{Map, Value, json};
use weasy::css::color::{Paint, Space};
use weasy::css::property::Property;
use weasy::css::style::{Style, Styles};
use weasy::css::value::{Unit, Value as Css};
use weasy::dom::{Dom, Id, Kind};
use weasy::gradient::{Direction, Line, Shape, Size};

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
