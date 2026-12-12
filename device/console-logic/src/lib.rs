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

// ── Update story (updateStory.ts) ───────────────────────────────────────────────────────────

/// `namedChannel`: a string that is more than whitespace, trimmed; anything else is no channel.
fn named_channel(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(text)) if !js_trim(text).is_empty() => Some(js_trim(text).to_string()),
        _ => None,
    }
}

/// The newest entry of the host frame's boot journal (`host.restarts[0]`), when there is one.
fn newest_restart(device: &Value) -> Option<&Value> {
    device.get("host")?.get("restarts")?.as_array()?.first()
}

/// `startMoment`: a finite, positive number; anything else is no moment.
fn start_moment(value: Option<&Value>) -> Option<f64> {
    value
        .and_then(Value::as_f64)
        .filter(|at| at.is_finite() && *at > 0.0)
}

/// The channel the running process started from: the journal's own entry first, the launcher's
/// current generation as the fallback (`updateChannel`).
fn update_channel(device: &Value) -> Value {
    let journal = newest_restart(device).and_then(|restart| named_channel(restart.get("channel")));
    let launcher = device
        .get("host")
        .and_then(|host| host.get("update"))
        .and_then(|update| update.get("current"))
        .and_then(|current| named_channel(current.get("channel")));
    journal.or(launcher).map_or(Value::Null, Value::String)
}

/// The moment the running process started (`processStartMs`).
fn process_start_ms(device: &Value) -> Option<f64> {
    start_moment(newest_restart(device).and_then(|restart| restart.get("at_ms")))
}

/// `insideStart`: both moments must exist and the answer must not predate the start.
fn inside_start(at_ms: Option<f64>, started_at: Option<f64>) -> bool {
    match (at_ms, started_at) {
        (Some(at), Some(start)) => at >= start,
        _ => false,
    }
}

/// `^updated to\s+(\S+)`: the version an applied sentence names, JS regex whitespace included.
fn updated_to_version(detail: &str) -> Option<&str> {
    let rest = detail.strip_prefix("updated to")?;
    let trimmed = rest.trim_start_matches(is_js_whitespace);
    if trimmed.len() == rest.len() {
        return None;
    }
    let end = trimmed.find(is_js_whitespace).unwrap_or(trimmed.len());
    (end > 0).then(|| &trimmed[..end])
}

/// The updater's last answer as the line's clause, or `None` when it belongs to another start.
fn update_clause(
    last: Option<&Value>,
    rolled_back_to: Option<&str>,
    context: &Value,
    now_ms: f64,
) -> Option<String> {
    let last = last?;
    let started_at = start_moment(context.get("startedAtMs"));
    let at_ms = last.get("at_ms").and_then(Value::as_f64);
    if !inside_start(at_ms, started_at) {
        return None;
    }
    let to = js_truthy(last.get("to")).then(|| js_value_string(last.get("to")));
    match str_field(last, "outcome") {
        Some("refused") => Some(match to {
            Some(to) => format!("update to {to} refused"),
            None => "update refused".to_string(),
        }),
        Some("applied") => {
            let at = at_ms?;
            // An apply that is the start is said once: the start alone is the fact.
            if Some(at) == started_at {
                return None;
            }
            Some(format!("updated {}", seen_ago_value(at, now_ms)))
        }
        Some("rolled_back") => match (to, rolled_back_to) {
            (Some(to), Some(back)) => Some(format!("update to {to} rolled back to {back}")),
            (Some(to), None) => Some(format!("update to {to} rolled back")),
            (None, Some(back)) => Some(format!("rolled back to {back}")),
            (None, None) => Some("rolled back".to_string()),
        },
        _ => None,
    }
}

/// The start line and the moment behind its title (`startedStory`). The local clock is the
/// shell's: `now_ms` is `context.nowMs ?? Date.now()` resolved before the call.
fn update_story_started(update: &Value, context: &Value, now_ms: f64) -> Value {
    let Some(Value::String(raw_detail)) = update
        .get("verdict")
        .and_then(|verdict| verdict.get("detail"))
    else {
        return Value::Null;
    };
    let detail = js_trim(raw_detail);
    if detail.is_empty() {
        return Value::Null;
    }
    let last = update.get("last_update").filter(|item| !item.is_null());
    let shown_version = context.get("shownVersion").and_then(Value::as_str);
    if !detail.starts_with("started ") {
        if let Some(updated_to) = updated_to_version(detail) {
            if Some(updated_to) == shown_version {
                if js_truthy(context.get("updateShown")) {
                    return Value::Null;
                }
                return match last {
                    Some(last)
                        if inside_start(
                            last.get("at_ms").and_then(Value::as_f64),
                            start_moment(context.get("startedAtMs")),
                        ) =>
                    {
                        let at = last
                            .get("at_ms")
                            .and_then(Value::as_f64)
                            .unwrap_or(f64::NAN);
                        json!({
                            "text": format!("updated {}", seen_ago_value(at, now_ms)),
                            "startedAtMs": Value::Null,
                        })
                    }
                    _ => Value::Null,
                };
            }
        }
        return json!({ "text": detail, "startedAtMs": Value::Null });
    }

    let start_version = js_trim(&detail["started ".len()..]);
    let started_at = start_moment(context.get("startedAtMs"));
    let clause = if js_truthy(context.get("updateShown")) {
        None
    } else {
        let rolled_back_to = update
            .get("rolled_back_to")
            .filter(|item| js_truthy(Some(item)))
            .map(|item| js_value_string(Some(item)));
        update_clause(last, rolled_back_to.as_deref(), context, now_ms)
    };
    let repeats_surface = start_version.is_empty() || Some(start_version) == shown_version;
    let base = if let Some(started) = started_at {
        let age = seen_ago_value(started, now_ms);
        Some(if repeats_surface {
            // `versionElsewhere === true` is strict: only the boolean is the surface's own version.
            if matches!(context.get("versionElsewhere"), Some(Value::Bool(true))) {
                age
            } else {
                format!("started {age}")
            }
        } else {
            format!("started {start_version} · {age}")
        })
    } else if !start_version.is_empty() && Some(start_version) != shown_version {
        // No journal: never borrow another moment for this start; a differing version still speaks.
        Some(detail.to_string())
    } else {
        None
    };
    let text = match base {
        Some(base) => match clause {
            Some(clause) => Some(format!("{base} ({clause})")),
            None => Some(base),
        },
        None => clause,
    };
    match text {
        Some(text) => json!({
            "text": text,
            "startedAtMs": started_at.map_or(Value::Null, num_value),
        }),
        None => Value::Null,
    }
}

/// The start line (`startedStory`): `"null"`, or `{"text", "startedAtMs"}` where the moment is
/// what the shell turns into the title with `exactMoment`.
#[wasm_bindgen]
pub fn update_story_started_json(update_json: &str, context_json: &str, now_ms: f64) -> String {
    to_json_string(&update_story_started(
        &parse_json_or_null(update_json),
        &parse_json_or_null(context_json),
        now_ms,
    ))
}

/// The channel the running process started from (`updateChannel`), from the device JSON.
#[wasm_bindgen]
pub fn update_story_channel_json(device_json: &str) -> String {
    to_json_string(&update_channel(&parse_json_or_null(device_json)))
}

/// The moment the running process started (`processStartMs`), from the device JSON.
#[wasm_bindgen]
pub fn update_story_process_start_ms_json(device_json: &str) -> String {
    to_json_string(
        &process_start_ms(&parse_json_or_null(device_json)).map_or(Value::Null, num_value),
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

    fn update_value(text: &str) -> Value {
        serde_json::from_str(text).expect("test update is JSON")
    }

    fn start_story(update: &str, context: &str) -> Value {
        update_story_started(&update_value(update), &update_value(context), 1_000_000.0)
    }

    #[test]
    fn update_story_start_ages_the_start_and_keeps_one_version() {
        // A repeated version keeps only the age; a surface whose own column states it drops the
        // subject too.
        assert_eq!(
            start_story(
                r#"{"verdict":{"detail":"started 0.3.275"}}"#,
                r#"{"startedAtMs":940000,"shownVersion":"0.3.275"}"#
            )["text"],
            json!("started 1m ago")
        );
        assert_eq!(
            start_story(
                r#"{"verdict":{"detail":"started 0.3.275"}}"#,
                r#"{"startedAtMs":940000,"shownVersion":"0.3.275","versionElsewhere":true}"#
            )["text"],
            json!("1m ago")
        );
        // A differing version is the contradiction the operator has to read.
        assert_eq!(
            start_story(
                r#"{"verdict":{"detail":"started 0.3.276"}}"#,
                r#"{"startedAtMs":940000,"shownVersion":"0.3.275"}"#
            )["text"],
            json!("started 0.3.276 · 1m ago")
        );
        // Without a journal moment a repeated version says nothing; a differing one still does.
        assert_eq!(
            start_story(
                r#"{"verdict":{"detail":"started 0.3.275"}}"#,
                r#"{"shownVersion":"0.3.275"}"#
            ),
            Value::Null
        );
        assert_eq!(
            start_story(
                r#"{"verdict":{"detail":"started 0.3.276"}}"#,
                r#"{"shownVersion":"0.3.275"}"#
            )["text"],
            json!("started 0.3.276")
        );
        // The title's moment is the start itself.
        assert_eq!(
            start_story(
                r#"{"verdict":{"detail":"started 0.3.276"}}"#,
                r#"{"startedAtMs":940000}"#
            )["startedAtMs"]
                .as_f64(),
            Some(940_000.0)
        );
        // No verdict detail: no line at all.
        assert_eq!(
            start_story(r#"{"verdict":{"detail":"  "}}"#, "{}"),
            Value::Null
        );
        assert_eq!(start_story("{}", "{}"), Value::Null);
    }

    #[test]
    fn update_story_start_clause_is_the_updaters_answer_inside_the_start() {
        let context = r#"{"startedAtMs":940000,"shownVersion":"0.3.275"}"#;
        assert_eq!(
            start_story(
                r#"{"verdict":{"detail":"started 0.3.275"},"last_update":{"outcome":"refused","to":"0.3.276","at_ms":950000}}"#,
                context
            )["text"],
            json!("started 1m ago (update to 0.3.276 refused)")
        );
        // An apply that is the start is said once.
        assert_eq!(
            start_story(
                r#"{"verdict":{"detail":"started 0.3.275"},"last_update":{"outcome":"applied","at_ms":940000}}"#,
                context
            )["text"],
            json!("started 1m ago")
        );
        assert_eq!(
            start_story(
                r#"{"verdict":{"detail":"started 0.3.275"},"last_update":{"outcome":"applied","at_ms":970000}}"#,
                context
            )["text"],
            json!("started 1m ago (updated 30s ago)")
        );
        assert_eq!(
            start_story(
                r#"{"verdict":{"detail":"started 0.3.275"},"last_update":{"outcome":"rolled_back","to":"0.3.276","at_ms":950000},"rolled_back_to":"0.3.275"}"#,
                context
            )["text"],
            json!("started 1m ago (update to 0.3.276 rolled back to 0.3.275)")
        );
        // An answer before the start belongs to another process, and an unknown outcome to none.
        assert_eq!(
            start_story(
                r#"{"verdict":{"detail":"started 0.3.275"},"last_update":{"outcome":"applied","at_ms":900000}}"#,
                context
            )["text"],
            json!("started 1m ago")
        );
        assert_eq!(
            start_story(
                r#"{"verdict":{"detail":"started 0.3.275"},"last_update":{"outcome":"failed","at_ms":950000}}"#,
                context
            )["text"],
            json!("started 1m ago")
        );
        // The update card beside the line owns the answer there.
        assert_eq!(
            start_story(
                r#"{"verdict":{"detail":"started 0.3.275"},"last_update":{"outcome":"refused","at_ms":950000}}"#,
                r#"{"startedAtMs":940000,"shownVersion":"0.3.275","updateShown":true}"#
            )["text"],
            json!("started 1m ago")
        );
    }

    #[test]
    fn update_story_updated_sentence_ages_only_an_answer_the_surface_shows() {
        let update = r#"{"verdict":{"detail":"updated to 0.3.276"},"last_update":{"outcome":"applied","at_ms":970000}}"#;
        assert_eq!(
            start_story(update, r#"{"startedAtMs":940000,"shownVersion":"0.3.276"}"#)["text"],
            json!("updated 30s ago")
        );
        assert_eq!(
            start_story(
                update,
                r#"{"startedAtMs":940000,"shownVersion":"0.3.276","updateShown":true}"#
            ),
            Value::Null
        );
        // A version the surface does not show is the device's own sentence, unchanged.
        assert_eq!(
            start_story(update, r#"{"startedAtMs":940000,"shownVersion":"0.3.275"}"#)["text"],
            json!("updated to 0.3.276")
        );
        // An answer that predates the start is history, not this line's.
        assert_eq!(
            start_story(update, r#"{"startedAtMs":980000,"shownVersion":"0.3.276"}"#),
            Value::Null
        );
    }

    #[test]
    fn update_story_channel_prefers_the_journal_then_the_launcher() {
        let channel = |device: &str| update_channel(&update_value(device));
        assert_eq!(
            channel(
                r#"{"host":{"restarts":[{"channel":"canary"}],"update":{"current":{"channel":"stable"}}}}"#
            ),
            json!("canary")
        );
        // A blank field is a field the device did not report.
        assert_eq!(
            channel(
                r#"{"host":{"restarts":[{"channel":"  "}],"update":{"current":{"channel":" stable "}}}}"#
            ),
            json!("stable")
        );
        assert_eq!(
            channel(r#"{"host":{"restarts":[],"update":{"current":{"channel":""}}}}"#),
            Value::Null
        );
        assert_eq!(channel("{}"), Value::Null);
    }

    #[test]
    fn update_story_process_start_reads_the_newest_restart() {
        assert_eq!(
            process_start_ms(&update_value(
                r#"{"host":{"restarts":[{"at_ms":500},{"at_ms":400}]}}"#
            )),
            Some(500.0)
        );
        assert_eq!(
            process_start_ms(&update_value(r#"{"host":{"restarts":[{"at_ms":0}]}}"#)),
            None
        );
        assert_eq!(
            process_start_ms(&update_value(r#"{"host":{"restarts":[{}]}}"#)),
            None
        );
        assert_eq!(process_start_ms(&update_value("{}")), None);
    }
}
