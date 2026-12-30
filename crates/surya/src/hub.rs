//! Files of Hugging Face repositories, in the folder that Python's
//! `huggingface_hub` keeps them in, so that both can use the same copy.

use std::env::var_os;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::{LOGGER, Result};

pub fn home() -> PathBuf {
    pyext::env::home().unwrap_or_default()
}

/// `$XDG_CACHE_HOME`, or `~/.cache`.
pub fn cache_dir() -> PathBuf {
    var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()).map_or_else(|| home().join(".cache"), PathBuf::from)
}

fn repo_dir(repo: &str) -> PathBuf {
    let root = || var_os("HF_HOME").map_or_else(|| cache_dir().join("huggingface"), PathBuf::from);
    let hub = var_os("HF_HUB_CACHE").map_or_else(|| root().join("hub"), PathBuf::from);
    hub.join(format!("models--{}", repo.replace('/', "--")))
}

/// A repository's folder at a revision, if it is there.
pub fn cached_snapshot(repo: &str, revision: &str) -> Option<PathBuf> {
    let dir = repo_dir(repo);
    let commit = fs::read_to_string(dir.join("refs").join(revision)).ok()?;
    Some(dir.join("snapshots").join(commit.trim())).filter(|p| p.is_dir())
}

/// A request for a file of a repository.
fn get(
    agent: &ureq::Agent,
    repo: &str,
    revision: &str,
    file: &str,
) -> ureq::RequestBuilder<ureq::typestate::WithoutBody> {
    let host = std::env::var("HF_ENDPOINT").unwrap_or_else(|_| "https://huggingface.co".into());
    let request = agent.get(format!("{}/{repo}/resolve/{revision}/{file}", host.trim_end_matches('/')));
    match ["HF_TOKEN", "HUGGING_FACE_HUB_TOKEN"].iter().find_map(|k| std::env::var(k).ok()) {
        Some(token) => request.header("Authorization", format!("Bearer {token}")),
        None => request,
    }
}

/// Saves a file under another name first, so that a broken download is not
/// taken for the file.
fn save(body: ureq::Body, to: &Path) -> Result<()> {
    save_checked(body, to, None)
}

/// The same for a file whose SHA-256 is known: another is not kept.
fn save_checked(mut body: ureq::Body, to: &Path, sha256: Option<&str>) -> Result<()> {
    let name = to.file_name().unwrap_or_default().to_string_lossy();
    let part = to.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    std::io::copy(&mut body.as_reader(), &mut fs::File::create(&part)?)?;
    if let Some(wanted) = sha256
        && self::sha256(&part)? != wanted
    {
        fs::remove_file(&part).ok();
        return Err(format!("the download of {name} is not the file it should be").into());
    }
    fs::rename(&part, to).or_else(|e| {
        // Windows does not replace a file that another process has open, which
        // then has downloaded the same.
        fs::remove_file(&part).ok();
        if to.exists() { Ok(()) } else { Err(e) }
    })?;
    Ok(())
}

/// A file's SHA-256 in hexadecimal.
fn sha256(path: &Path) -> Result<String> {
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    let mut file = fs::File::open(path)?;
    let mut bytes = vec![0; 1 << 20];
    loop {
        match file.read(&mut bytes)? {
            0 => return Ok(hash.finish().as_ref().iter().map(|b| format!("{b:02x}")).collect()),
            n => hash.update(&bytes[..n]),
        }
    }
}

/// Downloads a file into `dir` unless it is there.
pub fn download(repo: &str, revision: &str, file: &str, dir: &Path) -> Result<PathBuf> {
    fetch(repo, revision, file, dir, None)
}

/// The same for a file whose SHA-256 is known.
pub fn download_checked(repo: &str, revision: &str, file: &str, dir: &Path, sha256: &str) -> Result<PathBuf> {
    fetch(repo, revision, file, dir, Some(sha256))
}

fn fetch(repo: &str, revision: &str, file: &str, dir: &Path, sha256: Option<&str>) -> Result<PathBuf> {
    let to = dir.join(file);
    if to.metadata().is_ok_and(|m| m.len() > 0) {
        return Ok(to);
    }
    fs::create_dir_all(to.parent().unwrap_or(dir))?;
    let failed = |e: ureq::Error| format!("could not download {file} of {repo} from Hugging Face: {e}");
    let answer = get(&ureq::agent(), repo, revision, file).call().map_err(failed)?;
    save_checked(answer.into_body(), &to, sha256)?;
    Ok(to)
}

/// `hf_hub_download`: a file of the newest version of a repository, from the
/// folder of downloads if it is there.
pub fn hub_file(repo: &str, file: &str) -> Result<PathBuf> {
    if let Some(path) = cached_snapshot(repo, "main").map(|d| d.join(file)).filter(|p| p.exists()) {
        return Ok(path);
    }
    LOGGER.info(&format!("Downloading {file} from {repo}"));
    let failed = |e: ureq::Error| format!("could not download {file} of {repo} from Hugging Face: {e}");
    // The first answer names the version; the file itself may be elsewhere.
    let config = ureq::Agent::config_builder().max_redirects(0).max_redirects_will_error(false);
    let first = get(&config.build().into(), repo, "main", file).call().map_err(failed)?;
    let header =
        |name: &str| first.headers().get(name).and_then(|v| v.to_str().ok()).map(|v| v.trim_matches('"').to_owned());
    let commit = header("x-repo-commit").ok_or("Hugging Face did not name the version of the file")?;
    let etag = header("x-linked-etag").or_else(|| header("etag")).ok_or("Hugging Face did not name the file's hash")?;
    drop(first);
    let dir = repo_dir(repo);
    let (snapshot, blob) = (dir.join("snapshots").join(&commit), dir.join("blobs").join(&etag));
    for folder in [&snapshot, &dir.join("blobs"), &dir.join("refs")] {
        fs::create_dir_all(folder)?;
    }
    if !blob.exists() {
        let answer = get(&ureq::agent(), repo, &commit, file).call().map_err(failed)?;
        save(answer.into_body(), &blob)?;
    }
    let path = snapshot.join(file);
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(Path::new("../../blobs").join(&etag), &path);
    #[cfg(not(unix))]
    let linked = fs::copy(&blob, &path).map(drop);
    linked.or_else(|e| if path.exists() { Ok(()) } else { Err(e) })?;
    fs::write(dir.join("refs/main"), commit)?;
    Ok(path)
}
