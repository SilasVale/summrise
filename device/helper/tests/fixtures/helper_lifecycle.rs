//! Non-shipped executable fixture. Build only this final target with `--cfg test`.
//! All alternate token/registrar/lease inputs are constructed by cfg(test) shared factories.
//!
//! SAFETY (file-level, per r48 audit I3): the unsafe blocks here follow two
//! patterns. (1) `slice::from_raw_parts(sessions, count)` over the buffer
//! `WTSEnumerateSessions` returned, null-checked first and borrowed only
//! until the matching `WTSFreeMemory`. (2) The `EnumWindows` callback casts
//! its `lParam` back to `&mut (u32, usize)` naming a stack tuple in the
//! synchronous caller, which outlives the enumeration. This fixture is
//! test-only and never shipped; do not copy these patterns into shipped
//! code without the per-block SAFETY the shipped crates carry.
#![cfg_attr(windows, windows_subsystem = "windows")]
#[cfg(all(windows, test))]
#[path = "../../src/helper.rs"]
mod helper;
#[cfg(all(windows, test))]
#[path = "../../src/helper_role.rs"]
mod helper_role;
#[cfg(all(windows, test))]
#[path = "../../src/helper_runtime.rs"]
mod helper_runtime;
#[cfg(all(windows, test))]
#[path = "../../src/layout.rs"]
mod layout;
#[cfg(all(windows, test))]
#[path = "../../src/logging.rs"]
mod logging;
#[cfg(all(windows, test))]
#[path = "../../src/port.rs"]
mod port;
#[cfg(all(windows, test))]
pub use logging::note;

#[cfg(not(all(windows, test)))]
fn main() {
    eprintln!(
        "helper-lifecycle requires Windows and final-target --cfg test; no native cases executed"
    );
    std::process::exit(1);
}
#[cfg(all(windows, test))]
fn main() {
    let result = fixture::entry();
    if let Err(error) = result {
        if let Ok(exe) = std::env::current_exe() {
            let root = exe.parent().unwrap();
            let _ = std::fs::write(root.join("fixture-failure.txt"), error.to_string());
        }
        std::process::exit(fixture::failure_exit(error.as_ref()));
    }
}
#[cfg(all(windows, test))]
mod fixture {
    use super::helper_role::{self, RoleContext, RoleLease};
    use std::fs::{self, OpenOptions};
    use std::io::{self, Read, Seek, SeekFrom, Write};
    use std::net::{TcpListener, TcpStream};
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    };
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, TerminateProcess,
        WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        PROCESS_TERMINATE,
    };
    type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;
    #[derive(Debug)]
    struct NsisSuiteError {
        message: String,
        fixture_error: bool,
    }
    impl std::fmt::Display for NsisSuiteError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(&self.message)
        }
    }
    impl std::error::Error for NsisSuiteError {}
    pub fn failure_exit(error: &(dyn std::error::Error + 'static)) -> i32 {
        if error
            .downcast_ref::<NsisSuiteError>()
            .is_some_and(|error| error.fixture_error)
        {
            2
        } else {
            1
        }
    }
    fn nsis_infrastructure_error(error: impl std::fmt::Display) -> Box<dyn std::error::Error> {
        Box::new(NsisSuiteError {
            message: error.to_string(),
            fixture_error: true,
        })
    }
    fn check(ok: bool, message: &str) -> Result {
        if ok {
            Ok(())
        } else {
            Err(message.into())
        }
    }
    fn root_of(exe: &Path) -> &Path {
        if exe
            .parent()
            .unwrap()
            .file_name()
            .is_some_and(|n| n == "desktop")
        {
            exe.parent().unwrap().parent().unwrap()
        } else {
            exe.parent().unwrap()
        }
    }
    /// Defence in depth: the runner enforces this path, but the driver must not
    /// silently operate on an arbitrary root if it is invoked directly.
    fn check_private_root(root: &Path) -> Result {
        let leaf = root
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        let run_id = leaf.strip_prefix("round27-").unwrap_or("");
        let parent = root
            .parent()
            .and_then(|path| path.file_name())
            .and_then(|name| name.to_str())
            .unwrap_or("");
        check(
            !run_id.is_empty()
                && run_id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
                && parent.eq_ignore_ascii_case("SummriseHelperFixture"),
            "driver is not running from a private round27 fixture root",
        )
    }
    fn inputs(root: &Path) -> Result<serde_json::Value> {
        Ok(serde_json::from_slice(&fs::read(
            root.join("fixture-inputs.json"),
        )?)?)
    }
    fn context(root: &Path) -> Result<RoleContext> {
        let i = inputs(root)?;
        Ok(RoleContext::fixture(
            root,
            i["run_id"].as_str().ok_or("run id")?,
            i["device_addr"].as_str().ok_or("address")?,
        )?)
    }
    pub fn entry() -> Result {
        let exe = fs::canonicalize(std::env::current_exe()?)?;
        let root = root_of(&exe).to_path_buf();
        // Copied images live in per-case subdirectories; only the staged driver
        // itself is required to sit at the runner's private root.
        if exe
            .file_name()
            .unwrap()
            .eq_ignore_ascii_case("helper-lifecycle.exe")
        {
            check_private_root(&root)?;
        }
        let args: Vec<String> = std::env::args().skip(1).collect();
        if exe
            .file_name()
            .unwrap()
            .eq_ignore_ascii_case("summrise-helper.exe")
        {
            if !args.is_empty() {
                std::process::exit(64);
            }
            std::process::exit(helper_role::run_fixture(context(&root)?));
        }
        if args.first().is_some_and(|s| s == "--identity-probe") {
            let expected = PathBuf::from(args.get(1).ok_or("expected private parent image")?);
            let session = helper_role::session_id()?;
            let creation = process_record(std::process::id(), &exe)?["created"]
                .as_u64()
                .ok_or("own creation")?;
            // The ONLY owner path: the creator parent is the pinned image. The probe's parent is
            // the in-session `desktop\SummriseDesktop.exe` passed as `expected`.
            check(
                helper_role::PinnedParent::discover(&expected, session, creation).is_ok(),
                "actual parent identity refused",
            )?;
            check(
                helper_role::PinnedParent::discover(&expected, 0, creation).is_err(),
                "session0 parent admitted",
            )?;
            check(
                helper_role::PinnedParent::discover(&expected, session + 1, creation).is_err(),
                "wrong session parent admitted",
            )?;
            check(
                helper_role::PinnedParent::discover(&expected, session, 0).is_err(),
                "recycled/newer parent admitted",
            )?;
            check(
                helper_role::PinnedParent::discover(&exe, session, creation).is_err(),
                "wrong parent image admitted",
            )?;
            return Ok(());
        }
        if exe.file_name().unwrap() == "sentinel.exe"
            && args
                .iter()
                .any(|s| s.starts_with("--remote-debugging-port="))
        {
            fs::write(
                root.join("browser-started.pid"),
                std::process::id().to_string(),
            )?;
            loop {
                std::thread::sleep(Duration::from_secs(1));
            }
        }
        if args.first().is_some_and(|s| s == "--command") {
            return command_shim(&args[1..]);
        }
        if args.first().is_some_and(|s| s == "--sentinel") {
            let _held = args
                .get(1)
                .map(|p| OpenOptions::new().read(true).share_mode(1).open(p))
                .transpose()?;
            loop {
                std::thread::sleep(Duration::from_secs(1));
            }
        }
        if args.first().is_some_and(|s| s == "--owner") {
            return owner(&root, args.get(1).map(String::as_str).unwrap_or("wait"));
        }
        if args.first().is_some_and(|s| s == "--eligible-sessions") {
            use windows_sys::Win32::System::RemoteDesktop::{
                WTSEnumerateSessionsW, WTSFreeMemory, WTSQueryUserToken, WTS_CURRENT_SERVER_HANDLE,
                WTS_SESSION_INFOW,
            };
            let mut sessions: *mut WTS_SESSION_INFOW = std::ptr::null_mut();
            let mut count = 0;
            check(
                // SAFETY: `sessions` and `count` are valid stack out-parameters; success is checked before either is read, and the array allocated here is freed exactly once by `WTSFreeMemory` below.
                unsafe {
                    WTSEnumerateSessionsW(
                        WTS_CURRENT_SERVER_HANDLE,
                        0,
                        1,
                        &mut sessions,
                        &mut count,
                    )
                } != 0,
                "WTS enumeration unavailable",
            )?;
            let mut eligible = Vec::new();
            let rows = if sessions.is_null() {
                &[][..]
            } else {
                // SAFETY: reached only after a successful enumeration (checked above) with `sessions` non-null (null takes the empty-slice branch); `count` is the API-reported entry count for that allocation, which is not mutated and stays alive until `WTSFreeMemory` after the loop.
                unsafe { std::slice::from_raw_parts(sessions, count as usize) }
            };
            for session in rows {
                if !matches!(session.State, 0 | 1 | 4) {
                    continue;
                }
                let mut token: HANDLE = 0;
                // SAFETY: `token` is a valid stack out-parameter initialized to 0; on success it holds an owned handle that the branch below closes.
                if unsafe { WTSQueryUserToken(session.SessionId, &mut token) } != 0 {
                    eligible
                        .push(serde_json::json!({"id":session.SessionId,"state":session.State}));
                    // SAFETY: `token` is the owned handle from the successful `WTSQueryUserToken` above; it is closed exactly once here and never used afterward.
                    unsafe {
                        CloseHandle(token);
                    }
                }
            }
            // SAFETY: `sessions` is the allocation returned by the checked `WTSEnumerateSessionsW` above (null if the API returned none, which `WTSFreeMemory` accepts), freed exactly once here after `rows` is done being read.
            unsafe {
                WTSFreeMemory(sessions.cast());
            }
            fs::write(
                root.join("eligible-sessions.json"),
                serde_json::to_vec(&eligible)?,
            )?;
            return Ok(());
        }
        if args.first().is_some_and(|s| s == "--system-checks") {
            check(
                helper_role::session_id()? == 0,
                "system-checks requires actual session 0; interactive suite remains separate",
            )?;
            let mut results = Vec::new();
            match args.get(1).map(String::as_str) {
                None => {
                    strict_cases(&exe, &root, &mut results)?;
                    nsis_cases(&exe, &root, &mut results)?;
                }
                Some("--nsis-missing-only") if args.len() == 2 => {
                    nsis_missing_cases(&exe, &root, &mut results)?;
                }
                Some("--nsis-recovery-green") if args.len() == 2 => {
                    nsis_recovery_green_cases(&exe, &root, &mut results)?;
                }
                _ => return Err("unknown system fixture mode".into()),
            }
            fs::write(
                root.join("system-results.json"),
                serde_json::to_vec_pretty(&results)?,
            )?;
            return Ok(());
        }
        // The isolated interactive driver is staged where the installed surface lives:
        // `desktop\SummriseDesktop.exe` under the private root. Its owner children are copies of
        // the same driver under `desktop\` (or `summrise-helper.exe` for the shared role).
        check(
            args.is_empty()
                && exe
                    .file_name()
                    .unwrap()
                    .eq_ignore_ascii_case("SummriseDesktop.exe")
                && exe
                    .parent()
                    .and_then(|parent| parent.file_name())
                    .is_some_and(|name| name == "desktop"),
            "unknown fixture command",
        )?;
        check(
            helper_role::session_id()? != 0,
            "interactive fixture requires a nonzero session",
        )?;
        let mut results = Vec::new();
        interactive_cases(&exe, &root, &mut results)?;
        fs::write(
            root.join("interactive-results.json"),
            serde_json::to_vec_pretty(&results)?,
        )?;
        Ok(())
    }
    /// Stage the installed layout: the helper and its ONLY owner, `desktop\SummriseDesktop.exe`.
    /// A case whose owner is missing is staged separately and must refuse with 77.
    fn layout(exe: &Path, root: &Path, label: &str, addr: &str) -> Result<PathBuf> {
        let dir = root.join(label);
        fs::create_dir(&dir)?;
        let desktop = dir.join("desktop");
        fs::create_dir(&desktop)?;
        let owner = desktop.join("SummriseDesktop.exe");
        fs::copy(exe, owner)?;
        for path in [
            dir.join("summrise-helper.exe"),
            dir.join("fixture-control.exe"),
            dir.join("sentinel.exe"),
        ] {
            fs::copy(exe, path)?;
        }
        let run_id = format!("r27-{}-{label}", std::process::id());
        fs::write(
            dir.join("fixture-inputs.json"),
            serde_json::to_vec(&serde_json::json!({ "run_id": run_id, "device_addr": addr }))?,
        )?;
        fs::write(dir.join("token.fixture"), "private-fixture-token")?;
        Ok(dir)
    }
    fn cmd(exe: &Path, root: &Path) -> Command {
        let mut command = Command::new(exe);
        command
            .current_dir(root)
            .env("LOCALAPPDATA", root.join("profile"))
            .env("SUMMRISE_CHROME", root.join("sentinel.exe"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }
    fn wait(child: &mut Child, budget: Duration) -> Result<i32> {
        let until = Instant::now() + budget;
        loop {
            if let Some(code) = child.try_wait()? {
                return Ok(code.code().unwrap_or(-1));
            }
            check(Instant::now() < until, "child exit deadline")?;
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    fn strict_cases(exe: &Path, root: &Path, results: &mut Vec<String>) -> Result {
        // Desktop payload present, but the helper's parent is this driver (`summrise-helper.exe`'s
        // parent is the fixture process, not `desktop\SummriseDesktop.exe`): no admissible owner,
        // so the matrix refuses 77 for no args and 64 for bad args before lease/registration.
        let dir = layout(exe, root, "strict", "127.0.0.1:9")?;
        fs::remove_file(dir.join("token.fixture"))?;
        for args in [vec!["--unknown"], vec!["--helper"], vec![]] {
            let mut child = cmd(&dir.join("summrise-helper.exe"), &dir)
                .args(&args)
                .spawn()?;
            let expected = if args.is_empty() { 77 } else { 64 };
            check(
                wait(&mut child, Duration::from_secs(5))? == expected,
                "strict helper argv/foreign-parent refusal",
            )?;
        }
        check(
            !dir.join("token.fixture").exists(),
            "refusal touched private credential",
        )?;
        check(
            !dir.join("profile").exists(),
            "refusal created a UI/browser profile",
        )?;
        let run_id = format!("r27-{}-strict", std::process::id());
        let lease_name: Vec<u16> = format!("Local\\SummriseHelperFixture.{run_id}.Shell")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        check(
            RoleLease::acquire(&lease_name, Duration::ZERO)?.is_some(),
            "refused helper with a foreign parent took or leaked the per-run lease",
        )?;
        // No Electron owner at all (stale layout: helper without `desktop\`): the old Rust-fallback
        // admission path is gone, so this is the same 77 refusal, not a shell pin.
        let no_owner = root.join("strict-no-owner");
        fs::create_dir(&no_owner)?;
        for path in [
            no_owner.join("summrise-helper.exe"),
            no_owner.join("fixture-control.exe"),
            no_owner.join("sentinel.exe"),
        ] {
            fs::copy(exe, path)?;
        }
        fs::write(
            no_owner.join("fixture-inputs.json"),
            serde_json::to_vec(&serde_json::json!({
                "run_id": format!("r27-{}-strict-no-owner", std::process::id()),
                "device_addr": "127.0.0.1:9"
            }))?,
        )?;
        for args in [vec!["--unknown"], vec!["--helper"], vec![]] {
            let mut child = cmd(&no_owner.join("summrise-helper.exe"), &no_owner)
                .args(&args)
                .spawn()?;
            let expected = if args.is_empty() { 77 } else { 64 };
            check(
                wait(&mut child, Duration::from_secs(5))? == expected,
                "strict helper argv/no-owner refusal",
            )?;
        }
        let no_owner_run_id = format!("r27-{}-strict-no-owner", std::process::id());
        let no_owner_lease: Vec<u16> =
            format!("Local\\SummriseHelperFixture.{no_owner_run_id}.Shell")
                .encode_utf16()
                .chain(Some(0))
                .collect();
        check(
            RoleLease::acquire(&no_owner_lease, Duration::ZERO)?.is_some(),
            "no-owner helper took or leaked the per-run lease",
        )?;
        check(
            !no_owner.join("token.fixture").exists(),
            "no-owner refusal touched private credential",
        )?;
        check(
            !no_owner.join("profile").exists(),
            "no-owner refusal created a UI/browser profile",
        )?;
        // Wrong image is also tested interactively and in `helper_role`'s unit tests.
        results.push(
            "strict argv64 and foreign-parent/no-owner 77 for the Electron-only helper: passed; no token/profile/listener/lease admission"
                .into(),
        );
        Ok(())
    }
    fn ready(child: &mut Child) -> Result {
        let stdout = child.stdout.take().ok_or("stdout")?;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let mut reader = io::BufReader::new(stdout);
            use io::BufRead;
            let _ = reader.read_line(&mut line);
            let _ = tx.send(line);
        });
        check(
            rx.recv_timeout(Duration::from_secs(10))? == "ready\n",
            "native ready protocol",
        )
    }
    fn owner(root: &Path, mode: &str) -> Result {
        let mut child = cmd(&root.join("summrise-helper.exe"), root).spawn()?;
        if mode == "conflict" {
            check(
                wait(&mut child, Duration::from_secs(10))? == 73,
                "still-live owner must conflict after bounded handoff",
            )?;
            return Ok(());
        }
        // This owner is the real canonical private Electron image; its OS child is the shared role.
        ready(&mut child)?;
        fs::write(root.join("helper.pid"), child.id().to_string())?;
        if mode == "eof" {
            child.stdin.take();
            check(wait(&mut child, Duration::from_secs(5))? == 0, "EOF exit")?;
            return Ok(());
        }
        fs::write(root.join("owner-ready"), b"ready")?;
        let mut byte = [0; 1];
        let _ = io::stdin().read(&mut byte);
        // Drop owner without dropping helper stdin first: forced owner death covers native handle wait.
        std::process::exit(0);
    }
    fn await_file(path: &Path) -> Result<String> {
        let until = Instant::now() + Duration::from_secs(12);
        loop {
            if let Ok(value) = fs::read_to_string(path) {
                return Ok(value);
            }
            check(Instant::now() < until, "fixture file deadline")?;
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    fn process_record(pid: u32, image: &Path) -> Result<serde_json::Value> {
        // SAFETY: a plain pid value is passed and no pointers are involved; the returned handle is checked non-null before any use below.
        let handle = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE,
                0,
                pid,
            )
        };
        check(handle != 0, "open owned process")?;
        let record = identify(handle, pid, image);
        // SAFETY: `handle` passed the non-null check above, was only borrowed by `identify`, and is closed exactly once here.
        unsafe {
            CloseHandle(handle);
        }
        record
    }
    fn identify(handle: HANDLE, pid: u32, image: &Path) -> Result<serde_json::Value> {
        // SAFETY: FILETIME is plain-old-data (two u32 fields), so an all-zero bit pattern is a valid value.
        let mut c: FILETIME = unsafe { std::mem::zeroed() };
        let mut e = c;
        let mut k = c;
        let mut u = c;
        // SAFETY: the four out-parameters are valid stack FILETIMEs for the call, and callers pass only a handle already checked non-null from `OpenProcess`.
        check(
            unsafe { GetProcessTimes(handle, &mut c, &mut e, &mut k, &mut u) } != 0,
            "process creation",
        )?;
        let mut path = [0u16; 32768];
        let mut len = path.len() as u32;
        // SAFETY: `path` is a valid writable 32768-u16 buffer and `len` starts at its capacity, so the API cannot write past the buffer; on success it reports the length actually written.
        check(
            unsafe { QueryFullProcessImageNameW(handle, 0, path.as_mut_ptr(), &mut len) } != 0,
            "process image",
        )?;
        let actual = fs::canonicalize(String::from_utf16_lossy(&path[..len as usize]))?;
        check(
            actual
                .to_string_lossy()
                .eq_ignore_ascii_case(&fs::canonicalize(image)?.to_string_lossy()),
            "owned process image mismatch",
        )?;
        Ok(
            serde_json::json!({ "pid":pid, "image":actual, "created": ((c.dwHighDateTime as u64)<<32) | c.dwLowDateTime as u64 }),
        )
    }
    fn owned_handle(record: &serde_json::Value, root: &Path) -> Result<Option<HANDLE>> {
        let image = fs::canonicalize(record["image"].as_str().ok_or("image record")?)?;
        check(
            image.starts_with(fs::canonicalize(root)?),
            "process path outside private fixture",
        )?;
        let pid = record["pid"].as_u64().ok_or("pid")? as u32;
        // SAFETY: a plain pid value is passed and no pointers are involved; a null result is handled by the check immediately below, and the handle is identity-verified (canonical image + creation time) before it escapes this function.
        let handle = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE,
                0,
                pid,
            )
        };
        if handle == 0 {
            return Ok(None);
        }
        // SAFETY: `handle` is non-null here (checked just above), still open, and owned by this function until it is returned or closed below.
        let live = unsafe { WaitForSingleObject(handle, 0) } == WAIT_TIMEOUT;
        if !live {
            // SAFETY: `handle` is the non-null owned handle checked above; this is its single close on this path, and the function returns immediately after.
            unsafe {
                CloseHandle(handle);
            }
            return Ok(None);
        }
        let actual = identify(handle, pid, &image)?;
        if actual != *record {
            // SAFETY: `handle` is the non-null owned handle checked above; this is its single close on this path, and the function returns an error immediately after.
            unsafe {
                CloseHandle(handle);
            }
            return Err("process identity changed".into());
        }
        Ok(Some(handle))
    }
    fn registrar() -> Result<(TcpListener, String)> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let address = listener.local_addr()?.to_string();
        Ok((listener, address))
    }
    /// Start a real HTTP POST against the fixture helper's own loopback server and
    /// leave it blocked mid-request: the full request line and headers are sent,
    /// but only 12 of the declared 14 body bytes. `helper::Server::handle` is then
    /// genuinely waiting for the rest of the body when the owner is forced away.
    /// This is a live socket, not a mock or a source-level mirror.
    fn begin_inflight_post(port: u16) -> Result<TcpStream> {
        let body = r#"{"port":19333}"#;
        check(body.len() == 14, "inflight body length")?;
        let mut request = TcpStream::connect(("127.0.0.1", port))?;
        request.set_write_timeout(Some(Duration::from_secs(5)))?;
        request.set_read_timeout(Some(Duration::from_millis(200)))?;
        write!(
            request,
            "POST /launch HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer private-fixture-token\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )?;
        request.write_all(&body.as_bytes()[..12])?;
        request.flush()?;
        // A response here would mean the helper finished the request before the
        // owner died, which would make the pending-I/O assertion meaningless.
        let mut byte = [0u8; 1];
        match request.read(&mut byte) {
            Ok(0) => return Err("inflight POST closed before owner exit".into()),
            Ok(_) => return Err("inflight POST answered before owner exit".into()),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) => {}
            Err(error) => return Err(error.into()),
        }
        request.set_read_timeout(Some(Duration::from_secs(5)))?;
        Ok(request)
    }
    /// The helper's process exit must close the pending socket. A clean EOF or a
    /// reset both prove cancellation; a timeout is a hang and fails the case.
    fn inflight_was_cancelled(request: &mut TcpStream) -> bool {
        let mut byte = [0u8; 1];
        match request.read(&mut byte) {
            Ok(0) => true,
            Ok(_) => false,
            Err(error) => matches!(
                error.kind(),
                io::ErrorKind::ConnectionReset
                    | io::ErrorKind::ConnectionAborted
                    | io::ErrorKind::BrokenPipe
            ),
        }
    }
    fn interactive_cases(exe: &Path, root: &Path, results: &mut Vec<String>) -> Result {
        let mut identity = cmd(&root.join("helper-lifecycle.exe"), root)
            .args(["--identity-probe", &exe.to_string_lossy()])
            .spawn()?;
        check(
            wait(&mut identity, Duration::from_secs(5))? == 0,
            "native identity matrix",
        )?;
        results.push("actual desktop-parent image/session/creation-order matrix passed".into());
        for (label, mode) in [
            ("eof", "eof"),
            ("parent", "parent"),
            ("inflight", "inflight"),
        ] {
            let (listener, address) = registrar()?;
            let (tx, rx) = mpsc::channel();
            let hang = Arc::new(AtomicBool::new(mode == "inflight"));
            let hanging = hang.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    if let Ok(mut stream) = stream {
                        let mut data = [0; 4096];
                        let n = stream.read(&mut data).unwrap_or(0);
                        if let Some(body) = data[..n].windows(4).position(|w| w == b"\r\n\r\n") {
                            if let Ok(value) =
                                serde_json::from_slice::<serde_json::Value>(&data[body + 4..n])
                            {
                                let _ = tx.send(value);
                            }
                        }
                        while hanging.load(Ordering::SeqCst) {
                            std::thread::sleep(Duration::from_millis(50));
                        }
                        let _ = stream
                            .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n");
                    } else {
                        break;
                    }
                }
            });
            let dir = layout(exe, root, label, &address)?;
            let mut unrelated = cmd(&dir.join("sentinel.exe"), &dir)
                .arg("--sentinel")
                .spawn()?;
            let mut browser_handle = None;
            let owner_image = dir.join("desktop/SummriseDesktop.exe");
            let mut owner = cmd(&owner_image, &dir)
                .args(["--owner", if mode == "eof" { "eof" } else { "wait" }])
                .spawn()?;
            if mode == "eof" {
                check(
                    wait(&mut owner, Duration::from_secs(12))? == 0,
                    "EOF owner result",
                )?;
            } else {
                await_file(&dir.join("owner-ready"))?;
                let registered = rx.recv_timeout(Duration::from_secs(5))?;
                let pid: u32 = await_file(&dir.join("helper.pid"))?.parse()?;
                check(
                    registered["pid"].as_u64() == Some(pid as u64),
                    "registered actual child PID",
                )?;
                let record = process_record(pid, &dir.join("summrise-helper.exe"))?;
                let handle = owned_handle(&record, &dir)?.ok_or("helper not alive")?;
                let port = registered["port"]
                    .as_u64()
                    .ok_or("registered listener port")? as u16;
                check(
                    TcpStream::connect(("127.0.0.1", port)).is_ok(),
                    "actual helper listener",
                )?;
                // Enumerate actual native top-level windows by helper PID, not UI/source mirrors.
                let mut owned_windows = (pid, 0usize);
                // SAFETY: `EnumWindows` invokes this callback synchronously, passing each top-level `hwnd` and the `lParam` given to `EnumWindows` below unchanged; the two blocks in the body rely on exactly that contract.
                unsafe extern "system" fn window(hwnd: isize, data: isize) -> i32 {
                    // SAFETY: `data` is the `&mut owned_windows` pointer passed as `lParam` to `EnumWindows` below; that local outlives the synchronous call, the callback runs on this thread during it, and no other reference to the local is live meanwhile.
                    let state = unsafe { &mut *(data as *mut (u32, usize)) };
                    let mut owner = 0;
                    // SAFETY: `hwnd` is a valid top-level window handle supplied by `EnumWindows` for this callback, and `owner` is a valid stack out-parameter.
                    unsafe {
                        windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(
                            hwnd, &mut owner,
                        );
                    }
                    if owner == state.0 {
                        state.1 += 1;
                    }
                    1
                }
                // SAFETY: `window` matches the `WNDENUMPROC` callback signature `EnumWindows` requires, and `owned_windows` is a live local whose pointer is passed as `lParam` for exactly the duration of this synchronous call.
                unsafe {
                    windows_sys::Win32::UI::WindowsAndMessaging::EnumWindows(
                        Some(window),
                        &mut owned_windows as *mut _ as isize,
                    );
                }
                check(
                    owned_windows.1 == 0,
                    "helper created a native top-level window",
                )?;
                if mode == "parent" {
                    let mut request = TcpStream::connect(("127.0.0.1", port))?;
                    request.set_read_timeout(Some(Duration::from_secs(3)))?;
                    let body = r#"{"port":19333}"#;
                    write!(request, "POST /launch HTTP/1.1\r\nAuthorization: Bearer private-fixture-token\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())?;
                    let mut response = String::new();
                    request.read_to_string(&mut response)?;
                    check(
                        response.starts_with("HTTP/1.1 200"),
                        "private browser sentinel launch failed",
                    )?;
                    let browser_pid: u32 = await_file(&dir.join("browser-started.pid"))?.parse()?;
                    let record = process_record(browser_pid, &dir.join("sentinel.exe"))?;
                    browser_handle = owned_handle(&record, &dir)?;
                }
                // The inflight case must own a genuinely pending request when the owner dies.
                // A failure to start it propagates as an explicit case failure — never a pass.
                let mut inflight = if mode == "inflight" {
                    Some(
                        begin_inflight_post(port)
                            .map_err(|error| format!("inflight POST did not start: {error}"))?,
                    )
                } else {
                    None
                };
                let before = Instant::now();
                owner.kill()?;
                owner.wait()?;
                // SAFETY: `handle` is the identity-verified handle from `owned_handle` above, still open and owned here (it is closed below).
                check(
                    unsafe { WaitForSingleObject(handle, 5000) } != WAIT_TIMEOUT
                        && before.elapsed() < Duration::from_secs(5),
                    "owner exit helper deadline",
                )?;
                // SAFETY: `handle` is the same identity-verified owned handle, closed exactly once here after the wait above and never used afterward.
                unsafe {
                    CloseHandle(handle);
                }
                check(
                    TcpStream::connect(("127.0.0.1", port)).is_err(),
                    "helper listener survived owner exit",
                )?;
                if let Some(request) = inflight.as_mut() {
                    // Asserted while the POST is still pending, immediately after the
                    // helper and its listener are confirmed gone within 5 s.
                    check(
                        inflight_was_cancelled(request),
                        "inflight POST connection survived helper exit (pending I/O not cancelled)",
                    )?;
                }
            }
            hang.store(false, Ordering::SeqCst);
            check(
                unrelated.try_wait()?.is_none(),
                "unrelated sentinel survived",
            )?;
            if let Some(handle) = browser_handle {
                // SAFETY: `browser_handle` is the identity-verified handle from `owned_handle`, still open on this path (closed in the block below).
                check(
                    unsafe { WaitForSingleObject(handle, 0) } == WAIT_TIMEOUT,
                    "helper-launched browser sentinel did not survive",
                )?;
                // SAFETY: `browser_handle` is the identity-verified owned handle; it is terminated, waited on, and closed once, in that order, and never used afterward.
                unsafe {
                    TerminateProcess(handle, 0);
                    WaitForSingleObject(handle, 1000);
                    CloseHandle(handle);
                }
            }
            unrelated.kill()?;
            unrelated.wait()?;
            check(
                !dir.join("profile/Summrise/first-run").exists(),
                "native helper entered UI startup",
            )?;
            results.push(format!(
                "{label}: native owner exit, {} and browser/unrelated survival passed",
                if mode == "inflight" {
                    "pending POST cancelled without hang"
                } else {
                    "no pending request"
                }
            ));
        }
        let (_lease_registrar, lease_address) = registrar()?;
        let dir = layout(exe, root, "lease", &lease_address)?;
        let i = inputs(&dir)?;
        let name: Vec<u16> = format!(
            "Local\\SummriseHelperFixture.{}.Shell",
            i["run_id"].as_str().unwrap()
        )
        .encode_utf16()
        .chain(Some(0))
        .collect();
        let lease = RoleLease::acquire(&name, Duration::ZERO)?.ok_or("first lease")?;
        // The incumbent is deliberately an old-style unowned mutex, through the same creation API.
        check(
            RoleLease::acquire(&name, Duration::from_millis(100))?.is_none(),
            "unowned mutex admits a competing owner",
        )?;
        let mut conflict = cmd(&dir.join("desktop/SummriseDesktop.exe"), &dir)
            .args(["--owner", "conflict"])
            .spawn()?;
        let conflict_start = Instant::now();
        check(
            wait(&mut conflict, Duration::from_secs(11))? == 0
                && conflict_start.elapsed() >= Duration::from_secs(8),
            "native eight-second live conflict",
        )?;
        let mut owner = cmd(&dir.join("desktop/SummriseDesktop.exe"), &dir)
            .args(["--owner", "eof"])
            .spawn()?;
        std::thread::sleep(Duration::from_millis(300));
        drop(lease);
        check(
            wait(&mut owner, Duration::from_secs(12))? == 0,
            "rapid lease handoff",
        )?;
        results.push("isolated old-style lease exclusion and rapid handoff passed".into());
        // G3: the installed desktop payload is the creator-parent owner AND the per-run lease is
        // taken before `ready`. With the lease already held, the desktop's helper refuses with 73
        // after the bounded eight-second wait and does not register; after the lease is released, a
        // fresh desktop-owned helper starts and exits cleanly with its owner.
        let electron_dir = layout(exe, root, "electron-lease", &lease_address)?;
        let electron_inputs = inputs(&electron_dir)?;
        let electron_name: Vec<u16> = format!(
            "Local\\SummriseHelperFixture.{}.Shell",
            electron_inputs["run_id"].as_str().unwrap()
        )
        .encode_utf16()
        .chain(Some(0))
        .collect();
        let electron_lease =
            RoleLease::acquire(&electron_name, Duration::ZERO)?.ok_or("electron lease")?;
        let mut conflict = cmd(
            &electron_dir.join("desktop/SummriseDesktop.exe"),
            &electron_dir,
        )
        .args(["--owner", "conflict"])
        .spawn()?;
        let conflict_start = Instant::now();
        check(
            wait(&mut conflict, Duration::from_secs(11))? == 0
                && conflict_start.elapsed() >= Duration::from_secs(8),
            "Electron eight-second live lease conflict",
        )?;
        check(
            !electron_dir.join("helper.pid").exists(),
            "lease-refused Electron helper registered before lease admission",
        )?;
        let mut owner = cmd(
            &electron_dir.join("desktop/SummriseDesktop.exe"),
            &electron_dir,
        )
        .args(["--owner", "eof"])
        .spawn()?;
        std::thread::sleep(Duration::from_millis(300));
        drop(electron_lease);
        check(
            wait(&mut owner, Duration::from_secs(12))? == 0,
            "Electron lease release/handoff",
        )?;
        results.push(
            "Electron parent-owned lease exclusion, pre-registration admission and handoff passed"
                .into(),
        );
        results.push("real cross-session/PID reuse/full-tray/lock/reconnect/visible-browser cases UNEXECUTED".into());
        Ok(())
    }
    #[derive(Clone, Copy)]
    enum NsisLayout {
        /// The installed layout: `desktop\SummriseDesktop.exe` and `summrise-helper.exe` present.
        Present,
        /// Upgrade from a pre-P2 tree that has the desktop payload but lost the helper image.
        MissingHelperDesktopPresent,
        /// Fresh root with neither image.
        BothMissing,
        /// A stale pre-Electron install: the root helper with no desktop payload (the P1 fallback
        /// layout); cleanup must still handle it, the helper never treats it as an owner.
        StaleNoDesktopPayload,
    }
    impl NsisLayout {
        fn helper_present(self) -> bool {
            matches!(self, Self::Present)
        }
        fn desktop_present(self) -> bool {
            matches!(self, Self::Present | Self::MissingHelperDesktopPresent)
        }
    }
    struct NsisCase {
        name: String,
        layout: NsisLayout,
        service: bool,
        operation: &'static str,
        failure: &'static str,
    }
    fn read_optional(path: &Path) -> io::Result<Option<Vec<u8>>> {
        match fs::read(path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
    fn nsis_layout(exe: &Path, root: &Path, case: &NsisCase) -> Result<PathBuf> {
        let dir = root.join(&case.name);
        fs::create_dir(&dir)?;
        if !matches!(case.layout, NsisLayout::StaleNoDesktopPayload) {
            fs::create_dir(dir.join("desktop"))?;
        }
        // Only copy images which genuinely exist in this scenario. The missing branches never
        // open a nonexistent helper image or start a sentinel which attempts to hold it.
        for leaf in ["fixture-control.exe", "sentinel.exe"] {
            fs::copy(exe, dir.join(leaf))?;
        }
        if case.layout.helper_present() {
            fs::copy(exe, dir.join("summrise-helper.exe"))?;
        }
        if case.layout.desktop_present() {
            fs::copy(exe, dir.join("desktop/SummriseDesktop.exe"))?;
        }
        fs::write(
            dir.join("fixture-inputs.json"),
            serde_json::to_vec(&serde_json::json!({
                "run_id": format!("r27-{}-{}", std::process::id(), case.name),
                "device_addr": "127.0.0.1:9"
            }))?,
        )?;
        Ok(dir)
    }
    struct PrivateChildren(Vec<(String, Child)>);
    impl PrivateChildren {
        fn add(&mut self, name: impl Into<String>, child: Child) -> usize {
            let index = self.0.len();
            self.0.push((name.into(), child));
            index
        }
        fn close(&mut self) -> (Vec<serde_json::Value>, bool) {
            let mut records = Vec::new();
            let mut all_closed = true;
            for (name, child) in &mut self.0 {
                let observed = child.try_wait();
                let needed_stop = matches!(observed, Ok(None));
                let mut error = observed.err().map(|error| error.to_string());
                if needed_stop {
                    if let Err(stop_error) = child.kill() {
                        error = Some(stop_error.to_string());
                    }
                }
                let status = wait(child, Duration::from_secs(2));
                if let Err(wait_error) = &status {
                    error = Some(wait_error.to_string());
                }
                let closed = status.is_ok();
                all_closed &= closed;
                records.push(serde_json::json!({
                    "name": name, "pid": child.id(), "terminated_by_fixture": needed_stop,
                    "closed": closed, "exit": status.ok(), "error": error
                }));
            }
            (records, all_closed)
        }
    }
    impl Drop for PrivateChildren {
        fn drop(&mut self) {
            // Exception fallback acts only on the retained handles of this case's own children.
            for (_, child) in &mut self.0 {
                if matches!(child.try_wait(), Ok(None)) {
                    let _ = child.kill();
                }
            }
        }
    }
    fn run_nsis_case(
        exe: &Path,
        root: &Path,
        harness: &Path,
        case: &NsisCase,
    ) -> serde_json::Value {
        let mut children = PrivateChildren(Vec::new());
        let outcome = (|| -> Result<serde_json::Value> {
            let dir = nsis_layout(exe, root, case)?;
            let helper = dir.join("summrise-helper.exe");
            let desktop = dir.join("desktop/SummriseDesktop.exe");
            let marker = dir.join("uninstall-mutation-marker.private");
            let before_helper = read_optional(&helper)?;
            let before_desktop = read_optional(&desktop)?;
            check(
                before_helper.is_some() == case.layout.helper_present(),
                "helper layout mismatch",
            )?;
            check(
                before_desktop.is_some() == case.layout.desktop_present(),
                "desktop layout mismatch",
            )?;
            let marker_bytes = b"private post-cleanup mutation marker";
            fs::write(&marker, marker_bytes)?;
            let mut process_indices = Vec::new();
            let mut identities = serde_json::Map::new();
            for logical in [
                "summrise-helper.exe",
                "SummriseDesktop.exe",
                "summrise-device.exe",
                "summrise-launch.exe",
            ] {
                if (logical == "summrise-helper.exe" && !case.layout.helper_present())
                    || (logical == "SummriseDesktop.exe" && !case.layout.desktop_present())
                    // The cleanup-only uninstaller owns Desktop/helper, not service runtime.
                    || ((case.operation == "delete" || !case.service)
                        && matches!(logical, "summrise-device.exe" | "summrise-launch.exe"))
                {
                    continue;
                }
                let mut command = cmd(&dir.join("sentinel.exe"), &dir);
                command.arg("--sentinel");
                if logical == "summrise-helper.exe" {
                    command.arg(&helper);
                } else if logical == "SummriseDesktop.exe" {
                    command.arg(&desktop);
                }
                let child = command.spawn()?;
                let index = children.add(logical, child);
                identities.insert(
                    logical.into(),
                    process_record(children.0[index].1.id(), &dir.join("sentinel.exe"))?,
                );
                process_indices.push(index);
            }
            let unrelated = children.add(
                "unrelated-sentinel",
                cmd(&dir.join("sentinel.exe"), &dir)
                    .arg("--sentinel")
                    .spawn()?,
            );
            fs::write(
                dir.join("processes.json"),
                serde_json::to_vec(&serde_json::json!({
                    "service": case.service, "failure": case.failure, "processes": identities,
                    "stop_verification_query_status": if case.failure == "stop-verification" { 5 } else { 0 }
                }))?,
            )?;
            let held = if case.failure == "held" {
                Some(OpenOptions::new().read(true).share_mode(1).open(&helper)?)
            } else {
                None
            };
            let sticky = case.failure == "stop-verification";
            let wait_budget = Duration::from_secs(if sticky { 60 } else { 12 });
            let elapsed_budget = Duration::from_secs(if sticky { 60 } else { 7 });
            let mut invocation = Command::new(harness);
            invocation.arg("/S");
            if case.operation == "delete" {
                invocation.arg("/PREPARE");
            }
            invocation.arg(format!("/D={}", dir.display()));
            let start = Instant::now();
            let install_index = children.add("nsis-install", invocation.spawn()?);
            let install_status = wait(&mut children.0[install_index].1, wait_budget)?;
            let mut final_status = install_status;
            let mut uninstall_status = None;
            if case.operation == "delete" {
                // Preparation must succeed independently; do not overwrite its failure with an
                // uninstaller status and accidentally call a preparation failure the red result.
                check(
                    install_status == 0,
                    "uninstaller preparation failed before cleanup",
                )?;
                let uninstaller = dir.join("uninstall-fixture.exe");
                let metadata = fs::symlink_metadata(&uninstaller)?;
                check(
                    metadata.file_type().is_file() && metadata.file_attributes() & 0x400 == 0,
                    "prepared uninstaller is not a plain non-reparse file",
                )?;
                // Read exactly 64 DOS bytes and 4 PE bytes, even for an unexpected file length.
                let mut image = fs::File::open(&uninstaller)?;
                let mut dos = [0; 64];
                image.read_exact(&mut dos)?;
                let pe = dos
                    .get(0x3c..0x40)
                    .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
                    .map(u32::from_le_bytes)
                    .filter(|offset| *offset >= 64 && u64::from(*offset) + 4 <= metadata.len());
                check(
                    dos.starts_with(b"MZ") && pe.is_some(),
                    "prepared uninstaller has no bounded DOS/PE header",
                )?;
                image.seek(SeekFrom::Start(u64::from(pe.ok_or("missing PE offset")?)))?;
                let mut signature = [0; 4];
                image.read_exact(&mut signature)?;
                check(
                    &signature == b"PE\0\0",
                    "prepared uninstaller has no PE signature",
                )?;
                drop(image);
                let child = Command::new(uninstaller)
                    .args(["/S", &format!("_?={}", dir.display())])
                    .spawn()?;
                let index = children.add("nsis-uninstall", child);
                final_status = wait(&mut children.0[index].1, wait_budget)?;
                uninstall_status = Some(final_status);
            }
            let elapsed_ms = start.elapsed().as_millis();
            let log_name = if case.operation == "delete" {
                "nsis-uninstall.log"
            } else {
                "nsis-install.log"
            };
            let log = fs::read_to_string(dir.join(log_name))?;
            let guard: serde_json::Value =
                serde_json::from_slice(&fs::read(dir.join("cleanup-result.json"))?)?;
            let expected_function = if case.operation == "delete" {
                "un.StopDesktopHelper"
            } else {
                "StopRuntime"
            };
            let guard_observed = guard["function"] == expected_function
                && matches!(guard["R5"].as_u64(), Some(0 | 1))
                && matches!(guard["R6"].as_u64(), Some(0 | 1))
                && guard["elapsed_ms"].as_u64().is_some();
            let after_helper = read_optional(&helper)?;
            let after_desktop = read_optional(&desktop)?;
            let after_marker = read_optional(&marker)?;
            let unrelated_alive = children.0[unrelated].1.try_wait()?.is_none();
            let mut process_observations = Vec::new();
            let mut processes_absent = true;
            for index in process_indices {
                let (name, child) = &mut children.0[index];
                let exit = child.try_wait()?;
                processes_absent &= exit.is_some();
                process_observations.push(serde_json::json!({"name":name,"pid":child.id(),"absent":exit.is_some(),"exit":exit.and_then(|status|status.code())}));
            }
            let helper_preserved = after_helper == before_helper;
            let desktop_preserved = after_desktop == before_desktop;
            let marker_preserved = after_marker.as_deref() == Some(marker_bytes.as_slice());
            let permitted = case.failure == "none";
            let mutated = if case.operation == "delete" {
                after_helper.is_none() && after_marker.is_none()
            } else {
                after_helper.as_deref() == Some(b"replacement".as_slice())
            };
            let mut failures = Vec::new();
            if !guard_observed {
                failures.push("actual shared cleanup result not recorded");
            }
            if start.elapsed() >= elapsed_budget {
                failures.push("fixture elapsed ceiling exceeded");
            }
            if !desktop_preserved {
                failures.push("private desktop bytes/absence changed");
            }
            if !unrelated_alive {
                failures.push("unrelated sentinel did not survive cleanup");
            }
            if permitted {
                if final_status != 0 || guard["R5"] != 1 || guard["R6"] != 1 {
                    failures.push("actual shared cleanup refused a permitted layout");
                }
                if !mutated {
                    failures.push("permitted post-guard mutation did not occur");
                }
                if !processes_absent {
                    failures.push("owned logical processes survived admitted cleanup");
                }
            } else {
                if final_status == 0 || !helper_preserved || !marker_preserved {
                    failures
                        .push("refused cleanup changed private helper/marker or returned success");
                }
                if sticky {
                    if guard["R5"] != 1 || guard["R6"] != 0 {
                        failures.push("earlier actual caller failure was not sticky across successful helper cleanup");
                    }
                    if !processes_absent {
                        failures.push("sticky caller case did not complete owned helper cleanup");
                    }
                } else if guard["R5"] != 0 {
                    failures.push("negative cleanup did not fail closed");
                }
            }
            let old_guard_rejection = !case.layout.helper_present()
                && permitted
                && guard_observed
                && final_status == 1
                && guard["R5"] == 0
                && guard["R6"] == if case.operation == "delete" { 1 } else { 0 }
                && helper_preserved
                && desktop_preserved
                && marker_preserved
                && unrelated_alive
                && processes_absent
                && !mutated
                && start.elapsed() < elapsed_budget;
            drop(held);
            Ok(serde_json::json!({
                "name":case.name,"service":case.service,"operation":case.operation,"failure":case.failure,
                "actual_guard_observed":guard_observed,"old_missing_guard_rejection":old_guard_rejection,
                "guard":guard,"install_exit":install_status,
                "uninstall_exit":uninstall_status,"final_exit":final_status,"total_elapsed_ms":elapsed_ms,
                "helper_before_present":before_helper.is_some(),"desktop_before_present":before_desktop.is_some(),
                "desktop_payload_before_present":!matches!(case.layout,NsisLayout::StaleNoDesktopPayload),
                "helper_after_present":after_helper.is_some(),"helper_preserved":helper_preserved,
                "desktop_preserved":desktop_preserved,"marker_after_present":after_marker.is_some(),
                "marker_preserved":marker_preserved,"permitted_mutation_observed":mutated,
                "unrelated_sentinel_survived":unrelated_alive,"owned_processes":process_observations,
                "private_process_identities":identities,"log":log,"failures":failures
            }))
        })();
        let (closed, all_closed) = children.close();
        let mut result = match outcome {
            Ok(value) => value,
            Err(error) => serde_json::json!({
                "name":case.name,"operation":case.operation,"actual_guard_observed":false,
                "preparation_or_observation_error":error.to_string(),
                "failures":[format!("fixture preparation/observation error: {error}")]
            }),
        };
        result["private_process_closeout"] = serde_json::json!(closed);
        result["all_private_processes_closed"] = serde_json::json!(all_closed);
        if !all_closed {
            result["old_missing_guard_rejection"] = serde_json::json!(false);
            result["failures"]
                .as_array_mut()
                .unwrap()
                .push(serde_json::json!("private child closeout failed"));
        }
        result
    }
    fn present_nsis_cases() -> Vec<NsisCase> {
        let mut cases = Vec::new();
        // Preserve the existing sixteen service/operation/failure combinations.
        for service in [false, true] {
            for operation in ["replace", "delete"] {
                for failure in ["none", "refuse", "held", "query"] {
                    cases.push(NsisCase {
                        name: format!(
                            "nsis-{}-{operation}-{failure}",
                            if service { "service" } else { "absent" }
                        ),
                        layout: NsisLayout::Present,
                        service,
                        operation,
                        failure,
                    });
                }
            }
        }
        cases
    }
    fn missing_nsis_cases() -> Vec<NsisCase> {
        let mut cases = Vec::new();
        for (name, layout, service) in [
            (
                "first_migration_missing_helper_desktop_present",
                NsisLayout::MissingHelperDesktopPresent,
                true,
            ),
            ("fresh_both_images_missing", NsisLayout::BothMissing, false),
            (
                "stale_no_desktop_payload",
                NsisLayout::StaleNoDesktopPayload,
                false,
            ),
        ] {
            for operation in ["replace", "delete"] {
                cases.push(NsisCase {
                    name: format!("{name}-{operation}"),
                    layout,
                    service,
                    operation,
                    failure: "none",
                });
            }
        }
        cases
    }
    fn run_nsis_suite(
        exe: &Path,
        root: &Path,
        results: &mut Vec<String>,
        mode: &str,
        cases: Vec<NsisCase>,
    ) -> Result {
        let harness = root.join("runtime-stop-fixture.exe");
        check(harness.is_file(), "compiled shared NSIS fixture missing")?;
        let mut observed = Vec::new();
        let mut failed = Vec::new();
        for case in cases {
            let value = run_nsis_case(exe, root, &harness, &case);
            if !value["failures"].as_array().unwrap().is_empty() {
                failed.push(case.name.clone());
            } else {
                results.push(format!("{}: passed", case.name));
            }
            // Each case has an independently collectible record, written only after closeout.
            fs::write(
                root.join(format!("nsis-case-{}.json", case.name)),
                serde_json::to_vec_pretty(&value).map_err(nsis_infrastructure_error)?,
            )
            .map_err(nsis_infrastructure_error)?;
            observed.push(value);
            // Persist each numeric outcome and closeout before considering any aggregate assertion.
            fs::write(
                root.join("nsis-results.json"),
                serde_json::to_vec_pretty(&serde_json::json!({
                    "mode":mode,"cases":observed,"failed_cases":failed
                }))
                .map_err(nsis_infrastructure_error)?,
            )
            .map_err(nsis_infrastructure_error)?;
        }
        if !failed.is_empty() {
            let fixture_error = observed.iter().any(|value| {
                !value["failures"].as_array().unwrap().is_empty()
                    && (value.get("preparation_or_observation_error").is_some()
                        || value["all_private_processes_closed"] != true
                        || value["actual_guard_observed"] != true
                        || (mode == "missing-layouts-only"
                            && value["old_missing_guard_rejection"] != true))
            });
            let message = format!(
                "actual shared NSIS regression failed after all case observations/closeout (fixture_error={fixture_error}): {}",
                failed.join(", ")
            );
            fs::write(root.join("nsis-failures.txt"), &message)
                .map_err(nsis_infrastructure_error)?;
            return Err(Box::new(NsisSuiteError {
                message,
                fixture_error,
            }));
        }
        Ok(())
    }
    // Sequencing: the shared NSIS harness is owned by the installer task. Task 2's
    // portable stage records `nsis-harness.json` with `compiled:false` until that
    // harness and `device/installer/runtime-stop.nsh` land; these cases stay
    // UNEXECUTED here and are exercised only by the runner after both exist.
    fn nsis_cases(exe: &Path, root: &Path, results: &mut Vec<String>) -> Result {
        run_nsis_suite(exe, root, results, "existing-sixteen", present_nsis_cases())
    }
    fn nsis_missing_cases(exe: &Path, root: &Path, results: &mut Vec<String>) -> Result {
        run_nsis_suite(
            exe,
            root,
            results,
            "missing-layouts-only",
            missing_nsis_cases(),
        )
    }
    fn nsis_recovery_green_cases(exe: &Path, root: &Path, results: &mut Vec<String>) -> Result {
        let mut cases = missing_nsis_cases();
        cases.extend(present_nsis_cases());
        // This one faithful caller-failure case is never part of the old-red entry.
        cases.push(NsisCase {
            name: "earlier_service_stop_failure_is_sticky".into(),
            layout: NsisLayout::Present,
            service: true,
            operation: "replace",
            failure: "stop-verification",
        });
        run_nsis_suite(exe, root, results, "fixed-green-with-caller-failure", cases)
    }
    fn ops_flag<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
        args.iter()
            .position(|token| token == flag)
            .and_then(|index| args.get(index + 1))
            .map(String::as_str)
    }
    fn tracked_process(name: &str) -> Option<&'static str> {
        [
            "summrise-helper.exe",
            "SummriseDesktop.exe",
            "summrise-device.exe",
            "summrise-launch.exe",
        ]
        .into_iter()
        .find(|candidate| candidate.eq_ignore_ascii_case(name))
    }
    /// Whether the fixture's retained identity is still running. `owned_handle` returns None once
    /// the process has exited (and verifies the image + creation time while it is alive), so the
    /// same identity rule the old tasklist rows used decides the ops wait.
    fn tracked_alive(state: &serde_json::Value, name: &str, root: &Path) -> Result<bool> {
        let Some(logical) = tracked_process(name) else {
            return Ok(false);
        };
        let record = &state["processes"][logical];
        if record.is_null() {
            return Ok(false);
        }
        match owned_handle(record, root)? {
            Some(handle) => {
                // SAFETY: `handle` is the identity-verified owned handle from `owned_handle`; it is
                // still open and is closed exactly once here before returning.
                unsafe {
                    CloseHandle(handle);
                }
                Ok(true)
            }
            None => Ok(false),
        }
    }
    /// Terminate the fixture's retained identity. Returns false when it is already gone.
    fn terminate_tracked(record: &serde_json::Value, root: &Path) -> Result<bool> {
        if record.is_null() {
            return Ok(false);
        }
        let Some(handle) = owned_handle(record, root)? else {
            return Ok(false);
        };
        // SAFETY: `handle` is the identity-verified owned handle from `owned_handle`, still open
        // here; it is waited on and closed exactly once below.
        check(
            unsafe { TerminateProcess(handle, 0) } != 0,
            "terminate retained private process",
        )?;
        // SAFETY: `handle` is the same owned handle just terminated above and still open; it is
        // closed once here after the wait.
        unsafe {
            WaitForSingleObject(handle, 500);
            CloseHandle(handle);
        }
        Ok(true)
    }
    fn command_shim(args: &[String]) -> Result {
        let root = fs::canonicalize(args.first().ok_or("private root")?)?;
        inputs(&root)?;
        let state: serde_json::Value =
            serde_json::from_slice(&fs::read(root.join("processes.json"))?)?;
        // `runtime-stop.nsh` and the fixture's command shims pass the ops executable path plus its
        // argv: `fixture-control.exe --command <root> "$INSTDIR\summrise-ops.exe" <ops argv...>`.
        // Only the runner's command shapes are simulated; the shared NSIS function stays unchanged.
        let ops_args = args.get(1..).ok_or("empty fixture command")?;
        let runner = ops_args.first().map(String::as_str).unwrap_or("");
        if !runner.to_ascii_lowercase().ends_with("summrise-ops.exe") {
            return Err(format!("unknown fixture command; refused: {}", ops_args.join(" ")).into());
        }
        let command = ops_args.join(" ");
        let service = state["service"] == true;
        let failure = state["failure"].as_str().unwrap_or("none");
        if command.contains(" service stop ") {
            // `service stop`: exit 3 when absent; otherwise terminate the retained launcher (what
            // the old sc.exe stop did) and report STOPPED.
            if !service {
                std::process::exit(3);
            }
            terminate_tracked(&state["processes"]["summrise-launch.exe"], &root)?;
            println!(r#"{{"name":"FixtureService","ok":true,"state":"stopped"}}"#);
            return Ok(());
        }
        if command.contains(" service wait ") && command.contains("--state stopped") {
            // The STOPPED proof. The one fixed-green caller-failure case makes this wait fail while
            // the stop itself succeeded; `failure=query` leaves it succeeding (only the old
            // tasklist/findstr queries failed there).
            if !service {
                std::process::exit(3);
            }
            let status = state["stop_verification_query_status"]
                .as_i64()
                .unwrap_or(0);
            if status != 0 {
                std::process::exit(status as i32);
            }
            println!(r#"{{"attempts":1,"name":"FixtureService","ok":true,"state":"stopped"}}"#);
            return Ok(());
        }
        let Some(name) = ops_flag(ops_args, "--name") else {
            return Err(format!("ops command has no --name; refused: {command}").into());
        };
        if command.contains(" proc wait ") {
            // `failure=query` models a process-enumeration failure (non-zero); a still-running
            // retained identity makes the wait fail closed with the runner's timeout code (4).
            if failure == "query" {
                std::process::exit(5);
            }
            if tracked_alive(&state, name, &root)? {
                std::process::exit(4);
            }
            println!(r#"{{"attempts":1,"gone":true,"name":"{name}","ok":true}}"#);
            return Ok(());
        }
        if command.contains(" proc kill ") {
            let Some(logical) = tracked_process(name) else {
                // A stale retired tray (`summrise-shell.exe`) is not one of the retained identities;
                // like the runner's `no_match`, it is a tolerated non-zero exit.
                std::process::exit(4);
            };
            let record = &state["processes"][logical];
            if record.is_null() {
                std::process::exit(4);
            }
            if failure == "refuse" && logical == "summrise-helper.exe" {
                // The one caller-failure case: the helper kill is refused, so the process stays.
                std::process::exit(4);
            }
            if !terminate_tracked(record, &root)? {
                std::process::exit(4);
            }
            println!(r#"{{"killed":[{}],"ok":true}}"#, record["pid"]);
            return Ok(());
        }
        Err(format!("unknown ops command; refused: {command}").into())
    }
}
