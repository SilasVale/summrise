// Dual-run equivalence for the activitySummary.ts / auditFilter.ts migration to Rust/wasm.
//
// The oracle below is the pre-migration TypeScript pure logic, copied verbatim
// (isChannelBoundary / isPoll / isClientCall / isConsoleRead / isUnattributed, auditFailed,
// startOfToday and activityCounts) at the migration commit. The candidate is the same inputs
// through the wasm-backed exports of activitySummary.ts and auditFilter.ts. Same input must give
// same output over the existing cases and the boundaries between them: the channel boundaries that
// are in no bucket, the poll that is a console fact but not a console read, the token and the
// loopback door that prove a caller-less client call, the caller's word that wins over both, the
// strict `ok === false`, the JSON-RPC error under HTTP 200, and the local midnight that decides
// which rows a day holds.
// The Rust unit tests in device/console-logic run the identical tables natively.
import { describe, expect, it } from "vitest";
import {
  activityCounts,
  isChannelBoundary,
  isClientCall,
  isConsoleRead,
  isPoll,
  isUnattributed
} from "./activitySummary";
import { auditFailed } from "./auditFilter";
import type { AuditLine } from "./api";

// ── Oracle: the pre-migration pure logic, verbatim ──────────────────────────────────────────

const ORACLE_CHANNEL_BOUNDARIES = ["device.left", "device.joined"];

function oracleIsChannelBoundary(line: { tool?: string | null }): boolean {
  return line.tool != null && ORACLE_CHANNEL_BOUNDARIES.includes(line.tool);
}

function oracleIsPoll(line: { kind: string }): boolean {
  return line.kind === "poll";
}

function oracleIsClientCall(line: {
  caller?: "console" | "client";
  token_id?: string | null;
  tool?: string | null;
  kind: string;
  door?: string;
}): boolean {
  if (oracleIsChannelBoundary(line)) return false;
  if (oracleIsPoll(line)) return false;
  if (line.caller === "client") return true;
  if (line.caller === "console") return false;
  if (line.door === "loopback") return true;
  return line.token_id != null;
}

function oracleIsConsoleRead(line: {
  caller?: "console" | "client";
  kind: string;
  tool?: string | null;
}): boolean {
  if (oracleIsChannelBoundary(line)) return false;
  return line.caller === "console" && !oracleIsPoll(line);
}

function oracleIsUnattributed(line: {
  caller?: "console" | "client";
  token_id?: string | null;
  tool?: string | null;
  kind: string;
}): boolean {
  return (
    !oracleIsChannelBoundary(line) &&
    !oracleIsPoll(line) &&
    !oracleIsClientCall(line) &&
    !oracleIsConsoleRead(line)
  );
}

function oracleAuditFailed(line: AuditLine): boolean {
  return (
    line.status >= 400 ||
    line.ok === false ||
    (line.detail ?? "").startsWith("jsonrpc error")
  );
}

function oracleStartOfToday(now: number): number {
  const date = new Date(now);
  date.setHours(0, 0, 0, 0);
  return date.getTime();
}

function oracleActivityCounts(lines: readonly AuditLine[], now = Date.now()) {
  const start = oracleStartOfToday(now);
  const counts = {
    client: 0,
    clientFailed: 0,
    console: 0,
    consoleFailed: 0,
    poll: 0,
    pollFailed: 0,
    unattributed: 0,
    unattributedFailed: 0
  };
  for (const line of lines) {
    // The day is the half-open `[start, now)`: the read's own moment is not in it, and a line
    // with no moment (NaN) is in no window - the same comparison Rust's `activity_in_day_window`
    // makes. (The pre-migration oracle kept NaN; that was the edge the failure-filter lane fixed.)
    if (!(line.ts_ms >= start && line.ts_ms < now)) continue;
    if (oracleIsChannelBoundary(line)) continue;
    const failed = oracleAuditFailed(line);
    if (oracleIsPoll(line)) {
      counts.poll += 1;
      if (failed) counts.pollFailed += 1;
    } else if (oracleIsClientCall(line)) {
      counts.client += 1;
      if (failed) counts.clientFailed += 1;
    } else if (oracleIsConsoleRead(line)) {
      counts.console += 1;
      if (failed) counts.consoleFailed += 1;
    } else if (oracleIsUnattributed(line)) {
      counts.unattributed += 1;
      if (failed) counts.unattributedFailed += 1;
    }
  }
  return counts;
}

// ── Cases: the existing suite's shapes and the boundaries between them ─────────────────────

const NOW = new Date(2026, 10, 5, 12, 0, 0).getTime();
const TOKEN = "a".repeat(64);
const MIDNIGHT = oracleStartOfToday(NOW);

function line(overrides: Partial<AuditLine> = {}): AuditLine {
  return { ts_ms: NOW - 60_000, kind: "mcp", status: 200, ...overrides };
}

const cases: Array<[string, AuditLine]> = [
  ["a plain call", line()],
  ["a client call by caller", line({ caller: "client" })],
  ["a client call by token", line({ token_id: TOKEN })],
  ["a client call by the loopback door", line({ door: "loopback" })],
  ["a panel row is not a client call", line({ door: "panel" })],
  ["a mesh row is not a client call", line({ door: "mesh" })],
  ["a console read", line({ caller: "console" })],
  ["a console caller with a token is still the console", line({ caller: "console", token_id: TOKEN })],
  ["a failed poll", line({ kind: "poll", caller: "console", status: 504 })],
  ["a client caller with a poll kind is a poll first", line({ caller: "client", kind: "poll" })],
  ["a channel boundary", line({ kind: "device", tool: "device.left", caller: "console" })],
  ["a joined boundary", line({ kind: "device", tool: "device.joined" })],
  ["a boundary with a client caller is in no bucket", line({ tool: "device.left", caller: "client", token_id: TOKEN })],
  ["an empty tool is no boundary", line({ tool: "" })],
  ["a null tool is no boundary", line({ tool: null })],
  ["a null token is no token", line({ token_id: null })],
  ["a 500", line({ status: 500 })],
  ["a 400", line({ status: 400 })],
  ["a 399", line({ status: 399 })],
  ["a device refusal under 200", line({ ok: false })],
  ["an ok true", line({ ok: true })],
  ["a jsonrpc error under 200", line({ detail: "jsonrpc error -32002" })],
  ["another detail is not a failure", line({ detail: "a tool refused" })],
  ["an unreadable moment is in no day window (its bucket is still classified)", line({ ts_ms: Number.NaN })],
  ["an unreadable status is no failure", line({ status: Number.NaN })],
  ["exactly midnight is today", line({ ts_ms: MIDNIGHT })],
  ["one ms before midnight is yesterday", line({ ts_ms: MIDNIGHT - 1 })]
];

describe("the Activity buckets match the pre-migration logic", () => {
  for (const [name, row] of cases) {
    it(`classifies ${name} the same`, () => {
      expect(isChannelBoundary(row)).toBe(oracleIsChannelBoundary(row));
      expect(isPoll(row)).toBe(oracleIsPoll(row));
      expect(isClientCall(row)).toBe(oracleIsClientCall(row));
      expect(isConsoleRead(row)).toBe(oracleIsConsoleRead(row));
      expect(isUnattributed(row)).toBe(oracleIsUnattributed(row));
      expect(auditFailed(row)).toBe(oracleAuditFailed(row));
    });
  }

  it("counts the whole window the same", () => {
    const window = cases.map(([, row]) => row);
    expect(activityCounts(window, NOW)).toEqual(oracleActivityCounts(window, NOW));
  });

  it("counts an empty window the same", () => {
    expect(activityCounts([], NOW)).toEqual(oracleActivityCounts([], NOW));
  });
});
