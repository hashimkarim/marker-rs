//! Files that become web pages, and then a PDF.

use std::path::Path;

use pictures::Kind;

use super::Format;
use crate::Result;

/// What Marker adds to all pages. It names a font that WeasyPrint does not
/// get, so that the text has the default sans-serif font.
const FONT_CSS: &str = r#"
body {
    font-family: GoNotoCurrent-Regular, sans-serif;
    font-variant-ligatures: none;
    font-feature-settings: "liga" 0;
    text-rendering: optimizeLegibility;
}
"#;

const TABLE_CSS: &str = "
table {
    width: 100%;
    border-collapse: collapse;
    break-inside: auto;
    font-size: 10pt;
}

tr {
    break-inside: avoid;
    page-break-inside: avoid;
}

td {
    border: 0.75pt solid #000;
    padding: 6pt;
}
";

const TEXT_CSS: &str = "
@page {
    size: A4;
    margin: 2cm;
}

img {
    max-width: 100%;
    max-height: 25cm;
    object-fit: contain;
    margin: 12pt auto;
}

div, p {
    max-width: 100%;
    word-break: break-word;
    font-size: 10pt;
}
";

const SHEET_CSS: &str = "
@page {
    size: A4 landscape;
    margin: 1.5cm;
}
";

const SLIDE_CSS: &str = "
img {
    max-width: 100%;
    height: auto;
    object-fit: contain;
}
";

/// What Marker says when it cannot convert a file.
pub(super) fn failure(path: &Path, format: Format, error: &dyn std::fmt::Display) -> String {
    if format == Format::Known(Kind::Pptx) {
        format!("Error converting PPTX to PDF: {error}")
    } else {
        format!("Failed to convert {} to PDF: {error}", path.display())
    }
}

/// A page with the styles that Marker adds to it.
pub struct WebPage {
    pub html: String,
    pub base_url: Option<String>,
    pub styles: Vec<String>,
}

impl WebPage {
    /// Reads a file of any format that is no PDF and no image.
    pub fn read(path: &Path) -> Result<WebPage> {
        let format = super::format(path)?;
        WebPage::convert(path, format).map_err(|e| failure(path, format, &*e).into())
    }

    pub(super) fn convert(path: &Path, format: Format) -> Result<WebPage> {
        let (html, styles) = match format {
            Format::Known(Kind::Docx) => (office::docx(path)?, [TEXT_CSS, TABLE_CSS].concat()),
            Format::Known(Kind::Epub) => (office::epub(path)?, [TEXT_CSS, TABLE_CSS].concat()),
            Format::Known(Kind::Pptx) => (office::pptx(path)?, [SHEET_CSS, TABLE_CSS, SLIDE_CSS].concat()),
            Format::Known(Kind::Xlsx) => (office::xlsx(path)?, [SHEET_CSS, TABLE_CSS].concat()),
            Format::Html => {
                let text = String::from_utf8_lossy(&std::fs::read(path)?).replace("\r\n", "\n").replace('\r', "\n");
                (text, String::new())
            }
            other => return Err(format!("{other:?} files are no web pages").into()),
        };
        let is_book = format == Format::Known(Kind::Epub);
        Ok(WebPage {
            html,
            base_url: is_book.then(|| path.to_string_lossy().into_owned()),
            styles: vec![styles, FONT_CSS.to_owned()],
        })
    }
}
