//! Values of properties. They have many shapes, so they are trees, like the
//! tuples of the Python code.

use std::rc::Rc;

use super::color::Paint;
use crate::gradient::Gradient;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    None,
    Px,
    Pt,
    Pc,
    In,
    Cm,
    Mm,
    Q,
    Em,
    Ex,
    Ch,
    Rem,
    Percent,
    /// A part of the free space in a grid.
    Fr,
}

impl Unit {
    /// The unit of a length. Only lower case counts.
    pub fn of_length(name: &str) -> Option<Unit> {
        Some(match name {
            "px" => Unit::Px,
            "pt" => Unit::Pt,
            "pc" => Unit::Pc,
            "in" => Unit::In,
            "cm" => Unit::Cm,
            "mm" => Unit::Mm,
            "q" => Unit::Q,
            "em" => Unit::Em,
            "ex" => Unit::Ex,
            "ch" => Unit::Ch,
            "rem" => Unit::Rem,
            _ => return None,
        })
    }

    /// How many pixels an absolute unit has.
    pub fn pixels(self) -> Option<f64> {
        Some(match self {
            Unit::Px => 1.0,
            Unit::Pt => 1.0 / 0.75,
            Unit::Pc => 16.0,
            Unit::In => 96.0,
            Unit::Cm => 96.0 / 2.54,
            Unit::Mm => 96.0 / 25.4,
            Unit::Q => 96.0 / 25.4 / 4.0,
            _ => return None,
        })
    }
}

/// How many radians a unit of angles has.
pub fn radians(unit: &str) -> Option<f64> {
    use std::f64::consts::PI;
    Some(match unit {
        "rad" => 1.0,
        "turn" => 2.0 * PI,
        "deg" => PI / 180.0,
        "grad" => PI / 200.0,
        _ => return None,
    })
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    None,
    /// A keyword, a name or a text.
    Word(Rc<str>),
    Int(i64),
    Num(f64),
    Dim(f64, Unit),
    /// Behind a pointer to keep values small.
    Paint(Rc<Paint>),
    List(Rc<[Value]>),
    Gradient(Rc<Gradient>),
}

pub const ZERO: Value = Value::Dim(0.0, Unit::Px);

pub fn paint(paint: Paint) -> Value {
    Value::Paint(Rc::new(paint))
}

pub fn word(text: &str) -> Value {
    Value::Word(text.into())
}

pub fn list(values: impl IntoIterator<Item = Value>) -> Value {
    Value::List(values.into_iter().collect())
}

/// A function or another tagged value.
pub fn tagged(tag: &str, value: Value) -> Value {
    list([word(tag), value])
}

impl Value {
    pub fn is(&self, text: &str) -> bool {
        matches!(self, Value::Word(w) if &**w == text)
    }

    pub fn is_any(&self, texts: &[&str]) -> bool {
        matches!(self, Value::Word(w) if texts.contains(&&**w))
    }

    pub fn as_word(&self) -> Option<&str> {
        if let Value::Word(w) = self { Some(w) } else { None }
    }

    /// The text of a word, or nothing.
    pub fn text(&self) -> &str {
        self.as_word().unwrap_or_default()
    }

    /// The parts of a list. Other values have none.
    pub fn items(&self) -> &[Value] {
        if let Value::List(items) = self { items } else { &[] }
    }

    /// A part of a list.
    pub fn at(&self, i: usize) -> &Value {
        self.items().get(i).unwrap_or(&Value::None)
    }

    /// Whether a list has this word.
    pub fn has(&self, text: &str) -> bool {
        self.items().iter().any(|v| v.is(text))
    }

    /// The value of a pair that starts with the tag.
    pub fn tagged(&self, tag: &str) -> Option<&Value> {
        self.at(0).is(tag).then(|| self.at(1))
    }

    /// A number, or the number of a length whatever its unit.
    pub fn as_num(&self) -> Option<f64> {
        match self {
            Value::Int(v) => Some(*v as f64),
            Value::Num(v) | Value::Dim(v, _) => Some(*v),
            _ => None,
        }
    }

    pub fn num(&self) -> f64 {
        self.as_num().unwrap_or(0.0)
    }

    pub fn as_int(&self) -> Option<i64> {
        if let Value::Int(v) = self { Some(*v) } else { None }
    }

    pub fn is_percent(&self) -> bool {
        matches!(self, Value::Dim(_, Unit::Percent))
    }

    pub fn is_none(&self) -> bool {
        *self == Value::None
    }

    pub fn paint(&self) -> Option<Paint> {
        if let Value::Paint(p) = self { Some(**p) } else { None }
    }
}
