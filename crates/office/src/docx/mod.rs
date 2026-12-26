//! Word files, converted as mammoth does.

mod body;
mod convert;
mod dingbats;
mod document;
mod html;
mod images;
mod parts;
mod relationship;
mod style_map;
mod xml;

use std::path::Path;
use std::rc::Rc;

use crate::Result;
use crate::archive::Archive;
use body::Reader;
use document::{Comment, Document, Note, NoteKind};
use parts::{ContentTypes, Numbering, Parts, Styles};
use relationship::{Relationship, join};
use style_map::StyleMap;
use xml::Element;

/// The HTML of a Word file.
pub fn to_html(path: &Path) -> Result<String> {
    let mut archive = Archive::open(path)?;
    let embedded = match archive.contains("mammoth/style-map") {
        true => String::from_utf8(archive.read("mammoth/style-map")?).map_err(|e| e.to_string())?,
        false => String::new(),
    };
    let document = read(&mut archive)?;
    let html = convert::to_html(&document, &StyleMap::new(&embedded), &mut archive)?;
    Ok(images::save_again(&html))
}

/// Reads a part, if the archive has it.
fn part<T: Default>(archive: &mut Archive, name: &str, read: impl FnOnce(&Element) -> Result<T>) -> Result<T> {
    if !archive.contains(name) {
        return Ok(T::default());
    }
    read(&*xml::read(&archive.read(name)?)?)
}

const OFFICE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/";

/// Where a related part is.
fn find(archive: &Archive, relationships: &[Relationship], kind: &str, base: &str, fallback: &str) -> String {
    let of_kind = relationships.iter().filter(|r| r.kind.strip_prefix(OFFICE) == Some(kind));
    let mut paths = of_kind.map(|r| join(&[base, &r.target]).trim_start_matches('/').to_string());
    paths.find(|p| archive.contains(p)).unwrap_or_else(|| fallback.to_string())
}

fn read(archive: &mut Archive) -> Result<Document> {
    let package = relationship::of_part(archive, "")?;
    let main = find(archive, &package, "officeDocument", "", "word/document.xml");
    if !archive.contains(&main) {
        return Err("Could not find main document part. Are you sure this is a valid .docx file?".to_string());
    }
    let own = relationship::of_part(archive, &main)?;
    let base = main.rsplit_once('/').map_or("", |(folder, _)| folder);
    let [comments, endnotes, footnotes, numbering, styles] =
        ["comments", "endnotes", "footnotes", "numbering", "styles"]
            .map(|name| find(archive, &own, name, base, &format!("word/{name}.xml")));

    let parts = Parts {
        content_types: part(archive, "[Content_Types].xml", ContentTypes::read)?,
        styles: part(archive, &styles, Styles::read)?,
        numbering: part(archive, &numbering, Numbering::read)?,
    };
    let mut notes = read_notes(archive, &parts, &footnotes, NoteKind::Footnote)?;
    notes.extend(read_notes(archive, &parts, &endnotes, NoteKind::Endnote)?);
    let comments = read_comments(archive, &parts, &comments)?;

    let root = xml::read(&archive.read(&main)?)?;
    let body = root.find("w:body").ok_or("Could not find the body element: are you sure this is a docx file?")?;
    let children = Reader::new(&parts, own).body(&body.children)?;
    Ok(Document { children, notes, comments })
}

fn read_notes(archive: &mut Archive, parts: &Parts, name: &str, kind: NoteKind) -> Result<Vec<Note>> {
    let mut reader = Reader::new(parts, relationship::of_part(archive, name)?);
    part(archive, name, |root| {
        let tag = format!("w:{}", kind.name());
        let is_note = |e: &&Rc<Element>| !matches!(e.attr("w:type"), Some("continuationSeparator" | "separator"));
        let read = |e: &Rc<Element>| {
            let body = reader.body(&e.children)?;
            Ok(Note { kind, id: e.required("w:id")?.to_string(), body })
        };
        root.find_all(&tag).filter(is_note).map(read).collect()
    })
}

fn read_comments(archive: &mut Archive, parts: &Parts, name: &str) -> Result<Vec<Comment>> {
    let mut reader = Reader::new(parts, relationship::of_part(archive, name)?);
    part(archive, name, |root| {
        let read = |e: &Rc<Element>| {
            let body = reader.body(&e.children)?;
            let initials = e.attr("w:initials").map(pyext::strip).filter(|i| !i.is_empty());
            let initials = initials.map(str::to_string);
            Ok(Comment { id: e.required("w:id")?.to_string(), body, initials })
        };
        root.find_all("w:comment").map(read).collect()
    })
}
