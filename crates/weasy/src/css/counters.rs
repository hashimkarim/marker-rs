//! Counter styles: how numbers of lists and pages are written.

use std::collections::HashMap;
use std::rc::Rc;

use super::value::Value;

#[derive(Debug, Clone, PartialEq)]
pub enum System {
    Cyclic,
    /// Starts at this number.
    Fixed(i64),
    Symbolic,
    Alphabetic,
    Numeric,
    Additive,
    /// Another style, whose descriptors are used where there are none.
    Extends(Rc<str>),
}

impl System {
    /// The name that WeasyPrint compares with the styles already tried.
    fn name(&self) -> &str {
        match self {
            System::Cyclic => "cyclic",
            System::Fixed(_) => "fixed",
            System::Symbolic => "symbolic",
            System::Alphabetic => "alphabetic",
            System::Numeric => "numeric",
            System::Additive => "additive",
            System::Extends(name) => name,
        }
    }
}

/// A `@counter-style` rule. Images as symbols count as empty texts.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Style {
    pub system: Option<System>,
    pub negative: Option<(String, String)>,
    pub prefix: Option<String>,
    pub suffix: Option<String>,
    /// `None` inside is `auto`.
    pub ranges: Option<Vec<Option<(f64, f64)>>>,
    pub pad: Option<(i64, String)>,
    pub fallback: Option<Rc<str>>,
    pub symbols: Option<Vec<String>>,
    pub additive_symbols: Option<Vec<(i64, String)>>,
}

impl Style {
    fn fill_from(&mut self, other: &Style) {
        fn fill<T: Clone>(mine: &mut Option<T>, other: &Option<T>) {
            if mine.is_none() {
                mine.clone_from(other);
            }
        }
        fill(&mut self.negative, &other.negative);
        fill(&mut self.prefix, &other.prefix);
        fill(&mut self.suffix, &other.suffix);
        fill(&mut self.ranges, &other.ranges);
        fill(&mut self.pad, &other.pad);
        fill(&mut self.fallback, &other.fallback);
        fill(&mut self.symbols, &other.symbols);
        fill(&mut self.additive_symbols, &other.additive_symbols);
    }

    fn system(&self) -> System {
        self.system.clone().unwrap_or(System::Symbolic)
    }
}

#[derive(Debug, Clone, Default)]
pub struct Styles {
    pub styles: HashMap<Rc<str>, Style>,
}

impl Styles {
    /// The style that a value of `list-style-type` names.
    fn resolve(&self, name: &Value, tried: &mut Vec<String>) -> Option<Style> {
        if let Some(text) = name.tagged("string") {
            return Some(Style {
                system: Some(System::Cyclic),
                suffix: Some(String::new()),
                symbols: Some(vec![text.text().to_owned()]),
                ..Style::default()
            });
        }
        if let Some(arguments) = name.tagged("symbols()") {
            let system = match arguments.at(0).text() {
                "cyclic" => System::Cyclic,
                "numeric" => System::Numeric,
                "alphabetic" => System::Alphabetic,
                "fixed" => System::Fixed(1),
                _ => System::Symbolic,
            };
            return Some(Style {
                system: Some(system),
                suffix: Some(" ".to_owned()),
                symbols: Some(arguments.items()[1..].iter().map(|s| s.text().to_owned()).collect()),
                ..Style::default()
            });
        }
        let name = name.as_word()?;
        let mut style = self.styles.get(name)?.clone();
        if tried.iter().any(|t| t == name) {
            return None;
        }
        tried.push(name.to_owned());
        while let System::Extends(other) = style.system() {
            let Some(extended) = self.styles.get(&other) else { return Some(style) };
            style.system.clone_from(&extended.system);
            tried.push(other.to_string());
            if let System::Extends(next) = style.system()
                && tried.iter().any(|t| *t == *next)
            {
                style.system = Some(System::Extends("decimal".into()));
                continue;
            }
            style.fill_from(extended);
        }
        Some(style)
    }

    pub fn render_value(&self, number: i64, name: &Value) -> String {
        self.render(number, name, None)
    }

    fn render_decimal(&self, number: i64) -> String {
        self.render(number, &super::value::word("decimal"), None)
    }

    fn render(&self, number: i64, name: &Value, tried: Option<Vec<String>>) -> String {
        let mut names = tried.clone().unwrap_or_default();
        let Some(style) = self.resolve(name, &mut names) else {
            return if self.styles.contains_key("decimal") { self.render_decimal(number) } else { String::new() };
        };
        let system = style.system();
        if tried.is_some() && names.iter().any(|t| t == system.name()) {
            return self.render_decimal(number);
        }
        if tried.is_none() {
            names.clear();
        }
        names.push(name.text().to_owned());
        if matches!(system, System::Extends(_)) {
            return self.render_decimal(number);
        }
        let fall_back = || {
            let fallback = style.fallback.clone().unwrap_or_else(|| "decimal".into());
            self.render(number, &Value::Word(fallback), Some(names.clone()))
        };
        let least = match system {
            System::Alphabetic | System::Symbolic => 1.0,
            System::Additive => 0.0,
            _ => f64::NEG_INFINITY,
        };
        let is_in = |range: &Option<(f64, f64)>| {
            let (low, high) = range.unwrap_or((least, f64::INFINITY));
            (low..=high).contains(&(number as f64))
        };
        if !style.ranges.as_ref().map_or_else(|| is_in(&None), |ranges| ranges.iter().any(is_in)) {
            return fall_back();
        }
        let has_sign = number < 0 && !matches!(system, System::Cyclic | System::Fixed(_));
        let mut value = if has_sign { -number } else { number };
        let no_symbols = Vec::new();
        let symbols = style.symbols.as_ref().unwrap_or(&no_symbols);
        let count = symbols.len() as i64;
        let mut text = String::new();
        match system {
            System::Cyclic | System::Symbolic if count >= 1 => {
                text = symbols[(value - 1).rem_euclid(count) as usize].clone();
                if system == System::Symbolic {
                    text = crate::repeated(&text, ((value - 1).div_euclid(count) + 1).max(0) as usize);
                }
            }
            System::Fixed(first) if count >= 1 => {
                match usize::try_from(value - first).ok().and_then(|i| symbols.get(i)) {
                    Some(symbol) => text.clone_from(symbol),
                    None => return fall_back(),
                }
            }
            System::Alphabetic if count >= 2 => {
                let mut parts = Vec::new();
                while value != 0 {
                    value -= 1;
                    parts.push(&*symbols[(value % count) as usize]);
                    value /= count;
                }
                parts.reverse();
                text = parts.concat();
            }
            System::Numeric if value == 0 && count >= 1 => text.clone_from(&symbols[0]),
            System::Numeric if count >= 2 => {
                let mut parts = Vec::new();
                while value != 0 {
                    parts.push(&*symbols[(value % count) as usize]);
                    value /= count;
                }
                parts.reverse();
                text = parts.concat();
            }
            System::Additive => {
                let none = Vec::new();
                let symbols = style.additive_symbols.as_ref().unwrap_or(&none);
                if value == 0 {
                    match symbols.iter().rfind(|(weight, _)| *weight == 0) {
                        Some((_, symbol)) => text.clone_from(symbol),
                        None => return fall_back(),
                    }
                } else {
                    for (weight, symbol) in symbols {
                        if *weight == 0 {
                            break;
                        }
                        text += &crate::repeated(symbol, (value / weight) as usize);
                        value %= weight;
                        if value == 0 {
                            break;
                        }
                    }
                    if symbols.is_empty() || value != 0 {
                        return fall_back();
                    }
                }
            }
            _ => return self.render_decimal(value),
        }
        let (before, after) = match &style.negative {
            Some((before, after)) => (before.as_str(), after.as_str()),
            None => ("-", ""),
        };
        let length = |text: &str| text.chars().count() as i64;
        if let Some((width, symbol)) = &style.pad {
            let sign = if has_sign { length(before) + length(after) } else { 0 };
            let missing = width - length(&text) - sign;
            if missing > 0 {
                text = crate::repeated(symbol, missing as usize) + &text;
            }
        }
        if has_sign { format!("{before}{text}{after}") } else { text }
    }

    /// The text before an item of a list.
    pub fn render_marker(&self, name: &Value, number: i64) -> String {
        let Some(style) = self.resolve(name, &mut Vec::new()) else {
            let decimal = super::value::word("decimal");
            return if self.styles.contains_key("decimal") {
                self.render_marker(&decimal, number)
            } else {
                String::new()
            };
        };
        let prefix = style.prefix.unwrap_or_default();
        let suffix = style.suffix.unwrap_or_else(|| ". ".to_owned());
        format!("{prefix}{}{suffix}", self.render_value(number, name))
    }
}
