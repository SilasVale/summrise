//! The running processes this crate can see and end.
//!
//! Split out of the crate root as a pure move; `lib.rs` re-exports the public items so
//! `summrise_winsys::{Process, processes, terminate}` keep working.

use std::io;
use std::mem::{size_of, zeroed};

use windows_sys::Win32::Foundation::{CloseHandle, FALSE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, Thread32First, Thread32Next,
    PROCESSENTRY32W, TH32CS_SNAPPROCESS, TH32CS_SNAPTHREAD, THREADENTRY32,
};
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::Threading::{
    OpenProcess, OpenThread, ResumeThread, TerminateProcess, PROCESS_QUERY_INFORMATION,
    PROCESS_TERMINATE, PROCESS_VM_READ, THREAD_SUSPEND_RESUME,
};

/// One running process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Process {
    /// The process id.
    pub pid: u32,
    /// The executable's file name, e.g. `summrise-device.exe`.
    pub name: String,
    /// The working set in KiB, or `0` when the process could not be opened.
    pub memory_kb: u64,
}

/// Every process the caller can see, from one snapshot.
///
/// The list is the operating system's, including the processes this device did not start. A
/// caller that only wants its own filters them; hiding the rest would make the tool answer a
/// different question than the one an operator asks when a machine is slow.
pub fn processes() -> io::Result<Vec<Process>> {
    // SAFETY: the snapshot handle is checked against `INVALID_HANDLE_VALUE` before use and closed
    // on every return path below.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }

    // SAFETY: PROCESSENTRY32W is plain-old-data (integers and a u16 array), so an all-zero value is
    // valid; `dwSize` is set before the call that reads it.
    let mut entry: PROCESSENTRY32W = unsafe { zeroed() };
    entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;

    let mut found = Vec::new();
    // SAFETY: `entry` has its `dwSize` set, which is the contract Process32FirstW checks.
    let mut more = unsafe { Process32FirstW(snapshot, &mut entry) };
    while more != 0 {
        found.push(Process {
            pid: entry.th32ProcessID,
            name: name_of(&entry.szExeFile),
            memory_kb: working_set_kb(entry.th32ProcessID),
        });
        // SAFETY: same entry, filled by the previous call.
        more = unsafe { Process32NextW(snapshot, &mut entry) };
    }

    // SAFETY: the handle came from CreateToolhelp32Snapshot and is not used afterwards.
    unsafe { CloseHandle(snapshot) };
    Ok(found)
}

/// End one process. `Ok` means the operating system accepted the termination.
pub fn terminate(pid: u32) -> io::Result<()> {
    // SAFETY: the handle is checked and closed; the call takes no pointers.
    let handle = unsafe { OpenProcess(PROCESS_TERMINATE, FALSE, pid) };
    if handle == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `handle` is a live process handle with PROCESS_TERMINATE.
    let accepted = unsafe { TerminateProcess(handle, 1) };
    let result = if accepted == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    };
    // SAFETY: the handle is not used afterwards.
    unsafe { CloseHandle(handle) };
    result
}

/// Resume the initial thread of a process that was created suspended with `CREATE_SUSPENDED`.
///
/// `std::process::Child` does not expose the primary thread handle `CreateProcessW` returns, so
/// the child's thread is found by process id in a Toolhelp snapshot and resumed with
/// `ResumeThread`. This is for the spawn-in-a-job path: the caller starts the child suspended,
/// assigns it to its Job Object, and then calls this, so no code in the child can run before the
/// assignment. A process with no suspended thread of that id is reported as an error rather than
/// silently left stopped or resumed twice.
pub fn resume_suspended_process(pid: u32) -> io::Result<()> {
    // SAFETY: the snapshot handle is checked against INVALID_HANDLE_VALUE and closed below.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }

    // SAFETY: THREADENTRY32 is plain-old-data, so all-zero is valid; `dwSize` is set before use.
    let mut entry: THREADENTRY32 = unsafe { zeroed() };
    entry.dwSize = size_of::<THREADENTRY32>() as u32;
    let mut resumed = 0u32;
    // SAFETY: `entry` has `dwSize` set, which is the contract Thread32First checks.
    let mut more = unsafe { Thread32First(snapshot, &mut entry) };
    while more != 0 {
        if entry.th32OwnerProcessID == pid {
            // SAFETY: the thread id came from the snapshot; the handle is closed below.
            let thread = unsafe { OpenThread(THREAD_SUSPEND_RESUME, FALSE, entry.th32ThreadID) };
            if thread != 0 {
                // SAFETY: `thread` is live with THREAD_SUSPEND_RESUME.
                let previous = unsafe { ResumeThread(thread) };
                // SAFETY: the handle is not used afterwards.
                unsafe { CloseHandle(thread) };
                // `ResumeThread` answers the previous suspend count, or u32::MAX on failure.
                if previous != u32::MAX && previous > 0 {
                    resumed += 1;
                }
            }
        }
        // SAFETY: same entry, filled by the previous call.
        more = unsafe { Thread32Next(snapshot, &mut entry) };
    }
    // SAFETY: the handle came from CreateToolhelp32Snapshot and is not used afterwards.
    unsafe { CloseHandle(snapshot) };
    if resumed == 0 {
        return Err(io::Error::new(
            io::ErrorKind::Other,
            "the suspended process had no thread to resume",
        ));
    }
    Ok(())
}

/// The executable name from a NUL-terminated UTF-16 buffer.
fn name_of(raw: &[u16]) -> String {
    let end = raw.iter().position(|unit| *unit == 0).unwrap_or(raw.len());
    String::from_utf16_lossy(&raw[..end])
}

/// The working set in KiB, or `0` when the process cannot be opened.
fn working_set_kb(pid: u32) -> u64 {
    // SAFETY: the handle is checked and closed; the counters struct is zeroed and its `cb` set.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, FALSE, pid) };
    if handle == 0 {
        return 0;
    }

    // SAFETY: PROCESS_MEMORY_COUNTERS is plain-old-data (integers), so an all-zero value is valid;
    // `cb` is set to the struct's size before the call reads it.
    let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { zeroed() };
    counters.cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    // SAFETY: the struct is the size its `cb` declares and the handle has query rights.
    let read = unsafe { K32GetProcessMemoryInfo(handle, &mut counters, counters.cb) };
    // SAFETY: the handle is not used afterwards.
    unsafe { CloseHandle(handle) };

    if read == 0 {
        0
    } else {
        counters.WorkingSetSize as u64 / 1024
    }
}
