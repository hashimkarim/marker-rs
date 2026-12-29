//! What Windows tells about the machine, and its limits for processes.

use std::ffi::c_void;
use std::io::{Error, Result};
use std::sync::{Mutex, PoisonError};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, QueryInformationJobObject,
    SetInformationJobObject,
};
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::SystemInformation::{
    GetLogicalProcessorInformationEx, GlobalMemoryStatusEx, MEMORYSTATUSEX, RelationProcessorCore,
    SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX,
};
use windows_sys::Win32::System::Threading::{
    BELOW_NORMAL_PRIORITY_CLASS, GetActiveProcessorGroupCount, GetCurrentProcess, GetProcessAffinityMask, OpenProcess,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA, PROCESS_TERMINATE, PROCESS_VM_READ, SetPriorityClass,
    SetProcessAffinityMask,
};

/// The processors of each core, as bits. Only the first group of 64 has the
/// numbers that a mask of a process has.
pub fn cores() -> Option<Vec<usize>> {
    let mut size = 0;
    // SAFETY: without a buffer the call only says how large it has to be. The
    // numbers in it need the alignment of `u64`.
    unsafe {
        GetLogicalProcessorInformationEx(RelationProcessorCore, std::ptr::null_mut(), &mut size);
        let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
        if GetLogicalProcessorInformationEx(RelationProcessorCore, buffer.as_mut_ptr().cast(), &mut size) == 0 {
            return None;
        }
        let (mut out, mut at) = (Vec::new(), 0);
        while at < size as usize {
            // Each entry says how long it is.
            let entry = buffer.as_ptr().cast::<u8>().add(at).cast::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>();
            out.push((*entry).Anonymous.Processor.GroupMask[0].Mask);
            at += (*entry).Size as usize;
        }
        Some(out).filter(|cores| !cores.is_empty())
    }
}

/// The processors that this process may run on, as bits. A mask cannot tell
/// if there are more than 64.
pub fn mask() -> Result<usize> {
    let (mut own, mut all) = (0, 0);
    // SAFETY: the calls only fill the two numbers.
    unsafe {
        if GetActiveProcessorGroupCount() > 1 {
            return Err(Error::other("Windows cannot limit a program where there are more than 64 processors"));
        }
        if GetProcessAffinityMask(GetCurrentProcess(), &mut own, &mut all) == 0 {
            return Err(Error::last_os_error());
        }
    }
    Ok(own)
}

/// Keeps this process and the children that it will have to the processors of
/// a mask, with a lower priority.
pub fn set_mask(mask: usize) -> Result<()> {
    // SAFETY: the calls change this process only.
    unsafe {
        let process = GetCurrentProcess();
        if SetProcessAffinityMask(process, mask) == 0 || SetPriorityClass(process, BELOW_NORMAL_PRIORITY_CLASS) == 0 {
            return Err(Error::last_os_error());
        }
    }
    Ok(())
}

/// What is free of the memory, and of the memory together with the page file.
pub fn free() -> Option<(u64, u64)> {
    // SAFETY: zeros are valid, and the call gets the size of the structure.
    unsafe {
        let mut state: MEMORYSTATUSEX = std::mem::zeroed();
        state.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
        (GlobalMemoryStatusEx(&mut state) != 0).then_some((state.ullAvailPhys, state.ullAvailPageFile))
    }
}

/// A handle that is closed at the end.
struct Handle(HANDLE);

// SAFETY: the handles of processes and jobs can be used on any thread.
unsafe impl Send for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle is open and nobody else has it.
        unsafe { CloseHandle(self.0) };
    }
}

fn open(process: u32, rights: u32) -> Option<Handle> {
    // SAFETY: a number that no process has gives no handle.
    let handle = unsafe { OpenProcess(rights, 0, process) };
    (!handle.is_null()).then_some(Handle(handle))
}

/// The memory that the system has promised to a process, as [`limit`] counts it.
pub fn used_by(process: u32) -> Option<u64> {
    let process = open(process, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ)?;
    // SAFETY: zeros are valid, and the call gets the size of the structure.
    unsafe {
        let mut memory: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        (K32GetProcessMemoryInfo(process.0, &mut memory, size) != 0).then_some(memory.PagefileUsage as u64)
    }
}

/// The jobs of children, which are how Windows limits processes.
static JOBS: Mutex<Vec<(u32, Handle)>> = Mutex::new(Vec::new());

/// Limits the memory that the system promises to a child process.
pub fn limit(id: u32, bytes: u64) -> bool {
    let rights = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_QUOTA | PROCESS_TERMINATE;
    let Some(process) = open(id, rights) else { return false };
    let mut jobs = JOBS.lock().unwrap_or_else(PoisonError::into_inner);
    // SAFETY: all handles are open, and the call gets the size of the structure.
    unsafe {
        // A new process can have the number of one that has ended.
        jobs.retain(|(owner, job)| {
            let mut is_inside = 0;
            *owner != id || IsProcessInJob(process.0, job.0, &mut is_inside) != 0 && is_inside != 0
        });
        if !jobs.iter().any(|(owner, _)| *owner == id) {
            // Jobs whose process is gone are not needed any more.
            jobs.retain(|(owner, _)| used_by(*owner).is_some());
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return false;
            }
            let job = Handle(job);
            if AssignProcessToJobObject(job.0, process.0) == 0 {
                return false;
            }
            jobs.push((id, job));
        }
        let Some((_, job)) = jobs.iter().find(|(owner, _)| *owner == id) else { return false };
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_PROCESS_MEMORY;
        limits.ProcessMemoryLimit = usize::try_from(bytes).unwrap_or(usize::MAX);
        let size = size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
        SetInformationJobObject(job.0, JobObjectExtendedLimitInformation, (&raw const limits).cast::<c_void>(), size)
            != 0
    }
}

/// The limit of this process, if it is in a job that has one.
pub fn own_limit() -> Option<u64> {
    // SAFETY: zeros are valid, and the call gets the size of the structure.
    unsafe {
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        let size = size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
        let is_known = QueryInformationJobObject(
            std::ptr::null_mut(),
            JobObjectExtendedLimitInformation,
            (&raw mut limits).cast::<c_void>(),
            size,
            std::ptr::null_mut(),
        ) != 0;
        let has_limit = limits.BasicLimitInformation.LimitFlags & JOB_OBJECT_LIMIT_PROCESS_MEMORY != 0;
        (is_known && has_limit).then_some(limits.ProcessMemoryLimit as u64)
    }
}
