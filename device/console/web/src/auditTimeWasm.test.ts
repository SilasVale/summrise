import { describe, expect, it } from "vitest";
import {
  dateTimeInputValue,
  matchClause,
  parseRangeQuery,
  presetRange,
  rangeQuery,
  rangeSentence,
  rangeText,
  type AuditPreset,
  type AuditRange,
  type MatchCounts,
  type RangeFacts
} from "./auditTime";
import { grouped } from "./format";

/**
 * Dual-run equivalence for the Activity range's words: the pre-migration auditTime.ts logic,
 * copied verbatim below as an oracle, against the wasm-backed candidates in `auditTime.ts`, over
 * the same moments. Both read the local calendar through `Date`, so the table is exact in any
 * browser timezone without being told which one.
 */

// ── Oracle: the pre-migration auditTime.ts logic, verbatim ───────────────────────────────

function padO(value: number): string {
  return String(value).padStart(2, "0");
}

function clockO(ms: number): string {
  const at = new Date(ms);
  return `${padO(at.getHours())}:${padO(at.getMinutes())}`;
}

function monthDayO(ms: number): string {
  const at = new Date(ms);
  return `${at.getFullYear()}-${padO(at.getMonth() + 1)}-${padO(at.getDate())}`;
}

function monthDayTimeO(ms: number): string {
  return `${monthDayO(ms)} ${clockO(ms)}`;
}

function sameLocalDayO(left: number, right: number): boolean {
  const first = new Date(left);
  const second = new Date(right);
  return (
    first.getFullYear() === second.getFullYear() &&
    first.getMonth() === second.getMonth() &&
    first.getDate() === second.getDate()
  );
}

function rangeTextO(range: AuditRange): string {
  if (sameLocalDayO(range.from, range.to)) {
    return `${clockO(range.from)}–${clockO(range.to)} of ${monthDayO(range.from)}`;
  }
  return `${monthDayO(range.from)} ${clockO(range.from)} – ${monthDayO(range.to)} ${clockO(range.to)}`;
}

function recordsO(count: number): string {
  return `${grouped(count)} ${count === 1 ? "record" : "records"}`;
}

function rangeSentenceO(
  range: AuditRange,
  count: number,
  facts: RangeFacts | null = null,
  match: MatchCounts | null = null
): string {
  const atLimit = facts?.at_limit === true;
  const head = atLimit
    ? `Showing the newest ${recordsO(count)} of ${rangeTextO(range)} — the window's limit`
    : `Showing ${rangeTextO(range)}, ${recordsO(count)}`;
  const clauses: string[] = [];
  if (facts?.since_ms != null) clauses.push(`since ${monthDayTimeO(facts.since_ms)}`);
  if (facts?.bounded === true) {
    clauses.push(`the ${grouped(facts.scan_limit ?? 50_000)}-record scan bound cut it`);
  }
  const kept = matchClause(match);
  if (kept !== null) clauses.push(kept);
  return clauses.length === 0 ? head : `${head}; ${clauses.join("; ")}`;
}

function dateTimeInputValueO(ms: number): string {
  const at = new Date(ms);
  return (
    `${at.getFullYear()}-${padO(at.getMonth() + 1)}-${padO(at.getDate())}` +
    `T${padO(at.getHours())}:${padO(at.getMinutes())}`
  );
}

function rangeQueryO(range: AuditRange): string {
  return `from=${Math.trunc(range.from)}&to=${Math.trunc(range.to)}`;
}

function parseRangeQueryO(query: string): AuditRange | null {
  const params = new URLSearchParams(query);
  const from = params.get("from");
  const to = params.get("to");
  if (from === null || to === null) return null;
  if (!/^\d+$/.test(from) || !/^\d+$/.test(to)) return null;
  const fromMs = Number(from);
  const toMs = Number(to);
  if (!Number.isSafeInteger(fromMs) || !Number.isSafeInteger(toMs)) return null;
  if (fromMs >= toMs) return null;
  return { from: fromMs, to: toMs };
}

function startOfLocalDayO(now: number): number {
  const date = new Date(now);
  date.setHours(0, 0, 0, 0);
  return date.getTime();
}

function presetRangeO(preset: AuditPreset, now: number): AuditRange {
  switch (preset) {
    case "hour":
      return { from: now - 60 * 60_000, to: now };
    case "today":
      return { from: startOfLocalDayO(now), to: now };
    case "yesterday": {
      const today = startOfLocalDayO(now);
      const yesterday = new Date(today);
      yesterday.setDate(yesterday.getDate() - 1);
      return { from: yesterday.getTime(), to: today };
    }
    case "week":
      return { from: now - 7 * 24 * 60 * 60_000, to: now };
  }
}

// ── The tables ─────────────────────────────────────────────────────────────────────────────

const BASE = 1_700_000_000_000;
const HOUR = 3_600_000;
const DAY = 86_400_000;

const MOMENTS: number[] = [
  0,
  1_000,
  BASE,
  BASE + HOUR,
  BASE + DAY,
  BASE - DAY,
  BASE + DAY + 30 * 60_000,
  BASE + 365 * DAY,
  BASE + 0.9
];

const RANGES: AuditRange[] = [
  { from: BASE, to: BASE + HOUR },
  { from: BASE, to: BASE + DAY },
  { from: BASE - DAY, to: BASE },
  { from: BASE + 0.9, to: BASE + HOUR + 0.9 },
  { from: 0, to: 1 },
  { from: BASE, to: BASE }
];

const FACTS: (RangeFacts | null)[] = [
  null,
  {},
  { since_ms: BASE - 20 * DAY },
  { bounded: true },
  { bounded: true, scan_limit: 1000 },
  { bounded: false, scan_limit: 1000 },
  { at_limit: true },
  { at_limit: true, since_ms: BASE - 20 * DAY, bounded: true, scan_limit: 50_000 },
  { since_ms: null, bounded: false, at_limit: false }
];

const MATCHES: (MatchCounts | null)[] = [
  null,
  { matched: 44, drawn: 993 },
  { matched: 2, drawn: 2 },
  { matched: 0, drawn: 0 }
];

const COUNTS = [0, 1, 2, 342, 1000, 1001, 50_000];

const QUERIES = [
  "from=100&to=200",
  "from=007&to=8",
  "to=200",
  "from=100",
  "from=1.5&to=200",
  "from=-1&to=200",
  "from=200&to=200",
  "from=99999999999999999999&to=200",
  "from=&to=200",
  "from=100&to=200&x=1",
  "%66rom=100&to=200",
  "from=0&to=9007199254740991",
  "from=0&to=9007199254740992"
];

describe("auditTime wasm dual-run", () => {
  it("rangeText matches the oracle over every range", () => {
    for (const range of RANGES) {
      expect(rangeText(range)).toBe(rangeTextO(range));
      for (const other of MOMENTS) {
        expect(rangeText({ from: range.from, to: other })).toBe(
          rangeTextO({ from: range.from, to: other })
        );
      }
    }
  });

  it("rangeSentence matches the oracle over every range, count, facts and match", () => {
    for (const range of RANGES) {
      for (const count of COUNTS) {
        for (const facts of FACTS) {
          for (const match of MATCHES) {
            expect(rangeSentence(range, count, facts, match)).toBe(
              rangeSentenceO(range, count, facts, match)
            );
          }
        }
      }
    }
  });

  it("dateTimeInputValue matches the oracle over every moment", () => {
    for (const moment of MOMENTS) {
      expect(dateTimeInputValue(moment)).toBe(dateTimeInputValueO(moment));
    }
  });

  it("rangeQuery matches the oracle over every range", () => {
    for (const range of RANGES) {
      expect(rangeQuery(range)).toBe(rangeQueryO(range));
    }
  });

  it("parseRangeQuery matches the oracle over every query", () => {
    for (const query of QUERIES) {
      expect(parseRangeQuery(query)).toEqual(parseRangeQueryO(query));
    }
  });

  it("presetRange matches the oracle over every preset and moment", () => {
    const presets: AuditPreset[] = ["hour", "today", "yesterday", "week"];
    for (const preset of presets) {
      for (const moment of MOMENTS) {
        expect(presetRange(preset, moment)).toEqual(presetRangeO(preset, moment));
      }
    }
    expect(() => presetRange("bogus" as AuditPreset, BASE)).toThrow(RangeError);
  });
});
