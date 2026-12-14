// Duration spellings: how long ago something was, and how long a slice of the record is.
//
// The arithmetic is Rust (device/console-logic `format_duration_age`/`format_compact_age`/
// `format_span_text`, via logic.ts); this file keeps the shared scale's one vocabulary and
// forwards to it. Note this module's `age` is a duration spelling ("42s"), not the fleet's
// `age` re-exported from format.ts ("42s ago").

import {
  compactAge as compactAgeFromWasm,
  durationAge,
  spanText as spanTextFromWasm,
} from "./logic";

/**
 * "42s", "3m 05s", "2h 10m", "3d 4h" — an age, not a timestamp.
 *
 * A history row and a session list are read as "how long ago", and the exact clock time of something
 * an hour old is noise. The scale is shared so the two pages cannot drift apart.
 */
export function age(ms: number): string {
  return durationAge(ms);
}

/**
 * One unit, no remainder: "12s", "5m", "2h", "3d".
 *
 * A tab is a few characters wide and its label sits beside the session id, so the shared `age`
 * spelling ("3m 05s") is more than the strip can carry. The unit is rounded down: a tab that has
 * lived 59 seconds has not lived a minute yet.
 */
export function compactAge(ms: number): string {
  return compactAgeFromWasm(ms);
}

/**
 * How long a slice of the record is: `45s`, `2m 10s`, `17h`.
 *
 * The activity timeline braces consecutive rows with it and the Machine tab dates the console's
 * audit window with it: one spelling for one question, so the two surfaces cannot describe the same
 * interval two ways. Seconds are stated until the minutes are, and a whole unit drops its zero
 * remainder (`17h`, not `17h 0m`). The spelling is `age`'s: a number and its unit with no space,
 * so the two durations on one page do not look like two different kinds of fact.
 */
export function spanText(spanMs: number): string {
  return spanTextFromWasm(spanMs);
}
