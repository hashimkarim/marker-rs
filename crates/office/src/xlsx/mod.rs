//! Excel files, read as openpyxl does.

mod dates;
mod formula;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use regex::Regex;

use crate::archive::{Archive, join, normalize, split};
use crate::{Result, py_int};
use dates::Epoch;
use formula::Shared;
use xml::{self, Element};

const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const RELATIONSHIPS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const CONTENT_TYPES: &str = "http://schemas.openxmlformats.org/package/2006/content-types";
const CHART: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
const COMMENTS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments";
const STRINGS: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml";
const WORKBOOKS: [&str; 4] = [
    "application/vnd.ms-excel.template.macroEnabled.main+xml",
    "application/vnd.openxmlformats-officedocument.spreadsheetml.template.main+xml",
    "application/vnd.ms-excel.sheet.macroEnabled.main+xml",
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml",
];

/// What went wrong: values that make no sense are reported with the step
/// they were met in.
enum Error {
    Value,
    Other(String),
}

impl From<String> for Error {
    fn from(e: String) -> Error {
        Error::Other(e)
    }
}

type Found<T> = std::result::Result<T, Error>;

fn int(text: &str) -> Found<i64> {
    py_int(text).map_err(|_| Error::Value)
}

/// The HTML of an Excel file.
pub fn to_html(path: &Path) -> Result<String> {
    check_name(path)?;
    let mut archive = Archive::open(path)?;
    let mut step = "read manifest";
    let sheets = read(&mut archive, &mut step).map_err(|e| match e {
        Error::Other(message) => message,
        Error::Value => format!(
            "Unable to read workbook: could not {step} from {}.\nThis is most probably because the workbook \
             source files contain some invalid XML.\nPlease see the exception for more details.",
            archive.path
        ),
    })?;
    let mut out = String::new();
    for (name, sheet) in &sheets {
        let sheet = sheet.as_ref().ok_or("'Chartsheet' object has no attribute 'merged_cells'")?;
        out += &format!("<div><h1>{}</h1>", pyext::html_escape(name));
        sheet.write(&mut out)?;
        out += "</div>";
    }
    Ok(out)
}

/// openpyxl goes by the name of the file.
fn check_name(path: &Path) -> Result<()> {
    let extension = path.extension().map(|e| format!(".{}", e.to_string_lossy().to_lowercase()));
    match extension.unwrap_or_default().as_str() {
        ".xlsx" | ".xlsm" | ".xltx" | ".xltm" => Ok(()),
        ".xls" => Err("openpyxl does not support the old .xls file format, please use xlrd to read this file, or \
                       convert it to the more recent .xlsx file format."
            .to_string()),
        ".xlsb" => Err("openpyxl does not support binary format .xlsb, please convert this file to .xlsx format \
                        if you want to open it with openpyxl"
            .to_string()),
        other => Err(format!(
            "openpyxl does not support {other} file format, please check you can open it with Excel first. \
             Supported formats are: .xlsx,.xlsm,.xltx,.xltm"
        )),
    }
}

/// What the cells of a sheet need to know about the workbook.
struct Workbook {
    strings: Vec<String>,
    epoch: Epoch,
    /// For each cell style, whether it shows dates and whether durations.
    styles: Vec<(bool, bool)>,
}

struct Relationship {
    id: String,
    kind: String,
    target: String,
}

fn relationships(archive: &mut Archive, part: &str) -> Found<Vec<Relationship>> {
    let (folder, name) = split(part);
    let root = xml::parse(&archive.read(&join(&join(folder, "_rels"), &format!("{name}.rels")))?)?;
    let read = |e: &Element| {
        let [id, kind, target] = ["Id", "Type", "Target"].map(|n| e.attr(n).unwrap_or_default().to_string());
        let target = match target.strip_prefix('/') {
            _ if e.attr("TargetMode") == Some("External") => target,
            Some(absolute) => absolute.to_string(),
            None => normalize(&join(folder, &target)),
        };
        Relationship { id, kind, target }
    };
    Ok(root.all(RELATIONSHIPS, "Relationship").map(read).collect())
}

/// The name of each sheet, and the sheet unless it is a chart.
fn read(archive: &mut Archive, step: &mut &str) -> Found<Vec<(String, Option<Sheet>)>> {
    let manifest = xml::parse(&archive.read("[Content_Types].xml")?)?;
    let part_of_type = |kind: &str| {
        let mut parts = manifest.all(CONTENT_TYPES, "Override");
        let part = parts.find(|e| e.attr("ContentType") == Some(kind))?.attr("PartName")?;
        Some(part.get(1..).unwrap_or_default().to_string())
    };

    *step = "read strings";
    let mut strings = Vec::new();
    if let Some(path) = part_of_type(STRINGS) {
        let root = xml::parse(&archive.read(&path)?)?;
        strings.extend(root.all(MAIN, "si").map(|e| rich_text(e).replace("x005F_", "")));
    }

    *step = "read workbook";
    let mut defaults = manifest.all(CONTENT_TYPES, "Default").filter_map(|e| e.attr("ContentType"));
    let path = WORKBOOKS.iter().find_map(|kind| part_of_type(kind));
    let path = path.or_else(|| defaults.any(|t| WORKBOOKS.contains(&t)).then(|| "xl/workbook.xml".to_string()));
    let path = path.ok_or_else(|| "File contains no valid workbook part".to_string())?;
    let root = xml::parse(&archive.read(&path)?)?;
    let is_mac = root
        .child(MAIN, "workbookPr")
        .and_then(|e| e.attr("date1904"))
        .is_some_and(|v| !matches!(v, "false" | "f" | "0"));

    let links: Vec<&str> = root
        .child(MAIN, "externalReferences")
        .iter()
        .flat_map(|e| e.all(MAIN, "externalReference"))
        .filter_map(|e| e.attr_ns(R, "id"))
        .collect();
    if !links.is_empty() {
        let related = relationships(archive, &path)?;
        for id in links {
            let link = related.iter().rev().find(|r| r.id == id).ok_or_else(|| pyext::str_repr(id))?;
            archive.read(&link.target)?;
            relationships(archive, &link.target)?;
        }
    }

    *step = "read stylesheet";
    let styles = match archive.contains("xl/styles.xml") {
        true => read_styles(&xml::parse(&archive.read("xl/styles.xml")?)?)?,
        false => Vec::new(),
    };
    let styles = if styles.is_empty() { vec![(false, false)] } else { styles };
    let book = Workbook { strings, epoch: if is_mac { Epoch::Mac } else { Epoch::Windows }, styles };

    *step = "read worksheets";
    let mut sheets: Vec<(String, Option<Sheet>)> = Vec::new();
    let mut related = None;
    for e in root.child(MAIN, "sheets").iter().flat_map(|e| e.all(MAIN, "sheet")) {
        let Some(id) = e.attr_ns(R, "id").filter(|id| !id.is_empty()) else { continue };
        if related.is_none() {
            related = Some(relationships(archive, &path)?);
        }
        let found = related.iter().flatten().rev().find(|r| r.id == id);
        let relationship = found.ok_or_else(|| pyext::str_repr(id))?;
        let target = relationship.target.clone();
        if !archive.contains(&target) {
            continue;
        }
        check_drawings(archive, &target)?;
        let is_chart = relationship.kind.contains("chartsheet");
        let sheet = if is_chart { None } else { Some(Sheet::read(archive, &target, &book)?) };
        sheets.push((title(&sheets, e.attr("name").unwrap_or_default())?, sheet));
    }
    Ok(sheets)
}

/// Charts are not used, but the files they are in have to be there.
fn check_drawings(archive: &mut Archive, sheet: &str) -> Found<()> {
    if !has_relationships(archive, sheet) {
        return Ok(());
    }
    for drawing in relationships(archive, sheet)?.iter().filter(|r| r.kind == format!("{R}/drawing")) {
        let root = xml::parse(&archive.read(&drawing.target)?)?;
        let related = match has_relationships(archive, &drawing.target) {
            true => relationships(archive, &drawing.target)?,
            false => Vec::new(),
        };
        let mut charts = Vec::new();
        find_charts(&root, &mut charts);
        for chart in charts.iter().filter_map(|id| related.iter().rev().find(|r| r.id == *id)) {
            archive.read(&chart.target)?;
        }
    }
    Ok(())
}

fn has_relationships(archive: &Archive, part: &str) -> bool {
    let (folder, name) = split(part);
    archive.contains(&join(&join(folder, "_rels"), &format!("{name}.rels")))
}

fn find_charts<'a>(element: &'a Element, charts: &mut Vec<&'a str>) {
    for inner in element.elements() {
        if inner.is(CHART, "chart") {
            charts.extend(inner.attr_ns(R, "id"));
        }
        find_charts(inner, charts);
    }
}

/// The title of a new sheet: names that are taken get a number.
fn title(sheets: &[(String, Option<Sheet>)], name: &str) -> Found<String> {
    if name.is_empty() || name.contains(['\\', '*', '?', ':', '/', '[', ']']) {
        return Err(Error::Value);
    }
    if !sheets.iter().any(|(n, _)| n.to_lowercase() == name.to_lowercase()) {
        return Ok(name.to_string());
    }
    let names: Vec<&str> = sheets.iter().map(|(n, _)| n.as_str()).collect();
    let taken = Regex::new(&format!(r"(?i){}(\d*),?", regex::escape(name))).map_err(|e| e.to_string())?;
    let names = names.join(",");
    let numbers = taken.captures_iter(&names).filter_map(|m| m[1].parse::<u64>().ok());
    Ok(format!("{name}{}", numbers.max().unwrap_or(0) + 1))
}

/// For each cell style, whether its number format shows dates or durations.
fn read_styles(root: &Element) -> Found<Vec<(bool, bool)>> {
    let mut custom = HashMap::new();
    for e in root.child(MAIN, "numFmts").iter().flat_map(|e| e.all(MAIN, "numFmt")) {
        custom.insert(int(e.attr("numFmtId").unwrap_or_default())?, e.attr("formatCode").unwrap_or_default());
    }
    let read = |e: &Element| {
        let id = e.attr("numFmtId").map_or(Ok(0), int)?;
        Ok(match custom.get(&id) {
            Some(format) => (dates::is_date_format(format), dates::is_duration_format(format)),
            None => (dates::is_date_id(id), id == 46),
        })
    };
    root.child(MAIN, "cellXfs").iter().flat_map(|e| e.all(MAIN, "xf")).map(read).collect()
}

/// The text of a string, without how it looks or is pronounced.
fn rich_text(e: &Element) -> String {
    let plain = e.all(MAIN, "t").last().and_then(Element::text);
    let runs = e.all(MAIN, "r").filter_map(|r| r.all(MAIN, "t").last()?.text());
    plain.into_iter().chain(runs).collect()
}

/// `A1` as a row and a column.
fn coordinate(text: &str) -> Result<(i64, i64)> {
    let at = text.find(|c: char| c.is_ascii_digit()).unwrap_or(text.len().saturating_sub(1));
    let (column, row) = text.split_at_checked(at).unwrap_or((text, ""));
    Ok((py_int(row)?, column_number(column)?))
}

fn column_number(letters: &str) -> Result<i64> {
    let is_column = (1..=3).contains(&letters.len()) && letters.bytes().all(|b| b.is_ascii_alphabetic());
    if !is_column {
        return Err(format!("'{letters}' is not a valid column name. Column names are from A to ZZZ"));
    }
    Ok(letters.bytes().fold(0, |n, b| n * 26 + i64::from(b.to_ascii_uppercase() - b'A') + 1))
}

fn column_letters(mut number: i64) -> Result<String> {
    if !(1..=18278).contains(&number) {
        return Err(format!("Invalid column index {number}"));
    }
    let mut out = Vec::new();
    while number > 0 {
        number -= 1;
        out.insert(0, b'A' + (number % 26) as u8);
        number /= 26;
    }
    Ok(out.into_iter().map(char::from).collect())
}

/// The first and last row and column of `A1` or `A1:B2`; whole rows and
/// columns are not understood.
fn range(text: &str) -> Found<[i64; 4]> {
    let part = |text: &str| {
        let text = text.replace('$', "");
        coordinate(&text).map_err(|_| Error::Value)
    };
    let (start, end) = text.split_once(':').unwrap_or((text, text));
    let ((top, left), (bottom, right)) = (part(start)?, part(end)?);
    if left > right || top > bottom || top < 1 { Err(Error::Value) } else { Ok([top, left, bottom, right]) }
}

enum Cell {
    Value(Option<String>),
    /// Covered by a neighbour.
    Merged,
}

#[derive(Default)]
struct Sheet {
    cells: BTreeMap<(i64, i64), Cell>,
    merged: Vec<[i64; 4]>,
}

impl Sheet {
    fn read(archive: &mut Archive, path: &str, book: &Workbook) -> Found<Sheet> {
        let (folder, name) = split(path);
        let has_relationships = archive.contains(&join(&join(folder, "_rels"), &format!("{name}.rels")));
        let related = if has_relationships { relationships(archive, path)? } else { Vec::new() };
        let root = xml::parse(&archive.read(path)?)?;
        let mut sheet = Sheet::default();
        let mut shared = HashMap::new();
        let mut row = 0;
        for e in root.child(MAIN, "sheetData").iter().flat_map(|e| e.all(MAIN, "row")) {
            row = match e.attr("r") {
                Some(r) => match int(r) {
                    Ok(r) => r,
                    Err(_) => pyext::parse_float(r).filter(|r| r.fract() == 0.0).ok_or(Error::Value)? as i64,
                },
                None => row + 1,
            };
            let mut column = 0;
            for e in e.elements() {
                let mut at = (row, column + 1);
                if let Some(r) = e.attr("r").filter(|r| !r.is_empty()) {
                    at = coordinate(r).map_err(|_| Error::Value)?;
                }
                column = at.1;
                sheet.cells.insert(at, Cell::Value(cell_value(e, book, &mut shared)?));
            }
        }
        sheet.merge(&root)?;
        sheet.link(&root, &related)?;
        for r in related.iter().filter(|r| r.kind == COMMENTS) {
            let root = xml::parse(&archive.read(&r.target)?)?;
            for e in root.child(MAIN, "commentList").iter().flat_map(|e| e.all(MAIN, "comment")) {
                let [top, left, ..] = range(e.attr("ref").unwrap_or_default())?;
                sheet.touch((top, left));
            }
        }
        Ok(sheet)
    }

    /// Makes a cell, if there is none: this makes the sheet larger.
    fn touch(&mut self, at: (i64, i64)) -> &mut Cell {
        self.cells.entry(at).or_insert(Cell::Value(None))
    }

    /// Refuses an area with more cells than there is memory for.
    fn check([top, left, bottom, right]: [i64; 4]) -> Result<()> {
        let side = |from: i64, to: i64| usize::try_from(to - from + 1).unwrap_or(0);
        cores::memory::check(side(top, bottom).saturating_mul(side(left, right)).saturating_mul(100))
    }

    fn merge(&mut self, root: &Element) -> Found<()> {
        for e in root.child(MAIN, "mergeCells").iter().flat_map(|e| e.all(MAIN, "mergeCell")) {
            let area @ [top, left, bottom, right] = range(e.attr("ref").unwrap_or_default())?;
            Self::check(area)?;
            self.touch((top, left));
            for at in (top..=bottom).flat_map(|y| (left..=right).map(move |x| (y, x))).skip(1) {
                self.cells.insert(at, Cell::Merged);
            }
            self.merged.push(area);
        }
        Ok(())
    }

    /// Cells without a value show where their link goes.
    fn link(&mut self, root: &Element, related: &[Relationship]) -> Found<()> {
        for e in root.child(MAIN, "hyperlinks").iter().flat_map(|e| e.all(MAIN, "hyperlink")) {
            let target = match e.attr_ns(R, "id").filter(|id| !id.is_empty()) {
                Some(id) => {
                    let found = related.iter().find(|r| r.id == id);
                    let message = || pyext::str_repr(&format!("Unknown relationship: {id}"));
                    Some(found.ok_or_else(message)?.target.as_str())
                }
                None => None,
            };
            let text = target.filter(|t| !t.is_empty()).or(e.attr("location"));
            let place = e.attr("ref").unwrap_or_default();
            let area @ [top, left, bottom, right] = range(place)?;
            Self::check(area)?;
            for at in (top..=bottom).flat_map(|y| (left..=right).map(move |x| (y, x))) {
                let mut at = at;
                if !place.contains(':') && matches!(self.cells.get(&at), Some(Cell::Merged)) {
                    let is_inside = |m: &&[i64; 4]| (m[0]..=m[2]).contains(&at.0) && (m[1]..=m[3]).contains(&at.1);
                    at = self.merged.iter().find(is_inside).map_or(at, |m| (m[0], m[1]));
                }
                if let Cell::Value(value @ None) = self.touch(at) {
                    *value = text.map(str::to_string);
                }
            }
        }
        Ok(())
    }

    fn write(&self, out: &mut String) -> Result<()> {
        let last_row = self.cells.keys().next_back().map_or(0, |k| k.0);
        let last_column = self.cells.keys().map(|k| k.1).max().unwrap_or(0);
        Self::check([1, 1, last_row, last_column])?;
        let mut skipped: HashSet<(i64, i64)> = HashSet::new();
        *out += "<table>";
        for y in 1..=last_row {
            *out += "<tr>";
            for x in 1..=last_column {
                if skipped.contains(&(y, x)) {
                    continue;
                }
                match self.merged.iter().rev().find(|m| (m[0], m[1]) == (y, x)) {
                    Some([.., bottom, right]) => {
                        skipped.extend((y..=*bottom).flat_map(|y| (x..=*right).map(move |x| (y, x))));
                        *out += &format!("<td rowspan=\"{}\" colspan=\"{}\">", bottom - y + 1, right - x + 1);
                    }
                    None => *out += "<td>",
                }
                if let Some(Cell::Value(Some(value))) = self.cells.get(&(y, x)) {
                    *out += &pyext::html_escape(value);
                }
                *out += "</td>";
            }
            *out += "</tr>";
        }
        *out += "</table>";
        Ok(())
    }
}

/// `str()` of the value of a cell.
fn cell_value(e: &Element, book: &Workbook, shared: &mut HashMap<String, Shared>) -> Found<Option<String>> {
    let kind = e.attr("t").unwrap_or("n");
    let style = e.attr("s").filter(|s| !s.is_empty()).map_or(Ok(0), int)?;
    let look = usize::try_from(style).ok().and_then(|s| book.styles.get(s));
    let (is_date, is_duration) = *look.ok_or_else(|| "list index out of range".to_string())?;
    if let Some(f) = e.child(MAIN, "f") {
        return formula_text(e, f, shared).map(Some);
    }
    if kind == "inlineStr" {
        return Ok(e.child(MAIN, "is").map(rich_text));
    }
    let Some(value) = e.child(MAIN, "v").and_then(Element::text).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    Ok(Some(match kind {
        "n" => {
            let is_float = value.contains(['.', 'E', 'e']);
            let number = if is_float { pyext::parse_float(&value) } else { py_int(&value).ok().map(|i| i as f64) };
            match number {
                Some(n) if is_date => {
                    let date =
                        if is_duration { dates::duration_from_serial(n) } else { dates::from_serial(n, book.epoch) };
                    date.unwrap_or_else(|| "#VALUE!".to_string())
                }
                Some(n) if is_float => pyext::float_repr(n),
                _ => whole(&value)?,
            }
        }
        "s" => {
            let at = int(&value)?;
            let found = usize::try_from(at).ok().and_then(|at| book.strings.get(at));
            found.cloned().ok_or_else(|| "list index out of range".to_string())?
        }
        "b" => if int(&value)? != 0 { "True" } else { "False" }.to_string(),
        "d" => dates::from_iso(&value).ok_or(Error::Value)?,
        _ => value,
    }))
}

/// `str(int(text))` for numbers of any size.
fn whole(text: &str) -> Found<String> {
    let text = pyext::strip(text);
    let (sign, digits) = match text.strip_prefix('-') {
        Some(digits) => ("-", digits),
        None => ("", text.strip_prefix('+').unwrap_or(text)),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::Value);
    }
    let digits = digits.trim_start_matches('0');
    Ok(if digits.is_empty() { "0".to_string() } else { format!("{sign}{digits}") })
}

fn formula_text(cell: &Element, f: &Element, shared: &mut HashMap<String, Shared>) -> Found<String> {
    let text = format!("={}", f.text().unwrap_or_default());
    match f.attr("t") {
        Some("shared") => {
            let id = f.attr("si").unwrap_or_default();
            let place = cell.attr("r").unwrap_or_default();
            if let Some(shared) = shared.get(id) {
                return Ok(shared.at(place)?);
            }
            if text != "=" {
                shared.insert(id.to_string(), Shared::new(&text, place)?);
            }
            Ok(text)
        }
        // Python writes where in memory it keeps these two.
        Some("dataTable") => Ok(String::new()),
        _ => Ok(text),
    }
}
