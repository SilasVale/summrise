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
//!
//! The third family is the rest of `format.ts`/`age.ts`: comma grouping, the local/UTC clock
//! and date spellings, the coverage and calls clauses, `seenAgo`, `lastHeardMs`, `presenceText`,
//! `shortDeviceName` and the three duration spellings. JS `Date` getters (local components,
//! UTC components, and the invalid-time throw) are the platform calendar conversion and stay
//! at the `logic.ts` seam — `getTimezoneOffset` truncates to whole minutes, so reconstructing
//! local time from an offset would misstate historical LMT instants by their seconds remainder.
//! Everything the old code did with those components (padding, joins, ISO-year expansion,
//! the grouping regex, `Math.round`/`Math.max` arithmetic, JS number spelling) is decided here.
//!
//! The fourth family is the principal canonical bytes (the pure half of `principal.ts`): the
//! assertion message, the holder-proof message and `canonicalJson` — the exact bytes the
//! workspace root signs and the holder signs/hashes, mirrored byte for byte. Key generation,
//! signing, hashing, randomness and all module state stay in the TypeScript shell; the shell
//! `JSON.stringify`s the typed claims/proof/value and passes the text across, as it does for
//! entry identity. Object keys sort by UTF-16 code units (JS default `sort`), numbers spell
//! with JS `String(number)`, and string escaping is `JSON.stringify`'s, via serde_json.
//!
//! The fifth family is the terminal delivery classification (the pure half of
//! `terminal.ts`): what a `/mcp` answer means — the device's own refusal, the console's
//! stable string codes with their recovery sentences, JSON-RPC object errors, a non-JSON
//! edge page, and whether the call is proved `not_sent`, `answered` or still
//! `outcome_unknown`. Fetching, reading the body text, `JSON.parse` (the shell keeps the
//! parsed body to hand `structuredContent` over unrespelled, and to spell an object
//! error's fallback message with `JSON.stringify`), and `ToolError` identity stay in the
//! TypeScript shell; every sentence and delivery decision is made here, branch for branch
//! with the pre-migration TypeScript, JS truthiness and JS trim/length semantics included.

use serde_json::{json, Map, Value};
use wasm_bindgen::prelude::*;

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

// ── Format & age (the pure halves of format.ts and age.ts) ────────────────────────────────────
//
// The TypeScript shells keep only what is platform or environment: `Date` local/UTC component
// extraction and the invalid-time `RangeError` (logic.ts seam), `Date.now()` defaults, and
// `instanceof Error` in `message`. Every spelling decision — pad widths, the grouping regex,
// ISO expanded years, the coverage/calls clauses, the age scales — is here, branch for branch
// with the pre-migration TypeScript, including non-finite inputs: `Math.max(0, NaN)` is NaN in
// JS (Rust `f64::max` would drop it), `Math.round` rounds halves toward +Infinity, and template
// interpolation spells numbers with JS `String(number)`, whose exponential thresholds differ
// from Rust's `Display`. Those JS semantics are spelled out below rather than approximated.

/// JS `String(value)` for a number (radix 10): shortest digits, decimal notation for
/// `1e-6 <= |value| < 1e21`, exponential (`1e+21`, `1.5e-7`) outside it, `NaN`/`Infinity`
/// words, and `-0` spelled `0`.
fn js_number_string(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_string();
    }
    if value.is_infinite() {
        return if value > 0.0 { "Infinity" } else { "-Infinity" }.to_string();
    }
    if value == 0.0 {
        return "0".to_string();
    }
    let sign = if value < 0.0 { "-" } else { "" };
    let magnitude = value.abs();
    if magnitude >= 1e21 || magnitude < 1e-6 {
        // Rust's LowerExp gives the same shortest mantissa digits JS uses; only the
        // exponent's sign and padding differ (`1e21` here, `1e+21` in JS).
        let exponential = format!("{magnitude:e}");
        let (mantissa, exponent) = exponential
            .split_once('e')
            .expect("LowerExp has an exponent");
        let exponent: i32 = exponent.parse().expect("LowerExp exponent is an integer");
        let exponent_sign = if exponent >= 0 { "+" } else { "-" };
        return format!("{sign}{mantissa}e{exponent_sign}{}", exponent.abs());
    }
    format!("{value}")
}

/// JS `String(value).padStart(width, "0")` for the number strings above (ASCII: bytes are
/// UTF-16 units, so width counts characters exactly as JS counts them here).
fn js_pad_start(value: f64, width: usize) -> String {
    let text = js_number_string(value);
    if text.len() >= width {
        text
    } else {
        format!("{}{text}", "0".repeat(width - text.len()))
    }
}

/// JS `Math.round`: the nearest integer, halves toward +Infinity, non-finite passed through.
fn js_round(value: f64) -> f64 {
    if value.is_finite() {
        (value + 0.5).floor()
    } else {
        value
    }
}

/// JS `Math.max(0, value)`, keeping NaN (Rust `f64::max` would replace it with 0).
fn js_max_zero(value: f64) -> f64 {
    if value.is_nan() || value > 0.0 {
        value
    } else {
        0.0
    }
}

fn is_js_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// `String(count).replace(/\B(?=(\d{3})+(?!\d))/g, ",")` simulated directly: a comma lands
/// before position `i` when the position is not a word boundary and the digit run starting
/// there is a positive multiple of three ending at a non-digit (or the string's end) — the
/// only length for which the lookahead's `(\d{3})+(?!\d)` can match.
fn grouped_value(count: f64) -> String {
    let text = js_number_string(count);
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len() + text.len() / 3);
    for (index, c) in chars.iter().enumerate() {
        if index > 0 && is_js_word_char(chars[index - 1]) == is_js_word_char(*c) {
            let mut run = 0;
            while index + run < chars.len() && chars[index + run].is_ascii_digit() {
                run += 1;
            }
            if run >= 3 && run % 3 == 0 {
                out.push(',');
            }
        }
        out.push(*c);
    }
    out
}

/// `HH:MM` from local hour/minute components a JS `Date` supplied.
fn clock_time_value(hours: f64, minutes: f64) -> String {
    format!("{}:{}", js_pad_start(hours, 2), js_pad_start(minutes, 2))
}

/// `HH:MM:SS` from local hour/minute/second components.
fn clock_time_seconds_value(hours: f64, minutes: f64, seconds: f64) -> String {
    format!(
        "{}:{}:{}",
        js_pad_start(hours, 2),
        js_pad_start(minutes, 2),
        js_pad_start(seconds, 2)
    )
}

/// `` `${year}-${pad(month0 + 1)}-${pad(day)}` `` — the year is never padded and never
/// expanded; an invalid date's NaN components spell `NaN-NaN-NaN`, as JS produced.
fn iso_date_value(year: f64, month0: f64, day: f64) -> String {
    format!(
        "{}-{}-{}",
        js_number_string(year),
        js_pad_start(month0 + 1.0, 2),
        js_pad_start(day, 2)
    )
}

/// `Date#toISOString()`'s UTC spelling from UTC components: four-digit years in
/// `0..=9999`, otherwise a sign and six digits (`+010000`, `-000001`), always `.sssZ`.
fn iso_utc_value(
    year: f64,
    month0: f64,
    day: f64,
    hours: f64,
    minutes: f64,
    seconds: f64,
    milliseconds: f64,
) -> String {
    let year_text = if (0.0..=9999.0).contains(&year) {
        format!("{:04}", year as i64)
    } else {
        let sign = if year < 0.0 { "-" } else { "+" };
        format!("{sign}{:06}", (year as i64).abs())
    };
    format!(
        "{year_text}-{}-{}T{}:{}:{}.{}Z",
        js_pad_start(month0 + 1.0, 2),
        js_pad_start(day, 2),
        js_pad_start(hours, 2),
        js_pad_start(minutes, 2),
        js_pad_start(seconds, 2),
        js_pad_start(milliseconds, 3),
    )
}

/// The `title` spelling: local ISO date, local clock to the second, then the UTC instant.
fn exact_moment_value(
    year: f64,
    month0: f64,
    day: f64,
    hours: f64,
    minutes: f64,
    seconds: f64,
    utc_year: f64,
    utc_month0: f64,
    utc_day: f64,
    utc_hours: f64,
    utc_minutes: f64,
    utc_seconds: f64,
    utc_milliseconds: f64,
) -> String {
    format!(
        "{} {}:{}:{} ({})",
        iso_date_value(year, month0, day),
        js_pad_start(hours, 2),
        js_pad_start(minutes, 2),
        js_pad_start(seconds, 2),
        iso_utc_value(
            utc_year,
            utc_month0,
            utc_day,
            utc_hours,
            utc_minutes,
            utc_seconds,
            utc_milliseconds
        ),
    )
}

/// The one coverage clause a day sentence appends, or nothing for a whole day. The `since`
/// half arrives already spelled by `format_clock_time`; this decides presence and joins.
fn coverage_clause_value(
    since_clock: Option<&str>,
    bounded: bool,
    scan_limit: Option<f64>,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(clock) = since_clock {
        parts.push(format!("since {clock}"));
    }
    if bounded {
        parts.push(match scan_limit {
            Some(limit) => format!("first {} lines", grouped_value(limit)),
            None => "line bound hit".to_string(),
        });
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(" · {}", parts.join(" · "))
    }
}

/// The fleet's one sentence about a machine's day; the coverage clause arrives spelled
/// by `format_coverage_clause`.
fn calls_line_value(client_calls: f64, failed: f64, coverage: &str) -> String {
    let noun = if client_calls == 1.0 {
        "client call"
    } else {
        "client calls"
    };
    let calls = format!("{} {noun}", js_number_string(client_calls));
    let base = if failed > 0.0 {
        format!("{calls} · {} failed", js_number_string(failed))
    } else {
        calls
    };
    format!("{base}{coverage}")
}

/// `seenAgo`: seconds stay seconds, minutes under an hour stay minutes (rounded, not
/// floored — `59.5`s reads `1m ago`), from an hour on the minutes are stated, past a day
/// the hours are stated instead.
fn seen_ago_value(at_ms: f64, now_ms: f64) -> String {
    let elapsed = js_max_zero(now_ms - at_ms);
    let seconds = js_round(elapsed / 1_000.0);
    if seconds < 60.0 {
        return format!("{}s ago", js_number_string(seconds));
    }
    let minutes = js_round(elapsed / 60_000.0);
    if minutes < 60.0 {
        return format!("{}m ago", js_number_string(minutes));
    }
    let hours = (minutes / 60.0).floor();
    let rest = minutes % 60.0;
    if hours < 24.0 {
        return if rest == 0.0 {
            format!("{}h ago", js_number_string(hours))
        } else {
            format!(
                "{}h {}m ago",
                js_number_string(hours),
                js_pad_start(rest, 2)
            )
        };
    }
    let days = (hours / 24.0).floor();
    format!(
        "{}d {}h ago",
        js_number_string(days),
        js_number_string(hours % 24.0)
    )
}

/// The newest evidence first: frame, then still-open close, then registry — `??` semantics,
/// so a genuine `0` is a moment and only absence falls through.
fn last_heard_value(
    last_frame_ms: Option<f64>,
    last_left_ms: Option<f64>,
    last_seen_ms: Option<f64>,
) -> Option<f64> {
    last_frame_ms.or(last_left_ms).or(last_seen_ms)
}

/// One word, one age, one casing: `online · seen …`, `offline · last seen …`, or the
/// bare word when the console has no evidence at all.
fn presence_text_value(
    online: bool,
    last_frame_ms: Option<f64>,
    last_left_ms: Option<f64>,
    last_seen_ms: Option<f64>,
    now_ms: f64,
) -> String {
    let word = if online { "online" } else { "offline" };
    match last_heard_value(last_frame_ms, last_left_ms, last_seen_ms) {
        None => word.to_string(),
        Some(heard) => format!(
            "{word} · {} {}",
            if online { "seen" } else { "last seen" },
            seen_ago_value(heard, now_ms)
        ),
    }
}

/// Drop the prefix every fleet entry shares, but only when it ends on a separator:
/// `DESKTOP-…` shortens whole, `alpha1`/`alpha2` do not shorten inside a word. JS indexes
/// strings by UTF-16 code unit; this walks chars, which agrees whenever the common prefix
/// does not end by splitting a surrogate pair (a Rust `String` cannot hold the lone
/// surrogate that split would leave — the same boundary `short_id` documents).
fn short_device_name_value(name: &str, fleet_names: &[String]) -> String {
    let names: Vec<&String> = fleet_names
        .iter()
        .filter(|entry| !entry.is_empty())
        .collect();
    if names.len() < 2 || name.is_empty() {
        return name.to_string();
    }
    let mut prefix: Vec<char> = names[0].chars().collect();
    for other in names.iter().skip(1) {
        let common = prefix
            .iter()
            .zip(other.chars())
            .take_while(|(a, b)| *a == b)
            .count();
        prefix.truncate(common);
        if prefix.is_empty() {
            return name.to_string();
        }
    }
    let separator = matches!(prefix.last(), Some(last) if !last.is_alphanumeric());
    let prefix_text: String = prefix.iter().collect();
    if !separator || !name.starts_with(&prefix_text) || name.chars().count() <= prefix.len() {
        return name.to_string();
    }
    name[prefix_text.len()..].to_string()
}

/// `age` of `age.ts`: rounded seconds, then minutes+seconds, hours+minutes, days+hours.
fn duration_age_value(ms: f64) -> String {
    let seconds = js_max_zero(js_round(ms / 1000.0));
    if seconds < 60.0 {
        return format!("{}s", js_number_string(seconds));
    }
    let minutes = (seconds / 60.0).floor();
    if minutes < 60.0 {
        return format!(
            "{}m {}s",
            js_number_string(minutes),
            js_pad_start(seconds % 60.0, 2)
        );
    }
    let hours = (minutes / 60.0).floor();
    if hours < 24.0 {
        return format!(
            "{}h {}m",
            js_number_string(hours),
            js_pad_start(minutes % 60.0, 2)
        );
    }
    let days = (hours / 24.0).floor();
    format!(
        "{}d {}h",
        js_number_string(days),
        js_number_string(hours % 24.0)
    )
}

/// `compactAge`: one floored unit, so a short age never claims the next unit.
fn compact_age_value(ms: f64) -> String {
    let seconds = js_max_zero((ms / 1000.0).floor());
    if seconds < 60.0 {
        return format!("{}s", js_number_string(seconds));
    }
    let minutes = (seconds / 60.0).floor();
    if minutes < 60.0 {
        return format!("{}m", js_number_string(minutes));
    }
    let hours = (minutes / 60.0).floor();
    if hours < 24.0 {
        return format!("{}h", js_number_string(hours));
    }
    format!("{}d", js_number_string((hours / 24.0).floor()))
}

/// `spanText`: a duration rounded to the nearest second, zero remainders dropped, and no
/// day unit — a span past a day still reads in hours.
fn span_text_value(span_ms: f64) -> String {
    let total = js_round(span_ms / 1000.0);
    if total < 60.0 {
        return format!("{}s", js_number_string(total));
    }
    let minutes = (total / 60.0).floor();
    let seconds = total % 60.0;
    if minutes < 60.0 {
        return if seconds == 0.0 {
            format!("{}m", js_number_string(minutes))
        } else {
            format!(
                "{}m {}s",
                js_number_string(minutes),
                js_number_string(seconds)
            )
        };
    }
    let hours = (minutes / 60.0).floor();
    let rest = minutes % 60.0;
    if rest == 0.0 {
        format!("{}h", js_number_string(hours))
    } else {
        format!("{}h {}m", js_number_string(hours), js_number_string(rest))
    }
}

/// `1,000`: the comma grouping, without the host's locale deciding it.
#[wasm_bindgen]
pub fn format_grouped(count: f64) -> String {
    grouped_value(count)
}

/// `HH:MM` from local components (`Date#getHours`/`getMinutes` at the seam).
#[wasm_bindgen]
pub fn format_clock_time(hours: f64, minutes: f64) -> String {
    clock_time_value(hours, minutes)
}

/// `HH:MM:SS` from local components.
#[wasm_bindgen]
pub fn format_clock_time_seconds(hours: f64, minutes: f64, seconds: f64) -> String {
    clock_time_seconds_value(hours, minutes, seconds)
}

/// `YYYY-MM-DD` from local components; `month` is JS's zero-based `getMonth()`.
#[wasm_bindgen]
pub fn format_iso_date(year: f64, month: f64, day: f64) -> String {
    iso_date_value(year, month, day)
}

/// The exact moment behind an ISO date, from local and UTC components (the seam supplies
/// both from one `Date` and throws its `RangeError` for an invalid time before calling).
#[wasm_bindgen]
#[allow(clippy::too_many_arguments)]
pub fn format_exact_moment(
    year: f64,
    month: f64,
    day: f64,
    hours: f64,
    minutes: f64,
    seconds: f64,
    utc_year: f64,
    utc_month: f64,
    utc_day: f64,
    utc_hours: f64,
    utc_minutes: f64,
    utc_seconds: f64,
    utc_milliseconds: f64,
) -> String {
    exact_moment_value(
        year,
        month,
        day,
        hours,
        minutes,
        seconds,
        utc_year,
        utc_month,
        utc_day,
        utc_hours,
        utc_minutes,
        utc_seconds,
        utc_milliseconds,
    )
}

/// The coverage clause for one day; `since_clock` is the spelled `HH:MM` when the read
/// starts after the day's beginning, absent otherwise.
#[wasm_bindgen]
pub fn format_coverage_clause(
    since_clock: Option<String>,
    bounded: bool,
    scan_limit: Option<f64>,
) -> String {
    coverage_clause_value(since_clock.as_deref(), bounded, scan_limit)
}

/// The fleet's day sentence for a present day record, coverage clause already spelled.
#[wasm_bindgen]
pub fn format_calls_line(client_calls: f64, failed: f64, coverage: &str) -> String {
    calls_line_value(client_calls, failed, coverage)
}

/// How long ago a moment was, in the minutes-stating vocabulary of `seenAgo`.
#[wasm_bindgen]
pub fn format_seen_ago(at_ms: f64, now_ms: f64) -> String {
    seen_ago_value(at_ms, now_ms)
}

/// The moment the console last heard a device, newest evidence first; `None` (the seam's
/// `undefined`) when there is none.
#[wasm_bindgen]
pub fn format_last_heard_ms(
    last_frame_ms: Option<f64>,
    last_left_ms: Option<f64>,
    last_seen_ms: Option<f64>,
) -> Option<f64> {
    last_heard_value(last_frame_ms, last_left_ms, last_seen_ms)
}

/// The one reachability phrase a machine's row and Home's attention line both state.
#[wasm_bindgen]
pub fn format_presence_text(
    online: bool,
    last_frame_ms: Option<f64>,
    last_left_ms: Option<f64>,
    last_seen_ms: Option<f64>,
    now_ms: f64,
) -> String {
    presence_text_value(online, last_frame_ms, last_left_ms, last_seen_ms, now_ms)
}

/// The part of a machine's name that tells it apart from the rest of the fleet.
#[wasm_bindgen]
pub fn format_short_device_name(name: &str, fleet_names: Vec<String>) -> String {
    short_device_name_value(name, &fleet_names)
}

/// `age.ts`'s `age`: "42s", "3m 05s", "2h 10m", "3d 4h".
#[wasm_bindgen]
pub fn format_duration_age(ms: f64) -> String {
    duration_age_value(ms)
}

/// `compactAge`: one unit, no remainder.
#[wasm_bindgen]
pub fn format_compact_age(ms: f64) -> String {
    compact_age_value(ms)
}

/// `spanText`: how long a slice of the record is.
#[wasm_bindgen]
pub fn format_span_text(span_ms: f64) -> String {
    span_text_value(span_ms)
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
    Some(EntryPin {
        device_id,
        spki_sha256,
    })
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
    let invalid =
        |sentence: &str, device_id: Option<&str>| blocked_value(CODE_INVALID, sentence, device_id);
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
        return Err(invalid(
            "the identity document has no tls block",
            Some(device_id),
        ));
    };
    let mode = match tls.get("mode").and_then(Value::as_str) {
        Some(m @ ("direct" | "proxy")) => m,
        _ => {
            return Err(invalid(
                "the tls mode is neither direct nor proxy",
                Some(device_id),
            ))
        }
    };
    let spki_value = tls.get("spki_sha256");
    let spki_sha256: Option<String> =
        if mode == "direct" {
            match spki_value.and_then(Value::as_str).filter(|s| is_hex64(s)) {
                Some(s) => Some(s.to_string()),
                None => return Err(invalid(
                    "a direct document must carry the certificate SPKI hash as 64 lowercase hex",
                    Some(device_id),
                )),
            }
        } else if matches!(spki_value, Some(Value::Null)) {
            None
        } else {
            return Err(invalid(
                "a proxy document must not carry an SPKI hash",
                Some(device_id),
            ));
        };
    let host = match candidate.get("host").and_then(Value::as_str) {
        Some(h) if !js_trim(h).is_empty() => h,
        _ => {
            return Err(invalid(
                "the identity document has no host",
                Some(device_id),
            ))
        }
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
    Ok(ValidatedDocument {
        document,
        pin,
        canonical_message: canonical,
    })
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
fn pin_decision(
    stored_raw: Option<&str>,
    device_id: &str,
    spki_sha256: Option<&str>,
) -> PinDecision {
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
        && nonce
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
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
    canonical_message(
        device_id,
        mode,
        spki_sha256.as_deref(),
        host,
        nonce,
        issued_at_ms,
    )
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
        Err(blocked) => to_json_string(&json!({ "blocked": blocked, "signatureVerified": false })),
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

// ── Principal canonical bytes (the pure half of principal.ts) ─────────────────────────────────
//
// The TypeScript shell stringifies the typed claims/proof/value (the same JSON-text seam as
// entry identity) and these functions decide every byte: field order, `String(number)` and
// `String(boolean)` spellings, the `services` join, canonical-JSON key sorting and escaping.
// For typed inputs a missing field cannot occur except `services` (optional); the
// missing/null handling below still mirrors JS for the untyped edges — a field read through
// the array join spells missing/null as empty, a field read through `String(...)` spells
// them `undefined`/`null`, and an array spells itself comma-joined with null/undefined empty.

/// JS `String(value)` for a JSON value; `None` is a missing member (`undefined`).
fn js_string_value(value: Option<&Value>) -> String {
    match value {
        None => "undefined".to_string(),
        Some(Value::Null) => "null".to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Number(n)) => js_number_string(n.as_f64().unwrap_or(f64::NAN)),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| js_join_element(item))
            .collect::<Vec<_>>()
            .join(","),
        Some(Value::Object(_)) => "[object Object]".to_string(),
    }
}

/// One element inside a JS array-to-string join: null spells empty.
fn js_join_element(value: &Value) -> String {
    if value.is_null() {
        String::new()
    } else {
        js_string_value(Some(value))
    }
}

/// A field read through the canonical-message array join: missing/null spell empty.
fn js_join_field(object: &Map<String, Value>, key: &str) -> String {
    match object.get(key) {
        None | Some(Value::Null) => String::new(),
        Some(value) => js_string_value(Some(value)),
    }
}

fn parse_json_object(text: &str) -> Map<String, Value> {
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

/// The exact bytes the workspace root signs for an assertion (`PrincipalAssertion` claims as
/// JSON text): one field per line, no trailing newline.
#[wasm_bindgen]
pub fn principal_assertion_message_json(claims_json: &str) -> String {
    let claims = parse_json_object(claims_json);
    let services = match claims.get("services") {
        None | Some(Value::Null) => String::new(),
        Some(Value::Array(items)) => items
            .iter()
            .map(js_join_element)
            .collect::<Vec<_>>()
            .join(","),
        Some(other) => js_string_value(Some(other)),
    };
    [
        "principal-assertion".to_string(),
        js_string_value(claims.get("v")),
        js_join_field(&claims, "workspace"),
        js_join_field(&claims, "principal"),
        js_join_field(&claims, "role"),
        services,
        js_string_value(claims.get("grant_epoch")),
        js_string_value(claims.get("issued_at_ms")),
        js_string_value(claims.get("expires_at_ms")),
        js_join_field(&claims, "audience"),
        js_join_field(&claims, "policy"),
        js_join_field(&claims, "holder"),
        js_string_value(claims.get("allow_destructive")),
        js_join_field(&claims, "nonce"),
    ]
    .join("\n")
}

/// The exact bytes the holder key signs for a proof (`HolderProof` as JSON text).
#[wasm_bindgen]
pub fn principal_holder_proof_message_json(proof_json: &str) -> String {
    let proof = parse_json_object(proof_json);
    [
        "holder-proof".to_string(),
        js_string_value(proof.get("v")),
        js_join_field(&proof, "assertion_hash"),
        js_join_field(&proof, "nonce"),
        js_string_value(proof.get("issued_at_ms")),
        js_join_field(&proof, "target"),
        js_join_field(&proof, "request_hash"),
    ]
    .join("\n")
}

fn push_json_string(text: &str, out: &mut String) {
    // serde_json's string escaping is JSON.stringify's for every scalar a Rust String can
    // hold: quote/backslash and controls escaped (`\b\f\n\r\t`, `\u00xx` otherwise), all
    // else raw. A lone surrogate cannot exist in a Rust String (or in the JSON text the
    // shell produced from a JS string that held one — serde would have rejected the parse).
    match serde_json::to_string(text) {
        Ok(quoted) => out.push_str(&quoted),
        Err(_) => out.push_str("\"\""),
    }
}

fn canonical_json_value(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(&b.to_string()),
        Value::Number(n) => out.push_str(&js_number_string(n.as_f64().unwrap_or(f64::NAN))),
        Value::String(s) => push_json_string(s, out),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                canonical_json_value(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            // JS `Object.keys().sort()`: UTF-16 code-unit order. Rust's str order is by
            // Unicode scalar, which puts every astral key after U+E000..U+FFFF; JS puts a
            // high surrogate (D800..DBFF) before them. Sort by the UTF-16 units explicitly.
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            out.push('{');
            for (index, key) in keys.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                push_json_string(key, out);
                out.push(':');
                canonical_json_value(&map[*key], out);
            }
            out.push('}');
        }
    }
}

/// The canonical JSON both ends of a holder proof hash, for a JSON value supplied as text
/// (the shell's `JSON.stringify` output, `"null"` for a value JSON.stringify cannot spell).
/// Object keys sort, arrays keep their order, no whitespace is written.
#[wasm_bindgen]
pub fn principal_canonical_json(value_json: &str) -> String {
    match serde_json::from_str::<Value>(value_json) {
        Ok(value) => {
            let mut out = String::new();
            canonical_json_value(&value, &mut out);
            out
        }
        // The shell only ever sends JSON.stringify output; an unparseable text (a lone
        // surrogate escape serde rejects and JS accepted) fails closed to "null".
        Err(_) => "null".to_string(),
    }
}

// ── Terminal delivery classification (the pure half of terminal.ts) ─────────────────────────
//
// The TypeScript shell fetches, reads the text and `JSON.parse`s it (keeping the parsed body
// for `structuredContent` and for `JSON.stringify(body.error)` fallback spelling); everything
// decided from (status, body) — which sentences, which delivery certainty, which JSON-RPC
// code — is decided here. Answers are JSON text the seam parses once, as for entry identity.

const PRE_SEND_CODES: [&str; 3] = ["device not connected", "device reconnecting", "device busy"];

/// One field of a JSON value as JS property access sees it: only an object carries named
/// fields (a JSON array's named properties are absent, a string's are not fields either).
fn json_field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Object(map) => map.get(key),
        _ => None,
    }
}

/// JS truthiness over a JSON value: `false`, `null`, `0` and `""` are falsy; everything
/// else — including the empty array and empty object — is truthy.
fn js_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(true),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// The console's safe recovery sentence for one of its stable string codes; an unknown
/// code is echoed as itself (an additive `message` beside it is never echoed).
fn terminal_console_failure(code: &str) -> String {
    match code {
        "device not connected" => {
            "this machine is not connected; connect it, then try again".to_string()
        }
        "device reconnecting" => "this machine is reconnecting; try again in a moment".to_string(),
        "device busy" => "this machine is busy; try again in a moment".to_string(),
        "device disconnected" => {
            "the machine disconnected before the console heard the result".to_string()
        }
        "device timeout" => "the console stopped waiting for the machine".to_string(),
        "device did not answer" => {
            "the machine accepted the request but did not answer before the console stopped waiting"
                .to_string()
        }
        _ => code.to_string(),
    }
}

/// `body?.result?.content?.[0]?.text` when it is a string, else `None`. JS index access
/// reaches an array's first element or an object's `"0"` member; any other content shape
/// has no string `text` to read.
fn terminal_first_text(body: &Value) -> Option<String> {
    let result = json_field(body, "result")?;
    let content = json_field(result, "content")?;
    let first = match content {
        Value::Array(items) => items.first()?,
        Value::Object(map) => map.get("0")?,
        _ => return None,
    };
    match json_field(first, "text") {
        Some(Value::String(text)) => Some(text.clone()),
        _ => None,
    }
}

fn terminal_delivery_json(
    kind: &str,
    message: Option<String>,
    code: Option<Value>,
    delivery: &str,
    text: Option<String>,
) -> String {
    to_json_string(&json!({
        "kind": kind,
        "message": message,
        "code": code,
        "delivery": delivery,
        "text": text,
    }))
}

/// Classify one parsed `/mcp` answer body (supplied as its JSON text; the shell passes
/// `"null"` for an empty body) at one HTTP status. Answers one of:
/// `result` (the text to return, or null), `device_error` (the machine's own refusal
/// sentence), `string_error` (a console stable code: recovery sentence + delivery),
/// `object_error` (JSON-RPC code + string message or null for the shell's
/// `JSON.stringify(error)` fallback + delivery), or `http_error` (`"{status} {statusText}"`).
///
/// The shell has already `JSON.parse`d the same text successfully (a parse failure is the
/// non-JSON branch, decided by `terminal_not_json`); a text serde rejects here — a
/// lone-surrogate escape JS accepted — classifies as a null body rather than proceeding.
#[wasm_bindgen]
pub fn terminal_classify_body_json(status: f64, status_text: &str, body_json: &str) -> String {
    let body: Value = serde_json::from_str(body_json).unwrap_or(Value::Null);
    let first = terminal_first_text(&body);
    let result_is_error = json_field(&body, "result")
        .and_then(|result| json_field(result, "isError"))
        .map(js_truthy)
        .unwrap_or(false);
    if result_is_error {
        return terminal_delivery_json(
            "device_error",
            Some(first.unwrap_or_else(|| "the machine refused".to_string())),
            None,
            "answered",
            None,
        );
    }
    if let Some(error) = json_field(&body, "error") {
        if js_truthy(error) {
            if let Value::String(code) = error {
                // Delivery needs the explicit pre-send proof as well: only the console's
                // own 503 + `delivery: "not_sent"` + a pre-send code proves not-sent.
                let proven_not_sent = status == 503.0
                    && matches!(json_field(&body, "delivery"), Some(Value::String(d)) if d == "not_sent")
                    && PRE_SEND_CODES.contains(&code.as_str());
                let delivery = if proven_not_sent {
                    "not_sent"
                } else if (400.0..500.0).contains(&status) {
                    "answered"
                } else {
                    "outcome_unknown"
                };
                return terminal_delivery_json(
                    "string_error",
                    Some(terminal_console_failure(code)),
                    None,
                    delivery,
                    None,
                );
            }
            // The code crosses as the number it arrived as, spelled by serde_json;
            // the shell's JSON.parse reads the same JS number either way.
            let code = match json_field(error, "code") {
                Some(Value::Number(n)) => Some(Value::Number(n.clone())),
                _ => None,
            };
            let message = match json_field(error, "message") {
                Some(Value::String(m)) => Some(m.clone()),
                _ => None,
            };
            let delivery = if status < 500.0 {
                "answered"
            } else {
                "outcome_unknown"
            };
            return terminal_delivery_json("object_error", message, code, delivery, None);
        }
    }
    if !(200.0..300.0).contains(&status) {
        // The shell raises this through ToolError's default delivery (from_device=false),
        // which is the same derivation spelled here so the decision reads whole.
        let delivery = if (400.0..500.0).contains(&status) {
            "answered"
        } else {
            "outcome_unknown"
        };
        return terminal_delivery_json(
            "http_error",
            Some(format!("{} {}", js_number_string(status), status_text)),
            None,
            delivery,
            None,
        );
    }
    terminal_delivery_json("result", None, None, "answered", first)
}

/// The sentence for a non-JSON answer: a web page names who answered and the status (the
/// page is never quoted); one short line of text is the proxy's own sentence, kept;
/// anything else is bounded to the status.
#[wasm_bindgen]
pub fn terminal_not_json(text: &str, status: f64) -> String {
    let trimmed = js_trim(text);
    if trimmed.starts_with('<') {
        return format!(
            "the edge answered this call with a web page, not the console (HTTP {})",
            js_number_string(status)
        );
    }
    let first_line = js_trim(trimmed.split('\n').next().unwrap_or(""));
    // JS `trimmed.length` counts UTF-16 code units.
    if !first_line.is_empty() && trimmed.encode_utf16().count() <= 80 {
        return first_line.to_string();
    }
    format!(
        "the answer was not JSON (HTTP {})",
        js_number_string(status)
    )
}

/// `ToolError`'s default delivery: the device's own refusal, or any 4xx answer, is
/// definitive; anything else may still be in flight.
#[wasm_bindgen]
pub fn terminal_default_delivery(from_device: bool, status: f64) -> String {
    if from_device || (400.0..500.0).contains(&status) {
        "answered".to_string()
    } else {
        "outcome_unknown".to_string()
    }
}

/// The sentence `toolFailure` draws for one classified failure: a proved not-sent call and
/// an unknown-outcome call each get their prefix; a device refusal (or anything already
/// answered) keeps its own sentence. The `instanceof` gate stays in the shell.
#[wasm_bindgen]
pub fn terminal_tool_failure(from_device: bool, delivery: &str, sentence: &str) -> String {
    if !from_device && delivery == "not_sent" {
        return format!("the console did not send this call to the machine: {sentence}");
    }
    if !from_device && delivery == "outcome_unknown" {
        return format!(
            "the call's outcome is unknown; the machine may still be working. Check the record before trying again. {sentence}"
        );
    }
    sentence.to_string()
}

// ── API answer classification (the pure half of api.ts's `call`) ─────────────────────────────
//
// `call<T>` fetches, reads the text and still parses the success body for its generic `T`; what an
// answer MEANS is decided here: a parse failure is `NoAnswer`, a non-2xx answer is `HttpError` with
// the console's code and additive sentence, and the two special reads decide their own facts
// (`/audit/day`'s counts guard, `/audit/export`'s error split and filename). Answers are JSON text
// the seam parses once, as for entry identity and terminal delivery.

/// `NoAnswer`'s sentence: the reason when a route answered with something unusable, else the
/// edge-page sentence, with the status when one arrived.
fn no_answer_message(status: f64, reason: Option<&str>) -> String {
    if let Some(reason) = reason {
        return reason.to_string();
    }
    if status > 0.0 {
        format!(
            "the edge answered this read with a web page, not the console (HTTP {})",
            js_number_string(status)
        )
    } else {
        "the edge answered this read with a web page, not the console".to_string()
    }
}

/// Classify one `call` answer: `ok` (the shell parses the body for `T`), `no_answer` (the body was
/// not JSON; the shell raises `NoAnswer` with this sentence), or `http_error` (the shell raises
/// `HttpError` with this status, code and additive message).
#[wasm_bindgen]
pub fn api_call_decision_json(status: f64, ok: bool, status_text: &str, text: &str) -> String {
    let parsed: Result<Value, _> = if text.is_empty() {
        Ok(Value::Null)
    } else {
        serde_json::from_str(text)
    };
    let Ok(body) = parsed else {
        return to_json_string(&json!({
            "kind": "no_answer",
            "message": no_answer_message(status, None),
        }));
    };
    if ok {
        return to_json_string(&json!({ "kind": "ok" }));
    }
    // `failure?.error ?? statusText`: a nullish error falls back, every other value is kept as it
    // arrived (the console sends a string; the TS type says so without enforcing it).
    let code = match json_field(&body, "error") {
        Some(Value::Null) | None => Value::String(status_text.to_string()),
        Some(value) => value.clone(),
    };
    let message = match json_field(&body, "message") {
        Some(Value::Null) | None => Value::Null,
        Some(value) => value.clone(),
    };
    to_json_string(&json!({
        "kind": "http_error",
        "status": status,
        "code": code,
        "message": message,
    }))
}

/// `/audit/day`'s guard: a 200 whose body carries no `client_calls` number is not an answer.
#[wasm_bindgen]
pub fn api_audit_day_guard_json(day_json: &str) -> String {
    let day: Value = serde_json::from_str(day_json).unwrap_or(Value::Null);
    let has_counts = matches!(json_field(&day, "client_calls"), Some(Value::Number(_)));
    to_json_string(&json!({
        "ok": has_counts,
        "reason": if has_counts {
            Value::Null
        } else {
            Value::String("the day's answer carried no counts".to_string())
        },
    }))
}

/// `/audit/export`'s error split: the console's code and additive sentence when the refusal body is
/// JSON, the status text alone when it is not. A JSON `null` body is the catch branch too, because
/// the TS read `failure.error` on null and threw inside its own try.
#[wasm_bindgen]
pub fn api_audit_export_error_json(status_text: &str, body: &str) -> String {
    let mut code = Value::String(status_text.to_string());
    let mut message = Value::Null;
    match serde_json::from_str::<Value>(body) {
        Ok(Value::Null) | Err(_) => {}
        Ok(value) => {
            if let Some(error) = json_field(&value, "error") {
                if !error.is_null() {
                    code = error.clone();
                }
            }
            if let Some(m) = json_field(&value, "message") {
                if !m.is_null() {
                    message = m.clone();
                }
            }
        }
    }
    to_json_string(&json!({ "code": code, "message": message }))
}

/// `/audit/export`'s filename: the first `filename="…"` with a non-empty value, else the default.
#[wasm_bindgen]
pub fn api_audit_export_filename(disposition: &str) -> String {
    let prefix = "filename=\"";
    let mut rest = disposition;
    while let Some(start) = rest.find(prefix) {
        let after = &rest[start + prefix.len()..];
        if let Some(end) = after.find('"') {
            if end > 0 {
                return after[..end].to_string();
            }
        }
        rest = &rest[start + 1..];
    }
    "summrise-audit.ndjson".to_string()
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

    // ── Format & age ─────────────────────────────────────────────────────────────────────────
    //
    // The same tables the TS dual-run (`formatAgeWasm.test.ts`) drives through the wasm
    // boundary and the verbatim pre-migration oracle: same inputs, same spellings. Clock
    // tests pass JS-Date-style components directly; the timezone conversion that produces
    // them is the seam's, so these tables are timezone-independent.

    #[test]
    fn grouped_matches_the_js_regex_including_its_quirks() {
        // Expected values are JS's own: String(n) first (exponential outside
        // [1e-6, 1e21)), then the comma regex over that spelling — fractional digit
        // runs group too ("12.3,456"), as does a run after the decimal point.
        let cases: &[(f64, &str)] = &[
            (0.0, "0"),
            (1.0, "1"),
            (12.0, "12"),
            (999.0, "999"),
            (1000.0, "1,000"),
            (50_000.0, "50,000"),
            (1_234.0, "1,234"),
            (1_234_567.0, "1,234,567"),
            (-1.0, "-1"),
            (-1000.0, "-1,000"),
            (-1234.0, "-1,234"),
            (1234.5, "1,234.5"),
            (1_234_567.89, "1,234,567.89"),
            (0.5, "0.5"),
            (12.3456, "12.3,456"),
            (0.000001, "0.000,001"),
            (1e21, "1e+21"),
            (1.5e21, "1.5e+21"),
            (1e20, "100,000,000,000,000,000,000"),
        ];
        for (input, expected) in cases {
            assert_eq!(&grouped_value(*input), expected, "input={input}");
        }
        assert_eq!(grouped_value(1e-7), "1e-7");
        assert_eq!(grouped_value(f64::NAN), "NaN");
        assert_eq!(grouped_value(f64::INFINITY), "Infinity");
        assert_eq!(grouped_value(f64::NEG_INFINITY), "-Infinity");
        assert_eq!(grouped_value(-0.0), "0");
        assert_eq!(
            grouped_value(9_007_199_254_740_991.0),
            "9,007,199,254,740,991"
        );
    }

    #[test]
    fn js_number_string_uses_js_exponential_thresholds() {
        assert_eq!(js_number_string(1e21), "1e+21");
        assert_eq!(js_number_string(-1e21), "-1e+21");
        assert_eq!(js_number_string(1.5e21), "1.5e+21");
        assert_eq!(js_number_string(1e20), "100000000000000000000");
        assert_eq!(js_number_string(1e-6), "0.000001");
        assert_eq!(js_number_string(1e-7), "1e-7");
        assert_eq!(js_number_string(1.5e-7), "1.5e-7");
        assert_eq!(js_number_string(5e-324), "5e-324");
        assert_eq!(js_number_string(0.0), "0");
        assert_eq!(js_number_string(-0.0), "0");
        assert_eq!(js_number_string(f64::NAN), "NaN");
        assert_eq!(js_number_string(f64::INFINITY), "Infinity");
    }

    #[test]
    fn clocks_and_dates_pad_components_and_keep_the_year_unpadded() {
        assert_eq!(clock_time_value(9.0, 41.0), "09:41");
        assert_eq!(clock_time_value(20.0, 5.0), "20:05");
        assert_eq!(clock_time_value(0.0, 0.0), "00:00");
        assert_eq!(clock_time_seconds_value(20.0, 55.0, 43.0), "20:55:43");
        assert_eq!(clock_time_seconds_value(20.0, 55.0, 49.0), "20:55:49");
        // An invalid JS Date hands NaN components; JS spelled those "NaN".
        assert_eq!(clock_time_value(f64::NAN, f64::NAN), "NaN:NaN");
        assert_eq!(
            clock_time_seconds_value(f64::NAN, f64::NAN, f64::NAN),
            "NaN:NaN:NaN"
        );
        assert_eq!(iso_date_value(2026.0, 10.0, 4.0), "2026-11-04");
        assert_eq!(iso_date_value(2026.0, 0.0, 5.0), "2026-01-05");
        assert_eq!(iso_date_value(999.0, 0.0, 5.0), "999-01-05");
        assert_eq!(iso_date_value(10_000.0, 0.0, 5.0), "10000-01-05");
        assert_eq!(iso_date_value(-1.0, 0.0, 5.0), "-1-01-05");
        assert_eq!(iso_date_value(0.0, 0.0, 1.0), "0-01-01");
        assert_eq!(iso_date_value(f64::NAN, f64::NAN, f64::NAN), "NaN-NaN-NaN");
    }

    #[test]
    fn exact_moment_joins_local_clock_and_expanded_utc_year() {
        assert_eq!(
            exact_moment_value(
                2026.0, 10.0, 4.0, 9.0, 41.0, 5.0, // local 2026-11-04 09:41:05
                2026.0, 10.0, 4.0, 9.0, 41.0, 5.0, 123.0, // UTC same, 123 ms
            ),
            "2026-11-04 09:41:05 (2026-11-04T09:41:05.123Z)"
        );
        // Expanded years: sign + six digits; years 0..=9999 stay four-digit.
        assert_eq!(
            iso_utc_value(10_000.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0),
            "+010000-01-01T00:00:00.000Z"
        );
        assert_eq!(
            iso_utc_value(-1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0),
            "-000001-01-01T00:00:00.000Z"
        );
        assert_eq!(
            iso_utc_value(0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 5.0),
            "0000-01-01T00:00:00.005Z"
        );
        assert_eq!(
            iso_utc_value(999.0, 11.0, 31.0, 23.0, 59.0, 59.0, 999.0),
            "0999-12-31T23:59:59.999Z"
        );
    }

    #[test]
    fn coverage_and_calls_clauses_keep_their_omissions() {
        assert_eq!(coverage_clause_value(None, false, None), "");
        assert_eq!(
            coverage_clause_value(Some("09:41"), false, None),
            " · since 09:41"
        );
        assert_eq!(
            coverage_clause_value(None, true, Some(50_000.0)),
            " · first 50,000 lines"
        );
        assert_eq!(coverage_clause_value(None, true, None), " · line bound hit");
        assert_eq!(
            coverage_clause_value(Some("00:00"), true, Some(1000.0)),
            " · since 00:00 · first 1,000 lines"
        );
        // A scan limit without the bound is not stated (the JS read the bound first).
        assert_eq!(coverage_clause_value(None, false, Some(50_000.0)), "");
        assert_eq!(
            calls_line_value(141.0, 4.0, ""),
            "141 client calls · 4 failed"
        );
        assert_eq!(calls_line_value(1.0, 0.0, ""), "1 client call");
        assert_eq!(calls_line_value(0.0, 0.0, ""), "0 client calls");
        assert_eq!(
            calls_line_value(1.0, 1.0, " · line bound hit"),
            "1 client call · 1 failed · line bound hit"
        );
        assert_eq!(
            calls_line_value(2.0, 0.0, " · since 09:41"),
            "2 client calls · since 09:41"
        );
    }

    #[test]
    fn seen_ago_states_minutes_past_an_hour_and_never_goes_negative() {
        let now = 1_000_000_000_000.0;
        let cases: &[(f64, &str)] = &[
            (0.0, "0s ago"),
            (499.0, "0s ago"),
            (500.0, "1s ago"), // Math.round(0.5) is 1
            (15_000.0, "15s ago"),
            (59_499.0, "59s ago"),
            (59_500.0, "1m ago"), // 60s rounded minutes: 1
            ((7 as f64) * 60_000.0, "7m ago"),
            ((89 as f64) * 60_000.0, "1h 29m ago"),
            ((60 + 49) as f64 * 60_000.0, "1h 49m ago"),
            (3_600_000.0, "1h ago"),
            ((3 as f64) * 3_600_000.0, "3h ago"),
            (
                (23 as f64) * 3_600_000.0 + (59 as f64) * 60_000.0,
                "23h 59m ago",
            ),
            ((24 as f64) * 3_600_000.0, "1d 0h ago"),
            ((29 as f64) * 3_600_000.0, "1d 5h ago"),
            ((49 as f64) * 3_600_000.0, "2d 1h ago"),
        ];
        for (elapsed, expected) in cases {
            assert_eq!(
                &seen_ago_value(now - elapsed, now),
                expected,
                "elapsed={elapsed}"
            );
        }
        // A clock behind the moment clamps to zero; NaN/Infinity propagate as JS spelled them.
        assert_eq!(seen_ago_value(now + 5_000.0, now), "0s ago");
        assert_eq!(seen_ago_value(f64::NAN, now), "NaNd NaNh ago");
        assert_eq!(seen_ago_value(now, f64::NAN), "NaNd NaNh ago");
        assert_eq!(
            seen_ago_value(now - f64::INFINITY, now),
            "Infinityd NaNh ago"
        );
    }

    #[test]
    fn last_heard_reads_frame_then_left_then_seen() {
        assert_eq!(
            last_heard_value(Some(300.0), Some(200.0), Some(100.0)),
            Some(300.0)
        );
        assert_eq!(
            last_heard_value(None, Some(200.0), Some(100.0)),
            Some(200.0)
        );
        assert_eq!(last_heard_value(None, None, Some(100.0)), Some(100.0));
        assert_eq!(last_heard_value(None, None, None), None);
        // 0 is a moment, not an absence.
        assert_eq!(last_heard_value(Some(0.0), Some(200.0), None), Some(0.0));
        assert_eq!(last_heard_value(None, Some(0.0), Some(100.0)), Some(0.0));
    }

    #[test]
    fn presence_text_is_one_word_one_age_one_casing() {
        let now = 1_000_000_000_000.0;
        assert_eq!(
            presence_text_value(true, Some(now - 15_000.0), None, None, now),
            "online · seen 15s ago"
        );
        assert_eq!(
            presence_text_value(false, Some(now - 53.0 * 3_600_000.0), None, None, now),
            "offline · last seen 2d 5h ago"
        );
        assert_eq!(presence_text_value(true, None, None, None, now), "online");
        assert_eq!(presence_text_value(false, None, None, None, now), "offline");
        assert_eq!(
            presence_text_value(
                false,
                None,
                Some(now - (7 as f64) * 60_000.0),
                Some(now - (3 as f64) * 3_600_000.0),
                now
            ),
            "offline · last seen 7m ago"
        );
        assert_eq!(
            presence_text_value(true, Some(0.0), None, None, now),
            "online · seen 11574d 1h ago"
        );
    }

    #[test]
    fn short_device_name_drops_only_a_separator_prefix_every_name_shares() {
        let desktops: Vec<String> = ["DESKTOP-9VH92BJ", "DESKTOP-14RJCR8", "DESKTOP-CPH4KB2"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            short_device_name_value("DESKTOP-9VH92BJ", &desktops),
            "9VH92BJ"
        );
        assert_eq!(
            short_device_name_value("DESKTOP-14RJCR8", &desktops),
            "14RJCR8"
        );
        assert_eq!(
            short_device_name_value("DESKTOP-CPH4KB2", &desktops),
            "CPH4KB2"
        );
        let own = |names: &[&str]| names.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            short_device_name_value("workshop", &own(&["workshop", "attic", "studio"])),
            "workshop"
        );
        assert_eq!(
            short_device_name_value("alpha1", &own(&["alpha1", "alpha2"])),
            "alpha1"
        );
        assert_eq!(
            short_device_name_value("alpha2", &own(&["alpha1", "alpha2"])),
            "alpha2"
        );
        assert_eq!(
            short_device_name_value("DESKTOP-9VH92BJ", &own(&["DESKTOP-9VH92BJ"])),
            "DESKTOP-9VH92BJ"
        );
        // Empty fleet entries are filtered before the count; a name equal to the
        // shared prefix — or not starting with it — stays whole.
        assert_eq!(
            short_device_name_value(
                "DESKTOP-9VH92BJ",
                &own(&["", "DESKTOP-9VH92BJ", "", "DESKTOP-CPH4KB2"])
            ),
            "9VH92BJ"
        );
        assert_eq!(
            short_device_name_value("DESKTOP-", &own(&["DESKTOP-", "DESKTOP-X"])),
            "DESKTOP-"
        );
        assert_eq!(
            short_device_name_value("other", &own(&["DESKTOP-A", "DESKTOP-B"])),
            "other"
        );
        assert_eq!(
            short_device_name_value("", &own(&["DESKTOP-A", "DESKTOP-B"])),
            ""
        );
        assert_eq!(short_device_name_value("DESKTOP-A", &own(&[])), "DESKTOP-A");
        // Unicode letters are word characters for the separator test.
        assert_eq!(
            short_device_name_value("日本-1", &own(&["日本-1", "日本-2"])),
            "1"
        );
        assert_eq!(
            short_device_name_value("日本語1", &own(&["日本語1", "日本語2"])),
            "日本語1"
        );
    }

    #[test]
    fn duration_age_keeps_the_shared_scale() {
        let cases: &[(f64, &str)] = &[
            (0.0, "0s"),
            (499.0, "0s"),
            (500.0, "1s"),
            (42_000.0, "42s"),
            (59_999.0, "1m 00s"), // rounds to 60 seconds
            (185_000.0, "3m 05s"),
            (3_599_999.0, "1h 00m"), // rounds up through the hour
            (7_800_000.0, "2h 10m"),
            (86_399_999.0, "1d 0h"),
            (273_600_000.0, "3d 4h"),
        ];
        for (input, expected) in cases {
            assert_eq!(&duration_age_value(*input), expected, "input={input}");
        }
        assert_eq!(duration_age_value(-5_000.0), "0s");
        assert_eq!(duration_age_value(f64::NAN), "NaNd NaNh");
        assert_eq!(duration_age_value(f64::INFINITY), "Infinityd NaNh");
    }

    #[test]
    fn compact_age_floors_so_a_short_age_never_claims_the_next_unit() {
        let cases: &[(f64, &str)] = &[
            (0.0, "0s"),
            (12_000.0, "12s"),
            (59_999.0, "59s"),
            (60_000.0, "1m"),
            (61_000.0, "1m"),
            ((5 as f64) * 60_000.0, "5m"),
            ((59 as f64) * 60_000.0 + 59_000.0, "59m"),
            ((2 as f64) * 3_600_000.0, "2h"),
            ((23 as f64) * 3_600_000.0 + (59 as f64) * 60_000.0, "23h"),
            ((24 as f64) * 3_600_000.0, "1d"),
            ((3 as f64) * 86_400_000.0, "3d"),
        ];
        for (input, expected) in cases {
            assert_eq!(&compact_age_value(*input), expected, "input={input}");
        }
        assert_eq!(compact_age_value(-5_000.0), "0s");
        assert_eq!(compact_age_value(f64::NAN), "NaNd");
        assert_eq!(compact_age_value(f64::INFINITY), "Infinityd");
    }

    #[test]
    fn span_text_rounds_drops_zero_remainders_and_has_no_day_unit() {
        let cases: &[(f64, &str)] = &[
            (0.0, "0s"),
            (45_000.0, "45s"),
            (59_600.0, "1m"), // rounds to the minute; zero seconds drop
            (60_000.0, "1m"),
            (90_000.0, "1m 30s"),
            (130_000.0, "2m 10s"),
            ((65 as f64) * 60_000.0, "1h 5m"),
            ((17 as f64) * 3_600_000.0, "17h"),
            ((25 as f64) * 3_600_000.0, "25h"), // past a day is still hours here
            (26.5 * 3_600_000.0, "26h 30m"),
        ];
        for (input, expected) in cases {
            assert_eq!(&span_text_value(*input), expected, "input={input}");
        }
        assert_eq!(span_text_value(-45_000.0), "-45s");
        assert_eq!(span_text_value(-90_000.0), "-90s");
        assert_eq!(span_text_value(f64::NAN), "NaNh NaNm");
        assert_eq!(span_text_value(f64::INFINITY), "Infinityh NaNm");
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
            Some(EntryPin {
                device_id: dev(),
                spki_sha256: Some(spki())
            })
        );
        let proxy = format!(r#"{{"device_id":"{}","spki_sha256":null}}"#, dev());
        assert_eq!(
            parse_pin_str(&proxy),
            Some(EntryPin {
                device_id: dev(),
                spki_sha256: None
            })
        );
        // Extra fields were ignored by the JS reader and stay ignored.
        let extra = format!(
            r#"{{"device_id":"{}","spki_sha256":null,"note":"x"}}"#,
            dev()
        );
        assert_eq!(parse_pin_str(&extra).map(|p| p.device_id), Some(dev()));
        for raw in [
            "", " ", "not json", "null", "[]", "123", "\"x\"", "{}", "{}",
        ] {
            assert_eq!(parse_pin_str(raw), None, "raw={raw:?}");
        }
        let upper_dev = format!(r#"{{"device_id":"{}","spki_sha256":null}}"#, "A".repeat(64));
        assert_eq!(parse_pin_str(&upper_dev), None);
        let short_dev = format!(r#"{{"device_id":"{}","spki_sha256":null}}"#, "a".repeat(63));
        assert_eq!(parse_pin_str(&short_dev), None);
        let upper_spki = format!(
            r#"{{"device_id":"{}","spki_sha256":"{}"}}"#,
            dev(),
            "A".repeat(64)
        );
        assert_eq!(parse_pin_str(&upper_spki), None);
        let numeric_spki = format!(r#"{{"device_id":"{}","spki_sha256":123}}"#, dev());
        assert_eq!(parse_pin_str(&numeric_spki), None);
        let missing_spki = format!(r#"{{"device_id":"{}"}}"#, dev());
        assert_eq!(
            parse_pin_str(&missing_spki),
            None,
            "missing spki is not null"
        );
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
        for bad in [
            "a".repeat(31),
            "a".repeat(129),
            "A".repeat(32),
            "g".repeat(32),
            String::new(),
        ] {
            let blocked = nonce_decision(&bad).unwrap_err();
            assert_eq!(blocked["code"], CODE_INVALID);
            assert_eq!(
                blocked["message"],
                format!(
                    "{CODE_INVALID}: the request nonce is not 32 to 128 lowercase hex characters"
                )
            );
            assert_eq!(blocked["deviceId"], Value::Null);
        }
    }

    #[test]
    fn canonical_message_joins_the_signed_fields_in_order() {
        assert_eq!(
            canonical_message(
                &dev(),
                "direct",
                Some(&spki()),
                "door.example",
                &nonce(),
                "1765000000000"
            ),
            [
                "entry.identity.v1",
                &dev(),
                "direct",
                &spki(),
                "door.example",
                &nonce(),
                "1765000000000"
            ]
            .join("\n")
        );
        assert_eq!(
            canonical_message(&dev(), "proxy", None, "door.example", &nonce(), "0"),
            [
                "entry.identity.v1",
                &dev(),
                "proxy",
                "",
                "door.example",
                &nonce(),
                "0"
            ]
            .join("\n")
        );
    }

    #[test]
    fn validate_accepts_direct_and_proxy_documents() {
        let direct = validate_document(&valid_direct(), &nonce(), "door.example")
            .ok()
            .expect("direct");
        assert_eq!(
            direct.pin,
            EntryPin {
                device_id: dev(),
                spki_sha256: Some(spki())
            }
        );
        assert_eq!(
            direct.document["tls"],
            json!({ "mode": "direct", "spki_sha256": spki() })
        );
        assert_eq!(
            direct.canonical_message,
            [
                "entry.identity.v1",
                &dev(),
                "direct",
                &spki(),
                "door.example",
                &nonce(),
                "1765000000000"
            ]
            .join("\n")
        );
        let proxy = validate_document(&valid_proxy(), &nonce(), "door.example")
            .ok()
            .expect("proxy");
        assert_eq!(
            proxy.pin,
            EntryPin {
                device_id: dev(),
                spki_sha256: None
            }
        );
        assert_eq!(
            proxy.canonical_message,
            [
                "entry.identity.v1",
                &dev(),
                "proxy",
                "",
                "door.example",
                &nonce(),
                "1765000000000"
            ]
            .join("\n")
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
            let validated = validate_document(&doc, &nonce(), "door.example")
                .ok()
                .expect("boundary");
            assert!(
                validated.canonical_message.ends_with(text),
                "{}",
                validated.canonical_message
            );
        }
    }

    #[test]
    fn validate_rejects_each_defect_with_the_first_sentence() {
        let d = dev();
        // Not an object (deviceId is always null here).
        for raw in [
            json!("x"),
            json!([1, 2]),
            Value::Null,
            json!(42),
            json!(true),
        ] {
            assert_blocked(&raw, "the identity document is not an object", None);
        }
        // Schema first; a valid-shaped device id still rides along, an invalid one does not.
        assert_blocked(
            &mutated(&valid_direct(), |c| {
                c.insert("schema".into(), json!("entry.identity.v2"));
            }),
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
        for bad_dev in [
            json!("A".repeat(64)),
            json!("a".repeat(63)),
            json!("a".repeat(65)),
            json!(123),
            Value::Null,
        ] {
            assert_blocked(
                &mutated(&valid_direct(), |c| {
                    c.insert("device_id".into(), bad_dev);
                }),
                "the device id is not an Ed25519 public key in lowercase hex",
                None,
            );
        }
        // tls block and mode.
        for bad_tls in [Value::Null, json!([1]), json!("direct"), json!(7)] {
            assert_blocked(
                &mutated(&valid_direct(), |c| {
                    c.insert("tls".into(), bad_tls);
                }),
                "the identity document has no tls block",
                Some(&d),
            );
        }
        assert_blocked(
            &mutated(&valid_direct(), |c| {
                c.remove("tls");
            }),
            "the identity document has no tls block",
            Some(&d),
        );
        for bad_mode in [json!("DIRECT"), json!(""), json!(7), Value::Null] {
            assert_blocked(
                &mutated(&valid_direct(), |c| {
                    c.insert(
                        "tls".into(),
                        json!({ "mode": bad_mode, "spki_sha256": spki() }),
                    );
                }),
                "the tls mode is neither direct nor proxy",
                Some(&d),
            );
        }
        // SPKI per mode.
        for bad_spki in [
            Value::Null,
            json!("A".repeat(64)),
            json!("a".repeat(63)),
            json!(123),
        ] {
            assert_blocked(
                &mutated(&valid_direct(), |c| {
                    c.insert(
                        "tls".into(),
                        json!({ "mode": "direct", "spki_sha256": bad_spki }),
                    );
                }),
                "a direct document must carry the certificate SPKI hash as 64 lowercase hex",
                Some(&d),
            );
        }
        assert_blocked(
            &mutated(&valid_direct(), |c| {
                c.insert("tls".into(), json!({ "mode": "direct" }));
            }),
            "a direct document must carry the certificate SPKI hash as 64 lowercase hex",
            Some(&d),
        );
        assert_blocked(
            &mutated(&valid_proxy(), |c| {
                c.insert(
                    "tls".into(),
                    json!({ "mode": "proxy", "spki_sha256": spki() }),
                );
            }),
            "a proxy document must not carry an SPKI hash",
            Some(&d),
        );
        assert_blocked(
            &mutated(&valid_proxy(), |c| {
                c.insert("tls".into(), json!({ "mode": "proxy" }));
            }),
            "a proxy document must not carry an SPKI hash",
            Some(&d),
        );
        // Host presence, then host binding.
        for bad_host in [
            json!(""),
            json!("   "),
            json!("\t\n"),
            json!(443),
            Value::Null,
        ] {
            assert_blocked(
                &mutated(&valid_direct(), |c| {
                    c.insert("host".into(), bad_host);
                }),
                "the identity document has no host",
                Some(&d),
            );
        }
        assert_blocked(
            &mutated(&valid_direct(), |c| {
                c.remove("host");
            }),
            "the identity document has no host",
            Some(&d),
        );
        assert_blocked(
            &mutated(&valid_direct(), |c| {
                c.insert("host".into(), json!("other.example"));
            }),
            "the identity document was signed for a different host than this origin",
            Some(&d),
        );
        // Nonce echo.
        for bad_nonce in [json!("cd".repeat(16)), json!(42), Value::Null] {
            assert_blocked(
                &mutated(&valid_direct(), |c| {
                    c.insert("nonce".into(), bad_nonce);
                }),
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
                &mutated(&valid_direct(), |c| {
                    c.insert("issued_at_ms".into(), bad_issued);
                }),
                "the identity document's issued_at_ms is not a non-negative integer",
                Some(&d),
            );
        }
        assert_blocked(
            &mutated(&valid_direct(), |c| {
                c.remove("issued_at_ms");
            }),
            "the identity document's issued_at_ms is not a non-negative integer",
            Some(&d),
        );
        // Signature shape.
        for bad_sig in [
            json!("b".repeat(127)),
            json!("B".repeat(128)),
            json!(""),
            json!(42),
            Value::Null,
        ] {
            assert_blocked(
                &mutated(&valid_direct(), |c| {
                    c.insert("signature".into(), bad_sig);
                }),
                "the signature is not 128 lowercase hex characters",
                Some(&d),
            );
        }
        // First defect wins: mode before host, nonce before issued_at_ms.
        assert_blocked(
            &mutated(&valid_direct(), |c| {
                c.insert(
                    "tls".into(),
                    json!({ "mode": "bogus", "spki_sha256": spki() }),
                );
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
        assert_eq!(
            rejected["message"],
            format!("{CODE_INVALID}: the identity document's signature does not verify")
        );
        assert_eq!(rejected["deviceId"], json!(dev()));
        for outcome in ["failed", "anything-else", ""] {
            let failed = signature_decision(outcome, &dev()).unwrap_err();
            assert_eq!(
                failed["message"],
                format!(
                    "{CODE_INVALID}: the signature verifier failed, so this door is not trusted"
                ),
                "outcome={outcome:?}"
            );
        }
    }

    #[test]
    fn pin_decision_is_the_tofu_state_machine() {
        let stored_direct = format!(r#"{{"device_id":"{}","spki_sha256":"{}"}}"#, dev(), spki());
        let stored_proxy = format!(r#"{{"device_id":"{}","spki_sha256":null}}"#, dev());
        let other_dev = "c".repeat(64);
        assert!(matches!(
            pin_decision(None, &dev(), Some(&spki())),
            PinDecision::StoreFirstVisit
        ));
        assert!(matches!(
            pin_decision(Some(&stored_direct), &dev(), Some(&spki())),
            PinDecision::OkExisting
        ));
        assert!(matches!(
            pin_decision(Some(&stored_proxy), &dev(), None),
            PinDecision::OkExisting
        ));
        for corrupt in ["", "garbage", "{}", "null"] {
            match pin_decision(Some(corrupt), &dev(), Some(&spki())) {
                PinDecision::Blocked(b) => assert_eq!(
                    b["message"],
                    format!(
                        "{CODE_INVALID}: the stored pin is corrupt, so this door is not trusted"
                    ),
                    "stored={corrupt:?}"
                ),
                _ => panic!("corrupt stored pin must block: {corrupt:?}"),
            }
        }
        for (stored, spki_arg) in [
            (
                format!(
                    r#"{{"device_id":"{}","spki_sha256":"{}"}}"#,
                    other_dev,
                    spki()
                ),
                Some(spki()),
            ),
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

    #[test]
    fn principal_assertion_message_matches_the_typed_join() {
        let claims = r#"{"v":1,"workspace":"ws","principal":"op","role":"admin","services":["files","runs"],"grant_epoch":7,"issued_at_ms":1700000000000,"expires_at_ms":1700003600000,"audience":"workspace","policy":"p1","holder":"ab12","allow_destructive":true,"nonce":"n-1"}"#;
        assert_eq!(
            principal_assertion_message_json(claims),
            "principal-assertion\n1\nws\nop\nadmin\nfiles,runs\n7\n1700000000000\n1700003600000\nworkspace\np1\nab12\ntrue\nn-1"
        );
        // `services` is the one optional member: absent spells the empty line.
        let no_services = r#"{"v":1,"workspace":"ws","principal":"op","role":"admin","grant_epoch":0,"issued_at_ms":0,"expires_at_ms":1,"audience":"workspace","policy":"p1","holder":"ab12","allow_destructive":false,"nonce":"n-1"}"#;
        assert_eq!(
            principal_assertion_message_json(no_services),
            "principal-assertion\n1\nws\nop\nadmin\n\n0\n0\n1\nworkspace\np1\nab12\nfalse\nn-1"
        );
        // JS number spelling behind String(...): exponential at 1e21, plain below it.
        let big = r#"{"v":1,"workspace":"ws","principal":"op","role":"admin","services":[],"grant_epoch":1e21,"issued_at_ms":9007199254740991,"expires_at_ms":2,"audience":"workspace","policy":"p1","holder":"ab12","allow_destructive":false,"nonce":"n-1"}"#;
        assert_eq!(
            principal_assertion_message_json(big),
            "principal-assertion\n1\nws\nop\nadmin\n\n1e+21\n9007199254740991\n2\nworkspace\np1\nab12\nfalse\nn-1"
        );
    }

    #[test]
    fn principal_holder_proof_message_matches_the_typed_join() {
        let proof = r#"{"v":1,"assertion_hash":"hash","nonce":"deadbeef","issued_at_ms":1700000000000,"target":"page:0123","request_hash":"req"}"#;
        assert_eq!(
            principal_holder_proof_message_json(proof),
            "holder-proof\n1\nhash\ndeadbeef\n1700000000000\npage:0123\nreq"
        );
        let zero = r#"{"v":0,"assertion_hash":"","nonce":"","issued_at_ms":0,"target":"","request_hash":""}"#;
        assert_eq!(
            principal_holder_proof_message_json(zero),
            "holder-proof\n0\n\n\n0\n\n"
        );
    }

    #[test]
    fn principal_canonical_json_sorts_keys_and_spells_scalars_like_js() {
        // The pre-existing principal.test.ts expectation, verbatim.
        assert_eq!(
            principal_canonical_json(r#"{"b":[2,1],"a":{"d":null,"c":true}}"#),
            r#"{"a":{"c":true,"d":null},"b":[2,1]}"#
        );
        // Arrays keep order; nested objects sort at every depth.
        assert_eq!(
            principal_canonical_json(r#"[{"y":1,"x":[3,{"b":0,"a":0}]},null]"#),
            r#"[{"x":[3,{"a":0,"b":0}],"y":1},null]"#
        );
        // Scalars: JSON.stringify spellings, including -0, exponential thresholds, escapes.
        for (input, expected) in [
            ("null", "null"),
            ("true", "true"),
            ("false", "false"),
            ("0", "0"),
            ("-0", "0"),
            ("123.5", "123.5"),
            ("1e21", "1e+21"),
            ("1e-7", "1e-7"),
            ("0.000001", "0.000001"),
            ("9007199254740991", "9007199254740991"),
            (r#""a\"b\\c\nd""#, r#""a\"b\\c\nd""#),
            (r#""é""#, "\"é\""),
            ("[]", "[]"),
            ("{}", "{}"),
            ("[[null]]", "[[null]]"),
        ] {
            assert_eq!(principal_canonical_json(input), expected, "input={input}");
        }
        // An unparseable text fails closed to "null" (the seam never sends one).
        assert_eq!(principal_canonical_json(""), "null");
        assert_eq!(principal_canonical_json("{"), "null");
    }

    #[test]
    fn principal_canonical_json_sorts_keys_by_utf16_code_units() {
        // JS Object.keys().sort() compares UTF-16 units: an astral key (high surrogate
        // U+D83D) sorts before U+E000, where Unicode-scalar order would put it last.
        let input = "{\"\\uE000\":1,\"\\uD83D\\uDE00\":2,\"a\":3}";
        assert_eq!(
            principal_canonical_json(input),
            "{\"a\":3,\"\u{1F600}\":2,\"\u{E000}\":1}"
        );
        // Duplicate keys in the JSON text collapse exactly as JSON.parse collapses them
        // (last wins) before the shell could ever see the value.
        assert_eq!(principal_canonical_json(r#"{"a":1,"a":2}"#), r#"{"a":2}"#);
    }

    fn classify(status: f64, status_text: &str, body: &str) -> Value {
        serde_json::from_str(&terminal_classify_body_json(status, status_text, body))
            .expect("decision is JSON text")
    }

    #[test]
    fn terminal_classify_reads_results_and_device_refusals() {
        let ok = classify(
            200.0,
            "OK",
            r#"{"result":{"content":[{"type":"text","text":"hello"}]}}"#,
        );
        assert_eq!(ok["kind"], json!("result"));
        assert_eq!(ok["text"], json!("hello"));
        // No content at all still answers the empty string through the shell's `?? ""`.
        let bare = classify(200.0, "OK", r#"{"result":{}}"#);
        assert_eq!(bare["kind"], json!("result"));
        assert_eq!(bare["text"], Value::Null);
        let null_body = classify(200.0, "OK", "null");
        assert_eq!(null_body["kind"], json!("result"));
        assert_eq!(null_body["text"], Value::Null);
        // Content reached by JS index access: an object's "0" member counts.
        let obj_content = classify(
            200.0,
            "OK",
            r#"{"result":{"content":{"0":{"text":"obj-content"}}}}"#,
        );
        assert_eq!(obj_content["text"], json!("obj-content"));
        // A non-string text is no text.
        let numeric = classify(200.0, "OK", r#"{"result":{"content":[{"text":7}]}}"#);
        assert_eq!(numeric["text"], Value::Null);
        // The device's own refusal passes through; empty objects are truthy in JS.
        for body in [
            r#"{"result":{"isError":true,"content":[{"text":"no such session"}]}}"#,
            r#"{"result":{"isError":"yes","content":[{"text":"no such session"}]}}"#,
            r#"{"result":{"isError":{},"content":[{"text":"no such session"}]}}"#,
            r#"{"result":{"isError":1,"content":[{"text":"no such session"}]}}"#,
        ] {
            let refused = classify(200.0, "OK", body);
            assert_eq!(refused["kind"], json!("device_error"), "body={body}");
            assert_eq!(refused["message"], json!("no such session"), "body={body}");
            assert_eq!(refused["delivery"], json!("answered"), "body={body}");
        }
        // isError with no readable text refuses with the machine-refused sentence.
        let no_text = classify(
            200.0,
            "OK",
            r#"{"result":{"isError":true,"content":[{"text":7}]}}"#,
        );
        assert_eq!(no_text["message"], json!("the machine refused"));
        // isError false is a result, not a refusal.
        let not_error = classify(
            200.0,
            "OK",
            r#"{"result":{"isError":false,"content":[{"text":"fine"}]}}"#,
        );
        assert_eq!(not_error["kind"], json!("result"));
        assert_eq!(not_error["text"], json!("fine"));
        // A non-object result carries neither isError nor text.
        let string_result = classify(200.0, "OK", r#"{"result":"oops"}"#);
        assert_eq!(string_result["kind"], json!("result"));
        assert_eq!(string_result["text"], Value::Null);
    }

    #[test]
    fn terminal_classify_string_errors_need_the_explicit_pre_send_proof() {
        // 503 + delivery:"not_sent" + a pre-send code is the only not-sent proof; the
        // recovery sentence replaces the console's code and never echoes its message.
        for code in ["device not connected", "device reconnecting", "device busy"] {
            let body = format!(
                r#"{{"error":"{code}","delivery":"not_sent","message":"private credential must stay hidden"}}"#
            );
            let decision = classify(503.0, "Service Unavailable", &body);
            assert_eq!(decision["kind"], json!("string_error"), "code={code}");
            assert_eq!(decision["delivery"], json!("not_sent"), "code={code}");
            assert_eq!(
                decision["message"],
                json!(terminal_console_failure(code)),
                "code={code}"
            );
        }
        // The same code without the delivery proof is only unknown.
        let unproven = classify(503.0, "Service Unavailable", r#"{"error":"device busy"}"#);
        assert_eq!(unproven["delivery"], json!("outcome_unknown"));
        assert_eq!(
            unproven["message"],
            json!("this machine is busy; try again in a moment")
        );
        // An unknown code carrying the label is not trusted, and echoes as itself.
        let edge = classify(
            503.0,
            "Service Unavailable",
            r#"{"error":"edge_unavailable","delivery":"not_sent"}"#,
        );
        assert_eq!(edge["delivery"], json!("outcome_unknown"));
        assert_eq!(edge["message"], json!("edge_unavailable"));
        // A 4xx string code is definitive but its additive message is never echoed.
        let refused = classify(
            403.0,
            "Forbidden",
            r#"{"error":"grant_expired","message":"private credential must stay hidden"}"#,
        );
        assert_eq!(refused["delivery"], json!("answered"));
        assert_eq!(refused["message"], json!("grant_expired"));
        // Each mapped sentence, verbatim.
        for (code, sentence) in [
            ("device disconnected", "the machine disconnected before the console heard the result"),
            ("device timeout", "the console stopped waiting for the machine"),
            (
                "device did not answer",
                "the machine accepted the request but did not answer before the console stopped waiting",
            ),
            (
                "device not connected",
                "this machine is not connected; connect it, then try again",
            ),
            (
                "device reconnecting",
                "this machine is reconnecting; try again in a moment",
            ),
        ] {
            let body = format!(r#"{{"error":"{code}"}}"#);
            let decision = classify(502.0, "Bad Gateway", &body);
            assert_eq!(decision["message"], json!(sentence), "code={code}");
            assert_eq!(decision["delivery"], json!("outcome_unknown"), "code={code}");
        }
    }

    #[test]
    fn terminal_classify_object_errors_and_http_fallback() {
        let rpc = classify(
            200.0,
            "OK",
            r#"{"error":{"code":-32003,"message":"the device is busy"}}"#,
        );
        assert_eq!(rpc["kind"], json!("object_error"));
        assert_eq!(rpc["code"], json!(-32003));
        assert_eq!(rpc["message"], json!("the device is busy"));
        assert_eq!(rpc["delivery"], json!("answered"));
        // A 5xx object error stays unknown; a missing/non-number code reads null, and a
        // non-string message reads null (the shell spells JSON.stringify(error)).
        let server = classify(
            500.0,
            "Internal Server Error",
            r#"{"error":{"code":"x","message":5}}"#,
        );
        assert_eq!(server["kind"], json!("object_error"));
        assert_eq!(server["code"], Value::Null);
        assert_eq!(server["message"], Value::Null);
        assert_eq!(server["delivery"], json!("outcome_unknown"));
        // Empty string / zero errors are falsy in JS and fall through to the HTTP branch;
        // the empty array is truthy and takes the object branch.
        let empty_str = classify(500.0, "Internal Server Error", r#"{"error":""}"#);
        assert_eq!(empty_str["kind"], json!("http_error"));
        assert_eq!(empty_str["message"], json!("500 Internal Server Error"));
        let empty_arr = classify(500.0, "Internal Server Error", r#"{"error":[]}"#);
        assert_eq!(empty_arr["kind"], json!("object_error"));
        assert_eq!(empty_arr["message"], Value::Null);
        // No error at all on a non-2xx answer is the status line, delivery by default rule.
        let nf = classify(404.0, "Not Found", r#"{}"#);
        assert_eq!(nf["kind"], json!("http_error"));
        assert_eq!(nf["message"], json!("404 Not Found"));
        assert_eq!(nf["delivery"], json!("answered"));
        let gw = classify(502.0, "Bad Gateway", "null");
        assert_eq!(gw["delivery"], json!("outcome_unknown"));
    }

    #[test]
    fn terminal_not_json_bounds_non_json_answers_to_sentences() {
        // A web page names who answered; the markup is never quoted.
        assert_eq!(
            terminal_not_json("<!doctype html><html lang=\"en\">", 200.0),
            "the edge answered this call with a web page, not the console (HTTP 200)"
        );
        // JS trim removes a BOM before the `<` test.
        assert_eq!(
            terminal_not_json("\u{FEFF}<html>", 200.0),
            "the edge answered this call with a web page, not the console (HTTP 200)"
        );
        // One short line is the proxy's own sentence, kept verbatim (trimmed).
        assert_eq!(
            terminal_not_json(
                "  upstream connect error or disconnect/reset before headers  ",
                502.0
            ),
            "upstream connect error or disconnect/reset before headers"
        );
        // Longer than 80 UTF-16 units is bounded to the status.
        assert_eq!(
            terminal_not_json(&"x".repeat(200), 504.0),
            "the answer was not JSON (HTTP 504)"
        );
        // The 80 bound counts UTF-16 units: 78 ASCII + one astral char is exactly 80.
        let exactly = format!("{}😀", "x".repeat(78));
        assert_eq!(terminal_not_json(&exactly, 504.0), exactly);
        let over = format!("{}😀", "x".repeat(79));
        assert_eq!(
            terminal_not_json(&over, 504.0),
            "the answer was not JSON (HTTP 504)"
        );
        // A short multi-line text still keeps only its first line.
        assert_eq!(
            terminal_not_json("first line\nsecond line here ok", 502.0),
            "first line"
        );
        // Whitespace-only has no first line to keep.
        assert_eq!(
            terminal_not_json("  \n  ", 500.0),
            "the answer was not JSON (HTTP 500)"
        );
    }

    #[test]
    fn terminal_default_delivery_and_tool_failure_keep_certainty_separate() {
        assert_eq!(terminal_default_delivery(true, 200.0), "answered");
        assert_eq!(terminal_default_delivery(true, 503.0), "answered");
        assert_eq!(terminal_default_delivery(false, 404.0), "answered");
        assert_eq!(terminal_default_delivery(false, 400.0), "answered");
        assert_eq!(terminal_default_delivery(false, 499.0), "answered");
        assert_eq!(terminal_default_delivery(false, 500.0), "outcome_unknown");
        assert_eq!(terminal_default_delivery(false, 503.0), "outcome_unknown");
        assert_eq!(terminal_default_delivery(false, 200.0), "outcome_unknown");
        assert_eq!(terminal_default_delivery(false, 0.0), "outcome_unknown");

        assert_eq!(
            terminal_tool_failure(false, "not_sent", "this machine is busy; try again in a moment"),
            "the console did not send this call to the machine: this machine is busy; try again in a moment"
        );
        assert_eq!(
            terminal_tool_failure(false, "outcome_unknown", "device busy"),
            "the call's outcome is unknown; the machine may still be working. Check the record before trying again. device busy"
        );
        // A device refusal keeps its sentence whatever the delivery says.
        assert_eq!(
            terminal_tool_failure(true, "outcome_unknown", "the machine refused"),
            "the machine refused"
        );
        assert_eq!(
            terminal_tool_failure(false, "answered", "grant_expired"),
            "grant_expired"
        );
        assert_eq!(terminal_tool_failure(true, "not_sent", "nope"), "nope");
    }

    fn api_decision(status: f64, ok: bool, status_text: &str, text: &str) -> Value {
        serde_json::from_str(&api_call_decision_json(status, ok, status_text, text))
            .expect("decision is JSON text")
    }

    #[test]
    fn api_call_decision_sentences_parse_failures_and_names_http_errors() {
        // A body that is not JSON is NoAnswer, and the sentence names who answered.
        let page = api_decision(401.0, false, "Unauthorized", "<!doctype html>");
        assert_eq!(page["kind"], json!("no_answer"));
        assert_eq!(
            page["message"],
            json!("the edge answered this read with a web page, not the console (HTTP 401)")
        );
        // Status 0 has no HTTP clause (a read that never got an answer).
        let lost = api_decision(0.0, false, "", "<html>");
        assert_eq!(lost["kind"], json!("no_answer"));
        assert_eq!(
            lost["message"],
            json!("the edge answered this read with a web page, not the console")
        );
        // An empty body parses as null: ok returns ok, a non-2xx answer is an HttpError with the
        // status text as its code.
        let empty_ok = api_decision(200.0, true, "OK", "");
        assert_eq!(empty_ok["kind"], json!("ok"));
        let empty_failed = api_decision(500.0, false, "Server Error", "");
        assert_eq!(empty_failed["code"], json!("Server Error"));
        // A 200 with a JSON body is ok; the shell parses `T` itself.
        assert_eq!(api_decision(200.0, true, "OK", r#"{"a":1}"#)["kind"], json!("ok"));
        // A non-2xx answer extracts the console's code and additive sentence.
        let refused = api_decision(
            403.0,
            false,
            "Forbidden",
            r#"{"error":"grant_expired","message":"ask the owner"}"#,
        );
        assert_eq!(refused["kind"], json!("http_error"));
        // f64 crosses as 403.0 in JSON text; JS reads both spellings as the number 403.
        assert_eq!(refused["status"].as_f64(), Some(403.0));
        assert_eq!(refused["code"], json!("grant_expired"));
        assert_eq!(refused["message"], json!("ask the owner"));
        // A body with no error object keeps the status text as its code.
        let bare = api_decision(500.0, false, "Internal Server Error", "null");
        assert_eq!(bare["code"], json!("Internal Server Error"));
        assert_eq!(bare["message"], Value::Null);
        // `??` falls back only on nullish: a non-string error crosses as it arrived.
        let odd = api_decision(400.0, false, "Bad Request", r#"{"error":5,"message":0}"#);
        assert_eq!(odd["code"], json!(5));
        assert_eq!(odd["message"], json!(0));
        let nulled = api_decision(400.0, false, "Bad Request", r#"{"error":null}"#);
        assert_eq!(nulled["code"], json!("Bad Request"));
    }

    #[test]
    fn api_audit_day_guard_requires_a_numeric_client_calls() {
        let guard = |body: &str| serde_json::from_str::<Value>(&api_audit_day_guard_json(body)).unwrap();
        assert_eq!(guard(r#"{"client_calls":0}"#)["ok"], json!(true));
        assert_eq!(guard(r#"{"client_calls":12}"#)["ok"], json!(true));
        for body in ["null", "[]", "5", r#""x""#, r#"{}"#, r#"{"client_calls":"12"}"#, r#"{"client_calls":null}"#] {
            let answer = guard(body);
            assert_eq!(answer["ok"], json!(false), "body={body}");
            assert_eq!(answer["reason"], json!("the day's answer carried no counts"), "body={body}");
        }
    }

    #[test]
    fn api_audit_export_error_splits_json_from_the_status_text() {
        let split = |body: &str| serde_json::from_str::<Value>(&api_audit_export_error_json("Payload Too Large", body)).unwrap();
        let json_refusal = split(r#"{"error":"too_big","message":"the window is too large"}"#);
        assert_eq!(json_refusal["code"], json!("too_big"));
        assert_eq!(json_refusal["message"], json!("the window is too large"));
        // A non-JSON proxy refusal keeps the status text and has no message.
        let proxy = split("<html>");
        assert_eq!(proxy["code"], json!("Payload Too Large"));
        assert_eq!(proxy["message"], Value::Null);
        // A JSON `null` body threw inside the old try, so it is the catch branch too.
        assert_eq!(split("null")["code"], json!("Payload Too Large"));
        // Other JSON shapes have no error field.
        assert_eq!(split("[1,2]")["code"], json!("Payload Too Large"));
        // A null code falls back, a null message stays null.
        let nulls = split(r#"{"error":null,"message":null}"#);
        assert_eq!(nulls["code"], json!("Payload Too Large"));
        assert_eq!(nulls["message"], Value::Null);
    }

    #[test]
    fn api_audit_export_filename_takes_the_first_nonempty_quoted_name() {
        assert_eq!(
            api_audit_export_filename(r#"attachment; filename="summrise-audit-2026-12-01.ndjson""#),
            "summrise-audit-2026-12-01.ndjson"
        );
        assert_eq!(api_audit_export_filename(""), "summrise-audit.ndjson");
        assert_eq!(api_audit_export_filename("attachment"), "summrise-audit.ndjson");
        assert_eq!(api_audit_export_filename(r#"filename="""#), "summrise-audit.ndjson");
        assert_eq!(
            api_audit_export_filename(r#"filename=""; filename="second.ndjson""#),
            "second.ndjson"
        );
        assert_eq!(api_audit_export_filename(r#"filename="unterminated"#), "summrise-audit.ndjson");
        assert_eq!(
            api_audit_export_filename(r#"filename="first.ndjson"; filename="second.ndjson""#),
            "first.ndjson"
        );
    }
}
