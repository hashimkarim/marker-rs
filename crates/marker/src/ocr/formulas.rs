//! Not in Marker: the models that read formulas for `--read_formulas`.

use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use formulas::Formulas;
use imgops::Gray;
use indra::Formula;
use surya::hub::{cache_dir, download_checked};

use crate::{Result, log};

/// A file of a repository at a revision, and its SHA-256.
struct File {
    repo: &'static str,
    revision: &'static str,
    path: &'static str,
    sha256: &'static str,
}

const LAYOUT: File = File {
    repo: "PaddlePaddle/PP-DocLayoutV4_onnx",
    revision: "beb3488e0d7f3a3610d5dc9c2277de8fbdf40d1c",
    path: "inference.onnx",
    sha256: "47e158c877ba082674a00463e01a52aa84917f3ba5a2c77731688c85eb4b6e75",
};
const GRAPHS: File = File {
    repo: "opendatalab/MinerU-4.5_models_onnx",
    revision: "c1c1ce8617bb98df6bf67a2b3ee09bed8bfa16dc",
    path: "MFR/pp_formulanet_plus_m_lite/graphs.zip",
    sha256: "531ad1c92aaa1fa84f7f0f30f5344bed5b085e021354a3fd73241b350162857d",
};
const WEIGHTS: File = File {
    path: "MFR/pp_formulanet_plus_m_lite/weights.data",
    sha256: "1a06e1d27c810ffece90908b51af070c5ee066280cc970939d62a7c00a3893dd",
    ..GRAPHS
};

fn folder(file: &File) -> PathBuf {
    cache_dir().join("marker_formulas").join(file.revision)
}

impl File {
    fn get(&self) -> Result<PathBuf> {
        download_checked(self.repo, self.revision, self.path, &folder(self), self.sha256)
    }
}

/// The folders of the two models, which are downloaded if they are not there.
pub fn folders() -> Result<[PathBuf; 2]> {
    LAYOUT.get()?;
    let reader = folder(&GRAPHS).join("reader");
    if !reader.is_dir() {
        fs::create_dir_all(folder(&GRAPHS))?;
        // One process does it while the others wait: unpacking takes 2.5 GB.
        let lock = fs::File::create(folder(&GRAPHS).join("lock"))?;
        lock.lock()?;
        if !reader.is_dir() {
            log::info("Preparing the models that read formulas, once");
            let (graphs, weights) = (GRAPHS.get()?, WEIGHTS.get()?);
            let packed = weights.parent().unwrap_or(&weights);
            zip::ZipArchive::new(fs::File::open(graphs)?)?.extract(packed)?;
            let part = tempfile::tempdir_in(folder(&GRAPHS))?;
            ::formulas::unpack(packed, part.path())?;
            fs::rename(part.keep(), &reader)?;
            fs::remove_dir_all(folder(&GRAPHS).join("MFR")).ok();
        }
    }
    Ok([folder(&LAYOUT), reader])
}

/// The models, loaded for the first page with formulas. One page at a time uses
/// them: a copy for each would take several times the memory of what else reads
/// a page.
#[derive(Default)]
pub struct Reader {
    folders: OnceLock<[PathBuf; 2]>,
    models: Mutex<Option<Formulas>>,
    failure: Mutex<Option<String>>,
}

impl Reader {
    /// Downloads the models if they are not there.
    pub fn prepare(&self) -> Result<()> {
        if self.folders.get().is_none() {
            self.folders.set(folders()?).ok();
        }
        Ok(())
    }

    /// The formulas of a page. Indra leaves a page empty when something fails,
    /// so a failure is kept for [`Reader::check`].
    pub fn of_page(&self, page: &Gray) -> Vec<Formula> {
        let mut models = lock(&self.models);
        let read = |models: &mut Option<Formulas>| {
            if models.is_none() {
                let [layout, reader] = self.folders.get().ok_or("the models are not prepared")?;
                *models = Some(Formulas::load(layout, reader)?);
            }
            models.as_ref().map_or(Ok(Vec::new()), |m| m.of_page(page))
        };
        read(&mut models).unwrap_or_else(|e: indra::Error| {
            *lock(&self.failure) = Some(e.to_string());
            Vec::new()
        })
    }

    /// An error if formulas could not be read since the last call.
    pub fn check(&self) -> Result<()> {
        lock(&self.failure).take().map_or(Ok(()), |e| Err(format!("could not read the formulas: {e}").into()))
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
