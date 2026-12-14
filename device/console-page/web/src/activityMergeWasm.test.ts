// Dual-run equivalence for the activityMerge.ts migration to Rust/wasm.
//
// The oracle below is the pre-migration TypeScript pure logic, copied verbatim
// (mergeActivityReport / capActivity / mergeActivityWindow and the channel-boundary predicate they
// read) at the migration commit. The candidate is the same inputs through the wasm-backed exports
// of activityMerge.ts. Same input must give same output over the existing cases and the boundaries
// between them: the live-first order, the identity key (instant, tool, status) and the repeats it
// drops, two calls in one millisecond, the cap at exactly the limit and one over, the fetch's own
// `atLimit` fact that a merge shrinking the list does not change, and the boundary/repeat counts
// the cap sentence names.
// The Rust unit tests in device/console-logic run the identical tables natively.
import { describe, expect, it } from "vitest";
import type { AuditLine } from "./api";
import { capActivity, mergeActivity, mergeActivityWindow } from "./activityMerge";
import type { LiveLine } from "./liveActivity";

// ── Oracle: the pre-migration pure logic, verbatim ──────────────────────────────────────────

const ORACLE_ACTIVITY_LIMIT = 1000;

function oracleMergeActivityReport(
  audit: AuditLine[],
  live: LiveLine[]
): { lines: AuditLine[]; repeats: number } {
  const seen = new Set<string>();
  const merged: AuditLine[] = [];
  let repeats = 0;
  for (const line of [...live, ...audit]) {
    const key = `${line.ts_ms}-${line.tool ?? ""}-${line.status}`;
    if (seen.has(key)) {
      repeats += 1;
      continue;
    }
    seen.add(key);
    merged.push(line);
  }
  return { lines: merged, repeats };
}

function oracleCapActivity(
  lines: AuditLine[],
  limit = ORACLE_ACTIVITY_LIMIT
): { lines: AuditLine[]; capped: boolean } {
  if (lines.length <= limit) return { lines, capped: false };
  return { lines: lines.slice(0, limit), capped: true };
}

function oracleIsChannelBoundary(line: { tool?: string | null }): boolean {
  const boundaries = ["device.left", "device.joined"];
  return line.tool != null && boundaries.includes(line.tool);
}

function oracleMergeActivityWindow(
  audit: AuditLine[],
  live: LiveLine[],
  limit = ORACLE_ACTIVITY_LIMIT
) {
  const merged = oracleMergeActivityReport(audit, live);
  const cut = oracleCapActivity(merged.lines, limit);
  return {
    ...cut,
    atLimit: audit.length >= limit,
    fetched: audit.length + live.length,
    boundaries: cut.lines.filter(oracleIsChannelBoundary).length,
    repeats: merged.repeats
  };
}

// ── Cases: the existing suite's tables and the boundaries between them ─────────────────────

const audit = (ts_ms: number, tool: string, status = 200): AuditLine => ({
  ts_ms,
  kind: "mcp",
  tool,
  status
});
const live = (ts_ms: number, tool: string, sentence: string, status = 200): LiveLine => ({
  ts_ms,
  kind: "mcp",
  tool,
  status,
  sentence
});

const mergeCases: Array<[string, AuditLine[], LiveLine[]]> = [
  [
    "a line seen through both reads",
    [audit(30, "terminal.list"), audit(20, "files.read")],
    [live(30, "terminal.list", "Listed the terminal sessions")]
  ],
  [
    "two different calls in one millisecond",
    [],
    [live(10, "files.read", "Read `a`"), live(10, "files.write", "Wrote `b`")]
  ],
  ["the stream has nothing", [audit(1, "files.read")], []],
  ["the fetched window has nothing", [], [live(1, "files.read", "Read")]],
  ["both empty", [], []],
  [
    "a line without a tool is keyed by the empty tool",
    [audit(5, ""), audit(5, "files.read")],
    []
  ]
];

describe("the Activity merge matches the pre-migration logic", () => {
  for (const [name, fetched, streamed] of mergeCases) {
    it(name, () => {
      expect(mergeActivity(fetched, streamed)).toEqual(
        oracleMergeActivityReport(fetched, streamed).lines
      );
      expect(mergeActivityWindow(fetched, streamed).repeats).toBe(
        oracleMergeActivityReport(fetched, streamed).repeats
      );
    });
  }
});

describe("the Activity cap matches the pre-migration logic", () => {
  const lines = Array.from({ length: 5 }, (_, index) => audit(index, "files.read"));
  for (const limit of [10, 5, 4, 1, 0]) {
    it(`limit ${limit}`, () => {
      expect(capActivity(lines, limit)).toEqual(oracleCapActivity(lines, limit));
    });
  }
});

describe("the Activity window matches the pre-migration logic", () => {
  const fetched = Array.from({ length: 1000 }, (_, index) => audit(1_000 - index, "files.read"));
  const newer = Array.from({ length: 2 }, (_, index) =>
    live(2_000 - index, "files.read", "Read")
  );
  const short = Array.from({ length: 999 }, (_, index) => audit(1_000 - index, "files.read"));

  /** The measured Activity window: 1000 fetched, 34 channel boundaries and 17 repeated keys. */
  function measuredWindow(): AuditLine[] {
    const lines: AuditLine[] = [];
    for (let index = 0; index < 34; index++) lines.push(audit(10_000 - index, "device.left"));
    for (let index = 0; index < 949; index++) lines.push(audit(9_000 - index, `tool.${index}`));
    for (let index = 0; index < 17; index++) lines.push({ ...lines[34 + index] });
    return lines;
  }

  const windowCases: Array<[string, AuditLine[], LiveLine[], number | undefined]> = [
    ["a full window cut by the merge's extra live lines", fetched, newer, undefined],
    ["a fetched window that filled the request", fetched, [], undefined],
    ["a fetched window just short of it", short, [], undefined],
    ["the measured window", measuredWindow(), [], undefined],
    ["a limit the list does not reach", fetched, [], 2000],
    ["an empty window", [], [], undefined]
  ];

  for (const [name, fetchedLines, liveLines, limit] of windowCases) {
    it(name, () => {
      const candidate =
        limit === undefined
          ? mergeActivityWindow(fetchedLines, liveLines)
          : mergeActivityWindow(fetchedLines, liveLines, limit);
      const oracle =
        limit === undefined
          ? oracleMergeActivityWindow(fetchedLines, liveLines)
          : oracleMergeActivityWindow(fetchedLines, liveLines, limit);
      expect(candidate).toEqual(oracle);
    });
  }
});
