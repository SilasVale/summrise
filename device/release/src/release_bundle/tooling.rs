//! Tooling pins and their validation: `release_bundle/tooling.rs`.
//!
//! Split from `release_bundle.rs`: the bodies are unchanged and the parent imports the
//! helpers the metadata, verify, stage and authority commands read.

use super::*;

pub(super) struct Tooling {
    cli: Record,
    source: BTreeMap<String, String>,
}

pub(super) fn tooling_of(bundle: &BundleArgs) -> Result<Tooling> {
    Ok(Tooling {
        cli: cli_pin(&bundle.signer)?,
        source: source_pins(&bundle.release_source_root)?,
    })
}

pub(super) fn tooling_value(tooling: &Tooling) -> Value {
    let mut source = Map::new();
    for (name, sha) in &tooling.source {
        source.insert(name.clone(), Value::String(sha.clone()));
    }
    let mut map = Map::new();
    map.insert("cli".to_string(), tooling.cli.to_value());
    map.insert("source".to_string(), Value::Object(source));
    Value::Object(map)
}

const PAIR_MESSAGE: &str =
    "the signing CLI pin must be given as a pair: --expected-cli-sha256 and \
     --expected-cli-bytes are both required, or both omitted";

fn check_pin_pair(sha: &Option<String>, bytes: &Option<String>) -> Result<()> {
    require(sha.is_none() == bytes.is_none(), PAIR_MESSAGE)
}

pub(super) fn is_lower_hex(text: &str, len: usize) -> bool {
    text.len() == len
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Python `int()` acceptance for the byte-length pin, normalized to a decimal string (no sign,
/// no leading zeros). `None` means "not a positive integer" in the Python helper's sense.
fn positive_int_normalized(text: &str) -> Option<String> {
    let trimmed = text.trim();
    let (negative, digits) = match trimmed.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, trimmed.strip_prefix('+').unwrap_or(trimmed)),
    };
    if digits.is_empty()
        || digits.starts_with('_')
        || digits.ends_with('_')
        || digits.contains("__")
        || !digits.bytes().all(|b| b.is_ascii_digit() || b == b'_')
    {
        return None;
    }
    let plain: String = digits.chars().filter(|c| *c != '_').collect();
    if plain.bytes().all(|b| b == b'0') {
        return None; // zero is not positive (Python: size > 0)
    }
    if negative {
        return None;
    }
    Some(plain.trim_start_matches('0').to_string())
}

fn check_pin_format(sha: &Option<String>, bytes: &Option<String>) -> Result<()> {
    if let (Some(sha), Some(bytes)) = (sha, bytes) {
        require(
            is_lower_hex(sha, 64),
            "the named signing CLI sha256 is not a lowercase 64-hex digest",
        )?;
        require(
            positive_int_normalized(bytes).is_some(),
            "the named signing CLI byte length is not a positive integer",
        )?;
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PinRole {
    Reader,
    Writer,
}

pub(super) fn require_cli_pin_pair(bundle: &BundleArgs, role: PinRole) -> Result<()> {
    let sha = &bundle.expected_cli_sha256;
    let bytes = &bundle.expected_cli_bytes;
    check_pin_pair(sha, bytes)?;
    require(
        sha.is_none() || role == PinRole::Reader,
        "a named signing CLI pin belongs to the reader; the writer records the CLI it uses",
    )?;
    check_pin_format(sha, bytes)
}

pub(super) fn expected_tooling(bundle: &BundleArgs) -> Result<Value> {
    check_pin_pair(&bundle.expected_cli_sha256, &bundle.expected_cli_bytes)?;
    let mut expected = tooling_value(&tooling_of(bundle)?);
    if let (Some(sha), Some(bytes)) = (&bundle.expected_cli_sha256, &bundle.expected_cli_bytes) {
        check_pin_format(&bundle.expected_cli_sha256, &bundle.expected_cli_bytes)?;
        let normalized = positive_int_normalized(bytes).unwrap_or_default();
        let bytes_value = normalized
            .parse::<u64>()
            .map(Value::from)
            .unwrap_or_else(|_| Value::String(normalized));
        let mut cli = Map::new();
        cli.insert("bytes".to_string(), bytes_value);
        cli.insert("sha256".to_string(), Value::String(sha.clone()));
        expected["cli"] = Value::Object(cli);
    }
    Ok(expected)
}
