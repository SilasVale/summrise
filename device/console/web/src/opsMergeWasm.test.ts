// THE ORACLE FOR THE OPS MERGE MIGRATION (FIRST CUT).
//
// `opsMerge.ts`'s event merge, row grouping, empty-key selection and height estimates now
// come from wasm (`ops_*` in device/console-logic). This file keeps the pre-migration
// TypeScript verbatim as the oracle and asserts the migrated functions answer exactly the
// same over a matrix. The merge's `localeCompare` id tie-break stays at the seam on both
// sides (ICU collation): the oracle sorts with it in one pass, the migrated code
// stable-re-sorts Rust's primary order with it, and this file pins that the two agree —
// including full (rank, seq, moment) ties, where only the tie-break decides. Virtualized
// windowing is the second cut and is not exercised here beyond its unchanged presence.
import { describe, expect, it } from "vitest";
import { makeOpsEvent } from "./opsFixture";
import type { OpsEventView } from "./opsTypes";
import {
  estimateOpsRowHeight,
  groupOpsEvents,
  mergeOpsEvents,
  selectOpsEmptyKey,
  type OpsEmptyInput,
  type OpsRow
} from "./opsMerge";

// ── The pre-migration TypeScript, as the oracle ──────────────────────────────────────────────

const ORACLE_LIFECYCLE_RANK: Record<string, number> = { recorded: 0, relayed: 1, reported: 2 };

function oracleRank(event: OpsEventView): number {
  return event.source_rank ?? ORACLE_LIFECYCLE_RANK[event.lifecycle] ?? 3;
}

function oracleMergeOpsEvents(events: readonly OpsEventView[]): OpsEventView[] {
  const byId = new Map<string, OpsEventView>();
  for (const event of events) {
    const previous = byId.get(event.id);
    if (!previous || (event.end_seq ?? event.seq) >= (previous.end_seq ?? previous.seq)) {
      byId.set(event.id, event);
    }
  }
  return [...byId.values()].sort((a, b) =>
    oracleRank(a) - oracleRank(b) || a.seq - b.seq || a.at_ms - b.at_ms || a.id.localeCompare(b.id)
  );
}

const ORACLE_UNASSIGNED = "Unassigned";

function oracleShortId(id: string): string {
  return id.length <= 12 ? id : `${id.slice(0, 8)}…`;
}

function oracleGroupOpsEvents(events: readonly OpsEventView[]): OpsRow[] {
  const rows: OpsRow[] = [];
  const sessions = new Map<string, Map<string, Map<string, OpsEventView[]>>>();
  for (const event of oracleMergeOpsEvents(events)) {
    const session = event.session || ORACLE_UNASSIGNED;
    const txn = event.txn || "";
    const call = event.call || "";
    if (!sessions.has(session)) sessions.set(session, new Map());
    const txns = sessions.get(session)!;
    if (!txns.has(txn)) txns.set(txn, new Map());
    const calls = txns.get(txn)!;
    if (!calls.has(call)) calls.set(call, []);
    calls.get(call)!.push(event);
  }
  for (const [session, txns] of sessions) {
    rows.push({
      key: `s:${session}`, level: 0, kind: "session",
      label: session === ORACLE_UNASSIGNED ? ORACLE_UNASSIGNED : `Session ${oracleShortId(session)}`,
      detail: session === ORACLE_UNASSIGNED ? undefined : session
    });
    for (const [txn, calls] of txns) {
      rows.push({
        key: `t:${session}:${txn}`, level: 1, kind: "txn",
        label: txn ? `Transaction ${oracleShortId(txn)}` : "No transaction",
        detail: txn || undefined
      });
      for (const [call, steps] of calls) {
        rows.push({
          key: `c:${session}:${txn}:${call}`, level: 2, kind: "call",
          label: call ? `Call ${oracleShortId(call)}` : "No call",
          detail: call || undefined
        });
        for (const event of steps) {
          rows.push({ key: `e:${event.id}`, level: 3, kind: "step", label: event.ui_card, event });
        }
      }
    }
  }
  return rows;
}

function oracleSelectOpsEmptyKey(input: OpsEmptyInput): string | null {
  if (!input.readable) return "E3";
  if (input.sessions === 0) return "E7";
  if (input.filterActive && input.calls === 0) return "E5";
  if (input.calls === 0 && input.reportedOnly) return "E2";
  if (input.calls === 0) return "E1";
  if (!input.managedChrome) return "E6";
  if (input.capReached) return "E4";
  return null;
}

function oracleEstimateOpsRowHeight(row: OpsRow): number {
  if (row.kind === "step") return 96;
  return row.level === 0 ? 30 : 24;
}

// ── The matrix ───────────────────────────────────────────────────────────────────────────────

const ev = (overrides: Partial<OpsEventView> = {}): OpsEventView => makeOpsEvent("terminal", overrides);

const mergeCases: OpsEventView[][] = [
  [],
  [ev({ id: "only", seq: 1 })],
  // A late end replaces its earlier half, in either arrival order.
  [
    ev({ id: "e1", seq: 2, end_seq: 2, status: "ok", result_summary: "finished" }),
    ev({ id: "e1", seq: 1, status: "running" })
  ],
  [
    ev({ id: "e1", seq: 1, status: "running" }),
    ev({ id: "e1", seq: 2, end_seq: 2, status: "ok", result_summary: "finished" })
  ],
  // A half whose key falls short does not replace; equal keys replace with the later arrival.
  [ev({ id: "e1", seq: 1, status: "running" }), ev({ id: "e1", seq: 9, end_seq: 0, status: "failed", result_summary: "stale" })],
  [ev({ id: "e1", seq: 1, status: "running" }), ev({ id: "e1", seq: 1, status: "ok", result_summary: "later" })],
  // Three copies: the highest key stands whatever the arrival order.
  [
    ev({ id: "e1", seq: 1, status: "running", result_summary: "one" }),
    ev({ id: "e1", seq: 3, end_seq: 3, status: "ok", result_summary: "three" }),
    ev({ id: "e1", seq: 2, status: "failed", result_summary: "two" })
  ],
  // Rank (source_rank, then lifecycle) before seq; moment never crosses sources.
  [
    ev({ id: "a", seq: 9, source_rank: 1, lifecycle: "reported", at_ms: 0 }),
    ev({ id: "b", seq: 3, source_rank: 0, lifecycle: "reported", at_ms: 99_999 }),
    ev({ id: "c", seq: 1, lifecycle: "relayed", at_ms: 5 }),
    ev({ id: "d", seq: 1, lifecycle: "recorded", at_ms: 7 })
  ],
  // Null source_rank falls back to the lifecycle rank; unknown lifecycles rank last.
  [
    ev({ id: "p", seq: 1, source_rank: null as unknown as number, lifecycle: "reported", at_ms: 0 }),
    ev({ id: "q", seq: 1, lifecycle: "recorded", at_ms: 0 }),
    ev({ id: "r", seq: 1, lifecycle: "mystery" as OpsEventView["lifecycle"], at_ms: 0 })
  ],
  // Seq ties break on the moment; full ties fall to the id localeCompare at the seam.
  [
    ev({ id: "z", seq: 2, at_ms: 5 }),
    ev({ id: "y", seq: 2, at_ms: 5 }),
    ev({ id: "x", seq: 1, at_ms: 9 }),
    ev({ id: "w", seq: 2, at_ms: 1 })
  ],
  // Same moment, several sources: rank decides, seq inside a rank.
  [
    ev({ id: "s2", seq: 1, source_rank: 2, at_ms: 100 }),
    ev({ id: "s1b", seq: 2, source_rank: 1, at_ms: 100 }),
    ev({ id: "s1a", seq: 1, source_rank: 1, at_ms: 100 }),
    ev({ id: "s0", seq: 9, source_rank: 0, at_ms: 100 })
  ]
];

const groupCases: OpsEventView[][] = [
  [],
  [
    ev({ id: "a", session: "s1", txn: "t1", call: "c1" }),
    makeOpsEvent("file_op", { id: "b", session: "s1", txn: "t1", call: "c2" })
  ],
  [ev({ id: "a", session: undefined }), ev({ id: "b", session: undefined })],
  // Empty session folds into Unassigned; a session literally named Unassigned shares the group.
  [ev({ id: "a", session: "" }), ev({ id: "b", session: "Unassigned" }), ev({ id: "c", session: "real" })],
  [
    ev({
      id: "a",
      session: "session-0123456789abcdef0123456789abcdef",
      txn: "txn-0123456789abcdef0123456789abcdef",
      call: "call-0123456789abcdef0123456789abcdef"
    }),
    ev({ id: "b", session: "session-0123456789abcdef0123456789abcdef", txn: undefined, call: undefined })
  ],
  // Group order is the merged order's first sight, not input order.
  [
    ev({ id: "a", session: "second", seq: 9 }),
    ev({ id: "b", session: "first", seq: 1 }),
    ev({ id: "c", session: "second", seq: 10 })
  ],
  // Steps inside one call keep merged order even when inputs interleave sessions.
  [
    ev({ id: "a", session: "s1", txn: "t1", call: "c1", seq: 3 }),
    ev({ id: "x", session: "s2", txn: "t1", call: "c1", seq: 1 }),
    ev({ id: "b", session: "s1", txn: "t1", call: "c1", seq: 2 })
  ],
  // One event deduped away before grouping: the end half is the step that shows.
  [
    ev({ id: "e1", session: "s1", seq: 1, status: "running" }),
    ev({ id: "e1", session: "s1", seq: 2, end_seq: 2, status: "ok" })
  ]
];

const emptyBase: OpsEmptyInput = {
  readable: true,
  sessions: 1,
  calls: 1,
  reportedOnly: false,
  capReached: false,
  filterActive: false,
  managedChrome: true
};

const emptyCases: OpsEmptyInput[] = [
  emptyBase,
  { ...emptyBase, readable: false },
  { ...emptyBase, readable: false, sessions: 0, calls: 0 },
  { ...emptyBase, sessions: 0 },
  { ...emptyBase, sessions: 0, filterActive: true, calls: 0 },
  { ...emptyBase, filterActive: true, calls: 0, reportedOnly: true },
  { ...emptyBase, calls: 0, reportedOnly: true, managedChrome: false },
  { ...emptyBase, calls: 0 },
  { ...emptyBase, calls: 0, managedChrome: false },
  { ...emptyBase, managedChrome: false },
  { ...emptyBase, managedChrome: false, capReached: true },
  { ...emptyBase, capReached: true },
  { ...emptyBase, sessions: 2, calls: 5, capReached: true, filterActive: true }
];

const heightRows: OpsRow[] = [
  { key: "e:1", level: 3, kind: "step", label: "x" },
  { key: "s:1", level: 0, kind: "session", label: "x" },
  { key: "t:1", level: 1, kind: "txn", label: "x" },
  { key: "c:1", level: 2, kind: "call", label: "x" },
  { key: "e:odd", level: 0, kind: "step", label: "x" }
];

describe("the wasm ops merge decisions match the pre-migration TypeScript", () => {
  it.each(mergeCases.map((events, index) => [index, events] as const))("mergeOpsEvents case %s", (_index, events) => {
    expect(mergeOpsEvents(events)).toEqual(oracleMergeOpsEvents(events));
  });

  it.each(groupCases.map((events, index) => [index, events] as const))("groupOpsEvents case %s", (_index, events) => {
    expect(groupOpsEvents(events)).toEqual(oracleGroupOpsEvents(events));
  });

  it.each(emptyCases.map((input, index) => [index, input] as const))("selectOpsEmptyKey case %s", (_index, input) => {
    expect(selectOpsEmptyKey(input)).toBe(oracleSelectOpsEmptyKey(input));
  });

  it.each(heightRows.map((row, index) => [index, row] as const))("estimateOpsRowHeight case %s", (_index, row) => {
    expect(estimateOpsRowHeight(row)).toBe(oracleEstimateOpsRowHeight(row));
  });
});
