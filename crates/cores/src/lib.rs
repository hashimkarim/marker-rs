//! How many processor cores the port uses, and work on several of them.

#[cfg(target_os = "macos")]
mod macos;
pub mod memory;
#[cfg(windows)]
mod windows;

use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread::available_parallelism;

/// Memory that reading one page can take, in bytes.
const PAGE_MEMORY: u64 = 1_500_000_000;

/// The processor cores, without those that hyper-threading adds. On macOS no
/// more than `--cpu_limit` leaves, as the system does not keep to it.
pub fn physical() -> Option<usize> {
    #[cfg(target_os = "macos")]
    {
        let cores = macos::number(c"hw.physicalcpu")? as usize;
        Some(cores.min(at_once())).filter(|n| *n > 0)
    }
    #[cfg(windows)]
    {
        windows::cores().map(|cores| cores.len())
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let mut cores = std::collections::HashSet::new();
        for entry in std::fs::read_dir("/sys/devices/system/cpu").ok()?.flatten() {
            let topology = entry.path().join("topology");
            let list = std::fs::read(topology.join("core_cpus_list"));
            cores.extend(list.or_else(|_| std::fs::read(topology.join("thread_siblings_list"))));
        }
        Some(cores.len()).filter(|n| *n > 0)
    }
}

/// How many processes may work at a time: a limit that is made of threads only
/// holds if there are not more processes than threads.
pub fn at_once() -> usize {
    #[cfg(target_os = "macos")]
    if let Some(threads) = macos::cap() {
        return threads;
    }
    usize::MAX
}

/// The processors that this process may use.
fn usable() -> usize {
    #[cfg(windows)]
    if let Ok(mask) = windows::mask() {
        return (mask.count_ones() as usize).max(1);
    }
    available_parallelism().map_or(1, usize::from).min(at_once())
}

/// The share of this process where several work at a time; 0 for all cores.
static SHARE: AtomicUsize = AtomicUsize::new(0);

/// Limits this process to a share of the cores.
pub fn limit(cores: usize) {
    SHARE.store(cores, Ordering::Relaxed);
}

/// The cores that reading pages may use: those the process may run on, fewer
/// where memory was short when it began.
pub fn allowed() -> usize {
    let usable = usable();
    let cores = match SHARE.load(Ordering::Relaxed) {
        0 => physical().map_or(usable, |p| p.min(usable)),
        // Whoever gave it has thought of the memory.
        share => return share.min(usable),
    };
    static MEMORY: OnceLock<u64> = OnceLock::new();
    cores.min((MEMORY.get_or_init(memory::available) / PAGE_MEMORY) as usize).max(1)
}

/// Keeps this process and all that it starts to `percent` of the processors it
/// may run on, at least one, and lets other programs go first. Returns how many
/// that leaves. Threads that run already are not kept to it.
#[cfg(target_os = "linux")]
pub fn cap(percent: usize) -> std::io::Result<usize> {
    let size = size_of::<libc::cpu_set_t>();
    // SAFETY: a set of processors is plain bits, and the calls get its size.
    let mut set: libc::cpu_set_t = unsafe { std::mem::zeroed() };
    if unsafe { libc::sched_getaffinity(0, size, &mut set) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let usable: Vec<usize> =
        (0..libc::CPU_SETSIZE as usize).filter(|&cpu| unsafe { libc::CPU_ISSET(cpu, &set) }).collect();
    let core = |cpu: usize| {
        let file = format!("/sys/devices/system/cpu/cpu{cpu}/topology/thread_siblings_list");
        std::fs::read_to_string(file).unwrap_or_else(|_| cpu.to_string())
    };
    let kept = share(&usable, core, percent);
    unsafe {
        libc::CPU_ZERO(&mut set);
        kept.iter().for_each(|&cpu| libc::CPU_SET(cpu, &mut set));
        if libc::sched_setaffinity(0, size, &set) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        libc::nice(10);
    }
    Ok(kept.len())
}

/// The same on Windows, where children have the processors and the priority of
/// their parent, too.
#[cfg(windows)]
pub fn cap(percent: usize) -> std::io::Result<usize> {
    let mask = windows::mask()?;
    let usable: Vec<usize> = (0..usize::BITS as usize).filter(|cpu| mask >> cpu & 1 == 1).collect();
    let cores = windows::cores().unwrap_or_default();
    let core = |cpu: usize| match cores.iter().position(|core| core >> cpu & 1 == 1) {
        Some(core) => core.to_string(),
        None => format!("processor {cpu}"),
    };
    let kept = share(&usable, core, percent);
    windows::set_mask(kept.iter().fold(0, |mask, cpu| mask | 1 << cpu))?;
    Ok(kept.len())
}

/// macOS cannot keep a program to some processors. There this process and its
/// workers use only so many threads at a time, with a lower priority. Programs
/// of others that they start get the lower priority alone.
#[cfg(target_os = "macos")]
pub fn cap(percent: usize) -> std::io::Result<usize> {
    let threads = (usable() * percent / 100).max(1);
    macos::set_cap(threads);
    Ok(threads)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn cap(_: usize) -> std::io::Result<usize> {
    Err(std::io::Error::other("this system cannot limit the processors of a program"))
}

/// `percent` of the processors, rounded down but at least one. Those that share
/// a core come last, as two on one core do little more than one.
#[cfg(any(target_os = "linux", windows, test))]
fn share(usable: &[usize], core: impl Fn(usize) -> String, percent: usize) -> Vec<usize> {
    let mut seen = std::collections::HashMap::new();
    let mut ranked: Vec<(usize, usize)> = Vec::new();
    for &cpu in usable {
        let before = seen.entry(core(cpu)).or_insert(0);
        ranked.push((*before, cpu));
        *before += 1;
    }
    ranked.sort();
    ranked.truncate((usable.len() * percent / 100).max(1));
    ranked.into_iter().map(|(_, cpu)| cpu).collect()
}

/// The threads that [`each`] uses now.
static BUSY: AtomicUsize = AtomicUsize::new(0);

/// Threads that count as busy until this is dropped.
struct Busy(usize);

impl Busy {
    /// This thread and up to `more` others, as far as cores are free.
    fn take(cores: usize, more: usize) -> Busy {
        let mut taken = 0;
        let _ = BUSY.try_update(Ordering::Relaxed, Ordering::Relaxed, |busy| {
            taken = 1 + cores.saturating_sub(busy + 1).min(more);
            Some(busy + taken)
        });
        Busy(taken)
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        BUSY.fetch_sub(self.0, Ordering::Relaxed);
    }
}

/// `[f(0), f(1), ..., f(n - 1)]`, computed on several threads with at least
/// `least` items for each. A thread first calls `start` for what `f` needs and
/// threads cannot share; it is told how many cores there are for each thread.
/// An error stops the work; the first one is returned.
pub fn each<S, T: Send, E: Send>(
    n: usize,
    least: usize,
    start: impl Fn(usize) -> Result<S, E> + Sync,
    f: impl Fn(&S, usize) -> Result<T, E> + Sync,
) -> Result<Vec<T>, E> {
    if n == 0 {
        return Ok(Vec::new());
    }
    let cores = allowed();
    let busy = Busy::take(cores, (n / least).max(1) - 1);
    let next = AtomicUsize::new(0);
    let work = || {
        let mut done = Vec::new();
        let own = match start((cores / busy.0).max(1)) {
            Ok(own) => own,
            Err(e) => return vec![(0, Err(e))],
        };
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            if i >= n {
                return done;
            }
            let out = f(&own, i);
            if out.is_err() {
                next.store(n, Ordering::Relaxed);
            }
            done.push((i, out));
        }
    };
    let mut done = std::thread::scope(|scope| {
        let others: Vec<_> = (1..busy.0).map(|_| scope.spawn(work)).collect();
        let mut done = work();
        for other in others {
            done.extend(other.join().unwrap_or_else(|e| std::panic::resume_unwind(e)));
        }
        done
    });
    done.sort_by_key(|d| d.0);
    done.into_iter().map(|d| d.1).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_order() {
        let out = each(1000, 1, |_| Ok::<_, ()>(2), |k, i| Ok(k * i));
        assert_eq!(out, Ok((0..1000).map(|i| 2 * i).collect()));
        assert_eq!(each(0, 1, |_| Ok::<_, ()>(()), |(), i| Ok(i)), Ok(Vec::new()));
    }

    #[test]
    fn shares_use_whole_cores_first() {
        // 0 and 1 are one core, 2 and 3 the next.
        let core = |cpu: usize| (cpu / 2).to_string();
        let all: Vec<usize> = (0..8).collect();
        assert_eq!(share(&all, core, 50), [0, 2, 4, 6]);
        assert_eq!(share(&all, core, 74), [0, 2, 4, 6, 1]);
        assert_eq!(share(&all, core, 100).len(), 8);
        assert_eq!(share(&all, core, 1), [0]);
        assert_eq!(share(&[5, 6, 7], core, 67), [5, 6]);
    }

    #[test]
    fn returns_the_first_error() {
        let out = each(100, 1, |_| Ok(()), |(), i| if i % 40 == 39 { Err(i) } else { Ok(i) });
        assert_eq!(out, Err(39));
        assert_eq!(each(3, 1, |_| Err::<(), _>("no"), |(), i| Ok(i)), Err("no"));
    }
}
