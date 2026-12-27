//! EPUB books to HTML, written from docs/epub-behaviour.md.

mod html;

use std::collections::HashMap;
use std::path::Path;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use soup::Soup;
use xml::{Element, Node};

use crate::Result;
use crate::archive::{Archive, join, normalize, split};

const CONTAINER: &str = "urn:oasis:names:tc:opendocument:xmlns:container";
const OPF: &str = "http://www.idpf.org/2007/opf";
const DUBLIN_CORE: &str = "http://purl.org/dc/elements/1.1/";
const NCX: &str = "http://www.daisy.org/z3986/2005/ncx/";

const PACKAGE_TYPE: &str = "application/oebps-package+xml";
const XHTML_TYPE: &str = "application/xhtml+xml";
const NCX_TYPE: &str = "application/x-dtbncx+xml";
const SMIL_TYPE: &str = "application/smil+xml";
const PICTURE_TYPES: [&str; 4] = ["image/jpeg", "image/jpg", "image/png", "image/svg+xml"];

const DOCUMENT_START: &str = r##"<?xml version='1.0' encoding='utf-8'?>
<!DOCTYPE html>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops" epub:prefix="z3998: http://www.daisy.org/z3998/2012/vocab/structure/#" lang="en" xml:lang="en">
"##;
const COVER_PAGE: &str = r#"  <head>
    <title>Cover</title>
  </head>
  <body><img src="" alt="Cover"/>
 </body>
</html>
"#;

/// How many bytes may be read from a book, and how many its HTML may have.
/// The archive has a limit of its own, but a small manifest can name one file
/// any number of times, and so can the pages with a picture.
const MAX_BYTES: usize = 1 << 30;

/// The HTML of all documents of a book, with its pictures inside.
pub fn to_html(path: &Path) -> Result<String> {
    convert(&mut Archive::open(path)?, MAX_BYTES)
}

fn convert(archive: &mut Archive, max_bytes: usize) -> Result<String> {
    let package_path = package_path(archive)?;
    let package = xml::parse_lenient(&archive.read(&package_path)?)?;
    let part = |name: &str| package.child(OPF, name).ok_or_else(|| format!("The package has no {name}"));
    let (metadata, manifest, spine) = (part("metadata")?, part("manifest")?, part("spine")?);
    if !metadata.knows(DUBLIN_CORE) && !metadata.elements().any(|e| e.ns.as_deref() == Some(DUBLIN_CORE)) {
        return Err("The metadata of the package has no Dublin Core elements".into());
    }
    let folder = split(&package_path).0;
    let items = manifest.all(OPF, "item").map(|e| Item::new(e, folder)).collect::<Result<Vec<_>>>()?;

    let toc = spine.attr("toc").filter(|id| !id.is_empty());
    if let Some(id) = toc {
        let item = items.iter().find(|item| item.id == Some(id));
        let item = item.ok_or_else(|| format!("The spine names a table of contents that is not there: {id}"))?;
        // A cover page stands for the file of this name, wherever it is itself.
        let cover = || normalize(&join(folder, "cover.xhtml"));
        let path = if item.role == Role::Cover { cover() } else { item.path.clone() };
        check_ncx(&xml::parse_lenient(&archive.read(&path)?)?)?;
    }

    let mut text = String::new();
    let mut pictures = HashMap::new();
    let mut has_navigation = false;
    let mut bytes_left = max_bytes;
    for item in &items {
        let content = archive.read(&item.path)?;
        bytes_left = bytes_left.checked_sub(content.len()).ok_or("The files of the book are too large")?;
        match item.role {
            Role::Navigation | Role::Document => {
                let root = html::parse(&content).ok_or_else(|| format!("There is nothing in {}", item.path))?;
                if item.role == Role::Navigation && !has_navigation {
                    has_navigation = true;
                    check_navigation(&root, toc.is_none())?;
                }
                write_document(root, &mut text);
            }
            Role::Cover => {
                text += DOCUMENT_START;
                text += COVER_PAGE;
            }
            Role::Picture(media_type) => {
                pictures.insert(pyext::unquote(item.href), Picture { media_type, content });
            }
            Role::StyleSheet => {
                pyext::decode_utf8(&content)?;
            }
            Role::Other => {}
        }
        if text.len() > max_bytes {
            return Err(TOO_LONG.into());
        }
    }
    embed(&text, &pictures, max_bytes)
}

const TOO_LONG: &str = "The HTML of the book is too long";

/// Where the package document is.
fn package_path(archive: &mut Archive) -> Result<String> {
    let container = xml::parse_lenient(&archive.read("META-INF/container.xml")?)?;
    let mut path = None;
    let mut open = vec![&container];
    while let Some(element) = open.pop() {
        if element.is(CONTAINER, "rootfile") && element.attr("media-type") == Some(PACKAGE_TYPE) {
            path = Some(element.attr("full-path").ok_or("A rootfile of the container has no full-path")?);
        }
        let outer = open.len();
        open.extend(element.elements());
        open[outer..].reverse();
    }
    path.map(normalize).ok_or_else(|| "The container names no package document".into())
}

/// What a resource is for the HTML.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Role<'a> {
    Navigation,
    Document,
    /// A page that is replaced by an empty cover.
    Cover,
    /// With the media type that its address gets.
    Picture(&'a str),
    StyleSheet,
    Other,
}

/// A resource of the manifest.
struct Item<'a> {
    id: Option<&'a str>,
    href: &'a str,
    role: Role<'a>,
    /// Where it is in the archive.
    path: String,
}

impl<'a> Item<'a> {
    fn new(element: &'a Element, folder: &str) -> Result<Item<'a>> {
        let href = element.attr("href").ok_or("An item of the manifest has no href")?;
        let mut name = pyext::unquote(href);
        let role = role(element.attr("media-type"), element.attr("properties").unwrap_or_default(), &name);
        if role == Role::Navigation {
            name = href.to_string();
        }
        let id = if role == Role::Cover { Some("cover") } else { element.attr("id") };
        Ok(Item { id, href, role, path: normalize(&join(folder, &name)) })
    }
}

fn role<'a>(media_type: Option<&'a str>, properties: &str, name: &str) -> Role<'a> {
    let has = |property: &str| properties.split(' ').any(|p| p == property);
    match media_type {
        Some(XHTML_TYPE) if has("nav") => return Role::Navigation,
        Some(XHTML_TYPE) if has("cover") => return Role::Cover,
        Some(XHTML_TYPE) => return Role::Document,
        Some(kind) if PICTURE_TYPES.contains(&kind) => {
            let kind = if kind == "image/jpg" { "image/jpeg" } else { kind };
            return if has("cover-image") { Role::Other } else { Role::Picture(kind) };
        }
        Some(SMIL_TYPE) => return Role::Other,
        _ => {}
    }
    let guessed = match ending(name).as_str() {
        "css" => return Role::StyleSheet,
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "tif" | "tiff" => "image/tiff",
        "png" => "image/png",
        _ => return Role::Other,
    };
    match media_type {
        Some(NCX_TYPE) => Role::Other,
        Some("") => Role::Picture(guessed),
        Some(kind) => Role::Picture(kind),
        None => Role::Picture("None"),
    }
}

/// What follows the last dot of a file name, in lower case. Dots at the start
/// of the name do not count.
fn ending(path: &str) -> String {
    let name = split(path).1.trim_start_matches('.');
    name.rsplit_once('.').map_or_else(String::new, |(_, ending)| ending.to_ascii_lowercase())
}

/// Refuses an NCX without a map, or with an empty label in it.
fn check_ncx(ncx: &Element) -> Result<()> {
    let is_empty = |label: &Element| label.children.iter().all(|n| matches!(n, Node::Text(_) | Node::CData(_)));
    let mut open = vec![ncx.child(NCX, "navMap").ok_or("The NCX has no navMap")?];
    while let Some(element) = open.pop() {
        if element.all(NCX, "navLabel").any(is_empty) {
            return Err("The NCX has an empty label".into());
        }
        open.extend(element.all(NCX, "navPoint"));
    }
    Ok(())
}

/// Refuses a navigation document whose lists cannot be read.
fn check_navigation(root: &html::Element, needs_toc: bool) -> Result<()> {
    let list = |kind: &str| {
        let is_kind = |e: &html::Element| e.name == "nav" && e.attrs.iter().any(|(_, v)| v.as_deref() == Some(kind));
        root.find(&is_kind).map(|nav| nav.child("ol").ok_or_else(|| format!("The {kind} navigation has no list")))
    };
    let mut open = Vec::new();
    if needs_toc {
        open.push(list("toc").ok_or("The navigation document has no table of contents")??);
    }
    open.extend(list("page-list").transpose()?);
    while let Some(ol) = open.pop() {
        for entry in ol.elements().filter(|e| e.name == "li") {
            if entry.child("a").is_some_and(|link| link.attrs.iter().all(|(name, _)| name != "href")) {
                return Err("A link of the navigation document has no href".into());
            }
            open.extend(entry.child("ol"));
        }
    }
    Ok(())
}

/// Writes a document with the content of the body of another.
fn write_document(mut root: html::Element, out: &mut String) {
    let body = root.children.iter_mut().find_map(|node| match node {
        html::Node::Element(e) if e.name == "body" => Some(std::mem::take(&mut e.children)),
        _ => None,
    });
    let children = body.unwrap_or_default().into_iter().skip_while(|n| matches!(n, html::Node::Text(_))).collect();
    let element = |name: &str, children| {
        html::Node::Element(html::Element { name: name.to_string(), attrs: Vec::new(), children })
    };
    *out += DOCUMENT_START;
    html::write(&[element("head", Vec::new()), element("body", children)], Some(1), out);
    *out += "</html>\n";
}

struct Picture<'a> {
    media_type: &'a str,
    content: Vec<u8>,
}

impl Picture<'_> {
    fn address(&self) -> String {
        format!("data:{};base64,{}", self.media_type, BASE64_STANDARD.encode(&self.content))
    }
}

/// Puts the pictures into the elements that refer to them.
fn embed(text: &str, pictures: &HashMap<String, Picture>, max_bytes: usize) -> Result<String> {
    let mut soup = Soup::parse(text);
    let mut len = text.len();
    for (tag, attribute) in [("img", "src"), ("image", "xlink:href")] {
        for id in soup.find_all(0, &[tag]) {
            let name = soup.attr_str(id, attribute).map(|address| address.replace("../", ""));
            let Some(picture) = name.and_then(|name| pictures.get(&name)) else { continue };
            // Base64 makes four bytes of three.
            len += picture.content.len().div_ceil(3) * 4;
            if len > max_bytes {
                return Err(TOO_LONG.into());
            }
            soup.set_attr(id, attribute, &picture.address());
        }
    }
    Ok(soup.html(0))
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use zip::ZipWriter;
    use zip::write::SimpleFileOptions;

    use super::*;

    const PAGE: &str = r#"<item id="p" href="p.xhtml" media-type="application/xhtml+xml"/>"#;
    const PICTURE: &str = r#"<item href="i.png" media-type="image/png"/>"#;
    const TOC: &str = r#"<item id="n" href="toc.ncx" media-type="application/x-dtbncx+xml"/>"#;
    const NAVIGATION: &str = r#"<item href="v.xhtml" media-type="application/xhtml+xml" properties="nav"/>"#;

    /// Writes an archive for one test and removes it at the end.
    struct Book(std::path::PathBuf);

    impl Book {
        fn new(files: &[(&str, &str)]) -> Book {
            static COUNT: AtomicUsize = AtomicUsize::new(0);
            let name = format!("epub-test-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed));
            let path = std::env::temp_dir().join(name);
            let mut zip = ZipWriter::new(std::fs::File::create(&path).unwrap());
            for (name, content) in files {
                zip.start_file(*name, SimpleFileOptions::default()).unwrap();
                zip.write_all(content.as_bytes()).unwrap();
            }
            zip.finish().unwrap();
            Book(path)
        }
    }

    impl Drop for Book {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn container(rootfiles: &str) -> String {
        format!(r#"<container xmlns="{CONTAINER}"><rootfiles>{rootfiles}</rootfiles></container>"#)
    }

    fn rootfile(path: &str) -> String {
        format!(r#"<rootfile full-path="{path}" media-type="{PACKAGE_TYPE}"/>"#)
    }

    fn package(items: &str, spine: &str) -> String {
        format!(
            r#"<package xmlns="{OPF}"><metadata xmlns:dc="{DUBLIN_CORE}"/><manifest>{items}</manifest>{spine}</package>"#
        )
    }

    /// Converts a book with these files in the folder of the package.
    fn convert_with(items: &str, spine: &str, files: &[(&str, &str)]) -> Result<String> {
        let (container, package) = (container(&rootfile("o/p.opf")), package(items, spine));
        let names: Vec<String> = files.iter().map(|(name, _)| normalize(&format!("o/{name}"))).collect();
        let mut all = vec![("META-INF/container.xml", container.as_str()), ("o/p.opf", package.as_str())];
        all.extend(names.iter().zip(files).map(|(name, (_, content))| (name.as_str(), *content)));
        to_html(&Book::new(&all).0)
    }

    /// The bodies of the documents in the result, without line ends.
    fn bodies(html: &str) -> Vec<String> {
        let parts = html.split("<body>").skip(1);
        parts.map(|p| p.split("</body>").next().unwrap().replace('\n', "").trim().to_string()).collect()
    }

    fn body(items: &str, files: &[(&str, &str)]) -> String {
        bodies(&convert_with(items, "<spine/>", files).unwrap()).concat()
    }

    fn with_toc(ncx: &str) -> Result<String> {
        let ncx = format!(r#"<ncx xmlns="{NCX}">{ncx}</ncx>"#);
        convert_with(&format!("{PAGE}{TOC}"), r#"<spine toc="n"/>"#, &[("p.xhtml", "<p>x</p>"), ("toc.ncx", &ncx)])
    }

    fn with_navigation(body: &str) -> Result<String> {
        convert_with(NAVIGATION, "<spine/>", &[("v.xhtml", body)])
    }

    #[test]
    fn a_whole_document() {
        let source =
            r#"<html lang="de"><head><title>T</title></head><body class="c">text<p>a</p>b<i>c</i></body></html>"#;
        let expected = "<?xml version='1.0' encoding='utf-8'?>\n<!DOCTYPE html>\n\n\
            <html epub:prefix=\"z3998: http://www.daisy.org/z3998/2012/vocab/structure/#\" lang=\"en\" xml:lang=\"en\" \
            xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\">\n\
            <head></head>\n<body><p>a</p>b<i>c</i></body>\n</html>\n";
        assert_eq!(convert_with(PAGE, "<spine/>", &[("p.xhtml", source)]).unwrap(), expected);
    }

    #[test]
    fn documents_come_in_the_order_of_the_manifest() {
        let items = format!(r#"<item id="q" href="q%20%C3%BC" media-type="application/xhtml+xml"/>{PAGE}"#);
        let spine = r#"<spine><itemref idref="p"/><itemref idref="q" linear="no"/></spine>"#;
        let html = convert_with(&items, spine, &[("p.xhtml", "<p>p</p>"), ("q ü", "<p>q</p>")]).unwrap();
        assert_eq!(bodies(&html), ["<p>q</p>", "<p>p</p>"]);
    }

    #[test]
    fn text_before_the_first_element_is_left_out() {
        for (source, expected) in [
            ("text only", "<body></body>"),
            ("a<!--c-->b<p>d</p>", "<body><!--c-->b<p>d</p></body>"),
            ("<html><head><title>t</title></head></html>", "<body></body>"),
        ] {
            let html = convert_with(PAGE, "<spine/>", &[("p.xhtml", source)]).unwrap();
            assert!(html.contains(expected), "{source}: {html}");
        }
    }

    #[test]
    fn a_cover_page_is_replaced() {
        let items = r#"<item href="c" media-type="application/xhtml+xml" properties="svg cover"/>"#;
        let html = convert_with(items, "<spine/>", &[("c", "")]).unwrap();
        assert!(html.contains("<title>Cover</title>"));
        assert_eq!(bodies(&html), [r#"<img alt="Cover" src=""/>"#]);
    }

    #[test]
    fn pictures_are_found_by_their_href() {
        let items = format!(r#"{PAGE}{PICTURE}<item href="a%20b.png" media-type="image/jpg"/>"#);
        let find = |source: &str| {
            let page = format!(r#"<img src="{source}"/>"#);
            body(&items, &[("p.xhtml", &page), ("i.png", "abc"), ("a b.png", "")])
        };
        let found = r#"<img src="data:image/png;base64,YWJj"/>"#;
        for source in ["i.png", "../i.png", "../../i.png", ".../i.png"] {
            assert_eq!(find(source) == found, source != ".../i.png", "{source}");
        }
        for source in ["./i.png", "/i.png", "x/../i.png", "a%20b.png", "I.png"] {
            assert_eq!(find(source), format!(r#"<img src="{source}"/>"#));
        }
        assert_eq!(find("a b.png"), r#"<img src="data:image/jpeg;base64,"/>"#);
        let svg = r#"<svg><image xlink:href="../i.png"/><image href="i.png"/></svg>"#;
        assert_eq!(
            body(&items, &[("p.xhtml", svg), ("i.png", "abc"), ("a b.png", "")]).replace("  ", ""),
            r#"<svg><image xlink:href="data:image/png;base64,YWJj"/><image href="i.png"/></svg>"#
        );
    }

    #[test]
    fn the_last_picture_of_a_name_counts() {
        let items = format!(r#"{PAGE}{PICTURE}<item href="i.png" media-type="image/svg+xml"/>"#);
        let html = body(&items, &[("p.xhtml", r#"<img src="i.png">"#), ("i.png", "abc")]);
        assert_eq!(html, r#"<img src="data:image/svg+xml;base64,YWJj"/>"#);
    }

    #[test]
    fn roles() {
        let cases = [
            (Some(XHTML_TYPE), "cover nav", "a", Role::Navigation),
            (Some(XHTML_TYPE), "svg cover", "a", Role::Cover),
            (Some(XHTML_TYPE), "covers", "a.css", Role::Document),
            (Some("APPLICATION/XHTML+XML"), "", "a", Role::Other),
            (Some("image/jpg"), "", "a", Role::Picture("image/jpeg")),
            (Some("image/png"), "cover-image", "a.png", Role::Other),
            (Some("image/gif"), "cover-image", "a.gif", Role::Picture("image/gif")),
            (Some("x/y"), "", "d/.a.PNG", Role::Picture("x/y")),
            (None, "", "a.tif", Role::Picture("None")),
            (Some(""), "", "a.TIF", Role::Picture("image/tiff")),
            (Some(""), "", "a.svg", Role::Other),
            (None, "", "a.png/..png", Role::Other),
            (Some(NCX_TYPE), "", "a.png", Role::Other),
            (Some(NCX_TYPE), "", "a.css", Role::StyleSheet),
            (Some(SMIL_TYPE), "", "a.css", Role::Other),
            (Some("text/css"), "", "a.CSS", Role::StyleSheet),
            (Some("text/css"), "", "d/.css", Role::Other),
        ];
        for (media_type, properties, name, expected) in cases {
            assert_eq!(role(media_type, properties, name), expected, "{media_type:?} {properties} {name}");
        }
    }

    #[test]
    fn the_container_names_the_package() {
        let package = package("", "<spine/>");
        let convert =
            |container: &str| to_html(&Book::new(&[("META-INF/container.xml", container), ("o/p.opf", &package)]).0);
        let good = rootfile("x/.././o/p.opf");
        let pdf = r#"<rootfile full-path="b.pdf" media-type="application/pdf"/>"#;
        assert_eq!(convert(&container(&format!("{}{good}{pdf}", rootfile("no.opf")))).unwrap(), "");
        assert!(convert(&container(&format!("{good}{}", rootfile("no.opf")))).is_err());
        let nameless = format!(r#"<rootfile media-type="{PACKAGE_TYPE}"/>{good}"#);
        assert!(convert(&container(&nameless)).is_err());
        assert!(convert(&container(pdf)).is_err());
        assert!(convert("").is_err());
        assert!(to_html(&Book::new(&[("o/p.opf", &package)]).0).is_err());
    }

    #[test]
    fn packages_with_parts_missing_are_refused() {
        let convert = |package: &str| {
            let container = container(&rootfile("p.opf"));
            to_html(&Book::new(&[("META-INF/container.xml", &container), ("p.opf", package)]).0)
        };
        let whole = package("", "<spine/>");
        assert!(convert(&whole).is_ok());
        for part in ["<spine/>", "<manifest></manifest>", &format!(r#"<metadata xmlns:dc="{DUBLIN_CORE}"/>"#)] {
            assert!(whole.contains(part));
            assert!(convert(&whole.replace(part, "")).is_err(), "{part}");
        }
        assert!(convert(&whole.replace(&format!(r#" xmlns:dc="{DUBLIN_CORE}""#), "")).is_err());
        let child = format!(r#"<metadata><title xmlns="{DUBLIN_CORE}"/></metadata>"#);
        assert!(convert(&whole.replace(&format!(r#"<metadata xmlns:dc="{DUBLIN_CORE}"/>"#), &child)).is_ok());
        assert!(convert("not XML").is_err());
    }

    #[test]
    fn broken_resources_are_refused() {
        assert!(convert_with("<item/>", "<spine/>", &[]).is_err());
        assert!(convert_with(PAGE, "<spine/>", &[]).is_err());
        assert!(convert_with(PAGE, "<spine/>", &[("p.xhtml", " <!-- nothing --> ")]).is_err());
        let outside = r#"<item href="../../../../etc/passwd"/>"#;
        assert!(convert_with(outside, "<spine/>", &[]).is_err());
        let font = r#"<item href="f.otf" media-type="font/otf"/>"#;
        assert!(convert_with(font, "<spine/>", &[]).is_err());
        assert!(convert_with(font, "<spine/>", &[("f.otf", "OTTO")]).is_ok());
    }

    #[test]
    fn files_that_are_no_archives_are_refused() {
        let book = Book::new(&[]);
        std::fs::write(&book.0, "PK\x03\x04 and no more").unwrap();
        assert!(to_html(&book.0).is_err());
        assert!(to_html(Path::new("/nonexistent.epub")).is_err());
    }

    #[test]
    fn tables_of_contents_of_the_spine() {
        let label = "<navLabel><text>a</text></navLabel>";
        assert!(
            with_toc(&format!("<navMap><navPoint>{label}<navPoint>{label}</navPoint></navPoint></navMap>")).is_ok()
        );
        assert!(with_toc("<navMap><navPoint><navLabel><!--c--></navLabel></navPoint><navPoint/></navMap>").is_ok());
        assert!(
            with_toc(&format!("<navMap><navPoint>{label}<navPoint><navLabel/></navPoint></navPoint></navMap>"))
                .is_err()
        );
        assert!(with_toc(&format!("<navMap><navPoint>{label}<navLabel>a</navLabel></navPoint></navMap>")).is_err());
        assert!(with_toc("<navMap><navLabel/></navMap>").is_err());
        assert!(with_toc("").is_err());
        let page = [("p.xhtml", "<p>x</p>")];
        assert!(convert_with(PAGE, r#"<spine toc="no"/>"#, &page).is_err());
        assert!(convert_with(PAGE, r#"<spine toc=""/>"#, &page).is_ok());
    }

    #[test]
    fn a_cover_as_table_of_contents_is_the_file_with_that_name() {
        let items = r#"<item id="c" href="c" media-type="application/xhtml+xml" properties="cover"/>"#;
        let ncx = format!(r#"<ncx xmlns="{NCX}"><navMap/></ncx>"#);
        let spine = r#"<spine toc="cover"/>"#;
        assert!(convert_with(items, spine, &[("c", &ncx)]).is_err());
        assert!(convert_with(items, spine, &[("c", ""), ("cover.xhtml", &ncx)]).is_ok());
        assert!(convert_with(items, r#"<spine toc="c"/>"#, &[("c", &ncx), ("cover.xhtml", &ncx)]).is_err());
    }

    #[test]
    fn navigation_documents() {
        let toc = |list: &str| with_navigation(&format!(r#"<nav epub:type="toc">{list}</nav>"#));
        assert!(toc(r#"<ol><li><a href="p">p</a><ol><li><span>q</span></li></ol></li></ol>"#).is_ok());
        assert!(toc("<ol><li><span>p</span><ol><li><a>q</a></li></ol></li></ol>").is_err());
        assert!(toc("<div><ol></ol></div>").is_err());
        assert!(with_navigation(r#"<nav epub:type="landmarks"><ol></ol></nav>"#).is_err());
        let pages = |list: &str| toc(&format!(r#"<ol></ol></nav><nav epub:type="page-list">{list}"#));
        assert!(pages("<ol></ol>").is_ok());
        assert!(pages("<p>1</p>").is_err());
        assert!(pages("<ol><li><a>1</a></li></ol>").is_err());
        assert!(with_navigation("").is_err());
    }

    #[test]
    fn the_toc_of_the_spine_goes_before_the_navigation_document() {
        let ncx = format!(r#"<ncx xmlns="{NCX}"><navMap/></ncx>"#);
        let convert = |body: &str| {
            let files = [("v.xhtml", body), ("toc.ncx", ncx.as_str())];
            convert_with(&format!("{NAVIGATION}{TOC}"), r#"<spine toc="n"/>"#, &files)
        };
        assert!(convert(r#"<nav epub:type="toc"></nav>"#).is_ok());
        assert!(convert(r#"<nav epub:type="page-list"></nav>"#).is_err());
    }

    #[test]
    fn percent_signs_stay_in_the_path_of_the_navigation_document() {
        let items = NAVIGATION.replace("v.xhtml", "v%20x");
        let page = r#"<nav epub:type="toc"><ol></ol></nav>"#;
        assert!(convert_with(&items, "<spine/>", &[("v%20x", page)]).is_ok());
        assert!(convert_with(&items, "<spine/>", &[("v x", page)]).is_err());
    }

    /// Converts with a limit for the bytes read and written.
    fn limited(items: &str, page: &str, picture: &str, max_bytes: usize) -> Result<String> {
        let (container, package) = (container(&rootfile("p.opf")), package(items, "<spine/>"));
        let book = Book::new(&[
            ("META-INF/container.xml", container.as_str()),
            ("p.opf", &package),
            ("p.xhtml", page),
            ("i.png", picture),
        ]);
        convert(&mut Archive::open(&book.0)?, max_bytes)
    }

    #[test]
    fn small_books_cannot_grow_without_limit() {
        let picture = "x".repeat(3000);
        let items = format!("{PAGE}{PICTURE}");
        assert!(limited(&items, r#"<img src="i.png">"#, &picture, 10_000).is_ok());
        assert_eq!(limited(&items, &r#"<img src="i.png">"#.repeat(20), &picture, 10_000).unwrap_err(), TOO_LONG);
        assert!(limited(&PICTURE.repeat(20), "", &picture, 10_000).unwrap_err().contains("too large"));
        assert_eq!(limited(&PAGE.repeat(100), "<p>x</p>", "", 10_000).unwrap_err(), TOO_LONG);
    }

    #[test]
    fn nested_tables_of_contents() {
        let depth = 1000;
        let ncx = format!("<navMap>{}{}</navMap>", "<navPoint>".repeat(depth), "</navPoint>".repeat(depth));
        assert!(with_toc(&ncx).is_ok());
    }
}
