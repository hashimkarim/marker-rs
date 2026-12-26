//! HTML and CSS to PDF: the parts of WeasyPrint 63.1 that Marker uses.

pub mod boxes;
pub mod css;
pub mod dom;
mod draw;
pub mod gradient;
pub mod images;
pub mod layout;
mod matrix;
pub mod pdf;
mod svg;
pub mod text;
pub mod url;

pub use boxes::build::Document;

use std::cell::RefCell;

thread_local! {
    static FAILURE: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Notes that WeasyPrint would stop here with an error.
pub(crate) fn fail(message: &str) {
    FAILURE.with_borrow_mut(|failure| {
        failure.get_or_insert_with(|| message.to_owned());
    });
}

/// The first error since the last call.
pub fn take_failure() -> Option<String> {
    FAILURE.take()
}
