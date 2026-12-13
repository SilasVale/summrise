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
//! The fourth family is the session/live-activity merges: `sessionSpine.ts` whole (row
//! classification, grouping/adoption, goal dividers, counts, and the header / receipt-parts /
//! drift / group-end sentences) and the pure halves of `liveActivity.ts` (line, started-call,
//! device-event and reset parsing, the dropped count, the finished id, the device-line
//! derivation and the running-call cut). Both speak JSON text across the seam — the values are
//! the JSON-shaped `unknown`s `JSON.parse` produced, so absent-vs-`null` survives — and the
//! spine answers with row/group indexes so the shell hands back the caller's own row objects.
//! The `EventSource` subscription, `JSON.parse` of frame text and `Date.parse`/`Date.now`
//! stay in the TypeScript shell.

use serde_json::{json, Map, Number, Value};
use wasm_bindgen::prelude::*;

mod window_sentences;

pub use window_sentences::{
    cap_sentence, hub_window_sentence, match_clause_json, window_loading_sentence,
};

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

// ── Recovery line (the pure decision of recovery.ts) ────────────────────────────────────────
//
// THE RECOVERY LINE: was this machine away, and for how long, before it came back? The page has
// three records for one gap and one rule: the gap must be proven. The console's own channel pair
// (`last_outage`, served with the winning source) wins; the device's boot journal is the fallback;
// a console process that started inside the gap cannot vouch for it; and a gap under five minutes
// is a blip, not news.
//
// The decision is here; the shell (`recovery.ts`) keeps what needs the platform: `Date.now()`'s
// default, and the clock/date spellings in the sentence and title, which are themselves wasm
// (`format_span_text`, `format_clock_time`, `format_exact_moment` through the `logic.ts` seam).
// So this answers a decision as JSON text, mirroring the JS branch for branch: JSON has no NaN or
// Infinity, and `Number.isFinite` is exactly "the field is a JSON number" (a string, null or
// absent field is not a number the old code accepted either).

/// A recovery shorter than this is a blip, not news (`RECOVERY_FLOOR_MS` in recovery.ts).
const RECOVERY_FLOOR_MS: f64 = 5.0 * 60_000.0;

/// How far the device's app start may sit from the host's boot and still be that boot's entry.
const HOST_BOOT_MATCH_MS: f64 = 2.0 * 60_000.0;

/// A journal entry before the host boot cannot be its app start; a few seconds of clock skew is not.
const CLOCK_SLACK_MS: f64 = 5_000.0;

/// JS `Number.isFinite(value)` on one JSON field: only a JSON number can be a finite number.
fn json_number(value: &Value) -> Option<f64> {
    value.as_f64().filter(|number| number.is_finite())
}

/// A field of a JSON object, or `null` when the value is not an object or the field is absent.
///
/// JS reads a missing field and a field of a non-object as `undefined`, which every check in the
/// old code treated like a non-number; `null` is that same absence here.
fn json_field<'a>(object: &'a Value, key: &str) -> &'a Value {
    object.get(key).unwrap_or(&Value::Null)
}

/// Whether this console process began inside `[began_at, back_at]` (upper end included).
fn console_restarted_in(began_at: f64, back_at: f64, console_started_at: Option<f64>) -> bool {
    match console_started_at {
        Some(started) if started.is_finite() => started > began_at && started <= back_at,
        _ => false,
    }
}

/// The journal fallback: the gap between the app start at the host's own boot and the boot before.
fn journal_recovery(
    device: &Value,
    console_started_at: Option<f64>,
    now_ms: f64,
) -> Value {
    let host = json_field(device, "host");
    let Some(restarts) = json_field(host, "restarts").as_array() else {
        return Value::Null;
    };
    if restarts.len() < 2 {
        return Value::Null;
    }
    let Some(uptime_seconds) = json_number(json_field(host, "uptime_s")) else {
        return Value::Null;
    };
    if uptime_seconds < 0.0 {
        return Value::Null;
    }
    // The frame carrying `uptime_s` is the closest clock the page has to the host boot; the shell
    // passes the moment when it has no frame (`Date.now()` in the old code).
    let reference = json_number(json_field(device, "last_frame_ms")).unwrap_or(now_ms);
    let host_boot_at = reference - uptime_seconds * 1000.0;

    // The OLDEST entry inside the match window is the first app start after the host boot; a newer
    // entry in the same window is an app restart during that start, not the boot itself.
    let mut boot_index: Option<usize> = None;
    for (index, entry) in restarts.iter().enumerate() {
        let Some(at) = json_number(json_field(entry, "at_ms")) else {
            continue;
        };
        if at < host_boot_at - CLOCK_SLACK_MS {
            continue;
        }
        if at - host_boot_at > HOST_BOOT_MATCH_MS {
            continue;
        }
        boot_index = Some(index);
    }
    let Some(boot) = boot_index else {
        return Value::Null;
    };
    if boot + 1 >= restarts.len() {
        return Value::Null;
    }
    let (Some(back_at), Some(before_at)) = (
        json_number(json_field(&restarts[boot], "at_ms")),
        json_number(json_field(&restarts[boot + 1], "at_ms")),
    ) else {
        return Value::Null;
    };
    let gap = back_at - before_at;
    if gap <= 0.0 {
        return Value::Null;
    }
    if console_restarted_in(before_at, back_at, console_started_at) {
        return json!({ "kind": "restart", "title_ms": back_at, "source": "journal" });
    }
    if gap < RECOVERY_FLOOR_MS {
        return Value::Null;
    }
    json!({ "kind": "journal", "title_ms": back_at, "source": "journal", "gap_ms": gap })
}

/// The decision, mirroring `recoveryStory`: `null`, a restart, an outage pair or a journal gap.
fn recovery_story_value(
    device: &Value,
    console_started_at: Option<f64>,
    now_ms: f64,
) -> Value {
    if device.is_null() {
        return Value::Null;
    }
    let outage = json_field(device, "last_outage");
    if let (Some(away_ms), Some(back_at_ms)) = (
        json_number(json_field(outage, "away_ms")),
        json_number(json_field(outage, "back_at_ms")),
    ) {
        if away_ms > 0.0 {
            // The console serves one outage with the winning source; an absent source is an older
            // payload, whose pair was always the console's own.
            let source = if json_field(outage, "source").as_str() == Some("device") {
                "device"
            } else {
                "console"
            };
            let began_at = back_at_ms - away_ms;
            if console_restarted_in(began_at, back_at_ms, console_started_at) {
                return json!({ "kind": "restart", "title_ms": back_at_ms, "source": source });
            }
            if away_ms < RECOVERY_FLOOR_MS {
                return Value::Null;
            }
            return json!({
                "kind": "outage",
                "title_ms": back_at_ms,
                "source": source,
                "away_ms": away_ms,
            });
        }
    }
    journal_recovery(device, console_started_at, now_ms)
}

/// The recovery line's decision as JSON text: `null` when no gap is proven, else
/// `{"kind":"restart"|"outage"|"journal","title_ms":N,"source":S,…}` with `away_ms` or `gap_ms`.
///
/// `device_json` is `JSON.stringify` of the fleet row's recovery fields (`null` for no row):
/// `last_outage`, `last_frame_ms` and `host.{restarts,uptime_s}`. `console_started_at` is
/// `/health`'s uptime turned into the moment the console process began, absent when that read
/// failed; `now_ms` is the shell's clock, used only when the row carries no frame moment.
#[wasm_bindgen]
pub fn recovery_story_json(
    device_json: &str,
    console_started_at: Option<f64>,
    now_ms: f64,
) -> String {
    let device: Value = serde_json::from_str(device_json).unwrap_or(Value::Null);
    recovery_story_value(&device, console_started_at, now_ms).to_string()
}

// ── Activity channel buckets (the pure decisions of activitySummary.ts / auditFilter.ts) ─────
//
// THE CHANNEL'S OWN LINES ARE NOT WORK. The console writes a `device` line when a machine's channel
// closes and opens (`device.left` / `device.joined`) and a `poll` line when its own read of the
// screen failed. Neither is a call anyone made, and no count on the page may add them to the AI's.
// This family decides one line's bucket, whether an exchange failed, and adds a day's window up.
// `activitySummary.ts` keeps the local-midnight conversion (a JS `Date` calendar fact) and the
// sentences; `auditFilter.ts` keeps its filter. Both delegate the shared predicates here.
//
// The console's own `audit.rs` states the same rule for the same rows; the shared table
// (`docs/superpowers/specs/audit-buckets.json`) is what keeps the two sides honest.

/// The two tool names the console writes when a device's channel closes and opens.
const CHANNEL_BOUNDARIES: [&str; 2] = ["device.left", "device.joined"];

/// Whether a tool name is one of the console's channel boundaries rather than a call.
fn channel_boundary(tool: Option<&str>) -> bool {
    tool.is_some_and(|tool| CHANNEL_BOUNDARIES.contains(&tool))
}

/// Whether a line's kind is the console's failed poll (a successful poll is not a line at all).
fn poll_line(kind: Option<&str>) -> bool {
    kind == Some("poll")
}

/// Whether a line is a client's call: the caller says so, a token proves it, or the machine's own
/// `loopback` door does. A boundary and a failed poll are never one, whatever else they say.
fn client_call(
    caller: Option<&str>,
    token_present: bool,
    tool: Option<&str>,
    kind: Option<&str>,
    door: Option<&str>,
) -> bool {
    if channel_boundary(tool) {
        return false;
    }
    if poll_line(kind) {
        return false;
    }
    if caller == Some("client") {
        return true;
    }
    if caller == Some("console") {
        return false;
    }
    if door == Some("loopback") {
        return true;
    }
    token_present
}

/// Whether a line is the console's own read of a machine (a boundary is in no bucket at all).
fn console_read(caller: Option<&str>, kind: Option<&str>, tool: Option<&str>) -> bool {
    if channel_boundary(tool) {
        return false;
    }
    caller == Some("console") && !poll_line(kind)
}

/// Whether a line belongs to neither the AI nor the console, and is not a poll.
fn unattributed_line(
    caller: Option<&str>,
    token_present: bool,
    tool: Option<&str>,
    kind: Option<&str>,
    door: Option<&str>,
) -> bool {
    !channel_boundary(tool)
        && !poll_line(kind)
        && !client_call(caller, token_present, tool, kind, door)
        && !console_read(caller, kind, tool)
}

/// Whether the exchange failed in the operator's sense: a 4xx/5xx status, the device's own
/// `ok: false`, or a JSON-RPC error the console recorded under HTTP 200.
fn audit_failed(status: f64, ok: Option<bool>, detail: Option<&str>) -> bool {
    status >= 400.0
        || ok == Some(false)
        || detail.is_some_and(|detail| detail.starts_with("jsonrpc error"))
}

/// A string field of a JSON line: `None` where the field is absent, null or not a string.
fn line_field<'a>(line: &'a Value, key: &str) -> Option<&'a str> {
    line.get(key).and_then(Value::as_str)
}

/// `line.token_id != null` (JS loose inequality): present and not null, whatever its type.
fn token_present(line: &Value) -> bool {
    line.get("token_id").is_some_and(|token| !token.is_null())
}

/// The day's window in the four buckets, each with its failures.
///
/// `start_ms` is the shell's local midnight: a JS `Date` calendar conversion, which is why it is
/// given rather than computed here. A boundary is skipped before anything is counted, and the
/// bucket chain is the page's precedence: a poll is not a call, and a call is not unattributed.
fn activity_counts(lines: &[Value], start_ms: f64) -> Value {
    let mut client = 0u64;
    let mut client_failed = 0u64;
    let mut console = 0u64;
    let mut console_failed = 0u64;
    let mut poll = 0u64;
    let mut poll_failed = 0u64;
    let mut unattributed = 0u64;
    let mut unattributed_failed = 0u64;
    for line in lines {
        // JS comparisons are false for NaN/undefined: a missing moment is not "before start".
        let ts_ms = line.get("ts_ms").and_then(Value::as_f64).unwrap_or(f64::NAN);
        if ts_ms < start_ms {
            continue;
        }
        let tool = line_field(line, "tool");
        // A channel boundary is a console fact, not a call: it belongs to none of the buckets.
        if channel_boundary(tool) {
            continue;
        }
        let kind = line_field(line, "kind");
        let caller = line_field(line, "caller");
        let door = line_field(line, "door");
        let has_token = token_present(line);
        let ok = match line.get("ok") {
            Some(Value::Bool(ok)) => Some(*ok),
            _ => None,
        };
        let status = line.get("status").and_then(Value::as_f64).unwrap_or(f64::NAN);
        let failed = audit_failed(status, ok, line_field(line, "detail"));
        if poll_line(kind) {
            poll += 1;
            if failed {
                poll_failed += 1;
            }
        } else if client_call(caller, has_token, tool, kind, door) {
            client += 1;
            if failed {
                client_failed += 1;
            }
        } else if console_read(caller, kind, tool) {
            console += 1;
            if failed {
                console_failed += 1;
            }
        } else if unattributed_line(caller, has_token, tool, kind, door) {
            unattributed += 1;
            if failed {
                unattributed_failed += 1;
            }
        }
    }
    json!({
        "client": client,
        "clientFailed": client_failed,
        "console": console,
        "consoleFailed": console_failed,
        "poll": poll,
        "pollFailed": poll_failed,
        "unattributed": unattributed,
        "unattributedFailed": unattributed_failed,
    })
}

/// Whether a tool name is one of the console's channel boundaries (`device.left` / `device.joined`).
#[wasm_bindgen]
pub fn activity_is_channel_boundary(tool: Option<String>) -> bool {
    channel_boundary(tool.as_deref())
}

/// Whether a line's kind is the console's failed poll.
#[wasm_bindgen]
pub fn activity_is_poll(kind: Option<String>) -> bool {
    poll_line(kind.as_deref())
}

/// Whether a line is a client's call. `token_present` is the shell's `line.token_id != null`.
#[wasm_bindgen]
pub fn activity_is_client_call(
    caller: Option<String>,
    token_present: bool,
    tool: Option<String>,
    kind: Option<String>,
    door: Option<String>,
) -> bool {
    client_call(
        caller.as_deref(),
        token_present,
        tool.as_deref(),
        kind.as_deref(),
        door.as_deref(),
    )
}

/// Whether a line is the console's own read of a machine.
#[wasm_bindgen]
pub fn activity_is_console_read(
    caller: Option<String>,
    kind: Option<String>,
    tool: Option<String>,
) -> bool {
    console_read(caller.as_deref(), kind.as_deref(), tool.as_deref())
}

/// Whether a line belongs to neither the AI nor the console, and is not a poll.
#[wasm_bindgen]
pub fn activity_is_unattributed(
    caller: Option<String>,
    token_present: bool,
    tool: Option<String>,
    kind: Option<String>,
    door: Option<String>,
) -> bool {
    unattributed_line(
        caller.as_deref(),
        token_present,
        tool.as_deref(),
        kind.as_deref(),
        door.as_deref(),
    )
}

/// Whether an exchange failed. `ok_false` is the shell's strict `line.ok === false`.
#[wasm_bindgen]
pub fn activity_audit_failed(status: f64, ok_false: bool, detail: Option<String>) -> bool {
    audit_failed(
        status,
        if ok_false { Some(false) } else { None },
        detail.as_deref(),
    )
}

/// A day's window counted into the four buckets, as JSON (the shape of `ActivityCounts`).
///
/// `lines_json` is `JSON.stringify` of the audit lines and `start_ms` is local midnight. Text that
/// is not an array counts as no lines: the page has nothing to count, never a guessed bucket.
#[wasm_bindgen]
pub fn activity_counts_json(lines_json: &str, start_ms: f64) -> String {
    let parsed: Value = serde_json::from_str(lines_json).unwrap_or(Value::Null);
    match parsed.as_array() {
        Some(lines) => activity_counts(lines, start_ms).to_string(),
        None => activity_counts(&[], start_ms).to_string(),
    }
}

// ── Join marks (the pure decisions of joinMarks.ts) ─────────────────────────────────────────
//
// THE JOIN, DECIDED. A proxied call is written twice — the console's audit line and the machine's
// journal pair — and both carry one `trace.call`, so the records pair on that value instead of on
// two clocks. This family decides which traces a window asks about, what one answer says about
// one trace, the counts it adds up to and the one sentence under the window. `joinMarks.ts` keeps
// the public types, the wording constants and the map lookup (`markOf`) the rows read per render;
// `readFailureSentence` keeps the `HttpError` the platform sends.

/// Whether a JSON value is truthy the way JavaScript's `if` reads it.
fn js_truthy_value(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(number) => number
            .as_f64()
            .is_some_and(|number| number != 0.0 && !number.is_nan()),
        Value::String(text) => !text.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// Whether a JSON array holds `needle` (JS `Array.prototype.includes` over strings).
fn array_includes(value: Option<&Value>, needle: &str) -> bool {
    value
        .and_then(Value::as_array)
        .is_some_and(|items| items.iter().any(|item| item.as_str() == Some(needle)))
}

/// The traces in a window worth asking about: the calls' own, in draw order, deduplicated,
/// capped.
///
/// Only `mcp` rows carry a trace: a grant, a token, a sign-in and a channel boundary proxy
/// nothing, and a row written before the field existed has none either, so they are left unasked
/// rather than guessed at. The cap is the console's bound, passed in so the page's constant is
/// the only copy of it.
fn join_traces(lines: &[Value], cap: usize) -> Vec<String> {
    let mut traces: Vec<String> = Vec::new();
    for line in lines {
        if line_field(line, "kind") != Some("mcp") {
            continue;
        }
        let Some(trace) = line_field(line, "trace").filter(|trace| !trace.is_empty()) else {
            continue;
        };
        if !traces.iter().any(|seen| seen == trace) {
            traces.push(trace.to_string());
        }
        // The old set's size, after the add: a cap of zero still keeps the first trace.
        if traces.len() >= cap {
            break;
        }
    }
    traces
}

/// What one answer says about one trace: `one` (the journal holds it), `console` (the journal no
/// longer holds it) or `unknown` (nothing was proven either way).
///
/// A bounded scan that did not find a trace is not evidence of absence, so the bound downgrades
/// only the negative; a bounded scan that did find it is still proof of presence.
fn join_kind_value(answer: &Value, trace: &str) -> &'static str {
    if answer.is_null() {
        return "unknown";
    }
    if js_truthy_value(json_field(answer, "unknown")) || !js_truthy_value(json_field(answer, "journal")) {
        return "unknown";
    }
    if array_includes(answer.get("joined"), trace) {
        return "one";
    }
    if array_includes(answer.get("missing"), trace) {
        return if js_truthy_value(json_field(answer, "bounded")) {
            "unknown"
        } else {
            "console"
        };
    }
    "unknown"
}

/// The three counts a window's join adds up to, plus how many calls it asked about.
fn join_counts(traces: &[Value], kinds: &Value) -> Value {
    let mut one = 0u64;
    let mut console = 0u64;
    let mut unknown = 0u64;
    for trace in traces {
        // A trace the map does not mention was never answered: unknown, never `console`.
        let kind = trace
            .as_str()
            .and_then(|trace| kinds.get(trace))
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        match kind {
            "one" => one += 1,
            "console" => console += 1,
            // The map is a JoinKind by type; an unreadable value claims nothing.
            _ => unknown += 1,
        }
    }
    json!({ "one": one, "console": console, "unknown": unknown, "asked": traces.len() })
}

/// The line under the window, or `None` when it has nothing to say.
///
/// Silence is the answer for a window every one of whose calls the machine still holds: the join
/// worked, and the proof of it is that nothing needed saying. A window with nothing to ask about
/// says nothing either. Both deviations can be true at once and the sentence then carries both,
/// because a reader told only about the first would take the second for a join that worked.
/// `error` is the console's own reason for an unchecked call, appended after a colon so the line
/// stays one line.
fn join_sentence(counts: &Value, error: Option<&str>) -> Option<String> {
    let number = |key: &str| counts.get(key).and_then(Value::as_f64);
    let asked = number("asked");
    if asked == Some(0.0) {
        return None;
    }
    let console = number("console");
    let unknown = number("unknown");
    if console == Some(0.0) && unknown == Some(0.0) {
        return None;
    }
    if asked == Some(1.0) {
        return Some(if console == Some(1.0) {
            "This call is in this console's record only — the machine's journal no longer holds it."
                .to_string()
        } else {
            format!(
                "This call was not checked against the machine's journal{}.",
                error.map(|error| format!(": {error}")).unwrap_or_default()
            )
        });
    }
    let mut clauses: Vec<String> = Vec::new();
    if let Some(console) = console.filter(|console| *console > 0.0) {
        let verb = if console == 1.0 { "is" } else { "are" };
        let them = if console == 1.0 { "it" } else { "them" };
        clauses.push(format!(
            "{console} of these {} calls {verb} in this console's record only — the machine's journal no longer holds {them}",
            asked.unwrap_or(f64::NAN)
        ));
    }
    if let Some(unknown) = unknown.filter(|unknown| *unknown > 0.0) {
        let why = error.map(|error| format!(": {error}")).unwrap_or_default();
        clauses.push(format!(
            "{unknown} {} not checked against the machine's journal{why}",
            if unknown == 1.0 { "was" } else { "were" }
        ));
    }
    Some(format!("{}.", clauses.join("; ")))
}

/// The traces a window asks about, as a JSON array.
#[wasm_bindgen]
pub fn join_traces_json(lines_json: &str, cap: usize) -> String {
    let parsed: Value = serde_json::from_str(lines_json).unwrap_or(Value::Null);
    let traces = match parsed.as_array() {
        Some(lines) => join_traces(lines, cap),
        None => Vec::new(),
    };
    to_json_string(&json!(traces))
}

/// What one answer says about one trace: `"one"`, `"console"` or `"unknown"`.
#[wasm_bindgen]
pub fn join_kind(answer_json: &str, trace: &str) -> String {
    let answer: Value = serde_json::from_str(answer_json).unwrap_or(Value::Null);
    join_kind_value(&answer, trace).to_string()
}

/// The window's join counts as JSON; `kinds_json` is the trace-to-kind map as an object.
#[wasm_bindgen]
pub fn join_counts_json(traces_json: &str, kinds_json: &str) -> String {
    let traces: Value = serde_json::from_str(traces_json).unwrap_or(Value::Null);
    let kinds: Value = serde_json::from_str(kinds_json).unwrap_or(Value::Null);
    let empty: Vec<Value> = Vec::new();
    let traces = traces.as_array().unwrap_or(&empty);
    to_json_string(&join_counts(traces, &kinds))
}

/// The sentence under the window as JSON text (`null` when there is nothing to say).
///
/// Text that is not an object says nothing: the page has no counts to describe, never a guessed
/// sentence.
#[wasm_bindgen]
pub fn join_sentence_json(counts_json: &str, error: Option<String>) -> String {
    let counts: Value = serde_json::from_str(counts_json).unwrap_or(Value::Null);
    if !counts.is_object() {
        return "null".to_string();
    }
    to_json_string(&json!(join_sentence(&counts, error.as_deref())))
}

// ── The start/update story (the pure decisions of updateStory.ts) ───────────────────────────
//
// THE DEVICE'S OWN ACCOUNT OF ITS LAST START. The console cannot tell a machine that slept from
// one an update broke, so it says the silence and, beside it, when the running process began and
// what the updater last answered. This family decides that line, which channel the running
// process started from, and which journal moment is the process start. `updateStory.ts` keeps
// the public types and the `exactMoment` title (a JS `Date` conversion the seam formats);
// `Date.now()`'s default is the adapter's.

/// The moment a journal entry names, or `None` when it is not a positive finite number.
fn start_moment(value: &Value) -> Option<f64> {
    json_number(value).filter(|moment| *moment > 0.0)
}

/// Whether `at` falls at or after the running process's start; no start is never "after".
fn inside_start(at: &Value, started_at: Option<f64>) -> bool {
    match (json_number(at), started_at) {
        (Some(at), Some(started_at)) => at >= started_at,
        _ => false,
    }
}

/// `/^updated to\s+(\S+)/` on a trimmed detail: the version an applied sentence names.
fn updated_to_version(detail: &str) -> Option<&str> {
    let rest = detail.strip_prefix("updated to")?;
    let after_space = rest.trim_start_matches(is_js_whitespace);
    // `\s+` needs at least one whitespace between the words and the version.
    if after_space.len() == rest.len() {
        return None;
    }
    let end = after_space
        .char_indices()
        .find(|(_, c)| is_js_whitespace(*c))
        .map(|(index, _)| index)
        .unwrap_or(after_space.len());
    // `(\S+)` needs at least one non-whitespace character.
    if end == 0 {
        None
    } else {
        Some(&after_space[..end])
    }
}

/// The updater's last answer as the line's own clause, or `None` when it belongs to another start.
///
/// `refused` and `rolled_back` are the device's own words; `applied` is aged because the question
/// is "did it take", and an outcome this console does not know draws no guessed sentence.
fn update_clause(
    last: &Value,
    rolled_back_to: Option<&str>,
    started_at: Option<f64>,
    now_ms: f64,
) -> Option<String> {
    if last.is_null() || !inside_start(json_field(last, "at_ms"), started_at) {
        return None;
    }
    match json_field(last, "outcome").as_str() {
        Some("refused") => Some(match last.get("to").and_then(Value::as_str).filter(|to| !to.is_empty()) {
            Some(to) => format!("update to {to} refused"),
            None => "update refused".to_string(),
        }),
        Some("applied") => {
            let at = json_number(json_field(last, "at_ms"));
            // **AN APPLY THAT IS THE START IS SAID ONCE**: `(updated 2h ago)` beside
            // `started 2h ago` is one moment written twice.
            if let (Some(at), Some(started_at)) = (at, started_at) {
                if at == started_at {
                    return None;
                }
            }
            Some(format!(
                "updated {}",
                seen_ago_value(at.unwrap_or(f64::NAN), now_ms)
            ))
        }
        Some("rolled_back") => {
            let to = last
                .get("to")
                .and_then(Value::as_str)
                .filter(|to| !to.is_empty());
            Some(match (to, rolled_back_to) {
                (Some(to), Some(back)) => format!("update to {to} rolled back to {back}"),
                (Some(to), None) => format!("update to {to} rolled back"),
                (None, Some(back)) => format!("rolled back to {back}"),
                (None, None) => "rolled back".to_string(),
            })
        }
        _ => None,
    }
}

/// The start/update line: `null`, or `{"text":S,"title_ms":N|null}`.
fn started_story_value(update: &Value, context: &Value) -> Value {
    let detail = json_field(json_field(update, "verdict"), "detail")
        .as_str()
        .map(js_trim);
    let Some(detail) = detail.filter(|detail| !detail.is_empty()) else {
        return Value::Null;
    };
    let shown = json_field(context, "shownVersion").as_str();
    let now_ms = json_number(json_field(context, "nowMs")).unwrap_or(f64::NAN);
    let started_at = start_moment(json_field(context, "startedAtMs"));
    let last = json_field(update, "last_update");

    if !detail.starts_with("started ") {
        if let Some(version) = updated_to_version(detail) {
            if Some(version) == shown {
                if js_truthy_value(json_field(context, "updateShown")) {
                    return Value::Null;
                }
                if last.is_null() || !inside_start(json_field(last, "at_ms"), started_at) {
                    return Value::Null;
                }
                let at = json_number(json_field(last, "at_ms")).unwrap_or(f64::NAN);
                return json!({
                    "text": format!("updated {}", seen_ago_value(at, now_ms)),
                    "title_ms": Value::Null,
                });
            }
        }
        return json!({ "text": detail, "title_ms": Value::Null });
    }

    // A start sentence is drawn even when its version repeats the chip: the chip says what runs,
    // never when it started. The journal's moment is what dates it, and the title carries it.
    let start_version = js_trim(detail.strip_prefix("started ").unwrap_or(""));
    let clause = if js_truthy_value(json_field(context, "updateShown")) {
        None
    } else {
        let rolled_back_to = json_field(update, "rolled_back_to")
            .as_str()
            .filter(|back| !back.is_empty());
        update_clause(last, rolled_back_to, started_at, now_ms)
    };
    let repeats_surface = start_version.is_empty() || Some(start_version) == shown;
    let base: Option<String> = match started_at {
        Some(started_at) => {
            let age = seen_ago_value(started_at, now_ms);
            Some(if repeats_surface {
                if matches!(json_field(context, "versionElsewhere"), Value::Bool(true)) {
                    age
                } else {
                    format!("started {age}")
                }
            } else {
                format!("started {start_version} · {age}")
            })
        }
        // No journal: never borrow another moment for this start. A differing version is still
        // the device's sentence; a repeat of the chip has nothing new to say.
        None => {
            if !start_version.is_empty() && Some(start_version) != shown {
                Some(detail.to_string())
            } else {
                None
            }
        }
    };
    let text = match base {
        Some(base) => match clause {
            Some(clause) => format!("{base} ({clause})"),
            None => base,
        },
        None => clause.unwrap_or_default(),
    };
    if text.is_empty() {
        return Value::Null;
    }
    json!({ "text": text, "title_ms": started_at })
}

/// A channel name, or `None`: a blank field is a field the device did not report.
fn named_channel(value: &Value) -> Option<String> {
    let trimmed = js_trim(value.as_str()?);
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// The channel the running process started from: the journal's newest entry, then the launcher.
fn update_channel_value(device: &Value) -> Option<String> {
    let host = json_field(device, "host");
    let restarts = json_field(host, "restarts");
    let from_journal = restarts
        .get(0)
        .map(|entry| json_field(entry, "channel"))
        .and_then(named_channel);
    from_journal.or_else(|| {
        named_channel(
            json_field(json_field(host, "update"), "current")
                .get("channel")
                .unwrap_or(&Value::Null),
        )
    })
}

/// The moment the running process started: the newest entry of the host's boot journal.
fn process_start_value(device: &Value) -> Option<f64> {
    let restarts = json_field(json_field(device, "host"), "restarts");
    start_moment(
        restarts
            .get(0)
            .map(|entry| json_field(entry, "at_ms"))
            .unwrap_or(&Value::Null),
    )
}

/// The start/update line as JSON: `null`, or `{"text":S,"title_ms":N|null}`.
///
/// `update_json` is `JSON.stringify` of the device's update section (`null` for none);
/// `context_json` carries `startedAtMs`, `shownVersion`, `versionElsewhere`, `nowMs` (the shell's
/// clock) and `updateShown`.
#[wasm_bindgen]
pub fn started_story_json(update_json: &str, context_json: &str) -> String {
    let update: Value = serde_json::from_str(update_json).unwrap_or(Value::Null);
    let context: Value = serde_json::from_str(context_json).unwrap_or(Value::Null);
    to_json_string(&started_story_value(&update, &context))
}

/// The channel the running process started from as JSON (`null` when neither fact names one).
#[wasm_bindgen]
pub fn update_channel_json(device_json: &str) -> String {
    let device: Value = serde_json::from_str(device_json).unwrap_or(Value::Null);
    to_json_string(&json!(update_channel_value(&device)))
}

/// The moment the running process started as JSON (`null` when the journal has no entry).
#[wasm_bindgen]
pub fn process_start_ms_json(device_json: &str) -> String {
    let device: Value = serde_json::from_str(device_json).unwrap_or(Value::Null);
    to_json_string(&json!(process_start_value(&device)))
}

// ── The Activity window (the pure decisions of activityMerge.ts) ────────────────────────────
//
// ONE LIST OUT OF TWO READS OF THE SAME FILE. The activity page fetches `/audit` (a window of the
// index) and follows `/events` (the newest lines, live). The live lines are the newest of the same
// lines, so they come first and the fetched window fills in behind them; a line seen through both
// is drawn once, keyed by the facts that make it the same line — its instant, the tool it named
// and the status it returned. `activityMerge.ts` keeps the public types and the sentences; the
// merge, the cap and the window's counts are decided here.

/// A JSON value as JS spells it in a template literal (`${value}`): `undefined` for an absent
/// field, `null` for a null one, and a number in JS's own number spelling.
fn js_template_text(value: Option<&Value>) -> String {
    match value {
        None => "undefined".to_string(),
        Some(Value::Null) => "null".to_string(),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Bool(true)) => "true".to_string(),
        Some(Value::Bool(false)) => "false".to_string(),
        Some(Value::Number(number)) => js_number_string(number.as_f64().unwrap_or(f64::NAN)),
        Some(other) => other.to_string(),
    }
}

/// The merge's identity for one line: `${ts_ms}-${tool ?? ""}-${status}`.
fn activity_key(line: &Value) -> String {
    let tool = match line.get("tool") {
        None | Some(Value::Null) => String::new(),
        other => js_template_text(other),
    };
    format!(
        "{}-{}-{}",
        js_template_text(line.get("ts_ms")),
        tool,
        js_template_text(line.get("status"))
    )
}

/// The merged window (live lines first, then the fetched ones), and how many repeats it dropped.
fn merge_activity_report(audit: &[Value], live: &[Value]) -> (Vec<Value>, u64) {
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut merged: Vec<Value> = Vec::with_capacity(audit.len() + live.len());
    let mut repeats = 0u64;
    for line in live.iter().chain(audit.iter()) {
        if !seen.insert(activity_key(line)) {
            repeats += 1;
            continue;
        }
        merged.push(line.clone());
    }
    (merged, repeats)
}

/// The newest `limit` lines, and whether anything older was dropped to get there.
fn cap_activity(mut lines: Vec<Value>, limit: usize) -> (Vec<Value>, bool) {
    if lines.len() <= limit {
        (lines, false)
    } else {
        lines.truncate(limit);
        (lines, true)
    }
}

/// The merged list, capped, with the one fact only the fetch can supply (`atLimit`) and the counts
/// the cap sentence names: fetched, channel boundaries and repeats.
fn merge_activity_window(audit: &[Value], live: &[Value], limit: usize) -> Value {
    let (mut lines, repeats) = merge_activity_report(audit, live);
    let capped = lines.len() > limit;
    if capped {
        lines.truncate(limit);
    }
    let boundaries = lines
        .iter()
        .filter(|line| channel_boundary(line_field(line, "tool")))
        .count();
    json!({
        "lines": lines,
        "capped": capped,
        "atLimit": audit.len() >= limit,
        "fetched": audit.len() + live.len(),
        "boundaries": boundaries,
        "repeats": repeats,
    })
}

/// A JSON array of lines; text that is not one is no lines (the page has nothing to merge).
fn parse_line_array(text: &str) -> Vec<Value> {
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Array(lines)) => lines,
        _ => Vec::new(),
    }
}

/// The merged window as JSON: `{"lines":[…],"repeats":N}`.
#[wasm_bindgen]
pub fn merge_activity_report_json(audit_json: &str, live_json: &str) -> String {
    let audit = parse_line_array(audit_json);
    let live = parse_line_array(live_json);
    let (lines, repeats) = merge_activity_report(&audit, &live);
    to_json_string(&json!({ "lines": lines, "repeats": repeats }))
}

/// The newest `limit` lines as JSON: `{"lines":[…],"capped":bool}`.
#[wasm_bindgen]
pub fn cap_activity_json(lines_json: &str, limit: usize) -> String {
    let lines = parse_line_array(lines_json);
    let (lines, capped) = cap_activity(lines, limit);
    to_json_string(&json!({ "lines": lines, "capped": capped }))
}

/// The merged, capped window as JSON (the shape of `activityMerge.ts`'s `ActivityWindow`).
#[wasm_bindgen]
pub fn merge_activity_window_json(audit_json: &str, live_json: &str, limit: usize) -> String {
    let audit = parse_line_array(audit_json);
    let live = parse_line_array(live_json);
    to_json_string(&merge_activity_window(&audit, &live, limit))
}


// ── The service namespace (the pure decisions of service-uri.ts) ────────────────────────────
//
// THE PAGE'S HALF OF `mcp://<service>` AND `panel://<authority>`. The grammar is the protocol's
// (`device/protocol/src/service.rs`, ADR arch-a3-namespace-design): `://` is the marker, the
// scheme is a closed set compared case-insensitively, the authority is the existing service-name
// production, everything after it is reserved rather than truncated, and the door decides what
// the scheme means. `service-uri.ts` keeps the public union types and the `isServiceUri` guard;
// the parsing, the door check and the bounded refusal sentences are here.

/// The reserved characters, refused in the order they appear in the authority.
const SERVICE_RESERVED: &str = "/?#@%:";

/// A name is at most this many bytes, the same bound the protocol's `ServiceName` has.
const SERVICE_NAME_MAX: usize = 64;

/// How much of a refused scheme a sentence echoes: a refusal names the problem, bounded.
const SERVICE_SCHEME_SHOWN: usize = 16;

/// The one name rule (P5), with a short reason a sentence can carry.
fn service_name_error(name: &str) -> Option<Value> {
    // TextEncoder counts UTF-8 bytes, which is what `&str` already is.
    if name.len() > SERVICE_NAME_MAX {
        return Some(json!({
            "kind": "authority",
            "reason": format!("a service name is at most {SERVICE_NAME_MAX} bytes"),
        }));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-')
    {
        return Some(json!({
            "kind": "authority",
            "reason": "a service name is a-z, 0-9, '.' and '-' only",
        }));
    }
    if name.starts_with('.') || name.ends_with('.') || name.contains("..") {
        return Some(json!({
            "kind": "authority",
            "reason": "a service name has no empty dot segment",
        }));
    }
    None
}

/// Parse one device argument: `null` (no marker, the legacy bare-name path), a parsed address, or
/// a refusal. Error objects carry exactly the fields `service-uri.ts`'s union names.
fn service_parse_uri_value(value: &str) -> Value {
    let Some(marker) = value.find("://") else {
        return Value::Null;
    };
    let scheme_text = &value[..marker];
    let scheme = scheme_text.to_lowercase();
    if scheme != "mcp" && scheme != "panel" {
        return json!({ "kind": "unknown_scheme", "scheme": scheme_text });
    }
    let authority = &value[marker + "://".len()..];
    if authority.is_empty() {
        return json!({ "kind": "missing_authority" });
    }
    if let Some(part) = authority.chars().find(|c| SERVICE_RESERVED.contains(*c)) {
        return json!({ "kind": "reserved_part", "part": part.to_string() });
    }
    match service_name_error(authority) {
        Some(error) => error,
        None => json!({ "scheme": scheme, "name": authority }),
    }
}

/// Whether a parsed address is at the door that serves it (D7): `device` is the aggregate MCP
/// argument, `panel` is the device panel.
fn service_door_refusal_value(scheme: &str, door: &str) -> Value {
    let expected = if door == "device" { "mcp" } else { "panel" };
    if scheme == expected {
        Value::Null
    } else {
        json!({ "kind": "wrong_door", "scheme": scheme })
    }
}

/// The name a value resolves as, or null when it is a `://` value the page refuses.
fn service_name_of_value(value: &str) -> Value {
    let read = service_parse_uri_value(value);
    if read.is_null() {
        return json!(value);
    }
    if read.get("scheme").is_some() && read.get("name").is_some() {
        return read["name"].clone();
    }
    Value::Null
}

/// How much of a refused scheme a sentence echoes: at most 16 UTF-16 units, then an ellipsis.
fn bounded_scheme(scheme: &str) -> String {
    let units: Vec<u16> = scheme.encode_utf16().collect();
    if units.len() <= SERVICE_SCHEME_SHOWN {
        scheme.to_string()
    } else {
        let mut out = String::from_utf16_lossy(&units[..SERVICE_SCHEME_SHOWN]);
        out.push('…');
        out
    }
}

/// One refusal as a sentence, in the console's bounded voice.
fn service_uri_sentence_value(error: &Value, door: &str) -> String {
    let hint = if door == "device" {
        "mcp://<service> or a device id/name"
    } else {
        "panel://<device id> or a device id"
    };
    match error.get("kind").and_then(Value::as_str) {
        Some("wrong_door") => {
            if error.get("scheme").and_then(Value::as_str) == Some("panel") {
                "panel:// addresses the device panel; pass mcp:// or a device id/name".to_string()
            } else {
                "mcp:// addresses an MCP service; pass panel:// or a device id".to_string()
            }
        }
        Some("unknown_scheme") => {
            let scheme = error.get("scheme").and_then(Value::as_str).unwrap_or("");
            format!("{}:// is not a service address; pass {hint}", bounded_scheme(scheme))
        }
        Some("missing_authority") => {
            format!("The service address names nothing after ://; pass {hint}")
        }
        Some("reserved_part") => {
            let part = error.get("part").and_then(Value::as_str).unwrap_or("");
            format!(
                "The service address carries \"{part}\" after its name; only <scheme>://<name> is read in v1"
            )
        }
        Some("authority") => {
            let reason = error.get("reason").and_then(Value::as_str).unwrap_or("");
            format!("The service name is not valid: {reason}; pass {hint}")
        }
        // The union is closed; a kind this build does not know says nothing rather than guessing.
        _ => String::new(),
    }
}

/// Parse one device argument as JSON: `null`, `{"scheme","name"}` or a refusal object.
#[wasm_bindgen]
pub fn service_parse_uri_json(value: &str) -> String {
    to_json_string(&service_parse_uri_value(value))
}

/// The wrong-door refusal for a parsed scheme at a door, as JSON (`null` when it is the right one).
#[wasm_bindgen]
pub fn service_door_refusal_json(scheme: &str, door: &str) -> String {
    to_json_string(&service_door_refusal_value(scheme, door))
}

/// The name a value resolves as as JSON: the bare name, the parsed authority, or `null`.
#[wasm_bindgen]
pub fn service_name_of_json(value: &str) -> String {
    to_json_string(&service_name_of_value(value))
}

/// The canonical spelling: lowercase scheme, `://`, the authority as given.
#[wasm_bindgen]
pub fn service_format_uri(scheme: &str, name: &str) -> String {
    format!("{scheme}://{name}")
}

/// One refusal as a sentence; `error_json` is the refusal object and `door` the door it was at.
#[wasm_bindgen]
pub fn service_uri_sentence(error_json: &str, door: &str) -> String {
    let error: Value = serde_json::from_str(error_json).unwrap_or(Value::Null);
    service_uri_sentence_value(&error, door)
}

// ── The fleet's rows (the merge decisions of fleetRecord.ts) ────────────────────────────────
//
// A FLEET WINDOW HAS NO SINGLE JOURNAL. Each online machine's newest page adds rows the console's
// audit may not hold, and the merge draws one call once: the console's row wins a duplicate, the
// trace is the join, and the composite key is the fallback for the half that has no trace. Across
// a fleet the key names the machine (two machines' rows on one millisecond are two calls), and a
// machine row is drawn at most once per `(machine, sequence)`. `fleetRecord.ts` keeps the public
// signatures and the read-state sentences.

/// A template interpolation's text for a field that may be nullish: `value ?? ""`.
fn nullish_text(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        other => js_template_text(other),
    }
}

/// The fallback key for a row with no trace: its machine, clock, tool and outcome.
fn fleet_fallback_key(line: &Value) -> String {
    format!(
        "{}\u{0}{}\u{0}{}\u{0}{}",
        nullish_text(line.get("device_id")),
        js_template_text(line.get("ts_ms")),
        nullish_text(line.get("tool")),
        js_template_text(line.get("status"))
    )
}

/// The machine rows the console's window does not already hold.
fn fleet_contribution(console_lines: &[Value], machine_rows: &[Value]) -> Vec<Value> {
    if machine_rows.is_empty() {
        return Vec::new();
    }
    let mut traces: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut untraced_console_keys: std::collections::HashSet<String> =
        std::collections::HashSet::new();
    let mut every_console_key: std::collections::HashSet<String> = std::collections::HashSet::new();
    for line in console_lines {
        let trace = line_field(line, "trace").filter(|trace| !trace.is_empty());
        let traced = line_field(line, "kind") == Some("mcp") && trace.is_some();
        if let (true, Some(trace)) = (traced, trace) {
            traces.insert(trace.to_string());
        }
        let key = fleet_fallback_key(line);
        every_console_key.insert(key.clone());
        if !traced {
            untraced_console_keys.insert(key);
        }
    }
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    machine_rows
        .iter()
        .filter(|row| {
            // The machine's sequence is its own; two machines both numbering a row 1 are two rows.
            if matches!(row.get("machine_seq"), Some(Value::Number(_))) {
                let position = format!(
                    "{}\u{0}{}",
                    nullish_text(row.get("device_id")),
                    js_template_text(row.get("machine_seq"))
                );
                if !seen.insert(position) {
                    return false;
                }
            }
            let trace = line_field(row, "trace").filter(|trace| !trace.is_empty());
            let Some(trace) = trace else {
                return !every_console_key.contains(&fleet_fallback_key(row));
            };
            if traces.contains(trace) {
                return false;
            }
            !untraced_console_keys.contains(&fleet_fallback_key(row))
        })
        .cloned()
        .collect()
}

/// JS's `sort((left, right) => right.ts_ms - left.ts_ms)`: a NaN difference is a tie, and the
/// sort is stable, so rows sharing a millisecond keep the order they were drawn in.
fn fleet_compare_newest_first(left: &Value, right: &Value) -> std::cmp::Ordering {
    let ts = |line: &Value| line.get("ts_ms").and_then(Value::as_f64).unwrap_or(f64::NAN);
    let diff = ts(right) - ts(left);
    if diff.is_nan() || diff == 0.0 {
        std::cmp::Ordering::Equal
    } else if diff < 0.0 {
        std::cmp::Ordering::Less
    } else {
        std::cmp::Ordering::Greater
    }
}

/// The console's rows and the fleet's machine rows, with the same call drawn once.
fn merge_fleet_rows(console_lines: &[Value], machine_rows: &[Value]) -> Vec<Value> {
    if machine_rows.is_empty() {
        return console_lines.to_vec();
    }
    let contributed = fleet_contribution(console_lines, machine_rows);
    if contributed.is_empty() {
        return console_lines.to_vec();
    }
    let mut merged: Vec<Value> = console_lines
        .iter()
        .chain(contributed.iter())
        .cloned()
        .collect();
    merged.sort_by(fleet_compare_newest_first);
    merged
}

/// The fleet machine rows the console's window does not already hold, as a JSON array.
#[wasm_bindgen]
pub fn fleet_contribution_json(console_json: &str, rows_json: &str) -> String {
    let console = parse_line_array(console_json);
    let rows = parse_line_array(rows_json);
    to_json_string(&json!(fleet_contribution(&console, &rows)))
}

/// The merged fleet window as a JSON array (unchanged length means nothing was appended).
#[wasm_bindgen]
pub fn merge_fleet_rows_json(console_json: &str, rows_json: &str) -> String {
    let console = parse_line_array(console_json);
    let rows = parse_line_array(rows_json);
    to_json_string(&json!(merge_fleet_rows(&console, &rows)))
}

// ── The Activity range's words (the rest of auditTime.ts) ─────────────────────────────────
//
// A local calendar field set is the platform's: the shell reads one moment's fields with
// `Date`'s local methods (the same seam as `format_iso_date`) and these functions decide every
// word made from them. The regex, the safe-integer bound and the ordering of a range query are
// decided here too; only `URLSearchParams` (the shell) and `new Date(...)`'s rollover check
// (`parseDateTimeInput`) stay in TypeScript.

/// One moment's local fields `{year, month, day, hours, minutes}`, `month` zero-based as
/// `Date#getMonth` is. Absent fields read as zero: the shell always supplies all five.
fn local_fields(value: &Value) -> (f64, f64, f64, f64, f64) {
    let field = |name: &str| value.get(name).and_then(Value::as_f64).unwrap_or(0.0);
    (
        field("year"),
        field("month"),
        field("day"),
        field("hours"),
        field("minutes"),
    )
}

fn local_clock(fields: &Value) -> String {
    let (_, _, _, hours, minutes) = local_fields(fields);
    clock_time_value(hours, minutes)
}

fn local_month_day(fields: &Value) -> String {
    let (year, month, day, _, _) = local_fields(fields);
    iso_date_value(year, month, day)
}

fn local_month_day_time(fields: &Value) -> String {
    format!("{} {}", local_month_day(fields), local_clock(fields))
}

fn same_local_day(left: &Value, right: &Value) -> bool {
    let (left_year, left_month, left_day, _, _) = local_fields(left);
    let (right_year, right_month, right_day, _, _) = local_fields(right);
    left_year == right_year && left_month == right_month && left_day == right_day
}

/// `09:00–17:00 of 2026-11-05`, or both ends when the range crosses a local day.
fn range_text_value(from: &Value, to: &Value) -> String {
    if same_local_day(from, to) {
        return format!(
            "{}–{} of {}",
            local_clock(from),
            local_clock(to),
            local_month_day(from)
        );
    }
    format!(
        "{} {} – {} {}",
        local_month_day(from),
        local_clock(from),
        local_month_day(to),
        local_clock(to)
    )
}

fn records_value(count: f64) -> String {
    let noun = if count == 1.0 { "record" } else { "records" };
    format!("{} {noun}", grouped_value(count))
}

/// The one sentence a range draws, from the two ends' fields, the count, the answer's own facts
/// (`{since: fields|null, bounded, scan_limit, at_limit}`) and the filter's counts.
fn range_sentence_value(
    from: &Value,
    to: &Value,
    count: f64,
    facts: &Value,
    filter: &Value,
) -> String {
    let at_limit = matches!(facts.get("at_limit"), Some(Value::Bool(true)));
    let text = range_text_value(from, to);
    let head = if at_limit {
        format!(
            "Showing the newest {} of {text} — the window's limit",
            records_value(count)
        )
    } else {
        format!("Showing {text}, {}", records_value(count))
    };
    let mut clauses: Vec<String> = Vec::new();
    let since = facts.get("since").filter(|since| !since.is_null());
    if let Some(since) = since {
        clauses.push(format!("since {}", local_month_day_time(since)));
    }
    if matches!(facts.get("bounded"), Some(Value::Bool(true))) {
        let scan_limit = facts
            .get("scan_limit")
            .and_then(Value::as_f64)
            .unwrap_or(50_000.0);
        clauses.push(format!(
            "the {}-record scan bound cut it",
            grouped_value(scan_limit)
        ));
    }
    if let Some(kept) = window_sentences::match_clause_value(filter) {
        clauses.push(kept);
    }
    if clauses.is_empty() {
        head
    } else {
        format!("{head}; {}", clauses.join("; "))
    }
}

/// The range in the sentence's words, from the two ends' local fields.
#[wasm_bindgen]
pub fn audit_range_text_json(from_json: &str, to_json: &str) -> String {
    to_json_string(&json!(range_text_value(
        &parse_json_or_null(from_json),
        &parse_json_or_null(to_json),
    )))
}

/// The range sentence, from the two ends' fields, the count, the facts and the filter's counts.
#[wasm_bindgen]
pub fn audit_range_sentence_json(
    from_json: &str,
    to_json: &str,
    count: f64,
    facts_json: &str,
    match_json: &str,
) -> String {
    to_json_string(&json!(range_sentence_value(
        &parse_json_or_null(from_json),
        &parse_json_or_null(to_json),
        count,
        &parse_json_or_null(facts_json),
        &parse_json_or_null(match_json),
    )))
}

/// A moment as a `datetime-local` value, from its local fields: local, to the minute.
#[wasm_bindgen]
pub fn audit_clock_input_json(fields_json: &str) -> String {
    let fields = parse_json_or_null(fields_json);
    let (year, month, day, hours, minutes) = local_fields(&fields);
    to_json_string(&json!(format!(
        "{}T{}",
        iso_date_value(year, month, day),
        clock_time_value(hours, minutes)
    )))
}

/// The query part of an Activity range fragment: exact milliseconds, truncated.
#[wasm_bindgen]
pub fn audit_range_query_json(from: f64, to: f64) -> String {
    to_json_string(&json!(format!(
        "from={}&to={}",
        js_number_string(from.trunc()),
        js_number_string(to.trunc())
    )))
}

/// Read `from`/`to` as a range, or `null` when they are not one: decimal milliseconds, safe
/// integers, with the start before the end. The shell extracts the two params; this decides.
#[wasm_bindgen]
pub fn audit_parse_range_query_json(from_json: &str, to_json: &str) -> String {
    fn moment(value: &Value) -> Option<f64> {
        let text = value.as_str()?;
        if text.is_empty() || !text.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let number: f64 = text.parse().ok()?;
        if !number.is_finite() || number.fract() != 0.0 || number.abs() > 9_007_199_254_740_991.0 {
            return None;
        }
        Some(number)
    }
    let from = moment(&parse_json_or_null(from_json));
    let to = moment(&parse_json_or_null(to_json));
    match (from, to) {
        (Some(from), Some(to)) if from < to => to_json_string(&json!({"from": from, "to": to})),
        _ => to_json_string(&Value::Null),
    }
}

/// The range a preset names at `now`, or `null` for a preset the Time control does not offer.
/// The two local day starts are the shell's (`Date`'s local calendar is the platform's); which
/// window each preset draws from them and from `now` is decided here: `hour` and `week` are
/// rolling instants, `today` and `yesterday` are the calendar days the shell bounded.
#[wasm_bindgen]
pub fn audit_preset_range_json(
    preset: &str,
    now: f64,
    today_start: f64,
    yesterday_start: f64,
) -> String {
    let range = match preset {
        "hour" => json!({"from": now - 60.0 * 60_000.0, "to": now}),
        "today" => json!({"from": today_start, "to": now}),
        "yesterday" => json!({"from": yesterday_start, "to": today_start}),
        "week" => json!({"from": now - 7.0 * 24.0 * 60.0 * 60_000.0, "to": now}),
        _ => Value::Null,
    };
    to_json_string(&range)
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

// ── Session spine & live activity merges ────────────────────────────────────────────────────
//
// The fourth family mirrors `sessionSpine.ts` (the record drawn as a session → transaction →
// call document) and the pure halves of `liveActivity.ts` (frame parsing, the device-line
// derivation and the running-call cut). Both work on JSON-shaped `unknown` values — the same
// value `JSON.parse` handed the TypeScript — so absent-vs-`null` distinctions (a goal key that
// is present-but-cleared, an outcome that is absent rather than unknown) survive the seam: the
// TypeScript shell stringifies, Rust decides and answers JSON text, and `logic.ts` parses it.
// What stays in TypeScript: the `EventSource` subscription wiring, `JSON.parse`/`Date.parse`/
// `Date.now` where the platform owns them, and the public types. Typed contracts are the edge:
// a row's `atMs` is a number, a receipt's counters are numbers when present, an event's payload
// is an object — inputs outside the types take the soft branch noted at each site rather than
// the `TypeError` the TypeScript threw on a shape it never declared.

/// The JSON `number` for an `f64`, or `null` for a non-finite one (unreachable from JSON text).
fn num_value(value: f64) -> Value {
    Number::from_f64(value).map_or(Value::Null, Value::Number)
}

/// Parse JSON text the shell stringified; a failure answers `null` (fail-soft, never a panic).
fn parse_json_or_null(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or(Value::Null)
}

/// A field only when it is a string (JS `typeof value === "string"`).
fn str_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    match value.get(key) {
        Some(Value::String(text)) => Some(text),
        _ => None,
    }
}

/// A field only when it is a number (JS `typeof value === "number"`), as `f64`.
fn num_field(value: &Value, key: &str) -> Option<f64> {
    value.get(key).and_then(Value::as_f64)
}

/// JS `typeof value === "object" && value !== null && !Array.isArray(value)` on a JSON value.
fn is_record(value: &Value) -> bool {
    value.is_object()
}

/// A non-empty string, or `None` when absent/not one (liveActivity's `textOf`).
fn text_of(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
        _ => None,
    }
}

/// JS truthiness of a JSON value: `false`, `0`, `""`, `null` and absent are falsy.
fn js_truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::Bool(true)) => true,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|n| n != 0.0 && !n.is_nan()),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
    }
}

/// JS `String(value)` for a JSON value (template interpolation semantics).
fn js_value_string(value: Option<&Value>) -> String {
    match value {
        None => "undefined".to_string(),
        Some(Value::Null) => "null".to_string(),
        Some(Value::Bool(true)) => "true".to_string(),
        Some(Value::Bool(false)) => "false".to_string(),
        Some(Value::Number(number)) => number
            .as_f64()
            .map_or_else(|| number.to_string(), js_number_string),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                if item.is_null() {
                    String::new()
                } else {
                    js_value_string(Some(item))
                }
            })
            .collect::<Vec<String>>()
            .join(","),
        Some(Value::Object(_)) => "[object Object]".to_string(),
    }
}

/// `value ?? fallback` on JSON values, where `null` and absent are both nullish.
fn coalesce(value: Value, fallback: Value) -> Value {
    if value.is_null() {
        fallback
    } else {
        value
    }
}

/// `1 call`, `2 calls` (sessionSpine's `callCount`, JS number spelling included).
fn spine_call_count(count: f64) -> String {
    format!(
        "{} {}",
        js_number_string(count),
        if count == 1.0 { "call" } else { "calls" }
    )
}

/// How long the device observed a transaction running, in words (`durationWords`).
fn spine_duration_words(ms: f64) -> Option<String> {
    if !ms.is_finite() || ms < 0.0 {
        return None;
    }
    let seconds = js_round(ms / 1000.0);
    if seconds < 60.0 {
        return Some(format!("{}s", js_number_string(seconds)));
    }
    let minutes = (seconds / 60.0).floor();
    let rest = seconds % 60.0;
    if minutes < 60.0 {
        return Some(if rest == 0.0 {
            format!("{}m", js_number_string(minutes))
        } else {
            format!("{}m {}s", js_number_string(minutes), js_number_string(rest))
        });
    }
    let hours = (minutes / 60.0).floor();
    let rest_minutes = minutes % 60.0;
    Some(if rest_minutes == 0.0 {
        format!("{}h", js_number_string(hours))
    } else {
        format!(
            "{}h {}m",
            js_number_string(hours),
            js_number_string(rest_minutes)
        )
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum RowClass {
    Begin,
    End,
    Goal,
    Call,
    Unknown,
}

const SPINE_KNOWN_ROW_KINDS: [&str; 11] = [
    "session.opened",
    "session.closed",
    "goal.set",
    "goal.cleared",
    "txn.started",
    "txn.committed",
    "txn.aborted",
    "call",
    "call.denied",
    "call.started",
    "call.finished",
];

const SPINE_KNOWN_OUTCOMES: [&str; 8] = [
    "working",
    "ok",
    "failed",
    "refused",
    "committed",
    "aborted",
    "session",
    "unknown_result",
];

/// `row.outcome === "failed" || row.outcome === "refused" || row.tone === "failed"`.
fn spine_failed_or_refused(row: &Value) -> bool {
    matches!(str_field(row, "outcome"), Some("failed" | "refused"))
        || str_field(row, "tone") == Some("failed")
}

/// Whether the row is a session boundary (`isBoundary`).
fn spine_is_boundary(row: &Value) -> bool {
    matches!(
        str_field(row, "rowKind"),
        Some("session.opened" | "session.closed")
    ) || str_field(row, "outcome") == Some("session")
}

/// What one row is, from its own fields (`classify`, branch for branch). A present
/// `rowKind` of any JSON type is `!== undefined` in JS, `null` included.
fn spine_classify(row: &Value) -> RowClass {
    let kind = row.get("rowKind");
    let kind_text = str_field(row, "rowKind");
    match kind_text {
        Some("txn.started") => return RowClass::Begin,
        Some("txn.committed" | "txn.aborted") => return RowClass::End,
        Some("goal.set" | "goal.cleared") => {
            return if row.get("goal").is_some() {
                RowClass::Goal
            } else {
                RowClass::Unknown
            }
        }
        Some("call" | "call.denied" | "call.started" | "call.finished") => {
            return if str_field(row, "outcome") == Some("unknown") {
                RowClass::Unknown
            } else {
                RowClass::Call
            }
        }
        Some("session.opened" | "session.closed") => return RowClass::Call,
        _ => {}
    }
    if kind.is_some() {
        return match kind_text {
            Some(text) if SPINE_KNOWN_ROW_KINDS.contains(&text) => RowClass::Call,
            _ => RowClass::Unknown,
        };
    }
    let receipt = row.get("receipt");
    if receipt.is_some_and(|value| !value.is_null())
        || matches!(str_field(row, "outcome"), Some("committed" | "aborted"))
    {
        return RowClass::End;
    }
    // Before purpose: a call the machine refused carries the purpose it never declared.
    if spine_failed_or_refused(row) {
        return RowClass::Call;
    }
    if row.get("purpose").is_some_and(|value| !value.is_null()) {
        return RowClass::Begin;
    }
    if row.get("goal").is_some() {
        return RowClass::Goal;
    }
    if row.get("outcome").is_some()
        && str_field(row, "outcome").is_some_and(|outcome| SPINE_KNOWN_OUTCOMES.contains(&outcome))
    {
        return RowClass::Call;
    }
    RowClass::Unknown
}

/// The sentence a call's outcome earns (`stateOfEnd`).
fn spine_state_of_end(row: &Value) -> &'static str {
    if str_field(row, "rowKind") == Some("txn.aborted")
        || str_field(row, "outcome") == Some("aborted")
    {
        return "aborted";
    }
    if str_field(row, "rowKind") == Some("txn.committed")
        || str_field(row, "outcome") == Some("committed")
    {
        return "committed";
    }
    if let Some(receipt) = row.get("receipt") {
        if let Some(state) = str_field(receipt, "state") {
            return match state {
                "aborted" => "aborted",
                "committed" => "committed",
                "working" => "working",
                _ => "unrecorded",
            };
        }
    }
    "unrecorded"
}

/// The transaction a row names, from its own field or its receipt (`txnOf`).
fn spine_txn_of(row: &Value) -> Option<String> {
    if let Some(txn) = str_field(row, "txn") {
        if !txn.is_empty() {
            return Some(txn.to_string());
        }
    }
    if let Some(receipt) = row.get("receipt") {
        if let Some(txn) = str_field(receipt, "txn") {
            if !txn.is_empty() {
                return Some(txn.to_string());
            }
        }
    }
    None
}

/// A row's `atMs` as the sort reads it; a non-number (outside the typed contract) reads 0.
fn spine_at_ms(row: &Value) -> f64 {
    num_field(row, "atMs").unwrap_or(0.0)
}

/// `row.receipt?.purpose` / `row.purpose` as a coalescible JSON value (`null` = absent).
fn spine_field_or_null(row: &Value, key: &str) -> Value {
    row.get(key).cloned().unwrap_or(Value::Null)
}

fn spine_actor_or_null(row: &Value) -> Value {
    spine_field_or_null(row, "actor")
}

/// `goalNow?.text ?? null` / `actor?.label ?? null`: a missing or nullish field reads `null`.
fn spine_text_or_null(value: &Value, key: &str) -> Value {
    match value.get(key) {
        None | Some(Value::Null) => Value::Null,
        Some(field) => field.clone(),
    }
}

struct SpineGroupBuild {
    txn: String,
    purpose: Value,
    author: Value,
    state: String,
    open: bool,
    begins_here: bool,
    ends_here: bool,
    started_at_ms: f64,
    ended_at_ms: Option<f64>,
    goal_at_start: Value,
    call_rows: Vec<usize>,
    receipt: Value,
}

enum SpineEntryRef {
    Txn(usize),
    Goal(usize),
    Row { row: usize, neutral: bool },
}

struct SpineDividerBuild {
    id: Value,
    at_ms: f64,
    goal: Value,
    author: Value,
}

/// A group for a txn that has no begin in this window (`orphan` in `buildSessionSpine`).
#[allow(clippy::too_many_arguments)]
fn spine_orphan(
    groups: &mut Vec<SpineGroupBuild>,
    by_txn: &mut std::collections::HashMap<String, usize>,
    entries: &mut Vec<SpineEntryRef>,
    txn: String,
    author: Value,
    at_ms: f64,
    purpose: Value,
) -> usize {
    let index = groups.len();
    groups.push(SpineGroupBuild {
        txn: txn.clone(),
        purpose,
        author,
        state: "unrecorded".to_string(),
        open: false,
        begins_here: false,
        ends_here: false,
        started_at_ms: at_ms,
        ended_at_ms: None,
        goal_at_start: Value::Null,
        call_rows: Vec::new(),
        receipt: Value::Null,
    });
    by_txn.insert(txn, index);
    entries.push(SpineEntryRef::Txn(index));
    index
}

/// Build the session document from the rows (`buildSessionSpine`). Rows are referenced by
/// their input index in the answer, so the TypeScript shell can hand back the very row
/// objects it was given (titles, facts and all) instead of JSON copies.
fn spine_build(rows: &[Value]) -> Value {
    let mut ordered: Vec<usize> = (0..rows.len()).collect();
    ordered.sort_by(|&left, &right| {
        let diff = spine_at_ms(&rows[left]) - spine_at_ms(&rows[right]);
        if diff < 0.0 {
            std::cmp::Ordering::Less
        } else if diff > 0.0 {
            std::cmp::Ordering::Greater
        } else {
            left.cmp(&right)
        }
    });

    let mut entries: Vec<SpineEntryRef> = Vec::new();
    let mut groups: Vec<SpineGroupBuild> = Vec::new();
    let mut dividers: Vec<SpineDividerBuild> = Vec::new();
    let mut by_txn: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut goal_now = Value::Null;
    let mut goal_author: Option<Value> = None;
    let mut goal_known = false;
    let mut unknown = 0usize;
    let mut calls = 0usize;

    for &row_index in &ordered {
        let row = &rows[row_index];
        let row_class = spine_classify(row);
        let txn = spine_txn_of(row);
        match row_class {
            RowClass::Goal => {
                let next = spine_field_or_null(row, "goal");
                // `next` is `row.goal ?? null`: absent and null both land on `null` here,
                // matching the `??` even though `classify` told them apart.
                let next = coalesce(next, Value::Null);
                let actor = spine_actor_or_null(row);
                let changed = !goal_known
                    || spine_text_or_null(&goal_now, "text") != spine_text_or_null(&next, "text")
                    || spine_text_or_null(goal_author.as_ref().unwrap_or(&Value::Null), "label")
                        != spine_text_or_null(&actor, "label");
                goal_known = true;
                goal_now = next.clone();
                goal_author = Some(actor.clone());
                if changed {
                    let index = dividers.len();
                    dividers.push(SpineDividerBuild {
                        id: spine_field_or_null(row, "id"),
                        at_ms: spine_at_ms(row),
                        goal: next,
                        author: actor,
                    });
                    entries.push(SpineEntryRef::Goal(index));
                }
            }
            RowClass::Begin => {
                let Some(txn) = txn else {
                    unknown += 1;
                    entries.push(SpineEntryRef::Row {
                        row: row_index,
                        neutral: true,
                    });
                    continue;
                };
                if let Some(&adopted_index) = by_txn.get(&txn) {
                    if !groups[adopted_index].begins_here {
                        let group = &mut groups[adopted_index];
                        group.begins_here = true;
                        group.started_at_ms = spine_at_ms(row);
                        group.purpose = coalesce(
                            spine_field_or_null(row, "purpose"),
                            coalesce(
                                row.get("receipt").map_or(Value::Null, |receipt| {
                                    spine_field_or_null(receipt, "purpose")
                                }),
                                group.purpose.clone(),
                            ),
                        );
                        group.author = spine_actor_or_null(row);
                        group.goal_at_start = coalesce(
                            spine_field_or_null(row, "goal"),
                            group.goal_at_start.clone(),
                        );
                        group.open = !group.ends_here;
                        if !group.ends_here {
                            group.state = "working".to_string();
                        }
                        continue;
                    }
                }
                let index = groups.len();
                groups.push(SpineGroupBuild {
                    txn: txn.clone(),
                    purpose: coalesce(
                        spine_field_or_null(row, "purpose"),
                        row.get("receipt").map_or(Value::Null, |receipt| {
                            spine_field_or_null(receipt, "purpose")
                        }),
                    ),
                    author: spine_actor_or_null(row),
                    state: "working".to_string(),
                    open: true,
                    begins_here: true,
                    ends_here: false,
                    started_at_ms: spine_at_ms(row),
                    ended_at_ms: None,
                    goal_at_start: coalesce(spine_field_or_null(row, "goal"), Value::Null),
                    call_rows: Vec::new(),
                    receipt: Value::Null,
                });
                by_txn.insert(txn, index);
                entries.push(SpineEntryRef::Txn(index));
            }
            RowClass::End => {
                let Some(txn) = txn else {
                    unknown += 1;
                    entries.push(SpineEntryRef::Row {
                        row: row_index,
                        neutral: true,
                    });
                    continue;
                };
                let group_index = match by_txn.get(&txn) {
                    Some(&existing) => existing,
                    None => {
                        let purpose = coalesce(
                            row.get("receipt").map_or(Value::Null, |receipt| {
                                spine_field_or_null(receipt, "purpose")
                            }),
                            spine_field_or_null(row, "purpose"),
                        );
                        spine_orphan(
                            &mut groups,
                            &mut by_txn,
                            &mut entries,
                            txn.clone(),
                            spine_actor_or_null(row),
                            spine_at_ms(row),
                            purpose,
                        )
                    }
                };
                let group = &mut groups[group_index];
                group.state = spine_state_of_end(row).to_string();
                group.open = false;
                group.ends_here = true;
                group.ended_at_ms = Some(spine_at_ms(row));
                group.receipt = coalesce(spine_field_or_null(row, "receipt"), Value::Null);
                group.purpose = coalesce(
                    group.purpose.clone(),
                    coalesce(
                        row.get("receipt").map_or(Value::Null, |receipt| {
                            spine_field_or_null(receipt, "purpose")
                        }),
                        spine_field_or_null(row, "purpose"),
                    ),
                );
            }
            RowClass::Call => {
                if !spine_is_boundary(row) {
                    calls += 1;
                }
                match txn {
                    Some(txn) => {
                        let group_index = match by_txn.get(&txn) {
                            Some(&existing) => existing,
                            None => spine_orphan(
                                &mut groups,
                                &mut by_txn,
                                &mut entries,
                                txn,
                                spine_actor_or_null(row),
                                spine_at_ms(row),
                                Value::Null,
                            ),
                        };
                        groups[group_index].call_rows.push(row_index);
                    }
                    None => entries.push(SpineEntryRef::Row {
                        row: row_index,
                        neutral: false,
                    }),
                }
            }
            RowClass::Unknown => {
                unknown += 1;
                match txn {
                    Some(txn) => {
                        let group_index = match by_txn.get(&txn) {
                            Some(&existing) => existing,
                            None => spine_orphan(
                                &mut groups,
                                &mut by_txn,
                                &mut entries,
                                txn,
                                spine_actor_or_null(row),
                                spine_at_ms(row),
                                Value::Null,
                            ),
                        };
                        groups[group_index].call_rows.push(row_index);
                    }
                    None => entries.push(SpineEntryRef::Row {
                        row: row_index,
                        neutral: true,
                    }),
                }
            }
        }
    }

    let groups_json: Vec<Value> = groups
        .iter()
        .map(|group| {
            json!({
                "txn": group.txn,
                "purpose": group.purpose,
                "author": group.author,
                "state": group.state,
                "open": group.open,
                "beginsHere": group.begins_here,
                "endsHere": group.ends_here,
                "startedAtMs": num_value(group.started_at_ms),
                "endedAtMs": group.ended_at_ms.map_or(Value::Null, num_value),
                "goalAtStart": group.goal_at_start,
                "callRows": group.call_rows,
                "receipt": group.receipt,
            })
        })
        .collect();
    let dividers_json: Vec<Value> = dividers
        .iter()
        .map(|divider| {
            json!({
                "id": divider.id,
                "atMs": num_value(divider.at_ms),
                "goal": divider.goal,
                "author": divider.author,
            })
        })
        .collect();
    let entries_json: Vec<Value> = entries
        .iter()
        .map(|entry| match entry {
            SpineEntryRef::Txn(group) => json!({"kind": "txn", "group": group}),
            SpineEntryRef::Goal(divider) => json!({"kind": "goal", "divider": divider}),
            SpineEntryRef::Row { row, neutral } => {
                json!({"kind": "row", "row": row, "neutral": neutral})
            }
        })
        .collect();
    json!({
        "entries": entries_json,
        "groups": groups_json,
        "dividers": dividers_json,
        "goalNow": goal_now,
        "counts": {
            "rows": rows.len(),
            "calls": calls,
            "groups": groups.len(),
            "unknown": unknown,
            "open": groups.iter().filter(|group| group.open).count(),
        },
    })
}

/// What a group's header says (`groupHeader`).
fn spine_group_header(group: &Value) -> Value {
    let purpose = match group.get("purpose") {
        None | Some(Value::Null) => {
            Value::String("Purpose not retained in this window".to_string())
        }
        Some(purpose) => purpose.clone(),
    };
    let state = group.get("state").cloned().unwrap_or(Value::Null);
    let open = js_truthy(group.get("open"));
    if !js_truthy(group.get("beginsHere")) {
        return json!({
            "purpose": purpose,
            "author": null,
            "authorKind": null,
            "owner": "unattributed",
            "badge": "unattributed",
            "claim": "Author not recorded in this window",
            "state": state,
            "open": open,
        });
    }
    let author = group.get("author").cloned().unwrap_or(Value::Null);
    let kind = str_field(&author, "kind");
    let owner = match kind {
        Some("you") => "you",
        Some("client") => "client",
        Some("session") => "session",
        _ => "unattributed",
    };
    let claim = match owner {
        "you" => "the operator's claim",
        "client" => "the client's claim",
        "session" => "the session's claim",
        _ => "an unattributed claim",
    };
    let author_label = match author.get("label") {
        None | Some(Value::Null) => Value::Null,
        Some(label) => label.clone(),
    };
    let author_kind = match author.get("kind") {
        None | Some(Value::Null) => Value::Null,
        Some(kind) => kind.clone(),
    };
    json!({
        "purpose": purpose,
        "author": author_label,
        "authorKind": author_kind,
        "owner": owner,
        "badge": "claim",
        "claim": claim,
        "state": state,
        "open": open,
    })
}

/// The receipt's observed object, or an empty stand-in (`receipt.observed ?? {}`; a
/// non-object observed reads no counters, exactly as its absent fields did).
fn spine_observed(receipt: &Value) -> Value {
    match receipt.get("observed") {
        Some(Value::Object(_)) => receipt.get("observed").cloned().unwrap_or(Value::Null),
        _ => Value::Null,
    }
}

/// The receipt's two parts (`receiptParts`); `null` when the group retained no receipt.
fn spine_receipt_parts(group: &Value) -> Value {
    let receipt = match group.get("receipt") {
        None | Some(Value::Null) => return Value::Null,
        Some(receipt) => receipt.clone(),
    };
    let observed = spine_observed(&receipt);
    let mut parts: Vec<String> = Vec::new();
    if let Some(calls) = num_field(&observed, "calls") {
        parts.push(spine_call_count(calls));
    }
    if let Some(failures) = num_field(&observed, "failures") {
        parts.push(format!(
            "{} {}",
            js_number_string(failures),
            if failures == 1.0 {
                "failure"
            } else {
                "failures"
            }
        ));
    }
    if let Some(refusals) = num_field(&observed, "refusals") {
        parts.push(format!("{} refused", js_number_string(refusals)));
    }
    if let Some(duration_ms) = num_field(&observed, "duration_ms") {
        if let Some(duration) = spine_duration_words(duration_ms) {
            parts.push(duration);
        }
    }
    let declared = match str_field(&receipt, "state") {
        Some(state) if !state.is_empty() => state.to_string(),
        _ => "not recorded".to_string(),
    };
    json!({
        "declared": declared,
        "observed": if parts.is_empty() {
            "no observed counts retained".to_string()
        } else {
            parts.join(" · ")
        },
    })
}

/// `1 failed call`, `2 failed calls` (`callNoun`).
fn spine_call_noun(count: f64, adjective: &str) -> String {
    format!(
        "{} {} {}",
        js_number_string(count),
        adjective,
        if count == 1.0 { "call" } else { "calls" }
    )
}

/// The one drift rule (`drift`). A present non-number counter is outside the typed
/// receipt contract and reads as the absent zero here.
fn spine_drift(group: &Value) -> Value {
    let receipt = match group.get("receipt") {
        None | Some(Value::Null) => return Value::Null,
        Some(receipt) => receipt.clone(),
    };
    let observed = spine_observed(&receipt);
    let calls = num_field(&observed, "calls").unwrap_or(0.0);
    let failures = num_field(&observed, "failures").unwrap_or(0.0);
    let refusals = num_field(&observed, "refusals").unwrap_or(0.0);
    let sentence: Option<String> = match str_field(&receipt, "state") {
        Some("committed") => {
            if failures > 0.0 {
                Some(format!(
                    "Committed over {}.",
                    spine_call_noun(failures, "failed")
                ))
            } else if refusals > 0.0 {
                Some(format!(
                    "Committed over {}.",
                    spine_call_noun(refusals, "refused")
                ))
            } else if calls == 0.0 {
                Some("Ended with no calls recorded.".to_string())
            } else {
                None
            }
        }
        Some("aborted") => {
            if failures == 0.0 && refusals == 0.0 && calls > 0.0 {
                Some(format!(
                    "Aborted after {} — the ending is the author's, not the record's.",
                    spine_call_noun(calls, "clean")
                ))
            } else if calls == 0.0 {
                Some("Ended with no calls recorded.".to_string())
            } else {
                None
            }
        }
        _ => None,
    };
    sentence.map_or(Value::Null, Value::String)
}

/// The sentence under a group (`groupEnd`).
fn spine_group_end(group: &Value) -> Value {
    let call_rows = match group.get("calls") {
        Some(Value::Array(rows)) => rows.clone(),
        _ => Vec::new(),
    };
    let calls = call_rows
        .iter()
        .filter(|row| spine_classify(row) == RowClass::Call && !spine_is_boundary(row))
        .count();
    let in_window = format!("{} in this window", spine_call_count(calls as f64));
    let open = js_truthy(group.get("open"));
    if open {
        return json!({"open": true, "sentence": format!("{in_window} · no end recorded")});
    }
    let state_text = js_value_string(group.get("state"));
    let receipt = group.get("receipt").cloned().unwrap_or(Value::Null);
    if state_text == "unrecorded" && receipt.is_null() {
        return json!({
            "open": false,
            "sentence": format!("{in_window} · receipt not retained"),
        });
    }
    let observed = spine_observed(&receipt);
    let Some(observed_calls) = num_field(&observed, "calls") else {
        return json!({
            "open": false,
            "sentence": format!("{in_window} · {state_text} · receipt not retained"),
        });
    };
    let mut parts = vec![
        in_window,
        state_text,
        format!("receipt: {}", spine_call_count(observed_calls)),
    ];
    if let Some(failures) = num_field(&observed, "failures") {
        parts.push(format!(
            "{} {}",
            js_number_string(failures),
            if failures == 1.0 {
                "failure"
            } else {
                "failures"
            }
        ));
    }
    if let Some(refusals) = num_field(&observed, "refusals") {
        parts.push(format!("{} refused", js_number_string(refusals)));
    }
    if let Some(duration) = num_field(&observed, "duration_ms").and_then(spine_duration_words) {
        parts.push(duration);
    }
    json!({"open": false, "sentence": parts.join(" · ")})
}

/// Build the session document from the rows JSON text. Answers the `buildSessionSpine`
/// result with rows and groups referenced by index (see `spine_build`).
#[wasm_bindgen]
pub fn session_spine_build_json(rows_json: &str) -> String {
    let rows = match serde_json::from_str::<Value>(rows_json) {
        Ok(Value::Array(rows)) => rows,
        _ => Vec::new(),
    };
    to_json_string(&spine_build(&rows))
}

/// What one group's header says, from the group JSON text.
#[wasm_bindgen]
pub fn session_spine_group_header_json(group_json: &str) -> String {
    to_json_string(&spine_group_header(&parse_json_or_null(group_json)))
}

/// The receipt's two parts, from the group JSON text (`"null"` when no receipt retained).
#[wasm_bindgen]
pub fn session_spine_receipt_parts_json(group_json: &str) -> String {
    to_json_string(&spine_receipt_parts(&parse_json_or_null(group_json)))
}

/// The drift sentence, from the group JSON text (a JSON string, or `"null"`).
#[wasm_bindgen]
pub fn session_spine_drift_json(group_json: &str) -> String {
    to_json_string(&spine_drift(&parse_json_or_null(group_json)))
}

/// The sentence under a group, from the group JSON text.
#[wasm_bindgen]
pub fn session_spine_group_end_json(group_json: &str) -> String {
    to_json_string(&spine_group_end(&parse_json_or_null(group_json)))
}

/// Whether the spine cannot place this row (`isUnknownRow`).
#[wasm_bindgen]
pub fn session_spine_is_unknown_row_json(row_json: &str) -> bool {
    spine_classify(&parse_json_or_null(row_json)) == RowClass::Unknown
}

/// The sentence one call's outcome earns (`callSentence`).
fn live_call_sentence(device: &str, ty: &str, tool: &str, reason: Option<&str>) -> String {
    if ty == "call.finished" {
        format!("{tool} ran on {device}")
    } else {
        match reason {
            None => format!("{tool} was refused on {device}"),
            Some(reason) => format!("{tool} was refused on {device} ({reason})"),
        }
    }
}

/// A goal claim, or `None` for an absent fact (`goalOf`); `Some(null)` is a clear.
fn live_goal_of(value: &Value) -> Option<Value> {
    match value {
        Value::Null => Some(Value::Null),
        Value::String(text) => {
            if text.is_empty() {
                None
            } else {
                Some(json!({"text": text}))
            }
        }
        Value::Object(map) => {
            let text = text_of(map.get("text"))?;
            let mut claim = Map::new();
            claim.insert("text".to_string(), Value::String(text));
            if let Some(by) = map.get("by") {
                if is_record(by) {
                    claim.insert("by".to_string(), by.clone());
                }
            }
            if let Some(at_ms) = map.get("at_ms") {
                if at_ms.is_number() {
                    claim.insert("at_ms".to_string(), at_ms.clone());
                }
            }
            Some(Value::Object(claim))
        }
        _ => None,
    }
}

/// A transaction's receipt, when the row carries an object one (`receiptOf`).
fn live_receipt_of(value: Option<&Value>) -> Option<Value> {
    match value {
        Some(value) if is_record(value) => Some(value.clone()),
        _ => None,
    }
}

/// Insert `key: value` when the field satisfies the guard the TypeScript used.
fn insert_when(map: &mut Map<String, Value>, key: &str, value: Option<Value>) {
    if let Some(value) = value {
        map.insert(key.to_string(), value);
    }
}

/// One activity line, or `null` (`asLine`). Verbatim fields (evidence, receipt, goal
/// claims) pass through as the JSON values they arrived as.
fn live_as_line(value: &Value) -> Value {
    let Some(frame) = value.as_object() else {
        return Value::Null;
    };
    let Some(ts_ms) = frame.get("ts_ms").and_then(Value::as_f64) else {
        return Value::Null;
    };
    let Some(sentence) = str_field(value, "sentence").filter(|text| !text.is_empty()) else {
        return Value::Null;
    };
    let evidence = frame.get("evidence").filter(|item| is_record(item));
    let lift = |key: &str| -> Option<String> {
        text_of(frame.get(key)).or_else(|| evidence.and_then(|item| text_of(item.get(key))))
    };
    let goal = if frame.contains_key("goal") {
        live_goal_of(frame.get("goal").unwrap_or(&Value::Null))
    } else if evidence.is_some_and(|item| item.get("goal").is_some()) {
        live_goal_of(
            evidence
                .and_then(|item| item.get("goal"))
                .unwrap_or(&Value::Null),
        )
    } else {
        None
    };
    let receipt = live_receipt_of(frame.get("receipt"))
        .or_else(|| evidence.and_then(|item| live_receipt_of(item.get("receipt"))));
    let mut line = Map::new();
    line.insert("ts_ms".to_string(), num_value(ts_ms));
    line.insert(
        "kind".to_string(),
        frame
            .get("kind")
            .filter(|kind| kind.is_string())
            .cloned()
            .unwrap_or_else(|| Value::String("mcp".to_string())),
    );
    line.insert(
        "status".to_string(),
        frame
            .get("status")
            .filter(|status| status.is_number())
            .cloned()
            .unwrap_or_else(|| num_value(0.0)),
    );
    line.insert("sentence".to_string(), Value::String(sentence.to_string()));
    insert_when(
        &mut line,
        "device_id",
        frame
            .get("device_id")
            .filter(|item| item.is_string())
            .cloned(),
    );
    insert_when(
        &mut line,
        "session",
        frame
            .get("session")
            .filter(|item| matches!(item, Value::String(text) if !text.is_empty()))
            .cloned(),
    );
    insert_when(
        &mut line,
        "tool",
        frame.get("tool").filter(|item| item.is_string()).cloned(),
    );
    insert_when(
        &mut line,
        "detail",
        frame.get("detail").filter(|item| item.is_string()).cloned(),
    );
    insert_when(
        &mut line,
        "ok",
        frame.get("ok").filter(|item| item.is_boolean()).cloned(),
    );
    insert_when(
        &mut line,
        "error_kind",
        text_of(frame.get("error_kind")).map(Value::String),
    );
    insert_when(
        &mut line,
        "outcome",
        text_of(frame.get("outcome")).map(Value::String),
    );
    insert_when(
        &mut line,
        "live",
        frame.get("live").filter(|item| item.is_boolean()).cloned(),
    );
    insert_when(
        &mut line,
        "caller",
        frame
            .get("caller")
            .filter(
                |item| matches!(item, Value::String(text) if text == "console" || text == "client"),
            )
            .cloned(),
    );
    insert_when(
        &mut line,
        "token_id",
        frame
            .get("token_id")
            .filter(|item| matches!(item, Value::String(text) if !text.is_empty()))
            .cloned(),
    );
    insert_when(
        &mut line,
        "ms",
        frame.get("ms").filter(|item| item.is_number()).cloned(),
    );
    insert_when(&mut line, "evidence", evidence.cloned());
    insert_when(
        &mut line,
        "trace",
        frame
            .get("trace")
            .filter(|item| matches!(item, Value::String(text) if !text.is_empty()))
            .cloned(),
    );
    insert_when(
        &mut line,
        "machine_seq",
        frame
            .get("machine_seq")
            .filter(|item| item.is_number())
            .cloned(),
    );
    insert_when(&mut line, "row_kind", lift("row_kind").map(Value::String));
    insert_when(&mut line, "txn", lift("txn").map(Value::String));
    insert_when(&mut line, "purpose", lift("purpose").map(Value::String));
    insert_when(&mut line, "goal", goal);
    insert_when(&mut line, "receipt", receipt);
    Value::Object(line)
}

/// One started call, or `null` (`asStarted`). The caller argument is `null` when the
/// snapshot path passed no top-level caller, which the JS read the same way.
fn live_as_started(value: &Value, caller: &Value) -> Value {
    let Some(frame) = value.as_object() else {
        return Value::Null;
    };
    let id = text_of(frame.get("id"));
    let tool = text_of(frame.get("tool"));
    let at_ms = frame
        .get("at_ms")
        .and_then(Value::as_f64)
        .filter(|at| at.is_finite());
    let (Some(id), Some(tool), Some(at_ms)) = (id, tool, at_ms) else {
        return Value::Null;
    };
    let audience = match caller {
        Value::String(text) if text == "console" || text == "client" => Some(text.clone()),
        _ => match str_field(value, "caller") {
            Some(text @ ("console" | "client")) => Some(text.to_string()),
            _ => None,
        },
    };
    let evidence = frame.get("evidence").filter(|item| is_record(item));
    let txn =
        text_of(frame.get("txn")).or_else(|| evidence.and_then(|item| text_of(item.get("txn"))));
    let mut started = Map::new();
    started.insert("id".to_string(), Value::String(id));
    started.insert("tool".to_string(), Value::String(tool));
    started.insert(
        "at_ms".to_string(),
        frame
            .get("at_ms")
            .cloned()
            .unwrap_or_else(|| num_value(at_ms)),
    );
    insert_when(
        &mut started,
        "device_id",
        frame
            .get("device_id")
            .filter(|item| item.is_string())
            .cloned(),
    );
    insert_when(&mut started, "evidence", evidence.cloned());
    insert_when(
        &mut started,
        "token_id",
        frame
            .get("token_id")
            .filter(|item| matches!(item, Value::String(text) if !text.is_empty()))
            .cloned(),
    );
    insert_when(&mut started, "txn", txn.map(Value::String));
    insert_when(&mut started, "caller", audience.map(Value::String));
    Value::Object(started)
}

/// The call an event's `trace` names (`asDeviceTrace`).
fn live_as_device_trace(value: Option<&Value>) -> Option<Value> {
    let trace = value?;
    if !is_record(trace) {
        return None;
    }
    match text_of(trace.get("call")) {
        Some(call) => Some(json!({"call": call})),
        None => None,
    }
}

/// The payload's facts the page reads (`asDevicePayload`).
fn live_as_device_payload(value: Option<&Value>) -> Value {
    let Some(map) = value
        .filter(|item| is_record(item))
        .and_then(Value::as_object)
    else {
        return Value::Object(Map::new());
    };
    let goal = if map.contains_key("goal") {
        live_goal_of(map.get("goal").unwrap_or(&Value::Null))
    } else {
        None
    };
    let mut payload = Map::new();
    insert_when(
        &mut payload,
        "id",
        map.get("id").filter(|item| item.is_string()).cloned(),
    );
    insert_when(
        &mut payload,
        "kind",
        map.get("kind").filter(|item| item.is_string()).cloned(),
    );
    insert_when(
        &mut payload,
        "tool",
        map.get("tool")
            .filter(|item| matches!(item, Value::String(text) if !text.is_empty()))
            .cloned(),
    );
    insert_when(
        &mut payload,
        "ok",
        map.get("ok").filter(|item| item.is_boolean()).cloned(),
    );
    insert_when(
        &mut payload,
        "error_kind",
        text_of(map.get("error_kind")).map(Value::String),
    );
    insert_when(
        &mut payload,
        "outcome",
        text_of(map.get("outcome")).map(Value::String),
    );
    insert_when(
        &mut payload,
        "reason",
        map.get("reason")
            .filter(|item| matches!(item, Value::String(text) if !text.is_empty()))
            .cloned(),
    );
    insert_when(
        &mut payload,
        "row_kind",
        text_of(map.get("row_kind")).map(Value::String),
    );
    insert_when(
        &mut payload,
        "txn",
        text_of(map.get("txn")).map(Value::String),
    );
    insert_when(
        &mut payload,
        "purpose",
        text_of(map.get("purpose")).map(Value::String),
    );
    insert_when(&mut payload, "goal", goal);
    insert_when(&mut payload, "receipt", live_receipt_of(map.get("receipt")));
    insert_when(
        &mut payload,
        "door",
        text_of(map.get("door")).map(Value::String),
    );
    Value::Object(payload)
}

/// One relayed device event, or `null` (`asDeviceEvent`).
fn live_as_device_event(frame_value: &Value) -> Value {
    let Some(wrapper) = frame_value
        .get("device_event")
        .filter(|item| is_record(item))
    else {
        return Value::Null;
    };
    let Some(device) = text_of(wrapper.get("device")) else {
        return Value::Null;
    };
    let Some(event) = wrapper.get("event").filter(|item| is_record(item)) else {
        return Value::Null;
    };
    let finite_number = |key: &str| {
        event
            .get(key)
            .and_then(Value::as_f64)
            .filter(|number| number.is_finite())
    };
    let (v, seq) = (finite_number("v"), finite_number("seq"));
    let plane = match str_field(event, "plane") {
        Some(plane @ ("control" | "data")) => Some(plane.to_string()),
        _ => None,
    };
    let ts = text_of(event.get("ts"));
    let ty = text_of(event.get("type"));
    let (Some(v), Some(plane), Some(seq), Some(ts), Some(ty)) = (v, plane, seq, ts, ty) else {
        return Value::Null;
    };
    let payload = live_as_device_payload(event.get("payload"));
    if matches!(ty.as_str(), "call.finished" | "call.denied")
        && (payload.get("tool").is_none() || payload.get("ok").is_none())
    {
        return Value::Null;
    }
    let mut event_out = Map::new();
    event_out.insert(
        "v".to_string(),
        event.get("v").cloned().unwrap_or_else(|| num_value(v)),
    );
    event_out.insert("plane".to_string(), Value::String(plane));
    event_out.insert(
        "seq".to_string(),
        event.get("seq").cloned().unwrap_or_else(|| num_value(seq)),
    );
    event_out.insert("ts".to_string(), Value::String(ts));
    event_out.insert("type".to_string(), Value::String(ty));
    if let Some(subject) = event.get("subject") {
        event_out.insert("subject".to_string(), subject.clone());
    }
    if let Some(trace) = live_as_device_trace(event.get("trace")) {
        event_out.insert("trace".to_string(), trace);
    }
    event_out.insert("payload".to_string(), payload);
    json!({"device": device, "event": Value::Object(event_out)})
}

/// One journal reset, or `null` (`asReset`).
fn live_as_reset(frame_value: &Value) -> Value {
    let Some(frame) = frame_value.as_object() else {
        return Value::Null;
    };
    let device = text_of(frame.get("device"));
    let snapshot_seq = frame
        .get("snapshot_seq")
        .and_then(Value::as_f64)
        .filter(|number| number.is_finite());
    let lost = frame.get("lost").filter(|item| is_record(item));
    let range = lost.and_then(|item| {
        let from = item
            .get("from")
            .and_then(Value::as_f64)
            .filter(|number| number.is_finite())?;
        let to = item
            .get("to")
            .and_then(Value::as_f64)
            .filter(|number| number.is_finite())?;
        Some((item.get("from").cloned(), item.get("to").cloned(), from, to))
    });
    let (Some(device), Some(snapshot_seq), Some((from, to, _, _))) = (device, snapshot_seq, range)
    else {
        return Value::Null;
    };
    json!({
        "device": device,
        "snapshot_seq": frame
            .get("snapshot_seq")
            .cloned()
            .unwrap_or_else(|| num_value(snapshot_seq)),
        "lost": {
            "from": from.unwrap_or_else(|| num_value(0.0)),
            "to": to.unwrap_or_else(|| num_value(0.0)),
        },
    })
}

/// The id a `finished` frame clears, or `null` (`finishedId`).
fn live_finished_id(frame_value: &Value) -> Value {
    match frame_value
        .get("finished")
        .filter(|finished| finished.is_object())
        .and_then(|finished| text_of(finished.get("id")))
    {
        Some(id) => Value::String(id),
        None => Value::Null,
    }
}

/// The number of lines a `lagged` frame says the server dropped (`droppedCount`).
fn live_dropped_count(frame_value: &Value) -> Value {
    match frame_value.get("dropped").and_then(Value::as_f64) {
        Some(dropped) if dropped.is_finite() && dropped > 0.0 => {
            num_value(js_max_zero(dropped.floor()).max(1.0))
        }
        _ => num_value(1.0),
    }
}

/// One device event as a row, or `null` (`deviceLine`); `ts_ms` is decided by the shell,
/// which owns `Date.parse` and the `Date.now()` fallback.
fn live_device_line(device: &str, event: &Value, ts_ms: f64) -> Value {
    let Some(event_obj) = event.as_object() else {
        return Value::Null;
    };
    let ty = str_field(event, "type");
    if ty == Some("call.started") {
        return Value::Null;
    }
    let payload: Value = event
        .get("payload")
        .filter(|item| is_record(item))
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()));
    let mut line = Map::new();
    line.insert("ts_ms".to_string(), num_value(ts_ms));
    if matches!(ty, Some("call.finished" | "call.denied")) {
        let Some(tool) = payload.get("tool") else {
            return Value::Null;
        };
        let ok = payload
            .get("ok")
            .is_some_and(|item| *item == Value::Bool(true));
        line.insert("kind".to_string(), Value::String("mcp".to_string()));
        line.insert(
            "status".to_string(),
            num_value(if ok { 200.0 } else { 424.0 }),
        );
        line.insert("ok".to_string(), Value::Bool(ok));
        insert_when(
            &mut line,
            "error_kind",
            text_of(payload.get("error_kind")).map(Value::String),
        );
        insert_when(
            &mut line,
            "outcome",
            text_of(payload.get("outcome")).map(Value::String),
        );
        line.insert("device_id".to_string(), Value::String(device.to_string()));
        line.insert("tool".to_string(), tool.clone());
        if let Some(trace) = event_obj.get("trace").filter(|item| is_record(item)) {
            if let Some(call) = trace.get("call") {
                line.insert("trace".to_string(), call.clone());
            }
        }
        for key in ["row_kind", "txn", "purpose", "goal", "receipt"] {
            if let Some(value) = payload.get(key) {
                line.insert(key.to_string(), value.clone());
            }
        }
        line.insert("live".to_string(), Value::Bool(true));
        let sentence = if ty == Some("call.finished") {
            format!("{} ran on {device}", js_value_string(Some(tool)))
        } else {
            match payload.get("reason") {
                None => format!("{} was refused on {device}", js_value_string(Some(tool))),
                Some(reason) => format!(
                    "{} was refused on {device} ({})",
                    js_value_string(Some(tool)),
                    js_value_string(Some(reason))
                ),
            }
        };
        line.insert("sentence".to_string(), Value::String(sentence));
        return Value::Object(line);
    }
    line.insert("kind".to_string(), Value::String("session".to_string()));
    line.insert("status".to_string(), num_value(200.0));
    line.insert("ok".to_string(), Value::Bool(true));
    line.insert("device_id".to_string(), Value::String(device.to_string()));
    let session_id = payload.get("id");
    if let Some(id) = session_id {
        if !matches!(id, Value::String(text) if text.is_empty()) {
            line.insert("session".to_string(), id.clone());
        }
    }
    if let Some(row_kind) = payload.get("row_kind") {
        line.insert("row_kind".to_string(), row_kind.clone());
    }
    line.insert("live".to_string(), Value::Bool(true));
    let sentence = match ty {
        Some("session.opened" | "session.closed")
            if session_id
                .is_some_and(|id| !matches!(id, Value::String(text) if text.is_empty())) =>
        {
            let verb = if ty == Some("session.opened") {
                "opened"
            } else {
                "closed"
            };
            format!(
                "terminal {} {verb} on {device}",
                js_value_string(session_id)
            )
        }
        Some("device.started") => format!("{device} started"),
        _ => format!("{} on {device}", js_value_string(event.get("type"))),
    };
    line.insert("sentence".to_string(), Value::String(sentence));
    Value::Object(line)
}

/// The sentence one call's outcome earns, over the wasm scalar seam.
#[wasm_bindgen]
pub fn live_activity_call_sentence(
    device: &str,
    ty: &str,
    tool: &str,
    reason: Option<String>,
) -> String {
    live_call_sentence(device, ty, tool, reason.as_deref())
}

/// Whether a started call has not outlived the proxy's cut at `now` (`runningAt`).
#[wasm_bindgen]
pub fn live_activity_running_not_outlived(at_ms: f64, now_ms: f64) -> bool {
    now_ms - at_ms <= 90_000.0
}

/// One activity line from a frame JSON value (`"null"` when it is not one).
#[wasm_bindgen]
pub fn live_activity_as_line_json(value_json: &str) -> String {
    to_json_string(&live_as_line(&parse_json_or_null(value_json)))
}

/// One started call from a frame JSON value and its caller JSON value.
#[wasm_bindgen]
pub fn live_activity_as_started_json(value_json: &str, caller_json: &str) -> String {
    to_json_string(&live_as_started(
        &parse_json_or_null(value_json),
        &parse_json_or_null(caller_json),
    ))
}

/// One relayed device event from a frame JSON value (`"null"` when unreadable).
#[wasm_bindgen]
pub fn live_activity_as_device_event_json(frame_json: &str) -> String {
    to_json_string(&live_as_device_event(&parse_json_or_null(frame_json)))
}

/// One journal reset from a frame JSON value (`"null"` when unreadable).
#[wasm_bindgen]
pub fn live_activity_as_reset_json(frame_json: &str) -> String {
    to_json_string(&live_as_reset(&parse_json_or_null(frame_json)))
}

/// The id a `finished` frame clears, from a frame JSON value (a JSON string or `"null"`).
#[wasm_bindgen]
pub fn live_activity_finished_id_json(frame_json: &str) -> String {
    to_json_string(&live_finished_id(&parse_json_or_null(frame_json)))
}

/// The dropped-line count a `lagged` frame carries, from a frame JSON value.
#[wasm_bindgen]
pub fn live_activity_dropped_count_json(frame_json: &str) -> String {
    to_json_string(&live_dropped_count(&parse_json_or_null(frame_json)))
}

/// One device event as a row, from the device name, the event JSON and the shell's `ts_ms`.
#[wasm_bindgen]
pub fn live_activity_device_line_json(device: &str, event_json: &str, ts_ms: f64) -> String {
    to_json_string(&live_device_line(
        device,
        &parse_json_or_null(event_json),
        ts_ms,
    ))
}

// ── Session activity (sessionActivity.ts) ───────────────────────────────────────────────────

/// `tokenLabel`: the operator's name for a token id, else the id's short form.
fn token_label(id: &str, names: &Value) -> String {
    match names.get(id).and_then(Value::as_str) {
        Some(name) if !name.is_empty() => name.to_string(),
        _ => short_id(id),
    }
}

fn actor_value(label: &str, kind: &str, title: String) -> Value {
    json!({ "label": label, "kind": kind, "title": title })
}

/// The actor a call's record proves (`actorOf`): the console is You, a client is its token or a
/// bare Client, and an absent caller is Unattributed rather than a guessed side.
fn actor_of(line: &Value, names: &Value) -> Value {
    match str_field(line, "caller") {
        Some("console") => actor_value(
            "You",
            "you",
            "This console made the call on your operator session.".to_string(),
        ),
        Some("client") => {
            let label = str_field(line, "token_id")
                .filter(|token| !token.is_empty())
                .map(|token| token_label(token, names));
            match &label {
                Some(label) => actor_value(
                    label,
                    "client",
                    format!(
                        "A client made this call with the token {label}; a token is not proof of a person or a model."
                    ),
                ),
                None => actor_value(
                    "Client",
                    "client",
                    "A client made this call with a signed grant; the record names no token, so it is not proof of a person or a model."
                        .to_string(),
                ),
            }
        }
        _ => actor_value(
            "Not recorded",
            "unknown",
            "Attribution is not recorded for this call; the record names no caller.".to_string(),
        ),
    }
}

/// The session a row names (`sessionOf`): its own field first, then the call's evidence.
fn session_of(value: &Value) -> Value {
    if let Some(session) = str_field(value, "session") {
        if !session.is_empty() {
            return Value::String(session.to_string());
        }
    }
    let Some(evidence) = value.get("evidence").filter(|item| is_record(item)) else {
        return Value::Null;
    };
    match str_field(evidence, "session") {
        Some(session) if !session.is_empty() => Value::String(session.to_string()),
        _ => Value::Null,
    }
}

/// The actor identity two writes must share to be one typed line (`writeActorKey`).
fn write_actor_key(line: &Value) -> Value {
    match str_field(line, "caller") {
        Some("console") => json!("console"),
        Some("client") => match str_field(line, "token_id") {
            Some(token) if !token.is_empty() => json!(format!("client\u{0}{token}")),
            _ => Value::Null,
        },
        _ => Value::Null,
    }
}

/// The transport's own failed test, shared by `toneOf` and `outcomeOf`.
fn answered_failed(line: &Value) -> bool {
    matches!(line.get("ok"), Some(Value::Bool(false)))
        || num_field(line, "status").is_some_and(|status| status >= 400.0)
}

/// A finished row's tone (`toneOf`): session event, device verdict, then the transport answer.
fn tone_of(line: &Value) -> &'static str {
    if str_field(line, "kind") == Some("session") {
        return "session";
    }
    match str_field(line, "error_kind") {
        Some("unknown_result") => return "unknown",
        Some("run_failed" | "executed_failure") => return "failed",
        _ => {}
    }
    if answered_failed(line) {
        "failed"
    } else {
        "ok"
    }
}

/// What a row says happened, in the spine's closed vocabulary (`outcomeOf`).
fn outcome_of(line: &Value) -> &'static str {
    if str_field(line, "kind") == Some("session") {
        return "session";
    }
    match str_field(line, "error_kind") {
        Some("unknown_result") => return "unknown_result",
        Some("run_failed" | "executed_failure") => return "failed",
        _ => {}
    }
    // A kind that is present but cannot be placed is `unknown`; only an absent one falls through.
    if let Some(kind) = line.get("row_kind") {
        return match kind.as_str() {
            Some("txn.started") => "working",
            Some("txn.committed") => "committed",
            Some("txn.aborted") => "aborted",
            Some("call.denied") => "refused",
            Some(
                "goal.set" | "goal.cleared" | "call" | "call.started" | "call.finished"
                | "session.opened" | "session.closed",
            ) => {
                if answered_failed(line) {
                    "failed"
                } else {
                    "ok"
                }
            }
            _ => "unknown",
        };
    }
    match str_field(line, "tool") {
        Some("txn.begin") => "working",
        Some("txn.commit") => "committed",
        Some("txn.abort") => "aborted",
        _ => {
            if answered_failed(line) {
                "failed"
            } else {
                "ok"
            }
        }
    }
}

/// A door in words a person reads beside a goal (`holderLabel`), never proof of a person.
fn holder_label(holder: &Value, names: &Value) -> String {
    let Some(kind) = str_field(holder, "kind").filter(|kind| !kind.is_empty()) else {
        return "an unrecorded author".to_string();
    };
    let id = str_field(holder, "token_id").filter(|token| !token.is_empty());
    match kind {
        // The console's own operator session is the one caller the page can name as the reader.
        "console" => match id {
            None | Some("operator") => "you".to_string(),
            Some(id) => token_label(id, names),
        },
        "token" => match id {
            None => "a client".to_string(),
            Some(id) => token_label(id, names),
        },
        "install" => "the install door".to_string(),
        "panel" => "the panel".to_string(),
        "grant" => "a grant".to_string(),
        "mesh" => "a paired machine".to_string(),
        _ => "an unrecorded author".to_string(),
    }
}

/// The session a row names (`sessionOf`), from the row JSON.
#[wasm_bindgen]
pub fn session_activity_session_of_json(value_json: &str) -> String {
    to_json_string(&session_of(&parse_json_or_null(value_json)))
}

/// The actor a call's record proves (`actorOf`), from the line JSON and the token-name map JSON.
#[wasm_bindgen]
pub fn session_activity_actor_json(line_json: &str, names_json: &str) -> String {
    to_json_string(&actor_of(
        &parse_json_or_null(line_json),
        &parse_json_or_null(names_json),
    ))
}

/// The identity two writes must share to be one typed line (`writeActorKey`).
#[wasm_bindgen]
pub fn session_activity_write_actor_key_json(line_json: &str) -> String {
    to_json_string(&write_actor_key(&parse_json_or_null(line_json)))
}

/// A finished row's tone (`toneOf`), from the line JSON.
#[wasm_bindgen]
pub fn session_activity_tone_json(line_json: &str) -> String {
    to_json_string(&Value::String(
        tone_of(&parse_json_or_null(line_json)).to_string(),
    ))
}

/// What a row says happened (`outcomeOf`), from the line JSON.
#[wasm_bindgen]
pub fn session_activity_outcome_json(line_json: &str) -> String {
    to_json_string(&Value::String(
        outcome_of(&parse_json_or_null(line_json)).to_string(),
    ))
}

/// A holder in words a person reads (`holderLabel`), from the holder JSON and the name map JSON.
#[wasm_bindgen]
pub fn session_activity_holder_label_json(holder_json: &str, names_json: &str) -> String {
    to_json_string(&Value::String(holder_label(
        &parse_json_or_null(holder_json),
        &parse_json_or_null(names_json),
    )))
}

// ── Session activity rows (sessionActivity.ts) ─────────────────────────────────────────────

/// The machine's own session event as an actor, shared by the finished and running rows.
fn session_actor() -> Value {
    json!({
        "label": "Session",
        "kind": "session",
        "title": "The machine's own session event; it is not a call made by you or a client.",
    })
}

/// One ANSI escape sequence at `at`, as `terminalInput.ts`'s `ANSI_ESCAPE` matches it: the JS
/// regex's alternatives, tried in order, with the same greedy scans.
fn ansi_escape_len(text: &[char], at: usize) -> Option<usize> {
    if text.get(at) != Some(&'\u{1b}') {
        return None;
    }
    let char_at = |index: usize| text.get(index).copied();
    let is_csi_param = |c: char| ('\u{30}'..='\u{3f}').contains(&c);
    let is_csi_intermediate = |c: char| ('\u{20}'..='\u{2f}').contains(&c);
    let is_final = |c: char| ('\u{40}'..='\u{7e}').contains(&c);
    match char_at(at + 1) {
        Some('[') => {
            let mut end = at + 2;
            while char_at(end).is_some_and(is_csi_param) {
                end += 1;
            }
            while char_at(end).is_some_and(is_csi_intermediate) {
                end += 1;
            }
            if char_at(end).is_some_and(is_final) {
                return Some(end + 1 - at);
            }
        }
        Some('O') => {
            if char_at(at + 2).is_some_and(is_final) {
                return Some(3);
            }
        }
        Some(']') => {
            let mut end = at + 2;
            while char_at(end).is_some_and(|c| c != '\u{07}' && c != '\u{1b}') {
                end += 1;
            }
            return match (char_at(end), char_at(end + 1)) {
                (Some('\u{07}'), _) => Some(end + 1 - at),
                (Some('\u{1b}'), Some('\\')) => Some(end + 2 - at),
                _ => Some(end - at),
            };
        }
        Some('P' | 'X' | '^' | '_') => {
            let mut end = at + 2;
            while char_at(end).is_some_and(|c| c != '\u{1b}') {
                end += 1;
            }
            return match (char_at(end), char_at(end + 1)) {
                (Some('\u{1b}'), Some('\\')) => Some(end + 2 - at),
                _ => Some(end - at),
            };
        }
        _ => {}
    }
    // The last alternative can always match the ESC alone: `\x1b[ -/]*[@-~]?`.
    let mut end = at + 1;
    while char_at(end).is_some_and(is_csi_intermediate) {
        end += 1;
    }
    if char_at(end).is_some_and(is_final) {
        end += 1;
    }
    Some(end - at)
}

/// `String.prototype.replace(ANSI_ESCAPE, "")`, left to right.
fn strip_ansi(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::new();
    let mut at = 0;
    while at < chars.len() {
        match ansi_escape_len(&chars, at) {
            Some(len) => at += len,
            None => {
                out.push(chars[at]);
                at += 1;
            }
        }
    }
    out
}

/// `typedText`: the write's text with escape sequences removed, or `None` when nothing printable
/// is left (a focus report, an arrow key, Enter).
fn typed_text(input: &str) -> Option<String> {
    let text = strip_ansi(input);
    let printable = text.chars().any(|c| {
        let code = c as u32;
        !((0x00..=0x1f).contains(&code) || (0x7f..=0x9f).contains(&code))
    });
    printable.then_some(text)
}

/// A member of the call's bounded evidence, when the evidence is an object.
fn evidence_field<'a>(line: &'a Value, key: &str) -> Option<&'a Value> {
    line.get("evidence").filter(|item| is_record(item))?.get(key)
}

/// A non-empty string in the evidence (`evidenceText`).
fn evidence_text(line: &Value, key: &str) -> Option<String> {
    match evidence_field(line, key) {
        Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
        _ => None,
    }
}

/// The string arguments in the evidence (`evidenceList`).
fn evidence_list(line: &Value, key: &str) -> Vec<String> {
    match evidence_field(line, key) {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| item.as_str().map(str::to_string))
            .collect(),
        _ => Vec::new(),
    }
}

/// `npm test -- --run`, as the caller wrote it (`commandLine`).
fn command_line(line: &Value) -> Option<String> {
    let command = evidence_text(line, "command")?;
    let mut parts = vec![command];
    parts.extend(evidence_list(line, "args"));
    Some(parts.join(" "))
}

/// What a person typed in one write (`typedInputOf`); a space keystroke arrives as the empty
/// string and is still text.
fn typed_input_of(line: &Value) -> Option<String> {
    match evidence_field(line, "input") {
        Some(Value::String(input)) if input.is_empty() => Some(" ".to_string()),
        Some(Value::String(input)) => typed_text(input),
        _ => None,
    }
}

/// The title a call earns (`titleOf`): typed text, the command, a path, the console's sentence.
fn title_of(line: &Value, typed: Option<&str>) -> Option<String> {
    if let Some(typed) = typed {
        return Some(typed.to_string());
    }
    if let Some(command) = command_line(line) {
        return Some(command);
    }
    if let Some(path) = evidence_text(line, "path") {
        return Some(path);
    }
    str_field(line, "sentence").map(str::to_string)
}

/// The record's own facts for a finished row (`factsOf`).
fn facts_of(line: &Value) -> Vec<String> {
    let mut facts = Vec::new();
    if let Some(tool) = str_field(line, "tool").filter(|tool| !tool.is_empty()) {
        facts.push(tool.to_string());
    }
    if let Some(code) = evidence_field(line, "exit_code").and_then(Value::as_f64) {
        facts.push(format!("exit {}", js_number_string(code)));
    }
    if evidence_field(line, "timed_out") == Some(&Value::Bool(true)) {
        facts.push("timed out".to_string());
    }
    if let Some(detail) = str_field(line, "detail").filter(|detail| !detail.is_empty()) {
        facts.push(detail.to_string());
    }
    if let Some(ms) = num_field(line, "ms") {
        facts.push(format!("{} ms", js_number_string(ms)));
    }
    facts
}

/// The goal a row records (`goalOfLine`): a set sentence, `null` for a clear, absent otherwise.
fn goal_of_line(line: &Value) -> Option<Value> {
    match line.get("goal") {
        None => None,
        Some(Value::Null) => Some(Value::Null),
        Some(goal) => match goal.get("text") {
            Some(Value::String(text)) if text.is_empty() => None,
            Some(text) => Some(json!({ "text": text })),
            // `{text: undefined}` is `{}` once JSON crosses the seam.
            None => Some(json!({})),
        },
    }
}

/// Whether a line is a call, which is what a sessionless row is counted as (`isCall`).
fn is_call(line: &Value) -> bool {
    matches!(str_field(line, "kind"), Some("mcp" | "poll")) || line.get("tool").is_some()
}

/// One row from a finished line (`rowFromLine`), or `null` when a control-only write earns none.
fn row_from_line(line: &Value, names: &Value, id: &str) -> Value {
    let typed = typed_input_of(line);
    if str_field(line, "tool") == Some("terminal.write") && typed.is_none() {
        return Value::Null;
    }
    let goal = goal_of_line(line);
    let actor = if str_field(line, "kind") == Some("session") {
        session_actor()
    } else {
        actor_of(line, names)
    };
    let mut row = Map::new();
    row.insert("id".to_string(), Value::String(id.to_string()));
    row.insert(
        "atMs".to_string(),
        line.get("ts_ms").cloned().unwrap_or(Value::Null),
    );
    row.insert("actor".to_string(), actor);
    row.insert("tone".to_string(), Value::String(tone_of(line).to_string()));
    row.insert(
        "title".to_string(),
        title_of(line, typed.as_deref()).map_or(Value::Null, Value::String),
    );
    row.insert("facts".to_string(), json!(facts_of(line)));
    if let Some(typed) = &typed {
        row.insert("jump".to_string(), Value::String(typed.clone()));
    }
    if let Some(kind) = line.get("row_kind") {
        row.insert("rowKind".to_string(), kind.clone());
    }
    if let Some(txn) = str_field(line, "txn").filter(|txn| !txn.is_empty()) {
        row.insert("txn".to_string(), Value::String(txn.to_string()));
    }
    if let Some(purpose) = str_field(line, "purpose").filter(|purpose| !purpose.is_empty()) {
        row.insert("purpose".to_string(), Value::String(purpose.to_string()));
    }
    if let Some(goal) = goal {
        row.insert("goal".to_string(), goal);
    }
    if let Some(receipt) = line.get("receipt") {
        row.insert("receipt".to_string(), receipt.clone());
    }
    row.insert(
        "outcome".to_string(),
        Value::String(outcome_of(line).to_string()),
    );
    Value::Object(row)
}

/// One row from a running call (`rowFromRunning`): only what the proxy already knows.
fn row_from_running(call: &Value, names: &Value) -> Value {
    let typed = typed_input_of(call);
    if str_field(call, "tool") == Some("terminal.write")
        && typed.as_deref().is_none_or(|text| js_trim(text).is_empty())
    {
        return Value::Null;
    }
    let tool = str_field(call, "tool").map(str::to_string);
    let title = typed
        .clone()
        .or_else(|| command_line(call))
        .or_else(|| evidence_text(call, "path"))
        .or_else(|| tool.clone());
    let facts = if title == tool {
        Vec::new()
    } else {
        tool.clone().into_iter().collect::<Vec<_>>()
    };
    let mut row = Map::new();
    row.insert(
        "id".to_string(),
        Value::String(format!(
            "running:{}",
            js_value_string(call.get("id"))
        )),
    );
    row.insert(
        "atMs".to_string(),
        call.get("at_ms").cloned().unwrap_or(Value::Null),
    );
    row.insert("actor".to_string(), actor_of(call, names));
    row.insert("tone".to_string(), json!("running"));
    row.insert("title".to_string(), title.map_or(Value::Null, Value::String));
    row.insert("facts".to_string(), json!(facts));
    if let Some(txn) = str_field(call, "txn").filter(|txn| !txn.is_empty()) {
        row.insert("txn".to_string(), Value::String(txn.to_string()));
    }
    row.insert("outcome".to_string(), json!("working"));
    Value::Object(row)
}

/// `value ?? ""` in a template literal: nullish is empty, anything else is `String(value)`.
fn js_or_empty(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        present => js_value_string(present),
    }
}

/// The rows for one active device and session, newest first, and how many sessionless calls on
/// that device were withheld (`sessionActivity`). `write_burst_ms` is the page's
/// `WRITE_BURST_MS`, passed so the bound has one source.
fn session_activity_derive(
    lines: &Value,
    running: &Value,
    device_id: &str,
    session: &str,
    names: &Value,
    write_burst_ms: f64,
) -> Value {
    let mut withheld = 0u32;
    let mut scoped: Vec<Value> = Vec::new();
    for line in lines.as_array().map(Vec::as_slice).unwrap_or_default() {
        if str_field(line, "device_id") != Some(device_id) {
            continue;
        }
        match session_of(line) {
            Value::String(owner) if owner == session => scoped.push(line.clone()),
            Value::String(_) => {}
            _ => {
                if is_call(line) {
                    withheld += 1;
                }
            }
        }
    }
    // JS sort is stable and a NaN comparator result counts as zero.
    scoped.sort_by(|left, right| {
        match num_field(left, "ts_ms").partial_cmp(&num_field(right, "ts_ms")) {
            Some(order) => order,
            None => std::cmp::Ordering::Equal,
        }
    });

    struct Entry {
        row: Value,
        write: Option<(String, f64)>,
    }
    let mut entries: Vec<Entry> = Vec::new();
    // The newest write card per proven actor, and the writes already seen (snapshot + stream).
    let mut open_writes: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    let mut seen_writes: std::collections::HashSet<String> = std::collections::HashSet::new();
    for line in &scoped {
        let typed = typed_input_of(line);
        if str_field(line, "tool") == Some("terminal.write") && typed.is_none() {
            // An input-less write is the terminal's own traffic; it also ends the actor's open line.
            match write_actor_key(line) {
                Value::String(actor) => {
                    open_writes.remove(&actor);
                }
                _ => open_writes.clear(),
            }
            continue;
        }
        if typed.is_some() {
            let raw = evidence_field(line, "input");
            let key = format!(
                "{}\u{0}{}\u{0}{}\u{0}{}\u{0}{}",
                js_value_string(line.get("ts_ms")),
                js_or_empty(line.get("tool")),
                js_or_empty(line.get("caller")),
                js_or_empty(line.get("token_id")),
                raw.filter(|item| item.is_string())
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            );
            if !seen_writes.insert(key) {
                continue;
            }
        }
        let id = format!(
            "line:{}:{}",
            js_value_string(line.get("ts_ms")),
            entries.len()
        );
        let row = row_from_line(line, names, &id);
        if row.is_null() {
            continue;
        }
        let key = typed
            .as_ref()
            .and_then(|_| match write_actor_key(line) {
                Value::String(actor) => Some(actor),
                _ => None,
            });
        if let (Some(key), Some(typed)) = (&key, &typed) {
            if let Some(&index) = open_writes.get(key) {
                if let Some((_, at_ms)) = entries[index].write.as_ref() {
                    let ts_ms = num_field(line, "ts_ms").unwrap_or(f64::NAN);
                    if ts_ms - *at_ms <= write_burst_ms {
                        // One typed line split by the wire: join the pieces, keep the first id.
                        entries[index].row["atMs"] =
                            line.get("ts_ms").cloned().unwrap_or(Value::Null);
                        let title = entries[index].row["title"]
                            .as_str()
                            .unwrap_or_default()
                            .to_string()
                            + typed;
                        entries[index].row["title"] = Value::String(title);
                        let jump = entries[index].row["jump"]
                            .as_str()
                            .unwrap_or_default()
                            .to_string()
                            + typed;
                        entries[index].row["jump"] = Value::String(jump);
                        entries[index].write = Some((key.clone(), ts_ms));
                        continue;
                    }
                }
            }
        }
        let write = key.map(|key| {
            (
                key,
                num_field(line, "ts_ms").unwrap_or(f64::NAN),
            )
        });
        if let Some((key, _)) = &write {
            open_writes.insert(key.clone(), entries.len());
        }
        entries.push(Entry { row, write });
    }

    for call in running.as_array().map(Vec::as_slice).unwrap_or_default() {
        if str_field(call, "device_id") != Some(device_id) {
            continue;
        }
        match session_of(call) {
            Value::Null => {
                withheld += 1;
                continue;
            }
            Value::String(owner) if owner == session => {}
            _ => continue,
        }
        let row = row_from_running(call, names);
        if !row.is_null() {
            entries.push(Entry { row, write: None });
        }
    }

    // A line made only of spaces has no command to draw.
    entries.retain(|entry| {
        entry.write.is_none()
            || entry
                .row
                .get("title")
                .and_then(Value::as_str)
                .is_some_and(|title| !js_trim(title).is_empty())
    });
    entries.sort_by(|left, right| {
        match right
            .row
            .get("atMs")
            .and_then(Value::as_f64)
            .partial_cmp(&left.row.get("atMs").and_then(Value::as_f64))
        {
            Some(order) => order,
            None => std::cmp::Ordering::Equal,
        }
    });
    json!({
        "rows": entries.into_iter().map(|entry| entry.row).collect::<Vec<Value>>(),
        "withheld": withheld,
    })
}

/// The rail's rows for one device and session (`sessionActivity`), from lines JSON, running JSON,
/// the two ids, the token-name map JSON and the page's write-burst bound.
#[wasm_bindgen]
pub fn session_activity_derive_json(
    lines_json: &str,
    running_json: &str,
    device_id: &str,
    session: &str,
    names_json: &str,
    write_burst_ms: f64,
) -> String {
    to_json_string(&session_activity_derive(
        &parse_json_or_null(lines_json),
        &parse_json_or_null(running_json),
        device_id,
        session,
        &parse_json_or_null(names_json),
        write_burst_ms,
    ))
}

// ── Update card (updateCard.ts) ────────────────────────────────────────────────────────────
//
// The card's decisions are here; the local calendar conversion is not. A moment row answers
// `{key, label, atMs}` and the shell spells its date, clock and exact instant with the JS `Date`
// it alone can read.

/// The numeric parts of a dotted version, or `None` when the text is not one (`parseVersion`).
fn parse_version_text(value: &str) -> Option<Vec<f64>> {
    let trimmed = js_trim(value);
    if trimmed.is_empty() {
        return None;
    }
    let mut numbers = Vec::new();
    for part in trimmed.split('.') {
        if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let number: f64 = part.parse().ok()?;
        // `Number.isSafeInteger`
        if !number.is_finite() || number.fract() != 0.0 || number.abs() > 9_007_199_254_740_991.0 {
            return None;
        }
        numbers.push(number);
    }
    Some(numbers)
}

fn parse_version_value(value: Option<&Value>) -> Option<Vec<f64>> {
    match value {
        Some(Value::String(text)) => parse_version_text(text),
        _ => None,
    }
}

/// `-1`, `0` or `1` for two parsed versions; missing trailing zeroes are equal.
fn compare_parsed(left: Option<Vec<f64>>, right: Option<Vec<f64>>) -> Option<i32> {
    let a = left?;
    let b = right?;
    let length = a.len().max(b.len());
    for index in 0..length {
        let left_part = a.get(index).copied().unwrap_or(0.0);
        let right_part = b.get(index).copied().unwrap_or(0.0);
        if left_part != right_part {
            return Some(if left_part < right_part { -1 } else { 1 });
        }
    }
    Some(0)
}

/// `versionEqual` over two optional texts.
fn version_equal_text(left: Option<&str>, right: Option<&str>) -> bool {
    compare_parsed(
        left.and_then(parse_version_text),
        right.and_then(parse_version_text),
    ) == Some(0)
}

/// A non-blank string, trimmed, or `None` (`trimmed`).
fn trimmed(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(text)) if !js_trim(text).is_empty() => Some(js_trim(text).to_string()),
        _ => None,
    }
}

/// The running version plus the card's one comparison with the release (`versionText`).
fn version_text(running: &str, release: Option<&Value>) -> String {
    let Some(target) = release else {
        return running.to_string();
    };
    if target.is_null() {
        return format!("{running} · release unknown");
    }
    let version = target.get("version");
    let relation = compare_parsed(parse_version_text(running), parse_version_value(version));
    let from_installer = target.get("from").and_then(Value::as_str) == Some("installer");
    let whose = if from_installer {
        "the release"
    } else {
        "the fleet's"
    };
    let current = if from_installer {
        "current (the release)"
    } else {
        "current (the newest build in the fleet)"
    };
    let named = js_value_string(version);
    match relation {
        Some(0) => format!("{running} · {current}"),
        Some(n) if n < 0 => format!("{running} · behind {whose} {named}"),
        Some(_) => format!("{running} · ahead of {whose} {named}"),
        // A value that is not a dotted version cannot be compared; name it rather than claim a side.
        None => format!("{running} · release {named}"),
    }
}

/// A row for a moment, left for the shell to spell in the operator's timezone (`momentRow`).
fn moment_row(key: &str, label: &str, at_ms: Option<&Value>) -> Value {
    if let Some(at) = at_ms
        .and_then(Value::as_f64)
        .filter(|at| at.is_finite() && *at > 0.0)
    {
        return json!({ "key": key, "label": label, "atMs": num_value(at) });
    }
    json!({ "key": key, "label": label, "text": "not recorded", "absent": true })
}

/// The check row, with the one qualification a missing record needs (`checkRow`).
fn check_row(check_at: Option<&Value>, result_at: Option<&Value>) -> Value {
    let row = moment_row("check", "Last check", check_at);
    if row.get("absent") != Some(&Value::Bool(true)) {
        return row;
    }
    if result_at
        .and_then(Value::as_f64)
        .is_some_and(|at| at.is_finite() && at > 0.0)
    {
        return json!({
            "key": "check",
            "label": "Last check",
            "text": "not recorded before this update",
            "absent": true,
        });
    }
    row
}

/// The device's outcome word, with `rolled_back` spelled the way the page reads it (`outcomeWord`).
fn outcome_word(outcome: Option<&Value>) -> String {
    match outcome {
        Some(Value::String(text)) if text == "rolled_back" => "rolled back".to_string(),
        other => js_value_string(other),
    }
}

/// The rows of the Machine tab's update card, in reading order (`updateRows`). `release` is
/// `None` for "not read yet" and `Some(Value::Null)` for a console that knows it has none.
fn update_rows(device: &Value, now_ms: f64, release: Option<&Value>) -> Vec<Value> {
    let update = device.get("update").filter(|item| !item.is_null());
    let last = update
        .and_then(|update| update.get("last_update"))
        .filter(|item| !item.is_null());
    let verdict = update
        .and_then(|update| update.get("verdict"))
        .filter(|item| !item.is_null());
    let detail = verdict
        .and_then(|verdict| verdict.get("detail"))
        .and_then(Value::as_str)
        .map(js_trim)
        .unwrap_or("");
    let running = trimmed(update.and_then(|update| update.get("current")));
    let target = trimmed(last.and_then(|last| last.get("to")));
    let outcome = last.and_then(|last| last.get("outcome"));
    let applied = if outcome.and_then(Value::as_str) == Some("applied") {
        target.clone()
    } else {
        None
    };
    let started_at_ms = process_start_value(device);
    let rolled_back = if outcome.and_then(Value::as_str) == Some("rolled_back") {
        trimmed(update.and_then(|update| update.get("rolled_back_to")))
    } else {
        None
    };
    let before_start = match (started_at_ms, last) {
        (Some(start), Some(last)) => last
            .get("at_ms")
            .and_then(Value::as_f64)
            .is_some_and(|at| at.is_finite() && at < start),
        _ => false,
    };
    let mut rows: Vec<Value> = Vec::new();

    if let Some(last) = last {
        let applied_row = match (&applied, &running) {
            (Some(applied), Some(running)) => version_equal_text(Some(applied), Some(running)),
            _ => false,
        };
        if applied_row {
            // The applied version is the one running: the answer leads, and nothing repeats it.
            rows.push(json!({
                "key": "applied",
                "label": "Applied",
                "text": version_text(running.as_deref().unwrap_or(""), release),
            }));
        } else {
            if let Some(running) = &running {
                let rollback_is_running = rolled_back
                    .as_ref()
                    .is_some_and(|back| version_equal_text(Some(running), Some(back)));
                if !rollback_is_running {
                    rows.push(json!({
                        "key": "running",
                        "label": "Running",
                        "text": version_text(running, release),
                    }));
                }
            }
            if let Some(target) = &target {
                rows.push(json!({ "key": "target", "label": "Last target", "text": target }));
            }
        }
        // An applied row that leads already says the outcome.
        if !(applied_row && outcome.and_then(Value::as_str) == Some("applied") && !before_start) {
            let mut text = outcome_word(outcome);
            if before_start {
                text.push_str(" · before this start");
            }
            rows.push(json!({ "key": "outcome", "label": "Last outcome", "text": text }));
        }
        if let Some(rolled_back) = &rolled_back {
            let rollback_is_running = running
                .as_ref()
                .is_some_and(|running| version_equal_text(Some(running), Some(rolled_back)));
            let text = if rollback_is_running {
                version_text(rolled_back, release)
            } else {
                rolled_back.clone()
            };
            rows.push(json!({ "key": "rolled_back_to", "label": "Rolled back to", "text": text }));
        }
        rows.push(moment_row("result", "Last result", last.get("at_ms")));
    } else if verdict.is_some() && !detail.is_empty() {
        // The verdict is the result when no swap answer was folded in.
        let verdict = verdict.expect("checked above");
        if let Some(running) = &running {
            rows.push(json!({
                "key": "running",
                "label": "Running",
                "text": version_text(running, release),
            }));
        }
        let mut context = Map::new();
        context.insert(
            "startedAtMs".to_string(),
            started_at_ms.map_or(Value::Null, num_value),
        );
        if let Some(version) = device.get("version") {
            context.insert("shownVersion".to_string(), version.clone());
        }
        context.insert("nowMs".to_string(), num_value(now_ms));
        let story = started_story_value(update.unwrap_or(&Value::Null), &Value::Object(context));
        let line = story
            .get("text")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| detail.to_string());
        rows.push(json!({
            "key": "verdict",
            "label": "Result",
            "text": format!("{} · {}", js_value_string(verdict.get("outcome")), line),
        }));
    } else {
        // A story with no record: the panel's rows still say what is absent.
        if let Some(running) = &running {
            rows.push(json!({
                "key": "running",
                "label": "Running",
                "text": version_text(running, release),
            }));
        }
        rows.push(json!({ "key": "target", "label": "Last target", "text": "not recorded", "absent": true }));
        rows.push(json!({ "key": "outcome", "label": "Last outcome", "text": "not recorded", "absent": true }));
        rows.push(json!({ "key": "result", "label": "Last result", "text": "not recorded", "absent": true }));
    }

    rows.push(check_row(
        update
            .and_then(|update| update.get("last_check"))
            .and_then(|check| check.get("at_ms")),
        last.and_then(|last| last.get("at_ms")),
    ));
    let channel = update_channel_value(device);
    rows.push(json!({
        "key": "channel",
        "label": "Channel",
        "text": channel.clone().unwrap_or_else(|| "not reported".to_string()),
        "absent": channel.is_none(),
    }));
    rows
}

/// The Machine tab's update card rows (`updateRows`), from the device JSON, the shell's clock,
/// the release JSON and whether the release was read at all (`undefined` vs `null`).
#[wasm_bindgen]
pub fn update_card_rows_json(
    device_json: &str,
    now_ms: f64,
    release_json: &str,
    release_read: bool,
) -> String {
    let release = if release_read {
        Some(parse_json_or_null(release_json))
    } else {
        None
    };
    to_json_string(&Value::Array(update_rows(
        &parse_json_or_null(device_json),
        now_ms,
        release.as_ref(),
    )))
}

// ── Versions (versions.ts) ─────────────────────────────────────────────────────────────────

/// Whether `left` is numerically older than `right` (`versionBelow`).
fn version_below_value(left: Option<&Value>, right: Option<&Value>) -> bool {
    compare_parsed(parse_version_value(left), parse_version_value(right)) == Some(-1)
}

/// Which side of the release a build is on (`versionRelation`).
fn version_relation_value(left: Option<&Value>, right: Option<&Value>) -> Value {
    match compare_parsed(parse_version_value(left), parse_version_value(right)) {
        Some(0) => json!("current"),
        Some(n) if n < 0 => json!("behind"),
        Some(_) => json!("ahead"),
        None => Value::Null,
    }
}

/// The newest build any machine reports, or `null` when none reported one (`fleetNewestVersion`).
fn fleet_newest_version(devices: &Value) -> Value {
    let mut newest: Option<Value> = None;
    for device in devices.as_array().map(Vec::as_slice).unwrap_or_default() {
        let version = device.get("version");
        if !js_truthy(version) {
            continue;
        }
        let replace = match &newest {
            None => true,
            Some(current) => version_below_value(Some(current), version),
        };
        if replace {
            newest = version.cloned();
        }
    }
    newest.unwrap_or(Value::Null)
}

/// The build machines are measured against: the newer of their own newest and the installer
/// (`releaseTarget`).
fn release_target(devices: &Value, installer: &Value) -> Value {
    let newest = fleet_newest_version(devices);
    // `installer?.available ? (installer.version ?? null) : null`
    let staged = if js_truthy(installer.get("available")) {
        installer.get("version").cloned().unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    if newest.is_null() {
        return if staged.is_null() {
            Value::Null
        } else {
            json!({ "version": staged, "from": "installer" })
        };
    }
    if staged.is_null() {
        return json!({ "version": newest, "from": "fleet" });
    }
    if version_below_value(Some(&newest), Some(&staged)) {
        json!({ "version": staged, "from": "installer" })
    } else {
        json!({ "version": newest, "from": "fleet" })
    }
}

/// `versionBelow` from two version JSON values (`null` for absent).
#[wasm_bindgen]
pub fn versions_below_json(left_json: &str, right_json: &str) -> bool {
    version_below_value(
        Some(&parse_json_or_null(left_json)),
        Some(&parse_json_or_null(right_json)),
    )
}

/// `versionRelation` from two version JSON values (`null` or the relation word).
#[wasm_bindgen]
pub fn versions_relation_json(left_json: &str, right_json: &str) -> String {
    to_json_string(&version_relation_value(
        Some(&parse_json_or_null(left_json)),
        Some(&parse_json_or_null(right_json)),
    ))
}

/// `versionEqual` from two version JSON values.
#[wasm_bindgen]
pub fn versions_equal_json(left_json: &str, right_json: &str) -> bool {
    compare_parsed(
        parse_version_value(Some(&parse_json_or_null(left_json))),
        parse_version_value(Some(&parse_json_or_null(right_json))),
    ) == Some(0)
}

/// `fleetNewestVersion` from the devices JSON (`null` when none reports a version).
#[wasm_bindgen]
pub fn versions_fleet_newest_json(devices_json: &str) -> String {
    to_json_string(&fleet_newest_version(&parse_json_or_null(devices_json)))
}

/// `releaseTarget` from the devices JSON and the installer JSON.
#[wasm_bindgen]
pub fn versions_release_target_json(devices_json: &str, installer_json: &str) -> String {
    to_json_string(&release_target(
        &parse_json_or_null(devices_json),
        &parse_json_or_null(installer_json),
    ))
}

// ── Machine rows (machineRows.ts) ──────────────────────────────────────────────────────────
//
// The shell resolves `Date.parse(row.ts)` and `Date.now()` (the platform's clock); these
// functions decide everything else: which summary rows are drawable, what they read like, and
// how the console's record and the machine's merge.

/// The doors that prove the console never proxied a call.
fn machine_device_door(door: &str) -> bool {
    matches!(door, "panel" | "mesh" | "loopback")
}

/// The key the live merge uses for a row with no trace (`fallbackKey`).
fn machine_fallback_key(line: &Value) -> String {
    format!(
        "{}-{}-{}",
        js_value_string(line.get("ts_ms")),
        js_or_empty(line.get("tool")),
        js_value_string(line.get("status")),
    )
}

/// A call row as the timeline draws it (`callRow`); `ts_ms` is the shell's parsed moment.
fn machine_call_row(row: &Value, device_id: &str, device_name: &str, ts_ms: f64) -> Value {
    let ok = matches!(row.get("ok"), Some(Value::Bool(true)));
    let ty = match str_field(row, "type") {
        Some(ty @ ("call.finished" | "call.denied")) => ty,
        _ => return Value::Null,
    };
    let Some(tool) = str_field(row, "tool").filter(|tool| !tool.is_empty()) else {
        return Value::Null;
    };
    // A door the console does not own, or no door at all: the row cannot prove the console never
    // had it, and drawing it would guess at the one fact it exists to state.
    let door = match row.get("door") {
        Some(Value::String(door)) => door.as_str(),
        _ => "",
    };
    if !machine_device_door(door) {
        return Value::Null;
    }
    let mut line = Map::new();
    line.insert("ts_ms".to_string(), num_value(ts_ms));
    line.insert("kind".to_string(), json!("mcp"));
    line.insert("status".to_string(), num_value(if ok { 200.0 } else { 424.0 }));
    line.insert("ok".to_string(), Value::Bool(ok));
    line.insert("device_id".to_string(), json!(device_id));
    line.insert("tool".to_string(), json!(tool));
    if let Some(trace) = str_field(row, "trace").filter(|trace| !trace.is_empty()) {
        line.insert("trace".to_string(), json!(trace));
    }
    if !door.is_empty() {
        line.insert("door".to_string(), json!(door));
    }
    if let Some(seq) = row.get("seq") {
        line.insert("machine_seq".to_string(), seq.clone());
    }
    // The same function the live rows use: one call reads one way whichever record drew it.
    line.insert(
        "sentence".to_string(),
        json!(live_call_sentence(
            device_name,
            ty,
            tool,
            str_field(row, "reason")
        )),
    );
    Value::Object(line)
}

/// The drawable rows of summary pairs (`machineRowLines`); each item is `{row, tsMs}` where
/// `tsMs` is the shell's `Date.parse` or `null` when it is not a moment.
fn machine_row_lines(pairs: &Value, device_id: &str, device_name: &str, now_ms: f64) -> Value {
    let mut lines = Vec::new();
    for pair in pairs.as_array().map(Vec::as_slice).unwrap_or_default() {
        let row = pair.get("row").unwrap_or(&Value::Null);
        // The machine's clock, or this page's when the row's time cannot be read.
        let ts_ms = pair
            .get("tsMs")
            .and_then(Value::as_f64)
            .filter(|ts| ts.is_finite())
            .unwrap_or(now_ms);
        let line = machine_call_row(row, device_id, device_name, ts_ms);
        if !line.is_null() {
            lines.push(line);
        }
    }
    Value::Array(lines)
}

/// The machine's window as rows (`machineCallRows`), where the answer's rows arrive as pairs.
fn machine_call_rows(
    answer: &Value,
    pairs: &Value,
    device_id: &str,
    device_name: &str,
    now_ms: f64,
) -> Value {
    if answer.is_null() || js_truthy(answer.get("unknown")) || !js_truthy(answer.get("journal")) {
        return json!([]);
    }
    machine_row_lines(pairs, device_id, device_name, now_ms)
}

/// The machine rows this window does not already hold (`machineContribution`). The console's row
/// always wins a duplicate: by `trace.call` when both have one, by the composite key otherwise.
fn machine_contribution(console_lines: &Value, machine_rows: &Value) -> Vec<Value> {
    let console_lines = console_lines.as_array().map(Vec::as_slice).unwrap_or_default();
    let machine_rows = machine_rows.as_array().map(Vec::as_slice).unwrap_or_default();
    if machine_rows.is_empty() {
        return Vec::new();
    }
    let mut traces: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut untraced_console_keys: std::collections::HashSet<String> =
        std::collections::HashSet::new();
    let mut every_console_key: std::collections::HashSet<String> = std::collections::HashSet::new();
    for line in console_lines {
        let traced = str_field(line, "kind") == Some("mcp")
            && str_field(line, "trace").is_some_and(|trace| !trace.is_empty());
        if traced {
            if let Some(trace) = str_field(line, "trace") {
                traces.insert(trace.to_string());
            }
        }
        let key = machine_fallback_key(line);
        if !traced {
            untraced_console_keys.insert(key.clone());
        }
        every_console_key.insert(key);
    }
    machine_rows
        .iter()
        .filter(|row| match str_field(row, "trace").filter(|trace| !trace.is_empty()) {
            None => !every_console_key.contains(&machine_fallback_key(row)),
            Some(trace) => {
                if traces.contains(trace) {
                    return false;
                }
                !untraced_console_keys.contains(&machine_fallback_key(row))
            }
        })
        .cloned()
        .collect()
}

/// The console's rows and the machine's, with the same call drawn once (`mergeMachineRows`).
fn merge_machine_rows(console_lines: &Value, machine_rows: &Value) -> Value {
    let console_rows: Vec<Value> = console_lines.as_array().cloned().unwrap_or_default();
    let machine_rows_arr: Vec<Value> = machine_rows.as_array().cloned().unwrap_or_default();
    if machine_rows_arr.is_empty() {
        return Value::Array(console_rows);
    }
    let contributed = machine_contribution(console_lines, machine_rows);
    if contributed.is_empty() {
        return Value::Array(console_rows);
    }
    let mut merged: Vec<Value> = console_rows.into_iter().chain(contributed).collect();
    // Stable, so rows that share a millisecond keep the order the console drew them in.
    merged.sort_by(|left, right| {
        match right
            .get("ts_ms")
            .and_then(Value::as_f64)
            .partial_cmp(&left.get("ts_ms").and_then(Value::as_f64))
        {
            Some(order) => order,
            None => std::cmp::Ordering::Equal,
        }
    });
    Value::Array(merged)
}

/// The footer's counts, from the read and how many of its rows the merge kept (`machineCounts`).
fn machine_counts(read: &Value, contributed: f64) -> Value {
    let answer = read.get("answer").unwrap_or(&Value::Null);
    let unknown = matches!(answer.get("unknown"), Some(Value::Bool(true)));
    let journal = str_field(read, "state") == Some("read")
        && !answer.is_null()
        && js_truthy(answer.get("journal"))
        && !js_truthy(answer.get("unknown"));
    let mut counts = Map::new();
    counts.insert("contributed".to_string(), num_value(contributed));
    if let Some(state) = read.get("state") {
        counts.insert("state".to_string(), state.clone());
    }
    counts.insert("unknown".to_string(), Value::Bool(unknown));
    counts.insert("journal".to_string(), Value::Bool(journal));
    if let Some(error) = read.get("error") {
        counts.insert("error".to_string(), error.clone());
    }
    for (key, field) in [
        ("more", "more"),
        ("paged", "paged"),
        ("readingOlder", "readingOlder"),
    ] {
        counts.insert(
            key.to_string(),
            Value::Bool(matches!(read.get(field), Some(Value::Bool(true)))),
        );
    }
    counts.insert(
        "olderError".to_string(),
        read.get("olderError").cloned().unwrap_or(Value::Null),
    );
    Value::Object(counts)
}

/// The line under the timeline, or `null` when there is nothing to say (`machineSentence`).
fn machine_sentence(counts: &Value) -> Value {
    if str_field(counts, "state") == Some("failed") {
        let reason = match counts.get("error") {
            Some(Value::String(error)) => error.clone(),
            Some(Value::Null) | None => "the console could not read it".to_string(),
            other => js_value_string(other),
        };
        let reason = reason.strip_suffix('.').unwrap_or(&reason);
        return json!(format!("The machine's own journal was not read: {reason}."));
    }
    if js_truthy(counts.get("unknown")) {
        return json!("The machine's own journal was not read: this machine does not offer it.");
    }
    let contributed_value = counts.get("contributed");
    let contributed = contributed_value.and_then(Value::as_f64).unwrap_or(f64::NAN);
    if contributed <= 0.0 {
        return Value::Null;
    }
    let verb = if contributed == 1.0 { "is" } else { "are" };
    json!(format!(
        "{} of these calls {verb} on the machine's record, not this console's.",
        js_value_string(contributed_value)
    ))
}

/// What the opened record says about a row only the machine holds (`machineRecordSentence`).
fn machine_record_sentence(row: &Value) -> Value {
    if !matches!(row.get("machine_seq"), Some(Value::Number(_))) || row.get("door").is_none() {
        return Value::Null;
    }
    let base = "This call is only in the machine's own journal; the console never proxied it.";
    match row.get("door") {
        Some(Value::String(door)) if !door.is_empty() => {
            json!(format!("{base} It arrived through the {door}."))
        }
        _ => json!(base),
    }
}

/// The machine's window as timeline rows (`machineCallRows`), from the answer JSON (its rows as
/// `{row, tsMs}` pairs), the two ids and the shell's clock.
#[wasm_bindgen]
pub fn machine_call_rows_json(
    answer_json: &str,
    pairs_json: &str,
    device_id: &str,
    device_name: &str,
    now_ms: f64,
) -> String {
    to_json_string(&machine_call_rows(
        &parse_json_or_null(answer_json),
        &parse_json_or_null(pairs_json),
        device_id,
        device_name,
        now_ms,
    ))
}

/// The drawable rows of summary pairs (`machineRowLines`), from the pairs JSON and the two ids.
#[wasm_bindgen]
pub fn machine_row_lines_json(
    pairs_json: &str,
    device_id: &str,
    device_name: &str,
    now_ms: f64,
) -> String {
    to_json_string(&machine_row_lines(
        &parse_json_or_null(pairs_json),
        device_id,
        device_name,
        now_ms,
    ))
}

/// The machine rows this window does not already hold (`machineContribution`).
#[wasm_bindgen]
pub fn machine_contribution_json(console_lines_json: &str, machine_rows_json: &str) -> String {
    to_json_string(&Value::Array(machine_contribution(
        &parse_json_or_null(console_lines_json),
        &parse_json_or_null(machine_rows_json),
    )))
}

/// The console's rows and the machine's, one newest-first list (`mergeMachineRows`).
#[wasm_bindgen]
pub fn machine_merge_rows_json(console_lines_json: &str, machine_rows_json: &str) -> String {
    to_json_string(&merge_machine_rows(
        &parse_json_or_null(console_lines_json),
        &parse_json_or_null(machine_rows_json),
    ))
}

/// The footer's counts (`machineCounts`), from the read JSON and the merged contribution count.
#[wasm_bindgen]
pub fn machine_counts_json(read_json: &str, contributed: f64) -> String {
    to_json_string(&machine_counts(&parse_json_or_null(read_json), contributed))
}

/// The line under the timeline (`machineSentence`), from the counts JSON.
#[wasm_bindgen]
pub fn machine_sentence_json(counts_json: &str) -> String {
    to_json_string(&machine_sentence(&parse_json_or_null(counts_json)))
}

/// What the opened record says about a machine-only row (`machineRecordSentence`).
#[wasm_bindgen]
pub fn machine_record_sentence_json(row_json: &str) -> String {
    to_json_string(&machine_record_sentence(&parse_json_or_null(row_json)))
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
    let result = body.get("result")?;
    let content = result.get("content")?;
    let first = match content {
        Value::Array(items) => items.first()?,
        Value::Object(map) => map.get("0")?,
        _ => return None,
    };
    match first.get("text") {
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
    let result_is_error = body.get("result")
        .and_then(|result| result.get("isError"))
        .map(js_truthy_value)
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
    if let Some(error) = body.get("error") {
        if js_truthy_value(error) {
            if let Value::String(code) = error {
                // Delivery needs the explicit pre-send proof as well: only the console's
                // own 503 + `delivery: "not_sent"` + a pre-send code proves not-sent.
                let proven_not_sent = status == 503.0
                    && matches!(body.get("delivery"), Some(Value::String(d)) if d == "not_sent")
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
            let code = match error.get("code") {
                Some(Value::Number(n)) => Some(Value::Number(n.clone())),
                _ => None,
            };
            let message = match error.get("message") {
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
    let code = match body.get("error") {
        Some(Value::Null) | None => Value::String(status_text.to_string()),
        Some(value) => value.clone(),
    };
    let message = match body.get("message") {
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
    let has_counts = matches!(day.get("client_calls"), Some(Value::Number(_)));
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
            if let Some(error) = value.get("error") {
                if !error.is_null() {
                    code = error.clone();
                }
            }
            if let Some(m) = value.get("message") {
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

// ── Principal gating (the pure decisions of principal.ts) ────────────────────────────────────
//
// The shell keeps the holder key, the assertion and its hash in module memory and performs every
// side effect (WebCrypto generation/signing/hashing, randomness, the state writes). Which
// refusal a state deserves, whether the held assertion is stale, and whether an accepted one
// may be kept are decided here. Typed edges are the contract: an `Option<f64>` treats a JSON
// `null` like an absent value, where the old untyped `!== undefined` read would have coerced it.

/// Whether the held assertion is close enough to expiry to be re-minted first:
/// only an absent expiry is never stale (`expires !== undefined && now >= expires - skew`).
#[wasm_bindgen]
pub fn principal_assertion_stale(expires_at_ms: Option<f64>, now: f64, skew_ms: f64) -> bool {
    matches!(expires_at_ms, Some(expires) if now >= expires - skew_ms)
}

/// The acceptance chain for a freshly minted assertion: the page must have a ready holder,
/// the assertion must name it, and it must not already be expired.
#[wasm_bindgen]
pub fn principal_accept_assertion_json(
    holder_ready: bool,
    holder_public_hex: &str,
    envelope_holder: Option<String>,
    expires_at_ms: Option<f64>,
    now: f64,
) -> String {
    let refusal = |code: &str, reason: &str| {
        to_json_string(&json!({ "kind": "refused", "code": code, "reason": reason }))
    };
    if !holder_ready {
        return refusal(
            "holder_mismatch",
            "the page has no holder key to match the assertion against",
        );
    }
    // `envelope.assertion?.holder !== key.publicHex`: a missing holder is a mismatch, and a
    // non-string one never equals a string.
    if envelope_holder.as_deref() != Some(holder_public_hex) {
        return refusal("holder_mismatch", "the assertion names a different holder key");
    }
    if matches!(expires_at_ms, Some(expires) if now >= expires) {
        return refusal(
            "assertion_expired",
            "the console answered with an assertion that has expired",
        );
    }
    to_json_string(&json!({ "kind": "ok" }))
}

/// The per-request credential gate: what the holder/assertion state allows right now.
/// `holder_refused` and `none` are returned to the caller as its own typed states; a
/// `refused` answer carries the code and sentence, and `clear` says the expired assertion
/// must be dropped.
#[wasm_bindgen]
pub fn principal_credential_gate_json(
    holder_kind: &str,
    assertion_present: bool,
    expires_at_ms: Option<f64>,
    now: f64,
) -> String {
    match holder_kind {
        "refused" => return to_json_string(&json!({ "kind": "holder_refused" })),
        "absent" => return to_json_string(&json!({ "kind": "none" })),
        _ => {}
    }
    if !assertion_present {
        return to_json_string(&json!({
            "kind": "refused",
            "code": "no_assertion",
            "reason": "the page has a holder key but no assertion to present",
            "clear": false,
        }));
    }
    if matches!(expires_at_ms, Some(expires) if now >= expires) {
        return to_json_string(&json!({
            "kind": "refused",
            "code": "assertion_expired",
            "reason": "the assertion expired; the page must ask for another",
            "clear": true,
        }));
    }
    to_json_string(&json!({ "kind": "proceed" }))
}

// ── API route queries (the pure half of api.ts's URL building) ──────────────────────────────
//
// Every route path is a template of literal segments and `encodeURIComponent`d values, with the
// numbers either spelled as they are (`limit`) or truncated first (`from`/`to`). These two
// functions decide the encoding and the joins; the shell keeps the route literals and `fetch`.
// JS's `encodeURIComponent` throws `URIError` on a lone surrogate; a JS string crosses into Rust
// as UTF-8 (wasm-bindgen's TextEncoder replaces a lone surrogate with U+FFFD), so that throw has
// no mirror here and the round-trip is documented as a typed edge instead.

/// JS `encodeURIComponent`: everything except `A-Z a-z 0-9 - _ . ! ~ * ' ( )` is the UTF-8 byte
/// percent-encoded with uppercase hex.
#[wasm_bindgen]
pub fn api_encode_component(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// One route's query string: `""` when nothing is left, else `?key=value&…`. Entries are
/// `[key, value]` pairs: a `null` value is an omitted optional argument, a string is
/// `encodeURIComponent`d, a number is `Math.trunc`ed and spelled as JS `String(number)` (the
/// range bounds), and an array of strings is each encoded and joined with a literal comma (the
/// traces). Keys are the literal route names. A caller that wants a number untruncated
/// (`limit`, `before`) spells it first and passes the string.
#[wasm_bindgen]
pub fn api_query_json(entries_json: &str) -> String {
    let entries: Value = serde_json::from_str(entries_json).unwrap_or(Value::Null);
    let Value::Array(entries) = entries else {
        return String::new();
    };
    let mut parts: Vec<String> = Vec::new();
    for entry in entries {
        let Value::Array(pair) = entry else { continue };
        let Some(key) = pair.first().and_then(Value::as_str) else {
            continue;
        };
        let Some(value) = pair.get(1) else { continue };
        let spelled = match value {
            Value::Null => continue,
            Value::String(text) => api_encode_component(text),
            Value::Number(number) => {
                js_number_string(number.as_f64().unwrap_or(f64::NAN).trunc())
            }
            Value::Array(items) => items
                .iter()
                .map(|item| api_encode_component(item.as_str().unwrap_or("")))
                .collect::<Vec<_>>()
                .join(","),
            _ => continue,
        };
        parts.push(format!("{key}={spelled}"));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!("?{}", parts.join("&"))
    }
}

// ── The runs vocabulary (the pure decisions of runFormat.ts) ────────────────────────────────
//
// The exec form and the history page are two readers of the same three tools, so the answer
// parsing, the fixed sentences and the chip colours live once here. What stays in TypeScript is
// the fetch, the `runs.*` tool names and the React that draws the strings.

const RUN_STATES: [&str; 6] = [
    "accepted",
    "running",
    "succeeded",
    "failed",
    "unknown",
    "no_such_run",
];

fn run_state_sentence_of(state: &str) -> &'static str {
    match state {
        "accepted" => "The machine accepted this run; the result is not recorded yet",
        "running" => "The run is still running",
        "succeeded" => "The run completed with exit 0",
        "failed" => "The run failed with a non-zero exit",
        "no_such_run" => "No run has that id",
        _ => "The result is not confirmed",
    }
}

fn run_state_chip_of(state: &str) -> &'static str {
    match state {
        "succeeded" => "chip chip-ok",
        "failed" => "chip chip-bad",
        _ => "chip chip-warn",
    }
}

/// JS `Number.isSafeInteger`: an integer whose magnitude a double holds exactly.
fn is_safe_integer(value: f64) -> bool {
    value.is_finite() && value.fract() == 0.0 && value.abs() <= 9_007_199_254_740_991.0
}

/// Read one device answer into the closed vocabulary. Strict: a shape that cannot be fully
/// confirmed becomes `unknown`, never `succeeded`. `None` is JS `undefined` (not an object).
#[wasm_bindgen]
pub fn run_state_of_json(value_json: Option<String>) -> String {
    let Some(text) = value_json else {
        return "unknown".to_string();
    };
    let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let Value::Object(map) = &value else {
        return "unknown".to_string();
    };
    if matches!(map.get("code"), Some(Value::String(code)) if code == "no_such_run") {
        return "no_such_run".to_string();
    }
    match map.get("id") {
        Some(Value::String(id)) if !id.is_empty() => {}
        _ => return "unknown".to_string(),
    }
    let Some(Value::String(state)) = map.get("state") else {
        return "unknown".to_string();
    };
    if !RUN_STATES.contains(&state.as_str()) {
        return "unknown".to_string();
    }
    if state == "accepted" {
        return if matches!(map.get("accepted"), Some(Value::Bool(true))) {
            "accepted".to_string()
        } else {
            "unknown".to_string()
        };
    }
    if state == "no_such_run" {
        return "no_such_run".to_string();
    }
    // A missing `exit_code` is not `null`: the old strict `!== null` read it as an unusable field.
    let exit = map.get("exit_code");
    match exit {
        Some(Value::Null) => {}
        Some(Value::Number(number)) if number.as_f64().is_some_and(is_safe_integer) => {}
        _ => return "unknown".to_string(),
    }
    // A result state with no observed exit would let the fixed copy claim an exit nobody saw.
    if matches!(state.as_str(), "succeeded" | "failed") && matches!(exit, Some(Value::Null)) {
        return "unknown".to_string();
    }
    if !matches!(map.get("output"), Some(Value::String(_))) {
        return "unknown".to_string();
    }
    // Byte offsets are u64 JSON integers; a negative cursor is not a resumable page.
    match map.get("cursor") {
        Some(Value::Number(number))
            if number
                .as_f64()
                .is_some_and(|value| is_safe_integer(value) && value >= 0.0) => {}
        _ => return "unknown".to_string(),
    }
    // Absent is not `null` here either: only an explicit null or a safe integer passes.
    match map.get("next_cursor") {
        Some(Value::Null) => {}
        Some(Value::Number(number)) if number.as_f64().is_some_and(is_safe_integer) => {}
        _ => return "unknown".to_string(),
    }
    for key in ["truncated", "pruned", "history_recorded"] {
        if !matches!(map.get(key), Some(Value::Bool(_))) {
            return "unknown".to_string();
        }
    }
    state.clone()
}

/// Only an observed result, or the device saying the id does not exist, ends the search.
#[wasm_bindgen]
pub fn run_is_terminal(state: &str) -> bool {
    matches!(state, "succeeded" | "failed" | "no_such_run")
}

/// Fixed copy: no command, argument, path, secret, output body or invented exit code.
#[wasm_bindgen]
pub fn run_state_sentence(state: &str) -> String {
    run_state_sentence_of(state).to_string()
}

/// The matching chip: only an observed exit may claim `chip-ok`.
#[wasm_bindgen]
pub fn run_state_chip(state: &str) -> String {
    run_state_chip_of(state).to_string()
}

/// A row's command, shortened for the table: whitespace runs collapse to one space, the line is
/// trimmed, and past 110 UTF-16 units it is cut at 109 with an ellipsis.
#[wasm_bindgen]
pub fn run_short_command(line: &str) -> String {
    let mut one = String::with_capacity(line.len());
    let mut pending_space = false;
    for c in line.chars() {
        if is_js_whitespace(c) {
            pending_space = true;
        } else {
            if pending_space && !one.is_empty() {
                one.push(' ');
            }
            pending_space = false;
            one.push(c);
        }
    }
    let units: Vec<u16> = one.encode_utf16().collect();
    if units.len() <= 110 {
        one
    } else {
        // A cut that splits a surrogate pair loses a half the JS string would keep; the page
        // cannot draw it either way, and Rust cannot hold a lone surrogate (see `short_id`).
        let mut out = String::from_utf16_lossy(&units[..109]);
        out.push('…');
        out
    }
}

/// A history row's command line: the shell line as it was, or the argv array with each word
/// quoted only where it would otherwise split (`/[\s"']/`).
#[wasm_bindgen]
pub fn run_command_line_json(row_json: &str) -> String {
    let row: Value = serde_json::from_str(row_json).unwrap_or(Value::Null);
    let Some(Value::String(command)) = row.get("command") else {
        return String::new();
    };
    let Some(Value::Array(args)) = row.get("args") else {
        // Typed edge: the row type says `args: string[]`; the old code threw on anything else.
        return command.clone();
    };
    if args.is_empty() {
        return command.clone();
    }
    let mut parts = vec![command.clone()];
    for arg in args {
        let text = js_value_string(Some(arg));
        let needs_quotes = text
            .chars()
            .any(|c| is_js_whitespace(c) || c == '"' || c == '\'');
        parts.push(if needs_quotes {
            serde_json::to_string(&text).unwrap_or_else(|_| text.clone())
        } else {
            text
        });
    }
    parts.join(" ")
}

/// The exit as one phrase: a timeout is named, a signal leaves no exit status.
#[wasm_bindgen]
pub fn run_exit_sentence_json(run_json: &str) -> String {
    let run: Value = serde_json::from_str(run_json).unwrap_or(Value::Null);
    if js_truthy(run.get("timed_out")) {
        return "timed out".to_string();
    }
    match run.get("exit_code") {
        Some(Value::Null) => "no exit status".to_string(),
        exit => format!("exit {}", js_value_string(exit)),
    }
}

/// The chip that colours the same phrase: 0 is success, any other exit is a failure, and a run
/// with no exit status is neither.
#[wasm_bindgen]
pub fn run_exit_chip_json(run_json: &str) -> String {
    let run: Value = serde_json::from_str(run_json).unwrap_or(Value::Null);
    if js_truthy(run.get("timed_out")) || matches!(run.get("exit_code"), Some(Value::Null)) {
        return "chip chip-warn".to_string();
    }
    let exit = run.get("exit_code").and_then(Value::as_f64);
    if exit == Some(0.0) {
        "chip chip-ok".to_string()
    } else {
        "chip chip-bad".to_string()
    }
}

/// JS `Number.prototype.toFixed(fraction_digits)` for a finite `value` in `[0, 1e21)`.
///
/// The spec picks the integer `n` closest to `value * 10^f`, ties to the larger `n`; Rust's
/// `{:.f}` rounds ties to even, which disagrees at exactly-representable halves like 1.125. The
/// exact double is `mantissa * 2^exponent`, so the scaling is integer arithmetic on that.
fn js_to_fixed(value: f64, fraction_digits: usize) -> String {
    debug_assert!(value.is_finite() && (0.0..1e21).contains(&value));
    let bits = value.to_bits();
    let raw_exponent = ((bits >> 52) & 0x7ff) as i32;
    let fraction = bits & ((1u64 << 52) - 1);
    let (mantissa, exponent) = if raw_exponent == 0 {
        (fraction, -1074)
    } else {
        (fraction | (1u64 << 52), raw_exponent - 1023 - 52)
    };
    let numerator = mantissa as u128 * 10u128.pow(fraction_digits as u32);
    let rounded: u128 = if exponent >= 0 {
        numerator << exponent as u32
    } else {
        let shift = (-exponent) as u32;
        if shift >= 128 {
            // The value is below half of one unit in the last place; nothing rounds up.
            0
        } else {
            let denominator = 1u128 << shift;
            let quotient = numerator >> shift;
            let remainder = numerator & (denominator - 1);
            if remainder >= denominator / 2 {
                quotient + 1
            } else {
                quotient
            }
        }
    };
    let digits = rounded.to_string();
    if fraction_digits == 0 {
        return digits;
    }
    let padded = if digits.len() <= fraction_digits {
        format!("{}{}", "0".repeat(fraction_digits - digits.len() + 1), digits)
    } else {
        digits
    };
    let split = padded.len() - fraction_digits;
    format!("{}.{}", &padded[..split], &padded[split..])
}

/// "42 ms", "1.5 s", "2m 03s" — a duration, read at a glance next to a byte count.
#[wasm_bindgen]
pub fn run_spell_duration(ms: f64) -> String {
    if ms < 1000.0 {
        return format!("{} ms", js_number_string(ms));
    }
    if ms < 60_000.0 {
        // `.replace(/\.?0+$/, "")`: the fixed form always has a dot here, so strip zeros then it.
        let fixed = js_to_fixed(ms / 1000.0, 2);
        let mut trimmed = fixed.as_str();
        while let Some(stripped) = trimmed.strip_suffix('0') {
            trimmed = stripped;
        }
        let trimmed = trimmed.strip_suffix('.').unwrap_or(trimmed);
        return format!("{trimmed} s");
    }
    let seconds = (ms / 1000.0).floor();
    let minutes = (seconds / 60.0).floor();
    format!(
        "{}m {}s",
        js_number_string(minutes),
        js_pad_start(seconds % 60.0, 2)
    )
}

/// "0 B", "812 B", "4.2 KiB", "1.0 MiB" — binary units, the console's one size vocabulary.
#[wasm_bindgen]
pub fn run_bytes(count: f64) -> String {
    if count < 1024.0 {
        return format!("{} B", js_number_string(count));
    }
    if count < 1024.0 * 1024.0 {
        return format!("{} KiB", js_to_fixed(count / 1024.0, 1));
    }
    format!("{} MiB", js_to_fixed(count / (1024.0 * 1024.0), 1))
}

// ── Epoch facts (the pure decisions of epochFacts.ts) ───────────────────────────────────────
//
// Every reader answers "nothing" for an absent member an older console may not send, never a
// zero or an invented moment. The words for an age are the format family's own.

/// A JSON member only when it is a number (JS `typeof value === "number"`).
fn json_number_field(value: &Value, key: &str) -> Option<f64> {
    match value.get(key) {
        Some(Value::Number(number)) => number.as_f64(),
        _ => None,
    }
}

/// A whole, non-negative epoch, or nothing: a fraction, a negative or a NaN is not an epoch.
fn epoch_number_value(epoch: Option<f64>) -> Option<f64> {
    match epoch {
        Some(value) if value.is_finite() && value.fract() == 0.0 && value >= 0.0 => Some(value),
        _ => None,
    }
}

/// A bound that can be compared against: only a positive finite number is one.
fn usable_bound(ms: Option<f64>) -> Option<f64> {
    match ms {
        Some(value) if value.is_finite() && value > 0.0 => Some(value),
        _ => None,
    }
}

fn confirmed_text_value(at_ms: Option<f64>, now_ms: f64, bound_ms: Option<f64>) -> Option<String> {
    let at = at_ms.filter(|value| value.is_finite())?;
    let age = (now_ms - at).max(0.0);
    if let Some(bound) = usable_bound(bound_ms) {
        if age > bound {
            return Some(format!("more than {} ago", span_text_value(bound)));
        }
    }
    Some(seen_ago_value(at, now_ms))
}

/// A whole, non-negative epoch, or null.
#[wasm_bindgen]
pub fn epoch_number(epoch: Option<f64>) -> Option<f64> {
    epoch_number_value(epoch)
}

/// A positive duration in the page's one age spelling, or null (zero and negative draw nothing).
#[wasm_bindgen]
pub fn epoch_duration_text(ms: Option<f64>) -> Option<String> {
    match ms {
        Some(value) if value.is_finite() && value > 0.0 => Some(span_text_value(value)),
        _ => None,
    }
}

/// How long ago an epoch was confirmed, bounded by the credential's life when one is given.
#[wasm_bindgen]
pub fn epoch_confirmed_text(
    at_ms: Option<f64>,
    now_ms: f64,
    bound_ms: Option<f64>,
) -> Option<String> {
    confirmed_text_value(at_ms, now_ms, bound_ms)
}

/// `#12 · confirmed 8s ago`, `#12`, or null when the machine never reported an epoch.
#[wasm_bindgen]
pub fn epoch_line(view_json: &str, now_ms: f64, bound_ms: Option<f64>) -> Option<String> {
    let view: Value = serde_json::from_str(view_json).unwrap_or(Value::Null);
    let epoch = epoch_number_value(json_number_field(&view, "epoch"))?;
    let confirmed = confirmed_text_value(
        json_number_field(&view, "epoch_confirmed_at_ms"),
        now_ms,
        bound_ms,
    );
    Some(match confirmed {
        None => format!("#{}", js_number_string(epoch)),
        Some(text) => format!("#{} · confirmed {}", js_number_string(epoch), text),
    })
}

/// Whether the console still owes this machine an epoch fact: only `true` is owed.
#[wasm_bindgen]
pub fn epoch_control_pending_json(view_json: &str) -> bool {
    let view: Value = serde_json::from_str(view_json).unwrap_or(Value::Null);
    matches!(view.get("control_pending"), Some(Value::Bool(true)))
}

/// A count worth stating, or nothing: zero is "nothing owed", and an absent field is not a zero.
fn positive_count(value: Option<f64>) -> Option<f64> {
    match value {
        Some(number) if number.fract() == 0.0 && number > 0.0 => Some(number),
        _ => None,
    }
}

/// The aggregate control counts as one sentence each; zero and absent draw nothing, and a stuck
/// count wins over a pending one because stuck is a subset of it.
#[wasm_bindgen]
pub fn epoch_aggregate_control_json(counts_json: Option<String>) -> String {
    let Some(text) = counts_json else {
        return "[]".to_string();
    };
    let counts: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if counts.is_null() {
        return "[]".to_string();
    }
    if let Some(stuck) = positive_count(json_number_field(&counts, "control_stuck")) {
        let noun = if stuck == 1.0 { "fact" } else { "facts" };
        return to_json_string(&json!([format!(
            "{} epoch {} stuck past the delivery gate",
            js_number_string(stuck),
            noun
        )]));
    }
    if let Some(pending) = positive_count(json_number_field(&counts, "control_pending")) {
        let noun = if pending == 1.0 { "fact" } else { "facts" };
        return to_json_string(&json!([format!(
            "{} epoch {} still being delivered",
            js_number_string(pending),
            noun
        )]));
    }
    "[]".to_string()
}

// ── Frame parsing (the pure half of frame.ts) ───────────────────────────────────────────────
//
// The `/ops/frames` envelope is the wire's own JSON shape: these functions only recognise it
// and copy the fields the viewport reads, never inventing one. The socket, the object URL and
// the DOM stay in the TypeScript shell.

/// JS `value !== null && typeof value === "object" && !Array.isArray(value)`.
fn frame_record(value: &Value) -> Option<&Map<String, Value>> {
    match value {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

fn parse_raw(raw_json: &str) -> Value {
    serde_json::from_str(raw_json).unwrap_or(Value::Null)
}

/// The envelope as the stream reads it, or nothing when the message is not an object at all.
#[wasm_bindgen]
pub fn frame_parse_envelope_json(raw_json: &str) -> Option<String> {
    let raw = parse_raw(raw_json);
    frame_record(&raw).map(|_| to_json_string(&raw))
}

/// A target list: a redacted viewer's entries keep their id and gain no fabricated title or url.
#[wasm_bindgen]
pub fn frame_parse_targets_json(raw_json: &str) -> Option<String> {
    let raw = parse_raw(raw_json);
    let envelope = frame_record(&raw)?;
    let inner = envelope
        .get("targets")
        .and_then(frame_record)
        .unwrap_or(envelope);
    if let Some(Value::String(error)) = inner.get("error") {
        if !error.is_empty() {
            return Some(to_json_string(&json!({ "available": [], "error": error })));
        }
    }
    let rows: &[Value] = match inner.get("available") {
        Some(Value::Array(rows)) => rows,
        _ => &[],
    };
    let mut available: Vec<Value> = Vec::new();
    for row in rows {
        let Some(entry) = frame_record(row) else {
            continue;
        };
        let Some(Value::String(id)) = entry.get("id") else {
            continue;
        };
        if id.is_empty() {
            continue;
        }
        let mut target = Map::new();
        target.insert("id".to_string(), Value::String(id.clone()));
        if let Some(Value::String(title)) = entry.get("title") {
            target.insert("title".to_string(), Value::String(title.clone()));
        }
        if let Some(Value::String(url)) = entry.get("url") {
            target.insert("url".to_string(), Value::String(url.clone()));
        }
        available.push(Value::Object(target));
    }
    let current = match inner.get("current") {
        Some(Value::String(current)) if !current.is_empty() => Some(current.clone()),
        _ => None,
    };
    Some(match current {
        None => to_json_string(&json!({ "available": available })),
        Some(current) => to_json_string(&json!({ "available": available, "current": current })),
    })
}

/// `{"error":"capability_refused","required":"ops:takeover"}` -> a typed refusal, or nothing.
#[wasm_bindgen]
pub fn frame_parse_error_json(raw_json: &str) -> Option<String> {
    let raw = parse_raw(raw_json);
    let envelope = frame_record(&raw)?;
    let Some(Value::String(code)) = envelope.get("error") else {
        return None;
    };
    if code.is_empty() {
        return None;
    }
    let mut error = Map::new();
    error.insert("code".to_string(), Value::String(code.clone()));
    if let Some(Value::String(required)) = envelope.get("required") {
        error.insert("required".to_string(), Value::String(required.clone()));
    }
    Some(to_json_string(&Value::Object(error)))
}

/// `{"control":"target","applied":true,...}` -> a typed control ack, or nothing.
#[wasm_bindgen]
pub fn frame_parse_control_json(raw_json: &str) -> Option<String> {
    let raw = parse_raw(raw_json);
    let envelope = frame_record(&raw)?;
    if !matches!(envelope.get("control"), Some(Value::String(control)) if control == "target") {
        return None;
    }
    let mut control = Map::new();
    control.insert(
        "applied".to_string(),
        Value::Bool(matches!(envelope.get("applied"), Some(Value::Bool(true)))),
    );
    if let Some(Value::String(target)) = envelope.get("target") {
        control.insert("target".to_string(), Value::String(target.clone()));
    }
    if let Some(Value::Number(gen)) = envelope.get("gen") {
        control.insert("gen".to_string(), Value::Number(gen.clone()));
    }
    if let Some(Value::String(reason)) = envelope.get("reason") {
        control.insert("reason".to_string(), Value::String(reason.clone()));
    }
    Some(to_json_string(&Value::Object(control)))
}

// ── Tool catalogue decisions (the pure decisions of capabilities.ts) ────────────────────────
//
// Grouping and the group's metadata are decided here. The ORDER of groups and of their tools is
// `localeCompare`'s, which is ICU collation - a platform service that stays at the TypeScript
// seam: the caller sorts first and again after grouping, and these functions keep the order they
// were given. The filter's `toLowerCase` is Unicode's default case mapping (see its note).

/// `tool.capability || tool.name.split(".")[0] || "other"`.
fn capability_group_name(capability: &str, tool_name: &str) -> String {
    if !capability.is_empty() {
        return capability.to_string();
    }
    match tool_name.split('.').next() {
        Some(prefix) if !prefix.is_empty() => prefix.to_string(),
        _ => "other".to_string(),
    }
}

/// The one-sentence job of a built-in group, when it has one.
fn capability_job(name: &str) -> Option<&'static str> {
    match name {
        "terminal" => Some("Run commands in a real shell."),
        "files" => Some("Read, write and create files."),
        "screen" => Some("See and capture the machine's screen."),
        "browser" => Some("Drive a browser page."),
        "runs" => Some("Run a command and keep its result."),
        "host" => Some("Read the machine's facts and restart the app."),
        "plugins" => Some("Install and supervise plugin tools."),
        "state" => Some("Read and set state the AI can resume."),
        "memory" => Some("Remember facts across calls."),
        "monitor" => Some("Watch a port or path for a change."),
        "system" => Some("List and end processes, test a port."),
        _ => None,
    }
}

/// `JOBS[name] ?? (plugin ? `Tools from the ${plugin} plugin.` : `Tools in ${name}.`)`.
/// An empty plugin name is falsy in JS, so it takes the plain fallback.
fn capability_description(name: &str, plugin: Option<&str>) -> String {
    if let Some(job) = capability_job(name) {
        return job.to_string();
    }
    match plugin {
        Some(plugin) if !plugin.is_empty() => format!("Tools from the {plugin} plugin."),
        _ => format!("Tools in {name}."),
    }
}

/// The groups of an already-sorted tool list, in first-seen order, with each group's metadata,
/// its members in the given order and its destructive count.
#[wasm_bindgen]
pub fn capability_groups_json(sorted_tools_json: &str) -> String {
    let tools: Value = serde_json::from_str(sorted_tools_json).unwrap_or(Value::Null);
    let Value::Array(tools) = tools else {
        return "[]".to_string();
    };
    let mut groups: Vec<(String, Vec<Value>)> = Vec::new();
    for tool in tools {
        let capability = tool.get("capability").and_then(Value::as_str).unwrap_or("");
        let name = tool.get("name").and_then(Value::as_str).unwrap_or("");
        let group = capability_group_name(capability, name);
        match groups.iter_mut().find(|(existing, _)| existing == &group) {
            Some((_, members)) => members.push(tool),
            None => groups.push((group, vec![tool])),
        }
    }
    let mut out: Vec<Value> = Vec::new();
    for (name, members) in groups {
        // `sorted[0]?.source ?? "builtin"`: the first member's source, never a later one's.
        let source = members
            .first()
            .and_then(|tool| tool.get("source"))
            .and_then(Value::as_str)
            .unwrap_or("builtin")
            .to_string();
        let plugin = source.strip_prefix("plugin:").map(str::to_string);
        let description = capability_description(&name, plugin.as_deref());
        let destructive = members
            .iter()
            .filter(|tool| js_truthy(tool.get("destructive")))
            .count();
        out.push(json!({
            "name": name,
            "source": source,
            "plugin": plugin,
            "description": description,
            "tools": members,
            "destructive": destructive,
        }));
    }
    to_json_string(&Value::Array(out))
}

/// The tools whose name, description or capability contains the query, case-insensitively.
///
/// `query.trim().toLowerCase()` and the per-tool `toLowerCase` are Unicode's default case
/// mapping; Rust and V8 each implement it for the Unicode version they ship, so a character
/// whose mapping changed between versions is the one boundary this mirror cannot close.
#[wasm_bindgen]
pub fn capability_filter_tools_json(tools_json: &str, query: &str) -> String {
    let tools: Value = serde_json::from_str(tools_json).unwrap_or(Value::Null);
    let Value::Array(tools) = tools else {
        return "[]".to_string();
    };
    let needle = js_trim(query).to_lowercase();
    if needle.is_empty() {
        return to_json_string(&Value::Array(tools));
    }
    let kept: Vec<Value> = tools
        .into_iter()
        .filter(|tool| {
            // `${tool.name} ${tool.description} ${tool.capability}` - template coercion, so a
            // missing member is the word "undefined", exactly as the old code spelled it.
            let field = |key: &str| js_value_string(tool.get(key));
            format!(
                "{} {} {}",
                field("name"),
                field("description"),
                field("capability")
            )
            .to_lowercase()
            .contains(&needle)
        })
        .collect();
    to_json_string(&Value::Array(kept))
}

// ── Token scope decisions (the pure decisions of tokenScopes.ts) ─────────────────────────────
//
// Which endpoint a token opens, the Scope cell's words and the registry merge are decided here.
// Two spellings stay at the TypeScript seam, by the tool-catalogue precedent: `shortId` (the
// format family's twelve-unit cut, already wasm-backed as `short_id`) is spelled by the caller
// and handed over as a per-id map, and the merge's `localeCompare` tie-break is ICU collation —
// Rust stable-sorts by the numeric primary key (`created_at_ms` descending, insertion order
// kept inside a tie) and the seam stable-re-sorts with the full old comparator, so the final
// order is the old order byte for byte, collate-equal distinct ids included.

/// The door a record opens: the written `kind` first, then the scope shape, else `unknown` —
/// a door the page cannot prove is never printed as the other one.
fn token_scope_kind(entry: &Value) -> &'static str {
    match entry.get("kind").and_then(Value::as_str) {
        Some("device") => "device",
        Some("fleet") => "fleet",
        _ => {
            let scoped = entry
                .get("device_ids")
                .and_then(Value::as_array)
                .map(|ids| ids.len())
                .unwrap_or(0);
            if scoped > 0 {
                "fleet"
            } else if entry
                .get("device_id")
                .and_then(Value::as_str)
                .is_some_and(|id| !id.is_empty())
            {
                "device"
            } else {
                "unknown"
            }
        }
    }
}

/// The first machine with this id, by its non-empty name: an empty name is no name in JS.
fn token_machine_name<'a>(machines: &'a [Value], id: &str) -> Option<&'a str> {
    machines
        .iter()
        .find(|machine| machine.get("id").and_then(Value::as_str) == Some(id))
        .and_then(|machine| machine.get("name").and_then(Value::as_str))
        .filter(|name| !name.is_empty())
}

/// The seam-spelled short id for an id it was given; the id itself when it was not (the seam
/// spells every id of the record, so the fallback only guards a caller that did not).
fn token_short_name<'a>(short_names: &'a Map<String, Value>, id: &'a str) -> &'a str {
    short_names
        .get(id)
        .and_then(Value::as_str)
        .unwrap_or(id)
}

/// Which endpoint a token belongs to, as `device`, `fleet` or `unknown`.
#[wasm_bindgen]
pub fn token_scope_json(entry_json: &str) -> String {
    let entry: Value = serde_json::from_str(entry_json).unwrap_or(Value::Null);
    token_scope_kind(&entry).to_string()
}

/// The Scope cell's words: the door, the reach, and the title that keeps each label honest.
///
/// `short_names_json` is the caller's `shortId` spelling per device id (see the seam note
/// above); `current_device_id` is the sheet's own machine, when there is one.
#[wasm_bindgen]
pub fn token_scope_label_json(
    entry_json: &str,
    machines_json: &str,
    current_device_id: Option<String>,
    short_names_json: &str,
) -> String {
    let entry: Value = serde_json::from_str(entry_json).unwrap_or(Value::Null);
    let machines: Vec<Value> = serde_json::from_str::<Value>(machines_json)
        .ok()
        .and_then(|parsed| match parsed {
            Value::Array(machines) => Some(machines),
            _ => None,
        })
        .unwrap_or_default();
    let short_names: Map<String, Value> = serde_json::from_str::<Value>(short_names_json)
        .ok()
        .and_then(|parsed| match parsed {
            Value::Object(map) => Some(map),
            _ => None,
        })
        .unwrap_or_default();
    let device_id = entry.get("device_id").and_then(Value::as_str).unwrap_or("");
    let device_ids: Vec<String> = entry
        .get("device_ids")
        .and_then(Value::as_array)
        .map(|ids| {
            ids.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let named = |id: &str| -> String {
        token_machine_name(&machines, id)
            .map(str::to_string)
            .unwrap_or_else(|| token_short_name(&short_names, id).to_string())
    };
    let words = match token_scope_kind(&entry) {
        "fleet" => {
            let names: Vec<String> = device_ids.iter().map(|id| named(id)).collect();
            let shown = &names[..names.len().min(3)];
            let more = names.len() - shown.len();
            let label = if names.is_empty() {
                "no machines recorded".to_string()
            } else {
                let mut label = shown.join(", ");
                if more > 0 {
                    label.push_str(&format!(" and {more} more"));
                }
                label
            };
            json!({
                "door": "fleet · /mcp/all",
                "label": label,
                "title": format!(
                    "This token is accepted at /mcp/all. Covers {} machine{}: {}. It reaches only the machines recorded on it; a machine enrolled after it was minted is not covered.",
                    names.len(),
                    if names.len() == 1 { "" } else { "s" },
                    names.join(", ")
                ),
            })
        }
        "unknown" => json!({
            "door": "unknown · endpoint not recorded",
            "label": "scope not recorded",
            "title": "This record carries neither a token kind nor a device, so the page cannot name the endpoint it opens.",
        }),
        _ => {
            if device_id.is_empty() {
                // A written device kind with no machine is not a door this page can print.
                json!({
                    "door": "device · endpoint not recorded",
                    "label": "machine not recorded",
                    "title": "This record says it is a device token but names no machine, so the page cannot name the URL it opens.",
                })
            } else if current_device_id.as_deref() == Some(device_id) {
                json!({
                    "door": format!("device · /mcp/{}", token_short_name(&short_names, device_id)),
                    "label": "this machine",
                    "title": format!("This token is accepted at /mcp/{device_id}. Minted for the machine this sheet was opened on."),
                })
            } else {
                let machine_name = named(device_id);
                json!({
                    "door": format!("device · /mcp/{}", token_short_name(&short_names, device_id)),
                    "label": machine_name,
                    "title": format!("This token is accepted at /mcp/{device_id}. Minted for {machine_name}."),
                })
            }
        }
    };
    to_json_string(&words)
}

/// The whole registry merge's primary order: each record once (the first copy a source carries
/// wins), newest first by `created_at_ms`, ties kept in first-seen order. The seam applies the
/// `localeCompare` tie-break on top with a stable re-sort (see the seam note above).
#[wasm_bindgen]
pub fn token_merge_rows_json(sources_json: &str) -> String {
    let sources: Value = serde_json::from_str(sources_json).unwrap_or(Value::Null);
    let Value::Array(sources) = sources else {
        return "[]".to_string();
    };
    let mut seen: Vec<String> = Vec::new();
    let mut rows: Vec<Value> = Vec::new();
    for source in &sources {
        let Some(entries) = source.as_array() else {
            continue;
        };
        for entry in entries {
            let id = entry.get("id").and_then(Value::as_str).unwrap_or("");
            if !seen.iter().any(|known| known == id) {
                seen.push(id.to_string());
                rows.push(entry.clone());
            }
        }
    }
    let created = |row: &Value| {
        row.get("created_at_ms")
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
    };
    rows.sort_by(|left, right| {
        created(right)
            .partial_cmp(&created(left))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    to_json_string(&Value::Array(rows))
}

// ── Audit source decisions (the pure halves of auditSource.ts) ───────────────────────────────
//
// The drawn window's span (oldest/newest over lines with a finite moment) and the source
// sentence's assembly are decided here. What stays at the TypeScript seam is the platform
// calendar conversion: the seam reads a JS `Date`'s local components (`getFullYear` and
// friends, with the browser's timezone) for every moment the record carries and hands them
// over as `[year, month0, day, hours, minutes, seconds]` arrays (or `null`); the spelling —
// unpadded year, padded remainder, seconds on request — and the same-minute comparison are
// here, as is `bytesLabel`, whose one-decimal rounding is JS `toFixed` (`js_to_fixed`).

/// One moment's local components from the seam, when it spelled them.
fn audit_moment_components(moments: &Value, key: &str) -> Option<[f64; 6]> {
    let parts = moments.get(key)?.as_array()?;
    let mut components = [0.0; 6];
    for (index, part) in parts.iter().take(6).enumerate() {
        components[index] = part.as_f64()?;
    }
    if parts.len() < 6 {
        return None;
    }
    Some(components)
}

/// `` `${year}-${pad(month0 + 1)}-${pad(day)} ${pad(hours)}:${pad(minutes)}` ``, with the
/// seconds appended when asked: the year takes `js_number_string`, never a pad.
fn audit_month_day_minute(components: [f64; 6], with_seconds: bool) -> String {
    let mut text = format!(
        "{}-{}-{} {}:{}",
        js_number_string(components[0]),
        js_pad_start(components[1] + 1.0, 2),
        js_pad_start(components[2], 2),
        js_pad_start(components[3], 2),
        js_pad_start(components[4], 2),
    );
    if with_seconds {
        text.push_str(&format!(":{}", js_pad_start(components[5], 2)));
    }
    text
}

/// A byte count at the scale a file size is read: whole bytes, or one decimal of KiB/MiB.
fn audit_bytes_label(bytes: f64) -> String {
    if bytes >= 1024.0 * 1024.0 {
        format!("{} MiB", js_to_fixed(bytes / (1024.0 * 1024.0), 1))
    } else if bytes >= 1024.0 {
        format!("{} KiB", js_to_fixed(bytes / 1024.0, 1))
    } else {
        format!("{} B", js_number_string(bytes))
    }
}

/// The drawn window's own span: the oldest and newest finite line moments, or nothing when
/// no line carries one. A line without a finite moment is not evidence for either end.
#[wasm_bindgen]
pub fn audit_window_span_json(lines_json: &str) -> Option<String> {
    let lines: Value = serde_json::from_str(lines_json).unwrap_or(Value::Null);
    let Value::Array(lines) = lines else {
        return None;
    };
    let mut oldest: Option<f64> = None;
    let mut newest: Option<f64> = None;
    for line in &lines {
        let Some(ts) = line.get("ts_ms").and_then(Value::as_f64) else {
            continue;
        };
        if !ts.is_finite() {
            continue;
        }
        if oldest.is_none_or(|known| ts < known) {
            oldest = Some(ts);
        }
        if newest.is_none_or(|known| ts > known) {
            newest = Some(ts);
        }
    }
    match (oldest, newest) {
        (Some(oldest), Some(newest)) => {
            Some(to_json_string(&json!({ "oldest_ts_ms": oldest, "newest_ts_ms": newest })))
        }
        _ => None,
    }
}

/// The one line that says which file the window is read from, how far back it goes, and which
/// span this page's window covers — or nothing when there is no file to read. A fact that
/// could not be read is left out rather than replaced by a zero or an invented moment. The
/// seam spells every finite moment the record carries into `moments_json` (see the seam
/// note above); a moment it could not spell states no clause, never a guessed time.
#[wasm_bindgen]
pub fn audit_source_sentence_json(
    source_json: &str,
    window_json: &str,
    moments_json: &str,
) -> Option<String> {
    let source: Value = serde_json::from_str(source_json).unwrap_or(Value::Null);
    let file = source.get("file").and_then(Value::as_str)?;
    if file.is_empty() {
        return None;
    }
    let moments: Value = serde_json::from_str(moments_json).unwrap_or(Value::Null);
    let minute = |key: &str| {
        audit_moment_components(&moments, key).map(|components| audit_month_day_minute(components, false))
    };
    let mut head = format!("Reading {file}");
    if let Some(bytes) = source.get("bytes") {
        let label = match bytes.as_f64() {
            Some(bytes) => audit_bytes_label(bytes),
            None => format!("{} B", js_value_string(Some(bytes))),
        };
        head.push_str(&format!(" — {label}"));
    }
    if source.get("oldest_ts_ms").is_some() {
        if let Some(oldest) = minute("oldest") {
            head.push_str(&format!(", lines since {oldest}"));
        }
    }
    let mut tail = String::new();
    if let Some(rotated) = source.get("rotated") {
        tail = "rotated once".to_string();
        if !rotated.is_null() && rotated.get("oldest_ts_ms").is_some() {
            if let Some(oldest) = minute("rotated_oldest") {
                tail.push_str(&format!(", older lines start {oldest}"));
            }
        }
    }
    let file_sentence = format!(
        "{}{}.",
        head,
        if tail.is_empty() {
            String::new()
        } else {
            format!("; {tail}")
        }
    );
    let window: Value = serde_json::from_str(window_json).unwrap_or(Value::Null);
    let oldest = window.get("oldest_ts_ms").and_then(Value::as_f64);
    let newest = window.get("newest_ts_ms").and_then(Value::as_f64);
    let (Some(oldest), Some(newest)) = (oldest, newest) else {
        return Some(file_sentence);
    };
    if !oldest.is_finite() || !newest.is_finite() || newest < oldest {
        return Some(file_sentence);
    }
    // One line has one moment; a span inside one minute keeps its seconds, or the two ends
    // would print as the same moment and the window would look empty.
    let span = if oldest == newest {
        minute("window_oldest").unwrap_or_default()
    } else {
        let oldest_minute = minute("window_oldest").unwrap_or_default();
        let newest_minute = minute("window_newest").unwrap_or_default();
        if oldest_minute == newest_minute {
            let spell = |key: &str| {
                audit_moment_components(&moments, key)
                    .map(|components| audit_month_day_minute(components, true))
                    .unwrap_or_default()
            };
            format!("{} → {}", spell("window_oldest"), spell("window_newest"))
        } else {
            format!("{oldest_minute} → {newest_minute}")
        }
    };
    Some(format!("{file_sentence} This window: {span}."))
}

// ── Session revision cache decisions (the pure decisions of sessionRevCache.ts) ──────────────
//
// The additive `sinceRev` request field, the delta merge by session id and the reading of one
// list answer (full list, delta, or a miss that needs a full read) are decided here. The
// transport stays in the TypeScript shell: `loadSessionList` there only awaits the reads in
// sequence and throws when the second answer is still a miss. Revisions are JS safe integers
// (`Number.isSafeInteger`): a fractional, unsafe, or non-number revision pairs with nothing.

/// Whether a JSON value is a JS safe integer.
fn session_rev_is_safe(value: &Value) -> bool {
    value.as_f64().is_some_and(|number| {
        number.is_finite() && number.fract() == 0.0 && number.abs() <= 9_007_199_254_740_991.0
    })
}

/// A row's session id; a row the wire sent without a string id groups under the empty id, as
/// the page's typed rows never do.
fn session_row_id(row: &Value) -> &str {
    row.get("id").and_then(Value::as_str).unwrap_or("")
}

/// The additive request field: `{sinceRev}` once this client has a safe revision to name.
#[wasm_bindgen]
pub fn session_list_args_json(cache_json: &str) -> String {
    let cache: Value = serde_json::from_str(cache_json).unwrap_or(Value::Null);
    match cache.get("rev") {
        Some(rev) if session_rev_is_safe(rev) => {
            to_json_string(&json!({ "sinceRev": rev.clone() }))
        }
        _ => "{}".to_string(),
    }
}

/// Merge a delta into the cached list, by session id, preserving the cached order: an updated
/// row replaces its cached copy in place (the delta's last copy of an id is the update), a new
/// row is appended in delta order (each arrival of a new id appends), removed ids are dropped.
/// `None` when the delta cannot be paired with the base revision.
fn session_merge_delta_value(base: &Value, delta: &Value) -> Option<Value> {
    if !session_rev_is_safe(base.get("rev")?)
        || !session_rev_is_safe(delta.get("rev")?)
    {
        return None;
    }
    let base_items = base.get("items")?.as_array()?;
    let delta_items = delta.get("items")?.as_array()?;
    let removed_values = delta.get("removed")?.as_array()?;
    let removed: std::collections::HashSet<&str> = removed_values
        .iter()
        .map(|value| value.as_str().unwrap_or(""))
        .collect();
    let cached_ids: std::collections::HashSet<&str> =
        base_items.iter().map(|row| session_row_id(row)).collect();
    // The delta's updates by id, last copy winning, consumed as the cached rows are walked.
    let mut changed: std::collections::HashMap<&str, &Value> = std::collections::HashMap::new();
    for row in delta_items {
        changed.insert(session_row_id(row), row);
    }
    let mut items: Vec<Value> = Vec::new();
    for row in base_items {
        let id = session_row_id(row);
        if removed.contains(id) {
            continue;
        }
        items.push(changed.remove(id).unwrap_or(row).clone());
    }
    for row in delta_items {
        let id = session_row_id(row);
        if removed.contains(id) {
            continue;
        }
        if !cached_ids.contains(id) || changed.contains_key(id) {
            items.push(row.clone());
        }
        changed.remove(id);
    }
    Some(json!({ "rev": delta.get("rev")?, "items": items }))
}

/// Merge one delta answer into a cache, as JSON text, or nothing when it cannot be paired.
#[wasm_bindgen]
pub fn session_merge_delta_json(base_json: &str, delta_json: &str) -> Option<String> {
    let base: Value = serde_json::from_str(base_json).unwrap_or(Value::Null);
    let delta: Value = serde_json::from_str(delta_json).unwrap_or(Value::Null);
    session_merge_delta_value(&base, &delta).map(|merged| to_json_string(&merged))
}

/// The rows an answer carries: itself when it is the bare array, its `items` when it is an
/// object with one, else nothing.
fn session_rows_of(answer: &Value) -> Option<Vec<Value>> {
    match answer {
        Value::Array(rows) => Some(rows.clone()),
        Value::Object(_) => answer
            .get("items")
            .and_then(Value::as_array)
            .cloned(),
        _ => None,
    }
}

/// Read one answer against a cache: the interpreted `{cache, refetch}` as a JSON value.
///
/// A stale answer, or one carrying no rows, is a miss against the cache as it stood (or an
/// empty list when there was none). A delta-shaped answer (an array `removed` beside a numeric
/// `rev` — safe or not, that pairing is the merge's to judge) merges or misses likewise. Any
/// other rowed answer is a full list: its revision is kept only when it is a safe integer.
fn session_interpret_value(cache: Option<&Value>, answer: &Value) -> Value {
    let cached = cache
        .cloned()
        .unwrap_or_else(|| json!({ "items": [] }));
    let miss = |cached: Value| json!({ "cache": cached, "refetch": true });
    if matches!(answer.get("stale"), Some(Value::Bool(true))) {
        return miss(cached);
    }
    let Some(rows) = session_rows_of(answer) else {
        return miss(cached);
    };
    let is_delta = answer
        .get("removed")
        .and_then(Value::as_array)
        .is_some()
        && answer.get("rev").and_then(Value::as_f64).is_some();
    if is_delta {
        return match session_merge_delta_value(&cached, answer) {
            Some(merged) => json!({ "cache": merged, "refetch": false }),
            None => miss(cached),
        };
    }
    let cache = match answer.get("rev") {
        Some(rev) if session_rev_is_safe(rev) => {
            json!({ "rev": rev.clone(), "items": rows })
        }
        _ => json!({ "items": rows }),
    };
    json!({ "cache": cache, "refetch": false })
}

/// One list answer interpreted against a cache (or none), as `{cache, refetch}` JSON text.
#[wasm_bindgen]
pub fn session_list_interpret_json(cache_json: &str, answer_json: &str) -> String {
    let cache: Value = serde_json::from_str(cache_json).unwrap_or(Value::Null);
    let answer: Value = serde_json::from_str(answer_json).unwrap_or(Value::Null);
    let cache_ref = if cache.is_null() { None } else { Some(&cache) };
    to_json_string(&session_interpret_value(cache_ref, &answer))
}

// ── Audit export decisions (the pure halves of audit-export.ts) ──────────────────────────────
//
// The CSV's column order, quoting and assembly, the JSONL's stable moment order and join, and
// both filenames' spellings from caller-supplied `Date` components are decided here. What
// stays at the TypeScript seam is the platform `Date`/`JSON` work: each line's UTC ISO
// timestamp (`toISOString`, which throws on an invalid moment exactly where it did), the
// per-line JSON texts (JS key order and number spelling are `JSON.stringify`'s), the
// device/token name resolver callbacks (pre-resolved into per-line arrays, the only way a
// callback can cross), and the local/UTC component reads the filename spellings consume.

/// One quoted CSV cell: the value in quotes, inner quotes doubled.
fn audit_csv_cell(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

/// A string field of one audit line, empty when absent or not a string.
fn audit_string_field(line: &Value, key: &str) -> String {
    line.get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

/// The `i`-th string of a seam-supplied per-line array, empty when it has no such entry.
fn audit_line_string(values: &[Value], index: usize) -> &str {
    values
        .get(index)
        .and_then(Value::as_str)
        .unwrap_or("")
}

/// The audit table as CSV: the header row, one quoted row per line in the order given, CRLF
/// between rows and a trailing CRLF — so a field holding a comma, a quote or a newline cannot
/// shift the columns. The timestamp, device-name and token-name columns are the seam's
/// per-line spellings; the id columns sit beside the names so a spreadsheet can join.
#[wasm_bindgen]
pub fn audit_csv_json(
    lines_json: &str,
    timestamps_json: &str,
    device_names_json: &str,
    token_names_json: &str,
) -> String {
    let parse_array = |text: &str| -> Vec<Value> {
        match serde_json::from_str::<Value>(text) {
            Ok(Value::Array(values)) => values,
            _ => Vec::new(),
        }
    };
    let lines = parse_array(lines_json);
    let timestamps = parse_array(timestamps_json);
    let device_names = parse_array(device_names_json);
    let token_names = parse_array(token_names_json);
    let header = [
        "timestamp",
        "kind",
        "device",
        "device_id",
        "token",
        "token_id",
        "tool",
        "status",
        "detail",
    ];
    let mut rows: Vec<String> = vec![
        header
            .iter()
            .map(|cell| audit_csv_cell(cell))
            .collect::<Vec<_>>()
            .join(","),
    ];
    for (index, line) in lines.iter().enumerate() {
        let cells = [
            audit_line_string(&timestamps, index).to_string(),
            audit_string_field(line, "kind"),
            audit_line_string(&device_names, index).to_string(),
            audit_string_field(line, "device_id"),
            audit_line_string(&token_names, index).to_string(),
            audit_string_field(line, "token_id"),
            audit_string_field(line, "tool"),
            js_value_string(line.get("status")),
            audit_string_field(line, "detail"),
        ];
        rows.push(
            cells
                .iter()
                .map(|cell| audit_csv_cell(cell))
                .collect::<Vec<_>>()
                .join(","),
        );
    }
    format!("{}\r\n", rows.join("\r\n"))
}

/// `[year, month0, day, hours, minutes, seconds]` from a seam component array; a missing or
/// non-number component reads as NaN, as an invalid `Date`'s getters did.
fn audit_components6(value: &Value) -> [f64; 6] {
    let mut components = [f64::NAN; 6];
    if let Some(parts) = value.as_array() {
        for (index, part) in parts.iter().take(6).enumerate() {
            components[index] = part.as_f64().unwrap_or(f64::NAN);
        }
    }
    components
}

/// `[year, month0, day, hours, minutes, seconds, milliseconds]` likewise, for UTC spellings.
fn audit_components7(value: &Value) -> [f64; 7] {
    let mut components = [f64::NAN; 7];
    if let Some(parts) = value.as_array() {
        for (index, part) in parts.iter().take(7).enumerate() {
            components[index] = part.as_f64().unwrap_or(f64::NAN);
        }
    }
    components
}

/// A stable, human-readable filename: the operator can tell two exports apart in a downloads
/// folder. The year is never padded; every other field is two digits.
#[wasm_bindgen]
pub fn audit_csv_name_json(components_json: &str) -> String {
    let value: Value = serde_json::from_str(components_json).unwrap_or(Value::Null);
    let components = audit_components6(&value);
    format!(
        "summrise-audit-{}{}{}-{}{}{}.csv",
        js_number_string(components[0]),
        js_pad_start(components[1] + 1.0, 2),
        js_pad_start(components[2], 2),
        js_pad_start(components[3], 2),
        js_pad_start(components[4], 2),
        js_pad_start(components[5], 2),
    )
}

/// One audit line per line, oldest first, with no header row: the seam's per-line JSON texts
/// in stable `ts_ms` order (equal moments keep the given order), joined by newlines with a
/// trailing newline; an empty window is an empty file. A text the seam could not spell is an
/// empty line, as `Array.join` spelled `undefined`.
#[wasm_bindgen]
pub fn audit_jsonl_json(lines_json: &str, texts_json: &str) -> String {
    let lines: Value = serde_json::from_str(lines_json).unwrap_or(Value::Null);
    let Value::Array(lines) = lines else {
        return String::new();
    };
    if lines.is_empty() {
        return String::new();
    }
    let texts: Vec<Value> = match serde_json::from_str::<Value>(texts_json) {
        Ok(Value::Array(values)) => values,
        _ => Vec::new(),
    };
    let mut pairs: Vec<(f64, String)> = lines
        .iter()
        .enumerate()
        .map(|(index, line)| {
            let ts = line.get("ts_ms").and_then(Value::as_f64).unwrap_or(f64::NAN);
            (ts, audit_line_string(&texts, index).to_string())
        })
        .collect();
    pairs.sort_by(|left, right| {
        left.0
            .partial_cmp(&right.0)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let joined: Vec<String> = pairs.into_iter().map(|(_, text)| text).collect();
    format!("{}\n", joined.join("\n"))
}

/// `20261102T113000.000Z`: basic ISO 8601 in UTC from the seam's components, milliseconds
/// kept, filename-safe. The year takes `js_number_string`, never a pad.
fn audit_compact_iso(components: [f64; 7]) -> String {
    format!(
        "{}{}{}T{}{}{}.{}Z",
        js_number_string(components[0]),
        js_pad_start(components[1] + 1.0, 2),
        js_pad_start(components[2], 2),
        js_pad_start(components[3], 2),
        js_pad_start(components[4], 2),
        js_pad_start(components[5], 2),
        js_pad_start(components[6], 3),
    )
}

/// The window's filename, named by the moments it actually spans: the earliest line's moment
/// to one millisecond past the latest (a line exactly at `to` is outside the range the file
/// proves). The seam supplies each line's UTC components for its own moment and for the
/// moment one millisecond later; this decides which lines those are. An empty window names
/// the empty file, and a line with no numeric moment contaminates both ends to NaN, as
/// `Math.min`/`Math.max` did.
#[wasm_bindgen]
pub fn audit_jsonl_name_json(
    lines_json: &str,
    from_components_json: &str,
    to_components_json: &str,
) -> String {
    let lines: Value = serde_json::from_str(lines_json).unwrap_or(Value::Null);
    let Value::Array(lines) = &lines else {
        return "summrise-audit-empty.ndjson".to_string();
    };
    if lines.is_empty() {
        return "summrise-audit-empty.ndjson".to_string();
    }
    let parse_array = |text: &str| -> Vec<Value> {
        match serde_json::from_str::<Value>(text) {
            Ok(Value::Array(values)) => values,
            _ => Vec::new(),
        }
    };
    let froms = parse_array(from_components_json);
    let tos = parse_array(to_components_json);
    let mut saw_nan = false;
    let mut earliest: Option<(f64, usize)> = None;
    let mut latest: Option<(f64, usize)> = None;
    for (index, line) in lines.iter().enumerate() {
        match line.get("ts_ms").and_then(Value::as_f64) {
            Some(ts) if ts.is_finite() => {
                if earliest.is_none_or(|(known, _)| ts < known) {
                    earliest = Some((ts, index));
                }
                if latest.is_none_or(|(known, _)| ts > known) {
                    latest = Some((ts, index));
                }
            }
            _ => saw_nan = true,
        }
    }
    let (from, to) = if saw_nan {
        ([f64::NAN; 7], [f64::NAN; 7])
    } else {
        let from = froms
            .get(earliest.map(|(_, index)| index).unwrap_or(0))
            .map(|value| audit_components7(value))
            .unwrap_or([f64::NAN; 7]);
        let to = tos
            .get(latest.map(|(_, index)| index).unwrap_or(0))
            .map(|value| audit_components7(value))
            .unwrap_or([f64::NAN; 7]);
        (from, to)
    };
    format!(
        "summrise-audit-{}_to_{}.ndjson",
        audit_compact_iso(from),
        audit_compact_iso(to)
    )
}

// ── Fleet facts decisions (the pure decision of fleetFacts.ts) ───────────────────────────────
//
// The fleet's four counts, computed once: how many machines there are, how many are online,
// and how many distinct machines need a person. There is no platform half: `online` is read
// with JS truthiness, and the needing count is a `Set` of problem device ids — machines, not
// problems, so one machine with two faults is one machine to check, and an id no device in
// the list carries still counts, as the `Set` counted it.

/// The fleet's counts: total machines, online among them, offline as the remainder, and the
/// distinct problem device ids.
#[wasm_bindgen]
pub fn fleet_facts_json(devices_json: &str, problem_ids_json: &str) -> String {
    let parse_array = |text: &str| -> Vec<Value> {
        match serde_json::from_str::<Value>(text) {
            Ok(Value::Array(values)) => values,
            _ => Vec::new(),
        }
    };
    let devices = parse_array(devices_json);
    let online = devices
        .iter()
        .filter(|device| js_truthy(device.get("online")))
        .count();
    let needing: std::collections::HashSet<String> = parse_array(problem_ids_json)
        .iter()
        .map(|id| to_json_string(id))
        .collect();
    to_json_string(&json!({
        "total": devices.len(),
        "online": online,
        "offline": devices.len() - online,
        "needing": needing.len(),
    }))
}

// ── Surface link decisions (the pure grammar of surface-link.ts) ─────────────────────────────
//
// The fragment grammar — destinations, Device tabs, the Tools sheet's tool, the Browser view,
// legacy aliases, the retired capabilities/plugins landings and the tray's two one-shot
// links — is decided here. Two pieces of platform work stay at the TypeScript seam, reusing
// the wasm families that already own them: the `#activity?` range query is read and written by
// the auditTime decisions (the seam dispatches that prefix before this parser and hands the
// range text to the writer), and `encodeURIComponent` for a tool name is spelled by the seam
// through `api_encode_component`. The Device tab list itself stays the rail's: the seam
// passes `DEVICE_TABS` in, so the route table has one list. Reading a fragment needs nothing
// else from the platform — there is no `location` read here.

/// The fragment for a surface: `#home`, `#activity[?from=&to=]`, `#device/<tab>[/<tool>]`.
///
/// A one-shot request (`newSession`/`openBrowser`) is never written back: the destination is
/// the whole fragment, exactly as the old writer's branch order spelled it. `encoded_tool`
/// is the seam's `encodeURIComponent` spelling, present only when the surface names a tool
/// on the Tools tab; `range_query_text` is the auditTime range spelling, present only for an
/// Activity surface carrying a range.
#[wasm_bindgen]
pub fn surface_hash_json(
    surface_json: &str,
    encoded_tool: Option<String>,
    range_query_text: Option<String>,
) -> String {
    let surface: Value = serde_json::from_str(surface_json).unwrap_or(Value::Null);
    let page = surface.get("page").and_then(Value::as_str).unwrap_or("");
    if page == "activity" {
        if let Some(query) = range_query_text {
            return format!("#activity?{query}");
        }
        return "#activity".to_string();
    }
    if page == "device" {
        let tab = match surface.get("tab") {
            Some(Value::String(tab)) => tab.clone(),
            _ => "terminal".to_string(),
        };
        let tool = surface
            .get("tool")
            .and_then(Value::as_str)
            .filter(|tool| !tool.is_empty());
        if tab == "tools" {
            if let (Some(_tool), Some(encoded)) = (tool, encoded_tool) {
                return format!("#device/tools/{encoded}");
            }
            if let Some(tool) = tool {
                return format!("#device/tools/{tool}");
            }
        }
        if tab == "screen"
            && surface.get("view").and_then(Value::as_str) == Some("browser")
        {
            return "#device/screen/browser".to_string();
        }
        return format!("#device/{tab}");
    }
    format!("#{page}")
}

/// `decodeURIComponent`, exactly: percent escapes decode as strict UTF-8, anything malformed
/// (a short or non-hex escape, an invalid or overlong sequence) is refused, never guessed.
fn surface_decode_uri_component(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut decoded: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = |position: usize| -> Option<u8> {
                let digit = *bytes.get(position)?;
                match digit {
                    b'0'..=b'9' => Some(digit - b'0'),
                    b'a'..=b'f' => Some(digit - b'a' + 10),
                    b'A'..=b'F' => Some(digit - b'A' + 10),
                    _ => None,
                }
            };
            let high = hex(index + 1)?;
            let low = hex(index + 2)?;
            decoded.push((high << 4) | low);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).ok()
}

/// Whether an opened URL is one a fragment may name: `about:blank`, or an http(s) address —
/// never `javascript:`, `file:` or a double-encoded scheme that is not http(s) after the one
/// decode the contract allows.
fn surface_is_http_url(url: &str) -> bool {
    if url == "about:blank" {
        return true;
    }
    let bytes = url.as_bytes();
    let has_prefix = |prefix: &[u8]| {
        bytes.len() >= prefix.len() && bytes[..prefix.len()].eq_ignore_ascii_case(prefix)
    };
    has_prefix(b"http://") || has_prefix(b"https://")
}

/// The destinations a bare fragment may name.
fn surface_is_page(name: &str) -> bool {
    matches!(name, "home" | "machines" | "activity" | "access" | "device")
}

/// The fragments the previous shell shipped; a bookmark must keep working, so each old name
/// is an alias onto its surface, never a second navigation.
fn surface_legacy(name: &str) -> Option<Value> {
    Some(match name {
        "devices" => json!({ "page": "home" }),
        "terminal" => json!({ "page": "device", "tab": "terminal" }),
        "screen" => json!({ "page": "device", "tab": "screen" }),
        "browser" => json!({ "page": "device", "tab": "screen", "view": "browser" }),
        "files" => json!({ "page": "device", "tab": "files" }),
        "runs" => json!({ "page": "device", "tab": "runs" }),
        "system" => json!({ "page": "device", "tab": "machine" }),
        "audit" => json!({ "page": "activity" }),
        _ => return None,
    })
}

/// Read a surface fragment; anything that is not a destination, tab or tool is not a link.
///
/// The grammar is the old regex's, spelled by hand: `#` then `[a-z]+`, then either the end or
/// `/` and a non-empty rest with no line terminator (JS `.` stops at one). The `#activity?…`
/// range form never reaches here — the seam reads it with the auditTime parser first.
#[wasm_bindgen]
pub fn surface_parse_hash_json(
    hash: &str,
    machine_selected: bool,
    tabs_json: &str,
) -> Option<String> {
    let tabs: Vec<String> = match serde_json::from_str::<Value>(tabs_json) {
        Ok(Value::Array(values)) => values
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    };
    surface_parse_hash_value(hash, machine_selected, &tabs).map(|surface| to_json_string(&surface))
}

fn surface_parse_hash_value(
    hash: &str,
    machine_selected: bool,
    tabs: &[String],
) -> Option<Value> {
    let after = hash.strip_prefix('#')?;
    let name_len = after
        .bytes()
        .take_while(|byte| byte.is_ascii_lowercase())
        .count();
    if name_len == 0 {
        return None;
    }
    let name = &after[..name_len];
    let remainder = &after[name_len..];
    let rest: Option<&str> = if remainder.is_empty() {
        None
    } else if let Some(rest) = remainder.strip_prefix('/') {
        if rest.is_empty()
            || rest
                .chars()
                .any(|char| matches!(char, '\n' | '\r' | '\u{2028}' | '\u{2029}'))
        {
            return None;
        }
        Some(rest)
    } else {
        return None;
    };

    if name == "capabilities" || name == "plugins" {
        if !machine_selected {
            return Some(json!({ "page": "home" }));
        }
        // `#plugins` has no sub-link: a plugin is a row in the list, not an address.
        if name == "plugins" && rest.is_some() {
            return None;
        }
        return match rest {
            None => Some(json!({ "page": "device", "tab": "tools" })),
            Some(rest) => {
                let tool = surface_decode_uri_component(rest)?;
                if tool.is_empty() {
                    None
                } else {
                    Some(json!({ "page": "device", "tab": "tools", "tool": tool }))
                }
            }
        };
    }

    if let Some(rest) = rest {
        if name != "device" {
            return None;
        }
        // The tray's one-shot links are read before the tab checks: they name a request for a
        // page that already exists, consumed into page state, never written back.
        for kind in ["local", "ssh", "serial"] {
            if rest == format!("terminal/new={kind}") {
                return Some(json!({
                    "page": "device",
                    "tab": "terminal",
                    "newSession": { "kind": kind },
                }));
            }
        }
        if let Some(encoded) = rest.strip_prefix("browser/open=") {
            if !encoded.is_empty() {
                let url = surface_decode_uri_component(encoded)?;
                if surface_is_http_url(&url) {
                    return Some(json!({
                        "page": "device",
                        "tab": "screen",
                        "view": "browser",
                        "openBrowser": { "url": url },
                    }));
                }
                return None;
            }
        }
        if rest == "browser" || rest == "screen/browser" {
            return Some(json!({ "page": "device", "tab": "screen", "view": "browser" }));
        }
        if rest == "tools" {
            return Some(json!({ "page": "device", "tab": "tools" }));
        }
        if let Some(encoded) = rest.strip_prefix("tools/") {
            let tool = surface_decode_uri_component(encoded)?;
            return if tool.is_empty() {
                None
            } else {
                Some(json!({ "page": "device", "tab": "tools", "tool": tool }))
            };
        }
        if tabs.iter().any(|tab| tab == rest) {
            return Some(json!({ "page": "device", "tab": rest }));
        }
        return None;
    }

    if surface_is_page(name) {
        return Some(json!({ "page": name }));
    }
    surface_legacy(name)
}

// ── Ops merge decisions (the first-cut pure halves of opsMerge.ts) ───────────────────────────
//
// The Ops timeline's event merge and row grouping are decided here. The order's primary keys
// are Rust's — lifecycle rank, then `seq`, then `at_ms`, all stable — and the final
// `localeCompare` id tie-break stays at the TypeScript seam (ICU collation), which stable
// re-sorts the merged list with the full old comparator; the grouping then runs over that
// end order in Rust. Virtualized windowing is the second cut and stays TypeScript here.
// Events cross the seam as their JSON values, lossless for the wire's JSON objects.

/// An event's lifecycle rank: its server `source_rank` when recorded, else the lifecycle's
/// place (`recorded` < `relayed` < `reported`), else last.
fn ops_rank(event: &Value) -> f64 {
    match event.get("source_rank") {
        Some(value) if !value.is_null() => value.as_f64().unwrap_or(f64::NAN),
        _ => match event.get("lifecycle").and_then(Value::as_str) {
            Some("recorded") => 0.0,
            Some("relayed") => 1.0,
            Some("reported") => 2.0,
            _ => 3.0,
        },
    }
}

/// A numeric event field, NaN when the wire sent none — JS comparisons against NaN read
/// equal, and the chained comparisons below fall through the same way.
fn ops_number(event: &Value, key: &str) -> f64 {
    event.get(key).and_then(Value::as_f64).unwrap_or(f64::NAN)
}

/// The sequence a half of an event answers to: its `end_seq` when recorded, else its `seq`.
fn ops_seq_key(event: &Value) -> f64 {
    match event.get("end_seq") {
        Some(value) if !value.is_null() => value.as_f64().unwrap_or(f64::NAN),
        _ => ops_number(event, "seq"),
    }
}

/// An event's wire id; a row the wire sent without a string id groups under the empty id.
fn ops_event_id(event: &Value) -> &str {
    event.get("id").and_then(Value::as_str).unwrap_or("")
}

/// Dedup by `id` and order by `(rank, seq, at_ms)`, stable inside every tie (the seam applies
/// the `localeCompare` id tie-break on top). A late half replaces its earlier one in place
/// when its end-or-seq key reaches the cached copy's — equal keys replace, later arrival wins.
#[wasm_bindgen]
pub fn ops_merge_events_json(events_json: &str) -> String {
    let events: Value = serde_json::from_str(events_json).unwrap_or(Value::Null);
    let Value::Array(events) = events else {
        return "[]".to_string();
    };
    let mut order: Vec<Value> = Vec::new();
    let mut positions: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for event in events {
        let id = ops_event_id(&event).to_string();
        match positions.get(&id) {
            None => {
                positions.insert(id, order.len());
                order.push(event);
            }
            Some(&index) => {
                if ops_seq_key(&event) >= ops_seq_key(&order[index]) {
                    order[index] = event;
                }
            }
        }
    }
    let num_cmp = |left: f64, right: f64| {
        left.partial_cmp(&right)
            .unwrap_or(std::cmp::Ordering::Equal)
    };
    order.sort_by(|left, right| {
        num_cmp(ops_rank(left), ops_rank(right))
            .then_with(|| num_cmp(ops_number(left, "seq"), ops_number(right, "seq")))
            .then_with(|| num_cmp(ops_number(left, "at_ms"), ops_number(right, "at_ms")))
    });
    to_json_string(&Value::Array(order))
}

/// O12: a wire id is not a label — the first eight UTF-16 units with an ellipsis when the id
/// runs past twelve (the ops sheet's own cut, distinct from the format family's).
fn ops_short_id(id: &str) -> String {
    let units: Vec<u16> = id.encode_utf16().collect();
    if units.len() > 12 {
        let mut out = String::from_utf16_lossy(&units[..8]);
        out.push('…');
        out
    } else {
        id.to_string()
    }
}

/// The ops sheet's short-id spelling, exported for the takeover surfaces that show a wire
/// target id: the same eight-unit cut the grouping labels use, never a second implementation.
#[wasm_bindgen]
pub fn ops_short_id_json(id: &str) -> String {
    ops_short_id(id)
}

// ── Run link decisions (the pure grammar of run-link.ts) ───────────────────────────────────
//
// A run named in the URL: `#run/<device>/<run>`, both percent-encoded — a fragment, not a
// path, so it is never sent to the console on reload. The encoding spellings are the seam's
// (`api_encode_component`, as with surface links); the assembly and the strict
// one-device-one-run reading, with the surface family's percent decoder, are here.

/// The fragment Activity writes when it opens a run, from the seam's encoded spellings.
#[wasm_bindgen]
pub fn run_link_hash_json(
    device_id: &str,
    run_id: &str,
    encoded_device: Option<String>,
    encoded_run: Option<String>,
) -> String {
    format!(
        "#run/{}/{}",
        encoded_device.as_deref().unwrap_or(device_id),
        encoded_run.as_deref().unwrap_or(run_id),
    )
}

/// Read a run link; anything that is not exactly one device and one run is not a link, and
/// a malformed escape is a malformed link, not a crash on boot.
#[wasm_bindgen]
pub fn run_parse_link_json(hash: &str) -> Option<String> {
    let rest = hash.strip_prefix("#run/")?;
    let mut segments = rest.split('/');
    let device = segments.next()?;
    let run = segments.next()?;
    if segments.next().is_some() || device.is_empty() || run.is_empty() {
        return None;
    }
    let device_id = surface_decode_uri_component(device)?;
    let run_id = surface_decode_uri_component(run)?;
    Some(to_json_string(&json!({ "deviceId": device_id, "runId": run_id })))
}

// ── Tools-read state decision (the pure decision of toolsRead.ts) ────────────────────────────
//
// A list in hand is `ready` even while a refresh is in flight; an empty list is `reading`
// until the read answers, `failed` when it did not, and `ready` when it answered with no
// tools — that last zero is the machine's own truth, not a placeholder. The seam hands over
// the count and the two flags it already holds; a zero must never be drawn from a read that
// has not answered.

/// The tools read's three states from its count and flags.
#[wasm_bindgen]
pub fn tools_read_state_json(tool_count: u32, loading: bool, error_is_null: bool) -> String {
    if tool_count > 0 {
        "ready".to_string()
    } else if loading {
        "reading".to_string()
    } else if error_is_null {
        "ready".to_string()
    } else {
        "failed".to_string()
    }
}

// ── Token fact decisions (the pure decisions of tokenFact.ts) ───────────────────────────────
//
// What to call one token in a cell, a filter or a record: the operator's name from the table
// when the page knows it, the format family's short id (spelled by the seam and handed over)
// otherwise. A line's Token fact names its audience from `caller` when it carries no token,
// and says an em dash rather than guessing when it does not.

/// One token's display name: the table's non-empty name, else the seam's short spelling.
fn token_label_value(id: &str, names: &Value, short_id: &str) -> String {
    match names.get(id).and_then(Value::as_str) {
        Some(name) if !name.is_empty() => name.to_string(),
        _ => short_id.to_string(),
    }
}

/// What to call one token in a cell, a filter or a record.
#[wasm_bindgen]
pub fn token_label_json(id: &str, names_json: &str, short_id: &str) -> String {
    let names: Value = serde_json::from_str(names_json).unwrap_or(Value::Null);
    token_label_value(id, &names, short_id)
}

/// The record's Token fact: its named token, else the audience `caller` names, else a dash.
#[wasm_bindgen]
pub fn token_fact_json(line_json: &str, names_json: &str, short_id: &str) -> String {
    let line: Value = serde_json::from_str(line_json).unwrap_or(Value::Null);
    let names: Value = serde_json::from_str(names_json).unwrap_or(Value::Null);
    if let Some(token_id) = line
        .get("token_id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
    {
        return token_label_value(token_id, &names, short_id);
    }
    match line.get("caller").and_then(Value::as_str) {
        Some("console") => "operator session".to_string(),
        Some("client") => "signed grant".to_string(),
        _ => "—".to_string(),
    }
}

/// A non-empty string field of one event, empty when absent (an empty string means "not
/// recorded"; it is never printed as a raw placeholder).
fn ops_group_field(event: &Value, key: &str) -> String {
    event
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .unwrap_or("")
        .to_string()
}

/// Lay already-merged events out as session → txn → call → step rows, in the order given:
/// events with no session fold into one collapsed `Unassigned` group, and each group names
/// itself by its short id or says what is missing.
#[wasm_bindgen]
pub fn ops_group_events_json(merged_events_json: &str) -> String {
    let events: Value = serde_json::from_str(merged_events_json).unwrap_or(Value::Null);
    let Value::Array(events) = events else {
        return "[]".to_string();
    };
    // (session, [(txn, [(call, [steps])])]) in first-seen order at every level.
    let mut sessions: Vec<(String, Vec<(String, Vec<(String, Vec<Value>)>)>)> = Vec::new();
    for event in &events {
        let session_field = ops_group_field(event, "session");
        let session = if session_field.is_empty() {
            "Unassigned".to_string()
        } else {
            session_field
        };
        let txn = ops_group_field(event, "txn");
        let call = ops_group_field(event, "call");
        let session_at = match sessions.iter().position(|(known, _)| known == &session) {
            Some(at) => at,
            None => {
                sessions.push((session.clone(), Vec::new()));
                sessions.len() - 1
            }
        };
        let txn_at = match sessions[session_at]
            .1
            .iter()
            .position(|(known, _)| known == &txn)
        {
            Some(at) => at,
            None => {
                sessions[session_at].1.push((txn.clone(), Vec::new()));
                sessions[session_at].1.len() - 1
            }
        };
        let call_at = match sessions[session_at].1[txn_at]
            .1
            .iter()
            .position(|(known, _)| known == &call)
        {
            Some(at) => at,
            None => {
                sessions[session_at].1[txn_at].1.push((call.clone(), Vec::new()));
                sessions[session_at].1[txn_at].1.len() - 1
            }
        };
        sessions[session_at].1[txn_at].1[call_at].1.push(event.clone());
    }
    let unassigned = "Unassigned";
    let mut rows: Vec<Value> = Vec::new();
    for (session, txns) in &sessions {
        let mut session_row = json!({
            "key": format!("s:{session}"),
            "level": 0,
            "kind": "session",
            "label": if session == unassigned {
                unassigned.to_string()
            } else {
                format!("Session {}", ops_short_id(session))
            },
        });
        if session != unassigned {
            session_row["detail"] = Value::String(session.clone());
        }
        rows.push(session_row);
        for (txn, calls) in txns {
            let mut txn_row = json!({
                "key": format!("t:{session}:{txn}"),
                "level": 1,
                "kind": "txn",
                "label": if txn.is_empty() {
                    "No transaction".to_string()
                } else {
                    format!("Transaction {}", ops_short_id(txn))
                },
            });
            if !txn.is_empty() {
                txn_row["detail"] = Value::String(txn.clone());
            }
            rows.push(txn_row);
            for (call, steps) in calls {
                let mut call_row = json!({
                    "key": format!("c:{session}:{txn}:{call}"),
                    "level": 2,
                    "kind": "call",
                    "label": if call.is_empty() {
                        "No call".to_string()
                    } else {
                        format!("Call {}", ops_short_id(call))
                    },
                });
                if !call.is_empty() {
                    call_row["detail"] = Value::String(call.clone());
                }
                rows.push(call_row);
                for event in steps {
                    rows.push(json!({
                        "key": format!("e:{}", ops_event_id(event)),
                        "level": 3,
                        "kind": "step",
                        "label": event.get("ui_card").and_then(Value::as_str).unwrap_or(""),
                        "event": event.clone(),
                    }));
                }
            }
        }
    }
    to_json_string(&Value::Array(rows))
}

/// Whether a JSON value is exactly the number zero, as `=== 0` read it.
fn ops_is_zero(value: Option<&Value>) -> bool {
    value.and_then(Value::as_f64) == Some(0.0)
}

/// The closed seven-key empty-state selection, or nothing when there is content to show.
#[wasm_bindgen]
pub fn ops_empty_key_json(input_json: &str) -> Option<String> {
    let input: Value = serde_json::from_str(input_json).unwrap_or(Value::Null);
    let flag = |key: &str| js_truthy(input.get(key));
    let calls_zero = ops_is_zero(input.get("calls"));
    let key = if !flag("readable") {
        "E3"
    } else if ops_is_zero(input.get("sessions")) {
        "E7"
    } else if flag("filterActive") && calls_zero {
        "E5"
    } else if calls_zero && flag("reportedOnly") {
        "E2"
    } else if calls_zero {
        "E1"
    } else if !flag("managedChrome") {
        "E6"
    } else if flag("capReached") {
        "E4"
    } else {
        return None;
    };
    Some(key.to_string())
}

/// A conservative first-paint row height until the real element height has been measured:
/// a step card is tall, a session header taller than the rest.
#[wasm_bindgen]
pub fn ops_row_height_json(row_json: &str) -> f64 {
    let row: Value = serde_json::from_str(row_json).unwrap_or(Value::Null);
    ops_estimate_height(&row)
}

/// The height estimate above, over an already-parsed row (the windowing below reuses it).
fn ops_estimate_height(row: &Value) -> f64 {
    if row.get("kind").and_then(Value::as_str) == Some("step") {
        return 96.0;
    }
    if row.get("level").and_then(Value::as_f64) == Some(0.0) {
        30.0
    } else {
        24.0
    }
}

// ── Ops virtual windowing decisions (the second-cut pure halves of opsMerge.ts) ──────────────
//
// Fixed-height and variable-height window math are decided here: which rows are mounted for a
// scroll position and viewport, and the pixel spacers above and below them. Rows cross as
// JSON values and measured heights as a key→number record; the ResizeObserver that measures
// them and the DOM scroll reads stay with the caller, and first-paint estimates reuse the
// first cut's `ops_estimate_height`. Only the bounds cross this seam (as with the session
// spine): the shell slices its own row objects, so row identity survives the trip. Scroll
// metrics are the finite numbers the DOM reports;
// the JS `Math.max`/`Math.min`/slice semantics below mirror the old code at those edges.

/// JS `Math.max`: a NaN operand makes the result NaN, never the other operand.
fn ops_js_max(left: f64, right: f64) -> f64 {
    if left.is_nan() || right.is_nan() {
        f64::NAN
    } else {
        left.max(right)
    }
}

/// JS `Math.min`: a NaN operand makes the result NaN.
fn ops_js_min(left: f64, right: f64) -> f64 {
    if left.is_nan() || right.is_nan() {
        f64::NAN
    } else {
        left.min(right)
    }
}

/// Windowed rendering at a fixed row height: only the visible rows plus overscan are ever
/// mounted. A non-positive row height falls back to 28 px, as it did.
#[wasm_bindgen]
pub fn ops_virtual_window_json(
    rows_json: &str,
    scroll_top: f64,
    viewport_height: f64,
    row_height: f64,
    overscan: f64,
) -> String {
    let rows: Vec<Value> = match serde_json::from_str::<Value>(rows_json) {
        Ok(Value::Array(rows)) => rows,
        _ => Vec::new(),
    };
    let safe_row = if row_height > 0.0 { row_height } else { 28.0 };
    let top = ops_js_max(0.0, scroll_top);
    let start = ops_js_max(0.0, (top / safe_row).floor() - overscan);
    let visible = (ops_js_max(0.0, viewport_height) / safe_row).ceil() + overscan * 2.0;
    let end = ops_js_min(rows.len() as f64, start + visible);
    to_json_string(&json!({
        "start": start,
        "end": end,
        "total": rows.len(),
    }))
}

/// Variable-height windowing: real heights (measured by the caller) replace the estimates,
/// offsets accumulate from those heights, and the mounted window is the rows the pixel
/// budget spans — `overscan_px` is a pixel budget, not a row count. A measured height that
/// is absent, zero, negative or NaN reads as no measurement and takes the estimate.
#[wasm_bindgen]
pub fn ops_virtual_window_heights_json(
    rows_json: &str,
    scroll_top: f64,
    viewport_height: f64,
    heights_json: &str,
    overscan_px: f64,
) -> String {
    let rows: Vec<Value> = match serde_json::from_str::<Value>(rows_json) {
        Ok(Value::Array(rows)) => rows,
        _ => Vec::new(),
    };
    let heights: Value = serde_json::from_str(heights_json).unwrap_or(Value::Null);
    let mut offsets: Vec<f64> = vec![0.0];
    for row in &rows {
        let key = row.get("key").and_then(Value::as_str).unwrap_or("");
        let measured = heights.get(key).and_then(Value::as_f64);
        let height = match measured {
            Some(value) if value > 0.0 => value,
            _ => ops_estimate_height(row),
        };
        let next = offsets.last().copied().unwrap_or(0.0) + height;
        offsets.push(next);
    }
    let total = offsets[rows.len()];
    let top = ops_js_max(0.0, scroll_top - overscan_px);
    let bottom = ops_js_min(
        total,
        scroll_top + ops_js_max(0.0, viewport_height) + overscan_px,
    );
    let mut start = 0;
    while start < rows.len() && offsets[start + 1] <= top {
        start += 1;
    }
    let mut end = start;
    while end < rows.len() && offsets[end] < bottom {
        end += 1;
    }
    let top_px = offsets[start];
    let bottom_px = ops_js_max(0.0, total - offsets[end]);
    to_json_string(&json!({
        "start": start,
        "end": end,
        "total": rows.len(),
        "topPx": top_px,
        "bottomPx": bottom_px,
    }))
}

// ── Terminal tab decisions (the pure decisions of terminalTabs.ts) ───────────────────────────
//
// What a tab says, what the rename field means and which tabs a rename lands on are decided
// here. The label's age spelling is the format family's (wasm `compact_age`), computed by
// the seam from the page clock and handed over — this code decides only which branch speaks.
// The rename decision returns per-tab match flags only: the seam applies them to its own
// tab objects, so untouched tabs keep their identity and a missing key still copies the list.

/// What a tab says: the operator's name when there is one, otherwise the kind and the
/// session's age as the seam spelled it, otherwise only the kind — a missing start is not a
/// licence to invent an age.
#[wasm_bindgen]
pub fn terminal_tab_label_json(tab_json: &str, age_spelling: Option<String>) -> String {
    let tab: Value = serde_json::from_str(tab_json).unwrap_or(Value::Null);
    if let Some(Value::String(title)) = tab.get("title") {
        return title.clone();
    }
    let kind = tab.get("kind").and_then(Value::as_str).unwrap_or("");
    match age_spelling {
        Some(age) => format!("{kind} · {age}"),
        None => kind.to_string(),
    }
}

/// JS whitespace for the rename field: the crate's `\s` set plus U+FEFF, which JS `\s` and
/// `trim` also count (the crate helper predates that edge and leaves it to this local check).
fn terminal_is_space(char: char) -> bool {
    is_js_whitespace(char) || char == '\u{feff}'
}

/// What the rename field means: trimmed, runs collapsed to one space, empty means no custom
/// title, at most 60 code points (never a sliced surrogate pair).
#[wasm_bindgen]
pub fn terminal_title_from_input_json(value: &str) -> Option<String> {
    let mut collapsed = String::new();
    let mut pending_space = false;
    let mut seen_any = false;
    for char in value.chars() {
        if terminal_is_space(char) {
            if seen_any {
                pending_space = true;
            }
        } else {
            if pending_space {
                collapsed.push(' ');
                pending_space = false;
            }
            collapsed.push(char);
            seen_any = true;
        }
    }
    if collapsed.is_empty() {
        None
    } else {
        Some(collapsed.chars().take(60).collect())
    }
}

/// Which tabs a rename lands on: per-tab match flags for the key, applied by the seam to its
/// own tab objects so untouched tabs keep their identity.
#[wasm_bindgen]
pub fn terminal_rename_decision_json(tabs_json: &str, key: &str) -> String {
    let tabs: Vec<Value> = match serde_json::from_str::<Value>(tabs_json) {
        Ok(Value::Array(values)) => values,
        _ => Vec::new(),
    };
    let flags: Vec<Value> = tabs
        .iter()
        .map(|tab| json!(tab.get("key").and_then(Value::as_str) == Some(key)))
        .collect();
    to_json_string(&Value::Array(flags))
}

// ── Typed-text decision (the pure decision of terminalInput.ts) ──────────────────────────────
//
// What a person typed in one `terminal.write`: xterm sends focus reports and cursor/function
// keys through the same `onData` as keystrokes, and a sequence's final byte is printable, so
// each ANSI sequence must be removed whole before the remainder is judged. The scanner mirrors
// the old regex alternative by alternative — CSI, SS3, OSC, the other string controls, any
// other escape — with the same leftmost, first-alternative-wins rule, so an incomplete CSI
// falls back to the generic escape exactly where the regex did. The last-line card and the
// activity rail keep reading the same evidence through this one decision.

/// The end of the escape sequence starting at `chars[start]` (an ESC), per the old regex's
/// alternative order. The generic-escape alternative always matches, so this never fails.
fn terminal_escape_end(chars: &[char], start: usize) -> usize {
    let n = chars.len();
    let at = |index: usize| chars.get(index).copied();
    let in_range = |char: char, low: char, high: char| (low..=high).contains(&char);
    // CSI: ESC [ parameters intermediates final.
    if at(start + 1) == Some('[') {
        let mut index = start + 2;
        while index < n && in_range(chars[index], '0', '?') {
            index += 1;
        }
        while index < n && in_range(chars[index], ' ', '/') {
            index += 1;
        }
        if index < n && in_range(chars[index], '@', '~') {
            return index + 1;
        }
    }
    // SS3: ESC O final.
    if at(start + 1) == Some('O') {
        if let Some(fin) = at(start + 2) {
            if in_range(fin, '@', '~') {
                return start + 3;
            }
        }
    }
    // OSC: ESC ] content, closed by BEL or ST when present.
    if at(start + 1) == Some(']') {
        let mut index = start + 2;
        while index < n && chars[index] != '\u{7}' && chars[index] != '\u{1b}' {
            index += 1;
        }
        return terminal_string_end(chars, index, true);
    }
    // DCS/SOS/PM/APC: ESC then one of P X ^ _, content closed by ST when present.
    if matches!(at(start + 1), Some('P' | 'X' | '^' | '_')) {
        let mut index = start + 2;
        while index < n && chars[index] != '\u{1b}' {
            index += 1;
        }
        return terminal_string_end(chars, index, false);
    }
    // Any other escape: intermediates, then one final byte when there is one.
    let mut index = start + 1;
    while index < n && in_range(chars[index], ' ', '/') {
        index += 1;
    }
    if index < n && in_range(chars[index], '@', '~') {
        index += 1;
    }
    index
}

/// Consume an optional string terminator (BEL for OSC, ST for every string control) at `index`.
fn terminal_string_end(chars: &[char], index: usize, bel_closes: bool) -> usize {
    if bel_closes && chars.get(index) == Some(&'\u{7}') {
        return index + 1;
    }
    if chars.get(index) == Some(&'\u{1b}') && chars.get(index + 1) == Some(&'\\') {
        return index + 2;
    }
    index
}

/// What a person typed in one `terminal.write`, or null when the write carried no keystroke:
/// the text left after removing every escape sequence, kept whole (a trailing Enter stays)
/// when anything in it is outside the C0/C1 control ranges. A space is a keystroke.
#[wasm_bindgen]
pub fn terminal_typed_text_json(input: &str) -> Option<String> {
    let chars: Vec<char> = input.chars().collect();
    let mut text = String::new();
    let mut index = 0;
    while index < chars.len() {
        if chars[index] == '\u{1b}' {
            index = terminal_escape_end(&chars, index);
        } else {
            text.push(chars[index]);
            index += 1;
        }
    }
    let typed = text.chars().any(|char| {
        !('\u{0}'..='\u{1f}').contains(&char) && !('\u{7f}'..='\u{9f}').contains(&char)
    });
    if typed {
        Some(text)
    } else {
        None
    }
}

// ── Run honesty decisions (the pure decisions of runHonesty.ts) ──────────────────────────────
//
// The one place the console says what a run answer does not prove. Every sentence is fixed
// copy from the one contract in `device/run-limits/v1.json` (dedupe=durable512,
// exit=supervisor, worker=typedRefusal at this base) — no command, argument, run id, path,
// token or output is ever inserted, so no caller can turn a recovery hint into a second
// output channel or a blind-retry instruction. The TS const tables stay as the parity
// surface the contract gate reads; the state-to-caveat mapping lives here.

const RUN_LIMIT_ACCEPTED: &str = "The device accepted this run in memory for this boot only; the answer is not exit-durable, and the result is not recorded until you observe a terminal status or a history row.";
const RUN_LIMIT_UNKNOWN: &str = "The result is not confirmed: it is never a success, a failure, or a zero exit, and no exit code has been verified. Do not run it again to find out; check the run id instead.";
const RUN_LIMIT_REPLAYED: &str = "A replay names the original run but carries no exit code; it is not a new result and adds no exit fact.";
const RUN_LIMIT_FINAL_RECORD: &str = "A finished record lives in runs.get on this run id; until you see that row, nothing here is a durable result.";
const RUN_LIMIT_DEDUPE: &str = "Dedupe is a bounded 512-row digest ledger on the device: after the oldest rows are evicted, a retry can still start a second process with side effects.";
const RUN_LIMIT_EXIT: &str = "A graceful device stop drains the worker within a bounded deadline and closes an unfinished run as interrupted with no exit code; a forced exit or a deadline overrun can still leave only an interrupted record, never an observed success, and writes already made are not undone.";
const RUN_LIMIT_WORKER: &str = "If the worker thread cannot be created, the device stops the child and refuses the call; no accepted answer is returned without an owning worker.";

/// The limitation a state still carries, or "" once an observed result needs no caveat.
#[wasm_bindgen]
pub fn run_limitation_json(state: &str) -> String {
    match state {
        "accepted" => RUN_LIMIT_ACCEPTED.to_string(),
        "unknown" => RUN_LIMIT_UNKNOWN.to_string(),
        "no_such_run" => RUN_LIMIT_FINAL_RECORD.to_string(),
        _ => String::new(),
    }
}

/// The same limitations at full length, in one stable order: the state's own sentence first
/// (`unknown` alone adds the replay sentence), then dedupe, exit and worker. Observed
/// results carry no caveat.
#[wasm_bindgen]
pub fn run_limit_detail_json(state: &str) -> String {
    if state == "succeeded" || state == "failed" {
        return String::new();
    }
    let mut parts: Vec<&str> = Vec::new();
    match state {
        "accepted" => parts.push(RUN_LIMIT_ACCEPTED),
        "unknown" => parts.push(RUN_LIMIT_UNKNOWN),
        "no_such_run" => parts.push(RUN_LIMIT_FINAL_RECORD),
        _ => {}
    }
    if state == "unknown" {
        parts.push(RUN_LIMIT_REPLAYED);
    }
    parts.extend([RUN_LIMIT_DEDUPE, RUN_LIMIT_EXIT, RUN_LIMIT_WORKER]);
    parts.join(" ")
}

// ── Ops clock decisions (the pure decisions of opsTime.ts) ───────────────────────────────────
//
// The one O1 clock. A time is never printed bare: it always names its zone, `UTC` when the
// machine runs in UTC and `local` otherwise. The local readings themselves — the hour/minute/
// second components and the zone offset, DST edges included — are platform facts only the
// page's `Date` can give, so the seam hands them over and this code decides the label and
// spells the padded `HH:MM:SS` exactly as the old string concatenation did.

/// The zone a `getTimezoneOffset()` reading names: exactly 0 only when local time IS UTC.
fn ops_zone_label(offset_minutes: f64) -> &'static str {
    if offset_minutes == 0.0 {
        "UTC"
    } else {
        "local"
    }
}

/// One clock component, zero-padded to two characters the way `padStart(2, "0")` spelled the
/// JS number (an invalid Date's NaN components stay "NaN").
fn ops_pad2(value: f64) -> String {
    let spelled = js_number_string(value);
    if spelled.chars().count() < 2 {
        format!("0{spelled}")
    } else {
        spelled
    }
}

/// Which zone an offset reading names.
#[wasm_bindgen]
pub fn ops_zone_json(offset_minutes: f64) -> String {
    ops_zone_label(offset_minutes).to_string()
}

/// The local clock reading with its zone named, from the components and offset the seam read.
#[wasm_bindgen]
pub fn ops_clock_json(hours: f64, minutes: f64, seconds: f64, offset_minutes: f64) -> String {
    format!(
        "{}:{}:{} {}",
        ops_pad2(hours),
        ops_pad2(minutes),
        ops_pad2(seconds),
        ops_zone_label(offset_minutes)
    )
}

/// A lease is a duration, not a timestamp: whole seconds read as `30 s`, anything else as
/// milliseconds, with JS number spelling on both sides.
#[wasm_bindgen]
pub fn ops_lease_text_json(ms: f64) -> String {
    if ms > 0.0 && ms % 1000.0 == 0.0 {
        format!("{} s", js_number_string(ms / 1000.0))
    } else {
        format!("{} ms", js_number_string(ms))
    }
}

// ── Terminal write batcher decisions (the pure rulings of terminalWriteBatcher.ts) ──────────
//
// The batcher sends terminal input as one MCP call without letting a slow link stack
// keystrokes behind it: the first chunk goes out at once (no timer — it bought latency, not
// merges), and anything typed while it is on the wire is accumulated and sent as one call
// when it lands. The buffer, the in-flight promise and the timers-that-are-not-there stay
// in the shell; the two rulings over its flags — start the next write or note that one is
// owed, never two at once, and kick again after a drain when more arrived — are decided here.

/// The kick ruling from the flags the pump already holds: a write on the wire means this one
/// is owed (`pending`); nothing buffered means nothing to do (`idle`); otherwise the buffered
/// text starts now and no further write is owed (`start`).
#[wasm_bindgen]
pub fn terminal_batcher_kick_json(has_buffered: bool, in_flight: bool) -> String {
    if in_flight {
        "pending".to_string()
    } else if !has_buffered {
        "idle".to_string()
    } else {
        "start".to_string()
    }
}

/// After a drain completes, kick again exactly when a flush was asked for during the flight
/// or more text arrived behind it.
#[wasm_bindgen]
pub fn terminal_batcher_after_drain_json(pending: bool, has_buffered: bool) -> bool {
    pending || has_buffered
}

// ── Terminal pump pure helpers (terminalStream/Output/Transcript) ────────────────────────────
//
// The three pump modules keep their stateful bodies in the shell — EventSource wiring, the
// per-frame queue, the async read-and-retry — and hand over only their pure decisions: the
// stream route with its replay offset, the write slicing that never halves a surrogate pair,
// the two refusal-sentence readings, and the transcript file's fixed assembly. Encoding
// spellings and the export timestamp stay the seam's, as with the surface links.

/// The route the console serves, with the session encoded into its two path segments and the
/// replay offset floored and clamped at zero the way `Math.max`/`Math.floor` spelled it.
#[wasm_bindgen]
pub fn terminal_stream_path_json(
    device_id: &str,
    session_id: &str,
    encoded_device: Option<String>,
    encoded_session: Option<String>,
    from: f64,
) -> String {
    let start = ops_js_max(0.0, from.floor());
    format!(
        "/terminal/{}/{}/stream?from={}",
        encoded_device.as_deref().unwrap_or(device_id),
        encoded_session.as_deref().unwrap_or(session_id),
        js_number_string(start),
    )
}

/// Cut `text` into slices of at most `size` UTF-16 units, moving a boundary back one unit
/// when it would halve a surrogate pair. A non-positive size hands the text back whole, as
/// before. Sizes are the write-slice budget (or tests' small integers): the old loop could
/// not progress on a fractional size below 1 with a pair straddling the cut, so here an empty
/// would-be slice advances one unit instead of hanging — unreachable under that contract.
#[wasm_bindgen]
pub fn terminal_split_slices_json(text: &str, size: f64) -> String {
    if !(size > 0.0) {
        return to_json_string(&json!([text]));
    }
    let units: Vec<u16> = text.encode_utf16().collect();
    let total = units.len() as f64;
    let mut slices: Vec<Value> = Vec::new();
    let mut start: usize = 0;
    while (start as f64) < total {
        let end_float = (start as f64 + size).min(total);
        let mut end = end_float.trunc() as usize;
        if end < units.len() && end > start && (0xdc00..=0xdfff).contains(&units[end]) {
            end -= 1;
        }
        if end == start {
            end = start + 1;
        }
        slices.push(Value::String(String::from_utf16_lossy(&units[start..end])));
        start = end;
    }
    to_json_string(&Value::Array(slices))
}

/// The ASCII digits at `bytes[index..]`, as (their end index, their text), when there is at
/// least one — JS `\d` is ASCII only.
fn terminal_digit_run(bytes: &[u8], index: usize) -> Option<(usize, &str)> {
    let mut end = index;
    while end < bytes.len() && bytes[end].is_ascii_digit() {
        end += 1;
    }
    if end == index {
        return None;
    }
    std::str::from_utf8(&bytes[index..end]).ok().map(|digits| (end, digits))
}

/// The start of the retained output when the sentence is the device's too-old refusal, else
/// null: the first leftmost match of the fixed refusal wording, its number read as JS read it.
#[wasm_bindgen]
pub fn terminal_earliest_cursor_json(sentence: &str) -> Option<f64> {
    let bytes = sentence.as_bytes();
    let lead = b"the cursor ";
    let middle = b" is older than the retained output, which starts at ";
    let mut search = 0;
    while search + lead.len() <= bytes.len() {
        let Some(at) = find_bytes(&bytes[search..], lead) else {
            return None;
        };
        let lead_end = search + at + lead.len();
        if let Some((digits_end, _)) = terminal_digit_run(bytes, lead_end) {
            if bytes[digits_end..].starts_with(middle) {
                if let Some((_, digits)) = terminal_digit_run(bytes, digits_end + middle.len()) {
                    return digits.parse::<f64>().ok();
                }
            }
        }
        search += at + 1;
    }
    None
}

/// The session's end when the sentence is the device's past-the-end refusal, else null.
#[wasm_bindgen]
pub fn terminal_end_cursor_json(sentence: &str) -> Option<f64> {
    let bytes = sentence.as_bytes();
    let lead = b"past the session's end (";
    let mut search = 0;
    while search + lead.len() <= bytes.len() {
        let Some(at) = find_bytes(&bytes[search..], lead) else {
            return None;
        };
        let lead_end = search + at + lead.len();
        if let Some((digits_end, digits)) = terminal_digit_run(bytes, lead_end) {
            if bytes.get(digits_end) == Some(&b')') {
                return digits.parse::<f64>().ok();
            }
        }
        search += at + 1;
    }
    None
}

/// Find a byte needle (all needles here are ASCII, so UTF-8 content cannot false-match).
fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

/// The transcript as one file: what was read, from where, and what the ring no longer has.
/// The export timestamp arrives already spelled by the seam's `Date`; the retained size is
/// handed over as the MiB figure the shell computed from its own constant.
#[wasm_bindgen]
pub fn terminal_transcript_file_json(
    text: &str,
    session: &str,
    exported_iso: &str,
    from: f64,
    to: f64,
    dropped: f64,
    retained_mib: f64,
) -> String {
    let dropped_line = if dropped == 0.0 {
        "dropped: none — the whole session is retained".to_string()
    } else {
        format!(
            "dropped: {} bytes — older output is no longer retained and cannot be recovered",
            js_number_string(dropped)
        )
    };
    format!(
        "Summrise terminal transcript\nsession: {session}\nexported: {exported_iso}\nrange: bytes {}..{} of this session's output\nretained: the machine keeps the newest {} MiB of a session's output\n{dropped_line}\n---\n{text}",
        js_number_string(from),
        js_number_string(to),
        js_number_string(retained_mib),
    )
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

    // ── Recovery line ───────────────────────────────────────────────────────────────────────
    //
    // The same tables the TS dual-run (`recoveryWasm.test.ts`) drives through the wasm boundary
    // and the verbatim pre-migration oracle. Absolute instants are arbitrary anchors: every
    // decision is a difference, so no timezone enters them.

    const HOUR: f64 = 3_600_000.0;
    const MINUTE: f64 = 60_000.0;

    /// The measured CPH shape: the host booted on return, after a 14 h 57 m 59 s boot gap.
    const BACK_BOOT: f64 = 1_790_800_000_000.0;
    const PREVIOUS_BOOT: f64 = BACK_BOOT - (14.0 * HOUR + 57.0 * MINUTE + 59_000.0);

    fn recovery(device: Value, console_started_at: Option<f64>) -> Value {
        recovery_story_value(&device, console_started_at, 0.0)
    }

    fn cph() -> Value {
        json!({
            "last_frame_ms": BACK_BOOT + 1_000.0,
            "host": {
                "uptime_s": 5,
                "restarts": [
                    { "at_ms": BACK_BOOT + 44.0 * MINUTE, "version": "0.3.292" },
                    { "at_ms": BACK_BOOT, "version": "0.3.289" },
                    { "at_ms": PREVIOUS_BOOT, "version": "0.3.289" }
                ]
            }
        })
    }

    #[test]
    fn recovery_states_the_console_pairs_duration_and_prefers_it() {
        let back_at = 1_790_700_000_000.0;
        let pair = json!({ "last_outage": { "away_ms": 41.0 * MINUTE, "back_at_ms": back_at } });
        assert_eq!(
            recovery(pair.clone(), Some(back_at + HOUR)),
            json!({ "kind": "outage", "title_ms": back_at, "source": "console", "away_ms": 41.0 * MINUTE })
        );
        // The pair wins over the journal even when the journal would name a longer gap.
        let mut both = cph();
        both["last_outage"] = json!({ "away_ms": 41.0 * MINUTE, "back_at_ms": back_at });
        assert_eq!(
            recovery(both, Some(back_at + HOUR)),
            json!({ "kind": "outage", "title_ms": back_at, "source": "console", "away_ms": 41.0 * MINUTE })
        );
    }

    #[test]
    fn recovery_keeps_the_served_source_and_the_floor_boundary() {
        let back_at = 1_790_700_000_000.0;
        assert_eq!(
            recovery(
                json!({ "last_outage": { "away_ms": 41.0 * MINUTE, "back_at_ms": back_at, "source": "device" } }),
                Some(back_at + HOUR)
            ),
            json!({ "kind": "outage", "title_ms": back_at, "source": "device", "away_ms": 41.0 * MINUTE })
        );
        // Exactly the floor is a recovery; one millisecond under it is a blip.
        assert_eq!(
            recovery(json!({ "last_outage": { "away_ms": RECOVERY_FLOOR_MS, "back_at_ms": back_at } }), None),
            json!({ "kind": "outage", "title_ms": back_at, "source": "console", "away_ms": RECOVERY_FLOOR_MS })
        );
        assert_eq!(
            recovery(
                json!({ "last_outage": { "away_ms": RECOVERY_FLOOR_MS - 1.0, "back_at_ms": back_at } }),
                None
            ),
            Value::Null
        );
    }

    #[test]
    fn recovery_withholds_a_gap_the_console_restarted_inside() {
        let back_at = 1_790_700_000_000.0;
        let away = 41.0 * MINUTE;
        let pair = json!({ "last_outage": { "away_ms": away, "back_at_ms": back_at, "source": "device" } });
        // Half-way through the silence: part of it is the console's own downtime.
        assert_eq!(
            recovery(pair.clone(), Some(back_at - away / 2.0)),
            json!({ "kind": "restart", "title_ms": back_at, "source": "device" })
        );
        // A console that started exactly at the return missed the silence too.
        assert_eq!(
            recovery(pair, Some(back_at)),
            json!({ "kind": "restart", "title_ms": back_at, "source": "device" })
        );
        // Started after the return, or the read failed: the pair can be stated.
        assert_eq!(
            recovery(
                json!({ "last_outage": { "away_ms": away, "back_at_ms": back_at } }),
                Some(back_at + 1.0)
            )["kind"],
            json!("outage")
        );
        assert_eq!(
            recovery(json!({ "last_outage": { "away_ms": away, "back_at_ms": back_at } }), None)["kind"],
            json!("outage")
        );
    }

    #[test]
    fn recovery_draws_nothing_without_a_usable_pair() {
        assert_eq!(recovery(Value::Null, None), Value::Null);
        assert_eq!(recovery(json!({}), None), Value::Null);
        // A blip is not a recovery.
        assert_eq!(
            recovery(json!({ "last_outage": { "away_ms": 2_000.0, "back_at_ms": 1_790_700_000_000.0 } }), None),
            Value::Null
        );
        // An unusable moment (the page's NaN becomes null across JSON).
        assert_eq!(
            recovery(json!({ "last_outage": { "away_ms": 41.0 * MINUTE, "back_at_ms": null } }), None),
            Value::Null
        );
        // A non-positive duration falls through to the journal, which has none here.
        assert_eq!(
            recovery(json!({ "last_outage": { "away_ms": -1_000.0, "back_at_ms": 1_790_700_000_000.0 } }), None),
            Value::Null
        );
        // A string is not a number the old code accepted.
        assert_eq!(
            recovery(json!({ "last_outage": { "away_ms": "2460000", "back_at_ms": 1_790_700_000_000.0 } }), None),
            Value::Null
        );
    }

    #[test]
    fn recovery_reads_the_boot_journal_and_names_it() {
        assert_eq!(
            recovery(cph(), Some(BACK_BOOT + HOUR)),
            json!({ "kind": "journal", "title_ms": BACK_BOOT, "source": "journal", "gap_ms": BACK_BOOT - PREVIOUS_BOOT })
        );
    }

    #[test]
    fn recovery_withholds_the_journals_gap_when_the_console_restarted_inside_it() {
        assert_eq!(
            recovery(cph(), Some(PREVIOUS_BOOT + MINUTE)),
            json!({ "kind": "restart", "title_ms": BACK_BOOT, "source": "journal" })
        );
    }

    #[test]
    fn recovery_does_not_read_an_ordinary_app_restart_as_the_machines_boot() {
        // The host has been up 45 minutes and the newest boot is the app's update restart 44
        // minutes after it: not the boot the frame's uptime names.
        assert_eq!(
            recovery(
                json!({
                    "last_frame_ms": BACK_BOOT + 44.0 * MINUTE + MINUTE,
                    "host": {
                        "uptime_s": (44.0 * MINUTE + MINUTE) / 1000.0,
                        "restarts": [
                            { "at_ms": BACK_BOOT + 44.0 * MINUTE },
                            { "at_ms": BACK_BOOT - 3.0 * HOUR }
                        ]
                    }
                }),
                Some(BACK_BOOT + HOUR)
            ),
            Value::Null
        );
    }

    #[test]
    fn recovery_draws_no_gap_under_the_floor_or_with_no_earlier_boot() {
        assert_eq!(
            recovery(
                json!({
                    "last_frame_ms": BACK_BOOT + 1_000.0,
                    "host": {
                        "uptime_s": 1,
                        "restarts": [
                            { "at_ms": BACK_BOOT },
                            { "at_ms": BACK_BOOT - 2.0 * MINUTE }
                        ]
                    }
                }),
                Some(BACK_BOOT + HOUR)
            ),
            Value::Null
        );
        assert_eq!(
            recovery(
                json!({
                    "last_frame_ms": BACK_BOOT + 1_000.0,
                    "host": { "uptime_s": 1, "restarts": [{ "at_ms": BACK_BOOT }] }
                }),
                Some(BACK_BOOT + HOUR)
            ),
            Value::Null
        );
    }

    #[test]
    fn recovery_requires_a_frame_uptime_and_journal() {
        assert_eq!(recovery(json!({ "host": { "restarts": cph()["host"]["restarts"] } }), None), Value::Null);
        assert_eq!(recovery(json!({ "host": { "uptime_s": 5 } }), None), Value::Null);
        assert_eq!(recovery(json!({ "host": null }), None), Value::Null);
        // A negative uptime is not a machine uptime.
        assert_eq!(
            recovery(
                json!({
                    "last_frame_ms": BACK_BOOT,
                    "host": {
                        "uptime_s": -5,
                        "restarts": [
                            { "at_ms": BACK_BOOT },
                            { "at_ms": PREVIOUS_BOOT }
                        ]
                    }
                }),
                Some(BACK_BOOT + HOUR)
            ),
            Value::Null
        );
    }

    #[test]
    fn recovery_uses_the_shells_clock_when_the_row_has_no_frame() {
        // now_ms is the reference: the host boot is now - 100 s, so the entry at it is the boot.
        let now = 1_790_800_000_000.0;
        let host_boot = now - 100_000.0;
        assert_eq!(
            recovery_story_value(
                &json!({
                    "host": {
                        "uptime_s": 100,
                        "restarts": [
                            { "at_ms": host_boot + 44.0 * MINUTE },
                            { "at_ms": host_boot },
                            { "at_ms": host_boot - 10.0 * MINUTE }
                        ]
                    }
                }),
                Some(now + HOUR),
                now
            ),
            json!({ "kind": "journal", "title_ms": host_boot, "source": "journal", "gap_ms": 10.0 * MINUTE })
        );
    }

    #[test]
    fn recovery_json_boundary_fails_closed() {
        assert_eq!(recovery_story_json("null", None, 0.0), "null");
        assert_eq!(
            recovery_story_json(r#"{"last_outage":{"away_ms":2,"back_at_ms":3}}"#, None, 0.0),
            "null"
        );
        // Unparseable text is treated as no row, never as a proven gap.
        assert_eq!(recovery_story_json("not json", None, 0.0), "null");
        let answered: Value = serde_json::from_str(&recovery_story_json(
            r#"{"last_outage":{"away_ms":300000,"back_at_ms":1790700000000}}"#,
            None,
            0.0,
        ))
        .unwrap();
        assert_eq!(
            answered,
            json!({ "kind": "outage", "title_ms": 1_790_700_000_000.0, "source": "console", "away_ms": 300_000.0 })
        );
    }

    // ── Activity channel buckets ─────────────────────────────────────────────────────────────
    //
    // The same tables the TS dual-run (`activitySummaryWasm.test.ts`) drives through the wasm
    // boundary and the verbatim pre-migration oracle.

    #[test]
    fn activity_boundary_and_poll_are_not_calls() {
        assert!(!channel_boundary(None));
        assert!(!channel_boundary(Some("mcp")));
        assert!(channel_boundary(Some("device.left")));
        assert!(channel_boundary(Some("device.joined")));
        assert!(poll_line(Some("poll")));
        assert!(!poll_line(Some("mcp")));
        assert!(!poll_line(None));
    }

    #[test]
    fn activity_client_call_reads_the_caller_then_the_token() {
        // The caller's own word wins.
        assert!(client_call(Some("client"), false, None, Some("mcp"), None));
        assert!(!client_call(Some("console"), true, None, Some("mcp"), None));
        // A caller-less line is proven by a token, or by the machine's loopback door (round 13).
        assert!(client_call(None, true, None, Some("mcp"), None));
        assert!(!client_call(None, false, None, Some("mcp"), None));
        assert!(client_call(None, false, None, Some("mcp"), Some("loopback")));
        assert!(!client_call(None, false, None, Some("mcp"), Some("panel")));
        // A boundary and a failed poll are in no bucket, whatever else they say.
        assert!(!client_call(
            Some("client"),
            true,
            Some("device.left"),
            Some("mcp"),
            None
        ));
        assert!(!client_call(Some("client"), true, None, Some("poll"), None));
    }

    #[test]
    fn activity_console_read_and_unattributed_are_disjoint() {
        assert!(console_read(Some("console"), Some("mcp"), None));
        assert!(!console_read(Some("console"), Some("poll"), None));
        assert!(!console_read(
            Some("console"),
            Some("mcp"),
            Some("device.joined")
        ));
        assert!(!console_read(Some("client"), Some("mcp"), None));
        assert!(!console_read(None, Some("mcp"), None));

        assert!(unattributed_line(None, false, None, Some("mcp"), None));
        assert!(!unattributed_line(None, true, None, Some("mcp"), None));
        assert!(!unattributed_line(
            Some("client"),
            false,
            None,
            Some("mcp"),
            None
        ));
        assert!(!unattributed_line(
            Some("console"),
            false,
            None,
            Some("mcp"),
            None
        ));
        assert!(!unattributed_line(None, false, None, Some("poll"), None));
        assert!(!unattributed_line(
            None,
            false,
            Some("device.left"),
            Some("mcp"),
            None
        ));
    }

    #[test]
    fn activity_audit_failed_reads_status_ok_and_jsonrpc() {
        assert!(!audit_failed(200.0, Some(true), None));
        assert!(audit_failed(400.0, None, None));
        assert!(audit_failed(399.0, Some(false), None));
        assert!(audit_failed(200.0, None, Some("jsonrpc error -32002")));
        assert!(!audit_failed(200.0, None, Some("a tool refused")));
    }

    #[test]
    fn activity_counts_splits_a_day_into_the_four_buckets() {
        let start = 1_000.0;
        let lines = vec![
            // Yesterday's row: the header counts today, not the window's whole span.
            json!({ "ts_ms": 999.0, "kind": "mcp", "status": 200, "caller": "client", "tool": "a" }),
            json!({ "ts_ms": 1_000.0, "kind": "mcp", "status": 200, "caller": "client", "tool": "b" }),
            json!({ "ts_ms": 1_001.0, "kind": "mcp", "status": 500, "caller": "client", "tool": "c" }),
            json!({ "ts_ms": 1_002.0, "kind": "mcp", "status": 200, "token_id": "t", "tool": "d" }),
            json!({ "ts_ms": 1_003.0, "kind": "mcp", "status": 200, "caller": "console", "tool": "e" }),
            json!({ "ts_ms": 1_004.0, "kind": "poll", "status": 504, "caller": "console", "tool": "p" }),
            json!({ "ts_ms": 1_005.0, "kind": "mcp", "status": 200, "tool": "f" }),
            json!({ "ts_ms": 1_006.0, "kind": "device", "status": 200, "caller": "console", "tool": "device.left" }),
            json!({ "ts_ms": 1_007.0, "kind": "mcp", "status": 200, "detail": "jsonrpc error -1", "tool": "g" }),
        ];
        assert_eq!(
            activity_counts(&lines, start),
            json!({
                "client": 3,
                "clientFailed": 1,
                "console": 1,
                "consoleFailed": 0,
                "poll": 1,
                "pollFailed": 1,
                "unattributed": 2,
                "unattributedFailed": 1,
            })
        );
    }

    #[test]
    fn activity_counts_json_fails_closed_on_text_that_is_not_a_window() {
        let empty = json!({
            "client": 0,
            "clientFailed": 0,
            "console": 0,
            "consoleFailed": 0,
            "poll": 0,
            "pollFailed": 0,
            "unattributed": 0,
            "unattributedFailed": 0,
        })
        .to_string();
        assert_eq!(activity_counts_json("not json", 0.0), empty);
        assert_eq!(activity_counts_json("null", 0.0), empty);
        // A null token_id is no token; a string one is.
        let counted: Value = serde_json::from_str(&activity_counts_json(
            r#"[{"ts_ms":1,"kind":"mcp","status":200,"token_id":null},{"ts_ms":1,"kind":"mcp","status":200,"token_id":"t"}]"#,
            0.0,
        ))
        .unwrap();
        assert_eq!(counted["unattributed"], json!(1));
        assert_eq!(counted["client"], json!(1));
    }

    // ── Join marks ───────────────────────────────────────────────────────────────────────────
    //
    // The same tables the TS dual-run (`joinMarksWasm.test.ts`) drives through the wasm boundary
    // and the verbatim pre-migration oracle.

    fn join_line(trace: Option<&str>, kind: &str) -> Value {
        json!({ "ts_ms": 1, "kind": kind, "status": 200, "tool": "files.read", "trace": trace })
    }

    #[test]
    fn join_traces_keeps_the_calls_own_traces_in_order_and_caps() {
        let lines = vec![
            join_line(Some("console-1"), "mcp"),
            join_line(Some("console-2"), "mcp"),
            join_line(Some("console-1"), "mcp"),
            join_line(Some("console-1"), "grant"),
            join_line(Some(""), "mcp"),
            join_line(None, "mcp"),
            join_line(Some("console-9"), "mcp"),
        ];
        assert_eq!(
            join_traces(&lines, 128),
            vec!["console-1", "console-2", "console-9"]
        );
        // The bound is the console's: the kept half is the half on screen, newest first.
        let many: Vec<Value> = (0..150)
            .map(|index| join_line(Some(&format!("t-{index}")), "mcp"))
            .collect();
        let capped = join_traces(&many, 128);
        assert_eq!(capped.len(), 128);
        assert_eq!(capped[0], "t-0");
        assert_eq!(capped[127], "t-127");
    }

    #[test]
    fn join_kind_never_turns_a_missing_answer_into_console() {
        assert_eq!(join_kind_value(&Value::Null, "a"), "unknown");
        assert_eq!(
            join_kind_value(&json!({ "unknown": true, "journal": true }), "a"),
            "unknown"
        );
        assert_eq!(join_kind_value(&json!({ "journal": false }), "a"), "unknown");
        assert_eq!(
            join_kind_value(&json!({ "journal": true, "joined": ["a"] }), "a"),
            "one"
        );
        assert_eq!(
            join_kind_value(&json!({ "journal": true, "missing": ["a"] }), "a"),
            "console"
        );
        assert_eq!(
            join_kind_value(&json!({ "journal": true, "missing": ["a"], "bounded": true }), "a"),
            "unknown"
        );
        // Presence is proof wherever the scan met it; only the negative is weakened by the bound.
        assert_eq!(
            join_kind_value(&json!({ "journal": true, "joined": ["a"], "bounded": true }), "a"),
            "one"
        );
        assert_eq!(join_kind_value(&json!({ "journal": true }), "a"), "unknown");
    }

    #[test]
    fn join_counts_tallies_each_kind_and_the_asked_total() {
        let traces = json!(["a", "b", "c", "d"]);
        let kinds = json!({ "a": "one", "b": "console", "c": "unknown" });
        assert_eq!(
            join_counts(traces.as_array().unwrap(), &kinds),
            json!({ "one": 1, "console": 1, "unknown": 2, "asked": 4 })
        );
    }

    #[test]
    fn join_sentence_states_only_what_deviated() {
        assert_eq!(
            join_sentence(
                &json!({ "one": 12, "console": 0, "unknown": 0, "asked": 12 }),
                None
            ),
            None
        );
        assert_eq!(
            join_sentence(
                &json!({ "one": 0, "console": 0, "unknown": 0, "asked": 0 }),
                None
            ),
            None
        );
        assert_eq!(
            join_sentence(
                &json!({ "one": 9, "console": 3, "unknown": 0, "asked": 12 }),
                None
            )
            .unwrap(),
            "3 of these 12 calls are in this console's record only — the machine's journal no longer holds them."
        );
        assert_eq!(
            join_sentence(
                &json!({ "one": 1, "console": 1, "unknown": 0, "asked": 2 }),
                None
            )
            .unwrap(),
            "1 of these 2 calls is in this console's record only — the machine's journal no longer holds it."
        );
        assert_eq!(
            join_sentence(
                &json!({ "one": 4, "console": 0, "unknown": 2, "asked": 6 }),
                None
            )
            .unwrap(),
            "2 were not checked against the machine's journal."
        );
        assert_eq!(
            join_sentence(
                &json!({ "one": 2, "console": 3, "unknown": 1, "asked": 6 }),
                None
            )
            .unwrap(),
            "3 of these 6 calls are in this console's record only — the machine's journal no longer holds them; 1 was not checked against the machine's journal."
        );
        assert_eq!(
            join_sentence(
                &json!({ "one": 0, "console": 1, "unknown": 0, "asked": 1 }),
                None
            )
            .unwrap(),
            "This call is in this console's record only — the machine's journal no longer holds it."
        );
        assert_eq!(
            join_sentence(
                &json!({ "one": 0, "console": 0, "unknown": 1, "asked": 1 }),
                None
            )
            .unwrap(),
            "This call was not checked against the machine's journal."
        );
        assert_eq!(
            join_sentence(
                &json!({ "one": 0, "console": 0, "unknown": 3, "asked": 3 }),
                Some("the machine is not connected")
            )
            .unwrap(),
            "3 were not checked against the machine's journal: the machine is not connected."
        );
        assert_eq!(
            join_sentence(
                &json!({ "one": 0, "console": 0, "unknown": 1, "asked": 1 }),
                Some("the machine did not answer in time")
            )
            .unwrap(),
            "This call was not checked against the machine's journal: the machine did not answer in time."
        );
        // The reason belongs to the unchecked rows, not the rotated ones.
        assert_eq!(
            join_sentence(
                &json!({ "one": 0, "console": 2, "unknown": 0, "asked": 2 }),
                Some("the machine is not connected")
            )
            .unwrap(),
            "2 of these 2 calls are in this console's record only — the machine's journal no longer holds them."
        );
    }

    #[test]
    fn join_json_boundaries_fail_closed() {
        assert_eq!(join_traces_json("not json", 128), "[]");
        assert_eq!(join_kind("not json", "a"), "unknown");
        assert_eq!(join_kind("null", "a"), "unknown");
        assert_eq!(
            join_counts_json("not json", "{}"),
            json!({ "one": 0, "console": 0, "unknown": 0, "asked": 0 }).to_string()
        );
        assert_eq!(join_sentence_json("not json", None), "null");
        assert_eq!(join_sentence_json(r#"{"asked":0}"#, None), "null");
    }

    // ── The start/update story ───────────────────────────────────────────────────────────────
    //
    // The same tables the TS dual-run (`updateStoryWasm.test.ts`) drives through the wasm
    // boundary and the verbatim pre-migration oracle.

    const UPDATE_HOUR: f64 = 3_600_000.0;
    const UPDATE_NOW: f64 = 1_800_000_000_000.0;
    const UPDATE_START: f64 = UPDATE_NOW - 2.0 * UPDATE_HOUR;

    fn update_context() -> Value {
        json!({
            "startedAtMs": UPDATE_START,
            "shownVersion": "0.3.277",
            "nowMs": UPDATE_NOW,
        })
    }

    fn started(update: Value, context: Value) -> Value {
        started_story_value(&update, &context)
    }

    #[test]
    fn update_story_ages_the_start_and_keeps_one_version() {
        // The measured 9VH shape: the start repeats the chip's version, so only its time is drawn.
        assert_eq!(
            started(
                json!({ "current": "0.3.286", "verdict": { "outcome": "ok", "detail": "started 0.3.286" } }),
                json!({ "startedAtMs": UPDATE_NOW - 24.0 * 60_000.0, "shownVersion": "0.3.286", "nowMs": UPDATE_NOW })
            ),
            json!({ "text": "started 24m ago", "title_ms": UPDATE_NOW - 24.0 * 60_000.0 })
        );
        // A differing version is the contradiction the surface must keep.
        assert_eq!(
            started(
                json!({ "verdict": { "detail": "started 0.3.275" } }),
                json!({ "startedAtMs": UPDATE_START, "shownVersion": "0.3.42", "nowMs": UPDATE_NOW })
            )["text"],
            json!("started 0.3.275 · 2h ago")
        );
        // No version to repeat: the start names its own.
        assert_eq!(
            started(
                json!({ "verdict": { "detail": "started 0.3.277" } }),
                json!({ "startedAtMs": UPDATE_START, "shownVersion": null, "nowMs": UPDATE_NOW })
            )["text"],
            json!("started 0.3.277 · 2h ago")
        );
        // A surface whose own column states the version keeps only when.
        assert_eq!(
            started(
                json!({ "verdict": { "detail": "started 0.3.277" } }),
                json!({ "startedAtMs": UPDATE_START, "shownVersion": "0.3.277", "nowMs": UPDATE_NOW, "versionElsewhere": true })
            )["text"],
            json!("2h ago")
        );
    }

    #[test]
    fn update_story_never_attaches_an_answer_to_a_start_it_predates() {
        let start = json!({ "verdict": { "detail": "started 0.3.277" } });
        let mut predating = start.clone();
        predating["last_update"] =
            json!({ "to": "0.3.273", "outcome": "applied", "at_ms": UPDATE_START - 30.0 * 60_000.0 });
        assert_eq!(started(predating, update_context())["text"], json!("started 2h ago"));

        let mut inside = start.clone();
        inside["last_update"] =
            json!({ "to": "0.3.277", "outcome": "applied", "at_ms": UPDATE_NOW - 12.0 * 60_000.0 });
        assert_eq!(
            started(inside, update_context())["text"],
            json!("started 2h ago (updated 12m ago)")
        );

        // The apply that IS the start is one moment, said once.
        let mut the_start = start.clone();
        the_start["last_update"] = json!({ "to": "0.3.277", "outcome": "applied", "at_ms": UPDATE_START });
        assert_eq!(started(the_start, update_context())["text"], json!("started 2h ago"));

        // Without the start's moment the console cannot prove the answer belongs to it.
        let mut unclear = start.clone();
        unclear["last_update"] =
            json!({ "to": "0.3.277", "outcome": "applied", "at_ms": UPDATE_NOW - 12.0 * 60_000.0 });
        assert_eq!(
            started(unclear, json!({ "startedAtMs": null, "shownVersion": "0.3.277", "nowMs": UPDATE_NOW })),
            Value::Null
        );
    }

    #[test]
    fn update_story_keeps_the_devices_own_words() {
        // A refusal the device is making now: the verdict is the updater's sentence, shown alone.
        assert_eq!(
            started(
                json!({
                    "verdict": { "outcome": "needs_attention", "detail": "refused: nothing was installed" },
                    "last_update": { "to": "0.3.278", "outcome": "refused", "at_ms": UPDATE_NOW - 2.0 * 60_000.0 }
                }),
                update_context()
            )["text"],
            json!("refused: nothing was installed")
        );
        // A refusal inside this start is the start's parenthesis.
        assert_eq!(
            started(
                json!({
                    "verdict": { "detail": "started 0.3.277" },
                    "last_update": { "to": "0.3.278", "outcome": "refused", "at_ms": UPDATE_START + UPDATE_HOUR }
                }),
                update_context()
            )["text"],
            json!("started 2h ago (update to 0.3.278 refused)")
        );
        // A rollback names both versions.
        assert_eq!(
            started(
                json!({
                    "verdict": { "detail": "started 0.3.277" },
                    "last_update": { "to": "0.3.278", "outcome": "rolled_back", "at_ms": UPDATE_START + UPDATE_HOUR },
                    "rolled_back_to": "0.3.277"
                }),
                update_context()
            )["text"],
            json!("started 2h ago (update to 0.3.278 rolled back to 0.3.277)")
        );
        // An outcome this console does not know draws no guessed word.
        assert_eq!(
            started(
                json!({
                    "verdict": { "detail": "started 0.3.277" },
                    "last_update": { "to": "0.3.278", "outcome": "superseded", "at_ms": UPDATE_START + UPDATE_HOUR }
                }),
                update_context()
            )["text"],
            json!("started 2h ago")
        );
    }

    #[test]
    fn update_story_ages_an_applied_verdict_and_titles_only_a_start() {
        let applied = json!({
            "verdict": { "detail": "updated to 0.3.277" },
            "last_update": { "to": "0.3.277", "outcome": "applied", "at_ms": UPDATE_NOW - 12.0 * 60_000.0 }
        });
        assert_eq!(
            started(applied.clone(), update_context()),
            json!({ "text": "updated 12m ago", "title_ms": Value::Null })
        );
        // The card states this answer in its own row: the line adds nothing.
        let mut shown = update_context();
        shown["updateShown"] = json!(true);
        assert_eq!(started(applied, shown), Value::Null);
        // No verdict, no line.
        assert_eq!(started(Value::Null, update_context()), Value::Null);
        assert_eq!(started(json!({}), update_context()), Value::Null);
        assert_eq!(
            started(json!({ "verdict": { "detail": "  " } }), update_context()),
            Value::Null
        );
    }

    #[test]
    fn update_channel_prefers_the_journal_and_a_blank_is_not_a_channel() {
        assert_eq!(
            update_channel_value(&json!({
                "host": {
                    "restarts": [{ "at_ms": 1.0, "channel": "canary" }],
                    "update": { "current": { "channel": "stable" } }
                }
            })),
            Some("canary".to_string())
        );
        assert_eq!(
            update_channel_value(&json!({
                "host": {
                    "restarts": [{ "at_ms": 1.0 }],
                    "update": { "current": { "channel": "beta" } }
                }
            })),
            Some("beta".to_string())
        );
        assert_eq!(update_channel_value(&json!({})), None);
        assert_eq!(update_channel_value(&json!({ "host": null })), None);
        assert_eq!(
            update_channel_value(&json!({
                "host": {
                    "restarts": [{ "channel": "   " }],
                    "update": { "current": { "channel": "" } }
                }
            })),
            None
        );
    }

    #[test]
    fn process_start_is_the_newest_journal_entry_or_nothing() {
        assert_eq!(
            process_start_value(&json!({ "host": { "restarts": [{ "at_ms": 5.0 }, { "at_ms": 1.0 }] } })),
            Some(5.0)
        );
        assert_eq!(process_start_value(&json!({ "host": { "restarts": [] } })), None);
        assert_eq!(process_start_value(&json!({ "host": null })), None);
        // A non-positive or unreadable moment is not a start.
        assert_eq!(process_start_value(&json!({ "host": { "restarts": [{ "at_ms": 0.0 }] } })), None);
        assert_eq!(
            process_start_value(&json!({ "host": { "restarts": [{ "at_ms": "5" }] } })),
            None
        );
    }

    // ── The Activity window ─────────────────────────────────────────────────────────────────
    //
    // The same tables the TS dual-run (`activityMergeWasm.test.ts`) drives through the wasm
    // boundary and the verbatim pre-migration oracle.

    fn audit_line(ts_ms: f64, tool: &str, status: f64) -> Value {
        json!({ "ts_ms": ts_ms, "kind": "mcp", "tool": tool, "status": status })
    }

    #[test]
    fn activity_merge_puts_live_first_and_draws_a_repeated_line_once() {
        let audit = vec![
            audit_line(30.0, "terminal.list", 200.0),
            audit_line(20.0, "files.read", 200.0),
        ];
        let live = vec![json!({
            "ts_ms": 30.0,
            "kind": "mcp",
            "tool": "terminal.list",
            "status": 200.0,
            "sentence": "Listed the terminal sessions",
        })];
        let (lines, repeats) = merge_activity_report(&audit, &live);
        assert_eq!(repeats, 1);
        assert_eq!(lines.len(), 2);
        // The live line won the key: it is first and carries the sentence.
        assert_eq!(lines[0]["sentence"], json!("Listed the terminal sessions"));
        assert_eq!(lines[1]["ts_ms"], json!(20.0));

        // Two different calls that share a millisecond are two lines.
        let same_ms = vec![
            json!({ "ts_ms": 10.0, "kind": "mcp", "tool": "files.read", "status": 200.0 }),
            json!({ "ts_ms": 10.0, "kind": "mcp", "tool": "files.write", "status": 200.0 }),
        ];
        assert_eq!(merge_activity_report(&same_ms, &[]).0.len(), 2);
    }

    #[test]
    fn activity_cap_keeps_exactly_the_limit_and_reports_only_a_real_cut() {
        let lines: Vec<Value> = (0..5)
            .map(|index| audit_line(index as f64, "files.read", 200.0))
            .collect();
        let (kept, capped) = cap_activity(lines.clone(), 5);
        assert_eq!(kept.len(), 5);
        assert!(!capped);
        let (kept, capped) = cap_activity(lines, 3);
        assert!(capped);
        assert_eq!(kept.len(), 3);
        assert_eq!(kept[0]["ts_ms"], json!(0.0));
    }

    #[test]
    fn activity_window_keeps_the_fetchs_own_facts() {
        let fetched: Vec<Value> = (0..1000)
            .map(|index| audit_line((1000 - index) as f64, "files.read", 200.0))
            .collect();
        let window = merge_activity_window(&fetched, &[], 1000);
        assert_eq!(window["capped"], json!(false));
        assert_eq!(window["atLimit"], json!(true));
        assert_eq!(window["fetched"], json!(1000));

        let short: Vec<Value> = (0..999)
            .map(|index| audit_line((1000 - index) as f64, "files.read", 200.0))
            .collect();
        assert_eq!(merge_activity_window(&short, &[], 1000)["atLimit"], json!(false));

        // A duplicate collapses before the cap: the request still filled the window.
        let mut duplicated = fetched.clone();
        duplicated[1] = duplicated[0].clone();
        duplicated[2] = duplicated[0].clone();
        duplicated[3] = duplicated[0].clone();
        let window = merge_activity_window(&duplicated, &[], 1000);
        assert_eq!(window["lines"].as_array().unwrap().len(), 997);
        assert_eq!(window["capped"], json!(false));
        assert_eq!(window["atLimit"], json!(true));
        assert_eq!(window["repeats"], json!(3));
    }

    #[test]
    fn activity_window_counts_boundaries_and_repeats() {
        // The measured Activity window: 1000 fetched, 34 channel boundaries and 17 repeated keys.
        let mut lines: Vec<Value> = (0..34)
            .map(|index| audit_line((10_000 - index) as f64, "device.left", 200.0))
            .collect();
        for index in 0..949 {
            lines.push(audit_line(
                (9_000 - index) as f64,
                &format!("tool.{index}"),
                200.0,
            ));
        }
        for index in 0..17 {
            lines.push(lines[34 + index].clone());
        }
        let window = merge_activity_window(&lines, &[], 1000);
        assert_eq!(window["lines"].as_array().unwrap().len(), 983);
        assert_eq!(window["fetched"], json!(1000));
        assert_eq!(window["boundaries"], json!(34));
        assert_eq!(window["repeats"], json!(17));
    }

    #[test]
    fn activity_merge_json_boundaries_fail_closed() {
        let empty = json!({ "lines": [], "repeats": 0 }).to_string();
        assert_eq!(merge_activity_report_json("not json", "null"), empty);
        assert_eq!(
            cap_activity_json("not json", 1000),
            json!({ "lines": [], "capped": false }).to_string()
        );
        let window: Value =
            serde_json::from_str(&merge_activity_window_json("not json", "[]", 1000)).unwrap();
        assert_eq!(window["lines"], json!([]));
        assert_eq!(window["atLimit"], json!(false));
        assert_eq!(window["fetched"], json!(0));
    }


    // ── The service namespace ────────────────────────────────────────────────────────────────
    //
    // The same tables the TS dual-run (`serviceUriWasm.test.ts`) drives through the wasm
    // boundary and the verbatim pre-migration oracle.

    #[test]
    fn service_uri_accepts_the_golden_addresses_and_keeps_the_bare_path() {
        assert_eq!(
            service_parse_uri_value("mcp://terminal"),
            json!({ "scheme": "mcp", "name": "terminal" })
        );
        assert_eq!(
            service_parse_uri_value("mcp://gpu-0.node-1"),
            json!({ "scheme": "mcp", "name": "gpu-0.node-1" })
        );
        // The scheme normalizes; the authority never does.
        assert_eq!(
            service_parse_uri_value("MCP://terminal"),
            json!({ "scheme": "mcp", "name": "terminal" })
        );
        for bare in ["files", "ALPHA", "", "mcp:terminal"] {
            assert_eq!(service_parse_uri_value(bare), Value::Null);
        }
    }

    #[test]
    fn service_uri_refuses_in_the_grammar_s_own_order() {
        assert_eq!(
            service_parse_uri_value("http://terminal"),
            json!({ "kind": "unknown_scheme", "scheme": "http" })
        );
        assert_eq!(
            service_parse_uri_value("://terminal"),
            json!({ "kind": "unknown_scheme", "scheme": "" })
        );
        assert_eq!(
            service_parse_uri_value("mcp://"),
            json!({ "kind": "missing_authority" })
        );
        // The FIRST reserved character in authority order is the one named.
        assert_eq!(
            service_parse_uri_value("mcp://x?y/z"),
            json!({ "kind": "reserved_part", "part": "?" })
        );
        assert_eq!(
            service_parse_uri_value("mcp://x:1"),
            json!({ "kind": "reserved_part", "part": ":" })
        );
        assert_eq!(
            service_parse_uri_value("mcp://A"),
            json!({ "kind": "authority", "reason": "a service name is a-z, 0-9, '.' and '-' only" })
        );
        assert_eq!(
            service_parse_uri_value("mcp://a..b"),
            json!({ "kind": "authority", "reason": "a service name has no empty dot segment" })
        );
        assert_eq!(
            service_parse_uri_value(&format!("mcp://{}", "a".repeat(65))),
            json!({ "kind": "authority", "reason": "a service name is at most 64 bytes" })
        );
        // 64 bytes is allowed; a multibyte name is not.
        assert_eq!(
            service_parse_uri_value(&format!("mcp://{}", "a".repeat(64))),
            json!({ "scheme": "mcp", "name": "a".repeat(64) })
        );
        assert_eq!(
            service_parse_uri_value("mcp://ä")["kind"],
            json!("authority")
        );
    }

    #[test]
    fn service_door_and_name_reads() {
        assert_eq!(
            service_door_refusal_value("panel", "device"),
            json!({ "kind": "wrong_door", "scheme": "panel" })
        );
        assert_eq!(
            service_door_refusal_value("mcp", "panel"),
            json!({ "kind": "wrong_door", "scheme": "mcp" })
        );
        assert_eq!(service_door_refusal_value("mcp", "device"), Value::Null);
        assert_eq!(service_door_refusal_value("panel", "panel"), Value::Null);

        assert_eq!(service_name_of_value("files"), json!("files"));
        assert_eq!(service_name_of_value("mcp://terminal"), json!("terminal"));
        assert_eq!(service_name_of_value("mcp://A"), Value::Null);
        assert_eq!(service_name_of_value("bad://x"), Value::Null);
    }

    #[test]
    fn service_uri_sentence_speaks_both_doors_and_bounds_the_echo() {
        assert_eq!(
            service_uri_sentence_value(
                &json!({ "kind": "wrong_door", "scheme": "panel" }),
                "device"
            ),
            "panel:// addresses the device panel; pass mcp:// or a device id/name"
        );
        assert_eq!(
            service_uri_sentence_value(&json!({ "kind": "wrong_door", "scheme": "mcp" }), "panel"),
            "mcp:// addresses an MCP service; pass panel:// or a device id"
        );
        assert_eq!(
            service_uri_sentence_value(&json!({ "kind": "missing_authority" }), "device"),
            "The service address names nothing after ://; pass mcp://<service> or a device id/name"
        );
        assert_eq!(
            service_uri_sentence_value(&json!({ "kind": "missing_authority" }), "panel"),
            "The service address names nothing after ://; pass panel://<device id> or a device id"
        );
        assert_eq!(
            service_uri_sentence_value(&json!({ "kind": "reserved_part", "part": "?" }), "device"),
            "The service address carries \"?\" after its name; only <scheme>://<name> is read in v1"
        );
        // A long scheme is cut, never repeated.
        let sentence = service_uri_sentence_value(
            &json!({ "kind": "unknown_scheme", "scheme": "x".repeat(500) }),
            "device",
        );
        assert!(sentence.chars().count() < 160);
        assert!(sentence.contains('…'));
        assert_eq!(sentence.matches('x').count(), 16);
    }

    #[test]
    fn service_uri_json_boundaries_fail_closed() {
        assert_eq!(
            serde_json::from_str::<Value>(&service_parse_uri_json("mcp://terminal")).unwrap(),
            json!({ "scheme": "mcp", "name": "terminal" })
        );
        assert_eq!(service_door_refusal_json("mcp", "device"), "null");
        assert_eq!(service_name_of_json("mcp://A"), "null");
        assert_eq!(service_format_uri("mcp", "terminal"), "mcp://terminal");
        assert_eq!(
            service_uri_sentence("not json", "device"),
            ""
        );
    }

    // ── The fleet's rows ────────────────────────────────────────────────────────────────────
    //
    // The same tables the TS dual-run (`fleetRecordWasm.test.ts`) drives through the wasm
    // boundary and the verbatim pre-migration oracle.

    fn fleet_console(ts_ms: f64, device_id: &str, tool: &str, trace: Option<&str>) -> Value {
        match trace {
            Some(trace) => json!({ "ts_ms": ts_ms, "kind": "mcp", "device_id": device_id, "tool": tool, "status": 200, "trace": trace }),
            None => json!({ "ts_ms": ts_ms, "kind": "mcp", "device_id": device_id, "tool": tool, "status": 200 }),
        }
    }

    fn fleet_machine(
        ts_ms: f64,
        device_id: &str,
        tool: &str,
        trace: Option<&str>,
        seq: Option<f64>,
    ) -> Value {
        let mut row = match trace {
            Some(trace) => json!({ "ts_ms": ts_ms, "kind": "mcp", "device_id": device_id, "tool": tool, "status": 200, "trace": trace, "door": "panel" }),
            None => json!({ "ts_ms": ts_ms, "kind": "mcp", "device_id": device_id, "tool": tool, "status": 200, "door": "panel" }),
        };
        if let Some(seq) = seq {
            row["machine_seq"] = json!(seq);
        }
        row
    }

    #[test]
    fn fleet_contribution_names_the_machine_and_joins_by_trace() {
        // The console's row wins the same traced call.
        let console = vec![fleet_console(2_000.0, "A", "files.read", Some("t-1"))];
        let rows = vec![fleet_machine(2_000.0, "A", "files.read", Some("t-1"), Some(4.0))];
        assert!(fleet_contribution(&console, &rows).is_empty());

        // A call only the machine holds is contributed.
        let rows = vec![fleet_machine(1_500.0, "A", "screen.capture", Some("t-2"), Some(5.0))];
        assert_eq!(fleet_contribution(&console, &rows), rows);

        // Two machines' untraced rows on one clock are not one call: the key names the machine.
        let console = vec![fleet_console(1_000.0, "A", "files.read", None)];
        let rows = vec![
            fleet_machine(1_000.0, "A", "files.read", None, Some(1.0)),
            fleet_machine(1_000.0, "B", "files.read", None, Some(1.0)),
        ];
        let contributed = fleet_contribution(&console, &rows);
        assert_eq!(contributed.len(), 1);
        assert_eq!(contributed[0]["device_id"], json!("B"));

        // One machine row is drawn once, however many pages repeat its sequence.
        let one = fleet_machine(1_000.0, "A", "x", Some("m-1"), Some(7.0));
        let rows = vec![one.clone(), one.clone()];
        assert_eq!(fleet_contribution(&[], &rows).len(), 1);

        // A machine row with no sequence has nothing to dedupe on.
        let rows = vec![
            fleet_machine(1_000.0, "A", "x", Some("m-1"), None),
            fleet_machine(1_000.0, "A", "x", Some("m-2"), None),
        ];
        assert_eq!(fleet_contribution(&[], &rows).len(), 2);

        // No machine rows, no contribution.
        assert!(fleet_contribution(&console, &[]).is_empty());
    }

    #[test]
    fn fleet_rows_merge_in_time_order() {
        let console = vec![fleet_console(4_000.0, "A", "a", Some("t-1"))];
        let rows = vec![
            fleet_machine(3_000.0, "A", "b", Some("t-2"), Some(1.0)),
            fleet_machine(5_000.0, "B", "c", Some("t-3"), Some(1.0)),
        ];
        let merged = merge_fleet_rows(&console, &rows);
        let moments: Vec<f64> = merged
            .iter()
            .map(|line| line["ts_ms"].as_f64().unwrap())
            .collect();
        assert_eq!(moments, vec![5_000.0, 4_000.0, 3_000.0]);
        // Nothing added: the console's rows come back unchanged (the shell keeps its array).
        assert_eq!(merge_fleet_rows(&console, &[]), console);
    }

    #[test]
    fn fleet_rows_json_boundaries_fail_closed() {
        assert_eq!(fleet_contribution_json("not json", "not json"), "[]");
        assert_eq!(merge_fleet_rows_json("not json", "not json"), "[]");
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

    // ── Session spine ───────────────────────────────────────────────────────────────────

    fn spine_rows(text: &str) -> Vec<Value> {
        serde_json::from_str::<Value>(text)
            .expect("test rows are JSON")
            .as_array()
            .expect("test rows are an array")
            .clone()
    }

    #[test]
    fn spine_classify_reads_the_published_kind_first_then_the_legacy_fields() {
        let class = |row: &str| spine_classify(&serde_json::from_str::<Value>(row).unwrap());
        let you = r#"{"label":"You","kind":"you","title":"t"}"#;
        for (row, want) in [
            (
                format!(r#"{{"rowKind":"txn.started","actor":{you}}}"#),
                RowClass::Begin,
            ),
            (
                format!(r#"{{"rowKind":"txn.committed","actor":{you}}}"#),
                RowClass::End,
            ),
            (
                format!(r#"{{"rowKind":"goal.set","goal":null,"actor":{you}}}"#),
                RowClass::Goal,
            ),
            (
                format!(r#"{{"rowKind":"goal.set","actor":{you}}}"#),
                RowClass::Unknown,
            ),
            (
                format!(r#"{{"rowKind":"call","outcome":"ok","actor":{you}}}"#),
                RowClass::Call,
            ),
            (
                format!(r#"{{"rowKind":"call","outcome":"unknown","actor":{you}}}"#),
                RowClass::Unknown,
            ),
            (
                format!(r#"{{"rowKind":"session.opened","actor":{you}}}"#),
                RowClass::Call,
            ),
            (
                format!(r#"{{"rowKind":"future.kind","actor":{you}}}"#),
                RowClass::Unknown,
            ),
            (
                format!(r#"{{"rowKind":null,"actor":{you}}}"#),
                RowClass::Unknown,
            ),
            (
                format!(r#"{{"receipt":{{}},"actor":{you}}}"#),
                RowClass::End,
            ),
            (
                format!(r#"{{"receipt":null,"outcome":"committed","actor":{you}}}"#),
                RowClass::End,
            ),
            (
                format!(r#"{{"purpose":"p","outcome":"refused","actor":{you}}}"#),
                RowClass::Call,
            ),
            (
                format!(r#"{{"purpose":"p","tone":"failed","actor":{you}}}"#),
                RowClass::Call,
            ),
            (
                format!(r#"{{"purpose":"","actor":{you}}}"#),
                RowClass::Begin,
            ),
            (
                format!(r#"{{"purpose":null,"goal":null,"actor":{you}}}"#),
                RowClass::Goal,
            ),
            (
                format!(r#"{{"outcome":"unknown_result","actor":{you}}}"#),
                RowClass::Call,
            ),
            (
                format!(r#"{{"outcome":"working","actor":{you}}}"#),
                RowClass::Call,
            ),
            (format!(r#"{{"actor":{you}}}"#), RowClass::Unknown),
        ] {
            assert_eq!(class(&row), want, "row: {row}");
        }
    }

    #[test]
    fn spine_build_groups_adopts_orphans_and_counts_boundaries() {
        let rows = spine_rows(
            r#"[
              {"id":"call-early","atMs":10,"txn":"t1","outcome":"ok","actor":{"label":"You","kind":"you","title":"t"}},
              {"id":"begin","atMs":20,"txn":"t1","purpose":"work","actor":{"label":"You","kind":"you","title":"t"}},
              {"id":"opened","atMs":30,"rowKind":"session.opened","outcome":"session","actor":{"label":"You","kind":"you","title":"t"}},
              {"id":"end","atMs":40,"txn":"t1","outcome":"committed","actor":{"label":"You","kind":"you","title":"t"},
               "receipt":{"txn":"t1","state":"committed","observed":{"calls":9,"failures":1,"refusals":2,"duration_ms":192000}}}
            ]"#,
        );
        let spine = spine_build(&rows);
        assert_eq!(
            spine["counts"],
            json!({"rows":4,"calls":1,"groups":1,"unknown":0,"open":0})
        );
        let group = &spine["groups"][0];
        assert_eq!(group["beginsHere"], true);
        assert_eq!(group["purpose"], json!("work"));
        assert_eq!(group["startedAtMs"], json!(20.0));
        assert_eq!(group["endedAtMs"], json!(40.0));
        assert_eq!(group["state"], json!("committed"));
        assert_eq!(group["callRows"], json!([0]));
        // The boundary row is a plain entry, not a call and not in the group.
        assert_eq!(
            spine["entries"][1],
            json!({"kind":"row","row":2,"neutral":false})
        );
        assert_eq!(
            spine_group_header(&group_value(&spine, 0)),
            json!({
                "purpose": "work", "author": "You", "authorKind": "you", "owner": "you",
                "badge": "claim", "claim": "the operator's claim", "state": "committed", "open": false,
            })
        );
    }

    /// A group Value in the shape the `groupHeader` input arrives in: the build answer
    /// carries `callRows` indices where the TypeScript group carries the rows themselves.
    /// The header reads no calls, so the stand-in is an empty list under `calls`.
    fn group_value(spine: &Value, index: usize) -> Value {
        let mut group = spine["groups"][index].clone();
        group
            .as_object_mut()
            .expect("group object")
            .insert("calls".to_string(), Value::Array(Vec::new()));
        group
    }

    #[test]
    fn spine_goal_dividers_dedup_the_same_sentence_by_the_same_author() {
        let rows = spine_rows(
            r#"[
              {"id":"g1","atMs":10,"goal":{"text":"one"},"actor":{"label":"You","kind":"you","title":"t"}},
              {"id":"g2","atMs":20,"goal":{"text":"one"},"actor":{"label":"You","kind":"you","title":"t"}},
              {"id":"g3","atMs":30,"goal":{"text":"one"},"actor":{"label":"gate","kind":"client","title":"t"}},
              {"id":"g4","atMs":40,"goal":null,"actor":{"label":"gate","kind":"client","title":"t"}},
              {"id":"g5","atMs":50,"goal":null,"actor":{"label":"gate","kind":"client","title":"t"}}
            ]"#,
        );
        let spine = spine_build(&rows);
        let divider_ids: Vec<Value> = spine["dividers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|divider| divider["id"].clone())
            .collect();
        assert_eq!(divider_ids, vec![json!("g1"), json!("g3"), json!("g4")]);
        assert_eq!(spine["goalNow"], Value::Null);
        assert_eq!(spine["counts"]["unknown"], json!(0));
    }

    #[test]
    fn spine_receipt_parts_and_drift_read_the_receipt_only() {
        let group = |state: &str, observed: &str| -> Value {
            serde_json::from_str::<Value>(&format!(
                r#"{{"receipt":{{"state":"{state}","observed":{observed}}}}}"#
            ))
            .unwrap()
        };
        let clean = group(
            "committed",
            r#"{"calls":9,"failures":1,"refusals":2,"duration_ms":192000}"#,
        );
        assert_eq!(
            spine_receipt_parts(&clean),
            json!({"declared": "committed", "observed": "9 calls · 1 failure · 2 refused · 3m 12s"})
        );
        assert_eq!(spine_drift(&clean), json!("Committed over 1 failed call."));
        let no_state =
            serde_json::from_str::<Value>(r#"{"receipt":{"observed":{"calls":1}}}"#).unwrap();
        assert_eq!(
            spine_receipt_parts(&no_state),
            json!({"declared": "not recorded", "observed": "1 call"})
        );
        assert!(spine_drift(&group(
            "committed",
            r#"{"calls":5,"failures":0,"refusals":0}"#
        ))
        .is_null());
        assert_eq!(
            spine_drift(&group(
                "committed",
                r#"{"calls":4,"failures":0,"refusals":2}"#
            )),
            json!("Committed over 2 refused calls.")
        );
        assert_eq!(
            spine_drift(&group("committed", r#"{"calls":0}"#)),
            json!("Ended with no calls recorded.")
        );
        assert_eq!(
            spine_drift(&group("aborted", r#"{"calls":2}"#)),
            json!("Aborted after 2 clean calls — the ending is the author's, not the record's.")
        );
        assert!(spine_drift(&group("aborted", r#"{"calls":2,"failures":1}"#)).is_null());
        assert!(spine_drift(&serde_json::json!({"receipt": null})).is_null());
        assert!(spine_receipt_parts(&serde_json::json!({"receipt": null})).is_null());
    }

    #[test]
    fn spine_group_end_never_adds_the_windows_count_to_the_receipt() {
        let make = |text: &str| serde_json::from_str::<Value>(text).unwrap();
        let open = make(
            r#"{"open":true,"state":"working","receipt":null,
                "calls":[{"outcome":"ok"},{"rowKind":"session.opened","outcome":"session"},{"outcome":"mystery"}]}"#,
        );
        assert_eq!(
            spine_group_end(&open),
            json!({"open": true, "sentence": "1 call in this window · no end recorded"})
        );
        let ended = make(
            r#"{"open":false,"state":"aborted",
                "receipt":{"state":"aborted","observed":{"calls":1,"failures":1,"refusals":0,"duration_ms":1200}},
                "calls":[{"outcome":"failed"}]}"#,
        );
        assert_eq!(
            spine_group_end(&ended),
            json!({"open": false, "sentence": "1 call in this window · aborted · receipt: 1 call · 1 failure · 0 refused · 1s"})
        );
        let unrecorded = make(r#"{"open":false,"state":"unrecorded","receipt":null,"calls":[]}"#);
        assert_eq!(
            spine_group_end(&unrecorded)["sentence"],
            json!("0 calls in this window · receipt not retained")
        );
        let no_counts = make(
            r#"{"open":false,"state":"committed","receipt":{"state":"committed"},"calls":[]}"#,
        );
        assert_eq!(
            spine_group_end(&no_counts)["sentence"],
            json!("0 calls in this window · committed · receipt not retained")
        );
    }

    #[test]
    fn spine_duration_words_round_and_drop_zero_remainders() {
        assert_eq!(spine_duration_words(0.0).as_deref(), Some("0s"));
        assert_eq!(spine_duration_words(499.0).as_deref(), Some("0s"));
        assert_eq!(spine_duration_words(500.0).as_deref(), Some("1s"));
        assert_eq!(spine_duration_words(59_500.0).as_deref(), Some("1m"));
        assert_eq!(spine_duration_words(61_000.0).as_deref(), Some("1m 1s"));
        assert_eq!(spine_duration_words(120_000.0).as_deref(), Some("2m"));
        assert_eq!(spine_duration_words(3_600_000.0).as_deref(), Some("1h"));
        assert_eq!(spine_duration_words(3_720_000.0).as_deref(), Some("1h 2m"));
        assert_eq!(spine_duration_words(-1.0), None);
        assert_eq!(spine_duration_words(f64::NAN), None);
    }

    // ── Live activity ──────────────────────────────────────────────────────────────────

    fn live_json(text: &str) -> Value {
        serde_json::from_str(text).expect("test frame is JSON")
    }

    #[test]
    fn live_as_line_lifts_the_evidence_fields_and_guards_the_rest() {
        let line = live_as_line(&live_json(
            r#"{"ts_ms":5,"sentence":"s","kind":7,"status":"x","ok":true,
                "evidence":{"row_kind":"call","txn":"t-1","purpose":"p","goal":{"text":"g","by":{"kind":"you"},"at_ms":3},"receipt":{"state":"committed"}},
                "device_id":"","session":"","error_kind":"unknown_result","outcome":"","caller":"nobody","token_id":"","live":true,"ms":12,"trace":"tr","machine_seq":9}"#,
        ));
        assert_eq!(line["kind"], json!("mcp"));
        assert_eq!(line["status"], json!(0.0));
        assert_eq!(line["device_id"], json!(""));
        assert!(line.get("session").is_none());
        assert_eq!(line["row_kind"], json!("call"));
        assert_eq!(line["txn"], json!("t-1"));
        assert_eq!(line["goal"]["text"], json!("g"));
        assert_eq!(line["receipt"]["state"], json!("committed"));
        assert_eq!(line["error_kind"], json!("unknown_result"));
        assert!(line.get("outcome").is_none());
        assert!(line.get("caller").is_none());
        assert!(line.get("token_id").is_none());
        assert_eq!(line["machine_seq"], json!(9));
        assert!(live_as_line(&live_json(r#"{"ts_ms":5}"#)).is_null());
        assert!(live_as_line(&live_json(r#"{"ts_ms":5,"sentence":""}"#)).is_null());
        assert!(live_as_line(&live_json(r#"{"sentence":"s"}"#)).is_null());
        assert!(live_as_line(&live_json(r#"[1,2]"#)).is_null());
    }

    #[test]
    fn live_goal_of_distinguishes_a_clear_from_an_absent_fact() {
        assert_eq!(live_goal_of(&Value::Null), Some(Value::Null));
        assert_eq!(
            live_goal_of(&live_json(r#""sentence""#)),
            Some(json!({"text": "sentence"}))
        );
        assert!(live_goal_of(&live_json(r#""""#)).is_none());
        assert!(live_goal_of(&live_json(r#"{"text":7}"#)).is_none());
        assert!(live_goal_of(&live_json(r#"42"#)).is_none());
        let claim = live_goal_of(&live_json(
            r#"{"text":"g","by":{"kind":"you"},"at_ms":3,"extra":1}"#,
        ))
        .unwrap();
        assert_eq!(
            claim,
            json!({"text": "g", "by": {"kind": "you"}, "at_ms": 3})
        );
    }

    #[test]
    fn live_as_started_reads_the_caller_from_the_frame_then_the_entry() {
        let top = live_as_started(
            &live_json(r#"{"id":"c1","tool":"runs.exec","at_ms":10,"caller":"console"}"#),
            &live_json(r#""client""#),
        );
        assert_eq!(top["caller"], json!("client"));
        let inner = live_as_started(
            &live_json(
                r#"{"id":"c1","tool":"runs.exec","at_ms":10,"caller":"console","evidence":{"txn":"t-9"}}"#,
            ),
            &Value::Null,
        );
        assert_eq!(inner["caller"], json!("console"));
        assert_eq!(inner["txn"], json!("t-9"));
        assert!(live_as_started(
            &live_json(r#"{"id":"","tool":"x","at_ms":1}"#),
            &Value::Null
        )
        .is_null());
        assert!(live_as_started(&live_json(r#"{"id":"c","tool":"x"}"#), &Value::Null).is_null());
    }

    #[test]
    fn live_as_device_event_refuses_a_call_that_cannot_name_its_facts() {
        let frame = |event: &str| {
            live_as_device_event(&live_json(&format!(
                r#"{{"device_event":{{"device":"abc","event":{event}}}}}"#
            )))
        };
        let good = frame(
            r#"{"v":1,"plane":"control","seq":42,"ts":"2026-11-13T10:00:00.000Z","type":"session.opened","subject":{"session":"2"},"payload":{"id":"2","kind":"pty"}}"#,
        );
        assert_eq!(good["device"], json!("abc"));
        assert_eq!(good["event"]["payload"]["id"], json!("2"));
        assert_eq!(good["event"]["subject"]["session"], json!("2"));
        assert!(frame(r#"{"v":1,"plane":"control","seq":42,"ts":"t","type":"call.finished","payload":{"tool":42,"ok":true}}"#).is_null());
        assert!(frame(r#"{"v":1,"plane":"control","seq":42,"ts":"t","type":"call.denied","payload":{"tool":"x"}}"#).is_null());
        assert!(frame(r#"{"plane":"control","seq":42,"ts":"t","type":"call.finished","payload":{"tool":"x","ok":true}}"#).is_null());
        // An unreadable trace is dropped, not the call.
        let traced = frame(
            r#"{"v":1,"plane":"control","seq":42,"ts":"t","type":"call.finished","trace":"nope","payload":{"tool":"x","ok":true}}"#,
        );
        assert!(traced["event"].get("trace").is_none());
        assert_eq!(traced["event"]["payload"]["tool"], json!("x"));
    }

    #[test]
    fn live_device_line_draws_one_row_per_call_outcome() {
        let event = |text: &str| live_json(text);
        assert!(live_device_line(
            "abc",
            &event(r#"{"type":"call.started","payload":{"tool":"x","ok":true}}"#),
            100.0,
        )
        .is_null());
        let finished = live_device_line(
            "abc",
            &event(
                r#"{"type":"call.finished","trace":{"call":"c-7"},"payload":{"tool":"files.read","ok":true,"row_kind":"call"}}"#,
            ),
            100.0,
        );
        assert_eq!(finished["status"], json!(200.0));
        assert_eq!(finished["sentence"], json!("files.read ran on abc"));
        assert_eq!(finished["trace"], json!("c-7"));
        let denied = live_device_line(
            "abc",
            &event(
                r#"{"type":"call.denied","payload":{"tool":"files.read","ok":false,"reason":"denied"}}"#,
            ),
            100.0,
        );
        assert_eq!(denied["status"], json!(424.0));
        assert_eq!(
            denied["sentence"],
            json!("files.read was refused on abc (denied)")
        );
        let opened = live_device_line(
            "abc",
            &event(r#"{"type":"session.opened","payload":{"id":"2"}}"#),
            100.0,
        );
        assert_eq!(opened["kind"], json!("session"));
        assert_eq!(opened["session"], json!("2"));
        assert_eq!(opened["sentence"], json!("terminal 2 opened on abc"));
        let started_device = live_device_line(
            "abc",
            &event(r#"{"type":"device.started","payload":{}}"#),
            100.0,
        );
        assert_eq!(started_device["sentence"], json!("abc started"));
        assert_eq!(
            live_call_sentence("abc", "call.denied", "x", None),
            "x was refused on abc"
        );
    }

    #[test]
    fn live_reset_finished_and_dropped_counts_keep_their_floors() {
        assert_eq!(
            live_as_reset(&live_json(
                r#"{"device":"abc","snapshot_seq":1000,"lost":{"from":41,"to":999}}"#
            )),
            json!({"device": "abc", "snapshot_seq": 1000, "lost": {"from": 41, "to": 999}})
        );
        assert!(live_as_reset(&live_json(r#"{"device":"abc","snapshot_seq":1000}"#)).is_null());
        assert!(live_as_reset(&live_json(
            r#"{"device":"abc","lost":{"from":41,"to":999}}"#
        ))
        .is_null());
        assert_eq!(
            live_finished_id(&live_json(r#"{"finished":{"id":"call-7"}}"#)),
            json!("call-7")
        );
        assert!(live_finished_id(&live_json(r#"{}"#)).is_null());
        assert_eq!(
            live_dropped_count(&live_json(r#"{"dropped":3}"#)),
            json!(3.0)
        );
        assert_eq!(
            live_dropped_count(&live_json(r#"{"dropped":2.9}"#)),
            json!(2.0)
        );
        assert_eq!(
            live_dropped_count(&live_json(r#"{"dropped":0.5}"#)),
            json!(1.0)
        );
        assert_eq!(live_dropped_count(&live_json(r#"{}"#)), json!(1.0));
        assert_eq!(
            live_dropped_count(&live_json(r#"{"dropped":-4}"#)),
            json!(1.0)
        );
    }

    #[test]
    fn live_running_cut_is_the_proxys_ninety_seconds_inclusive() {
        assert!(live_activity_running_not_outlived(1000.0, 91_000.0));
        assert!(!live_activity_running_not_outlived(1000.0, 91_001.0));
        assert!(!live_activity_running_not_outlived(f64::NAN, 0.0));
        assert!(!live_activity_running_not_outlived(0.0, f64::NAN));
    }

    fn session_json(text: &str) -> Value {
        serde_json::from_str(text).expect("test session value is JSON")
    }

    #[test]
    fn session_activity_actor_names_the_proven_caller_only() {
        let names = session_json(r#"{"tok":"Token Name"}"#);
        let actor = |line: &str| actor_of(&session_json(line), &names);
        assert_eq!(actor(r#"{"caller":"console"}"#)["label"], json!("You"));
        assert_eq!(actor(r#"{"caller":"console"}"#)["kind"], json!("you"));
        assert_eq!(
            actor(r#"{"caller":"client","token_id":"tok"}"#)["label"],
            json!("Token Name")
        );
        // An unknown token is its short id, never a guess at a person.
        assert_eq!(
            actor(r#"{"caller":"client","token_id":"abcdefghijklmnop"}"#)["label"],
            json!("abcdefghijkl…")
        );
        assert_eq!(
            actor(r#"{"caller":"client"}"#)["title"],
            json!("A client made this call with a signed grant; the record names no token, so it is not proof of a person or a model.")
        );
        assert_eq!(
            actor(r#"{"caller":"client","token_id":""}"#)["label"],
            json!("Client")
        );
        assert_eq!(actor("{}")["label"], json!("Not recorded"));
    }

    #[test]
    fn session_activity_session_reads_the_row_then_its_evidence() {
        let session = |value: &str| session_of(&session_json(value));
        assert_eq!(session(r#"{"session":"s1"}"#), json!("s1"));
        assert_eq!(
            session(r#"{"session":"","evidence":{"session":"s2"}}"#),
            json!("s2")
        );
        assert_eq!(session(r#"{"evidence":{"session":""}}"#), Value::Null);
        assert_eq!(session(r#"{"evidence":[]}"#), Value::Null);
        assert_eq!(session("{}"), Value::Null);
    }

    #[test]
    fn session_activity_write_key_coalesces_only_a_proven_identity() {
        let key = |line: &str| write_actor_key(&session_json(line));
        assert_eq!(key(r#"{"caller":"console"}"#), json!("console"));
        assert_eq!(
            key(r#"{"caller":"client","token_id":"t"}"#),
            json!("client\u{0}t")
        );
        assert_eq!(key(r#"{"caller":"client"}"#), Value::Null);
        assert_eq!(key("{}"), Value::Null);
    }

    #[test]
    fn session_activity_tone_reads_the_verdict_before_the_transport() {
        let tone = |line: &str| tone_of(&session_json(line));
        assert_eq!(tone(r#"{"kind":"session"}"#), "session");
        assert_eq!(
            tone(r#"{"kind":"mcp","error_kind":"unknown_result","ok":true,"status":200}"#),
            "unknown"
        );
        assert_eq!(
            tone(r#"{"kind":"mcp","error_kind":"run_failed","ok":true,"status":200}"#),
            "failed"
        );
        assert_eq!(
            tone(r#"{"kind":"mcp","error_kind":"executed_failure","ok":true,"status":200}"#),
            "failed"
        );
        assert_eq!(tone(r#"{"kind":"mcp","ok":false,"status":200}"#), "failed");
        assert_eq!(tone(r#"{"kind":"mcp","ok":true,"status":500}"#), "failed");
        assert_eq!(tone(r#"{"kind":"mcp","ok":true,"status":200}"#), "ok");
        assert_eq!(tone(r#"{"kind":"mcp"}"#), "ok");
    }

    #[test]
    fn session_activity_outcome_places_the_published_kind_first() {
        let outcome = |line: &str| outcome_of(&session_json(line));
        assert_eq!(outcome(r#"{"kind":"session"}"#), "session");
        assert_eq!(
            outcome(r#"{"kind":"mcp","error_kind":"unknown_result","ok":true,"status":200}"#),
            "unknown_result"
        );
        assert_eq!(outcome(r#"{"row_kind":"txn.started"}"#), "working");
        assert_eq!(outcome(r#"{"row_kind":"txn.committed"}"#), "committed");
        assert_eq!(outcome(r#"{"row_kind":"txn.aborted"}"#), "aborted");
        assert_eq!(outcome(r#"{"row_kind":"call.denied"}"#), "refused");
        assert_eq!(
            outcome(r#"{"row_kind":"call","ok":false,"status":200}"#),
            "failed"
        );
        assert_eq!(outcome(r#"{"row_kind":"goal.set","status":500}"#), "failed");
        assert_eq!(outcome(r#"{"row_kind":"call.finished"}"#), "ok");
        assert_eq!(outcome(r#"{"row_kind":"future.kind"}"#), "unknown");
        // A present-but-null kind is present: the switch ran and placed nothing.
        assert_eq!(
            outcome(r#"{"row_kind":null,"tool":"txn.begin"}"#),
            "unknown"
        );
        // With no published kind, the transaction's own tools answer their declaration.
        assert_eq!(outcome(r#"{"tool":"txn.begin"}"#), "working");
        assert_eq!(outcome(r#"{"tool":"txn.commit"}"#), "committed");
        assert_eq!(outcome(r#"{"tool":"txn.abort"}"#), "aborted");
        assert_eq!(outcome(r#"{"tool":"files.read","ok":false}"#), "failed");
        assert_eq!(outcome(r#"{"tool":"files.read"}"#), "ok");
    }

    #[test]
    fn session_activity_holder_label_names_the_door_not_a_person() {
        let names = session_json(r#"{"tok":"Token Name"}"#);
        let label = |holder: &str| holder_label(&session_json(holder), &names);
        assert_eq!(label("null"), "an unrecorded author");
        assert_eq!(label(r#"{"kind":""}"#), "an unrecorded author");
        assert_eq!(label(r#"{"kind":"console"}"#), "you");
        assert_eq!(label(r#"{"kind":"console","token_id":"operator"}"#), "you");
        assert_eq!(
            label(r#"{"kind":"console","token_id":"tok"}"#),
            "Token Name"
        );
        assert_eq!(label(r#"{"kind":"token"}"#), "a client");
        assert_eq!(
            label(r#"{"kind":"token","token_id":"abcdefghijklmnop"}"#),
            "abcdefghijkl…"
        );
        assert_eq!(label(r#"{"kind":"install"}"#), "the install door");
        assert_eq!(label(r#"{"kind":"panel"}"#), "the panel");
        assert_eq!(label(r#"{"kind":"grant"}"#), "a grant");
        assert_eq!(label(r#"{"kind":"mesh"}"#), "a paired machine");
        assert_eq!(label(r#"{"kind":"future"}"#), "an unrecorded author");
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

    #[test]
    fn principal_assertion_stale_only_when_an_expiry_is_known() {
        let skew = 300_000.0;
        assert!(!principal_assertion_stale(None, 1_000_000.0, skew));
        assert!(!principal_assertion_stale(Some(1_000_000.0), 699_999.0, skew));
        assert!(principal_assertion_stale(Some(1_000_000.0), 700_000.0, skew));
        assert!(principal_assertion_stale(Some(1_000_000.0), 1_000_001.0, skew));
    }

    #[test]
    fn principal_accept_assertion_keeps_the_order_of_the_chain() {
        let accept = |ready: bool, holder: &str, envelope: Option<&str>, expires: Option<f64>, now: f64| {
            serde_json::from_str::<Value>(&principal_accept_assertion_json(
                ready,
                holder,
                envelope.map(str::to_string),
                expires,
                now,
            ))
            .expect("decision is JSON text")
        };
        let no_holder = accept(false, "aa", Some("aa"), Some(0.0), 1.0);
        assert_eq!(no_holder["kind"], json!("refused"));
        assert_eq!(no_holder["code"], json!("holder_mismatch"));
        let other = accept(true, "aa", Some("bb"), Some(0.0), 1.0);
        assert_eq!(other["code"], json!("holder_mismatch"));
        // A missing holder is a mismatch even when the ready holder exists.
        let missing = accept(true, "aa", None, Some(0.0), 1.0);
        assert_eq!(missing["code"], json!("holder_mismatch"));
        let expired = accept(true, "aa", Some("aa"), Some(10.0), 10.0);
        assert_eq!(expired["code"], json!("assertion_expired"));
        let fresh = accept(true, "aa", Some("aa"), Some(10.0), 9.0);
        assert_eq!(fresh["kind"], json!("ok"));
        // Typed edge: an absent expiry is never expired (`now >= undefined` is false).
        let no_expiry = accept(true, "aa", Some("aa"), None, 10.0);
        assert_eq!(no_expiry["kind"], json!("ok"));
    }

    #[test]
    fn principal_credential_gate_answers_each_state() {
        let gate = |kind: &str, present: bool, expires: Option<f64>, now: f64| {
            serde_json::from_str::<Value>(&principal_credential_gate_json(kind, present, expires, now))
                .expect("decision is JSON text")
        };
        assert_eq!(gate("refused", false, None, 0.0)["kind"], json!("holder_refused"));
        assert_eq!(gate("absent", false, None, 0.0)["kind"], json!("none"));
        let missing = gate("ready", false, None, 0.0);
        assert_eq!(missing["code"], json!("no_assertion"));
        assert_eq!(missing["clear"], json!(false));
        let expired = gate("ready", true, Some(5.0), 5.0);
        assert_eq!(expired["code"], json!("assertion_expired"));
        assert_eq!(expired["clear"], json!(true));
        assert_eq!(gate("ready", true, Some(5.0), 4.0)["kind"], json!("proceed"));
        // A present assertion with no expiry proceeds (`now >= undefined` is false).
        assert_eq!(gate("ready", true, None, 5.0)["kind"], json!("proceed"));
    }

    #[test]
    fn api_encode_component_matches_the_js_unreserved_set() {
        // The full unreserved set is untouched.
        assert_eq!(api_encode_component("AZaz09-_.!~*'()"), "AZaz09-_.!~*'()");
        // Reserved and structural characters are percent-encoded, uppercase hex.
        assert_eq!(api_encode_component(" /?&=#[]@:+,;$"), "%20%2F%3F%26%3D%23%5B%5D%40%3A%2B%2C%3B%24");
        // Multi-byte scalars are their UTF-8 bytes, one %XX per byte.
        assert_eq!(api_encode_component("中"), "%E4%B8%AD");
        assert_eq!(api_encode_component("😀"), "%F0%9F%98%80");
        assert_eq!(api_encode_component("\u{FEFF}"), "%EF%BB%BF");
        assert_eq!(api_encode_component(""), "");
    }

    #[test]
    fn api_query_json_joins_encodes_truncates_and_omits() {
        let query = |entries: &str| api_query_json(entries);
        assert_eq!(query("[]"), "");
        assert_eq!(query(r#"[["limit",20]]"#), "?limit=20");
        // A null value is an omitted optional argument; order is the caller's.
        assert_eq!(query(r#"[["limit",20],["device",null]]"#), "?limit=20");
        assert_eq!(
            query(r#"[["limit",20],["device","dev one"]]"#),
            "?limit=20&device=dev%20one"
        );
        // Numbers are truncated first, then spelled like JS (`-0` is "0", 1e21 is "1e+21").
        assert_eq!(query(r#"[["from",1.9],["to",-0.5]]"#), "?from=1&to=0");
        assert_eq!(query(r#"[["from",1e21]]"#), "?from=1e+21");
        // An array is each element encoded, joined by a literal comma.
        assert_eq!(
            query(r#"[["traces",["a b","c/d"]]]"#),
            "?traces=a%20b,c%2Fd"
        );
        assert_eq!(query(r#"[["traces",[]]]"#), "?traces=");
        // Keys are literal route names, never encoded.
        assert_eq!(query(r#"[["a b","x"]]"#), "?a b=x");
        // Malformed input is no entries, never a panic.
        assert_eq!(query("not json"), "");
        assert_eq!(query("null"), "");
    }

    #[test]
    fn run_state_of_reads_only_a_fully_confirmed_answer() {
        let state = |text: &str| run_state_of_json(Some(text.to_string()));
        assert_eq!(run_state_of_json(None), "unknown");
        assert_eq!(state("null"), "unknown");
        assert_eq!(state("[]"), "unknown");
        assert_eq!(state("not json"), "unknown");
        // The code names a missing run before the id is read.
        assert_eq!(state(r#"{"code":"no_such_run"}"#), "no_such_run");
        // `accepted` needs the strict boolean proof.
        assert_eq!(state(r#"{"id":"r1","state":"accepted","accepted":true}"#), "accepted");
        assert_eq!(state(r#"{"id":"r1","state":"accepted","accepted":"yes"}"#), "unknown");
        assert_eq!(state(r#"{"id":"r1","state":"accepted"}"#), "unknown");
        assert_eq!(state(r#"{"id":"r1","state":"no_such_run"}"#), "no_such_run");
        // A window state is only readable with the whole shape.
        let window = r#""id":"r1","output":"","cursor":0,"next_cursor":null,"truncated":false,"pruned":false,"history_recorded":false"#;
        assert_eq!(state(&format!(r#"{{{window},"state":"running","exit_code":null}}"#)), "running");
        assert_eq!(state(&format!(r#"{{{window},"state":"unknown","exit_code":null}}"#)), "unknown");
        assert_eq!(state(&format!(r#"{{{window},"state":"succeeded","exit_code":0}}"#)), "succeeded");
        // A result state with no observed exit is not a result.
        assert_eq!(state(&format!(r#"{{{window},"state":"succeeded","exit_code":null}}"#)), "unknown");
        // A missing exit is not an explicit null.
        assert_eq!(state(&format!(r#"{{{window},"state":"failed"}}"#)), "unknown");
        // A negative or fractional cursor is not a page anyone can resume from.
        let negative = r#""id":"r1","output":"","cursor":-1,"next_cursor":null,"truncated":false,"pruned":false,"history_recorded":false"#;
        assert_eq!(state(&format!(r#"{{{negative},"state":"running","exit_code":null}}"#)), "unknown");
        let fractional = r#""id":"r1","output":"","cursor":0.5,"next_cursor":null,"truncated":false,"pruned":false,"history_recorded":false"#;
        assert_eq!(state(&format!(r#"{{{fractional},"state":"running","exit_code":null}}"#)), "unknown");
        // A missing next_cursor is not an explicit null.
        let no_next = r#""id":"r1","output":"","cursor":0,"truncated":false,"pruned":false,"history_recorded":false"#;
        assert_eq!(state(&format!(r#"{{{no_next},"state":"running","exit_code":null}}"#)), "unknown");
        let next = r#""id":"r1","output":"","cursor":0,"next_cursor":5,"truncated":false,"pruned":false,"history_recorded":false"#;
        assert_eq!(state(&format!(r#"{{{next},"state":"running","exit_code":null}}"#)), "running");
        // An empty id is no id, and a bad state word is not coerced.
        assert_eq!(state(r#"{"id":"","state":"running"}"#), "unknown");
        assert_eq!(state(r#"{"id":"r1","state":"done"}"#), "unknown");
    }

    #[test]
    fn run_vocabulary_sentences_and_chips_are_closed() {
        for state in RUN_STATES {
            assert_eq!(run_state_sentence(state), run_state_sentence_of(state));
            assert_eq!(run_state_chip(state), run_state_chip_of(state));
        }
        assert_eq!(run_state_sentence("bogus"), "The result is not confirmed");
        assert_eq!(run_state_chip("bogus"), "chip chip-warn");
        assert_eq!(run_state_chip("succeeded"), "chip chip-ok");
        assert_eq!(run_state_chip("failed"), "chip chip-bad");
        assert!(run_is_terminal("succeeded"));
        assert!(run_is_terminal("failed"));
        assert!(run_is_terminal("no_such_run"));
        for state in ["accepted", "running", "unknown", "bogus"] {
            assert!(!run_is_terminal(state), "state={state}");
        }
    }

    #[test]
    fn run_short_command_collapses_trims_and_cuts_at_110_utf16_units() {
        assert_eq!(run_short_command("  a   b\t\n c  "), "a b c");
        assert_eq!(run_short_command(""), "");
        assert_eq!(run_short_command(&"x".repeat(110)), "x".repeat(110));
        assert_eq!(run_short_command(&"x".repeat(111)), format!("{}…", "x".repeat(109)));
        // 60 astral scalars are 120 units; the cut at 109 splits one, which the lossy read replaces.
        let astral = "😀".repeat(60);
        assert_eq!(run_short_command(&astral), format!("{}�…", "😀".repeat(54)));
    }

    #[test]
    fn run_command_line_quotes_only_words_that_would_split() {
        let line = |text: &str| run_command_line_json(text);
        assert_eq!(line(r#"{"command":"ls","args":[]}"#), "ls");
        assert_eq!(
            line(r#"{"command":"ls","args":["-la","a b","q\"x","it's"]}"#),
            r#"ls -la "a b" "q\"x" "it's""#
        );
        // Typed edge: a row without args is the command alone (the old code threw).
        assert_eq!(line(r#"{"command":"ls"}"#), "ls");
        assert_eq!(line("null"), "");
    }

    #[test]
    fn run_exit_sentence_and_chip_name_only_observed_exits() {
        let sentence = |text: &str| run_exit_sentence_json(text);
        let chip = |text: &str| run_exit_chip_json(text);
        assert_eq!(sentence(r#"{"exit_code":0,"timed_out":false}"#), "exit 0");
        assert_eq!(sentence(r#"{"exit_code":7,"timed_out":false}"#), "exit 7");
        assert_eq!(sentence(r#"{"exit_code":null,"timed_out":false}"#), "no exit status");
        assert_eq!(sentence(r#"{"exit_code":0,"timed_out":true}"#), "timed out");
        // Truthiness, as the old `if (run.timed_out)` had it.
        assert_eq!(sentence(r#"{"exit_code":0,"timed_out":"yes"}"#), "timed out");
        assert_eq!(chip(r#"{"exit_code":0,"timed_out":false}"#), "chip chip-ok");
        assert_eq!(chip(r#"{"exit_code":7,"timed_out":false}"#), "chip chip-bad");
        assert_eq!(chip(r#"{"exit_code":null,"timed_out":false}"#), "chip chip-warn");
        assert_eq!(chip(r#"{"exit_code":0,"timed_out":true}"#), "chip chip-warn");
        // A missing exit is not an explicit null: neither proves anything, so it is a failure chip.
        assert_eq!(chip("{}"), "chip chip-bad");
    }

    #[test]
    fn js_to_fixed_rounds_ties_to_the_larger_integer_like_js() {
        assert_eq!(js_to_fixed(1.005, 2), "1.00");
        assert_eq!(js_to_fixed(1.125, 2), "1.13");
        assert_eq!(js_to_fixed(0.5, 0), "1");
        assert_eq!(js_to_fixed(8.575, 2), "8.57");
        assert_eq!(js_to_fixed(0.0, 2), "0.00");
        assert_eq!(js_to_fixed(2.5, 2), "2.50");
    }

    #[test]
    fn run_spellings_match_the_js_formatters() {
        for (ms, want) in [
            (0.0, "0 ms"),
            (999.0, "999 ms"),
            (1000.0, "1 s"),
            (1125.0, "1.13 s"),
            (1500.0, "1.5 s"),
            (1005.0, "1 s"),
            (2675.0, "2.67 s"),
            (59999.0, "60 s"),
            (60000.0, "1m 00s"),
            (61000.0, "1m 01s"),
            (125000.0, "2m 05s"),
        ] {
            assert_eq!(run_spell_duration(ms), want, "ms={ms}");
        }
        for (count, want) in [
            (0.0, "0 B"),
            (1023.0, "1023 B"),
            (1024.0, "1.0 KiB"),
            (1536.0, "1.5 KiB"),
            (1048575.0, "1024.0 KiB"),
            (1048576.0, "1.0 MiB"),
            (1234567.0, "1.2 MiB"),
        ] {
            assert_eq!(run_bytes(count), want, "count={count}");
        }
    }

    #[test]
    fn epoch_number_accepts_only_a_whole_non_negative_number() {
        assert_eq!(epoch_number(None), None);
        assert_eq!(epoch_number(Some(0.0)), Some(0.0));
        assert_eq!(epoch_number(Some(12.0)), Some(12.0));
        assert_eq!(epoch_number(Some(1e21)), Some(1e21));
        for bad in [1.5, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(epoch_number(Some(bad)), None, "bad={bad}");
        }
    }

    #[test]
    fn epoch_duration_text_draws_only_a_positive_finite_duration() {
        assert_eq!(epoch_duration_text(None), None);
        assert_eq!(epoch_duration_text(Some(0.0)), None);
        assert_eq!(epoch_duration_text(Some(-5.0)), None);
        assert_eq!(epoch_duration_text(Some(f64::INFINITY)), None);
        assert_eq!(epoch_duration_text(Some(1500.0)), Some(span_text_value(1500.0)));
    }

    #[test]
    fn epoch_confirmed_text_bounds_the_age_when_a_bound_is_usable() {
        assert_eq!(epoch_confirmed_text(None, 5000.0, None), None);
        assert_eq!(
            epoch_confirmed_text(Some(1000.0), 5000.0, None),
            Some(seen_ago_value(1000.0, 5000.0))
        );
        // A future moment is age zero, not a negative age.
        assert_eq!(
            epoch_confirmed_text(Some(9000.0), 5000.0, None),
            Some(seen_ago_value(9000.0, 5000.0))
        );
        let bounded = epoch_confirmed_text(Some(1000.0), 5000.0, Some(500.0)).unwrap();
        assert!(bounded.starts_with("more than "), "{bounded}");
        assert!(bounded.ends_with(" ago"), "{bounded}");
        // An unusable bound is no bound.
        assert_eq!(
            epoch_confirmed_text(Some(1000.0), 5000.0, Some(0.0)),
            Some(seen_ago_value(1000.0, 5000.0))
        );
        assert_eq!(
            epoch_confirmed_text(Some(1000.0), 5000.0, Some(f64::NAN)),
            Some(seen_ago_value(1000.0, 5000.0))
        );
    }

    #[test]
    fn epoch_line_names_the_epoch_and_its_confirmation() {
        let line = |text: &str| epoch_line(text, 5000.0, None);
        assert_eq!(line(r#"{"epoch":12}"#), Some("#12".to_string()));
        assert_eq!(
            line(r#"{"epoch":12,"epoch_confirmed_at_ms":1000}"#),
            Some(format!("#12 · confirmed {}", seen_ago_value(1000.0, 5000.0)))
        );
        assert_eq!(line(r#"{}"#), None);
        assert_eq!(line(r#"{"epoch":null}"#), None);
        assert_eq!(line(r#"{"epoch":"12"}"#), None);
        assert_eq!(line(r#"{"epoch":12.5}"#), None);
        // JS number spelling for a huge integer epoch.
        assert_eq!(line(r#"{"epoch":1e21}"#), Some("#1e+21".to_string()));
    }

    #[test]
    fn epoch_control_counts_state_only_what_is_owed() {
        assert!(epoch_control_pending_json(r#"{"control_pending":true}"#));
        assert!(!epoch_control_pending_json(r#"{"control_pending":false}"#));
        assert!(!epoch_control_pending_json(r#"{"control_pending":"true"}"#));
        assert!(!epoch_control_pending_json(r#"{}"#));

        let control = |text: Option<&str>| epoch_aggregate_control_json(text.map(str::to_string));
        assert_eq!(control(None), "[]");
        assert_eq!(control(Some("null")), "[]");
        assert_eq!(control(Some("{}")), "[]");
        assert_eq!(
            control(Some(r#"{"control_stuck":0,"control_pending":3}"#)),
            r#"["3 epoch facts still being delivered"]"#
        );
        assert_eq!(
            control(Some(r#"{"control_pending":1}"#)),
            r#"["1 epoch fact still being delivered"]"#
        );
        assert_eq!(
            control(Some(r#"{"control_stuck":1}"#)),
            r#"["1 epoch fact stuck past the delivery gate"]"#
        );
        assert_eq!(
            control(Some(r#"{"control_stuck":2}"#)),
            r#"["2 epoch facts stuck past the delivery gate"]"#
        );
        // Stuck wins over pending: the same facts are not counted twice.
        assert_eq!(
            control(Some(r#"{"control_stuck":2,"control_pending":5}"#)),
            r#"["2 epoch facts stuck past the delivery gate"]"#
        );
        assert_eq!(control(Some(r#"{"control_stuck":1.5}"#)), "[]");
    }

    #[test]
    fn frame_parsers_recognise_only_the_documented_shapes() {
        // Only an object is an envelope.
        for raw in ["null", "[]", "\"x\"", "5", "true"] {
            assert_eq!(frame_parse_envelope_json(raw), None, "raw={raw}");
        }
        let envelope: Value =
            serde_json::from_str(&frame_parse_envelope_json(r#"{"a":1}"#).unwrap()).unwrap();
        assert_eq!(envelope["a"], json!(1));
    }

    #[test]
    fn frame_targets_keep_ids_and_drop_invented_fields() {
        let targets = |text: &str| {
            serde_json::from_str::<Value>(
                &frame_parse_targets_json(text).unwrap_or_else(|| "null".to_string()),
            )
            .unwrap()
        };
        let parsed = targets(
            r#"{"targets":{"available":[{"id":"a","title":"T","url":"u"},{"id":""},{"id":7},{"title":"only"}],"current":"a"}}"#,
        );
        assert_eq!(parsed["available"], json!([{"id":"a","title":"T","url":"u"}]));
        assert_eq!(parsed["current"], json!("a"));
        // An empty current is not a current.
        let no_current = targets(r#"{"targets":{"available":[],"current":""}}"#);
        assert_eq!(no_current.get("current"), None);
        // An error names the failed fetch and is never an empty success.
        let failed = targets(r#"{"targets":{"error":"boom","available":[{"id":"a"}]}}"#);
        assert_eq!(failed["available"], json!([]));
        assert_eq!(failed["error"], json!("boom"));
        // No `targets` member: the envelope itself is the payload.
        assert_eq!(
            targets(r#"{"available":[{"id":"x"}]}"#)["available"],
            json!([{"id":"x"}])
        );
        assert_eq!(frame_parse_targets_json("[]"), None);
    }

    #[test]
    fn frame_error_and_control_envelopes_are_typed() {
        let error = |text: &str| {
            frame_parse_error_json(text).map(|json| serde_json::from_str::<Value>(&json).unwrap())
        };
        assert_eq!(
            error(r#"{"error":"capability_refused","required":"ops:takeover"}"#),
            Some(json!({"code":"capability_refused","required":"ops:takeover"}))
        );
        // A required member is kept as a string even when empty; other shapes are dropped.
        assert_eq!(error(r#"{"error":"x","required":""}"#), Some(json!({"code":"x","required":""})));
        assert_eq!(error(r#"{"error":"x","required":5}"#), Some(json!({"code":"x"})));
        assert_eq!(error(r#"{"error":""}"#), None);
        assert_eq!(error(r#"{"error":5}"#), None);
        assert_eq!(error("{}"), None);

        let control = |text: &str| {
            frame_parse_control_json(text)
                .map(|json| serde_json::from_str::<Value>(&json).unwrap())
        };
        assert_eq!(
            control(r#"{"control":"target","applied":true,"target":"cdp-2","gen":43,"reason":"r"}"#),
            Some(json!({"applied":true,"target":"cdp-2","gen":43,"reason":"r"}))
        );
        // `applied` is strictly true; a non-target control is not an ack.
        assert_eq!(control(r#"{"control":"target"}"#), Some(json!({"applied":false})));
        assert_eq!(control(r#"{"control":"target","applied":"yes"}"#), Some(json!({"applied":false})));
        assert_eq!(control(r#"{"control":"other","applied":true}"#), None);
        assert_eq!(control("null"), None);
    }

    #[test]
    fn capability_groups_keep_the_given_order_and_name_their_metadata() {
        // Pre-sorted by the caller, as localeCompare would: the group order is first-seen.
        let tools = json!([
            {"name":"files.read","capability":"files","source":"builtin","destructive":false},
            {"name":"files.write","capability":"files","source":"builtin","destructive":true},
            {"name":"mystery.run","capability":"","source":"plugin:mystery","destructive":true},
            {"name":"plain","capability":"","source":"builtin","destructive":false},
            {"name":"terminal.exec","capability":"terminal","source":"builtin","destructive":false}
        ]);
        let groups: Value =
            serde_json::from_str(&capability_groups_json(&tools.to_string())).unwrap();
        let names: Vec<&str> = groups
            .as_array()
            .unwrap()
            .iter()
            .map(|group| group["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["files", "mystery", "plain", "terminal"]);
        assert_eq!(groups[0]["destructive"], json!(1));
        assert_eq!(groups[0]["description"], json!("Read, write and create files."));
        assert_eq!(groups[1]["plugin"], json!("mystery"));
        assert_eq!(groups[1]["description"], json!("Tools from the mystery plugin."));
        assert_eq!(groups[2]["description"], json!("Tools in plain."));
        assert_eq!(groups[3]["description"], json!("Run commands in a real shell."));
        // Members keep the order given.
        assert_eq!(groups[0]["tools"][0]["name"], json!("files.read"));
        // A dotted name with no capability groups by its first segment.
        let dotted: Value =
            serde_json::from_str(&capability_groups_json(r#"[{"name":"runs.list"}]"#)).unwrap();
        assert_eq!(dotted[0]["name"], json!("runs"));
        // An empty source is not nullish: it is kept as the source string.
        let empty_source: Value =
            serde_json::from_str(&capability_groups_json(r#"[{"name":"a.b","source":""}]"#)).unwrap();
        assert_eq!(empty_source[0]["source"], json!(""));
        // `source: "plugin:"` names an empty plugin, which is falsy for the description.
        let empty_plugin: Value = serde_json::from_str(&capability_groups_json(
            r#"[{"name":"a.b","source":"plugin:"}]"#,
        ))
        .unwrap();
        assert_eq!(empty_plugin[0]["plugin"], json!(""));
        assert_eq!(empty_plugin[0]["description"], json!("Tools in a."));
        assert_eq!(capability_groups_json("null"), "[]");
    }

    #[test]
    fn capability_filter_matches_name_description_and_capability() {
        let tools = json!([
            {"name":"files.read","description":"Read a file","capability":"files"},
            {"name":"terminal.exec","description":"Run a command","capability":"terminal"},
            {"name":"","description":"","capability":""}
        ]);
        let names = |query: &str| -> Vec<String> {
            serde_json::from_str::<Value>(&capability_filter_tools_json(&tools.to_string(), query))
                .unwrap()
                .as_array()
                .unwrap()
                .iter()
                .map(|tool| tool["name"].as_str().unwrap().to_string())
                .collect()
        };
        assert_eq!(names(""), ["files.read", "terminal.exec", ""]);
        assert_eq!(names("  "), ["files.read", "terminal.exec", ""]);
        assert_eq!(names("FILE"), ["files.read"]);
        assert_eq!(names("run"), ["terminal.exec"]);
        assert_eq!(names("terminal"), ["terminal.exec"]);
        // Template coercion: a missing capability is the word "undefined" in the search text.
        let bare = json!([{"name":"x"}]);
        assert_eq!(
            capability_filter_tools_json(&bare.to_string(), "undefined"),
            bare.to_string()
        );
        assert_eq!(capability_filter_tools_json("null", "x"), "[]");
    }

    fn sa_json(text: &str) -> Value {
        serde_json::from_str(text).expect("test session activity value is JSON")
    }

    #[test]
    fn session_activity_typed_text_replicates_the_ansi_grammar() {
        assert_eq!(
            typed_text("echo audit37\r"),
            Some("echo audit37\r".to_string())
        );
        assert_eq!(typed_text("\u{1b}[I"), None);
        assert_eq!(typed_text("\u{1b}[O"), None);
        assert_eq!(typed_text("ab\u{1b}[Icd\u{1b}[O"), Some("abcd".to_string()));
        assert_eq!(
            typed_text("\u{1b}[200~hello world\u{1b}[201~"),
            Some("hello world".to_string())
        );
        assert_eq!(typed_text("\u{1b}c"), None);
        assert_eq!(typed_text("\r\n"), None);
        assert_eq!(typed_text(" "), Some(" ".to_string()));
        // OSC closed by BEL or ST, and a bare ESC: the regex's own alternatives.
        assert_eq!(typed_text("\u{1b}]0;title\u{07}ls"), Some("ls".to_string()));
        assert_eq!(
            typed_text("\u{1b}]0;title\u{1b}\\ls"),
            Some("ls".to_string())
        );
        assert_eq!(typed_text("x\u{1b}"), Some("x".to_string()));
    }

    #[test]
    fn session_activity_derive_scopes_withholds_and_sorts() {
        let lines = sa_json(
            r#"[
              {"ts_ms":10,"kind":"mcp","device_id":"d","evidence":{"session":"s"},"sentence":"a","status":200},
              {"ts_ms":20,"kind":"mcp","device_id":"d","sentence":"no session","status":200},
              {"ts_ms":30,"kind":"mcp","device_id":"other","evidence":{"session":"s"},"sentence":"x","status":200},
              {"ts_ms":40,"kind":"mcp","device_id":"d","evidence":{"session":"other"},"sentence":"y","status":200},
              {"ts_ms":50,"kind":"grant","device_id":"d","sentence":"not a call","status":200}
            ]"#,
        );
        let running = sa_json(
            r#"[
              {"id":"r1","tool":"files.read","device_id":"d","at_ms":60,"evidence":{"session":"s"}},
              {"id":"r2","tool":"files.read","device_id":"d","at_ms":70}
            ]"#,
        );
        let derived = session_activity_derive(&lines, &running, "d", "s", &json!({}), 2000.0);
        // The sessionless call line and the sessionless running call; a non-call is not counted.
        assert_eq!(derived["withheld"], json!(2));
        let rows = derived["rows"].as_array().expect("rows");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["id"], json!("running:r1"));
        assert_eq!(rows[0]["tone"], json!("running"));
        assert_eq!(rows[0]["outcome"], json!("working"));
        // The title is the tool itself, so the fact would repeat it.
        assert_eq!(rows[0]["facts"], json!([]));
        assert_eq!(rows[1]["id"], json!("line:10:0"));
    }

    #[test]
    fn session_activity_derive_joins_one_typed_line_and_ends_it() {
        let lines = sa_json(
            r#"[
              {"ts_ms":1000,"kind":"mcp","device_id":"d","tool":"terminal.write","caller":"console","evidence":{"session":"s","input":"ec"},"sentence":"w","status":200},
              {"ts_ms":1100,"kind":"mcp","device_id":"d","tool":"terminal.write","caller":"console","evidence":{"session":"s","input":"ho"},"sentence":"w","status":200},
              {"ts_ms":1200,"kind":"mcp","device_id":"d","tool":"terminal.write","caller":"console","evidence":{"session":"s"},"sentence":"w","status":200},
              {"ts_ms":1300,"kind":"mcp","device_id":"d","tool":"terminal.write","caller":"console","evidence":{"session":"s","input":"ls"},"sentence":"w","status":200}
            ]"#,
        );
        let derived = session_activity_derive(
            &lines,
            &json!([]),
            "d",
            "s",
            &json!({ "tok": "Token Name" }),
            2000.0,
        );
        let rows = derived["rows"].as_array().expect("rows");
        // The input-less write is a boundary: "ls" does not join "echo".
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["title"], json!("ls"));
        assert_eq!(rows[0]["atMs"].as_f64(), Some(1300.0));
        assert_eq!(rows[1]["title"], json!("echo"));
        assert_eq!(rows[1]["atMs"].as_f64(), Some(1100.0));
        assert_eq!(rows[1]["jump"], json!("echo"));
        assert_eq!(rows[1]["id"], json!("line:1000:0"));
    }

    #[test]
    fn session_activity_derive_dedupes_a_repeated_write() {
        let line = r#"{"ts_ms":5,"kind":"mcp","device_id":"d","tool":"terminal.write","caller":"client","token_id":"tok","evidence":{"session":"s","input":"x"},"sentence":"w","status":200}"#;
        let lines = sa_json(&format!("[{line},{line}]"));
        let derived = session_activity_derive(
            &lines,
            &json!([]),
            "d",
            "s",
            &json!({ "tok": "Token Name" }),
            2000.0,
        );
        let rows = derived["rows"].as_array().expect("rows");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["actor"]["label"], json!("Token Name"));
        assert_eq!(rows[0]["title"], json!("x"));
    }

    const CARD_NOW: f64 = 2_000_000.0;

    fn card_value(text: &str) -> Value {
        serde_json::from_str(text).expect("test card value is JSON")
    }

    fn card_keys(rows: &[Value]) -> Vec<String> {
        rows.iter()
            .map(|row| {
                row.get("key")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            })
            .collect()
    }

    #[test]
    fn update_card_version_text_names_its_comparison() {
        assert_eq!(version_text("0.3.290", None), "0.3.290");
        assert_eq!(
            version_text("0.3.290", Some(&Value::Null)),
            "0.3.290 · release unknown"
        );
        let fleet = card_value(r#"{"version":"0.3.292","from":"fleet"}"#);
        assert_eq!(
            version_text("0.3.290", Some(&fleet)),
            "0.3.290 · behind the fleet's 0.3.292"
        );
        // Missing trailing zeroes name the same release.
        let installer = card_value(r#"{"version":"0.3.290.0","from":"installer"}"#);
        assert_eq!(
            version_text("0.3.290", Some(&installer)),
            "0.3.290 · current (the release)"
        );
        let ahead = card_value(r#"{"version":"0.3.289","from":"installer"}"#);
        assert_eq!(
            version_text("0.3.290", Some(&ahead)),
            "0.3.290 · ahead of the release 0.3.289"
        );
        let nightly = card_value(r#"{"version":"nightly","from":"fleet"}"#);
        assert_eq!(
            version_text("0.3.290", Some(&nightly)),
            "0.3.290 · release nightly"
        );
    }

    #[test]
    fn update_card_leads_with_the_applied_running_version() {
        let device = card_value(
            r#"{"version":"0.3.290","update":{"current":"0.3.290","last_update":{"outcome":"applied","to":"0.3.290","at_ms":900},"last_check":{"at_ms":950}},"host":{"restarts":[{"at_ms":800}]}}"#,
        );
        let rows = update_rows(&device, CARD_NOW, None);
        assert_eq!(
            card_keys(&rows),
            vec!["applied", "result", "check", "channel"]
        );
        assert_eq!(rows[0]["text"], json!("0.3.290"));
        assert_eq!(rows[1]["atMs"].as_f64(), Some(900.0));
        assert_eq!(rows[2]["atMs"].as_f64(), Some(950.0));
        assert_eq!(rows[3]["text"], json!("not reported"));
        assert_eq!(rows[3]["absent"], json!(true));

        // A record from before this start keeps its outcome row, qualified.
        let after = card_value(
            r#"{"update":{"current":"0.3.290","last_update":{"outcome":"applied","to":"0.3.290","at_ms":900}},"host":{"restarts":[{"at_ms":1000}]}}"#,
        );
        let rows = update_rows(&after, CARD_NOW, None);
        let outcome = rows
            .iter()
            .find(|row| row["key"] == json!("outcome"))
            .expect("outcome row");
        assert_eq!(outcome["text"], json!("applied · before this start"));
    }

    #[test]
    fn update_card_splits_running_and_target_when_they_differ() {
        let device = card_value(
            r#"{"update":{"current":"0.3.280","last_update":{"outcome":"applied","to":"0.3.290","at_ms":900}},"host":{"restarts":[{"at_ms":800}]}}"#,
        );
        let rows = update_rows(&device, CARD_NOW, None);
        assert_eq!(
            card_keys(&rows),
            vec!["running", "target", "outcome", "result", "check", "channel"]
        );
        assert_eq!(rows[0]["text"], json!("0.3.280"));
        assert_eq!(rows[1]["text"], json!("0.3.290"));
        // The result row bounds the missing check: the record is absent before this update.
        assert_eq!(rows[4]["text"], json!("not recorded before this update"));
        assert_eq!(rows[4]["absent"], json!(true));
    }

    #[test]
    fn update_card_rollback_to_running_replaces_the_running_row() {
        let device = card_value(
            r#"{"update":{"current":"0.3.280","rolled_back_to":"0.3.280","last_update":{"outcome":"rolled_back","to":"0.3.291","at_ms":900}}}"#,
        );
        let rows = update_rows(&device, CARD_NOW, None);
        assert!(!card_keys(&rows).contains(&"running".to_string()));
        let back = rows
            .iter()
            .find(|row| row["key"] == json!("rolled_back_to"))
            .expect("rollback row");
        assert_eq!(back["text"], json!("0.3.280"));
        let outcome = rows
            .iter()
            .find(|row| row["key"] == json!("outcome"))
            .expect("outcome row");
        assert_eq!(outcome["text"], json!("rolled back"));
        // The result row dates the answer, so the missing check says which order it proves.
        let check = rows
            .iter()
            .find(|row| row["key"] == json!("check"))
            .expect("check row");
        assert_eq!(check["text"], json!("not recorded before this update"));
    }

    #[test]
    fn update_card_draws_the_verdict_when_no_swap_answer_was_folded_in() {
        let device = card_value(
            r#"{"version":"0.3.280","update":{"current":"0.3.280","verdict":{"outcome":"started","detail":"started 0.3.280"}},"host":{"restarts":[{"at_ms":800}]}}"#,
        );
        let rows = update_rows(&device, CARD_NOW, None);
        assert_eq!(
            card_keys(&rows),
            vec!["running", "verdict", "check", "channel"]
        );
        assert_eq!(rows[1]["text"], json!("started · started 33m ago"));
    }

    #[test]
    fn update_card_states_absence_rather_than_an_empty_grid() {
        let rows = update_rows(&card_value("{}"), CARD_NOW, None);
        assert_eq!(
            card_keys(&rows),
            vec!["target", "outcome", "result", "check", "channel"]
        );
        for row in rows.iter().take(4) {
            assert_eq!(row["text"], json!("not recorded"));
            assert_eq!(row["absent"], json!(true));
        }
        assert_eq!(rows[4]["text"], json!("not reported"));
        assert_eq!(rows[4]["absent"], json!(true));
    }

    fn version_value(text: Option<&str>) -> Value {
        text.map_or(Value::Null, |text| json!(text))
    }

    #[test]
    fn versions_below_orders_numerically_and_refuses_non_versions() {
        let below = |left: Option<&str>, right: Option<&str>| {
            version_below_value(Some(&version_value(left)), Some(&version_value(right)))
        };
        assert!(below(Some("0.3.9"), Some("0.3.10")));
        assert!(!below(Some("0.3.10"), Some("0.3.9")));
        // Missing trailing zeroes are the same release.
        assert!(!below(Some("0.3.284"), Some("0.3.284.0")));
        assert!(below(Some("0.3"), Some("0.3.0.1")));
        // An unknown side draws no cue.
        assert!(!below(None, Some("0.3.290")));
        assert!(!below(Some("0.3.290"), None));
        assert!(!below(Some("nightly"), Some("0.3.290")));
        assert!(!below(Some(""), Some("0.3.290")));
        assert!(!below(Some(" 0.3.290 "), Some("0.3.290")));
    }

    #[test]
    fn versions_relation_names_the_side_or_nothing() {
        let relation = |left: &str, right: &str| {
            version_relation_value(Some(&json!(left)), Some(&json!(right)))
        };
        assert_eq!(relation("0.3.290", "0.3.290.0"), json!("current"));
        assert_eq!(relation("0.3.289", "0.3.290"), json!("behind"));
        assert_eq!(relation("0.3.291", "0.3.290"), json!("ahead"));
        assert_eq!(relation("nightly", "0.3.290"), Value::Null);
    }

    #[test]
    fn versions_fleet_newest_and_release_target_agree() {
        let fleet = |devices: &str| fleet_newest_version(&parse_json_or_null(devices));
        assert_eq!(fleet("[]"), Value::Null);
        assert_eq!(
            fleet(r#"[{"version":"0.3.290"},{"version":null},{"version":"0.3.292"},{}]"#),
            json!("0.3.292")
        );
        assert_eq!(
            fleet(r#"[{"version":"0.3.10"},{"version":"0.3.9"}]"#),
            json!("0.3.10")
        );
        let target = |devices: &str, installer: &str| {
            release_target(&parse_json_or_null(devices), &parse_json_or_null(installer))
        };
        assert_eq!(target("[]", "null"), Value::Null);
        assert_eq!(
            target("[]", r#"{"available":true,"version":"0.3.292"}"#),
            json!({"version":"0.3.292","from":"installer"})
        );
        assert_eq!(
            target(r#"[{"version":"0.3.290"}]"#, "null"),
            json!({"version":"0.3.290","from":"fleet"})
        );
        assert_eq!(
            target(
                r#"[{"version":"0.3.290"}]"#,
                r#"{"available":true,"version":"0.3.292"}"#
            ),
            json!({"version":"0.3.292","from":"installer"})
        );
        assert_eq!(
            target(
                r#"[{"version":"0.3.292"}]"#,
                r#"{"available":true,"version":"0.3.290"}"#
            ),
            json!({"version":"0.3.292","from":"fleet"})
        );
        // A staged release the console cannot read is no staging.
        assert_eq!(
            target(
                r#"[{"version":"0.3.290"}]"#,
                r#"{"available":false,"version":"0.3.292"}"#
            ),
            json!({"version":"0.3.290","from":"fleet"})
        );
    }

    fn machine_json(text: &str) -> Value {
        serde_json::from_str(text).expect("test machine value is JSON")
    }

    #[test]
    fn machine_rows_draw_only_outcome_rows_from_foreign_doors() {
        let pairs = machine_json(
            r#"[
              {"row":{"seq":1,"ts":"2026-01-01T00:00:00Z","type":"call.finished","tool":"files.read","ok":true,"door":"panel"},"tsMs":1000},
              {"row":{"seq":2,"ts":"x","type":"call.denied","tool":"runs.exec","ok":false,"door":"mesh","reason":"nope"},"tsMs":null},
              {"row":{"seq":3,"ts":"x","type":"call.started","tool":"files.read","door":"panel"},"tsMs":1000},
              {"row":{"seq":4,"ts":"x","type":"call.finished","tool":"files.read","door":"console"},"tsMs":1000},
              {"row":{"seq":5,"ts":"x","type":"call.finished","tool":"files.read"},"tsMs":1000},
              {"row":{"seq":6,"ts":"x","type":"call.finished","door":"panel"},"tsMs":1000}
            ]"#,
        );
        let lines = machine_row_lines(&pairs, "dev", "Machine", 5000.0);
        let lines = lines.as_array().expect("rows");
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["ts_ms"].as_f64(), Some(1000.0));
        assert_eq!(lines[0]["status"].as_f64(), Some(200.0));
        assert_eq!(lines[0]["machine_seq"], json!(1));
        assert_eq!(lines[0]["door"], json!("panel"));
        assert_eq!(lines[0]["device_id"], json!("dev"));
        // An unreadable moment falls back to this page's clock, never to a guessed one.
        assert_eq!(lines[1]["ts_ms"].as_f64(), Some(5000.0));
        assert_eq!(lines[1]["status"].as_f64(), Some(424.0));
        assert_eq!(
            lines[1]["sentence"],
            json!(live_call_sentence(
                "Machine",
                "call.denied",
                "runs.exec",
                Some("nope")
            ))
        );
    }

    #[test]
    fn machine_merge_keeps_the_consoles_row_and_orders_the_rest() {
        let console = machine_json(
            r#"[
              {"ts_ms":300,"kind":"mcp","tool":"a","status":200,"trace":"t1"},
              {"ts_ms":100,"kind":"mcp","tool":"b","status":200}
            ]"#,
        );
        let machine = machine_json(
            r#"[
              {"ts_ms":300,"tool":"a","status":200,"trace":"t1"},
              {"ts_ms":100,"tool":"b","status":200},
              {"ts_ms":200,"tool":"c","status":200},
              {"ts_ms":50,"tool":"d","status":200}
            ]"#,
        );
        // The trace joins the proxied call; the composite key catches the untraced half.
        let contributed = machine_contribution(&console, &machine);
        assert_eq!(contributed.len(), 2);
        let merged = merge_machine_rows(&console, &machine);
        let merged = merged.as_array().expect("merged");
        let moments: Vec<f64> = merged
            .iter()
            .map(|line| line["ts_ms"].as_f64().expect("moment"))
            .collect();
        assert_eq!(moments, vec![300.0, 200.0, 100.0, 50.0]);
        // Nothing to add: the console's own list comes back as it was.
        assert_eq!(
            merge_machine_rows(&console, &json!([])),
            Value::Array(console.as_array().unwrap().clone())
        );
    }

    #[test]
    fn machine_counts_and_sentence_state_what_was_read() {
        let counts = machine_counts(
            &machine_json(r#"{"state":"failed","error":"boom.","answer":null}"#),
            0.0,
        );
        assert_eq!(counts["journal"], json!(false));
        assert_eq!(counts["unknown"], json!(false));
        assert_eq!(
            machine_sentence(&counts),
            json!("The machine's own journal was not read: boom.")
        );
        // An answer that names no journal is not a record the page read.
        let counts = machine_counts(
            &machine_json(r#"{"state":"read","answer":{"journal":true,"unknown":true}}"#),
            0.0,
        );
        assert_eq!(counts["journal"], json!(false));
        assert_eq!(
            machine_sentence(&counts),
            json!("The machine's own journal was not read: this machine does not offer it.")
        );
        let counts = machine_counts(
            &machine_json(r#"{"state":"read","answer":{"journal":true,"unknown":false}}"#),
            2.0,
        );
        assert_eq!(counts["journal"], json!(true));
        assert_eq!(
            machine_sentence(&counts),
            json!("2 of these calls are on the machine's record, not this console's.")
        );
        let counts = machine_counts(
            &machine_json(r#"{"state":"read","answer":{"journal":true}}"#),
            1.0,
        );
        assert_eq!(
            machine_sentence(&counts),
            json!("1 of these calls is on the machine's record, not this console's.")
        );
        // Nothing to say when the console's own record already holds the calls.
        let counts = machine_counts(
            &machine_json(r#"{"state":"read","answer":{"journal":true}}"#),
            0.0,
        );
        assert_eq!(machine_sentence(&counts), Value::Null);
    }

    #[test]
    fn machine_record_sentence_explains_the_missing_console_line() {
        assert_eq!(
            machine_record_sentence(&machine_json(r#"{"machine_seq":3,"door":"panel"}"#)),
            json!("This call is only in the machine's own journal; the console never proxied it. It arrived through the panel.")
        );
        // An audit row that now carries a machine_seq is still the console's row.
        assert_eq!(
            machine_record_sentence(&machine_json(r#"{"machine_seq":3}"#)),
            Value::Null
        );
        assert_eq!(
            machine_record_sentence(&machine_json(r#"{"machine_seq":3,"door":null}"#)),
            json!("This call is only in the machine's own journal; the console never proxied it.")
        );
        assert_eq!(
            machine_record_sentence(&machine_json(r#"{"door":"panel"}"#)),
            Value::Null
        );
    }

    fn token_words(entry_json: &str, machines_json: &str, current: Option<&str>, shorts_json: &str) -> Value {
        serde_json::from_str(&token_scope_label_json(
            entry_json,
            machines_json,
            current.map(str::to_string),
            shorts_json,
        ))
        .unwrap()
    }

    #[test]
    fn token_scope_reads_kind_then_shape_then_unknown() {
        // The written kind wins over a contradicting scope shape.
        assert_eq!(token_scope_json(r#"{"kind":"fleet","device_id":"d1"}"#), "fleet");
        assert_eq!(token_scope_json(r#"{"kind":"device","device_id":""}"#), "device");
        // Otherwise the shape: recorded ids are the fleet scope, a device_id the single machine.
        assert_eq!(token_scope_json(r#"{"device_id":"","device_ids":["d1"]}"#), "fleet");
        assert_eq!(token_scope_json(r#"{"device_id":"d1","device_ids":[]}"#), "device");
        assert_eq!(token_scope_json(r#"{"device_ids":["d1"],"device_id":"d1"}"#), "fleet");
        assert_eq!(token_scope_json(r#"{"kind":"other","device_id":"d1"}"#), "device");
        // Neither fact proven is unknown, never a guessed door.
        assert_eq!(token_scope_json(r#"{"device_id":""}"#), "unknown");
        assert_eq!(token_scope_json(r#"{}"#), "unknown");
        assert_eq!(token_scope_json("null"), "unknown");
    }

    #[test]
    fn token_scope_label_names_the_door_and_the_reach() {
        let machines = r#"[{"id":"d1","name":"workshop"},{"id":"d2","name":"attic"}]"#;
        let shorts = r#"{"d1":"d1","d2":"d2","d3":"d3"}"#;
        // The sheet's own machine, and another machine by name.
        let own = token_words(r#"{"device_id":"d1"}"#, machines, Some("d1"), shorts);
        assert_eq!(own["label"], json!("this machine"));
        assert_eq!(own["door"], json!("device · /mcp/d1"));
        assert_eq!(
            own["title"],
            json!("This token is accepted at /mcp/d1. Minted for the machine this sheet was opened on.")
        );
        let other = token_words(r#"{"device_id":"d2"}"#, machines, Some("d1"), shorts);
        assert_eq!(other["label"], json!("attic"));
        assert_eq!(
            other["title"],
            json!("This token is accepted at /mcp/d2. Minted for attic.")
        );
        // A machine with an empty name falls back to the seam's short spelling.
        let unnamed = token_words(
            r#"{"device_id":"d9"}"#,
            r#"[{"id":"d9","name":""}]"#,
            None,
            r#"{"d9":"d9short"}"#,
        );
        assert_eq!(unnamed["label"], json!("d9short"));
        assert_eq!(unnamed["door"], json!("device · /mcp/d9short"));
        // The fleet: names in recorded order, capped at three shown with the rest counted.
        let fleet = token_words(
            r#"{"device_id":"","device_ids":["d1","d2","d3","d4","d5"]}"#,
            machines,
            Some("d1"),
            r#"{"d1":"d1","d2":"d2","d3":"d3","d4":"d4","d5":"d5"}"#,
        );
        assert_eq!(fleet["door"], json!("fleet · /mcp/all"));
        assert_eq!(fleet["label"], json!("workshop, attic, d3 and 2 more"));
        assert_eq!(
            fleet["title"],
            json!("This token is accepted at /mcp/all. Covers 5 machines: workshop, attic, d3, d4, d5. It reaches only the machines recorded on it; a machine enrolled after it was minted is not covered.")
        );
        let one = token_words(r#"{"device_id":"","device_ids":["d1"]}"#, machines, None, shorts);
        assert_eq!(one["label"], json!("workshop"));
        assert!(one["title"].as_str().unwrap().contains("Covers 1 machine: workshop."));
        // No recorded machines is said plainly, and the title still carries the rule.
        let none = token_words(r#"{"kind":"fleet","device_id":""}"#, machines, None, shorts);
        assert_eq!(none["label"], json!("no machines recorded"));
        assert_eq!(
            none["title"],
            json!("This token is accepted at /mcp/all. Covers 0 machines: . It reaches only the machines recorded on it; a machine enrolled after it was minted is not covered.")
        );
        // Unknown, and a written device kind with no machine, each name their missing fact.
        let unknown = token_words(r#"{"device_id":""}"#, machines, None, shorts);
        assert_eq!(unknown["door"], json!("unknown · endpoint not recorded"));
        assert_eq!(unknown["label"], json!("scope not recorded"));
        let nameless = token_words(r#"{"kind":"device","device_id":""}"#, machines, None, shorts);
        assert_eq!(nameless["door"], json!("device · endpoint not recorded"));
        assert_eq!(nameless["label"], json!("machine not recorded"));
    }

    #[test]
    fn token_merge_rows_keeps_the_first_copy_and_the_primary_order() {
        // The read's copy wins over the created row's copy of the same record.
        let merged: Value = serde_json::from_str(&token_merge_rows_json(
            r#"[[{"id":"a","name":"from read","created_at_ms":5}],[{"id":"a","name":"from create","created_at_ms":5},{"id":"b","name":"newer","created_at_ms":9}]]"#,
        ))
        .unwrap();
        let rows = merged.as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["id"], json!("b"));
        assert_eq!(rows[1]["name"], json!("from read"));
        // Equal creation moments keep first-seen order here; the seam's stable re-sort is what
        // applies the localeCompare tie-break (its oracle test pins that end state).
        let tied: Value = serde_json::from_str(&token_merge_rows_json(
            r#"[[{"id":"b","created_at_ms":5}],[{"id":"a","created_at_ms":5},{"id":"c","created_at_ms":1}]]"#,
        ))
        .unwrap();
        let ids: Vec<&str> = tied
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["b", "a", "c"]);
        assert_eq!(token_merge_rows_json("[]"), "[]");
        assert_eq!(token_merge_rows_json("null"), "[]");
    }

    #[test]
    fn audit_range_text_names_one_day_or_both_ends() {
        // `month` is zero-based, as `Date#getMonth` is: 10 is November.
        let day = json!({"year":2026,"month":10,"day":5,"hours":9,"minutes":0});
        let later = json!({"year":2026,"month":10,"day":5,"hours":17,"minutes":30});
        let next = json!({"year":2026,"month":10,"day":6,"hours":8,"minutes":5});
        assert_eq!(range_text_value(&day, &later), "09:00–17:30 of 2026-11-05");
        assert_eq!(
            range_text_value(&day, &next),
            "2026-11-05 09:00 – 2026-11-06 08:05"
        );
        // The minute field is padded, not the hour alone.
        let early = json!({"year":2026,"month":0,"day":1,"hours":0,"minutes":5});
        assert_eq!(
            range_text_value(&early, &early),
            "00:05–00:05 of 2026-01-01"
        );
    }

    #[test]
    fn audit_range_sentence_states_every_bound_it_has() {
        let from = json!({"year":2026,"month":10,"day":5,"hours":9,"minutes":0});
        let to = json!({"year":2026,"month":10,"day":5,"hours":17,"minutes":0});
        let none = Value::Null;
        assert_eq!(
            range_sentence_value(&from, &to, 342.0, &none, &none),
            "Showing 09:00–17:00 of 2026-11-05, 342 records"
        );
        assert_eq!(
            range_sentence_value(&from, &to, 1.0, &none, &none),
            "Showing 09:00–17:00 of 2026-11-05, 1 record"
        );
        let facts = json!({
            "since": {"year":2026,"month":9,"day":22,"hours":10,"minutes":55},
            "bounded": true,
            "scan_limit": 50000,
            "at_limit": true
        });
        assert_eq!(
            range_sentence_value(
                &from,
                &to,
                1000.0,
                &facts,
                &json!({"matched":44,"drawn":993})
            ),
            "Showing the newest 1,000 records of 09:00–17:00 of 2026-11-05 — the window's limit; \
since 2026-10-22 10:55; the 50,000-record scan bound cut it; 44 of the 993 calls match the filters"
        );
        // An untouched bound says nothing about itself.
        let unanswered = json!({"since": null, "bounded": false, "at_limit": false});
        assert_eq!(
            range_sentence_value(
                &from,
                &to,
                2.0,
                &unanswered,
                &json!({"matched":2,"drawn":2})
            ),
            "Showing 09:00–17:00 of 2026-11-05, 2 records"
        );
    }

    #[test]
    fn audit_clock_input_is_the_fields_local_to_the_minute() {
        let fields = json!({"year":2026,"month":10,"day":5,"hours":9,"minutes":7});
        assert_eq!(
            serde_json::from_str::<Value>(&audit_clock_input_json(&fields.to_string())).unwrap(),
            json!("2026-11-05T09:07")
        );
    }

    #[test]
    fn audit_range_query_round_trips_only_a_range() {
        let query = |from: &str, to: &str| {
            serde_json::from_str::<Value>(&audit_parse_range_query_json(from, to)).unwrap()
        };
        assert_eq!(
            query("\"100\"", "\"200\""),
            json!({"from":100.0,"to":200.0})
        );
        // Leading zeros are a number, as JS reads them.
        assert_eq!(query("\"007\"", "\"8\""), json!({"from":7.0,"to":8.0}));
        // Not a range: missing, non-decimal, unsafe, or backwards.
        assert_eq!(query("null", "\"200\""), Value::Null);
        assert_eq!(query("\"1.5\"", "\"200\""), Value::Null);
        assert_eq!(query("\"-1\"", "\"200\""), Value::Null);
        assert_eq!(query("\"99999999999999999999\"", "\"200\""), Value::Null);
        assert_eq!(query("\"200\"", "\"200\""), Value::Null);
        assert_eq!(
            serde_json::from_str::<Value>(&audit_range_query_json(1000.9, 2000.1)).unwrap(),
            json!("from=1000&to=2000")
        );
    }

    #[test]
    fn audit_preset_range_decides_rolling_and_calendar_windows() {
        let preset = |name: &str| {
            serde_json::from_str::<Value>(&audit_preset_range_json(
                name,
                10_000.0,
                4_000.0,
                -82_400_000.0,
            ))
            .unwrap()
        };
        assert_eq!(preset("hour"), json!({"from": -3_590_000.0, "to": 10_000.0}));
        assert_eq!(preset("today"), json!({"from": 4_000.0, "to": 10_000.0}));
        assert_eq!(
            preset("yesterday"),
            json!({"from": -82_400_000.0, "to": 4_000.0})
        );
        assert_eq!(preset("week"), json!({"from": -604_790_000.0, "to": 10_000.0}));
        assert_eq!(preset("bogus"), Value::Null);
    }

    fn audit_span(lines_json: &str) -> Option<Value> {
        audit_window_span_json(lines_json).map(|text| serde_json::from_str(&text).unwrap())
    }

    #[test]
    fn audit_window_span_takes_the_finite_ends_in_either_order() {
        assert_eq!(
            audit_span(r#"[{"ts_ms":30},{"ts_ms":10},{"ts_ms":20}]"#),
            Some(json!({ "oldest_ts_ms": 10.0, "newest_ts_ms": 30.0 }))
        );
        // A line with no finite moment — text, null, absent, or non-finite in JSON's spelling
        // of it — is not evidence for either end.
        assert_eq!(
            audit_span(r#"[{"ts_ms":30},{"ts_ms":null},{"ts_ms":"10"},{"other":1},{"ts_ms":10.5}]"#),
            Some(json!({ "oldest_ts_ms": 10.5, "newest_ts_ms": 30.0 }))
        );
        assert_eq!(audit_span("[]"), None);
        assert_eq!(audit_span(r#"[{"ts_ms":null},{}]"#), None);
        assert_eq!(audit_span("null"), None);
        assert_eq!(audit_span("not json"), None);
    }

    #[test]
    fn audit_source_sentence_states_file_then_window_as_separate_facts() {
        // Components are local-calendar facts the seam read: [year, month0, day, h, m, s].
        let moments = r#"{
            "oldest": [2026, 10, 2, 9, 12, 0],
            "rotated_oldest": [2026, 10, 2, 3, 10, 0],
            "window_oldest": [2026, 10, 5, 16, 30, 5],
            "window_newest": [2026, 10, 5, 17, 0, 0]
        }"#;
        let source = r#"{"file":"audit.jsonl","bytes":8808038,"oldest_ts_ms":1,"rotated":{"oldest_ts_ms":2}}"#;
        let sentence = |source_json: &str, window_json: &str, moments_json: &str| {
            audit_source_sentence_json(source_json, window_json, moments_json)
        };
        assert_eq!(
            sentence(source, "null", moments).as_deref(),
            Some("Reading audit.jsonl — 8.4 MiB, lines since 2026-11-02 09:12; rotated once, older lines start 2026-11-02 03:10.")
        );
        assert_eq!(
            sentence(source, r#"{"oldest_ts_ms":10,"newest_ts_ms":20}"#, moments).as_deref(),
            Some("Reading audit.jsonl — 8.4 MiB, lines since 2026-11-02 09:12; rotated once, older lines start 2026-11-02 03:10. This window: 2026-11-05 16:30 → 2026-11-05 17:00.")
        );
        // One moment draws no arrow; two moments in one minute keep their seconds.
        assert_eq!(
            sentence(source, r#"{"oldest_ts_ms":10,"newest_ts_ms":10}"#, moments).as_deref(),
            Some("Reading audit.jsonl — 8.4 MiB, lines since 2026-11-02 09:12; rotated once, older lines start 2026-11-02 03:10. This window: 2026-11-05 16:30.")
        );
        let tight_moments = r#"{"window_oldest":[2026,10,5,16,30,5],"window_newest":[2026,10,5,16,30,7]}"#;
        assert_eq!(
            sentence(r#"{"file":"audit.jsonl","bytes":0}"#, r#"{"oldest_ts_ms":10,"newest_ts_ms":11}"#, tight_moments).as_deref(),
            Some("Reading audit.jsonl — 0 B. This window: 2026-11-05 16:30:05 → 2026-11-05 16:30:07.")
        );
        // No predecessor, or one whose first line could not be read, says no more than it can.
        assert_eq!(
            sentence(r#"{"file":"audit.jsonl","bytes":8808038,"oldest_ts_ms":1}"#, "null", moments).as_deref(),
            Some("Reading audit.jsonl — 8.4 MiB, lines since 2026-11-02 09:12.")
        );
        assert_eq!(
            sentence(r#"{"file":"audit.jsonl","bytes":8808038,"oldest_ts_ms":1,"rotated":{}}"#, "null", moments).as_deref(),
            Some("Reading audit.jsonl — 8.4 MiB, lines since 2026-11-02 09:12; rotated once.")
        );
        // A reversed or unproven window states the file alone.
        for window in [
            "null",
            r#"{"oldest_ts_ms":20,"newest_ts_ms":10}"#,
            r#"{"oldest_ts_ms":null,"newest_ts_ms":10}"#,
            r#"{}"#,
        ] {
            assert_eq!(
                sentence(r#"{"file":"audit.jsonl","bytes":0}"#, window, "{}").as_deref(),
                Some("Reading audit.jsonl — 0 B."),
                "{window}"
            );
        }
        // No file, no sentence.
        for source_json in ["null", "{}", r#"{"file":""}"#, "not json"] {
            assert_eq!(sentence(source_json, "null", "{}"), None, "{source_json}");
        }
        // The byte scale: whole bytes, then one JS-toFixed decimal of KiB/MiB.
        assert_eq!(audit_bytes_label(0.0), "0 B");
        assert_eq!(audit_bytes_label(1023.0), "1023 B");
        assert_eq!(audit_bytes_label(1024.0), "1.0 KiB");
        assert_eq!(audit_bytes_label(1536.0), "1.5 KiB");
        assert_eq!(audit_bytes_label(8_808_038.0), "8.4 MiB");
    }

    fn session_args(cache_json: &str) -> Value {
        serde_json::from_str(&session_list_args_json(cache_json)).unwrap()
    }

    fn session_merged(base_json: &str, delta_json: &str) -> Option<Value> {
        session_merge_delta_json(base_json, delta_json)
            .map(|text| serde_json::from_str(&text).unwrap())
    }

    fn session_interpret(cache_json: &str, answer_json: &str) -> Value {
        serde_json::from_str(&session_list_interpret_json(cache_json, answer_json)).unwrap()
    }

    #[test]
    fn session_list_args_names_only_a_safe_revision() {
        assert_eq!(session_args("null"), json!({}));
        assert_eq!(session_args(r#"{"items":[]}"#), json!({}));
        assert_eq!(session_args(r#"{"rev":42,"items":[]}"#), json!({ "sinceRev": 42 }));
        assert_eq!(session_args(r#"{"rev":0,"items":[]}"#), json!({ "sinceRev": 0 }));
        assert_eq!(session_args(r#"{"rev":-7,"items":[]}"#), json!({ "sinceRev": -7 }));
        assert_eq!(
            session_args(r#"{"rev":9007199254740991,"items":[]}"#),
            json!({ "sinceRev": 9007199254740991_u64 })
        );
        // Beyond the safe range, fractional, or not a number: no revision is named.
        for cache in [
            r#"{"rev":9007199254740992,"items":[]}"#,
            r#"{"rev":1.5,"items":[]}"#,
            r#"{"rev":"42","items":[]}"#,
            r#"{"rev":null,"items":[]}"#,
            r#"{"rev":true,"items":[]}"#,
        ] {
            assert_eq!(session_args(cache), json!({}), "{cache}");
        }
    }

    #[test]
    fn session_merge_delta_updates_appends_and_removes_by_id() {
        let base = r#"{"rev":10,"items":[{"id":"c","started_at_ms":300},{"id":"a","started_at_ms":100},{"id":"b","started_at_ms":200}]}"#;
        let delta = r#"{"rev":11,"items":[{"id":"b","started_at_ms":900},{"id":"d","started_at_ms":400}],"removed":["a"]}"#;
        let merged = session_merged(base, delta).unwrap();
        assert_eq!(merged["rev"], json!(11));
        assert_eq!(merged["items"], json!([
            {"id":"c","started_at_ms":300},
            {"id":"b","started_at_ms":900},
            {"id":"d","started_at_ms":400}
        ]));
        // An empty delta keeps the cached rows and takes the new revision.
        let kept = session_merged(base, r#"{"rev":12,"items":[],"removed":[]}"#).unwrap();
        assert_eq!(kept["rev"], json!(12));
        assert_eq!(kept["items"].as_array().unwrap().len(), 3);
        // Removal beats an update of the same id, in either walk.
        let removed_update = session_merged(
            base,
            r#"{"rev":11,"items":[{"id":"b","started_at_ms":900}],"removed":["b"]}"#,
        )
        .unwrap();
        let ids: Vec<&str> = removed_update["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["c", "a"]);
    }

    #[test]
    fn session_merge_delta_pairs_its_duplicates_the_way_the_page_did() {
        // The delta's last copy of a cached id is the update that lands in place.
        let base = r#"{"rev":1,"items":[{"id":"a","v":1}]}"#;
        let delta = r#"{"rev":2,"items":[{"id":"a","v":2},{"id":"a","v":3}],"removed":[]}"#;
        let merged = session_merged(base, delta).unwrap();
        assert_eq!(merged["items"], json!([{"id":"a","v":3}]));
        // A new id arriving twice in the delta appends twice, in delta order.
        let both_new = session_merged(
            base,
            r#"{"rev":2,"items":[{"id":"n","v":1},{"id":"n","v":2}],"removed":[]}"#,
        )
        .unwrap();
        assert_eq!(both_new["items"], json!([
            {"id":"a","v":1},
            {"id":"n","v":1},
            {"id":"n","v":2}
        ]));
        // A cached id listed twice is walked twice, the update consumed by the first walk.
        let base_dup = r#"{"rev":1,"items":[{"id":"a","v":1},{"id":"a","v":9}]}"#;
        let walked = session_merged(base_dup, delta).unwrap();
        assert_eq!(walked["items"], json!([{"id":"a","v":3},{"id":"a","v":9}]));
    }

    #[test]
    fn session_merge_delta_refuses_what_it_cannot_pair() {
        let base = r#"{"rev":10,"items":[]}"#;
        for (base_json, delta_json) in [
            (r#"{"items":[]}"#, r#"{"rev":11,"items":[],"removed":[]}"#),
            (r#"{"rev":1.5,"items":[]}"#, r#"{"rev":11,"items":[],"removed":[]}"#),
            (r#"{"rev":"10","items":[]}"#, r#"{"rev":11,"items":[],"removed":[]}"#),
            (base, r#"{"rev":9007199254740992,"items":[],"removed":[]}"#),
            (base, r#"{"rev":11,"items":{},"removed":[]}"#),
            (base, r#"{"rev":11,"items":[],"removed":"a"}"#),
            (base, r#"{"rev":11,"items":[]}"#),
            ("null", r#"{"rev":11,"items":[],"removed":[]}"#),
        ] {
            assert_eq!(session_merged(base_json, delta_json), None, "{base_json} {delta_json}");
        }
    }

    #[test]
    fn session_list_interpret_reads_full_delta_and_miss_answers() {
        let cache = r#"{"rev":10,"items":[{"id":"a"}]}"#;
        // A stale answer is a miss against the cache as it stood, rows or not.
        for answer in [r#"{"stale":true,"rev":"10"}"#, r#"{"stale":true,"items":[{"id":"z"}]}"#] {
            let read = session_interpret(cache, answer);
            assert_eq!(read["refetch"], json!(true), "{answer}");
            assert_eq!(read["cache"], serde_json::from_str::<Value>(cache).unwrap());
        }
        // No rows of any shape is a miss; with no cache the miss cache is the empty list.
        for answer in ["42", r#""text""#, "null", r#"{"rev":11}"#] {
            assert_eq!(session_interpret(cache, answer)["refetch"], json!(true), "{answer}");
            assert_eq!(
                session_interpret("null", answer)["cache"],
                json!({ "items": [] }),
                "{answer}"
            );
        }
        // A bare array is a full list with no revision to keep.
        let bare = session_interpret(cache, r#"[{"id":"a"},{"id":"b"}]"#);
        assert_eq!(bare["refetch"], json!(false));
        assert_eq!(bare["cache"], json!({ "items": [{"id":"a"},{"id":"b"}] }));
        // A full object list keeps its revision only when it is a safe integer.
        let full = session_interpret(cache, r#"{"items":[{"id":"a"}],"rev":11}"#);
        assert_eq!(full["cache"], json!({ "rev": 11, "items": [{"id":"a"}] }));
        let fractional = session_interpret(cache, r#"{"items":[{"id":"a"}],"rev":1.5}"#);
        assert_eq!(fractional["cache"], json!({ "items": [{"id":"a"}] }));
        // A delta merges against a paired cache...
        let delta = r#"{"rev":11,"items":[{"id":"b"}],"removed":["a"]}"#;
        let merged = session_interpret(cache, delta);
        assert_eq!(merged["refetch"], json!(false));
        assert_eq!(merged["cache"], json!({ "rev": 11, "items": [{"id":"b"}] }));
        // ...and misses against a cache with no revision to pair with: the old cache stands.
        let unpaired = session_interpret(r#"{"items":[{"id":"a"}]}"#, delta);
        assert_eq!(unpaired["refetch"], json!(true));
        assert_eq!(unpaired["cache"], json!({ "items": [{"id":"a"}] }));
        let nocache = session_interpret("null", delta);
        assert_eq!(nocache["refetch"], json!(true));
        assert_eq!(nocache["cache"], json!({ "items": [] }));
        // A fractional-rev delta is still delta-shaped, so it misses rather than replacing.
        let fractional_delta = session_interpret(cache, r#"{"rev":1.5,"items":[{"id":"b"}],"removed":[]}"#);
        assert_eq!(fractional_delta["refetch"], json!(true));
    }

    #[test]
    fn audit_csv_quotes_every_cell_and_keeps_the_columns() {
        let lines = r#"[{"ts_ms":1,"kind":"mcp","device_id":"device-1","token_id":"token-1","tool":"runs.exec","status":200,"detail":"run \"a,b\" exited 0"}]"#;
        let csv = audit_csv_json(lines, r#"["2026-11-02T11:30:00.000Z"]"#, r#"["workshop"]"#, r#"["operator"]"#);
        assert_eq!(
            csv,
            "\"timestamp\",\"kind\",\"device\",\"device_id\",\"token\",\"token_id\",\"tool\",\"status\",\"detail\"\r\n\"2026-11-02T11:30:00.000Z\",\"mcp\",\"workshop\",\"device-1\",\"operator\",\"token-1\",\"runs.exec\",\"200\",\"run \"\"a,b\"\" exited 0\"\r\n"
        );
        // Absent and null ids spell empty cells; a missing status spells as JS `String()` did.
        let sparse = audit_csv_json(
            r#"[{"ts_ms":1,"kind":"mcp","device_id":null,"token_id":null,"tool":null,"detail":null}]"#,
            r#"["2026-11-02T11:30:00.000Z"]"#,
            r#"[""]"#,
            r#"[""]"#,
        );
        assert_eq!(
            sparse.lines().nth(1),
            Some("\"2026-11-02T11:30:00.000Z\",\"mcp\",\"\",\"\",\"\",\"\",\"\",\"undefined\",\"\"")
        );
        // A newline inside a field stays inside its quoted cell.
        let multiline = audit_csv_json(
            r#"[{"ts_ms":1,"kind":"mcp","detail":"one\ntwo,\"x\""}]"#,
            r#"["t"]"#,
            r#"[""]"#,
            r#"[""]"#,
        );
        assert!(multiline.contains("\"one\ntwo,\"\"x\"\"\""), "{multiline:?}");
        // No lines is the header alone, still CRLF-terminated.
        assert_eq!(
            audit_csv_json("[]", "[]", "[]", "[]"),
            "\"timestamp\",\"kind\",\"device\",\"device_id\",\"token\",\"token_id\",\"tool\",\"status\",\"detail\"\r\n"
        );
    }

    #[test]
    fn audit_export_names_spell_from_the_seam_components() {
        assert_eq!(
            audit_csv_name_json("[2026,10,2,9,5,7]"),
            "summrise-audit-20261102-090507.csv"
        );
        // The year is never padded.
        assert_eq!(
            audit_csv_name_json("[999,0,1,0,0,0]"),
            "summrise-audit-9990101-000000.csv"
        );
        // The JSONL name spans the earliest moment to one past the latest, seam components
        // in line order for both ends.
        let lines = r#"[{"ts_ms":3000},{"ts_ms":1000},{"ts_ms":2000}]"#;
        let froms = r#"[[2026,10,2,11,30,3,0],[2026,10,2,11,30,0,0],[2026,10,2,11,30,1,0]]"#;
        let tos = r#"[[2026,10,2,11,30,3,1],[2026,10,2,11,30,0,1],[2026,10,2,11,30,1,1]]"#;
        assert_eq!(
            audit_jsonl_name_json(lines, froms, tos),
            "summrise-audit-20261102T113000.000Z_to_20261102T113003.001Z.ndjson"
        );
        assert_eq!(
            audit_jsonl_name_json("[]", "[]", "[]"),
            "summrise-audit-empty.ndjson"
        );
        // A line with no numeric moment contaminates both ends, as Math.min/Max did.
        assert_eq!(
            audit_jsonl_name_json(r#"[{"ts_ms":null}]"#, "[]", "[]"),
            "summrise-audit-NaNNaNNaNTNaNNaNNaN.NaNZ_to_NaNNaNNaNTNaNNaNNaN.NaNZ.ndjson"
        );
    }

    #[test]
    fn audit_jsonl_orders_by_moment_stably_and_terminates_each_line() {
        let lines = r#"[{"ts_ms":3},{"ts_ms":1},{"ts_ms":2},{"ts_ms":1}]"#;
        let texts = r#"["three","one-a","two","one-b"]"#;
        assert_eq!(audit_jsonl_json(lines, texts), "one-a\none-b\ntwo\nthree\n");
        assert_eq!(audit_jsonl_json("[]", "[]"), "");
        // A missing text spells an empty line, as join spelled undefined.
        assert_eq!(audit_jsonl_json(r#"[{"ts_ms":1},{"ts_ms":2}]"#, r#"["only"]"#), "only\n\n");
    }

    fn fleet_facts(devices_json: &str, problems_json: &str) -> Value {
        serde_json::from_str(&fleet_facts_json(devices_json, problems_json)).unwrap()
    }

    #[test]
    fn fleet_facts_counts_machines_not_problems() {
        assert_eq!(
            fleet_facts(
                r#"[{"online":true},{"online":false},{"online":true}]"#,
                r#"["b","b","c"]"#
            ),
            json!({ "total": 3, "online": 2, "offline": 1, "needing": 2 })
        );
        assert_eq!(
            fleet_facts("[]", "[]"),
            json!({ "total": 0, "online": 0, "offline": 0, "needing": 0 })
        );
        // All online, nothing needing anyone.
        assert_eq!(
            fleet_facts(r#"[{"online":true},{"online":true}]"#, "[]"),
            json!({ "total": 2, "online": 2, "offline": 0, "needing": 0 })
        );
        // All offline, and every one of them needing a person: the counts stay independent.
        assert_eq!(
            fleet_facts(r#"[{"online":false},{"online":false}]"#, r#"["a","b","a"]"#),
            json!({ "total": 2, "online": 0, "offline": 2, "needing": 2 })
        );
        // A problem id no listed device carries still counts, once per distinct id.
        assert_eq!(
            fleet_facts(r#"[{"online":true}]"#, r#"["ghost","ghost2","ghost"]"#),
            json!({ "total": 1, "online": 1, "offline": 0, "needing": 2 })
        );
        // The same device row listed twice counts twice; its problems still count once.
        assert_eq!(
            fleet_facts(r#"[{"online":true},{"online":true}]"#, r#"["a","a","a"]"#),
            json!({ "total": 2, "online": 2, "offline": 0, "needing": 1 })
        );
    }

    #[test]
    fn fleet_facts_reads_online_with_js_truthiness() {
        // Online is the field's JS truthiness, not a strict `true` comparison.
        let facts = fleet_facts(
            r#"[{"online":1},{"online":"yes"},{"online":0},{"online":""},{"online":null},{},{"online":{}}]"#,
            "[]",
        );
        assert_eq!(facts["total"], json!(7));
        assert_eq!(facts["online"], json!(3));
        assert_eq!(facts["offline"], json!(4));
        // Problem ids dedupe as `Set` members: the number 1 and the string "1" differ,
        // repeated nulls collapse.
        let facts = fleet_facts("[]", r#"[1,"1",1,null,null]"#);
        assert_eq!(facts["needing"], json!(3));
    }

    const SURFACE_TABS: &str =
        r#"["overview","terminal","screen","files","runs","tools","memory","machine"]"#;

    fn surface_parse(hash: &str, machine_selected: bool) -> Option<Value> {
        surface_parse_hash_json(hash, machine_selected, SURFACE_TABS)
            .map(|text| serde_json::from_str(&text).unwrap())
    }

    #[test]
    fn surface_hash_writes_destinations_tabs_tools_and_ranges() {
        let hash = |surface_json: &str, encoded: Option<&str>, range: Option<&str>| {
            surface_hash_json(
                surface_json,
                encoded.map(str::to_string),
                range.map(str::to_string),
            )
        };
        assert_eq!(hash(r#"{"page":"home"}"#, None, None), "#home");
        assert_eq!(hash(r#"{"page":"activity"}"#, None, None), "#activity");
        assert_eq!(
            hash(
                r#"{"page":"activity","range":{"from":1,"to":2}}"#,
                None,
                Some("from=1&to=2"),
            ),
            "#activity?from=1&to=2"
        );
        // Device has no bare form: the tab is always named, terminal first.
        assert_eq!(hash(r#"{"page":"device"}"#, None, None), "#device/terminal");
        assert_eq!(
            hash(r#"{"page":"device","tab":"machine"}"#, None, None),
            "#device/machine"
        );
        assert_eq!(
            hash(r#"{"page":"device","tab":"tools","tool":"files.read"}"#, Some("files.read"), None),
            "#device/tools/files.read"
        );
        assert_eq!(
            hash(r#"{"page":"device","tab":"screen","view":"browser"}"#, None, None),
            "#device/screen/browser"
        );
        // A one-shot request is not an address: the writer spells the destination only.
        assert_eq!(
            hash(
                r#"{"page":"device","tab":"terminal","newSession":{"kind":"local"}}"#,
                None,
                None,
            ),
            "#device/terminal"
        );
        assert_eq!(
            hash(
                r#"{"page":"device","tab":"screen","view":"browser","openBrowser":{"url":"https://example.test"}}"#,
                None,
                None,
            ),
            "#device/screen/browser"
        );
    }

    #[test]
    fn surface_parse_reads_destinations_tabs_and_legacy_aliases() {
        for (hash, expected) in [
            ("#home", json!({ "page": "home" })),
            ("#machines", json!({ "page": "machines" })),
            ("#access", json!({ "page": "access" })),
            ("#activity", json!({ "page": "activity" })),
            ("#device", json!({ "page": "device" })),
            ("#device/overview", json!({ "page": "device", "tab": "overview" })),
            ("#device/memory", json!({ "page": "device", "tab": "memory" })),
            ("#devices", json!({ "page": "home" })),
            ("#terminal", json!({ "page": "device", "tab": "terminal" })),
            ("#screen", json!({ "page": "device", "tab": "screen" })),
            (
                "#browser",
                json!({ "page": "device", "tab": "screen", "view": "browser" }),
            ),
            ("#files", json!({ "page": "device", "tab": "files" })),
            ("#runs", json!({ "page": "device", "tab": "runs" })),
            ("#system", json!({ "page": "device", "tab": "machine" })),
            ("#audit", json!({ "page": "activity" })),
        ] {
            assert_eq!(surface_parse(hash, false), Some(expected), "{hash}");
        }
        for hash in [
            "",
            "#",
            "#run",
            "#run/a/b",
            "#Files",
            "#memory",
            "#files/",
            "#files?x",
            "#device/",
            "#device/camera",
            "#activity?from=1&to=2",
            "#device/tools/a\nb",
            "#device123",
        ] {
            assert_eq!(surface_parse(hash, true), None, "{hash:?}");
        }
    }

    #[test]
    fn surface_parse_reads_tools_and_the_retired_destinations() {
        assert_eq!(
            surface_parse("#device/tools/hello%20greet", false),
            Some(json!({ "page": "device", "tab": "tools", "tool": "hello greet" }))
        );
        assert_eq!(
            surface_parse("#capabilities/files.read", true),
            Some(json!({ "page": "device", "tab": "tools", "tool": "files.read" }))
        );
        assert_eq!(
            surface_parse("#capabilities/%E2%9C%93", true),
            Some(json!({ "page": "device", "tab": "tools", "tool": "✓" }))
        );
        // Without a machine the retired destinations land on Home, decode never attempted.
        assert_eq!(
            surface_parse("#capabilities/%E0%A4%A", false),
            Some(json!({ "page": "home" }))
        );
        assert_eq!(surface_parse("#plugins", true), Some(json!({ "page": "device", "tab": "tools" })));
        assert_eq!(surface_parse("#plugins", false), Some(json!({ "page": "home" })));
        for hash in [
            "#device/tools/%E0%A4%A",
            "#device/tools/%ZZ",
            "#device/tools/",
            "#capabilities/",
            "#capabilities/%C0%80",
            "#plugins/extra",
        ] {
            assert_eq!(surface_parse(hash, true), None, "{hash}");
        }
    }

    #[test]
    fn surface_parse_reads_the_tray_one_shot_links() {
        for kind in ["local", "ssh", "serial"] {
            assert_eq!(
                surface_parse(&format!("#device/terminal/new={kind}"), false),
                Some(json!({ "page": "device", "tab": "terminal", "newSession": { "kind": kind } }))
            );
        }
        assert_eq!(
            surface_parse("#device/browser/open=https%3A%2F%2Fexample.test%2Fa%3Fb%3D1%26c%3D2", false),
            Some(json!({
                "page": "device", "tab": "screen", "view": "browser",
                "openBrowser": { "url": "https://example.test/a?b=1&c=2" }
            }))
        );
        assert_eq!(
            surface_parse("#device/browser/open=about%3Ablank", false).map(|s| s["openBrowser"]["url"].clone()),
            Some(json!("about:blank"))
        );
        assert_eq!(
            surface_parse("#device/browser/open=HTTPS%3A%2F%2FEXAMPLE.TEST", false).map(|s| s["openBrowser"]["url"].clone()),
            Some(json!("HTTPS://EXAMPLE.TEST"))
        );
        for hash in [
            "#device/terminal/new=pty",
            "#device/terminal/new=",
            "#device/terminal/new=local/extra",
            "#device/browser/open=javascript%3Aalert(1)",
            "#device/browser/open=file%3A%2F%2Fx",
            "#device/browser/open=%E0%A4%A",
            "#device/browser/open=https%253A%252F%252Fexample.test",
            "#device/browser/open=",
        ] {
            assert_eq!(surface_parse(hash, false), None, "{hash}");
        }
        assert_eq!(surface_decode_uri_component("%"), None);
        assert_eq!(surface_decode_uri_component("%2"), None);
        assert_eq!(surface_decode_uri_component("%u0041"), None);
        assert_eq!(surface_decode_uri_component("plain"), Some("plain".to_string()));
    }

    fn ops_merged(events_json: &str) -> Value {
        serde_json::from_str(&ops_merge_events_json(events_json)).unwrap()
    }

    fn ops_ids(merged: &Value) -> Vec<String> {
        merged
            .as_array()
            .unwrap()
            .iter()
            .map(|event| event["id"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn ops_merge_dedups_by_id_with_the_late_half_winning() {
        // A late end replaces its earlier half, in either arrival order.
        let begin = r#"{"id":"e1","seq":1,"lifecycle":"recorded","at_ms":10,"status":"running"}"#;
        let end = r#"{"id":"e1","seq":2,"end_seq":2,"lifecycle":"recorded","at_ms":10,"status":"ok"}"#;
        for events in [format!("[{end},{begin}]"), format!("[{begin},{end}]")] {
            let merged = ops_merged(&events);
            assert_eq!(merged.as_array().unwrap().len(), 1, "{events}");
            assert_eq!(merged[0]["status"], json!("ok"), "{events}");
        }
        // A half whose end-or-seq key falls short of the cached copy's does not replace it.
        let stale_end = r#"{"id":"e1","seq":9,"end_seq":0,"lifecycle":"recorded","at_ms":10,"status":"stale"}"#;
        let merged = ops_merged(&format!("[{begin},{stale_end}]"));
        assert_eq!(merged[0]["status"], json!("running"));
        // Equal keys replace — the later arrival is the later half.
        let same_key = r#"{"id":"e1","seq":1,"lifecycle":"recorded","at_ms":10,"status":"later"}"#;
        let merged = ops_merged(&format!("[{begin},{same_key}]"));
        assert_eq!(merged[0]["status"], json!("later"));
        assert_eq!(ops_merge_events_json("[]"), "[]");
        assert_eq!(ops_merge_events_json("null"), "[]");
    }

    #[test]
    fn ops_merge_orders_by_rank_then_seq_then_moment() {
        // Rank first, by source_rank or lifecycle: never raw timestamp across sources.
        let events = r#"[
            {"id":"a","seq":9,"source_rank":1,"lifecycle":"reported","at_ms":0},
            {"id":"b","seq":3,"source_rank":0,"lifecycle":"reported","at_ms":99999},
            {"id":"c","seq":1,"lifecycle":"relayed","at_ms":5},
            {"id":"d","seq":1,"lifecycle":"recorded","at_ms":7},
            {"id":"e","seq":1,"lifecycle":"mystery","at_ms":1}
        ]"#;
        assert_eq!(ops_ids(&ops_merged(events)), ["d", "b", "c", "a", "e"]);
        // Seq breaks ties inside one rank, the moment inside equal seq; full ties keep the
        // arrival order here — the seam's localeCompare pass is the final word (oracle-pinned).
        let tied = r#"[
            {"id":"z","seq":2,"lifecycle":"recorded","at_ms":5},
            {"id":"y","seq":2,"lifecycle":"recorded","at_ms":5},
            {"id":"x","seq":1,"lifecycle":"recorded","at_ms":9}
        ]"#;
        assert_eq!(ops_ids(&ops_merged(tied)), ["x", "z", "y"]);
        // A null source_rank falls back to the lifecycle rank.
        let null_rank = r#"[
            {"id":"p","seq":1,"source_rank":null,"lifecycle":"reported","at_ms":0},
            {"id":"q","seq":1,"lifecycle":"recorded","at_ms":0}
        ]"#;
        assert_eq!(ops_ids(&ops_merged(null_rank)), ["q", "p"]);
    }

    #[test]
    fn ops_group_lays_out_session_txn_call_step_rows() {
        let merged = r#"[
            {"id":"a","session":"s1","txn":"t1","call":"c1","ui_card":"terminal"},
            {"id":"b","session":"s1","txn":"t1","call":"c2","ui_card":"file_op"},
            {"id":"c","ui_card":"terminal"},
            {"id":"d","session":"s1","ui_card":"terminal"}
        ]"#;
        let rows: Value = serde_json::from_str(&ops_group_events_json(merged)).unwrap();
        let kinds: Vec<&str> = rows
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["kind"].as_str().unwrap())
            .collect();
        assert_eq!(
            kinds,
            ["session", "txn", "call", "step", "call", "step", "txn", "call", "step", "session", "txn", "call", "step"]
        );
        assert_eq!(rows[0]["label"], json!("Session s1"));
        assert_eq!(rows[0]["detail"], json!("s1"));
        assert_eq!(rows[6]["label"], json!("No transaction"));
        assert!(rows[6].get("detail").is_none());
        assert_eq!(rows[7]["label"], json!("No call"));
        // The sessionless event folds into the one collapsed Unassigned group, named as such.
        let unassigned: Vec<&Value> = rows
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["label"] == json!("Unassigned"))
            .collect();
        assert_eq!(unassigned.len(), 1);
        assert!(unassigned[0].get("detail").is_none());
        // Step rows carry their event and the wire id key.
        assert_eq!(rows[3]["key"], json!("e:a"));
        assert_eq!(rows[3]["event"]["id"], json!("a"));
        assert_eq!(ops_group_events_json("[]"), "[]");
    }

    #[test]
    fn ops_group_labels_use_the_eight_unit_short_form() {
        let session = "session-0123456789abcdef0123456789abcdef";
        let merged = format!(
            r#"[{{"id":"a","session":"{session}","txn":"txn-0123456789abcdef0123456789abcdef","call":"call-0123456789abcdef0123456789abcdef","ui_card":"terminal"}}]"#
        );
        let rows: Value = serde_json::from_str(&ops_group_events_json(&merged)).unwrap();
        assert_eq!(rows[0]["label"], json!("Session session-…"));
        assert_eq!(rows[0]["detail"], json!(session));
        assert_eq!(rows[1]["label"], json!("Transaction txn-0123…"));
        assert_eq!(rows[2]["label"], json!("Call call-012…"));
        assert_eq!(ops_short_id("0123456789ab"), "0123456789ab");
        assert_eq!(ops_short_id("0123456789abc"), "01234567…");
    }

    #[test]
    fn ops_empty_key_selects_exactly_one_closed_key() {
        let key = |input: &str| ops_empty_key_json(input);
        let base = r#"{"readable":true,"sessions":1,"calls":1,"reportedOnly":false,"capReached":false,"filterActive":false,"managedChrome":true}"#;
        assert_eq!(key(base), None);
        assert_eq!(
            key(r#"{"readable":false,"sessions":0,"calls":0,"reportedOnly":true,"capReached":true,"filterActive":true,"managedChrome":false}"#),
            Some("E3".to_string())
        );
        assert_eq!(
            key(r#"{"readable":true,"sessions":0,"calls":1,"reportedOnly":false,"capReached":false,"filterActive":false,"managedChrome":true}"#),
            Some("E7".to_string())
        );
        assert_eq!(
            key(r#"{"readable":true,"sessions":1,"calls":0,"reportedOnly":false,"capReached":false,"filterActive":true,"managedChrome":true}"#),
            Some("E5".to_string())
        );
        assert_eq!(
            key(r#"{"readable":true,"sessions":1,"calls":0,"reportedOnly":true,"capReached":false,"filterActive":false,"managedChrome":true}"#),
            Some("E2".to_string())
        );
        assert_eq!(
            key(r#"{"readable":true,"sessions":1,"calls":0,"reportedOnly":false,"capReached":false,"filterActive":false,"managedChrome":true}"#),
            Some("E1".to_string())
        );
        assert_eq!(
            key(r#"{"readable":true,"sessions":1,"calls":1,"reportedOnly":false,"capReached":true,"filterActive":false,"managedChrome":false}"#),
            Some("E6".to_string())
        );
        assert_eq!(
            key(r#"{"readable":true,"sessions":1,"calls":1,"reportedOnly":false,"capReached":true,"filterActive":false,"managedChrome":true}"#),
            Some("E4".to_string())
        );
    }

    #[test]
    fn ops_row_height_estimates_step_and_header_rows() {
        assert_eq!(ops_row_height_json(r#"{"kind":"step","level":3}"#), 96.0);
        assert_eq!(ops_row_height_json(r#"{"kind":"session","level":0}"#), 30.0);
        assert_eq!(ops_row_height_json(r#"{"kind":"call","level":2}"#), 24.0);
        assert_eq!(ops_row_height_json(r#"{"kind":"txn","level":1}"#), 24.0);
    }

    fn ops_window(rows_json: &str, scroll_top: f64, viewport: f64, row_height: f64, overscan: f64) -> Value {
        serde_json::from_str(&ops_virtual_window_json(rows_json, scroll_top, viewport, row_height, overscan)).unwrap()
    }

    fn ops_window_len(window: &Value) -> usize {
        let start = window["start"].as_f64().unwrap();
        let end = window["end"].as_f64().unwrap();
        if end <= start {
            0
        } else {
            (end.min(window["total"].as_f64().unwrap()) - start) as usize
        }
    }

    #[test]
    fn ops_virtual_window_mounts_only_the_visible_rows_plus_overscan() {
        let rows: Vec<String> = (0..100).map(|i| format!(r#"{{"key":"r{i}","level":2,"kind":"call"}}"#)).collect();
        let rows_json = format!("[{}]", rows.join(","));
        let window = ops_window(&rows_json, 280.0, 112.0, 28.0, 2.0);
        assert_eq!(window["start"], json!(8.0));
        assert_eq!(window["end"], json!(16.0));
        assert_eq!(window["total"], json!(100));
        assert_eq!(ops_window_len(&window), 8);
        // At the very top and with a negative scroll the window starts at the first row, and
        // a viewport of zero still mounts the overscan pair around it.
        for scroll in [0.0, -50.0] {
            let window = ops_window(&rows_json, scroll, 0.0, 28.0, 6.0);
            assert_eq!(window["start"], json!(0.0), "scroll {scroll}");
            assert_eq!(window["end"], json!(12.0), "scroll {scroll}");
        }
        // Scrolled past the end everything is clamped to the last rows, then to none past it.
        let past = ops_window(&rows_json, 1_000_000.0, 112.0, 28.0, 2.0);
        assert_eq!(past["start"], json!(35712.0));
        assert_eq!(past["end"], json!(100.0));
        assert_eq!(ops_window_len(&past), 0);
        // A non-positive row height falls back to 28 px, as it did.
        let fallback = ops_window(&rows_json, 280.0, 112.0, 0.0, 2.0);
        assert_eq!(fallback["start"], json!(8.0));
        // An empty fleet windows to an empty slice at 0..0.
        let empty = ops_window("[]", 100.0, 100.0, 28.0, 6.0);
        assert_eq!(empty["total"], json!(0));
        assert_eq!(empty["start"], json!(0.0));
        assert_eq!(ops_window_len(&empty), 0);
    }

    #[test]
    fn ops_virtual_window_heights_accumulate_offsets_and_spacers() {
        // Eight measured rows of 28 px, one expanded to 220: the window shifts above it.
        let rows: Vec<String> = (0..8)
            .map(|i| format!(r#"{{"key":"r{i}","level":2,"kind":"call"}}"#))
            .collect();
        let rows_json = format!("[{}]", rows.join(","));
        let flat = format!(
            "{{{}}}",
            (0..8).map(|i| format!(r#""r{i}":28"#)).collect::<Vec<_>>().join(",")
        );
        let expanded = flat.replace("\"r0\":28", "\"r0\":220");
        let uniform: Value = serde_json::from_str(&ops_virtual_window_heights_json(&rows_json, 200.0, 80.0, &flat, 40.0)).unwrap();
        let measured: Value = serde_json::from_str(&ops_virtual_window_heights_json(&rows_json, 200.0, 80.0, &expanded, 40.0)).unwrap();
        assert_eq!(uniform["topPx"], json!(140.0));
        assert_eq!(measured["topPx"], json!(0.0));
        assert_eq!(measured["start"], json!(0));
        assert!(measured["end"].as_f64().unwrap() > 0.0);
        // Spacer conservation: top + window + bottom is the fleet's total height.
        let window_height: f64 = (measured["start"].as_u64().unwrap()..measured["end"].as_u64().unwrap())
            .map(|index| if index == 0 { 220.0 } else { 28.0 })
            .sum();
        assert_eq!(
            measured["topPx"].as_f64().unwrap() + window_height + measured["bottomPx"].as_f64().unwrap(),
            220.0 + 7.0 * 28.0
        );
        // A row with no measurement, a zero, a negative or NaN takes its estimate (24 here).
        let estimated: Value = serde_json::from_str(&ops_virtual_window_heights_json(
            r#"[{"key":"a","level":2,"kind":"call"},{"key":"b","level":2,"kind":"call"},{"key":"c","level":3,"kind":"step"}]"#,
            0.0,
            10_000.0,
            r#"{"a":0,"b":-5,"c":null}"#,
            0.0,
        ))
        .unwrap();
        assert_eq!(estimated["bottomPx"], json!(0.0));
        assert_eq!(estimated["end"], json!(3));
        // Past the end: every row above the window, no spacer below it.
        let past: Value = serde_json::from_str(&ops_virtual_window_heights_json(&rows_json, 100_000.0, 80.0, &flat, 40.0)).unwrap();
        assert_eq!(past["start"], json!(8));
        assert_eq!(past["end"], json!(8));
        assert_eq!(past["topPx"], json!(224.0));
        assert_eq!(past["bottomPx"], json!(0.0));
        // Empty fleet: total height zero, spacers zero, nothing mounted.
        let empty: Value = serde_json::from_str(&ops_virtual_window_heights_json("[]", 100.0, 100.0, "{}", 240.0)).unwrap();
        assert_eq!(empty["topPx"], json!(0.0));
        assert_eq!(empty["bottomPx"], json!(0.0));
        assert_eq!(empty["start"], json!(0));
    }

    fn run_parse(hash: &str) -> Option<Value> {
        run_parse_link_json(hash).map(|text| serde_json::from_str(&text).unwrap())
    }

    #[test]
    fn run_link_writes_and_reads_one_device_and_one_run() {
        assert_eq!(
            run_link_hash_json("dev/ice", "run 1", Some("dev%2Fice".to_string()), Some("run%201".to_string())),
            "#run/dev%2Fice/run%201"
        );
        // Fallbacks spell the raw ids when the seam supplied no encoding.
        assert_eq!(run_link_hash_json("d1", "r1", None, None), "#run/d1/r1");
        assert_eq!(
            run_parse("#run/dev%2Fice/run%201"),
            Some(json!({ "deviceId": "dev/ice", "runId": "run 1" }))
        );
        assert_eq!(
            run_parse("#run/%E2%9C%93/%E2%9C%93"),
            Some(json!({ "deviceId": "✓", "runId": "✓" }))
        );
        for hash in [
            "",
            "#run",
            "#run/",
            "#run/d1",
            "#run/d1/",
            "#run//r1",
            "#run/d1/r1/extra",
            "#run/%E0%A4%A/r1",
            "#run/d1/%ZZ",
            "#run/d1/%C0%80",
            "#other/d1/r1",
        ] {
            assert_eq!(run_parse(hash), None, "{hash}");
        }
    }

    #[test]
    fn tools_read_state_never_draws_a_zero_from_an_unanswered_read() {
        // A list in hand is ready even while a refresh is in flight.
        assert_eq!(tools_read_state_json(2, true, true), "ready");
        assert_eq!(tools_read_state_json(2, false, false), "ready");
        // Empty and still loading: reading. Empty with an error: failed.
        assert_eq!(tools_read_state_json(0, true, true), "reading");
        assert_eq!(tools_read_state_json(0, false, false), "failed");
        // Empty and answered with no tools: ready — that zero is the catalogue's own truth.
        assert_eq!(tools_read_state_json(0, false, true), "ready");
    }

    #[test]
    fn token_label_and_fact_name_the_token_or_its_audience() {
        let names = r#"{"tok-1":"operator laptop","tok-empty":"","tok-null":null}"#;
        // A known non-empty name wins; empty, null and absent fall back to the short form.
        assert_eq!(token_label_json("tok-1", names, "tok-1short"), "operator laptop");
        assert_eq!(token_label_json("tok-empty", names, "tok-emptyshort"), "tok-emptyshort");
        assert_eq!(token_label_json("tok-null", names, "tok-nullshort"), "tok-nullshort");
        assert_eq!(token_label_json("revoked", names, "revokedshort"), "revokedshort");
        assert_eq!(token_label_json("tok-1", "null", "tok-1short"), "tok-1short");
        // A token-bearing line names its token either way.
        assert_eq!(
            token_fact_json(r#"{"token_id":"tok-1","caller":"client"}"#, names, "tok-1short"),
            "operator laptop"
        );
        assert_eq!(
            token_fact_json(r#"{"token_id":"revoked","caller":"console"}"#, names, "revokedshort"),
            "revokedshort"
        );
        // No token: the audience the caller field keeps apart, or a dash rather than a guess.
        assert_eq!(
            token_fact_json(r#"{"token_id":null,"caller":"console"}"#, names, ""),
            "operator session"
        );
        assert_eq!(
            token_fact_json(r#"{"token_id":"","caller":"client"}"#, names, ""),
            "signed grant"
        );
        assert_eq!(token_fact_json(r#"{"caller":"operator"}"#, names, ""), "—");
        assert_eq!(token_fact_json(r#"{}"#, names, ""), "—");
        assert_eq!(token_fact_json("null", names, ""), "—");
    }

    #[test]
    fn terminal_tab_label_prefers_the_name_then_kind_and_age() {
        // The operator's name wins exactly, empty string included.
        assert_eq!(
            terminal_tab_label_json(r#"{"title":"prod db","kind":"pty"}"#, Some("1d".to_string())),
            "prod db"
        );
        assert_eq!(
            terminal_tab_label_json(r#"{"title":"","kind":"pty"}"#, Some("1d".to_string())),
            ""
        );
        // No name: kind and the seam-spelled age; no start spelled: kind only.
        assert_eq!(
            terminal_tab_label_json(r#"{"title":null,"kind":"pty"}"#, Some("12m".to_string())),
            "pty · 12m"
        );
        assert_eq!(
            terminal_tab_label_json(r#"{"title":null,"kind":"pty"}"#, None),
            "pty"
        );
    }

    #[test]
    fn terminal_title_from_input_trims_collapses_and_caps() {
        assert_eq!(
            terminal_title_from_input_json("  prod   db  "),
            Some("prod db".to_string())
        );
        assert_eq!(terminal_title_from_input_json("   "), None);
        assert_eq!(terminal_title_from_input_json(""), None);
        // Tabs, newlines and Unicode spaces collapse; U+FEFF is JS whitespace too.
        assert_eq!(
            terminal_title_from_input_json("\t a\u{00a0}\u{3000}b\nc\u{feff}d "),
            Some("a b c d".to_string())
        );
        // U+0085 is not JS whitespace and survives inside a word.
        assert_eq!(
            terminal_title_from_input_json("a\u{0085}b"),
            Some("a\u{0085}b".to_string())
        );
        // The cap counts code points, never cutting an emoji in half.
        assert_eq!(
            terminal_title_from_input_json(&"x".repeat(70)),
            Some("x".repeat(60))
        );
        assert_eq!(
            terminal_title_from_input_json(&"😀".repeat(70)),
            Some("😀".repeat(60))
        );
        assert_eq!(
            terminal_title_from_input_json(&format!("{} tail", "y".repeat(59))),
            Some(format!("{} ", "y".repeat(59)))
        );
    }

    #[test]
    fn terminal_rename_decision_flags_only_the_named_tabs() {
        let tabs = r#"[{"key":"a"},{"key":"b"},{"key":"a"}]"#;
        assert_eq!(terminal_rename_decision_json(tabs, "a"), "[true,false,true]");
        assert_eq!(terminal_rename_decision_json(tabs, "b"), "[false,true,false]");
        assert_eq!(terminal_rename_decision_json(tabs, "missing"), "[false,false,false]");
        assert_eq!(terminal_rename_decision_json("[]", "a"), "[]");
        assert_eq!(terminal_rename_decision_json("null", "a"), "[]");
    }

    fn typed(input: &str) -> Option<String> {
        terminal_typed_text_json(input)
    }

    #[test]
    fn typed_text_keeps_keystrokes_and_drops_sequences_whole() {
        let esc = "\u{1b}";
        // Keystrokes survive, a lone space included; accents, CJK and emoji pass through.
        assert_eq!(typed("ls -la"), Some("ls -la".to_string()));
        assert_eq!(typed(" "), Some(" ".to_string()));
        assert_eq!(typed("héllo"), Some("héllo".to_string()));
        assert_eq!(typed("日本語"), Some("日本語".to_string()));
        assert_eq!(typed("hi 😀"), Some("hi 😀".to_string()));
        // Only escape sequences are removed: a trailing Enter stays in the text.
        assert_eq!(typed("echo audit37\r"), Some("echo audit37\r".to_string()));
        // No keystroke: empty, bare controls, a lone escape, a C1 introducer.
        for input in ["", "\r", "\n", "\t", "\u{7f}", "\u{7}", esc, "\u{9b}", "\u{85}", "\r\t\u{7f}\u{7}"] {
            assert_eq!(typed(input), None, "{input:?}");
        }
        // Whole sequences go, final printable byte and all.
        for input in [
            &format!("{esc}[I")[..],
            &format!("{esc}[O")[..],
            &format!("{esc}[A")[..],
            &format!("{esc}[1;5C")[..],
            &format!("{esc}OA")[..],
            &format!("{esc}[200~")[..],
            &format!("{esc}[?25l")[..],
            &format!("{esc}]0;my title\u{7}")[..],
            &format!("{esc}]0;my title{esc}\\")[..],
            &format!("{esc}P1;2|payload{esc}\\")[..],
            &format!("{esc}c")[..],
        ] {
            assert_eq!(typed(input), None, "{input:?}");
        }
        assert_eq!(typed(&format!("ab{esc}[Icd{esc}[O")), Some("abcd".to_string()));
        assert_eq!(
            typed(&format!("{esc}[200~hello world{esc}[201~")),
            Some("hello world".to_string())
        );
    }

    #[test]
    fn typed_text_falls_back_through_the_alternatives_like_the_regex() {
        let esc = "\u{1b}";
        // An incomplete CSI has no final byte, so the generic escape takes ESC and `[`
        // as its final byte and what follows survives as typed text.
        assert_eq!(typed(esc), None);
        assert_eq!(typed(&format!("{esc}[")), None);
        assert_eq!(typed(&format!("{esc}[!")), Some("!".to_string()));
        assert_eq!(typed(&format!("{esc}[1;")), Some("1;".to_string()));
        // With a final byte the CSI is whole and nothing survives.
        assert_eq!(typed(&format!("{esc}[!x")), None);
        // A space after ESC is an intermediate byte, not the space bar.
        assert_eq!(typed(&format!("{esc} ")), None);
        assert_eq!(typed(&format!("a{esc}b")), Some("a".to_string()));
        // An unterminated OSC runs to the end; a stray ESC inside it ends it there and
        // the next sequence is read on its own. BEL inside a DCS string is content.
        assert_eq!(typed(&format!("{esc}]0;title")), None);
        assert_eq!(typed(&format!("{esc}]ab{esc}[A")), None);
        assert_eq!(typed(&format!("{esc}Pa\u{7}b{esc}\\")), None);
        // An incomplete SS3 falls back to the generic escape over ESC and `O`.
        assert_eq!(typed(&format!("{esc}O")), None);
    }

    #[test]
    fn run_honesty_maps_each_state_to_its_fixed_caveat() {
        // Short mapping: accepted and unknown are unconfirmed, no_such_run points at the record.
        assert_eq!(run_limitation_json("accepted"), RUN_LIMIT_ACCEPTED);
        assert_eq!(run_limitation_json("unknown"), RUN_LIMIT_UNKNOWN);
        assert_eq!(run_limitation_json("no_such_run"), RUN_LIMIT_FINAL_RECORD);
        for state in ["running", "succeeded", "failed", "replayed", "", "bogus"] {
            assert_eq!(run_limitation_json(state), "", "{state}");
        }
        // Full detail: terminal results carry nothing.
        assert_eq!(run_limit_detail_json("succeeded"), "");
        assert_eq!(run_limit_detail_json("failed"), "");
        // The state's sentence leads; unknown alone adds the replay sentence.
        assert_eq!(
            run_limit_detail_json("accepted"),
            format!("{RUN_LIMIT_ACCEPTED} {RUN_LIMIT_DEDUPE} {RUN_LIMIT_EXIT} {RUN_LIMIT_WORKER}")
        );
        assert_eq!(
            run_limit_detail_json("unknown"),
            format!(
                "{RUN_LIMIT_UNKNOWN} {RUN_LIMIT_REPLAYED} {RUN_LIMIT_DEDUPE} {RUN_LIMIT_EXIT} {RUN_LIMIT_WORKER}"
            )
        );
        assert_eq!(
            run_limit_detail_json("no_such_run"),
            format!("{RUN_LIMIT_FINAL_RECORD} {RUN_LIMIT_DEDUPE} {RUN_LIMIT_EXIT} {RUN_LIMIT_WORKER}")
        );
        // Every other state gets the three variant sentences and no state sentence.
        let variants_only = format!("{RUN_LIMIT_DEDUPE} {RUN_LIMIT_EXIT} {RUN_LIMIT_WORKER}");
        for state in ["running", "replayed", "", "bogus"] {
            assert_eq!(run_limit_detail_json(state), variants_only, "{state}");
        }
        // The unknown detail forbids a blind retry exactly once, and no sentence claims exit 0.
        assert_eq!(run_limit_detail_json("unknown").matches("run it again").count(), 1);
        assert!(!run_limit_detail_json("unknown").contains("exit 0"));
    }

    #[test]
    fn ops_zone_names_utc_only_at_a_zero_offset() {
        assert_eq!(ops_zone_json(0.0), "UTC");
        assert_eq!(ops_zone_json(-0.0), "UTC");
        assert_eq!(ops_zone_json(60.0), "local");
        assert_eq!(ops_zone_json(-345.0), "local");
        assert_eq!(ops_zone_json(f64::NAN), "local");
    }

    #[test]
    fn ops_clock_pads_components_and_always_names_the_zone() {
        assert_eq!(ops_clock_json(0.0, 59.0, 19.0, 0.0), "00:59:19 UTC");
        assert_eq!(ops_clock_json(5.0, 4.0, 9.0, -60.0), "05:04:09 local");
        assert_eq!(ops_clock_json(23.0, 59.0, 59.0, 330.0), "23:59:59 local");
        // An invalid Date hands NaN components and a NaN offset, spelled as JS spelled them.
        assert_eq!(
            ops_clock_json(f64::NAN, f64::NAN, f64::NAN, f64::NAN),
            "NaN:NaN:NaN local"
        );
    }

    #[test]
    fn ops_lease_text_reads_whole_seconds_as_seconds() {
        assert_eq!(ops_lease_text_json(30_000.0), "30 s");
        assert_eq!(ops_lease_text_json(1_000.0), "1 s");
        assert_eq!(ops_lease_text_json(1_000_000.0), "1000 s");
        // Zero, negatives and non-multiples stay milliseconds, JS-spelled.
        assert_eq!(ops_lease_text_json(0.0), "0 ms");
        assert_eq!(ops_lease_text_json(-0.0), "0 ms");
        assert_eq!(ops_lease_text_json(-5_000.0), "-5000 ms");
        assert_eq!(ops_lease_text_json(1_500.0), "1500 ms");
        assert_eq!(ops_lease_text_json(1_500.5), "1500.5 ms");
        assert_eq!(ops_lease_text_json(f64::NAN), "NaN ms");
        assert_eq!(ops_lease_text_json(f64::INFINITY), "Infinity ms");
    }

    #[test]
    fn terminal_batcher_kick_never_starts_two_writes_at_once() {
        // The first chunk goes out at once; a second kick while it is on the wire only
        // notes that one more is owed, buffered or not.
        assert_eq!(terminal_batcher_kick_json(true, false), "start");
        assert_eq!(terminal_batcher_kick_json(true, true), "pending");
        assert_eq!(terminal_batcher_kick_json(false, true), "pending");
        // Nothing buffered and nothing in flight: nothing to do.
        assert_eq!(terminal_batcher_kick_json(false, false), "idle");
    }

    #[test]
    fn terminal_batcher_after_drain_kicks_only_when_more_is_owed() {
        assert_eq!(terminal_batcher_after_drain_json(true, false), true);
        assert_eq!(terminal_batcher_after_drain_json(false, true), true);
        assert_eq!(terminal_batcher_after_drain_json(true, true), true);
        assert_eq!(terminal_batcher_after_drain_json(false, false), false);
    }

    #[test]
    fn terminal_stream_path_encodes_segments_and_clamps_the_offset() {
        assert_eq!(
            terminal_stream_path_json("dev/ice", "ses/sion", Some("dev%2Fice".to_string()), Some("ses%2Fsion".to_string()), 4096.9),
            "/terminal/dev%2Fice/ses%2Fsion/stream?from=4096"
        );
        assert_eq!(
            terminal_stream_path_json("d1", "s1", None, None, -12.5),
            "/terminal/d1/s1/stream?from=0"
        );
        assert_eq!(
            terminal_stream_path_json("d1", "s1", None, None, 0.0),
            "/terminal/d1/s1/stream?from=0"
        );
        // JS spelled a NaN offset straight into the query; the floor/max chain keeps it NaN.
        assert_eq!(
            terminal_stream_path_json("d1", "s1", None, None, f64::NAN),
            "/terminal/d1/s1/stream?from=NaN"
        );
    }

    #[test]
    fn terminal_split_slices_never_halves_a_surrogate_pair() {
        let parse = |text: &str, size: f64| -> Vec<String> {
            serde_json::from_str(&terminal_split_slices_json(text, size)).unwrap()
        };
        assert_eq!(parse("", 4.0), Vec::<String>::new());
        assert_eq!(parse("hello world", 5.0), ["hello", " worl", "d"]);
        assert_eq!(parse("hello", 0.0), ["hello"]);
        assert_eq!(parse("hello", -3.0), ["hello"]);
        // A pair straddling the cut moves the boundary back: "ab😀cd" is 6 UTF-16 units.
        assert_eq!(parse("ab😀cd", 3.0), ["ab", "😀c", "d"]);
        assert_eq!(parse("ab😀cd", 4.0), ["ab😀", "cd"]);
        assert_eq!(parse("😀😀😀", 4.0), ["😀😀", "😀"]);
        // An exact fit ends cleanly with no trailing empty slice.
        assert_eq!(parse("abcd", 4.0), ["abcd"]);
        assert_eq!(parse("abcdefgh", 4.0), ["abcd", "efgh"]);
    }

    #[test]
    fn terminal_cursors_read_the_fixed_refusal_sentences() {
        assert_eq!(
            terminal_earliest_cursor_json(
                "terminal.read: the cursor 0 is older than the retained output, which starts at 4096"
            ),
            Some(4096.0)
        );
        assert_eq!(
            terminal_earliest_cursor_json(
                "the cursor 9007199254740991 is older than the retained output, which starts at 0008192"
            ),
            Some(8192.0)
        );
        for sentence in [
            "The machine is unreachable: Failed to fetch.",
            "the cursor is older than the retained output, which starts at 5",
            "the cursor 7 is older than the retained output, which starts at ",
            "past the session's end (4096)",
            "",
        ] {
            assert_eq!(terminal_earliest_cursor_json(sentence), None, "{sentence}");
        }
        // A failed first wording does not stop the search for a later, whole one.
        assert_eq!(
            terminal_earliest_cursor_json(
                "the cursor x is older than the retained output, which starts at 5; the cursor 1 is older than the retained output, which starts at 77"
            ),
            Some(77.0)
        );
        assert_eq!(
            terminal_end_cursor_json("terminal.read: the cursor 9007199254740991 is past the session's end (4096)"),
            Some(4096.0)
        );
        for sentence in [
            "past the session's end (4096",
            "past the session's end ()",
            "past the session's end (many)",
            "the cursor 0 is older than the retained output, which starts at 4096",
            "",
        ] {
            assert_eq!(terminal_end_cursor_json(sentence), None, "{sentence}");
        }
    }

    #[test]
    fn terminal_transcript_file_assembles_the_fixed_header() {
        assert_eq!(
            terminal_transcript_file_json("hello\nworld", "s-1", "2026-12-07T00:59:19.000Z", 0.0, 11.0, 0.0, 1.0),
            "Summrise terminal transcript\nsession: s-1\nexported: 2026-12-07T00:59:19.000Z\nrange: bytes 0..11 of this session's output\nretained: the machine keeps the newest 1 MiB of a session's output\ndropped: none — the whole session is retained\n---\nhello\nworld"
        );
        assert_eq!(
            terminal_transcript_file_json("", "s-2", "2026-12-07T01:00:00.000Z", 4096.0, 8192.0, 4096.0, 1.0),
            "Summrise terminal transcript\nsession: s-2\nexported: 2026-12-07T01:00:00.000Z\nrange: bytes 4096..8192 of this session's output\nretained: the machine keeps the newest 1 MiB of a session's output\ndropped: 4096 bytes — older output is no longer retained and cannot be recovered\n---\n"
        );
    }
}
