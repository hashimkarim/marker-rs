//! ZIP archives, with the errors of Python's `zipfile`.

use std::io::{Cursor, Read};
use std::path::Path;

use zip::ZipArchive;
use zip::result::ZipError;

use crate::Result;

const MAX_BYTES: u64 = 500 << 20;
const MAX_ENTRIES: usize = 10_000;

pub const NOT_A_ZIP: &str = "File is not a zip file";

pub struct Archive {
    zip: ZipArchive<Cursor<Vec<u8>>>,
    pub path: String,
}

impl Archive {
    /// Opens an archive that is not too large.
    pub fn open(path: &Path) -> Result<Archive> {
        let data = std::fs::read(path).map_err(|e| e.to_string())?;
        let zip = ZipArchive::new(Cursor::new(data)).map_err(|_| NOT_A_ZIP)?;
        let mut archive = Archive { zip, path: path.to_string_lossy().into_owned() };
        archive.check_size()?;
        Ok(archive)
    }

    /// Refuses archives that would unpack to too much.
    fn check_size(&mut self) -> Result<()> {
        let entries = self.zip.len();
        if entries > MAX_ENTRIES {
            return Err(format!("Archive contains too many entries ({entries} > {MAX_ENTRIES})"));
        }
        let mut total = 0;
        for i in 0..entries {
            total += self.zip.by_index_raw(i).map_err(|e| e.to_string())?.size();
        }
        if total > MAX_BYTES {
            return Err(format!("Archive uncompressed size ({total} bytes) exceeds limit ({MAX_BYTES} bytes)"));
        }
        Ok(())
    }

    pub fn contains(&self, name: &str) -> bool {
        self.zip.index_for_name(name).is_some()
    }

    pub fn read(&mut self, name: &str) -> Result<Vec<u8>> {
        let mut entry = self.zip.by_name(name).map_err(|e| match e {
            ZipError::FileNotFound => {
                pyext::str_repr(&format!("There is no item named {} in the archive", pyext::str_repr(name)))
            }
            other => other.to_string(),
        })?;
        // Not more than the archive says, whose sum was checked when it was
        // opened, and only if that is all of the file: like `zipfile`.
        let (size, wanted) = (entry.size(), entry.crc32());
        let wrong = || format!("Bad CRC-32 for file {}", pyext::str_repr(name));
        let mut out = Vec::new();
        entry.by_ref().take(size).read_to_end(&mut out).map_err(|_| wrong())?;
        if crc32fast::hash(&out) != wanted {
            return Err(wrong());
        }
        Ok(out)
    }
}

/// `posixpath.normpath`.
pub fn normalize(path: &str) -> String {
    let slashes = path.len() - path.trim_start_matches('/').len();
    let start = match slashes {
        0 => "",
        2 => "//",
        _ => "/",
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." if start.is_empty() && parts.last().is_none_or(|p| *p == "..") => parts.push(part),
            ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    let joined = format!("{start}{}", parts.join("/"));
    if joined.is_empty() { ".".to_string() } else { joined }
}

/// `posixpath.join`.
pub fn join(folder: &str, name: &str) -> String {
    if name.starts_with('/') || folder.is_empty() {
        name.to_string()
    } else if folder.ends_with('/') {
        format!("{folder}{name}")
    } else {
        format!("{folder}/{name}")
    }
}

/// `posixpath.split`.
pub fn split(path: &str) -> (&str, &str) {
    let at = path.rfind('/').map_or(0, |i| i + 1);
    let (head, tail) = path.split_at(at);
    let trimmed = head.trim_end_matches('/');
    (if trimmed.is_empty() { head } else { trimmed }, tail)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths() {
        assert_eq!(normalize("a/./b/../../../c"), "../c");
        assert_eq!(normalize("/a/../.."), "/");
        assert_eq!(join("a", "/b"), "/b");
        assert_eq!(split("a/b/c"), ("a/b", "c"));
        assert_eq!(split("c"), ("", "c"));
    }
}
