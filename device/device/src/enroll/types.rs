//! The enrolment request's bounds and its two result types.
//!
//! The constants are `pub(super)` because the parent keeps using them; the two types are
//! re-exported at their old `enroll::` paths.

use std::path::PathBuf;
use std::time::Duration;

/// The file the console's registration response is written to, under `<data>`.
pub(super) const TOKEN_FILE: &str = "console-token.json";

/// The largest registration response this mode will read. A registration answer is a few hundred
/// bytes; a body past this is not one, and refusing it keeps a broken console from making the mode
/// hold an unbounded buffer.
pub(super) const MAX_RESPONSE_BYTES: usize = 64 * 1024;

/// How long one enrolment request may take, body included.
pub(super) const TOTAL_TIMEOUT: Duration = Duration::from_secs(30);

/// How long establishing the connection may take.
pub(super) const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// A parsed `--enroll <console-url> <code> [--data <data>] [--install <install>] [--force]` line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct EnrollInvocation {
    /// The console's base URL, as the operator wrote it.
    pub(crate) console_url: String,
    /// The one-time code the operator minted.
    pub(crate) code: String,
    /// The data directory holding `identity.key`, `console-token.json` and `console.json`.
    pub(crate) data: PathBuf,
    /// Replace an existing token file instead of refusing.
    pub(crate) force: bool,
    /// Accept a plaintext console base on a name the operator names explicitly.
    ///
    /// The default is https (or plain http to a loopback host) because the one-time code and the
    /// long-lived channel token cross this connection. A console that lives on a private tunnel
    /// (Tailscale, WireGuard, an SSH port-forward) is already encrypted underneath; this flag is
    /// the operator saying so, it is printed once, and it never becomes the default.
    pub(crate) allow_plaintext: bool,
}

/// What a successful enrolment wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Enrollment {
    /// The device id the console registered (the identity's public key in hex).
    pub(crate) id: String,
    /// The channel token the console issued, as 64 lowercase hex characters.
    pub(crate) token: String,
}
