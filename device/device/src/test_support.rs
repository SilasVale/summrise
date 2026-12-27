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

/// The shell a test PTY starts when the test expects the session to run on every platform:
/// `cmd.exe` on Windows, where `terminal.create` without a shell is refused by design, and the
/// Unix default `bash` elsewhere.
pub(crate) fn pty_shell() -> &'static str {
    if cfg!(windows) {
        "cmd.exe"
    } else {
        "bash"
    }
}

/// A `terminal.create` request a test expects to start, naming the platform's shell.
pub(crate) fn pty_create() -> serde_json::Value {
    serde_json::json!({ "kind": "pty", "shell": pty_shell() })
}

/// A command line for a test PTY that must actually run: a Windows console runs a line only when
/// it receives the Return key (CRLF), while a Unix pty takes a bare LF.
pub(crate) fn pty_command_line(command: &str) -> Vec<u8> {
    format!("{command}{}", if cfg!(windows) { "\r\n" } else { "\n" }).into_bytes()
}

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
        // Windows tests write identity keys, role files, boot credentials and session stores
        // straight into this directory. Production writers protect every one of them; the test
        // fixture directory must carry the same SYSTEM/Administrators-only DACL before the first
        // write so those files inherit it instead of the runner temp directory's looser ACL.
        #[cfg(windows)]
        summrise_winsec::protect_dir(&path).expect("the test directory is protected");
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

impl std::ops::Deref for TempDir {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}
