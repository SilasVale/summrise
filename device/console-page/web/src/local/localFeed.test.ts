import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { EventSourceLike } from "../liveActivity";
import { useLocalFeed } from "./localFeed";

class FakeSource implements EventSourceLike {
  static instances: FakeSource[] = [];
  listeners = new Map<string, (event: MessageEvent) => void>();
  onerror: ((event: Event) => void) | null = null;
  url: string;
  constructor(url: string) {
    this.url = url;
    FakeSource.instances.push(this);
  }
  addEventListener(type: string, listener: (event: MessageEvent) => void) {
    this.listeners.set(type, listener);
  }
  close() {}
  emit(type: string, data: unknown) {
    this.listeners.get(type)?.({ data: JSON.stringify(data) } as MessageEvent);
  }
}

const deviceFrame = (type: string, payload: Record<string, unknown>, seq = 1, ts = "2026-12-19T00:00:01.000Z", replay = false) => ({
  ...(replay ? { replay: true } : {}),
  device_event: { device: "abc", event: { v: 1, plane: "control", seq, ts, type, payload } }
});

beforeEach(() => {
  FakeSource.instances = [];
  vi.stubGlobal("EventSource", FakeSource);
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("useLocalFeed: one /events?approval_ui=0 stream for lines and AI state", () => {
  it("opens exactly one EventSource and reduces task/call/approval frames from the same connection", () => {
    const { result } = renderHook(() => useLocalFeed(true));
    expect(FakeSource.instances).toHaveLength(1);
    // A2: the page has no approval card, so its one stream declares approval_ui=0.
    expect(FakeSource.instances[0]!.url).toBe("/events?approval_ui=0");
    const source = FakeSource.instances[0]!;

    act(() => {
      source.emit("snapshot", { lines: [], running: [] });
      source.emit("device", deviceFrame("task.started", { task_id: "task-1", title: "修复 checkout 布局", plan: ["打开", "填写"], started_at_ms: 1_000 }, 1));
      source.emit("device", deviceFrame("call.started", { trace: "tr-1", task_id: "task-1", tool: "browser.open", plan_step: 0, args_summary: "url=localhost:3000/checkout", started_at_ms: 1_000 }, 2));
      source.emit("device", deviceFrame("approval.requested", { approval_id: "apr_1", task_id: "task-1", call: "tr-2", tool: "terminal.write", args_summary: "text=npm run build", state: "pending", expires_at_ms: 62_000 }, 3));
    });
    expect(FakeSource.instances).toHaveLength(1);
    expect(result.current.state).toBe("live");
    expect(result.current.ai.tasks["task-1"]).toMatchObject({ title: "修复 checkout 布局", plan: ["打开", "填写"], state: "running" });
    expect(result.current.ai.tasks["task-1"]!.calls.map((call) => call.trace)).toEqual(["tr-1"]);
    expect(result.current.ai.approvals["apr_1"]!.state).toBe("pending");
    expect(result.current.aiRecoveries).toBe(0);
  });

  it("ignores unknown journal kinds and malformed frames without losing state", () => {
    const { result } = renderHook(() => useLocalFeed(true));
    const source = FakeSource.instances[0]!;
    act(() => {
      source.emit("device", deviceFrame("some.future.kind", { task_id: "task-x" }, 1));
      source.emit("device", { device_event: { device: "abc", event: { v: 1, plane: "control", seq: 2, ts: "2026-12-19T00:00:02.000Z", type: "task.started", payload: "nope" } } });
    });
    expect(result.current.ai.tasks["task-x"]).toBeUndefined();
    expect(result.current.ai.tasks).toEqual({});
  });

  it("ignores replayed opening-tail task rows in the AI state while still applying live rows", () => {
    const { result } = renderHook(() => useLocalFeed(true));
    const source = FakeSource.instances[0]!;
    act(() => {
      source.emit("snapshot", { lines: [], running: [] });
      // The opening tail replays a cleared test task's old lifecycle: activity history, not a
      // current task. It must not rebuild a row the authoritative task list no longer has.
      source.emit("device", deviceFrame("task.started", { task_id: "task-cleared", title: "Release probe", started_at_ms: 1_000 }, 1, "2026-12-29T06:00:01.000Z", true));
      source.emit("device", deviceFrame("task.ended", { task_id: "task-cleared", state: "completed", outcome: "completed", ended_at_ms: 2_000 }, 2, "2026-12-29T06:00:06.000Z", true));
    });
    expect(result.current.ai.tasks["task-cleared"]).toBeUndefined();
    expect(result.current.aiVersion).toBe(1);

    act(() => {
      source.emit("device", deviceFrame("task.started", { task_id: "task-live", title: "Live work", started_at_ms: 3_000 }, 3, "2026-12-29T06:00:07.000Z"));
    });
    expect(result.current.ai.tasks["task-live"]).toMatchObject({ title: "Live work" });
    expect(result.current.ai.tasks["task-cleared"]).toBeUndefined();
  });

  it("drops rows named by a live operator.tasks_cleared frame", () => {
    const { result } = renderHook(() => useLocalFeed(true));
    const source = FakeSource.instances[0]!;
    act(() => {
      source.emit("snapshot", { lines: [], running: [] });
      source.emit("device", deviceFrame("task.started", { task_id: "task-a", title: "Release A", started_at_ms: 1_000 }, 1));
      source.emit("device", deviceFrame("task.started", { task_id: "task-b", title: "Real work", started_at_ms: 2_000 }, 2));
      source.emit("device", deviceFrame("operator.tasks_cleared", { count: 1, task_ids: ["task-a"], kept_running: 0, at_ms: 3_000 }, 3));
    });
    expect(Object.keys(result.current.ai.tasks)).toEqual(["task-b"]);
  });

  it("merges AI tasks from a snapshot and counts reconnect snapshots", () => {
    const { result } = renderHook(() => useLocalFeed(true));
    const source = FakeSource.instances[0]!;
    act(() => {
      source.emit("snapshot", { lines: [], running: [] });
      source.emit("device", deviceFrame("task.started", { task_id: "task-1", title: "T", started_at_ms: 1_000 }, 1));
    });
    act(() => {
      source.onerror?.(new Event("error"));
      source.emit("snapshot", { lines: [], running: [], ai: { tasks: [{ task_id: "task-2", title: "From snapshot", state: "running", started_at_ms: 2_000 }] } });
    });
    expect(result.current.recoveries).toBe(1);
    expect(result.current.aiRecoveries).toBe(1);
    expect(result.current.ai.tasks["task-2"]).toMatchObject({ title: "From snapshot" });
    expect(result.current.state).toBe("live");
  });

  it("retries the same single stream on demand", () => {
    const { result } = renderHook(() => useLocalFeed(true));
    expect(FakeSource.instances).toHaveLength(1);
    act(() => {
      result.current.retry();
    });
    expect(FakeSource.instances).toHaveLength(2);
    expect(FakeSource.instances[1]!.url).toBe("/events?approval_ui=0");
  });
});
