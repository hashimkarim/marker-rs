//! Where words can be broken, by the dictionaries of LibreOffice, as Pyphen
//! reads them.

use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use zip::ZipArchive;

/// The patterns of the languages whose licence allows it, in UTF-8. See
/// THIRD_PARTY.md.
const DICTIONARIES: &[u8] = include_bytes!("../../data/hyphenation.zip");

/// The text that replaces letters from `index` on. How many it replaces only
/// matters for the rest of the word, which nobody needs.
#[derive(Debug, Clone)]
struct Change {
    text: String,
    index: i64,
}

#[derive(Debug, Clone, Default)]
struct Point {
    value: u8,
    change: Option<Change>,
}

struct Pattern {
    offset: usize,
    points: Vec<Point>,
}

pub struct Dictionary {
    patterns: HashMap<String, Pattern>,
    longest: usize,
}

/// A folder with more dictionaries, named like `hyph_de_DE.dic` as LibreOffice
/// and Pyphen do. They come before the ones in the program.
fn folder() -> Option<&'static Path> {
    static FOLDER: OnceLock<Option<PathBuf>> = OnceLock::new();
    FOLDER.get_or_init(|| std::env::var_os("MARKER_HYPHENATION_DIR").map(PathBuf::from)).as_deref()
}

/// Names of dictionaries by language in lower case.
fn names() -> &'static HashMap<String, String> {
    static NAMES: OnceLock<HashMap<String, String>> = OnceLock::new();
    NAMES.get_or_init(|| {
        let archive = ZipArchive::new(Cursor::new(DICTIONARIES)).ok();
        let mut files: Vec<String> =
            archive.iter().flat_map(|a| a.file_names()).map(|name| format!("hyph_{name}.dic")).collect();
        let more = folder().and_then(|f| std::fs::read_dir(f).ok()).into_iter().flatten().flatten();
        files.extend(more.filter_map(|entry| entry.file_name().into_string().ok()));
        files.sort_unstable();
        files.dedup();
        let mut names: HashMap<String, String> = HashMap::new();
        for file in &files {
            let Some(name) = file.strip_prefix("hyph_").and_then(|f| f.strip_suffix(".dic")) else { continue };
            names.insert(name.to_lowercase(), name.to_owned());
            let short = name.split('_').next().unwrap_or(name).to_lowercase();
            names.entry(short).or_insert_with(|| name.to_owned());
        }
        names
    })
}

/// The patterns of a dictionary, without the encoding in its first line.
fn patterns(name: &str) -> Option<String> {
    if let Some(bytes) = folder().and_then(|f| std::fs::read(f.join(format!("hyph_{name}.dic"))).ok()) {
        let end = bytes.iter().position(|b| *b == b'\n')?;
        let label = match pyext::strip(std::str::from_utf8(&bytes[..end]).ok()?).to_lowercase() {
            label if label == "microsoft-cp1251" => "windows-1251".to_owned(),
            label => label.replace("iso8859", "iso-8859"),
        };
        let encoding = encoding_rs::Encoding::for_label(label.as_bytes())?;
        return Some(encoding.decode_without_bom_handling(&bytes[end + 1..]).0.into_owned());
    }
    let mut text = String::new();
    ZipArchive::new(Cursor::new(DICTIONARIES)).ok()?.by_name(name).ok()?.read_to_string(&mut text).ok()?;
    Some(text)
}

/// The language that has a dictionary for this one, and the name of the
/// dictionary.
pub fn dictionary_name(language: &str) -> Option<(&'static str, &'static str)> {
    let language = language.replace('-', "_").to_lowercase();
    let mut parts: Vec<&str> = language.split('_').collect();
    while !parts.is_empty() {
        if let Some((key, name)) = names().get_key_value(&parts.join("_")) {
            return Some((key, name));
        }
        parts.pop();
    }
    None
}

/// The dictionary with this name.
pub fn dictionary(name: &str) -> Option<&'static Dictionary> {
    static LOADED: Mutex<Option<HashMap<String, &'static Dictionary>>> = Mutex::new(None);
    let mut loaded = LOADED.lock().ok()?;
    let loaded = loaded.get_or_insert_default();
    if let Some(dictionary) = loaded.get(name) {
        return Some(dictionary);
    }
    let dictionary: &Dictionary = Box::leak(Box::new(Dictionary::read(&patterns(name)?)));
    loaded.insert(name.to_owned(), dictionary);
    Some(dictionary)
}

const IGNORED: [&str; 6] =
    ["%", "#", "LEFTHYPHENMIN", "RIGHTHYPHENMIN", "COMPOUNDLEFTHYPHENMIN", "COMPOUNDRIGHTHYPHENMIN"];

/// Replaces `^^hh` by the character.
fn unescape(pattern: &str) -> String {
    let mut parts = pattern.split("^^");
    let mut text = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        match part.get(..2).and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
            Some(code) => {
                text.push(code as char);
                text += &part[2..];
            }
            None => {
                text += "^^";
                text += part;
            }
        }
    }
    text
}

impl Dictionary {
    fn read(text: &str) -> Dictionary {
        let mut patterns = HashMap::new();
        for line in text.split('\n') {
            let line = pyext::strip(line);
            if line.is_empty() || IGNORED.iter().any(|i| line.starts_with(i)) {
                continue;
            }
            let line = unescape(line);
            let mut letters = line.as_str();
            let mut change = None;
            if line.contains('=')
                && let Some((pattern, alternative)) = line.split_once('/')
            {
                let mut parts = alternative.split(',');
                let number = |text: Option<&str>| text.and_then(|t| pyext::strip(t).parse::<i64>().ok());
                let text = parts.next().unwrap_or_default().to_owned();
                let (Some(index), Some(_)) = (number(parts.next()), number(parts.next())) else { continue };
                change = Some(Change { text, index: index + pattern.starts_with('.') as i64 });
                letters = pattern;
            }
            let mut tags = String::new();
            let mut points = Vec::new();
            let mut chars = letters.chars().peekable();
            loop {
                let digit = chars.next_if(char::is_ascii_digit);
                let letter = chars.next_if(|c| !c.is_ascii_digit());
                let value = digit.and_then(|d| d.to_digit(10)).unwrap_or(0) as u8;
                if let Some(change) = &mut change {
                    change.index -= 1;
                }
                points.push(Point { value, change: change.clone().filter(|_| value % 2 == 1) });
                tags.extend(letter);
                if digit.is_none() && letter.is_none() {
                    break;
                }
            }
            let Some(offset) = points.iter().position(|p| p.value > 0) else { continue };
            let end = points.iter().rposition(|p| p.value > 0).map_or(points.len(), |end| end + 1);
            patterns.insert(tags, Pattern { offset, points: points[offset..end].to_vec() });
        }
        let longest = patterns.keys().map(|tags| tags.chars().count()).max().unwrap_or(0);
        Dictionary { patterns, longest }
    }

    /// The first parts of the word at each place where it can be broken, from
    /// the last place on.
    pub fn first_parts(&self, word: &str, left: i64, right: i64) -> Vec<String> {
        let letters: Vec<char> = word.chars().collect();
        let pointed: Vec<char> = format!(".{}.", word.to_lowercase()).chars().collect();
        let mut best = vec![Point::default(); pointed.len() + 1];
        for start in 0..pointed.len() - 1 {
            let mut tags = String::new();
            for letter in &pointed[start..pointed.len().min(start + self.longest)] {
                tags.push(*letter);
                let Some(pattern) = self.patterns.get(&tags) else { continue };
                for (best, point) in best[start + pattern.offset..].iter_mut().zip(&pattern.points) {
                    if point.value >= best.value {
                        *best = point.clone();
                    }
                }
            }
        }
        let is_upper = letters.iter().any(|c| c.is_uppercase()) && !letters.iter().any(|c| c.is_lowercase());
        let mut parts = Vec::new();
        for (i, point) in best.iter().enumerate().rev() {
            let position = i as i64 - 1;
            if point.value % 2 == 0 || position < left || position > letters.len() as i64 - right {
                continue;
            }
            let first = |end: i64| letters[..end.clamp(0, letters.len() as i64) as usize].iter().collect::<String>();
            parts.push(match &point.change {
                Some(change) => {
                    let text = change.text.split('=').next().unwrap_or_default();
                    let text = if is_upper { text.to_uppercase() } else { text.to_owned() };
                    first(position + change.index) + &text
                }
                None => first(position),
            });
        }
        parts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hyphenates_like_pyphen() {
        let parts = |language: &str, word: &str| {
            dictionary(dictionary_name(language).unwrap().1).unwrap().first_parts(word, 2, 2)
        };
        assert_eq!(dictionary_name("en"), Some(("en", "en_GB")));
        assert_eq!(parts("nl-NL", "lettergrepen"), ["lettergre", "letter", "let"]);
        // Letters change where German words were broken once.
        assert_eq!(parts("hu", "kulissza")[0], "kulisz");
    }
}
