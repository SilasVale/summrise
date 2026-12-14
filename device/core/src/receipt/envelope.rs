//! The receipt envelope and its verdict: the wire version, the signed envelope, the integrity
//! and state readings, the verdict the console shows, and the exit-code state derivation.
//!
//! Split from `receipt.rs` (second cut). `super::*` brings the parent imports.

use super::*;

/// The only wire version this verifier understands. An envelope carrying any other value is
/// refused before a single fact is trusted.
pub(crate) const VERSION: u8 = 1;

/// A versioned, device-signed assertion about one run. `deny_unknown_fields` makes an extra key a
/// refusal rather than a silently ignored field; the signature covers `facts` only, so `v` is
/// checked explicitly by `verify`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReceiptEnvelope {
    pub v: u8,
    pub facts: ReceiptFacts,
    pub signature: String,
}

/// What, if anything, the signature actually says about output. There is no `Full` variant: a
/// receipt never claims the complete output was captured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputIntegrity {
    PreviewOnly,
    None,
}

/// The closed completion vocabulary. `Unknown` is a first-class state, never an alias for success.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReceiptState {
    Succeeded,
    Failed,
    TimedOut,
    Unknown,
}

/// The verifier's conclusion. `signature_valid` can only be true when `verify` returned Ok, and
/// the sentence is built from the derived state and output integrity alone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReceiptVerdict {
    pub state: ReceiptState,
    pub signature_valid: bool,
    pub output_integrity: OutputIntegrity,
}

impl ReceiptVerdict {
    /// An honest, closed-vocabulary sentence. It never interpolates a command, digest, path or raw
    /// byte: the only facts rendered are the derived state and the output scope. In particular the
    /// `Unknown` state says "not confirmed" and can never contain the word "succeeded".
    pub fn sentence(&self) -> String {
        let state = match self.state {
            ReceiptState::Succeeded => {
                "The device signature is valid and confirms exit status 0: this run succeeded."
            }
            ReceiptState::Failed => {
                "The device signature is valid and confirms a non-zero exit status: this run failed."
            }
            ReceiptState::TimedOut => {
                "The device signature is valid and confirms the run timed out without an exit status."
            }
            ReceiptState::Unknown => {
                "The result is not confirmed: no exit status was recorded and the run did not time out. Re-export the receipt from the device."
            }
        };
        let output = match self.output_integrity {
            OutputIntegrity::PreviewOnly => {
                " Only a bounded scrubbed preview was digested; the full output is not claimed."
            }
            OutputIntegrity::None => {
                " No output digest was recorded; no output integrity is claimed."
            }
        };
        let mut sentence = String::with_capacity(state.len() + output.len());
        sentence.push_str(state);
        sentence.push_str(output);
        sentence
    }
}

/// The single, pure state rule. No I/O, no clock and no envelope: the verifier calls this once,
/// after the signature has been proven valid. `Some(0)` while not timed out is the only path to
/// success; a contradictory "exit 0 but timed out" falls to `Failed`, never to success.
pub(crate) fn derive_state(exit_code: Option<i32>, timed_out: bool) -> ReceiptState {
    match (exit_code, timed_out) {
        (Some(0), false) => ReceiptState::Succeeded,
        (Some(_), _) => ReceiptState::Failed,
        (None, true) => ReceiptState::TimedOut,
        (None, false) => ReceiptState::Unknown,
    }
}
