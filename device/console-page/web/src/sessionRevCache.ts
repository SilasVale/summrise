/**
 * Client side of the session-list revision delta.
 *
 * The full list is still the fallback: a server that does not know `sinceRev` ignores the additive
 * field and answers with the whole array, exactly as before. A server that does know it answers with
 * a bounded `{rev, items, removed}` delta against the revision the client last saw. The client never
 * trusts an answer it cannot pair with a cached revision: a stale/unknown rev is discarded and the
 * list is read again in full, so no row can be shown against a base the device no longer has.
 *
 * The decisions are Rust's (`session_*` in device/console-logic, via `./logic`); this module
 * keeps the public types and signatures, and the transport in `loadSessionList`.
 */
import type { SessionListEntry } from "./sessionActivity";
import {
  sessionListArgsDecision,
  sessionListInterpretDecision,
  sessionMergeDeltaDecision
} from "./logic";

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
  return sessionListArgsDecision(cache);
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
  return sessionMergeDeltaDecision(base, delta) as SessionListCache | null;
}

type Interpreted = {
  cache: SessionListCache;
  refetch: boolean;
};

/** Read one answer against a cache: full list, delta, or a miss that needs a full read. */
function interpret(cache: SessionListCache | null, answer: unknown): Interpreted {
  return sessionListInterpretDecision(cache, answer) as Interpreted;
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
