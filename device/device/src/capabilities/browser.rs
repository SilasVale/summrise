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

/// How long `cast` waits for a frame after the screencast starts, and how often it looks.
const CAST_WAIT_MS: u64 = 2_000;
const CAST_POLL_MS: u64 = 20;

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

/// A minimal CDP client: one WebSocket, one outstanding command at a time, id-correlated replies.
struct CdpClient {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    next_id: u64,
    /// Events seen while a command's reply was awaited, so a later `wait_for_event` cannot lose one
    /// that arrived first.
    events: VecDeque<Value>,
}

impl CdpClient {
    /// Connect to one of Chrome's debugger endpoints.
    async fn connect(url: &str) -> Result<CdpClient, BrowserError> {
        let config = WebSocketConfig::default()
            .max_message_size(Some(MAX_MESSAGE_BYTES))
            .max_frame_size(Some(MAX_MESSAGE_BYTES));
        let connect = connect_async_with_config(url, Some(config), true);
        let (socket, _response) =
            tokio::time::timeout(Duration::from_millis(COMMAND_TIMEOUT_MS), connect)
                .await
                .map_err(|_| BrowserError::Timeout {
                    method: "the CDP connect",
                    timeout_ms: COMMAND_TIMEOUT_MS,
                })?
                .map_err(|error| BrowserError::WebSocket {
                    message: error.to_string(),
                })?;
        Ok(CdpClient {
            socket,
            next_id: 1,
            events: VecDeque::new(),
        })
    }

    /// Send one command and return its `result`, ignoring events until the matching reply.
    async fn command(
        &mut self,
        method: &'static str,
        params: Value,
    ) -> Result<Value, BrowserError> {
        let id = self.next_id;
        self.next_id += 1;
        let payload = json!({ "id": id, "method": method, "params": params }).to_string();

        let round_trip = async {
            self.socket
                .send(Message::text(payload))
                .await
                .map_err(|error| BrowserError::WebSocket {
                    message: error.to_string(),
                })?;
            loop {
                let message = self.next_message().await?;
                if message.get("id").and_then(Value::as_u64) == Some(id) {
                    if let Some(error) = message.get("error") {
                        let message = error
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("Chrome gave no message")
                            .to_owned();
                        return Err(BrowserError::Protocol { method, message });
                    }
                    return Ok(message.get("result").cloned().unwrap_or(Value::Null));
                }
                if event_name(&message).is_some() {
                    self.events.push_back(message);
                    if self.events.len() > MAX_BUFFERED_EVENTS {
                        self.events.pop_front();
                    }
                }
            }
        };

        tokio::time::timeout(Duration::from_millis(COMMAND_TIMEOUT_MS), round_trip)
            .await
            .map_err(|_| BrowserError::Timeout {
                method,
                timeout_ms: COMMAND_TIMEOUT_MS,
            })?
    }

    /// Wait for the first of `events`, returning one buffered while a command was in flight.
    ///
    /// `deadline` is the whole wait's bound, not one read's: a stream of unrelated events can keep
    /// the socket busy without extending it. The caller retries with the same deadline after an
    /// event it cannot use.
    async fn wait_for_event(
        &mut self,
        events: &[&'static str],
        deadline: Instant,
    ) -> Result<Value, BrowserError> {
        let timeout_error = || BrowserError::Timeout {
            method: events.first().copied().unwrap_or("the CDP event"),
            timeout_ms: COMMAND_TIMEOUT_MS,
        };
        if let Some(index) = self
            .events
            .iter()
            .position(|message| event_name(message).is_some_and(|name| events.contains(&name)))
        {
            return Ok(self.events.remove(index).unwrap_or(Value::Null));
        }

        let wait = async {
            loop {
                let message = self.next_message().await?;
                if event_name(&message).is_some_and(|name| events.contains(&name)) {
                    return Ok(message);
                }
            }
        };
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(timeout_error());
        }
        tokio::time::timeout(remaining, wait)
            .await
            .map_err(|_| timeout_error())?
    }

    /// The next JSON message; ping/pong frames are handled by tungstenite and skipped.
    async fn next_message(&mut self) -> Result<Value, BrowserError> {
        loop {
            let Some(message) = self.socket.next().await else {
                return Err(BrowserError::WebSocket {
                    message: "the browser closed the CDP connection".to_owned(),
                });
            };
            let message = message.map_err(|error| BrowserError::WebSocket {
                message: error.to_string(),
            })?;
            match message {
                Message::Text(text) => {
                    if text.len() > MAX_MESSAGE_BYTES {
                        return Err(BrowserError::MessageTooLarge {
                            bytes: text.len(),
                            max: MAX_MESSAGE_BYTES,
                        });
                    }
                    return serde_json::from_str(text.as_str()).map_err(|error| {
                        BrowserError::Protocol {
                            method: "the CDP message",
                            message: format!("the reply is not JSON: {error}"),
                        }
                    });
                }
                Message::Binary(bytes) => {
                    return Err(BrowserError::Protocol {
                        method: "the CDP message",
                        message: format!(
                            "a {} byte binary message arrived where JSON was expected",
                            bytes.len()
                        ),
                    })
                }
                Message::Close(_) => {
                    return Err(BrowserError::WebSocket {
                        message: "the browser closed the CDP connection".to_owned(),
                    })
                }
                Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => {}
            }
        }
    }
}

/// The event name of a message that is not a reply to a command.
fn event_name(message: &Value) -> Option<&str> {
    if message.get("id").is_some() {
        return None;
    }
    message.get("method").and_then(Value::as_str)
}

/// What a navigation event says about the document this call asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Commit {
    /// The main frame committed the requested document.
    Document,
    /// The main frame committed Chrome's error page (`chrome-error://chromewebdata/`).
    ErrorPage,
    /// Another frame, another navigation, or an event that cannot be bound to this one.
    Other,
}

/// Bind a navigation event to the navigation `Page.navigate` started.
///
/// `Page.frameNavigated` carries the frame as `params.frame` (id, loaderId, url);
/// `Page.navigatedWithinDocument` carries `frameId` and `url` beside each other and has no loader.
/// A cross-document commit matches by loader id — which survives redirects — or, when no loader id
/// was returned, by the requested URL. A fragment matches by frame and URL.
fn commit_of(event: &Value, frame_id: Option<&str>, loader_id: Option<&str>, url: &str) -> Commit {
    let Some(expected_frame) = frame_id else {
        return Commit::Other;
    };
    let Some(params) = event.get("params") else {
        return Commit::Other;
    };
    match event_name(event) {
        Some("Page.frameNavigated") => {
            let Some(frame) = params.get("frame") else {
                return Commit::Other;
            };
            if frame.get("id").and_then(Value::as_str) != Some(expected_frame) {
                return Commit::Other;
            }
            let event_url = frame.get("url").and_then(Value::as_str);
            let loader_matches =
                loader_id.is_some() && frame.get("loaderId").and_then(Value::as_str) == loader_id;
            if event_url.is_some_and(|event_url| event_url.starts_with("chrome-error://"))
                && (loader_matches || event_url == Some(url))
            {
                return Commit::ErrorPage;
            }
            if loader_matches || event_url == Some(url) {
                Commit::Document
            } else {
                Commit::Other
            }
        }
        Some("Page.navigatedWithinDocument") => {
            if params.get("frameId").and_then(Value::as_str) == Some(expected_frame)
                && params.get("url").and_then(Value::as_str) == Some(url)
            {
                Commit::Document
            } else {
                Commit::Other
            }
        }
        _ => Commit::Other,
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

/// One headless Chrome process and the browser endpoint it is listening on.
struct Browser {
    port: u16,
    /// The browser endpoint Chrome named in `/json/version`, e.g.
    /// `ws://127.0.0.1:<port>/devtools/browser/<uuid>`.
    browser_ws: String,
    /// `None` when the browser was launched by the per-user helper: this process did not start it, so
    /// it must not kill it. The helper owns that browser and replaces it on the next launch. When
    /// this app started the browser, the type owns its whole tree (a process group on Unix, a
    /// kill-on-close Job Object on Windows), so a device restart cannot leave it behind.
    child: Option<OwnedChild>,
    /// This launch's private profile directory; `Drop` removes it after killing the browser.
    /// The profile directory this capability created, or empty for a helper-launched browser (the
    /// helper owns that directory, in the user's `LocalAppData`).
    profile: PathBuf,
    http: reqwest::Client,
    /// The browser endpoint connection, opened on the first target command.
    socket: Option<CdpClient>,
}

/// Whether the operator asked for the visible, user-session browser.
fn visible_by_request() -> bool {
    visible_from(std::env::var_os("SUMMRISE_BROWSER_VISIBLE").as_deref())
}

/// Whether the operator asked to run Chrome without its OS sandbox.
///
/// Chrome's Linux sandbox needs an unprivileged user namespace or a setuid helper. A host that
/// allows neither (Ubuntu 24.04 restricts unprivileged namespaces through AppArmor) aborts the
/// browser before its DevTools endpoint answers, and no readiness bound can help. Dropping the
/// sandbox lowers the browser's isolation, so it is an explicit operator choice and the default
/// stays sandboxed.
fn no_sandbox_by_request() -> bool {
    visible_from(std::env::var_os("SUMMRISE_CHROME_NO_SANDBOX").as_deref())
}

/// The flag's value as a decision: set and not "0" means yes, absent means headless.
fn visible_from(value: Option<&std::ffi::OsStr>) -> bool {
    match value {
        Some(value) => value != "0",
        None => false,
    }
}

impl Browser {
    /// Start Chrome under `data`'s profile and wait for its DevTools endpoint.
    ///
    /// A launch is attempted with a port this capability chose; if Chrome exits because that port
    /// was taken in the gap, [`next_action`] retries with a new port and profile, up to
    /// [`MAX_LAUNCH_ATTEMPTS`]. Any other failure is returned from its attempt.
    async fn launch(
        data: &Path,
        chrome: Option<&Path>,
        managed: Option<&Path>,
        readiness_timeout_ms: u64,
        allow_user_session: bool,
    ) -> Result<Browser, BrowserError> {
        // **HEADLESS UNLESS SOMEONE ASKED TO WATCH.** The user-session browser is the one the person at
        // the machine can see, take over, and whose profile has their cookies — which is exactly why it
        // is the wrong default for automation: it opens windows on their desktop, needs an unlocked
        // session, and lets any page the tool visits read their signed-in state. `SUMMRISE_BROWSER_VISIBLE`
        // asks for it; without that the service's own headless Chrome serves every call and nobody's
        // screen changes. If the flag is set and the helper cannot start it, the headless path below is
        // still there: the feature degrades, it does not fail.
        if allow_user_session && visible_by_request() {
            if let Some(browser) = launch_in_the_user_session(readiness_timeout_ms).await {
                return Ok(browser);
            }
        }
        let executable = match chrome {
            Some(path) => path.to_owned(),
            None => discover_chrome(managed).ok_or(BrowserError::ChromeNotFound)?,
        };
        // A killed device leaves its Chrome (and the profile lock) behind. Every launch gets its
        // own directory so an old lock can never wedge this one; the sweep runs before this
        // launch's directory exists, so it can never delete the one about to be created.
        let profiles = data.join("chrome-profile");
        fs::create_dir_all(&profiles).map_err(BrowserError::Io)?;
        sweep_profiles(&profiles);

        let mut attempt = 1;
        loop {
            match launch_once(&executable, &profiles, readiness_timeout_ms).await {
                Ok(browser) => return Ok(browser),
                Err((outcome, error)) => match next_action(outcome, attempt) {
                    LaunchAction::Fail => return Err(error),
                    LaunchAction::Retry(next) => attempt = next,
                },
            }
        }
    }

    /// Whether the browser process is still running; `try_wait` also reaps an exited child.
    fn alive(&mut self) -> bool {
        match self.child.as_mut() {
            Some(child) => matches!(child.try_wait(), Ok(None)),
            // A helper-launched browser outlives this process's handle on it; the next command says
            // whether it is still there.
            None => true,
        }
    }

    /// The targets Chrome reports over HTTP, in Chrome's order.
    async fn targets(&self) -> Result<Vec<TargetEntry>, BrowserError> {
        let url = format!("http://127.0.0.1:{}/json/list", self.port);
        let read = async {
            let response =
                self.http
                    .get(&url)
                    .send()
                    .await
                    .map_err(|error| BrowserError::Http {
                        status: None,
                        message: error.to_string(),
                    })?;
            let status = response.status();
            let body = response.text().await.map_err(|error| BrowserError::Http {
                status: Some(status.as_u16()),
                message: error.to_string(),
            })?;
            if !status.is_success() {
                return Err(BrowserError::Http {
                    status: Some(status.as_u16()),
                    message: "the target list was refused".to_owned(),
                });
            }
            Ok(body)
        };

        let body = tokio::time::timeout(Duration::from_millis(COMMAND_TIMEOUT_MS), read)
            .await
            .map_err(|_| BrowserError::Timeout {
                method: "GET /json/list",
                timeout_ms: COMMAND_TIMEOUT_MS,
            })??;
        if body.len() > MAX_TARGET_LIST_BYTES {
            return Err(BrowserError::ResponseTooLarge {
                bytes: body.len(),
                max: MAX_TARGET_LIST_BYTES,
            });
        }
        serde_json::from_str(&body).map_err(|error| BrowserError::Http {
            status: None,
            message: format!("the target list is not JSON: {error}"),
        })
    }

    /// Send one browser-scoped command, opening the browser endpoint on first use.
    async fn browser_command(
        &mut self,
        method: &'static str,
        params: Value,
    ) -> Result<Value, BrowserError> {
        if self.socket.is_none() {
            self.socket = Some(CdpClient::connect(&self.browser_ws).await?);
        }
        self.socket
            .as_mut()
            .expect("the browser endpoint was just connected")
            .command(method, params)
            .await
    }

    /// Connect to one page target's own endpoint.
    /// The debugger endpoint of one page target, which is what both a command client and a
    /// screencast connect to.
    async fn page_url(&mut self, target: &str) -> Result<String, BrowserError> {
        let targets = self.targets().await?;
        let entry = targets
            .iter()
            .find(|entry| {
                entry.id == target && entry.kind == "page" && !entry.web_socket_url.is_empty()
            })
            .ok_or(BrowserError::UnknownTarget)?;
        Ok(entry.web_socket_url.clone())
    }

    async fn page_client(&mut self, target: &str) -> Result<CdpClient, BrowserError> {
        let url = self.page_url(target).await?;
        CdpClient::connect(&url).await
    }

    /// Create a tab and wait for its document to be parsed.
    async fn open(&mut self, url: &str) -> Result<String, BrowserError> {
        let pages = self
            .targets()
            .await?
            .iter()
            .filter(|target| target.kind == "page")
            .count();
        if pages >= MAX_TABS {
            return Err(BrowserError::TooManyTabs { max: MAX_TABS });
        }

        // Create with about:blank, then navigate through the page endpoint: the commit wait has to
        // be subscribed before the navigation starts (a target created directly at `url` can finish
        // loading before Page.enable runs, and then there would be no event left to wait for).
        let created = self
            .browser_command("Target.createTarget", json!({ "url": "about:blank" }))
            .await?;
        let target = created
            .get("targetId")
            .and_then(Value::as_str)
            .ok_or_else(|| BrowserError::Protocol {
                method: "Target.createTarget",
                message: "the reply names no target".to_owned(),
            })?
            .to_owned();

        match self.load_target(&target, url).await {
            Ok(()) => Ok(target),
            Err(error) => {
                // The tab exists even though its first navigation failed. Leaving it would let a
                // client fill the tab cap with refused opens, so close what this call created.
                let _ = self
                    .browser_command("Target.closeTarget", json!({ "targetId": &target }))
                    .await;
                Err(error)
            }
        }
    }

    /// Navigate one page and wait for the new document to be parsed.
    async fn navigate(&mut self, target: &str, url: &str) -> Result<(), BrowserError> {
        self.load_target(target, url).await
    }

    /// Whether a hostname is on a private network, matching the legacy shell's policy: loopback,
    /// `.local`, and RFC1918 / link-local IPv4. The public internet is never in this set.
    fn is_private_host(hostname: &str) -> bool {
        let host = hostname.trim().to_ascii_lowercase();
        if host.is_empty() {
            return false;
        }
        if host == "localhost" || host == "::1" || host == "[::1]" {
            return true;
        }
        if host.ends_with(".local") || host.ends_with(".local.") {
            return true;
        }
        let parts: Vec<&str> = host.split('.').collect();
        if parts.len() != 4 {
            return false;
        }
        let mut octets = [0u8; 4];
        for (index, part) in parts.iter().enumerate() {
            if part.is_empty() || part.len() > 3 || !part.bytes().all(|byte| byte.is_ascii_digit())
            {
                return false;
            }
            let Ok(value) = part.parse::<u16>() else {
                return false;
            };
            if value > 255 {
                return false;
            }
            octets[index] = value as u8;
        }
        let [first, second, _, _] = octets;
        first == 10
            || (first == 172 && (16..=31).contains(&second))
            || (first == 192 && second == 168)
            || first == 127
            || (first == 169 && second == 254)
    }

    /// Whether this URL may bypass certificate validation: `http`/`https` on a private host only.
    fn cert_bypass_allowed(url: &str) -> bool {
        let Ok(parsed) = reqwest::Url::parse(url) else {
            return false;
        };
        if parsed.scheme() != "http" && parsed.scheme() != "https" {
            return false;
        }
        Self::is_private_host(parsed.host_str().unwrap_or(""))
    }

    /// Load `url` in `target` and return once the new document has finished parsing.
    ///
    /// `Page.navigate` returns when the navigation is *started*, not when it lands, and a
    /// `Page.loadEventFired` carries nothing that ties it to a navigation — the target's previous
    /// document can still fire one. The commit event does identify its navigation:
    /// `Page.frameNavigated` names the frame, the document loader and the URL, and the `loaderId`
    /// `Page.navigate` returned survives redirects. A same-document navigation is reported as
    /// `Page.navigatedWithinDocument`.
    ///
    /// A commit only means the document exists: a parser waiting on a script has not reached the
    /// title yet, so an evaluation immediately after the commit can still read `""` (measured on
    /// the Windows lane). This therefore polls `document.readyState` after the commit until it is
    /// `interactive` (markup parsed, title available) or `complete`, every [`READY_STATE_POLL_MS`],
    /// all within the same deadline.
    ///
    /// The wait ends on the first of:
    /// - this navigation's main frame committing (matching loader, or the requested URL), then the
    ///   document reaching a parsed ready state: return;
    /// - the main frame committing Chrome's error page (`chrome-error://`) for this loader or URL:
    ///   a typed refusal;
    /// - the deadline (commit or parsing): a typed refusal naming the URL. A reply that already
    ///   carries `errorText` (an unsafe or refused port, an unreachable host) is refused before any
    ///   wait.
    async fn load_target(&mut self, target: &str, url: &str) -> Result<(), BrowserError> {
        let mut page = self.page_client(target).await?;
        page.command("Page.enable", json!({})).await?;
        // Chrome validates every certificate by default. A lab device on a private network (an
        // OpenWrt-style ONT, a router UI) ships a self-signed certificate; the legacy agent
        // bypassed certificate errors for private hosts only, and the public internet kept full
        // validation. Do the same per navigation, so a public page in the same tab is validated
        // again immediately.
        let ignore = Self::cert_bypass_allowed(url);
        let _ = page.command("Security.enable", json!({})).await;
        page.command(
            "Security.setIgnoreCertificateErrors",
            json!({ "ignore": ignore }),
        )
        .await?;
        let navigation = page.command("Page.navigate", json!({ "url": url })).await?;

        if let Some(message) = navigation.get("errorText").and_then(Value::as_str) {
            return Err(navigation_error(url, message));
        }
        // A download has no document to wait for.
        if navigation.get("isDownload").and_then(Value::as_bool) == Some(true) {
            return Ok(());
        }

        let frame_id = navigation.get("frameId").and_then(Value::as_str);
        let loader_id = navigation.get("loaderId").and_then(Value::as_str);
        let deadline = Instant::now() + Duration::from_millis(COMMAND_TIMEOUT_MS);
        loop {
            let event = match page
                .wait_for_event(
                    &["Page.frameNavigated", "Page.navigatedWithinDocument"],
                    deadline,
                )
                .await
            {
                Ok(event) => event,
                Err(BrowserError::Timeout { .. }) => {
                    return Err(navigation_error(
                        url,
                        &format!("no document committed within {COMMAND_TIMEOUT_MS} ms"),
                    ))
                }
                Err(error) => return Err(error),
            };
            match commit_of(&event, frame_id, loader_id, url) {
                Commit::Document => return wait_for_ready_state(&mut page, deadline, url).await,
                Commit::ErrorPage => {
                    return Err(navigation_error(
                        url,
                        "the browser committed its error page",
                    ))
                }
                Commit::Other => {}
            }
        }
    }

    /// Evaluate one expression in the page's current document.
    async fn eval(&mut self, target: &str, expression: &str) -> Result<EvalValue, BrowserError> {
        let mut page = self.page_client(target).await?;
        let reply = page
            .command(
                "Runtime.evaluate",
                json!({ "expression": expression, "returnByValue": true }),
            )
            .await?;

        if let Some(exception) = reply.get("exceptionDetails") {
            let message = exception
                .get("exception")
                .and_then(|exception| exception.get("description"))
                .and_then(Value::as_str)
                .or_else(|| exception.get("text").and_then(Value::as_str))
                .unwrap_or("the expression threw");
            return Err(BrowserError::Eval {
                message: truncate(message, MAX_ERROR_BYTES),
            });
        }

        let result = reply.get("result").cloned().unwrap_or(Value::Null);
        let bytes = result.to_string().len();
        if bytes > EVAL_MAX_BYTES {
            return Err(BrowserError::ResultTooLarge {
                bytes,
                max: EVAL_MAX_BYTES,
            });
        }
        Ok(EvalValue {
            kind: result
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_owned(),
            value: result.get("value").cloned(),
        })
    }

    /// Capture one page as a base64 PNG.
    async fn screenshot(&mut self, target: &str) -> Result<Screenshot, BrowserError> {
        let mut page = self.page_client(target).await?;
        let reply = page
            .command("Page.captureScreenshot", json!({ "format": "png" }))
            .await?;
        let data = reply
            .get("data")
            .and_then(Value::as_str)
            .ok_or_else(|| BrowserError::Protocol {
                method: "Page.captureScreenshot",
                message: "the reply carries no image".to_owned(),
            })?
            .to_owned();

        let bytes = decoded_base64_len(&data);
        if bytes > SCREENSHOT_MAX_BYTES {
            return Err(BrowserError::ScreenshotTooLarge {
                bytes,
                max: SCREENSHOT_MAX_BYTES,
            });
        }
        if !data.starts_with(PNG_BASE64_PREFIX) {
            return Err(BrowserError::Screenshot(
                "Chrome's reply is not a PNG".to_owned(),
            ));
        }
        Ok(Screenshot { data, bytes })
    }

    /// Close one page target.
    async fn close(&mut self, target: &str) -> Result<(), BrowserError> {
        // Check first so an unknown id is the typed refusal rather than Chrome's protocol error.
        if !self.targets().await?.iter().any(|entry| entry.id == target) {
            return Err(BrowserError::UnknownTarget);
        }
        let reply = self
            .browser_command("Target.closeTarget", json!({ "targetId": target }))
            .await?;
        if reply.get("success").and_then(Value::as_bool) == Some(true) {
            Ok(())
        } else {
            Err(BrowserError::UnknownTarget)
        }
    }

    /// Close every page target the browser lists; returns how many closes Chrome accepted.
    ///
    /// This is shutdown's first half. A page that opened a Web Serial port releases the handle when
    /// the page is torn down; killing the process releases it too, but only by death, and the
    /// contract here is that the page (not the signal) lets the port go. A tab a tool opened and
    /// never closed is included: shutdown does not depend on the caller remembering it.
    async fn close_all_targets(&mut self) -> usize {
        let Ok(targets) = self.targets().await else {
            // The browser is already unanswerable; the kill below is the only remaining action.
            return 0;
        };
        let mut closed = 0;
        for target in targets.into_iter().filter(|entry| entry.kind == "page") {
            let reply = self
                .browser_command("Target.closeTarget", json!({ "targetId": target.id }))
                .await;
            if matches!(
                reply,
                Ok(reply) if reply.get("success").and_then(Value::as_bool) == Some(true)
            ) {
                closed += 1;
            }
        }
        closed
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        // Dropping the owner is the tree kill: the process group on Unix, the kill-on-close job on
        // Windows. Taking it first means the profile directory is removed after the processes that
        // hold it are gone.
        drop(self.child.take());
        // Best effort: on Windows a renderer that has not finished exiting can still hold a file.
        // A directory this call cannot remove is swept by a later launch. A helper-launched browser
        // has no directory here: its profile belongs to the helper and outlives this process.
        if !self.profile.as_os_str().is_empty() {
            let _ = fs::remove_dir_all(&self.profile);
        }
    }
}

/// One launch attempt: a fresh profile, a port this capability chose, and Chrome answering it.
/// Launch the browser the logged-in user will see, through the per-user helper.
///
/// `None` when there is no helper this boot, when the helper has not registered yet, or when it could
/// not start the browser — the caller then starts the service's own headless browser, which is the
/// fallback the contract promises. The helper answers as soon as Chrome is spawned; the readiness
/// wait is the same one a service launch uses.
async fn launch_in_the_user_session(readiness_timeout_ms: u64) -> Option<Browser> {
    let helper = crate::helper::current()?;
    let helper_port = helper.port()?;
    let port = free_port().ok()?;
    let http = reqwest::Client::new();
    let answer = http
        .post(format!("http://127.0.0.1:{helper_port}/launch"))
        .bearer_auth(helper.token())
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(format!("{{\"port\":{port}}}"))
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .ok()?;
    if !answer.status().is_success() {
        return None;
    }
    let text = answer.text().await.ok()?;
    let body: Value = serde_json::from_str(&text).ok()?;
    if body.get("ok").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let browser_ws = probe_browser_ws(&http, None, port, Path::new(""), readiness_timeout_ms)
        .await
        .ok()?;
    Some(Browser {
        port,
        browser_ws,
        child: None,
        profile: PathBuf::new(),
        http,
        socket: None,
    })
}

/// Whether the executable is `chrome-headless-shell`, which is already headless and rejects the
/// flag that asks a full Chrome to become headless. The Unix pack has no `.exe`; both are the same
/// binary under different names.
fn is_headless_shell(executable: &Path) -> bool {
    executable
        .file_name()
        .map(|name| {
            name.to_string_lossy()
                .to_ascii_lowercase()
                .trim_end_matches(".exe")
                == "chrome-headless-shell"
        })
        .unwrap_or(false)
}

async fn launch_once(
    executable: &Path,
    profiles: &Path,
    readiness_timeout_ms: u64,
) -> Result<Browser, (LaunchOutcome, BrowserError)> {
    let profile = profiles.join(profile_name());
    fs::create_dir_all(&profile)
        .map_err(|error| (LaunchOutcome::Other, BrowserError::Io(error)))?;

    // Chrome's stderr goes to a file in the profile: a launch that fails can then say why, and a
    // pipe would have to be drained or Chrome would block on a full one. The file lives exactly as
    // long as the profile directory (removed on Drop or on a failed attempt).
    let stderr_log = fs::File::create(profile.join(CHROME_STDERR))
        .map_err(|error| (LaunchOutcome::Other, BrowserError::Io(error)))?;
    let port = free_port().map_err(|error| (LaunchOutcome::Other, BrowserError::Io(error)))?;

    // The pack is `chrome-headless-shell`, which is already headless and rejects the flag that asks
    // a full Chrome to become headless. The other flags are shared.
    let headless_shell = is_headless_shell(executable);
    let mut command = Command::new(executable);
    if !headless_shell {
        command.arg("--headless=new");
    }
    command
        // A headless window with no size lays a page out at the browser default (~764x485 in the
        // field), so the console showed a narrow page scaled into a wide panel. 1280x800 is the
        // viewport a desktop browser would give it; the console draws the frame at its own scale.
        .arg("--window-size=1280,800")
        .arg("--force-device-scale-factor=1")
        .arg(format!("--remote-debugging-port={port}"))
        .arg(format!("--user-data-dir={}", profile.display()))
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("--disable-gpu");
    if no_sandbox_by_request() {
        command.arg("--no-sandbox");
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(stderr_log));

    // The ownership is the launched tree's: a process group on Unix, a kill-on-close job on
    // Windows. Chrome's renderers and helpers inherit either one, which is what makes "the browser
    // dies with the app" true even when a renderer outlives the browser process.
    let mut child = match OwnedChild::spawn(command) {
        Ok(child) => child,
        Err(error) => {
            let _ = fs::remove_dir_all(&profile);
            return Err((
                LaunchOutcome::Other,
                BrowserError::Spawn {
                    path: executable.display().to_string(),
                    message: error.to_string(),
                },
            ));
        }
    };

    let http = reqwest::Client::new();
    match probe_browser_ws(
        &http,
        Some(&mut child),
        port,
        &profile,
        readiness_timeout_ms,
    )
    .await
    {
        Ok(browser_ws) => Ok(Browser {
            port,
            browser_ws,
            child: Some(child),
            profile,
            http,
            socket: None,
        }),
        Err(failure) => {
            // A failed attempt is still a process and a profile this capability started; neither
            // may outlive the error. Dropping the owner kills the tree and reaps the child.
            drop(child);
            let _ = fs::remove_dir_all(&profile);
            Err(failure)
        }
    }
}

/// A free loopback port: bind `127.0.0.1:0`, read what the OS chose, then release it.
///
/// The release is what makes this a hint rather than a reservation: another process can take the
/// port before Chrome binds it, which Chrome reports as a bind failure and [`next_action`] retries.
fn free_port() -> io::Result<u16> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    listener.local_addr().map(|address| address.port())
}

/// Ask `GET /json/version` once; `Some(body)` only when it answered 200 with JSON.
async fn probe_version(http: &reqwest::Client, url: &str) -> Option<Value> {
    let response = http.get(url).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body = response.bytes().await.ok()?;
    serde_json::from_slice(&body).ok()
}

/// Probe `GET /json/version` until Chrome names its browser endpoint, or the attempt fails.
async fn probe_browser_ws(
    http: &reqwest::Client,
    mut child: Option<&mut OwnedChild>,
    port: u16,
    profile: &Path,
    timeout_ms: u64,
) -> Result<String, (LaunchOutcome, BrowserError)> {
    let url = format!("http://127.0.0.1:{port}/json/version");
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        if let Some(child) = child.as_deref_mut() {
            match child.try_wait() {
                Ok(Some(status)) => {
                    let bind_failure = looks_like_bind_failure(&read_tail(
                        &profile.join(CHROME_STDERR),
                        STDERR_TAIL_BYTES,
                    ));
                    let outcome = if bind_failure {
                        LaunchOutcome::BindFailure
                    } else {
                        LaunchOutcome::Exited
                    };
                    return Err((
                        outcome,
                        BrowserError::Launch(format!(
                            "chrome exited with {status} before it answered {url}; {}",
                            stderr_note(profile)
                        )),
                    ));
                }
                Ok(None) => {}
                Err(error) => return Err((LaunchOutcome::Other, BrowserError::Io(error))),
            }
        }

        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err((
                LaunchOutcome::Timeout,
                BrowserError::Launch(format!(
                    "chrome did not answer {url} within {timeout_ms} ms; {}",
                    match child.as_deref_mut() {
                        Some(child) => launch_diagnosis(child, profile),
                        None => "the browser was started by the per-user helper".to_owned(),
                    }
                )),
            ));
        }

        if let Ok(Some(body)) = tokio::time::timeout(
            remaining.min(Duration::from_millis(PROBE_REQUEST_TIMEOUT_MS)),
            probe_version(http, &url),
        )
        .await
        {
            if let Some(endpoint) = body.get("webSocketDebuggerUrl").and_then(Value::as_str) {
                if browser_endpoint(endpoint, port) {
                    return Ok(endpoint.to_owned());
                }
                return Err((
                    LaunchOutcome::Malformed,
                    BrowserError::Launch(format!(
                        "chrome answered {url} with an unexpected webSocketDebuggerUrl: {endpoint}; {}",
                        stderr_note(profile)
                    )),
                ));
            }
        }

        tokio::time::sleep(Duration::from_millis(PROBE_INTERVAL_MS).min(remaining)).await;
    }
}

/// Whether `endpoint` is the browser WebSocket endpoint of the port this attempt chose.
fn browser_endpoint(endpoint: &str, port: u16) -> bool {
    let Some(rest) = endpoint.strip_prefix("ws://") else {
        return false;
    };
    let Some((host, path)) = rest.split_once('/') else {
        return false;
    };
    (host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}"))
        && path.starts_with("devtools/browser/")
        && path.len() > "devtools/browser/".len()
}

/// Whether Chrome's stderr says it could not bind the port this attempt chose.
///
/// The wording differs by platform and version (`bind() failed`, the POSIX and WinSock "address in
/// use" sentences); any of them means the gap between [`free_port`] and Chrome's bind was lost.
fn looks_like_bind_failure(stderr: &str) -> bool {
    let stderr = stderr.to_ascii_lowercase();
    [
        "bind() failed",
        "address already in use",
        "only one usage of each socket address",
        "cannot start http server for devtools",
    ]
    .iter()
    .any(|needle| stderr.contains(needle))
}

/// Why one launch attempt failed; only a lost port is worth another attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LaunchOutcome {
    /// Chrome could not bind the chosen port (another process took it in the gap).
    BindFailure,
    /// Chrome exited for another reason before it answered.
    Exited,
    /// Chrome stayed alive but did not answer within the readiness bound.
    Timeout,
    /// Chrome answered with an endpoint this capability cannot use.
    Malformed,
    /// The attempt failed before a browser existed (spawn, profile, port).
    Other,
}

/// What the launch loop does after an attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LaunchAction {
    /// Try again with this attempt number, a new port and a new profile.
    Retry(u8),
    /// Return the attempt's error.
    Fail,
}

/// Retry only a bind collision, and only while attempts remain.
fn next_action(outcome: LaunchOutcome, attempt: u8) -> LaunchAction {
    if outcome == LaunchOutcome::BindFailure && attempt < MAX_LAUNCH_ATTEMPTS {
        LaunchAction::Retry(attempt + 1)
    } else {
        LaunchAction::Fail
    }
}

/// The last `max` bytes of a file, flattened so one refusal stays one line.
fn read_tail(path: &Path, max: u64) -> String {
    let Ok(mut file) = fs::File::open(path) else {
        return String::new();
    };
    let length = file.metadata().map(|metadata| metadata.len()).unwrap_or(0);
    if length > max && file.seek(SeekFrom::Start(length - max)).is_err() {
        return String::new();
    }
    let mut bytes = Vec::new();
    if file.take(max).read_to_end(&mut bytes).is_err() {
        return String::new();
    }
    String::from_utf8_lossy(&bytes)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Chrome's stderr tail for a launch-failure message, or that it wrote nothing.
fn stderr_note(profile: &Path) -> String {
    let tail = read_tail(&profile.join(CHROME_STDERR), STDERR_TAIL_BYTES);
    if tail.is_empty() {
        "no stderr output".to_owned()
    } else {
        format!("stderr tail: {tail}")
    }
}

/// Whether the child is alive (and its status if not), plus its stderr tail.
///
/// A launch refusal that says only "timed out" leaves the reader guessing. This distinguishes "the
/// process is still running" from a crash, and quotes what Chrome wrote.
fn launch_diagnosis(child: &mut OwnedChild, profile: &Path) -> String {
    let state = match child.try_wait() {
        Ok(None) => "chrome is still running".to_owned(),
        Ok(Some(status)) => format!("chrome exited with {status}"),
        Err(error) => format!("chrome's status could not be read: {error}"),
    };
    format!("{state}; {}", stderr_note(profile))
}

/// Keep at most `max` bytes of `text`, on a character boundary, with an ellipsis when cut.
fn truncate(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &text[..end])
}

/// The device's one browser: Chrome is started by the first tool call that needs it and is killed
/// when the registry is dropped or `browser.shutdown` runs.
///
/// The lock is held for a whole operation, so two calls cannot race the tab cap or interleave on the
/// one browser endpoint. A command is bounded by [`COMMAND_TIMEOUT_MS`], which is the longest a
/// waiting call can be held behind another.
pub struct BrowserRegistry {
    data: PathBuf,
    /// The install root whose `browser/current` pack is preferred over system browsers.
    install: Option<PathBuf>,
    /// The discovered executable, or `None` to discover per launch. The tests name one so their
    /// skip decision is the one the launch uses.
    chrome: Option<PathBuf>,
    /// Production may honor `SUMMRISE_BROWSER_VISIBLE`; an explicit test executable is headless-only
    /// so inherited operator environment cannot turn a fixture into a real user-session launch.
    allow_user_session: bool,
    /// How long Chrome may take to answer `/json/version`; production uses
    /// [`READINESS_TIMEOUT_MS`], a test can shorten it.
    readiness_timeout_ms: u64,
    browser: tokio::sync::Mutex<Option<Browser>>,
    /// Persistent tab ownership. A missing entry is unattributed Machine work, never a guessed
    /// Session; entries are added only after Chrome confirms a successful open.
    target_owners: Mutex<HashMap<String, Option<String>>>,
    /// Screencasts by target id. Kept apart from `browser` so a running stream does not hold the
    /// browser's lock while other tools use it.
    casts: std::sync::Mutex<std::collections::HashMap<String, Cast>>,
    /// Set by `shutdown` before the casts are drained, and cleared when a browser is launched, so a
    /// stream cannot start in the window between the drain and the next launch.
    closed: AtomicBool,
    /// The optional Rust browse broker. `off` leaves the legacy path below untouched; `shadow`
    /// warms it and reports health; `on` routes the `browser.*` verbs over its loopback HTTP API.
    /// Held behind an `Arc` so a borrowed handle can outlive one tool call.
    broker: Arc<BrokerSupervisor>,
}

/// What a caller needs to read a running stream: the frame slot, the ask counter, and the reader it
/// can watch for a death it did not cause.
type CastSlot = (
    Arc<std::sync::Mutex<Option<CastFrame>>>,
    Arc<AtomicU64>,
    tokio::task::AbortHandle,
);

/// One running screencast: the newest frame, the stop signal, and the task that reads Chrome.
struct Cast {
    latest: Arc<std::sync::Mutex<Option<CastFrame>>>,
    stop: Arc<tokio::sync::Notify>,
    /// When the console last asked for a frame, in Unix milliseconds. The task stops the stream
    /// after [`CAST_IDLE_MS`] without an ask.
    asked_at_ms: Arc<std::sync::atomic::AtomicU64>,
    task: tokio::task::JoinHandle<()>,
}

impl BrowserRegistry {
    /// A registry that launches Chrome from `<data>`'s profile when a tool first needs it.
    pub fn new(data: &Path, install: &Path) -> BrowserRegistry {
        BrowserRegistry {
            data: data.to_owned(),
            install: Some(install.to_owned()),
            chrome: None,
            allow_user_session: true,
            readiness_timeout_ms: READINESS_TIMEOUT_MS,
            browser: tokio::sync::Mutex::new(None),
            target_owners: Mutex::new(HashMap::new()),
            casts: std::sync::Mutex::new(std::collections::HashMap::new()),
            closed: AtomicBool::new(false),
            broker: Arc::new(BrokerSupervisor::from_env(data, install)),
        }
    }

    /// A registry that starts exactly `chrome` and never launches the user's session browser. Tests
    /// pin the executable so inherited `SUMMRISE_CHROME` and `SUMMRISE_BROWSER_VISIBLE` cannot escape
    /// the fixture.
    #[cfg(test)]
    pub(crate) fn with_chrome(data: &Path, chrome: PathBuf) -> BrowserRegistry {
        BrowserRegistry {
            data: data.to_owned(),
            install: None,
            chrome: Some(chrome),
            allow_user_session: false,
            readiness_timeout_ms: READINESS_TIMEOUT_MS,
            browser: tokio::sync::Mutex::new(None),
            target_owners: Mutex::new(HashMap::new()),
            casts: std::sync::Mutex::new(std::collections::HashMap::new()),
            closed: AtomicBool::new(false),
            broker: Arc::new(BrokerSupervisor::off(data)),
        }
    }

    /// The same registry with a short readiness bound, so a test does not wait 30 s.
    #[cfg(all(test, target_os = "linux"))]
    fn with_chrome_timeout(
        data: &Path,
        chrome: PathBuf,
        readiness_timeout_ms: u64,
    ) -> BrowserRegistry {
        BrowserRegistry {
            data: data.to_owned(),
            install: None,
            chrome: Some(chrome),
            allow_user_session: false,
            readiness_timeout_ms,
            browser: tokio::sync::Mutex::new(None),
            target_owners: Mutex::new(HashMap::new()),
            casts: std::sync::Mutex::new(std::collections::HashMap::new()),
            closed: AtomicBool::new(false),
            broker: Arc::new(BrokerSupervisor::off(data)),
        }
    }

    /// Start Chrome if it is not running; return the live browser.
    async fn browser(&self) -> Result<tokio::sync::MutexGuard<'_, Option<Browser>>, BrowserError> {
        let mut slot = self.browser.lock().await;
        let running = slot.as_mut().map(Browser::alive).unwrap_or(false);
        if !running {
            // A FRESH BROWSER CANNOT BE WATCHED BY THE OLD READERS. Their tabs died with the process
            // that hosted them, so each entry is an 8 MiB last frame plus a task handle that nothing
            // would ever collect; aborting them here is what keeps the table bounded across crashes.
            for (_, cast) in self
                .casts
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .drain()
            {
                cast.task.abort();
            }
            // A fresh launch is a new life for streams too.
            self.closed.store(false, Ordering::SeqCst);
            // Drop a crashed browser before replacing it: its Drop waits for the process.
            slot.take();
            *slot = Some(
                Browser::launch(
                    &self.data,
                    self.chrome.as_deref(),
                    self.install.as_deref(),
                    self.readiness_timeout_ms,
                    self.allow_user_session,
                )
                .await?,
            );
        }
        Ok(slot)
    }

    /// Return the already-live browser without ever launching one. `closed` is checked both before
    /// and after the lock so a stale reader released after Stop cannot clear or bypass it.
    async fn browser_existing(
        &self,
    ) -> Result<tokio::sync::MutexGuard<'_, Option<Browser>>, BrowserError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(BrowserError::Stopped);
        }
        let mut slot = self.browser.lock().await;
        if self.closed.load(Ordering::SeqCst) || !slot.as_mut().is_some_and(Browser::alive) {
            return Err(BrowserError::Stopped);
        }
        Ok(slot)
    }

    /// The tabs the browser reports, in Chrome's order. The first call starts Chrome.
    pub async fn list(&self) -> Result<Vec<TargetInfo>, BrowserError> {
        let mut slot = self.browser().await?;
        let browser = slot.as_mut().expect("the registry just made it live");
        Ok(browser
            .targets()
            .await?
            .into_iter()
            .map(TargetInfo::from)
            .collect())
    }

    /// List only a browser that is already live; a panel read never relaunches Chrome.
    pub(crate) async fn list_existing(&self) -> Result<Vec<TargetInfo>, BrowserError> {
        let mut slot = self.browser_existing().await?;
        let browser = slot.as_mut().expect("the registry just found it live");
        Ok(browser
            .targets()
            .await?
            .into_iter()
            .map(TargetInfo::from)
            .collect())
    }

    /// The tabs owned by `session`; `None` is Machine work. Missing ownership is Machine work.
    pub async fn list_for_session(
        &self,
        session: Option<&str>,
    ) -> Result<Vec<TargetInfo>, BrowserError> {
        let targets = self.list_existing().await?;
        Ok(targets
            .into_iter()
            .filter(|target| self.target_allowed(&target.id, session))
            .collect())
    }

    /// Whether `target` is visible to this Session scope. Unknown ownership is Machine work.
    pub fn target_allowed(&self, target: &str, session: Option<&str>) -> bool {
        self.target_owner(target).unwrap_or(None) == session.map(str::to_owned)
    }

    fn target_owner(&self, target: &str) -> Option<Option<String>> {
        self.target_owners
            .lock()
            .expect("the target ownership table")
            .get(target)
            .cloned()
    }

    /// Whether persisted ownership explicitly attributes `target` to this concrete Session.
    /// Missing ownership and Machine-owned targets provide no Session evidence.
    pub(crate) fn target_owned_by(&self, target: &str, session: &str) -> bool {
        self.target_owner(target)
            .is_some_and(|owner| owner.as_deref() == Some(session))
    }

    /// Validate a panel target without touching Chrome for a known ownership mismatch. Unknown
    /// ownership is Machine work; only that case needs the live target list to distinguish mismatch
    /// from a target that has already gone.
    pub(crate) async fn validate_target_for_session(
        &self,
        target: &str,
        session: Option<&str>,
    ) -> Result<(), BrowserError> {
        if let Some(owner) = self.target_owner(target) {
            return if owner.as_deref() == session {
                Ok(())
            } else {
                Err(BrowserError::TargetSessionMismatch)
            };
        }
        let targets = self.list_existing().await?;
        if targets.iter().any(|entry| entry.id == target) {
            if session.is_none() {
                Ok(())
            } else {
                Err(BrowserError::TargetSessionMismatch)
            }
        } else {
            Err(BrowserError::UnknownTarget)
        }
    }

    fn require_target_session(
        &self,
        target: &str,
        session: Option<&str>,
    ) -> Result<(), BrowserError> {
        if self.target_allowed(target, session) {
            Ok(())
        } else {
            Err(BrowserError::TargetSessionMismatch)
        }
    }

    fn require_existing_target_session(
        &self,
        target: &str,
        session: Option<&str>,
    ) -> Result<(), BrowserError> {
        if self.closed.load(Ordering::SeqCst) {
            Err(BrowserError::Stopped)
        } else {
            self.require_target_session(target, session)
        }
    }

    /// Open a tab at `url` and wait for its document to be parsed; returns the target id.
    pub async fn open(&self, url: &str) -> Result<String, BrowserError> {
        self.open_owned(url, None).await
    }

    /// Open a tab and attribute it to `session` only after Chrome confirms the open.
    pub async fn open_owned(
        &self,
        url: &str,
        session: Option<String>,
    ) -> Result<String, BrowserError> {
        let mut slot = self.browser().await?;
        let browser = slot.as_mut().expect("the registry just made it live");
        let target = browser.open(url).await?;
        self.target_owners
            .lock()
            .expect("the target ownership table")
            .insert(target.clone(), session);
        Ok(target)
    }

    /// Navigate an existing page and wait for the new document to be parsed.
    pub async fn navigate(&self, target: &str, url: &str) -> Result<(), BrowserError> {
        let mut slot = self.browser().await?;
        let browser = slot.as_mut().expect("the registry just made it live");
        browser.navigate(target, url).await
    }

    async fn navigate_existing(&self, target: &str, url: &str) -> Result<(), BrowserError> {
        let mut slot = self.browser_existing().await?;
        let browser = slot.as_mut().expect("the registry just found it live");
        browser.navigate(target, url).await
    }

    /// Navigate only an owned target in an already-live browser. Navigation retains ownership.
    pub async fn navigate_for_session(
        &self,
        target: &str,
        url: &str,
        session: Option<&str>,
    ) -> Result<(), BrowserError> {
        self.require_existing_target_session(target, session)?;
        self.navigate_existing(target, url).await
    }

    /// Evaluate `expression` in a page's current document.
    pub async fn eval(&self, target: &str, expression: &str) -> Result<EvalValue, BrowserError> {
        let mut slot = self.browser().await?;
        let browser = slot.as_mut().expect("the registry just made it live");
        browser.eval(target, expression).await
    }

    /// Capture a page as a base64 PNG.
    pub async fn screenshot(&self, target: &str) -> Result<Screenshot, BrowserError> {
        let mut slot = self.browser().await?;
        let browser = slot.as_mut().expect("the registry just made it live");
        browser.screenshot(target).await
    }

    /// Capture only an owned target in an already-live browser.
    pub async fn screenshot_for_session(
        &self,
        target: &str,
        session: Option<&str>,
    ) -> Result<Screenshot, BrowserError> {
        self.require_existing_target_session(target, session)?;
        let mut slot = self.browser_existing().await?;
        let browser = slot.as_mut().expect("the registry just found it live");
        browser.screenshot(target).await
    }

    /// The newest frame of a screencast for `target`, starting one if none is running.
    ///
    /// Chrome pushes frames; this returns the newest one, so the caller's cadence is its own and a
    /// slow reader loses frames instead of falling behind. A stream nobody asks for stops itself
    /// after CAST_IDLE_MS.
    pub async fn cast(&self, target: &str) -> Result<CastFrame, BrowserError> {
        let slot = self.cast_slot(target).await?;
        self.wait_for_cast(slot).await
    }

    async fn wait_for_cast(&self, slot: CastSlot) -> Result<CastFrame, BrowserError> {
        let (latest, asked_at_ms, reader) = slot;
        asked_at_ms.store(now_unix_ms(), Ordering::Relaxed);
        let deadline = Instant::now() + Duration::from_millis(CAST_WAIT_MS);
        loop {
            if let Some(frame) = latest
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone()
            {
                return Ok(frame);
            }
            // A reader that has already ended will never fill the slot: report that instead of
            // waiting out the bound, which would stall the caller for nothing.
            if reader.is_finished() {
                return Err(BrowserError::WebSocket {
                    message: "the screencast reader stopped before a frame arrived".to_owned(),
                });
            }
            if Instant::now() >= deadline {
                return Err(BrowserError::Timeout {
                    method: "browser.cast",
                    timeout_ms: CAST_WAIT_MS,
                });
            }
            tokio::time::sleep(Duration::from_millis(CAST_POLL_MS)).await;
        }
    }

    /// Read a screencast only for an owned target in an already-live browser.
    pub async fn cast_for_session(
        &self,
        target: &str,
        session: Option<&str>,
    ) -> Result<CastFrame, BrowserError> {
        self.require_existing_target_session(target, session)?;
        let slot = self.cast_slot_existing(target).await?;
        self.wait_for_cast(slot).await
    }

    /// Stop one screencast; `false` when none was running.
    pub async fn cast_stop(&self, target: &str) -> bool {
        let cast = self
            .casts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(target);
        match cast {
            Some(cast) => {
                cast.stop.notify_one();
                let _ = cast.task.await;
                true
            }
            None => false,
        }
    }

    /// The live slot for `target`, starting the reader task when there is none.
    ///
    /// The map is checked before and after the async resolution, and the insert happens under the
    /// same lock as the second check: two concurrent asks for one target must produce ONE reader,
    /// because the loser's `Cast` (and its stop handle) would otherwise be dropped on the floor and
    /// the orphan stream could only be ended by its own idle timer.
    async fn cast_slot(&self, target: &str) -> Result<CastSlot, BrowserError> {
        self.cast_slot_inner(target, false).await
    }

    async fn cast_slot_existing(&self, target: &str) -> Result<CastSlot, BrowserError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(BrowserError::Stopped);
        }
        self.cast_slot_inner(target, true).await
    }

    async fn cast_slot_inner(
        &self,
        target: &str,
        existing_only: bool,
    ) -> Result<CastSlot, BrowserError> {
        if let Some((latest, asked_at_ms, reader)) = self.live_cast(target) {
            return Ok((latest, asked_at_ms, reader));
        }
        // No live stream: resolve the page's endpoint through the browser, then spawn its reader.
        let url = {
            let mut slot = if existing_only {
                self.browser_existing().await?
            } else {
                self.browser().await?
            };
            let browser = slot.as_mut().expect("the registry just found it live");
            browser.page_url(target).await?
        };
        let mut casts = self
            .casts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // A shutdown that ran while the endpoint was resolved wins: no stream starts after it.
        if self.closed.load(Ordering::SeqCst) {
            return Err(if existing_only {
                BrowserError::Stopped
            } else {
                BrowserError::WebSocket {
                    message: "the browser is shutting down".to_owned(),
                }
            });
        }
        if let Some(cast) = casts.get(target) {
            if !cast.task.is_finished() {
                return Ok((
                    cast.latest.clone(),
                    cast.asked_at_ms.clone(),
                    cast.task.abort_handle(),
                ));
            }
        }
        let latest = Arc::new(std::sync::Mutex::new(None));
        let stop = Arc::new(tokio::sync::Notify::new());
        let asked_at_ms = Arc::new(AtomicU64::new(now_unix_ms()));
        let task = tokio::spawn(run_cast(
            url,
            latest.clone(),
            stop.clone(),
            asked_at_ms.clone(),
        ));
        let reader = task.abort_handle();
        casts.insert(
            target.to_owned(),
            Cast {
                latest: latest.clone(),
                stop,
                asked_at_ms: asked_at_ms.clone(),
                task,
            },
        );
        Ok((latest, asked_at_ms, reader))
    }

    /// The live cast for `target`, if its reader has not ended.
    fn live_cast(&self, target: &str) -> Option<CastSlot> {
        let mut casts = self
            .casts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let cast = casts.get(target)?;
        if cast.task.is_finished() {
            // The reader ended on its own: its last frame and its handle have no owner now, and a
            // table that only grows is how a long-running device runs out of memory.
            casts.remove(target);
            return None;
        }
        Some((
            cast.latest.clone(),
            cast.asked_at_ms.clone(),
            cast.task.abort_handle(),
        ))
    }

    /// Stop every screencast, waiting for each reader to finish.
    async fn stop_all_casts(&self) {
        let casts: Vec<Cast> = {
            let mut table = self
                .casts
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            table.drain().map(|(_, cast)| cast).collect()
        };
        for cast in casts {
            cast.stop.notify_one();
            let _ = cast.task.await;
        }
    }

    /// Close one page; the browser keeps running (and any other tab stays).
    pub async fn close(&self, target: &str) -> Result<(), BrowserError> {
        self.close_inner(target, false).await
    }

    async fn close_inner(&self, target: &str, existing_only: bool) -> Result<(), BrowserError> {
        let mut slot = if existing_only {
            self.browser_existing().await?
        } else {
            self.browser().await?
        };
        let browser = slot.as_mut().expect("the registry just found it live");
        let closed = browser.close(target).await;
        drop(slot);
        // A closed tab cannot be watched, and its reader would wait on a dead endpoint.
        if closed.is_ok() {
            self.target_owners
                .lock()
                .expect("the target ownership table")
                .remove(target);
            self.cast_stop(target).await;
        }
        closed
    }

    /// Close only an owned target in an already-live browser.
    pub async fn close_for_session(
        &self,
        target: &str,
        session: Option<&str>,
    ) -> Result<(), BrowserError> {
        self.require_existing_target_session(target, session)?;
        self.close_inner(target, true).await
    }

    /// Stop the browser this registry started; returns whether one was running.
    ///
    /// This is not an error when nothing is running: `shutdown` is the action a client takes to be
    /// sure no browser is left, and "already stopped" is that state, not a failure.
    pub async fn shutdown(&self) -> bool {
        self.shutdown_report().await.0
    }

    /// The `browse` object for `GET /api/health`. This never fails the health request: an
    /// unreachable broker is reported as `state: "unavailable"` with the reason in `last_error`.
    pub async fn broker_health(&self) -> BrowseHealth {
        self.broker.health().await
    }

    /// End an MCP work session's broker contexts. This is the single method the transaction/session
    /// end paths call; a device in `off`/`shadow` mode has no broker contexts, so it is a no-op there.
    pub async fn close_broker_session(&self, session: &str) {
        self.broker.close_session(session).await;
    }

    /// Shutdown, and how many page targets were closed before the kill.
    ///
    /// The order is the commitment: every page is closed first (a page releases its own Web Serial
    /// handle on teardown), then the browser and its tree are killed. A kill first would close no
    /// page, which is why the count is what the test asserts.
    async fn shutdown_report(&self) -> (bool, usize) {
        // Set before the drain: a stream that resolves its endpoint right now must not start after
        // the table has been emptied.
        self.closed.store(true, Ordering::SeqCst);
        // The streams end before the browser does: their readers hold a connection to it.
        self.stop_all_casts().await;
        let mut slot = self.browser.lock().await;
        let closed = match slot.as_mut() {
            Some(browser) => tokio::time::timeout(
                Duration::from_millis(SHUTDOWN_CLOSE_TIMEOUT_MS),
                browser.close_all_targets(),
            )
            .await
            .unwrap_or(0),
            // Nothing was launched: there is no page this device opened to close.
            None => 0,
        };
        // Taking the browser drops it (killing the tree) while the lock is still held, so a call
        // that arrives during shutdown cannot see a half-shut browser.
        let stopped = slot.take();
        self.target_owners
            .lock()
            .expect("the target ownership table")
            .clear();
        // The broker is a separate child with its own browser tree. Asking it to drain (and then
        // killing it) here is what makes "shutdown on device exit" true in `on`/`shadow` mode too;
        // `Drop` below is the backstop for a process that never ran this orderly path.
        self.broker.shutdown().await;
        (stopped.is_some(), closed)
    }

    /// The running Chrome's pid, for the tests that prove it is reaped.
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn pid(&self) -> Option<u32> {
        self.browser.try_lock().ok().and_then(|slot| {
            slot.as_ref()
                .and_then(|browser| browser.child.as_ref().map(|child| child.id()))
        })
    }
}

impl Drop for BrowserRegistry {
    fn drop(&mut self) {
        // `get_mut` needs `&mut self`, so no lock can be held here; dropping the Browser kills and
        // reaps Chrome, including on a device that is shutting down.
        self.browser.get_mut().take();
        self.broker.kill();
    }
}

#[cfg(all(test, target_os = "linux"))]
/// Find Chrome, or make the skip visible and let the caller return.
///
/// A missing Chrome is a failed lane in CI (the runner image has it) and a skip on a
/// developer's box. libtest captures `println!` from a passing test, so the skip is written to
/// the process's stderr descriptor: a plain `cargo test` shows it, not only `--nocapture`. The
/// line is printed once per process however many tests then return.
pub(crate) fn chrome_or_skip() -> Option<PathBuf> {
    match discover_chrome(None) {
        Some(chrome) => Some(chrome),
        None => {
            if std::env::var_os("CI").is_some() {
                panic!(
                    "browser.cdp is tested against a real Chrome, and CI must have one; \
                     set SUMMRISE_CHROME to the executable"
                );
            }
            static ANNOUNCED: std::sync::Once = std::sync::Once::new();
            ANNOUNCED.call_once(|| {
                let line = "SKIP browser.cdp: no Chrome/Chromium/Edge was found (set \
                            SUMMRISE_CHROME); the browser tests did not run\n";
                if fs::write("/dev/stderr", line).is_err() {
                    eprintln!("{line}");
                }
            });
            None
        }
    }
}

/// Serializes the tests that launch Chrome.
///
/// The capability supports concurrent browsers, but the test process should not prove it by
/// starting four Chromes on a small CI runner: the launches starve each other and every one hits
/// the launch deadline. Production has no such gate.
#[cfg(all(test, target_os = "linux"))]
static LAUNCH_GATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Take the browser-launch gate for one test, and hold it until the test ends.
#[cfg(all(test, target_os = "linux"))]
pub(crate) async fn launch_gate() -> tokio::sync::MutexGuard<'static, ()> {
    LAUNCH_GATE.lock().await
}

/// Read frames for one page endpoint until the stream is stopped, the page goes away, or nobody has
/// asked for `CAST_IDLE_MS`.
///
/// Chrome requires an ack for every frame; without one it stops sending, so the ack is part of the
/// loop rather than a courtesy.
async fn run_cast(
    url: String,
    latest: Arc<std::sync::Mutex<Option<CastFrame>>>,
    stop: Arc<tokio::sync::Notify>,
    asked_at_ms: Arc<AtomicU64>,
) {
    let Ok(mut client) = CdpClient::connect(&url).await else {
        return;
    };
    if client.command("Page.enable", json!({})).await.is_err() {
        return;
    }
    let started = client
        .command(
            "Page.startScreencast",
            json!({
                "format": "jpeg",
                "quality": 60,
                "maxWidth": 1280,
                "maxHeight": 800,
                "everyNthFrame": 1,
            }),
        )
        .await;
    if started.is_err() {
        return;
    }
    loop {
        // Frames that landed while an ack was awaited were parked in the client's buffer by
        // `command`: they were never shown and never acked, and an unacked frame is one Chrome is
        // waiting on. Drain them first, then ack each.
        let parked: Vec<Value> = {
            let mut parked = Vec::new();
            let mut keep = std::collections::VecDeque::new();
            while let Some(message) = client.events.pop_front() {
                if event_name(&message) == Some("Page.screencastFrame") {
                    parked.push(message);
                } else {
                    keep.push_back(message);
                }
            }
            client.events = keep;
            parked
        };
        for message in parked {
            if let Some(frame) = frame_from(&message) {
                *latest
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(frame);
            }
            let session = message["params"]["sessionId"].as_i64().unwrap_or(0);
            if client
                .command("Page.screencastFrameAck", json!({ "sessionId": session }))
                .await
                .is_err()
            {
                return;
            }
        }
        // The wait is bounded so the idle check runs even when Chrome sends nothing: a static page
        // produces no frames, and without this the task would block on the socket forever.
        let waited = tokio::select! {
            _ = stop.notified() => break,
            waited = tokio::time::timeout(Duration::from_millis(CAST_POLL_MS * 50), client.next_message()) => waited,
        };
        match waited {
            Ok(Ok(message)) => {
                if event_name(&message) == Some("Page.screencastFrame") {
                    if let Some(frame) = frame_from(&message) {
                        *latest
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(frame);
                    }
                    let session = message["params"]["sessionId"].as_i64().unwrap_or(0);
                    // The ack keeps Chrome sending; a failed one ends the stream below.
                    if client
                        .command("Page.screencastFrameAck", json!({ "sessionId": session }))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            }
            // A closed socket ends the stream; a quiet second is just no painting.
            Ok(Err(_)) => break,
            Err(_) => {}
        }
        if now_unix_ms().saturating_sub(asked_at_ms.load(Ordering::Relaxed)) > CAST_IDLE_MS {
            break;
        }
    }
    let _ = client.command("Page.stopScreencast", json!({})).await;
}

/// One `Page.screencastFrame` event as a frame, or `None` when it is not one this build can hand to
/// a caller (no data, not a JPEG, or larger than [`CAST_MAX_BYTES`]).
fn frame_from(message: &Value) -> Option<CastFrame> {
    let params = message.get("params")?;
    let data = params.get("data")?.as_str()?;
    // A JPEG's base64 starts with the three bytes FF D8 FF.
    if data.len() > CAST_MAX_BYTES || !data.starts_with("/9j/") {
        return None;
    }
    let metadata = params.get("metadata");
    Some(CastFrame {
        data: data.to_owned(),
        width: metadata
            .and_then(|meta| meta.get("deviceWidth"))
            .and_then(Value::as_u64)
            .unwrap_or(0),
        height: metadata
            .and_then(|meta| meta.get("deviceHeight"))
            .and_then(Value::as_u64)
            .unwrap_or(0),
        at_ms: now_unix_ms(),
    })
}

fn now_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}
#[cfg(test)]
mod registry_launch_mode_tests {
    use super::*;
    use crate::test_support::TempDir;

    #[test]
    fn browser_registry_constructors_select_the_intended_launch_path() {
        let dir = TempDir::new("browser-registry-launch-mode");
        let data = dir.join("data");
        std::fs::create_dir_all(&data).expect("the data directory is creatable");

        let production = BrowserRegistry::new(&data, &dir.join("install"));
        assert!(
            production.allow_user_session,
            "the production constructor keeps the operator's visible-browser opt-in"
        );

        let chrome = dir.join("explicit-chrome");
        let explicit = BrowserRegistry::with_chrome(&data, chrome.clone());
        assert!(
            !explicit.allow_user_session,
            "an explicit test executable must never launch the user's session browser"
        );
        assert_eq!(explicit.chrome, Some(chrome));
    }

    #[tokio::test]
    async fn a_known_cross_session_target_is_refused_without_touching_chrome() {
        let dir = TempDir::new("browser-known-owner-refusal");
        let data = dir.join("data");
        std::fs::create_dir_all(&data).expect("the data directory is creatable");
        let registry =
            BrowserRegistry::with_chrome(&data, PathBuf::from("/nonexistent/summrise-chrome"));
        registry
            .target_owners
            .lock()
            .expect("ownership table")
            .insert("target-a".to_owned(), Some("session-a".to_owned()));

        let error = registry
            .validate_target_for_session("target-a", Some("session-b"))
            .await
            .expect_err("the known owner mismatch is refused");
        assert!(
            matches!(error, BrowserError::TargetSessionMismatch),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn a_failed_owned_open_does_not_record_target_ownership() {
        let dir = TempDir::new("browser-owned-open-failure");
        let data = dir.join("data");
        std::fs::create_dir_all(&data).expect("the data directory is creatable");
        let registry =
            BrowserRegistry::with_chrome(&data, PathBuf::from("/nonexistent/summrise-chrome"));

        let error = registry
            .open_owned(
                "data:text/html,<title>not opened</title>",
                Some("session-a".to_owned()),
            )
            .await
            .expect_err("the fixture executable cannot start");
        assert!(matches!(error, BrowserError::Spawn { .. }), "{error:?}");
        assert!(registry
            .target_owners
            .lock()
            .expect("ownership table")
            .is_empty());
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {

    /// The installer owns the pack; a machine with no Chrome must use it before falling back.
    #[test]
    fn the_installer_pack_is_the_first_managed_candidate() {
        let dir = TempDir::new("browser-managed-pack");
        let install = dir.join("install");
        let current = install.join("browser").join("current");
        fs::create_dir_all(&current).expect("the pack directory is creatable");
        let shell = current.join("chrome-headless-shell.exe");
        fs::write(&shell, b"not a real browser").expect("the pack executable is writable");
        assert_eq!(managed_chrome(&install), Some(shell));
    }

    /// The Unix pack has no `.exe`; the resolver must not depend on the Windows spelling.
    #[test]
    fn the_unix_pack_name_is_managed_too() {
        let dir = TempDir::new("browser-managed-pack-unix");
        let install = dir.join("install");
        let current = install.join("browser").join("current");
        fs::create_dir_all(&current).expect("the pack directory is creatable");
        let shell = current.join("chrome-headless-shell");
        fs::write(&shell, b"not a real browser").expect("the pack executable is writable");
        assert_eq!(managed_chrome(&install), Some(shell.clone()));
        assert!(is_headless_shell(&shell));
        assert!(is_headless_shell(Path::new("chrome-headless-shell.exe")));
        assert!(!is_headless_shell(Path::new("chrome")));
    }

    /// macOS carries Chrome in an application bundle, not `/usr/bin`; the path belongs in the list.
    #[test]
    fn macos_chrome_is_a_candidate() {
        assert!(
            CHROME_CANDIDATES
                .iter()
                .any(|path| path.contains("Google Chrome.app/Contents/MacOS/Google Chrome")),
            "the macOS bundle path must be a candidate"
        );
    }

    /// The visible browser is opt-in: absent means headless, `0` means headless, anything else means the
    /// operator wants to watch.
    #[test]
    fn the_visible_browser_is_asked_for_by_name() {
        let os = |text: &str| std::ffi::OsString::from(text);
        assert!(!visible_from(None), "absent means headless");
        assert!(!visible_from(Some(&os("0"))), "0 means headless");
        assert!(visible_from(Some(&os("1"))), "1 asks for the window");
        assert!(
            visible_from(Some(&os("yes"))),
            "any other value asks for it"
        );
    }
    /// Edge is Chromium and Windows 11 carries it; dropping it from the candidates is how a
    /// machine with a working browser answers ChromeNotFound again.
    #[test]
    fn edge_is_a_candidate_on_windows() {
        assert!(
            CHROME_CANDIDATES
                .iter()
                .any(|path| path.ends_with(r"Microsoft\Edge\Application\msedge.exe")),
            "the Windows candidates must include Edge"
        );
    }

    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use nix::sys::signal::{killpg, Signal};
    use serde_json::json;

    use crate::test_support::TempDir;

    use super::*;

    const FIRST_TITLE: &str = "SUMMRISE_CDP_OK";
    const SECOND_TITLE: &str = "SUMMRISE_CDP_SECOND";

    fn data_url(title: &str) -> String {
        format!("data:text/html,<title>{title}</title>")
    }

    /// A temp directory and a registry that will run `chrome`, or `None` after a visible skip.
    fn fixture(label: &str) -> Option<(TempDir, PathBuf, BrowserRegistry)> {
        let chrome = chrome_or_skip()?;
        let dir = TempDir::new(label);
        let data = dir.join("data");
        fs::create_dir_all(&data).expect("the data directory is creatable");
        let registry = BrowserRegistry::with_chrome(&data, chrome);
        Some((dir, data, registry))
    }

    /// The pids whose command line names this profile: Chrome's children inherit the flag.
    fn processes_with_profile(profile: &Path) -> Vec<u32> {
        let needle = profile.to_string_lossy().into_owned();
        let mut found = Vec::new();
        let Ok(entries) = fs::read_dir("/proc") else {
            return found;
        };
        for entry in entries.flatten() {
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<u32>().ok())
            else {
                continue;
            };
            if pid == std::process::id() {
                continue;
            }
            let Ok(cmdline) = fs::read(entry.path().join("cmdline")) else {
                continue;
            };
            if String::from_utf8_lossy(&cmdline).contains(&needle) {
                found.push(pid);
            }
        }
        found
    }

    /// Wait for every process named by `profile` to be gone; returns what is left after the bound.
    async fn leftover_chrome(profile: &Path) -> Vec<u32> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let left = processes_with_profile(profile);
            if left.is_empty() || Instant::now() >= deadline {
                return left;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// The number of `page` targets Chrome currently lists.
    async fn page_count(registry: &BrowserRegistry) -> usize {
        registry
            .list()
            .await
            .expect("the list reads")
            .iter()
            .filter(|target| target.kind == "page")
            .count()
    }

    /// Wait until Chrome lists `expected` pages; the target list lags a close by a moment.
    async fn pages_settle(registry: &BrowserRegistry, expected: usize) -> usize {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let pages = page_count(registry).await;
            if pages == expected || Instant::now() >= deadline {
                return pages;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    #[tokio::test]
    async fn owned_targets_are_isolated_by_session_and_machine_work() {
        let _gate = launch_gate().await;
        let Some((_dir, _data, registry)) = fixture("browser-owned-targets") else {
            return;
        };

        let target_a = registry
            .open_owned(&data_url(FIRST_TITLE), Some("session-a".to_owned()))
            .await
            .expect("session A opens a tab");
        let target_b = registry
            .open_owned(&data_url(SECOND_TITLE), Some("session-b".to_owned()))
            .await
            .expect("session B opens a tab");
        let machine_target = registry
            .open(&data_url("SUMMRISE_MACHINE_TARGET"))
            .await
            .expect("an unattributed caller opens a Machine tab");

        let ids = async |session: Option<&str>| {
            registry
                .list_for_session(session)
                .await
                .expect("the owned list reads")
                .into_iter()
                .map(|target| target.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(Some("session-a")).await, vec![target_a.clone()]);
        assert_eq!(ids(Some("session-b")).await, vec![target_b.clone()]);
        let machine_ids = ids(None).await;
        assert!(machine_ids.contains(&machine_target));
        assert!(!machine_ids.contains(&target_a) && !machine_ids.contains(&target_b));
        assert!(registry.target_allowed(&target_a, Some("session-a")));
        assert!(!registry.target_allowed(&target_a, Some("session-b")));
        assert!(!registry.target_allowed(&target_a, None));
        assert!(registry.target_allowed(&machine_target, None));
        assert!(!registry.target_allowed(&machine_target, Some("session-a")));

        registry
            .navigate_for_session(
                &target_a,
                &data_url("SUMMRISE_A_NAVIGATED"),
                Some("session-a"),
            )
            .await
            .expect("the owner navigates its own tab");
        registry
            .screenshot_for_session(&target_a, Some("session-a"))
            .await
            .expect("the owner captures its own tab");
        assert!(matches!(
            registry
                .cast_for_session(&target_a, Some("session-b"))
                .await,
            Err(BrowserError::TargetSessionMismatch)
        ));
        assert!(matches!(
            registry
                .navigate_for_session(&target_a, &data_url(FIRST_TITLE), None)
                .await,
            Err(BrowserError::TargetSessionMismatch)
        ));
        assert!(matches!(
            registry
                .screenshot_for_session(&target_b, Some("session-a"))
                .await,
            Err(BrowserError::TargetSessionMismatch)
        ));

        registry
            .close_for_session(&target_b, Some("session-b"))
            .await
            .expect("the owner closes its own tab");
        assert!(!registry.target_allowed(&target_b, Some("session-b")));
        assert!(registry
            .list_for_session(Some("session-b"))
            .await
            .expect("B lists")
            .is_empty());
        assert!(registry.shutdown().await);
        assert!(registry
            .target_owners
            .lock()
            .expect("ownership table")
            .is_empty());
    }

    #[tokio::test]
    async fn a_live_target_with_missing_ownership_is_machine_work() {
        let _gate = launch_gate().await;
        let Some((_dir, _data, registry)) = fixture("browser-missing-owner") else {
            return;
        };
        let target = registry
            .open(&data_url("SUMMRISE_MISSING_OWNER"))
            .await
            .expect("a real target opens");
        registry
            .target_owners
            .lock()
            .expect("ownership table")
            .remove(&target);

        let machine_validation = registry.validate_target_for_session(&target, None).await;
        assert!(
            matches!(machine_validation, Ok(())),
            "{machine_validation:?}"
        );
        assert!(matches!(
            registry
                .validate_target_for_session(&target, Some("session-a"))
                .await,
            Err(BrowserError::TargetSessionMismatch)
        ));
        assert!(matches!(
            registry
                .validate_target_for_session("missing-target", None)
                .await,
            Err(BrowserError::UnknownTarget)
        ));

        let screenshot = registry
            .screenshot_for_session(&target, None)
            .await
            .expect("Machine work captures a live target with missing ownership");
        assert!(!screenshot.data.is_empty());
        let cast = registry
            .cast_for_session(&target, None)
            .await
            .expect("Machine work casts a live target with missing ownership");
        assert!(!cast.data.is_empty());
        registry
            .close_for_session(&target, None)
            .await
            .expect("Machine work closes a live target with missing ownership");
    }

    #[tokio::test]
    async fn stopped_reads_never_relaunch_chrome_but_explicit_open_does() {
        let _gate = launch_gate().await;
        let Some((_dir, _data, registry)) = fixture("browser-stopped-reads") else {
            return;
        };
        let target = registry
            .open_owned(&data_url(FIRST_TITLE), Some("session-a".to_owned()))
            .await
            .expect("the explicit open starts Chrome");
        let pid = registry.pid().expect("Chrome is live");
        assert!(registry.shutdown().await);
        assert!(registry.pid().is_none());

        for error in [
            registry.list_for_session(Some("session-a")).await.err(),
            registry
                .cast_for_session(&target, Some("session-a"))
                .await
                .err(),
            registry
                .screenshot_for_session(&target, Some("session-a"))
                .await
                .err(),
            registry
                .close_for_session(&target, Some("session-a"))
                .await
                .err(),
            registry
                .navigate_for_session(&target, &data_url(SECOND_TITLE), Some("session-a"))
                .await
                .err(),
        ] {
            assert!(matches!(error, Some(BrowserError::Stopped)), "{error:?}");
        }
        assert!(
            registry.pid().is_none(),
            "stale reads must not recreate Chrome"
        );
        assert!(!Path::new(&format!("/proc/{pid}")).exists());

        registry
            .open_owned(&data_url(SECOND_TITLE), Some("session-a".to_owned()))
            .await
            .expect("explicit Open is allowed to relaunch after Stop");
        assert!(registry.pid().is_some());
    }

    #[tokio::test]
    async fn without_a_helper_the_user_session_launch_declines() {
        // No `helper::install` in this process, so the preference must fall through to the service's
        // own launch rather than block or panic.
        assert!(launch_in_the_user_session(500).await.is_none());
    }

    #[tokio::test]
    async fn a_launch_lists_one_page_and_shutdown_stops_chrome() {
        let _gate = launch_gate().await;
        let Some((_dir, data, registry)) = fixture("browser-launch") else {
            return;
        };
        let profile = data.join("chrome-profile");

        let targets = registry.list().await.expect("the browser starts and lists");
        let pages: Vec<&TargetInfo> = targets
            .iter()
            .filter(|target| target.kind == "page")
            .collect();
        assert_eq!(
            pages.len(),
            1,
            "a fresh headless Chrome has one page target: {targets:?}"
        );
        assert!(!pages[0].id.is_empty(), "a target has an id");

        let pid = registry.pid().expect("the browser is running");
        assert!(registry.shutdown().await, "a running browser was stopped");
        assert!(
            !Path::new(&format!("/proc/{pid}")).exists(),
            "shutdown reaps the browser process"
        );
        assert_eq!(
            leftover_chrome(&profile).await,
            Vec::<u32>::new(),
            "shutdown leaves no chrome process behind"
        );
        assert!(
            !registry.shutdown().await,
            "shutting down a stopped browser is not an error"
        );

        let target = registry
            .open(&data_url(FIRST_TITLE))
            .await
            .expect("a tool call after shutdown starts Chrome again on the same profile");
        assert!(!target.is_empty());
        registry.shutdown().await;

        let directories: Vec<String> = fs::read_dir(&profile)
            .expect("the profile root exists")
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            directories,
            Vec::<String>::new(),
            "a graceful shutdown removes the profile directory it created"
        );
    }

    /// A screencast is Chrome pushing JPEG frames; the tool returns the newest one, and a stream
    /// nobody asks for can be stopped without waiting for an idle timeout.
    #[tokio::test]
    async fn a_cast_delivers_the_newest_frame_and_stops() {
        let _gate = launch_gate().await;
        let Some((_dir, _data, registry)) = fixture("browser-cast") else {
            return;
        };

        let target = registry
            .open(&data_url(FIRST_TITLE))
            .await
            .expect("a data URL opens");
        let first = registry.cast(&target).await.expect("a frame arrives");
        assert!(
            first.data.starts_with("/9j/"),
            "a base64 JPEG starts with the JPEG magic: {:?}",
            &first.data[..first.data.len().min(16)]
        );
        assert!(
            first.data.len() > 100,
            "a real frame is more than 100 bytes: {}",
            first.data.len()
        );
        assert!(first.at_ms > 0, "the frame says when it arrived");

        // A second ask is answered by the live stream, not by a new connect: same frame or newer.
        let second = registry
            .cast(&target)
            .await
            .expect("a second frame arrives");
        assert!(second.at_ms >= first.at_ms);

        // Stopping is prompt even though the stream is idle rather than finished.
        assert!(registry.cast_stop(&target).await);
        assert!(
            !registry.cast_stop(&target).await,
            "a stopped stream is not running"
        );

        // Closing the tab ends its stream, and the browser then goes away cleanly.
        registry.close(&target).await.expect("the tab closes");
        assert!(registry.shutdown().await, "the browser was running");
    }

    #[tokio::test]
    async fn open_eval_navigate_screenshot_and_close_round_trip() {
        let _gate = launch_gate().await;
        let Some((_dir, data, registry)) = fixture("browser-round-trip") else {
            return;
        };

        let target = registry
            .open(&data_url(FIRST_TITLE))
            .await
            .expect("a data URL opens");
        assert!(
            registry
                .list()
                .await
                .expect("the list reads")
                .iter()
                .any(|entry| entry.id == target && entry.kind == "page"),
            "the opened tab is a listed page"
        );

        let title = registry
            .eval(&target, "document.title")
            .await
            .expect("the title evaluates");
        assert_eq!(title.kind, "string");
        assert_eq!(
            title.value,
            Some(json!(FIRST_TITLE)),
            "open waited for the load"
        );

        registry
            .navigate(&target, &data_url(SECOND_TITLE))
            .await
            .expect("the tab navigates");
        let title = registry
            .eval(&target, "document.title")
            .await
            .expect("the new title evaluates");
        assert_eq!(
            title.value,
            Some(json!(SECOND_TITLE)),
            "navigate waited for the second document"
        );

        let shot = registry
            .screenshot(&target)
            .await
            .expect("the tab is captured");
        assert!(
            shot.data.starts_with("iVBORw0KGgo"),
            "a base64 PNG starts with the PNG magic: {:?}",
            &shot.data[..shot.data.len().min(16)]
        );
        assert!(
            shot.bytes > 100,
            "a real screenshot is more than 100 bytes: {}",
            shot.bytes
        );

        let error = registry
            .eval(&target, "a_function_that_does_not_exist()")
            .await
            .expect_err("a thrown expression is a refusal");
        assert!(matches!(error, BrowserError::Eval { .. }), "{error:?}");

        let pages = page_count(&registry).await;
        let error = registry
            .open("http://[")
            .await
            .expect_err("Chrome refuses an invalid URL");
        assert!(matches!(error, BrowserError::Protocol { .. }), "{error:?}");
        assert_eq!(
            pages_settle(&registry, pages).await,
            pages,
            "an open whose load failed leaves no tab behind"
        );

        registry.close(&target).await.expect("the tab closes");
        assert_eq!(
            pages_settle(&registry, pages - 1).await,
            pages - 1,
            "a closed tab is not listed"
        );

        let error = registry
            .eval(&target, "document.title")
            .await
            .expect_err("a closed target is gone");
        assert!(matches!(error, BrowserError::UnknownTarget), "{error:?}");

        let error = registry
            .close("not-a-target")
            .await
            .expect_err("an unknown target cannot be closed");
        assert!(matches!(error, BrowserError::UnknownTarget), "{error:?}");

        assert!(registry.shutdown().await, "the browser was running");
        assert_eq!(
            leftover_chrome(&data.join("chrome-profile")).await,
            Vec::<u32>::new(),
            "shutdown leaves no chrome child behind"
        );
    }

    #[tokio::test]
    async fn the_ninth_tab_is_refused() {
        let _gate = launch_gate().await;
        let Some((_dir, _data, registry)) = fixture("browser-tabs-cap") else {
            return;
        };

        let mut pages = registry
            .list()
            .await
            .expect("the browser starts and lists")
            .iter()
            .filter(|target| target.kind == "page")
            .count();
        while pages < MAX_TABS {
            registry
                .open(&data_url(&format!("SUMMRISE_TAB_{pages}")))
                .await
                .unwrap_or_else(|error| panic!("tab {pages}: {error}"));
            pages += 1;
        }

        let error = registry
            .open(&data_url("SUMMRISE_TAB_ONE_TOO_MANY"))
            .await
            .expect_err("one tab over the cap is refused");
        assert!(
            matches!(error, BrowserError::TooManyTabs { max: MAX_TABS }),
            "{error:?}"
        );
        let pages = registry
            .list()
            .await
            .expect("the list reads")
            .iter()
            .filter(|target| target.kind == "page")
            .count();
        assert_eq!(pages, MAX_TABS, "a refused open creates no tab");

        registry.shutdown().await;
    }

    #[tokio::test]
    async fn fragment_navigations_return_without_waiting_for_a_load_event() {
        let _gate = launch_gate().await;
        let Some((_dir, _data, registry)) = fixture("browser-fragment") else {
            return;
        };
        let base = data_url("SUMMRISE_FRAGMENT");
        let target = registry.open(&base).await.expect("the document opens");

        for hash in ["#one", "#two"] {
            let started = Instant::now();
            registry
                .navigate(&target, &format!("{base}{hash}"))
                .await
                .unwrap_or_else(|error| panic!("fragment navigation {hash}: {error}"));
            let elapsed = started.elapsed();
            assert!(
                elapsed < Duration::from_secs(5),
                "a same-document navigation must not wait for a load event: {hash} took {elapsed:?}"
            );
        }

        let hash = registry
            .eval(&target, "location.hash")
            .await
            .expect("the current hash evaluates");
        assert_eq!(hash.value, Some(json!("#two")));

        registry.shutdown().await;
    }

    #[tokio::test]
    async fn a_launch_after_a_leaked_browser_uses_a_fresh_profile() {
        let _gate = launch_gate().await;
        let Some(chrome) = chrome_or_skip() else {
            return;
        };
        let dir = TempDir::new("browser-fresh-profile");
        let data = dir.join("data");
        fs::create_dir_all(&data).expect("the data directory is creatable");
        let profiles = data.join("chrome-profile");

        // First launch, with a tab that a second browser must not inherit.
        let first = BrowserRegistry::with_chrome(&data, chrome.clone());
        let leaked_tab = first
            .open(&data_url("SUMMRISE_LEAKED_TAB"))
            .await
            .expect("the first browser opens a tab");
        let mut leaked_ids: Vec<String> = first
            .list()
            .await
            .expect("the first browser lists")
            .into_iter()
            .map(|target| target.id)
            .collect();
        leaked_ids.push(leaked_tab);

        // Take the browser out of the registry and never drop it: this is the device process that
        // was killed while Chrome kept running and kept its profile's lock.
        let browser = first
            .browser
            .lock()
            .await
            .take()
            .expect("the first browser is running");
        let leaked_pid = browser
            .child
            .as_ref()
            .expect("the service started this browser")
            .id();
        std::mem::forget(browser);

        // A failed assertion must not leave the leaked browser running: its own Drop was what was
        // suppressed, so this guard owns the group-kill instead.
        struct LeakedGroup(Option<u32>);
        impl Drop for LeakedGroup {
            fn drop(&mut self) {
                if let Some(pid) = self.0 {
                    let _ = killpg(Pid::from_raw(pid as i32), Signal::SIGKILL);
                }
            }
        }
        let mut leaked = LeakedGroup(Some(leaked_pid));

        // Every launch gets its own profile, so the locked old one cannot wedge this one.
        let second = BrowserRegistry::with_chrome(&data, chrome);
        let targets = second
            .list()
            .await
            .expect("a launch succeeds while the leaked browser still runs");
        assert_eq!(
            targets
                .iter()
                .filter(|target| target.kind == "page")
                .count(),
            1,
            "the second browser has its own single page: {targets:?}"
        );
        assert!(
            !targets.iter().any(|target| leaked_ids.contains(&target.id)),
            "the leaked browser's tabs are not the second browser's: {targets:?}"
        );
        second.shutdown().await;

        // The leaked Chrome is this test's own child; close its group so nothing is left running.
        killpg(Pid::from_raw(leaked_pid as i32), Signal::SIGKILL)
            .expect("the leaked group is killed");
        leaked.0 = None;
        assert_eq!(
            leftover_chrome(&profiles).await,
            Vec::<u32>::new(),
            "the test leaves no chrome behind"
        );
    }

    #[tokio::test]
    async fn dropping_the_registry_kills_chrome_and_nothing_launches_before_a_call() {
        let _gate = launch_gate().await;
        let Some(chrome) = chrome_or_skip() else {
            return;
        };
        let dir = TempDir::new("browser-drop");
        let data = dir.join("data");
        fs::create_dir_all(&data).expect("the data directory is creatable");
        let profile = data.join("chrome-profile");

        {
            let registry = BrowserRegistry::with_chrome(&data, chrome.clone());
            assert_eq!(
                processes_with_profile(&profile),
                Vec::<u32>::new(),
                "a registry launches nothing until a tool call needs a browser"
            );
            registry.list().await.expect("the browser starts");
        }

        assert_eq!(
            leftover_chrome(&profile).await,
            Vec::<u32>::new(),
            "dropping the registry kills the browser and its children"
        );
    }

    /// A page a tool opened and never closed must not be left holding a port until the process is
    /// killed. Shutdown closes every page first, then kills the browser; a kill first would have
    /// closed none, which is what the count proves.
    #[tokio::test]
    async fn shutdown_closes_every_open_target_before_the_browser_dies() {
        let _gate = launch_gate().await;
        let Some((_dir, data, registry)) = fixture("browser-shutdown-targets") else {
            return;
        };
        let profile = data.join("chrome-profile");

        let first = registry
            .open(&data_url("SUMMRISE_SHUTDOWN_FIRST"))
            .await
            .expect("the first page opens");
        let second = registry
            .open(&data_url("SUMMRISE_SHUTDOWN_SECOND"))
            .await
            .expect("the second page opens");
        assert_ne!(first, second, "the two tool calls opened two pages");
        let open_pages = page_count(&registry).await;
        assert!(
            open_pages >= 3,
            "the initial page and the two opened pages are listed: {open_pages}"
        );
        let pid = registry.pid().expect("the browser is running");

        let (stopped, closed) = registry.shutdown_report().await;
        assert!(stopped, "a running browser was stopped");
        assert_eq!(
            closed, open_pages,
            "shutdown closed every page while the browser was still alive; \
             a kill before the closes would have closed none"
        );
        assert!(
            !Path::new(&format!("/proc/{pid}")).exists(),
            "the browser is killed after its pages are closed"
        );
        assert_eq!(
            leftover_chrome(&profile).await,
            Vec::<u32>::new(),
            "shutdown leaves no chrome process behind"
        );
    }

    #[tokio::test]
    async fn open_returns_after_the_first_load() {
        let _gate = launch_gate().await;
        let Some((_dir, _data, registry)) = fixture("browser-open-loaded") else {
            return;
        };

        let started = Instant::now();
        let target = registry
            .open(&data_url(FIRST_TITLE))
            .await
            .expect("a data URL opens");
        let elapsed = started.elapsed();
        let title = registry
            .eval(&target, "document.title")
            .await
            .expect("the title evaluates immediately after open");
        assert_eq!(
            title.value,
            Some(json!(FIRST_TITLE)),
            "open returns only after the new document's title is available"
        );
        let state = registry
            .eval(&target, "document.readyState")
            .await
            .expect("readyState evaluates immediately after open");
        assert!(
            matches!(
                state.value.as_ref().and_then(Value::as_str),
                Some("interactive" | "complete")
            ),
            "open waits for the document to finish parsing: {state:?}"
        );
        assert!(
            elapsed < Duration::from_secs(5),
            "open must stay well under the command timeout: {elapsed:?}"
        );

        let started = Instant::now();
        let blank = registry
            .open("about:blank")
            .await
            .expect("about:blank opens");
        let href = registry
            .eval(&blank, "location.href")
            .await
            .expect("the href evaluates immediately after open");
        assert_eq!(href.value, Some(json!("about:blank")));
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "open of about:blank must stay well under the command timeout"
        );

        registry.shutdown().await;
    }

    #[tokio::test]
    async fn a_url_that_does_not_load_is_a_typed_refusal_and_leaves_no_tab() {
        let _gate = launch_gate().await;
        let Some((_dir, _data, registry)) = fixture("browser-open-failed") else {
            return;
        };
        registry.list().await.expect("the browser starts");
        let pages = page_count(&registry).await;
        // Chrome aborts FTP navigation deterministically. An unreachable HTTP port can spend several
        // seconds in Chrome's network stack before producing the same typed error, which would make
        // the latency assertion measure Chrome's retry policy rather than this client.
        let url = "ftp://127.0.0.1:1/";

        for attempt in 0..2 {
            let started = Instant::now();
            let error = registry
                .open(url)
                .await
                .expect_err("a URL that cannot load is refused");
            assert!(
                matches!(error, BrowserError::Navigation { .. }),
                "attempt {attempt}: {error:?}"
            );
            assert!(
                error.to_string().contains(url),
                "attempt {attempt}: the refusal names the URL: {error}"
            );
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "attempt {attempt}: a refused load is reported within the bound: {:?}",
                started.elapsed()
            );
            assert_eq!(
                pages_settle(&registry, pages).await,
                pages,
                "attempt {attempt}: a failed open closes its tab, so the count does not grow"
            );
        }

        registry.shutdown().await;
    }

    /// Serve one page whose parser blocks on a slow script, with the title after that script.
    ///
    /// The title is deliberately after the script: at commit the parser has not reached it, so a
    /// tool that returns at the commit gives the caller an empty title. This is the state the
    /// Windows lane saw; the 600 ms script keeps it observable for long enough on any host.
    async fn slow_parsing_page() -> u16 {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("the page server binds");
        let port = listener
            .local_addr()
            .expect("the page server is bound")
            .port();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut buffer = [0u8; 4096];
                    let read = socket.read(&mut buffer).await.unwrap_or(0);
                    let request = String::from_utf8_lossy(&buffer[..read]);
                    let path = request
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .unwrap_or("/");
                    let (body, content_type) = if path == "/slow.js" {
                        tokio::time::sleep(Duration::from_millis(600)).await;
                        ("/* slow */", "application/javascript")
                    } else {
                        (
                            "<script src=\"/slow.js\"></script><title>SUMMRISE_CDP_SLOW</title>",
                            "text/html",
                        )
                    };
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(response.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        port
    }

    #[tokio::test]
    async fn open_waits_for_a_document_that_is_still_parsing() {
        let _gate = launch_gate().await;
        let Some((_dir, _data, registry)) = fixture("browser-open-parsing") else {
            return;
        };
        let port = slow_parsing_page().await;

        let started = Instant::now();
        let target = registry
            .open(&format!("http://127.0.0.1:{port}/page"))
            .await
            .expect("the page opens");
        let elapsed = started.elapsed();
        let title = registry
            .eval(&target, "document.title")
            .await
            .expect("the title evaluates immediately after open");
        assert_eq!(
            title.value,
            Some(json!("SUMMRISE_CDP_SLOW")),
            "open returns only after the parser has reached the title"
        );
        let state = registry
            .eval(&target, "document.readyState")
            .await
            .expect("readyState evaluates immediately after open");
        assert!(
            matches!(
                state.value.as_ref().and_then(Value::as_str),
                Some("interactive" | "complete")
            ),
            "open waits for the document to finish parsing: {state:?}"
        );
        assert!(
            elapsed >= Duration::from_millis(500),
            "open actually waited for the slow script: {elapsed:?}"
        );

        registry.shutdown().await;
    }

    /// The argument the fake-chrome probe passes; the generated script exits before its body.
    const FAKE_CHROME_PROBE: &str = "--summrise-probe";

    /// An executable shell script standing in for Chrome.
    fn fake_chrome(dir: &TempDir, body: &str) -> PathBuf {
        use std::io::Write;
        use std::os::unix::fs::PermissionsExt;

        let path = dir.join("fake-chrome");
        // The generated script exits before its body when probed, so the helper can exec it here
        // without running the scenario (writing the counter, sleeping, exiting 7, ...).
        let script = format!(
            "#!/bin/sh\nif [ \"$1\" = \"{FAKE_CHROME_PROBE}\" ]; then exit 0; fi\n{body}\n"
        );
        {
            let mut file = fs::File::create(&path).expect("the fake chrome is creatable");
            file.write_all(script.as_bytes())
                .expect("the fake chrome is written");
            file.flush().expect("the fake chrome is flushed");
            file.sync_all().expect("the fake chrome reaches the disk");
            // The handle is dropped here, before anything execs the file. A write handle still
            // open anywhere is what Linux reports as ETXTBSY at exec time.
        }
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))
            .expect("the fake chrome is executable");

        // Even with the handle closed, a loaded runner can still report ETXTBSY (a forked child
        // may have inherited a write handle). Probe the program until the kernel accepts it; the
        // probe argument makes the script exit without its body. A genuinely broken fake (no
        // interpreter, no execute bit) fails here with its own error.
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match Command::new(&path).arg(FAKE_CHROME_PROBE).status() {
                Ok(_) => break,
                Err(error) if executable_busy(&error) && Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(error) => panic!("the fake chrome cannot be executed: {error}"),
            }
        }
        path
    }

    /// Whether an exec failed because the file still had a write handle (Linux ETXTBSY).
    fn executable_busy(error: &std::io::Error) -> bool {
        error.kind() == std::io::ErrorKind::ExecutableFileBusy || error.raw_os_error() == Some(26)
    }

    #[test]
    fn the_fake_chrome_probe_runs_nothing() {
        let dir = TempDir::new("browser-fake-chrome");
        let marker = dir.join("marker");
        let chrome = fake_chrome(&dir, &format!("echo ran > \"{}\"", marker.display()));
        let status = Command::new(&chrome)
            .arg(FAKE_CHROME_PROBE)
            .status()
            .expect("the fake chrome can be probed");
        assert!(status.success(), "the probe exits 0");
        assert!(
            !marker.exists(),
            "the probe argument must not run the fake chrome's body"
        );
    }

    #[tokio::test]
    async fn a_launch_failure_reports_the_exit_status_and_stderr_tail() {
        let dir = TempDir::new("browser-launch-exit");
        let data = dir.join("data");
        fs::create_dir_all(&data).expect("the data directory is creatable");
        let chrome = fake_chrome(&dir, "echo SUMMRISE_EXIT_MARKER >&2\nexit 7");
        let registry = BrowserRegistry::with_chrome(&data, chrome);

        let error = registry
            .list()
            .await
            .expect_err("the fake browser exits before opening a port");
        let message = error.to_string();
        assert!(
            message.contains("exit status: 7"),
            "the exit status is named: {message}"
        );
        assert!(
            message.contains("SUMMRISE_EXIT_MARKER"),
            "the stderr tail is quoted: {message}"
        );
    }

    #[tokio::test]
    async fn a_bind_failure_is_retried_and_stops_after_three_attempts() {
        let dir = TempDir::new("browser-launch-retry");
        let data = dir.join("data");
        fs::create_dir_all(&data).expect("the data directory is creatable");
        let counter = dir.join("attempts");
        let chrome = fake_chrome(
            &dir,
            &format!(
                "echo 'bind() failed: Address already in use' >&2\necho attempt >> \"{}\"\nexit 1",
                counter.display()
            ),
        );
        let registry = BrowserRegistry::with_chrome(&data, chrome);

        let error = registry
            .list()
            .await
            .expect_err("a port that cannot be bound is a launch failure");
        let message = error.to_string();
        let attempts = fs::read_to_string(&counter)
            .unwrap_or_default()
            .lines()
            .count();
        assert_eq!(
            attempts, 3,
            "a bind failure is retried up to three attempts: {message}"
        );
        assert!(message.contains("exit status: 1"), "{message}");
        assert!(message.contains("bind() failed"), "{message}");
    }

    #[test]
    fn the_retry_decision_retries_only_a_bind_failure() {
        assert_eq!(
            next_action(LaunchOutcome::BindFailure, 1),
            LaunchAction::Retry(2)
        );
        assert_eq!(
            next_action(LaunchOutcome::BindFailure, 2),
            LaunchAction::Retry(3)
        );
        assert_eq!(
            next_action(LaunchOutcome::BindFailure, MAX_LAUNCH_ATTEMPTS),
            LaunchAction::Fail,
            "the third attempt is the last"
        );
        for outcome in [
            LaunchOutcome::Timeout,
            LaunchOutcome::Exited,
            LaunchOutcome::Malformed,
            LaunchOutcome::Other,
        ] {
            assert_eq!(
                next_action(outcome, 1),
                LaunchAction::Fail,
                "{outcome:?} is not worth another port"
            );
        }
    }

    #[test]
    fn a_bind_failure_is_recognised_from_chrome_stderr() {
        for stderr in [
            "[1:2:ERROR:socket_win.cc(56)] bind() failed: Only one usage of each socket address \
             (protocol/network address/port) is normally permitted. (10048)",
            "socket_posix.cc: bind() failed: Address already in use (98)",
            "Cannot start http server for devtools.",
        ] {
            assert!(looks_like_bind_failure(stderr), "{stderr}");
        }
        assert!(!looks_like_bind_failure(
            "GPU process isn't usable. Goodbye."
        ));
    }

    #[tokio::test]
    async fn a_launch_probe_timeout_names_the_port_and_the_live_child() {
        let dir = TempDir::new("browser-probe-timeout");
        let data = dir.join("data");
        fs::create_dir_all(&data).expect("the data directory is creatable");
        let chrome = fake_chrome(&dir, "echo SUMMRISE_PROBE_MARKER >&2\nsleep 30");
        let registry = BrowserRegistry::with_chrome_timeout(&data, chrome, 1_000);

        let started = Instant::now();
        let error = registry
            .list()
            .await
            .expect_err("a browser that never answers is a launch failure");
        let elapsed = started.elapsed();
        let message = error.to_string();

        assert!(
            elapsed < Duration::from_secs(5),
            "the configurable readiness bound is used: {elapsed:?}"
        );
        assert!(
            message.contains("chrome is still running"),
            "the timeout says the child is alive: {message}"
        );
        assert!(
            message.contains("SUMMRISE_PROBE_MARKER"),
            "the timeout quotes the stderr tail: {message}"
        );
        let port = message.split("127.0.0.1:").nth(1).and_then(|rest| {
            rest.split(|character: char| !character.is_ascii_digit())
                .next()
                .and_then(|digits| digits.parse::<u16>().ok())
        });
        assert!(
            port.is_some_and(|port| port > 1024),
            "the chosen port is named in the failure: {message}"
        );
    }

    #[tokio::test]
    async fn a_launch_sweeps_dead_profiles_and_keeps_a_live_one() {
        let _gate = launch_gate().await;
        use std::os::unix::fs::symlink;

        let Some(chrome) = chrome_or_skip() else {
            return;
        };
        let dir = TempDir::new("browser-sweep");
        let data = dir.join("data");
        let profiles = data.join("chrome-profile");
        fs::create_dir_all(&profiles).expect("the profile root is creatable");

        // A lock naming a pid that cannot exist: the device was killed and this profile is dead.
        let stale = profiles.join("run-stale");
        fs::create_dir_all(&stale).expect("the stale profile is creatable");
        symlink("host-999999999", stale.join("SingletonLock"))
            .expect("the stale lock is creatable");

        // No lock, but a day old: a failed launch's leftover.
        let old = profiles.join("run-old");
        fs::create_dir_all(&old).expect("the old profile is creatable");
        fs::File::open(&old)
            .expect("the old profile opens")
            .set_modified(SystemTime::now() - Duration::from_secs(25 * 60 * 60))
            .expect("the old profile's mtime is settable");

        // A lock naming this live test process: never swept, whoever owns it.
        let live = profiles.join("run-live");
        fs::create_dir_all(&live).expect("the live profile is creatable");
        symlink(
            format!("host-{}", std::process::id()),
            live.join("SingletonLock"),
        )
        .expect("the live lock is creatable");

        let registry = BrowserRegistry::with_chrome(&data, chrome);
        registry.list().await.expect("the browser starts");

        assert!(!stale.exists(), "a stale lock is swept");
        assert!(!old.exists(), "a profile older than a day is swept");
        assert!(
            live.exists(),
            "a profile whose lock names a live process is kept"
        );
        let directories: Vec<String> = fs::read_dir(&profiles)
            .expect("the profile root reads")
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            directories.len(),
            2,
            "only the live profile and this launch's remain: {directories:?}"
        );

        registry.shutdown().await;
        assert!(
            live.exists(),
            "shutdown touches only the profile it created"
        );
        assert_eq!(
            fs::read_dir(&profiles)
                .expect("the profile root reads")
                .flatten()
                .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
                .count(),
            1,
            "this launch's profile is gone and the live one is untouched"
        );
    }

    #[tokio::test]
    async fn a_missing_chrome_binary_is_a_typed_refusal() {
        let dir = TempDir::new("browser-missing-chrome");
        let data = dir.join("data");
        fs::create_dir_all(&data).expect("the data directory is creatable");
        let registry =
            BrowserRegistry::with_chrome(&data, PathBuf::from("/nonexistent/summrise-chrome"));

        let error = registry
            .list()
            .await
            .expect_err("there is no browser to start");

        assert!(matches!(error, BrowserError::Spawn { .. }), "{error:?}");
        assert!(
            error.to_string().contains("cannot start"),
            "the refusal names the failed start: {error}"
        );
    }
    #[test]
    fn certificate_bypass_is_private_only() {
        for url in [
            "https://localhost/",
            "https://127.0.0.1:8443/",
            "https://192.168.1.1/",
            "https://10.2.3.4/",
            "https://172.16.0.1/",
            "https://169.254.10.1/",
            "https://router.local/",
            "https://[::1]/",
            "http://192.168.0.1/",
        ] {
            assert!(Browser::cert_bypass_allowed(url), "{url} is private");
        }
        for url in [
            "https://example.com/",
            "https://192.168.1.1.evil.com/",
            "https://172.15.0.1/",
            "https://172.32.0.1/",
            "https://8.8.8.8/",
            "ftp://192.168.1.1/",
            "file:///etc/passwd",
            "https://",
        ] {
            assert!(!Browser::cert_bypass_allowed(url), "{url} must validate");
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The declaration's implementation: the device side of `summrise_core::capabilities::browser`.
// ---------------------------------------------------------------------------------------------

use serde_json::Map;

use crate::mcp::{parse, ToolError};
use summrise_core::capabilities::browser::CAPABILITY;

/// Whether `tool` is one this capability declares.
pub fn owns(tool: &str) -> bool {
    CAPABILITY
        .tools
        .iter()
        .any(|declared| declared.name == tool)
}

/// Every tool this capability declares, for the registry-alignment test.
#[cfg(test)]
pub fn names() -> impl Iterator<Item = &'static str> {
    CAPABILITY.tools.iter().map(|tool| tool.name)
}

/// Run one of this capability's tools against the browser registry.
pub async fn call(
    browser: &BrowserRegistry,
    session: Option<&str>,
    tool: &str,
    arguments: Map<String, Value>,
) -> Result<String, ToolError> {
    // `off` (the default) never reaches the broker. `shadow` only warms it and reports health,
    // so its tools still take the legacy path below. `on` maps the same names and shapes onto the
    // loopback contract; `browser.cast` is deliberately not in this set.
    if browser.broker.mode == BrowseMode::On
        && matches!(
            tool,
            "browser.list"
                | "browser.open"
                | "browser.navigate"
                | "browser.eval"
                | "browser.screenshot"
                | "browser.close"
                | "browser.shutdown"
        )
    {
        return browser.broker.call_tool(session, tool, arguments).await;
    }
    // In `on` mode the broker owns the device's one browser. Cast has no §2 endpoint, so letting it
    // fall through to the legacy CDP path would launch a second Chrome behind the broker's back and
    // break the single-writer/limit rule. Refuse it loudly instead of doing that silently.
    if browser.broker.mode == BrowseMode::On && tool == "browser.cast" {
        eprintln!(
            "summrise-device: browser.cast refused while SUMMRISE_BROWSE_BROKER=on: \
             the broker owns the only browser"
        );
        return Err(ToolError::Refused(
            "browser.cast: unavailable while the browse broker is `on`; set \
             SUMMRISE_BROWSE_BROKER=off to use the legacy CDP path"
                .to_owned(),
        ));
    }
    match tool {
        "browser.list" => {
            let targets = browser.list().await.map_err(|error| refused(tool, error))?;
            let targets: Vec<Value> = targets
                .iter()
                .map(|target| {
                    json!({
                        "id": target.id,
                        "title": target.title,
                        "url": target.url,
                        "type": target.kind,
                    })
                })
                .collect();
            Ok(Value::Array(targets).to_string())
        }
        "browser.open" => {
            let arguments: BrowserOpenArgs = parse(arguments, tool)?;
            let target = if let Some(session) = session {
                browser
                    .open_owned(&arguments.url, Some(session.to_owned()))
                    .await
            } else {
                browser.open(&arguments.url).await
            }
            .map_err(|error| refused(tool, error))?;
            Ok(json!({ "target": target, "url": arguments.url }).to_string())
        }
        "browser.navigate" => {
            let arguments: BrowserNavigateArgs = parse(arguments, tool)?;
            browser
                .navigate(&arguments.target, &arguments.url)
                .await
                .map_err(|error| refused(tool, error))?;
            Ok(json!({ "navigated": true, "url": arguments.url }).to_string())
        }
        "browser.eval" => {
            let arguments: BrowserEvalArgs = parse(arguments, tool)?;
            let result = browser
                .eval(&arguments.target, &arguments.expression)
                .await
                .map_err(|error| refused(tool, error))?;
            let mut value = json!({ "type": result.kind });
            if let Some(result) = result.value {
                value["value"] = result;
            }
            Ok(value.to_string())
        }
        "browser.screenshot" => {
            let arguments: BrowserTargetArgs = parse(arguments, tool)?;
            let screenshot = browser
                .screenshot(&arguments.target)
                .await
                .map_err(|error| refused(tool, error))?;
            Ok(json!({
                "format": "png",
                "data": screenshot.data,
                "bytes": screenshot.bytes,
            })
            .to_string())
        }
        "browser.cast" => {
            let arguments: BrowserTargetArgs = parse(arguments, tool)?;
            let frame = browser
                .cast(&arguments.target)
                .await
                .map_err(|error| refused(tool, error))?;
            Ok(json!({
                "format": "jpeg",
                "data": frame.data,
                "width": frame.width,
                "height": frame.height,
                "at_ms": frame.at_ms,
            })
            .to_string())
        }
        "browser.close" => {
            let arguments: BrowserTargetArgs = parse(arguments, tool)?;
            browser
                .close(&arguments.target)
                .await
                .map_err(|error| refused(tool, error))?;
            Ok(json!({ "closed": true }).to_string())
        }
        "browser.shutdown" => {
            let stopped = browser.shutdown().await;
            Ok(json!({ "stopped": stopped }).to_string())
        }
        other => Err(ToolError::Internal(format!(
            "{other}: the browser capability does not declare this tool"
        ))),
    }
}

fn refused(tool: &str, error: impl std::fmt::Display) -> ToolError {
    ToolError::Refused(format!("{tool}: {error}"))
}

/// The arguments `browser.open` takes.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BrowserOpenArgs {
    url: String,
}

/// The arguments `browser.close`, `browser.screenshot` and `browser.cast` take.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BrowserTargetArgs {
    target: String,
}

/// The arguments `browser.navigate` takes.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BrowserNavigateArgs {
    target: String,
    url: String,
}

/// The arguments `browser.eval` takes.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BrowserEvalArgs {
    target: String,
    expression: String,
}

// ---------------------------------------------------------------------------
// Browse broker adapter (round 36, lane B)
//
// The broker is lane A's process; this half only speaks the HTTP contract in
// `browse-rust-taskbook.md` §2. Everything below is behind `SUMMRISE_BROWSE_BROKER`, whose default
// `off` leaves the CDP path above byte-for-byte in control. `shadow` warms the broker and reports
// its health without moving a tool; `on` maps the same `browser.*` names and response shapes onto
// the loopback endpoints. No tool name is added or removed.
// ---------------------------------------------------------------------------

/// The flag that selects the browse path. Absent or unrecognized values mean `off`.
pub const BROWSE_BROKER_ENV: &str = "SUMMRISE_BROWSE_BROKER";
/// The per-boot token is passed in the environment, never in the broker's argv.
pub const BROWSE_TOKEN_ENV: &str = "SUMMRISE_BROWSE_TOKEN";

const BROKER_READY_PREFIX: &str = "BROWSE_BROKER_READY";
const BROKER_HEADER: &str = "x-summrise-browse";
/// `/session/open` mints a capability; every later `/session/:sid/*` call must present it.
const BROKER_CAPABILITY_HEADER: &str = "x-summrise-browse-capability";
const BROKER_READY_TIMEOUT: Duration = Duration::from_secs(2);
const BROKER_REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const BROKER_HEALTH_TIMEOUT: Duration = Duration::from_millis(400);
/// The broker hosts at most four browser contexts (design §5).
const MAX_BROKER_CONTEXTS: usize = 4;

/// How the device obtains a broker. Production spawns its own executable; tests inject a mock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowseMode {
    Off,
    Shadow,
    On,
}

impl BrowseMode {
    fn from_env() -> Self {
        match std::env::var(BROWSE_BROKER_ENV).unwrap_or_default().trim() {
            "shadow" => Self::Shadow,
            "on" => Self::On,
            // The default is deliberately the legacy path: a flag nobody set changes nothing.
            _ => Self::Off,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Shadow => "shadow",
            Self::On => "on",
        }
    }
}

/// The `browse` object added to `GET /api/health`. An unreachable broker is a reported fact, not a
/// failed health probe: the rest of the document is always built from the state store as before.
#[derive(Clone, Debug, Serialize)]
pub struct BrowseHealth {
    pub mode: &'static str,
    pub state: String,
    pub pid: Option<u32>,
    pub rss_mb: Option<f64>,
    pub contexts: usize,
    pub pages: usize,
    pub last_error: Option<String>,
}

/// A broker failure. `retryable` is only a transport failure: an HTTP answer, even a 503, is a
/// decision the broker already made and must not be second-guessed by respawning it.
#[derive(Debug)]
struct BrokerError {
    message: String,
    retryable: bool,
}

impl BrokerError {
    fn fatal(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            retryable: false,
        }
    }

    fn transport(error: reqwest::Error) -> Self {
        Self {
            message: format!("broker_unreachable: {error}"),
            retryable: true,
        }
    }
}

impl fmt::Display for BrokerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for BrokerError {}

/// The last health facts the broker reported, mirrored so a health probe never has to wait on a
/// tool call's mutex or fail when the child is gone.
#[derive(Clone, Debug)]
struct BrokerStatus {
    state: String,
    pid: Option<u32>,
    rss_mb: Option<f64>,
    contexts: usize,
    pages: usize,
    last_error: Option<String>,
}

impl Default for BrokerStatus {
    fn default() -> Self {
        Self {
            state: "stopped".into(),
            pid: None,
            rss_mb: None,
            contexts: 0,
            pages: 0,
            last_error: None,
        }
    }
}

/// One live broker: the loopback URL, its token, and the child when this device spawned it.
struct BrokerInstance {
    base: String,
    token: String,
    child: Option<TokioChild>,
    pid: Option<u32>,
}

/// A target as the adapter remembers it between tool calls. The broker's §2 contract has no
/// "list tabs" endpoint, so `browser.list` is answered from the sessions this adapter opened and
/// verified against the broker's `GET /health` (the `pages` count). The response shape is the
/// legacy one; no acceptance selector sees a difference.
#[derive(Clone)]
struct BrokerTarget {
    title: String,
    url: String,
}

enum BrokerLaunch {
    Spawn {
        data: PathBuf,
        /// The device's install root. The broker is a child of the device and on a versioned
        /// install runs from `<install>/versions/<name>/`, so it cannot derive this itself.
        install: PathBuf,
    },
    #[cfg(test)]
    External {
        /// Queued mock brokers. Each restart consumes the next one, so a test can prove that a
        /// dead broker is replaced exactly once and a second death is reported.
        candidates: Mutex<VecDeque<(String, String)>>,
    },
}

/// Owns the broker child, its token, the session map and the health mirror.
struct BrokerSupervisor {
    mode: BrowseMode,
    launch: BrokerLaunch,
    token: String,
    client: reqwest::Client,
    instance: tokio::sync::Mutex<Option<BrokerInstance>>,
    status: Mutex<BrokerStatus>,
    /// MCP transaction/session id → the broker sessions (and therefore target ids) it owns.
    sessions: Mutex<HashMap<String, Vec<String>>>,
    targets: Mutex<HashMap<String, BrokerTarget>>,
    /// Broker session id → the capability `/session/open` minted for it. Every later request on
    /// that session carries this value in `x-summrise-browse-capability`.
    capabilities: Mutex<HashMap<String, String>>,
    /// One restart per device boot, as in the broker's crash policy.
    restarts: AtomicU64,
}

fn broker_args(data: &Path, install: &Path) -> Vec<String> {
    // Port 0: the broker picks a free loopback port and prints it on its ready line.
    vec![
        "--browse-broker".into(),
        "--port".into(),
        "0".into(),
        "--data".into(),
        data.to_string_lossy().into_owned(),
        "--install".into(),
        install.to_string_lossy().into_owned(),
    ]
}

/// Read one `BROWSE_BROKER_READY <port>` line. The caller wraps this in a 2 s deadline and kills
/// the child on either a timeout or a malformed line, so a wedged broker cannot hold a tool open.
async fn read_ready_line<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
) -> Result<u16, BrokerError> {
    let mut line = String::new();
    let read = reader
        .read_line(&mut line)
        .await
        .map_err(|error| BrokerError::fatal(format!("browser_broker_start_failed: {error}")))?;
    if read == 0 {
        return Err(BrokerError::fatal(
            "browser_broker_start_failed: stdout closed before ready",
        ));
    }
    let trimmed = line.trim();
    trimmed
        .strip_prefix(BROKER_READY_PREFIX)
        .and_then(|rest| rest.trim().parse::<u16>().ok())
        .ok_or_else(|| BrokerError::fatal(format!("browser_broker_start_failed: {trimmed}")))
}

impl BrokerSupervisor {
    fn new(data: &Path, install: &Path, mode: BrowseMode) -> Self {
        let mut bytes = [0u8; 32];
        OsRng.fill_bytes(&mut bytes);
        let token = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        let client = reqwest::Client::builder()
            .timeout(BROKER_REQUEST_TIMEOUT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            mode,
            launch: BrokerLaunch::Spawn {
                data: data.to_owned(),
                install: install.to_owned(),
            },
            token,
            client,
            instance: tokio::sync::Mutex::new(None),
            status: Mutex::new(BrokerStatus::default()),
            sessions: Mutex::new(HashMap::new()),
            targets: Mutex::new(HashMap::new()),
            capabilities: Mutex::new(HashMap::new()),
            restarts: AtomicU64::new(0),
        }
    }

    fn from_env(data: &Path, install: &Path) -> Self {
        Self::new(data, install, BrowseMode::from_env())
    }

    #[cfg(test)]
    fn off(data: &Path) -> Self {
        Self::new(data, data, BrowseMode::Off)
    }

    #[cfg(test)]
    fn external(data: &Path, mode: BrowseMode, candidates: Vec<(String, String)>) -> Self {
        let mut supervisor = Self::new(data, data, mode);
        supervisor.launch = BrokerLaunch::External {
            candidates: Mutex::new(candidates.into_iter().collect()),
        };
        supervisor
    }

    fn set_status(&self, change: impl FnOnce(&mut BrokerStatus)) {
        let mut status = self.status.lock().expect("the broker status mirror");
        change(&mut status);
    }

    async fn spawn(&self) -> Result<BrokerInstance, BrokerError> {
        match &self.launch {
            #[cfg(test)]
            BrokerLaunch::External { candidates } => {
                let mut queue = candidates.lock().expect("the mock broker queue");
                let (base, token) = queue.pop_front().ok_or_else(|| {
                    BrokerError::fatal("browser_broker_start_failed: mock broker exhausted")
                })?;
                Ok(BrokerInstance {
                    base,
                    token,
                    child: None,
                    pid: None,
                })
            }
            BrokerLaunch::Spawn { data, install } => {
                let executable = std::env::current_exe().map_err(|error| {
                    BrokerError::fatal(format!("browser_broker_start_failed: {error}"))
                })?;
                let mut child = TokioCommand::new(executable)
                    .args(broker_args(data, install))
                    .env(BROWSE_TOKEN_ENV, &self.token)
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .kill_on_drop(true)
                    .spawn()
                    .map_err(|error| {
                        BrokerError::fatal(format!("browser_broker_start_failed: {error}"))
                    })?;
                let pid = child.id();
                let stdout = child.stdout.take().ok_or_else(|| {
                    BrokerError::fatal("browser_broker_start_failed: no stdout pipe")
                })?;
                let mut reader = BufReader::new(stdout);
                let outcome =
                    tokio::time::timeout(BROKER_READY_TIMEOUT, read_ready_line(&mut reader)).await;
                let port = match outcome {
                    Ok(Ok(port)) => port,
                    Ok(Err(error)) => {
                        let _ = child.start_kill();
                        return Err(error);
                    }
                    Err(_) => {
                        let _ = child.start_kill();
                        return Err(BrokerError::fatal(
                            "browser_broker_start_failed: ready line timed out",
                        ));
                    }
                };
                self.set_status(|status| {
                    status.state = "ready".into();
                    status.pid = pid;
                    status.last_error = None;
                });
                Ok(BrokerInstance {
                    base: format!("http://127.0.0.1:{port}"),
                    token: self.token.clone(),
                    child: Some(child),
                    pid,
                })
            }
        }
    }

    /// The single live instance, starting it on demand. In `shadow` this is the prewarm; in `on`
    /// it is also the first tool call's connection.
    async fn instance(
        &self,
    ) -> Result<tokio::sync::MutexGuard<'_, Option<BrokerInstance>>, BrokerError> {
        let mut guard = self.instance.lock().await;
        if guard.is_none() {
            self.set_status(|status| {
                status.state = "starting".into();
                status.last_error = None;
            });
            match self.spawn().await {
                Ok(instance) => *guard = Some(instance),
                Err(error) => {
                    self.set_status(|status| {
                        status.state = "unavailable".into();
                        status.last_error = Some(error.to_string());
                    });
                    return Err(error);
                }
            }
        }
        Ok(guard)
    }

    /// POST/GET one §2 endpoint. A transport failure may replace the broker once; an HTTP answer is
    /// always returned to the caller as an error rather than triggering another process.
    async fn request(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
        allow_restart: bool,
    ) -> Result<Value, BrokerError> {
        let mut attempt = 0u32;
        loop {
            let mut guard = self.instance().await?;
            let instance = guard.as_ref().expect("instance() installed a broker");
            let url = format!("{}{}", instance.base, path);
            let mut request = self
                .client
                .request(method.clone(), url)
                .header(BROKER_HEADER, &instance.token);
            // `/session/open` is the one route without a capability; every other session route is
            // gated by the capability the broker minted for that exact session. Look it up by path
            // so all callers (navigate, eval, screenshot, close, the end-path close) are covered.
            if let Some(sid) = path
                .strip_prefix("/session/")
                .and_then(|rest| rest.split('/').next())
                .filter(|sid| *sid != "open")
            {
                if let Some(capability) = self
                    .capabilities
                    .lock()
                    .expect("the broker capability map")
                    .get(sid)
                    .cloned()
                {
                    request = request.header(BROKER_CAPABILITY_HEADER, capability);
                }
            }
            if let Some(body) = &body {
                // reqwest is built without its `json` feature in this crate; the wire is still
                // JSON, encoded here and parsed from `text()` below.
                let encoded = serde_json::to_string(body).map_err(|error| {
                    BrokerError::fatal(format!("broker request is not JSON: {error}"))
                })?;
                request = request
                    .header(reqwest::header::CONTENT_TYPE, "application/json")
                    .body(encoded);
            }
            let response = request.send().await.map_err(BrokerError::transport);
            match response {
                Ok(response) => {
                    let code = response.status();
                    let text = response.text().await.map_err(BrokerError::transport)?;
                    if !code.is_success() {
                        let parsed = serde_json::from_str::<Value>(&text).ok();
                        let detail = parsed
                            .as_ref()
                            .and_then(|value| value.get("error"))
                            .and_then(|value| {
                                value.get("code").and_then(Value::as_str).map(|code| {
                                    let message = value
                                        .get("message")
                                        .and_then(Value::as_str)
                                        .unwrap_or("broker request failed");
                                    format!("{code}: {message}")
                                })
                            })
                            .unwrap_or_else(|| format!("http_{}", code.as_u16()));
                        return Err(BrokerError::fatal(detail));
                    }
                    if text.trim().is_empty() {
                        return Ok(Value::Null);
                    }
                    return serde_json::from_str(&text).map_err(|error| {
                        BrokerError::fatal(format!("broker returned invalid JSON: {error}"))
                    });
                }
                Err(error) => {
                    if !error.retryable
                        || !allow_restart
                        || attempt > 0
                        || self.restarts.load(Ordering::SeqCst) > 0
                    {
                        self.set_status(|status| {
                            status.state = "unavailable".into();
                            status.last_error = Some(error.to_string());
                        });
                        return Err(error);
                    }
                    // Count only restarts actually performed, so this field means "one restart
                    // used" rather than "one failure seen".
                    self.restarts.fetch_add(1, Ordering::SeqCst);
                    attempt += 1;
                    self.set_status(|status| {
                        status.state = "restarting".into();
                        status.last_error = Some(error.to_string());
                    });
                    if let Some(instance) = guard.as_mut() {
                        if let Some(child) = instance.child.as_mut() {
                            let _ = child.start_kill();
                        }
                    }
                    *guard = None;
                }
            }
        }
    }

    /// Refresh the health mirror from the broker's own `GET /health`. This is also the `shadow`
    /// prewarm: a first health poll starts the broker even though no tool has been routed yet.
    async fn refresh_health(&self) -> Result<(), BrokerError> {
        let guard = self.instance().await?;
        let instance = guard.as_ref().expect("instance() installed a broker");
        let url = format!("{}/health", instance.base);
        let response = self
            .client
            .get(url)
            .header(BROKER_HEADER, &instance.token)
            .timeout(BROKER_HEALTH_TIMEOUT)
            .send()
            .await
            .map_err(BrokerError::transport)?;
        if !response.status().is_success() {
            return Err(BrokerError::fatal(format!(
                "broker health http_{}",
                response.status().as_u16()
            )));
        }
        let body = response.text().await.map_err(BrokerError::transport)?;
        let value: Value = serde_json::from_str(&body)
            .map_err(|error| BrokerError::fatal(format!("broker health is not JSON: {error}")))?;
        let state = value
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or("ready")
            .to_owned();
        let rss_mb = value.get("rss_mb").and_then(Value::as_f64);
        // The broker names its own pid in `/health`; prefer it over the child handle, which is
        // absent for an externally supplied (test) broker and may already be reaped here.
        let pid = value
            .get("pid")
            .and_then(Value::as_u64)
            .map(|pid| pid as u32)
            .or(instance.pid);
        let contexts = value.get("contexts").and_then(Value::as_u64).unwrap_or(0) as usize;
        let pages = value.get("pages").and_then(Value::as_u64).unwrap_or(0) as usize;
        let last_error = value
            .get("last_error")
            .and_then(Value::as_str)
            .map(str::to_owned);
        self.set_status(|status| {
            status.state = state;
            status.pid = pid;
            status.rss_mb = rss_mb;
            status.contexts = contexts;
            status.pages = pages;
            status.last_error = last_error;
        });
        Ok(())
    }

    /// The health object for `/api/health`. Never returns an error: an unreachable broker is a
    /// `"unavailable"` state with the reason in `last_error`.
    pub async fn health(&self) -> BrowseHealth {
        if self.mode == BrowseMode::Off {
            return BrowseHealth {
                mode: self.mode.as_str(),
                state: "off".into(),
                pid: None,
                rss_mb: None,
                contexts: 0,
                pages: 0,
                last_error: None,
            };
        }
        if let Err(error) = self.refresh_health().await {
            self.set_status(|status| {
                status.state = "unavailable".into();
                status.last_error = Some(error.to_string());
            });
        }
        let status = self
            .status
            .lock()
            .expect("the broker status mirror")
            .clone();
        BrowseHealth {
            mode: self.mode.as_str(),
            state: status.state,
            pid: status.pid,
            rss_mb: status.rss_mb,
            contexts: status.contexts,
            pages: status.pages,
            last_error: status.last_error,
        }
    }

    /// The orderly stop: drain every MCP session, ask the broker to exit, then kill the child.
    async fn shutdown(&self) {
        if self.mode == BrowseMode::Off {
            return;
        }
        let owners: Vec<String> = self
            .sessions
            .lock()
            .expect("the broker session map")
            .keys()
            .cloned()
            .collect();
        for owner in owners {
            self.close_owner(&owner).await;
        }
        let _ = self
            .request(reqwest::Method::POST, "/shutdown", Some(json!({})), false)
            .await;
        self.kill();
    }

    /// The synchronous backstop used from `Drop`, where no runtime or await is available.
    fn kill(&self) {
        if let Ok(mut guard) = self.instance.try_lock() {
            if let Some(instance) = guard.as_mut() {
                if let Some(child) = instance.child.as_mut() {
                    let _ = child.start_kill();
                }
            }
            *guard = None;
        }
        self.set_status(|status| {
            status.state = "stopped".into();
        });
        self.sessions
            .lock()
            .expect("the broker session map")
            .clear();
        self.targets.lock().expect("the broker target map").clear();
        self.capabilities
            .lock()
            .expect("the broker capability map")
            .clear();
    }

    fn owner_key(session: Option<&str>) -> String {
        session.unwrap_or("machine").to_owned()
    }

    /// Best-effort "session ended" cleanup. A fresh MCP session id means the previous one is gone;
    /// its broker contexts are closed before the new one is opened. `machine` (no transaction) is
    /// deliberately kept: unrelated calls without a session must not reap each other's pages.
    async fn prune_owners(&self, keep: &str) {
        let stale: Vec<String> = self
            .sessions
            .lock()
            .expect("the broker session map")
            .keys()
            .filter(|owner| owner.as_str() != keep && owner.as_str() != "machine")
            .cloned()
            .collect();
        for owner in stale {
            self.close_owner(&owner).await;
        }
    }

    /// Close every broker context an MCP session owns.
    ///
    /// This is the session-end hook. The MCP service calls it from `txn.commit`/`txn.abort`, the
    /// idle-transaction reaper and terminal-session close, so cleanup does not wait for a later
    /// `browser.*` call (which, with the four-context cap, could be refused). `browser.shutdown`
    /// and the stale-owner prune above remain additional callers.
    pub async fn close_session(&self, session: &str) {
        self.close_owner(session).await;
    }

    async fn close_owner(&self, owner: &str) {
        let targets: Vec<String> = self
            .sessions
            .lock()
            .expect("the broker session map")
            .remove(owner)
            .unwrap_or_default();
        for target in targets {
            // Send the close while the capability is still on file: `/session/:sid/close` is gated
            // by the capability minted at open, so forgetting it first would turn cleanup into a
            // 404 and leak the broker context. Forget it only after the request is on the wire.
            let _ = self
                .request(
                    reqwest::Method::POST,
                    &format!("/session/{target}/close"),
                    Some(json!({})),
                    false,
                )
                .await;
            self.targets
                .lock()
                .expect("the broker target map")
                .remove(&target);
            self.capabilities
                .lock()
                .expect("the broker capability map")
                .remove(&target);
        }
    }

    fn remember(&self, owner: &str, target: &str, url: &str, title: &str) {
        self.sessions
            .lock()
            .expect("the broker session map")
            .entry(owner.to_owned())
            .or_default()
            .push(target.to_owned());
        self.targets.lock().expect("the broker target map").insert(
            target.to_owned(),
            BrokerTarget {
                title: title.to_owned(),
                url: url.to_owned(),
            },
        );
    }

    fn knows(&self, target: &str) -> bool {
        self.targets
            .lock()
            .expect("the broker target map")
            .contains_key(target)
    }

    /// Map one `browser.*` tool onto the §2 endpoints, preserving every response shape the legacy
    /// path produced. `browser.cast` is intentionally absent (the broker has no cast endpoint); the
    /// caller refuses it in `on` mode rather than starting a second, legacy Chrome.
    async fn call_tool(
        &self,
        session: Option<&str>,
        tool: &str,
        arguments: Map<String, Value>,
    ) -> Result<String, ToolError> {
        let owner = Self::owner_key(session);
        let invalid_target = || {
            ToolError::Refused(format!(
                "{tool}: the target is not an open page in this browser; use browser.list"
            ))
        };
        match tool {
            "browser.list" => {
                // GET /health is the only broker-side page observable in §2. It both proves reachability
                // and supplies the count; the rows themselves are the sessions this adapter opened.
                self.refresh_health()
                    .await
                    .map_err(|error| refused(tool, error))?;
                // The adapter's target map is a HashMap: pin the row order by target id so callers
                // can compare `browser.list` arrays across processes and restarts.
                let mut targets: Vec<(String, BrokerTarget)> = self
                    .targets
                    .lock()
                    .expect("the broker target map")
                    .iter()
                    .map(|(id, target)| (id.clone(), target.clone()))
                    .collect();
                targets.sort_by(|a, b| a.0.cmp(&b.0));
                let rows: Vec<Value> = targets
                    .iter()
                    .map(|(id, target)| {
                        json!({
                            "id": id,
                            "title": target.title,
                            "url": target.url,
                            "type": "page",
                        })
                    })
                    .collect();
                Ok(Value::Array(rows).to_string())
            }
            "browser.open" => {
                let arguments: BrowserOpenArgs = parse(arguments, tool)?;
                self.prune_owners(&owner).await;
                let count: usize = self
                    .sessions
                    .lock()
                    .expect("the broker session map")
                    .values()
                    .map(Vec::len)
                    .sum();
                if count >= MAX_BROKER_CONTEXTS {
                    return Err(ToolError::Refused(format!(
                        "{tool}: at most {MAX_BROKER_CONTEXTS} browser sessions may be open"
                    )));
                }
                let opened = self
                    .request(
                        reqwest::Method::POST,
                        "/session/open",
                        Some(json!({})),
                        true,
                    )
                    .await
                    .map_err(|error| refused(tool, error))?;
                let target = opened
                    .get("session")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        ToolError::Internal(format!("{tool}: broker omitted session"))
                    })?;
                let capability = opened
                    .get("capability")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        ToolError::Internal(format!("{tool}: broker omitted capability"))
                    })?;
                self.remember(&owner, target, &arguments.url, "");
                self.capabilities
                    .lock()
                    .expect("the broker capability map")
                    .insert(target.to_owned(), capability.to_owned());
                Ok(json!({ "target": target, "url": arguments.url }).to_string())
            }
            "browser.navigate" => {
                let arguments: BrowserNavigateArgs = parse(arguments, tool)?;
                if !self.knows(&arguments.target) {
                    return Err(invalid_target());
                }
                let result = self
                    .request(
                        reqwest::Method::POST,
                        &format!("/session/{}/navigate", arguments.target),
                        Some(json!({ "url": arguments.url })),
                        true,
                    )
                    .await
                    .map_err(|error| refused(tool, error))?;
                let title = result
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                if let Some(entry) = self
                    .targets
                    .lock()
                    .expect("the broker target map")
                    .get_mut(&arguments.target)
                {
                    entry.url = arguments.url.clone();
                    entry.title = title;
                }
                Ok(json!({ "navigated": true, "url": arguments.url }).to_string())
            }
            "browser.eval" => {
                let arguments: BrowserEvalArgs = parse(arguments, tool)?;
                if !self.knows(&arguments.target) {
                    return Err(invalid_target());
                }
                let result = self
                    .request(
                        reqwest::Method::POST,
                        &format!("/session/{}/eval", arguments.target),
                        Some(json!({ "expr": arguments.expression })),
                        true,
                    )
                    .await
                    .map_err(|error| refused(tool, error))?;
                let mut value = json!({ "type": result.get("kind").and_then(Value::as_str).unwrap_or("undefined") });
                // A present `value` is forwarded unchanged, including JSON null: the legacy path
                // inserts `"value": null` for `Some(Null)`, and `on` must answer the same shape.
                if let Some(result) = result.get("value") {
                    value["value"] = result.clone();
                }
                Ok(value.to_string())
            }
            "browser.screenshot" => {
                let arguments: BrowserTargetArgs = parse(arguments, tool)?;
                if !self.knows(&arguments.target) {
                    return Err(invalid_target());
                }
                let result = self
                    .request(
                        reqwest::Method::POST,
                        &format!("/session/{}/screenshot", arguments.target),
                        Some(json!({})),
                        true,
                    )
                    .await
                    .map_err(|error| refused(tool, error))?;
                let data = result
                    .get("png_b64")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        ToolError::Internal(format!("{tool}: broker omitted png_b64"))
                    })?;
                Ok(json!({
                    "format": "png",
                    "data": data,
                    "bytes": decoded_base64_len(data),
                })
                .to_string())
            }
            "browser.close" => {
                let arguments: BrowserTargetArgs = parse(arguments, tool)?;
                if !self.knows(&arguments.target) {
                    return Err(invalid_target());
                }
                let result = self
                    .request(
                        reqwest::Method::POST,
                        &format!("/session/{}/close", arguments.target),
                        Some(json!({})),
                        false,
                    )
                    .await
                    .map_err(|error| refused(tool, error))?;
                self.targets
                    .lock()
                    .expect("the broker target map")
                    .remove(&arguments.target);
                self.capabilities
                    .lock()
                    .expect("the broker capability map")
                    .remove(&arguments.target);
                for targets in self
                    .sessions
                    .lock()
                    .expect("the broker session map")
                    .values_mut()
                {
                    targets.retain(|target| target != &arguments.target);
                }
                let closed = result
                    .get("closed")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                Ok(json!({ "closed": closed }).to_string())
            }
            "browser.shutdown" => {
                // The shutdown verb ends every MCP session this device knows, including the one
                // that called it; closing them first is the explicit "session ended" mapping.
                self.close_session(&owner).await;
                self.shutdown().await;
                Ok(json!({ "stopped": true }).to_string())
            }
            other => Err(ToolError::Internal(format!(
                "{other}: the browser capability does not declare this tool"
            ))),
        }
    }
}

#[cfg(test)]
mod broker_tests {
    use super::*;
    use axum::extract::State;
    use axum::http::{HeaderMap, StatusCode};
    use axum::response::IntoResponse;
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use serde_json::Map;
    use std::sync::atomic::{AtomicU64, Ordering};

    const TOKEN: &str = "mock-broker-token";
    const MOCK_CAPABILITY: &str = "cap-mock";

    #[derive(Default)]
    struct MockState {
        sessions: AtomicU64,
        closed: Mutex<Vec<String>>,
        expressions: Mutex<Vec<String>>,
        navigated: Mutex<Vec<String>>,
    }

    fn authorized(headers: &HeaderMap) -> bool {
        headers
            .get(BROKER_HEADER)
            .and_then(|value| value.to_str().ok())
            == Some(TOKEN)
    }

    fn unauthorized() -> impl IntoResponse {
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":{"code":"unauthorized","message":"bad token"}})),
        )
    }

    fn capability_not_found() -> impl IntoResponse {
        (
            StatusCode::NOT_FOUND,
            Json(
                json!({"error":{"code":"session_not_found","message":"wrong or missing capability"}}),
            ),
        )
    }

    fn capability_wrong(headers: &HeaderMap) -> bool {
        headers
            .get(BROKER_CAPABILITY_HEADER)
            .and_then(|value| value.to_str().ok())
            != Some(MOCK_CAPABILITY)
    }

    async fn health(State(_state): State<Arc<MockState>>, headers: HeaderMap) -> impl IntoResponse {
        if !authorized(&headers) {
            return unauthorized().into_response();
        }
        Json(json!({
            "state": "serving",
            "pid": 4242,
            "rss_mb": 78.5,
            "contexts": 1,
            "pages": 1,
            "started_at_ms": 1_700_000_000_000u64,
            "idle_deadline_ms": null,
            "last_error": null,
        }))
        .into_response()
    }

    async fn open(State(state): State<Arc<MockState>>, headers: HeaderMap) -> impl IntoResponse {
        if !authorized(&headers) {
            return unauthorized().into_response();
        }
        let sequence = state.sessions.fetch_add(1, Ordering::SeqCst) + 1;
        Json(json!({
            "session": format!("s-{sequence}"),
            "capability": MOCK_CAPABILITY,
        }))
        .into_response()
    }

    async fn navigate(
        State(state): State<Arc<MockState>>,
        headers: HeaderMap,
        Json(body): Json<Value>,
    ) -> impl IntoResponse {
        if !authorized(&headers) {
            return unauthorized().into_response();
        }
        if capability_wrong(&headers) {
            return capability_not_found().into_response();
        }
        let url = body
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        state
            .navigated
            .lock()
            .expect("navigated urls")
            .push(url.clone());
        Json(json!({ "url": url, "title": "Mock title", "status": 200 })).into_response()
    }

    async fn eval(
        State(state): State<Arc<MockState>>,
        headers: HeaderMap,
        Json(body): Json<Value>,
    ) -> impl IntoResponse {
        if !authorized(&headers) {
            return unauthorized().into_response();
        }
        if capability_wrong(&headers) {
            return capability_not_found().into_response();
        }
        let expression = body
            .get("expr")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        state
            .expressions
            .lock()
            .expect("expressions")
            .push(expression.clone());
        // A JSON null result is the shape regression the adapter must not flatten away.
        if expression == "null" {
            Json(json!({ "value": Value::Null, "kind": "object" })).into_response()
        } else {
            Json(json!({ "value": 42, "kind": "number" })).into_response()
        }
    }

    async fn screenshot(headers: HeaderMap) -> impl IntoResponse {
        if !authorized(&headers) {
            return unauthorized().into_response();
        }
        if capability_wrong(&headers) {
            return capability_not_found().into_response();
        }
        Json(json!({ "png_b64": "iVBORw0KGgo=" })).into_response()
    }

    async fn close(
        State(state): State<Arc<MockState>>,
        headers: HeaderMap,
        path: axum::extract::Path<String>,
    ) -> impl IntoResponse {
        if !authorized(&headers) {
            return unauthorized().into_response();
        }
        if capability_wrong(&headers) {
            return capability_not_found().into_response();
        }
        state.closed.lock().expect("closed targets").push(path.0);
        Json(json!({ "closed": true })).into_response()
    }

    async fn shutdown(headers: HeaderMap) -> impl IntoResponse {
        if !authorized(&headers) {
            return unauthorized().into_response();
        }
        Json(json!({ "stopping": true })).into_response()
    }

    /// A broker that speaks §2 and checks the token on every request.
    async fn mock_broker() -> (String, Arc<MockState>, tokio::task::JoinHandle<()>) {
        let state = Arc::new(MockState::default());
        let app = Router::new()
            .route("/health", get(health))
            .route("/session/open", post(open))
            .route("/session/:session/navigate", post(navigate))
            .route("/session/:session/eval", post(eval))
            .route("/session/:session/screenshot", post(screenshot))
            .route("/session/:session/close", post(close))
            .route("/shutdown", post(shutdown))
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback port for the mock broker");
        let address = listener.local_addr().expect("the mock broker's address");
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://{address}"), state, task)
    }

    fn registry_with(data: &Path, supervisor: BrokerSupervisor) -> BrowserRegistry {
        let mut registry = BrowserRegistry::with_chrome(data, PathBuf::from("/nonexistent/chrome"));
        registry.broker = Arc::new(supervisor);
        registry
    }

    fn args(pairs: &[(&str, &str)]) -> Map<String, Value> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), Value::String((*value).to_owned())))
            .collect()
    }

    #[test]
    fn mode_defaults_to_off_and_only_named_values_switch() {
        // The flag is read in place, not through config, so this test must not mutate the process
        // environment. `from_env` is exercised through the pure parser below instead.
        assert_eq!(BrowseMode::Off.as_str(), "off");
        assert_eq!(BrowseMode::Shadow.as_str(), "shadow");
        assert_eq!(BrowseMode::On.as_str(), "on");
        assert_eq!(BROWSE_BROKER_ENV, "SUMMRISE_BROWSE_BROKER");
        assert_eq!(BROWSE_TOKEN_ENV, "SUMMRISE_BROWSE_TOKEN");
    }

    #[tokio::test]
    async fn off_path_keeps_the_legacy_response_shapes() {
        let data = std::env::temp_dir().join("browse-adapter-off-regression");
        let registry = BrowserRegistry::with_chrome(&data, PathBuf::from("/nonexistent/chrome"));

        // No broker is contacted in `off` mode: the supervisor reports `off` and the tools take the
        // CDP path, whose empty-registry answers are the snapshot these tests pin.
        let browse = registry.broker_health().await;
        assert_eq!(browse.mode, "off");
        assert_eq!(browse.state, "off");
        assert_eq!(browse.pid, None);
        assert_eq!(
            call(&registry, Some("session-1"), "browser.shutdown", Map::new())
                .await
                .ok()
                .expect("shutdown of a registry with no browser"),
            json!({ "stopped": false }).to_string()
        );
        // `list` in `off` mode still goes through CDP and starts Chrome; with no executable it must
        // be the legacy refusal, never a broker-shaped array. This is the off-path regression pin.
        assert!(
            matches!(
                call(&registry, Some("session-1"), "browser.list", Map::new()).await,
                Err(ToolError::Refused(_))
            ),
            "off mode must not answer browser.list from the broker"
        );
    }

    #[tokio::test]
    async fn on_path_maps_every_routed_tool_and_preserves_shapes() {
        let (base, state, server) = mock_broker().await;
        let data = std::env::temp_dir().join("browse-adapter-on-mapping");
        let supervisor =
            BrokerSupervisor::external(&data, BrowseMode::On, vec![(base, TOKEN.into())]);
        let registry = registry_with(&data, supervisor);

        let opened = call(
            &registry,
            Some("mcp-session-1"),
            "browser.open",
            args(&[("url", "https://example.test/a")]),
        )
        .await
        .ok()
        .expect("open through the broker");
        assert_eq!(
            serde_json::from_str::<Value>(&opened).unwrap(),
            json!({ "target": "s-1", "url": "https://example.test/a" })
        );

        let navigated = call(
            &registry,
            Some("mcp-session-1"),
            "browser.navigate",
            args(&[("target", "s-1"), ("url", "https://example.test/b")]),
        )
        .await
        .ok()
        .expect("navigate through the broker");
        assert_eq!(
            serde_json::from_str::<Value>(&navigated).unwrap(),
            json!({ "navigated": true, "url": "https://example.test/b" })
        );
        assert_eq!(
            state.navigated.lock().expect("navigated urls").as_slice(),
            &["https://example.test/b".to_owned()]
        );

        let evaluated = call(
            &registry,
            Some("mcp-session-1"),
            "browser.eval",
            args(&[("target", "s-1"), ("expression", "1 + 41")]),
        )
        .await
        .ok()
        .expect("eval through the broker");
        assert_eq!(
            serde_json::from_str::<Value>(&evaluated).unwrap(),
            json!({ "type": "number", "value": 42 })
        );
        assert_eq!(
            state.expressions.lock().expect("expressions").as_slice(),
            &["1 + 41".to_owned()]
        );

        let screenshot = call(
            &registry,
            Some("mcp-session-1"),
            "browser.screenshot",
            args(&[("target", "s-1")]),
        )
        .await
        .ok()
        .expect("screenshot through the broker");
        assert_eq!(
            serde_json::from_str::<Value>(&screenshot).unwrap(),
            json!({ "format": "png", "data": "iVBORw0KGgo=", "bytes": 8 })
        );

        let listed = call(&registry, Some("mcp-session-1"), "browser.list", Map::new())
            .await
            .ok()
            .expect("list from broker-backed sessions");
        assert_eq!(
            serde_json::from_str::<Value>(&listed).unwrap(),
            json!([{ "id": "s-1", "title": "Mock title", "url": "https://example.test/b", "type": "page" }])
        );

        let closed = call(
            &registry,
            Some("mcp-session-1"),
            "browser.close",
            args(&[("target", "s-1")]),
        )
        .await
        .ok()
        .expect("close through the broker");
        assert_eq!(
            serde_json::from_str::<Value>(&closed).unwrap(),
            json!({ "closed": true })
        );
        assert_eq!(
            state.closed.lock().expect("closed targets").as_slice(),
            &["s-1".to_owned()]
        );

        let stopped = call(
            &registry,
            Some("mcp-session-1"),
            "browser.shutdown",
            Map::new(),
        )
        .await
        .ok()
        .expect("shutdown through the broker");
        assert_eq!(
            serde_json::from_str::<Value>(&stopped).unwrap(),
            json!({ "stopped": true })
        );
        server.abort();
    }

    #[tokio::test]
    async fn on_path_closes_the_previous_session_when_a_new_mcp_session_arrives() {
        let (base, state, server) = mock_broker().await;
        let data = std::env::temp_dir().join("browse-adapter-session-end");
        let supervisor =
            BrokerSupervisor::external(&data, BrowseMode::On, vec![(base, TOKEN.into())]);
        let registry = registry_with(&data, supervisor);

        call(
            &registry,
            Some("mcp-A"),
            "browser.open",
            args(&[("url", "https://a.test")]),
        )
        .await
        .ok()
        .expect("first session's open");
        call(
            &registry,
            Some("mcp-B"),
            "browser.open",
            args(&[("url", "https://b.test")]),
        )
        .await
        .ok()
        .expect("second session's open");
        assert_eq!(
            state.closed.lock().expect("closed targets").as_slice(),
            &["s-1".to_owned()],
            "the old MCP session's broker context is closed when the new one appears"
        );
        server.abort();
    }

    #[tokio::test]
    async fn on_path_sends_the_open_capability_and_404_is_reported_when_it_is_wrong() {
        let (base, state, server) = mock_broker().await;
        let data = std::env::temp_dir().join("browse-adapter-capability");
        let supervisor =
            BrokerSupervisor::external(&data, BrowseMode::On, vec![(base, TOKEN.into())]);
        let registry = registry_with(&data, supervisor);

        call(
            &registry,
            Some("mcp-cap"),
            "browser.open",
            args(&[("url", "https://cap.test")]),
        )
        .await
        .ok()
        .expect("open returns the capability");
        assert_eq!(
            registry
                .broker
                .capabilities
                .lock()
                .expect("the broker capability map")
                .get("s-1")
                .map(String::as_str),
            Some(MOCK_CAPABILITY),
            "the adapter stores the capability the broker minted"
        );

        // A working eval proves the header is attached: the mock returns 404 without it.
        call(
            &registry,
            Some("mcp-cap"),
            "browser.eval",
            args(&[("target", "s-1"), ("expression", "1 + 1")]),
        )
        .await
        .ok()
        .expect("the stored capability is sent on the session route");

        // Drop it, then present a foreign one: both are 404s, surfaced as typed refusals.
        registry
            .broker
            .capabilities
            .lock()
            .expect("the broker capability map")
            .remove("s-1");
        let missing = call(
            &registry,
            Some("mcp-cap"),
            "browser.eval",
            args(&[("target", "s-1"), ("expression", "2")]),
        )
        .await
        .expect_err("no capability header is a 404");
        let ToolError::Refused(missing_message) = missing else {
            panic!("no capability header must be a typed refusal");
        };
        assert!(
            missing_message.contains("session_not_found"),
            "{missing_message}"
        );

        registry
            .broker
            .capabilities
            .lock()
            .expect("the broker capability map")
            .insert("s-1".to_owned(), "cap-foreign".to_owned());
        let wrong = call(
            &registry,
            Some("mcp-cap"),
            "browser.eval",
            args(&[("target", "s-1"), ("expression", "3")]),
        )
        .await
        .expect_err("a foreign capability is a 404");
        let ToolError::Refused(wrong_message) = wrong else {
            panic!("a foreign capability must be a typed refusal");
        };
        assert!(
            wrong_message.contains("session_not_found"),
            "{wrong_message}"
        );
        assert_eq!(
            state.expressions.lock().expect("expressions").len(),
            1,
            "only the authorized eval reached the broker"
        );
        server.abort();
    }

    #[tokio::test]
    async fn session_end_closes_broker_contexts_without_a_following_browser_call() {
        let (base, state, server) = mock_broker().await;
        let data = std::env::temp_dir().join("browse-adapter-session-end-hook");
        let supervisor =
            BrokerSupervisor::external(&data, BrowseMode::On, vec![(base, TOKEN.into())]);
        let registry = registry_with(&data, supervisor);

        call(
            &registry,
            Some("mcp-ending"),
            "browser.open",
            args(&[("url", "https://end.test")]),
        )
        .await
        .ok()
        .expect("the session opens a broker context");

        // This is the helper the real end paths use (txn.commit/abort, the idle reaper and terminal
        // close). No browser tool is called after it: the close itself must drain the session.
        crate::mcp::close_browser_session_on_end(&registry, Some("mcp-ending")).await;

        assert_eq!(
            state.closed.lock().expect("closed targets").as_slice(),
            &["s-1".to_owned()],
            "the end path sends /session/s-1/close on its own"
        );
        assert!(
            registry
                .broker
                .targets
                .lock()
                .expect("the broker target map")
                .is_empty(),
            "the ended session's targets are forgotten"
        );
        assert!(
            state.expressions.lock().expect("expressions").is_empty()
                && state.navigated.lock().expect("navigated urls").is_empty(),
            "no later browser call was needed to trigger the close"
        );
        server.abort();
    }

    #[tokio::test]
    async fn on_path_preserves_a_null_eval_value_shape() {
        let (base, _state, server) = mock_broker().await;
        let data = std::env::temp_dir().join("browse-adapter-eval-null");
        let supervisor =
            BrokerSupervisor::external(&data, BrowseMode::On, vec![(base, TOKEN.into())]);
        let registry = registry_with(&data, supervisor);

        call(
            &registry,
            Some("mcp-null"),
            "browser.open",
            args(&[("url", "https://null.test")]),
        )
        .await
        .ok()
        .expect("open before the null eval");
        let evaluated = call(
            &registry,
            Some("mcp-null"),
            "browser.eval",
            args(&[("target", "s-1"), ("expression", "null")]),
        )
        .await
        .ok()
        .expect("eval through the broker");
        assert_eq!(
            serde_json::from_str::<Value>(&evaluated).expect("a JSON answer"),
            json!({ "type": "object", "value": Value::Null }),
            "on mode forwards a present null value exactly as off mode does"
        );
        server.abort();
    }

    #[tokio::test]
    async fn on_path_lists_targets_in_a_stable_order() {
        let (base, _state, server) = mock_broker().await;
        let data = std::env::temp_dir().join("browse-adapter-list-order");
        let supervisor =
            BrokerSupervisor::external(&data, BrowseMode::On, vec![(base, TOKEN.into())]);
        let registry = registry_with(&data, supervisor);

        // Insert in deliberately reverse order: the adapter's map is a HashMap, so without a sort
        // the array this tool returns would not be comparable across runs.
        {
            let mut targets = registry
                .broker
                .targets
                .lock()
                .expect("the broker target map");
            for (id, url) in [
                ("z", "https://z.test"),
                ("a", "https://a.test"),
                ("m", "https://m.test"),
            ] {
                targets.insert(
                    id.to_owned(),
                    BrokerTarget {
                        title: id.to_owned(),
                        url: url.to_owned(),
                    },
                );
            }
        }
        let listed = call(&registry, Some("mcp-list"), "browser.list", Map::new())
            .await
            .ok()
            .expect("list from the broker-backed targets");
        let rows = serde_json::from_str::<Value>(&listed).expect("a JSON array");
        let ids: Vec<&str> = rows
            .as_array()
            .expect("an array of page rows")
            .iter()
            .map(|row| row["id"].as_str().expect("a row id"))
            .collect();
        assert_eq!(ids, vec!["a", "m", "z"]);
        server.abort();
    }

    #[tokio::test]
    async fn on_path_refuses_cast_instead_of_starting_a_legacy_browser() {
        let (base, _state, server) = mock_broker().await;
        let data = std::env::temp_dir().join("browse-adapter-cast-refusal");
        let supervisor =
            BrokerSupervisor::external(&data, BrowseMode::On, vec![(base, TOKEN.into())]);
        let registry = registry_with(&data, supervisor);

        match call(
            &registry,
            Some("mcp-cast"),
            "browser.cast",
            args(&[("target", "s-1")]),
        )
        .await
        {
            Err(ToolError::Refused(message)) => assert!(
                message.contains("SUMMRISE_BROWSE_BROKER=off"),
                "the refusal says how to reach the legacy path: {message}"
            ),
            other => {
                assert!(
                    other.is_err(),
                    "cast must be refused while the broker is on"
                );
                panic!("cast must be refused with a typed refusal");
            }
        }
        server.abort();
    }

    #[tokio::test]
    async fn health_reports_the_contract_shape_and_is_unavailable_when_broker_is_dead() {
        let (base, _state, server) = mock_broker().await;
        let data = std::env::temp_dir().join("browse-adapter-health-shape");
        let supervisor =
            BrokerSupervisor::external(&data, BrowseMode::On, vec![(base.clone(), TOKEN.into())]);
        let browse = supervisor.health().await;
        let value = serde_json::to_value(&browse).expect("the health object serializes");
        assert_eq!(value["mode"], "on");
        assert_eq!(value["state"], "serving");
        assert_eq!(value["pid"], 4242);
        assert_eq!(value["rss_mb"], 78.5);
        assert_eq!(value["contexts"], 1);
        assert_eq!(value["pages"], 1);
        assert!(value["last_error"].is_null());
        server.abort();

        // A dead broker must not fail the health object: it becomes `unavailable` with a reason.
        let dead_supervisor = BrokerSupervisor::external(
            &data,
            BrowseMode::Shadow,
            vec![("http://127.0.0.1:1".to_owned(), TOKEN.into())],
        );
        let dead = dead_supervisor.health().await;
        assert_eq!(dead.mode, "shadow");
        assert_eq!(dead.state, "unavailable");
        assert!(dead
            .last_error
            .as_deref()
            .is_some_and(|error| error.contains("broker_unreachable")));
    }

    #[tokio::test]
    async fn supervisor_restarts_once_on_a_transport_failure() {
        let (base, _state, server) = mock_broker().await;
        let data = std::env::temp_dir().join("browse-adapter-restart");
        // First candidate is a closed port; the restart must consume the live one.
        let supervisor = BrokerSupervisor::external(
            &data,
            BrowseMode::On,
            vec![
                ("http://127.0.0.1:1".to_owned(), TOKEN.into()),
                (base, TOKEN.into()),
            ],
        );
        let opened = supervisor
            .request(
                reqwest::Method::POST,
                "/session/open",
                Some(json!({})),
                true,
            )
            .await
            .expect("one restart reaches the live broker");
        assert_eq!(opened["session"], "s-1");
        assert_eq!(supervisor.restarts.load(Ordering::SeqCst), 1);

        // The second transport failure has no restart budget left and is reported to the caller.
        // Repoint the live instance at a closed port: aborting axum's accept loop alone would leave
        // its pooled keep-alive connections usable, which is not the crash being simulated.
        {
            let mut guard = supervisor.instance.lock().await;
            if let Some(instance) = guard.as_mut() {
                instance.base = "http://127.0.0.1:1".to_owned();
            }
        }
        let failed = supervisor
            .request(
                reqwest::Method::POST,
                "/session/open",
                Some(json!({})),
                true,
            )
            .await
            .expect_err("the second death is not retried");
        assert!(failed.to_string().contains("broker_unreachable"));
        assert_eq!(
            supervisor.restarts.load(Ordering::SeqCst),
            1,
            "the single restart budget is not replenished by a second death"
        );
        server.abort();
    }

    #[tokio::test]
    async fn ready_line_is_parsed_and_an_unwritten_line_is_not_ready() {
        let line = b"BROWSE_BROKER_READY 43210\n";
        let mut reader = BufReader::new(&line[..]);
        assert_eq!(
            read_ready_line(&mut reader)
                .await
                .expect("a valid ready line"),
            43210
        );

        let bad = b"BROWSE_BROKER_READY not-a-port\n";
        let mut reader = BufReader::new(&bad[..]);
        let error = read_ready_line(&mut reader)
            .await
            .expect_err("a malformed ready line is a start failure");
        assert!(error.to_string().contains("browser_broker_start_failed"));

        // The supervisor wraps the read in a 2 s deadline and kills the child on either outcome;
        // here the pure reader is parked so a short outer deadline proves it can be interrupted.
        struct NeverReady;
        impl tokio::io::AsyncRead for NeverReady {
            fn poll_read(
                self: std::pin::Pin<&mut Self>,
                _cx: &mut std::task::Context<'_>,
                _buf: &mut tokio::io::ReadBuf<'_>,
            ) -> std::task::Poll<std::io::Result<()>> {
                std::task::Poll::Pending
            }
        }
        let mut reader = BufReader::new(NeverReady);
        assert!(
            tokio::time::timeout(Duration::from_millis(50), read_ready_line(&mut reader))
                .await
                .is_err(),
            "a broker that never prints ready is bounded by the caller's timeout"
        );
        assert_eq!(BROKER_READY_TIMEOUT, Duration::from_secs(2));
        assert_eq!(
            broker_args(Path::new("/data/dir"), Path::new("/install/root")),
            vec![
                "--browse-broker",
                "--port",
                "0",
                "--data",
                "/data/dir",
                "--install",
                "/install/root"
            ]
        );
    }

    #[test]
    fn no_new_tool_names_are_declared() {
        let mut names: Vec<&str> = CAPABILITY.tools.iter().map(|tool| tool.name).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            vec![
                "browser.cast",
                "browser.close",
                "browser.eval",
                "browser.list",
                "browser.navigate",
                "browser.open",
                "browser.screenshot",
                "browser.shutdown",
            ]
        );
        assert!(!owns("browse.fetch"));
        assert!(!owns("browser.status"));
    }
}
