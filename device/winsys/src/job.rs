//! The Job Object ownership types: a child tree that cannot outlive its owner.
//!
//! Split out of the crate root as a pure move; `lib.rs` re-exports both types so
//! `summrise_winsys::{KillOnCloseJob, MemoryLimitedJob}` keep working.

use std::ffi::c_void;
use std::io;
use std::mem::{size_of, zeroed};
use std::ptr;

use windows_sys::Win32::Foundation::{CloseHandle, FALSE, HANDLE};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_JOB_MEMORY, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOB_OBJECT_LIMIT_PROCESS_MEMORY,
};
use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE};

/// A Job Object whose last handle closing kills every process still in it.
///
/// This is the ownership a child that must not outlive the app needs. A `Drop` runs on a clean exit
/// and during unwinding, but a service stop, a launcher restart and a crash end the process without
/// any Rust code running. The kernel closes every handle on those paths too, and
/// `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` turns that close into a tree kill: the browser, its
/// renderers and every helper it started, with no cleanup the app has to reach.
pub struct KillOnCloseJob(HANDLE);

impl KillOnCloseJob {
    /// Create the kill-on-close job with no process yet.
    ///
    /// A caller that must not let a child start before its job is in place creates the job first,
    /// starts the child suspended, calls [`Self::assign_process`], and only then lets it run. The
    /// job closes and kills its members if it is dropped before any assignment.
    pub fn create() -> io::Result<KillOnCloseJob> {
        // SAFETY: no attributes and no name; the returned handle is checked before use and closed
        // on every failure path below.
        let job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if job == 0 {
            return Err(io::Error::last_os_error());
        }

        // SAFETY: JOBOBJECT_EXTENDED_LIMIT_INFORMATION is plain-old-data (nested integer structs),
        // so an all-zero value is a valid one; the fields used are set below.
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: `limits` is the struct the class names and `cb` is its exact size.
        let set = unsafe {
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION as *const c_void,
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if set == 0 {
            let error = io::Error::last_os_error();
            // SAFETY: the handle came from CreateJobObjectW and is not used afterwards.
            unsafe { CloseHandle(job) };
            return Err(error);
        }
        Ok(KillOnCloseJob(job))
    }

    /// Put one live process into this job.
    ///
    /// A process already in a job is allowed on Windows 8 and later (nested jobs); a refusal is
    /// returned rather than silently leaving an unowned child. The job stays owned by `self`:
    /// closing it (or dropping it) is still the tree kill.
    pub fn assign_process(&self, pid: u32) -> io::Result<()> {
        // AssignProcessToJobObject needs both rights: set the job's limits and terminate members.
        // SAFETY: the handle is checked and closed before returning.
        let process = unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, FALSE, pid) };
        if process == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: both handles are live; the job outlives the assignment.
        let assigned = unsafe { AssignProcessToJobObject(self.0, process) };
        let result = if assigned == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        };
        // SAFETY: the process handle is not used afterwards.
        unsafe { CloseHandle(process) };
        result
    }

    /// Create the job and put `pid` in it.
    ///
    /// The process must still be alive. A caller that can create the process suspended should use
    /// [`Self::create`] and [`Self::assign_process`] instead, so no child code can run before the
    /// assignment.
    pub fn assign(pid: u32) -> io::Result<KillOnCloseJob> {
        let job = Self::create()?;
        job.assign_process(pid)?;
        Ok(job)
    }

    /// End every process in the job now.
    pub fn terminate(&self) -> io::Result<()> {
        // SAFETY: the handle is live for as long as `self` is.
        let accepted = unsafe { TerminateJobObject(self.0, 1) };
        if accepted == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
}

impl Drop for KillOnCloseJob {
    fn drop(&mut self) {
        // Closing the last handle is the kill for every member still in the job.
        // SAFETY: the handle came from CreateJobObjectW and is not used afterwards.
        unsafe { CloseHandle(self.0) };
    }
}

/// A Job Object that both owns the child tree and caps its memory.
///
/// This is the browse broker's OS-enforced ceiling: `JOB_OBJECT_LIMIT_JOB_MEMORY` covers the whole
/// tree (browser plus renderers) and `JOB_OBJECT_LIMIT_PROCESS_MEMORY` covers any single member,
/// while `KILL_ON_JOB_CLOSE` keeps the tree from outliving the broker. An allocation over the cap
/// fails inside the job, so a runaway page cannot take the device down with it.
pub struct MemoryLimitedJob(HANDLE);

impl MemoryLimitedJob {
    /// Create the job, set its limits, and put `pid` in it. `memory_bytes` is a per-process and
    /// per-job ceiling; the process must still be alive when this is called.
    pub fn assign(pid: u32, memory_bytes: usize) -> io::Result<MemoryLimitedJob> {
        // SAFETY: the handle is checked below and closed on every failure path.
        let job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if job == 0 {
            return Err(io::Error::last_os_error());
        }

        // SAFETY: as in `KillOnCloseJob::assign`: the struct is plain-old-data and all-zero is a
        // valid value; the fields used are set below.
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            | JOB_OBJECT_LIMIT_PROCESS_MEMORY
            | JOB_OBJECT_LIMIT_JOB_MEMORY;
        limits.ProcessMemoryLimit = memory_bytes;
        limits.JobMemoryLimit = memory_bytes;
        // SAFETY: `limits` is the struct this information class names and `cb` is its exact size.
        let set = unsafe {
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION as *const c_void,
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if set == 0 {
            let error = io::Error::last_os_error();
            // SAFETY: the job was created here and has no members yet.
            unsafe { CloseHandle(job) };
            return Err(error);
        }

        // SAFETY: the handle is checked and closed before returning.
        let process = unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, FALSE, pid) };
        if process == 0 {
            let error = io::Error::last_os_error();
            // SAFETY: same job handle as above.
            unsafe { CloseHandle(job) };
            return Err(error);
        }
        // SAFETY: both handles are live; the job outlives the assignment.
        let assigned = unsafe { AssignProcessToJobObject(job, process) };
        let result = if assigned == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        };
        // SAFETY: the process handle is not used afterwards.
        unsafe { CloseHandle(process) };
        match result {
            Ok(()) => Ok(MemoryLimitedJob(job)),
            Err(error) => {
                // SAFETY: closing a job with no member is harmless.
                unsafe { CloseHandle(job) };
                Err(error)
            }
        }
    }

    /// End every process in the job now, e.g. on idle or hard-lifetime drain.
    pub fn terminate(&self) -> io::Result<()> {
        // SAFETY: the handle is live while `self` is.
        let accepted = unsafe { TerminateJobObject(self.0, 1) };
        if accepted == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
}

impl Drop for MemoryLimitedJob {
    fn drop(&mut self) {
        // Closing the last handle kills every member still in the job.
        // SAFETY: the handle came from CreateJobObjectW and is not used afterwards.
        unsafe { CloseHandle(self.0) };
    }
}
