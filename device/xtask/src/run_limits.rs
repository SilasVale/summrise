//! Port of `scripts/check-run-limits.mjs` (Checks Slice 3): the one
//! exact-string run-limit contract — fixture shape and literal rules, variant
//! resolution from on-disk sentinels, and byte parity of the resolved
//! sentences against the Rust and TypeScript surfaces.
//!
//! Parity is byte-exact (streams and exit codes: verdicts on stderr, the
//! summary and success lines on stdout, exit 0/1 only) except deviation
//! register D-RL-1..3 below. The handler ignores `args` completely: the mjs
//! `main()` reads no argv, so `run-limits --help` runs the check — that
//! silent acceptance *is* parity (Slice 1 spec §2.6 precedent).
//!
//! - D-RL-1: an unparseable contract reports serde_json's error text inside
//!   `invalid JSON (...)` where Node embeds `JSON.parse`'s message. The
//!   surface, wording and exit code are identical; the parenthesised detail
//!   necessarily differs between parsers.
//! - D-RL-2: file inputs are read lossy-UTF-8 like Node's `readFileSync(..,
//!   "utf8")`; replacement granularity on invalid sequences can differ in
//!   exotic cases (Slice 1 D3 precedent). `cannot read` errors name libuv
//!   codes (`ENOENT`, …) mapped from the OS error, like the mjs.
//! - D-RL-3: `toLowerCase` / case-insensitive matching follow Unicode simple
//!   folding; JS-without-`/u` additionally folds `ſ`/`K`. The needles here are
//!   plain ASCII words, so the difference is unreachable on ASCII inputs.

mod check;
mod contract;
mod entry;
mod parse;
mod types;

use check::check_run_limits;
pub use entry::run;
use parse::{describe_selection, fail, load_contract, read_surface, resolve_sentences};
use types::{Outcome, RUST_REL, TS_REL};

#[cfg(test)]
mod tests;
