//! The browser capability's result and error types.
//!
//! Split out of `capabilities::browser` as a pure move; the parent re-exports them
//! so `capabilities::browser::{CastFrame, TargetInfo, EvalValue, Screenshot, BrowserError}`
//! keep their paths.

use super::*;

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

/// One target as `/json/list` spells it.
#[derive(Clone, Debug, Deserialize)]
pub(super) struct TargetEntry {
    pub(super) id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    url: String,
    #[serde(rename = "type", default)]
    pub(super) kind: String,
    #[serde(rename = "webSocketDebuggerUrl", default)]
    pub(super) web_socket_url: String,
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
