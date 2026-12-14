//! Verifying a receipt offline: the refusal type, the arguments, the device key, the bounded
//! read, the verdict and its two renderings.
//!
//! Split from `summrise-receipt.rs` (second cut). `super::*` brings the parent imports.

use super::*;

/// A `verify` refusal. Every rendered message is a fixed string: a receipt or key problem names
/// the next action, and neither a path nor a byte from the receipt can reach the terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VerifyError {
    /// The envelope is malformed, unsupported, or no longer bears a valid signature.
    Receipt,
    /// The caller's public key is malformed or does not match the receipt's device.
    Key,
    /// The command line was not usable.
    Usage(&'static str),
    /// The caller-chosen receipt file could not be read.
    Io(&'static str),
}

impl fmt::Display for VerifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Receipt => f.write_str(VERIFY_REISSUE),
            Self::Key => f.write_str(VERIFY_CHECK_KEY),
            Self::Usage(reason) => f.write_str(reason),
            Self::Io(reason) => write!(f, "I/O error: {reason}"),
        }
    }
}

pub(crate) struct VerifyArgs {
    pub(crate) receipt: PathBuf,
    pub(crate) device: String,
    pub(crate) json: bool,
}

pub(crate) fn parse_verify_args(argv: &[String]) -> Result<VerifyArgs, VerifyError> {
    if argv.first().map(String::as_str) != Some("verify") {
        return Err(VerifyError::Usage(VERIFY_USAGE));
    }
    let mut receipt = None;
    let mut device = None;
    let mut json = false;
    let mut index = 1;
    while index < argv.len() {
        match argv[index].as_str() {
            "--json" if !json => {
                json = true;
                index += 1;
            }
            "--receipt" if receipt.is_none() => {
                let value = argv
                    .get(index + 1)
                    .ok_or(VerifyError::Usage(VERIFY_USAGE))?;
                receipt = Some(PathBuf::from(value));
                index += 2;
            }
            "--device" if device.is_none() => {
                let value = argv
                    .get(index + 1)
                    .ok_or(VerifyError::Usage(VERIFY_USAGE))?;
                device = Some(value.clone());
                index += 2;
            }
            _ => return Err(VerifyError::Usage(VERIFY_USAGE)),
        }
    }
    Ok(VerifyArgs {
        receipt: receipt.ok_or(VerifyError::Usage(VERIFY_USAGE))?,
        device: device.ok_or(VerifyError::Usage(VERIFY_USAGE))?,
        json,
    })
}

/// The verifying key is the device id the caller supplies: 64 lowercase hex characters of the
/// Ed25519 **public** half. No key file is read, no download and no trust-on-first-use; a bad or
/// off-curve key is a key refusal, never an invented identity.
fn decode_device_key(text: &str) -> Result<VerifyingKey, VerifyError> {
    if text.len() != 64
        || !text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(VerifyError::Key);
    }
    let bytes = hex_decode(text).map_err(|_| VerifyError::Key)?;
    let public: [u8; 32] = bytes.try_into().map_err(|_| VerifyError::Key)?;
    VerifyingKey::from_bytes(&public).map_err(|_| VerifyError::Key)
}

/// Read a caller-chosen receipt with a hard 1 MiB cap. One extra byte is read as a sentinel:
/// exactly at the cap is accepted, one byte over is a typed refusal, and an over-cap file is never
/// truncated or parsed. Open, read, UTF-8 decode and over-cap failures never embed the path or a
/// raw byte in the error — every reason is a `&'static str`.
pub(crate) fn read_capped(path: &Path) -> Result<String, VerifyError> {
    let file = File::open(path).map_err(|_| VerifyError::Io(VERIFY_READ_IO))?;
    let mut bytes = Vec::new();
    file.take(RECEIPT_READ_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| VerifyError::Io(VERIFY_READ_IO))?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > RECEIPT_READ_BYTES {
        return Err(VerifyError::Io(VERIFY_TOO_LARGE));
    }
    String::from_utf8(bytes).map_err(|_| VerifyError::Io(VERIFY_READ_IO))
}

/// Parse, then verify. An unknown field in the envelope or its facts is a refusal before any
/// value is trusted. The device id chooses the honest next action: a mismatch means the caller
/// presented the wrong key; a matching id with a failing signature means the receipt changed.
pub(crate) fn verify_receipt(
    args: &VerifyArgs,
) -> Result<(ReceiptVerdict, ReceiptEnvelope), VerifyError> {
    let text = read_capped(&args.receipt)?;
    let envelope: ReceiptEnvelope =
        serde_json::from_str(&text).map_err(|_| VerifyError::Receipt)?;
    let key = decode_device_key(&args.device)?;
    let verdict = core_verify(&envelope, &key).map_err(|_| {
        if envelope.facts.device_id == args.device {
            VerifyError::Receipt
        } else {
            VerifyError::Key
        }
    })?;
    Ok((verdict, envelope))
}

fn state_name(state: ReceiptState) -> &'static str {
    match state {
        ReceiptState::Succeeded => "succeeded",
        ReceiptState::Failed => "failed",
        ReceiptState::TimedOut => "timed_out",
        ReceiptState::Unknown => "unknown",
    }
}

fn integrity_name(integrity: OutputIntegrity) -> &'static str {
    match integrity {
        OutputIntegrity::PreviewOnly => "preview-only",
        OutputIntegrity::None => "none",
    }
}

/// The complete success field set: the verdict sentence plus the six named fields. Neither the
/// command, the args, the preview digest nor any output body is interpolated here. `device_id`
/// and `run_id` are core-validated visible-ASCII ids; `signature` is the boolean verdict word,
/// never the raw signature bytes.
pub(crate) fn render_text(verdict: &ReceiptVerdict, envelope: &ReceiptEnvelope) -> String {
    format!(
        "{}\nstate: {}\nsignature: valid\ndevice_id: {}\nrun_id: {}\noutput_integrity: {}\nauthorization: not-recorded-v1; see the audit",
        verdict.sentence(),
        state_name(verdict.state),
        envelope.facts.device_id,
        envelope.facts.run_id,
        integrity_name(verdict.output_integrity),
    )
}

/// The same fields as one JSON object, with the sentence under `verdict`.
pub(crate) fn render_json(verdict: &ReceiptVerdict, envelope: &ReceiptEnvelope) -> String {
    serde_json::json!({
        "verdict": verdict.sentence(),
        "state": state_name(verdict.state),
        "signature": "valid",
        "device_id": envelope.facts.device_id,
        "run_id": envelope.facts.run_id,
        "output_integrity": integrity_name(verdict.output_integrity),
        "authorization": "not-recorded-v1; see the audit",
    })
    .to_string()
}

pub(crate) fn verify_exit_code(error: &VerifyError) -> i32 {
    match error {
        VerifyError::Usage(_) | VerifyError::Io(_) => 2,
        VerifyError::Receipt | VerifyError::Key => 1,
    }
}
