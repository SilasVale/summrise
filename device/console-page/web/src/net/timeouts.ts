/**
 * Every request deadline the page uses, in one place.
 *
 * **A DEADLINE IS A HANG DETECTOR, NOT A PERFORMANCE BUDGET.** A value here is not "how long this
 * ought to take" - it is "how long before we stop believing an answer will arrive". A slow machine
 * should still finish inside it; a socket that accepted the request and then went silent should not
 * hold a surface in "loading" forever. That is why the numbers are generous and why they are
 * bounded at all: the failure they prevent is an indefinite wait, not a slow one.
 *
 * **WHY ONE TABLE.** The page used to carry its deadlines one at a time: the boot's identity read
 * had a hard-coded 10 s, and every other request - the console API calls, the device-local panel
 * reads, the tool calls, the audit export - had none. One hung connection could keep a page
 * waiting with no sentence and no end, and no one place said what a request of a given kind was
 * allowed. Now the KIND decides, not the call site: a new call site states what it is doing and
 * inherits the policy, and this table is the only place a value changes.
 *
 * **A TIMEOUT IS NOT A CANCEL.** The guard below aborts the request with a
 * [`RequestTimeoutError`], so a caller can tell "the deadline fired" (report slow, retry a read)
 * from "the request was cancelled" (an `AbortError` from the caller's own signal or a navigation:
 * do nothing). Both end the fetch; only one is a fact about the network.
 *
 * **THE TEST TABLE IS SHORTER, NOT TIGHTER.** Under vitest every kind gets a much shorter deadline
 * (the same order as the waits a test already has), so a test that deliberately exercises a
 * timeout does not spend the runtime's seconds on it, while a test that is merely slow never trips
 * one. A test that wants the exact production number asserts the policy, not a wall clock.
 */

/** What a request is for. The deadline follows from this, not from the call site's mood. */
export type RequestKind = "bootstrap" | "read" | "write" | "long" | "stream";

/**
 * The deadline for each kind in the shipped page, in milliseconds; `null` means no deadline.
 *
 * The ordering is the policy: bootstrap ≥ write ≥ read for the ordinary deadlines, `long` above
 * them all because it is an operation ceiling rather than a budget, and a stream unbounded. Each
 * value is a hang detector first and a budget second, so the comments say what would be lost by
 * lowering it, not what would be faster.
 *
 * Exported for the policy test, which asserts these invariants on the shipped table rather than on
 * the scaled test one. Call sites read [`timeoutMs`], never a table.
 */
export const SHIPPED_TIMEOUT_MS: Readonly<Record<RequestKind, number | null>> = {
  /**
   * The reads the page cannot render without: the entry-identity document and the device-local
   * panel token's mint+redeem. The longest ordinary deadline, because these are the one group
   * that runs before anything is drawn and on the coldest path (a device just booted, a console
   * behind a proxy, a TLS handshake), and because giving up here means showing the operator a boot
   * failure rather than a retry button. It still bounds a dead door: 30 s of silence is an answer.
   */
  bootstrap: 30_000,
  /**
   * An ordinary console read: the fleet, the audit window, health, a device's sessions, the
   * journal. A read is safe to retry by hand, so a premature deadline costs a sentence, not a
   * write. 15 s is well past a relayed device read on a loaded machine and far below a wait
   * nobody would sit through.
   */
  read: 15_000,
  /**
   * A request that changes something. Longer than a read on purpose: a write cannot be retried
   * blindly - aborting one does not prove it did not happen - so the cost of an early deadline is
   * an unknown outcome the operator has to reconcile. 20 s gives the device room to answer while
   * still ending a hang. (Operations whose own work outlives this are `long`, not `write`.)
   */
  write: 20_000,
  /**
   * A bounded operation whose work IS the wait: a tool call through `/mcp`, `/api/local/mcp` or
   * `/api/group/mcp` (a run may execute for its own 10-minute ceiling - `runs.exec`'s max, mirrored
   * in runFormat.ts) and the audit export (a whole range's bytes). 650 s = the gateway's 630 s
   * ceiling plus 20 s for the answer to travel. It is also at or above the O10 caller floors
   * ([`MCP_CALLER_FLOOR_MS`]): the page is the outermost caller and must never abort before the
   * gateway and target have had their chance to answer. Not `null`: even a run has an end, and a
   * call that outlives its own ceiling is a hang.
   */
  long: 650_000,
  /**
   * An open connection: an SSE feed or a WebSocket. There is no answer to wait for, so a deadline
   * would only kill a healthy idle stream. Liveness is the reconnect logic's job (backoff, below),
   * not a request timer's.
   */
  stream: null
};

/**
 * The O10 caller deadline floors for MCP work, in milliseconds. The page is the outermost caller
 * of `/api/local/mcp` and `/api/group/mcp`; an abort below these values would end a request the
 * gateway (30 s / 60 s / 630 s) and target (25 s / 55 s / 625 s) and tool (20 s / 50 s / 620 s)
 * were still entitled to answer.
 *
 * Today every MCP call site uses `long` (650 s), which satisfies all three floors at once; if the
 * classes ever split, this is the floor table they split against, not a value to lower below.
 */
export const MCP_CALLER_FLOOR_MS = {
  nonTools: 35_000,
  toolsCall: 65_000,
  runs: 640_000
} as const;

/**
 * The same five kinds under vitest: short enough that a hanging await fails inside a test, long
 * enough that no test's own scheduling (the 250 ms poll tick, a 600 ms reconnect wait) turns into
 * a timeout. Same ordering as the shipped table, scaled down, so a policy assertion holds in
 * both modes.
 */
const TEST_TIMEOUTS: Readonly<Record<RequestKind, number | null>> = {
  bootstrap: 4_000,
  read: 1_000,
  write: 2_000,
  long: 8_000,
  stream: null
};

/** Vite's mode: `test` under vitest, `production` in the built page. */
const IN_TEST = import.meta.env.MODE === "test";

/** The active table: the shipped policy, or the scaled one under test. */
export const REQUEST_TIMEOUT_MS: Readonly<Record<RequestKind, number | null>> = IN_TEST
  ? TEST_TIMEOUTS
  : SHIPPED_TIMEOUT_MS;

/** The deadline for one kind, or `null` for no deadline. */
export function timeoutMs(kind: RequestKind): number | null {
  return REQUEST_TIMEOUT_MS[kind];
}

/**
 * The kind of a plain HTTP call by its method: a read unless the method changes state. Call sites
 * with a more specific purpose (`long` for a tool call or an export) name it themselves.
 */
export function requestKind(init: RequestInit = {}): RequestKind {
  const method = (init.method ?? "GET").toUpperCase();
  return method === "GET" || method === "HEAD" ? "read" : "write";
}

/**
 * The terminal stream's reconnect waits: the first retry is quick (a dropped socket is usually
 * back at once), later ones slower so a device that is down is not hammered. Delays, not
 * deadlines - the stream itself has none - which is why they live beside the stream policy
 * rather than in a component. The WebSocket frame relay's capped exponential backoff is
 * `frame.ts`'s (`RECONNECT_BASE_MS`/`RECONNECT_MAX_MS`), already named and tested there.
 */
export const STREAM_RECONNECT_FIRST_MS = 400;
export const STREAM_RECONNECT_MS = 1_500;

function span(ms: number): string {
  if (ms >= 60_000) {
    const minutes = Math.floor(ms / 60_000);
    const seconds = Math.round((ms % 60_000) / 1_000);
    return seconds === 0 ? `${minutes} minutes` : `${minutes} minutes ${seconds} seconds`;
  }
  return ms % 1_000 === 0 ? `${ms / 1_000} seconds` : `${(ms / 1_000).toFixed(1)} seconds`;
}

/**
 * The deadline fired: distinct from a cancel by type and by name.
 *
 * `name` is `"TimeoutError"` - the same name `AbortSignal.timeout()` uses - so code that only
 * inspects `error.name` (including code written against the platform's own timeout) classifies it
 * as a timeout rather than as a generic abort.
 */
export class RequestTimeoutError extends Error {
  constructor(
    readonly kind: RequestKind,
    readonly timeoutMs: number
  ) {
    super(`The ${kind} request did not answer within ${span(timeoutMs)}.`);
    this.name = "TimeoutError";
  }
}

function errorName(error: unknown): string | null {
  if (typeof error !== "object" || error === null) return null;
  const name = (error as { name?: unknown }).name;
  return typeof name === "string" ? name : null;
}

/**
 * True only for a deadline: this module's error, or a platform `TimeoutError` (a caller's own
 * `AbortSignal.timeout()`), never an `AbortError`.
 */
export function isRequestTimeout(error: unknown): error is RequestTimeoutError {
  return error instanceof RequestTimeoutError || errorName(error) === "TimeoutError";
}

/** True for a cancel: the caller's signal, a navigation, or a runtime's own abort. */
export function isAbortError(error: unknown): boolean {
  return errorName(error) === "AbortError";
}

/** The reason a caller's abort carries, with the platform's default when it names none. */
function abortReason(signal: AbortSignal): unknown {
  if (signal.reason !== undefined) return signal.reason;
  return typeof DOMException === "function"
    ? new DOMException("This operation was aborted", "AbortError")
    : Object.assign(new Error("This operation was aborted"), { name: "AbortError" });
}

/**
 * One request's signal and deadline.
 *
 * `signal` aborts when the caller's `signal` aborts (with the caller's reason) or when the kind's
 * deadline passes (with a [`RequestTimeoutError`]); `timedOut()` says which happened, and
 * `dispose()` clears the timer - always in a `finally`, so a response that arrived first leaves no
 * timer behind.
 */
export type RequestGuard = {
  /** The signal a fetch should carry; `undefined` when there is neither a deadline nor a caller signal. */
  signal: AbortSignal | undefined;
  /** True once the deadline - not the caller - ended the request. */
  timedOut: () => boolean;
  /** Clear the timer and stop listening on the caller's signal. */
  dispose: () => void;
};

/** The guard for one request of `kind`, forwarding an optional caller `signal`. */
export function guardRequest(kind: RequestKind, signal?: AbortSignal | null): RequestGuard {
  const ms = timeoutMs(kind);
  if (ms === null) {
    return { signal: signal ?? undefined, timedOut: () => false, dispose: () => {} };
  }
  const controller = new AbortController();
  let timedOut = false;
  const timer = setTimeout(() => {
    timedOut = true;
    controller.abort(new RequestTimeoutError(kind, ms));
  }, ms);
  const forward = () => controller.abort(abortReason(signal!));
  if (signal) {
    if (signal.aborted) forward();
    else signal.addEventListener("abort", forward, { once: true });
  }
  return {
    signal: controller.signal,
    timedOut: () => timedOut,
    dispose: () => {
      clearTimeout(timer);
      signal?.removeEventListener("abort", forward);
    }
  };
}

/**
 * `fetch` with the kind's deadline, rejecting with a [`RequestTimeoutError`] when it fires.
 *
 * The caller's `init.signal` is honoured (a cancel keeps its own reason and is never reported as
 * a timeout). A successful response disarms the deadline; a failure is classified by what ended
 * the request, not by the error a runtime happened to produce for an abort.
 */
export async function fetchWithTimeout(
  input: RequestInfo | URL,
  init: RequestInit = {},
  kind: RequestKind = "read"
): Promise<Response> {
  const guard = guardRequest(kind, init.signal);
  try {
    return await fetch(input, { ...init, signal: guard.signal });
  } catch (error) {
    // An abort may surface as the abort reason (our error), as the runtime's AbortError, or as a
    // network error the abort caused. Only a deadline that actually fired turns any of them into
    // a timeout; a caller's cancel keeps its own reason.
    if (guard.timedOut() && !isRequestTimeout(error)) {
      throw new RequestTimeoutError(kind, timeoutMs(kind) ?? 0);
    }
    throw error;
  } finally {
    guard.dispose();
  }
}
