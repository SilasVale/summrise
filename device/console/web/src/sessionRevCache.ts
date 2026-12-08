/**
 * Client side of the session-list revision delta.
 *
 * The full list is still the fallback: a server that does not know `sinceRev` ignores the additive
 * field and answers with the whole array, exactly as before. A server that does know it answers with
 * a bounded `{rev, items, removed}` delta against the revision the client last saw. The client never
 * trusts an answer it cannot pair with a cached revision: a stale/unknown rev is discarded and the
 * list is read again in full, so no row can be shown against a base the device no longer has.
 */
import type { SessionListEntry } from "./sessionActivity";

export type SessionListCache = {
  rev?: number;
  items: SessionListEntry[];
};

export type SessionDelta = {
  rev: number;
  items: SessionListEntry[];
  removed: string[];
};

export type SessionListAnswer =
  | SessionListEntry[]
  | { items: SessionListEntry[]; rev?: number }
  | SessionDelta
  | { stale: true; rev?: unknown };

/** The additive request field: absent until this client has a revision to name. */
export function sessionListArgs(cache: SessionListCache | null): Record<string, unknown> {
  return typeof cache?.rev === "number" && Number.isSafeInteger(cache.rev)
    ? { sinceRev: cache.rev }
    : {};
}

/**
 * Merge a delta into the cached list, by session id, preserving the cached order.
 *
 * An updated row replaces its cached copy in place; a new row is appended in the delta's order;
 * removed ids are dropped afterwards. Returns null when the delta cannot be paired with the base
 * (no base revision, or a revision the device did not issue), which the caller treats as a miss.
 */
export function mergeSessionDelta(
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

type Interpreted = {
  cache: SessionListCache;
  refetch: boolean;
};

function rowsOf(answer: unknown): SessionListEntry[] | null {
  return Array.isArray(answer)
    ? (answer as SessionListEntry[])
    : answer && typeof answer === "object" && Array.isArray((answer as { items?: unknown }).items)
      ? ((answer as { items: SessionListEntry[] }).items)
      : null;
}

/** Read one answer against a cache: full list, delta, or a miss that needs a full read. */
function interpret(cache: SessionListCache | null, answer: unknown): Interpreted {
  const rows = rowsOf(answer);
  if (answer && typeof answer === "object" && (answer as { stale?: unknown }).stale === true) {
    return { cache: cache ?? { items: [] }, refetch: true };
  }
  if (rows === null) return { cache: cache ?? { items: [] }, refetch: true };
  const record = answer as { rev?: unknown; removed?: unknown };
  if (Array.isArray(record.removed) && typeof record.rev === "number") {
    const merged = mergeSessionDelta(cache ?? { items: [] }, record as SessionDelta);
    if (merged === null) return { cache: cache ?? { items: [] }, refetch: true };
    return { cache: merged, refetch: false };
  }
  // Old servers answer a bare array; delta-capable servers answer {items, rev} for a full list.
  const rev = typeof record.rev === "number" && Number.isSafeInteger(record.rev) ? record.rev : undefined;
  return { cache: { ...(rev !== undefined ? { rev } : {}), items: [...rows] }, refetch: false };
}

/**
 * Read the session list once, with a second full read when the server cannot use the cached rev.
 * `read` is the transport (the console's `terminal.list` call); it receives only the additive
 * request field, so an old device sees the same call it always did.
 */
export async function loadSessionList(
  read: (args: Record<string, unknown>) => Promise<unknown>,
  cache: SessionListCache | null
): Promise<{ cache: SessionListCache; items: SessionListEntry[]; refetched: boolean }> {
  const first = interpret(cache, await read(sessionListArgs(cache)));
  if (!first.refetch) {
    return { cache: first.cache, items: first.cache.items, refetched: false };
  }
  const full = interpret(null, await read({}));
  if (full.refetch) throw new Error("the machine did not answer a session list");
  return { cache: full.cache, items: full.cache.items, refetched: true };
}
