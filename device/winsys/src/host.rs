//! The machine facts an operator asks for: volumes, sessions, CPU and memory.
//!
//! Split out of the crate root as a pure move; `lib.rs` re-exports the public items so
//! `summrise_winsys::*` paths keep working.

use std::io;
use std::mem::{size_of, zeroed};

/// One mounted volume as the operator sees it (`C:\`).
pub struct Volume {
    pub name: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
}

/// One Windows session: a person, or the service session, and what it is doing.
pub struct Session {
    /// The session id (`WTS_SESSION_INFO.WSessionId`).
    pub id: u32,
    /// The account, when the session has one.
    pub user: Option<String>,
    /// `active`, `connected`, `disconnected`, `idle`, `listen`, or the state's numeric value.
    pub state: String,
}

/// The machine facts the console needs, gathered in one pass.
pub struct HostFacts {
    /// The real Windows version, e.g. `10.0.26100` (`RtlGetVersion`, not the manifest-dependent
    /// `GetVersionEx`, which reports 6.2 on a modern build for an unmanifested executable).
    pub os_version: String,
    /// The client release the build belongs to, e.g. `Windows 11`. Windows 10 and 11 both report a
    /// `10.0.x` version, so the build number is the only discriminator; `os_version` stays raw.
    /// Client builds only — Server 2022's 20348 would read as Windows 11.
    pub os_release: String,
    /// The NetBIOS name.
    pub machine: String,
    /// Seconds since boot.
    pub uptime_s: u64,
    pub memory_total_bytes: u64,
    pub memory_available_bytes: u64,
    /// The machine's CPU busy share over a short sample, or `None` when the counter could not be read.
    ///
    /// Sampled twice, [`CPU_SAMPLE_MS`] apart: `GetSystemTimes` reports monotonically increasing
    /// counters, so one reading says nothing and two say the share of the interval that was not idle.
    pub cpu_percent: Option<u8>,
    pub volumes: Vec<Volume>,
    pub sessions: Vec<Session>,
}

/// How long the CPU sample interval is. Long enough to average out a scheduling burst, short enough
/// that a caller waiting for the facts does not notice.
pub const CPU_SAMPLE_MS: u64 = 200;

/// Gather the host facts; a fact that cannot be read is zero, not an error, because a device that
/// answers with five of six facts is more useful than one that answers with none.
pub fn host_facts() -> io::Result<HostFacts> {
    let os_version = os_version()?;
    let os_release = os_release(&os_version).to_owned();
    Ok(HostFacts {
        os_version,
        os_release,
        machine: machine_name()?,
        uptime_s: uptime_seconds(),
        memory_total_bytes: memory().map(|(total, _)| total).unwrap_or(0),
        memory_available_bytes: memory().map(|(_, available)| available).unwrap_or(0),
        cpu_percent: cpu_percent(),
        volumes: volumes(),
        sessions: sessions(),
    })
}

/// The machine's CPU busy share over [`CPU_SAMPLE_MS`], or `None` when the counters cannot be read.
///
/// `GetSystemTimes` reports three FILE_TIME counters since boot: idle, kernel and user. Kernel time
/// INCLUDES idle time, so busy is `(kernel - idle) + user` and total is `kernel + user`.
pub fn cpu_percent() -> Option<u8> {
    use windows_sys::Win32::System::Threading::GetSystemTimes;

    /// One reading of the three counters, in 100 ns units.
    fn sample() -> Option<(u64, u64, u64)> {
        let mut idle = windows_sys::Win32::Foundation::FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let mut kernel = idle;
        let mut user = idle;
        // SAFETY: three out pointers, each valid for the call's duration.
        let ok = unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) };
        if ok == 0 {
            return None;
        }
        // FILETIME holds two 32-bit halves; the counter fits in 64 bits assembled the same way.
        let plain = |time: windows_sys::Win32::Foundation::FILETIME| {
            ((time.dwHighDateTime as u64) << 32) | time.dwLowDateTime as u64
        };
        Some((plain(idle), plain(kernel), plain(user)))
    }

    let (idle_before, kernel_before, user_before) = sample()?;
    std::thread::sleep(std::time::Duration::from_millis(CPU_SAMPLE_MS));
    let (idle_after, kernel_after, user_after) = sample()?;

    let idle = idle_after.saturating_sub(idle_before);
    // Kernel includes idle on both readings, so the subtraction is the busy part of kernel time.
    let kernel = kernel_after.saturating_sub(kernel_before);
    let user = user_after.saturating_sub(user_before);
    let total = kernel.saturating_add(user);
    if total == 0 {
        return None;
    }
    let busy = total.saturating_sub(idle);
    Some(((busy.saturating_mul(100) + total / 2) / total).min(100) as u8)
}

/// The session a process is in, which is how the device knows where its helper landed.
pub fn session_of_process(pid: u32) -> Option<u32> {
    use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;

    let mut session = 0u32;
    // SAFETY: the out pointer is valid for the call.
    let ok = unsafe { ProcessIdToSessionId(pid, &mut session) };
    (ok != 0).then_some(session)
}

/// The client Windows release a build belongs to. Windows 10 and 11 share the 10.0 major, so the
/// build is the only discriminator; an unreadable build stays the generic family rather than a guess.
pub(super) fn os_release(version: &str) -> &'static str {
    let build = version
        .rsplit('.')
        .next()
        .and_then(|part| part.parse::<u32>().ok());
    match build {
        Some(22000..) => "Windows 11",
        Some(10240..=19045) => "Windows 10",
        _ => "Windows",
    }
}

fn os_version() -> io::Result<String> {
    use windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW;

    // `RtlGetVersion` is the authoritative call; `GetVersionEx` reports 6.2 for an executable without
    // a compatibility manifest, which is every build of this binary.
    type RtlGetVersion = unsafe extern "system" fn(*mut OSVERSIONINFOW) -> i32;
    // SAFETY: OSVERSIONINFOW is plain-old-data (integers and a u16 array), so an all-zero value is
    // valid; `dwOSVersionInfoSize` is set before the call.
    let mut info: OSVERSIONINFOW = unsafe { zeroed() };
    info.dwOSVersionInfoSize = size_of::<OSVERSIONINFOW>() as u32;
    // SAFETY: `ntdll` is loaded in every process, and the symbol has the documented signature.
    unsafe {
        let module = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(windows_sys::w!(
            "ntdll.dll"
        ));
        if module == 0 {
            return Err(io::Error::last_os_error());
        }
        let Some(address) = windows_sys::Win32::System::LibraryLoader::GetProcAddress(
            module,
            c"RtlGetVersion".as_ptr() as *const u8,
        ) else {
            return Err(io::Error::last_os_error());
        };
        let rtl_get_version: RtlGetVersion = std::mem::transmute(address);
        let status = rtl_get_version(&mut info);
        if status != 0 {
            return Err(io::Error::other(format!(
                "RtlGetVersion returned {status:#x}"
            )));
        }
    }
    Ok(format!(
        "{}.{}.{}",
        info.dwMajorVersion, info.dwMinorVersion, info.dwBuildNumber
    ))
}

fn machine_name() -> io::Result<String> {
    use windows_sys::Win32::System::SystemInformation::{
        ComputerNamePhysicalDnsHostname, GetComputerNameExW,
    };

    let mut buffer = [0u16; 256];
    let mut length = buffer.len() as u32;
    // SAFETY: the buffer and its length match.
    let ok = unsafe {
        GetComputerNameExW(
            ComputerNamePhysicalDnsHostname,
            buffer.as_mut_ptr(),
            &mut length,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(String::from_utf16_lossy(&buffer[..length as usize]))
}

fn uptime_seconds() -> u64 {
    use windows_sys::Win32::System::SystemInformation::GetTickCount64;

    // SAFETY: no arguments, no pointers.
    unsafe { GetTickCount64() / 1000 }
}

fn memory() -> Option<(u64, u64)> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    // SAFETY: MEMORYSTATUSEX is plain-old-data (integers), so an all-zero value is valid;
    // `dwLength` is set to the struct's size before the call.
    let mut status: MEMORYSTATUSEX = unsafe { zeroed() };
    status.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: the structure is sized and initialized as the call expects.
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    (ok != 0).then_some((status.ullTotalPhys, status.ullAvailPhys))
}

fn volumes() -> Vec<Volume> {
    use windows_sys::Win32::Storage::FileSystem::{
        GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives,
    };
    use windows_sys::Win32::System::WindowsProgramming::{DRIVE_FIXED, DRIVE_REMOTE};

    // SAFETY: every call below takes a NUL-terminated wide string or no arguments.
    unsafe {
        let mask = GetLogicalDrives();
        let mut volumes = Vec::new();
        for index in 0..26u32 {
            if mask & (1 << index) == 0 {
                continue;
            }
            let letter = (b'A' + index as u8) as u16;
            let root = [letter, b':' as u16, b'\\' as u16, 0u16];
            let kind = GetDriveTypeW(root.as_ptr());
            if kind != DRIVE_FIXED && kind != DRIVE_REMOTE {
                continue;
            }
            let mut free = 0u64;
            let mut total = 0u64;
            if GetDiskFreeSpaceExW(root.as_ptr(), &mut free, &mut total, std::ptr::null_mut()) == 0
            {
                continue;
            }
            volumes.push(Volume {
                name: String::from_utf16_lossy(&root[..3]),
                total_bytes: total,
                free_bytes: free,
            });
        }
        volumes
    }
}

fn sessions() -> Vec<Session> {
    use windows_sys::Win32::System::RemoteDesktop::{
        WTSEnumerateSessionsW, WTSFreeMemory, WTS_CURRENT_SERVER_HANDLE, WTS_SESSION_INFOW,
    };

    let mut sessions = Vec::new();
    let mut pointer: *mut WTS_SESSION_INFOW = std::ptr::null_mut();
    let mut count = 0u32;
    // SAFETY: the call fills a newly allocated array and its count; both are released below.
    let ok =
        unsafe { WTSEnumerateSessionsW(WTS_CURRENT_SERVER_HANDLE, 0, 1, &mut pointer, &mut count) };
    if ok == 0 {
        return sessions;
    }
    for index in 0..count as usize {
        // SAFETY: the array has `count` entries.
        let info = unsafe { &*pointer.add(index) };
        let user = session_user(info.SessionId);
        sessions.push(Session {
            id: info.SessionId,
            user,
            state: state_name(info.State),
        });
    }
    // SAFETY: the pointer came from `WTSEnumerateSessionsW`.
    unsafe { WTSFreeMemory(pointer as *mut _) };
    sessions
}

fn session_user(session: u32) -> Option<String> {
    use windows_sys::Win32::System::RemoteDesktop::{
        WTSFreeMemory, WTSQuerySessionInformationW, WTSUserName, WTS_CURRENT_SERVER_HANDLE,
    };

    let mut buffer: *mut u16 = std::ptr::null_mut();
    let mut bytes = 0u32;
    // SAFETY: the call allocates the buffer and its byte length; both are released below.
    let ok = unsafe {
        WTSQuerySessionInformationW(
            WTS_CURRENT_SERVER_HANDLE,
            session,
            WTSUserName,
            &mut buffer,
            &mut bytes,
        )
    };
    if ok == 0 || buffer.is_null() || bytes == 0 {
        return None;
    }
    // SAFETY: the call above succeeded with a non-null `buffer` and `bytes` bytes allocated, so
    // `bytes / 2` u16 elements lie inside that allocation; the slice is used only before the free
    // below, and a u16 buffer is 2-byte aligned.
    let name = String::from_utf16_lossy(unsafe {
        std::slice::from_raw_parts(buffer, (bytes / 2) as usize)
    });
    // SAFETY: the buffer came from `WTSQuerySessionInformationW`.
    unsafe { WTSFreeMemory(buffer as *mut _) };
    let name = name.trim_end_matches('\0').to_owned();
    (!name.is_empty()).then_some(name)
}

fn state_name(state: windows_sys::Win32::System::RemoteDesktop::WTS_CONNECTSTATE_CLASS) -> String {
    // The numeric values are stable and documented; the names are for a human reading the console.
    match state {
        0 => "active".to_owned(),
        1 => "connected".to_owned(),
        2 => "connect-query".to_owned(),
        3 => "shadow".to_owned(),
        4 => "disconnected".to_owned(),
        5 => "idle".to_owned(),
        6 => "listen".to_owned(),
        7 => "reset".to_owned(),
        8 => "down".to_owned(),
        9 => "init".to_owned(),
        other => format!("state-{other}"),
    }
}
