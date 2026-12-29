//! Copies of the library on Windows and macOS, which cannot load one from
//! memory. Windows cannot even delete one that is loaded.
//!
//! They are in a folder of this process and are used again once their thread
//! has unloaded them: both systems examine each new file before they load it,
//! which takes longer than reading a page. The folder goes when the process
//! ends, or, if that failed, when another one needs its own.

use std::io::Result;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

const PREFIX: &str = "marker-rs-pdfium-";

struct Copies {
    folder: PathBuf,
    count: usize,
    /// Those that are not loaded.
    spare: Vec<PathBuf>,
}

static COPIES: Mutex<Option<Copies>> = Mutex::new(None);

fn is_running(process: u32) -> bool {
    #[cfg(windows)]
    return cores::memory::used_by(process).is_some();
    // SAFETY: no signal is sent, only the process looked for.
    #[cfg(not(windows))]
    return unsafe { libc::kill(process as libc::pid_t, 0) } == 0
        || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
}

/// Deletes the folders of processes that have ended.
fn sweep() -> Result<()> {
    for entry in std::fs::read_dir(std::env::temp_dir())?.flatten() {
        let name = entry.file_name();
        let owner = name.to_str().and_then(|n| n.strip_prefix(PREFIX)?.split('-').next()?.parse().ok());
        if owner.is_some_and(|id| !is_running(id)) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
    Ok(())
}

extern "C" fn remove() {
    if let Some(copies) = COPIES.lock().unwrap_or_else(PoisonError::into_inner).take() {
        let _ = std::fs::remove_dir_all(copies.folder);
    }
}

/// A copy that nothing else has loaded. It is free again when this is dropped.
pub struct Copy(PathBuf);

impl Copy {
    pub fn of(library: &Path) -> Result<Copy> {
        let mut copies = COPIES.lock().unwrap_or_else(PoisonError::into_inner);
        if copies.is_none() {
            let _ = sweep();
            let prefix = format!("{PREFIX}{}-", std::process::id());
            let folder = tempfile::Builder::new().prefix(&prefix).tempdir()?.keep();
            // SAFETY: the handler only uses what lives until the end.
            unsafe { libc::atexit(remove) };
            *copies = Some(Copies { folder, count: 0, spare: Vec::new() });
        }
        let copies = copies.as_mut().expect("just made");
        if let Some(path) = copies.spare.pop() {
            return Ok(Copy(path));
        }
        copies.count += 1;
        let path = copies.folder.join(format!("{}-{}", copies.count, crate::library_name()));
        std::fs::copy(library, &path)?;
        Ok(Copy(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        if let Some(copies) = &mut *COPIES.lock().unwrap_or_else(PoisonError::into_inner) {
            copies.spare.push(std::mem::take(&mut self.0));
        }
    }
}
