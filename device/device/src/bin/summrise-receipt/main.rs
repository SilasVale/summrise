//! The I/O edge of verifiable receipts: issue a device-signed envelope, and verify one offline.
//!
//! Everything that can be decided without I/O lives in `summrise_core::receipt`. This binary does
//! only what the core deliberately cannot: read the device's owner-only seed, read the bounded
//! append-only history, hash the scrubbed preview, and read a caller-chosen receipt file. It never
//! mints an identity, never invents a fact, and never prints a command, digest or output body.

use std::env;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

use ed25519_dalek::{SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use summrise_core::receipt::{
    canonical_message, sign, verify as core_verify, OutputIntegrity, OutputScope, ReceiptEnvelope,
    ReceiptError, ReceiptFacts, ReceiptState, ReceiptVerdict,
};

mod issue;

pub(crate) use issue::*;

mod verify;

use summrise_mesh::keys::{hex_decode, hex_encode};
pub(crate) use verify::*;

/// The device's existing mesh identity: the same file `identity.rs` loads, in the same hex format.
const IDENTITY_FILE: &str = "identity.key";
/// The durable history files, in the order the device's own `get` searches them (newest first).
const HISTORY_FILE: &str = "runs.jsonl";
const ROTATED_HISTORY_FILE: &str = "runs.1.jsonl";
/// The device's own cap: only the newest 8 MiB of a history file is ever read.
const HISTORY_READ_BYTES: u64 = 8 * 1024 * 1024;
/// A caller-chosen receipt is hostile input: read at most 1 MiB, plus one sentinel byte so an
/// exactly-at-cap file is accepted and one byte over is refused. Mirrored by Node's
/// RECEIPT_READ_BYTES in `scripts/verify-receipt.mjs`.
pub(crate) const RECEIPT_READ_BYTES: u64 = 1_048_576;
const SEED_BYTES: usize = 32;
/// `--help` lists both subcommands: an outsider must discover the offline verifier from the binary.
const USAGE: &str = "usage: summrise-receipt <subcommand> [options]\n  issue  --data <dir> --id <run> [--out <path>]\n  verify --receipt <path> --device <64 lowercase hex> [--json]";
const ISSUE_USAGE: &str = "usage: summrise-receipt issue --data <dir> --id <run> [--out <path>]";
const VERIFY_USAGE: &str =
    "usage: summrise-receipt verify --receipt <path> --device <64 lowercase hex> [--json]";
/// The only two next-action sentences a `verify` refusal may print. They name an action, never a
/// path, a hex value, a command, a digest or an output body.
const VERIFY_REISSUE: &str = "Re-export the receipt from the device.";
const VERIFY_CHECK_KEY: &str = "Check the device public key.";
/// Fixed I/O sentences: no path, raw byte, command or digest is ever interpolated. The read
/// sentence keeps the wording already pinned by `receipt_honesty.rs`; the over-cap sentence is
/// the same next action the Node verifier prints for its `receipt-too-large` refusal.
const VERIFY_READ_IO: &str = "the receipt file cannot be read";
const VERIFY_TOO_LARGE: &str = "The receipt file is too large; re-export a single v1 receipt.";

fn main() {
    let argv: Vec<String> = env::args().skip(1).collect();
    // Bare invocation and every help spelling are usage refusals in BOTH CLIs: exit 2, usage on
    // stderr, no verdict on stdout. Only the language-specific usage text differs.
    if argv.is_empty() || matches!(argv[0].as_str(), "--help" | "-h" | "help") {
        eprintln!("{USAGE}");
        std::process::exit(verify_exit_code(&VerifyError::Usage(USAGE)));
    }
    match argv[0].as_str() {
        "issue" => {
            let args = match parse_args(&argv) {
                Ok(args) => args,
                Err(error) => {
                    eprintln!("{error}");
                    std::process::exit(2);
                }
            };
            let line = match issue_json(&args.data, &args.id) {
                Ok(line) => line,
                Err(error) => {
                    let code = exit_code(&error);
                    eprintln!("{error}");
                    std::process::exit(code);
                }
            };
            if let Some(path) = &args.out {
                if let Err(error) = write_owner_only(path, &line) {
                    eprintln!("{error}");
                    std::process::exit(2);
                }
            } else {
                println!("{line}");
            }
        }
        "verify" => {
            let args = match parse_verify_args(&argv) {
                Ok(args) => args,
                Err(error) => {
                    eprintln!("{error}");
                    std::process::exit(2);
                }
            };
            let (verdict, envelope) = match verify_receipt(&args) {
                Ok(result) => result,
                Err(error) => {
                    let code = verify_exit_code(&error);
                    eprintln!("{error}");
                    std::process::exit(code);
                }
            };
            let line = if args.json {
                render_json(&verdict, &envelope)
            } else {
                render_text(&verdict, &envelope)
            };
            println!("{line}");
        }
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests;
