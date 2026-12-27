//! The install the test drives: the fixture that owns a temp tree, a launcher and an app.

use super::*;

/// Serializes the fixture-based lifecycle tests inside one test process.
///
/// Each test starts its own supervisor, app and (in the browser lane) Chrome, and picks its
/// loopback port by binding and releasing `127.0.0.1:0`. Run together they oversubscribe the small
/// Windows runner — a `browser.shutdown` doing bounded server work outlasted a client read timeout
/// on 2026-12-20 — and the bind/release window can hand two parallel tests the same port. They
/// prove independent temp installs, not concurrent installs, so one holds the fixture slot at a
/// time; the installer-migration test binds no port and starts no process.
static LIFECYCLE_SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(crate) struct Fixture {
    pub(crate) root: PathBuf,
    pub(crate) install: PathBuf,
    pub(crate) data: PathBuf,
    pub(crate) port: u16,
    pub(crate) token: String,
    pub(crate) baseline_sha: String,
    pub(crate) launcher: Option<Child>,
    pub(crate) last_stderr: Option<PathBuf>,
    pub(crate) runs: u32,
    /// Held for the fixture's lifetime: one lifecycle test at a time in this process.
    _serial: std::sync::MutexGuard<'static, ()>,
}

impl Fixture {
    /// A unique temp root with `install/` and `data/`, a free loopback port, and a token. Nothing is
    /// copied yet; [`Fixture::prepare_baseline`] is the "verified install" step.
    pub(crate) fn new(tag: &str) -> Fixture {
        let serial = LIFECYCLE_SERIAL
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "summrise-lifecycle-{}-{nanos}-{}-{tag}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        let install = root.join("install");
        let data = root.join("data");
        fs::create_dir_all(&install).expect("create the install directory");
        fs::create_dir_all(&data).expect("create the data directory");
        Fixture {
            root,
            install,
            data,
            port: free_port(),
            token: mint_token(),
            baseline_sha: String::new(),
            launcher: None,
            last_stderr: None,
            runs: 0,
            _serial: serial,
        }
    }

    /// What an installer does after a verified download: the `current` generation pair (the app
    /// binary plus its signed sidecar), the same bytes as the app, and the install token. `current`
    /// is the generation the self-repair trusts (fix design F2); the launcher's rotated copies
    /// (previous, pending, staged) are not boot candidates. `previous` is deliberately absent, as it
    /// is after a fresh install.
    pub(crate) fn prepare_baseline(&mut self) {
        let device = device_exe();
        let baseline = baseline_exe(&self.install);
        fs::create_dir_all(baseline.parent().expect("the baseline has a parent"))
            .expect("create the current generation directory");
        fs::copy(&device, &baseline).expect("copy the app into the current generation");
        let sha = sha256_file(&baseline).expect("hash the baseline binary");
        let sidecar = signed_sidecar(BASELINE_VERSION, "stable", &sha);
        save_sidecar(&baseline_sidecar(&self.install), &sidecar)
            .expect("write the signed baseline sidecar");
        fs::copy(&device, app_exe(&self.install)).expect("install the app binary");
        // 32 random-ish bytes as 64 hex characters: fixture entropy, not a secret. It guards one
        // loopback port for one test, and hashing the clock + pid keeps the dependency list to what
        // the product already uses (the product's token is minted by the installer, not here).
        fs::write(self.data.join("token"), format!("{}\n", self.token))
            .expect("mint the install token");
        self.baseline_sha = sha;
    }

    pub(crate) fn start_launcher(&mut self) {
        self.runs += 1;
        let (stdout, stderr) = self.log_files("launcher");
        let mut command = Command::new(launcher_exe());
        command
            .arg("run")
            .arg("--install")
            .arg(&self.install)
            .arg("--data")
            .arg(&self.data)
            .arg("--port")
            .arg(self.port.to_string());
        // The product launches only its managed pack or an explicitly configured executable; it no
        // longer discovers a system Chrome. The lane's browser section therefore hands the launcher
        // the Chrome it verified (`resolved_chrome`, or `SUMMRISE_CHROME` when the caller set it).
        if let Some(chrome) = resolved_chrome() {
            command.env("SUMMRISE_CHROME", chrome);
        }
        let child = command
            .stdin(Stdio::null())
            .stdout(Stdio::from(stdout))
            .stderr(Stdio::from(stderr))
            .spawn()
            .unwrap_or_else(|error| panic!("cannot start {}: {error}", launcher_exe()));
        self.launcher = Some(child);
    }

    pub(crate) fn log_files(&mut self, kind: &str) -> (File, File) {
        let logs = self.root.join("logs");
        fs::create_dir_all(&logs).expect("create the log directory");
        let stem = format!("{kind}-{}", self.runs);
        let stdout = File::create(logs.join(format!("{stem}.out"))).expect("create the stdout log");
        let stderr = File::create(logs.join(format!("{stem}.err"))).expect("create the stderr log");
        self.last_stderr = Some(logs.join(format!("{stem}.err")));
        (stdout, stderr)
    }

    pub(crate) fn stderr_text(&self) -> String {
        self.last_stderr
            .as_ref()
            .and_then(|path| fs::read_to_string(path).ok())
            .unwrap_or_default()
    }

    /// Poll `/api/health` until TWO CONSECUTIVE 200s report `expected_version` and `status:"ok"`
    /// (fix design F4). One answer is not proof: the old app can still be answering the port while a
    /// swap starts the new one. The failure message carries the launcher's stderr, which is where a
    /// refused sidecar or a `NeedsHuman` restore says why.
    pub(crate) fn wait_healthy_version(&self, expected_version: &str) -> Value {
        let deadline = Instant::now() + HEALTH_TIMEOUT;
        let mut consecutive = 0u8;
        // Deferred: every branch below assigns it before the deadline check reads it.
        let mut last;
        loop {
            match probe_health(self.port) {
                Ok(document)
                    if document["status"].as_str() == Some("ok")
                        && document["version"].as_str() == Some(expected_version) =>
                {
                    consecutive = consecutive.saturating_add(1);
                    if consecutive >= 2 {
                        assert_health(&document, expected_version);
                        return document;
                    }
                    last = format!("one matching answer; waiting for a second: {document}");
                }
                Ok(document) => {
                    consecutive = 0;
                    last = format!("health does not report {expected_version:?}: {document}");
                }
                Err(error) => {
                    consecutive = 0;
                    last = error;
                }
            }
            if Instant::now() >= deadline {
                panic!(
                    "the device did not answer /api/health twice for version {expected_version} on \
                     port {} within {}s: {last}\n--- launcher stderr ---\n{}",
                    self.port,
                    HEALTH_TIMEOUT.as_secs(),
                    self.stderr_text()
                );
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    /// The launcher owns the app child through a kill-on-close job, so killing the launcher must take
    /// the app with it. Waiting for the port to go quiet is what makes the next launcher's port bind
    /// meaningful (and is the only assertion that can see an orphaned child).
    pub(crate) fn wait_health_down(&self) {
        let deadline = Instant::now() + CHILD_STOP_TIMEOUT;
        while Instant::now() < deadline {
            match http_get(self.port, "/api/health", None) {
                Err(_) => return,
                Ok(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
        panic!(
            "the app still answers on port {} after its launcher was stopped: the killed \
             supervisor left its child behind (the kill-on-close job did not hold)\n\
             --- launcher stderr ---\n{}",
            self.port,
            self.stderr_text()
        );
    }

    /// Kill the supervisor and prove its child went with it — the lifecycle's "service stopped".
    /// The exit is waited for with a deadline: a supervisor that survives `kill` is a failure to
    /// report, not a place for the test to hang.
    pub(crate) fn stop_launcher(&mut self) {
        if let Some(mut child) = self.launcher.take() {
            // `kill` on an already-exited child is an error in recent Rust; that is not a failure.
            if !matches!(child.try_wait(), Ok(Some(_))) {
                let _ = child.kill();
            }
            if wait_for_child(&mut child, Duration::from_secs(10)).is_none() {
                panic!(
                    "the supervisor did not exit within 10s of being killed\n\
                     --- launcher stderr ---\n{}",
                    self.stderr_text()
                );
            }
        }
        self.wait_health_down();
    }

    /// A swap must not take its own supervisor down: the supervisor keeps running, and the app it
    /// now owns is the one that answers health.
    pub(crate) fn assert_launcher_running(&mut self) {
        let problem = match self.launcher.as_mut() {
            Some(child) => match child.try_wait() {
                Ok(None) => None,
                Ok(Some(status)) => Some(format!("exited with {status}")),
                Err(error) => Some(format!("could not be polled: {error}")),
            },
            None => Some("was never started".to_owned()),
        };
        if let Some(problem) = problem {
            panic!(
                "the supervisor {problem}; a swap is performed by the running supervisor, not by \
                 its exit\n--- launcher stderr ---\n{}",
                self.stderr_text()
            );
        }
    }

    pub(crate) fn app_pid(&self) -> Option<u32> {
        fs::read_to_string(app_pid_file(&self.data))
            .ok()?
            .trim()
            .parse()
            .ok()
    }

    /// A failure path can leave an app behind a dead supervisor. Stop it by the pid file the
    /// supervisor wrote. The image filter makes a recycled pid harmless: only `summrise-device.exe`
    /// is killed. `taskkill` itself is waited for with a deadline so cleanup cannot become the hang.
    pub(crate) fn kill_app_from_pid_file(&self) {
        if let Some(pid) = self.app_pid() {
            let mut killer = match Command::new(system32("taskkill.exe"))
                .args([
                    "/F",
                    "/FI",
                    "IMAGENAME eq summrise-device.exe",
                    "/FI",
                    &format!("PID eq {pid}"),
                ])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                Ok(killer) => killer,
                Err(_) => return,
            };
            if wait_for_child(&mut killer, Duration::from_secs(10)).is_none() {
                let _ = killer.kill();
                let _ = killer.wait();
            }
        }
    }

    pub(crate) fn kill_launcher_if_alive(&mut self) {
        if let Some(mut child) = self.launcher.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for Fixture {
    /// Best-effort cleanup on the failure path; the passing test calls the explicit methods first and
    /// asserts that the directory is gone, so a leak is a failure rather than a warning.
    fn drop(&mut self) {
        self.kill_launcher_if_alive();
        self.kill_app_from_pid_file();
        for _ in 0..20 {
            match fs::remove_dir_all(&self.root) {
                Ok(()) => return,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return,
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
        eprintln!(
            "warning: the fixture directory survived cleanup: {}",
            self.root.display()
        );
    }
}

pub(crate) fn free_port() -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind a loopback port");
    listener.local_addr().expect("the port is known").port()
}

pub(crate) fn mint_token() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let entropy = format!(
        "summrise-lifecycle-{}-{nanos}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    sha256_bytes(entropy.as_bytes())
}

/// Copy a release artifact under the fixture root, outside the install, so the stager reads it and
/// the install's only writes are the canonical pair. Returns the artifact's path.
pub(crate) fn copy_release(root: &Path, name: &str, source: &Path) -> PathBuf {
    let releases = root.join("releases");
    fs::create_dir_all(&releases).expect("create the releases directory");
    let destination = releases.join(name);
    fs::copy(source, &destination).unwrap_or_else(|error| {
        panic!(
            "cannot copy {} to {}: {error}",
            source.display(),
            destination.display()
        )
    });
    destination
}

/// Run the real product stager: `summrise-device --stage <artifact> <manifest> --install <install>`.
///
/// The stager writes the canonical pair, writes `swap.request.json`, waits up to 60 s for the
/// supervisor's answer and returns the 0/3/4 exit code. `--apply` is not involved.
pub(crate) fn stage(install: &Path, artifact: &Path, manifest: &Path) -> Output {
    Command::new(device_exe())
        .arg("--stage")
        .arg(artifact)
        .arg(manifest)
        .arg("--install")
        .arg(install)
        .stdin(Stdio::null())
        .output()
        .unwrap_or_else(|error| panic!("cannot run summrise-device --stage: {error}"))
}

/// Run the real product's release lane: `summrise-device --check-update <url> --install <install>
/// --data <data> --channel <channel>`. The downloader fetches the signed document and the artifact
/// from the URL, stages the pair, writes `swap.request.json`, and waits for the supervisor.
pub(crate) fn check_update(install: &Path, data: &Path, url: &str, channel: &str) -> Output {
    Command::new(device_exe())
        .arg("--check-update")
        .arg(url)
        .arg("--install")
        .arg(install)
        .arg("--data")
        .arg(data)
        .arg("--channel")
        .arg(channel)
        .stdin(Stdio::null())
        .output()
        .unwrap_or_else(|error| panic!("cannot run summrise-device --check-update: {error}"))
}

/// Wait for `child` with a deadline; `None` means it was still running when the deadline passed.
pub(crate) fn wait_for_child(child: &mut Child, timeout: Duration) -> Option<ExitStatus> {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) => {}
            Err(_) => return None,
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Run `command` with its stdout/stderr redirected to files and wait for it with a deadline.
///
/// `Command::output()` waits for the *pipes* to close, not just the process. `--apply` on a console
/// install leaves the restored app running by design, and that child inherits the launcher's stdio:
/// a captured pipe therefore never closes and the test hangs for as long as the app runs. Files do
/// not have that property, and they keep both the launcher's and the app's logs for the failure
/// message. The deadline is the second half: the launcher must exit, or the test fails with what it
/// printed.
pub(crate) fn run_captured(
    mut command: Command,
    stdout_path: &Path,
    stderr_path: &Path,
    timeout: Duration,
) -> (ExitStatus, String, String) {
    let stdout_file = File::create(stdout_path)
        .unwrap_or_else(|error| panic!("cannot create {}: {error}", stdout_path.display()));
    let stderr_file = File::create(stderr_path)
        .unwrap_or_else(|error| panic!("cannot create {}: {error}", stderr_path.display()));
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout_file))
        .stderr(Stdio::from(stderr_file))
        .spawn()
        .unwrap_or_else(|error| panic!("cannot spawn the launcher: {error}"));

    let Some(status) = wait_for_child(&mut child, timeout) else {
        let _ = child.kill();
        let _ = child.wait();
        let stdout = fs::read_to_string(stdout_path).unwrap_or_default();
        let stderr = fs::read_to_string(stderr_path).unwrap_or_default();
        panic!(
            "the launcher did not exit within {}s. The restored console app inherits these files, \
             so the app log and the launcher log are both below.\n--- stdout ---\n{stdout}\n\
             --- stderr ---\n{stderr}",
            timeout.as_secs()
        );
    };
    let stdout = fs::read_to_string(stdout_path).unwrap_or_default();
    let stderr = fs::read_to_string(stderr_path).unwrap_or_default();
    (status, stdout, stderr)
}

/// The supervisor's answer file, parsed with the launcher's own type.
pub(crate) fn read_swap_result(install: &Path) -> SwapResult {
    let path = swap_result(install);
    let bytes = fs::read(&path)
        .unwrap_or_else(|error| panic!("the supervisor did not write {}: {error}", path.display()));
    serde_json::from_slice(&bytes).unwrap_or_else(|error| {
        panic!(
            "{} is not a swap result ({error}): {:?}",
            path.display(),
            String::from_utf8_lossy(&bytes)
        )
    })
}

/// The supervisor writes the result before it removes the request, so a reader that has just seen
/// the result can briefly still see the request. Wait for the contract rather than race it.
pub(crate) fn wait_request_removed(install: &Path) {
    let path = swap_request(install);
    let deadline = Instant::now() + Duration::from_secs(5);
    while path.exists() {
        if Instant::now() >= deadline {
            panic!(
                "the supervisor did not remove {} after answering the request",
                path.display()
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Delete `path`, retrying while Windows still has the image mapped. Ten seconds is far beyond the
/// teardown that follows a terminated process; a failure after that really is a file we cannot move.
pub(crate) fn remove_file_when_released(path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match fs::remove_file(path) {
            Ok(()) => return,
            Err(error) => {
                if Instant::now() >= deadline {
                    panic!("cannot delete {}: {error}", path.display());
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────────────────────────────
// The fixture's own temp directory
// ─────────────────────────────────────────────────────────────────────────────────────────────────

pub(crate) struct TempDir(PathBuf);

impl TempDir {
    pub(crate) fn new(tag: &str) -> TempDir {
        let path = std::env::temp_dir().join(format!(
            "summrise-fixture-{}-{}-{tag}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create the fixture temp directory");
        TempDir(path)
    }

    pub(crate) fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
