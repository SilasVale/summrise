//! One console connection attempt: the retry note, the refusal it can learn, and the dial.
//!
//! Extracted from `console.rs` (the serve-loop split's third cut): the note the link carries
//! between attempts (and the panel reads), and the one place a socket is opened from an
//! endpoint. The reconnect loop that owns the backoff stays in `console.rs`.

use std::time::Duration;

use tokio_tungstenite::tungstenite::client::ClientRequestBuilder;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

use super::endpoint::percent_encode;
use super::ConsoleEndpoint;

/// How long one connect attempt may take before it is a failure to retry.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// How the attempt before this one ended.
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct RetryNote {
    /// How many attempts had failed when this one started (1 means the previous one was the first).
    pub attempts: u8,
    /// The last failure in a sentence, as the device would print it.
    pub reason: String,
}

/// The note the link is currently carrying, for the device's own panel.
///
/// One process, one console link, so a static is the honest shape: plumbing an `Arc` through the MCP
/// service to the HTTP layer would be three signatures to say "there is one of these".
static LAST_ATTEMPT: std::sync::OnceLock<std::sync::Mutex<Option<RetryNote>>> =
    std::sync::OnceLock::new();

/// How the previous attempt ended, as the panel shows it.
pub fn last_attempt() -> Option<RetryNote> {
    LAST_ATTEMPT
        .get()
        .and_then(|cell| cell.lock().ok().and_then(|guard| guard.clone()))
}

pub(super) fn record_attempt(note: &Option<RetryNote>) {
    let cell = LAST_ATTEMPT.get_or_init(|| std::sync::Mutex::new(None));
    if let Ok(mut guard) = cell.lock() {
        *guard = note.clone();
    }
}

/// A reason travels in a query string and is displayed to an operator: one line, bounded, no control
/// characters.
pub(super) fn truncate_reason(reason: &str) -> String {
    let cleaned: String = reason
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.len() <= 160 {
        cleaned
    } else {
        format!("{}…", &cleaned[..160])
    }
}

/// One authenticated WebSocket.
/// Why a channel could not be opened.
pub(super) enum ConnectError {
    /// The console answered with an authentication refusal: retrying cannot help.
    Refused(u16),
    /// Anything else — a network fault, a handshake timeout, a proxy in the way.
    Other(String),
}

/// The status of an authentication refusal, if this error is one.
pub(super) fn refusal_status(error: &tokio_tungstenite::tungstenite::Error) -> Option<u16> {
    match error {
        tokio_tungstenite::tungstenite::Error::Http(response)
            if matches!(response.status().as_u16(), 401 | 403) =>
        {
            Some(response.status().as_u16())
        }
        _ => None,
    }
}

pub(super) async fn connect(
    endpoint: &ConsoleEndpoint,
    retry: Option<&RetryNote>,
) -> Result<WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>, ConnectError> {
    // The retry note is appended here rather than baked into the endpoint: it changes on every attempt
    // and the endpoint does not.
    let mut url = endpoint.channel_url.clone();
    if let Some(note) = retry {
        // The note is a parameter like any other. The separator is computed rather than assumed: an
        // endpoint built by hand (the tests build one) may carry no query string at all.
        let separator = if url.contains('?') { '&' } else { '?' };
        url.push_str(&format!(
            "{separator}a={}&e={}",
            note.attempts,
            percent_encode(&truncate_reason(&note.reason))
        ));
    }
    let uri = url
        .parse()
        .map_err(|error| ConnectError::Other(format!("the channel URL is not a URI: {error}")))?;
    let request = ClientRequestBuilder::new(uri)
        .with_header("Authorization", format!("Bearer {}", endpoint.token));
    let connect = connect_async(request);
    match tokio::time::timeout(CONNECT_TIMEOUT, connect).await {
        Err(_) => Err(ConnectError::Other(format!(
            "the handshake did not finish inside {} ms",
            CONNECT_TIMEOUT.as_millis()
        ))),
        Ok(Err(error)) => match refusal_status(&error) {
            Some(status) => Err(ConnectError::Refused(status)),
            None => Err(ConnectError::Other(error.to_string())),
        },
        Ok(Ok((socket, _response))) => Ok(socket),
    }
}
