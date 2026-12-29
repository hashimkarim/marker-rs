//! What macOS tells about the machine.

use std::ffi::CStr;

/// How many threads `--cpu_limit` leaves. A variable, so that children that
/// are one of these programs keep to it, too.
const THREADS: &str = "MARKER_CPU_THREADS";

/// The threads that this process may use, if it has a limit.
pub fn cap() -> Option<usize> {
    std::env::var(THREADS).ok()?.parse().ok().filter(|n| *n > 0)
}

/// Limits the threads of this process and of its children, and gives them a
/// lower priority. No other thread may run yet.
pub fn set_cap(threads: usize) {
    // SAFETY: nothing else reads the environment now.
    unsafe {
        std::env::set_var(THREADS, threads.to_string());
        libc::nice(10);
    }
}

/// A number that the system keeps under a name.
pub fn number(name: &CStr) -> Option<u64> {
    let (mut value, mut size) = (0u64, size_of::<u64>());
    // SAFETY: the call writes at most `size` bytes to the number. Some numbers
    // have four bytes, which are the lower ones on these processors.
    let state =
        unsafe { libc::sysctlbyname(name.as_ptr(), (&raw mut value).cast(), &mut size, std::ptr::null_mut(), 0) };
    (state == 0).then_some(value)
}

/// The memory that is free or can be made free without swapping: copies of
/// files, and what its owner has given up. The system has no number for it; the
/// Activity Monitor shows the rest as used.
pub fn available() -> Option<u64> {
    // SAFETY: zeros are valid counts; the call gets the size of the structure.
    #[allow(deprecated)] // in favour of another crate for this one number
    unsafe {
        let mut pages: libc::vm_statistics64 = std::mem::zeroed();
        let mut count = libc::HOST_VM_INFO64_COUNT;
        let state =
            libc::host_statistics64(libc::mach_host_self(), libc::HOST_VM_INFO64, (&raw mut pages).cast(), &mut count);
        let size = u64::try_from(libc::sysconf(libc::_SC_PAGESIZE)).ok()?;
        // Pages that were read ahead count as free and as copies of files.
        let free = u64::from(pages.free_count.saturating_sub(pages.speculative_count));
        let kept = u64::from(pages.external_page_count) + u64::from(pages.purgeable_count);
        (state == 0).then_some((free + kept) * size)
    }
}

/// How much more can be swapped out: the files for it grow as long as there is
/// room on the disk.
pub fn swap() -> u64 {
    // SAFETY: zeros are valid, and the call fills the structure.
    unsafe {
        let mut disk: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(c"/private/var/vm".as_ptr(), &mut disk) != 0 {
            return 0;
        }
        u64::from(disk.f_bavail) * disk.f_frsize
    }
}
