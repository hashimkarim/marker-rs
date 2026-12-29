//! How much memory there is, and buffers whose size comes from a file.
//!
//! Rust ends the process when an allocation fails, and Linux ends it when
//! memory runs out later. So a size that a file names is checked first, and
//! only that file fails.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

/// What a machine is taken to have free if it does not say.
const UNKNOWN: u64 = 4 << 30;
/// From this size buffers are made one at a time, so that several threads do
/// not count on the same free memory.
const LARGE: usize = 64 << 20;

/// The memory that this process can still take without swapping, in bytes:
/// what the system has available, or what is left of its control group's limit
/// (as in a container) if that is less.
pub fn available() -> u64 {
    system().unwrap_or(UNKNOWN).min(group(Path::new("/"), 0).unwrap_or(u64::MAX)).min(own())
}

/// What is left of this process's own limit, see [`limit`].
fn own() -> u64 {
    #[cfg(target_os = "linux")]
    {
        let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        // SAFETY: fills the structure.
        let is_known = unsafe { libc::getrlimit(libc::RLIMIT_DATA, &mut limit) } == 0;
        if is_known && limit.rlim_cur != libc::RLIM_INFINITY {
            return limit.rlim_cur.saturating_sub(used_by(std::process::id()).unwrap_or(0));
        }
    }
    #[cfg(windows)]
    if let Some(limit) = crate::windows::own_limit() {
        return limit.saturating_sub(used_by(std::process::id()).unwrap_or(0));
    }
    u64::MAX
}

/// The memory that a process has asked for, as [`limit`] counts it. `None` where
/// the system does not tell.
pub fn used_by(process: u32) -> Option<u64> {
    #[cfg(windows)]
    {
        crate::windows::used_by(process)
    }
    #[cfg(not(windows))]
    {
        field(&std::fs::read_to_string(format!("/proc/{process}/status")).ok()?, "VmData:")
    }
}

/// Limits the memory of a child process. When it is used up, a request for more
/// fails, which ends a Rust program. False where there is no such limit: macOS
/// does not count all memory of a process for one.
pub fn limit(process: u32, bytes: u64) -> bool {
    #[cfg(target_os = "linux")]
    {
        let (mut old, id) = (libc::rlimit { rlim_cur: 0, rlim_max: 0 }, process as libc::pid_t);
        // SAFETY: reads one structure and fills the other.
        unsafe {
            if libc::prlimit(id, libc::RLIMIT_DATA, std::ptr::null(), &mut old) != 0 {
                return false;
            }
            // The upper bound stays, so that the limit can be raised again.
            let new = libc::rlimit { rlim_cur: bytes.min(old.rlim_max), rlim_max: old.rlim_max };
            libc::prlimit(id, libc::RLIMIT_DATA, &new, std::ptr::null_mut()) == 0
        }
    }
    #[cfg(windows)]
    {
        crate::windows::limit(process, bytes)
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = (process, bytes);
        false
    }
}

/// The same with what fits into the swap space: more than this cannot be had.
fn most() -> u64 {
    let swap = swap();
    system().unwrap_or(UNKNOWN).saturating_add(swap).min(group(Path::new("/"), swap).unwrap_or(u64::MAX)).min(own())
}

/// What can be swapped out of the memory.
fn swap() -> u64 {
    #[cfg(target_os = "macos")]
    return crate::macos::swap();
    #[cfg(windows)]
    return crate::windows::free().map_or(0, |(memory, all)| all.saturating_sub(memory));
    #[cfg(not(any(target_os = "macos", windows)))]
    std::fs::read_to_string("/proc/meminfo").ok().and_then(|info| field(&info, "SwapFree:")).unwrap_or(0)
}

/// A number of `/proc/meminfo`, in bytes.
#[cfg_attr(windows, allow(dead_code))]
fn field(info: &str, name: &str) -> Option<u64> {
    let value = info.lines().find_map(|l| l.strip_prefix(name))?;
    value.split_whitespace().next()?.parse::<u64>().ok().map(|kb| kb * 1024)
}

fn system() -> Option<u64> {
    #[cfg(target_os = "macos")]
    return crate::macos::available();
    // The system may have promised all memory although much of it is not used.
    #[cfg(windows)]
    return crate::windows::free().map(|(memory, all)| memory.min(all));
    #[cfg(not(any(target_os = "macos", windows)))]
    available_in(&std::fs::read_to_string("/proc/meminfo").ok()?)
}

/// `MemAvailable` of `/proc/meminfo`. Kernels before 3.14 do not have it.
#[cfg_attr(any(target_os = "macos", windows), allow(dead_code))]
fn available_in(info: &str) -> Option<u64> {
    field(info, "MemAvailable:").or_else(|| Some(field(info, "MemFree:")? + field(info, "Cached:")?))
}

fn number(path: PathBuf) -> Option<u64> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// What is left of the limits of the control groups that this process is in,
/// with up to `swap` bytes of swap space as far as the groups may use it.
/// `root` is `/`, or a copy of the files in tests.
fn group(root: &Path, swap: u64) -> Option<u64> {
    let groups = std::fs::read_to_string(root.join("proc/self/cgroup")).ok()?;
    let mut left: Option<u64> = None;
    for line in groups.lines() {
        let mut fields = line.splitn(3, ':');
        let (Some(_), Some(controllers), Some(path)) = (fields.next(), fields.next(), fields.next()) else { continue };
        // Version 2 has one tree for all controllers, version 1 one for each.
        let (mount, limit, used, cache) = if controllers.is_empty() {
            ("sys/fs/cgroup", "memory.max", "memory.current", "inactive_file ")
        } else if controllers.split(',').any(|c| c == "memory") {
            ("sys/fs/cgroup/memory", "memory.limit_in_bytes", "memory.usage_in_bytes", "total_inactive_file ")
        } else {
            continue;
        };
        // Limits of the groups above count, too. In a container the path may be
        // the one outside, which does not exist here; the mount itself does.
        for folder in Path::new(path.trim_start_matches('/')).ancestors() {
            let folder = root.join(mount).join(folder);
            // "max", for no limit, is no number.
            let Some(limit) = number(folder.join(limit)) else { continue };
            let Some(used) = number(folder.join(used)) else { continue };
            // Files that the kernel keeps in memory go when it is needed.
            let stat = std::fs::read_to_string(folder.join("memory.stat")).unwrap_or_default();
            let kept = stat.lines().find_map(|l| l.strip_prefix(cache)?.trim().parse().ok()).unwrap_or(0);
            let free = limit.saturating_sub(used.saturating_sub(kept));
            // Version 1 counts memory and swap space together.
            let swap = if controllers.is_empty() {
                let limit = number(folder.join("memory.swap.max")).unwrap_or(u64::MAX);
                limit.saturating_sub(number(folder.join("memory.swap.current")).unwrap_or(0)).min(swap)
            } else {
                let both = |name| number(folder.join(format!("memory.memsw.{name}_in_bytes")));
                let left = both("limit").zip(both("usage")).map(|(limit, used)| limit.saturating_sub(used));
                left.map_or(swap, |left| left.saturating_sub(limit.saturating_sub(used)).min(swap))
            };
            let free = free.saturating_add(swap);
            left = Some(left.map_or(free, |l| l.min(free)));
        }
    }
    left
}

/// Checks that there is room for `bytes`, with what can be swapped out. No more
/// than what is needed for sure may be asked for: Python does not check, and
/// what it converts has to be converted here.
pub fn check(bytes: usize) -> Result<(), String> {
    let free = most();
    if bytes as u64 > free {
        return Err(format!("not enough memory: {bytes} bytes for one buffer, {free} bytes are available"));
    }
    Ok(())
}

/// A buffer of `width * height * depth` bytes, all of them `value`. An error
/// if there is no room for it.
pub fn buffer(width: usize, height: usize, depth: usize, value: u8) -> Result<Vec<u8>, String> {
    static ONE: Mutex<()> = Mutex::new(());
    let bytes = width.checked_mul(height).and_then(|n| n.checked_mul(depth));
    let bytes = bytes.ok_or_else(|| format!("not enough memory: a buffer of {width} x {height} x {depth} bytes"))?;
    // Writing a large buffer takes it from the available memory for the next.
    let _one = (bytes >= LARGE).then(|| ONE.lock().unwrap_or_else(PoisonError::into_inner));
    check(bytes)?;
    let mut out = Vec::new();
    out.try_reserve_exact(bytes).map_err(|e| format!("not enough memory: {e}"))?;
    out.resize(bytes, value);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_is_available() {
        assert_eq!(
            available_in("MemTotal: 100 kB\nMemFree: 10 kB\nMemAvailable:  40 kB\nCached: 20 kB\n"),
            Some(40960)
        );
        assert_eq!(available_in("MemTotal: 100 kB\nMemFree: 10 kB\nBuffers: 1 kB\nCached: 20 kB\n"), Some(30720));
        assert_eq!(available_in(""), None);
        assert!(available() > 0);
        // Every system that the programs are made for says how much there is.
        assert!(system().is_some());
    }

    fn files(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let root = std::env::temp_dir().join(format!("cores-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (path, text) in files {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        root
    }

    #[test]
    fn follows_control_groups() {
        // Version 2: the group has no limit, the one above has.
        let root = files(
            "v2",
            &[
                ("proc/self/cgroup", "0::/a/b\n"),
                ("sys/fs/cgroup/a/b/memory.max", "max\n"),
                ("sys/fs/cgroup/a/b/memory.current", "5\n"),
                ("sys/fs/cgroup/a/memory.max", "1000\n"),
                ("sys/fs/cgroup/a/memory.current", "700\n"),
                ("sys/fs/cgroup/a/memory.stat", "anon 5\ninactive_file 200\n"),
                ("sys/fs/cgroup/a/memory.swap.max", "90\n"),
                ("sys/fs/cgroup/a/memory.swap.current", "20\n"),
            ],
        );
        assert_eq!(group(&root, 0), Some(500));
        assert_eq!(group(&root, 50), Some(550));
        assert_eq!(group(&root, 1000), Some(570));
        std::fs::remove_dir_all(root).unwrap();
        // Version 1 in a container: the path is that of the host.
        let root = files(
            "v1",
            &[
                ("proc/self/cgroup", "7:cpu:/x\n4:memory:/docker/abc\n0::/\n"),
                ("sys/fs/cgroup/memory/memory.limit_in_bytes", "2000\n"),
                ("sys/fs/cgroup/memory/memory.usage_in_bytes", "1500\n"),
                ("sys/fs/cgroup/memory/memory.memsw.limit_in_bytes", "2600\n"),
                ("sys/fs/cgroup/memory/memory.memsw.usage_in_bytes", "1700\n"),
            ],
        );
        assert_eq!(group(&root, 0), Some(500));
        assert_eq!(group(&root, 100), Some(600));
        assert_eq!(group(&root, 1000), Some(900));
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(group(&files("none", &[("proc/self/cgroup", "0::/\n")]), 0), None);
    }

    /// The test starts itself as the child. macOS has no such limit.
    #[cfg(any(target_os = "linux", windows))]
    #[test]
    fn limits_a_child() {
        use std::io::{BufRead, Write};
        use std::process::{Command, Stdio};
        const CHILD: &str = "CORES_TEST_CHILD";
        const NEEDED: usize = 1 << 30;
        if std::env::var_os(CHILD).is_some() {
            std::io::stdin().lock().read_line(&mut String::new()).unwrap();
            let mut memory = Vec::<u8>::new();
            println!("it was {}", if memory.try_reserve_exact(NEEDED).is_ok() { "given" } else { "refused" });
            return;
        }
        for (more, answer) in [(NEEDED as u64 / 4, "it was refused"), (NEEDED as u64 * 2, "it was given")] {
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "memory::tests::limits_a_child", "--nocapture"])
                .env(CHILD, "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            // Twice, as a worker gets a new limit for each document.
            for more in [1 << 40, more] {
                assert!(limit(child.id(), used_by(child.id()).unwrap() + more));
            }
            child.stdin.take().unwrap().write_all(b"\n").unwrap();
            let output = child.wait_with_output().unwrap();
            assert!(String::from_utf8_lossy(&output.stdout).contains(answer), "{output:?}");
        }
    }

    #[test]
    fn refuses_what_does_not_fit() {
        assert_eq!(buffer(3, 2, 2, 7), Ok(vec![7; 12]));
        assert!(buffer(1_000_000, 1_000_000, 4, 0).is_err());
        assert!(buffer(usize::MAX, 2, 1, 0).is_err());
    }
}
