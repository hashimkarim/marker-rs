//! Files that become web pages, and then a PDF.

use std::path::Path;
use std::sync::{Mutex, PoisonError};

use pictures::Kind;
use tempfile::TempPath;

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

/// Deeply nested pages need a lot of stack. Only what is used takes memory.
const STACK_SIZE: usize = 1 << 30;

/// Converts a file that is no PDF and no image into a PDF.
pub(super) fn to_pdf(path: &Path, format: Format) -> Result<TempPath> {
    // Pango's font caches are only safe with one conversion at a time.
    static LOCK: Mutex<()> = Mutex::new(());
    let _guard = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let convert = || -> std::result::Result<Vec<u8>, String> {
        let page = WebPage::convert(path, format).map_err(|error| error.to_string())?;
        let styles: Vec<&str> = page.styles.iter().map(String::as_str).collect();
        weasy::Document::open(&page.html, page.base_url.as_deref(), &styles)?.to_pdf()
    };
    let data = std::thread::scope(|scope| {
        let thread = std::thread::Builder::new().stack_size(STACK_SIZE).spawn_scoped(scope, convert)?;
        thread.join().unwrap_or_else(|_| Err("the conversion crashed".to_owned())).map_err(crate::Error::from)
    })?;
    let file = tempfile::Builder::new().suffix(".pdf").tempfile()?;
    std::fs::write(file.path(), data)?;
    Ok(file.into_temp_path())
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
