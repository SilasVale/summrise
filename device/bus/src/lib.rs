//! The record's change feed: envelopes over `record.db`, and the live fan-out.
//!
//! **THE RECORD IS THE STORE; THIS CRATE IS THE BUS.** Rows live in `summrise-record`; the bus
//! gives them the envelope shape, a sequence, a replay-then-live subscription, and the reset a
//! cursor below the retained window earns. A publish is one record insert (one transaction); a
//! read is one query. The segmented journal of earlier versions is imported once by [`Bus::open`],
//! keeping each row's sequence and moment.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::DateTime;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use summrise_record::{Record, Row};
use tokio::sync::broadcast;

mod bus;
pub use self::bus::Bus;

mod legacy;
#[allow(unused_imports)] // bus.rs names these through the parent
use self::legacy::{envelope_of, import_legacy, moment_ms};

mod subscription;
pub use self::subscription::Subscription;

mod wire;
pub use self::wire::{Envelope, Plane, RecordFacts, Reset};
pub use self::wire::{
    DEFAULT_MAX_BYTES, DEFAULT_SEGMENT_BYTES, DEFAULT_SNAPSHOT_EVERY, RECORD_FILE, SCHEMA_VERSION,
};

#[cfg(test)]
mod tests;
