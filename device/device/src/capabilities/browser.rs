//! The browser capability (design §4.5): headless Chrome, driven over CDP.
//!
//! **Why a hand-rolled CDP client.** The capability needs its verbs (list, open, navigate, evaluate,
//! screenshot, close, shutdown) against a browser that is already installed on the device and on
//! the CI runners. Playwright would add a Node runtime and a second browser download for a protocol that is
//! JSON over one WebSocket; this module speaks that protocol directly with `tokio-tungstenite`, so
//! the device remains one Rust process.
//!
//! Chocolatey Chrome and Chromium from the distribution both work: [`discover_chrome`] tries
//! `SUMMRISE_CHROME`, then the conventional Linux and Windows paths. The capability chooses the
//! debugger port itself — bind `127.0.0.1:0`, read the port, release the listener — starts Chrome
//! `--headless=new --remote-debugging-port=<port>` with its own profile under
//! `<data>/chrome-profile/<run>`, and probes `GET /json/version` until Chrome names its browser
//! WebSocket endpoint, bounded by [`READINESS_TIMEOUT_MS`]. No `DevToolsActivePort` file is read or
//! trusted: whether Chrome writes it, or when, is not part of this capability's contract. A port
//! taken between choosing it and Chrome binding it makes Chrome exit (a bind failure); that attempt
//! is retried with a new port and profile, at most [`MAX_LAUNCH_ATTEMPTS`] times.
//!
//! Each launch's profile directory is fresh, which matters when a device was killed: its Chrome may
//! still be running and still hold the old profile's lock. A launch sweeps directories a dead
//! process left behind (by age, or by a lock that names no live process), and a graceful [`Browser`]
//! `Drop` removes its own directory after ending the child's tree. The tree is the operating
//! system's to end, not only this process's: on Unix the browser leads its own process group and the
//! group is killed on drop; on Windows it is assigned to a Job Object with
//! `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, so a device terminated by a restart or a crash (where no
//! destructor runs) still takes its browser with it.
//!
//! **The browser is shut down, not only killed.** A page may hold a Web Serial port, and a port is
//! released by the page's own teardown; [`BrowserRegistry::shutdown`] closes every page target
//! before it kills the browser. The device's run loop calls it after the listener stops, so a tab a
//! tool opened and never closed releases its handle even when no client remembers it.
//!
//! **The client is deliberately small.** One command is one `{id, method, params}` message and one
//! matching `{id, result}` reply; events are ignored except for the navigation commit (a main
//! frame's `Page.frameNavigated` or `Page.navigatedWithinDocument`, bound to the navigation by
//! loader id or URL), and then `document.readyState` is polled until the document has finished
//! parsing — a commit only says the document exists, not that its title has been parsed. A fragment
//! navigation has no load event, and an unattributed load event must never end the wait. Every
//! command has a [`COMMAND_TIMEOUT_MS`] bound, and a single message is capped so a broken endpoint
//! cannot make the device allocate without a bound. Page verbs connect to the page's own
//! `webSocketDebuggerUrl`; target verbs use the browser endpoint. Chrome allows both; the page
//! endpoint avoids the attach/session bookkeeping that a flattened browser session would need.
//!
//! **Caps are the capability's.** At most [`MAX_TABS`] pages; an `open` beyond that is refused
//! rather than letting a client fill the device's memory with tabs. An evaluation result is capped
//! at [`EVAL_MAX_BYTES`] and a screenshot at [`SCREENSHOT_MAX_BYTES`] (both the JSON text the
//! client receives, and, for the screenshot, the decoded PNG's length).
//!
//! **Destructive tools.** `open`, `navigate` and `eval` are destructive in the registry's sense:
//! they change what a page holds or run code in it, and no later read can undo the effect. `list`
//! and `screenshot` only observe a page. `close` and `shutdown` are not destructive because they
//! destroy only the session, exactly as `terminal.close` is not: they are the actions a client
//! must be able to take without an approval when a page is wedged, and they create no new effect a
//! reader would have to undo. (A page's unsaved state is the page's, not the device's.)

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::{SinkExt, StreamExt};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::TcpStream;
use tokio::process::{Child as TokioChild, Command as TokioCommand};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async_with_config, MaybeTlsStream, WebSocketStream};

use super::owned::OwnedChild;

#[cfg(unix)]
use nix::sys::signal::kill;
#[cfg(unix)]
use nix::unistd::Pid;

mod broker;
mod cast;
mod cdp;
mod launch;
mod page;
mod registry;
#[cfg(test)]
mod tests;
mod tools;

use broker::BrokerSupervisor;
pub use broker::{BrowseHealth, BrowseMode};
use cast::{now_unix_ms, run_cast, CAST_POLL_MS, CAST_WAIT_MS};
use cdp::{commit_of, event_name, CdpClient, Commit};
#[cfg(test)]
use launch::{is_headless_shell, looks_like_bind_failure, visible_from, LaunchOutcome};
use launch::{
    launch_in_the_user_session, launch_once, next_action, truncate, visible_by_request,
    LaunchAction,
};
use page::Browser;
pub use registry::BrowserRegistry;
#[cfg(all(test, target_os = "linux"))]
pub(crate) use tests::{chrome_or_skip, launch_gate};
#[cfg(test)]
pub use tools::names;
pub use tools::{call, owns};
use tools::{BrowserEvalArgs, BrowserNavigateArgs, BrowserOpenArgs, BrowserTargetArgs};

/// The flag that selects the browse path. Absent or unrecognized values mean `off`.
pub const BROWSE_BROKER_ENV: &str = "SUMMRISE_BROWSE_BROKER";
/// The per-boot token is passed in the environment, never in the broker's argv.
pub const BROWSE_TOKEN_ENV: &str = "SUMMRISE_BROWSE_TOKEN";

/// The most page targets one device may have open at once.
pub const MAX_TABS: usize = 8;

/// The largest evaluation result `browser.eval` returns, as serialized JSON.
pub const EVAL_MAX_BYTES: usize = 1024 * 1024;

/// The largest screenshot `browser.screenshot` returns, as the decoded PNG's length.
pub const SCREENSHOT_MAX_BYTES: usize = 8 * 1024 * 1024;

/// The largest screencast frame `browser.cast` returns, as the base64 JPEG's length. Chrome's frames
/// are smaller than its screenshots by construction (JPEG, one frame), but the cap is the same
/// service: a frame is JSON the caller has to hold.
pub const CAST_MAX_BYTES: usize = 8 * 1024 * 1024;

/// How long a screencast may go unpolled before its task stops Chrome's stream: a console tab that
/// was closed or navigated away should not leave Chrome encoding frames nobody reads.
pub const CAST_IDLE_MS: u64 = 60_000;

/// One screencast frame: a base64 JPEG Chrome produced for a page, with its size and arrival time.
#[derive(Clone)]
pub struct CastFrame {
    /// The base64-encoded JPEG.
    pub data: String,
    /// The page's width in device pixels, as the frame's metadata reports it.
    pub width: u64,
    /// The page's height in device pixels.
    pub height: u64,
    /// When the device received the frame, in Unix milliseconds.
    pub at_ms: u64,
}

/// How long one CDP command, one HTTP target-list read, or one CDP connect may take.
pub const COMMAND_TIMEOUT_MS: u64 = 10_000;

/// How long shutdown may spend closing pages before it kills the browser anyway.
///
/// Closing is what lets a page release a Web Serial handle itself, so it deserves a real moment; a
/// wedged page must not hold the device's exit open, so the bound is short and the kill is the
/// fallback.
const SHUTDOWN_CLOSE_TIMEOUT_MS: u64 = 2_000;

/// How long Chrome may take to answer its DevTools HTTP endpoint before an attempt fails.
///
/// This is a launch bound, not a command bound, and it is generous on purpose: on 2026-10-28 a CI
/// runner started Chrome, Chrome printed "DevTools listening", and its HTTP endpoint did not answer
/// for the whole 30 s under load — the re-run passed. The bound is 60 s now; a browser that has
/// genuinely failed still exits and is caught by `try_wait` long before it.
const READINESS_TIMEOUT_MS: u64 = 60_000;

/// How many launch attempts a port taken between choosing it and Chrome binding it may cost.
const MAX_LAUNCH_ATTEMPTS: u8 = 3;

/// How often the readiness probe asks `/json/version` while Chrome is starting.
const PROBE_INTERVAL_MS: u64 = 100;

/// How long one readiness request may take before the probe asks again.
const PROBE_REQUEST_TIMEOUT_MS: u64 = 1_000;

/// How often the ready-state poll asks a committed document whether parsing has finished.
///
/// A commit means the document exists; the parser can still be waiting on a script, so an immediate
/// evaluation may see an empty title. `document.readyState` turns `interactive` when the markup is
/// parsed, which is the first state in which the title is guaranteed.
const READY_STATE_POLL_MS: u64 = 50;

/// How old a leftover profile directory must be before a launch sweeps it.
const PROFILE_MAX_AGE_MS: u64 = 24 * 60 * 60 * 1000;

/// Chrome's stderr log inside a launch's profile directory.
const CHROME_STDERR: &str = "chrome.stderr";

/// How many bytes of Chrome's stderr a launch failure quotes.
const STDERR_TAIL_BYTES: u64 = 4 * 1024;

/// The largest CDP message the client accepts.
///
/// A screenshot is 8 MiB decoded, which is about 10.7 MiB of base64 plus the JSON envelope; 16 MiB
/// leaves room for that and refuses a message that is not a screenshot at all. Tungstenite enforces
/// the same bound while it reassembles frames, before this module sees the bytes.
const MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;

/// The largest `/json/list` body the capability reads. Eight tabs are a few kilobytes.
const MAX_TARGET_LIST_BYTES: usize = 1024 * 1024;

/// How many events are remembered while a command awaits its reply.
///
/// The only event the capability waits for is `Page.loadEventFired`, and it may arrive while the
/// `Page.navigate` reply is still being read. A short queue closes that race without buffering an
/// unbounded event stream.
const MAX_BUFFERED_EVENTS: usize = 16;

/// How much of a JavaScript exception or navigation failure a refusal keeps.
const MAX_ERROR_BYTES: usize = 4 * 1024;

/// How much of a URL a navigation refusal echoes. A URL is client input; the message stays bounded.
const MAX_URL_IN_ERROR_BYTES: usize = 512;

/// The base64 encoding of the eight-byte PNG signature.
///
/// Chrome says `format: "png"` in the request, and this checks the reply is what was asked for.
/// Comparing the encoded prefix avoids decoding a megabyte only to throw it away.
const PNG_BASE64_PREFIX: &str = "iVBORw0KGgo";

/// The Chromium executables [`discover_chrome`] tries, in order, when `SUMMRISE_CHROME` names none.
///
/// Edge is Chromium: it takes the same `--headless=new` flags and the same CDP, and Windows 11
/// carries it without Chrome. A machine with only Edge used to answer ChromeNotFound; that is a
/// missing candidate, not a missing browser.
///
/// Paths for both platforms are listed unconditionally: a path for the other platform simply does
/// not exist, so the check stays one `is_file` per candidate and the function is not a `cfg` maze.
const CHROME_CANDIDATES: &[&str] = &[
    "/usr/bin/google-chrome",
    "/usr/bin/google-chrome-stable",
    "/usr/bin/chromium",
    "/usr/bin/chromium-browser",
    "/snap/bin/chromium",
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/Applications/Chromium.app/Contents/MacOS/Chromium",
    r"C:\Program Files\Google\Chrome\Application\chrome.exe",
    r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
    r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
    r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
];

/// One target, as `browser.list` reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetInfo {
    /// The target id every other browser tool takes.
    pub id: String,
    /// The document title Chrome reports; empty while a page is still loading.
    pub title: String,
    /// The document URL.
    pub url: String,
    /// Chrome's target type: `page`, `background_page`, `service_worker`, ...
    pub kind: String,
}

/// The value one `browser.eval` produced.
#[derive(Clone, Debug, PartialEq)]
pub struct EvalValue {
    /// The JavaScript type name Chrome reports (`string`, `number`, `object`, `undefined`, ...).
    pub kind: String,
    /// The value itself when `returnByValue` could produce one; `None` for `undefined`, a function
    /// or a value that has no JSON form.
    pub value: Option<Value>,
}

/// One captured screenshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Screenshot {
    /// The base64-encoded PNG Chrome returned.
    pub data: String,
    /// The decoded PNG's length in bytes.
    pub bytes: usize,
}

/// Why a browser operation was refused or failed.
///
/// These are typed rather than stringly so the MCP surface can render them and a test can name the
/// rule it proves.
#[derive(Debug)]
pub enum BrowserError {
    /// No browser is live, or an explicit Stop ended it. Reads must not relaunch it.
    Stopped,
    /// Neither `SUMMRISE_CHROME` nor a conventional path names a Chrome executable.
    ChromeNotFound,
    /// The executable exists but the process could not be started.
    Spawn {
        /// The executable that was tried.
        path: String,
        /// The operating system's message.
        message: String,
    },
    /// Chrome started but did not open its debugger endpoint in time.
    Launch(String),
    /// A command did not answer within [`COMMAND_TIMEOUT_MS`].
    Timeout {
        /// The command that was waiting.
        method: &'static str,
        /// The bound that elapsed.
        timeout_ms: u64,
    },
    /// Chrome answered a command with an error.
    Protocol {
        /// The command that failed.
        method: &'static str,
        /// Chrome's message.
        message: String,
    },
    /// The WebSocket transport failed or closed.
    WebSocket {
        /// The transport's message.
        message: String,
    },
    /// The HTTP side of CDP (the target list) failed.
    Http {
        /// The status code, when a response arrived.
        status: Option<u16>,
        /// What went wrong.
        message: String,
    },
    /// One CDP message exceeded [`MAX_MESSAGE_BYTES`].
    MessageTooLarge {
        /// The message's size.
        bytes: usize,
        /// The cap.
        max: usize,
    },
    /// Chrome's HTTP reply exceeded the capability's read bound.
    ResponseTooLarge {
        /// The body's size.
        bytes: usize,
        /// The cap.
        max: usize,
    },
    /// The browser already holds [`MAX_TABS`] pages.
    TooManyTabs {
        /// The cap.
        max: usize,
    },
    /// The target id names no open page.
    UnknownTarget,
    /// The target belongs to another work Session, or to Machine work.
    TargetSessionMismatch,
    /// The requested URL did not produce a loaded document: Chrome refused it, showed its error
    /// page, or no commit arrived within [`COMMAND_TIMEOUT_MS`].
    Navigation {
        /// The URL that was asked for, bounded for the message.
        url: String,
        /// Chrome's error text, or the deadline that elapsed.
        message: String,
    },
    /// The expression threw.
    Eval {
        /// The exception's description, bounded.
        message: String,
    },
    /// The evaluation result exceeded [`EVAL_MAX_BYTES`].
    ResultTooLarge {
        /// The serialized result's size.
        bytes: usize,
        /// The cap.
        max: usize,
    },
    /// The screenshot exceeded [`SCREENSHOT_MAX_BYTES`].
    ScreenshotTooLarge {
        /// The decoded PNG's size.
        bytes: usize,
        /// The cap.
        max: usize,
    },
    /// Chrome returned something that is not a PNG.
    Screenshot(String),
    /// The profile directory could not be created or used.
    Io(io::Error),
}

impl fmt::Display for BrowserError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BrowserError::Stopped => {
                write!(f, "the browser is stopped; open a tab to start it")
            }
            BrowserError::ChromeNotFound => write!(
                f,
                "no Chrome, Chromium or Edge was found; install one or set SUMMRISE_CHROME to its executable"
            ),
            BrowserError::Spawn { path, message } => {
                write!(f, "cannot start {path}: {message}")
            }
            BrowserError::Launch(message) => write!(f, "the browser did not start: {message}"),
            BrowserError::Timeout { method, timeout_ms } => {
                write!(f, "{method} did not answer within {timeout_ms} ms")
            }
            BrowserError::Protocol { method, message } => {
                write!(f, "{method} failed: {message}")
            }
            BrowserError::WebSocket { message } => {
                write!(f, "the browser's CDP connection failed: {message}")
            }
            BrowserError::Http { status, message } => match status {
                Some(status) => {
                    write!(
                        f,
                        "cannot read the browser's target list (HTTP {status}): {message}"
                    )
                }
                None => write!(f, "cannot read the browser's target list: {message}"),
            },
            BrowserError::MessageTooLarge { bytes, max } => {
                write!(f, "a CDP message is {bytes} bytes; the cap is {max}")
            }
            BrowserError::ResponseTooLarge { bytes, max } => {
                write!(f, "Chrome's reply is {bytes} bytes; the cap is {max}")
            }
            BrowserError::TooManyTabs { max } => {
                write!(f, "the browser already holds {max} tabs; close one first")
            }
            BrowserError::UnknownTarget => {
                write!(
                    f,
                    "the target is not an open page in this browser; use browser.list"
                )
            }
            BrowserError::TargetSessionMismatch => {
                write!(f, "the target belongs to another work session")
            }
            BrowserError::Navigation { url, message } => {
                write!(f, "the page {url} did not load: {message}")
            }
            BrowserError::Eval { message } => write!(f, "the expression failed: {message}"),
            BrowserError::ResultTooLarge { bytes, max } => {
                write!(f, "the result is {bytes} bytes; the cap is {max}")
            }
            BrowserError::ScreenshotTooLarge { bytes, max } => {
                write!(f, "the screenshot is {bytes} bytes; the cap is {max}")
            }
            BrowserError::Screenshot(message) => write!(f, "the screenshot was refused: {message}"),
            BrowserError::Io(error) => {
                write!(f, "the browser profile could not be used: {error}")
            }
        }
    }
}

impl std::error::Error for BrowserError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            BrowserError::Io(error) => Some(error),
            _ => None,
        }
    }
}

/// The Chrome binary this device would start: `SUMMRISE_CHROME`, then the conventional paths.
///
/// The environment variable wins only when it names an existing file; otherwise the search falls
/// through, so a stale variable on an operator's shell does not hide an installed browser.
pub fn discover_chrome(install: Option<&Path>) -> Option<PathBuf> {
    if let Some(configured) = std::env::var_os("SUMMRISE_CHROME") {
        let path = PathBuf::from(configured);
        if path.is_file() {
            return Some(path);
        }
    }
    if let Some(install) = install {
        if let Some(managed) = managed_chrome(install) {
            return Some(managed);
        }
    }
    CHROME_CANDIDATES
        .iter()
        .map(PathBuf::from)
        .find(|path| path.is_file())
}

/// The browser the installer put under `<install>rowser\current`.
///
/// The pack is the product's own browser: it does not depend on what the machine happens to have
/// installed, and on a service account it is the only Chromium that can be trusted to start. The
/// installer preserves `current` across upgrades; a missing pack is a fallback, not an error here.
fn managed_chrome(install: &Path) -> Option<PathBuf> {
    let current = install.join("browser").join("current");
    // The Windows pack carries `.exe`; the Unix packs do not. Both spellings are listed on every
    // platform (a name that is not there costs one `is_file`), so the same resolver serves all three
    // and an installer that lays down either layout is found.
    [
        "chrome-headless-shell.exe",
        "chrome.exe",
        "chrome-headless-shell",
        "chrome",
        "Chromium",
    ]
    .into_iter()
    .map(|name| current.join(name))
    .find(|path| path.is_file())
}

/// One target as `/json/list` spells it.
#[derive(Clone, Debug, Deserialize)]
struct TargetEntry {
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    url: String,
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(rename = "webSocketDebuggerUrl", default)]
    web_socket_url: String,
}

impl From<TargetEntry> for TargetInfo {
    fn from(entry: TargetEntry) -> TargetInfo {
        TargetInfo {
            id: entry.id,
            title: entry.title,
            url: entry.url,
            kind: entry.kind,
        }
    }
}

/// A navigation refusal that names the URL it was asked for.
fn navigation_error(url: &str, message: &str) -> BrowserError {
    BrowserError::Navigation {
        url: truncate(url, MAX_URL_IN_ERROR_BYTES),
        message: truncate(message, MAX_ERROR_BYTES),
    }
}

/// Whether a document's `readyState` means its markup has been parsed.
fn parsed(state: &str) -> bool {
    state == "interactive" || state == "complete"
}

/// Poll `document.readyState` until the committed document has finished parsing.
///
/// The commit event says the document exists; the parser may still be waiting on a script, in which
/// case the title is not in the DOM yet. Polling the document itself is the only answer Chrome
/// gives to "has the parser finished". A protocol error is retried (the document can be replaced
/// mid-poll); a transport failure is returned as itself; the deadline is a navigation refusal.
async fn wait_for_ready_state(
    page: &mut CdpClient,
    deadline: Instant,
    url: &str,
) -> Result<(), BrowserError> {
    let expired = || {
        navigation_error(
            url,
            &format!("the document did not finish parsing within {COMMAND_TIMEOUT_MS} ms"),
        )
    };
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(expired());
        }
        let evaluate = page.command(
            "Runtime.evaluate",
            json!({ "expression": "document.readyState", "returnByValue": true }),
        );
        match tokio::time::timeout(remaining, evaluate).await {
            Ok(Ok(reply)) => {
                let state = reply
                    .get("result")
                    .and_then(|result| result.get("value"))
                    .and_then(Value::as_str);
                if state.is_some_and(parsed) {
                    return Ok(());
                }
            }
            Ok(Err(BrowserError::Protocol { .. })) => {}
            Ok(Err(BrowserError::Timeout { .. })) | Err(_) => return Err(expired()),
            Ok(Err(error)) => return Err(error),
        }
        if Instant::now() >= deadline {
            return Err(expired());
        }
        tokio::time::sleep(Duration::from_millis(READY_STATE_POLL_MS)).await;
    }
}

/// A fresh profile directory name for one launch.
///
/// The pid and nanosecond stamp make it unique across processes and restarts; the counter makes it
/// unique within a process even if two launches start in the same clock tick.
fn profile_name() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    format!(
        "run-{}-{nanos}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// Remove profile directories a previous process could not remove itself.
///
/// This runs **before** the current launch picks its directory, so it can never remove that one. A
/// directory is removed when it is a day old, or when its `SingletonLock` names no live process.
/// On Unix a directory whose lock names a live process is never touched: that is a Chrome the
/// killed device left running, and deleting its profile would break a browser this device can still
/// observe. Windows cannot read a pid from the lock, so only the age rule applies there.
fn sweep_profiles(profiles: &Path) {
    let Ok(entries) = fs::read_dir(profiles) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let path = entry.path();
        let owner = lock_owner_running(&path);
        if owner == Some(true) {
            continue;
        }
        let old = entry
            .metadata()
            .ok()
            .and_then(|metadata| metadata.modified().ok())
            .and_then(|modified| SystemTime::now().duration_since(modified).ok())
            .is_some_and(|age| age >= Duration::from_millis(PROFILE_MAX_AGE_MS));
        let stale_lock = owner == Some(false);
        if old || stale_lock {
            let _ = fs::remove_dir_all(&path);
        }
    }
}

/// Whether the profile's `SingletonLock` names a process this host still has.
///
/// `None` means the platform cannot tell (no `SingletonLock`, or Windows, where only the age rule
/// applies). Chrome writes the lock as a symlink to `<hostname>-<pid>`.
#[cfg(unix)]
fn lock_owner_running(profile: &Path) -> Option<bool> {
    let target = fs::read_link(profile.join("SingletonLock")).ok()?;
    let pid = target
        .to_string_lossy()
        .rsplit('-')
        .next()
        .and_then(|pid| pid.parse::<i32>().ok())?;
    if pid <= 1 {
        return Some(false);
    }
    Some(kill(Pid::from_raw(pid), None).is_ok())
}

/// Windows: the lock format is not a pid, so removal is left to the age rule, the safe direction.
#[cfg(not(unix))]
fn lock_owner_running(_profile: &Path) -> Option<bool> {
    None
}

/// The number of bytes a canonical base64 string decodes to.
fn decoded_base64_len(data: &str) -> usize {
    let padding = data.bytes().rev().take_while(|byte| *byte == b'=').count();
    (data.len() / 4 * 3).saturating_sub(padding.min(2))
}
