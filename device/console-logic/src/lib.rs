//! console-logic — the console page's pure decisions, in Rust, compiled to wasm.
//!
//! The page is React for rendering; the decisions are Rust. This crate is the seam: the functions
//! here are MIRRORS of the TypeScript they replace, including JS's UTF-16 `slice` and `Math.round`
//! semantics, because a mirror that answers differently at a boundary is not a mirror.
//!
//! The first family is formatting: ids, ages and the sentence a reconnected link gets. The second
//! family is the entry-identity gate (the pure half of `entryIdentity.ts`): document validation,
//! the canonical signed message, host normalization, pin parsing and the trust-on-first-use
//! decision. The rule for adding more is the same — a function that has no DOM, no fetch and no
//! clock of its own. Fetching the document, minting the nonce, WebCrypto verification, `URL`
//! host parsing and storage all stay in the TypeScript shell; everything decided from those
//! inputs is decided here, including the exact blocked sentences.

use wasm_bindgen::prelude::*;
use serde_json::{json, Map, Value};

/// The first twelve UTF-16 code units of an id, with an ellipsis only when something was cut.
///
/// JS `id.slice(0, 12)` counts UTF-16 units, not Unicode scalars. A device id is 64 hex characters,
/// so the distinction never matters in practice; it is still implemented exactly, because a mirror
/// that only matches on the easy input is a guess.
#[wasm_bindgen]
pub fn short_id(id: &str) -> String {
    let units: Vec<u16> = id.encode_utf16().collect();
    if units.len() > 12 {
        let mut out = String::from_utf16_lossy(&units[..12]);
        out.push('…');
        out
    } else {
        id.to_string()
    }
}

/// How long ago a device was last seen, in the fleet's one vocabulary.
///
/// `ms` is NaN for "never" (the page maps its null to NaN at the seam), because a wasm-bindgen
/// `Option<f64>` would answer `None` for a legitimate 0 as well.
#[wasm_bindgen]
pub fn age(ms: f64, now_ms: f64) -> String {
    if !ms.is_finite() {
        return "never".to_string();
    }
    let seconds = ((now_ms - ms) / 1000.0).round().max(0.0);
    if seconds < 60.0 {
        return format!("{}s ago", seconds as i64);
    }
    let minutes = (seconds / 60.0).round();
    if minutes < 60.0 {
        return format!("{}m ago", minutes as i64);
    }
    format!("{}h ago", (minutes / 60.0).round() as i64)
}

/// The one sentence both surfaces use for a link that came back.
#[wasm_bindgen]
pub fn retry_sentence(attempts: u32, reason: &str) -> String {
    let noun = if attempts == 1 {
        "failed attempt"
    } else {
        "failed attempts"
    };
    let base = format!("reconnected after {attempts} {noun}");
    if reason.is_empty() {
        base
    } else {
        format!("{base} — {reason}")
    }
}

// ── Entry identity (brief C3-7 web half; the pure decisions of entryIdentity.ts) ──────────────
//
// The TypeScript shell (`device/console/web/src/entryIdentity.ts`) keeps every side effect: the
// fetch, nonce minting, WebCrypto Ed25519, `URL` hostname parsing and `localStorage`. What it
// used to decide itself — is this document well-formed for this nonce and host, is this nonce
// usable, did the signature outcome block, does the presented pin match the stored one — is
// decided here. The shell hands over JSON text (`JSON.stringify` of the `response.json()` value,
// which is exactly the value the old validator saw) and plain fields, and receives JSON text
// back; `logic.ts` parses it. Working on `serde_json::Value` mirrors the JS `unknown` the old
// `validateDocument` received: every `typeof`/`Array.isArray` check below is a `Value` match.

/// The schema string of the C3-1 identity document; also the first signed line.
const ENTRY_IDENTITY_SCHEMA: &str = "entry.identity.v1";

const CODE_INVALID: &str = "entry_identity_invalid";
const CODE_PIN_MISMATCH: &str = "entry_identity_pin_mismatch";

/// `Number.MAX_SAFE_INTEGER`: the largest `issued_at_ms` JS calls a safe integer.
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

/// The pin stored per origin.
#[derive(Debug, Clone, PartialEq, Eq)]
struct EntryPin {
    device_id: String,
    spki_sha256: Option<String>,
}

/// A document that passed every shape, host and nonce check, with its pin and signed bytes.
struct ValidatedDocument {
    document: Value,
    pin: EntryPin,
    canonical_message: String,
}

/// What the pin decision tells the shell to do next.
enum PinDecision {
    /// No stored pin: the shell stores the presented one (TOFU first visit).
    StoreFirstVisit,
    /// The stored pin matches the presented one.
    OkExisting,
    /// A blocked verdict value.
    Blocked(Value),
}

fn blocked_value(code: &str, sentence: &str, device_id: Option<&str>) -> Value {
    json!({
        "status": "blocked",
        "code": code,
        "message": format!("{code}: {sentence}"),
        "deviceId": device_id,
    })
}

fn pin_value(pin: &EntryPin) -> Value {
    json!({ "device_id": pin.device_id, "spki_sha256": pin.spki_sha256 })
}

fn to_json_string(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "null".to_string())
}

fn is_lower_hex_len(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_hex64(s: &str) -> bool {
    is_lower_hex_len(s, 64)
}

fn is_hex128(s: &str) -> bool {
    is_lower_hex_len(s, 128)
}

/// Whether `c` is in JS `String.prototype.trim`'s set (WhiteSpace + line terminators + FEFF).
/// Rust's `trim` follows Unicode's White_Space property, which lacks U+FEFF; the JS set is the
/// one the old validator used, so it is spelled out here.
fn is_js_whitespace(c: char) -> bool {
    matches!(
        c,
        '\t'..='\r'
            | ' '
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
            | '\u{FEFF}'
    )
}

fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_whitespace)
}

/// Normalize a presented host the way the door normalizes `Host`: port stripped, brackets off,
/// lowercase. Mirrors the old `normalizeHost` branch for branch, including the single-colon
/// port rule (a bare IPv6 literal keeps its colons).
fn normalize_host(value: &str) -> String {
    let trimmed = js_trim(value);
    let bare: &str = if trimmed.starts_with('[') {
        match trimmed.find(']') {
            Some(end) => &trimmed[1..end],
            None => trimmed,
        }
    } else {
        trimmed
    };
    let without_port: &str = match bare.rfind(':') {
        Some(colon)
            if colon > 0
                && !bare[..colon].contains(':')
                && !bare[colon + 1..].is_empty()
                && bare[colon + 1..].bytes().all(|b| b.is_ascii_digit()) =>
        {
            &bare[..colon]
        }
        _ => bare,
    };
    // JS `toLowerCase` is the Unicode full lowercase mapping; Rust `to_lowercase` is too.
    without_port.to_lowercase()
}

/// The exact bytes the device signs: schema and fields newline-joined in the brief's literal
/// order, SPKI line empty in proxy mode. `issued_at_ms` arrives as text because the TS shell
/// formats the JS number (`String(n)`) before the join — number formatting is a JS semantic,
/// the join is the decision. The validated path below formats its own safe integer, which
/// `String(safeInteger)` renders identically.
fn canonical_message(
    device_id: &str,
    mode: &str,
    spki_sha256: Option<&str>,
    host: &str,
    nonce: &str,
    issued_at_ms: &str,
) -> String {
    [
        ENTRY_IDENTITY_SCHEMA,
        device_id,
        mode,
        spki_sha256.unwrap_or(""),
        host,
        nonce,
        issued_at_ms,
    ]
    .join("\n")
}

/// JS `typeof n === "number" && Number.isSafeInteger(n) && n >= 0`, as the exact integer.
/// JSON text the old code saw had already been through JS `JSON.parse`, so a literal above
/// 2^53 arrives here pre-rounded and fails the safe bound exactly as it failed there.
fn nonneg_safe_integer(value: &Value) -> Option<u64> {
    let number = value.as_number()?;
    if let Some(i) = number.as_i64() {
        return if i >= 0 && (i as u64) <= MAX_SAFE_INTEGER {
            Some(i as u64)
        } else {
            None
        };
    }
    if let Some(u) = number.as_u64() {
        return if u <= MAX_SAFE_INTEGER { Some(u) } else { None };
    }
    let f = number.as_f64()?;
    if f.is_finite() && f.fract() == 0.0 && f >= 0.0 && f <= MAX_SAFE_INTEGER as f64 {
        Some(f as u64)
    } else {
        None
    }
}

/// Parse a stored pin, or `None` when absent or malformed. Only the exact stored shape
/// re-enters; extra fields are ignored, as they were when JS read the object.
fn parse_pin_value(raw: &Value) -> Option<EntryPin> {
    let candidate: &Map<String, Value> = raw.as_object()?;
    let device_id = candidate
        .get("device_id")
        .and_then(Value::as_str)
        .filter(|s| is_hex64(s))?
        .to_string();
    let spki_sha256 = match candidate.get("spki_sha256") {
        Some(Value::Null) => None,
        Some(Value::String(s)) if is_hex64(s) => Some(s.clone()),
        _ => return None,
    };
    Some(EntryPin { device_id, spki_sha256 })
}

fn parse_pin_str(raw: &str) -> Option<EntryPin> {
    if raw.is_empty() {
        return None;
    }
    let parsed: Value = serde_json::from_str(raw).ok()?;
    parse_pin_value(&parsed)
}

/// The document's shape, or a blocked verdict naming the first thing wrong. Every field the
/// signature binds is type-checked before canonicalization, in the old validator's order, so
/// malformed input never reaches the verifier and the first defect is the one named.
fn validate_document(
    raw: &Value,
    expected_nonce: &str,
    expected_host: &str,
) -> Result<ValidatedDocument, Value> {
    let invalid = |sentence: &str, device_id: Option<&str>| blocked_value(CODE_INVALID, sentence, device_id);
    let Some(candidate) = raw.as_object() else {
        return Err(invalid("the identity document is not an object", None));
    };
    let device_id_candidate: Option<&str> = candidate
        .get("device_id")
        .and_then(Value::as_str)
        .filter(|s| is_hex64(s));
    if candidate.get("schema").and_then(Value::as_str) != Some(ENTRY_IDENTITY_SCHEMA) {
        return Err(invalid(
            "the identity document schema is not entry.identity.v1",
            device_id_candidate,
        ));
    }
    let Some(device_id) = device_id_candidate else {
        return Err(invalid(
            "the device id is not an Ed25519 public key in lowercase hex",
            None,
        ));
    };
    let Some(tls) = candidate.get("tls").and_then(Value::as_object) else {
        return Err(invalid("the identity document has no tls block", Some(device_id)));
    };
    let mode = match tls.get("mode").and_then(Value::as_str) {
        Some(m @ ("direct" | "proxy")) => m,
        _ => return Err(invalid("the tls mode is neither direct nor proxy", Some(device_id))),
    };
    let spki_value = tls.get("spki_sha256");
    let spki_sha256: Option<String> = if mode == "direct" {
        match spki_value.and_then(Value::as_str).filter(|s| is_hex64(s)) {
            Some(s) => Some(s.to_string()),
            None => {
                return Err(invalid(
                    "a direct document must carry the certificate SPKI hash as 64 lowercase hex",
                    Some(device_id),
                ))
            }
        }
    } else if matches!(spki_value, Some(Value::Null)) {
        None
    } else {
        return Err(invalid("a proxy document must not carry an SPKI hash", Some(device_id)));
    };
    let host = match candidate.get("host").and_then(Value::as_str) {
        Some(h) if !js_trim(h).is_empty() => h,
        _ => return Err(invalid("the identity document has no host", Some(device_id))),
    };
    if normalize_host(host) != expected_host {
        return Err(invalid(
            "the identity document was signed for a different host than this origin",
            Some(device_id),
        ));
    }
    let nonce_field = match candidate.get("nonce").and_then(Value::as_str) {
        Some(n) if n == expected_nonce => n,
        _ => {
            return Err(invalid(
                "the identity document does not echo this page's nonce",
                Some(device_id),
            ))
        }
    };
    let Some(issued_at_ms) = candidate.get("issued_at_ms").and_then(nonneg_safe_integer) else {
        return Err(invalid(
            "the identity document's issued_at_ms is not a non-negative integer",
            Some(device_id),
        ));
    };
    let Some(signature) = candidate
        .get("signature")
        .and_then(Value::as_str)
        .filter(|s| is_hex128(s))
    else {
        return Err(invalid(
            "the signature is not 128 lowercase hex characters",
            Some(device_id),
        ));
    };
    let pin = EntryPin {
        device_id: device_id.to_string(),
        spki_sha256: spki_sha256.clone(),
    };
    let canonical = canonical_message(
        device_id,
        mode,
        spki_sha256.as_deref(),
        host,
        nonce_field,
        &issued_at_ms.to_string(),
    );
    let document = json!({
        "schema": ENTRY_IDENTITY_SCHEMA,
        "device_id": device_id,
        "tls": { "mode": mode, "spki_sha256": spki_sha256 },
        "host": host,
        "nonce": nonce_field,
        "issued_at_ms": issued_at_ms,
        "signature": signature,
    });
    Ok(ValidatedDocument { document, pin, canonical_message: canonical })
}

/// The signature outcome gate: `verified`/`unavailable` proceed (the latter unverified, the
/// documented residual), `rejected` and `failed` block. Any other outcome string is a shell
/// bug; it fails closed as `failed` rather than proceeding.
fn signature_decision(outcome: &str, device_id: &str) -> Result<bool, Value> {
    match outcome {
        "verified" => Ok(true),
        "unavailable" => Ok(false),
        "rejected" => Err(blocked_value(
            CODE_INVALID,
            "the identity document's signature does not verify",
            Some(device_id),
        )),
        _ => Err(blocked_value(
            CODE_INVALID,
            "the signature verifier failed, so this door is not trusted",
            Some(device_id),
        )),
    }
}

/// The TOFU decision against the stored raw pin: absent pins, matches, corruption and both
/// mismatch halves (device id, SPKI) — in the old check's order.
fn pin_decision(stored_raw: Option<&str>, device_id: &str, spki_sha256: Option<&str>) -> PinDecision {
    let Some(raw) = stored_raw else {
        return PinDecision::StoreFirstVisit;
    };
    let Some(stored) = parse_pin_str(raw) else {
        return PinDecision::Blocked(blocked_value(
            CODE_INVALID,
            "the stored pin is corrupt, so this door is not trusted",
            Some(device_id),
        ));
    };
    if stored.device_id == device_id && stored.spki_sha256.as_deref() == spki_sha256 {
        PinDecision::OkExisting
    } else {
        PinDecision::Blocked(blocked_value(
            CODE_PIN_MISMATCH,
            "this origin now presents a different device identity than the one pinned; do not sign in here until the device id is confirmed against the fleet list",
            Some(device_id),
        ))
    }
}

/// The nonce gate: 32..=128 lowercase hex characters, or the request never proceeds.
fn nonce_decision(nonce: &str) -> Result<(), Value> {
    if nonce.len() >= 32
        && nonce.len() <= 128
        && nonce.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        Ok(())
    } else {
        Err(blocked_value(
            CODE_INVALID,
            "the request nonce is not 32 to 128 lowercase hex characters",
            None,
        ))
    }
}

/// The storage key a pin lives under, scoped to exactly one origin.
#[wasm_bindgen]
pub fn entry_identity_pin_key(origin: &str) -> String {
    format!("summrise.entryIdentity.pin:{origin}")
}

/// Parse a stored pin as JSON text; `"null"` when the raw value is absent or malformed.
#[wasm_bindgen]
pub fn entry_identity_parse_pin(raw: Option<String>) -> String {
    match raw.as_deref().and_then(parse_pin_str) {
        Some(pin) => to_json_string(&pin_value(&pin)),
        None => "null".to_string(),
    }
}

/// Normalize a presented host: port stripped, brackets off, lowercase (JS trim semantics).
#[wasm_bindgen]
pub fn entry_identity_normalize_host(value: &str) -> String {
    normalize_host(value)
}

/// The canonical signed message for explicit fields; `issued_at_ms` is the JS-formatted number.
#[wasm_bindgen]
pub fn entry_identity_canonical_message(
    device_id: &str,
    mode: &str,
    spki_sha256: Option<String>,
    host: &str,
    nonce: &str,
    issued_at_ms: &str,
) -> String {
    canonical_message(device_id, mode, spki_sha256.as_deref(), host, nonce, issued_at_ms)
}

/// Validate the identity document JSON text against the expected nonce and (already
/// normalized) host. Answers `{"ok":true,"document":…,"pin":…,"canonicalMessage":…}` or
/// `{"ok":false,"blocked":{…}}`.
#[wasm_bindgen]
pub fn entry_identity_validate_document_json(
    raw_json: &str,
    expected_nonce: &str,
    expected_host: &str,
) -> String {
    // The shell stringifies the `response.json()` value, so this parse cannot fail in
    // practice; if it somehow does (a lone-surrogate escape serde rejects and JS accepted),
    // fail closed as a non-object document rather than proceeding.
    let outcome = match serde_json::from_str::<Value>(raw_json) {
        Ok(raw) => validate_document(&raw, expected_nonce, expected_host),
        Err(_) => Err(blocked_value(
            CODE_INVALID,
            "the identity document is not an object",
            None,
        )),
    };
    match outcome {
        Ok(validated) => to_json_string(&json!({
            "ok": true,
            "document": validated.document,
            "pin": pin_value(&validated.pin),
            "canonicalMessage": validated.canonical_message,
        })),
        Err(blocked) => to_json_string(&json!({ "ok": false, "blocked": blocked })),
    }
}

/// The request-nonce gate. Answers `{"ok":true,"blocked":null}` or a blocked verdict.
#[wasm_bindgen]
pub fn entry_identity_nonce_decision(nonce: &str) -> String {
    match nonce_decision(nonce) {
        Ok(()) => to_json_string(&json!({ "ok": true, "blocked": null })),
        Err(blocked) => to_json_string(&json!({ "ok": false, "blocked": blocked })),
    }
}

/// The signature-outcome gate for one presented device id. Answers
/// `{"blocked":null,"signatureVerified":bool}` or `{"blocked":{…},"signatureVerified":false}`.
#[wasm_bindgen]
pub fn entry_identity_signature_decision(outcome: &str, device_id: &str) -> String {
    match signature_decision(outcome, device_id) {
        Ok(verified) => to_json_string(&json!({ "blocked": null, "signatureVerified": verified })),
        Err(blocked) => {
            to_json_string(&json!({ "blocked": blocked, "signatureVerified": false }))
        }
    }
}

/// The TOFU pin decision for one stored raw value. Answers
/// `{"kind":"store"|"ok"|"blocked","blocked":null|{…}}`.
#[wasm_bindgen]
pub fn entry_identity_pin_decision(
    stored_raw: Option<String>,
    device_id: &str,
    spki_sha256: Option<String>,
) -> String {
    match pin_decision(stored_raw.as_deref(), device_id, spki_sha256.as_deref()) {
        PinDecision::StoreFirstVisit => {
            to_json_string(&json!({ "kind": "store", "blocked": null }))
        }
        PinDecision::OkExisting => to_json_string(&json!({ "kind": "ok", "blocked": null })),
        PinDecision::Blocked(blocked) => {
            to_json_string(&json!({ "kind": "blocked", "blocked": blocked }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_id_matches_js_slice_semantics() {
        assert_eq!(short_id("0123456789abcdef"), "0123456789ab…");
        assert_eq!(short_id("0123456789ab"), "0123456789ab");
        assert_eq!(short_id(""), "");
        // A non-BMP scalar is two UTF-16 units. The cut is only represented exactly when it does not
        // split a surrogate pair; a device id is hex, so a split is impossible in the product, and a
        // Rust String cannot hold the lone surrogate JS would produce if it did.
        assert_eq!(short_id("0123456789😀"), "0123456789😀");
        assert_eq!(short_id("0123456789😀xyz"), "0123456789😀…");
    }

    #[test]
    fn age_uses_the_same_rounding_as_math_round() {
        assert_eq!(age(f64::NAN, 1_000_000.0), "never");
        assert_eq!(age(985_000.0, 1_000_000.0), "15s ago");
        assert_eq!(age(910_000.0, 1_000_000.0), "2m ago");
        assert_eq!(age(100_000.0, 10_900_000.0), "3h ago");
        // A clock that moved backwards is not a negative age.
        assert_eq!(age(1_000_000.0, 0.0), "0s ago");
    }

    #[test]
    fn retry_sentence_keeps_the_reason_verbatim() {
        assert_eq!(retry_sentence(1, ""), "reconnected after 1 failed attempt");
        assert_eq!(
            retry_sentence(2, "connection reset by peer"),
            "reconnected after 2 failed attempts — connection reset by peer"
        );
        assert_eq!(
            retry_sentence(5, "timed out waiting for the channel"),
            "reconnected after 5 failed attempts — timed out waiting for the channel"
        );
    }

    // ── Entry identity ─────────────────────────────────────────────────────────────────────────
    //
    // The same tables the TS dual-run (`entryIdentityWasm.test.ts`) drives through the wasm
    // boundary and the verbatim pre-migration oracle: same inputs, same sentences.

    fn dev() -> String {
        "0123456789abcdef".repeat(4)
    }
    fn spki() -> String {
        "a".repeat(64)
    }
    fn sig() -> String {
        "b".repeat(128)
    }
    fn nonce() -> String {
        "ab".repeat(16)
    }
    fn valid_direct() -> Value {
        json!({
            "schema": "entry.identity.v1",
            "device_id": dev(),
            "tls": { "mode": "direct", "spki_sha256": spki() },
            "host": "door.example",
            "nonce": nonce(),
            "issued_at_ms": 1_765_000_000_000i64,
            "signature": sig(),
        })
    }
    fn valid_proxy() -> Value {
        let mut doc = valid_direct();
        doc["tls"] = json!({ "mode": "proxy", "spki_sha256": null });
        doc
    }
    fn mutated(doc: &Value, f: impl FnOnce(&mut Map<String, Value>)) -> Value {
        let mut doc = doc.clone();
        f(doc.as_object_mut().expect("test document is an object"));
        doc
    }
    fn blocked_of(doc: &Value, expected_nonce: &str, expected_host: &str) -> Value {
        match validate_document(doc, expected_nonce, expected_host) {
            Ok(_) => panic!("expected a blocked verdict for {doc}"),
            Err(blocked) => blocked,
        }
    }
    fn assert_blocked(doc: &Value, sentence: &str, device_id: Option<&str>) {
        let blocked = blocked_of(doc, &nonce(), "door.example");
        assert_eq!(blocked["status"], "blocked");
        assert_eq!(blocked["code"], CODE_INVALID);
        assert_eq!(blocked["message"], format!("{CODE_INVALID}: {sentence}"));
        assert_eq!(blocked["deviceId"], json!(device_id));
    }

    #[test]
    fn pin_key_is_the_origin_scoped_storage_key() {
        assert_eq!(
            entry_identity_pin_key("https://door.example"),
            "summrise.entryIdentity.pin:https://door.example"
        );
        assert_ne!(
            entry_identity_pin_key("https://a.example"),
            entry_identity_pin_key("https://b.example")
        );
    }

    #[test]
    fn parse_pin_accepts_the_exact_stored_shape_only() {
        let direct = format!(r#"{{"device_id":"{}","spki_sha256":"{}"}}"#, dev(), spki());
        assert_eq!(
            parse_pin_str(&direct),
            Some(EntryPin { device_id: dev(), spki_sha256: Some(spki()) })
        );
        let proxy = format!(r#"{{"device_id":"{}","spki_sha256":null}}"#, dev());
        assert_eq!(
            parse_pin_str(&proxy),
            Some(EntryPin { device_id: dev(), spki_sha256: None })
        );
        // Extra fields were ignored by the JS reader and stay ignored.
        let extra = format!(r#"{{"device_id":"{}","spki_sha256":null,"note":"x"}}"#, dev());
        assert_eq!(parse_pin_str(&extra).map(|p| p.device_id), Some(dev()));
        for raw in [
            "",
            " ",
            "not json",
            "null",
            "[]",
            "123",
            "\"x\"",
            "{}",
            "{}",
        ] {
            assert_eq!(parse_pin_str(raw), None, "raw={raw:?}");
        }
        let upper_dev = format!(r#"{{"device_id":"{}","spki_sha256":null}}"#, "A".repeat(64));
        assert_eq!(parse_pin_str(&upper_dev), None);
        let short_dev = format!(r#"{{"device_id":"{}","spki_sha256":null}}"#, "a".repeat(63));
        assert_eq!(parse_pin_str(&short_dev), None);
        let upper_spki = format!(r#"{{"device_id":"{}","spki_sha256":"{}"}}"#, dev(), "A".repeat(64));
        assert_eq!(parse_pin_str(&upper_spki), None);
        let numeric_spki = format!(r#"{{"device_id":"{}","spki_sha256":123}}"#, dev());
        assert_eq!(parse_pin_str(&numeric_spki), None);
        let missing_spki = format!(r#"{{"device_id":"{}"}}"#, dev());
        assert_eq!(parse_pin_str(&missing_spki), None, "missing spki is not null");
        let numeric_dev = format!(r#"{{"device_id":123,"spki_sha256":null}}"#);
        assert_eq!(parse_pin_str(&numeric_dev), None);
    }

    #[test]
    fn normalize_host_matches_the_js_port_and_bracket_rules() {
        let cases: &[(&str, &str)] = &[
            ("door.example", "door.example"),
            ("DOOR.Example", "door.example"),
            ("  door.example\t", "door.example"),
            ("door.example:443", "door.example"),
            ("door.example:0", "door.example"),
            ("door.example:", "door.example:"),
            ("door.example:abc", "door.example:abc"),
            (":8080", ":8080"),
            ("[::1]", "::1"),
            ("[::1]:9000", "::1"),
            ("::1", "::1"),
            ("[2001:DB8::1]:443", "2001:db8::1"),
            ("[::1", "[::1"),
            ("[]", ""),
            ("\u{00A0}door.example\u{FEFF}", "door.example"),
        ];
        for (input, expected) in cases {
            assert_eq!(&normalize_host(input), expected, "input={input:?}");
        }
    }

    #[test]
    fn nonce_gate_bounds_the_lowercase_hex_length() {
        assert!(nonce_decision(&"a".repeat(32)).is_ok());
        assert!(nonce_decision(&"a".repeat(128)).is_ok());
        for bad in ["a".repeat(31), "a".repeat(129), "A".repeat(32), "g".repeat(32), String::new()] {
            let blocked = nonce_decision(&bad).unwrap_err();
            assert_eq!(blocked["code"], CODE_INVALID);
            assert_eq!(
                blocked["message"],
                format!("{CODE_INVALID}: the request nonce is not 32 to 128 lowercase hex characters")
            );
            assert_eq!(blocked["deviceId"], Value::Null);
        }
    }

    #[test]
    fn canonical_message_joins_the_signed_fields_in_order() {
        assert_eq!(
            canonical_message(&dev(), "direct", Some(&spki()), "door.example", &nonce(), "1765000000000"),
            ["entry.identity.v1", &dev(), "direct", &spki(), "door.example", &nonce(), "1765000000000"].join("\n")
        );
        assert_eq!(
            canonical_message(&dev(), "proxy", None, "door.example", &nonce(), "0"),
            ["entry.identity.v1", &dev(), "proxy", "", "door.example", &nonce(), "0"].join("\n")
        );
    }

    #[test]
    fn validate_accepts_direct_and_proxy_documents() {
        let direct = validate_document(&valid_direct(), &nonce(), "door.example").ok().expect("direct");
        assert_eq!(direct.pin, EntryPin { device_id: dev(), spki_sha256: Some(spki()) });
        assert_eq!(direct.document["tls"], json!({ "mode": "direct", "spki_sha256": spki() }));
        assert_eq!(
            direct.canonical_message,
            ["entry.identity.v1", &dev(), "direct", &spki(), "door.example", &nonce(), "1765000000000"].join("\n")
        );
        let proxy = validate_document(&valid_proxy(), &nonce(), "door.example").ok().expect("proxy");
        assert_eq!(proxy.pin, EntryPin { device_id: dev(), spki_sha256: None });
        assert_eq!(
            proxy.canonical_message,
            ["entry.identity.v1", &dev(), "proxy", "", "door.example", &nonce(), "1765000000000"].join("\n")
        );
        // A presented host with a port or uppercase normalizes to the expected host.
        let mut ported = valid_direct();
        ported["host"] = json!("Door.Example:443");
        assert!(validate_document(&ported, &nonce(), "door.example").is_ok());
    }

    #[test]
    fn validate_accepts_issued_at_safe_integer_boundaries() {
        for (issued, text) in [
            (json!(0), "0"),
            (json!(1.0), "1"),
            (json!(9_007_199_254_740_991i64), "9007199254740991"),
        ] {
            let mut doc = valid_direct();
            doc["issued_at_ms"] = issued;
            let validated = validate_document(&doc, &nonce(), "door.example").ok().expect("boundary");
            assert!(validated.canonical_message.ends_with(text), "{}", validated.canonical_message);
        }
    }

    #[test]
    fn validate_rejects_each_defect_with_the_first_sentence() {
        let d = dev();
        // Not an object (deviceId is always null here).
        for raw in [json!("x"), json!([1, 2]), Value::Null, json!(42), json!(true)] {
            assert_blocked(&raw, "the identity document is not an object", None);
        }
        // Schema first; a valid-shaped device id still rides along, an invalid one does not.
        assert_blocked(
            &mutated(&valid_direct(), |c| { c.insert("schema".into(), json!("entry.identity.v2")); }),
            "the identity document schema is not entry.identity.v1",
            Some(&d),
        );
        assert_blocked(
            &mutated(&valid_direct(), |c| {
                c.insert("schema".into(), json!("nope"));
                c.insert("device_id".into(), json!("ZZ"));
            }),
            "the identity document schema is not entry.identity.v1",
            None,
        );
        // Device id shape.
        for bad_dev in [json!("A".repeat(64)), json!("a".repeat(63)), json!("a".repeat(65)), json!(123), Value::Null] {
            assert_blocked(
                &mutated(&valid_direct(), |c| { c.insert("device_id".into(), bad_dev); }),
                "the device id is not an Ed25519 public key in lowercase hex",
                None,
            );
        }
        // tls block and mode.
        for bad_tls in [Value::Null, json!([1]), json!("direct"), json!(7)] {
            assert_blocked(
                &mutated(&valid_direct(), |c| { c.insert("tls".into(), bad_tls); }),
                "the identity document has no tls block",
                Some(&d),
            );
        }
        assert_blocked(
            &mutated(&valid_direct(), |c| { c.remove("tls"); }),
            "the identity document has no tls block",
            Some(&d),
        );
        for bad_mode in [json!("DIRECT"), json!(""), json!(7), Value::Null] {
            assert_blocked(
                &mutated(&valid_direct(), |c| { c.insert("tls".into(), json!({ "mode": bad_mode, "spki_sha256": spki() })); }),
                "the tls mode is neither direct nor proxy",
                Some(&d),
            );
        }
        // SPKI per mode.
        for bad_spki in [Value::Null, json!("A".repeat(64)), json!("a".repeat(63)), json!(123)] {
            assert_blocked(
                &mutated(&valid_direct(), |c| { c.insert("tls".into(), json!({ "mode": "direct", "spki_sha256": bad_spki })); }),
                "a direct document must carry the certificate SPKI hash as 64 lowercase hex",
                Some(&d),
            );
        }
        assert_blocked(
            &mutated(&valid_direct(), |c| { c.insert("tls".into(), json!({ "mode": "direct" })); }),
            "a direct document must carry the certificate SPKI hash as 64 lowercase hex",
            Some(&d),
        );
        assert_blocked(
            &mutated(&valid_proxy(), |c| { c.insert("tls".into(), json!({ "mode": "proxy", "spki_sha256": spki() })); }),
            "a proxy document must not carry an SPKI hash",
            Some(&d),
        );
        assert_blocked(
            &mutated(&valid_proxy(), |c| { c.insert("tls".into(), json!({ "mode": "proxy" })); }),
            "a proxy document must not carry an SPKI hash",
            Some(&d),
        );
        // Host presence, then host binding.
        for bad_host in [json!(""), json!("   "), json!("\t\n"), json!(443), Value::Null] {
            assert_blocked(
                &mutated(&valid_direct(), |c| { c.insert("host".into(), bad_host); }),
                "the identity document has no host",
                Some(&d),
            );
        }
        assert_blocked(
            &mutated(&valid_direct(), |c| { c.remove("host"); }),
            "the identity document has no host",
            Some(&d),
        );
        assert_blocked(
            &mutated(&valid_direct(), |c| { c.insert("host".into(), json!("other.example")); }),
            "the identity document was signed for a different host than this origin",
            Some(&d),
        );
        // Nonce echo.
        for bad_nonce in [json!("cd".repeat(16)), json!(42), Value::Null] {
            assert_blocked(
                &mutated(&valid_direct(), |c| { c.insert("nonce".into(), bad_nonce); }),
                "the identity document does not echo this page's nonce",
                Some(&d),
            );
        }
        // issued_at_ms: negative, fractional, string, missing, and past the safe bound.
        for bad_issued in [
            json!(-1),
            json!(1.5),
            json!(1_765_000_000_000i64.to_string()),
            json!(9_007_199_254_740_992i64),
            Value::Null,
        ] {
            assert_blocked(
                &mutated(&valid_direct(), |c| { c.insert("issued_at_ms".into(), bad_issued); }),
                "the identity document's issued_at_ms is not a non-negative integer",
                Some(&d),
            );
        }
        assert_blocked(
            &mutated(&valid_direct(), |c| { c.remove("issued_at_ms"); }),
            "the identity document's issued_at_ms is not a non-negative integer",
            Some(&d),
        );
        // Signature shape.
        for bad_sig in [json!("b".repeat(127)), json!("B".repeat(128)), json!(""), json!(42), Value::Null] {
            assert_blocked(
                &mutated(&valid_direct(), |c| { c.insert("signature".into(), bad_sig); }),
                "the signature is not 128 lowercase hex characters",
                Some(&d),
            );
        }
        // First defect wins: mode before host, nonce before issued_at_ms.
        assert_blocked(
            &mutated(&valid_direct(), |c| {
                c.insert("tls".into(), json!({ "mode": "bogus", "spki_sha256": spki() }));
                c.insert("host".into(), json!("other.example"));
            }),
            "the tls mode is neither direct nor proxy",
            Some(&d),
        );
        assert_blocked(
            &mutated(&valid_direct(), |c| {
                c.insert("nonce".into(), json!("cd".repeat(16)));
                c.insert("issued_at_ms".into(), json!(-1));
            }),
            "the identity document does not echo this page's nonce",
            Some(&d),
        );
    }

    #[test]
    fn signature_decision_blocks_only_rejected_and_failed() {
        assert_eq!(signature_decision("verified", &dev()), Ok(true));
        assert_eq!(signature_decision("unavailable", &dev()), Ok(false));
        let rejected = signature_decision("rejected", &dev()).unwrap_err();
        assert_eq!(rejected["message"], format!("{CODE_INVALID}: the identity document's signature does not verify"));
        assert_eq!(rejected["deviceId"], json!(dev()));
        for outcome in ["failed", "anything-else", ""] {
            let failed = signature_decision(outcome, &dev()).unwrap_err();
            assert_eq!(
                failed["message"],
                format!("{CODE_INVALID}: the signature verifier failed, so this door is not trusted"),
                "outcome={outcome:?}"
            );
        }
    }

    #[test]
    fn pin_decision_is_the_tofu_state_machine() {
        let stored_direct = format!(r#"{{"device_id":"{}","spki_sha256":"{}"}}"#, dev(), spki());
        let stored_proxy = format!(r#"{{"device_id":"{}","spki_sha256":null}}"#, dev());
        let other_dev = "c".repeat(64);
        assert!(matches!(pin_decision(None, &dev(), Some(&spki())), PinDecision::StoreFirstVisit));
        assert!(matches!(pin_decision(Some(&stored_direct), &dev(), Some(&spki())), PinDecision::OkExisting));
        assert!(matches!(pin_decision(Some(&stored_proxy), &dev(), None), PinDecision::OkExisting));
        for corrupt in ["", "garbage", "{}", "null"] {
            match pin_decision(Some(corrupt), &dev(), Some(&spki())) {
                PinDecision::Blocked(b) => assert_eq!(
                    b["message"],
                    format!("{CODE_INVALID}: the stored pin is corrupt, so this door is not trusted"),
                    "stored={corrupt:?}"
                ),
                _ => panic!("corrupt stored pin must block: {corrupt:?}"),
            }
        }
        for (stored, spki_arg) in [
            (format!(r#"{{"device_id":"{}","spki_sha256":"{}"}}"#, other_dev, spki()), Some(spki())),
            (stored_direct.clone(), Some("b".repeat(64))),
            (stored_proxy.clone(), Some(spki())),
            (stored_direct.clone(), None),
        ] {
            match pin_decision(Some(&stored), &dev(), spki_arg.as_deref()) {
                PinDecision::Blocked(b) => {
                    assert_eq!(b["code"], CODE_PIN_MISMATCH);
                    assert_eq!(b["deviceId"], json!(dev()));
                }
                _ => panic!("mismatched pin must block: {stored}"),
            }
        }
    }
}
