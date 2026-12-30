import { describe, expect, it } from "vitest";
import {
  callFailureCode,
  callFailureText,
  endedTestTaskCount,
  endedTestTasks,
  formatClock,
  formatDuration,
  homeStatus,
  isTestTask,
  otherRunningCount,
  otherRunningTasks,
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
    // Unknown client count: stay neutral. Zero connections: waiting with the connect action.
    // At least one live/recent credential: connected but idle (never "waiting").
    expect(homeStatus({ ...base, locale: "zh" })).toEqual({ kind: "idle", tone: "idle", text: "空闲 · 当前没有任务" });
    expect(homeStatus({ ...base, connectedClients: 0, locale: "zh" })).toEqual({
      kind: "waiting",
      tone: "idle",
      text: "还没有 AI 连接"
    });
    expect(homeStatus({ ...base, connectedClients: 0, locale: "en" }).text).toBe("No AI connected yet");
    expect(homeStatus({ ...base, connectedClients: 1, locale: "zh" })).toEqual({
      kind: "idle",
      tone: "idle",
      text: "AI 已连接 · 当前没有任务"
    });
    expect(homeStatus({ ...base, connectedClients: 2, locale: "en" }).text).toBe("AI connected · no task right now");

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

    // Viewing a past record while one other task is still running names the running count instead
    // of claiming the AI is working on what the operator is looking at.
    const ended = task({ id: "task-old", state: "completed", endedAtMs: 1_500 });
    const historyWithOneOther = homeStatus({ ...base, tasks: [running, ended], selected: ended });
    expect(historyWithOneOther).toEqual({ kind: "running", tone: "operating", text: "1 个任务运行中" });
    expect(homeStatus({ ...base, tasks: [running, ended], selected: ended, locale: "en" }).text).toBe("1 task running");
    expect(homeStatus({ ...base, tasks: [running, ended], selected: running }).text).toBe("AI 正在操作");
    expect(homeStatus({ ...base, tasks: [running, ended], selected: null }).text).toBe("AI 正在操作");
    expect(homeStatus({ ...base, tasks: [running, ended], selected: null, locale: "en" }).text).toBe("AI is working");
    expect(homeStatus({ ...base, tasks: [running, ended], selected: ended, operatorPaused: false }).kind).toBe("running");
    const failedRunning = task({ id: "task-fail", calls: [call({ trace: "tf", tool: "runs.exec", rawState: "failed" })] });
    expect(homeStatus({ ...base, tasks: [failedRunning, ended], selected: ended }).text).toBe("1 个任务运行中 · 有失败步骤");
    expect(homeStatus({ ...base, tasks: [failedRunning], selected: failedRunning }).text).toBe("当前任务有失败步骤");

    expect(homeStatus({ ...base, tasks: [running], selected: running, operatorPaused: true })).toEqual({ kind: "paused", tone: "warn", text: "AI 已暂停" });
    expect(homeStatus({ ...base, tasks: [task({ paused: true })], selected: null }).kind).toBe("paused");

    const failed = task({ calls: [call({ trace: "t1", tool: "runs.exec", rawState: "failed" })] });
    const failedStatus = homeStatus({ ...base, tasks: [failed], selected: failed });
    expect(failedStatus.kind).toBe("failed");
    expect(failedStatus.text).toBe("当前任务有失败步骤");
    expect(failedStatus.tone).toBe("warn");
    // A failure on a task the operator is not looking at is still surfaced without claiming it
    // is the selected record; two running tasks keep the count and the failure fact.
    expect(homeStatus({ ...base, tasks: [failedRunning, running], selected: running }).text).toBe("2 个任务运行中 · 有失败步骤");
    expect(homeStatus({ ...base, tasks: [failedRunning, running], selected: running }).kind).toBe("failed");
    expect(homeStatus({ ...base, tasks: [failedRunning], selected: failedRunning, operatorPaused: true }).text).toBe("AI 已暂停");
    expect(
      homeStatus({ ...base, tasks: [failedRunning, task({ id: "task-other" }), task({ id: "task-more" })], selected: null }).text
    ).toBe("3 个任务运行中 · 有失败步骤");

    // A legacy handed-over task has no live card and the AI is paused: the topbar must not claim
    // AI activity. A hydrated list row carries paused=true, so this also proves that flag does not
    // turn the handover into a generic pause.
    const handedOver = task({ id: "task-hand", state: "handed_over", paused: true });
    expect(homeStatus({ ...base, tasks: [handedOver], selected: handedOver })).toEqual({
      kind: "handed_over",
      tone: "muted",
      text: "已交接 · AI 已暂停"
    });
    expect(homeStatus({ ...base, tasks: [handedOver], selected: handedOver, locale: "en" })).toEqual({
      kind: "handed_over",
      tone: "muted",
      text: "Handed over · AI paused"
    });
    expect(homeStatus({ ...base, tasks: [handedOver, done], selected: handedOver }).text).toBe("已交接 · AI 已暂停");
    expect(
      homeStatus({ ...base, tasks: [task({ id: "task-hand", state: "handed_over" }), running], selected: running }).text
    ).toBe("AI 正在操作");

    const detached = task({ aiDetached: true });
    expect(homeStatus({ ...base, tasks: [detached], selected: detached })).toEqual({ kind: "disconnected", tone: "warn", text: "AI 已断开" });

    // Before the feed has ever been live, a pending connection is not a lost connection.
    expect(homeStatus({ ...base, feedLive: false, feedEverLive: false, tasks: [running], selected: running })).toEqual({ kind: "connecting", tone: "muted", text: "连接中…" });
    expect(homeStatus({ ...base, feedLive: false, feedEverLive: true, tasks: [running], selected: running })).toEqual({ kind: "reconnecting", tone: "stale", text: "实时连接中断 · 正在重连" });
    // Existing callers that only pass feedLive keep the reconnect sentence.
    expect(homeStatus({ ...base, feedLive: false, tasks: [running], selected: running })).toEqual({ kind: "reconnecting", tone: "stale", text: "实时连接中断 · 正在重连" });
    expect(homeStatus({ ...base, feedLive: false, tasksState: "connecting" })).toEqual({ kind: "connecting", tone: "muted", text: "连接中…" });
    // A failed list read with no rows is a named error, not "waiting for a client".
    expect(homeStatus({ ...base, tasksState: "failed", connectedClients: 0 })).toEqual({
      kind: "failed",
      tone: "warn",
      text: "任务列表读取失败"
    });
  });

  it("never claims local AI activity or the local pause when observing a remote machine", () => {
    const running = task();
    const remoteIdle = homeStatus({ ...base, remote: true, connectedClients: 0 });
    expect(remoteIdle).toEqual({ kind: "idle", tone: "idle", text: "只读观察 · 没有运行中的任务" });
    expect(remoteIdle.text).not.toContain("等待");
    const remoteOne = homeStatus({ ...base, remote: true, tasks: [running], selected: running });
    expect(remoteOne).toEqual({ kind: "running", tone: "operating", text: "只读观察 · 1 个任务运行中" });
    expect(remoteOne.text).not.toContain("AI 正在操作");
    const remoteTwo = homeStatus({ ...base, remote: true, tasks: [running, task({ id: "task-2" })], selected: null });
    expect(remoteTwo.text).toBe("只读观察 · 2 个任务运行中");
    expect(homeStatus({ ...base, remote: true, tasks: [running], selected: running, locale: "en" }).text).toBe(
      "Read-only · 1 task running"
    );
    const remoteHanded = task({ id: "task-hand", state: "handed_over" });
    expect(homeStatus({ ...base, remote: true, tasks: [remoteHanded], selected: remoteHanded })).toEqual({
      kind: "handed_over",
      tone: "muted",
      text: "只读观察 · 已交接"
    });
    expect(homeStatus({ ...base, remote: true, tasks: [remoteHanded], selected: remoteHanded }).text).not.toContain("AI 正在操作");
    // The local operator pause does not govern the remote machine.
    expect(homeStatus({ ...base, remote: true, tasks: [running], selected: running, operatorPaused: true }).kind).toBe("running");
    // A remote task's own paused flag is named, without the local "AI 已暂停" claim.
    expect(homeStatus({ ...base, remote: true, tasks: [task({ paused: true })], selected: null })).toEqual({
      kind: "paused",
      tone: "warn",
      text: "只读观察 · AI 已暂停"
    });
    expect(homeStatus({ ...base, remote: true, tasks: [task({ aiDetached: true })], selected: task({ aiDetached: true }) })).toEqual({
      kind: "disconnected",
      tone: "warn",
      text: "只读观察 · AI 已断开"
    });
    const remoteFailed = task({ calls: [call({ trace: "tf", tool: "runs.exec", rawState: "failed" })] });
    expect(homeStatus({ ...base, remote: true, tasks: [remoteFailed], selected: remoteFailed })).toEqual({
      kind: "failed",
      tone: "warn",
      text: "只读观察 · 1 个任务运行中 · 有失败步骤"
    });
    expect(homeStatus({ ...base, remote: true, tasksState: "failed", selected: null }).text).toBe("只读任务列表读取失败");
  });

  it("counts the other running tasks besides the selected one", () => {
    const tasks = [task(), task({ id: "task-2" }), task({ id: "task-3", state: "completed" })];
    expect(otherRunningCount(tasks, "task-1")).toBe(1);
    expect(otherRunningCount(tasks, null)).toBe(2);
    expect(otherRunningCount([], "task-1")).toBe(0);
    const third = task({ id: "task-3", state: "handed_over", lastActivityMs: 5_000 });
    // A legacy handed-over task is not AI-running: there is no live card to follow or count.
    expect(otherRunningTasks([...tasks, third], "task-1").map((entry) => entry.id)).toEqual(["task-2"]);
    expect(otherRunningCount([...tasks, third], "task-1")).toBe(1);
    expect(otherRunningTasks(tasks, "missing").map((entry) => entry.id)).toEqual(["task-1", "task-2"]);
  });
});

describe("release test task detection (mirrors the device clear-tests rule)", () => {
  it("matches the probe client and R-3 probe titles, only for api-origin tasks", () => {
    const probeClient = { name: "Summrise Release Probe 2.2.19", version: "2.2.19" };
    expect(isTestTask(task({ client: probeClient, title: "核对 checkout 页面" }))).toBe(true);
    expect(isTestTask(task({ client: { name: "Summrise Release Probe", version: "" } }))).toBe(true);
    expect(isTestTask(task({ client: { name: "Summrise Release Probe Extra", version: "" } }))).toBe(true);
    expect(isTestTask(task({ client: { name: "Summrise Release", version: "" } }))).toBe(false);
    expect(isTestTask(task({ client: { name: "summrise release probe", version: "" } }))).toBe(false);
    // A bare Release… title is not an explicit probe marker: a real task can start with it.
    expect(isTestTask(task({ title: "Release probe 2.2.19" }))).toBe(false);
    expect(isTestTask(task({ title: "  Release acceptance run" }))).toBe(false);
    expect(isTestTask(task({ title: "Release notes 2.2.22" }))).toBe(false);
    expect(isTestTask(task({ title: "release probe 2.2.19" }))).toBe(false);
    expect(isTestTask(task({ title: "R-3 probe 2.2.19" }))).toBe(true);
    expect(isTestTask(task({ title: "R-3 acceptance PROBE" }))).toBe(true);
    expect(isTestTask(task({ title: "  R-3 2.2.19 PROBE run" }))).toBe(true);
    expect(isTestTask(task({ title: "R-3 probe" }))).toBe(true);
    expect(isTestTask(task({ title: "R-3" }))).toBe(false);
    expect(isTestTask(task({ title: "R-3 acceptance run" }))).toBe(false);
    expect(isTestTask(task({ title: "TAPD 文档上传F盘" }))).toBe(false);
    expect(isTestTask(task({ title: "Release probe", origin: "auto" }))).toBe(false);
    expect(isTestTask(task({ title: "Release probe", origin: "legacy_txn" }))).toBe(false);
    expect(isTestTask(task({ client: probeClient, origin: "auto" }))).toBe(false);
    expect(isTestTask(task({ client: null, title: "自动巡检测试" }))).toBe(false);
  });

  it("selects only ended test tasks and excludes running/handed-over probes and real records", () => {
    const tasks = [
      task({ id: "ended-client", state: "completed", title: "任意标题", client: { name: "Summrise Release Probe 2.2.19", version: "2.2.19" } }),
      task({ id: "ended-release", state: "aborted", title: "Release probe 2.2.19", client: { name: "Summrise Release Probe", version: "" } }),
      task({ id: "ended-r3", state: "expired", title: "R-3 probe 2.2.19" }),
      task({ id: "running-probe", state: "running", title: "Release live probe 2.2.19", client: { name: "Summrise Release Probe", version: "" } }),
      task({ id: "handed-over-probe", state: "handed_over", title: "Release handed over probe", client: { name: "Summrise Release Probe", version: "" } }),
      task({ id: "auto-release", state: "completed", origin: "auto", title: "Release probe 2.2.19" }),
      task({ id: "real-release-title", state: "completed", title: "Release notes 2.2.22" }),
      task({ id: "real-ended", state: "completed", title: "核对 checkout 页面" }),
      task({ id: "real-running", state: "running", title: "修复 checkout 布局" })
    ];
    expect(endedTestTasks(tasks).map((entry) => entry.id)).toEqual(["ended-client", "ended-release", "ended-r3"]);
    expect(endedTestTaskCount(tasks)).toBe(3);
    expect(endedTestTaskCount([])).toBe(0);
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
    expect(taskStateLabel(task(), "zh", { globalPaused: true })).toEqual({ label: "已暂停", tone: "warn" });
    expect(taskStateLabel(task(), "en", { globalPaused: true })).toEqual({ label: "Paused", tone: "warn" });
    expect(taskStateLabel(task(), "zh", { failed: true })).toEqual({ label: "进行中 · 有失败步骤", tone: "warn" });
    expect(taskStateLabel(task(), "en", { failed: true })).toEqual({ label: "Running · a step failed", tone: "warn" });
    // The failure suffix belongs to a running task; an ended task keeps its own state word.
    expect(taskStateLabel(task({ state: "completed" }), "zh", { failed: true })).toEqual({ label: "已完成", tone: "ok" });
    // A remote task's own paused flag still wins without the local pause.
    expect(taskStateLabel(task({ paused: true }), "zh", { globalPaused: false })).toEqual({ label: "已暂停", tone: "warn" });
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
    expect(callFailureText({ state: "refused", refusal: null, reason: "session_not_owned", errorKind: null })).toBe("会话已交接");
    expect(callFailureText({ state: "failed", refusal: null, reason: "worker_unavailable", errorKind: null })).toContain("运行器");
    // An unknown code reads as plain "失败"; the raw code travels separately for diagnostics.
    expect(callFailureText({ state: "failed", refusal: null, reason: "weird_code", errorKind: null })).toBe("失败");
    expect(callFailureText({ state: "failed", refusal: null, reason: "weird_code", errorKind: null }, "en")).toBe("Failed");
    expect(callFailureCode({ state: "failed", refusal: null, reason: "weird_code", errorKind: null })).toBe("weird_code");
    expect(callFailureCode({ state: "failed", refusal: null, reason: "executed_failure", errorKind: null })).toBeNull();
    expect(callFailureCode({ state: "done", refusal: null, reason: "weird_code", errorKind: null })).toBeNull();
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

  it("hides lifecycle/bookkeeping cards (and their matched frames), keeps action tools, and drops runs.exec duplicate args", () => {
    const calls = [
      call({ trace: "tr-begin", tool: "task.begin", title: "Start task", argsSummary: "修复 checkout 布局", startedAtMs: 900, endedAtMs: 950, ms: 50 }),
      call({ trace: "tr-update", tool: "task.update", title: "Update task", argsSummary: "step 1", startedAtMs: 960, endedAtMs: 970, ms: 10 }),
      call({ trace: "tr-status", tool: "task.status", title: "Check task", startedAtMs: 975, endedAtMs: 980, ms: 5 }),
      call({ trace: "tr-list", tool: "task.list", title: "List tasks", startedAtMs: 985, endedAtMs: 990, ms: 5 }),
      call({ trace: "tr-end", tool: "task.end", title: "End task", startedAtMs: 995, endedAtMs: 999, ms: 4 }),
      call({ trace: "tr-handback", tool: "task.handback", title: "交还任务", argsSummary: "all", startedAtMs: 1_000, endedAtMs: 1_100, ms: 100 }),
      call({ trace: "tr-run", tool: "runs.exec", title: "Run npm test", argsSummary: "{\"command\":\"npm\",\"args\":[\"test\"]}", rawState: "running", startedAtMs: 1_200, endedAtMs: null, ms: null, sessionId: "run:1", runId: "run-1" }),
      call({ trace: "tr-read", tool: "files.read", title: "读取文件", argsSummary: "src/a.ts", startedAtMs: 1_300, endedAtMs: 1_400, ms: 100 })
    ];
    const t = task({ calls });
    const view = aiTaskView(t, { nowMs: 2_000 });
    const base = { task: t, view };
    const observation = observeWith("task-1", [
      { taskId: "task-1", sessionId: "sess-begin", kind: "terminal", tool: "task.begin", call: "tr-begin", client: null, state: "done", seq: 1, atMs: 940, frame: { format: "text", text: "begin frame", bytes: 11 } } as never,
      { taskId: "task-1", sessionId: "run:1", kind: "run", tool: "runs.exec", call: "tr-run", client: null, state: "running", seq: 2, atMs: 1_500, frame: { format: "run", runId: "run-1", runState: "running", tail: "✓ test", bytes: 6 } } as never
    ]);
    const entries = threadEntries({ ...base, observation });
    const traces = entries.map((entry) => entry.trace);
    expect(traces).toEqual(["tr-handback", "tr-run", "tr-read"]);
    for (const lifecycle of ["task.begin", "task.update", "task.status", "task.list", "task.end"]) {
      expect(entries.some((entry) => entry.tool === lifecycle)).toBe(false);
      expect(entries.some((entry) => entry.frameOnly && entry.tool === lifecycle)).toBe(false);
    }
    // The frame matched to a hidden lifecycle card is consumed (never re-emitted as frame-only).
    expect(entries.some((entry) => entry.frameOnly && entry.tool === "task.begin")).toBe(false);
    expect(entries.some((entry) => entry.output?.text === "begin frame")).toBe(false);
    // task.handback is a meaningful action tool and stays visible with its args.
    const handback = entries.find((entry) => entry.trace === "tr-handback")!;
    expect(handback.tool).toBe("task.handback");
    expect(handback.argsSummary).toBe("all");
    // runs.exec hides the duplicate JSON args row but keeps its matched output; other tools keep args.
    const run = entries.find((entry) => entry.trace === "tr-run")!;
    expect(run.argsSummary).toBe("");
    expect(run.output).toEqual({ kind: "text", text: "✓ test", truncated: false });
    const read = entries.find((entry) => entry.trace === "tr-read")!;
    expect(read.argsSummary).toBe("src/a.ts");
  });
});
