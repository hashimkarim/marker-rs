//! Books. The module that was here followed EbookLib, which is under the
//! AGPL-3.0, so it is left out of the published history. A later commit brings
//! one that was written from a description (docs/epub-behaviour.md).

use std::path::Path;

use crate::Result;

pub fn to_html(_: &Path) -> Result<String> {
    Err("this version cannot read EPUB files".into())
}
