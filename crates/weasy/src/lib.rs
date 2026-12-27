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

/// Whether there is memory for `count` parts of `size` bytes, where a number in
/// the page says how many there are. If not, the page fails.
pub(crate) fn fits(count: usize, size: usize) -> bool {
    cores::memory::check(count.saturating_mul(size)).map_err(|e| fail(&e)).is_ok()
}

/// `text.repeat(count)`, if there is memory for it.
pub(crate) fn repeated(text: &str, count: usize) -> String {
    if fits(count, text.len()) { text.repeat(count) } else { String::new() }
}

/// The first error since the last call.
/// Whether there is an error already.
pub(crate) fn has_failed() -> bool {
    FAILURE.with_borrow(Option::is_some)
}

pub fn take_failure() -> Option<String> {
    FAILURE.take()
}
