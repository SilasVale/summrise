import type { AuditLine, AuditSource } from "./api";
import { auditSourceSentenceDecision, auditWindowSpanDecision } from "./logic";

/**
 * The two ends of the window this page holds: its oldest and newest line moments.
 *
 * It is the drawn window's own span, not the file's: `lines` is the list the page drew (the fetched
 * window plus any live lines merged into it), and a filter narrows the rows without narrowing the
 * window. A line without a finite moment is not evidence for either end, so it is skipped; no line
 * with a moment at all means there is no span to state.
 *
 * The decision is Rust's (`audit_window_span_json` in device/console-logic, via `./logic`).
 */
export type AuditWindowSpan = {
  oldest_ts_ms: number;
  newest_ts_ms: number;
};

export function auditWindowSpan(
  lines: readonly Pick<AuditLine, "ts_ms">[]
): AuditWindowSpan | null {
  return auditWindowSpanDecision(lines);
}

/**
 * The one line that says which file the window is read from, how far back that file goes, and which
 * span this page's window covers.
 *
 * It is the cap sentence's companion, not a second cap sentence: that one says what was **drawn**,
 * this one says what was **read**. The file's lifetime and the window's span are different facts and
 * are stated as such: `lines since 10-22 18:55` is the file's oldest line, while `This window:
 * 11-06 21:01 → 11-08 01:52` is the span the page is actually showing. Mixing the two made the
 * 17-day file lifetime read as this page's range (audit-44 F10).
 *
 * Every file figure comes from `/audit/source`; the window's ends come from the lines the page
 * holds. A fact that could not be read is left out rather than replaced by a zero or an invented
 * moment. `null` means there is nothing the page can honestly say — the route did not answer, or the
 * file could not be read — and the page draws nothing.
 *
 * `source.bytes` of zero is a readable empty file and is stated; a missing size is absent from the
 * line entirely. The rotated clause is present only when the server proved a predecessor exists;
 * its date is present only when that file's first line could be read.
 *
 * The assembly is decided in Rust (`audit_source_sentence_json`); this seam keeps only the
 * wrapping above and, in `./logic`, the local `Date` components each moment is spelled from.
 */
export function auditSourceSentence(
  source: AuditSource | null | undefined,
  window?: AuditWindowSpan | null
): string | null {
  return auditSourceSentenceDecision(source, window);
}
