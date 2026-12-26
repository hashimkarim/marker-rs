//! The font for pictures and pages that Marker draws itself.

use std::path::PathBuf;
use std::time::Duration;

use pyext::env;

use crate::Result;

/// Where the font is; it is downloaded when it is first needed.
pub fn path() -> Result<PathBuf> {
    let setting = |name: &str| env::var(name).filter(|v| !v.is_empty());
    let name = setting("FONT_NAME").unwrap_or_else(|| "GoNotoCurrent-Regular.ttf".into());
    let cache = || {
        let own = || PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cache");
        setting("XDG_CACHE_HOME").map_or_else(own, PathBuf::from).join("datalab/marker/fonts")
    };
    let folder = || setting("FONT_DIR").map_or_else(cache, PathBuf::from).join(&name);
    let path = setting("FONT_PATH").map_or_else(folder, PathBuf::from);
    if !path.exists() {
        let source = setting("ARTIFACT_URL").unwrap_or_else(|| "https://models.datalab.to/artifacts".into());
        let agent = surya::http::agent(Duration::from_secs(15));
        let mut answer = agent.get(format!("{source}/{name}")).call()?;
        if !answer.status().is_success() {
            return Err(format!("cannot download {source}/{name}: {}", answer.status()).into());
        }
        let bytes = answer.body_mut().with_config().limit(1 << 30).read_to_vec()?;
        std::fs::create_dir_all(path.parent().unwrap_or(&path))?;
        // Under another name first, so that nobody finds half a font.
        let part = path.with_extension(format!("{}.tmp", std::process::id()));
        std::fs::write(&part, bytes)?;
        std::fs::rename(&part, &path)?;
    }
    Ok(path)
}
