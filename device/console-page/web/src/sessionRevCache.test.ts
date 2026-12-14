// RED tests for the rev-delta session-list client. The console's session list used to be read as a
// whole array on every refresh; a delta-capable server returns {rev, items, removed} when the client
// names the revision it last saw. These tests pin the client side of that contract.
import { describe, expect, it, vi } from "vitest";
import type { SessionListEntry } from "./sessionActivity";
import {
  loadSessionList,
  mergeSessionDelta,
  sessionListArgs,
  type SessionDelta,
  type SessionListCache
} from "./sessionRevCache";

function entry(id: string, startedAtMs: number): SessionListEntry {
  return { id, kind: "pty", started_at_ms: startedAtMs };
}

const A = entry("a", 100);
const B = entry("b", 200);
const C = entry("c", 300);

describe("rev-delta session list client", () => {
  it("merges a delta by id: updates in place, appends new rows, removes by id", () => {
    const base: SessionListCache = { rev: 10, items: [C, A, B] };
    const delta: SessionDelta = {
      rev: 11,
      items: [entry("b", 900), entry("d", 400)],
      removed: ["a"]
    };
    const merged = mergeSessionDelta(base, delta);
    expect(merged?.items.map((row) => row.id)).toEqual(["c", "b", "d"]);
    // An updated row carries the new content, not the cached copy.
    expect(merged?.items.find((row) => row.id === "b")?.started_at_ms).toBe(900);
    expect(merged?.rev).toBe(11);
    // The caller's cache is not mutated in place.
    expect(base.items.map((row) => row.id)).toEqual(["c", "a", "b"]);
  });

  it("sends sinceRev only when a revision is cached", () => {
    expect(sessionListArgs(null)).toEqual({});
    expect(sessionListArgs({ items: [A] })).toEqual({});
    expect(sessionListArgs({ rev: 42, items: [A] })).toEqual({ sinceRev: 42 });
  });

  it("ignores a stale or unknown rev and refetches the full list", async () => {
    const read = vi.fn(async (args: Record<string, unknown>) => {
      if (Object.keys(args).length === 0) return { items: [A, B] };
      return { stale: true, rev: String(args.sinceRev) };
    });
    const result = await loadSessionList(read, { rev: 7, items: [A] });
    expect(read).toHaveBeenCalledTimes(2);
    expect(read.mock.calls[0][0]).toEqual({ sinceRev: 7 });
    expect(read.mock.calls[1][0]).toEqual({});
    expect(result.refetched).toBe(true);
    expect(result.cache.rev).toBeUndefined();
    expect(result.items.map((row) => row.id)).toEqual(["a", "b"]);
  });

  it("reaches the same final list through a delta and through a full response", async () => {
    const base: SessionListCache = { rev: 10, items: [A, B] };
    const changedB = entry("b", 900);
    const finalRows = [changedB, C];
    const viaDelta = await loadSessionList(
      async () => ({ rev: 11, items: [changedB, C], removed: ["a"] }),
      { rev: 10, items: [A, B] }
    );
    const viaFull = await loadSessionList(async () => ({ items: finalRows, rev: 11 }), base);
    expect(viaDelta.refetched).toBe(false);
    expect(viaDelta.items).toEqual(viaFull.items);
    expect(viaDelta.cache.rev).toBe(viaFull.cache.rev);
  });

  it("accepts an old server's full array with no revision (feature detection)", async () => {
    const read = vi.fn(async () => [A, B]);
    const result = await loadSessionList(read, { rev: 10, items: [A] });
    expect(read).toHaveBeenCalledTimes(1);
    expect(result.cache.rev).toBeUndefined();
    expect(result.items.map((row) => row.id)).toEqual(["a", "b"]);
  });
});
