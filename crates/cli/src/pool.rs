//! The workers of `marker` and of a server. Each has a limit for its memory, so
//! that a document that needs too much fails and the others go on.

use std::io::BufRead;
use std::rc::Rc;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

use cores::memory;
use marker::ocr::Models;
use marker::{Result, log};
use serde_json::{Value, json};

use crate::config::{Values, needs};
use crate::viewer::Invalid;
use crate::worker::{Ended, Worker};

/// With less memory for it, a document waits until another one is done.
const LEAST: u64 = 1 << 30;
/// Memory that reading one page can take.
const PAGE: u64 = 1_500_000_000;

/// A worker at work, and the memory it was allowed to have.
struct Running {
    id: u32,
    limit: u64,
}

#[derive(Default)]
struct State {
    idle: Vec<Worker>,
    running: Vec<Running>,
    /// Documents that wait until nothing else runs.
    alone: usize,
}

/// How a pool works.
pub struct Plan {
    pub kind: &'static str,
    /// What a worker is told when it starts.
    pub first: Option<String>,
    /// How many documents are converted at a time.
    pub most: usize,
    /// Workers that wait for more, with the models in memory.
    pub idle: usize,
    /// After so many documents a worker ends.
    pub most_documents: usize,
}

pub struct Pool {
    plan: Plan,
    state: Mutex<State>,
    changed: Condvar,
    /// Starts the inference server for all workers when one needs it.
    surya: Mutex<Option<surya::Manager>>,
}

/// Work for a worker, by the name of the task.
pub fn task(name: &str, parts: Value) -> Value {
    json!({"task": name, "parts": parts})
}

/// A worker with its limit, and how many cores it may use.
struct Taken {
    worker: Worker,
    limit: Option<u64>,
    cores: usize,
}

/// Memory for one document out of what is free now. Most systems have no such
/// limit for a process; there `None` leaves it without one.
fn set_limit(worker: &Worker, free: u64) -> Option<u64> {
    let limit = memory::used_by(worker.id())? + free;
    memory::limit(worker.id(), limit).then_some(limit)
}

/// Whether an answer says that memory was missing. Without a limit nobody knows
/// why a worker ended.
fn lacks_memory(answer: &Result<String>) -> bool {
    match answer {
        Ok(answer) => {
            let answer = answer.to_lowercase();
            // ONNX Runtime says `std::bad_alloc`.
            answer.starts_with('e') && (answer.contains("memory") || answer.contains("bad_alloc"))
        }
        Err(e) => e.is::<Ended>(),
    }
}

impl Pool {
    pub fn new(mut plan: Plan) -> Self {
        plan.most = plan.most.min(cores::at_once());
        Pool { plan, state: Mutex::default(), changed: Condvar::new(), surya: Mutex::default() }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What is free, without what the running workers may still take. A part
    /// stays with the system, which needs memory for each process, too.
    fn free(state: &State) -> u64 {
        let promised = |r: &Running| r.limit.saturating_sub(memory::used_by(r.id).unwrap_or(0));
        let promised: u64 = state.running.iter().map(promised).sum();
        (memory::available() / 20 * 19).saturating_sub(promised + (64 << 20))
    }

    /// Waits for a place. `alone` waits until nothing else runs, for all the
    /// memory. Else the workers of `marker` get equal parts. A server does not
    /// know what comes: a document gets half of what is free.
    fn take(&self, alone: bool) -> Result<Taken> {
        let mut state = self.state();
        state.alone += usize::from(alone);
        let free = loop {
            let count = state.running.len();
            let is_free = if alone { count == 0 } else { count < self.plan.most && state.alone == 0 };
            if is_free {
                if alone {
                    state.alone -= 1;
                    state.idle.clear();
                }
                let free = Self::free(&state);
                let parts = if self.plan.kind == "server" { 2 } else { self.plan.most.saturating_sub(count).max(1) };
                let share = if alone { free } else { free / parts as u64 };
                if count == 0 || share >= LEAST {
                    break share;
                }
            }
            state = self.changed.wait(state).unwrap_or_else(PoisonError::into_inner);
        };
        let worker = match state.idle.pop() {
            Some(worker) => worker,
            None => {
                let mut worker = Worker::start(self.plan.kind)?;
                if let Some(line) = &self.plan.first {
                    worker.tell(line)?;
                }
                worker
            }
        };
        let limit = set_limit(&worker, free);
        state.running.push(Running { id: worker.id(), limit: limit.unwrap_or(0) });
        let all = cores::physical().unwrap_or(4);
        let cores = (all / state.running.len()).min((free / PAGE) as usize).max(1);
        Ok(Taken { worker, limit, cores })
    }

    /// Takes back a worker that can go on; one that cannot is dropped before.
    fn done(&self, id: u32, worker: Option<Worker>) {
        let mut state = self.state();
        state.running.retain(|r| r.id != id);
        let spare = match worker {
            Some(worker) if state.idle.len() < self.plan.idle && worker.count < self.plan.most_documents => {
                state.idle.push(worker);
                None
            }
            other => other,
        };
        drop(state);
        self.changed.notify_all();
        drop(spare);
    }

    /// The address of the inference server, if these settings need one and it
    /// runs or can be started. If not, the worker finds that out, too.
    fn inference(&self, values: &Values) -> Option<String> {
        if !needs(values).server {
            return None;
        }
        let mut manager = self.surya.lock().unwrap_or_else(PoisonError::into_inner);
        if manager.is_none() {
            *manager = surya::Manager::new(None, surya::Settings::from_env().ok()?).ok();
        }
        manager.as_ref()?.url().ok().flatten()
    }

    fn once(&self, line: &str, alone: bool) -> (Result<String>, Option<u64>) {
        let Taken { mut worker, limit, cores } = match self.take(alone) {
            Ok(taken) => taken,
            Err(e) => return (Err(e), None),
        };
        let id = worker.id();
        // The workers of `marker` have their share of the cores from the start.
        let answer = if self.plan.kind == "server" { worker.ask(&format!("{cores} {line}")) } else { worker.ask(line) };
        let is_alive = answer.is_ok();
        self.done(id, is_alive.then_some(worker));
        (answer, limit)
    }

    /// A worker's answer to a line, which begins with `E` for an error. If it
    /// lacked memory it is asked again with all there is.
    pub fn ask(&self, line: &str) -> Result<String> {
        let (answer, limit) = self.once(line, false);
        if !lacks_memory(&answer) || limit.is_none() {
            return answer;
        }
        log::warning("A document needs much memory; it is converted again while no other is.");
        self.once(line, true).0
    }

    /// Has a server's worker do a task: its result as JSON. `values` are the
    /// settings that say which models it needs.
    pub fn run(&self, mut task: Value, values: Option<&Values>) -> Result<String> {
        if let Some(url) = values.and_then(|v| self.inference(v)) {
            task["surya"] = url.into();
        }
        let answer = self.ask(&task.to_string())?;
        let (state, rest) = answer.split_at_checked(1).ok_or("a worker gave no answer")?;
        match state {
            "O" => Ok(rest.to_owned()),
            state => {
                let message: String = serde_json::from_str(rest)?;
                Err(if state == "I" { Invalid(message).into() } else { message.into() })
            }
        }
    }
}

/// The part of a worker: does the tasks it is told to do.
pub fn work(run: impl Fn(&str, &Value, &Rc<Models>) -> Result<Value>) -> Result<()> {
    crate::keep_memory();
    let mut models = Rc::new(Models::new(None)?);
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        let (cores, task) = line.split_once(' ').ok_or("no task")?;
        cores::limit(cores.parse()?);
        let task: Value = serde_json::from_str(task)?;
        if let Some(url) = task["surya"].as_str()
            && std::env::var("SURYA_INFERENCE_URL").ok().as_deref() != Some(url)
        {
            // SAFETY: between two documents no other thread runs that reads
            // the environment.
            unsafe { std::env::set_var("SURYA_INFERENCE_URL", url) };
            models = Rc::new(Models { indra: models.indra.clone(), surya: Models::new(None)?.surya });
        }
        let name = task["task"].as_str().unwrap_or_default();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(name, &task["parts"], &models)));
        let answer = match result.unwrap_or_else(|_| Err("the conversion crashed".into())) {
            Ok(value) => format!("O{value}\n"),
            Err(e) if e.is::<Invalid>() => format!("I{}\n", json!(e.to_string())),
            Err(e) => format!("E{}\n", json!(e.to_string())),
        };
        crate::print(&answer);
        drop(answer);
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        // SAFETY: gives unused memory back to the system.
        unsafe {
            libc::malloc_trim(0);
        }
    }
    surya::shut_down();
    Ok(())
}
