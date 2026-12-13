//! The reachability monitor capability (design §4.5).
//!
//! A monitor is one `{id, kind, host, port, path?, expect?, interval_ms}` target and a loop that
//! probes it on its own timer. `tcp` asks whether a TCP connection can be made; `http` performs a
//! GET and is up when the status is below 500 and, when `expect` is set, the body contains that
//! text — a page that answers 200 with a login stub is DOWN when the caller said what it wanted to
//! see. The last [`SAMPLE_CAP`] samples stay in memory for the summary (`up_now`, `since_ms`,
//! `up_pct`, `drops`, `last_status`); the targets themselves are persisted to
//! `<data>/monitors.json` with an atomic rename, so a watch outlives a restart. A corrupt file is
//! quarantined to `monitors.json.bad` and the event is recorded in the device's `events.jsonl`;
//! the registry starts empty rather than guessing at a damaged list.
//!
//! Every tool this capability declares is non-destructive: `monitor.add` and `monitor.remove`
//! only configure (and persist) this capability's own target list, and `monitor.list`,
//! `monitor.probe` and `monitor.status` only observe. No monitor tool starts a process, writes
//! outside the capability's data file, or changes anything a later read cannot see.

mod model;
mod persist;
mod probe;
mod registry;
mod tools;

pub use model::*;
pub(crate) use persist::*;
pub(crate) use probe::*;
pub(crate) use registry::*;
pub use tools::*;

#[cfg(test)]
mod tests;

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::net::TcpStream;
use tokio::task::JoinHandle;

use crate::fsutil::create_new_sibling;

/// The most targets one device watches.
pub const MAX_TARGETS: usize = 16;

/// The declaration's cap: the schema and this implementation read the same number.
pub use summrise_core::capabilities::monitor::MIN_INTERVAL_MS;

/// How long a TCP connect may take before the probe is DOWN.
pub const TCP_TIMEOUT_MS: u64 = 3_000;

/// How long an HTTP probe may take (headers and the body it reads) before it is DOWN.
pub const HTTP_TIMEOUT_MS: u64 = 5_000;

/// How many probes one target retains in memory.
pub const SAMPLE_CAP: usize = 60;
