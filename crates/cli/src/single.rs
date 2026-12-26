//! `marker_single`: converts one file.

use std::path::Path;
use std::rc::Rc;
use std::time::Instant;

use marker::ocr::Models;
use marker::{Result, log, output};

use crate::click::UsageError;
use crate::config::{Values, base_name, converter, output_folder, text};

pub fn run(file: Option<String>, mut values: Values) -> Result<()> {
    if crate::skill(&values)? {
        return Ok(());
    }
    for name in ["skill", "install_skill"] {
        values.shift_remove(name);
    }
    let to_stdout = values.shift_remove("stdout").is_some_and(|v| v == true);
    let file = file.filter(|f| !f.is_empty()).ok_or_else(|| UsageError::plain("Missing argument 'FPATH'."))?;
    let path = Path::new(&file);
    if !path.is_file() {
        return Err(UsageError::plain(format!("Invalid value for 'FPATH': File not found: {file}")).into());
    }
    let start = Instant::now();
    let models = Rc::new(Models::new(None)?);
    let rendered = converter(&values, models, |_| {})?.convert(path)?;
    if to_stdout {
        let end = if rendered.text.ends_with('\n') { "" } else { "\n" };
        crate::print(&(rendered.text + end));
        return Ok(());
    }
    let folder = output_folder(&values, path, None)?;
    output::save(&rendered, &folder, &base_name(path))?;
    let format = text(&values, "output_format").unwrap_or("markdown");
    log::info(&format!("Saved {format} to {}", folder.display()));
    log::info(&format!("Total time: {:.2}s", crate::seconds(start)));
    Ok(())
}
