//! Surya OCR 0.24.1 as Marker uses it. The vision-language model runs in vLLM,
//! `llama-server` or `mlx_vlm.server`; this crate starts that server or finds
//! a running one, sends it page images, and turns its answers into blocks.

mod backend;
mod blank;
mod client;
mod compact;
pub mod http;
pub mod hub;
mod merged_cells;
mod parsers;
mod prompts;
mod read;
mod server;
mod settings;

pub use backend::Manager;
pub use blank::is_blank_region;
pub use client::{Answer, Prompt, Request, encode_png, scale_to_fit};
pub use compact::decode;
pub use merged_cells::convert_merged_cells;
pub use parsers::{FullPageBlock, clean_block_html, parse_full_page_html, parse_layout, sanitize_ocr_html};
pub use read::{BlockResult, Layout, LayoutBox, PageResult, layout, read};
pub use server::{SpawnError, shut_down};
pub use settings::Settings;

pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T> = std::result::Result<T, Error>;

const LOGGER: pyext::log::Logger = pyext::log::Logger("surya");

/// A regular expression, compiled once.
macro_rules! regex {
    ($pattern:expr) => {{
        static RE: std::sync::LazyLock<regex::Regex> =
            std::sync::LazyLock::new(|| regex::Regex::new($pattern).expect("a valid pattern"));
        &*RE
    }};
}
pub(crate) use regex;

/// A box of four corners: top left, top right, bottom right, bottom left.
pub type Polygon = [[f64; 2]; 4];

/// Whether the text ends in a sequence that repeats too often: the usual way
/// for a model's output to go wrong.
pub fn has_repeat_loop(text: &str) -> bool {
    let text: Vec<char> = text.chars().collect();
    ends_in_loop(&text)
}

fn ends_in_loop(text: &[char]) -> bool {
    const WINDOW: usize = 500;
    (1..=WINDOW / 2).take_while(|_| !text.is_empty()).any(|length| {
        // Python's slice stops at the start of a short text.
        let tail = &text[text.len().saturating_sub(length)..];
        let allowed = (4.0 * (1.0 + 3.0 / length as f64)) as usize;
        let repeats = text.rchunks(length).take_while(|chunk| *chunk == tail && chunk.len() == length).count();
        repeats > allowed
    })
}
