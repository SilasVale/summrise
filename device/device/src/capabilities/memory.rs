//! The journal-backed memory capability (design §4.5).
//!
//! One JSON object per line under `<data>/memory.jsonl`. A line is one operation in a journal —
//! `append`, `update` or `delete` — and the live entries are what a reverse replay of those
//! operations produces. The file stays append-only, so an earlier byte is never rewritten; the one
//! write that does not append is the compaction below, which replaces the whole file through a
//! rename.
//!
//! A line written before the journal carries only `{"text","tags"}` and is read as an append whose
//! id is derived from its own bytes, and from its ordinal when two lines are byte-identical. An old
//! file therefore keeps working without a migration, and a duplicate stays two distinguishable
//! entries instead of collapsing into one.
//!
//! The caps are part of the capability, not a client convention: **1 MiB per serialized operation
//! line** (tags and JSON escaping included, the trailing newline not counted), 32 tags, 128 bytes
//! per tag, 10 000 **live** entries, 100 results. The entry cap counts the view, not the lines: an
//! update or a delete writes a line without taking an entry slot, and an update at the ceiling must
//! still succeed. The line cap is a storage cap, not a text-length cap: the check happens after
//! `serde_json` writes the line, so a quote-heavy 1 MiB text cannot serialize to two megabytes on
//! disk.
//!
//! A read makes two passes. The first walks forward once and records where each non-empty line
//! starts and which byte-identical copy it is, because a legacy id depends on the copies before it.
//! The second walks those offsets backwards, newest line first, keeping two sets: ids already
//! emitted, and ids a delete has tombstoned. That is what makes an update appear at the update's
//! position rather than at the append's, and it lets the newest-first view be produced without
//! holding the journal in memory — the first pass is an offset table, not the entries.
//!
//! Compaction keeps the file bounded without a clock. Once the journal holds more than
//! `2 * live + 64` lines, checked after every write, every live entry becomes one `append` line with
//! its id — oldest first, the reverse of the view, so replaying the snapshot reproduces the view —
//! and the lines land in a brand-new random sibling before a rename commits them (the NEW-8 rule: a
//! planted name can never be the file written through). A crash leaves the old journal or the
//! snapshot, never a half-rewritten file. A snapshot that fails after the write which triggered it
//! has landed is logged and retried on the next write: the operation is already durable, and
//! reporting its failure would invite a retry that duplicates it.
//!
//! The MCP surface serves several sessions at once, so one lock makes the file's invariants hold
//! under concurrency: an append's count-then-write is one critical section (two racing appends
//! cannot both take the last slot), an update's liveness and its write are one critical section, and
//! a read takes the read side, so it never reads a line that is halfway written.

mod compaction;
mod encoding;
mod error;
mod journal;
mod mutations;
mod query;
mod replay;
mod store;
mod tools;
mod wire;

use journal::{is_blank_line, locate_lines, mint_id, parse_line, Parsed};

pub use error::MemoryError;
pub use store::Memory;

#[cfg(test)]
pub use tools::names;
pub use tools::{call, owns};
pub use wire::{Entry, Export, Op, Record};

/// The largest serialized operation line: tags, the id, JSON quoting and escapes included; the
/// newline is extra.
pub const MAX_ENTRY_BYTES: usize = 1024 * 1024;

/// The most tags one entry may carry.
pub const MAX_TAGS: usize = 32;

/// The largest one tag may be, in bytes.
pub const MAX_TAG_BYTES: usize = 128;

/// The largest number of live entries the view may hold.
pub const MAX_ENTRIES: usize = 10_000;

/// The largest number of results one search may return.
pub use summrise_core::capabilities::memory::MAX_RESULTS;

/// The journal lines a store may carry beyond the two per live entry before it is rewritten as a
/// snapshot: the two cover an entry's append and one correction, and the allowance keeps a small
/// store from being rewritten for every edit.
const COMPACTION_SLACK: usize = 64;

/// The most a `memory.export` returns in one call: a tool result is a JSON-RPC frame, and a store at
/// its entry ceiling can be gigabytes.
pub const MAX_EXPORT_BYTES: usize = 2 * 1024 * 1024;

#[cfg(test)]
mod tests;
