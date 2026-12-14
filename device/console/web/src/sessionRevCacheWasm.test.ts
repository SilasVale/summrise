// THE ORACLE FOR THE SESSION REVISION CACHE MIGRATION.
//
// `sessionRevCache.ts`'s request field, delta merge and answer reading now come from wasm
// (`session_*` in device/console-logic). This file keeps the pre-migration TypeScript verbatim
// as the oracle and asserts the migrated functions answer exactly the same: the args and the
// merge directly over a matrix, and `loadSessionList` over scripted transports (the read
// sequence and the failure sentence are the shell's, kept identical on both sides).
import { describe, expect, it } from "vitest";
import type { SessionListEntry } from "./sessionActivity";
import {
  loadSessionList,
  mergeSessionDelta,
  sessionListArgs,
  type SessionDelta,
  type SessionListCache
} from "./sessionRevCache";

// ── The pre-migration TypeScript, as the oracle ──────────────────────────────────────────────

function oracleSessionListArgs(cache: SessionListCache | null): Record<string, unknown> {
  return typeof cache?.rev === "number" && Number.isSafeInteger(cache.rev)
    ? { sinceRev: cache.rev }
    : {};
}

function oracleMergeSessionDelta(
  base: SessionListCache,
  delta: SessionDelta
): SessionListCache | null {
  if (
    typeof base.rev !== "number" ||
    !Number.isSafeInteger(base.rev) ||
    typeof delta.rev !== "number" ||
    !Number.isSafeInteger(delta.rev) ||
    !Array.isArray(delta.items) ||
    !Array.isArray(delta.removed)
  ) {
    return null;
  }
  const byId = new Map(base.items.map((row) => [row.id, row]));
  const changed = new Map(delta.items.map((row) => [row.id, row]));
  const removed = new Set(delta.removed);
  const items: SessionListEntry[] = [];
  for (const row of base.items) {
    if (removed.has(row.id)) continue;
    items.push(changed.get(row.id) ?? row);
    changed.delete(row.id);
  }
  for (const row of delta.items) {
    if (removed.has(row.id)) continue;
    if (!byId.has(row.id) || changed.has(row.id)) items.push(row);
    changed.delete(row.id);
  }
  return { rev: delta.rev, items };
}

type Interpreted = { cache: SessionListCache; refetch: boolean };

function oracleRowsOf(answer: unknown): SessionListEntry[] | null {
  return Array.isArray(answer)
    ? (answer as SessionListEntry[])
    : answer && typeof answer === "object" && Array.isArray((answer as { items?: unknown }).items)
      ? ((answer as { items: SessionListEntry[] }).items)
      : null;
}

function oracleInterpret(cache: SessionListCache | null, answer: unknown): Interpreted {
  const rows = oracleRowsOf(answer);
  if (answer && typeof answer === "object" && (answer as { stale?: unknown }).stale === true) {
    return { cache: cache ?? { items: [] }, refetch: true };
  }
  if (rows === null) return { cache: cache ?? { items: [] }, refetch: true };
  const record = answer as { rev?: unknown; removed?: unknown };
  if (Array.isArray(record.removed) && typeof record.rev === "number") {
    const merged = oracleMergeSessionDelta(cache ?? { items: [] }, record as SessionDelta);
    if (merged === null) return { cache: cache ?? { items: [] }, refetch: true };
    return { cache: merged, refetch: false };
  }
  const rev = typeof record.rev === "number" && Number.isSafeInteger(record.rev) ? record.rev : undefined;
  return { cache: { ...(rev !== undefined ? { rev } : {}), items: [...rows] }, refetch: false };
}

async function oracleLoadSessionList(
  read: (args: Record<string, unknown>) => Promise<unknown>,
  cache: SessionListCache | null
): Promise<{ cache: SessionListCache; items: SessionListEntry[]; refetched: boolean }> {
  const first = oracleInterpret(cache, await read(oracleSessionListArgs(cache)));
  if (!first.refetch) {
    return { cache: first.cache, items: first.cache.items, refetched: false };
  }
  const full = oracleInterpret(null, await read({}));
  if (full.refetch) throw new Error("the machine did not answer a session list");
  return { cache: full.cache, items: full.cache.items, refetched: true };
}

// ── The matrix ───────────────────────────────────────────────────────────────────────────────

function entry(id: string, startedAtMs = 100): SessionListEntry {
  return { id, kind: "pty", started_at_ms: startedAtMs };
}

const A = entry("a", 100);
const B = entry("b", 200);
const C = entry("c", 300);
const D = entry("d", 400);

const argsCaches: (SessionListCache | null)[] = [
  null,
  { items: [A] },
  { rev: 42, items: [A] },
  { rev: 0, items: [] },
  { rev: -7, items: [] },
  { rev: 1.5, items: [] },
  { rev: Number.NaN, items: [] },
  { rev: Number.POSITIVE_INFINITY, items: [] },
  { rev: 9007199254740991, items: [] },
  { rev: 9007199254740992, items: [] },
  { rev: "42" as unknown as number, items: [] }
];

const mergeCases: { base: SessionListCache; delta: SessionDelta }[] = [
  {
    base: { rev: 10, items: [C, A, B] },
    delta: { rev: 11, items: [entry("b", 900), D], removed: ["a"] }
  },
  { base: { rev: 10, items: [A, B] }, delta: { rev: 11, items: [], removed: [] } },
  { base: { rev: 10, items: [A, B] }, delta: { rev: 11, items: [], removed: ["a", "b"] } },
  { base: { rev: 10, items: [A] }, delta: { rev: 11, items: [], removed: ["ghost"] } },
  {
    base: { rev: 10, items: [A, B, C] },
    delta: { rev: 11, items: [entry("c", 901), entry("a", 901), D], removed: [] }
  },
  {
    base: { rev: 10, items: [A, B] },
    delta: { rev: 11, items: [entry("b", 900)], removed: ["b"] }
  },
  // A new id arriving twice in the delta appends twice, in delta order.
  {
    base: { rev: 1, items: [A] },
    delta: { rev: 2, items: [entry("n", 1), entry("n", 2)], removed: [] }
  },
  // The delta's last copy of a cached id is the update that lands in place.
  {
    base: { rev: 1, items: [A] },
    delta: { rev: 2, items: [entry("a", 2), entry("a", 3)], removed: [] }
  },
  // A cached id listed twice is walked twice, the update consumed by the first walk.
  {
    base: { rev: 1, items: [A, entry("a", 9)] },
    delta: { rev: 2, items: [entry("a", 2), entry("a", 3)], removed: [] }
  },
  // Boundary revisions pair; unsafe and fractional ones do not.
  { base: { rev: 9007199254740991, items: [A] }, delta: { rev: 9007199254740991, items: [B], removed: [] } },
  { base: { rev: 1.5, items: [A] }, delta: { rev: 2, items: [B], removed: [] } },
  { base: { items: [A] }, delta: { rev: 2, items: [B], removed: [] } },
  { base: { rev: 1, items: [A] }, delta: { rev: 9007199254740992, items: [B], removed: [] } },
  {
    base: { rev: 1, items: [A] },
    delta: { rev: 2, items: {} as unknown as SessionListEntry[], removed: [] }
  },
  {
    base: { rev: 1, items: [A] },
    delta: { rev: 2, items: [B], removed: "a" as unknown as string[] }
  }
];

type LoadOutcome =
  | { ok: true; result: Awaited<ReturnType<typeof loadSessionList>>; calls: Record<string, unknown>[] }
  | { ok: false; message: string; calls: Record<string, unknown>[] };

async function runLoad(
  load: typeof loadSessionList,
  cache: SessionListCache | null,
  answers: unknown[]
): Promise<LoadOutcome> {
  const calls: Record<string, unknown>[] = [];
  const queue = [...answers];
  const read = async (args: Record<string, unknown>) => {
    calls.push(args);
    return queue.shift();
  };
  try {
    return { ok: true, result: await load(read, cache), calls };
  } catch (error) {
    return { ok: false, message: error instanceof Error ? error.message : String(error), calls };
  }
}

const loadCases: { cache: SessionListCache | null; answers: unknown[] }[] = [
  // Delta merges in one call.
  { cache: { rev: 10, items: [A, B] }, answers: [{ rev: 11, items: [entry("b", 900), C], removed: ["a"] }] },
  // Stale: full refetch, second answer has no revision to keep.
  { cache: { rev: 7, items: [A] }, answers: [{ stale: true, rev: "7" }, { items: [A, B] }] },
  // Stale beats carried rows; the full answer's safe revision is kept.
  { cache: { rev: 7, items: [A] }, answers: [{ stale: true, items: [D] }, { items: [A, B], rev: 3 }] },
  // Garbage, then a bare array.
  { cache: { rev: 7, items: [A] }, answers: [42, [A, B]] },
  // Garbage twice: the failure sentence.
  { cache: { rev: 7, items: [A] }, answers: [42, { nope: true }] },
  // Delta-shaped answer with no cached revision to pair: refetch.
  { cache: null, answers: [{ rev: 11, items: [B], removed: [] }, [A, C]] },
  // Fractional-rev delta misses rather than replacing; full answer keeps no rev.
  { cache: { rev: 10, items: [A] }, answers: [{ rev: 1.5, items: [B], removed: [] }, { items: [C] }] },
  // Full object list with a fractional rev drops the rev, one call.
  { cache: { rev: 10, items: [A] }, answers: [{ items: [B, C], rev: 1.5 }] },
  // Full object list with a safe rev keeps it.
  { cache: { rev: 10, items: [A] }, answers: [{ items: [B, C], rev: 11 }] },
  // Old server's bare array: rev dropped.
  { cache: { rev: 10, items: [A] }, answers: [[A, B]] },
  // Empty delta against a paired cache: one call, same rows, new rev.
  { cache: { rev: 10, items: [A, B] }, answers: [{ rev: 12, items: [], removed: [] }] },
  // No cache at all, full answer first try.
  { cache: null, answers: [{ items: [A], rev: 5 }] }
];

describe("the wasm session revision cache matches the pre-migration TypeScript", () => {
  it.each(argsCaches.map((cache, index) => [index, cache] as const))("sessionListArgs case %s", (_index, cache) => {
    expect(sessionListArgs(cache)).toEqual(oracleSessionListArgs(cache));
  });

  it.each(mergeCases.map((pair, index) => [index, pair] as const))("mergeSessionDelta case %s", (_index, pair) => {
    expect(mergeSessionDelta(pair.base, pair.delta)).toEqual(oracleMergeSessionDelta(pair.base, pair.delta));
  });

  it.each(loadCases.map((scenario, index) => [index, scenario] as const))("loadSessionList case %s", async (_index, scenario) => {
    const migrated = await runLoad(loadSessionList, scenario.cache, scenario.answers);
    const oracle = await runLoad(oracleLoadSessionList as typeof loadSessionList, scenario.cache, scenario.answers);
    expect(migrated).toEqual(oracle);
  });
});
