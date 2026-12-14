import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AuditLine, MachineReadAnswer, MachineRow } from "./api";
import { callSentence } from "./liveActivity";
import type { MachineCounts, MachineReadState } from "./machineRows";
import {
  machineCallRows,
  machineContribution,
  machineCounts,
  machineRecordSentence,
  machineRowLines,
  machineSentence,
  mergeMachineRows
} from "./machineRows";

/**
 * Dual-run equivalence for the machine's own record on the page: the pre-migration machineRows.ts
 * logic, copied verbatim below as an oracle, against the wasm-backed candidate in `machineRows.ts`,
 * over the same journal windows and audit rows. The clock is faked so the `Date.now()` fallback is
 * one number on both sides.
 */

// ── Oracle: the pre-migration machineRows.ts logic, verbatim ──────────────────────────────

const DEVICE_DOORS_O: ReadonlySet<string> = new Set(["panel", "mesh", "loopback"]);

function callRowO(row: MachineRow, deviceId: string, deviceName: string): AuditLine | null {
  const ok = row.ok === true;
  const type = row.type === "call.finished" || row.type === "call.denied" ? row.type : null;
  if (type === null) return null;
  if (typeof row.tool !== "string" || row.tool === "") return null;
  if (!DEVICE_DOORS_O.has(row.door ?? "")) return null;
  const parsed = Date.parse(row.ts);
  const ts_ms = Number.isFinite(parsed) ? parsed : Date.now();
  return {
    ts_ms,
    kind: "mcp",
    status: ok ? 200 : 424,
    ok,
    device_id: deviceId,
    tool: row.tool,
    ...(typeof row.trace === "string" && row.trace !== "" ? { trace: row.trace } : {}),
    ...(typeof row.door === "string" && row.door !== "" ? { door: row.door } : {}),
    machine_seq: row.seq,
    sentence: callSentence(deviceName, type, row.tool, row.reason)
  };
}

function machineCallRowsO(
  answer: MachineReadAnswer | null,
  deviceId: string,
  deviceName: string
): AuditLine[] {
  if (answer === null || answer.unknown || !answer.journal) return [];
  return machineRowLinesO(answer.rows, deviceId, deviceName);
}

function machineRowLinesO(
  rows: readonly MachineRow[],
  deviceId: string,
  deviceName: string
): AuditLine[] {
  const lines: AuditLine[] = [];
  for (const row of rows) {
    const line = callRowO(row, deviceId, deviceName);
    if (line !== null) lines.push(line);
  }
  return lines;
}

function fallbackKeyO(line: AuditLine): string {
  return `${line.ts_ms}-${line.tool ?? ""}-${line.status}`;
}

function machineContributionO(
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
    everyConsoleKey.add(fallbackKeyO(line));
    if (!traced) untracedConsoleKeys.add(fallbackKeyO(line));
  }
  return machineRows.filter((row) => {
    const traced = typeof row.trace === "string" && row.trace !== "";
    if (!traced) return !everyConsoleKey.has(fallbackKeyO(row));
    if (traces.has(row.trace as string)) return false;
    return !untracedConsoleKeys.has(fallbackKeyO(row));
  });
}

function mergeMachineRowsO(
  consoleLines: AuditLine[],
  machineRows: readonly AuditLine[]
): AuditLine[] {
  if (machineRows.length === 0) return consoleLines;
  const contributed = machineContributionO(consoleLines, machineRows);
  if (contributed.length === 0) return consoleLines;
  const merged = [...consoleLines, ...contributed];
  return merged.sort((left, right) => right.ts_ms - left.ts_ms);
}

function machineCountsO(
  read: {
    state: MachineReadState;
    error: string | null;
    answer: MachineReadAnswer | null;
    more?: boolean;
    paged?: boolean;
    readingOlder?: boolean;
    olderError?: string | null;
  },
  contributed: number
): MachineCounts {
  const answer = read.answer;
  return {
    contributed,
    state: read.state,
    unknown: answer?.unknown === true,
    journal: read.state === "read" && answer !== null && answer.journal && !answer.unknown,
    error: read.error,
    more: read.more === true,
    paged: read.paged === true,
    readingOlder: read.readingOlder === true,
    olderError: read.olderError ?? null
  };
}

function machineSentenceO(counts: MachineCounts): string | null {
  if (counts.state === "failed") {
    const reason = counts.error === null ? "the console could not read it" : counts.error;
    return `The machine's own journal was not read: ${reason.replace(/\.$/, "")}.`;
  }
  if (counts.unknown) {
    return "The machine's own journal was not read: this machine does not offer it.";
  }
  if (counts.contributed <= 0) return null;
  const verb = counts.contributed === 1 ? "is" : "are";
  return `${counts.contributed} of these calls ${verb} on the machine's record, not this console's.`;
}

function machineRecordSentenceO(row: AuditLine): string | null {
  if (typeof row.machine_seq !== "number" || row.door === undefined) return null;
  const base = "This call is only in the machine's own journal; the console never proxied it.";
  if (typeof row.door !== "string" || row.door === "") return base;
  return `${base} It arrived through the ${row.door}.`;
}

// ── The tables ─────────────────────────────────────────────────────────────────────────────

const NOW = 1_700_000_000_000;

function machineRow(over: Partial<MachineRow>): MachineRow {
  return {
    seq: 1,
    ts: "2026-12-12T10:00:00Z",
    type: "call.finished",
    tool: "files.read",
    ...over
  };
}

const MACHINE_ROWS: MachineRow[] = [
  machineRow({}),
  machineRow({ ok: true }),
  machineRow({ ok: false, type: "call.denied", reason: "denied" }),
  machineRow({ type: "call.started" }),
  machineRow({ type: "session.opened" }),
  machineRow({ tool: "" }),
  machineRow({ door: "panel" }),
  machineRow({ door: "mesh", trace: "t-1" }),
  machineRow({ door: "loopback", ts: "not a date" }),
  machineRow({ door: "console" }),
  machineRow({ door: undefined }),
  machineRow({ door: "panel", seq: 9, trace: "" })
];

const CONSOLE_LINES: AuditLine[] = [
  { ts_ms: 1, kind: "mcp", status: 200, tool: "a", trace: "t-1" },
  { ts_ms: 2, kind: "mcp", status: 200, tool: "b" },
  { ts_ms: 3, kind: "grant", status: 200, tool: "c" }
];

const CONSOLE_LINE_WINDOWS: AuditLine[][] = [
  [],
  CONSOLE_LINES,
  [{ ts_ms: 5, kind: "mcp", status: 200, tool: "files.read" }]
];

function answer(over: Partial<MachineReadAnswer>): MachineReadAnswer {
  return {
    device: "d",
    journal: true,
    oldest_seq: 1,
    last_seq: 9,
    rows: MACHINE_ROWS,
    more: false,
    read_at_ms: NOW,
    unknown: false,
    ...over
  };
}

const ANSWERS: (MachineReadAnswer | null)[] = [
  null,
  answer({}),
  answer({ unknown: true }),
  answer({ journal: false }),
  answer({ rows: [] })
];

const MACHINE_LINES: AuditLine[] = [
  { ts_ms: 10, kind: "mcp", status: 200, tool: "x" },
  { ts_ms: 20, kind: "mcp", status: 200, tool: "y", trace: "t-1" },
  { ts_ms: 30, kind: "mcp", status: 424, tool: "z", trace: "t-2" }
];

const READS: Parameters<typeof machineCounts>[0][] = [
  { state: "idle", error: null, answer: null },
  { state: "failed", error: "the console refused.", answer: null },
  { state: "failed", error: null, answer: null },
  { state: "read", error: null, answer: answer({}) },
  { state: "read", error: null, answer: answer({ unknown: true }) },
  { state: "read", error: null, answer: answer({ journal: false }) },
  { state: "reading", error: null, answer: answer({}), more: true, readingOlder: true },
  { state: "read", error: null, answer: null, paged: true, olderError: "older failed" }
];

const COUNTS: MachineCounts[] = [
  ...READS.map((read) => machineCountsO(read, 3)),
  machineCountsO(READS[0], 0),
  machineCountsO(READS[3], 1),
  { ...machineCountsO(READS[3], 2), unknown: true },
  { ...machineCountsO(READS[3], 0), state: "failed", error: null }
];

const RECORD_ROWS: AuditLine[] = [
  { ts_ms: 1, kind: "mcp", status: 200 },
  { ts_ms: 1, kind: "mcp", status: 200, machine_seq: 3 },
  { ts_ms: 1, kind: "mcp", status: 200, machine_seq: 3, door: "panel" },
  { ts_ms: 1, kind: "mcp", status: 200, machine_seq: 3, door: "" },
  { ts_ms: 1, kind: "mcp", status: 200, machine_seq: 3, door: null as unknown as string }
];

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(NOW);
});

afterEach(() => {
  vi.useRealTimers();
});

describe("machineRows wasm dual-run", () => {
  it("machineCallRows matches the oracle over every answer", () => {
    for (const value of ANSWERS) {
      expect(machineCallRows(value, "d", "Machine")).toEqual(
        machineCallRowsO(value, "d", "Machine")
      );
    }
  });

  it("machineRowLines matches the oracle over every row", () => {
    expect(machineRowLines(MACHINE_ROWS, "d", "Machine")).toEqual(
      machineRowLinesO(MACHINE_ROWS, "d", "Machine")
    );
  });

  it("contribution and merge match the oracle over every console window", () => {
    for (const window of CONSOLE_LINE_WINDOWS) {
      expect(machineContribution(window, MACHINE_LINES)).toEqual(
        machineContributionO(window, MACHINE_LINES)
      );
      expect(mergeMachineRows(window, MACHINE_LINES)).toEqual(
        mergeMachineRowsO(window, MACHINE_LINES)
      );
      expect(mergeMachineRows(window, [])).toEqual(mergeMachineRowsO(window, []));
    }
  });

  it("machineCounts matches the oracle over every read", () => {
    for (const read of READS) {
      expect(machineCounts(read, 3)).toEqual(machineCountsO(read, 3));
    }
  });

  it("machineSentence matches the oracle over every counts", () => {
    for (const counts of COUNTS) {
      expect(machineSentence(counts)).toEqual(machineSentenceO(counts));
    }
  });

  it("machineRecordSentence matches the oracle over every audit row", () => {
    for (const row of RECORD_ROWS) {
      expect(machineRecordSentence(row)).toEqual(machineRecordSentenceO(row));
    }
  });
});
