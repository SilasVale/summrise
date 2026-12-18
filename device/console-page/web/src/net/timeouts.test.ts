import { afterEach, describe, expect, it, vi } from "vitest";
import {
  MCP_CALLER_FLOOR_MS,
  REQUEST_TIMEOUT_MS,
  RequestTimeoutError,
  SHIPPED_TIMEOUT_MS,
  fetchWithTimeout,
  guardRequest,
  isAbortError,
  isRequestTimeout,
  requestKind,
  timeoutMs
} from "./timeouts";

// The deadline test uses fake timers: the test table is already short, and advancing a fake clock
// costs nothing at all, so this suite never waits for a timeout it is proving.
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("the timeout policy", () => {
  it("orders the shipped kinds and leaves a stream without a deadline", () => {
    expect(SHIPPED_TIMEOUT_MS.read).toBeGreaterThan(0);
    expect(SHIPPED_TIMEOUT_MS.write!).toBeGreaterThan(SHIPPED_TIMEOUT_MS.read!);
    expect(SHIPPED_TIMEOUT_MS.bootstrap!).toBeGreaterThanOrEqual(SHIPPED_TIMEOUT_MS.write!);
    // `long` is an operation ceiling: it must outlast runs.exec's own 600 s maximum.
    expect(SHIPPED_TIMEOUT_MS.long!).toBeGreaterThan(600_000);
    // An open connection has nothing to wait for; a deadline would kill a healthy idle stream.
    expect(SHIPPED_TIMEOUT_MS.stream).toBeNull();
  });

  it("runs the short table under vitest, not the shipped one", () => {
    // The suite's own waits are hundreds of milliseconds; the test deadlines are short but above
    // them, so no ordinary test trips one while a timeout test does not wait seconds for it.
    expect(REQUEST_TIMEOUT_MS).not.toBe(SHIPPED_TIMEOUT_MS);
    for (const kind of ["bootstrap", "read", "write", "long"] as const) {
      expect(timeoutMs(kind)).toBeLessThanOrEqual(8_000);
      expect(timeoutMs(kind)!).toBeLessThan(SHIPPED_TIMEOUT_MS[kind]!);
    }
    expect(timeoutMs("stream")).toBeNull();
  });

  it("keeps the shipped caller deadline above every O10 MCP floor", () => {
    // The page is the outermost caller of /api/local/mcp and /api/group/mcp: it must not abort a
    // request the gateway (30/60/630 s) and target (25/55/625 s) are still allowed to answer.
    expect(MCP_CALLER_FLOOR_MS.nonTools).toBeGreaterThanOrEqual(35_000);
    expect(MCP_CALLER_FLOOR_MS.toolsCall).toBeGreaterThanOrEqual(65_000);
    expect(MCP_CALLER_FLOOR_MS.runs).toBeGreaterThanOrEqual(640_000);
    expect(SHIPPED_TIMEOUT_MS.long!).toBeGreaterThanOrEqual(MCP_CALLER_FLOOR_MS.runs);
    expect(SHIPPED_TIMEOUT_MS.long!).toBeGreaterThanOrEqual(MCP_CALLER_FLOOR_MS.toolsCall);
    expect(SHIPPED_TIMEOUT_MS.long!).toBeGreaterThanOrEqual(MCP_CALLER_FLOOR_MS.nonTools);
    expect(SHIPPED_TIMEOUT_MS.long!).toBeGreaterThan(630_000);
    // Non-MCP calls keep their 2.2.0 bounds.
    expect(SHIPPED_TIMEOUT_MS.read).toBe(15_000);
    expect(SHIPPED_TIMEOUT_MS.write).toBe(20_000);
    expect(SHIPPED_TIMEOUT_MS.bootstrap).toBe(30_000);
  });
});

describe("requestKind", () => {
  it("reads a method that changes nothing as a read and every other method as a write", () => {
    expect(requestKind()).toBe("read");
    expect(requestKind({ method: "GET" })).toBe("read");
    expect(requestKind({ method: "HEAD" })).toBe("read");
    expect(requestKind({ method: "POST" })).toBe("write");
    expect(requestKind({ method: "delete" })).toBe("write");
    expect(requestKind({ method: "PUT" })).toBe("write");
  });
});

describe("guardRequest", () => {
  it("aborts on the deadline and says the deadline did it", () => {
    vi.useFakeTimers();
    const guard = guardRequest("read");
    expect(guard.signal?.aborted).toBe(false);
    expect(guard.timedOut()).toBe(false);
    vi.advanceTimersByTime(timeoutMs("read")!);
    expect(guard.timedOut()).toBe(true);
    expect(guard.signal?.aborted).toBe(true);
    expect(isRequestTimeout(guard.signal?.reason)).toBe(true);
    guard.dispose();
  });

  it("forwards the caller's cancel with the caller's reason", () => {
    const caller = new AbortController();
    const guard = guardRequest("read", caller.signal);
    caller.abort();
    expect(guard.timedOut()).toBe(false);
    expect(guard.signal?.aborted).toBe(true);
    expect(isAbortError(guard.signal?.reason)).toBe(true);
    guard.dispose();
  });

  it("is inert for a stream and keeps the caller's signal", () => {
    const caller = new AbortController();
    const guard = guardRequest("stream", caller.signal);
    expect(guard.signal).toBe(caller.signal);
    expect(guard.timedOut()).toBe(false);
    guard.dispose();
  });

  it("leaves no timer behind after dispose", () => {
    vi.useFakeTimers();
    const guard = guardRequest("write");
    expect(vi.getTimerCount()).toBe(1);
    guard.dispose();
    expect(vi.getTimerCount()).toBe(0);
    vi.advanceTimersByTime(timeoutMs("write")! * 2);
    expect(guard.timedOut()).toBe(false);
    expect(guard.signal?.aborted).toBe(false);
  });
});

describe("fetchWithTimeout", () => {
  const response = { ok: true, status: 200 } as Response;

  it("returns an answer that arrived in time and disarms the deadline", async () => {
    vi.useFakeTimers();
    vi.stubGlobal("fetch", vi.fn(async () => response));
    await expect(fetchWithTimeout("/fast", {}, "read")).resolves.toBe(response);
    expect(vi.getTimerCount()).toBe(0);
    vi.advanceTimersByTime(timeoutMs("read")! * 2);
  });

  it("rejects with a RequestTimeoutError, distinct from a cancel", async () => {
    vi.useFakeTimers();
    vi.stubGlobal(
      "fetch",
      vi.fn(
        (_input: RequestInfo | URL, init?: RequestInit) =>
          new Promise<Response>((_resolve, reject) => {
            init?.signal?.addEventListener("abort", () => reject(init.signal!.reason));
          })
      )
    );
    const pending = fetchWithTimeout("/slow", {}, "read");
    const assertion = expect(pending).rejects.toBeInstanceOf(RequestTimeoutError);
    await vi.advanceTimersByTimeAsync(timeoutMs("read")!);
    await assertion;
    await expect(pending).rejects.toSatisfy(isRequestTimeout);
  });

  it("keeps a caller's cancel an AbortError, never a timeout", async () => {
    vi.useFakeTimers();
    vi.stubGlobal(
      "fetch",
      vi.fn(
        (_input: RequestInfo | URL, init?: RequestInit) =>
          new Promise<Response>((_resolve, reject) => {
            init?.signal?.addEventListener("abort", () => reject(init.signal!.reason));
          })
      )
    );
    const caller = new AbortController();
    const pending = fetchWithTimeout("/slow", { signal: caller.signal }, "read");
    caller.abort();
    await expect(pending).rejects.toSatisfy(isAbortError);
    await expect(pending).rejects.not.toSatisfy(isRequestTimeout);
    // The deadline was cleared with the cancel: advancing past it changes nothing.
    await vi.advanceTimersByTimeAsync(timeoutMs("read")! * 2);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("normalizes a runtime's abort-shaped timeout error into the timeout type", async () => {
    vi.useFakeTimers();
    vi.stubGlobal(
      "fetch",
      vi.fn(
        (_input: RequestInfo | URL, init?: RequestInit) =>
          new Promise<Response>((_resolve, reject) => {
            // A runtime that answers an abort with its own AbortError rather than the reason.
            init?.signal?.addEventListener("abort", () =>
              reject(new DOMException("This operation was aborted", "AbortError"))
            );
          })
      )
    );
    const pending = fetchWithTimeout("/slow", {}, "write");
    const assertion = expect(pending).rejects.toSatisfy(isRequestTimeout);
    await vi.advanceTimersByTimeAsync(timeoutMs("write")!);
    await assertion;
  });
});

describe("classification", () => {
  it("reads a platform TimeoutError as a timeout and an AbortError as a cancel", () => {
    expect(isRequestTimeout(new RequestTimeoutError("read", 1_000))).toBe(true);
    expect(isRequestTimeout(new DOMException("timed out", "TimeoutError"))).toBe(true);
    expect(isRequestTimeout(new DOMException("aborted", "AbortError"))).toBe(false);
    expect(isAbortError(new DOMException("aborted", "AbortError"))).toBe(true);
    expect(isAbortError(new RequestTimeoutError("read", 1_000))).toBe(false);
    expect(isRequestTimeout(new Error("network"))).toBe(false);
    expect(isAbortError(undefined)).toBe(false);
  });

  it("spells the deadline in the error's sentence", () => {
    expect(new RequestTimeoutError("read", 15_000).message).toBe(
      "The read request did not answer within 15 seconds."
    );
    expect(new RequestTimeoutError("long", 630_000).message).toBe(
      "The long request did not answer within 10 minutes 30 seconds."
    );
    expect(new RequestTimeoutError("bootstrap", 30_000).name).toBe("TimeoutError");
  });
});
