use std::collections::HashSet;

use figures::{Figure, Line, Role, inside, shared};
use pyext::{split_ws, strip};

use crate::ocr::{gray_of, is_vlm_mode};
use crate::providers::Provider;
use crate::schema::{Block, BlockId, BlockType, Document, Page, Polygon};
use crate::{Result, regex, settings};

settings! {
    /// Not in Marker: keeps the images and drawings of a PDF in the modes
    /// without a large model, whose layout model does not know pictures.
    FigureBuilder {
        extract_figures: bool = false,
        mode: String = "balanced".into(),
    }
}

/// A block with this many words is a text, not a label.
const LABEL_WORDS: usize = 12;

/// What the layout says about a block's text.
#[derive(Clone, Debug)]
struct Text {
    id: BlockId,
    bbox: [f64; 4],
    text: String,
    role: Role,
    /// Where its caption is, if it starts further down in the block.
    caption: Option<[f64; 4]>,
}

/// A line of text, and its block in the document.
struct OwnLine {
    text: String,
    id: Option<BlockId>,
}

/// Whether a text starts as the caption of a figure does. `strictly`: also
/// unlike a sentence that starts with "Figure 5 shows".
fn is_figure_caption(text: &str, strictly: bool) -> bool {
    regex!(
        START,
        r"(?i)^~*(?:supplementary~+|extended~+data~+)?(?:f[il1][a-z]ure|fig\.?|chart|exhibit|scheme|plate|diagram|graph|map|illustration|abbildung|abb\.?|figura)~*(?:[a-z]{0,2}[-.]?\p{Nd}+|[ivx]+)"
    );
    regex!(
        STRICT,
        r"(?i)^~*(?:supplementary~+|extended~+data~+)?(?:f[il1][a-z]ure|fig\.?|chart|exhibit|scheme|plate|diagram|graph|map|illustration|abbildung|abb\.?|figura)~*(?:[a-z]{0,2}[-.]?\p{Nd}+(?:[-.]\p{Nd}+)*[a-z]?|[ivx]+)~*(?:[.:|—–-]|\z|\n)"
    );
    if strictly { STRICT.is_match(text) } else { START.is_match(text) }
}

fn role(kind: BlockType, text: &str) -> Role {
    use BlockType::*;
    let words = split_ws(text).count();
    match kind {
        Caption if is_figure_caption(text, false) => Role::Caption,
        Text | TextInlineMath | SectionHeader | Footnote if is_figure_caption(text, true) => Role::Caption,
        SectionHeader => Role::Heading,
        PageHeader | PageFooter | Footnote | Caption => Role::Other,
        Table | TableOfContents | Form | Equation => Role::Table,
        ListGroup | ListItem | Bibliography | Code => Role::Body,
        _ => {
            let lines = strip(text).lines().filter(|l| !strip(l).is_empty()).count().max(1);
            if words >= LABEL_WORDS && words >= 4 * lines { Role::Body } else { Role::Label }
        }
    }
}

impl FigureBuilder {
    pub fn build(&self, document: &mut Document) -> Result<()> {
        if !self.extract_figures || is_vlm_mode(&self.mode) || self.mode == "balanced" {
            return Ok(());
        }
        let Some(provider) = document.provider.clone() else { return Ok(()) };
        let Some(pdf) = provider.pdf() else { return Ok(()) };
        let numbers: Vec<usize> = document.pages.iter().map(Page::number).collect();
        let marks = pdf.marks(&numbers)?;
        let mut pages: Vec<figures::Page> =
            marks.into_iter().map(|(size, marks)| figures::Page::new(size, marks)).collect();
        figures::drop_repeated(&mut pages);
        for (i, mut page) in pages.into_iter().enumerate() {
            let (texts, lines, own) = texts(document, i, &*provider, page.size);
            page.lines = lines.clone();
            let size = page.size;
            if page.is_scan() {
                if !lines.iter().any(|l| l.role == Role::Caption) {
                    continue;
                }
                let image = document.page_image(&document.pages[i], false)?;
                page.read_scan(&gray_of(&image));
            }
            for mut figure in page.figures() {
                if figure.is_image {
                    let image = document.page_image(&document.pages[i], false)?;
                    let flow = lines
                        .iter()
                        .filter(|l| matches!(l.role, Role::Body | Role::Heading | Role::Caption | Role::Other));
                    let flow: Vec<_> = flow.map(|l| l.bbox).collect();
                    figure.bbox = figures::trim(&image, size, &figure.bbox, &flow);
                }
                place(document, i, &figure, &texts, &lines, &own, size);
            }
        }
        Ok(())
    }
}

/// The blocks of a page, and its lines. Lines come from the PDF; a page that
/// has none gives its blocks.
fn texts(
    document: &Document,
    i: usize,
    provider: &dyn Provider,
    size: [f64; 2],
) -> (Vec<Text>, Vec<Line>, Vec<OwnLine>) {
    let page = &document.pages[i];
    let own = page.block.polygon.size();
    let to_points = |p: &Polygon| p.rescale(own, size).bbox();
    let text = |id: &BlockId| {
        let text = document.raw_text(*id);
        Text { id: *id, bbox: to_points(&page.block(*id).polygon), role: role(id.kind, &text), text, caption: None }
    };
    let mut blocks: Vec<Text> = page.structure().iter().map(text).collect();
    let own_lines = provider.page_lines(page.number());
    if own_lines.is_empty() {
        let line = |(n, b): (usize, &Text)| Line { bbox: b.bbox, role: b.role, block: n };
        let lines = blocks.iter().enumerate().map(line).collect();
        return (blocks, lines, texts_only(page, document));
    }
    let (mut lines, mut own) = (Vec::new(), Vec::new());
    for line in own_lines {
        let text = line.raw_text();
        if strip(&text).is_empty() {
            continue;
        }
        let bbox = to_points(&line.line.polygon);
        let best = blocks.iter().enumerate().map(|(n, b)| (n, shared(&bbox, &b.bbox)));
        let best = best.filter(|b| b.1 > 0.0).reduce(|a, b| if b.1 > a.1 { b } else { a });
        let (block, role) = best.map_or((usize::MAX, Role::Label), |(n, _)| (n, blocks[n].role));
        let is_same = |id: &&BlockId| {
            let other = to_points(&page.block(**id).polygon);
            id.kind == BlockType::Line && (0..4).all(|k| (other[k] - bbox[k]).abs() < 0.5)
        };
        let id = best.and_then(|(n, _)| page.block(blocks[n].id).structure().iter().find(is_same).copied());
        lines.push(Line { bbox, role, block });
        own.push(OwnLine { text, id });
    }
    for (n, block) in blocks.iter_mut().enumerate() {
        split_caption(n, block, &mut lines, &own);
    }
    (blocks, lines, own)
}

fn texts_only(page: &Page, document: &Document) -> Vec<OwnLine> {
    page.structure().iter().map(|id| OwnLine { text: document.raw_text(*id), id: None }).collect()
}

/// The layout puts the labels at the bottom of a plot and the caption below
/// them into one block. Tells the lines of such a block apart.
fn split_caption(n: usize, block: &mut Text, lines: &mut [Line], own: &[OwnLine]) {
    use BlockType::*;
    if !matches!(block.id.kind, Text | TextInlineMath | Caption | SectionHeader | Footnote | ListItem) {
        return;
    }
    let mut members: Vec<usize> = (0..lines.len()).filter(|&l| lines[l].block == n).collect();
    members.sort_by(|a, b| lines[*a].bbox[1].total_cmp(&lines[*b].bbox[1]));
    let Some(start) = members.iter().position(|&l| is_figure_caption(&own[l].text, true)) else { return };
    let (before, caption) = members.split_at(start);
    let is_short = |l: &&usize| split_ws(&own[**l].text).count() <= LABEL_WORDS;
    if before.is_empty() || !before.iter().all(|l| is_short(&l)) {
        return;
    }
    before.iter().for_each(|&l| lines[l].role = Role::Label);
    caption.iter().for_each(|&l| lines[l].role = Role::Caption);
    let hull = |a: [f64; 4], b: [f64; 4]| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])];
    block.caption = caption.iter().map(|&l| lines[l].bbox).reduce(hull);
    block.role = Role::Caption;
}

/// The HTML of a block without what comes before the caption in it.
fn without_labels(html: &str) -> String {
    regex!(
        LABELS,
        r"(?is)\A(\s*<p[^>]*>)?(.*?)((?:f[il1][a-z]ure|fig\.?|chart|exhibit|scheme|plate|diagram|graph|map|illustration|abbildung|abb\.?|figura)\s*(?:[a-z]{0,2}[-.]?\p{Nd}+(?:[-.]\p{Nd}+)*[a-z]?|[ivx]+)\s*[.:|—–-].*)\z"
    );
    let Some(parts) = LABELS.captures(html) else { return html.to_owned() };
    let labels = &parts[2];
    if labels.matches("</").count() * 2 != labels.matches('<').count() {
        return html.to_owned();
    }
    format!("{}{}", parts.get(1).map_or("", |p| p.as_str()), &parts[3])
}

/// Puts a figure on its page, and takes the blocks that are its labels away.
fn place(
    document: &mut Document,
    i: usize,
    figure: &Figure,
    texts: &[Text],
    lines: &[Line],
    own: &[OwnLine],
    size: [f64; 2],
) {
    let page = &mut document.pages[i];
    let labels: HashSet<usize> = figure.labels.iter().copied().collect();
    let title = figure.caption.map(|c| c + 1);
    let is_label = |n: usize, block: &Text| {
        if figure.caption == Some(n) || inside(&block.bbox, &figure.bbox) < 0.5 {
            return false;
        }
        match block.role {
            Role::Heading => title != Some(n) && split_ws(&block.text).count() <= LABEL_WORDS,
            Role::Label | Role::Table => {
                let parts: Vec<usize> = (0..lines.len()).filter(|&l| lines[l].block == n).collect();
                parts.iter().filter(|l| labels.contains(l)).count() * 10 >= parts.len() * 7
            }
            // A picture of Marker's own, made of labels above a caption.
            _ => false,
        }
    };
    let is_old = |b: &Text| matches!(b.id.kind, BlockType::Figure | BlockType::Picture | BlockType::Diagram);
    let gone: Vec<usize> = (0..texts.len())
        .filter(|&n| page.structure().contains(&texts[n].id))
        .filter(|&n| is_label(n, &texts[n]) || is_old(&texts[n]) && inside(&texts[n].bbox, &figure.bbox) > 0.5)
        .collect();

    let own_text: Vec<&str> = figure
        .labels
        .iter()
        .filter(|&&l| {
            lines[l].block == usize::MAX || figure.caption == Some(lines[l].block) || gone.contains(&lines[l].block)
        })
        .flat_map(|&l| split_ws(&own[l].text))
        .chain(gone.iter().filter(|&&n| texts[n].role == Role::Heading).flat_map(|&n| split_ws(&texts[n].text)))
        .collect();

    let position = |page: &Page, n: usize| page.structure().iter().position(|id| *id == texts[n].id);
    let caption = figure.caption.and_then(|c| Some((position(page, c)?, &texts[c])));
    let at = match caption {
        Some((at, caption)) if caption.caption.unwrap_or(caption.bbox)[1] >= figure.bbox[3] - 6.0 => at,
        Some((at, _)) => at + 1,
        None => match gone.iter().filter_map(|&n| position(page, n)).min() {
            Some(at) => at,
            None => reading_position(page, texts, &figure.bbox),
        },
    };
    let is_drawing = !figure.is_image || figure.caption.is_some();
    let kind = if is_drawing { BlockType::Figure } else { BlockType::Picture };
    let own_size = page.block.polygon.size();
    let polygon = Polygon::from_bbox(figure.bbox).rescale(size, own_size).fit_to(own_size);
    let id = page.add_block(kind, polygon);
    page.block_mut(id).structure = Some(Vec::new());
    page.block_mut(id).picture_text = Some(own_text.join(" "));
    page.structure_mut().insert(at, id);
    if let Some((_, split)) = caption.filter(|(_, c)| c.caption.is_some()) {
        let part = |&l: &usize| own[l].id.filter(|_| lines[l].block == figure.caption.unwrap_or(usize::MAX));
        let parts: Vec<BlockId> = figure.labels.iter().filter_map(part).collect();
        page.block_mut(split.id).remove_from_structure(&parts);
        if let Some(bbox) = split.caption {
            let block = page.block_mut(split.id);
            block.polygon = Polygon::from_bbox(bbox).rescale(size, own_size).fit_to(own_size);
            block.html = block.html.take().map(|h| without_labels(&h));
        }
    }
    let caption = caption.map(|(_, c)| c.id);
    if let Some(old) = caption.filter(|id| id.kind != BlockType::Caption) {
        // The layout took it for something else.
        let block = page.block(old);
        let mut new = Block::new(BlockType::Caption, block.polygon);
        (new.html, new.structure, new.method) = (block.html.clone(), block.structure.clone(), block.method);
        page.replace_block(old, new);
    }
    let gone: Vec<BlockId> = gone.iter().map(|&n| texts[n].id).collect();
    for id in &gone {
        page.block_mut(*id).removed = true;
    }
    page.block.remove_from_structure(&gone);
}

/// The place of a figure without a caption: before the first block below it
/// in its column.
fn reading_position(page: &Page, texts: &[Text], bbox: &[f64; 4]) -> usize {
    let middle = (bbox[1] + bbox[3]) / 2.0;
    let blocks: Vec<Option<&Text>> = page.structure().iter().map(|id| texts.iter().find(|t| t.id == *id)).collect();
    let is_beside = |t: &Text| {
        t.bbox[2].min(bbox[2]) - t.bbox[0].max(bbox[0]) > 0.3 * (t.bbox[2] - t.bbox[0]).min(bbox[2] - bbox[0])
    };
    let is_below = |t: &&Text| (t.bbox[1] + t.bbox[3]) / 2.0 > middle;
    let column = || blocks.iter().enumerate().filter_map(|(i, t)| Some((i, (*t)?))).filter(|(_, t)| is_beside(t));
    if let Some((i, _)) = column().rfind(|(_, t)| !is_below(t)) {
        return i + 1;
    }
    if let Some((i, _)) = column().find(|(_, t)| is_below(t)) {
        return i;
    }
    let mut above = blocks.iter().enumerate().filter(|(_, t)| t.is_some_and(|t| !is_below(&t)));
    above.next_back().map_or(0, |(i, _)| i + 1)
}
