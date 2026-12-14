import { describe, expect, it } from "vitest";
import { groupOpsEvents, mergeOpsEvents, selectOpsEmptyKey, virtualizeOpsRows, virtualizeOpsRowsByHeights } from "./opsMerge";
import { makeOpsEvent } from "./opsFixture";
import type { OpsEventView } from "./opsTypes";

describe("ops view helpers", () => {
  it("dedups by id and lets a late end replace its half in place", () => {
    const begin = makeOpsEvent("terminal", { id: "e1", seq: 1, status: "running" });
    const end: OpsEventView = { ...begin, status: "ok", seq: 2, end_seq: 2, result_summary: "finished" };
    const merged = mergeOpsEvents([end, begin]);
    expect(merged).toHaveLength(1);
    expect(merged[0].status).toBe("ok");
    expect(merged[0].result_summary).toBe("finished");
  });

  it("orders by source_rank then seq, never raw timestamp across sources", () => {
    const a = makeOpsEvent("terminal", { id: "a", seq: 9, source_rank: 1, at_ms: 0 });
    const b = makeOpsEvent("terminal", { id: "b", seq: 3, source_rank: 0, at_ms: 99_999 });
    expect(mergeOpsEvents([a, b]).map((event) => event.id)).toEqual(["b", "a"]);
  });

  it("groups session -> txn -> call -> step", () => {
    const rows = groupOpsEvents([
      makeOpsEvent("terminal", { id: "a", session: "s1", txn: "t1", call: "c1" }),
      makeOpsEvent("file_op", { id: "b", session: "s1", txn: "t1", call: "c2" })
    ]);
    expect(rows.map((row) => row.kind)).toEqual(["session", "txn", "call", "step", "call", "step"]);
    expect(rows.map((row) => row.level)).toEqual([0, 1, 2, 3, 2, 3]);
  });

  it("folds unassigned work into one collapsed session group", () => {
    const rows = groupOpsEvents([
      makeOpsEvent("terminal", { id: "a", session: undefined }),
      makeOpsEvent("file_op", { id: "b", session: undefined })
    ]);
    expect(rows.filter((row) => row.kind === "session")).toHaveLength(1);
    expect(rows[0].label).toBe("Unassigned");
  });

  it("labels groups with short ids and names the missing ones (O12)", () => {
    const session = "session-0123456789abcdef0123456789abcdef";
    const txn = "txn-0123456789abcdef0123456789abcdef";
    const call = "call-0123456789abcdef0123456789abcdef";
    const rows = groupOpsEvents([
      makeOpsEvent("terminal", { id: "a", session, txn, call }),
      makeOpsEvent("file_op", { id: "b", session, txn: undefined, call: undefined })
    ]);
    const group = (kind: string) => rows.find((row) => row.kind === kind)!;
    expect(group("session").label).toBe("Session session-…");
    expect(group("session").detail).toBe(session);
    expect(group("txn").label).toBe("Transaction txn-0123…");
    expect(group("call").label).toBe("Call call-012…");
    // A missing id is named, never printed as a raw placeholder.
    expect(rows.some((row) => row.label === "No transaction")).toBe(true);
    expect(rows.some((row) => row.label === "No call")).toBe(true);
    expect(rows.some((row) => row.label.includes("(no txn)"))).toBe(false);
    expect(rows.some((row) => row.label.includes("(no call)"))).toBe(false);
  });

  it("windows rows with overscan", () => {
    const rows = groupOpsEvents(Array.from({ length: 100 }, (_, i) =>
      makeOpsEvent("terminal", { id: `e${i}`, seq: i, call: `c${i}` })));
    const window = virtualizeOpsRows(rows, 280, 112, 28, 2);
    expect(window.total).toBe(rows.length);
    expect(window.start).toBe(8);
    expect(window.end).toBeLessThan(rows.length);
    expect(window.rows[0]).toBe(rows[window.start]);
  });

  it("selects only one of the closed seven empty keys", () => {
    const base = { readable: true, sessions: 1, calls: 1, reportedOnly: false, capReached: false, filterActive: false, managedChrome: true };
    expect(selectOpsEmptyKey(base)).toBeNull();
    expect(selectOpsEmptyKey({ ...base, readable: false })).toBe("E3");
    expect(selectOpsEmptyKey({ ...base, sessions: 0 })).toBe("E7");
    expect(selectOpsEmptyKey({ ...base, calls: 0 })).toBe("E1");
    expect(selectOpsEmptyKey({ ...base, calls: 0, reportedOnly: true })).toBe("E2");
    expect(selectOpsEmptyKey({ ...base, calls: 0, filterActive: true })).toBe("E5");
    expect(selectOpsEmptyKey({ ...base, managedChrome: false })).toBe("E6");
    expect(selectOpsEmptyKey({ ...base, capReached: true })).toBe("E4");
  });
});

describe("variable-height windowing", () => {
  it("uses measured heights so an expanded row shifts the window", () => {
    const rows = groupOpsEvents(Array.from({ length: 8 }, (_, i) =>
      makeOpsEvent("terminal", { id: `e${i}`, seq: i, session: "s1", txn: "t1", call: `c${i}` })));
    const normal = Object.fromEntries(rows.map((row) => [row.key, 28]));
    const expanded = { ...normal, "e:e0": 220 };

    const uniform = virtualizeOpsRowsByHeights(rows, 200, 80, normal, 40);
    const measured = virtualizeOpsRowsByHeights(rows, 200, 80, expanded, 40);
    expect(measured.topPx).not.toBe(uniform.topPx);
    expect(measured.start).toBeLessThan(uniform.start);
    expect(measured.rows.map((row) => row.key)).toContain("e:e0");
    expect(measured.bottomPx).toBeGreaterThanOrEqual(0);
  });

  it("keeps a wrapped summary in the window when its measured height grows", () => {
    const rows = groupOpsEvents(Array.from({ length: 6 }, (_, i) =>
      makeOpsEvent("terminal", { id: `e${i}`, seq: i, session: "s1", txn: "t1", call: `c${i}` })));
    const flat = Object.fromEntries(rows.map((row) => [row.key, 28]));
    const wrapped = { ...flat, "e:e2": 96 };
    const a = virtualizeOpsRowsByHeights(rows, 280, 60, flat, 40);
    const b = virtualizeOpsRowsByHeights(rows, 280, 60, wrapped, 40);
    expect(b.topPx).not.toBe(a.topPx);
    expect(b.rows.map((row) => row.key)).toContain("e:e2");
    expect(b.rows.map((row) => row.key)).toContain("e:e3");
  });
});
