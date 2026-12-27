use std::collections::HashSet;

use figures::{Figure, Line, Role, inside, shared};
use pyext::{html_escape, split_ws, strip};

use crate::ocr::{gray_of, is_vlm_mode};
use crate::providers::Provider;
use crate::schema::{Block, BlockId, BlockType, Document, Page, Polygon};
use crate::{Result, regex, settings};

settings! {
    /// Not in Marker: keeps the images and drawings of a PDF in the modes
    /// without a large model, whose layout model does not know pictures.
    FigureBuilder {
        extract_figures: bool = false,
        extract_images: bool = true,
        mode: String = "balanced".into(),
    }
}

/// More lines than a caption below a chart that was taken for a table has.
const CAPTION_LINES: usize = 6;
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
        r"(?i)^~*(?:supplementary~+|extended~+data~+)?(?:[fp][il1][a-z]ure|fig\.?|chart|exhibit|scheme|plate|diagram|graph|map|illustration|abbildung|abb\.?|figura)~*(?:[a-z]{0,2}[-.]?\p{Nd}+|[ivxl]+)"
    );
    regex!(
        STRICT,
        r"(?i)^~*(?:supplementary~+|extended~+data~+)?(?:[fp][il1][a-z]ure|fig\.?|chart|exhibit|scheme|plate|diagram|graph|map|illustration|abbildung|abb\.?|figura)~*(?:[a-z]{0,2}[-.]?\p{Nd}+(?:[-.]\p{Nd}+)*[a-z]?|[ivxl]+)~*(?:[.:|—–-]|\z|\n)"
    );
    // "~gure 6.- ", from the old text of a scan.
    regex!(MISREAD, r"^\S{1,3}ure~*\p{Nd}+\.[-–—]");
    MISREAD.is_match(text) || if strictly { STRICT.is_match(text) } else { START.is_match(text) }
}

/// Whether a text starts as the caption of a table does: "TABLE IV.-"
fn is_table_caption(text: &str) -> bool {
    regex!(
        START,
        r"(?i)^~*(?:supplementary~+)?(?:table|tabelle|tableau|tabla)~*(?:[a-z]{0,2}[-.]?\p{Nd}+|[ivxl]+|[a-z])(?:[.:|—–-]|~|\z|\n)"
    );
    START.is_match(text)
}

/// Whether a line of a scan starts as the caption of a figure does, with the
/// mistakes that text recognition makes: "FJOURE 13.-", "FIGU RE g.-".
fn is_misread_caption(text: &str) -> bool {
    regex!(NUMBER, r"^(?:\S{0,2}\p{Nd}\S{0,2}?|[^\s.,:_-]{1,2})~*[.,:_-]");
    regex!(SHORT, r"(?i)^~*[fp][il1!j]g[.,]~*[/!\p{Nd}][/!\p{Nd}]?[a-z]?[.,:]");
    // "Haure 8.- Variation": a number with such a dash follows no other word.
    regex!(DASHED, r"^[^\sTt]\S{3,7}~+\p{Nd}{1,3}[a-z]?\.[-–—]");
    if SHORT.is_match(text) || DASHED.is_match(text) {
        return true;
    }
    // The word may be in two parts, and end where its sixth letter does.
    let mut word = String::new();
    let mut rest = text.trim_start_matches(|c: char| !c.is_alphanumeric()).chars();
    while word.chars().count() < 6 {
        match rest.next() {
            Some(c) if c.is_whitespace() => {}
            Some(c) => word.extend(c.to_uppercase()),
            None => return false,
        }
    }
    let same = word.chars().zip("FIGURE".chars()).filter(|(a, b)| a == b).count();
    let rest = rest.as_str();
    same >= 4 && rest.starts_with(char::is_whitespace) && NUMBER.is_match(rest.trim_start())
}

/// Whether a line of a scan is the name of a table: "TABLE 1V.-English units".
fn is_table_name(text: &str) -> bool {
    regex!(NAME, r"(?i)^~*tab[l1i]e~*[\p{Nd}ivxl!]{1,5}[a-z]?~*(?:[.,:—–-]|\z)");
    NAME.is_match(text)
}

fn role(kind: BlockType, text: &str) -> Role {
    use BlockType::*;
    let words = split_ws(text).count();
    match kind {
        Caption if is_figure_caption(text, false) => Role::Caption,
        Text | TextInlineMath | SectionHeader | Footnote if is_figure_caption(text, true) => Role::Caption,
        Caption | Text | TextInlineMath | SectionHeader | Footnote if is_table_caption(text) => Role::TableName,
        SectionHeader => Role::Heading,
        PageHeader | PageFooter | Footnote | Caption => Role::Other,
        Table | TableOfContents | Form | Equation => Role::Table,
        ListGroup | ListItem if is_figure_caption(text, true) => Role::Caption,
        ListGroup | ListItem | Bibliography | Code => Role::Body,
        _ => {
            let lines = strip(text).lines().filter(|l| !strip(l).is_empty()).count().max(1);
            // The columns of a newspaper are narrow.
            let is_column = lines >= 4 && text.chars().count() >= 16 * lines;
            if words >= LABEL_WORDS && (words >= 4 * lines || is_column) { Role::Body } else { Role::Label }
        }
    }
}

/// The same for a scan, where layout and text are less certain.
fn scan_role(kind: BlockType, text: &str, bbox: &[f64; 4], size: [f64; 2]) -> Role {
    // "Fig. 3 Symmetrical blade", "Flgure !. - Airplane", "figure s. - Sampler"
    regex!(NAMED, r"^~*(?i:[fp][il1!][a-z0-9]ure|fig\.?)~*(?:\p{Nd}+[-.a-z]*~+\p{Lu}|\S{1,3}~*[.,]?~*[-—–_®])");
    let words = split_ws(text).count();
    let in_margin =
        bbox[3] < 0.12 * size[1] || bbox[1] > 0.9 * size[1] || bbox[0] > 0.85 * size[0] || bbox[2] < 0.15 * size[0];
    // The end of a sentence: "as shown in", "figure 3."
    regex!(SENTENCE, r"^~*figure~+\S+~*\z");
    match role(kind, text) {
        Role::Caption if SENTENCE.is_match(text) => Role::Body,
        // The number of the figure in the header of its page.
        Role::Caption if words <= 3 && in_margin => Role::Other,
        Role::Body | Role::Label | Role::Heading | Role::Other if NAMED.is_match(text) => Role::Caption,
        role => role,
    }
}

impl FigureBuilder {
    pub fn build(&self, document: &mut Document) -> Result<()> {
        // Without its image, a figure would take its labels out of the text.
        if !self.extract_figures || !self.extract_images || is_vlm_mode(&self.mode) || self.mode == "balanced" {
            return Ok(());
        }
        let Some(provider) = document.provider.clone() else { return Ok(()) };
        let Some(pdf) = provider.pdf() else { return Ok(()) };
        let numbers: Vec<usize> = document.pages.iter().map(Page::number).collect();
        let marks = pdf.marks(&numbers)?;
        let mut pages: Vec<figures::Page> =
            marks.into_iter().map(|(size, marks)| figures::Page::new(size, marks)).collect();
        figures::drop_repeated(&mut pages);
        // The borders of images are looked for in these.
        let is_photo = |m: &pdfium::Mark| m.is_image && m.bbox[2] - m.bbox[0] >= 24.0 && m.bbox[3] - m.bbox[1] >= 24.0;
        let needs = |i: &usize| pages[*i].is_scan() || pages[*i].marks.iter().any(is_photo);
        render(document, &*provider, (0..pages.len()).filter(needs).collect(), false)?;
        let mut illustrated = Vec::new();
        for (i, mut page) in pages.into_iter().enumerate() {
            free_captions(&mut document.pages[i], &*provider, page.size);
            let (texts, lines, own) = texts(document, i, &*provider, page.size, page.is_scan());
            page.lines = lines.clone();
            let size = page.size;
            if page.is_scan() {
                let image = document.page_image(&document.pages[i], false)?;
                page.read_scan(&gray_of(&image));
            }
            let found = page.figures();
            if !found.is_empty() {
                illustrated.push(i);
            }
            for mut figure in found {
                // The caption may be a line of another block.
                figure.caption = figure.caption.filter(|c| *c < texts.len());
                if figure.is_image {
                    let image = document.page_image(&document.pages[i], false)?;
                    let flow = lines.iter().filter(|l| {
                        matches!(l.role, Role::Body | Role::Heading | Role::Caption | Role::Other | Role::TableName)
                    });
                    let flow: Vec<_> = flow.map(|l| l.bbox).collect();
                    figure.bbox = figures::trim(&image, size, &figure.bbox, &flow);
                }
                place(document, i, &figure, &texts, &lines, &own, size);
            }
        }
        // The figures are cut from these.
        render(document, &*provider, illustrated, true)
    }
}

/// Fills in the images of pages, several at once.
fn render(document: &Document, provider: &dyn Provider, pages: Vec<usize>, highres: bool) -> Result<()> {
    let pages: Vec<&Page> = pages.into_iter().map(|i| &document.pages[i]).collect();
    let has_image = |p: &Page| if highres { p.highres_image.get().is_some() } else { p.lowres_image.get().is_some() };
    let missing: Vec<&Page> = pages.into_iter().filter(|p| !has_image(p)).collect();
    let numbers: Vec<usize> = missing.iter().map(|p| p.number()).collect();
    let dpi = if highres { document.highres_image_dpi } else { document.lowres_image_dpi };
    for (page, image) in missing.into_iter().zip(provider.images(&numbers, dpi)?) {
        if highres { &page.highres_image } else { &page.lowres_image }.get_or_init(|| image);
    }
    Ok(())
}

/// The layout takes captions under charts for tables at times. Makes captions
/// of a table that has nothing else.
fn free_captions(page: &mut Page, provider: &dyn Provider, size: [f64; 2]) {
    let own = page.block.polygon.size();
    let tables: Vec<BlockId> = page.structure().iter().filter(|id| id.kind == BlockType::Table).copied().collect();
    for id in tables {
        let bbox = page.block(id).polygon.rescale(own, size).bbox();
        let mut lines: Vec<([f64; 4], String)> = Vec::new();
        for line in provider.page_lines(page.number()) {
            let place = line.line.polygon.rescale(own, size).bbox();
            let text = strip(&line.raw_text()).to_owned();
            if inside(&place, &bbox) > 0.5 && !text.is_empty() {
                lines.push((place, text));
            }
        }
        lines.sort_by(|a, b| a.0[1].total_cmp(&b.0[1]));
        let at = page.structure().iter().position(|other| *other == id).unwrap_or(0);
        // A chart that was read as a table, with its caption as the last row.
        let start = lines.iter().position(|l| is_figure_caption(&l.1, true) && split_ws(&l.1).count() >= 4);
        if let Some(start) = start.filter(|s| *s > 0 && lines.len() - s <= CAPTION_LINES) {
            let rest = lines.split_off(start);
            let hull = |a: [f64; 4], b: [f64; 4]| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])];
            let Some(place) = rest.iter().map(|l| l.0).reduce(hull) else { continue };
            let text: Vec<&str> = rest.iter().map(|l| l.1.as_str()).collect();
            if place[1] > bbox[1] + 0.5 * (bbox[3] - bbox[1]) {
                let table = [bbox[0], bbox[1], bbox[2], place[1]];
                page.block_mut(id).polygon = Polygon::from_bbox(table).rescale(size, own).fit_to(own);
                add_caption(page, at + 1, place, &text.join(" "), size);
            }
            continue;
        }
        if lines.is_empty() || !lines.iter().all(|l| is_figure_caption(&l.1, true)) {
            continue;
        }
        page.block.remove_from_structure(&[id]);
        page.block_mut(id).removed = true;
        for (k, (place, text)) in lines.iter().enumerate() {
            add_caption(page, at + k, *place, text, size);
        }
    }
}

fn add_caption(page: &mut Page, at: usize, place: [f64; 4], text: &str, size: [f64; 2]) {
    let own = page.block.polygon.size();
    let polygon = Polygon::from_bbox(place).rescale(size, own).fit_to(own);
    let caption = page.add_block(BlockType::Caption, polygon);
    page.block_mut(caption).structure = Some(Vec::new());
    page.block_mut(caption).html = Some(format!("<p>{}</p>", html_escape(text)));
    page.structure_mut().insert(at, caption);
}

/// The blocks of a page, and its lines. Lines come from the PDF; a page that
/// has none gives its blocks.
fn texts(
    document: &Document,
    i: usize,
    provider: &dyn Provider,
    size: [f64; 2],
    is_scan: bool,
) -> (Vec<Text>, Vec<Line>, Vec<OwnLine>) {
    let page = &document.pages[i];
    let own = page.block.polygon.size();
    let to_points = |p: &Polygon| p.rescale(own, size).bbox();
    let text = |id: &BlockId| {
        let text = document.raw_text(*id);
        let bbox = to_points(&page.block(*id).polygon);
        let role = if is_scan { scan_role(id.kind, &text, &bbox, size) } else { role(id.kind, &text) };
        Text { id: *id, bbox, role, text, caption: None }
    };
    let mut blocks: Vec<Text> = page.structure().iter().map(text).collect();
    let own_lines = provider.page_lines(page.number());
    if own_lines.is_empty() {
        let line = |(n, b): (usize, &Text)| Line {
            bbox: b.bbox,
            role: b.role,
            words: split_ws(&b.text).count(),
            long_words: long_words(&b.text),
            block: n,
        };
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
        lines.push(Line { bbox, role, words: split_ws(&text).count(), long_words: long_words(&text), block });
        own.push(OwnLine { text, id });
    }
    for (n, block) in blocks.iter_mut().enumerate() {
        split_caption(n, block, &mut lines, &own);
    }
    if is_scan {
        name_lines(&mut blocks, &mut lines, &own);
    }
    (blocks, lines, own)
}

/// Finds the captions in a scan that the layout has in tables, in paragraphs
/// or in no block. These get a number of their own, after those of the blocks.
fn name_lines(blocks: &mut [Text], lines: &mut [Line], own: &[OwnLine]) {
    let mut next = blocks.len();
    for l in 0..lines.len() {
        let is_caption = !strip(&own[l].text).starts_with("figure") && is_figure_caption(&own[l].text, true)
            || is_misread_caption(&own[l].text);
        let is_name = is_table_name(&own[l].text);
        if !(is_caption || is_name) || matches!(lines[l].role, Role::Caption | Role::TableName) {
            continue;
        }
        let n = lines[l].block;
        let is_first = |o: &Line| o.block != n || o.bbox[1] >= lines[l].bbox[1] - 2.0;
        let is_whole = n < blocks.len() && blocks[n].id.kind != BlockType::Table && lines.iter().all(is_first);
        let role = if is_caption { Role::Caption } else { Role::TableName };
        if is_whole && blocks[n].role != Role::Caption && lines.iter().filter(|o| o.block == n).count() <= CAPTION_LINES
        {
            blocks[n].role = role;
            lines.iter_mut().filter(|o| o.block == n).for_each(|o| o.role = role);
        } else {
            (lines[l].role, lines[l].block) = (role, next);
            next += 1;
        }
    }
}

fn long_words(text: &str) -> usize {
    split_ws(text).filter(|w| w.chars().filter(|c| c.is_alphabetic()).count() >= 3).count()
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
        r"(?is)\A(\s*<p[^>]*>)?(.*?)((?:[fp][il1][a-z]ure|fig\.?|chart|exhibit|scheme|plate|diagram|graph|map|illustration|abbildung|abb\.?|figura)\s*(?:[a-z]{0,2}[-.]?\p{Nd}+(?:[-.]\p{Nd}+)*[a-z]?|[ivxl]+)\s*[.:|—–-].*)\z"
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
            Role::Label | Role::Joined | Role::Table => {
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

#[cfg(test)]
mod tests {
    use super::{is_figure_caption, is_misread_caption, is_table_name, without_labels};

    #[test]
    fn captions_of_figures() {
        let is_strict = |t: &str| is_figure_caption(t, true);
        assert!(
            ["Figure 5: Title", "Fig. 2. Title", "Figure B-1. Title", "pigure l.- Read badly", "~gure 6.- Read badly"]
                .iter()
                .all(|t| is_strict(t))
        );
        assert!(
            !["Figure 5 shows it", "Table 2: Title", "Configure 5.-", "Measure 8.- It"].iter().any(|t| is_strict(t))
        );
        assert!(is_figure_caption("Figure 5 Title", false));
    }

    #[test]
    fn captions_that_were_misread() {
        let read = [
            "FJOURE 13.-Fuel sprays",
            "FIGU RE g.-Cross",
            "I?imme 10.- Variation",
            "FIG UHE g.- Continued",
            "'FIGURE S.-Dimensions",
            "fig. 2. R. P. M.",
        ];
        assert!(read.iter().all(|t| is_misread_caption(t)));
        assert!(
            !["FIGURES of merit. They", "figure 5 shows it", "Future work. It", "fig", "FIGURE"]
                .iter()
                .any(|t| is_misread_caption(t))
        );
        assert!(["TABLE 1V.-English", "TABLE I."].iter().all(|t| is_table_name(t)));
        assert!(!["Table 5 shows", "Tables. A"].iter().any(|t| is_table_name(t)));
    }

    #[test]
    fn labels_before_a_caption() {
        assert_eq!(without_labels("<p>0 10 20 Time Figure 3: Result</p>"), "<p>Figure 3: Result</p>");
        assert_eq!(without_labels("<p>No caption</p>"), "<p>No caption</p>");
    }
}
