//! Rebuilds a table's HTML from the PDF's own text: tries several grids and
//! keeps the one that looks most like a table.

use std::collections::{BTreeMap, HashMap};

use pyext::{html_escape, is_digit, is_space, median, round_n, strip};

use crate::regex;

const MIN_CELLS_PER_ROW: usize = 2;
const MIN_TABLE_ROWS: usize = 3;
/// Narrower gaps, in points, do not separate columns.
const MIN_GAP: f64 = 2.5;
/// Shares of the rows that must cover a column.
const COVERAGE: [f64; 3] = [0.01, 0.03, 0.10];
const MAX_GARBLE: f64 = 0.02;

/// A piece of a line: text, left and right.
pub type Token = (String, f64, f64);

/// Tokens with the line's top and bottom.
#[derive(Clone, Debug, PartialEq)]
pub struct TableLine {
    pub tokens: Vec<Token>,
    pub y0: f64,
    pub y1: f64,
}

/// Whether the text layer uses real characters.
pub fn is_clean(lines: &[TableLine]) -> bool {
    let texts: Vec<&str> = lines.iter().take(40).flat_map(|l| &l.tokens).map(|t| t.0.as_str()).collect();
    let text = texts.join(" ");
    if text.is_empty() {
        return false;
    }
    let garbled = text.chars().filter(|c| matches!(c, '\u{e000}'..='\u{f8ff}' | '\u{fffd}')).count();
    garbled as f64 / pyext::len(&text) as f64 <= MAX_GARBLE
}

fn is_numeric(text: &str) -> bool {
    regex!(NUMERIC, r"^-?[\d,.]*\d[\d,.]*%?\n?\z");
    NUMERIC.is_match(text)
}

/// The top of the first line that is mostly numbers.
fn first_data_line(lines: &[TableLine]) -> Option<f64> {
    lines
        .iter()
        .filter(|l| l.tokens.len() >= MIN_CELLS_PER_ROW)
        .filter(|l| l.tokens.iter().filter(|t| is_numeric(&t.0)).count() as f64 / l.tokens.len() as f64 > 0.5)
        .map(|l| l.y0)
        .reduce(f64::min)
}

/// A way to divide the rows into columns.
struct Grid {
    /// The borders between columns.
    cuts: Vec<f64>,
    cells: Vec<Vec<String>>,
    /// The number of tokens in each cell.
    counts: Vec<Vec<usize>>,
}

impl Grid {
    fn fill(cuts: Vec<f64>, rows: &[&[Token]], column: impl Fn(&Token) -> usize) -> Self {
        let width = cuts.len() + 1;
        let mut grid = Grid { cuts, cells: Vec::new(), counts: Vec::new() };
        for row in rows {
            let (mut cells, mut counts) = (vec![String::new(); width], vec![0; width]);
            for token in *row {
                let c = column(token);
                append(&mut cells[c], &token.0);
                counts[c] += 1;
            }
            grid.cells.push(cells);
            grid.counts.push(counts);
        }
        grid
    }

    /// How much it looks like a table, from 0 to 1.
    fn score(&self, header_cells: Option<usize>) -> f64 {
        regex!(NUMBER, r"-?[\d,]+(?:\.\d+)?%?");
        let width = self.cuts.len() + 1;
        let filled: Vec<&String> = self.cells.iter().flatten().filter(|c| !strip(c).is_empty()).collect();
        if filled.is_empty() {
            return 0.0;
        }
        let fill = filled.len() as f64 / (width * self.cells.len()).max(1) as f64;
        let is_compound = |c: &&&String| {
            NUMBER.find_iter(c).count() >= 2
                && class_of(c) == Class::Text
                && c.chars().filter(|&c| is_digit(c)).count() as f64 > pyext::len(c) as f64 * 0.4
        };
        let no_compound = 1.0 - filled.iter().filter(is_compound).count() as f64 / filled.len() as f64;
        let mut purities = Vec::new();
        for c in 0..width {
            let mut classes: BTreeMap<Class, usize> = BTreeMap::new();
            for class in self.cells.iter().map(|r| class_of(&r[c])).filter(|&k| k != Class::Empty) {
                *classes.entry(class).or_default() += 1;
            }
            if let Some(most) = classes.values().max() {
                purities.push(*most as f64 / classes.values().sum::<usize>() as f64);
            }
        }
        let purity = if purities.is_empty() { 0.0 } else { pysum(purities.iter().copied()) / purities.len() as f64 };
        let header = header_cells.map_or(0.5, |n| (1.0 - n.abs_diff(width) as f64 / width as f64).max(0.0));
        let occupied: Vec<usize> = self.counts.iter().flatten().copied().filter(|&c| c > 0).collect();
        let single = occupied.iter().filter(|&&c| c == 1).count() as f64 / occupied.len().max(1) as f64;
        (purity + no_compound + fill + header + 2.0 * single) / 6.0
    }
}

/// `sum()` of floats, which compensates rounding errors since Python 3.12.
pub(crate) fn pysum(values: impl IntoIterator<Item = f64>) -> f64 {
    let (mut sum, mut lost) = (0.0f64, 0.0f64);
    for x in values {
        let t = sum + x;
        lost += if sum.abs() >= x.abs() { (sum - t) + x } else { (x - t) + sum };
        sum = t;
    }
    if lost != 0.0 && lost.is_finite() { sum + lost } else { sum }
}

fn append(cell: &mut String, text: &str) {
    *cell = if cell.is_empty() { text.to_owned() } else { strip(&format!("{cell} {text}")).to_owned() };
}

/// Columns from the rows with the most common number of tokens.
fn grid_by_tokens(rows: &[&[Token]], by_center: bool) -> Option<Grid> {
    if rows.len() < MIN_TABLE_ROWS {
        return None;
    }
    let count = |n: usize| rows.iter().filter(|r| r.len() == n).count();
    let most = rows.iter().map(|r| count(r.len())).max()?;
    let width = rows.iter().map(|r| r.len()).find(|&n| count(n) == most)?;
    if width < 2 || most < 3 {
        return None;
    }
    let left = |c: usize| median(&rows.iter().filter(|r| r.len() == width).map(|r| r[c].1).collect::<Vec<_>>());
    let lefts: Vec<f64> = (0..width).map(left).collect();
    let cuts: Vec<f64> = lefts.windows(2).map(|w| (w[0] + w[1]) / 2.0).collect();
    let borders = cuts.clone();
    Some(Grid::fill(cuts, rows, |(_, x0, x1)| {
        let x = if by_center { (x0 + x1) / 2.0 } else { *x0 };
        borders.iter().filter(|&&cut| x >= cut).count()
    }))
}

/// Columns where text covers the same place in more than `share` of the rows.
fn grid_by_gaps(rows: &[&[Token]], share: f64) -> Option<Grid> {
    if rows.len() < MIN_TABLE_ROWS {
        return None;
    }
    let tokens = || rows.iter().flat_map(|r| r.iter());
    let low = tokens().map(|t| t.1).reduce(f64::min)?;
    let high = tokens().map(|t| t.2).reduce(f64::max)?;
    let n = ((high - low) as i64 + 2).max(0) as usize;
    let mut covered = vec![0usize; n];
    for (_, x0, x1) in tokens() {
        let end = (((x1 - low) as i64 + 1).max(0) as usize).min(n);
        let start = ((x0 - low) as usize).min(end);
        covered[start..end].iter_mut().for_each(|c| *c += 1);
    }
    let least = share * rows.len() as f64;
    let mut columns: Vec<(f64, f64)> = Vec::new();
    let mut i = 0;
    while i < n {
        let end = i + covered[i..].iter().take_while(|&&c| c as f64 > least).count();
        if end == i {
            i += 1;
            continue;
        }
        let run = (low + i as f64, low + end as f64);
        match columns.last_mut() {
            Some(last) if run.0 - last.1 < MIN_GAP => last.1 = run.1,
            _ => columns.push(run),
        }
        i = end;
    }
    if columns.len() < 2 {
        return None;
    }
    let cuts = columns.windows(2).map(|w| (w[0].1 + w[1].0) / 2.0).collect();
    Some(Grid::fill(cuts, rows, |(_, x0, x1)| {
        let mut best = None;
        let mut most = 0.0;
        for (c, (a, b)) in columns.iter().enumerate() {
            let shared = (x1.min(*b) - x0.max(*a)).max(0.0);
            if shared > most {
                (best, most) = (Some(c), shared);
            }
        }
        let center = (x0 + x1) / 2.0;
        let distance = |c: &usize| ((columns[*c].0 + columns[*c].1) / 2.0 - center).abs();
        let nearest = || (0..columns.len()).reduce(|a, b| if distance(&b) < distance(&a) { b } else { a });
        best.or_else(nearest).unwrap_or(0)
    }))
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Class {
    Empty,
    Year,
    Number,
    Range,
    Text,
}

fn class_of(cell: &str) -> Class {
    regex!(YEAR, r"^(?:19|20)\d\d\n?\z");
    regex!(RANGE, r"less than|to less|%");
    match strip(cell) {
        "" => Class::Empty,
        c if YEAR.is_match(c) => Class::Year,
        c if is_numeric(c) => Class::Number,
        c if RANGE.is_match(c) => Class::Range,
        _ => Class::Text,
    }
}

/// The columns between the cuts, and the average width of the inner ones.
struct Columns<'a> {
    cuts: &'a [f64],
    average: f64,
}

impl<'a> Columns<'a> {
    fn new(cuts: &'a [f64]) -> Self {
        let widths: Vec<f64> = cuts.windows(2).map(|w| w[1] - w[0]).collect();
        let average = if widths.is_empty() { 100.0 } else { pysum(widths.iter().copied()) / widths.len() as f64 };
        Columns { cuts, average }
    }

    /// The column of a token, unless it is too wide for one.
    fn of(&self, (_, x0, x1): &Token) -> Option<usize> {
        let center = (x0 + x1) / 2.0;
        if x1 - x0 > 2.5 * self.average {
            return None;
        }
        // The cuts are not always in order.
        let left = |c: usize| if c == 0 { -1e9 } else { self.cuts[c - 1] };
        let right = |c: usize| self.cuts.get(c).copied().unwrap_or(1e9);
        (0..=self.cuts.len()).find(|&c| left(c) <= center && center < right(c))
    }
}

/// Column names from the lines above the data.
fn header(band: &[&TableLine], cuts: &[f64]) -> Vec<String> {
    let columns = Columns::new(cuts);
    let mut names: Vec<Vec<&str>> = vec![Vec::new(); cuts.len() + 1];
    let mut band = band.to_vec();
    band.sort_by(|a, b| a.y0.total_cmp(&b.y0));
    for token in band.iter().flat_map(|l| &l.tokens) {
        if let Some(c) = columns.of(token) {
            names[c].push(&token.0);
        }
    }
    names.iter().map(|n| n.join(" ")).collect()
}

/// Adds the second lines of wrapped cells to the row above them.
fn attach_wrapped(lines: &[TableLine], first: f64, grid: &mut Grid, tops: &[f64]) {
    let columns = Columns::new(&grid.cuts);
    let is_text = |c: usize| {
        let cells: Vec<&String> = grid.cells.iter().map(|r| &r[c]).filter(|c| !strip(c).is_empty()).collect();
        let texts = cells.iter().filter(|c| class_of(c) == Class::Text).count();
        !cells.is_empty() && texts as f64 >= 0.5 * cells.len() as f64
    };
    let text_columns: Vec<bool> = (0..=grid.cuts.len()).map(is_text).collect();
    let mut lines: Vec<&TableLine> =
        lines.iter().filter(|l| l.y0 >= first && l.tokens.len() < MIN_CELLS_PER_ROW).collect();
    lines.sort_by(|a, b| a.y0.total_cmp(&b.y0));
    for line in lines {
        let Some(above) = tops.iter().rposition(|&top| top <= line.y0) else { continue };
        for token in &line.tokens {
            if let Some(c) = columns.of(token)
                && text_columns[c]
                && class_of(&token.0) == Class::Text
            {
                append(&mut grid.cells[above][c], &token.0);
            }
        }
    }
}

/// Joins columns of check boxes and bullets with the column to their right.
fn merge_markers(names: &mut Vec<String>, rows: &mut [Vec<String>]) {
    let is_symbol = |v: &str| pyext::len(v) <= 2 && !v.contains(|c| pyext::is_alnum(c) || c == '_');
    let mut width = rows.first().map_or(0, Vec::len);
    let merge = |row: &mut Vec<String>, c: usize| {
        let right = row.remove(c + 1);
        row[c] = strip(&format!("{} {right}", row[c])).to_owned();
    };
    let mut c = 0;
    while width > 1 && c < width - 1 {
        let filled: Vec<&str> = rows.iter().map(|r| strip(&r[c])).filter(|v| !v.is_empty()).collect();
        if filled.len() >= 2 && filled.iter().all(|v| is_symbol(v)) {
            rows.iter_mut().for_each(|r| merge(r, c));
            merge(names, c);
            width -= 1;
        } else {
            c += 1;
        }
    }
}

/// The table's HTML and how well its grid fits, or `None` if nothing fits.
pub fn reconstruct(lines: &[TableLine]) -> Option<(String, f64)> {
    if lines.is_empty() || !is_clean(lines) {
        return None;
    }
    let is_rich = |l: &&TableLine| l.tokens.len() >= MIN_CELLS_PER_ROW;
    let first = first_data_line(lines).or_else(|| {
        // Without numbers: what is above the first line with several cells.
        let top = lines.iter().filter(is_rich).map(|l| l.y0).reduce(f64::min)?;
        lines.iter().any(|l| l.y0 < top).then_some(top)
    });
    let is_data = |l: &&TableLine| first.is_none_or(|y| l.y0 >= y);
    let data: Vec<&TableLine> = lines.iter().filter(is_data).filter(is_rich).collect();
    let band: Vec<&TableLine> = lines.iter().filter(|l| !is_data(l)).collect();
    let header_cells = band.iter().flat_map(|l| &l.tokens).filter(|t| t.2 - t.1 < 200.0).count();
    let header_cells = (header_cells > 0).then_some(header_cells);

    let rows: Vec<&[Token]> = data.iter().map(|l| l.tokens.as_slice()).collect();
    let mut grids = vec![grid_by_tokens(&rows, false), grid_by_tokens(&rows, true)];
    grids.extend(COVERAGE.iter().map(|&share| grid_by_gaps(&rows, share)));
    let mut best: Option<(Grid, f64)> = None;
    for grid in grids.into_iter().flatten() {
        let score = grid.score(header_cells);
        if best.as_ref().is_none_or(|b| score > b.1) {
            best = Some((grid, score));
        }
    }
    let (mut grid, score) = best?;
    let mut names = (!band.is_empty()).then(|| header(&band, &grid.cuts));
    if grid.cells.len() < MIN_TABLE_ROWS {
        return None;
    }
    if let Some(first) = first {
        let tops: Vec<f64> = data.iter().map(|l| l.y0).collect();
        attach_wrapped(lines, first, &mut grid, &tops);
    }
    let mut rows = grid.cells;
    let mut names = names.take().unwrap_or_else(|| rows.remove(0));
    merge_markers(&mut names, &mut rows);

    let mut html = String::from("<table><thead><tr>");
    names.iter().for_each(|n| html += &format!("<th>{}</th>", html_escape(n)));
    html += "</tr></thead><tbody>";
    for row in &rows {
        html += "<tr>";
        row.iter().for_each(|c| html += &format!("<td>{}</td>", html_escape(c)));
        html += "</tr>";
    }
    Some((html + "</tbody></table>", score))
}

/// A line's characters inside the box, cut into cells at wide gaps.
fn tokens(line: &pdftext::Line, [bx0, by0, bx1, by1]: [f64; 4]) -> Vec<Token> {
    regex!(LEADER, r"^(?:[.·•…_\-]~*){3,}\z");
    let inside = |[x0, y0, x1, y1]: [f64; 4]| {
        let (x, y) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        bx0 <= x && x <= bx1 && by0 <= y && y <= by1
    };
    let mut tokens: Vec<Token> = Vec::new();
    let mut current: Option<Token> = None;
    let has_chars = line.spans.iter().any(|s| !s.chars.is_empty());
    for c in line.spans.iter().flat_map(|s| &s.chars).filter(|c| inside(c.bbox.0)) {
        let [x0, y0, x1, y1] = c.bbox.0;
        if is_space(c.char) {
            if let Some(token) = current.as_mut().filter(|t| !t.0.ends_with(' ')) {
                token.0.push(' ');
                token.2 = token.2.max(x1);
            }
            continue;
        }
        // Real gaps between cells are wider than this; changes of font are not.
        let gap = 0.65 * (y1 - y0).max(1.0);
        match &mut current {
            Some(token) if x0 - token.2 <= gap => {
                token.0.push(c.char);
                token.2 = token.2.max(x1);
            }
            _ => tokens.extend(current.replace((c.char.into(), x0, x1))),
        }
    }
    tokens.extend(current);
    if !has_chars {
        let spans = line.spans.iter().filter(|s| !strip(&s.text).is_empty() && inside(s.bbox.0));
        tokens = spans.map(|s| (strip(&s.text).to_owned(), s.bbox.0[0], s.bbox.0[2])).collect();
    }
    let is_control = |c: char| matches!(c, '\0'..='\x08' | '\x0b' | '\x0c' | '\x0e'..='\x1f');
    let clean = tokens.into_iter().map(|(text, x0, x1)| {
        let text = text.replace(is_control, "");
        (strip(&text).to_owned(), round_n(x0, 1), round_n(x1, 1))
    });
    clean.filter(|t| !t.0.is_empty() && !LEADER.is_match(&t.0)).collect()
}

/// The lines of a page inside a box, as cells.
pub fn table_lines(page: &pdftext::Page, bbox: [f64; 4]) -> Vec<TableLine> {
    let apart = |b: [f64; 4]| b[2] < bbox[0] || b[0] > bbox[2] || b[3] < bbox[1] || b[1] > bbox[3];
    let lines = page.blocks.iter().flat_map(|b| &b.lines).filter(|l| !apart(l.bbox.0));
    let line = |l: &pdftext::Line| TableLine {
        tokens: tokens(l, bbox),
        y0: round_n(l.bbox.0[1], 1),
        y1: round_n(l.bbox.0[3], 1),
    };
    lines.map(line).filter(|l| !l.tokens.is_empty()).collect()
}

/// `Counter(items).most_common()`: by falling count, first seen first.
pub(crate) fn most_common<T: Eq + std::hash::Hash + Clone>(items: impl Iterator<Item = T>) -> Vec<(T, usize)> {
    let mut at: HashMap<T, usize> = HashMap::new();
    let mut counts: Vec<(T, usize)> = Vec::new();
    for item in items {
        let i = *at.entry(item.clone()).or_insert(counts.len());
        match counts.get_mut(i) {
            Some(count) => count.1 += 1,
            None => counts.push((item, 1)),
        }
    }
    counts.sort_by_key(|c| std::cmp::Reverse(c.1));
    counts
}
