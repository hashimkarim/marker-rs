//! Checks the fields of a request as pydantic does, with its error reports.

use serde_json::{Map, Value, json};

/// What a field holds.
pub enum Kind {
    Text,
    Bool,
    Int,
    Object,
    OneOf(&'static [&'static str]),
}

pub struct Field {
    pub name: &'static str,
    pub kind: Kind,
    /// The value if the request has none; without it the field is required.
    pub default: Option<Value>,
    pub is_nullable: bool,
}

impl Field {
    pub fn new(name: &'static str, kind: Kind) -> Self {
        Field { name, kind, default: None, is_nullable: false }
    }

    pub fn default(mut self, value: Value) -> Self {
        self.default = Some(value);
        self
    }

    pub fn nullable(mut self) -> Self {
        self.is_nullable = true;
        self
    }
}

pub fn error(kind: &str, place: Value, message: &str, input: Value) -> Value {
    json!({"type": kind, "loc": place, "msg": message, "input": input})
}

impl Kind {
    fn read(&self, value: &Value) -> Result<Value, (&'static str, String, Value)> {
        let number = value.as_f64();
        let fail = |kind, message: &str| Err((kind, message.to_owned(), Value::Null));
        match self {
            Kind::Text if value.is_string() => Ok(value.clone()),
            Kind::Text => fail("string_type", "Input should be a valid string"),
            Kind::Object if value.is_object() => Ok(value.clone()),
            Kind::Object => fail("dict_type", "Input should be a valid dictionary"),
            Kind::OneOf(names) if value.as_str().is_some_and(|v| names.contains(&v)) => Ok(value.clone()),
            Kind::OneOf(names) => {
                let quoted: Vec<String> = names.iter().map(|n| format!("'{n}'")).collect();
                let (last, first) = quoted.split_last().expect("a choice has names");
                let expected = format!("{} or {last}", first.join(", "));
                Err(("literal_error", format!("Input should be {expected}"), json!({"expected": expected})))
            }
            Kind::Bool => match value {
                Value::Bool(b) => Ok(json!(b)),
                Value::Number(_) if number == Some(0.0) || number == Some(1.0) => Ok(json!(number == Some(1.0))),
                Value::String(text) => match text.to_lowercase().as_str() {
                    "0" | "off" | "f" | "false" | "n" | "no" => Ok(json!(false)),
                    "1" | "on" | "t" | "true" | "y" | "yes" => Ok(json!(true)),
                    _ => fail("bool_parsing", "Input should be a valid boolean, unable to interpret input"),
                },
                Value::Number(_) if value.is_i64() || value.is_u64() => {
                    fail("bool_parsing", "Input should be a valid boolean, unable to interpret input")
                }
                _ => fail("bool_type", "Input should be a valid boolean"),
            },
            Kind::Int => match value {
                Value::Bool(b) => Ok(json!(i64::from(*b))),
                Value::Number(_) if value.is_i64() => Ok(value.clone()),
                Value::Number(_) if number.is_some_and(|n| n.fract() == 0.0) => Ok(json!(number.map(|n| n as i64))),
                Value::Number(_) => {
                    fail("int_from_float", "Input should be a valid integer, got a number with a fractional part")
                }
                Value::String(text) => match crate::click::parse_int(text) {
                    Some(n) => Ok(json!(n)),
                    None => {
                        fail("int_parsing", "Input should be a valid integer, unable to parse string as an integer")
                    }
                },
                _ => fail("int_type", "Input should be a valid integer"),
            },
        }
    }
}

/// The values of all fields, or what is wrong with them.
pub fn check(fields: &[Field], input: &Map<String, Value>) -> Result<Map<String, Value>, Vec<Value>> {
    let (mut values, mut errors) = (Map::new(), Vec::new());
    for field in fields {
        let place = json!(["body", field.name]);
        let value = match (input.get(field.name), &field.default) {
            (None, Some(default)) => default.clone(),
            (None, None) => {
                errors.push(error("missing", place, "Field required", json!(input)));
                continue;
            }
            (Some(Value::Null), _) if field.is_nullable => Value::Null,
            (Some(value), _) => match field.kind.read(value) {
                Ok(value) => value,
                Err((kind, message, context)) => {
                    let mut report = error(kind, place, &message, value.clone());
                    if !context.is_null() {
                        report["ctx"] = context;
                    }
                    errors.push(report);
                    continue;
                }
            },
        };
        values.insert(field.name.to_owned(), value);
    }
    if errors.is_empty() { Ok(values) } else { Err(errors) }
}
