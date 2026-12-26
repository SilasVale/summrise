import { describe, expect, it } from "vitest";
import {
  OBSERVE_TEXT_MAX_BYTES,
  OBSERVE_TEXT_MAX_LINES,
  clampObserveText,
  emptyObserveState,
  normalizeObserveFrame,
  observeApplyEnd,
  observeApplyError,
  observeApplyFrame,
  observeApplyLagged,
  observeApplyReady,
  observeApplyReconnect,
  observeApplySessionEnd,
  observeConnectingState,
  observeFrameFor
} from "./observeState";
import type { ObserveFrame, ObserveReady } from "./observeApi";

function frame(over: Partial<ObserveFrame> = {}): ObserveFrame {
  return {
    taskId: "task-1",
    sessionId: "run:r1",
    kind: "run",
    tool: "runs.exec",
    call: "tr-1",
    client: null,
    state: "running",
    seq: 1,
    atMs: 1_000,
    frame: { format: "run", tail: "first", runId: "r1", runState: "running" },
    ...over
  };
}

function ready(): ObserveReady {
  return {
    source: "local",
    deviceId: "dev-1",
    taskId: "task-1",
    state: "running",
    paused: false,
    sessions: [],
    pendingApprovals: 0,
    fps: 2,
    maxFrameBytes: 524_288
  };
}

describe("ObservedFrame.firstAtMs", () => {
  it("keeps the first frame's atMs through latest-wins updates while atMs moves", () => {
    const live = observeApplyReady(observeConnectingState(), ready());
    const first = observeApplyFrame(live, frame({ atMs: 1_000, seq: 1 }), 1_200);
    const observedFirst = first.frames["run:r1"]!;
    expect(observedFirst.atMs).toBe(1_000);
    expect(observedFirst.firstAtMs).toBe(1_000);
    expect(observedFirst.revision).toBe(1);
    expect(observeFrameFor(first, "run:r1")).toBe(observedFirst);

    const second = observeApplyFrame(
      first,
      frame({ atMs: 1_500, seq: 2, frame: { format: "run", tail: "second", runId: "r1", runState: "running" } }),
      1_600
    );
    const observedSecond = second.frames["run:r1"]!;
    expect(observedSecond.firstAtMs).toBe(1_000);
    expect(observedSecond.atMs).toBe(1_500);
    expect(observedSecond.seq).toBe(2);
    expect(observedSecond.revision).toBe(2);
    expect(observedSecond.frame?.tail).toBe("second");
    expect(second.updatedAtMs).toBe(1_500);

    // Latest-wins is immutable: the previous state keeps its own frame.
    expect(first.frames["run:r1"]!.atMs).toBe(1_000);
    expect(first.frames["run:r1"]!.frame?.tail).toBe("first");
  });

  it("is tracked per session and lets the first timed frame fill a missing timestamp", () => {
    const live = observeConnectingState();
    const untimed = observeApplyFrame(live, frame({ atMs: null, seq: 1 }), 2_000);
    expect(untimed.frames["run:r1"]!.firstAtMs).toBeNull();
    expect(untimed.frames["run:r1"]!.atMs).toBeNull();
    // No frame timestamp: the honest updatedAtMs falls back to arrival time (unchanged semantics).
    expect(untimed.updatedAtMs).toBe(2_000);

    const timed = observeApplyFrame(untimed, frame({ atMs: 2_100, seq: 2 }), 2_200);
    expect(timed.frames["run:r1"]!.firstAtMs).toBe(2_100);
    expect(timed.frames["run:r1"]!.atMs).toBe(2_100);
    expect(timed.updatedAtMs).toBe(2_100);

    // A second session starts its own clock.
    const other = observeApplyFrame(timed, frame({ sessionId: "run:r2", atMs: 3_000, seq: 1 }), 3_100);
    expect(other.frames["run:r2"]!.firstAtMs).toBe(3_000);
    expect(other.frames["run:r1"]!.firstAtMs).toBe(2_100);
    expect(other.frames["run:r1"]!.atMs).toBe(2_100);
  });

  it("records firstAtMs even when a frame body is rejected, and survives reconnect", () => {
    const live = observeConnectingState();
    const malformed = observeApplyFrame(live, frame({ atMs: 1_100, frame: null }), 1_200);
    expect(malformed.frames["run:r1"]!.problem).toBe("malformed");
    expect(malformed.frames["run:r1"]!.frame).toBeNull();
    expect(malformed.frames["run:r1"]!.firstAtMs).toBe(1_100);

    const errored = observeApplyError(malformed, 2);
    const reconnected = observeApplyReconnect(errored, 3);
    const relive = observeApplyReady(reconnected, ready());
    expect(relive.frames["run:r1"]!.firstAtMs).toBe(1_100);
    const next = observeApplyFrame(relive, frame({ atMs: 1_900, seq: 2 }), 2_000);
    expect(next.frames["run:r1"]!.firstAtMs).toBe(1_100);
    expect(next.frames["run:r1"]!.atMs).toBe(1_900);
  });
});

describe("observe state timing semantics stay unchanged", () => {
  it("ignores frames while idle or ended, and keeps end/ready/lagged transitions", () => {
    const idle = emptyObserveState();
    expect(observeApplyFrame(idle, frame(), 1_000)).toBe(idle);

    const live = observeApplyReady(observeConnectingState(), ready());
    expect(live.phase).toBe("live");
    expect(live.attempt).toBe(0);
    const withFrame = observeApplyFrame(live, frame({ atMs: 1_234 }), 9_999);
    expect(withFrame.updatedAtMs).toBe(1_234);
    expect(observeApplyFrame(live, frame({ atMs: null }), 4_321).updatedAtMs).toBe(4_321);

    const ended = observeApplyEnd(withFrame, { reason: "task_ended", taskId: "task-1" });
    expect(ended.phase).toBe("ended");
    expect(ended.endedReason).toBe("task_ended");
    expect(observeApplyFrame(ended, frame({ atMs: 5_000 }), 5_000)).toBe(ended);

    const lagged = observeApplyLagged(withFrame, { dropped: 3, taskId: "task-1" });
    expect(lagged.lagged).toBe(3);
    const sessionEnded = observeApplySessionEnd(lagged, { taskId: "task-1", sessionId: "run:r1", reason: "closed" });
    expect(sessionEnded.endedSessions["run:r1"]).toBe("closed");
    // A session ending does not erase the observed frame or its first time.
    expect(sessionEnded.frames["run:r1"]!.firstAtMs).toBe(1_234);

    const errored = observeApplyError(sessionEnded, 1);
    expect(errored.phase).toBe("live");
    expect(errored.error).toBe("disconnected");
    expect(errored.frames["run:r1"]!.firstAtMs).toBe(1_234);
    const reconnecting = observeApplyReconnect(observeConnectingState(), 1);
    expect(reconnecting.phase).toBe("reconnecting");
  });

  it("still clamps text frames (80 lines / 16 KiB) and validates images", () => {
    const long = Array.from({ length: 120 }, (_, index) => `line ${index}`).join("\n");
    expect(clampObserveText(long).truncated).toBe(true);
    expect(clampObserveText(long).text.split("\n").length).toBeLessThanOrEqual(OBSERVE_TEXT_MAX_LINES + 1);
    const big = "y".repeat(OBSERVE_TEXT_MAX_BYTES + 100);
    expect(clampObserveText(big).text.length).toBeLessThanOrEqual(OBSERVE_TEXT_MAX_BYTES + 2);

    const text = normalizeObserveFrame(frame({ frame: { format: "text", text: "hello\n" } }));
    expect(text.problem).toBeNull();
    expect(text.body?.format).toBe("text");
    expect(text.body?.text).toBe("hello\n");
    expect(text.body?.lines).toBe(2);
    expect(text.body?.bytes).toBe(6);

    const image = normalizeObserveFrame(frame({ kind: "browser", frame: { format: "image", mime: "image/png", data: "AAAA" } }));
    expect(image.problem).toBeNull();
    expect(image.body?.format).toBe("image");
    const badImage = normalizeObserveFrame(frame({ kind: "browser", frame: { format: "image", mime: "image/gif", data: "AAAA" } }));
    expect(badImage.problem).toBe("malformed");
  });
});
