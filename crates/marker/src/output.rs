//! Writes converted documents to files.

use std::io::Result;
use std::path::Path;

use imgops::encode_jpeg;

use crate::pyjson;
use crate::renderers::Rendered;

/// Whether a folder already has the output of a document.
pub fn exists(folder: &Path, name: &str) -> bool {
    ["md", "html", "json"].iter().any(|ext| folder.join(format!("{name}.{ext}")).exists())
}

/// Writes the text, the metadata and the pictures.
pub fn save(rendered: &Rendered, folder: &Path, name: &str) -> Result<()> {
    std::fs::write(folder.join(format!("{name}.{}", rendered.format.extension())), &rendered.text)?;
    std::fs::write(folder.join(format!("{name}_meta.json")), pyjson::dumps(&rendered.metadata, Some(2)))?;
    for (file, image) in &rendered.images {
        std::fs::write(folder.join(file), encode_jpeg(image))?;
    }
    Ok(())
}
