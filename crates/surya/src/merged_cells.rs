use soup::{Id, Soup};

fn kind(soup: &Soup, cell: Id) -> Option<&str> {
    soup.attr_str(cell, "data-kind")
}

fn cells(soup: &Soup, row: Id) -> Vec<Id> {
    let is_cell = |c: &Id| matches!(soup.name(*c), Some("td" | "th"));
    soup.children(row).iter().copied().filter(is_cell).collect()
}

/// Surya 2.5 writes a merged cell as a `parent` cell with `ghost` cells for
/// the rest of its area. This gives the parent its `colspan` and `rowspan` and
/// removes the ghosts.
pub fn convert_merged_cells(html: &str) -> String {
    let mut soup = Soup::parse(html);
    for table in soup.find_all(0, &["table"]) {
        let rows = soup.find_all(table, &["tr"]);
        let grid: Vec<Vec<Id>> = rows.iter().map(|&r| cells(&soup, r)).collect();
        let is_ghost =
            |soup: &Soup, r: usize, c: usize| grid[r].get(c).is_some_and(|&cell| kind(soup, cell) == Some("ghost"));
        let width = grid.iter().map(Vec::len).max().unwrap_or(0);
        let mut done = vec![vec![false; width]; grid.len()];
        for r in 0..grid.len() {
            for (c, &cell) in grid[r].iter().enumerate() {
                if done[r][c] || kind(&soup, cell) != Some("parent") {
                    continue;
                }
                let columns = 1 + (c + 1..width).take_while(|&c| is_ghost(&soup, r, c)).count();
                let is_below = |r: &usize| (c..c + columns).all(|c| is_ghost(&soup, *r, c));
                let lines = 1 + (r + 1..grid.len()).take_while(is_below).count();
                if columns > 1 {
                    soup.set_attr(cell, "colspan", &columns.to_string());
                }
                if lines > 1 {
                    soup.set_attr(cell, "rowspan", &lines.to_string());
                }
                for name in ["data-cs", "data-rs", "data-kind"] {
                    soup.remove_attr(cell, name);
                }
                done[r..r + lines].iter_mut().for_each(|row| row[c..c + columns].fill(true));
            }
        }
        for row in rows {
            for cell in cells(&soup, row) {
                if kind(&soup, cell) == Some("ghost") {
                    soup.extract(cell);
                }
            }
        }
    }
    soup.html(0)
}
