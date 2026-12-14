// THE ORACLE FOR THE AUDIT SOURCE MIGRATION.
//
// `auditSource.ts`'s window span and source sentence now come from wasm (`audit_*` in
// device/console-logic). This file keeps the pre-migration TypeScript verbatim as the oracle
// and asserts the migrated functions answer exactly the same over a matrix. The local
// `Date` components both sides spell from are read by the same runtime, so the comparison
// holds in any timezone: what is pinned is which moments are spelled, at what scale, and
// which clause each fact earns.
import { describe, expect, it } from "vitest";
import type { AuditSource } from "./api";
import { auditSourceSentence, auditWindowSpan, type AuditWindowSpan } from "./auditSource";

// ── The pre-migration TypeScript, as the oracle ──────────────────────────────────────────────

function oracleBytesLabel(bytes: number): string {
  if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`;
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${bytes} B`;
}

function oracleMonthDayMinute(ts: number, withSeconds = false): string {
  const date = new Date(ts);
  const pad = (value: number) => String(value).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(
    date.getHours()
  )}:${pad(date.getMinutes())}${withSeconds ? `:${pad(date.getSeconds())}` : ""}`;
}

function oracleSameMinute(left: number, right: number): boolean {
  return oracleMonthDayMinute(left) === oracleMonthDayMinute(right);
}

function oracleAuditWindowSpan(
  lines: readonly { ts_ms?: unknown }[]
): AuditWindowSpan | null {
  let oldest: number | null = null;
  let newest: number | null = null;
  for (const line of lines) {
    const ts = line.ts_ms;
    if (typeof ts !== "number" || !Number.isFinite(ts)) continue;
    if (oldest === null || ts < oldest) oldest = ts;
    if (newest === null || ts > newest) newest = ts;
  }
  return oldest !== null && newest !== null ? { oldest_ts_ms: oldest, newest_ts_ms: newest } : null;
}

function oracleAuditSourceSentence(
  source: AuditSource | null | undefined,
  window?: AuditWindowSpan | null
): string | null {
  if (source === null || source === undefined || source.file === undefined || source.file === "") {
    return null;
  }
  let head = `Reading ${source.file}`;
  if (source.bytes !== undefined) head += ` — ${oracleBytesLabel(source.bytes)}`;
  if (source.oldest_ts_ms !== undefined) {
    head += `, lines since ${oracleMonthDayMinute(source.oldest_ts_ms)}`;
  }
  let tail = "";
  if (source.rotated !== undefined) {
    tail = "rotated once";
    if (source.rotated.oldest_ts_ms !== undefined) {
      tail += `, older lines start ${oracleMonthDayMinute(source.rotated.oldest_ts_ms)}`;
    }
  }
  const file = `${head}${tail === "" ? "" : `; ${tail}`}.`;
  if (
    window === null ||
    window === undefined ||
    !Number.isFinite(window.oldest_ts_ms) ||
    !Number.isFinite(window.newest_ts_ms) ||
    window.newest_ts_ms < window.oldest_ts_ms
  ) {
    return file;
  }
  let span: string;
  if (window.oldest_ts_ms === window.newest_ts_ms) {
    span = oracleMonthDayMinute(window.oldest_ts_ms);
  } else if (oracleSameMinute(window.oldest_ts_ms, window.newest_ts_ms)) {
    span = `${oracleMonthDayMinute(window.oldest_ts_ms, true)} → ${oracleMonthDayMinute(
      window.newest_ts_ms,
      true
    )}`;
  } else {
    span = `${oracleMonthDayMinute(window.oldest_ts_ms)} → ${oracleMonthDayMinute(
      window.newest_ts_ms
    )}`;
  }
  return `${file} This window: ${span}.`;
}

// ── The matrix ───────────────────────────────────────────────────────────────────────────────

const at = (year: number, month0: number, day: number, h = 0, m = 0, s = 0) =>
  new Date(year, month0, day, h, m, s).getTime();

const FULL_SOURCE: AuditSource = {
  file: "audit.jsonl",
  bytes: 8_808_038,
  oldest_ts_ms: at(2026, 10, 2, 9, 12),
  newest_ts_ms: at(2026, 10, 5, 17, 0),
  max_bytes: 8_388_608,
  rotations: 1,
  rotated: { file: "audit.1.jsonl", oldest_ts_ms: at(2026, 10, 2, 3, 10) }
};

const sources: (AuditSource | null | undefined)[] = [
  null,
  undefined,
  {},
  { file: "" },
  { file: "audit.jsonl" },
  { file: "audit.jsonl", bytes: 0 },
  { file: "audit.jsonl", bytes: 1023 },
  { file: "audit.jsonl", bytes: 1024 },
  { file: "audit.jsonl", bytes: 1536 },
  { file: "audit.jsonl", bytes: 1_048_575 },
  { file: "audit.jsonl", bytes: 1_048_576 },
  { file: "audit.jsonl", bytes: 1_234_567_890_123 },
  { file: "audit.jsonl", bytes: -2048 },
  { file: "audit.jsonl", bytes: 2048, oldest_ts_ms: at(2026, 0, 5, 4, 7) },
  { file: "audit.jsonl", oldest_ts_ms: at(999, 0, 1) },
  FULL_SOURCE,
  { ...FULL_SOURCE, rotated: undefined },
  { ...FULL_SOURCE, rotated: { file: "audit.1.jsonl" } },
  { file: "audit.jsonl", rotated: { file: "older.jsonl", oldest_ts_ms: at(2026, 10, 2, 3, 10) } }
];

const windows: (AuditWindowSpan | null | undefined)[] = [
  undefined,
  null,
  { oldest_ts_ms: at(2026, 10, 5, 16, 30), newest_ts_ms: at(2026, 10, 5, 17, 0) },
  { oldest_ts_ms: at(2026, 10, 5, 16, 30), newest_ts_ms: at(2026, 10, 5, 16, 30) },
  { oldest_ts_ms: at(2026, 10, 5, 16, 30, 5), newest_ts_ms: at(2026, 10, 5, 16, 30, 7) },
  { oldest_ts_ms: at(2026, 10, 5, 16, 30, 0), newest_ts_ms: at(2026, 10, 5, 16, 30, 59) },
  { oldest_ts_ms: at(2026, 10, 5, 16, 30, 59), newest_ts_ms: at(2026, 10, 5, 16, 31, 0) },
  { oldest_ts_ms: at(2026, 10, 5, 17, 0), newest_ts_ms: at(2026, 10, 5, 16, 30) },
  { oldest_ts_ms: Number.NaN, newest_ts_ms: 1 },
  { oldest_ts_ms: 1, newest_ts_ms: Number.POSITIVE_INFINITY },
  { oldest_ts_ms: 0, newest_ts_ms: 0 }
];

const spanCases: { ts_ms?: unknown }[][] = [
  [],
  [{ ts_ms: 30 }, { ts_ms: 10 }, { ts_ms: 20 }],
  [{ ts_ms: Number.NaN }],
  [{ ts_ms: Number.POSITIVE_INFINITY }, { ts_ms: 5 }],
  [{ ts_ms: "10" }, { ts_ms: 7 }],
  [{}, { ts_ms: undefined }, { ts_ms: null }],
  [{ ts_ms: 10.5 }, { ts_ms: -3 }, { ts_ms: 0 }],
  [{ ts_ms: 42 }],
  [{ ts_ms: 42 }, { ts_ms: 42 }]
];

describe("the wasm audit source decisions match the pre-migration TypeScript", () => {
  it.each(spanCases.map((lines, index) => [index, lines] as const))("auditWindowSpan case %s", (_index, lines) => {
    expect(auditWindowSpan(lines as never)).toEqual(oracleAuditWindowSpan(lines));
  });

  it.each(
    sources.flatMap((source, sourceIndex) =>
      windows.map((windowValue, windowIndex) => [sourceIndex, windowIndex, source, windowValue] as const)
    )
  )("auditSourceSentence case %s window %s", (_s, _w, source, windowValue) => {
    expect(auditSourceSentence(source, windowValue)).toBe(oracleAuditSourceSentence(source, windowValue));
  });
});
