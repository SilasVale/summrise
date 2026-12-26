import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { EventSourceLike } from "../liveActivity";
import { TASK_TAILS_MAX_STREAMS, taskTailPlan, taskTailTarget, useTaskTails } from "./useTaskTails";
import { AI_TASK_SESSION_LIMIT, type AiCall, type AiTask } from "./localAiModel";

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
    this.listeners.get(type)?.({ data: JSON.stringify(data) } as MessageEvent);
  }
  fail() {
    this.onerror?.(new Event("error"));
  }
}

function call(over: Partial<AiCall> = {}): AiCall {
  return {
    trace: "tr-1",
    taskId: "t1",
    tool: "runs.exec",
    planStep: null,
    stepTitle: null,
    title: null,
    argsSummary: "",
    rawState: "running",
    reason: null,
    errorKind: null,
    outcome: null,
    startedAtMs: 1_000,
    endedAtMs: null,
    ms: null,
    sessionId: null,
    runId: null,
    window: null,
    approvalId: null,
    client: null,
    ...over
  };
}

function task(over: Partial<AiTask> = {}): AiTask {
  return {
    id: "t1",
    title: "Task",
    state: "running",
    origin: "api",
    paused: false,
    plan: null,
    startedAtMs: 1_000,
    updatedAtMs: 2_000,
    endedAtMs: null,
    handedOverAtMs: null,
    reason: null,
    aiDetached: false,
    detachedAtMs: null,
    lastActivityMs: 2_000,
    idleExpiresAtMs: null,
    calls: [],
    sessions: [],
    sessionLimit: AI_TASK_SESSION_LIMIT,
    client: null,
    ...over
  };
}

function readyEvent(id: string): Record<string, unknown> {
  return { source: "local", device_id: "dev-1", task_id: id, state: "running", paused: false, sessions: [], pending_approvals: 0, fps: 2, max_frame_bytes: 524_288 };
}

function runFrame(id: string, session: string, tail: string, atMs: number | null = 5_000, over: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    task_id: id,
    session_id: session,
    kind: "run",
    tool: "runs.exec",
    call: "tr-t1",
    state: "running",
    seq: 1,
    at_ms: atMs,
    frame: { format: "run", tail, run_id: "r1", run_state: "running" },
    ...over
  };
}

function setVisibility(next: "visible" | "hidden") {
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => next });
  document.dispatchEvent(new Event("visibilitychange"));
}

// t1: runs.exec call with an explicit run session id.
const t1 = task({
  id: "t1",
  title: "T1",
  calls: [call({ trace: "tr-t1", taskId: "t1", sessionId: "run:r1", title: "运行端到端测试" })]
});
// t2: terminal call filtered to its terminal session.
const t2 = task({
  id: "t2",
  title: "T2",
  calls: [call({ trace: "tr-t2", taskId: "t2", tool: "terminal.write", sessionId: "terminal:t2" })]
});
// t3: runs.exec with only an attributed run id (no session id yet).
const t3 = task({
  id: "t3",
  title: "T3",
  calls: [call({ trace: "tr-t3", taskId: "t3", runId: "r3" })]
});
// t4: no call cards yet, only a known run session.
const t4 = task({
  id: "t4",
  title: "T4",
  sessions: [{ sessionId: "run:r4", kind: "run", tool: "runs.exec", state: "open", startedAtMs: 1_000 }]
});
// tb: browser-only in-flight work.
const tb = task({
  id: "tb",
  title: "TB",
  calls: [call({ trace: "tr-b", taskId: "tb", tool: "browser.open" })]
});
// tw: runs.exec whose session/run is not known yet; no browser work anywhere.
const tw = task({ id: "tw", title: "TW", calls: [call({ trace: "tr-w", taskId: "tw" })] });

beforeEach(() => {
  FakeSource.instances = [];
  vi.stubGlobal("EventSource", FakeSource);
});

afterEach(() => {
  vi.unstubAllGlobals();
  delete (document as unknown as { visibilityState?: string }).visibilityState;
});

describe("task Tail targets and plan", () => {
  it("prefers the call session/run or the task session that named the call", () => {
    expect(taskTailTarget(t1)).toEqual({ taskId: "t1", session: "run:r1" });
    expect(taskTailTarget(t2)).toEqual({ taskId: "t2", session: "terminal:t2" });
    expect(taskTailTarget(t3)).toEqual({ taskId: "t3", session: "run:r3" });
    expect(taskTailTarget(t4)).toEqual({ taskId: "t4", session: "run:r4" });

    // A call trace named by a task.session event resolves to that session.
    const named = task({
      id: "tn",
      calls: [call({ trace: "tr-n", taskId: "tn" })],
      sessions: [{ sessionId: "run:r7", kind: "run", tool: "runs.exec", state: "open", startedAtMs: 1_000, call: "tr-n" }]
    });
    expect(taskTailTarget(named)).toEqual({ taskId: "tn", session: "run:r7" });

    // An unknown session falls back to the task-wide stream only when no browser work exists.
    expect(taskTailTarget(tw)).toEqual({ taskId: "tw", session: null });
    // A task that has browser history never opens an unfiltered task-wide stream for an
    // unattributed run call; with no run/terminal session to filter on it is skipped.
    const browserHistory = task({
      id: "th",
      calls: [call({ trace: "tr-h1", taskId: "th", tool: "browser.open", rawState: "completed" }), call({ trace: "tr-h2", taskId: "th" })]
    });
    expect(taskTailTarget(browserHistory)).toBeNull();
    const withBrowserSession = task({
      id: "tbs",
      calls: [call({ trace: "tr-bs", taskId: "tbs" })],
      sessions: [{ sessionId: "browser:1", kind: "browser", tool: "browser.open", state: "open", startedAtMs: 1_000 }]
    });
    expect(taskTailTarget(withBrowserSession)).toBeNull();
    // A browser-history task with a known run session filters to that run session.
    const browserPlusRun = task({
      id: "tbr",
      calls: [call({ trace: "tr-br1", taskId: "tbr", tool: "browser.open", rawState: "completed" }), call({ trace: "tr-br2", taskId: "tbr" })],
      sessions: [{ sessionId: "run:r8", kind: "run", tool: "runs.exec", state: "open", startedAtMs: 1_000 }]
    });
    expect(taskTailTarget(browserPlusRun)).toEqual({ taskId: "tbr", session: "run:r8" });
    // A running local-tool call has no observe session: only a known text session carries a tail.
    const filesWhileRunning = task({
      id: "tfr",
      calls: [call({ trace: "tr-f", taskId: "tfr", tool: "files.write" })],
      sessions: [{ sessionId: "terminal:1", kind: "terminal", tool: "terminal.create", state: "open", startedAtMs: 1_000 }]
    });
    expect(taskTailTarget(filesWhileRunning)).toEqual({ taskId: "tfr", session: "terminal:1" });
  });

  it("skips browser-only, non-running and non-observable tasks", () => {
    expect(taskTailTarget(tb)).toBeNull();
    expect(taskTailTarget(task({ id: "t-done", state: "completed", calls: [call({ trace: "x", taskId: "t-done" })] }))).toBeNull();
    expect(taskTailTarget(task({ id: "t-files", calls: [call({ trace: "f", taskId: "t-files", tool: "files.write" })] }))).toBeNull();
    expect(taskTailTarget(task({ id: "t-empty" }))).toBeNull();
    // Browser-only session with no text work is skipped.
    expect(
      taskTailTarget(
        task({
          id: "t-only-browser",
          sessions: [{ sessionId: "browser:1", kind: "browser", tool: "browser.open", state: "open", startedAtMs: 1_000 }]
        })
      )
    ).toBeNull();
    // A browser call after a finished run: the newest work is browser, no text tail.
    expect(
      taskTailTarget(
        task({
          id: "t-browser-between",
          calls: [call({ trace: "r", taskId: "t-browser-between", rawState: "completed", startedAtMs: 1_000 }), call({ trace: "b", taskId: "t-browser-between", tool: "browser.open", rawState: "completed", startedAtMs: 2_000 })],
          sessions: [{ sessionId: "run:r1", kind: "run", tool: "runs.exec", state: "open", startedAtMs: 1_000 }]
        })
      )
    ).toBeNull();
    // Handed-over rows are still active.
    expect(taskTailTarget(task({ id: "th2", state: "handed_over", calls: [call({ trace: "tr-h2", taskId: "th2", sessionId: "run:r2" })] }))).toEqual({ taskId: "th2", session: "run:r2" });
  });

  it("prefers a non-browser in-flight call, de-duplicates and caps the plan at three streams", () => {
    const mixed = task({
      id: "tmix",
      calls: [call({ trace: "tr-run", taskId: "tmix", sessionId: "run:r9" }), call({ trace: "tr-br", taskId: "tmix", tool: "browser.open" })]
    });
    expect(taskTailTarget(mixed)).toEqual({ taskId: "tmix", session: "run:r9" });

    const plan = taskTailPlan([tb, t1, t1, t2, t3, t4, tw]);
    expect(plan).toHaveLength(TASK_TAILS_MAX_STREAMS);
    expect(plan.map((entry) => entry.taskId)).toEqual(["t1", "t2", "t3"]);
    expect(taskTailPlan([tb])).toEqual([]);
  });
});

describe("useTaskTails", () => {
  it("opens at most three session-filtered streams and reduces the latest text/run line only", () => {
    const { result } = renderHook(() => useTaskTails({ targets: [tb, t1, t2, t3, t4, tw], enabled: true }));
    expect(FakeSource.instances).toHaveLength(3);
    expect(FakeSource.instances.map((source) => source.url)).toEqual([
      "/api/local/observe?task=t1&session=run%3Ar1",
      "/api/local/observe?task=t2&session=terminal%3At2",
      "/api/local/observe?task=t3&session=run%3Ar3"
    ]);
    expect(result.current.phase).toBe("connecting");
    expect(result.current.byTask).toEqual({});

    const first = FakeSource.instances[0]!;
    act(() => {
      first.emit("observe.ready", readyEvent("t1"));
    });
    expect(result.current.phase).toBe("live");

    act(() => {
      first.emit("observe.frame", runFrame("t1", "run:r1", "old line\nfirst line\n\n", 5_000));
    });
    expect(result.current.byTask["t1"]).toEqual({ line: "first line", atMs: 5_000, tool: "runs.exec", title: "运行端到端测试" });

    // Latest-wins: a new frame replaces the line (no history).
    act(() => {
      first.emit("observe.frame", runFrame("t1", "run:r1", "second \u001b[32mline\u001b[0m\n", 5_400));
    });
    expect(result.current.byTask["t1"]!.line).toBe("second line");
    expect(result.current.byTask["t1"]!.atMs).toBe(5_400);

    // Image and empty-text frames are ignored; the last line stays.
    act(() => {
      first.emit("observe.frame", { task_id: "t1", session_id: "browser:1", kind: "browser", tool: "browser.eval", frame: { format: "image", mime: "image/png", data: "AAAA" } });
      first.emit("observe.frame", runFrame("t1", "run:r1", "\n\n", 5_500));
    });
    expect(result.current.byTask["t1"]!.line).toBe("second line");

    // A text frame from another stream updates only that task; missing at_ms uses arrival time.
    const second = FakeSource.instances[1]!;
    act(() => {
      second.emit("observe.frame", { task_id: "t2", session_id: "terminal:t2", kind: "terminal", tool: "terminal.write", call: "tr-t2", state: "running", seq: 1, frame: { format: "text", text: "$ npm run test\n" } });
    });
    expect(result.current.byTask["t2"]).toMatchObject({ line: "$ npm run test", tool: "terminal.write" });
    expect(typeof result.current.byTask["t2"]!.atMs).toBe("number");
    expect(result.current.byTask["t1"]!.line).toBe("second line");
  });

  it("does not reopen streams when only call details change, but reopens on a target/session change", () => {
    const targets = [t1];
    const { rerender } = renderHook((props: { targets: AiTask[] }) => useTaskTails({ targets: props.targets, enabled: true }), { initialProps: { targets } });
    expect(FakeSource.instances).toHaveLength(1);
    const firstSource = FakeSource.instances[0]!;

    // New array / new task object with the same id and session: the plan is unchanged.
    const updated = task({ ...t1, title: "T1 renamed" });
    rerender({ targets: [updated] });
    expect(FakeSource.instances).toHaveLength(1);
    expect(firstSource.closed).toBe(false);

    // A new session filter changes the plan: old stream closes, a filtered one opens.
    const moved = task({ ...t1, calls: [call({ trace: "tr-t1", taskId: "t1", sessionId: "run:r2", title: "运行端到端测试" })] });
    rerender({ targets: [moved] });
    expect(firstSource.closed).toBe(true);
    expect(FakeSource.instances).toHaveLength(2);
    expect(FakeSource.instances[1]!.url).toBe("/api/local/observe?task=t1&session=run%3Ar2");
  });

  it("closes streams on target removal, disable, hidden tab and unmount", () => {
    const { result, rerender, unmount } = renderHook((props: { targets: AiTask[]; enabled: boolean }) => useTaskTails(props), {
      initialProps: { targets: [t1, t2], enabled: true }
    });
    expect(FakeSource.instances).toHaveLength(2);
    const [a, b] = FakeSource.instances;

    // Removing a target closes its stream and opens the remaining plan fresh.
    rerender({ targets: [t1], enabled: true });
    expect(a!.closed).toBe(true);
    expect(b!.closed).toBe(true);
    expect(FakeSource.instances).toHaveLength(3);

    // Disabling closes everything and returns the idle shape with no stale lines.
    rerender({ targets: [t1], enabled: false });
    expect(FakeSource.instances.every((source) => source.closed)).toBe(true);
    expect(result.current).toEqual({ phase: "idle", byTask: {} });

    // Re-enable, then hide the tab: streams close and the hook is idle; visible reopens fresh.
    rerender({ targets: [t1, t2], enabled: true });
    const enabledOpen = FakeSource.instances.slice(3);
    expect(enabledOpen).toHaveLength(2);
    act(() => {
      setVisibility("hidden");
    });
    expect(enabledOpen.every((source) => source.closed)).toBe(true);
    expect(result.current).toEqual({ phase: "idle", byTask: {} });

    act(() => {
      setVisibility("visible");
    });
    const reopened = FakeSource.instances.slice(5);
    expect(reopened).toHaveLength(2);
    expect(reopened.every((source) => !source.closed)).toBe(true);
    expect(result.current.phase).toBe("connecting");

    // Unmount closes every open stream.
    unmount();
    expect(reopened.every((source) => source.closed)).toBe(true);
  });

  it("reports unavailable when no observe stream can be opened", () => {
    vi.stubGlobal("EventSource", undefined);
    const { result } = renderHook(() => useTaskTails({ targets: [t1, t2], enabled: true }));
    expect(FakeSource.instances).toEqual([]);
    expect(result.current).toEqual({ phase: "unavailable", byTask: {} });
  });

  it("never throws on malformed frames or a broken stream and can go live again", () => {
    const { result } = renderHook(() => useTaskTails({ targets: [t1], enabled: true }));
    const source = FakeSource.instances[0]!;
    expect(source.url).toBe("/api/local/observe?task=t1&session=run%3Ar1");

    expect(() => {
      act(() => {
        // Not valid JSON: openObserve drops the event before our handler.
        source.listeners.get("observe.frame")?.({ data: "not-json" } as MessageEvent);
        // Valid JSON but missing session_id: parseObserveFrame returns null.
        source.emit("observe.frame", { task_id: "t1", frame: { format: "text", text: "x" } });
        // Valid frame with a null body (rejected upstream): ignored.
        source.emit("observe.frame", { task_id: "t1", session_id: "run:r1", kind: "run", tool: "runs.exec", seq: 1, at_ms: 10, frame: null });
        // Valid text frame with nothing to show: no line is invented.
        source.emit("observe.frame", { task_id: "t1", session_id: "run:r1", kind: "run", tool: "runs.exec", seq: 2, at_ms: 20, frame: { format: "run", tail: "  \n" } });
        source.emit("observe.end", { reason: "closed", task_id: "t1" });
      });
    }).not.toThrow();
    expect(result.current.byTask).toEqual({});
    expect(result.current.phase).toBe("unavailable");

    // A fresh render after a transport error still reports connecting (auto-reconnect owns retry).
    const second = renderHook(() => useTaskTails({ targets: [t1], enabled: true }));
    const broken = FakeSource.instances[FakeSource.instances.length - 1]!;
    act(() => {
      broken.fail();
    });
    expect(second.result.current.phase).toBe("connecting");
  });
});
