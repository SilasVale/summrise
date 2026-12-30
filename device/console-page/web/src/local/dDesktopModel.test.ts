import { describe, expect, it } from "vitest";
import {
  DESKTOP_FOLLOW_HYSTERESIS_MS,
  DESKTOP_FOLLOW_IDLE_MS,
  DESKTOP_TAIL_LINE_MAX,
  desktopFollowTarget,
  desktopPlaywrightProgress,
  desktopRunFacts,
  desktopRunningTasks,
  desktopSelectedSummary,
  desktopTailLine,
  desktopTaskIsRunning,
  desktopTaskFailures,
  desktopTaskHasFailure,
  desktopTaskLastTool,
  desktopTaskSummaries,
  desktopTopbarStatus
} from "./dDesktopModel";
import { AI_TASK_SESSION_LIMIT, aiCallTitle, type AiCall, type AiTask } from "./localAiModel";
import type { ObservedFrame } from "./observeState";
import type { TaskTails } from "./dDesktopTypes";
import type { TaskRunEntry } from "./taskRuns";
import type { RunRecord } from "../runFormat";

function call(over: Partial<AiCall> = {}): AiCall {
  return {
    trace: "tr-1",
    taskId: "task-a",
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
    id: "task-a",
    title: "Task a",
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

function observedFrame(over: Partial<ObservedFrame> = {}): ObservedFrame {
  return {
    sessionId: "run:r1",
    kind: "run",
    tool: "runs.exec",
    call: "tr-1",
    state: "running",
    seq: 1,
    atMs: 1_500,
    firstAtMs: 1_300,
    frame: { format: "run", tail: "line", runState: "running" },
    problem: null,
    revision: 1,
    ...over
  };
}

function entry(over: Partial<TaskRunEntry> = {}): TaskRunEntry {
  return {
    key: "run:r1",
    runId: "r1",
    ordinal: 1,
    call: null,
    callTrace: "tr-1",
    session: null,
    observed: null,
    frame: null,
    commandHint: "",
    startedAtMs: 1_000,
    callState: null,
    stateWord: "",
    ...over
  };
}

function record(over: Partial<RunRecord> = {}): RunRecord {
  return {
    id: "r1",
    command: "npm",
    args: ["run", "test:e2e"],
    cwd: "/repo",
    exit_code: 0,
    timed_out: false,
    duration_ms: 1_000,
    started_at_ms: 1_000,
    stdout_bytes: 10,
    stderr_bytes: 0,
    ...over
  };
}

function tails(over: Partial<TaskTails> = {}): TaskTails {
  return { phase: "live", byTask: {}, ...over };
}

describe("desktopRunningTasks", () => {
  it("keeps only AI-running rows, newest activity first, stable ties", () => {
    const tasks = [
      task({ id: "t-old", lastActivityMs: 1_000, startedAtMs: 500 }),
      task({ id: "t-b", lastActivityMs: 2_000, startedAtMs: 1_500 }),
      task({ id: "t-a", lastActivityMs: 2_000, startedAtMs: 1_500 }),
      task({ id: "t-late", lastActivityMs: 2_000, startedAtMs: 2_500 }),
      task({ id: "t-hand", state: "handed_over", lastActivityMs: 3_000, startedAtMs: 100 }),
      task({ id: "t-done", state: "completed", lastActivityMs: 9_000 }),
      task({ id: "t-aborted", state: "aborted", lastActivityMs: 9_000 }),
      task({ id: "t-null", lastActivityMs: null, startedAtMs: 100 })
    ];
    const before = tasks.map((item) => item.id);
    expect(desktopRunningTasks(tasks).map((item) => item.id)).toEqual(["t-late", "t-a", "t-b", "t-old", "t-null"]);
    // Pure: the input array is not reordered.
    expect(tasks.map((item) => item.id)).toEqual(before);
    expect(desktopRunningTasks([])).toEqual([]);
    // A legacy handed-over row is active work for the operator, but the AI is not running it and
    // no live card exists: it must never enter the running set.
    const handed = task({ id: "t-hand", state: "handed_over" });
    expect(desktopTaskIsRunning(handed)).toBe(false);
    expect(desktopTaskIsRunning(task({ id: "t-run", state: "running" }))).toBe(true);
    expect(desktopRunningTasks([handed])).toEqual([]);
    expect(desktopRunningTasks([handed, task({ id: "t-run" })]).map((item) => item.id)).toEqual(["t-run"]);
  });
});

describe("task failures and summaries", () => {
  it("prefers the C2 failures counter and falls back to failed call cards", () => {
    const failedCalls = [
      call({ trace: "a", rawState: "failed" }),
      call({ trace: "b", rawState: "failed" }),
      call({ trace: "c", rawState: "completed" })
    ];
    expect(desktopTaskFailures(task({ calls: failedCalls }))).toBe(2);
    expect(desktopTaskHasFailure(task({ calls: failedCalls }))).toBe(true);
    // C2 present wins even when it differs from the known call cards.
    expect(desktopTaskFailures(task({ failures: 3, calls: failedCalls }))).toBe(3);
    expect(desktopTaskFailures(task({ failures: 0, calls: failedCalls }))).toBe(0);
    // ... but a failed call still marks "has failure" (task stays running + 含失败).
    expect(desktopTaskHasFailure(task({ failures: 0, calls: failedCalls }))).toBe(true);
    expect(desktopTaskHasFailure(task({ failures: 2, calls: [] }))).toBe(true);
    expect(desktopTaskFailures(task({}))).toBe(0);
    expect(desktopTaskHasFailure(task({}))).toBe(false);
  });

  it("derives last tool from C2 or the newest call card, never invented", () => {
    expect(desktopTaskLastTool(task({ lastTool: "runs.exec", calls: [call({ tool: "browser.open" })] }))).toBe("runs.exec");
    expect(desktopTaskLastTool(task({ lastTool: null }))).toBeNull();
    expect(desktopTaskLastTool(task({ calls: [call({ trace: "a", tool: "files.write", startedAtMs: 1 }), call({ trace: "b", tool: "runs.exec", startedAtMs: 2 })] }))).toBe("runs.exec");
    expect(desktopTaskLastTool(task({}))).toBeNull();
  });

  it("builds summaries: active call running > waiting > last, failures, elapsed, tail", () => {
    const runningTask = task({
      id: "t-run",
      startedAtMs: 1_000,
      lastActivityMs: 1_500,
      calls: [call({ trace: "r1", rawState: "running", startedAtMs: 1_000 }), call({ trace: "w1", rawState: "waiting_approval", startedAtMs: 1_200 }), call({ trace: "d1", rawState: "completed", startedAtMs: 900, endedAtMs: 950, ms: 50 })]
    });
    const waitingTask = task({
      id: "t-wait",
      calls: [call({ trace: "w2", rawState: "waiting_approval", startedAtMs: 1_000 }), call({ trace: "d2", rawState: "completed", startedAtMs: 800, endedAtMs: 850 })]
    });
    const doneTask = task({ id: "t-done", state: "completed", startedAtMs: 1_000, endedAtMs: 2_000, calls: [call({ trace: "d3", rawState: "failed", startedAtMs: 1_000 })] });
    const tail = { line: "latest line", atMs: 1_400, tool: "runs.exec", title: "运行端到端测试" };
    const summaries = desktopTaskSummaries([runningTask, waitingTask, doneTask], tails({ byTask: { "t-run": tail } }), 5_000);
    expect(summaries.map((summary) => summary.task.id)).toEqual(["t-run", "t-wait", "t-done"]);

    const first = summaries[0]!;
    expect(first.running).toBe(true);
    expect(first.elapsedMs).toBe(4_000);
    expect(first.activeCall?.trace).toBe("r1");
    expect(first.activeCall?.state).toBe("running");
    expect(first.failures).toBe(0);
    expect(first.hasFailure).toBe(false);
    expect(first.tail).toEqual(tail);
    expect(first.view.task).toBe(runningTask);

    const second = summaries[1]!;
    expect(second.activeCall?.trace).toBe("w2");
    expect(second.activeCall?.state).toBe("waiting");
    expect(second.tail).toBeNull();

    const third = summaries[2]!;
    expect(third.running).toBe(false);
    expect(third.elapsedMs).toBeNull();
    expect(third.activeCall?.trace).toBe("d3");
    expect(third.failures).toBe(1);
    expect(third.hasFailure).toBe(true);
  });

  it("seeds the live active call from C2 active_call when a summary-only task has no calls", () => {
    // Real /api/local/tasks summaries carry no calls array: the C2 active_call is the live card.
    const summaryOnly = task({
      id: "t-sum",
      title: "修复 checkout 布局",
      failures: 1,
      lastTool: "runs.exec",
      activeCall: { tool: "runs.exec", title: "运行端到端测试", startedAtMs: 2_000 }
    });
    expect(summaryOnly.calls).toEqual([]);
    const [summary] = desktopTaskSummaries([summaryOnly], tails(), 5_000);
    expect(summary!.activeCall).toMatchObject({
      trace: "seed:runs.exec",
      tool: "runs.exec",
      title: "运行端到端测试",
      state: "running",
      window: "runs",
      elapsedMs: 3_000,
      meta: "",
      refusal: null,
      durationMs: null,
      approvalId: null
    });
    expect(summary!.activeCall!.call).toMatchObject({ taskId: "t-sum", tool: "runs.exec", rawState: "running", startedAtMs: 2_000, trace: "seed:runs.exec" });
    expect(summary!.activeCall!.call.window).toBe("runs");
    expect(summary!.failures).toBe(1);
    expect(summary!.hasFailure).toBe(true);
    expect(summary!.running).toBe(true);

    // A null seed title derives the same action title the call cards use; unknown start → no elapsed.
    const [untitled] = desktopTaskSummaries([task({ id: "t-seed2", activeCall: { tool: "browser.eval", title: null, startedAtMs: null } })], tails(), 5_000);
    expect(untitled!.activeCall).toMatchObject({ tool: "browser.eval", title: aiCallTitle("browser.eval", undefined), state: "running", window: "browser", elapsedMs: null });
    expect(untitled!.activeCall!.call.startedAtMs).toBeNull();

    // A real running/waiting card always wins over the seed.
    const realRunning = task({
      id: "t-real",
      activeCall: { tool: "browser.eval", title: null, startedAtMs: 100 },
      calls: [call({ trace: "r1", taskId: "t-real", tool: "runs.exec", rawState: "running", startedAtMs: 1_000 })]
    });
    expect(desktopTaskSummaries([realRunning], tails(), 3_000)[0]!.activeCall!.trace).toBe("r1");
    const realWaiting = task({
      id: "t-wait2",
      activeCall: { tool: "browser.eval", title: null, startedAtMs: 100 },
      calls: [call({ trace: "w1", taskId: "t-wait2", tool: "runs.exec", rawState: "waiting_approval", startedAtMs: 1_000 })]
    });
    expect(desktopTaskSummaries([realWaiting], tails(), 3_000)[0]!.activeCall!.trace).toBe("w1");

    // No seed and no in-flight call: the last known card still wins.
    const lastDone = task({ id: "t-last", calls: [call({ trace: "d1", taskId: "t-last", rawState: "completed", startedAtMs: 1_000 })] });
    expect(desktopTaskSummaries([lastDone], tails(), 3_000)[0]!.activeCall!.trace).toBe("d1");
    // A done card plus a seed: the seed is the current action.
    const doneWithSeed = task({
      id: "t-ds",
      calls: [call({ trace: "d2", taskId: "t-ds", rawState: "completed", startedAtMs: 500 })],
      activeCall: { tool: "terminal.write", title: null, startedAtMs: 2_000 }
    });
    expect(desktopTaskSummaries([doneWithSeed], tails(), 3_000)[0]!.activeCall).toMatchObject({ trace: "seed:terminal.write", tool: "terminal.write", window: "terminal" });
    // An empty-tool seed is ignored (falls back to the view's last card).
    const emptySeed = task({
      id: "t-es",
      calls: [call({ trace: "d3", taskId: "t-es", rawState: "completed", startedAtMs: 500 })],
      activeCall: { tool: "", title: null, startedAtMs: 2_000 }
    });
    expect(desktopTaskSummaries([emptySeed], tails(), 3_000)[0]!.activeCall!.trace).toBe("d3");
  });

  it("builds the selected summary or null, with C2 failure counts and tail", () => {
    expect(desktopSelectedSummary(null, null, 5_000)).toBeNull();
    const selected = task({ id: "t-sel", failures: 2, calls: [call({ trace: "ok", rawState: "completed" })] });
    const summary = desktopSelectedSummary(selected, null, 3_000)!;
    expect(summary.task).toBe(selected);
    expect(summary.failures).toBe(2);
    expect(summary.hasFailure).toBe(true);
    expect(summary.elapsedMs).toBe(2_000);
    expect(summary.tail).toBeNull();
    expect(desktopSelectedSummary(task({ state: "completed" }), null, 3_000)!.elapsedMs).toBeNull();
  });
});

describe("desktopTopbarStatus", () => {
  const runningA = task({ id: "a", state: "running" });
  const runningB = task({ id: "b", state: "running" });
  const failed = task({ id: "f", state: "running", calls: [call({ trace: "f", rawState: "failed" })] });
  const c2Failed = task({ id: "c2f", state: "running", failures: 1 });
  const base = { selected: null as AiTask | null, feedLive: true, tasksState: "ok" as const, remote: false };

  it("reports connection truth first", () => {
    expect(desktopTopbarStatus({ ...base, tasks: [runningA], selected: runningA, feedLive: false })).toEqual({ tone: "stale", text: "实时连接中断 · 正在重连" });
    expect(desktopTopbarStatus({ ...base, tasks: [runningA], feedLive: false, tasksState: "failed" })).toEqual({ tone: "stale", text: "实时连接中断 · 正在重连" });
    expect(desktopTopbarStatus({ ...base, tasks: [runningA], feedLive: false, tasksState: "connecting" })).toEqual({ tone: "muted", text: "连接中…" });
    // A live feed while the list read is still connecting falls through to the real running state.
    expect(desktopTopbarStatus({ ...base, tasks: [runningA], tasksState: "connecting" })).toEqual({ tone: "operating", text: "AI 正在操作" });
  });

  it("covers the running-count / failure / idle matrix", () => {
    expect(desktopTopbarStatus({ ...base, tasks: [] })).toEqual({ tone: "idle", text: "空闲 · 无任务运行中" });
    expect(desktopTopbarStatus({ ...base, tasks: [task({ state: "completed" })] })).toEqual({ tone: "idle", text: "空闲 · 无任务运行中" });
    expect(desktopTopbarStatus({ ...base, tasks: [runningA] })).toEqual({ tone: "operating", text: "AI 正在操作" });
    expect(desktopTopbarStatus({ ...base, tasks: [failed] })).toEqual({ tone: "warn", text: "1 个任务运行中 · 有步骤失败" });
    expect(desktopTopbarStatus({ ...base, tasks: [c2Failed] })).toEqual({ tone: "warn", text: "1 个任务运行中 · 有步骤失败" });
    expect(desktopTopbarStatus({ ...base, tasks: [runningA, runningB] })).toEqual({ tone: "operating", text: "2 个任务运行中" });
    expect(desktopTopbarStatus({ ...base, tasks: [runningA, runningB, failed] })).toEqual({ tone: "warn", text: "3 个任务运行中 · 有步骤失败" });
    // A legacy handed-over task is not AI-running: report the handover honestly instead of
    // claiming AI activity; ended tasks still leave the idle state.
    expect(desktopTopbarStatus({ ...base, tasks: [task({ id: "h", state: "handed_over" }), task({ id: "c", state: "completed" })] })).toEqual({ tone: "muted", text: "已交接 · AI 已暂停" });
    expect(desktopTopbarStatus({ ...base, tasks: [task({ id: "h", state: "handed_over" })], locale: "en" })).toEqual({ tone: "muted", text: "Handed over · AI paused" });
    // A running task beside a handed-over one counts only the running task.
    expect(desktopTopbarStatus({ ...base, tasks: [task({ id: "h", state: "handed_over" }), runningA] })).toEqual({ tone: "operating", text: "AI 正在操作" });
  });

  it("reads a remote status honestly: read-only prefix, no local AI claim, failure text kept", () => {
    const remote = { ...base, remote: true };
    expect(desktopTopbarStatus({ ...remote, tasks: [] })).toEqual({ tone: "idle", text: "只读观察 · 空闲 · 无任务运行中" });
    expect(desktopTopbarStatus({ ...remote, tasks: [runningA] })).toEqual({ tone: "operating", text: "只读观察 · 1 个任务运行中" });
    expect(desktopTopbarStatus({ ...remote, tasks: [runningA, runningB] })).toEqual({ tone: "operating", text: "只读观察 · 2 个任务运行中" });
    expect(desktopTopbarStatus({ ...remote, tasks: [failed] })).toEqual({ tone: "warn", text: "1 个任务运行中 · 有步骤失败" });
    expect(desktopTopbarStatus({ ...remote, tasks: [runningA, failed] })).toEqual({ tone: "warn", text: "2 个任务运行中 · 有步骤失败" });
    expect(desktopTopbarStatus({ ...remote, tasks: [runningA], feedLive: false })).toEqual({ tone: "stale", text: "实时连接中断 · 正在重连" });
  });

  it("counts a selected running task that is ahead of the task list", () => {
    expect(desktopTopbarStatus({ ...base, tasks: [], selected: runningA })).toEqual({ tone: "operating", text: "AI 正在操作" });
    expect(desktopTopbarStatus({ ...base, tasks: [runningA], selected: runningA })).toEqual({ tone: "operating", text: "AI 正在操作" });
  });
});

describe("desktopFollowTarget", () => {
  const idleSelected = task({ id: "sel", lastActivityMs: 1_000, startedAtMs: 500 });
  const newer = task({ id: "new", lastActivityMs: 4_000, startedAtMs: 3_000 });

  it("keeps the selection when fixed or when nothing is running", () => {
    const keep = (over: Partial<Parameters<typeof desktopFollowTarget>[0]>) =>
      desktopFollowTarget({ selectedTaskId: "sel", tasks: [idleSelected, newer], follow: true, nowMs: 10_000, switchedAtMs: null, currentBusy: false, ...over });
    expect(keep({ follow: false })).toEqual({ taskId: "sel", changed: false, switchedAtMs: null });
    expect(keep({ tasks: [task({ id: "sel", state: "completed" }), task({ id: "new", state: "completed" })] })).toEqual({ taskId: "sel", changed: false, switchedAtMs: null });
    expect(keep({ tasks: [] })).toEqual({ taskId: "sel", changed: false, switchedAtMs: null });
  });

  it("holds a busy or recently active selected task", () => {
    const base = { selectedTaskId: "sel", tasks: [idleSelected, newer], follow: true, switchedAtMs: null, currentBusy: false };
    expect(desktopFollowTarget({ ...base, nowMs: 10_000, currentBusy: true })).toEqual({ taskId: "sel", changed: false, switchedAtMs: null });
    // Last activity 1s ago: still within the 3s hold even though another task is newer.
    expect(desktopFollowTarget({ ...base, nowMs: 2_000, currentBusy: false })).toEqual({ taskId: "sel", changed: false, switchedAtMs: null });
    // Exactly 3s of silence releases the hold (another task is newer).
    expect(desktopFollowTarget({ ...base, nowMs: 1_000 + DESKTOP_FOLLOW_IDLE_MS, currentBusy: false })).toEqual({ taskId: "new", changed: true, switchedAtMs: 4_000 });
  });

  it("switches to the newest running task once hysteresis allows", () => {
    const switchAt = 5_000;
    expect(desktopFollowTarget({ selectedTaskId: "sel", tasks: [idleSelected, newer], follow: true, nowMs: switchAt, switchedAtMs: null, currentBusy: false })).toEqual({ taskId: "new", changed: true, switchedAtMs: switchAt });
    // A switch happened 2.9s ago: no switch yet, no new switchedAtMs.
    expect(desktopFollowTarget({ selectedTaskId: "sel", tasks: [idleSelected, newer], follow: true, nowMs: switchAt, switchedAtMs: switchAt - (DESKTOP_FOLLOW_HYSTERESIS_MS - 100), currentBusy: false })).toEqual({ taskId: "sel", changed: false, switchedAtMs: switchAt - (DESKTOP_FOLLOW_HYSTERESIS_MS - 100) });
    // At exactly 3s the switch is allowed.
    expect(desktopFollowTarget({ selectedTaskId: "sel", tasks: [idleSelected, newer], follow: true, nowMs: switchAt, switchedAtMs: switchAt - DESKTOP_FOLLOW_HYSTERESIS_MS, currentBusy: false })).toEqual({ taskId: "new", changed: true, switchedAtMs: switchAt });
  });

  it("prefers a task with an in-flight call before activity, then earliest start, then id", () => {
    // B has the newest activity, A has a running call: DESIGN-SPEC §6.1 picks A.
    const busyOlder = task({ id: "busy", lastActivityMs: 2_000, startedAtMs: 4_000, calls: [call({ trace: "b1", rawState: "running", startedAtMs: 2_000 })] });
    const idleNewer = task({ id: "idle", lastActivityMs: 6_000, startedAtMs: 3_000 });
    const pick = desktopFollowTarget({ selectedTaskId: "sel", tasks: [idleSelected, busyOlder, idleNewer], follow: true, nowMs: 10_000, switchedAtMs: null, currentBusy: false });
    expect(pick).toEqual({ taskId: "busy", changed: true, switchedAtMs: 10_000 });

    // No in-flight calls: latest activity wins.
    const actOld = task({ id: "act-old", lastActivityMs: 1_000, startedAtMs: 100 });
    // A summary-only task (no calls array) with a C2 active_call seed counts as having in-flight work.
    const seededBusy = task({ id: "seeded", lastActivityMs: 1_500, startedAtMs: 5_000, activeCall: { tool: "browser.eval", title: null, startedAtMs: 1_500 } });
    const seededIdle = task({ id: "seedless", lastActivityMs: 6_000, startedAtMs: 3_000 });
    expect(desktopFollowTarget({ selectedTaskId: "sel", tasks: [idleSelected, seededBusy, seededIdle], follow: true, nowMs: 10_000, switchedAtMs: null, currentBusy: false }).taskId).toBe("seeded");
    const actNew = task({ id: "act-new", lastActivityMs: 2_000, startedAtMs: 900 });
    expect(desktopFollowTarget({ selectedTaskId: "sel", tasks: [idleSelected, actOld, actNew], follow: true, nowMs: 10_000, switchedAtMs: null, currentBusy: false }).taskId).toBe("act-new");

    // Same activity: the earlier start is the stable pick.
    const tieLate = task({ id: "zz-late", lastActivityMs: 2_000, startedAtMs: 2_000 });
    const tieEarly = task({ id: "zz-early", lastActivityMs: 2_000, startedAtMs: 1_000 });
    expect(desktopFollowTarget({ selectedTaskId: "sel", tasks: [idleSelected, tieLate, tieEarly], follow: true, nowMs: 10_000, switchedAtMs: null, currentBusy: false }).taskId).toBe("zz-early");

    // Same activity and start: id ascending.
    const idB = task({ id: "task-b", lastActivityMs: 2_000, startedAtMs: 1_000 });
    const idA = task({ id: "task-a", lastActivityMs: 2_000, startedAtMs: 1_000 });
    expect(desktopFollowTarget({ selectedTaskId: "sel", tasks: [idleSelected, idB, idA], follow: true, nowMs: 10_000, switchedAtMs: null, currentBusy: false }).taskId).toBe("task-a");
  });

  it("handles an ended or missing selection and applies hysteresis to that switch too", () => {
    const endedSelected = task({ id: "sel", state: "completed", lastActivityMs: 1_000 });
    const target = task({ id: "next", state: "running", lastActivityMs: 500, startedAtMs: 100 });
    expect(desktopFollowTarget({ selectedTaskId: "sel", tasks: [endedSelected, target], follow: true, nowMs: 5_000, switchedAtMs: null, currentBusy: false })).toEqual({ taskId: "next", changed: true, switchedAtMs: 5_000 });
    expect(desktopFollowTarget({ selectedTaskId: "sel", tasks: [endedSelected, target], follow: true, nowMs: 5_000, switchedAtMs: 4_000, currentBusy: false })).toEqual({ taskId: "sel", changed: false, switchedAtMs: 4_000 });
    expect(desktopFollowTarget({ selectedTaskId: null, tasks: [target], follow: true, nowMs: 5_000, switchedAtMs: null, currentBusy: false })).toEqual({ taskId: "next", changed: true, switchedAtMs: 5_000 });
    // The selected id is still the target: stay, with no switchedAtMs update.
    expect(desktopFollowTarget({ selectedTaskId: "next", tasks: [target], follow: true, nowMs: 5_000, switchedAtMs: null, currentBusy: false })).toEqual({ taskId: "next", changed: false, switchedAtMs: null });
  });
});

describe("desktopPlaywrightProgress", () => {
  it("derives passed/total only when both the Running line and check marks are present", () => {
    const tail = [
      "> summrise@0.1.0 test:e2e",
      "> playwright test --grep checkout",
      "Running 3 tests using 1 worker",
      "  ✓  1 [chromium] › 打开结算页 (2.1s)",
      "\u001b[32m✓\u001b[39m 2 填写卡号 (1.4s)",
      "  ✓ 3 提交订单 (3.2s)"
    ].join("\n");
    expect(desktopPlaywrightProgress(tail)).toEqual({ passed: 3, total: 3 });
    expect(desktopPlaywrightProgress("Running 2 tests\n√ alpha\n  √ beta")).toEqual({ passed: 2, total: 2 });
    expect(desktopPlaywrightProgress("Running 1 test using 1 worker\n✓ only")).toEqual({ passed: 1, total: 1 });
    // A check symbol not at the start of a line is not a passed test line.
    expect(desktopPlaywrightProgress("Running 2 tests\nfoo ✓ bar\n  ✓ real")).toEqual({ passed: 1, total: 2 });
  });

  it("returns null instead of guessing", () => {
    expect(desktopPlaywrightProgress("Running 3 tests\nno checks yet")).toBeNull();
    expect(desktopPlaywrightProgress("✓ a\n✓ b")).toBeNull();
    expect(desktopPlaywrightProgress("")).toBeNull();
    expect(desktopPlaywrightProgress("Running 0 tests\n✓ x")).toBeNull();
    expect(desktopPlaywrightProgress("all good")).toBeNull();
  });
});

describe("desktopTailLine", () => {
  it("returns the last non-empty line, ANSI-stripped and \r-normalized, clamped to 160 chars", () => {
    expect(desktopTailLine("first\nsecond\n\n")).toBe("second");
    expect(desktopTailLine("line1\r\nline2\r\n")).toBe("line2");
    expect(desktopTailLine("\u001b[31merror\u001b[0m: boom\n")).toBe("error: boom");
    expect(desktopTailLine("progress 10%\rprogress 100%")).toBe("progress 100%");
    expect(desktopTailLine("  hello  \n")).toBe("hello");
    expect(desktopTailLine("x".repeat(200))).toHaveLength(DESKTOP_TAIL_LINE_MAX);
    expect(desktopTailLine("")).toBe("");
    expect(desktopTailLine("   \n\t\n")).toBe("");
    expect(desktopTailLine("\u001b[0m\n")).toBe("");
  });
});

describe("desktopRunFacts", () => {
  it("derives observed facts for a running run without inventing exit or duration", () => {
    const tail = "line1\nline2\nline3";
    const frame = observedFrame({
      atMs: 1_500,
      firstAtMs: 1_300,
      frame: { format: "run", tail, lines: 3, runState: "running" }
    });
    const facts = desktopRunFacts({
      entry: entry({ frame, call: call({ startedAtMs: 1_000, rawState: "running" }), startedAtMs: 1_000, callState: "running", stateWord: "running" }),
      record: undefined,
      nowMs: 9_000,
      remote: false
    });
    expect(facts).toEqual({
      startedAtMs: 1_000,
      firstLineMs: 300,
      outputBytes: 17,
      outputText: tail,
      passed: null,
      total: null,
      lines: 3,
      exitCode: null,
      timedOut: false,
      durationMs: null,
      stateWord: "running",
      failed: false,
      running: true,
      updatedAtMs: 1_500
    });
  });

  it("uses atMs when no firstAtMs is recorded and clamps a negative latency to zero", () => {
    const withAt = desktopRunFacts({
      entry: entry({ frame: observedFrame({ atMs: 1_800, firstAtMs: undefined }), startedAtMs: 1_000, callState: "running" }),
      record: undefined,
      nowMs: 9_000,
      remote: false
    });
    expect(withAt.firstLineMs).toBe(800);
    const beforeStart = desktopRunFacts({
      entry: entry({ frame: observedFrame({ atMs: 500, firstAtMs: 400 }), startedAtMs: 1_000, callState: "running" }),
      record: undefined,
      nowMs: 9_000,
      remote: false
    });
    expect(beforeStart.firstLineMs).toBe(0);
  });

  it("takes exit, timeout and duration from the run record; a nonzero exit is failure", () => {
    const tail = "Running 3 tests using 1 worker\n  ✓ a\n  ✓ b";
    const frame = observedFrame({
      atMs: 19_500,
      firstAtMs: 19_400,
      frame: { format: "run", tail, lines: 3, runState: "failed" }
    });
    const facts = desktopRunFacts({
      entry: entry({ frame, call: call({ startedAtMs: 1_000, rawState: "completed", ms: 18_500 }), startedAtMs: 1_000, callState: "done", stateWord: "failed" }),
      record: record({ started_at_ms: 1_000, exit_code: 1, duration_ms: 19_000, timed_out: false }),
      nowMs: 30_000,
      remote: false
    });
    expect(facts.exitCode).toBe(1);
    expect(facts.failed).toBe(true);
    expect(facts.running).toBe(false);
    expect(facts.durationMs).toBe(19_000);
    expect(facts.startedAtMs).toBe(1_000);
    expect(facts.timedOut).toBe(false);
    expect(facts.stateWord).toBe("failed");
    expect(facts.passed).toBe(2);
    expect(facts.total).toBe(3);

    const ok = desktopRunFacts({
      entry: entry({ frame: observedFrame({ frame: { format: "run", tail: "ok", lines: 1, runState: "succeeded" } }), callState: "done" }),
      record: record({ exit_code: 0, duration_ms: 2_000, started_at_ms: 500 }),
      nowMs: 30_000,
      remote: false
    });
    expect(ok.failed).toBe(false);
    expect(ok.exitCode).toBe(0);
    expect(ok.running).toBe(false);
    expect(ok.durationMs).toBe(2_000);
    expect(ok.startedAtMs).toBe(500);
    // The record's start time is the base for first-line latency.
    expect(ok.firstLineMs).toBe(1_300 - 500);
  });

  it("treats a timeout as failure and never treats a missing exit code as failure", () => {
    const timedOut = desktopRunFacts({
      entry: entry({ callState: "failed", frame: observedFrame({ frame: { format: "run", tail: "timeout", runState: "timed_out" } }) }),
      record: record({ exit_code: null, timed_out: true, duration_ms: 60_000 }),
      nowMs: 70_000,
      remote: false
    });
    expect(timedOut.failed).toBe(true);
    expect(timedOut.timedOut).toBe(true);
    expect(timedOut.exitCode).toBeNull();
    expect(timedOut.stateWord).toBe("timed_out");

    const signalled = desktopRunFacts({
      entry: entry({ callState: "done" }),
      record: record({ exit_code: null, timed_out: false, duration_ms: 500 }),
      nowMs: 70_000,
      remote: false
    });
    expect(signalled.failed).toBe(false);
    expect(signalled.exitCode).toBeNull();
    expect(signalled.running).toBe(false);
    expect(signalled.durationMs).toBe(500);
  });

  it("falls back to the finished call's ms when no record exists", () => {
    const finished = desktopRunFacts({
      entry: entry({ callState: "done", call: call({ ms: 2_500, startedAtMs: 1_000 }) }),
      record: undefined,
      nowMs: 9_000,
      remote: false
    });
    expect(finished.exitCode).toBeNull();
    expect(finished.failed).toBe(false);
    expect(finished.running).toBe(false);
    expect(finished.durationMs).toBe(2_500);
    expect(finished.stateWord).toBe("done");

    const failedCall = desktopRunFacts({
      entry: entry({ callState: "failed", call: call({ ms: 700, rawState: "failed" }) }),
      record: undefined,
      nowMs: 9_000,
      remote: false
    });
    expect(failedCall.failed).toBe(true);
    expect(failedCall.exitCode).toBeNull();
    expect(failedCall.durationMs).toBe(700);
    expect(failedCall.running).toBe(false);
  });

  it("counts non-empty lines when the body carries no line count and ignores a record on remote", () => {
    const facts = desktopRunFacts({
      entry: entry({ frame: observedFrame({ frame: { format: "text", text: "a\n\n b \n" } }), callState: "done" }),
      record: record({ exit_code: 1, duration_ms: 1_500, started_at_ms: 800, timed_out: false }),
      nowMs: 9_000,
      remote: true
    });
    expect(facts.lines).toBe(2);
    expect(facts.outputText).toBe("a\n\n b \n");
    expect(facts.exitCode).toBeNull();
    expect(facts.failed).toBe(false);
    expect(facts.running).toBe(false);
    expect(facts.durationMs).toBeNull();
    expect(facts.startedAtMs).toBe(1_000);
  });

  it("returns an empty honest fact set when there is no entry", () => {
    expect(desktopRunFacts({ entry: null, record: undefined, nowMs: 9_000, remote: false })).toEqual({
      startedAtMs: null,
      firstLineMs: null,
      outputBytes: null,
      outputText: "",
      passed: null,
      total: null,
      lines: 0,
      exitCode: null,
      timedOut: false,
      durationMs: null,
      stateWord: "",
      failed: false,
      running: false,
      updatedAtMs: null
    });
  });
});
