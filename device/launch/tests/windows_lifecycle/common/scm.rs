//! The SCM helpers: services registered by `sc.exe`, and the product service.

use super::*;

pub(crate) fn install_product_service(
    install: &Path,
    data: &Path,
    port: u16,
    seed_sidecar: Option<&Path>,
    console: Option<(&str, &Path)>,
) -> std::process::Output {
    let mut command = Command::new(launcher_exe());
    command.arg("--install-service");
    if let Some(seed) = seed_sidecar {
        command.arg("--seed-sidecar").arg(seed);
    }
    if let Some((url, token_file)) = console {
        command
            .arg("--console-url")
            .arg(url)
            .arg("--console-token-file")
            .arg(token_file);
    }
    command
        .arg("--install")
        .arg(install)
        .arg("--data")
        .arg(data)
        .arg("--port")
        .arg(port.to_string())
        .stdin(Stdio::null())
        .output()
        .expect("run --install-service")
}

/// The SCM's own reading of the service's binary path and arguments (`sc qc`).
pub(crate) fn service_command_line(service: &str) -> String {
    let output = sc(&["qc", service]);
    assert!(
        output.status.success(),
        "sc qc {service} failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Assert the SCM's own view of a service's failure actions: `restarts` `RESTART` entries with
/// `delay_ms`, and the declared reset period in seconds. `sc.exe`'s output is English on the CI
/// runner; the values are the product fact, not the wording.
pub(crate) fn assert_failure_actions(
    service: &str,
    restarts: usize,
    delay_ms: u64,
    reset_seconds: u64,
) {
    let output = sc(&["qfailure", service]);
    assert!(
        output.status.success(),
        "sc qfailure {service} failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8_lossy(&output.stdout).to_ascii_uppercase();
    assert_eq!(
        text.matches("RESTART").count(),
        restarts,
        "the SCM must hold {restarts} restart actions for {service}: {text}"
    );
    assert!(
        text.contains(&format!("{delay_ms} MILLISECONDS")),
        "each restart waits {delay_ms} ms: {text}"
    );
    assert!(
        text.contains(&format!("{reset_seconds}")),
        "the failure counter resets after {reset_seconds} seconds: {text}"
    );
}

/// The product service this test owns. `Drop` is the `finally`: a panic still uninstalls it.
pub(crate) struct ProductService;

impl Drop for ProductService {
    fn drop(&mut self) {
        let _ = Command::new(launcher_exe())
            .arg("--uninstall-service")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

pub(crate) fn sc(args: &[&str]) -> std::process::Output {
    Command::new(system32("sc.exe"))
        .args(args)
        .output()
        .unwrap_or_else(|error| panic!("cannot run sc.exe: {error}"))
}

/// The service `sc.exe` created. Dropping it stops and deletes the service, so the `finally` holds
/// even when an assertion above it panics.
pub(crate) struct ScmService {
    pub(crate) created: bool,
}

impl ScmService {
    /// The service's Win32 exit code as the SCM records it (`sc query`'s WIN32_EXIT_CODE line).
    pub(crate) fn win32_exit_code(&self) -> Option<u32> {
        let query = sc(&["query", SERVICE_TEST_NAME]);
        let text = String::from_utf8_lossy(&query.stdout);
        let line = text
            .lines()
            .find(|line| line.to_ascii_uppercase().contains("WIN32_EXIT_CODE"))?;
        // sc prints "WIN32_EXIT_CODE    : 0  (0x0)"; the first token after the colon is the code
        // and the parenthesised hex is sc's own restatement of it.
        line.split(':')
            .nth(1)?
            .split_whitespace()
            .next()?
            .parse()
            .ok()
    }

    pub(crate) fn wait_stopped(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            let query = sc(&["query", SERVICE_TEST_NAME]);
            let text = String::from_utf8_lossy(&query.stdout).to_ascii_uppercase();
            if text.contains("STOPPED") {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    /// Stop and delete the service; true when it is gone. Idempotent: deleting what is not there
    /// is success, so a panic before `sc create` cannot turn cleanup into a second failure.
    pub(crate) fn delete(&mut self) -> bool {
        if !self.created {
            return true;
        }
        let _ = sc(&["stop", SERVICE_TEST_NAME]);
        let _ = self.wait_stopped(Duration::from_secs(30));
        // A service that was just asked to stop can be "marked for deletion" (1072) for a moment.
        for _ in 0..20 {
            if sc(&["delete", SERVICE_TEST_NAME]).status.success() {
                self.created = false;
                return true;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        false
    }
}

impl Drop for ScmService {
    fn drop(&mut self) {
        if !self.delete() {
            eprintln!(
                "warning: could not delete the {SERVICE_TEST_NAME} service; the runner is not reused"
            );
        }
    }
}
