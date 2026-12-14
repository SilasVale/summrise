//! Forward rules: one row saying "traffic arriving here leaves there", and an executor per row.
//!
//! **A ROW, NOT A GATEWAY.** `{name, listen, target, via}` and nothing else: no verbs, no script, no
//! environment. A router calls the same object a port-forward rule, and the deletion test passes —
//! delete the type and every caller is back to hand-assembling an `ssh -L` per site.
//!
//! **WHY `via` EXISTS.** The far host may not gain a listening port at all. So the connection is
//! made BY ANOTHER HOST: `listen` is bound on THIS machine, the bytes travel over an authenticated
//! SSH connection to `via`, and `via`'s sshd dials `target`. The far host's listener set is
//! unchanged, which is the property the design exists for and the reason a raw TCP listener here
//! would be the wrong answer.
//!
//! **THE TRUST IS `ssh::open`'s, NOT THIS MODULE'S.** Every check that decides whether a rule may
//! reach `via` — the pinned host key, the key file, the authentication — is the SSH capability's,
//! unchanged. This module adds a row and a pump; it adds no new way to reach a host.
//!
//! **WHAT IT DOES NOT DO: TLS.** A forward is a byte pipe, which is HTTP/1.1 only: six connections
//! per host, and a long-lived stream starves the rest. A TLS front end is a separate design question
//! and this build does not pretend to answer it by accepting a `tls` value and then not serving one.

use std::collections::HashMap;
use std::fmt;
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::forward_allowlist::Allowlist;
use super::forward_events::{
    resolve, EmissionGate, EventKind, ForwardEvent, Health as EventHealth, ProbeVerdict, ReasonKind,
};
use super::monitor::MIN_INTERVAL_MS;
use super::ssh::{self, Auth, KnownHosts, SshError};

mod cancel;
mod error;
mod executor;
#[cfg(test)]
mod gate;
mod health;
mod limits;
mod listener;
mod probe;
mod registry;
mod store;
mod surface;
mod table;
mod types;

use cancel::Cancel;
pub use error::ForwardError;
use error::Persisted;
#[cfg(test)]
use gate::{gated_probe, install_verdict_source, GATE_WAIT, PROBE_GATE};
pub use health::ForwardRegistry;
pub use health::ForwardState;
use health::{EndpointRefusal, SupervisionState, SupervisorToken};
pub(crate) use health::{ForwardHealthView, ForwardWireExtras, HealthReason};
use limits::{is_permanent_bind, EVENTS_FILE, FORWARDS_FILE, OPEN_TIMEOUT_MS, PROBE_BODY_CAP};
pub use limits::{
    BIND_RETRY_MS, DEFAULT_PROBE_INTERVAL_MS, EVENTS_MAX_BYTES, MAX_BACKOFF_MS,
    MAX_PROBE_TIMEOUT_MS, MAX_RESTARTS, RULES_MAX,
};
use probe::probe_both;
use store::{
    effective_health_target, endpoint_refusal, health_of, load, lock, now_ms, record_event,
    record_event_async, save, state_of, validate_loaded, Inner,
};
pub(crate) use surface::forward_list_row;
#[cfg(test)]
pub(crate) use surface::forward_row;
#[cfg(test)]
pub use surface::names;
pub use surface::{call, owns, pipe_bidirectional};
use types::{backoff_delay, restart_allowed};
// HealthConfig and LogConfig keep their forward:: paths though only types.rs names them today.
#[allow(unused_imports)]
pub use types::{
    hostport, ForwardHealth, HealthConfig, LogConfig, Rule, RuleSpec, SuperviseConfig, ViaSpec,
};

#[cfg(test)]
mod tests;
