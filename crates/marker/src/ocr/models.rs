//! Finds the released models, or downloads them.

use std::env::var_os;
use std::path::{Path, PathBuf};

use surya::hub::{cache_dir, cached_snapshot, download};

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
