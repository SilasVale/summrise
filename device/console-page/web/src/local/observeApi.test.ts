import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { EventSourceLike } from "../liveActivity";
import {
  observeUrl,
  openObserve,
  parseObserveApproval,
  parseObserveEnd,
  parseObserveFrame,
  parseObserveLagged,
  parseObserveReady,
  parseObserveSessionEnd
} from "./observeApi";

class FakeSource implements EventSourceLike {
  static instances: FakeSource[] = [];
  listeners = new Map<string, (event: MessageEvent) => void>();
  closed = false;
  onerror: ((event: Event) => void) | null = null;
  constructor(public url: string) {
    FakeSource.instances.push(this);
  }
  addEventListener(type: string, listener: (event: MessageEvent) => void) {
    this.listeners.set(type, listener);
  }
  close() {
    this.closed = true;
  }
  emit(type: string, data: unknown) {
    this.listeners.get(type)?.({ data: typeof data === "string" ? data : JSON.stringify(data) } as MessageEvent);
  }
  fail() {
    this.onerror?.(new Event("error"));
  }
}

const ready = {
  source: "local",
  device_id: "dev-1",
  task_id: "task-1",
  state: "running",
  paused: false,
  sessions: [{ session_id: "term-1", kind: "terminal", tool: "terminal.create", call: "tr-1", client: "dsh", state: "running" }],
  pending_approvals: 1,
  fps: 2,
  max_frame_bytes: 524_288
};

beforeEach(() => {
  FakeSource.instances = [];
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("observation stream URLs (same-origin GET, no credentials)", () => {
  it("builds local and remote observe URLs with encoded task/session/device", () => {
    expect(observeUrl({ taskId: "task-1" })).toBe("/api/local/observe?task=task-1");
    expect(observeUrl({ taskId: "task 1", session: "term:1" })).toBe("/api/local/observe?task=task%201&session=term%3A1");
    expect(observeUrl({ taskId: "task-1", session: "term-1", groupDevice: "dev/2" })).toBe("/api/group/observe?device=dev%2F2&task=task-1&session=term-1");
    expect(observeUrl({ taskId: "task-1", groupDevice: "dev-2" })).toBe("/api/group/observe?device=dev-2&task=task-1");
    // Remote discovery: the group push stream without a task filter.
    expect(observeUrl({ groupDevice: "dev-2" })).toBe("/api/group/observe?device=dev-2");
  });

  it("never targets /mcp/all or /api/local/mcp and never opens a second stream for one task", () => {
    const urls: string[] = [];
    openObserve({ taskId: "task-1", handlers: {}, eventSourceFactory: (url) => (urls.push(url), new FakeSource(url)) });
    expect(urls).toEqual(["/api/local/observe?task=task-1"]);
    expect(urls.join(" ")).not.toMatch(/\/mcp/);
  });
});

describe("observe event parsing", () => {
  it("parses ready, frame (text/image/run), approval, session_end, lagged and end", () => {
    const parsedReady = parseObserveReady(ready)!;
    expect(parsedReady).toMatchObject({ source: "local", deviceId: "dev-1", taskId: "task-1", state: "running", paused: false, pendingApprovals: 1, fps: 2, maxFrameBytes: 524_288 });
    expect(parsedReady.sessions).toEqual([{ sessionId: "term-1", kind: "terminal", tool: "terminal.create", call: "tr-1", client: "dsh", state: "running" }]);

    const text = parseObserveFrame({ task_id: "task-1", session_id: "term-1", kind: "terminal", tool: "terminal.write", call: "tr-1", state: "running", seq: 4, at_ms: 1_000, frame: { format: "text", text: "hello\n", lines: 12, bytes: 100, truncated: false } })!;
    expect(text).toMatchObject({ sessionId: "term-1", seq: 4, atMs: 1_000, kind: "terminal" });
    expect(text.frame).toEqual({ format: "text", text: "hello\n", lines: 12, bytes: 100, truncated: false });

    const image = parseObserveFrame({ session_id: "browser:1", kind: "browser", frame: { format: "image", mime: "image/jpeg", data: "AAAA", width: 640, height: 400, bytes: 123, stream: "s1" } })!;
    expect(image.frame).toMatchObject({ format: "image", mime: "image/jpeg", data: "AAAA", width: 640, height: 400 });

    const run = parseObserveFrame({ session_id: "run-1", kind: "run", frame: { format: "text", run_id: "r1", run_state: "running", tail: "out", bytes: 3 } })!;
    expect(run.frame).toMatchObject({ format: "text", runId: "r1", runState: "running", tail: "out" });
    expect(parseObserveFrame({ tool: "x" })).toBeNull();

    expect(parseObserveApproval({ task_id: "task-1", call: "tr-1", tool: "runs.exec", args_summary: "cmd=ls", state: "pending", expires_at_ms: 500 })).toEqual({ taskId: "task-1", sessionId: null, call: "tr-1", tool: "runs.exec", argsSummary: "cmd=ls", state: "pending", expiresAtMs: 500 });
    expect(parseObserveApproval({ state: "bogus" })!.state).toBe("pending");
    expect(parseObserveSessionEnd({ task_id: "task-1", session_id: "term-1", reason: "closed" })).toEqual({ taskId: "task-1", sessionId: "term-1", reason: "closed" });
    expect(parseObserveSessionEnd({ reason: "closed" })).toBeNull();
    expect(parseObserveLagged({ dropped: 3, task_id: "task-1" })).toEqual({ dropped: 3, taskId: "task-1" });
    expect(parseObserveLagged({ dropped: -2 })).toEqual({ dropped: 0, taskId: null });
    expect(parseObserveEnd({ reason: "task_ended", task_id: "task-1" })).toEqual({ reason: "task_ended", taskId: "task-1" });
    expect(parseObserveEnd(null)).toEqual({ reason: "unknown", taskId: null });
  });
});

describe("observe reconnect discipline", () => {
  it("delivers ready/frame/approval/session_end/lagged and ignores unknown or malformed events", () => {
    const handlers = {
      onReady: vi.fn(),
      onFrame: vi.fn(),
      onApproval: vi.fn(),
      onSessionEnd: vi.fn(),
      onLagged: vi.fn(),
      onEnd: vi.fn(),
      onError: vi.fn(),
      onReconnect: vi.fn()
    };
    openObserve({ taskId: "task-1", handlers, eventSourceFactory: (url) => new FakeSource(url) });
    const source = FakeSource.instances[0]!;
    source.emit("observe.ready", ready);
    source.emit("observe.frame", { session_id: "term-1", seq: 1, frame: { format: "text", text: "x" } });
    source.emit("observe.approval", { task_id: "task-1", call: "tr-1", state: "pending", expires_at_ms: 100 });
    source.emit("observe.session_end", { session_id: "term-1", reason: "closed" });
    source.emit("observe.lagged", { dropped: 2 });
    source.emit("observe.unknown", { nope: true });
    source.emit("observe.frame", "not json");
    source.emit("observe.frame", { no_session: true });
    expect(handlers.onReady).toHaveBeenCalledTimes(1);
    expect(handlers.onFrame).toHaveBeenCalledTimes(1);
    expect(handlers.onApproval).toHaveBeenCalledWith({ taskId: "task-1", sessionId: null, call: "tr-1", tool: "", argsSummary: "", state: "pending", expiresAtMs: 100 });
    expect(handlers.onSessionEnd).toHaveBeenCalledWith({ taskId: null, sessionId: "term-1", reason: "closed" });
    expect(handlers.onLagged).toHaveBeenCalledWith({ dropped: 2, taskId: null });
    expect(handlers.onEnd).not.toHaveBeenCalled();
    expect(handlers.onError).not.toHaveBeenCalled();
  });

  it("ends the stream on observe.end and does not reconnect", () => {
    const handlers = { onEnd: vi.fn(), onError: vi.fn(), onReconnect: vi.fn() };
    openObserve({ taskId: "task-1", handlers, eventSourceFactory: (url) => new FakeSource(url) });
    const source = FakeSource.instances[0]!;
    source.emit("observe.end", { reason: "task_handed_over" });
    expect(handlers.onEnd).toHaveBeenCalledWith({ reason: "task_handed_over", taskId: null });
    expect(source.closed).toBe(true);
    source.fail();
    vi.advanceTimersByTime(60_000);
    expect(FakeSource.instances).toHaveLength(1);
    expect(handlers.onReconnect).not.toHaveBeenCalled();
    expect(handlers.onError).not.toHaveBeenCalled();
  });

  it("reconnects on transport error with 1/2/4/8/15 s backoff + jitter, resetting after ready", () => {
    const handlers = { onReady: vi.fn(), onError: vi.fn(), onReconnect: vi.fn() };
    const feed = openObserve({ taskId: "task-1", handlers, eventSourceFactory: (url) => new FakeSource(url), rng: () => 0 });
    const first = FakeSource.instances[0]!;
    first.fail();
    expect(first.closed).toBe(true);
    expect(handlers.onError).toHaveBeenCalledWith({ kind: "transport", attempt: 0 });
    expect(handlers.onReconnect).toHaveBeenLastCalledWith(0, 1_000);
    vi.advanceTimersByTime(999);
    expect(FakeSource.instances).toHaveLength(1);
    vi.advanceTimersByTime(1);
    expect(FakeSource.instances).toHaveLength(2);
    expect(FakeSource.instances[1]!.url).toBe("/api/local/observe?task=task-1");

    // A second transport error before ready backs off to 2 s.
    FakeSource.instances[1]!.fail();
    expect(handlers.onReconnect).toHaveBeenLastCalledWith(1, 2_000);
    vi.advanceTimersByTime(2_000);
    expect(FakeSource.instances).toHaveLength(3);
    const third = FakeSource.instances[2]!;
    third.emit("observe.ready", ready);
    expect(handlers.onReady).toHaveBeenCalledTimes(1);

    // Ready resets the attempt counter: the next error waits 1 s again.
    third.fail();
    expect(handlers.onReconnect).toHaveBeenLastCalledWith(0, 1_000);
    vi.advanceTimersByTime(1_000);
    expect(FakeSource.instances).toHaveLength(4);
    // And the backoff climbs through 4 s / 8 s / 15 s.
    FakeSource.instances[3]!.fail();
    expect(handlers.onReconnect).toHaveBeenLastCalledWith(1, 2_000);
    vi.advanceTimersByTime(2_000);
    FakeSource.instances[4]!.fail();
    expect(handlers.onReconnect).toHaveBeenLastCalledWith(2, 4_000);
    vi.advanceTimersByTime(4_000);
    FakeSource.instances[5]!.fail();
    expect(handlers.onReconnect).toHaveBeenLastCalledWith(3, 8_000);
    vi.advanceTimersByTime(8_000);
    FakeSource.instances[6]!.fail();
    expect(handlers.onReconnect).toHaveBeenLastCalledWith(4, 15_000);
    vi.advanceTimersByTime(15_000);
    expect(FakeSource.instances).toHaveLength(8);
    feed?.close();
  });

  it("close() ends the stream and cancels a pending retry", () => {
    const handlers = { onError: vi.fn(), onReconnect: vi.fn() };
    const feed = openObserve({ taskId: "task-1", handlers, eventSourceFactory: (url) => new FakeSource(url), rng: () => 0 })!;
    const source = FakeSource.instances[0]!;
    source.fail();
    feed.close();
    vi.advanceTimersByTime(60_000);
    expect(FakeSource.instances).toHaveLength(1);
    expect(handlers.onReconnect).toHaveBeenCalledTimes(1);
  });

  it("returns null when the runtime has no EventSource and no factory is given", () => {
    vi.stubGlobal("EventSource", undefined);
    expect(openObserve({ taskId: "task-1", handlers: {} })).toBeNull();
    // A local stream with no task names nothing to observe.
    expect(openObserve({ taskId: "", handlers: {}, eventSourceFactory: (url) => new FakeSource(url) })).toBeNull();
  });

  it("accepts pushed remote task summaries on the group stream and ignores unknown kinds", () => {
    const handlers = { onTask: vi.fn(), onTasks: vi.fn(), onReady: vi.fn() };
    const feed = openObserve({ groupDevice: "dev-2", handlers, eventSourceFactory: (url) => new FakeSource(url) });
    expect(feed?.url).toBe("/api/group/observe?device=dev-2");
    const source = FakeSource.instances[0]!;
    source.emit("observe.tasks", { tasks: [{ task_id: "task-r1", title: "remote", state: "running", updated_at_ms: 10 }, { task_id: "task-r2", state: "completed", updated_at_ms: 20 }] });
    expect(handlers.onTasks).toHaveBeenCalledTimes(1);
    expect(handlers.onTasks.mock.calls[0]![0].map((task: { id: string }) => task.id)).toEqual(["task-r2", "task-r1"]);
    source.emit("observe.task", { task: { task_id: "task-r3", title: "one", state: "handed_over", ai_detached: true } });
    expect(handlers.onTask).toHaveBeenCalledWith(expect.objectContaining({ id: "task-r3", state: "handed_over", aiDetached: true }));
    source.emit("observe.task", { nope: true });
    source.emit("observe.unknown", { task_id: "task-r4" });
    expect(handlers.onTask).toHaveBeenCalledTimes(1);
  });
});
