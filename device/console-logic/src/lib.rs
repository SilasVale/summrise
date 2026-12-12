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
fn js_truthy(value: &Value) -> bool {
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
    if js_truthy(json_field(answer, "unknown")) || !js_truthy(json_field(answer, "journal")) {
        return "unknown";
    }
    if array_includes(answer.get("joined"), trace) {
        return "one";
    }
    if array_includes(answer.get("missing"), trace) {
        return if js_truthy(json_field(answer, "bounded")) {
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
}
