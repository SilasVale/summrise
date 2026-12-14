//! The monitor vocabulary: the target and its spec, the probe kind, the limits, the samples and
//! summaries, and the closed error codes.
//!
//! Split from `monitor.rs` (first cut). `super::*` brings the parent imports.

use super::*;

/// What a target probes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A bare TCP connect.
    Tcp,
    /// An HTTP GET of `path`.
    Http,
}

/// One watched target, as it is persisted and returned to a client.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    /// The stable id, `host:port` for a TCP target and `host:port/path` for an HTTP one.
    pub id: String,
    /// What the probe does.
    pub kind: Kind,
    /// The host or address, without a scheme or brackets.
    pub host: String,
    /// The TCP port.
    pub port: u16,
    /// The HTTP path, always starting with `/`; `None` for a TCP target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Text the HTTP body must contain, when the caller wants a content assertion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect: Option<String>,
    /// How often the target is probed, in milliseconds.
    pub interval_ms: u64,
}

/// The arguments `monitor.add` gives the capability, before validation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetSpec {
    /// What the probe does.
    pub kind: Kind,
    /// The host or address.
    pub host: String,
    /// The TCP port.
    pub port: u16,
    /// The HTTP path; ignored for a TCP target.
    pub path: Option<String>,
    /// Text the HTTP body must contain.
    pub expect: Option<String>,
    /// The probe interval, in milliseconds.
    pub interval_ms: u64,
}

impl TargetSpec {
    /// A TCP target, probed every `interval_ms`.
    ///
    /// Constructors for the two shapes the tests name; the MCP surface builds the struct field by
    /// field, because it must pass a `path` or `expect` through to the capability's refusal.
    #[cfg(test)]
    pub fn tcp(host: impl Into<String>, port: u16, interval_ms: u64) -> TargetSpec {
        TargetSpec {
            kind: Kind::Tcp,
            host: host.into(),
            port,
            path: None,
            expect: None,
            interval_ms,
        }
    }

    /// An HTTP target that GETs `path`, optionally requiring `expect` in the body.
    #[cfg(test)]
    pub fn http(
        host: impl Into<String>,
        port: u16,
        path: impl Into<String>,
        expect: Option<&str>,
        interval_ms: u64,
    ) -> TargetSpec {
        TargetSpec {
            kind: Kind::Http,
            host: host.into(),
            port,
            path: Some(path.into()),
            expect: expect.map(str::to_owned),
            interval_ms,
        }
    }
}

/// The limits a registry enforces.
///
/// They are data so a test can use a 100 ms interval and a 250 ms probe bound instead of waiting
/// out the production values, exactly as `terminal::Limits` does for the write bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The most targets the registry holds.
    pub max_targets: usize,
    /// The shortest accepted probe interval.
    pub min_interval_ms: u64,
    /// The TCP connect bound.
    pub tcp_timeout_ms: u64,
    /// The HTTP probe bound.
    pub http_timeout_ms: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_targets: MAX_TARGETS,
            min_interval_ms: MIN_INTERVAL_MS,
            tcp_timeout_ms: TCP_TIMEOUT_MS,
            http_timeout_ms: HTTP_TIMEOUT_MS,
        }
    }
}

/// One probe's result: when, whether it answered, and how long it took when it did.
///
/// `latency_ms` is `None` for a failed probe: a latency for a connection that never happened would
/// be a fabricated measurement. `status` is the HTTP status behind the verdict when a response
/// arrived; it is not part of the sample's wire shape, but the summary's `last_status` is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Sample {
    /// When the probe finished, in Unix milliseconds.
    pub ts: u64,
    /// Whether the target answered as the target's rule requires.
    pub ok: bool,
    /// The round trip in milliseconds; `None` when no connection happened.
    pub latency_ms: Option<u64>,
    /// The HTTP status, when this was an HTTP probe and a response arrived.
    #[serde(skip_serializing)]
    pub(crate) status: Option<u16>,
}

/// One target's summary over the samples it holds.
///
/// Every field is `None` before the first probe: no measurement has been made, and a zero would
/// read as "measured, stable" rather than "not asked yet".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Summary {
    /// Whether the newest probe answered.
    pub up_now: Option<bool>,
    /// When the current run of identical states began, in Unix milliseconds.
    pub since_ms: Option<u64>,
    /// The share of the retained probes that were up, as a rounded percentage.
    pub up_pct: Option<u64>,
    /// The up→down transitions inside the retained window.
    pub drops: Option<u64>,
    /// The newest probe's HTTP status, when it was an HTTP probe with a response.
    pub last_status: Option<u16>,
}

/// Why a monitor operation was refused or failed.
#[derive(Debug)]
pub enum MonitorError {
    /// The registry already holds [`Limits::max_targets`] watches.
    TooManyTargets {
        /// The cap.
        max: usize,
    },
    /// The host is empty or whitespace.
    EmptyHost,
    /// The host is not a name or address: it carries a scheme, a path, whitespace or a non-IPv6
    /// colon.
    InvalidHost,
    /// The port is zero; ports are `1..=65535`.
    InvalidPort {
        /// The port the caller gave.
        port: u16,
    },
    /// The interval is below [`Limits::min_interval_ms`].
    IntervalTooShort {
        /// The interval the caller gave.
        interval_ms: u64,
        /// The minimum this registry enforces.
        min: u64,
    },
    /// A TCP target was given a path or an expectation; those are HTTP-only.
    TcpTakesNoPath,
    /// An HTTP path contains whitespace.
    InvalidPath,
    /// The id names no watched target.
    UnknownTarget {
        /// The id the caller sent.
        id: String,
    },
    /// The filesystem refused a read or a write.
    Io(io::Error),
}

impl fmt::Display for MonitorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MonitorError::TooManyTargets { max } => {
                write!(f, "the device watches at most {max} targets; remove one first")
            }
            MonitorError::EmptyHost => write!(f, "a target's host must not be empty"),
            MonitorError::InvalidHost => write!(
                f,
                "a host is a name or address, not a URL: it may not carry a scheme, a path, whitespace or a non-IPv6 colon"
            ),
            MonitorError::InvalidPort { port } => {
                write!(f, "port {port} is not usable; ports are 1..=65535")
            }
            MonitorError::IntervalTooShort { interval_ms, min } => write!(
                f,
                "the probe interval is {interval_ms} ms; the minimum is {min} ms"
            ),
            MonitorError::TcpTakesNoPath => {
                write!(f, "a tcp target probes a port; path and expect are http-only")
            }
            MonitorError::InvalidPath => {
                write!(f, "an http path may not contain whitespace")
            }
            MonitorError::UnknownTarget { id } => {
                write!(f, "target {id} is not watched")
            }
            MonitorError::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for MonitorError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            MonitorError::Io(error) => Some(error),
            _ => None,
        }
    }
}
