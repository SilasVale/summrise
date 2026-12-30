//! The journal-backed operation-records capability (`docs/CONNECT-MCP.md` "Operation records").
//!
//! One JSON object per line under `<data>/records.jsonl` is one operation — `save`, `update`,
//! `delete`, `restore`, `use`, `purge` — and the live view is what replaying those operations
//! produces. Records are this machine's durable structured procedure memory: scenario, ordered
//! steps, verification, notes, tags, provenance and an optional `repro` action list for the
//! `loops` capability. The journal is append-only; the only rewrite is the atomic compaction when
//! the file outgrows `2 * retained bytes + 1 MiB`.
//!
//! The module is split the way `memory` is: wire shapes, errors, redaction, a small regex matcher
//! for `expect` patterns, validation, journal encoding, the store and the tool dispatch. Nothing
//! here requires a person to review or approve a record: the source task's provenance, the last
//! loop result, the use count and the update time are the evidence that ranks a record.

mod error;
mod journal;
pub(crate) mod query;
pub(crate) mod redaction;
pub(crate) mod regex_lite;
mod store;
mod tools;
mod validate;
mod wire;

#[cfg(test)]
mod tests;

pub use error::RecordsError;
pub(crate) use journal::sha256_hex;
pub(crate) use query::LoopDerived;
pub use store::Records;
#[cfg(test)]
pub use tools::names;
pub use tools::{call, owns, parse_task_end_record, save_task_end_record};
#[cfg(test)]
pub use wire::ReproExpect;
pub use wire::{Record, ReproAction};
