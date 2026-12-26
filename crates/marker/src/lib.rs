//! Marker 2.2.1: converts documents to Markdown, JSON, HTML and chunks.

pub mod builders;
pub mod config;
pub mod converter;
pub mod font;
pub mod log;
pub mod ocr;
pub mod output;
pub mod processors;
pub mod providers;
pub mod pyjson;
pub mod renderers;
pub mod schema;
pub mod services;
pub mod table_recon;
pub mod util;

pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T> = std::result::Result<T, Error>;
