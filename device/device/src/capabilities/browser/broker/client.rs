//! The broker's protocol layer: wire constants, the error type and the launch handshake.
//!
//! Split out of `capabilities::browser::broker` as a pure move.

use super::*;

pub(in crate::capabilities::browser) const BROKER_READY_PREFIX: &str = "BROWSE_BROKER_READY";
pub(in crate::capabilities::browser) const BROKER_HEADER: &str = "x-summrise-browse";
/// `/session/open` mints a capability; every later `/session/:sid/*` call must present it.
pub(in crate::capabilities::browser) const BROKER_CAPABILITY_HEADER: &str =
    "x-summrise-browse-capability";
pub(in crate::capabilities::browser) const BROKER_READY_TIMEOUT: Duration = Duration::from_secs(2);
pub(in crate::capabilities::browser) const BROKER_REQUEST_TIMEOUT: Duration =
    Duration::from_secs(15);
pub(in crate::capabilities::browser) const BROKER_HEALTH_TIMEOUT: Duration =
    Duration::from_millis(400);
/// The broker hosts at most four browser contexts (design §5).
pub(in crate::capabilities::browser) const MAX_BROKER_CONTEXTS: usize = 4;

/// A broker failure. `retryable` is only a transport failure: an HTTP answer, even a 503, is a
/// decision the broker already made and must not be second-guessed by respawning it.
#[derive(Debug)]
pub(in crate::capabilities::browser) struct BrokerError {
    pub(in crate::capabilities::browser) message: String,
    pub(in crate::capabilities::browser) retryable: bool,
}

impl BrokerError {
    pub(in crate::capabilities::browser) fn fatal(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            retryable: false,
        }
    }

    pub(in crate::capabilities::browser) fn transport(error: reqwest::Error) -> Self {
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

pub(in crate::capabilities::browser) enum BrokerLaunch {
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

pub(in crate::capabilities::browser) fn broker_args(data: &Path, install: &Path) -> Vec<String> {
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
pub(in crate::capabilities::browser) async fn read_ready_line<
    R: tokio::io::AsyncBufRead + Unpin,
>(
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
