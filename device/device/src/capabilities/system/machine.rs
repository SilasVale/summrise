//! The machine-facing half of the system capability: the process list, the kill, the TCP test and
//! the platform code under them.

use std::io;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

/// The most processes one listing returns. A desktop with more is unusual; a list is for a person.
pub const MAX_PROCESSES: usize = 4096;

/// The declaration's cap: the schema and this implementation read the same number.
pub use summrise_core::capabilities::system::MAX_TIMEOUT_MS;

/// One process, as the device can see it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Process {
    /// The process id.
    pub pid: u32,
    /// The executable's file name; on Unix the kernel's comm, which is at most 15 bytes.
    pub name: String,
    /// Resident memory in KiB, or `0` when the platform refused to report it.
    pub memory_kb: u64,
}

/// What a kill did, target by target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KillReport {
    /// The pids that were signalled successfully.
    pub killed: Vec<u32>,
    /// The pids that were not, with the platform's reason.
    pub failed: Vec<(u32, String)>,
}

/// The facts a TCP test established.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetReport {
    /// Every address the name resolved to, in the resolver's order.
    pub addresses: Vec<String>,
    /// The address the connection reached, or `None` when none answered.
    pub connected: Option<String>,
    /// How long the successful connection took, in milliseconds.
    pub latency_ms: Option<u64>,
    /// Why the last attempt failed, when nothing connected.
    pub error: Option<String>,
}

/// Why a system call was refused or failed.
#[derive(Debug)]
pub enum SystemError {
    /// Neither a pid nor a name was given.
    NoTarget,
    /// Both a pid and a name were given; one target, one answer.
    TwoTargets,
    /// No running process has that exact name.
    NoMatch(String),
    /// A process the operating system needs; ending it is refused by the capability, not by chance.
    Protected { pid: Option<u32>, name: String },
    /// The name resolved to no address at all.
    Unresolved(String),
    /// The host is empty or not a name/IP.
    BadHost(String),
    /// The platform refused the call.
    Io(io::Error),
}

impl std::fmt::Display for SystemError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SystemError::NoTarget => f.write_str("name a pid or a process name"),
            SystemError::TwoTargets => f.write_str("name a pid or a process name, not both"),
            SystemError::NoMatch(name) => write!(f, "no running process is named {name}"),
            SystemError::Protected { pid, name } => match pid {
                Some(pid) => write!(
                    f,
                    "PID {pid} ({name}) is a protected operating-system process; refusing to end it"
                ),
                None => write!(
                    f,
                    "{name} is a protected operating-system process; refusing to end it"
                ),
            },
            SystemError::Unresolved(host) => write!(f, "{host} did not resolve to an address"),
            SystemError::BadHost(host) => write!(f, "{host:?} is not a host name or address"),
            SystemError::Io(error) => write!(f, "{error}"),
        }
    }
}

impl From<io::Error> for SystemError {
    fn from(error: io::Error) -> SystemError {
        SystemError::Io(error)
    }
}

/// Running processes, filtered by a case-insensitive substring of the executable name.
pub fn processes(filter: Option<&str>) -> Result<Vec<Process>, SystemError> {
    let needle = filter
        .map(str::trim)
        .filter(|needle| !needle.is_empty())
        .map(str::to_lowercase);
    let mut found = platform::processes()?;
    if let Some(needle) = needle {
        found.retain(|process| process.name.to_lowercase().contains(&needle));
    }
    found.sort_by_key(|process| process.pid);
    found.truncate(MAX_PROCESSES);
    Ok(found)
}

/// The processes an operating system cannot lose: the kernel's idle/system entries and the
/// Windows session/logon services. The device refuses these by name or pid rather than relying on
/// the OS to say "access denied" after the call has already been audited as an attempt.
fn is_protected_name(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "system"
            | "system idle process"
            | "registry"
            | "memory compression"
            | "secure system"
            | "smss.exe"
            | "csrss.exe"
            | "wininit.exe"
            | "services.exe"
            | "lsass.exe"
            | "winlogon.exe"
            | "systemd"
            | "init"
            | "launchd"
            | "kthreadd"
    )
}

fn is_protected_pid(pid: u32) -> bool {
    // 0 is the idle process, 1 is init/systemd on Unix, 4 is Windows' System process. None of them
    // has a meaningful "kill" even where the kernel would answer.
    pid == 0 || pid == 1 || pid == 4
}

/// End processes by pid or by exact name (case-insensitive).
pub fn kill(pid: Option<u32>, name: Option<&str>) -> Result<KillReport, SystemError> {
    let name = name.map(str::trim).filter(|name| !name.is_empty());
    // One target, one answer: decide the shape before the protected check, so a caller that named
    // both gets the usage refusal rather than a misleading protection sentence.
    match (pid, name) {
        (Some(_), Some(_)) => return Err(SystemError::TwoTargets),
        (None, None) => return Err(SystemError::NoTarget),
        _ => {}
    }
    if let Some(pid) = pid {
        if is_protected_pid(pid) {
            return Err(SystemError::Protected {
                pid: Some(pid),
                name: "operating-system process".to_owned(),
            });
        }
    }
    if let Some(name) = name {
        if is_protected_name(name) {
            return Err(SystemError::Protected {
                pid: None,
                name: name.to_owned(),
            });
        }
    }
    let targets = match (pid, name) {
        (Some(pid), None) => vec![pid],
        (None, Some(name)) => {
            let matches: Vec<u32> = platform::processes()?
                .into_iter()
                .filter(|process| process.name.eq_ignore_ascii_case(name))
                .map(|process| process.pid)
                .collect();
            if matches.is_empty() {
                return Err(SystemError::NoMatch(name.to_owned()));
            }
            matches
        }
        _ => unreachable!("the shape was checked above"),
    };

    // A pid that names a protected process is refused even when the caller did not know its name;
    // the list is a read, not a kill, and it is already in memory for the name path.
    if let Some(pid) = pid {
        if let Ok(found) = platform::processes() {
            if let Some(process) = found.into_iter().find(|process| process.pid == pid) {
                if is_protected_name(&process.name) {
                    return Err(SystemError::Protected {
                        pid: Some(pid),
                        name: process.name,
                    });
                }
            }
        }
    }

    let mut report = KillReport {
        killed: Vec::new(),
        failed: Vec::new(),
    };
    for pid in targets {
        match platform::kill(pid) {
            Ok(()) => report.killed.push(pid),
            Err(reason) => report.failed.push((pid, reason)),
        }
    }
    Ok(report)
}

/// Resolve `host` and connect to `port`, waiting at most `timeout` in total.
pub fn net_test(host: &str, port: u16, timeout: Duration) -> Result<NetReport, SystemError> {
    let host = host.trim();
    if host.is_empty() {
        return Err(SystemError::BadHost(host.to_owned()));
    }
    let started = Instant::now();
    let addresses: Vec<SocketAddr> = (host, port)
        .to_socket_addrs()
        .map_err(|_| SystemError::Unresolved(host.to_owned()))?
        .collect();
    if addresses.is_empty() {
        return Err(SystemError::Unresolved(host.to_owned()));
    }

    let mut last_error = None;
    for address in &addresses {
        let remaining = timeout.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            break;
        }
        match TcpStream::connect_timeout(address, remaining) {
            Ok(_stream) => {
                return Ok(NetReport {
                    addresses: addresses.iter().map(SocketAddr::to_string).collect(),
                    connected: Some(address.to_string()),
                    latency_ms: Some(started.elapsed().as_millis() as u64),
                    error: None,
                })
            }
            Err(error) => last_error = Some(error.to_string()),
        }
    }

    Ok(NetReport {
        addresses: addresses.iter().map(SocketAddr::to_string).collect(),
        connected: None,
        latency_ms: None,
        error: last_error.or_else(|| Some("the timeout expired before an attempt".to_owned())),
    })
}

/// The platform half: one implementation per target, both safe (`nix` on Unix, `summrise-winsys`
/// on Windows), so this module stays inside the crate's `#![forbid(unsafe_code)]`.
#[cfg(unix)]
mod platform {
    use super::{Process, SystemError};

    /// `/proc/<pid>/stat`, the field order the kernel documents: the comm sits in parentheses and
    /// the resident set size is field 24 (1-based) — index 21 after the closing parenthesis.
    pub(super) fn processes() -> Result<Vec<Process>, SystemError> {
        let mut found = Vec::new();
        for entry in std::fs::read_dir("/proc").map_err(SystemError::Io)? {
            let entry = entry.map_err(SystemError::Io)?;
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<u32>().ok())
            else {
                continue;
            };
            if let Some(process) = one(pid) {
                found.push(process);
            }
        }
        Ok(found)
    }

    fn one(pid: u32) -> Option<Process> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let open = stat.find('(')?;
        let close = stat.rfind(')')?;
        let name = stat[open + 1..close].to_owned();
        let fields: Vec<&str> = stat[close + 2..].split_whitespace().collect();
        let resident_pages: u64 = fields.get(21)?.parse().ok()?;
        Some(Process {
            pid,
            name,
            // Linux's page is 4 KiB; the field is in pages, and KiB is what an operator reads.
            memory_kb: resident_pages * 4,
        })
    }

    pub(super) fn kill(pid: u32) -> Result<(), String> {
        use nix::sys::signal::{kill, Signal};
        use nix::unistd::Pid;

        if pid == std::process::id() {
            return Err("the device's own process".to_owned());
        }
        kill(Pid::from_raw(pid as i32), Signal::SIGKILL).map_err(|error| error.to_string())
    }
}

#[cfg(windows)]
mod platform {
    use super::{Process, SystemError};

    pub(super) fn processes() -> Result<Vec<Process>, SystemError> {
        let found = summrise_winsys::processes().map_err(SystemError::Io)?;
        Ok(found
            .into_iter()
            .map(|process| Process {
                pid: process.pid,
                name: process.name,
                memory_kb: process.memory_kb,
            })
            .collect())
    }

    pub(super) fn kill(pid: u32) -> Result<(), String> {
        if pid == std::process::id() {
            return Err("the device's own process".to_owned());
        }
        summrise_winsys::terminate(pid).map_err(|error| error.to_string())
    }
}
