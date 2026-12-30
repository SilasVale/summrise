import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ObserveFrame } from "./observeApi";
import { useTaskObserve } from "./useTaskObserve";

const { openObserveMock } = vi.hoisted(() => ({ openObserveMock: vi.fn() }));
vi.mock("./observeApi", () => ({ openObserve: openObserveMock }));

type Handlers = {
  onReady: (ready: Record<string, unknown>) => void;
  onFrame: (frame: ObserveFrame) => void;
};

beforeEach(() => {
  openObserveMock.mockReset();
  openObserveMock.mockImplementation(() => ({ close: vi.fn() }));
});
afterEach(cleanup);

function frame(overrides: Partial<ObserveFrame> = {}): ObserveFrame {
  return {
    taskId: "task-1",
    sessionId: "run-1",
    kind: "run",
    tool: "runs.exec",
    call: null,
    client: null,
    state: "running",
    seq: 1,
    atMs: 1_000,
    frame: { format: "run", tail: "final frame line" },
    ...overrides
  };
}

function ready(taskId = "task-1"): Record<string, unknown> {
  return {
    source: "local",
    deviceId: "dev-1",
    taskId,
    state: "running",
    paused: false,
    sessions: [],
    pendingApprovals: 0,
    fps: 2,
    maxFrameBytes: 524_288
  };
}

describe("useTaskObserve", () => {
  it("keeps the received frames when the selected task ends, and clears them when another task is selected", () => {
    const { result, rerender } = renderHook(
      ({ taskId, enabled }: { taskId: string | null; enabled: boolean }) => useTaskObserve({ taskId, enabled }),
      { initialProps: { taskId: "task-1", enabled: true } }
    );
    expect(openObserveMock).toHaveBeenCalledTimes(1);
    const handlers = openObserveMock.mock.calls[0]![0].handlers as Handlers;
    act(() => handlers.onReady(ready()));
    act(() => handlers.onFrame(frame()));
    expect(result.current.state.frames["run-1"]?.frame?.tail).toBe("final frame line");

    // The task ended: the stream is closed but its last frame stays for the terminal card.
    rerender({ taskId: "task-1", enabled: false });
    expect(result.current.state.frames["run-1"]?.frame?.tail).toBe("final frame line");

    // Selecting a different (past) task starts empty; frames are never persisted.
    rerender({ taskId: "task-2", enabled: false });
    expect(Object.keys(result.current.state.frames)).toHaveLength(0);
  });
});
