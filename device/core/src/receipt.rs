//! Pure receipt facts and the canonical byte sequence both languages sign.
//!
//! No I/O, no clock and no platform call live here: a receipt is a set of values plus one
//! deterministic byte encoding of them. The device runtime supplies the key, the durable row and
//! the digest; this module only decides what those facts assert and how they become bytes.

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use std::fmt::{self, Write};

/// The domain line is part of every signed message: a receipt can never be mistaken for a grant
/// or for any other length-prefixed record stream the device emits.
const DOMAIN: &str = "summrise-receipt-v1";

/// What the digest actually covers. There is deliberately no `Full` variant: a receipt never
/// claims the complete output was captured.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OutputScope {
    #[serde(rename = "scrubbed-preview-v1")]
    ScrubbedPreviewV1,
    #[serde(rename = "none")]
    None,
}

impl OutputScope {
    fn as_wire(self) -> &'static str {
        match self {
            Self::ScrubbedPreviewV1 => "scrubbed-preview-v1",
            Self::None => "none",
        }
    }
}

/// The device's assertions about one run. Every field is a fact; nothing here is inferred by the
/// verifier. Unknown JSON fields are refused rather than ignored, so a new field cannot slip
/// through a v1 verifier unnoticed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReceiptFacts {
    pub device_id: String,
    pub run_id: String,
    pub command: String,
    pub args: Vec<String>,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub duration_ms: u64,
    pub started_at_ms: u64,
    pub stdout_bytes: u64,
    pub stderr_bytes: u64,
    pub output_sha256: Option<String>,
    pub output_scope: OutputScope,
    pub truncated: bool,
    pub requested_by: String,
    pub issued_at_ms: u64,
}

/// A closed set of refusals. `BadValue` holds only a static reason: never a value, host path or
/// raw byte, so rendering an error cannot leak what it rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReceiptError {
    BadValue(&'static str),
    UnsupportedVersion,
    UnknownOutputScope,
    BadSignature,
}

impl fmt::Display for ReceiptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadValue(reason) => write!(f, "receipt fact refused: {reason}"),
            Self::UnsupportedVersion => {
                f.write_str("unsupported receipt version: use a v1 receipt")
            }
            Self::UnknownOutputScope => {
                f.write_str("unknown output scope: use scrubbed-preview-v1 or none")
            }
            Self::BadSignature => {
                f.write_str("receipt signature refused: re-issue it on the device")
            }
        }
    }
}

impl std::error::Error for ReceiptError {}

/// Validate every fact before a single byte is emitted. Refusals name the rule, never the value
/// that broke it.
fn validate(facts: &ReceiptFacts) -> Result<(), ReceiptError> {
    check_id(&facts.device_id)?;
    check_id(&facts.run_id)?;
    check_id(&facts.requested_by)?;

    if !(1..=8192).contains(&facts.command.len()) {
        return Err(ReceiptError::BadValue("command must be 1..=8192 bytes"));
    }
    if facts.args.len() > 32 {
        return Err(ReceiptError::BadValue("at most 32 args"));
    }
    for arg in &facts.args {
        if !(1..=4096).contains(&arg.len()) {
            return Err(ReceiptError::BadValue("each arg must be 1..=4096 bytes"));
        }
    }
    if let Some(digest) = &facts.output_sha256 {
        if digest.len() != 64
            || !digest
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(ReceiptError::BadValue(
                "output_sha256 must be 64 lowercase hex characters",
            ));
        }
    }
    if matches!(facts.output_scope, OutputScope::None) && facts.output_sha256.is_some() {
        return Err(ReceiptError::BadValue(
            "output_scope none requires output_sha256 none",
        ));
    }
    // The numeric fields are typed u64/i32: JSON numbers with a `+`, a leading zero or an
    // out-of-range i32 are refused by serde, and Rust's Display emits canonical decimal. There is
    // no stringly typed number to validate here; the tests pin the wire spelling.
    Ok(())
}

fn check_id(value: &str) -> Result<(), ReceiptError> {
    if !(1..=128).contains(&value.len())
        // Visible ASCII excludes controls (and space, which an id never needs).
        || !value.bytes().all(|b| (0x21..=0x7e).contains(&b))
    {
        return Err(ReceiptError::BadValue(
            "id must be 1..=128 visible ASCII bytes",
        ));
    }
    Ok(())
}

/// Append one `name=<byte-len>:<value>\n` record. `str::len` counts UTF-8 bytes, never characters,
/// and the value is written verbatim: a newline inside a command is consumed by its length, not
/// mistaken for a record boundary.
fn record(out: &mut String, name: &str, value: &str) {
    writeln!(out, "{}={}:{}", name, value.len(), value).expect("writing to a String cannot fail");
}

fn word(value: bool) -> &'static str {
    if value {
        "true"
    } else {
        "false"
    }
}

/// The single byte sequence both implementations sign. Fixed record order, no map iteration, and
/// a byte-length prefix on every value: two calls on the same facts are byte-identical.
pub fn canonical_message(facts: &ReceiptFacts) -> Result<String, ReceiptError> {
    validate(facts)?;

    let mut out = String::new();
    out.push_str(DOMAIN);
    out.push('\n');
    record(&mut out, "device", &facts.device_id);
    record(&mut out, "run", &facts.run_id);
    record(&mut out, "command", &facts.command);

    // The args record carries the count; exactly that many bare `<len>:<arg>` records follow it.
    let count = facts.args.len().to_string();
    record(&mut out, "args", &count);
    for arg in &facts.args {
        writeln!(out, "{}:{}", arg.len(), arg).expect("writing to a String cannot fail");
    }

    let exit = match facts.exit_code {
        Some(code) => code.to_string(),
        None => "none".to_owned(),
    };
    let digest = facts.output_sha256.as_deref().unwrap_or("none");
    record(&mut out, "exit", &exit);
    record(&mut out, "timed_out", word(facts.timed_out));
    record(&mut out, "duration_ms", &facts.duration_ms.to_string());
    record(&mut out, "started_at_ms", &facts.started_at_ms.to_string());
    record(&mut out, "stdout_bytes", &facts.stdout_bytes.to_string());
    record(&mut out, "stderr_bytes", &facts.stderr_bytes.to_string());
    record(&mut out, "output_sha256", digest);
    record(&mut out, "output_scope", facts.output_scope.as_wire());
    record(&mut out, "truncated", word(facts.truncated));
    record(&mut out, "requested_by", &facts.requested_by);
    record(&mut out, "issued_at_ms", &facts.issued_at_ms.to_string());
    Ok(out)
}

/// The only wire version this verifier understands. An envelope carrying any other value is
/// refused before a single fact is trusted.
const VERSION: u8 = 1;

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
fn derive_state(exit_code: Option<i32>, timed_out: bool) -> ReceiptState {
    match (exit_code, timed_out) {
        (Some(0), false) => ReceiptState::Succeeded,
        (Some(_), _) => ReceiptState::Failed,
        (None, true) => ReceiptState::TimedOut,
        (None, false) => ReceiptState::Unknown,
    }
}

const HEX: &[u8; 16] = b"0123456789abcdef";

/// Hex-encode bytes with lowercase digits only. This is the wire spelling of a signature.
fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        // The plan accepts either case on input; signatures we generate are always lowercase.
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Decode exactly 128 hex characters into 64 signature bytes. Length, alphabet and case are all
/// checked; a failure is reported as `BadSignature` without echoing the offending input.
fn decode_signature(text: &str) -> Option<[u8; 64]> {
    if text.len() != 128 {
        return None;
    }
    let (pairs, _remainder) = text.as_bytes().as_chunks::<2>();
    let mut out = [0u8; 64];
    for (slot, pair) in out.iter_mut().zip(pairs.iter()) {
        *slot = (hex_nibble(pair[0])? << 4) | hex_nibble(pair[1])?;
    }
    Some(out)
}

/// Sign the canonical bytes of `facts` with the device's Ed25519 seed. There is no clock, I/O or
/// randomness here: the same facts and key always produce the same envelope. Facts must be valid;
/// the caller (the device runtime) validates them before issuing a receipt.
pub fn sign(facts: &ReceiptFacts, key: &SigningKey) -> ReceiptEnvelope {
    let message = canonical_message(facts).expect("receipt facts must be valid before signing");
    let signature: Signature = key.sign(message.as_bytes());
    ReceiptEnvelope {
        v: VERSION,
        facts: facts.clone(),
        signature: hex_encode(&signature.to_bytes()),
    }
}

/// Verify an envelope offline and return an honest verdict. Checks run in a fixed order so the
/// result is deterministic: version, full-output claim, canonical facts, signature decoding, then
/// strict signature verification. No value from the envelope reaches a refusal message.
pub fn verify(
    envelope: &ReceiptEnvelope,
    key: &VerifyingKey,
) -> Result<ReceiptVerdict, ReceiptError> {
    if envelope.v != VERSION {
        return Err(ReceiptError::UnsupportedVersion);
    }

    // A digest alongside a `none` scope claims integrity over output that was never captured.
    // Refuse with the dedicated typed error before canonical validation can flatten it to BadValue.
    if matches!(envelope.facts.output_scope, OutputScope::None)
        && envelope.facts.output_sha256.is_some()
    {
        return Err(ReceiptError::UnknownOutputScope);
    }

    // Rebuild the exact bytes that were signed; malformed facts are refused by canonical_message.
    let message = canonical_message(&envelope.facts)?;

    let signature_bytes =
        decode_signature(&envelope.signature).ok_or(ReceiptError::BadSignature)?;
    let signature = Signature::from_bytes(&signature_bytes);

    // Strict verification rejects a non-canonical S component and weak/small-order keys, then
    // checks the signature over exactly the canonical message bytes.
    key.verify_strict(message.as_bytes(), &signature)
        .map_err(|_| ReceiptError::BadSignature)?;

    Ok(ReceiptVerdict {
        state: derive_state(envelope.facts.exit_code, envelope.facts.timed_out),
        signature_valid: true,
        // A preview scope permits a digest but does not assert one: `output_sha256 = none` is a
        // valid, signable fact set. Claim preview integrity only when a digest is actually present,
        // so no digest can never render a sentence saying something was digested.
        output_integrity: match (
            envelope.facts.output_scope,
            envelope.facts.output_sha256.is_some(),
        ) {
            (OutputScope::ScrubbedPreviewV1, true) => OutputIntegrity::PreviewOnly,
            _ => OutputIntegrity::None,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::{
        canonical_message, sign, verify, OutputIntegrity, OutputScope, ReceiptEnvelope,
        ReceiptError, ReceiptFacts, ReceiptState,
    };
    use ed25519_dalek::SigningKey;

    const DIGEST: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn key() -> SigningKey {
        SigningKey::from_bytes(&[0x5a; 32])
    }

    fn signed(facts: &ReceiptFacts) -> ReceiptEnvelope {
        sign(facts, &key())
    }

    fn facts() -> ReceiptFacts {
        ReceiptFacts {
            device_id: "aabbccdd".to_owned(),
            run_id: "run-7".to_owned(),
            command: "echo one\necho two".to_owned(),
            args: vec!["--flag".to_owned(), "value".to_owned()],
            exit_code: Some(0),
            timed_out: false,
            duration_ms: 12,
            started_at_ms: 1_700_000_000_123,
            stdout_bytes: 9,
            stderr_bytes: 0,
            output_sha256: Some(DIGEST.to_owned()),
            output_scope: OutputScope::ScrubbedPreviewV1,
            truncated: true,
            requested_by: "-".to_owned(),
            issued_at_ms: 1_700_000_000_456,
        }
    }

    fn facts_json_with_scope(scope: &str) -> String {
        let mut value = serde_json::to_value(facts()).expect("facts serialize");
        value["output_scope"] = serde_json::Value::String(scope.to_owned());
        value.to_string()
    }

    #[test]
    fn a_multiline_command_has_one_canonical_byte_sequence() {
        let mut facts = facts();
        facts.command = "echo one\necho two".to_owned();
        let bytes = canonical_message(&facts).expect("valid facts");
        assert!(bytes.starts_with("summrise-receipt-v1\n"));
        assert_eq!(bytes.matches("command=").count(), 1);
        assert_eq!(
            canonical_message(&facts).unwrap(),
            bytes,
            "no map-order drift"
        );
    }

    #[test]
    fn a_canonical_message_is_domain_separated_from_a_grant() {
        assert!(!canonical_message(&facts()).unwrap().contains("grant\n"));
    }

    #[test]
    fn an_unknown_output_scope_is_refused() {
        assert!(serde_json::from_str::<ReceiptFacts>(&facts_json_with_scope("full")).is_err());
    }

    #[test]
    fn a_control_character_in_an_id_is_refused() {
        let mut f = facts();
        f.run_id = "run\nid".to_owned();
        assert!(matches!(
            canonical_message(&f),
            Err(ReceiptError::BadValue(_))
        ));
    }

    #[test]
    fn a_fact_over_the_length_cap_is_refused() {
        let mut f = facts();
        f.command = "x".repeat(8193);
        assert!(matches!(
            canonical_message(&f),
            Err(ReceiptError::BadValue(_))
        ));
    }

    #[test]
    fn the_canonical_message_pins_every_record_in_order() {
        let expected = concat!(
            "summrise-receipt-v1\n",
            "device=8:aabbccdd\n",
            "run=5:run-7\n",
            "command=17:echo one\necho two\n",
            "args=1:2\n",
            "6:--flag\n",
            "5:value\n",
            "exit=1:0\n",
            "timed_out=5:false\n",
            "duration_ms=2:12\n",
            "started_at_ms=13:1700000000123\n",
            "stdout_bytes=1:9\n",
            "stderr_bytes=1:0\n",
            "output_sha256=64:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\n",
            "output_scope=19:scrubbed-preview-v1\n",
            "truncated=4:true\n",
            "requested_by=1:-\n",
            "issued_at_ms=13:1700000000456\n",
        );
        assert_eq!(canonical_message(&facts()).unwrap(), expected);
    }

    #[test]
    fn a_multibyte_value_is_length_prefixed_in_bytes_not_characters() {
        let mut f = facts();
        // 6 characters, 9 UTF-8 bytes: c(1) a(1) f(1) é(2) space(1) ☕(3).
        f.command = "café ☕".to_owned();
        let msg = canonical_message(&f).unwrap();
        assert!(msg.contains("command=9:café ☕\n"));
    }

    #[test]
    fn zero_arguments_emit_a_zero_count_and_no_argument_records() {
        let mut f = facts();
        f.args.clear();
        let msg = canonical_message(&f).unwrap();
        let after_command = msg
            .split("command=17:echo one\necho two\n")
            .nth(1)
            .expect("command record present");
        assert!(after_command.starts_with("args=1:0\nexit=1:0\n"));
    }

    #[test]
    fn the_32nd_argument_is_allowed_and_the_33rd_is_refused() {
        let mut f = facts();
        f.args = (0..32).map(|i| format!("a{i}")).collect();
        assert!(canonical_message(&f).is_ok());
        f.args.push("a32".to_owned());
        assert!(matches!(
            canonical_message(&f),
            Err(ReceiptError::BadValue(_))
        ));
    }

    #[test]
    fn a_4096_byte_argument_is_allowed_and_4097_is_refused() {
        let mut f = facts();
        f.args = vec!["x".repeat(4096)];
        assert!(canonical_message(&f).is_ok());
        f.args = vec!["x".repeat(4097)];
        assert!(matches!(
            canonical_message(&f),
            Err(ReceiptError::BadValue(_))
        ));
    }

    #[test]
    fn an_empty_argument_is_refused() {
        let mut f = facts();
        f.args = vec![String::new()];
        assert!(matches!(
            canonical_message(&f),
            Err(ReceiptError::BadValue(_))
        ));
    }

    #[test]
    fn id_bounds_are_1_to_128_visible_ascii() {
        let mut f = facts();
        f.device_id.clear();
        assert!(matches!(
            canonical_message(&f),
            Err(ReceiptError::BadValue(_))
        ));
        f.device_id = "a".repeat(128);
        assert!(canonical_message(&f).is_ok());
        f.device_id = "a".repeat(129);
        assert!(matches!(
            canonical_message(&f),
            Err(ReceiptError::BadValue(_))
        ));
        f.device_id = "café".to_owned();
        assert!(matches!(
            canonical_message(&f),
            Err(ReceiptError::BadValue(_))
        ));

        // requested_by is an identity too, not a free-text field.
        let mut g = facts();
        g.requested_by.clear();
        assert!(matches!(
            canonical_message(&g),
            Err(ReceiptError::BadValue(_))
        ));
    }

    #[test]
    fn command_bounds_are_1_to_8192_bytes() {
        let mut f = facts();
        f.command.clear();
        assert!(matches!(
            canonical_message(&f),
            Err(ReceiptError::BadValue(_))
        ));
        f.command = "x".repeat(8192);
        assert!(canonical_message(&f).is_ok());
        f.command = "x".repeat(8193);
        assert!(matches!(
            canonical_message(&f),
            Err(ReceiptError::BadValue(_))
        ));
    }

    #[test]
    fn a_none_scope_requires_no_digest() {
        let mut f = facts();
        f.output_scope = OutputScope::None;
        assert!(matches!(
            canonical_message(&f),
            Err(ReceiptError::BadValue(_))
        ));
        f.output_sha256 = None;
        let msg = canonical_message(&f).unwrap();
        assert!(msg.contains("output_sha256=4:none\n"));
        assert!(msg.contains("output_scope=4:none\n"));
    }

    #[test]
    fn a_scrubbed_scope_without_a_digest_is_not_rejected_by_this_rule() {
        // The plan requires only `scope == None => digest == None`, not the converse.
        let mut f = facts();
        f.output_sha256 = None;
        assert!(canonical_message(&f).is_ok());
    }

    #[test]
    fn a_digest_must_be_64_lowercase_hex_characters() {
        let mut f = facts();
        for bad in [
            "A".repeat(64),
            "g".repeat(64),
            "0".repeat(63),
            "0".repeat(65),
        ] {
            f.output_sha256 = Some(bad);
            assert!(matches!(
                canonical_message(&f),
                Err(ReceiptError::BadValue(_))
            ));
        }
        f.output_sha256 = Some("0".repeat(64));
        assert!(canonical_message(&f).is_ok());
    }

    #[test]
    fn an_unknown_exit_is_none_and_a_negative_exit_is_canonical_decimal() {
        let mut f = facts();
        f.exit_code = None;
        f.timed_out = true;
        let msg = canonical_message(&f).unwrap();
        assert!(msg.contains("exit=4:none\n"));
        assert!(msg.contains("timed_out=4:true\n"));

        f.exit_code = Some(-9);
        f.timed_out = false;
        let msg = canonical_message(&f).unwrap();
        assert!(msg.contains("exit=2:-9\n"));
        assert!(!msg.contains("exit=+"));
        assert!(!msg.contains("exit=2:-09"));
    }

    #[test]
    fn unknown_fields_are_refused_by_serde() {
        let mut json = serde_json::to_value(facts()).expect("facts serialize");
        json["unexpected"] = serde_json::Value::Bool(true);
        assert!(serde_json::from_value::<ReceiptFacts>(json).is_err());
    }

    #[test]
    fn non_canonical_numbers_are_refused_by_serde() {
        let base = facts_json_with_scope("scrubbed-preview-v1");
        let mut v: serde_json::Value = serde_json::from_str(&base).unwrap();
        v["exit_code"] = serde_json::Value::from(i64::from(i32::MAX) + 1);
        assert!(serde_json::from_value::<ReceiptFacts>(v).is_err());

        for bad in ["+12", "012", " 12"] {
            let mut v: serde_json::Value = serde_json::from_str(&base).unwrap();
            v["duration_ms"] = serde_json::Value::String(bad.to_owned());
            assert!(serde_json::from_value::<ReceiptFacts>(v).is_err());
        }
    }

    #[test]
    fn a_bad_value_error_never_echoes_the_offending_value() {
        let mut f = facts();
        // A path-shaped value that is also over the cap, so it really is refused.
        f.device_id = format!("/home/zss/secret-token/{}", "x".repeat(200));
        let err = canonical_message(&f).expect_err("id refused").to_string();
        assert!(!err.contains("secret-token"));
        assert!(!err.contains("/home"));
    }

    // ---- Task 2: signing, verification and honest verdict wording ----

    #[test]
    fn a_tampered_command_fails_verification() {
        let mut envelope = signed(&facts());
        envelope.facts.command.push('!');
        assert_eq!(
            verify(&envelope, &key().verifying_key()).unwrap_err(),
            ReceiptError::BadSignature
        );
    }

    #[test]
    fn a_tampered_exit_code_fails_verification() {
        let mut envelope = signed(&facts());
        envelope.facts.exit_code = Some(1);
        assert_eq!(
            verify(&envelope, &key().verifying_key()).unwrap_err(),
            ReceiptError::BadSignature
        );
    }

    #[test]
    fn a_signature_from_another_key_fails() {
        let envelope = signed(&facts());
        let other = SigningKey::from_bytes(&[0x11; 32]);
        assert_eq!(
            verify(&envelope, &other.verifying_key()).unwrap_err(),
            ReceiptError::BadSignature
        );
    }

    #[test]
    fn a_valid_unknown_receipt_never_renders_success() {
        let mut f = facts();
        f.exit_code = None;
        f.timed_out = false;
        let verdict = verify(&signed(&f), &key().verifying_key()).unwrap();
        assert_eq!(verdict.state, ReceiptState::Unknown);
        assert!(verdict.signature_valid);
        let sentence = verdict.sentence();
        assert!(!sentence.to_lowercase().contains("succeeded"), "{sentence}");
        assert!(sentence.contains("not confirmed"), "{sentence}");
    }

    #[test]
    fn a_full_output_digest_claim_is_refused() {
        // A digest is present while the scope says nothing was captured: an attempt to claim full
        // output integrity. The envelope is built by hand because `sign` refuses invalid facts.
        let mut f = facts();
        f.output_scope = OutputScope::None;
        let envelope = ReceiptEnvelope {
            v: 1,
            facts: f,
            signature: "0".repeat(128),
        };
        assert_eq!(
            verify(&envelope, &key().verifying_key()).unwrap_err(),
            ReceiptError::UnknownOutputScope
        );
    }

    #[test]
    fn an_envelope_with_an_extra_field_is_refused() {
        let mut json = serde_json::to_value(signed(&facts())).expect("envelope serializes");
        json["unexpected"] = serde_json::Value::Bool(true);
        assert!(serde_json::from_value::<ReceiptEnvelope>(json).is_err());
    }

    #[test]
    fn an_unsupported_envelope_version_is_refused() {
        let mut envelope = signed(&facts());
        envelope.v = 2;
        assert_eq!(
            verify(&envelope, &key().verifying_key()).unwrap_err(),
            ReceiptError::UnsupportedVersion
        );
    }

    #[test]
    fn an_unsigned_envelope_is_refused() {
        let mut envelope = signed(&facts());
        envelope.signature.clear();
        assert_eq!(
            verify(&envelope, &key().verifying_key()).unwrap_err(),
            ReceiptError::BadSignature
        );
    }

    #[test]
    fn a_non_hex_or_short_signature_is_refused() {
        let mut envelope = signed(&facts());
        envelope.signature = "z".repeat(128);
        assert_eq!(
            verify(&envelope, &key().verifying_key()).unwrap_err(),
            ReceiptError::BadSignature
        );
        envelope.signature = "ab".repeat(63);
        assert_eq!(
            verify(&envelope, &key().verifying_key()).unwrap_err(),
            ReceiptError::BadSignature
        );
    }

    #[test]
    fn a_timed_out_receipt_never_renders_success() {
        let mut f = facts();
        f.exit_code = None;
        f.timed_out = true;
        let verdict = verify(&signed(&f), &key().verifying_key()).unwrap();
        assert_eq!(verdict.state, ReceiptState::TimedOut);
        assert!(!verdict.sentence().to_lowercase().contains("succeeded"));
        assert!(verdict.sentence().to_lowercase().contains("timed out"));
    }

    #[test]
    fn a_nonzero_exit_receipt_renders_failed() {
        let mut f = facts();
        f.exit_code = Some(7);
        let verdict = verify(&signed(&f), &key().verifying_key()).unwrap();
        assert_eq!(verdict.state, ReceiptState::Failed);
    }

    #[test]
    fn a_succeeded_receipt_says_so_because_the_signature_and_exit_are_valid() {
        let verdict = verify(&signed(&facts()), &key().verifying_key()).unwrap();
        assert_eq!(verdict.state, ReceiptState::Succeeded);
        let sentence = verdict.sentence();
        assert!(sentence.to_lowercase().contains("succeeded"), "{sentence}");
        assert!(sentence.to_lowercase().contains("signature"), "{sentence}");
    }

    #[test]
    fn a_scrubbed_preview_receipt_claims_only_a_bounded_preview() {
        let verdict = verify(&signed(&facts()), &key().verifying_key()).unwrap();
        assert_eq!(verdict.output_integrity, OutputIntegrity::PreviewOnly);
        let sentence = verdict.sentence();
        assert!(sentence.contains("preview"), "{sentence}");
        assert!(sentence.contains("was digested"), "{sentence}");
        assert!(sentence.contains("not claimed"), "{sentence}");
    }

    #[test]
    fn a_scrubbed_preview_without_a_digest_claims_no_output_integrity() {
        // T1 enforces only `scope == none => digest == none`; a preview scope with no digest is a
        // valid, signable fact set. With no digest nothing was digested, so the honest verdict is
        // `None` and the sentence must not claim a bounded preview was digested.
        let mut f = facts();
        f.output_sha256 = None;
        let verdict =
            verify(&signed(&f), &key().verifying_key()).expect("signed envelope verifies");
        assert_eq!(verdict.output_integrity, OutputIntegrity::None);
        let sentence = verdict.sentence();
        assert!(!sentence.contains("was digested"), "{sentence}");
        assert!(
            sentence.contains("No output digest was recorded"),
            "{sentence}"
        );
    }

    #[test]
    fn a_no_output_receipt_claims_no_output_integrity() {
        let mut f = facts();
        f.output_scope = OutputScope::None;
        f.output_sha256 = None;
        let verdict = verify(&signed(&f), &key().verifying_key()).unwrap();
        assert_eq!(verdict.output_integrity, OutputIntegrity::None);
        assert!(
            verdict.sentence().contains("no output"),
            "{}",
            verdict.sentence()
        );
    }

    #[test]
    fn a_timed_out_zero_exit_is_never_reported_as_success() {
        // Fail closed: a contradictory "exit 0 but timed out" is Some(n), so it is Failed, not
        // Succeeded (the pure rule requires Some(0) AND !timed_out for success).
        let mut f = facts();
        f.exit_code = Some(0);
        f.timed_out = true;
        let verdict = verify(&signed(&f), &key().verifying_key()).unwrap();
        assert_eq!(verdict.state, ReceiptState::Failed);
        assert!(!verdict.sentence().to_lowercase().contains("succeeded"));
    }

    #[test]
    fn a_verdict_sentence_never_echoes_the_command_or_a_path() {
        let mut f = facts();
        f.command = "cat /home/zss/secret-token Bearer abc".to_owned();
        let sentence = verify(&signed(&f), &key().verifying_key())
            .unwrap()
            .sentence();
        assert!(!sentence.contains("secret-token"), "{sentence}");
        assert!(!sentence.contains("/home"), "{sentence}");
        assert!(!sentence.contains("Bearer"), "{sentence}");
    }

    #[test]
    fn verification_is_deterministic() {
        let envelope = signed(&facts());
        let a = verify(&envelope, &key().verifying_key()).unwrap();
        let b = verify(&envelope, &key().verifying_key()).unwrap();
        assert_eq!(a.state, b.state);
        assert_eq!(a.output_integrity, b.output_integrity);
        assert_eq!(a.sentence(), b.sentence());
    }

    #[test]
    fn a_signed_envelope_uses_version_one_and_lowercase_hex() {
        let envelope = signed(&facts());
        assert_eq!(envelope.v, 1);
        assert_eq!(envelope.signature.len(), 128);
        assert!(envelope
            .signature
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
    }

    #[test]
    fn an_uppercase_signature_hex_is_accepted_on_input() {
        let mut envelope = signed(&facts());
        envelope.signature.make_ascii_uppercase();
        assert_eq!(
            verify(&envelope, &key().verifying_key()).unwrap().state,
            ReceiptState::Succeeded
        );
    }

    #[test]
    fn a_signed_envelope_round_trips_through_json() {
        let envelope = signed(&facts());
        let json = serde_json::to_string(&envelope).expect("envelope serializes");
        let back: ReceiptEnvelope = serde_json::from_str(&json).expect("envelope parses");
        assert_eq!(back, envelope);
        assert_eq!(
            verify(&back, &key().verifying_key()).unwrap().state,
            ReceiptState::Succeeded
        );
    }
}
