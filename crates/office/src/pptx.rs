//! PowerPoint files, read as python-pptx does and written as Marker's
//! provider does.

use std::collections::HashMap;
use std::path::Path;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;

use crate::archive::{Archive, NOT_A_ZIP, join, normalize, split};
use crate::xml::{self, Element};
use crate::{Result, py_int};

const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const P: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const RELATIONSHIPS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const CONTENT_TYPES: &str = "http://schemas.openxmlformats.org/package/2006/content-types";
const TABLE: &str = "http://schemas.openxmlformats.org/drawingml/2006/table";
const PRESENTATION: [&str; 2] = [
    "application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml",
    "application/vnd.ms-powerpoint.presentation.macroEnabled.main+xml",
];

/// The HTML of a PowerPoint file.
pub fn to_html(path: &Path) -> Result<String> {
    let archive = Archive::open(path).map_err(|e| match e.as_str() {
        NOT_A_ZIP => format!("Package not found at '{}'", path.display()),
        _ => e,
    })?;
    let mut deck = Deck { archive };
    let mut parts: Vec<String> = Vec::new();
    for slide in deck.slides()? {
        parts.push("<section>".to_string());
        let relationships = deck.relationships(&slide)?;
        let root = xml::parse(&deck.archive.read(&slide[1..])?)?;
        let tree = root.child(P, "cSld").and_then(|e| e.child(P, "spTree"));
        let tree = tree.ok_or("required ``<p:cSld>`` child element not present")?;
        let mut slide = Slide { deck: &mut deck, relationships };
        for shape in shapes(tree) {
            parts.extend(slide.shape(shape, false)?);
        }
        parts.push("</section>".to_string());
    }
    Ok(parts.join("\n"))
}

struct Deck {
    archive: Archive,
}

/// The targets of internal relationships, and their types.
type Relationships = HashMap<String, (String, String)>;

impl Deck {
    /// The relationships of a part to others that exist, by identifier.
    fn relationships(&mut self, part: &str) -> Result<Relationships> {
        let (folder, name) = split(part);
        let path = join(&join(folder, "_rels"), &format!("{name}.rels"));
        if !self.archive.contains(&path[1..]) {
            return Ok(HashMap::new());
        }
        let root = xml::parse(&self.archive.read(&path[1..])?)?;
        let mut out = HashMap::new();
        for e in root.all(RELATIONSHIPS, "Relationship") {
            let [id, kind, target] = ["Id", "Type", "Target"].map(|name| e.attr(name).unwrap_or_default());
            if e.attr("TargetMode") == Some("External") {
                continue;
            }
            let target = normalize(&join(folder, target));
            if self.archive.contains(target.trim_start_matches('/')) {
                out.insert(id.to_string(), (kind.to_string(), target));
            }
        }
        Ok(out)
    }

    fn content_type(&mut self, part: &str) -> Result<String> {
        let root = xml::parse(&self.archive.read("[Content_Types].xml")?)?;
        let is_same = |a: Option<&str>, b: &str| a.is_some_and(|a| a.to_lowercase() == b.to_lowercase());
        let extension = part.rsplit_once('.').map_or("", |(_, e)| e);
        let by_name = root.all(CONTENT_TYPES, "Override").filter(|e| is_same(e.attr("PartName"), part)).last();
        let by_extension =
            root.all(CONTENT_TYPES, "Default").filter(|e| is_same(e.attr("Extension"), extension)).last();
        let found = by_name.or(by_extension).and_then(|e| e.attr("ContentType"));
        found
            .map(str::to_string)
            .ok_or_else(|| pyext::str_repr(&format!("no content-type for partname '{part}' in [Content_Types].xml")))
    }

    /// The parts with the slides, in order.
    fn slides(&mut self) -> Result<Vec<String>> {
        let kind = format!("{R}/officeDocument");
        let package = self.relationships("/")?;
        let mut main = package.values().filter(|(k, _)| *k == kind);
        let (first, second) = (main.next(), main.next());
        let Some((_, main)) = first else {
            return Err(pyext::str_repr(&format!("no relationship of type '{kind}' in collection")));
        };
        if second.is_some() {
            return Err(format!("multiple relationships of type '{kind}' in collection"));
        }
        let content_type = self.content_type(main)?;
        if !PRESENTATION.contains(&content_type.as_str()) {
            let path = &self.archive.path;
            return Err(format!("file '{path}' is not a PowerPoint file, content type is '{content_type}'"));
        }
        let relationships = self.relationships(main)?;
        let root = xml::parse(&self.archive.read(&main[1..])?)?;
        let Some(list) = root.child(P, "sldIdLst") else { return Ok(Vec::new()) };
        let target = |e: &Element| target(&relationships, e.attr_ns(R, "id").unwrap_or_default());
        list.all(P, "sldId").map(target).collect()
    }
}

fn target(relationships: &Relationships, id: &str) -> Result<String> {
    let found = relationships.get(id).map(|(_, target)| target.clone());
    found.ok_or_else(|| pyext::str_repr(&format!("no relationship with key '{id}'")))
}

fn shapes(tree: &Element) -> impl Iterator<Item = &Element> {
    let names = ["sp", "grpSp", "graphicFrame", "cxnSp", "pic", "contentPart"];
    tree.elements().filter(move |e| e.ns.as_deref() == Some(P) && names.contains(&&*e.name))
}

/// The type of placeholder a shape is, if it is one.
fn placeholder(shape: &Element) -> Option<&str> {
    let ph = shape.elements().next()?.child(P, "nvPr")?.child(P, "ph")?;
    Some(ph.attr("type").unwrap_or("obj"))
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

struct Slide<'a> {
    deck: &'a mut Deck,
    relationships: Relationships,
}

impl Slide<'_> {
    /// The HTML of a shape; nothing for those without anything to show.
    fn shape(&mut self, shape: &Element, is_grouped: bool) -> Result<Option<String>> {
        match &*shape.name {
            "grpSp" => {
                let mut out = String::new();
                for inner in shapes(shape) {
                    out.extend(self.shape(inner, true)?);
                }
                Ok(Some(out))
            }
            "graphicFrame" => {
                let data = shape.child(A, "graphic").and_then(|e| e.child(A, "graphicData"));
                let table = data.filter(|d| d.attr("uri") == Some(TABLE)).and_then(|d| d.child(A, "tbl"));
                table.map(table_html).transpose()
            }
            "pic" => {
                let is_video = shape
                    .child(P, "nvPicPr")
                    .and_then(|e| e.child(P, "nvPr"))
                    .is_some_and(|e| e.child(A, "videoFile").is_some());
                let is_picture = if is_grouped { !is_video } else { !is_video && placeholder(shape).is_none() };
                // Outside a group a video in a placeholder is a placeholder.
                if is_picture { self.picture(shape).map(Some) } else { Ok(None) }
            }
            "sp" => {
                check_kind(shape)?;
                text_html(shape).map(Some)
            }
            "contentPart" => Err("BaseShape does not implement `.shape_type`".to_string()),
            _ => Ok(None),
        }
    }

    fn picture(&mut self, shape: &Element) -> Result<String> {
        let blip = shape.child(P, "blipFill").and_then(|e| e.child(A, "blip"));
        let id = blip.and_then(|e| e.attr_ns(R, "embed")).ok_or("no embedded image")?;
        let part = target(&self.relationships, id)?;
        let data = self.deck.archive.read(&part[1..])?;
        let media_type = match pictures::format(&data) {
            Some("BMP") => "image/bmp",
            Some("GIF") => "image/gif",
            Some("JPEG") => "image/jpeg",
            Some("PNG") => "image/png",
            Some("TIFF") => "image/tiff",
            Some("WMF") => "image/x-wmf",
            _ => return Ok(String::new()),
        };
        Ok(format!("<img src='data:{media_type};base64,{}' />", BASE64_STANDARD.encode(data)))
    }
}

/// Shapes that are none of the known kinds cannot be converted.
fn check_kind(shape: &Element) -> Result<()> {
    if placeholder(shape).is_some() {
        return Ok(());
    }
    let properties = shape.child(P, "spPr").ok_or("required ``<p:spPr>`` child element not present")?;
    let text_box = shape.child(P, "nvSpPr").and_then(|e| e.child(P, "cNvSpPr")).and_then(|e| e.attr("txBox"));
    let is_known = properties.child(A, "custGeom").is_some()
        || properties.child(A, "prstGeom").is_some()
        || matches!(text_box, Some("1" | "true"));
    if is_known { Ok(()) } else { Err("Shape instance of unrecognized shape type".to_string()) }
}

fn run_text(run: &Element) -> Result<String> {
    let text = run.child(A, "t").ok_or("required ``<a:t>`` child element not present")?;
    Ok(text.text().unwrap_or_default())
}

/// All text of a paragraph, with vertical tabs for line breaks.
fn paragraph_text(paragraph: &Element) -> Result<String> {
    let mut out = String::new();
    for e in paragraph.elements().filter(|e| e.ns.as_deref() == Some(A)) {
        match &*e.name {
            "r" => out += &run_text(e)?,
            "br" => out.push('\u{b}'),
            "fld" => out += &e.child(A, "t").and_then(Element::text).unwrap_or_default(),
            _ => {}
        }
    }
    Ok(out)
}

fn table_html(table: &Element) -> Result<String> {
    let mut out = "<table border='1'>".to_string();
    for row in table.all(A, "tr") {
        out += "<tr>";
        for cell in row.all(A, "tc") {
            let body = cell.child(A, "txBody");
            let paragraphs = body.iter().flat_map(|b| b.all(A, "p")).map(paragraph_text);
            out += &format!("<td>{}</td>", escape(&paragraphs.collect::<Result<Vec<_>>>()?.join("\n")));
        }
        out += "</tr>";
    }
    Ok(out + "</table>")
}

/// The paragraphs of a shape, with bullets and numbers as lists.
fn text_html(shape: &Element) -> Result<String> {
    let label = match placeholder(shape) {
        Some("title" | "ctrTitle") => "h3",
        Some("subTitle") => "h4",
        _ => "p",
    };
    let mut out = String::new();
    let mut list = None;
    for paragraph in shape.child(P, "txBody").iter().flat_map(|b| b.all(A, "p")) {
        let prefix = paragraph.namespace("a").ok_or("prefix 'a' not found in prefix map")?;
        let level = paragraph.child(A, "pPr").and_then(|e| e.attr("lvl")).map_or(Ok(0), py_int)?;
        let kind = if paragraph.has_descendant(prefix, "buAutoNum") {
            Some("ol")
        } else if paragraph.has_descendant(prefix, "buChar") || level > 0 {
            Some("ul")
        } else {
            None
        };
        if list != kind {
            out += &list.map_or(String::new(), |l| format!("</{l}>"));
            out += &kind.map_or(String::new(), |l| format!("<{l}>"));
            list = kind;
        }
        let text = paragraph.all(A, "r").map(run_text).collect::<Result<String>>()?;
        if !text.is_empty() {
            let tag = if kind.is_some() { "li" } else { label };
            out += &format!("<{tag}>{}</{tag}>", escape(&text));
        }
    }
    out += &list.map_or(String::new(), |l| format!("</{l}>"));
    Ok(out)
}
