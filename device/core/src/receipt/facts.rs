//! The receipt facts: what a receipt says, the validation of each field, and the canonical
//! message that is signed and verified.
//!
//! Split from `receipt.rs` (first cut). `super::*` brings the parent imports.

use super::*;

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
