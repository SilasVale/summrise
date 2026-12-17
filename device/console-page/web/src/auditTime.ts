/**
 * The Activity Table's time range: the presets, the custom fields, the sentence the table states,
 * and the fragment a chosen range lives in.
 *
 * The page used to narrow its 1,000-line window in the browser and fire nothing. A range is the
 * console's answer now (`GET /audit?from=&to=`), so its two moments are the request's identity and
 * they are the thing that can be linked. Everything here is pure: the page's clock is an argument,
 * and a local day is read with `Date`'s local methods, the same cut the browser draws.
 */

import {
  auditClockInputDecision,
  auditParseRangeQueryDecision,
  auditPresetRangeDecision,
  auditRangeQueryDecision,
  auditRangeSentenceDecision,
  auditRangeTextDecision,
  matchClauseDecision,
  type LocalFieldsData
} from "./logic";
import { clockTime, isoDate } from "./format";

/** A half-open local interval, `[from, to)`, in Unix milliseconds. */
export type AuditRange = { from: number; to: number };

/** The presets the Time control offers. The words are the control's labels. */
export type AuditPreset = "hour" | "today" | "yesterday" | "week";

/** One day in milliseconds: the stride the day labels index by. */
const DAY_MS = 86_400_000;

const DAY_NAMES = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

export const RANGE_PRESETS: readonly { value: AuditPreset; label: string }[] = [
  { value: "hour", label: "Last hour" },
  { value: "today", label: "Today" },
  { value: "yesterday", label: "Yesterday" },
  { value: "week", label: "Last week" }
];

/** What the range's answer proved about its own bounds. Every field is optional: absent means the
 * server did not say, and the sentence then says nothing about it. */
export type RangeFacts = {
  /** Where the current file's coverage starts, when it starts after `from`. */
  since_ms?: number | null;
  /** The backwards scan hit its line bound before reaching `from`. */
  bounded?: boolean;
  /** The bound's size, named when it was hit. */
  scan_limit?: number | null;
  /** The range held more matching lines than the page's limit; the answer is its newest prefix. */
  at_limit?: boolean;
};

/** Midnight at or before `now`, in the browser's own timezone. */
export function startOfLocalDay(now: number): number {
  const date = new Date(now);
  date.setHours(0, 0, 0, 0);
  return date.getTime();
}

/**
 * **THE MIDNIGHT EVERY DATE ON THE PAGE CUTS AT.** `/audit/day` answers the console host's own
 * midnight, and that answer is the one definition of "Today" (the failure-filter lane's lead
 * ruling): the hub's count, Activity's day labels, the failure filters and the Table's Today
 * preset all cut there. When no answer named one - an older console, or a failed read - the
 * browser's own midnight is the honest fallback, the same one the timeline's labels already took.
 */
export function dayCut(dayStartMs: number | null | undefined, now = Date.now()): number {
  return dayStartMs ?? startOfLocalDay(now);
}

/**
 * The day a moment belongs to, indexed from the cut: 0 is the cut's day, -1 the one before.
 *
 * Indexing from the cut rather than from the browser's calendar is what makes the label and the
 * count name one interval on any browser; a fixed day stride keeps it an integer division across a
 * DST hour (the cut moves with the zone, the stride does not).
 */
export function dayIndex(ms: number, cutMs: number): number {
  return Math.floor((ms - cutMs) / DAY_MS);
}

/**
 * The day's name - `Today`, `Yesterday`, or the day's date - decided on one cut.
 *
 * The Table and the Timeline draw the same lines under the same day; this is the one naming so
 * the two cannot put a row on different days.
 */
export function dayLabel(ms: number, now: number, cutMs: number): string {
  const index = dayIndex(ms, cutMs);
  const today = dayIndex(now, cutMs);
  if (index === today) return "Today";
  // Yesterday is one interval back on the same cut - NOT "24 h before now", which crosses two
  // days when the read is taken just after the cut.
  if (index === today - 1) return "Yesterday";
  // One date shape: `Sunday, 2026-12-06`. `12/6` and a year that appears only when it differs
  // made two older days look unlike each other and the month/day order a guess.
  return `${DAY_NAMES[new Date(ms).getDay()]}, ${isoDate(ms)}`;
}

/**
 * One row's visible time: the clock alone for today, the day named in front of it otherwise.
 *
 * The group Activity table has one Time column; an older row that showed only `16:30` read as
 * the same day as today's rows (one 26-hour-old row looked like today's). Today keeps the short
 * clock; yesterday reads `Yesterday 16:30`, and an older day carries `dayLabel`'s date.
 */
export function lineTimeLabel(ms: number, now: number, cutMs: number = startOfLocalDay(now)): string {
  const day = dayLabel(ms, now, cutMs);
  return day === "Today" ? clockTime(ms) : `${day} ${clockTime(ms)}`;
}

/**
 * **THE HALF-OPEN WINDOW "TODAY" MEANS ON EVERY SURFACE**: `[cut, now)`.
 *
 * The lower end is the console host's midnight (or the browser's, when no answer named one) and
 * the upper end is the moment the page asks. `/audit/day` counts exactly this interval - its
 * backwards scan stops at the cut and a line at or after the read's moment is not counted - so the
 * hub's number and the rows its filters keep are the same set at the edges too. A line exactly at
 * `to` belongs to no window, which is what half-open means.
 */
export function todayWindow(
  dayStartMs: number | null | undefined,
  now = Date.now()
): AuditRange {
  return { from: dayCut(dayStartMs, now), to: now };
}

/**
 * The preset's range at `now`.
 *
 * `Today` and `Yesterday` are local calendar days, because the page's day labels are; `Last hour`
 * and `Last week` are rolling windows, because their words are. An hour is 3,600,000 ms of instant,
 * not a slice of one calendar day: at 00:30 it starts at 23:30 yesterday and keeps the previous
 * day's tail. `Yesterday` ends at today's midnight: its last moment is the one before it, which
 * `[from, to)` already means. The local day starts are this shell's (`Date`'s local calendar);
 * which window a preset draws from them is the wasm module's decision.
 */
export function presetRange(
  preset: AuditPreset,
  now = Date.now(),
  dayStartMs: number | null = null
): AuditRange {
  const today = dayCut(dayStartMs, now);
  // The console's cut is not the browser's calendar, so the previous day is one stride back; the
  // browser's own day keeps the calendar's answer (a DST day is not 24 h).
  let yesterday = today - DAY_MS;
  if (dayStartMs === null) {
    const previous = new Date(today);
    previous.setDate(previous.getDate() - 1);
    yesterday = previous.getTime();
  }
  const range = auditPresetRangeDecision(preset, now, today, yesterday);
  if (range === null) throw new RangeError(`unknown preset: ${preset}`);
  return range;
}

/**
 * One moment's local calendar fields, read with `Date`'s local methods.
 *
 * The local calendar is the platform's (the browser's zone); the words made from it are the wasm
 * module's. This is the same seam `isoDate` uses: the shell supplies the fields, Rust decides.
 */
function fields(ms: number): LocalFieldsData {
  const at = new Date(ms);
  return {
    year: at.getFullYear(),
    month: at.getMonth(),
    day: at.getDate(),
    hours: at.getHours(),
    minutes: at.getMinutes()
  };
}

/**
 * The range in the sentence's words: `09:00–17:00 of 2026-11-05`, or both ends when it crosses a day.
 *
 * The end is `to`, not the last millisecond it holds: a range is `[from, to)`, and 17:00 is how a
 * person names the boundary they chose.
 */
export function rangeText(range: AuditRange): string {
  return auditRangeTextDecision(fields(range.from), fields(range.to));
}

/** How many of the drawn lines a table filter kept, and how many were drawn before it. */
export type MatchCounts = { matched: number; drawn: number };

/**
 * THE FILTER'S OWN COUNT, SAID BESIDE THE WINDOW'S.
 *
 * The Table's sentence named the fetched window only: `Showing the newest 993 lines …` stayed 993
 * with 44 failed rows drawn, and a range said `29 lines` above `No calls match`. The operator could
 * not tell a working filter from a failed one. When a filter narrows the drawn rows the sentence
 * now says so — `44 of the 993 lines match the filters` — and says nothing extra when every drawn
 * line matches, because that is not a fact worth restating.
 */
export function matchClause(match: MatchCounts | null): string | null {
  return matchClauseDecision(match);
}

/**
 * The one sentence a range draws: the range, how many lines the answer held, and the two honest
 * bounds the server reported — where its coverage starts, and where its scan bound stopped it.
 *
 * The measured shape is `Showing 09:00–17:00 of 2026-11-05, 342 lines`. A range the page's 1,000-line
 * limit cut says so instead of presenting the newest prefix as the whole range. The clauses are
 * appended rather than replacing the range: an operator reading `since 2026-10-22 10:55` still needs to
 * know which range it is a fact about.
 */
export function rangeSentence(
  range: AuditRange,
  count: number,
  facts: RangeFacts | null = null,
  match: MatchCounts | null = null
): string {
  return auditRangeSentenceDecision(
    fields(range.from),
    fields(range.to),
    count,
    {
      since: facts?.since_ms != null ? fields(facts.since_ms) : null,
      bounded: facts?.bounded === true,
      scan_limit: facts?.scan_limit ?? null,
      at_limit: facts?.at_limit === true
    },
    match
  );
}

/**
 * A moment as a `datetime-local` input's value: local, to the minute, no zone suffix.
 *
 * The input carries minutes, so a range picked through it is minute-aligned by construction; the
 * presets keep their milliseconds in the fragment.
 */
export function dateTimeInputValue(ms: number): string {
  return auditClockInputDecision(fields(ms));
}

/**
 * Read a `datetime-local` value as a local moment, or `null` when it names none.
 *
 * `new Date(2026, 12, 5)` silently becomes January 2027, so the fields are compared after
 * construction: an impossible day is not a moment the page may send to the console.
 */
export function parseDateTimeInput(value: string): number | null {
  const match = /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2})(?::(\d{2}))?$/.exec(value);
  if (!match) return null;
  const [, year, month, day, hour, minute, second] = match;
  const seconds = Number(second ?? "0");
  const at = new Date(
    Number(year),
    Number(month) - 1,
    Number(day),
    Number(hour),
    Number(minute),
    seconds,
    0
  );
  if (
    at.getFullYear() !== Number(year) ||
    at.getMonth() !== Number(month) - 1 ||
    at.getDate() !== Number(day) ||
    at.getHours() !== Number(hour) ||
    at.getMinutes() !== Number(minute) ||
    at.getSeconds() !== seconds
  ) {
    return null;
  }
  return at.getTime();
}

/** The query part of an Activity range fragment: exact milliseconds, so the link is the request. */
export function rangeQuery(range: AuditRange): string {
  return auditRangeQueryDecision(range.from, range.to);
}

/**
 * Read the query of `#activity?from=&to=`, or nothing when it is not one range.
 *
 * Both moments must be decimal milliseconds and the start must be before the end; a fragment the
 * page cannot turn into exactly one request is not a link it may restore.
 */
export function parseRangeQuery(query: string): AuditRange | null {
  const params = new URLSearchParams(query);
  const from = params.get("from");
  const to = params.get("to");
  return auditParseRangeQueryDecision(from, to);
}
