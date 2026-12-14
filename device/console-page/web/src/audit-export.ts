import type { AuditLine } from "./api";
import {
  auditCsvDecision,
  auditCsvNameDecision,
  auditJsonlDecision,
  auditJsonlNameDecision
} from "./logic";

/** Resolve the device/token column: a name when known, the short id otherwise, empty for absent. */
export type AuditName = (id: string | null | undefined) => string;

/**
 * The audit table as CSV, for the view the operator is actually looking at. Every field is quoted
 * and inner quotes doubled, so a detail containing a comma, a quote or a newline cannot shift the
 * columns. Timestamps are ISO 8601 in UTC; the ids are beside the names so a spreadsheet can join.
 *
 * The column order, quoting and assembly are Rust's (`audit_csv_json` in device/console-logic);
 * the name resolvers are pre-resolved here into per-line arrays, and each line's timestamp is
 * spelled at the `./logic` seam, for only the shell can read a `Date`.
 */
export function auditCsv(lines: AuditLine[], deviceName: AuditName, tokenName: AuditName): string {
  return auditCsvDecision(
    lines,
    lines.map((line) => deviceName(line.device_id)),
    lines.map((line) => tokenName(line.token_id))
  );
}

/** A stable, human-readable filename: the operator can tell two exports apart in a downloads folder. */
export function auditCsvName(at: Date): string {
  return auditCsvNameDecision(at);
}

/**
 * One audit line per line, oldest first, with no header row.
 *
 * The page's newest-first window is the present at the top; a file is a history, so it is written
 * the other way round. The order is by `ts_ms`, stable for equal moments, because the window's own
 * order is a presentation choice and a file's order should be the record's.
 *
 * The ordering and join are Rust's (`audit_jsonl_json`); each line's JSON text is spelled by
 * the shell (`JSON.stringify`'s key order) at the `./logic` seam.
 */
export function auditJsonl(lines: AuditLine[]): string {
  return auditJsonlDecision(lines);
}

/**
 * The window's filename, named by the moments it actually spans. `to` is one millisecond past the
 * newest line because a line exactly at `to` is outside the range the file proves.
 *
 * Which lines are the ends is Rust's (`audit_jsonl_name_json`); the UTC components of each
 * line's moment — and of the moment one millisecond later — are read at the `./logic` seam.
 */
export function auditJsonlName(lines: AuditLine[]): string {
  return auditJsonlNameDecision(lines);
}
