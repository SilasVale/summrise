//! Native role admission and lifetime, anchored to the in-session shell process. The pinned
//! shell handle is opened once from snapshot identity and never reopened by PID.
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, FILETIME, HANDLE, INVALID_HANDLE_VALUE,
    WAIT_TIMEOUT,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, GetProcessTimes, OpenProcess, QueryFullProcessImageNameW,
    WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
};

struct Handle(HANDLE);
// SAFETY: a Win32 HANDLE is a process-wide value with no thread affinity, and `Handle` is its sole
// owner (not Copy or Clone): moving it to another thread moves the one responsibility to close it,
// and `Drop` calls CloseHandle exactly once when that owner goes away.
unsafe impl Send for Handle {}
// SAFETY: the only operations available through `&Handle` are Win32 calls that read the handle
// (`WaitForSingleObject` in `watch`), which the kernel permits from several threads at once;
// CloseHandle needs `&mut self` via Drop, so it cannot race a borrow.
unsafe impl Sync for Handle {}
impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: `self.0` is an owned, open handle (every `Handle` is built from a successful
        // Create*/Open* call) and `Drop` runs once, so the handle is closed exactly once and is
        // never used afterwards.
        unsafe {
            CloseHandle(self.0);
        }
    }
}

pub struct PinnedShell {
    handle: Handle,
}
fn denied() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "helper owner identity unavailable",
    )
}
fn created(handle: HANDLE) -> io::Result<u64> {
    // SAFETY: FILETIME is plain-old-data (two u32 fields), so an all-zero value is valid; the
    // call below overwrites it.
    let mut creation: FILETIME = unsafe { std::mem::zeroed() };
    let mut exit = creation;
    let mut kernel = creation;
    let mut user = creation;
    // SAFETY: `handle` is an open process handle with at least PROCESS_QUERY_LIMITED_INFORMATION
    // (what this call needs) that the caller keeps alive, and the four out-pointers are valid
    // FILETIME locals.
    if unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(((creation.dwHighDateTime as u64) << 32) | creation.dwLowDateTime as u64)
}
pub fn session_id() -> io::Result<u32> {
    let mut session = 0;
    // SAFETY: the process id is this process's own, and `session` is a live out-parameter; the
    // call only writes it on success.
    if unsafe { ProcessIdToSessionId(std::process::id(), &mut session) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(session)
}
impl PinnedShell {
    /// Pin the in-session shell: a live process, in this helper's session, whose full image path
    /// is exactly `expected_image` (the install root's `summrise-shell.exe`) and which was
    /// created no later than this helper.
    ///
    /// The creator parent is deliberately NOT consulted. The launcher that spawns this helper is
    /// a one-shot process: it exits as soon as the shell starts, and anchoring the helper's life
    /// to it would end the helper with the launcher. The trust anchor is the shell process the
    /// launch already started in this session (the same process that holds the
    /// `Local\SummriseShell` lease): it is the only process whose lifetime the helper shares,
    /// and a spoofed parent chain gains nothing because no parent is ever looked at. The scan
    /// identity is the snapshot row plus the full-image check below, exactly as the old
    /// parent pin verified its candidate; the handle is opened once here and never reopened.
    pub fn discover(
        expected_image: &Path,
        expected_session: u32,
        own_created_at: u64,
    ) -> io::Result<Self> {
        if expected_session == 0 {
            return Err(denied());
        }
        let expected_name = expected_image
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(denied)?
            .to_owned();
        let expected = std::fs::canonicalize(expected_image)?;
        // SAFETY: no arguments; the returned handle is checked against INVALID_HANDLE_VALUE and,
        // when valid, takes ownership through `Handle` below.
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let snapshot = Handle(snapshot);
        // SAFETY: PROCESSENTRY32W is plain-old-data (integers and a u16 array), so zero is a valid
        // value; `dwSize` is set before the call, as the API requires.
        let mut row: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        row.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        // SAFETY: `snapshot.0` is a live snapshot handle and `row` is a valid PROCESSENTRY32W whose
        // `dwSize` names its own size; the call only writes into it.
        let mut found = unsafe { Process32FirstW(snapshot.0, &mut row) };
        while found != 0 {
            let pid = row.th32ProcessID;
            let name = String::from_utf16_lossy(&row.szExeFile);
            let name = name.split('\0').next().unwrap_or("").to_owned();
            if pid != std::process::id() && name.eq_ignore_ascii_case(&expected_name) {
                if let Some(shell) =
                    Self::verify_candidate(pid, &expected, expected_session, own_created_at)
                {
                    return Ok(shell);
                }
            }
            // SAFETY: as above: live snapshot handle and a valid, size-initialized row.
            found = unsafe { Process32NextW(snapshot.0, &mut row) };
        }
        Err(denied())
    }
    /// Open one snapshot candidate and verify the full pin predicate against it: same session,
    /// created no later than this helper, still alive, and full image exactly the expected
    /// shell path. Any failed check is a rejected candidate (`None`), not a fatal error: a
    /// dying earlier shell must not mask the live one the scan reaches next.
    fn verify_candidate(
        pid: u32,
        expected: &Path,
        expected_session: u32,
        own_created_at: u64,
    ) -> Option<Self> {
        // SAFETY: `pid` is a process id from the snapshot; OpenProcess either returns a valid
        // handle (taken into `Handle` below) or 0, which is checked. No pointer is involved.
        let raw = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                0,
                pid,
            )
        };
        if raw == 0 {
            return None;
        }
        let handle = Handle(raw);
        let mut session = 0;
        let mut image = [0u16; 32768];
        let mut len = image.len() as u32;
        // SAFETY: `handle.0` is a live process handle with PROCESS_QUERY_LIMITED_INFORMATION,
        // `image` is a 32 KiB buffer and `len` starts as its length in UTF-16 units, which is
        // exactly the capacity the call is told it has.
        let queried =
            unsafe { QueryFullProcessImageNameW(handle.0, 0, image.as_mut_ptr(), &mut len) };
        // SAFETY: `pid` is a process id from the snapshot (the OS validates it) and
        // `session` is a live out-parameter.
        let in_session =
            unsafe { ProcessIdToSessionId(pid, &mut session) } != 0 && session == expected_session;
        // SAFETY: `handle.0` was opened with PROCESS_SYNCHRONIZE and is still owned here; a
        // zero timeout makes this a non-blocking state read.
        let alive = unsafe { WaitForSingleObject(handle.0, 0) } == WAIT_TIMEOUT;
        let created_ok = matches!(created(handle.0), Ok(at) if at <= own_created_at);
        if queried == 0 || !in_session || !alive || !created_ok {
            return None;
        }
        let actual = std::fs::canonicalize(PathBuf::from(String::from_utf16_lossy(
            &image[..len as usize],
        )))
        .ok()?;
        if !actual
            .as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(&expected.as_os_str().to_string_lossy())
        {
            return None;
        }
        Some(Self { handle })
    }
    pub fn watch(self: Arc<Self>) -> io::Result<()> {
        std::thread::Builder::new()
            .name("helper-shell".into())
            .spawn(move || {
                // SAFETY: the closure owns an `Arc` clone of `self`, so the handle stays open for
                // this wait; INFINITE waits for the shell process to exit, and the return value is
                // deliberately ignored because either outcome means this helper should exit.
                unsafe {
                    WaitForSingleObject(self.handle.0, u32::MAX);
                }
                // Independent of lease waits, token reads, and pending HTTP/capture I/O. Only this
                // process exits; browser descendants keep their own lifetime and profile.
                crate::note("helper role: shell exited");
                std::process::exit(0);
            })?;
        Ok(())
    }
}

pub fn production_lease_name() -> Vec<u16> {
    wide("Local\\SummriseShell")
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
pub struct RoleLease {
    _handle: Handle,
}
impl RoleLease {
    pub fn acquire(name: &[u16], timeout: Duration) -> io::Result<Option<Self>> {
        if name.last() != Some(&0) || name[..name.len().saturating_sub(1)].contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid lease name",
            ));
        }
        let deadline = Instant::now() + timeout;
        loop {
            // SAFETY: `name` was validated above to be NUL-terminated with no interior NUL, so it
            // is a valid C string; a NULL security descriptor is documented as allowed.
            let raw = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
            // SAFETY: no arguments; called immediately after the Win32 call whose error it reads,
            // before any other call can overwrite the thread's last-error value.
            let error = unsafe { GetLastError() };
            if raw == 0 {
                return Err(io::Error::from_raw_os_error(error as i32));
            }
            let handle = Handle(raw);
            if error != ERROR_ALREADY_EXISTS {
                return Ok(Some(Self { _handle: handle }));
            }
            // Old trays create an unowned mutex: acquiring it would admit two owners. The name's
            // existence is the lease. Close every competing handle before waiting for its removal.
            drop(handle);
            if Instant::now() >= deadline {
                return Ok(None);
            }
            std::thread::sleep(
                Duration::from_millis(100).min(deadline.saturating_duration_since(Instant::now())),
            );
        }
    }
}

enum RegistrationSource {
    Production,
    #[cfg(test)]
    Fixture(crate::helper_runtime::RegistrationConfig),
}
pub struct RoleContext {
    registration: RegistrationSource,
    lease: Vec<u16>,
    shell_image: PathBuf,
}
impl RoleContext {
    fn production() -> io::Result<Self> {
        let image = std::env::current_exe()?;
        let root = image.parent().ok_or_else(denied)?;
        Ok(Self {
            registration: RegistrationSource::Production,
            lease: production_lease_name(),
            shell_image: root.join("summrise-shell.exe"),
        })
    }
    #[cfg(test)]
    pub fn fixture(root: &Path, run_id: &str, device_addr: &str) -> io::Result<Self> {
        if run_id.is_empty()
            || !run_id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        {
            return Err(denied());
        }
        let root = std::fs::canonicalize(root)?;
        let addr: std::net::SocketAddr = device_addr.parse().map_err(|_| denied())?;
        if !addr.ip().is_loopback() {
            return Err(denied());
        }
        Ok(Self {
            registration: RegistrationSource::Fixture(crate::helper_runtime::RegistrationConfig {
                token_file: root.join("token.fixture"),
                device_addr: addr.to_string(),
                interval: Duration::from_millis(100),
            }),
            lease: wide(&format!("Local\\SummriseHelperFixture.{run_id}.Shell")),
            shell_image: root.join("summrise-shell.exe"),
        })
    }
}
pub fn run() -> i32 {
    match RoleContext::production() {
        Ok(context) => run_in_context(context),
        Err(_) => 77,
    }
}
fn pin(shell_image: &Path) -> io::Result<Arc<PinnedShell>> {
    let session = session_id()?;
    // SAFETY: GetCurrentProcess returns a pseudo-handle for this process that stays valid for the
    // process lifetime and must not be closed; `created` only queries it.
    let shell = PinnedShell::discover(
        shell_image,
        session,
        created(unsafe { GetCurrentProcess() })?,
    )?;
    Ok(Arc::new(shell))
}
pub fn run_in_context(context: RoleContext) -> i32 {
    let shell = match pin(&context.shell_image) {
        Ok(s) => s,
        Err(_) => return 77,
    };
    run_pinned(context, shell)
}
#[cfg(test)]
pub fn run_fixture(context: RoleContext) -> i32 {
    run_in_context(context)
}
fn run_pinned(context: RoleContext, shell: Arc<PinnedShell>) -> i32 {
    if shell.watch().is_err() {
        return 70;
    }
    if std::thread::Builder::new()
        .name("helper-stdin".into())
        .spawn(|| {
            let mut buffer = [0; 256];
            while matches!(io::stdin().read(&mut buffer), Ok(n) if n > 0) {}
            crate::note("helper role: stdin ended");
            std::process::exit(0);
        })
        .is_err()
    {
        return 70;
    }
    // Production does not compete for the shell lease: the tray already holds it, and the pin
    // above anchored this helper's life to that lease-holding shell process, so acquiring the
    // same mutex here would only race the tray for it (and lose eight seconds doing so). The
    // fixture keeps the acquire: its per-run lease is the harness-held conflict surface the
    // lifecycle cases exercise.
    let _lease: Option<RoleLease> = match &context.registration {
        RegistrationSource::Production => None,
        #[cfg(test)]
        RegistrationSource::Fixture(_) => Some(
            match RoleLease::acquire(&context.lease, Duration::from_secs(8)) {
                Ok(Some(l)) => l,
                Ok(None) => return 73,
                Err(_) => return 70,
            },
        ),
    };
    // Resolve production port/config I/O only after both independent lifetime watchers are armed.
    // A supplied fixture configuration has its own variant and can never fall back to production.
    let config = match context.registration {
        RegistrationSource::Production => crate::helper_runtime::RegistrationConfig::production(),
        #[cfg(test)]
        RegistrationSource::Fixture(config) => config,
    };
    let _registration = match crate::helper_runtime::Registration::start(config) {
        Ok(r) => r,
        Err(_) => return 70,
    };
    if io::stdout()
        .write_all(b"ready\n")
        .and_then(|_| io::stdout().flush())
        .is_err()
    {
        return 70;
    }
    crate::note(&format!(
        "helper role: ready pid={} session={}",
        std::process::id(),
        session_id().unwrap_or(0)
    ));
    loop {
        std::thread::park();
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// A name owned by this process and this test: the mutex namespace is shared by every test
    /// thread (and every process in the session), so a fixed name would couple the tests.
    fn test_lease_name(tag: &str) -> Vec<u16> {
        wide(&format!(
            "Local\\SummriseShell.LeaseTest.{}.{tag}",
            std::process::id()
        ))
    }

    /// **THE LEASE IS THE SINGLE-INSTANCE DECISION: ONE OWNER, THEN A HANDOFF.** A second acquire
    /// is refused while the first handle lives (bounded by its timeout), and the name is free the
    /// moment the owner drops it.
    #[test]
    fn one_owner_then_a_handoff() {
        let name = test_lease_name("handoff");
        let first = RoleLease::acquire(&name, Duration::ZERO)
            .expect("the name is well formed")
            .expect("the first acquire owns the lease");
        let started = Instant::now();
        let second = RoleLease::acquire(&name, Duration::from_millis(100))
            .expect("a competing acquire is not an error");
        let waited = started.elapsed();
        assert!(second.is_none(), "a second owner must not be admitted");
        assert!(
            waited >= Duration::from_millis(100),
            "the timeout is honoured: {waited:?}"
        );
        assert!(
            waited < Duration::from_secs(2),
            "the wait is bounded: {waited:?}"
        );
        drop(first);
        assert!(
            RoleLease::acquire(&name, Duration::ZERO)
                .expect("the released name is well formed")
                .is_some(),
            "the lease is handed off after the owner drops it"
        );
    }

    /// **A MALFORMED NAME IS AN ERROR, NOT A LEASE.** The name reaches `CreateMutexW` as a C
    /// string, so an unterminated name or one with an inner NUL must be refused before the call.
    #[test]
    fn a_malformed_name_is_refused() {
        let unterminated: Vec<u16> = "Local\\SummriseShell.LeaseTest".encode_utf16().collect();
        assert!(RoleLease::acquire(&unterminated, Duration::ZERO).is_err());
        let inner_nul: [u16; 4] = [u16::from(b'L'), 0, u16::from(b'x'), 0];
        assert!(RoleLease::acquire(&inner_nul, Duration::ZERO).is_err());
    }
}
