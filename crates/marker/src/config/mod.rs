//! Settings of the pipeline's components.
//!
//! As in Python, one flat map configures everything: a key sets the attribute
//! of that name on every component that has it, and `ClassName_key` sets it on
//! one component only.

use serde_json::{Map, Value};

use crate::Result;
use crate::schema::BlockType;

pub type Config = Map<String, Value>;

/// A setting that can be read from a config value.
pub trait Setting: Sized {
    fn read(value: &Value) -> Option<Self>;

    fn read_all(value: &Value) -> Option<Vec<Self>> {
        value.as_array()?.iter().map(Self::read).collect()
    }
}

impl Setting for bool {
    fn read(value: &Value) -> Option<Self> {
        // Any value works where Python only tests for truth.
        Some(match value {
            Value::Null => false,
            Value::Bool(b) => *b,
            Value::Number(n) => n.as_f64() != Some(0.0),
            Value::String(s) => !s.is_empty(),
            Value::Array(a) => !a.is_empty(),
            Value::Object(o) => !o.is_empty(),
        })
    }
}

impl Setting for String {
    fn read(value: &Value) -> Option<Self> {
        value.as_str().map(str::to_owned)
    }
}

impl Setting for f64 {
    fn read(value: &Value) -> Option<Self> {
        value.as_f64()
    }
}

impl Setting for i64 {
    fn read(value: &Value) -> Option<Self> {
        value.as_i64().or_else(|| value.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64))
    }
}

impl Setting for usize {
    fn read(value: &Value) -> Option<Self> {
        i64::read(value)?.try_into().ok()
    }
}

impl Setting for BlockType {
    fn read(value: &Value) -> Option<Self> {
        value.as_str()?.parse().ok()
    }

    /// Python never makes block types of the names in a config file, so they
    /// match no block, and whatever is there stands for an empty list.
    fn read_all(value: &Value) -> Option<Vec<Self>> {
        (value.is_array() || value.is_string()).then(Vec::new)
    }
}

impl<T: Setting> Setting for Option<T> {
    fn read(value: &Value) -> Option<Self> {
        if value.is_null() { Some(None) } else { T::read(value).map(Some) }
    }
}

impl<T: Setting> Setting for Vec<T> {
    fn read(value: &Value) -> Option<Self> {
        T::read_all(value)
    }
}

impl<T: Setting, const N: usize> Setting for [T; N] {
    fn read(value: &Value) -> Option<Self> {
        Vec::read(value)?.try_into().ok()
    }
}

/// Sets `field` from the plain key, then from the one naming the class.
pub fn assign<T: Setting>(field: &mut T, class: &str, name: &str, config: &Config) -> Result<()> {
    for key in [name.to_owned(), format!("{class}_{name}")] {
        if let Some(value) = config.get(&key) {
            *field = T::read(value).ok_or_else(|| format!("invalid value for {key}: {value}"))?;
        }
    }
    Ok(())
}

/// Declares a component's settings with their defaults, named after the
/// Python class they belong to.
#[macro_export]
macro_rules! settings {
    ($(#[$meta:meta])* $class:ident { $($(#[$doc:meta])* $field:ident: $type:ty = $default:expr,)* }) => {
        $(#[$meta])*
        #[derive(Clone, Debug)]
        pub struct $class {
            $($(#[$doc])* pub $field: $type,)*
        }

        impl Default for $class {
            fn default() -> Self {
                $class { $($field: $default,)* }
            }
        }

        impl $class {
            #[allow(dead_code)]
            pub fn new(config: &$crate::config::Config) -> $crate::Result<Self> {
                Self::named(stringify!($class), config)
            }

            /// The settings of the class `class`, where several share them.
            #[allow(unused_variables, unused_mut)]
            pub fn named(class: &str, config: &$crate::config::Config) -> $crate::Result<Self> {
                let mut out = Self::default();
                $($crate::config::assign(&mut out.$field, class, stringify!($field), config)?;)*
                Ok(out)
            }
        }
    };
}
