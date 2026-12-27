import { describe, expect, it } from "vitest";
import {
  callFailureText,
  formatClock,
  formatDuration,
  homeStatus,
  otherRunningCount,
  recentTaskMeta,
  taskOriginLabel,
  taskStateLabel,
  threadEntries
} from "./dHomeModel";
import { aiTaskView, type AiCall, type AiTask } from "./localAiModel";
import { observeApplyFrame, emptyObserveState, type ObserveState } from "./observeState";

function call(patch: Partial<AiCall> & { trace: string; tool: string }): AiCall {
  return {
    taskId: "task-1",
    planStep: null,
    stepTitle: null,
    title: null,
    argsSummary: "",
    rawState: "completed",
    reason: null,
    errorKind: null,
    outcome: null,
    startedAtMs: 1_000,
    endedAtMs: 1_400,
    ms: 400,
    sessionId: null,
    runId: null,
    window: null,
    approvalId: null,
    client: null,
    ...patch
  };
}

function task(patch: Partial<AiTask> = {}): AiTask {
  return {
    id: "task-1",
    title: "修复 checkout 布局",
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
    sessionLimit: 128,
    client: { name: "DSH", version: "0.9.0" },
    ...patch
  };
}

function observeWith(taskId: string, frames: Parameters<typeof observeApplyFrame>[1][]): ObserveState {
  let state = emptyObserveState();
  state = { ...state, phase: "live" };
  for (const frame of frames) state = observeApplyFrame(state, { ...frame, taskId } as never, 2_000);
  return state;
}

describe("the home status matrix", () => {
  const base = { tasks: [] as AiTask[], selected: null as AiTask | null, operatorPaused: false, feedLive: true, tasksState: "ok" as const };
  it("covers waiting, idle, history, running, paused, failed, disconnected, reconnecting and connecting", () => {
    expect(homeStatus({ ...base, locale: "zh" })).toEqual({ kind: "waiting", tone: "idle", text: "等待 AI 客户端" });
    expect(homeStatus({ ...base, locale: "en" }).text).toBe("Waiting for an AI client");

    const done = task({ state: "completed", endedAtMs: 9_000 });
    const idle = homeStatus({ ...base, tasks: [done], selected: done });
    expect(idle.kind).toBe("history");
    expect(idle.text).toBe("AI 空闲");
    expect(homeStatus({ ...base, tasks: [done], selected: null }).kind).toBe("idle");

    const running = task();
    const one = homeStatus({ ...base, tasks: [running], selected: running });
    expect(one).toEqual({ kind: "running", tone: "operating", text: "AI 正在操作" });
    const second = task({ id: "task-2", title: "自动巡检" });
    expect(homeStatus({ ...base, tasks: [running, second], selected: running }).text).toBe("2 个任务运行中");
    expect(homeStatus({ ...base, tasks: [running, second], selected: running, locale: "en" }).text).toBe("2 tasks running");

    expect(homeStatus({ ...base, tasks: [running], selected: running, operatorPaused: true })).toEqual({ kind: "paused", tone: "warn", text: "AI 已暂停" });
    expect(homeStatus({ ...base, tasks: [task({ paused: true })], selected: null }).kind).toBe("paused");

    const failed = task({ calls: [call({ trace: "t1", tool: "runs.exec", rawState: "failed" })] });
    const failedStatus = homeStatus({ ...base, tasks: [failed], selected: failed });
    expect(failedStatus.kind).toBe("failed");
    expect(failedStatus.text).toContain("最近运行失败");
    expect(failedStatus.tone).toBe("warn");

    const detached = task({ aiDetached: true });
    expect(homeStatus({ ...base, tasks: [detached], selected: detached })).toEqual({ kind: "disconnected", tone: "warn", text: "AI 已断开" });

    expect(homeStatus({ ...base, feedLive: false, tasks: [running], selected: running })).toEqual({ kind: "reconnecting", tone: "stale", text: "实时连接中断 · 正在重连" });
    expect(homeStatus({ ...base, feedLive: false, tasksState: "connecting" })).toEqual({ kind: "connecting", tone: "muted", text: "连接中…" });
  });

  it("counts the other running tasks besides the selected one", () => {
    const tasks = [task(), task({ id: "task-2" }), task({ id: "task-3", state: "completed" })];
    expect(otherRunningCount(tasks, "task-1")).toBe(1);
    expect(otherRunningCount(tasks, null)).toBe(2);
    expect(otherRunningCount([], "task-1")).toBe(0);
  });
});

describe("thread and task formatting", () => {
  it("formats clocks, durations, states and origin without guessing", () => {
    expect(formatClock(0)).toMatch(/^\d{2}:\d{2}$/);
    expect(formatClock(0, true)).toMatch(/^\d{2}:\d{2}:\d{2}$/);
    expect(formatClock(0)).toBe(formatClock(0));
    expect(formatClock(null)).toBeNull();
    expect(formatDuration(400)).toBe("0.4s");
    expect(formatDuration(1_800)).toBe("1.8s");
    expect(formatDuration(12_000)).toBe("12s");
    expect(formatDuration(65_000)).toBe("1m 05s");
    expect(formatDuration(null)).toBeNull();

    expect(taskStateLabel(task()).label).toBe("进行中");
    expect(taskStateLabel(task({ paused: true }))).toEqual({ label: "已暂停", tone: "warn" });
    expect(taskStateLabel(task({ state: "aborted" })).label).toBe("已中止");
    expect(taskStateLabel(task({ state: "completed" }), "en").label).toBe("Completed");

    expect(taskOriginLabel(task())).toBe("来源 本机 AI · 客户端 DSH 0.9.0");
    expect(taskOriginLabel(task({ client: null }))).toBe("来源 本机 AI");
    expect(taskOriginLabel(task(), "en")).toBe("Source This machine AI · Client DSH 0.9.0");
    expect(taskOriginLabel(task(), "zh", true, "attic")).toBe("来源 群组 · attic · 客户端 DSH 0.9.0");
    const meta = recentTaskMeta(task({ startedAtMs: Date.UTC(2026, 11, 27, 9, 21) }), Date.UTC(2026, 11, 27, 12, 0));
    expect(meta).toContain("DSH 0.9.0");
    expect(meta).toMatch(/\d{2}:\d{2}/);
  });

  it("maps failure/refusal reasons honestly and never invents one", () => {
    expect(callFailureText({ state: "failed", refusal: null, reason: "executed_failure", errorKind: null })).toBe("运行失败（退出码非 0）");
    expect(callFailureText({ state: "refused", refusal: null, reason: "approval_unavailable", errorKind: null })).toContain("没有审批入口");
    expect(callFailureText({ state: "failed", refusal: null, reason: "weird_code", errorKind: null })).toBe("失败（weird_code）");
    expect(callFailureText({ state: "failed", refusal: null, reason: null, errorKind: null })).toBeNull();
    expect(callFailureText({ state: "done", refusal: null, reason: "executed_failure", errorKind: null })).toBeNull();
  });

  it("builds entries from calls + observation frames with inline output, screenshots and file attachments; no prompt bubble", () => {
    const calls = [
      call({ trace: "tr-f1", tool: "files.read", title: "读取 checkout 页面", argsSummary: "src/pages/checkout/index.tsx", startedAtMs: 1_000, endedAtMs: 1_200, ms: 200 }),
      call({ trace: "tr-r1", tool: "runs.exec", title: "运行测试", argsSummary: "npm run test:e2e", rawState: "running", startedAtMs: 1_300, endedAtMs: null, ms: null, sessionId: "run:run-1", runId: "run-1" }),
      call({ trace: "tr-b1", tool: "browser.navigate", title: "打开页面", argsSummary: "localhost:3000/checkout", rawState: "completed", startedAtMs: 1_500, endedAtMs: 1_800, ms: 300, sessionId: "sess-b1" }),
      call({ trace: "tr-x1", tool: "runs.exec", title: "失败命令", argsSummary: "npm test", rawState: "failed", reason: "executed_failure", startedAtMs: 1_900, endedAtMs: 2_000, ms: 100 }),
      call({ trace: "tr-c1", tool: "files.move", title: "归档", argsSummary: "a -> b", rawState: "cancelled", startedAtMs: 2_100, endedAtMs: 2_200, ms: 100 })
    ];
    const t = task({ plan: ["读取", "运行", "验证"], calls });
    const base = { task: t, view: aiTaskView(t, { nowMs: 2_500 }) };
    const noObs = threadEntries({ ...base, observation: null });
    expect(noObs.map((entry) => entry.trace)).toEqual(["tr-f1", "tr-r1", "tr-b1", "tr-x1", "tr-c1"]);
    expect(noObs[0]!.attachment).toBe("src/pages/checkout/index.tsx");
    expect(noObs[0]!.output).toBeNull();
    expect(noObs[3]!.failureText).toBe("运行失败（退出码非 0）");
    expect(noObs[4]!.state).toBe("cancelled");
    expect(JSON.stringify(noObs)).not.toContain("user");

    const observation = observeWith("task-1", [
      { taskId: "task-1", sessionId: "run:run-1", kind: "run", tool: "runs.exec", call: "tr-r1", client: null, state: "running", seq: 1, atMs: 1_800, frame: { format: "run", runId: "run-1", runState: "running", tail: "✓ a\n✓ b", bytes: 8 } } as never,
      { taskId: "task-1", sessionId: "sess-b1", kind: "browser", tool: "browser.navigate", call: "tr-b1", client: null, state: "done", seq: 2, atMs: 1_900, frame: { format: "image", mime: "image/png", data: "AAAA", width: 10, height: 8 } } as never
    ]);
    const withObs = threadEntries({ ...base, observation });
    const run = withObs.find((entry) => entry.trace === "tr-r1")!;
    expect(run.output).toEqual({ kind: "text", text: "✓ a\n✓ b", truncated: false });
    const shot = withObs.find((entry) => entry.trace === "tr-b1")!;
    expect(shot.image).toEqual({ mime: "image/png", data: "AAAA", width: 10, height: 8 });
    // An observation frame with no matching call card still shows as its own read-only entry.
    const extra = observeWith("task-1", [
      { taskId: "task-1", sessionId: "run:run-x", kind: "run", tool: "runs.exec", call: "tr-unknown", client: null, state: "running", seq: 1, atMs: 1_200, frame: { format: "run", runId: "run-x", tail: "orphan line", bytes: 11 } } as never
    ]);
    const orphanEntries = threadEntries({ ...base, observation: extra });
    expect(orphanEntries.some((entry) => entry.frameOnly && entry.output?.text === "orphan line")).toBe(true);
    // No plan → no plan block in the view; what the thread shows comes only from the records.
    const noPlan = task({ calls: [] });
    expect(aiTaskView(noPlan).hasPlan).toBe(false);
    expect(threadEntries({ task: noPlan, view: aiTaskView(noPlan), observation: null })).toEqual([]);
  });
});
