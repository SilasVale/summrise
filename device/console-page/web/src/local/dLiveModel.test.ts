import { describe, expect, it } from "vitest";
import type { AiCall, AiCallView, AiTask, AiTaskView } from "./localAiModel";
import { aiTaskView } from "./localAiModel";
import { emptyObserveState, observeApplyFrame, observeApplyReady, type ObserveState } from "./observeState";
import type { ObserveFrame } from "./observeApi";
import {
  liveFacts,
  liveKindOfCall,
  livePrimaryKind,
  liveRunningCall,
  liveSignalBelongsToCall,
  liveSignals,
  liveStep,
  tailLines
} from "./dLiveModel";

const AT = 1_790_000_000_000;

function call(overrides: Partial<AiCall> = {}): AiCall {
  return {
    trace: "tr-1",
    taskId: "task-1",
    tool: "runs.exec",
    planStep: 0,
    stepTitle: "验证结算流程",
    title: "端到端测试",
    argsSummary: '{"command":"npm"}',
    rawState: "running",
    reason: null,
    errorKind: null,
    outcome: null,
    startedAtMs: AT,
    endedAtMs: null,
    ms: null,
    sessionId: "run-1",
    runId: "run-1",
    window: "runs",
    approvalId: null,
    client: null,
    ...overrides
  };
}

function task(overrides: Partial<AiTask> = {}): AiTask {
  return {
    id: "task-1",
    title: "修复 checkout 布局",
    state: "running",
    origin: "api",
    paused: false,
    plan: ["打开页面", "填写卡号", "验证结果"],
    startedAtMs: AT,
    updatedAtMs: AT,
    endedAtMs: null,
    handedOverAtMs: null,
    reason: null,
    aiDetached: false,
    detachedAtMs: null,
    lastActivityMs: AT,
    idleExpiresAtMs: null,
    calls: [],
    sessions: [],
    sessionLimit: 128,
    client: null,
    ...overrides
  };
}

function view(calls: AiCall[], plan: string[] = ["打开页面", "填写卡号", "验证结果"]): AiTaskView {
  return aiTaskView(task({ calls, plan }), { nowMs: AT + 2_000 });
}

function frame(sessionId: string, kind: string, body: ObserveFrame["frame"], atMs = AT, overrides: Partial<ObserveFrame> = {}): ObserveFrame {
  return {
    taskId: "task-1",
    sessionId,
    kind,
    tool: kind === "browser" ? "browser.open" : kind === "run" ? "runs.exec" : "terminal.write",
    call: null,
    client: null,
    state: "running",
    seq: 1,
    atMs,
    frame: body,
    ...overrides
  };
}

function withFrames(frames: ObserveFrame[], sessions: { sessionId: string; kind: string }[] = []): ObserveState {
  let state = emptyObserveState();
  state = observeApplyReady(state, {
    source: "local",
    deviceId: "device-1",
    taskId: "task-1",
    state: "running",
    paused: false,
    sessions: sessions.map((session) => ({
      sessionId: session.sessionId,
      kind: session.kind,
      tool: "t",
      call: null,
      client: null,
      state: "running"
    })),
    pendingApprovals: 0,
    fps: 2,
    maxFrameBytes: 524_288
  });
  for (const item of frames) state = observeApplyFrame(state, item, AT + 10);
  return state;
}

const IMAGE = { format: "image", mime: "image/png", data: "aGVsbG8=", bytes: 5, width: 742, height: 488 };

describe("liveSignals", () => {
  it("classifies image, run and text frames and keeps the newest frame per kind", () => {
    const observation = withFrames([
      frame("browser-1", "browser", IMAGE, AT - 3_000),
      frame("term-1", "terminal", { format: "text", text: "old terminal" }, AT - 2_000),
      frame("term-1", "terminal", { format: "text", text: "new terminal" }, AT - 1_000, { seq: 2 }),
      frame("run-1", "run", { format: "run", tail: "runner output" }, AT - 500)
    ]);
    const signals = liveSignals(observation);
    expect(signals.browser?.image).toEqual({ mime: "image/png", data: "aGVsbG8=" });
    expect(signals.terminal?.text).toBe("new terminal");
    expect(signals.run?.text).toBe("runner output");
    expect(signals.browser?.text).toBeNull();
  });

  it("skips an empty image frame and classifies a run by kind when the body is text", () => {
    const observation = withFrames([
      frame("browser-1", "browser", { format: "image", mime: "image/png", data: "" }),
      frame("run-1", "run", { format: "text", text: "tail from a run kind" })
    ]);
    const signals = liveSignals(observation);
    expect(signals.browser).toBeUndefined();
    expect(signals.run?.text).toBe("tail from a run kind");
  });
});

describe("livePrimaryKind", () => {
  const signals = {
    browser: { kind: "browser" as const, image: { mime: "image/png", data: "x" }, text: null, truncated: false, atMs: AT - 5_000, revision: 1, tool: "browser.open", call: null, sessionId: null, ended: false },
    run: { kind: "run" as const, image: null, text: "output", truncated: false, atMs: AT - 1_000, revision: 1, tool: "runs.exec", call: null, sessionId: null, ended: false }
  };

  it("follows the running call's own frame even when another kind is newer", () => {
    const running = view([call({ trace: "tr-b", tool: "browser.open", window: "browser", rawState: "running" })]).cards[0]!;
    expect(livePrimaryKind(signals, running)).toBe("browser");
  });

  it("falls back to the newest real frame when the running call has no frame of its kind", () => {
    const running = view([call({ trace: "tr-t", tool: "terminal.read", window: "terminal", rawState: "running" })]).cards[0]!;
    expect(livePrimaryKind(signals, running)).toBe("run");
  });

  it("falls back to the newest frame for a files call, and returns null with no frames", () => {
    const files = view([call({ trace: "tr-f", tool: "files.read", window: "files" })]).cards[0]!;
    expect(livePrimaryKind(signals, files)).toBe("run");
    expect(livePrimaryKind({}, files)).toBeNull();
  });

  it("prefers a frame belonging to the running call over a stale frame of its own kind", () => {
    const browserCall = view([
      call({ trace: "tr-new", tool: "browser.open", window: "browser", rawState: "running" })
    ]).cards[0]!;
    const staleBrowser = { ...signals.browser, call: "tr-old", sessionId: "browser-old" };
    const currentRun = { ...signals.run, call: "tr-new", sessionId: "run-new" };
    expect(livePrimaryKind({ browser: staleBrowser, run: currentRun }, browserCall)).toBe("run");
    // With only the stale frame left, it stays visible as the fallback the display marks stale.
    expect(livePrimaryKind({ browser: staleBrowser }, browserCall)).toBe("browser");
  });

  it("maps windows and tool prefixes to their kind", () => {
    const card = (overrides: Partial<AiCallView>) => ({ call: call(), window: null, tool: "x", ...overrides }) as AiCallView;
    expect(liveKindOfCall(card({ window: "browser" }))).toBe("browser");
    expect(liveKindOfCall(card({ window: "terminal" }))).toBe("terminal");
    expect(liveKindOfCall(card({ window: "runs" }))).toBe("run");
    expect(liveKindOfCall(card({ tool: "browser.eval" }))).toBe("browser");
    expect(liveKindOfCall(card({ tool: "terminal.write" }))).toBe("terminal");
    expect(liveKindOfCall(card({ tool: "runs.exec" }))).toBe("run");
    expect(liveKindOfCall(card({ tool: "files.read" }))).toBeNull();
    expect(liveKindOfCall(null)).toBeNull();
  });
});

describe("liveSignalBelongsToCall", () => {
  it("matches by trace when the frame names a call, and by session for call-less frames", () => {
    const running = view([
      call({ trace: "tr-now", tool: "browser.open", window: "browser", rawState: "running", sessionId: "browser-1" })
    ]).cards[0]!;
    const signal = {
      kind: "browser" as const,
      image: { mime: "image/png", data: "x" },
      text: null,
      truncated: false,
      atMs: AT,
      revision: 1,
      tool: "browser.open",
      call: "tr-now",
      sessionId: "browser-1",
      ended: false
    };
    expect(liveSignalBelongsToCall(signal, running)).toBe(true);
    expect(liveSignalBelongsToCall({ ...signal, call: "tr-old" }, running)).toBe(false);
    expect(liveSignalBelongsToCall({ ...signal, call: null }, running)).toBe(true);
    expect(liveSignalBelongsToCall({ ...signal, call: null, sessionId: "browser-2" }, running)).toBe(false);
    expect(liveSignalBelongsToCall(signal, null)).toBe(true);
  });
});

describe("liveStep", () => {
  it("uses the running call's plan step (one-based for display)", () => {
    const v = view([
      call({ trace: "tr-1", planStep: 0, title: "打开页面", rawState: "done" }),
      call({ trace: "tr-2", planStep: 1, title: "填写卡号", rawState: "running" })
    ]);
    expect(liveStep(v, liveRunningCall(v))).toEqual({ n: 2, total: 3, title: "填写卡号" });
  });

  it("uses the active or waiting step when the running call has no plan step, never a failed step", () => {
    // A running call without a plan step does not make any step active: no step context is claimed.
    const unplannedRun = view([call({ trace: "tr-1", planStep: null, rawState: "running" })]);
    expect(liveStep(unplannedRun, liveRunningCall(unplannedRun))).toBeNull();

    // A waiting call keeps its step as the current waiting step, which the card may name.
    const waiting = view([call({ trace: "tr-1", planStep: 0, rawState: "waiting_approval" })]);
    expect(liveStep(waiting, null)).toEqual({ n: 1, total: 3, title: "打开页面" });

    // A failed run leaves step 0 failed and step 1 pending: no active step, so no claim.
    const failed = view([call({ trace: "tr-1", planStep: 0, rawState: "failed", outcome: "failed", reason: "exit_1" })]);
    expect(liveRunningCall(failed)).toBeNull();
    expect(liveStep(failed, null)).toBeNull();
  });

  it("returns null without a plan", () => {
    const noPlan = aiTaskView(task({ plan: null, calls: [call()] }), { nowMs: AT + 1_000 });
    expect(liveStep(noPlan, liveRunningCall(noPlan))).toBeNull();
  });
});

describe("liveFacts", () => {
  it("lists real kinds in tab order and follows the running runs.exec call", () => {
    const observation = withFrames([
      frame("browser-1", "browser", IMAGE, AT - 3_000),
      frame("term-1", "terminal", { format: "text", text: "terminal" }, AT - 2_000),
      frame("run-1", "run", { format: "run", tail: "running" }, AT - 1_000)
    ]);
    const v = view([call({ trace: "tr-r", planStep: 2, rawState: "running" })]);
    const facts = liveFacts(task(), v, observation);
    expect(facts.tabs).toEqual(["browser", "terminal", "run"]);
    expect(facts.primary).toBe("run");
    expect(facts.step).toEqual({ n: 3, total: 3, title: "验证结果" });
  });
});

describe("tailLines", () => {
  it("keeps the last N lines and reports clipping", () => {
    expect(tailLines("a\nb\nc\nd", 2)).toEqual({ shown: "c\nd", clipped: true });
    expect(tailLines("a\nb\n", 2)).toEqual({ shown: "a\nb", clipped: false });
    expect(tailLines("", 2)).toEqual({ shown: "", clipped: false });
  });
});
