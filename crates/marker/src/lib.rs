//! Marker 2.2.1: converts documents to Markdown, JSON, HTML and chunks.

pub mod config;
pub mod providers;
pub mod renderers;
pub mod schema;
pub mod util;

pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T> = std::result::Result<T, Error>;
