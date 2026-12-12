// Dual-run equivalence for the machineRows.ts merge migration to Rust/wasm.
//
// The oracle below is the pre-migration TypeScript pure logic, copied verbatim
// (fallbackKey / machineContribution / mergeMachineRows) at the migration commit. The candidate is
// the same inputs through the wasm-backed exports of machineRows.ts. Same input must give same
// output over the existing cases and the boundaries between them: the trace as the join, the
// composite key as the fallback for whichever half has no trace, a console row with a trace but a
// non-mcp kind, empty traces on both sides, the newest-first order after the merge, and the
// console's own array kept when nothing was added.
// The Rust unit tests in device/console-logic run the identical tables natively.
import { describe, expect, it } from "vitest";
import type { AuditLine } from "./api";
import { machineContribution, mergeMachineRows } from "./machineRows";

// ── Oracle: the pre-migration pure logic, verbatim ──────────────────────────────────────────

function oracleFallbackKey(line: AuditLine): string {
  return `${line.ts_ms}-${line.tool ?? ""}-${line.status}`;
}

function oracleMachineContribution(
  consoleLines: AuditLine[],
  machineRows: readonly AuditLine[]
): AuditLine[] {
  if (machineRows.length === 0) return [];
  const traces = new Set<string>();
  const untracedConsoleKeys = new Set<string>();
  const everyConsoleKey = new Set<string>();
  for (const line of consoleLines) {
    const traced = line.kind === "mcp" && typeof line.trace === "string" && line.trace !== "";
    if (traced) traces.add(line.trace as string);
    everyConsoleKey.add(oracleFallbackKey(line));
    if (!traced) untracedConsoleKeys.add(oracleFallbackKey(line));
  }
  return machineRows.filter((row) => {
    const traced = typeof row.trace === "string" && row.trace !== "";
    if (!traced) return !everyConsoleKey.has(oracleFallbackKey(row));
    if (traces.has(row.trace as string)) return false;
    return !untracedConsoleKeys.has(oracleFallbackKey(row));
  });
}

function oracleMergeMachineRows(
  consoleLines: AuditLine[],
  machineRows: readonly AuditLine[]
): AuditLine[] {
  if (machineRows.length === 0) return consoleLines;
  const contributed = oracleMachineContribution(consoleLines, machineRows);
  if (contributed.length === 0) return consoleLines;
  const merged = [...consoleLines, ...contributed];
  return merged.sort((left, right) => right.ts_ms - left.ts_ms);
}

// ── Cases: the existing suite's tables and the boundaries between them ─────────────────────

function line(over: Partial<AuditLine> = {}): AuditLine {
  return {
    ts_ms: Date.parse("2026-11-05T09:00:00.000Z"),
    kind: "mcp",
    device_id: "d".repeat(64),
    status: 200,
    tool: "files.read",
    ...over
  };
}

const proxied = line({
  ts_ms: Date.parse("2026-11-05T09:00:05.000Z"),
  tool: "files.read",
  status: 200,
  trace: "console-1"
});
const deviceOnly = line({
  ts_ms: Date.parse("2026-11-05T09:00:03.000Z"),
  tool: "screen.capture",
  status: 200,
  trace: "machine-9",
  machine_seq: 9,
  door: "panel"
});

const cases: Array<[string, AuditLine[], AuditLine[]]> = [
  ["a machine-only call", [proxied], [deviceOnly]],
  [
    "the machine's copy of a proxied call",
    [proxied],
    [line({ ts_ms: Date.parse("2026-11-05T09:00:06.000Z"), trace: "console-1", machine_seq: 11 })]
  ],
  [
    "two different traces in one millisecond",
    [line({ trace: "console-1" })],
    [line({ trace: "machine-1", machine_seq: 6, door: "panel" })]
  ],
  [
    "a machine row with no trace against a traced console row",
    [line({ trace: "console-1" })],
    [{ ...line({ trace: undefined }), machine_seq: 7, door: "console" }]
  ],
  [
    "only the machine's row carries a trace",
    [line({ trace: undefined })],
    [{ ...line({ trace: "machine-8", machine_seq: 8, door: "console" }) }]
  ],
  [
    "a row written before traces",
    [line({ trace: undefined })],
    [{ ...line({ trace: undefined }), machine_seq: 12, door: "console" }]
  ],
  [
    "a console row with a trace but not an mcp kind",
    [line({ kind: "grant", trace: "console-7" })],
    [line({ trace: "console-7", machine_seq: 3, door: "panel" })]
  ],
  ["empty traces on both sides", [line({ trace: "" })], [line({ trace: "", machine_seq: 2 })]],
  [
    "newest first after the merge",
    [line({ ts_ms: 3_000, tool: "b", trace: "c-2" })],
    [line({ ts_ms: 1_000, tool: "a", trace: "m-1", machine_seq: 1 }), line({ ts_ms: 2_000, tool: "c", trace: "m-2", machine_seq: 2 })]
  ],
  [
    "a tie keeps the console's row first",
    [line({ ts_ms: 5_000, tool: "console", trace: "c" })],
    [line({ ts_ms: 5_000, tool: "machine", trace: "m", machine_seq: 5 })]
  ],
  ["no machine rows", [proxied], []],
  ["no console rows", [], [deviceOnly]],
  ["both empty", [], []]
];

describe("the machine rows merge matches the pre-migration logic", () => {
  for (const [name, consoleLines, machineRows] of cases) {
    it(name, () => {
      expect(machineContribution(consoleLines, machineRows)).toEqual(
        oracleMachineContribution(consoleLines, machineRows)
      );
      expect(mergeMachineRows(consoleLines, machineRows)).toEqual(
        oracleMergeMachineRows(consoleLines, machineRows)
      );
    });
  }

  it("keeps the console's own array when nothing was added", () => {
    // The identity the shell returns is part of what callers already had; the decision is Rust's.
    const consoleLines = [proxied];
    expect(mergeMachineRows(consoleLines, [])).toBe(consoleLines);
    expect(
      mergeMachineRows(consoleLines, [line({ trace: "console-1", machine_seq: 2 })])
    ).toBe(consoleLines);
  });
});
