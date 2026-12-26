use std::sync::LazyLock;

use serde_json::{Map, Value};

/// Every schema as each service wants it, written by `tools/gen_llm.py`.
static SCHEMAS: LazyLock<Map<String, Value>> =
    LazyLock::new(|| serde_json::from_str(include_str!("schemas.json")).expect("valid JSON"));

/// The form of an answer, by the name of its Python class.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Schema(pub &'static str);

impl Schema {
    pub(super) fn of_service(self, service: &str) -> &'static Value {
        &SCHEMAS[self.0][service]
    }

    /// The answer with its known fields only, if it has the right form.
    pub(super) fn validate(self, value: &Value) -> Option<Value> {
        // The form with all its parts in place.
        validate(self.of_service("gemini"), value)
    }
}

/// `pydantic`'s validation of JSON, which reads numbers in a lenient way.
fn validate(schema: &Value, value: &Value) -> Option<Value> {
    match schema["type"].as_str()? {
        "STRING" => {
            let options = schema["enum"].as_array();
            (value.is_string() && options.is_none_or(|o| o.contains(value))).then(|| value.clone())
        }
        "INTEGER" => {
            let whole = |f: f64| (f.fract() == 0.0).then_some(f as i64);
            let number = match value {
                Value::Number(n) => n.as_i64().or_else(|| whole(n.as_f64()?)),
                Value::String(s) => s.trim().parse().ok(),
                Value::Bool(b) => Some(*b as i64),
                _ => None,
            };
            number.map(Value::from)
        }
        "ARRAY" => value.as_array()?.iter().map(|v| validate(&schema["items"], v)).collect(),
        "OBJECT" => {
            let value = value.as_object()?;
            let field = |(name, schema): (&String, _)| Some((name.clone(), validate(schema, value.get(name)?)?));
            schema["properties"].as_object()?.iter().map(field).collect()
        }
        other => panic!("schemas have no {other}"),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::Schema;

    #[test]
    fn validates() {
        let ok = json!({"extra": 1, "score": 4.0, "comparison": "a", "corrected_html": "b", "analysis": "c"});
        let read = Schema("TableSchema").validate(&ok).unwrap();
        assert_eq!(read.to_string(), r#"{"comparison":"a","corrected_html":"b","analysis":"c","score":4}"#);
        for (field, wrong) in [("score", json!(4.5)), ("score", json!("x")), ("analysis", json!(null))] {
            let mut bad = ok.clone();
            bad[field] = wrong;
            assert_eq!(Schema("TableSchema").validate(&bad), None);
        }
        let blocks = json!({"analysis": "", "correction_type": "x", "blocks": [{"id": "1", "html": 2}]});
        assert_eq!(Schema("SectionHeaderSchema").validate(&blocks), None);
    }
}
