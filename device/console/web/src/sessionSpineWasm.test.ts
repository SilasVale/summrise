import { describe, expect, it } from "vitest";
import type { Actor } from "./sessionActivity";
import type { GroupHeader, ReceiptParts, SessionSpine, SpineGroup, SpineRow } from "./sessionSpine";
import { buildSessionSpine, drift, groupEnd, groupHeader, isUnknownRow, receiptParts } from "./sessionSpine";

/**
 * Dual-run equivalence: the pre-migration pure logic, copied verbatim below as an oracle, against
 * the wasm-backed candidate in `sessionSpine.ts`, over the same tables. Any drift — a classify
 * branch in a different order, a coalesce that became a truthiness test, a count that moved —
 * shows up here as a deep-equal failure.
 */

// ── Oracle: the pre-migration sessionSpine.ts logic, verbatim ────────────────────────────────

const KNOWN_ROW_KINDS = new Set([
  "session.opened",
  "session.closed",
  "goal.set",
  "goal.cleared",
  "txn.started",
  "txn.committed",
  "txn.aborted",
  "call",
  "call.denied",
  "call.started",
  "call.finished"
]);

const KNOWN_OUTCOMES = new Set<string>([
  "working",
  "ok",
  "failed",
  "refused",
  "committed",
  "aborted",
  "session",
  "unknown_result"
]);

type RowClass = "begin" | "end" | "goal" | "call" | "unknown";

function oFailedOrRefused(row: SpineRow): boolean {
  return row.outcome === "failed" || row.outcome === "refused" || row.tone === "failed";
}

function oIsBoundary(row: SpineRow): boolean {
  return (
    row.rowKind === "session.opened" ||
    row.rowKind === "session.closed" ||
    row.outcome === "session"
  );
}

function oClassify(row: SpineRow): RowClass {
  const kind = row.rowKind;
  if (kind === "txn.started") return "begin";
  if (kind === "txn.committed" || kind === "txn.aborted") return "end";
  if (kind === "goal.set" || kind === "goal.cleared") {
    return row.goal !== undefined ? "goal" : "unknown";
  }
  if (kind === "call" || kind === "call.denied" || kind === "call.started" || kind === "call.finished") {
    return row.outcome === "unknown" ? "unknown" : "call";
  }
  if (kind === "session.opened" || kind === "session.closed") return "call";
  if (kind !== undefined) return KNOWN_ROW_KINDS.has(kind) ? "call" : "unknown";

  if (row.receipt != null || row.outcome === "committed" || row.outcome === "aborted") {
    return "end";
  }
  if (oFailedOrRefused(row)) return "call";
  if (row.purpose != null) return "begin";
  if (row.goal !== undefined) return "goal";
  if (row.outcome !== undefined && KNOWN_OUTCOMES.has(row.outcome)) return "call";
  return "unknown";
}

function oStateOfEnd(row: SpineRow): SpineGroup["state"] {
  if (row.rowKind === "txn.aborted" || row.outcome === "aborted") return "aborted";
  if (row.rowKind === "txn.committed" || row.outcome === "committed") return "committed";
  const state = row.receipt?.state;
  if (state === "aborted" || state === "committed" || state === "working") return state;
  return "unrecorded";
}

function oTxnOf(row: SpineRow): string | null {
  if (typeof row.txn === "string" && row.txn !== "") return row.txn;
  const receipt = row.receipt?.txn;
  return typeof receipt === "string" && receipt !== "" ? receipt : null;
}

function oCallCount(count: number): string {
  return `${count} ${count === 1 ? "call" : "calls"}`;
}

function oBuild(rows: readonly SpineRow[]): SessionSpine {
  const ordered = rows
    .map((row, index) => ({ row, index }))
    .sort((left, right) => left.row.atMs - right.row.atMs || left.index - right.index)
    .map((entry) => entry.row);

  const entries: SessionSpine["entries"] = [];
  const groups: SpineGroup[] = [];
  const dividers: SessionSpine["dividers"] = [];
  const byTxn = new Map<string, SpineGroup>();
  let goalNow: { text: string } | null = null;
  let goalAuthor: Actor | null = null;
  let goalKnown = false;
  let unknown = 0;
  let calls = 0;

  const orphan = (txn: string, author: Actor, atMs: number, purpose: string | null): SpineGroup => {
    const group: SpineGroup = {
      txn,
      purpose,
      author,
      state: "unrecorded",
      open: false,
      beginsHere: false,
      endsHere: false,
      startedAtMs: atMs,
      endedAtMs: null,
      goalAtStart: null,
      calls: [],
      receipt: null
    };
    groups.push(group);
    byTxn.set(txn, group);
    entries.push({ kind: "txn", group });
    return group;
  };

  for (const row of ordered) {
    const rowClass = oClassify(row);
    const txn = oTxnOf(row);
    switch (rowClass) {
      case "goal": {
        const next = row.goal ?? null;
        const changed =
          !goalKnown ||
          (goalNow?.text ?? null) !== (next?.text ?? null) ||
          (goalAuthor?.label ?? null) !== row.actor.label;
        goalKnown = true;
        goalNow = next;
        goalAuthor = row.actor;
        if (changed) {
          const divider = { id: row.id, atMs: row.atMs, goal: next, author: row.actor };
          dividers.push(divider);
          entries.push({ kind: "goal", divider });
        }
        break;
      }
      case "begin": {
        if (txn === null) {
          unknown += 1;
          entries.push({ kind: "row", row, neutral: true });
          break;
        }
        const adopted = byTxn.get(txn);
        if (adopted !== undefined && !adopted.beginsHere) {
          adopted.beginsHere = true;
          adopted.startedAtMs = row.atMs;
          adopted.purpose = row.purpose ?? row.receipt?.purpose ?? adopted.purpose;
          adopted.author = row.actor;
          adopted.goalAtStart = row.goal ?? adopted.goalAtStart;
          adopted.open = !adopted.endsHere;
          if (!adopted.endsHere) adopted.state = "working";
          break;
        }
        const group: SpineGroup = {
          txn,
          purpose: row.purpose ?? row.receipt?.purpose ?? null,
          author: row.actor,
          state: "working",
          open: true,
          beginsHere: true,
          endsHere: false,
          startedAtMs: row.atMs,
          endedAtMs: null,
          goalAtStart: row.goal ?? null,
          calls: [],
          receipt: null
        };
        groups.push(group);
        byTxn.set(txn, group);
        entries.push({ kind: "txn", group });
        break;
      }
      case "end": {
        if (txn === null) {
          unknown += 1;
          entries.push({ kind: "row", row, neutral: true });
          break;
        }
        const existing = byTxn.get(txn);
        const group =
          existing ??
          orphan(txn, row.actor, row.atMs, row.receipt?.purpose ?? row.purpose ?? null);
        group.state = oStateOfEnd(row);
        group.open = false;
        group.endsHere = true;
        group.endedAtMs = row.atMs;
        group.receipt = row.receipt ?? null;
        group.purpose ??= row.receipt?.purpose ?? row.purpose ?? null;
        break;
      }
      case "call": {
        if (!oIsBoundary(row)) calls += 1;
        if (txn !== null) {
          let group = byTxn.get(txn);
          if (group === undefined) group = orphan(txn, row.actor, row.atMs, null);
          group.calls.push(row);
        } else {
          entries.push({ kind: "row", row, neutral: false });
        }
        break;
      }
      case "unknown":
      default: {
        unknown += 1;
        if (txn !== null) {
          let group = byTxn.get(txn);
          if (group === undefined) group = orphan(txn, row.actor, row.atMs, null);
          group.calls.push(row);
        } else {
          entries.push({ kind: "row", row, neutral: true });
        }
        break;
      }
    }
  }

  return {
    entries,
    groups,
    dividers,
    goalNow,
    counts: {
      rows: rows.length,
      calls,
      groups: groups.length,
      unknown,
      open: groups.filter((group) => group.open).length
    }
  };
}

function oOwnerOf(author: Actor): GroupHeader["owner"] {
  if (author.kind === "you") return "you";
  if (author.kind === "client") return "client";
  if (author.kind === "session") return "session";
  return "unattributed";
}

function oGroupHeader(group: SpineGroup): GroupHeader {
  if (!group.beginsHere) {
    return {
      purpose: group.purpose ?? "Purpose not retained in this window",
      author: null,
      authorKind: null,
      owner: "unattributed",
      badge: "unattributed",
      claim: "Author not recorded in this window",
      state: group.state,
      open: group.open
    };
  }
  const owner = oOwnerOf(group.author);
  const claim =
    owner === "you"
      ? "the operator's claim"
      : owner === "client"
        ? "the client's claim"
        : owner === "session"
          ? "the session's claim"
          : "an unattributed claim";
  return {
    purpose: group.purpose ?? "Purpose not retained in this window",
    author: group.author.label,
    authorKind: group.author.kind,
    owner,
    badge: "claim",
    claim,
    state: group.state,
    open: group.open
  };
}

function oDurationWords(ms: number): string | null {
  if (!Number.isFinite(ms) || ms < 0) return null;
  const seconds = Math.round(ms / 1_000);
  if (seconds < 60) return `${seconds}s`;
  const minutes = Math.floor(seconds / 60);
  const rest = seconds % 60;
  if (minutes < 60) return rest === 0 ? `${minutes}m` : `${minutes}m ${rest}s`;
  const hours = Math.floor(minutes / 60);
  const restMinutes = minutes % 60;
  return restMinutes === 0 ? `${hours}h` : `${hours}h ${restMinutes}m`;
}

function oReceiptParts(group: SpineGroup): ReceiptParts | null {
  const receipt = group.receipt;
  if (receipt === null) return null;
  const observed = receipt.observed ?? {};
  const parts: string[] = [];
  if (typeof observed.calls === "number") parts.push(oCallCount(observed.calls));
  if (typeof observed.failures === "number") {
    parts.push(`${observed.failures} ${observed.failures === 1 ? "failure" : "failures"}`);
  }
  if (typeof observed.refusals === "number") parts.push(`${observed.refusals} refused`);
  if (typeof observed.duration_ms === "number") {
    const duration = oDurationWords(observed.duration_ms);
    if (duration !== null) parts.push(duration);
  }
  return {
    declared:
      typeof receipt.state === "string" && receipt.state !== "" ? receipt.state : "not recorded",
    observed: parts.length > 0 ? parts.join(" · ") : "no observed counts retained"
  };
}

function oCallNoun(count: number, adjective: string): string {
  return `${count} ${adjective} ${count === 1 ? "call" : "calls"}`;
}

function oDrift(group: SpineGroup): string | null {
  const receipt = group.receipt;
  if (receipt === null) return null;
  const observed = receipt.observed ?? {};
  const calls = observed.calls ?? 0;
  const failures = observed.failures ?? 0;
  const refusals = observed.refusals ?? 0;
  if (receipt.state === "committed") {
    if (failures > 0) return `Committed over ${oCallNoun(failures, "failed")}.`;
    if (refusals > 0) return `Committed over ${oCallNoun(refusals, "refused")}.`;
    if (calls === 0) return "Ended with no calls recorded.";
    return null;
  }
  if (receipt.state === "aborted") {
    if (failures === 0 && refusals === 0 && calls > 0) {
      return `Aborted after ${oCallNoun(calls, "clean")} — the ending is the author's, not the record's.`;
    }
    if (calls === 0) return "Ended with no calls recorded.";
    return null;
  }
  return null;
}

function oGroupEnd(group: SpineGroup): { open: boolean; sentence: string } {
  const calls = group.calls.filter((row) => oClassify(row) === "call" && !oIsBoundary(row)).length;
  const inWindow = `${oCallCount(calls)} in this window`;
  if (group.open) {
    return { open: true, sentence: `${inWindow} · no end recorded` };
  }
  if (group.state === "unrecorded" && group.receipt === null) {
    return { open: false, sentence: `${inWindow} · receipt not retained` };
  }
  const observed = group.receipt?.observed;
  if (observed === undefined || typeof observed.calls !== "number") {
    return {
      open: false,
      sentence: `${inWindow} · ${group.state} · receipt not retained`
    };
  }
  const parts = [inWindow, group.state, `receipt: ${oCallCount(observed.calls)}`];
  if (typeof observed.failures === "number") {
    parts.push(`${observed.failures} ${observed.failures === 1 ? "failure" : "failures"}`);
  }
  if (typeof observed.refusals === "number") {
    parts.push(`${observed.refusals} refused`);
  }
  const duration =
    typeof observed.duration_ms === "number" ? oDurationWords(observed.duration_ms) : null;
  if (duration !== null) parts.push(duration);
  return { open: false, sentence: parts.join(" · ") };
}

// ── Candidate comparison ─────────────────────────────────────────────────────────────────────

const YOU: Actor = { label: "You", kind: "you", title: "operator" };
const CLIENT: Actor = { label: "gate-laptop", kind: "client", title: "client" };
const SESSION: Actor = { label: "session-3", kind: "session", title: "session" };
const UNKNOWN_ACTOR: Actor = { label: "Unattributed", kind: "unknown", title: "none" };

function row(overrides: Partial<SpineRow> & { id: string; atMs: number }): SpineRow {
  return { actor: YOU, ...overrides };
}

function normalize(spine: SessionSpine) {
  return {
    entries: spine.entries.map((entry) =>
      entry.kind === "txn"
        ? { kind: "txn", group: spine.groups.indexOf(entry.group) }
        : entry.kind === "goal"
          ? { kind: "goal", divider: spine.dividers.indexOf(entry.divider) }
          : { kind: "row", id: entry.row.id, neutral: entry.neutral }
    ),
    groups: spine.groups.map((group) => ({ ...group, calls: group.calls.map((call) => call.id) })),
    dividers: spine.dividers,
    goalNow: spine.goalNow,
    counts: spine.counts
  };
}

function compareRows(rows: SpineRow[]) {
  const candidate = buildSessionSpine(rows);
  const oracle = oBuild(rows);
  expect(normalize(candidate)).toEqual(normalize(oracle));
  expect(candidate.groups).toHaveLength(oracle.groups.length);
  candidate.groups.forEach((group, index) => {
    const oracleGroup = oracle.groups[index];
    expect(groupHeader(group)).toEqual(oGroupHeader(oracleGroup));
    expect(receiptParts(group)).toEqual(oReceiptParts(oracleGroup));
    expect(drift(group)).toEqual(oDrift(oracleGroup));
    expect(groupEnd(group)).toEqual(oGroupEnd(oracleGroup));
  });
  for (const input of rows) {
    expect(isUnknownRow(input)).toBe(oClassify(input) === "unknown");
  }
  return candidate;
}

describe("sessionSpine wasm dual-run", () => {
  it("an empty window is an empty document", () => {
    expect(normalize(buildSessionSpine([]))).toEqual(normalize(oBuild([])));
  });

  it("a committed transaction with its receipt round-trips", () => {
    compareRows([
      row({ id: "begin", atMs: 10, txn: "t1", purpose: "verify", outcome: "working" }),
      row({ id: "c1", atMs: 20, txn: "t1", outcome: "ok" }),
      row({ id: "c2", atMs: 25, txn: "t1", outcome: "failed", title: "cargo test" }),
      row({
        id: "end",
        atMs: 30,
        txn: "t1",
        outcome: "committed",
        receipt: {
          txn: "t1",
          state: "committed",
          observed: { calls: 9, failures: 1, refusals: 2, duration_ms: 192_000 }
        }
      })
    ]);
  });

  it("a begin after its calls adopts the orphan, and after its end keeps the ending", () => {
    compareRows([
      row({ id: "c1", atMs: 10, txn: "t1", outcome: "ok", actor: CLIENT }),
      row({
        id: "end",
        atMs: 20,
        txn: "t1",
        outcome: "aborted",
        receipt: { txn: "t1", state: "aborted", observed: { calls: 1, failures: 1 } }
      }),
      row({ id: "begin", atMs: 30, txn: "t1", purpose: "late", actor: SESSION }),
      row({ id: "c2", atMs: 40, txn: "t1", outcome: "ok" })
    ]);
  });

  it("goal dividers dedup by sentence and author, and a clear is a change", () => {
    compareRows([
      row({ id: "g1", atMs: 10, goal: { text: "one" } }),
      row({ id: "g2", atMs: 20, goal: { text: "one" } }),
      row({ id: "g3", atMs: 30, goal: { text: "one" }, actor: CLIENT }),
      row({ id: "g4", atMs: 40, goal: null, actor: CLIENT }),
      row({ id: "g5", atMs: 50, goal: null, actor: CLIENT }),
      row({ id: "b1", atMs: 60, txn: "t1", purpose: "p", goal: { text: "at start" } })
    ]);
  });

  it("refused begins, boundaries, unknowns and unknown_result keep their places", () => {
    compareRows([
      row({ id: "refused", atMs: 10, purpose: "deploy", outcome: "refused", tone: "failed" }),
      row({ id: "legacy", atMs: 20, purpose: "deploy", outcome: "working", tone: "failed" }),
      row({ id: "opened", atMs: 30, rowKind: "session.opened", outcome: "session" }),
      row({ id: "closed", atMs: 40, rowKind: "session.closed" }),
      row({ id: "future", atMs: 50, outcome: "a-kind-this-build-cannot-place", title: "future.thing" }),
      row({ id: "notconfirmed", atMs: 60, outcome: "unknown_result", tone: "unknown" }),
      row({ id: "plain", atMs: 70, outcome: "ok" })
    ]);
  });

  it("published row kinds win over the legacy fields, including their nulls", () => {
    compareRows([
      row({ id: "r1", atMs: 10, rowKind: "txn.started", txn: "t1", purpose: "p" }),
      row({ id: "r2", atMs: 20, rowKind: "goal.set", txn: "t1" }),
      row({ id: "r3", atMs: 30, rowKind: "goal.cleared", goal: null, actor: CLIENT }),
      row({ id: "r4", atMs: 40, rowKind: "call.denied", txn: "t1", outcome: "unknown" }),
      row({ id: "r5", atMs: 50, rowKind: "call.finished", txn: "t1", outcome: "ok" }),
      row({ id: "r6", atMs: 60, rowKind: "txn.committed", receipt: { txn: "t1", state: "committed", observed: { calls: 2 } } }),
      row({ id: "r7", atMs: 70, rowKind: "some.future.kind", txn: "t2", outcome: "ok" })
    ]);
  });

  it("a transaction named only by its receipt still groups, and begins can repeat", () => {
    compareRows([
      row({
        id: "end-only",
        atMs: 10,
        outcome: "committed",
        receipt: { txn: "t9", state: "committed", purpose: "from receipt", observed: { calls: 0 } }
      }),
      row({ id: "b1", atMs: 20, txn: "t1", purpose: "first" }),
      row({ id: "b2", atMs: 30, txn: "t1", purpose: "second", actor: CLIENT }),
      row({ id: "c1", atMs: 40, txn: "t1", outcome: "ok" }),
      row({ id: "no-txn-begin", atMs: 50, purpose: "orphan begin" }),
      row({ id: "no-txn-end", atMs: 60, outcome: "aborted" })
    ]);
  });

  it("rows are read oldest-first with arrival order breaking ties", () => {
    const candidate = compareRows([
      row({ id: "c2", atMs: 20, txn: "t1", outcome: "ok" }),
      row({ id: "begin", atMs: 10, txn: "t1", purpose: "p" }),
      row({ id: "c1", atMs: 10, txn: "t1", outcome: "ok" }),
      row({ id: "c3", atMs: 30, txn: "t1", outcome: "ok" })
    ]);
    expect(candidate.groups[0].calls.map((call) => call.id)).toEqual(["c1", "c2", "c3"]);
  });

  it("candidate groups hold the very row objects the caller passed", () => {
    const rows = [
      row({ id: "begin", atMs: 10, txn: "t1", purpose: "p" }),
      row({ id: "c1", atMs: 20, txn: "t1", outcome: "ok", title: "kept" })
    ];
    const candidate = buildSessionSpine(rows);
    expect(candidate.groups[0].calls[0]).toBe(rows[1]);
    expect(candidate.groups[0].calls[0].title).toBe("kept");
  });

  it("hand-built groups answer the same header, parts, drift and end sentences", () => {
    const base: SpineGroup = {
      txn: "t1",
      purpose: "p",
      author: YOU,
      state: "working",
      open: true,
      beginsHere: true,
      endsHere: false,
      startedAtMs: 10,
      endedAtMs: null,
      goalAtStart: null,
      calls: [row({ id: "c1", atMs: 20, outcome: "ok" })],
      receipt: null
    };
    const groups: SpineGroup[] = [
      base,
      { ...base, beginsHere: false, open: false, state: "unrecorded" },
      { ...base, author: CLIENT },
      { ...base, author: SESSION },
      { ...base, author: UNKNOWN_ACTOR },
      { ...base, purpose: null },
      {
        ...base,
        open: false,
        state: "committed",
        receipt: { state: "committed", observed: { calls: 1.5, failures: 1e21, refusals: 0, duration_ms: 59_500 } }
      },
      {
        ...base,
        open: false,
        state: "aborted",
        receipt: { state: "aborted", observed: { calls: 2, duration_ms: -5 } }
      },
      { ...base, open: false, state: "committed", receipt: { observed: {} } },
      { ...base, open: false, state: "working", receipt: { state: "working", observed: { calls: 3 } } },
      {
        ...base,
        calls: [
          row({ id: "c1", atMs: 20, outcome: "ok" }),
          row({ id: "s1", atMs: 21, rowKind: "session.opened", outcome: "session" }),
          row({ id: "u1", atMs: 22, outcome: "mystery" })
        ]
      }
    ];
    for (const group of groups) {
      expect(groupHeader(group)).toEqual(oGroupHeader(group));
      expect(receiptParts(group)).toEqual(oReceiptParts(group));
      expect(drift(group)).toEqual(oDrift(group));
      expect(groupEnd(group)).toEqual(oGroupEnd(group));
    }
  });

  it("duration spellings match at the rounding boundaries", () => {
    const durations = [0, 499, 500, 1_499, 59_499, 59_500, 60_000, 61_000, 119_500, 3_599_500, 3_600_000, 3_720_000, -1];
    for (const durationMs of durations) {
      const group: SpineGroup = {
        ...buildSessionSpine([row({ id: "b", atMs: 1, txn: "t", purpose: "p" })]).groups[0],
        open: false,
        state: "committed",
        receipt: { state: "committed", observed: { calls: 1, duration_ms: durationMs } }
      };
      expect(receiptParts(group)).toEqual(oReceiptParts(group));
      expect(groupEnd(group)).toEqual(oGroupEnd(group));
    }
  });
});
