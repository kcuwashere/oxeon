//! Windows' process groups for an editor plugin's children: each runs in
//! a job object of its own, so it's ended with what it started ([`Job`];
//! `spawn` and `stop` in `process.rs`).

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::process::Child;

use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Threading::{
    CREATE_SUSPENDED, OpenThread, ResumeThread, THREAD_SUSPEND_RESUME,
};

/// The creation flag a plugin's child starts with: suspended, so it runs
/// nothing (and starts nothing) before it's in its job ([`confine`]).
pub(super) const START_SUSPENDED: u32 = CREATE_SUSPENDED;

/// A job object holding one child and everything it starts (breaking
/// away isn't allowed). Dropping it closes it, which kills them all
/// (`KILL_ON_JOB_CLOSE`): when the child's record goes, and when the
/// editor ends, however it ends.
pub(super) struct Job(OwnedHandle);

impl Job {
    /// Kills every process in the job, as `Child::kill` does the child
    /// (exit code 1), without waiting for them to end.
    pub(super) fn terminate(&self) -> io::Result<()> {
        // SAFETY: the handle is the job's, open while `self` lives.
        if unsafe { TerminateJobObject(self.0.as_raw_handle(), 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

/// Puts the child `c`, started suspended ([`START_SUSPENDED`]), in a job of
/// its own, then lets it run. On an error it's still suspended, in no job:
/// the caller kills it.
pub(super) fn confine(c: &Child) -> io::Result<Job> {
    let job = new_job()?;
    // SAFETY: both handles are open: the job's (owned by `job`) and the
    // child's (owned by `c`, which isn't reaped).
    if unsafe { AssignProcessToJobObject(job.0.as_raw_handle(), c.as_raw_handle()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    resume(c.id())?;
    Ok(job)
}

/// An unnamed job, its handle not inherited, that kills its processes
/// when it's closed.
fn new_job() -> io::Result<Job> {
    // SAFETY: null attributes and name are allowed: the default security
    // (a handle no child inherits) and no name (no other process opens it).
    let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a job's handle just opened, owned by nothing else.
    let job = Job(unsafe { OwnedHandle::from_raw_handle(handle) });
    // SAFETY: the struct is plain data, for which all zeroes is valid (no
    // limits).
    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: `limits` is the struct this class takes, its size given,
    // and it outlives the call; the job's handle is open.
    let set = unsafe {
        SetInformationJobObject(
            job.0.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    };
    if set == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(job)
}

/// Resumes the threads of the process `pid` (a child started suspended,
/// not reaped, so the id is still its: it has one thread, its main one),
/// found in a snapshot of the system's threads: std keeps no handle to it.
fn resume(pid: u32) -> io::Result<()> {
    // SAFETY: no pointers; the handle is checked before it's used.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a snapshot's handle just opened, owned by nothing else.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
    // SAFETY: the struct is plain data, for which all zeroes is valid.
    let mut entry: THREADENTRY32 = unsafe { std::mem::zeroed() };
    entry.dwSize = size_of::<THREADENTRY32>() as u32;
    let mut resumed = false;
    // SAFETY: the snapshot's handle is open; `entry` has its size set and
    // outlives the call.
    let mut more = unsafe { Thread32First(snapshot.as_raw_handle(), &mut entry) } != 0;
    while more {
        if entry.th32OwnerProcessID == pid {
            // SAFETY: no pointers; the handle is checked before it's used.
            let thread = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) };
            if thread.is_null() {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: a thread's handle just opened, owned by nothing else.
            let thread = unsafe { OwnedHandle::from_raw_handle(thread) };
            // SAFETY: the thread's handle is open, with the access asked.
            if unsafe { ResumeThread(thread.as_raw_handle()) } == u32::MAX {
                return Err(io::Error::last_os_error());
            }
            resumed = true;
        }
        // SAFETY: as for `Thread32First`.
        more = unsafe { Thread32Next(snapshot.as_raw_handle(), &mut entry) } != 0;
    }
    if !resumed {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "the child's thread wasn't found",
        ));
    }
    Ok(())
}

/// For tests: finding a child's children, and waiting for one to end.
#[cfg(test)]
pub(super) mod probe {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::time::Duration;

    use windows_sys::Win32::Foundation::{INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };

    /// The ids of the processes whose parent is `parent`, named `name`
    /// (without case).
    pub(crate) fn children_named(parent: u32, name: &str) -> Vec<u32> {
        // SAFETY: no pointers; the handle is checked before it's used.
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        assert!(snapshot != INVALID_HANDLE_VALUE, "no snapshot");
        // SAFETY: a snapshot's handle just opened, owned by nothing else.
        let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
        // SAFETY: the struct is plain data, for which all zeroes is valid.
        let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut found = Vec::new();
        // SAFETY: the snapshot's handle is open; `entry` has its size set
        // and outlives the call.
        let mut more = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) } != 0;
        while more {
            let len = entry.szExeFile.iter().position(|&c| c == 0);
            let exe = String::from_utf16_lossy(&entry.szExeFile[..len.unwrap_or(0)]);
            if entry.th32ParentProcessID == parent && exe.eq_ignore_ascii_case(name) {
                found.push(entry.th32ProcessID);
            }
            // SAFETY: as for `Process32FirstW`.
            more = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) } != 0;
        }
        found
    }

    /// A handle to wait for the process `pid` with (while it's held, the
    /// id stays that process's), if it still exists.
    pub(crate) fn open(pid: u32) -> Option<OwnedHandle> {
        // SAFETY: no pointers; the handle is checked before it's used.
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        // SAFETY: a process's handle just opened, owned by nothing else.
        (!handle.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(handle) })
    }

    /// Whether `process` ends within `wait`.
    pub(crate) fn ended_within(process: &OwnedHandle, wait: Duration) -> bool {
        let ms = wait.as_millis().min(u32::MAX as u128 - 1) as u32;
        // SAFETY: the handle is open, with `SYNCHRONIZE` access.
        unsafe { WaitForSingleObject(process.as_raw_handle(), ms) == WAIT_OBJECT_0 }
    }
}
