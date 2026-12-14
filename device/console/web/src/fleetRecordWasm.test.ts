// Dual-run equivalence for the fleetRecord.ts merge migration to Rust/wasm.
//
// The oracle below is the pre-migration TypeScript pure logic, copied verbatim
// (fleetFallbackKey / fleetContribution / mergeFleetRows) at the migration commit. The candidate
// is the same inputs through the wasm-backed exports of fleetRecord.ts. Same input must give same
// output over the existing cases and the boundaries between them: the trace as the join, the
// composite key that names the machine, the `(machine, sequence)` deduplication, and the merged
// time order.
// The Rust unit tests in device/console-logic run the identical tables natively.
import { describe, expect, it } from "vitest";
import type { AuditLine } from "./api";
import { fleetContribution, mergeFleetRows } from "./fleetRecord";

// ── Oracle: the pre-migration pure logic, verbatim ──────────────────────────────────────────

function oracleFleetFallbackKey(line: AuditLine): string {
  return `${line.device_id ?? ""}\u0000${line.ts_ms}\u0000${line.tool ?? ""}\u0000${line.status}`;
}

function oracleFleetContribution(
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
    everyConsoleKey.add(oracleFleetFallbackKey(line));
    if (!traced) untracedConsoleKeys.add(oracleFleetFallbackKey(line));
  }
  const seen = new Set<string>();
  return machineRows.filter((row) => {
    if (typeof row.machine_seq === "number") {
      const position = `${row.device_id ?? ""}\u0000${row.machine_seq}`;
      if (seen.has(position)) return false;
      seen.add(position);
    }
    const traced = typeof row.trace === "string" && row.trace !== "";
    if (!traced) return !everyConsoleKey.has(oracleFleetFallbackKey(row));
    if (traces.has(row.trace as string)) return false;
    return !untracedConsoleKeys.has(oracleFleetFallbackKey(row));
  });
}

function oracleMergeFleetRows(
  consoleLines: AuditLine[],
  machineRows: readonly AuditLine[]
): AuditLine[] {
  if (machineRows.length === 0) return consoleLines;
  const contributed = oracleFleetContribution(consoleLines, machineRows);
  if (contributed.length === 0) return consoleLines;
  return [...consoleLines, ...contributed].sort((left, right) => right.ts_ms - left.ts_ms);
}

// ── Cases: the existing suite's shapes and the boundaries between them ─────────────────────

function line(over: Partial<AuditLine> = {}): AuditLine {
  return {
    ts_ms: Date.parse("2026-11-13T10:00:00.000Z"),
    kind: "mcp",
    device_id: "A",
    status: 200,
    tool: "files.read",
    ...over
  };
}

const cases: Array<[string, AuditLine[], AuditLine[]]> = [
  [
    "the console's row wins the same trace",
    [line({ trace: "t-1", ts_ms: 2_000 })],
    [line({ trace: "t-1", ts_ms: 2_000, machine_seq: 4, door: "panel" })]
  ],
  [
    "a call only the machine holds, in time order",
    [line({ trace: "t-1", ts_ms: Date.parse("2026-11-13T10:00:04.000Z") })],
    [
      line({
        trace: "t-2",
        ts_ms: Date.parse("2026-11-13T10:00:03.000Z"),
        machine_seq: 4,
        door: "panel"
      })
    ]
  ],
  [
    "two machines' untraced rows on one clock",
    [line({ device_id: "A", ts_ms: 1_000 })],
    [
      line({ device_id: "A", ts_ms: 1_000, machine_seq: 1, door: "panel" }),
      line({ device_id: "B", ts_ms: 1_000, machine_seq: 1, door: "panel" })
    ]
  ],
  [
    "one machine row repeated across pages",
    [],
    [
      line({ trace: "m-1", machine_seq: 7, door: "panel" }),
      line({ trace: "m-1", machine_seq: 7, door: "panel" })
    ]
  ],
  [
    "the same sequence from two machines",
    [],
    [
      line({ device_id: "A", trace: "m-1", machine_seq: 7, door: "panel" }),
      line({ device_id: "B", trace: "m-2", machine_seq: 7, door: "panel" })
    ]
  ],
  [
    "a machine row without a sequence",
    [],
    [
      line({ trace: "m-1", door: "panel" }),
      line({ trace: "m-2", door: "panel" })
    ]
  ],
  [
    "a console row with a trace but not an mcp kind",
    [line({ kind: "grant", trace: "g-1" })],
    [line({ trace: "g-1", machine_seq: 3, door: "panel" })]
  ],
  [
    "empty traces on both sides",
    [line({ trace: "" })],
    [line({ trace: "", machine_seq: 2, door: "panel" })]
  ],
  [
    "a tie keeps the console's row first",
    [line({ ts_ms: 5_000, tool: "console", trace: "c" })],
    [line({ ts_ms: 5_000, tool: "machine", trace: "m", machine_seq: 5, door: "panel" })]
  ],
  ["no machine rows", [line({ trace: "t-1" })], []],
  ["no console rows", [], [line({ trace: "m-1", machine_seq: 1, door: "panel" })]],
  ["both empty", [], []]
];

describe("the fleet rows merge matches the pre-migration logic", () => {
  for (const [name, consoleLines, machineRows] of cases) {
    it(name, () => {
      expect(fleetContribution(consoleLines, machineRows)).toEqual(
        oracleFleetContribution(consoleLines, machineRows)
      );
      expect(mergeFleetRows(consoleLines, machineRows)).toEqual(
        oracleMergeFleetRows(consoleLines, machineRows)
      );
    });
  }

  it("keeps the console's own array when nothing was added", () => {
    const consoleLines = [line({ trace: "t-1" })];
    expect(mergeFleetRows(consoleLines, [])).toBe(consoleLines);
    expect(mergeFleetRows(consoleLines, [line({ trace: "t-1", machine_seq: 2 })])).toBe(
      consoleLines
    );
  });
});
