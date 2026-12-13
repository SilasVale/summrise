//! Digest-only idempotency row and its bounded line codec.
//!
//! A row carries no raw key, command, argument, environment value or output byte — only two
//! domain-separated SHA-256 digests, the executor's own id and an accept timestamp. This module is
//! pure: it performs no file I/O and reads no clock. The file-backed ledger and its callers land
//! in later tasks.
//!
//! The two domain lines are fixed here because later tasks and the real-process integration gate
//! rely on the exact byte sequence:
//!
//! - key digest     = SHA-256(b"summrise-run-dedupe-key-v1\n"     || key.as_bytes())
//! - request digest = SHA-256(b"summrise-run-dedupe-request-v1\n" || canonical_request.as_bytes())
//!
//! Both are emitted as lowercase 64-hex via `summrise_mesh::keys::hex_encode`. Domain separation
//! prevents a key digest from being reused as a request digest; a digest collision is the only way
//! to get a false replay or a false conflict.
#![allow(dead_code)]

mod log;
mod row;

pub(crate) use log::DedupeLog;
pub(crate) use row::{decode_line, encode_row, key_digest, request_digest, DedupeRow, DEDUPE_V};
