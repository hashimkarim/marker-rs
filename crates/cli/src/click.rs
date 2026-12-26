//! Command lines as Click 8.5 reads them, with its messages and help pages.

use std::sync::LazyLock;

use pyext::difflib::SequenceMatcher;
use serde_json::{Map, Value, json};

/// What an option takes.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Flag,
    Text,
    Path,
    Int,
    Float,
    Bool,
    Choice(&'static [&'static str]),
}

impl Kind {
    /// The placeholder on help pages.
    fn metavar(&self) -> String {
        match self {
            Kind::Flag => String::new(),
            Kind::Text => "TEXT".into(),
            Kind::Path => "PATH".into(),
            Kind::Int => "INTEGER".into(),
            Kind::Float => "FLOAT".into(),
            Kind::Bool => "BOOLEAN".into(),
            Kind::Choice(names) => format!("[{}]", names.join("|")),
        }
    }

    fn read(&self, text: &str) -> Result<Value, String> {
        let quoted = || python_repr(text);
        Ok(match self {
            Kind::Flag => json!(true),
            Kind::Text | Kind::Path => json!(text),
            Kind::Int => parse_int(text).ok_or_else(|| format!("{} is not a valid integer.", quoted()))?.into(),
            Kind::Float => parse_float(text).ok_or_else(|| format!("{} is not a valid float.", quoted()))?.into(),
            Kind::Bool => match pyext::strip(text).to_lowercase().as_str() {
                "1" | "yes" | "true" | "on" | "t" | "y" => json!(true),
                "" | "0" | "no" | "false" | "off" | "f" | "n" => json!(false),
                _ => {
                    return Err(format!(
                        "{} is not a valid boolean. Recognized values: , 0, 1, f, false, n, no, off, on, t, true, y, yes",
                        quoted()
                    ));
                }
            },
            Kind::Choice(names) if names.contains(&text) => json!(text),
            Kind::Choice(names) => {
                let names: Vec<String> = names.iter().map(|n| python_repr(n)).collect();
                return Err(format!("{} is not one of {}.", quoted(), names.join(", ")));
            }
        })
    }
}

/// `int(text)`
pub fn parse_int(text: &str) -> Option<i64> {
    digits(pyext::strip(text))?.parse().ok()
}

/// `float(text)`, for the values JSON knows.
fn parse_float(text: &str) -> Option<f64> {
    digits(pyext::strip(text))?.parse().ok().filter(|f: &f64| f.is_finite())
}

/// A number without the underscores that Python allows between digits.
fn digits(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let is_digit = |i: usize| bytes.get(i).is_some_and(u8::is_ascii_digit);
    let is_good = |i: usize| bytes[i] != b'_' || i > 0 && is_digit(i - 1) && is_digit(i + 1);
    (0..bytes.len()).all(is_good).then(|| text.replace('_', ""))
}

/// `repr(text)`
pub fn python_repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') { '"' } else { '\'' };
    let mut out = String::from(quote);
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => out.extend(['\\', c]),
            c if pyext::is_printable(c) => out.push(c),
            c if (c as u32) < 0x100 => out += &format!("\\x{:02x}", c as u32),
            c if (c as u32) < 0x10000 => out += &format!("\\u{:04x}", c as u32),
            c => out += &format!("\\U{:08x}", c as u32),
        }
    }
    out.push(quote);
    out
}

#[derive(Clone, Debug)]
pub struct Opt {
    /// The spellings, such as `-d` and `--debug`.
    pub names: Vec<String>,
    /// The name of the value.
    pub key: String,
    pub kind: Kind,
    /// The value if the option is absent; null stands for none.
    pub default: Value,
    /// Whether the option may stand without its value, which then stays null.
    pub is_value_optional: bool,
    pub help: String,
}

impl Opt {
    pub fn new(name: &str, kind: Kind, help: &str) -> Self {
        let default = if kind == Kind::Flag { json!(false) } else { Value::Null };
        Opt {
            names: vec![format!("--{name}")],
            key: name.to_owned(),
            kind,
            default,
            is_value_optional: false,
            help: help.to_owned(),
        }
    }

    pub fn short(mut self, name: &str) -> Self {
        self.names.insert(0, name.to_owned());
        self
    }

    pub fn default(mut self, value: impl Into<Value>) -> Self {
        self.default = value.into();
        self
    }

    /// The spelling in messages.
    fn hint(&self) -> String {
        self.names.iter().map(|n| format!("'{n}'")).collect::<Vec<_>>().join(" / ")
    }
}

/// A command with options and at most one argument.
pub struct Command {
    pub name: &'static str,
    pub help: &'static str,
    pub has_version: bool,
    /// The argument as the help page shows it.
    pub argument: Option<&'static str>,
    pub options: Vec<Opt>,
}

/// What a command line asks for.
#[derive(Debug)]
pub enum Parsed {
    Run {
        argument: Option<String>,
        /// All values: those on the command line first, in its order.
        values: Map<String, Value>,
    },
    /// Text to print instead.
    Print(String),
}

/// A wrong command line. `Display` gives what Click prints.
#[derive(Debug)]
pub struct UsageError {
    pub message: String,
    /// The usage lines before the message.
    pub usage: String,
}

impl UsageError {
    /// An error without the usage lines.
    pub fn plain(message: impl Into<String>) -> Self {
        UsageError { message: message.into(), usage: String::new() }
    }
}

impl std::fmt::Display for UsageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}Error: {}", self.usage, self.message)
    }
}

impl std::error::Error for UsageError {}

impl Command {
    fn all_options(&self) -> Vec<Opt> {
        let version = Opt::new("version", Kind::Flag, "Show the version and exit.");
        let help = Opt::new("help", Kind::Flag, "Show this message and exit.");
        self.has_version.then_some(version).into_iter().chain(self.options.iter().cloned()).chain([help]).collect()
    }

    /// An error with the usage lines.
    pub fn error(&self, message: String) -> UsageError {
        let usage = format!("{}\nTry '{} --help' for help.\n\n", self.usage(width()), self.name);
        UsageError { message, usage }
    }

    pub fn parse(&self, args: &[String]) -> Result<Parsed, UsageError> {
        let options = self.all_options();
        let found = self.split(args, &options)?;
        let mut order: Vec<usize> = Vec::new();
        for (option, _) in &found.options {
            if !order.contains(option) {
                order.push(*option);
            }
        }
        for &option in &order {
            match options[option].key.as_str() {
                "version" => return Ok(Parsed::Print(format!("marker-pdf, version {}\n", env!("CARGO_PKG_VERSION")))),
                "help" => return Ok(Parsed::Print(self.help_page(width()))),
                _ => {}
            }
        }
        let mut values = Map::new();
        for (i, option) in order.iter().map(|&i| (i, &options[i])) {
            let last = found.options.iter().rev().find(|(o, _)| *o == i).and_then(|(_, text)| text.as_deref());
            let value = match last {
                None if option.kind == Kind::Flag => json!(true),
                None => Value::Null,
                Some(text) => option
                    .kind
                    .read(text)
                    .map_err(|e| self.error(format!("Invalid value for {}: {e}", option.hint())))?,
            };
            values.insert(option.key.clone(), value);
        }
        let taken = usize::from(self.argument.is_some());
        if let Some(extra) = found.arguments.get(taken..).filter(|e| !e.is_empty()) {
            let s = if extra.len() == 1 { "" } else { "s" };
            return Err(self.error(format!("Got unexpected extra argument{s} ({})", extra.join(" "))));
        }
        for option in &self.options {
            values.entry(option.key.clone()).or_insert_with(|| option.default.clone());
        }
        Ok(Parsed::Run { argument: found.arguments.into_iter().next(), values })
    }

    /// Sorts the words of a command line into options and arguments.
    fn split(&self, args: &[String], options: &[Opt]) -> Result<Found, UsageError> {
        let find = |name: &str| options.iter().position(|o| o.names.iter().any(|n| n == name));
        let mut rest: Vec<String> = args.iter().rev().cloned().collect();
        let mut found = Found::default();
        // The value of an option from the words after it.
        let take = |name: &str, option: &Opt, rest: &mut Vec<String>| match rest.last() {
            None if option.is_value_optional => Ok(None),
            None => Err(UsageError::plain(format!("Option '{name}' requires an argument."))),
            Some(next) if option.is_value_optional && next.starts_with('-') && next.len() > 1 => Ok(None),
            Some(_) => Ok(rest.pop()),
        };
        while let Some(arg) = rest.pop() {
            if arg == "--" {
                found.arguments.extend(rest.drain(..).rev());
                break;
            }
            if !arg.starts_with('-') || arg.len() == 1 {
                found.arguments.push(arg);
                continue;
            }
            let (name, given) = match arg.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (arg.as_str(), None),
            };
            if let Some(i) = find(name).filter(|_| name.starts_with("--")) {
                let option = &options[i];
                let value = if option.kind != Kind::Flag {
                    rest.extend(given.map(str::to_owned));
                    take(name, option, &mut rest)?
                } else if given.is_some() {
                    return Err(UsageError::plain(format!("Option '{name}' does not take a value.")));
                } else {
                    None
                };
                found.options.push((i, value));
                continue;
            }
            if arg.starts_with("--") {
                return Err(self.error(no_such_option(name, options)));
            }
            for c in arg[1..].chars() {
                let name = format!("-{c}");
                let i = find(&name).ok_or_else(|| self.error(format!("No such option '{name}'.")))?;
                found.options.push((i, None));
            }
        }
        Ok(found)
    }

    fn usage(&self, width: usize) -> String {
        let prefix = format!("Usage: {} ", self.name);
        let args: Vec<String> =
            std::iter::once("[OPTIONS]".to_owned()).chain(self.argument.map(|a| format!("[{a}]"))).collect();
        wrap(&args.join(" "), width, &prefix, &" ".repeat(prefix.len())).join("\n")
    }

    pub fn help_page(&self, width: usize) -> String {
        let mut out = self.usage(width) + "\n";
        if !self.help.is_empty() {
            out.push('\n');
        }
        for line in wrap(self.help, width, "  ", "  ") {
            out += &(line + "\n");
        }
        out += "\nOptions:\n";
        let options = self.all_options();
        let term = |o: &Opt| {
            let metavar = o.kind.metavar();
            let names = o.names.join(", ");
            if metavar.is_empty() { names } else { format!("{names} {metavar}") }
        };
        let rows: Vec<(String, &Opt)> = options.iter().map(|o| (term(o), o)).collect();
        let column = rows.iter().map(|r| r.0.len()).max().unwrap_or(0).min(30) + 2;
        for (term, option) in rows {
            out += &format!("  {term}");
            let lines = wrap_paragraphs(&option.help, (width - column).saturating_sub(2).max(10));
            let Some((first, more)) = lines.split_first() else {
                out.push('\n');
                continue;
            };
            if term.len() + 2 <= column {
                out += &" ".repeat(column - term.len());
            } else {
                out += &format!("\n{}", " ".repeat(column + 2));
            }
            out += &format!("{first}\n");
            more.iter().for_each(|line| out += &format!("{}{line}\n", " ".repeat(column + 2)));
        }
        out
    }
}

#[derive(Default)]
struct Found {
    /// Positions of options, with their values.
    options: Vec<(usize, Option<String>)>,
    arguments: Vec<String>,
}

fn no_such_option(name: &str, options: &[Opt]) -> String {
    let word: Vec<char> = name.chars().collect();
    let mut close: Vec<(f64, &str)> = Vec::new();
    for other in options.iter().flat_map(|o| &o.names).filter(|n| n.starts_with("--")) {
        let letters: Vec<char> = other.chars().collect();
        let score = SequenceMatcher::new(&letters, &word, true).ratio();
        if score >= 0.6 {
            close.push((score, other));
        }
    }
    close.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(a.1)));
    close.dedup();
    let mut names: Vec<&str> = close.iter().take(3).map(|c| c.1).collect();
    names.sort_unstable();
    let list = names.iter().map(|n| format!("'{n}'")).collect::<Vec<_>>().join(", ");
    match names.len() {
        0 => format!("No such option '{name}'."),
        1 => format!("No such option '{name}'. Did you mean {list}?"),
        _ => format!("No such option '{name}'. (Did you mean one of: {list}?)"),
    }
}

/// The width of help pages in this terminal.
fn width() -> usize {
    let columns = || {
        // SAFETY: the call only writes to the struct, for which zeros are valid.
        unsafe {
            let mut size: libc::winsize = std::mem::zeroed();
            (libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut size) == 0).then_some(size.ws_col as usize)
        }
    };
    let set = std::env::var("COLUMNS").ok().and_then(|c| c.parse().ok()).filter(|c| *c > 0);
    let columns = set.or_else(columns).filter(|c| *c > 0).unwrap_or(80);
    columns.min(80).saturating_sub(2).max(50)
}

/// Paragraphs, which empty lines separate, each filled anew.
fn wrap_paragraphs(text: &str, width: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut paragraph: Vec<&str> = Vec::new();
    let mut indent = 0;
    for line in text.split('\n').chain([""]) {
        if !line.is_empty() {
            if paragraph.is_empty() {
                indent = line.len() - line.trim_start().len();
                paragraph.push(line.trim_start());
            } else {
                paragraph.push(line);
            }
        } else if !paragraph.is_empty() {
            if !out.is_empty() {
                out.push(String::new());
            }
            let indent = " ".repeat(indent);
            out.extend(wrap(&paragraph.join(" "), width, &indent, &indent));
            paragraph.clear();
        }
    }
    out
}

/// `textwrap.wrap(..., replace_whitespace=False)`
fn wrap(text: &str, width: usize, first_indent: &str, indent: &str) -> Vec<String> {
    static WORDS: LazyLock<fancy_regex::Regex> = LazyLock::new(|| {
        let (word, letter, nowhitespace) = (r#"[\w!"'&.,?]"#, r"[^\d\W]", r"[^\t\n\x0b\x0c\r ]");
        fancy_regex::Regex::new(&format!(
            r"[\t\n\x0b\x0c\r ]+|(?<={word})-{{2,}}(?=\w)|{nowhitespace}+?(?:-(?:(?<={letter}{{2}}-)|(?<={letter}-{letter}-))(?={letter}-?{letter})|(?=[\t\n\x0b\x0c\r ]|\z)|(?<={word})(?=-{{2,}}\w))"
        ))
        .unwrap()
    });
    let len = |s: &str| s.chars().count();
    let mut words: Vec<String> = Vec::new();
    let mut at = 0;
    for found in WORDS.find_iter(text).flatten() {
        words.extend((found.start() > at).then(|| text[at..found.start()].to_owned()));
        words.push(found.as_str().to_owned());
        at = found.end();
    }
    words.extend((at < text.len()).then(|| text[at..].to_owned()));
    words.reverse();

    let mut lines: Vec<String> = Vec::new();
    while !words.is_empty() {
        let indent = if lines.is_empty() { first_indent } else { indent };
        let room = width.saturating_sub(len(indent));
        let (mut line, mut used) = (Vec::new(), 0);
        if !lines.is_empty() && words.last().is_some_and(|w| w.trim().is_empty()) {
            words.pop();
        }
        while let Some(word) = words.pop_if(|w| used + len(w) <= room) {
            used += len(&word);
            line.push(word);
        }
        if let Some(word) = words.last_mut().filter(|w| len(w) > room) {
            let left = room.saturating_sub(used).max(1);
            let cut = word.char_indices().nth(left).map_or(word.len(), |c| c.0);
            let rest = word.split_off(cut);
            line.push(std::mem::replace(word, rest));
        }
        line.pop_if(|w| w.trim().is_empty());
        if !line.is_empty() {
            lines.push(format!("{indent}{}", line.concat()));
        }
    }
    lines
}
