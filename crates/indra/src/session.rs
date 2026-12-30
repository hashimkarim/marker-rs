//! ONNX Runtime sessions with the options the reference uses.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

use ort::environment::Environment;
use ort::ep::CPU;
use ort::session::Session as OrtSession;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::{OutputSelector, RunOptions};
use ort::value::{TensorRef, ValueType};

use crate::{Error, Result};

fn tensor<T: Copy + Default>(shape: &[i64], data: &[T]) -> Tensor<T> {
    Tensor { shape: shape.iter().map(|&d| d as usize).collect(), data: data.to_vec() }
}

/// A dense tensor on its way in or out of a model.
#[derive(Clone, Debug)]
pub struct Tensor<T> {
    pub shape: Vec<usize>,
    pub data: Vec<T>,
}

impl<T: Copy + Default> Tensor<T> {
    pub fn new(shape: &[usize], data: Vec<T>) -> Self {
        assert_eq!(shape.iter().product::<usize>(), data.len());
        Tensor { shape: shape.to_vec(), data }
    }

    pub fn zeros(shape: &[usize]) -> Self {
        Tensor { shape: shape.to_vec(), data: vec![T::default(); shape.iter().product()] }
    }

    /// The values of one entry of the first axis.
    pub fn at(&self, i: usize) -> &[T] {
        let n = self.data.len() / self.shape[0];
        &self.data[i * n..(i + 1) * n]
    }

    /// `x[rows]` on the first axis.
    pub fn take(&self, rows: &[usize]) -> Self {
        let mut data = Vec::with_capacity(self.data.len() / self.shape[0].max(1) * rows.len());
        for &r in rows {
            data.extend_from_slice(self.at(r));
        }
        let mut shape = self.shape.clone();
        shape[0] = rows.len();
        Tensor { shape, data }
    }
}

pub enum Input<'a> {
    F32(&'a Tensor<f32>),
    I64(&'a Tensor<i64>),
    Bool(&'a Tensor<bool>),
}

pub struct Outputs(Vec<Output>);

enum Output {
    F32(Tensor<f32>),
    I64(Tensor<i64>),
    Bool(Tensor<bool>),
}

impl Outputs {
    fn take(&mut self, i: usize) -> Output {
        std::mem::replace(&mut self.0[i], Output::I64(Tensor::zeros(&[0])))
    }

    pub fn f32(&mut self, i: usize) -> Tensor<f32> {
        match self.take(i) {
            Output::F32(t) => t,
            _ => panic!("output {i} is not float"),
        }
    }

    pub fn i64(&mut self, i: usize) -> Tensor<i64> {
        match self.take(i) {
            Output::I64(t) => t,
            _ => panic!("output {i} is not int64"),
        }
    }

    pub fn bool(&mut self, i: usize) -> Tensor<bool> {
        match self.take(i) {
            Output::Bool(t) => t,
            _ => panic!("output {i} is not bool"),
        }
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }
}

/// A model. ONNX Runtime does not promise that one session can run on several
/// threads at once, so a second thread that needs the model loads its own copy.
pub struct Session {
    path: PathBuf,
    threads: usize,
    /// The loaded copies that no thread is using.
    idle: Mutex<Vec<Instance>>,
    pub inputs: Vec<(String, Vec<i64>)>,
    pub metadata_n_vocab: usize,
}

struct Instance {
    session: OrtSession,
    threads: usize,
}

thread_local!(static MOST_THREADS: Cell<usize> = const { Cell::new(usize::MAX) });

/// The threads to use for work that may use `threads` of them.
pub fn allowed(threads: usize) -> usize {
    threads.min(MOST_THREADS.get())
}

/// Runs `f` with at most `threads` threads for the models and the images.
pub fn with_threads<T>(threads: usize, f: impl FnOnce() -> T) -> T {
    let before = MOST_THREADS.replace(threads);
    let out = f();
    MOST_THREADS.set(before);
    out
}

/// The one environment of the process.
fn environment() -> Result<&'static Environment> {
    static ENVIRONMENT: OnceLock<std::result::Result<Environment, String>> = OnceLock::new();
    let environment = ENVIRONMENT.get_or_init(|| ort::init().with_telemetry(false).build().map_err(|e| e.to_string()));
    Ok(environment.as_ref().map_err(String::as_str)?)
}

/// Writes a model whose weights are packed as `to`, with its weights as they
/// are used in a file beside it. ONNX Runtime unpacks them each time it loads
/// such a model, which takes seconds and gigabytes.
pub fn unpack(from: &Path, to: &Path) -> Result<()> {
    let weights = to.with_extension("data");
    let weights = weights.file_name().and_then(|n| n.to_str()).ok_or("a model without a name")?;
    (|| {
        OrtSession::builder(environment()?)?
            .with_execution_providers([CPU::default().with_arena_allocator(false).build()])
            .map_err(ort::Error::<()>::from)?
            .with_optimization_level(GraphOptimizationLevel::Level1)
            .map_err(ort::Error::<()>::from)?
            .with_config_entry("session.disable_prepacking", "1")
            .map_err(ort::Error::<()>::from)?
            .with_config_entry("session.optimized_model_external_initializers_file_name", weights)
            .map_err(ort::Error::<()>::from)?
            .with_config_entry("session.optimized_model_external_initializers_min_size_in_bytes", "1024")
            .map_err(ort::Error::<()>::from)?
            .with_optimized_model_path(to)
            .map_err(ort::Error::<()>::from)?
            .commit_from_file(from)?;
        Ok(())
    })()
    .map_err(|e: Error| format!("{}: {e}", from.display()).into())
}

impl Instance {
    fn load(path: &Path, threads: usize) -> Result<Instance> {
        let environment = environment()?;
        // builder errors hold the builder itself, which cannot change threads
        let session = (|| {
            OrtSession::builder(environment)?
                .with_execution_providers([CPU::default().with_arena_allocator(false).build()])
                .map_err(ort::Error::<()>::from)?
                .with_intra_threads(threads)
                .map_err(ort::Error::<()>::from)?
                // threads that wait would cost several times the work itself
                .with_intra_op_spinning(false)
                .map_err(ort::Error::<()>::from)?
                .with_inter_threads(1)
                .map_err(ort::Error::<()>::from)?
                .with_optimization_level(GraphOptimizationLevel::All)
                .map_err(ort::Error::<()>::from)?
                .commit_from_file(path)
        })()
        .map_err(|e: ort::Error| format!("{}: {e}", path.display()))?;
        Ok(Instance { session, threads })
    }
}

/// The models of a folder while they are loaded.
pub struct Folder<'a> {
    pub dir: &'a Path,
    threads: usize,
    loaded: RefCell<HashMap<String, Result<Instance>>>,
}

impl<'a> Folder<'a> {
    /// Loads the wanted models, several at a time.
    pub fn load(dir: &'a Path, threads: usize, wanted: impl Fn(&str) -> bool) -> Result<Folder<'a>> {
        let mut files: Vec<(u64, String)> = Vec::new();
        for entry in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".onnx") && wanted(&name) {
                files.push((std::fs::metadata(entry.path())?.len(), name));
            }
        }
        // a large model must not be the last to start
        files.sort_by(|a, b| b.cmp(a));
        let threads = threads.min(cores::allowed());
        let loaded = cores::each(
            files.len(),
            1,
            |_| Ok::<_, crate::Error>(()),
            |(), i| Ok(Instance::load(&dir.join(&files[i].1), allowed(threads))),
        )?;
        let loaded = files.into_iter().map(|f| f.1).zip(loaded).collect();
        Ok(Folder { dir, threads, loaded: RefCell::new(loaded) })
    }

    pub fn session(&self, name: &str) -> Result<Session> {
        let path = self.dir.join(name);
        let loaded = self.loaded.borrow_mut().remove(name);
        Session::new(
            path.clone(),
            self.threads,
            loaded.unwrap_or_else(|| Instance::load(&path, allowed(self.threads)))?,
        )
    }

    pub fn optional(&self, name: &str) -> Result<Option<Session>> {
        self.dir.join(name).exists().then(|| self.session(name)).transpose()
    }
}

impl Session {
    fn new(path: PathBuf, threads: usize, instance: Instance) -> Result<Session> {
        let session = &instance.session;
        let inputs = session
            .inputs()
            .iter()
            .map(|i| {
                let shape = match i.dtype() {
                    ValueType::Tensor { shape, .. } => shape.to_vec(),
                    _ => Vec::new(),
                };
                (i.name().to_owned(), shape)
            })
            .collect();
        let metadata_n_vocab = session.metadata()?.custom("n_vocab").and_then(|v| v.parse().ok()).unwrap_or(0);
        Ok(Session { path, threads, idle: Mutex::new(vec![instance]), inputs, metadata_n_vocab })
    }

    /// A copy that uses as many threads as this thread may, or a loaded one
    /// that uses more.
    fn instance(&self) -> Result<Instance> {
        let threads = allowed(self.threads);
        let mut idle = self.idle.lock().unwrap_or_else(PoisonError::into_inner);
        let best = idle.iter().enumerate().filter(|(_, c)| c.threads >= threads).min_by_key(|(_, c)| c.threads);
        if let Some((at, _)) = best {
            return Ok(idle.swap_remove(at));
        }
        drop(idle);
        Instance::load(&self.path, threads)
    }

    pub fn has_input(&self, name: &str) -> bool {
        self.inputs.iter().any(|(n, _)| n == name)
    }

    /// Runs the model; inputs it does not declare are left out.
    pub fn run(&self, inputs: &[(&str, Input)]) -> Result<Outputs> {
        self.run_with(inputs, OutputSelector::default())
    }

    /// Runs the model for some of its outputs only.
    pub fn run_for(&self, inputs: &[(&str, Input)], wanted: &[&str]) -> Result<Outputs> {
        self.run_with(inputs, wanted.iter().fold(OutputSelector::no_default(), |all, name| all.with(*name)))
    }

    fn run_with(&self, inputs: &[(&str, Input)], outputs: OutputSelector) -> Result<Outputs> {
        let mut feed: Vec<(&str, ort::session::SessionInputValue)> = Vec::with_capacity(inputs.len());
        for (name, value) in inputs {
            if !self.has_input(name) {
                continue;
            }
            let value = match value {
                Input::F32(t) => TensorRef::from_array_view((t.shape.clone(), &t.data[..]))?.into_dyn().into(),
                Input::I64(t) => TensorRef::from_array_view((t.shape.clone(), &t.data[..]))?.into_dyn().into(),
                Input::Bool(t) => TensorRef::from_array_view((t.shape.clone(), &t.data[..]))?.into_dyn().into(),
            };
            feed.push((name, value));
        }
        let mut instance = self.instance()?;
        let options = RunOptions::new()?.with_outputs(outputs);
        let outputs = instance.session.run_with_options(feed, &options)?;
        let mut out = Vec::with_capacity(outputs.len());
        for (_, value) in outputs.iter() {
            out.push(if let Ok((shape, data)) = value.try_extract_tensor::<f32>() {
                Output::F32(tensor(shape, data))
            } else if let Ok((shape, data)) = value.try_extract_tensor::<i64>() {
                Output::I64(tensor(shape, data))
            } else {
                let (shape, data) = value.try_extract_tensor::<bool>()?;
                Output::Bool(tensor(shape, data))
            });
        }
        drop(outputs);
        self.idle.lock().unwrap_or_else(PoisonError::into_inner).push(instance);
        Ok(Outputs(out))
    }
}
