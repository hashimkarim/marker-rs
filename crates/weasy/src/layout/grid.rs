//! Grid containers.
//! See <https://drafts.csswg.org/css-grid/>

use std::collections::{BTreeSet, HashSet};
use std::ops::Range;

use pyext::pysum;

use super::block::{Options, block_level_layout, limit_level_width};
use super::inline::set_inline_block_width;
use super::percent::{percentage, resolve_percentages};
use super::preferred::{Extent, content_width};
use super::table::in_flow_baseline;
use super::{Context, Laid, NextPage, Waiting};
use crate::boxes::{BoxRef, Kind, Skip, at, first_of};
use crate::css::property::Property as P;
use crate::css::value::{Unit, Value, list, word};

fn is_length(sizing: &Value) -> bool {
    matches!(sizing, Value::Dim(_, unit) if *unit != Unit::Fr)
}

/// The number of a size in parts of the free space.
fn fraction(sizing: &Value) -> Option<f64> {
    if let Value::Dim(value, Unit::Fr) = sizing { Some(*value) } else { None }
}

/// The columns and rows that an item takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Place {
    x: i64,
    y: i64,
    width: i64,
    height: i64,
}

fn intersect(start: i64, size: i64, other_start: i64, other_size: i64) -> bool {
    start < other_start + other_size && other_start < start + size
}

impl Place {
    fn intersects(&self, other: &Place) -> bool {
        intersect(self.x, self.width, other.x, other.width) && intersect(self.y, self.height, other.y, other.height)
    }
}

/// The items that have a place, in the order in which they got it.
#[derive(Default)]
struct Places(Vec<(BoxRef, Place)>);

impl Places {
    fn get(&self, item: &BoxRef) -> Option<Place> {
        self.0.iter().find(|(new, _)| new == item).map(|(_, place)| *place)
    }

    fn intersect(&self, place: Place) -> bool {
        self.0.iter().any(|(_, other)| place.intersects(other))
    }
}

/// The columns or the rows: the names of lines, and the sizes between them.
type Tracks = Vec<Value>;

fn add_names(tracks: &mut Tracks, names: &[Value]) {
    match tracks.last_mut().filter(|_| true) {
        Some(last) if matches!(last, Value::List(_)) => {
            *last = list(last.items().iter().chain(names).cloned());
        }
        _ => tracks.push(list(names.iter().cloned())),
    }
}

fn template_tracks(template: &Value) -> Tracks {
    if template.items().is_empty() || template.at(0).is("subgrid") {
        return vec![list([])];
    }
    let mut tracks = Tracks::new();
    let mut add = |index: usize, track: &Value| {
        if index % 2 == 1 {
            tracks.push(track.clone());
        } else if tracks.len() % 2 == 1 {
            add_names(&mut tracks, track.items());
        } else {
            tracks.push(track.clone());
        }
    };
    for (index, track) in template.items().iter().enumerate() {
        if index % 2 == 1 && track.at(0).is("repeat()") {
            let count = track.at(1).as_int().unwrap_or(1);
            if !tracks_fit(count) {
                break;
            }
            for _ in 0..count {
                track.at(2).items().iter().enumerate().for_each(|(index, track)| add(index, track));
            }
        } else {
            add(index, track);
        }
    }
    tracks
}

/// Whether there is memory for so many tracks and their items.
fn tracks_fit(count: i64) -> bool {
    crate::fits(count.max(0) as usize, 1000)
}

fn lines(tracks: &Tracks) -> Vec<Value> {
    tracks.iter().step_by(2).cloned().collect()
}

/// Whether a line has a name. As in the reference, sizes may pose as lines.
fn has_name(line: &Value, name: &str) -> bool {
    line.has(name) || line.as_word().is_some_and(|word| word.contains(name))
}

struct GridLine<'a> {
    is_span: bool,
    number: Option<i64>,
    name: Option<&'a str>,
    /// From 0.
    position: Option<i64>,
}

fn find_line<'a>(line: &'a Value, lines: &[Value], side: &str) -> GridLine<'a> {
    let (is_span, mut number, name) = (!line.at(0).is_none(), line.at(1).as_int(), line.at(2).as_word());
    let mut position = None;
    if let Some(name) = name.filter(|_| !is_span && number.is_none()) {
        let area = format!("{name}-{side}");
        position = lines.iter().position(|line| has_name(line, &area)).map(|at| at as i64);
        if position.is_none() {
            number = Some(1);
        }
    }
    if let Some(value) = number.filter(|_| !is_span) {
        position = Some(value - 1);
        if let Some(name) = name {
            let step = if value > 0 { 1 } else { -1 };
            let count = lines.len() as i64;
            let named = |at: &i64| {
                let index = if step == 1 { *at } else { count - 1 - at };
                has_name(&lines[index as usize], name)
            };
            // As in the reference, the first line with the name counts.
            let found = (0..count).find(named);
            if found.is_some() {
                number = Some(value - step);
            }
            let at = found.unwrap_or(count - 1 + value.abs());
            position = Some(if step == 1 { at } else { count - 1 - at });
        }
    }
    if is_span {
        position = None;
    }
    GridLine { is_span, number, name, position }
}

fn is_automatic(line: &Value) -> bool {
    line.is("auto") || line.at(0).is("span")
}

/// The first track and the number of tracks between two lines.
fn placement(start: &Value, end: &Value, lines: &[Value]) -> Option<(i64, i64)> {
    if is_automatic(start) && is_automatic(end) {
        return None;
    }
    let mut size = 1;
    let mut span_name = None;
    let mut position = None;
    if !start.is("auto") {
        let line = find_line(start, lines, "start");
        if line.is_span {
            size = line.number.unwrap_or(1);
            span_name = line.name;
        }
        position = line.position;
    }
    if end.is("auto") {
        size = 1;
    } else {
        let line = find_line(end, lines, "end");
        let end_position = line.position.unwrap_or(0);
        if line.is_span {
            size = line.number.unwrap_or(1);
            if let Some(name) = line.name {
                let mut missing = size;
                let first = position.unwrap_or(0) + 1;
                let rest = lines.get(first.max(0) as usize..).unwrap_or_default();
                let mut is_found = false;
                for (index, line) in rest.iter().enumerate() {
                    size = index as i64 + 1;
                    if has_name(line, name) {
                        missing -= 1;
                    }
                    if missing == 0 {
                        is_found = true;
                        break;
                    }
                }
                if !is_found {
                    size += missing;
                }
            }
        } else if let Some(position) = position {
            size = end_position - position;
        }
        if position.is_none() {
            let start = match span_name {
                None => end_position - size,
                Some(name) => {
                    let mut missing = line.number.filter(|number| *number != 0).unwrap_or(1);
                    let mut found = None;
                    let last = (end_position - 1).min(lines.len() as i64 - 1);
                    for (index, at) in (0..=last).rev().enumerate() {
                        if has_name(&lines[at as usize], name) {
                            missing -= 1;
                        }
                        if missing == 0 {
                            found = Some(end_position - 1 - index as i64);
                            break;
                        }
                    }
                    found.unwrap_or(-missing)
                }
            };
            position = Some(start);
            size = end_position - start;
        }
    }
    let mut position = position.unwrap_or(0);
    if size < 0 {
        size = -size;
        position -= size;
    }
    Some((position, size.max(1)))
}

fn span_of(line: &Value) -> i64 {
    if line.at(0).is("span") { line.at(1).as_int().filter(|n| *n != 0).unwrap_or(1) } else { 1 }
}

/// A line by its number, from 1.
fn number_line(number: i64) -> Value {
    list([Value::None, Value::Int(number), Value::None])
}

/// The place at a track for an item whose lines do not tell it.
fn place_at(track: i64, start: &Value, end: &Value, lines: &[Value]) -> (i64, i64) {
    let place = if start.is("auto") {
        placement(&number_line(track + 1), end, lines)
    } else {
        placement(start, &number_line(track + 1 + span_of(start)), lines)
    };
    place.unwrap_or((track, 1))
}

/// The columns of an item whose rows are known, or the other way round.
fn second_placement(
    first: (i64, i64),
    start: &Value,
    end: &Value,
    tracks: &Tracks,
    places: &Places,
    is_row_flow: bool,
    is_dense: bool,
) -> (i64, i64) {
    let mut occupied: HashSet<i64> = HashSet::new();
    for (_, place) in &places.0 {
        if is_row_flow && intersect(place.y, place.height, first.0, first.1) {
            occupied.extend(place.x..place.x + place.width);
        } else if !is_row_flow && intersect(place.x, place.width, first.0, first.1) {
            occupied.extend(place.y..place.y + place.height);
        }
    }
    if is_dense {
        let free = (0..).filter(|track| !occupied.contains(track));
        let mut places = free.map(|track| place_at(track, start, end, tracks));
        return places.find(|(at, size)| !(*at..at + size).any(|t| occupied.contains(&t))).unwrap_or((0, 1));
    }
    let track = occupied.iter().copied().max().unwrap_or(0) + 1;
    if start.is("auto") {
        return place_at(track, start, end, tracks);
    }
    (track + 1..)
        .filter_map(|end| placement(start, &number_line(end + 1), tracks))
        .find(|place| place.0 >= track)
        .unwrap_or((track, 1))
}

/// The smallest and the largest size of a track.
fn sizing_functions(size: &Value) -> (Value, Value) {
    let (min, max) = if size.at(0).is("minmax()") { (size.at(1), size.at(2)) } else { (size, size) };
    let is_automatic = min.at(0).is("fit-content()") || fraction(min).is_some();
    (if is_automatic { word("auto") } else { min.clone() }, max.clone())
}

/// A part of a list, with positions as in Python.
fn slice<T>(items: &[T], start: i64, end: i64) -> &[T] {
    let count = items.len() as i64;
    let limit = |at: i64| (if at < 0 { at + count } else { at }).clamp(0, count) as usize;
    items.get(limit(start)..limit(end)).unwrap_or_default()
}

/// An index as in Python: negative ones count from the end.
fn wrap(index: i64, count: usize) -> Option<usize> {
    let index = if index < 0 { index + count as i64 } else { index };
    usize::try_from(index).ok().filter(|index| *index < count)
}

/// The size of a track, and how much it may grow.
#[derive(Debug, Clone, Copy)]
struct Size {
    base: f64,
    limit: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Affected {
    Intrinsic,
    ContentBased,
    MaxContent,
}

struct Sizing<'a> {
    context: &'a Context<'a>,
    container: &'a BoxRef,
    functions: &'a [(Value, Value)],
    is_x: bool,
}

/// The height with margins of an item, in a block of this size.
fn item_height(context: &Context, item: &BoxRef, containing: &BoxRef) -> f64 {
    let copy = item.deep_copy();
    copy.position_x.set(0.0);
    copy.position_y.set(0.0);
    let laid = block_level_layout(context, &copy, f64::NEG_INFINITY, None, containing, Options::default());
    laid.new.map_or(0.0, |new| new.margin_height())
}

impl Sizing<'_> {
    /// See <https://drafts.csswg.org/css-grid/#extra-space>
    fn distribute(
        &self,
        is_max: bool,
        affected: Affected,
        extent: Extent,
        children: &[Vec<BoxRef>],
        sizes: &mut [Size],
        span: usize,
    ) {
        let mut planned = vec![0.0_f64; sizes.len()];
        let is_affected: Vec<bool> = self
            .functions
            .iter()
            .map(|(min, max)| {
                let function = if is_max { max } else { min };
                match affected {
                    Affected::Intrinsic => {
                        function.is_any(&["min-content", "max-content", "auto"]) || function.at(0).is("fit-content()")
                    }
                    Affected::ContentBased => function.is_any(&["min-content", "max-content"]),
                    Affected::MaxContent => function.is_any(&["max-content", "auto"]),
                }
            })
            .collect();
        let own = |size: &Size| if is_max { size.limit } else { size.base };
        for (first, item) in children.iter().enumerate().flat_map(|(i, items)| items.iter().map(move |item| (i, item)))
        {
            let mut space = if self.is_x {
                content_width(self.context, item, extent, true)
            } else {
                item_height(self.context, item, self.container)
            };
            let tracks = first..(first + span).min(sizes.len());
            for size in &sizes[tracks.clone()] {
                space -= own(size);
            }
            space = if space > 0.0 { space } else { 0.0 };
            let mut increases = vec![0.0; sizes.len()];
            for part in [true, false] {
                let tracks: Vec<usize> = tracks.clone().filter(|track| is_affected[*track] == part).collect();
                if !part && (space == 0.0 || tracks.len() == span.min(sizes.len() - first)) {
                    break;
                }
                let share = space / tracks.len().max(1) as f64;
                for track in tracks {
                    let mut increase = share;
                    let limit = sizes[track].limit;
                    if own(&sizes[track]) + increase >= limit {
                        increase -= increase + own(&sizes[track]) - limit;
                    }
                    space -= increase;
                    increases[track] = increase;
                }
            }
            for (planned, increase) in planned.iter_mut().zip(increases) {
                if increase > *planned {
                    *planned = increase;
                }
            }
        }
        for (size, increase) in sizes.iter_mut().zip(planned) {
            if is_max && size.limit == f64::INFINITY {
                size.limit = size.base + increase;
            } else if is_max {
                size.limit += increase;
            } else {
                size.base += increase;
            }
        }
    }

    /// See <https://drafts.csswg.org/css-grid/#algo-track-sizing>
    fn resolve(&self, space: f64, places: &Places, implicit_start: i64, gap: f64, widths: &[f64]) -> Vec<Size> {
        let Sizing { context, container, functions, is_x } = self;
        let whole = if space.is_nan() { 0.0 } else { space };
        let mut sizes: Vec<Size> = functions
            .iter()
            .map(|(min, max)| {
                let base = if is_length(min) { percentage(min, whole) } else { 0.0 };
                let limit = if is_length(max) { percentage(max, whole) } else { f64::INFINITY };
                Size { base, limit: base.max(limit) }
            })
            .collect();

        // 1.2.2 Items in one track.
        let track_of = |place: &Place| if *is_x { (place.x, place.width) } else { (place.y, place.height) };
        let mut children: Vec<Vec<BoxRef>> = vec![Vec::new(); sizes.len()];
        for (item, place) in &places.0 {
            let (track, size) = track_of(place);
            if size == 1
                && let Some(track) = wrap(track - implicit_start, sizes.len())
            {
                children[track].push(item.clone());
            }
        }
        for ((children, (min, max)), size) in children.iter().zip(*functions).zip(&mut sizes) {
            if children.is_empty() {
                continue;
            }
            if !is_x {
                let mut height = 0.0_f64;
                for child in children {
                    let place = places.get(child).unwrap_or(Place { x: 0, y: 0, width: 1, height: 1 });
                    let width = pysum(slice(widths, place.x, place.x + place.width).iter().copied());
                    let parent = BoxRef::anonymous(Kind::Block, container, Vec::new());
                    resolve_percentages(&parent, *container);
                    parent.position_x.set(0.0);
                    parent.position_y.set(0.0);
                    parent.width.set(width);
                    parent.height.set(height);
                    height = height.max(item_height(context, child, &parent));
                }
                // As in the reference, `max-content` does not count.
                if min.is_any(&["min-content", "auto"]) {
                    size.base = height;
                }
                if max.is("min-content") {
                    size.limit = height;
                }
            } else {
                let widest = |extent| {
                    children
                        .iter()
                        .map(|child| content_width(context, child, extent, true))
                        .fold(f64::NEG_INFINITY, f64::max)
                };
                if min.is_any(&["min-content", "auto"]) {
                    size.base = widest(Extent::Min).max(0.0);
                } else if min.is("max-content") {
                    size.base = widest(Extent::Max).max(0.0);
                }
                if max.is("min-content") {
                    size.limit = widest(Extent::Min);
                } else if max.is_any(&["auto", "max-content"]) {
                    size.limit = widest(Extent::Max);
                }
            }
            size.limit = size.base.max(size.limit);
        }

        // 1.2.3 Items in more tracks.
        let spans: BTreeSet<i64> = places.0.iter().map(|(_, place)| track_of(place).1).filter(|s| *s >= 2).collect();
        for span in spans {
            let mut children: Vec<Vec<BoxRef>> = vec![Vec::new(); sizes.len()];
            let add = |children: &mut Vec<Vec<BoxRef>>| {
                for (index, (item, place)) in places.0.iter().enumerate() {
                    let (track, size) = track_of(place);
                    // As in the reference, these are not the tracks of the
                    // item.
                    let next = slice(functions, index as i64, index as i64 + span + 1);
                    if size == span
                        && !next.iter().any(|(_, max)| fraction(max).is_some())
                        && let Some(track) = wrap(track - implicit_start, children.len())
                    {
                        children[track].push(item.clone());
                    }
                }
            };
            add(&mut children);
            let count = span as usize;
            self.distribute(false, Affected::Intrinsic, Extent::Max, &children, &mut sizes, count);
            self.distribute(false, Affected::ContentBased, Extent::Min, &children, &mut sizes, count);
            self.distribute(false, Affected::MaxContent, Extent::Max, &children, &mut sizes, count);
            sizes.iter_mut().for_each(|size| size.limit = size.base.max(size.limit));
            add(&mut children);
            self.distribute(true, Affected::Intrinsic, Extent::Min, &children, &mut sizes, count);
            self.distribute(true, Affected::MaxContent, Extent::Max, &children, &mut sizes, count);
        }
        for size in &mut sizes {
            if size.limit == f64::INFINITY {
                size.limit = size.base;
            }
        }

        // 1.3 Tracks that may still grow.
        let count = sizes.len() as f64;
        let mut free = space - pysum(sizes.iter().map(|size| size.base)) - (count - 1.0) * gap;
        if free > 0.0 {
            let share = free / count;
            for size in &mut sizes {
                if size.base + share > size.limit {
                    free -= size.limit - size.base;
                    size.base = size.limit;
                } else {
                    size.base += share;
                    free -= share;
                }
            }
        }

        // 1.4 Tracks that share the free space.
        let fractions: Vec<Option<f64>> = functions.iter().map(|(_, max)| fraction(max)).collect();
        let flexible = |i: usize, fixed: &HashSet<usize>| fractions[i].filter(|_| !fixed.contains(&i));
        let mut fixed: HashSet<usize> = HashSet::new();
        let mut unit = 0.0_f64;
        if free > 0.0 {
            loop {
                let mut leftover = free;
                let mut factors = 0.0;
                for (i, size) in sizes.iter().enumerate() {
                    if fractions[i].is_some() {
                        leftover += size.base;
                    }
                    factors += flexible(i, &fixed).unwrap_or(0.0);
                }
                unit = leftover / f64::max(1.0, factors);
                let mut stops = true;
                for (i, size) in sizes.iter().enumerate() {
                    if flexible(i, &fixed).is_some_and(|fraction| unit * fraction < size.base) {
                        fixed.insert(i);
                        free -= size.base;
                        stops = free > 0.0;
                    }
                }
                if stops {
                    break;
                }
            }
        } else if free.is_nan() {
            for (size, fraction) in sizes.iter().zip(&fractions) {
                if let Some(fraction) = fraction {
                    unit = unit.max(if *fraction > 1.0 { fraction * size.base } else { size.base });
                }
            }
        }
        for (i, size) in sizes.iter_mut().enumerate() {
            if let Some(fraction) = flexible(i, &fixed)
                && unit * fraction > size.base
            {
                free -= unit * fraction;
                size.base = unit * fraction;
            }
        }

        // 1.5 Automatic tracks that fill the container.
        let content = container.get(if *is_x { P::JustifyContent } else { P::AlignContent });
        if (content.has("normal") || content.has("stretch")) && free > 0.0 {
            let automatic = || functions.iter().map(|(min, _)| min.is("auto"));
            let count = automatic().filter(|is_automatic| *is_automatic).count() as f64;
            for (size, _) in sizes.iter_mut().zip(automatic()).filter(|(_, is_automatic)| *is_automatic) {
                size.base += free / count;
            }
        }
        sizes
    }
}

/// Where tracks start, for a value of `justify-content` or `align-content`.
fn track_positions(mut start: f64, sizes: &[Size], content: &Value, free: f64, gap: f64) -> Vec<f64> {
    let count = sizes.len() as f64;
    let mut space = 0.0;
    if content.has("center") {
        start += free / 2.0;
    } else if ["right", "end", "flex-end"].iter().any(|word| content.has(word)) {
        start += free;
    } else if content.has("space-around") {
        start += free / 2.0 / count;
        space = free / count;
    } else if content.has("space-between") {
        // One track does not move.
        space = if count >= 2.0 { free / (count - 1.0) } else { 0.0 };
    } else if content.has("space-evenly") {
        start += free / (count + 1.0);
        space = free / (count + 1.0);
    }
    sizes
        .iter()
        .map(|size| {
            let position = start;
            start += size.base + space + gap;
            position
        })
        .collect()
}

/// Sizes of tracks that are not in the template, again and again.
struct Cycle {
    sizes: Vec<Value>,
    next: usize,
}

impl Cycle {
    fn next(&mut self) -> Value {
        let size = self.sizes[self.next % self.sizes.len()].clone();
        self.next += 1;
        size
    }
}

/// The lines of an item along both axes, in the order of the flow.
struct ItemLines {
    first: (Value, Value),
    second: (Value, Value),
}

struct Placement {
    is_row_flow: bool,
    is_dense: bool,
    rows: Tracks,
    columns: Tracks,
    places: Places,
    /// The tracks along the flow and across it.
    first: Range<i64>,
    second: Range<i64>,
}

impl Placement {
    fn lines_of(&self, item: &BoxRef) -> ItemLines {
        let columns = (item.get(P::GridColumnStart), item.get(P::GridColumnEnd));
        let rows = (item.get(P::GridRowStart), item.get(P::GridRowEnd));
        if self.is_row_flow {
            ItemLines { first: rows, second: columns }
        } else {
            ItemLines { first: columns, second: rows }
        }
    }

    fn place(&self, (first, first_size): (i64, i64), (second, second_size): (i64, i64)) -> Place {
        if self.is_row_flow {
            Place { x: second, y: first, width: second_size, height: first_size }
        } else {
            Place { x: first, y: second, width: first_size, height: second_size }
        }
    }

    /// See <https://drafts.csswg.org/css-grid/#auto-placement-algo>
    fn run(&mut self, container: &BoxRef, children: &[BoxRef], areas: (i64, i64)) {
        let (row_lines, column_lines) = (lines(&self.rows), lines(&self.columns));
        for child in container.children().iter() {
            let column = placement(&child.get(P::GridColumnStart), &child.get(P::GridColumnEnd), &column_lines);
            let row = placement(&child.get(P::GridRowStart), &child.get(P::GridRowEnd), &row_lines);
            if let (Some((x, width)), Some((y, height))) = (column, row) {
                self.places.0.push((child.clone(), Place { x, y, width, height }));
            }
        }
        let (first_lines, second_lines, second_tracks) = if self.is_row_flow {
            (row_lines, column_lines, self.columns.clone())
        } else {
            (column_lines, row_lines, self.rows.clone())
        };

        // 1.2 Items in a known row, or column.
        for child in children {
            if self.places.get(child).is_some() {
                continue;
            }
            let ItemLines { first, second } = self.lines_of(child);
            let Some(first) = placement(&first.0, &first.1, &first_lines) else { continue };
            let second = second_placement(
                first,
                &second.0,
                &second.1,
                &second_tracks,
                &self.places,
                self.is_row_flow,
                self.is_dense,
            );
            let place = self.place(first, second);
            self.places.0.push((child.clone(), place));
        }

        // 1.3 The tracks beside the template.
        let (rows, columns) = areas;
        (self.first, self.second) = if self.is_row_flow { (0..rows, 0..columns) } else { (0..columns, 0..rows) };
        let widen = |range: &mut Range<i64>, start: i64, size: i64| {
            range.start = range.start.min(start);
            range.end = range.end.max(start + size);
        };
        let mut rest = Vec::new();
        for child in children {
            let place = match self.places.get(child) {
                Some(place) if self.is_row_flow => Some((place.x, place.width)),
                Some(place) => Some((place.y, place.height)),
                None => {
                    rest.push(child.clone());
                    let ItemLines { second, .. } = self.lines_of(child);
                    placement(&second.0, &second.1, &second_lines)
                }
            };
            if let Some((start, size)) = place {
                widen(&mut self.second, start, size);
            }
        }
        for child in &rest {
            let ItemLines { second, .. } = self.lines_of(child);
            let span = [&second.0, &second.1].into_iter().find(|line| line.at(0).is("span")).map_or(1, span_of);
            self.second.end = self.second.end.max(self.second.start + span);
        }
        for (_, place) in &self.places.0 {
            let (start, size) = if self.is_row_flow { (place.y, place.height) } else { (place.x, place.width) };
            widen(&mut self.first, start, size);
        }

        // 1.4 All other items.
        let (mut cursor, mut second_cursor) = (self.first.start, self.second.start);
        let mut last_first = cursor;
        for child in &rest {
            let ItemLines { first, second } = self.lines_of(child);
            if let Some(second) = placement(&second.0, &second.1, &second_lines) {
                if self.is_dense {
                    cursor = self.first.start;
                } else if second.0 < second_cursor {
                    cursor += 1;
                }
                second_cursor = second.0;
                let start = cursor;
                let place = (start..).find_map(|track| {
                    // As in the reference, items with a span start from
                    // the last place.
                    let from = if self.is_dense || first.0.is("auto") { track } else { last_first };
                    let found = place_at(from, &first.0, &first.1, &first_lines);
                    last_first = found.0;
                    if !self.is_dense {
                        cursor = track;
                    }
                    let place = self.place(found, second);
                    (found.0 >= if self.is_dense { start } else { track } && !self.places.intersect(place))
                        .then_some((found, place))
                });
                let Some((found, place)) = place else { continue };
                self.first.end = self.first.end.max(found.0 + found.1);
                self.places.0.push((child.clone(), place));
                continue;
            }
            if self.is_dense {
                (cursor, second_cursor) = (self.first.start, self.second.start);
            }
            loop {
                last_first = cursor;
                let mut found = None;
                for track in second_cursor..self.second.end {
                    let first = place_at(last_first, &first.0, &first.1, &first_lines);
                    last_first = first.0;
                    let second = place_at(track, &second.0, &second.1, &second_lines);
                    let place = self.place(first, second);
                    if !self.places.intersect(place) && second.0 + second.1 <= self.second.end {
                        found = Some((first, place));
                        break;
                    }
                }
                if let Some((first, place)) = found {
                    self.places.0.push((child.clone(), place));
                    if self.is_dense {
                        self.first.end = self.first.end.max(cursor + first.1 - 1);
                    }
                    break;
                }
                cursor += 1;
                self.first.end = self.first.end.max(cursor + 1);
                second_cursor = self.second.start;
            }
        }
    }
}

/// Adds the names of areas to the lines around them.
fn add_area_names(areas: &[Vec<Value>], rows: &mut Tracks, columns: &mut Tracks) {
    let add = |tracks: &mut Tracks, index: usize, name: &str| {
        if !tracks.iter().step_by(2).any(|names| names.has(name)) {
            tracks[index] = list(tracks[index].items().iter().cloned().chain([word(name)]));
        }
    };
    let cells = |is_reversed: bool| {
        let height = areas.len();
        let ys: Vec<usize> = if is_reversed { (0..height).rev().collect() } else { (0..height).collect() };
        ys.into_iter().flat_map(move |y| {
            let width = areas[y].len();
            let xs: Vec<usize> = if is_reversed { (0..width).rev().collect() } else { (0..width).collect() };
            xs.into_iter().map(move |x| (x, y))
        })
    };
    for (x, y) in cells(false) {
        if let Some(name) = areas[y][x].as_word() {
            let name = format!("{name}-start");
            add(rows, 2 * y, &name);
            add(columns, 2 * x, &name);
        }
    }
    let (row_count, column_count) = (rows.len(), columns.len());
    for (x, y) in cells(true) {
        if let Some(name) = areas[y][x].as_word() {
            let name = format!("{name}-end");
            add(rows, row_count - 1 - 2 * (areas.len() - 1 - y), &name);
            add(columns, column_count - 1 - 2 * (areas[y].len() - 1 - x), &name);
        }
    }
}

pub fn grid_layout(
    context: &Context,
    container: &BoxRef,
    bottom_space: f64,
    skip: Skip,
    containing: &BoxRef,
    mut is_page_empty: bool,
    waiting: &Waiting,
) -> Laid {
    context.start_formatting_context();
    let style = container.style();
    let flow = style.get(P::GridAutoFlow);
    let automatic = |property: P, is_reversed: bool| {
        let mut sizes = style.get(property).items().to_vec();
        if is_reversed {
            sizes.reverse();
        }
        Cycle { sizes, next: 0 }
    };
    let gap = |property: P, whole: f64| match style.get(property) {
        gap if gap.is("normal") => 0.0,
        gap => percentage(&gap, whole),
    };
    let column_gap = gap(P::ColumnGap, container.width.or(containing.width.get()));
    let row_gap = gap(P::RowGap, container.height.or(0.0));

    // The tracks of the template, and those of the areas.
    let areas = style.get(P::GridTemplateAreas);
    let mut areas: Vec<Vec<Value>> = if areas.is("none") {
        vec![vec![Value::None]]
    } else {
        areas.items().iter().map(|row| row.items().to_vec()).collect()
    };
    let mut rows = template_tracks(&style.get(P::GridTemplateRows));
    let mut columns = template_tracks(&style.get(P::GridTemplateColumns));
    let (mut auto_rows, mut auto_columns) = (automatic(P::GridAutoRows, false), automatic(P::GridAutoColumns, false));
    let area_columns = areas.first().map_or(0, Vec::len);
    let row_count = ((rows.len() - 1) / 2).max(areas.len());
    let column_count = ((columns.len() - 1) / 2).max(area_columns);
    areas.resize(row_count, vec![Value::None; area_columns]);
    areas.iter_mut().for_each(|row| row.resize(column_count, Value::None));
    let extend = |tracks: &mut Tracks, sizes: &mut Cycle, count: usize| {
        while (tracks.len() - 1) / 2 < count {
            tracks.extend([sizes.next(), list([])]);
        }
    };
    extend(&mut rows, &mut auto_rows, row_count);
    extend(&mut columns, &mut auto_columns, column_count);
    add_area_names(&areas, &mut rows, &mut columns);

    // 1. The places of the items.
    let mut children = container.children().to_vec();
    children.sort_by_key(|child| child.get(P::Order).as_int().unwrap_or(0));
    let mut grid = Placement {
        is_row_flow: !flow.has("column"),
        is_dense: flow.has("dense"),
        rows,
        columns,
        places: Places::default(),
        first: 0..0,
        second: 0..0,
    };
    grid.run(container, &children, (row_count as i64, column_count as i64));
    let Placement { mut rows, mut columns, places, is_row_flow, first, second, .. } = grid;
    // As in the reference, columns count from the first track across the flow.
    let implicit_second = second.start;
    let (implicit_x, implicit_y) = if is_row_flow { (second, first) } else { (first, second) };
    let prepend = |tracks: &mut Tracks, mut sizes: Cycle, start: i64| {
        for _ in start..0 {
            tracks.splice(0..0, [list([]), sizes.next()]);
        }
    };
    let extend = |tracks: &mut Tracks, sizes: &mut Cycle, count: usize, end: i64| {
        for _ in count as i64..end {
            tracks.extend([sizes.next(), list([])]);
        }
    };
    let implicit = |range: &std::ops::Range<i64>| range.end.saturating_sub(range.start);
    if !tracks_fit(implicit(&implicit_x).saturating_add(implicit(&implicit_y))) {
        return Laid::cancelled(None, None);
    }
    prepend(&mut columns, automatic(P::GridAutoColumns, true), implicit_x.start);
    extend(&mut columns, &mut auto_columns, column_count, implicit_x.end);
    prepend(&mut rows, automatic(P::GridAutoRows, true), implicit_y.start);
    extend(&mut rows, &mut auto_rows, row_count, implicit_y.end);

    // 2. The size of the container.
    if container.is_kind(Kind::Grid) {
        limit_level_width(container, containing.into());
    } else {
        set_inline_block_width(context, container, containing);
    }
    container.width.set_if_auto(containing.width.get());

    // 3. The sizes of the tracks.
    let functions = |tracks: &Tracks| tracks.iter().skip(1).step_by(2).map(sizing_functions).collect::<Vec<_>>();
    let (column_functions, row_functions) = (functions(&columns), functions(&rows));
    let sizing = |functions, is_x| Sizing { context, container, functions, is_x };
    let column_sizes =
        sizing(&column_functions, true).resolve(container.width.get(), &places, implicit_second, column_gap, &[]);
    let widths: Vec<f64> = column_sizes.iter().map(|size| size.base).collect();
    let row_sizes =
        sizing(&row_functions, false).resolve(container.height.get(), &places, implicit_y.start, row_gap, &widths);
    let sum = |sizes: &[Size]| pysum(sizes.iter().map(|size| size.base));
    let with_gaps = |sizes: &[Size], gap: f64| sum(sizes) + (sizes.len() as f64 - 1.0) * gap;
    let free_width = (container.width.get() - sum(&column_sizes)).max(0.0);
    let justify_content = style.get(P::JustifyContent);
    let column_positions =
        track_positions(container.content_box_x(), &column_sizes, &justify_content, free_width, column_gap);
    let count = row_sizes.len() as f64;
    let free_height = if container.height.is_auto() {
        0.0
    } else {
        (container.height.get() - sum(&row_sizes) - (count - 1.0) * row_gap).max(0.0)
    };
    let row_positions =
        track_positions(container.content_box_y(), &row_sizes, &style.get(P::AlignContent), free_height, row_gap);

    // 4. The items that fit on the page.
    let place_of = |child: &BoxRef| places.get(child).unwrap_or(Place { x: 0, y: 0, width: 1, height: 1 });
    let skipped_rows = first_of(&skip).0.min(row_sizes.len());
    let skipped_height = if skip.is_some() { with_gaps(&row_sizes[..skipped_rows], row_gap) } else { 0.0 };
    let bottom = container.content_box_y() + with_gaps(&row_sizes[skipped_rows..], row_gap);
    let row_bottoms = row_positions.iter().skip(skipped_rows + 1).copied().chain([bottom]);
    let mut resume_row = None;
    for (row, bottom) in (skipped_rows + 1..).zip(row_bottoms) {
        if context.overflows_page(bottom_space, bottom - skipped_height) && !is_page_empty {
            if row == 1 {
                return Laid::cancelled(None, None);
            }
            resume_row = Some(row - 1);
            break;
        }
        is_page_empty = false;
    }
    let resume_at = resume_row.and_then(|row| at(row, None));
    let last_row = resume_row.map_or(i64::MAX, |row| row as i64 - 1);
    let on_page = children.iter().filter(|child| (skipped_rows as i64..=last_row).contains(&place_of(child).y));
    if container.height.is_auto() {
        let end = resume_row.unwrap_or(row_sizes.len());
        container.height.set(with_gaps(row_sizes.get(skipped_rows..end).unwrap_or_default(), row_gap));
    }
    let align = |child: &BoxRef, own: P, items: P| {
        let align = child.get(own);
        if align.has("auto") { style.get(items) } else { align }
    };
    let stretches = |align: &Value| align.has("normal") || align.has("stretch");
    let mut new_children = Vec::new();
    let mut baseline = None;
    for child in on_page {
        let place = place_of(child);
        let child = child.deep_copy();
        let position = |positions: &[f64], track: i64| wrap(track, positions.len()).map_or(0.0, |i| positions[i]);
        child.position_x.set(position(&column_positions, place.x));
        child.position_y.set(position(&row_positions, place.y) - skipped_height);
        resolve_percentages(&child, container);
        let width = sum(slice(&column_sizes, place.x, place.x + place.width)) + (place.width - 1) as f64 * column_gap;
        let height = sum(slice(&row_sizes, place.y, place.y + place.height)) + (place.height - 1) as f64 * row_gap;
        child.margin.0.iter().for_each(|margin| margin.set_if_auto(0.0));
        let left = child.margin.left() + child.border.left() + child.padding.left();
        let child_width = width - (left + child.margin.right() + child.border.right() + child.padding.right());
        let top = child.margin.top() + child.border.top() + child.padding.top();
        let child_height = height - (top + child.margin.bottom() + child.border.bottom() + child.padding.bottom());
        let justify = align(&child, P::JustifySelf, P::JustifyItems);
        let align = align(&child, P::AlignSelf, P::AlignItems);
        for (align, property, size) in [(&justify, P::Width, child_width), (&align, P::Height, child_height)] {
            if stretches(align) && child.is(property, "auto") {
                child.style().set(property, Value::Dim(size, Unit::Px));
            }
        }
        let parent = BoxRef::anonymous(Kind::Block, container, Vec::new());
        resolve_percentages(&parent, containing);
        parent.position_x.set(child.position_x.get());
        parent.position_y.set(child.position_y.get());
        parent.width.set(width);
        parent.height.set(height);
        let options = Options { is_page_empty, waiting: waiting.clone(), ..Options::default() };
        let Some(new) = block_level_layout(context, &child, bottom_space, None, &parent, options).new else {
            continue;
        };
        is_page_empty = false;
        if stretches(&justify) {
            new.width.set(child_width.max(new.width.get()));
        } else {
            new.width.set(content_width(context, &new, Extent::Max, true));
            let rest = child_width - new.width.get();
            if justify.has("center") {
                new.translate(rest / 2.0, 0.0);
            } else if ["right", "end", "flex-end", "self-end"].iter().any(|word| justify.has(word)) {
                new.translate(rest, 0.0);
            }
        }
        if stretches(&align) {
            new.height.set(child_height.max(new.height.get()));
        } else {
            let rest = child_height - new.height.get();
            if align.has("center") {
                new.translate(0.0, rest / 2.0);
            } else if ["end", "flex-end", "self-end"].iter().any(|word| align.has(word)) {
                new.translate(0.0, rest);
            }
        }
        if baseline.is_none() && place.y == implicit_y.start {
            baseline = in_flow_baseline(&new, false);
        }
        new_children.push(new);
    }
    let new = container.copy_with_children(new_children);
    if new.is_kind(Kind::InlineGrid) {
        new.baseline.set(baseline.unwrap_or(0.0));
    }
    context.finish_formatting_context(&new);
    Laid { next_page: NextPage::any(None), ..Laid::new(new, resume_at) }
}
