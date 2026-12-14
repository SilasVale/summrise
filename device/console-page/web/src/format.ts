// The console's spellings: grouping, clocks, dates, ages and the day's sentences.
//
// The decisions are Rust (device/console-logic `format_*`, via logic.ts); this file is the
// shell that keeps the public signatures, the rationale in the comments below, and the two
// things only this side can do: reading `Date.now()` for the defaults and asking whether a
// thrown value is an `Error` (`message`). The `Date` component extraction behind the local
// clocks lives at the logic.ts seam, beside the wasm boundary it feeds.

export { shortId, age, ageAt } from "./logic";

import {
  callsLine as callsLineFromWasm,
  clockTime as clockTimeFromWasm,
  clockTimeSeconds as clockTimeSecondsFromWasm,
  coverageClause as coverageClauseFromWasm,
  exactMoment as exactMomentFromWasm,
  grouped as groupedFromWasm,
  isoDate as isoDateFromWasm,
  lastHeardMs as lastHeardFromWasm,
  presenceText as presenceTextFromWasm,
  seenAgo as seenAgoFromWasm,
  shortDeviceName as shortDeviceNameFromWasm,
} from "./logic";

/**
 * `1,000`: the comma a person reads a count with, without the host's locale deciding it.
 *
 * A day's scan bound and the channel trace's window are both counts of audit lines, and one helper
 * keeps the two sentences from writing the same thousand two ways.
 */
export function grouped(count: number): string {
  return groupedFromWasm(count);
}

/** A clock a person reads on a summary line: HH:MM in the console's own timezone. */
export function clockTime(ts: number): string {
  return clockTimeFromWasm(ts);
}

/**
 * A clock for two moments that must be told apart: HH:MM:SS in the console's own timezone.
 *
 * The update card reads a check and an apply that can be six seconds apart. At `clockTime`'s
 * minute precision both printed `20:55`, so two different facts looked like one; the second is what
 * the operator needs when asking which came first.
 */
export function clockTimeSeconds(ts: number): string {
  return clockTimeSecondsFromWasm(ts);
}

/**
 * `2026-11-04`: the console's one absolute date, in the operator's own timezone.
 *
 * `toLocaleDateString()` put the browser's order in the token sheet — `11/4/2026` in en-US, and a
 * different order in every other locale, so a CN operator could not tell the day from the month
 * without knowing the browser's locale. The audit writes ISO, and this is the same day's shape.
 * The day is the console's local day, because the clock beside it (`last 17:23`) is; `exactMoment`
 * states the time behind it.
 */
export function isoDate(ts: number): string {
  return isoDateFromWasm(ts);
}

/**
 * The exact moment behind an `isoDate`, for a cell's `title`: the console's clock to the second,
 * with the full UTC ISO instant the audit's filenames use beside it.
 *
 * `20261102T113000.000Z` and the token sheet's day are the same moment stated two ways; a title
 * that names both lets an operator match a token to the export it appears in.
 */
export function exactMoment(ts: number): string {
  return exactMomentFromWasm(ts);
}

/**
 * The day's coverage, when the file cannot prove all of it.
 *
 * `since` is the local time the read starts at — a rotation, or a console that started after
 * midnight — and the line bound is the other way a read can be partial. Both are stated on the
 * sentence; a number that covers three hours of a day must not read as the day.
 */
export type DayCoverage = {
  since_ms?: number | null;
  bounded?: boolean;
  scan_limit?: number | null;
};

/** The one coverage clause a day sentence appends, or nothing for a whole day. */
export function coverageClause(day: DayCoverage): string {
  return coverageClauseFromWasm(day);
}

/**
 * The fleet's one sentence about a machine's day: `283 client calls · 38 failed`.
 *
 * The count is the AI's (`device.today.client_calls`) and never the console's own reads. It sits
 * beside the hub's `Console reads · …` chip, so the bare `calls` it used to say read as the
 * machine's whole work and made the hub's `Today … client calls` look contradictory (audit-37 F5);
 * the noun is the hub's. The failed half is omitted at zero, so a healthy machine reads as its work
 * and not as a reassurance; a machine the day's read names nowhere has no day at all, and returns
 * null so the row draws nothing rather than a zero. The counts are the day's, and the hub's day
 * line reads the same field by the same rule; when the file cannot prove the whole day, `since`
 * (and a bounded scan) is stated rather than swallowed.
 */
export function callsLine(
  day:
    | ({ client_calls: number; failed: number } & DayCoverage)
    | null
    | undefined
): string | null {
  return callsLineFromWasm(day);
}

/** A failed call's sentence: an Error's message, or the value as a string. */
export function message(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause);
}

/**
 * How long ago a moment was, with the minutes that make two hours distinguishable from two hours
 * and one minute.
 *
 * The fleet's shared `age` rounds to one unit ("2h ago"), which is right for a row's glance and
 * wrong for the one place a machine's silence is the fact: DESKTOP-14RJCR8 was away 1 h 49 m and
 * read "2h ago", the same as a machine that dropped on the hour. Seconds stay seconds and minutes
 * under an hour stay minutes; from an hour on the minutes are stated, and a whole hour keeps its
 * shorter spelling.
 */
export function seenAgo(atMs: number, nowMs = Date.now()): string {
  return seenAgoFromWasm(atMs, nowMs);
}

/**
 * The moment the console last heard a device, from the newest evidence it has.
 *
 * A frame is presence's own proof, and wins even when the channel closed later: the close is when
 * the console noticed, while the frame is when the machine last spoke. Without a frame (a console
 * that restarted mid-outage), the newest still-open `device.left` is the moment the silence started.
 * The registry's `last_seen_ms` is the last channel open — older than both, and the last resort
 * rather than a fact to invent with.
 */
export function lastHeardMs(device: {
  last_frame_ms?: number | null;
  last_left_ms?: number | null;
  last_seen_ms?: number | null;
}): number | null {
  return lastHeardFromWasm(device);
}

/**
 * The one reachability phrase a machine's row and Home's attention line both state.
 *
 * **ONE WORD, ONE AGE, ONE CASING.** The measured Home wrote the same silence three ways —
 * `Offline — last seen 2d 16h ago.` in the attention block, `Offline · last seen 2d 16h ago` in
 * the summary and `offline · last seen 2d 16h ago` in the fleet row — and called an online machine
 * `Running` in two of those places. `online`/`offline` is the fleet's noun; the age keeps the
 * fleet's punctuation and case, so the eye reads one fact instead of comparing three spellings.
 * The age is absent only when the console has no evidence at all, and then the phrase is the
 * reachability word alone rather than an invented moment.
 */
export function presenceText(
  device: {
    online: boolean;
    last_frame_ms?: number | null;
    last_left_ms?: number | null;
    last_seen_ms?: number | null;
  },
  nowMs = Date.now()
): string {
  return presenceTextFromWasm(device, nowMs);
}

/**
 * The part of a machine's name that tells it apart, for the phone's 67 px audit cell.
 *
 * The measured fleet is `DESKTOP-9VH92BJ`, `DESKTOP-14RJCR8` and `DESKTOP-CPH4KB2`: the only shared
 * prefix is the vendor's, and the tail after it is the whole name a person uses. The prefix is
 * dropped only when it ends on a separator: `alpha1`/`alpha2` share `alpha` inside a word, and
 * shortening those to `1`/`2` would be a different name rather than the same name's tail. A name
 * with no shared prefix, or a fleet of one, stays whole.
 */
export function shortDeviceName(name: string, fleetNames: readonly string[]): string {
  return shortDeviceNameFromWasm(name, fleetNames);
}
