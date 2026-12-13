//! `summrise-device` — the app runtime (design §4.1, §4.2).
//!
//! The launcher owns the app binary; this process owns everything the app is for: the state file,
//! the loopback API, the update stager and the swap request. It reads its configuration once,
//! records its start, and serves until it is stopped. When `--console-url` and
//! `--console-token-file` are both configured it also keeps the outbound console channel, which is
//! the operator's remote MCP path (design §5.2); when `--mesh-broker` is configured it joins the
//! mesh, publishes where it can be reached and serves the same MCP surface to a peer (the same
//! section's target). Without those flags the device is local-only, as before.
//! The hidden `--stage` mode runs the stager and hands the release to the launcher — the supervisor's
//! `swap.request.json` on a pre-versioned install, the launcher's `--apply` under `current.txt` — for
//! the Windows lifecycle test and for a human reproducing a refusal without an HTTP client. The
//! hidden `--check-update <url>` mode fetches a signed release document, verifies and stages it, and
//! makes the same handoff. The `--enroll <console-url> <code>` mode registers
//! this device with the operator's console before a supervised install: it writes the registration
//! token and merges the console link the service reads at start.

#![forbid(unsafe_code)]

mod activity;
mod activity_contract;
mod browse;
mod capabilities;
mod config;
mod console;
mod console_entry;
mod enroll;
mod entry;
mod event_log;
mod files_baseline;
mod fsutil;
mod helper;
mod host;
mod http;
mod identity;
mod live_resource;
mod lock;
mod mcp;
mod mesh;
mod node;
mod ops_console;
mod panel;
mod panel_file_diff;
mod panel_ops;
mod panel_workspace;
mod principal;
// The supervised plugin subsystem is its own crate; the alias keeps every `crate::plugins::...`
// path in this binary unchanged.
pub use summrise_plugin_host as plugins;
mod remote;
mod repair_task;
mod restart;
mod restarts;
mod revocations;
mod runs_dedupe;
mod runs_exit;
mod runs_live;
mod runs_pending;
mod serve;
mod store;
mod txns;
mod update;
mod update_check;
mod update_source;
mod updater;
mod watchdog;
mod winsys;

use std::ffi::OsString;
use std::process::ExitCode;

use config::Config;
use serve::{
    check_update_exit_code, check_update_from_args, clear_update_source_from_args,
    report_check_update, report_swap, set_update_source_from_args, stage_from_args,
    CheckUpdateModeError, StageModeError, BASELINE_SIDECAR,
};

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if args.first().and_then(|argument| argument.to_str()) == Some("--stage") {
        return match stage_from_args(&args[1..]) {
            Ok(result) => {
                report_swap(&result);
                ExitCode::from(result.outcome.exit_code())
            }
            Err(StageModeError::Usage) => {
                eprintln!(
                    "summrise-device: --stage needs <artifact> <manifest.json> \
                     [--install <install>] [--data <data>] [--force-reinstall <sha256>] \
                     (the rolled-back guard reads the state document only when --data is given)"
                );
                ExitCode::from(2)
            }
            Err(StageModeError::Refused(reason)) => {
                eprintln!("summrise-device: refusing the update: {reason}");
                ExitCode::from(4)
            }
            Err(StageModeError::Failed(error)) => {
                eprintln!("summrise-device: {error}");
                ExitCode::FAILURE
            }
        };
    }
    if args.first().and_then(|argument| argument.to_str()) == Some("--check-record") {
        return match check_record_from_args(&args[1..]) {
            Ok(facts) => {
                println!("{facts}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("summrise-device: {error}");
                ExitCode::from(2)
            }
        };
    }
    if args.first().and_then(|argument| argument.to_str()) == Some("--browse-broker") {
        return match browse::from_args(&args[1..]).await {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("summrise-device: --browse-broker: {error}");
                ExitCode::from(2)
            }
        };
    }
    if args.first().and_then(|argument| argument.to_str()) == Some("--check-update") {
        let result = check_update_from_args(&args[1..]).await;
        match &result {
            Ok(outcome) => report_check_update(outcome),
            Err(CheckUpdateModeError::Usage) => eprintln!(
                "summrise-device: --check-update needs <url> [--channel stable|canary] \
                 [--revocations <url>] [--install <install>] [--data <data>] \
                 [--force-reinstall <sha256>]"
            ),
            Err(CheckUpdateModeError::MissingData) => eprintln!(
                "summrise-device: cannot read the installed release and its rollback memory; \
                 pass --data <data> (or set SUMMRISE_DATA) naming the directory that holds \
                 state.json — <install>/baseline/current/{BASELINE_SIDECAR} carries no rollback \
                 memory, so it cannot replace the state document"
            ),
            Err(CheckUpdateModeError::Refused(reason))
            | Err(CheckUpdateModeError::Failed(reason)) => {
                eprintln!("summrise-device: {reason}");
            }
        }
        return ExitCode::from(check_update_exit_code(&result));
    }
    if args.first().and_then(|argument| argument.to_str()) == Some("--set-update-source") {
        return set_update_source_from_args(&args[1..]);
    }
    if args.first().and_then(|argument| argument.to_str()) == Some("--update-source-clear") {
        return clear_update_source_from_args(&args[1..]);
    }
    if args.first().and_then(|argument| argument.to_str()) == Some("--enroll") {
        return match enroll::enroll_from_args(&args[1..]).await {
            Ok(enrollment) => {
                println!("enrolled {}", enrollment.id);
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("summrise-device: {error}");
                ExitCode::from(error.exit_code())
            }
        };
    }

    let config = match Config::from_args() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("summrise-device: {error}");
            return ExitCode::from(2);
        }
    };

    match serve::run(config).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("summrise-device: {error}");
            ExitCode::FAILURE
        }
    }
}

/// `--check-record <dir>`: verify the record a running build keeps, and print its facts.
///
/// The release milestone asks that a deployed build's record be verified, not assumed. This mode is
/// that check: the same `record.db` the bus wrote, opened by the same crate, checked with SQLite's
/// own integrity check and reported as one JSON line (path, size, schema, sequence bounds, moments).
/// A missing record is a failure with exit 2, never an empty success.
fn check_record_from_args(args: &[std::ffi::OsString]) -> Result<serde_json::Value, String> {
    let dir = args
        .first()
        .ok_or_else(|| "--check-record needs <data dir>".to_owned())?;
    let path = std::path::Path::new(dir).join(summrise_bus::RECORD_FILE);
    if !path.exists() {
        return Err(format!("no record at {}", path.display()));
    }
    let bus = summrise_bus::Bus::open(std::path::Path::new(dir))
        .map_err(|error| format!("{}: {error}", path.display()))?;
    bus.check()
        .map_err(|error| format!("{}: {error}", path.display()))?;
    let facts = bus
        .facts()
        .map_err(|error| format!("{}: {error}", path.display()))?;
    let (oldest, newest) = bus
        .span()
        .map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(serde_json::json!({
        "ok": true,
        "record": facts,
        "oldest_ts_ms": oldest,
        "newest_ts_ms": newest,
    }))
}

#[cfg(test)]
mod test_support {
    //! Test-only filesystem and HTTP plumbing shared by the module tests.

    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use std::sync::Arc;

    use axum::{routing::get, Json, Router};
    use ed25519_dalek::SigningKey;
    use summrise_release::sign::{sign_document, SignRequest};
    use summrise_release::Channel;
    use tokio::net::TcpListener;

    static NEXT: AtomicU64 = AtomicU64::new(0);

    /// A local release server: the signed document and its artifact on one origin.
    pub(crate) struct ReleaseServer {
        pub(crate) document_url: String,
        pub(crate) artifact_hits: Arc<AtomicUsize>,
        _handle: tokio::task::JoinHandle<()>,
    }

    /// Sign `artifact` for `version`/`channel` and serve the document and the artifact on loopback.
    pub(crate) async fn serve_release(
        key: &SigningKey,
        version: &str,
        channel: Channel,
        min_version: &str,
        artifact: Vec<u8>,
    ) -> ReleaseServer {
        serve_release_impl(key, version, channel, min_version, artifact, None).await
    }

    /// The same server, plus a list at the artifact's sibling `/revocations.json`.
    pub(crate) async fn serve_release_with_revocations(
        key: &SigningKey,
        version: &str,
        channel: Channel,
        min_version: &str,
        artifact: Vec<u8>,
        list: Vec<u8>,
    ) -> ReleaseServer {
        serve_release_impl(key, version, channel, min_version, artifact, Some(list)).await
    }

    async fn serve_release_impl(
        key: &SigningKey,
        version: &str,
        channel: Channel,
        min_version: &str,
        artifact: Vec<u8>,
        list: Option<Vec<u8>>,
    ) -> ReleaseServer {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback listener");
        let base = format!("http://{}", listener.local_addr().expect("an address"));
        let artifact_url = format!("{base}/artifact");
        let document = sign_document(
            key,
            &artifact,
            &SignRequest {
                version,
                channel,
                artifact_url: &artifact_url,
                min_version,
                issued_at_ms: summrise_release::now_ms(),
                allow_plaintext: false,
            },
        )
        .expect("the fixture document signs");
        let hits = Arc::new(AtomicUsize::new(0));
        let handler_hits = Arc::clone(&hits);
        let app = Router::new()
            .route(
                "/release.json",
                get(move || {
                    let document = document.clone();
                    async move { Json(document) }
                }),
            )
            .route(
                "/artifact",
                get(move || {
                    handler_hits.fetch_add(1, Ordering::SeqCst);
                    let artifact = artifact.clone();
                    async move { artifact }
                }),
            );
        let app = match list {
            Some(bytes) => app.route(
                "/revocations.json",
                get(move || {
                    let bytes = bytes.clone();
                    async move { bytes }
                }),
            ),
            None => app,
        };
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        ReleaseServer {
            document_url: format!("{base}/release.json"),
            artifact_hits: hits,
            _handle: handle,
        }
    }

    /// Whether `pid` is no longer running.
    ///
    /// A signalled process can be a zombie: `kill(pid, 0)` still succeeds until it is reaped, and
    /// in a container whose PID 1 does not reap that can be indefinitely. Linux's
    /// `/proc/<pid>/stat` state `Z` is the honest answer there; on other Unix the signal check is
    /// all there is.
    #[cfg(unix)]
    pub(crate) fn process_is_dead(pid: u32) -> bool {
        use nix::sys::signal::{kill, Signal};
        use nix::unistd::Pid;

        // pid 0 means "this process group" to kill(2); pid 1 is init. Neither is a child a test
        // started.
        if pid <= 1 {
            return true;
        }
        if kill(Pid::from_raw(pid as i32), None::<Signal>).is_err() {
            return true;
        }
        #[cfg(target_os = "linux")]
        {
            // `pid (comm) state ppid ...`; comm may contain spaces or parentheses, so the state is
            // read after the last ')'. On a machine whose PID 1 does not reap, a signalled child is
            // a zombie forever and only this field says it is not running.
            if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) {
                if let Some((_, fields)) = stat.rsplit_once(')') {
                    if fields.split_whitespace().next() == Some("Z") {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Wait up to `timeout` in 10 ms steps for `pid` to stop running; true when it did.
    ///
    /// The deadline is the assertion point: a kernel that has not finished tearing a process down
    /// gets the whole window, and a zombie (signalled but not reaped) counts as not running.
    #[cfg(unix)]
    pub(crate) async fn wait_until_dead(pid: u32, timeout: std::time::Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            if process_is_dead(pid) {
                return true;
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }

    /// A uniquely named directory under the system temp directory, removed when dropped.
    pub(crate) struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        pub(crate) fn new(label: &str) -> Self {
            let unique = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "summrise-device-test-{}-{unique}-{label}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("the test directory is creatable");
            Self { path }
        }

        pub(crate) fn join(&self, name: &str) -> PathBuf {
            self.path.join(name)
        }
    }

    impl AsRef<Path> for TempDir {
        fn as_ref(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn check_record_reports_a_record_and_refuses_a_missing_one() {
        let dir = super::test_support::TempDir::new("check-record-mode");
        {
            let path: &std::path::Path = dir.as_ref();
            let bus = summrise_bus::Bus::open(path).expect("the record opens");
            bus.publish("boot", serde_json::json!({}))
                .expect("a row writes");
        }
        let facts = super::check_record_from_args(&[dir.as_ref().as_os_str().to_owned()])
            .expect("the record checks");
        assert_eq!(facts["ok"], true);
        assert_eq!(facts["record"]["last_seq"], 1);
        assert_eq!(facts["record"]["schema_version"], 1);
        assert!(
            facts["record"]["path"]
                .as_str()
                .is_some_and(|path| path.ends_with("record.db")),
            "{facts}"
        );
        assert!(facts["oldest_ts_ms"].as_i64().is_some(), "{facts}");

        let missing = super::test_support::TempDir::new("check-record-missing");
        assert!(
            super::check_record_from_args(&[missing.as_ref().as_os_str().to_owned()]).is_err(),
            "a missing record is a failure, not an empty success"
        );
    }
}
