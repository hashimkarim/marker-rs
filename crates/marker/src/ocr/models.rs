//! Finds the released models, or downloads them.

use std::env::var_os;
use std::fs;
use std::path::{Path, PathBuf};

use crate::Result;

const REPO: &str = "datalab-to/indra-ocr";
const REVISION: &str = "v1.2.0";
const NEEDED: [&str; 8] = [
    "det.onnx",
    "rec.onnx",
    "meta.json",
    "mathcls.onnx",
    "math_enc.onnx",
    "math_dec_init.onnx",
    "math_dec_step_kv.onnx",
    "math_meta.json",
];
const OTHERS: [&str; 22] = [
    "rec_cjk.onnx",
    "rec_rtl.onnx",
    "rec_world.onnx",
    "rec_hw.onnx",
    "hw.onnx",
    "order.onnx",
    "orient.onnx",
    "rotcls.onnx",
    "script.onnx",
    "tsr_rel.onnx",
    "tsr_split.onnx",
    "tsr_refine.onnx",
    "table_verify.json",
    "math_span.onnx",
    "math_span.json",
    "lm.npz",
    "lm_cjk.npz",
    "lm_world.npz",
    "math_accept.json",
    "math_gate.json",
    "math_span_img.onnx",
    "math_span_img.json",
];

fn home() -> PathBuf {
    var_os("HOME").map_or_else(PathBuf::new, PathBuf::from)
}

/// `$XDG_CACHE_HOME`, or `~/.cache`.
pub fn cache_dir() -> PathBuf {
    var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()).map_or_else(|| home().join(".cache"), PathBuf::from)
}

/// The folder that the Hugging Face client keeps its downloads in.
fn hub_cache() -> PathBuf {
    let root = || var_os("HF_HOME").map_or_else(|| cache_dir().join("huggingface"), PathBuf::from);
    var_os("HF_HUB_CACHE").map_or_else(|| root().join("hub"), PathBuf::from)
}

/// A repository's folder in the Hugging Face cache, if it is there.
pub fn cached_snapshot(repo: &str, revision: &str) -> Option<PathBuf> {
    let repo = hub_cache().join(format!("models--{}", repo.replace('/', "--")));
    let commit = fs::read_to_string(repo.join("refs").join(revision)).ok()?;
    Some(repo.join("snapshots").join(commit.trim())).filter(|p| p.is_dir())
}

/// Indra's model folder: the given one, `$INDRA_OCR_MODEL_DIR`, the Hugging
/// Face cache, or a new download.
pub fn indra_dir(given: Option<&Path>) -> Result<PathBuf> {
    let missing = |dir: &Path| NEEDED.iter().copied().filter(|f| !dir.join(f).exists()).collect::<Vec<_>>().join(", ");
    let set = given.map(Path::to_owned).or_else(|| var_os("INDRA_OCR_MODEL_DIR").map(PathBuf::from));
    if let Some(dir) = set {
        let missing = missing(&dir);
        if missing.is_empty() {
            return Ok(dir);
        }
        return Err(format!("the model folder {} lacks {missing}", dir.display()).into());
    }
    if let Some(dir) = cached_snapshot(REPO, REVISION).filter(|d| missing(d).is_empty()) {
        return Ok(dir);
    }
    let dir = cache_dir().join("indra_ocr").join(REVISION);
    for file in NEEDED.iter().chain(&OTHERS) {
        download(REPO, REVISION, file, &dir)?;
    }
    Ok(dir)
}

/// Downloads a file of a Hugging Face repository unless it is there.
pub fn download(repo: &str, revision: &str, file: &str, dir: &Path) -> Result<PathBuf> {
    let to = dir.join(file);
    if to.metadata().is_ok_and(|m| m.len() > 0) {
        return Ok(to);
    }
    fs::create_dir_all(dir)?;
    let mut request = ureq::get(format!("https://huggingface.co/{repo}/resolve/{revision}/{file}"));
    if let Some(token) = ["HF_TOKEN", "HUGGING_FACE_HUB_TOKEN"].iter().find_map(|k| std::env::var(k).ok()) {
        request = request.header("Authorization", format!("Bearer {token}"));
    }
    let failed = |e: ureq::Error| format!("could not download {file} of {repo} from Hugging Face: {e}");
    let mut body = request.call().map_err(failed)?.into_body();
    // Under another name first, so that a broken download is not taken for the file.
    let part = dir.join(format!(".{file}.{}.tmp", std::process::id()));
    std::io::copy(&mut body.as_reader(), &mut fs::File::create(&part)?)?;
    fs::rename(&part, &to)?;
    Ok(to)
}
