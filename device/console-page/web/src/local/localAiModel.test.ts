import { describe, expect, it } from "vitest";
import {
  AI_COPY,
  AI_COPY_EN,
  aiActionFailure,
  aiErrorSentence,
  aiTaskSummaryLine
} from "./localAiCopy";
import {
  AI_TASK_SESSION_LIMIT,
  aiApplyEvent,
  aiApplySnapshot,
  aiApprovalView,
  aiCallState,
  aiCallTitle,
  aiClock,
  aiElapsedClock,
  aiElapsedMs,
  aiFollowTarget,
  aiLiveStatus,
  aiLocalToolOf,
  aiMergeApprovals,
  aiMergeOperator,
  aiMergeTaskList,
  aiMergeTaskRead,
  aiMergeTaskReadUnderEvents,
  aiNextTaskSelection,
  aiOrderedCalls,
  aiPendingApprovals,
  aiRecentTasks,
  aiReconnectDelay,
  aiReconcileTaskList,
  aiRemoveTasks,
  aiTaskSessionQuota,
  aiTaskView,
  aiTaskWindows,
  aiWindowForTab,
  aiWindowOfTool,
  aiWindowScreenView,
  aiWindowTab,
  emptyAiState,
  parseAiApproval,
  parseAiApprovalPolicy,
  parseAiApprovalsRead,
  parseAiCall,
  parseAiOperatorSnapshot,
  parseAiTask,
  parseAiTaskDoc,
  parseAiTaskList,
  type AiApproval,
  type AiCall,
  type AiRawEvent,
  type AiTask
} from "./localAiModel";

function ev(type: string, payload: Record<string, unknown>, ts = "2026-12-19T00:00:00.000Z"): AiRawEvent {
  return { type, ts, payload };
}

function call(patch: Partial<AiCall> = {}): AiCall {
  return {
    trace: "tr-1",
    taskId: "task-a",
    tool: "browser.open",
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
    ...patch
  };
}

function task(patch: Partial<AiTask> = {}): AiTask {
  return {
    id: "task-a",
    title: "修复 checkout 布局",
    state: "running",
    origin: "api",
    paused: false,
    plan: null,
    startedAtMs: 1_000,
    updatedAtMs: null,
    endedAtMs: null,
    handedOverAtMs: null,
    reason: null,
    aiDetached: false,
    detachedAtMs: null,
    lastActivityMs: null,
    idleExpiresAtMs: null,
    calls: [],
    sessions: [],
    sessionLimit: AI_TASK_SESSION_LIMIT,
    client: null,
    ...patch
  };
}

function approval(patch: Partial<AiApproval> = {}): AiApproval {
  return {
    approvalId: "apr_1",
    taskId: "task-a",
    call: "tr-4",
    tool: "terminal.write",
    argsSummary: "text=npm run build",
    state: "pending",
    createdAtMs: 2_000,
    expiresAtMs: 62_000,
    sessionId: "term-1",
    client: null,
    decidedAtMs: null,
    decision: null,
    ...patch
  };
}

describe("action-card titles (pure, verb + scrubbed arg only)", () => {
  it.each([
    ["browser.open", { url: "http://user:pass@localhost:3000/checkout?x=1#pay" }, "打开 localhost:3000/checkout"],
    ["browser.navigate", { url: "https://example.test/a/b?q=1" }, "打开 example.test/a/b"],
    ["browser.click", { selector: "#pay-btn" }, "点击 #pay-btn"],
    ["browser.type", { selector: "#card-number", text: "4242 4242 4242 4242" }, "填写 #card-number"],
    ["browser.eval", { expression: "#pay-btn.click() 并等待确认" }, "页面内执行 #pay-btn.click()"],
    ["terminal.write", { text: "npm run build\nsecond line" }, "终端输入 npm run build"],
    ["runs.exec", { command: "npm run build -- --watch" }, "运行 npm run build -- --watch"],
    ["files.write", { path: "~/summrise-product/dist/index.html" }, "写入 ~/summrise-product/dist/index.html"],
    ["files.read", { path: "src/a.ts" }, "读取 src/a.ts"],
    ["files.mkdir", { path: "dist" }, "新建目录 dist"],
    ["host.restart", {}, "重启主机"],
    ["browser.screenshot", { name: "result" }, "截图 result"],
    ["screen.capture", {}, "截屏"],
    ["task.begin", {}, "开始任务"],
    ["task.end", {}, "结束任务"]
  ] as const)("%s", (tool, args, expected) => {
    expect(aiCallTitle(tool, args)).toBe(expected);
  });

  it("never echoes browser.type text or secrets, even when the selector is missing", () => {
    const title = aiCallTitle("browser.type", { text: "4242 4242 4242 4242", selector: "" });
    expect(title).toBe("填写");
    expect(title).not.toContain("4242");
    expect(aiCallTitle("browser.eval", { script: "fetch('/x', {body: secret})" })).toBe("页面内执行 fetch('/x',");
  });

  it("parses a string summary and falls back to tool + first safe arg for unknown tools", () => {
    expect(aiCallTitle("browser.click", "selector=#pay-btn, button=left")).toBe("点击 #pay-btn");
    expect(aiCallTitle("browser.open", "url=localhost:3000/checkout")).toBe("打开 localhost:3000/checkout");
    expect(aiCallTitle("some.tool", { selector: "#x", other: "ignored" })).toBe("some.tool #x");
    expect(aiCallTitle("some.tool", "plain-value more")).toBe("some.tool plain-value");
    expect(aiCallTitle("some.tool", {})).toBe("some.tool");
    expect(aiCallTitle("some.tool", "")).toBe("some.tool");
  });

  it("clamps untrusted args to the title bound and strips control characters", () => {
    const title = aiCallTitle("browser.click", { selector: "#" + "a".repeat(500) });
    expect(title.length).toBeLessThanOrEqual(200);
    expect(aiCallTitle("terminal.write", { text: "a\nb\u0007c" })).toBe("终端输入 a");
  });

  it("keeps a Chinese server title, and derives the Chinese title for the runtime's English ones", () => {
    const view = aiTaskView(
      task({
        calls: [
          call({ trace: "a", tool: "task.begin", title: "Start task", rawState: "completed" }),
          call({ trace: "b", tool: "terminal.create", title: "Open local terminal", rawState: "completed" }),
          call({ trace: "c", tool: "browser.click", title: "点击 Pay 按钮", argsSummary: "selector=#pay-btn", rawState: "completed" })
        ]
      }),
      { nowMs: 5_000 }
    );
    const byTrace = Object.fromEntries(view.cards.map((entry) => [entry.trace, entry.title]));
    expect(byTrace.a).toBe("开始任务");
    expect(byTrace.b).toBe("打开终端");
    expect(byTrace.c).toBe("点击 Pay 按钮");
  });
});

describe("plan and no-plan views", () => {
  const plan = ["打开 checkout 页面", "填写卡号", "点击 Pay 按钮", "运行构建", "验证结果页"];
  const planCalls: AiCall[] = [
    call({ trace: "tr-1", tool: "browser.open", planStep: 0, rawState: "completed", startedAtMs: 1_000, endedAtMs: 1_800, ms: 800 }),
    call({ trace: "tr-2", tool: "browser.eval", planStep: 1, rawState: "completed", startedAtMs: 2_000, endedAtMs: 2_900, ms: 900 }),
    call({ trace: "tr-3", tool: "browser.eval", argsSummary: "#pay-btn.click()", planStep: 2, rawState: "running", startedAtMs: 3_000 }),
    call({ trace: "tr-4", tool: "terminal.write", argsSummary: "npm run build", planStep: 3, rawState: "waiting_approval", startedAtMs: 4_000 })
  ];

  it("derives step states, progress = done/total, current and next pending step", () => {
    const view = aiTaskView(task({ plan, calls: planCalls }), { nowMs: 10_000, approvals: [approval()] });
    expect(view.hasPlan).toBe(true);
    expect(view.steps.map((step) => step.state)).toEqual(["done", "done", "active", "waiting", "pending"]);
    expect(view.progress).toEqual({ done: 2, total: 5 });
    expect(view.currentStep).toBe(2);
    expect(view.nextStep).toBe("验证结果页");
    expect(view.pendingApprovals).toBe(1);
    expect(view.executedCalls).toBe(4);
    expect(view.summary).toBe("5 步 · 1 个等待确认");
    expect(view.steps[2]!.calls[0]!.state).toBe("running");
    expect(view.steps[2]!.calls[0]!.elapsedMs).toBe(7_000);
    expect(view.steps[3]!.title).toBe("运行构建");
    expect(view.steps[3]!.calls[0]!.title).toBe("终端输入 npm run build");
    expect(view.steps[0]!.calls[0]!.durationMs).toBe(800);
  });

  it("never renders a plan fraction for a no-plan (auto) task", () => {
    const auto = task({
      origin: "auto",
      plan: null,
      calls: [
        call({ trace: "tr-1", tool: "browser.open", rawState: "completed", ms: 400 }),
        call({ trace: "tr-2", tool: "files.read", rawState: "completed", ms: 100, planStep: 0 }),
        call({ trace: "tr-3", tool: "terminal.write", rawState: "waiting_approval" })
      ]
    });
    const view = aiTaskView(auto, { nowMs: 5_000, approvals: [approval({ call: "tr-3" })] });
    expect(view.hasPlan).toBe(false);
    expect(view.progress).toBeNull();
    expect(view.steps).toEqual([]);
    expect(view.cards).toHaveLength(3);
    expect(view.summary).toBe("已执行 3 次调用 / 1 个等待确认");
    expect(view.summary).not.toMatch(/\d+\s*\/\s*\d+/);
    expect(aiTaskSummaryLine({ hasPlan: false, totalSteps: 0, executedCalls: 0, pendingApprovals: 0 })).toBe("已执行 0 次调用 / 0 个等待确认");
    expect(aiTaskSummaryLine({ hasPlan: true, totalSteps: 5, executedCalls: 2, pendingApprovals: 0 })).toBe("5 步");
  });

  it("marks a failed step failed only when nothing in it is running or waiting", () => {
    const failed = task({
      plan: ["a", "b", "c"],
      calls: [
        call({ trace: "t1", planStep: 0, rawState: "failed", errorKind: "exit", outcome: "exit 7" }),
        call({ trace: "t2", planStep: 1, rawState: "failed" }),
        call({ trace: "t3", planStep: 1, rawState: "running" }),
        call({ trace: "t4", planStep: 2, rawState: "denied", reason: "approval_denied" })
      ]
    });
    const view = aiTaskView(failed, { nowMs: 5_000 });
    expect(view.steps.map((step) => step.state)).toEqual(["failed", "active", "failed"]);
    expect(view.progress).toEqual({ done: 0, total: 3 });
    expect(view.currentStep).toBe(1);
  });

  it("keeps unplanned calls in the flat card list when a plan exists", () => {
    const view = aiTaskView(task({ plan: ["a"], calls: [call({ trace: "t1", planStep: 5 }), call({ trace: "t2", planStep: 0, rawState: "completed" })] }), { nowMs: 5_000 });
    expect(view.steps).toHaveLength(1);
    expect(view.unplanned.map((entry) => entry.trace)).toEqual(["t1"]);
    expect(view.cards.map((entry) => entry.trace)).toEqual(["t2", "t1"]);
  });

  it("orders calls by start time stably and maps refusal reasons to closed sentences", () => {
    const ordered = aiOrderedCalls(
      task({
        calls: [
          call({ trace: "b", startedAtMs: 2_000 }),
          call({ trace: "a", startedAtMs: 1_000 }),
          call({ trace: "c", startedAtMs: 1_000 })
        ]
      })
    );
    expect(ordered.map((entry) => entry.trace)).toEqual(["a", "c", "b"]);
    const fired = call({ trace: "x", rawState: "denied", reason: "operator_paused" });
    expect(aiCallState(fired)).toBe("refused");
    const view = aiTaskView(task({ calls: [fired] }), { nowMs: 5_000 });
    expect(view.cards[0]!.refusal).toBe("AI 已暂停");
    expect(view.cards[0]!.state).toBe("refused");
  });

  it("maps raw states, waiting approvals and legacy approval_required", () => {
    expect(aiCallState(call({ rawState: "completed" }))).toBe("done");
    expect(aiCallState(call({ rawState: "ok" }))).toBe("done");
    expect(aiCallState(call({ rawState: "failed", errorKind: "exit" }))).toBe("failed");
    expect(aiCallState(call({ rawState: "denied", reason: "approval_denied" }))).toBe("denied");
    expect(aiCallState(call({ rawState: "denied", reason: "task_paused" }))).toBe("refused");
    for (const reason of ["executed_failure", "arguments", "internal", "timeout"]) {
      expect(aiCallState(call({ rawState: "denied", reason }))).toBe("failed");
    }
    expect(aiCallState(call({ rawState: "cancelled" }))).toBe("cancelled");
    expect(aiCallState(call({ rawState: "expired" }))).toBe("expired");
    expect(aiCallState(call({ rawState: "" }))).toBe("running");
    expect(aiCallState(call({ rawState: "" }), new Set(["tr-1"]))).toBe("waiting");
    expect(aiCallState(call({ rawState: "approval_required" }), new Set(["tr-1"]))).toBe("waiting");
    expect(aiCallState(call({ rawState: "approval_required" }), new Set())).toBe("denied");
    expect(aiCallState(call({ rawState: "", startedAtMs: null }))).toBe("pending");
  });
});

describe("approval actionability", () => {
  const base = { targetLocal: true, nowMs: 30_000, feedLive: true, taskState: "running" as const };

  it("is actionable only for a local live pending unexpired approval on a running task", () => {
    const view = aiApprovalView(approval(), base);
    expect(view.actionable).toBe(true);
    expect(view.readOnly).toBe(false);
    expect(view.state).toBe("pending");
    expect(view.remainingMs).toBe(32_000);
    expect(view.remainingSeconds).toBe(32);
    expect(view.blockedBy).toBeNull();
  });

  it("turns read-only for a remote machine and blocks every non-actionable case", () => {
    const remote = aiApprovalView(approval(), { ...base, targetLocal: false });
    expect(remote.readOnly).toBe(true);
    expect(remote.actionable).toBe(false);
    expect(remote.blockedBy).toBe("remote");
    expect(aiApprovalView(approval({ expiresAtMs: 29_000 }), base)).toMatchObject({ actionable: false, state: "expired", blockedBy: "expired" });
    expect(aiApprovalView(approval({ state: "allowed_once" }), base)).toMatchObject({ actionable: false, blockedBy: "not_pending" });
    expect(aiApprovalView(approval(), { ...base, feedLive: false })).toMatchObject({ actionable: false, blockedBy: "offline" });
    expect(aiApprovalView(approval(), { ...base, taskState: "handed_over" })).toMatchObject({ actionable: false, blockedBy: "handed_over" });
    expect(aiApprovalView(approval(), { ...base, taskState: "aborted" })).toMatchObject({ actionable: false, blockedBy: "task_ended" });
    expect(aiApprovalView(approval(), { ...base, taskState: null }).actionable).toBe(true);
  });

  it("counts down to zero and clamps at zero", () => {
    expect(aiApprovalView(approval({ expiresAtMs: 30_500 }), { ...base, nowMs: 30_000 }).remainingMs).toBe(500);
    expect(aiApprovalView(approval({ expiresAtMs: 20_000 }), base).remainingMs).toBe(0);
  });
});

describe("window mapping and follow/lock target", () => {
  it("maps windows to destinations and back", () => {
    expect(aiWindowTab("browser")).toBe("screen");
    expect(aiWindowTab("terminal")).toBe("terminal");
    expect(aiWindowTab("files")).toBe("files");
    expect(aiWindowTab("runs")).toBe("runs");
    expect(aiWindowTab("screen")).toBe("screen");
    expect(aiWindowScreenView("browser")).toBe("browser");
    expect(aiWindowScreenView("screen")).toBe("desktop");
    expect(aiWindowScreenView("terminal")).toBeNull();
    expect(aiWindowForTab("screen", "browser")).toBe("browser");
    expect(aiWindowForTab("screen", "desktop")).toBe("screen");
    expect(aiWindowForTab("files")).toBe("files");
    expect(aiWindowOfTool("browser.click")).toBe("browser");
    expect(aiWindowOfTool("terminal.write")).toBe("terminal");
    expect(aiWindowOfTool("runs.exec")).toBe("runs");
    // Files, Screen and Runs history reads are local tools, never task windows.
    expect(aiWindowOfTool("files.read")).toBeNull();
    expect(aiWindowOfTool("screen.capture")).toBeNull();
    expect(aiWindowOfTool("runs.list")).toBeNull();
    expect(aiWindowOfTool("runs.get")).toBeNull();
    expect(aiWindowOfTool("host.restart")).toBeNull();
    expect(aiLocalToolOf("files.write")).toBe("files");
    expect(aiLocalToolOf("runs.get")).toBe("runs");
    expect(aiLocalToolOf("screen.capture")).toBe("screen");
    expect(aiLocalToolOf("terminal.write")).toBeNull();
    // No window is invented for a task that has not used one yet; only referenced windows open.
    expect(aiTaskWindows(task())).toEqual([]);
    expect(aiTaskWindows(task({ calls: [call({ tool: "browser.open" }), call({ tool: "terminal.write" }), call({ tool: "files.read" }), call({ tool: "screen.capture" })] }))).toEqual(["browser", "terminal"]);
    expect(aiTaskWindows(task({ calls: [call({ tool: "runs.exec" })] }))).toEqual(["runs"]);
    expect(aiTaskWindows(task({ calls: [call({ tool: "runs.list" }), call({ tool: "runs.get" })] }))).toEqual([]);
    expect(aiTaskWindows(task({ sessions: [{ sessionId: "s-term", kind: "terminal", tool: "terminal.write", state: "running", startedAtMs: 1_000 }] }))).toEqual(["terminal"]);
    expect(aiTaskWindows(task({ sessions: [{ sessionId: "run:r-1", kind: "run", tool: "runs.exec", state: "open", startedAtMs: 1_000, target: "r-1" }] }))).toEqual(["runs"]);
    expect(aiTaskWindows(task({ sessions: [{ sessionId: "files", kind: "files", tool: "files.read", state: "open", startedAtMs: 1_000 }] }))).toEqual([]);
  });

  it("follows the newest running/waiting call's window, falls back to the latest call, and locks", () => {
    const calls = [
      call({ trace: "t1", tool: "browser.open", rawState: "completed", startedAtMs: 1_000 }),
      call({ trace: "t2", tool: "terminal.write", rawState: "running", startedAtMs: 3_000 }),
      call({ trace: "t3", tool: "browser.eval", rawState: "waiting_approval", startedAtMs: 2_000 })
    ];
    const t = task({ calls });
    expect(aiFollowTarget(t)).toEqual({ window: "terminal", trace: "t2", locked: false });
    // A locked window wins over any call.
    expect(aiFollowTarget(t, calls, "browser")).toEqual({ window: "browser", trace: null, locked: true });
    // No active call: the task's latest call decides.
    const done = task({ calls: [call({ trace: "a", tool: "files.read", rawState: "completed", startedAtMs: 1_000 }), call({ trace: "b", tool: "browser.open", rawState: "completed", startedAtMs: 2_000 })] });
    expect(aiFollowTarget(done)).toEqual({ window: "browser", trace: "b", locked: false });
    // A Files call has no observable window: follow keeps the latest observable one, never a Files window.
    const localLast = task({ calls: [call({ trace: "a", tool: "browser.open", rawState: "completed", startedAtMs: 1_000 }), call({ trace: "b", tool: "files.read", rawState: "running", startedAtMs: 2_000 })] });
    expect(aiFollowTarget(localLast)).toEqual({ window: "browser", trace: "a", locked: false });
    expect(aiFollowTarget(task({ calls: [call({ trace: "f", tool: "files.read", rawState: "running", startedAtMs: 1_000 })] }))).toBeNull();
    expect(aiFollowTarget(task({ calls: [] }))).toBeNull();
    expect(aiFollowTarget(null)).toBeNull();
  });
});

describe("parsers stay tolerant and never invent a plan", () => {
  it("parses a plan into titles and caps it at 12 steps of 80 chars", () => {
    const doc = parseAiTask({
      task_id: "task-0001",
      title: "  T  ",
      plan: [{ title: "step " + "x".repeat(120) }, "second", { nope: 1 }, ...Array.from({ length: 20 }, (_, i) => `s${i}`)],
      origin: { legacy_txn: { bound_session: null } },
      calls: 3
    })!;
    expect(doc.id).toBe("task-0001");
    expect(doc.title).toBe("T");
    expect(doc.origin).toBe("legacy_txn");
    expect(doc.plan).toHaveLength(12);
    expect(doc.plan![0]).toHaveLength(80);
    expect(doc.plan![1]).toBe("second");
    expect(doc.calls).toEqual([]);
    expect(parseAiTask({ task_id: "t", plan: [] })!.plan).toBeNull();
    expect(parseAiTask({ task_id: "" })).toBeNull();
    expect(parseAiTask(null)).toBeNull();
    expect(parseAiTask({ id: "t", auto: true })!.origin).toBe("auto");
  });

  it("parses list shapes and sorts newest first", () => {
    const list = parseAiTaskList({
      tasks: [
        { task_id: "old", updated_at_ms: 10, state: "completed" },
        { task_id: "new", updated_at_ms: 20, state: "running" },
        { task_id: "x" }
      ]
    });
    expect(list.map((entry) => entry.id)).toEqual(["new", "old", "x"]);
    expect(parseAiTaskList([{ task_id: "only" }]).map((entry) => entry.id)).toEqual(["only"]);
    expect(parseAiTaskList({ nope: true })).toEqual([]);
    expect(parseAiTaskList(null)).toEqual([]);
  });

  it("parses a task doc with calls and merges nested + flat calls", () => {
    const nested = parseAiTaskDoc({ task: { task_id: "t1", title: "A" }, calls: [{ trace: "tr1", tool: "browser.open", plan_step: 0 }, { trace: "tr2", tool: "terminal.write", state: "running" }] })!;
    expect(nested.task.calls.map((entry) => entry.trace)).toEqual(["tr1", "tr2"]);
    expect(nested.task.calls[0]!.planStep).toBe(0);
    expect(nested.task.calls[0]!.window).toBe("browser");
    const flat = parseAiTaskDoc({ task_id: "t2", title: "B", calls: [{ trace: "tr9", tool: "files.read", state: "completed", ms: 12 }] })!;
    expect(flat.task.calls[0]!.trace).toBe("tr9");
    expect(flat.task.calls[0]!.ms).toBe(12);
    expect(parseAiTaskDoc({})).toBeNull();
    expect(parseAiCall({ trace: "x" }, "t", "t:0")).toMatchObject({ trace: "x", taskId: "t", tool: "" });
  });

  it("parses approvals, policy, operator snapshot and approvals read", () => {
    const read = parseAiApprovalsRead({
      pending: [{ approval_id: "apr_1", task_id: "t1", tool: "runs.exec", args_summary: "cmd=ls", state: "pending", expires_at_ms: 60_000 }],
      recent: [{ approval_id: "apr_0", state: "denied", decision: "deny" }],
      limits: { max_pending: 4, max_pending_per_holder: 2, max_pending_per_task: 2, ttl_max_ms: 30_000 },
      revision: 7
    });
    expect(read.pending[0]).toMatchObject({ approvalId: "apr_1", taskId: "t1", tool: "runs.exec", argsSummary: "cmd=ls" });
    expect(read.pending[0]!.expiresAtMs).toBe(60_000);
    expect(read.recent[0]!.state).toBe("denied");
    expect(read.limits.maxPending).toBe(4);
    expect(read.revision).toBe(7);
    expect(parseAiApprovalsRead(null).limits.maxPending).toBe(32);

    const policy = parseAiApprovalPolicy({
      v: 1,
      revision: 3,
      default: { ask_tools: ["terminal.write", "runs.exec", "terminal.write", 42], browser_actions: "allow" },
      clients: { "token:abc": { label: "laptop", ask_tools: ["files.write"], browser_actions: "ask" }, "install": { browser_actions: "inherit" } }
    });
    expect(policy.default.askTools).toEqual(["terminal.write", "runs.exec"]);
    expect(policy.default.browserActions).toBe("allow");
    expect(policy.clients["token:abc"]).toEqual({ askTools: ["files.write"], browserActions: "ask", label: "laptop" });
    expect(policy.clients["install"]).toEqual({ askTools: null, browserActions: "inherit", label: null });

    const operator = parseAiOperatorSnapshot({
      revision: 4,
      operator_paused: true,
      paused_tasks: [{ task_id: "t1", paused_at_ms: 123 }],
      pending_approvals: 1,
      observe_connections: 2,
      tasks: [
        { task_id: "t1", state: "running", held_by: "ai", paused: true },
        { task_id: "t2", state: "handed_over", held_by: "operator", paused: false }
      ]
    });
    expect(operator).toMatchObject({ revision: 4, operatorPaused: true, pendingApprovals: 1, observeConnections: 2 });
    expect(operator.pausedTasks).toEqual({ t1: 123 });
    expect(operator.tasks).toEqual([
      { taskId: "t1", state: "running", heldBy: "ai", paused: true },
      { taskId: "t2", state: "handed_over", heldBy: "operator", paused: false }
    ]);
    expect(parseAiOperatorSnapshot(null)).toMatchObject({ revision: 0, operatorPaused: false, tasks: [] });
  });
});

describe("event reduction from /events journal frames", () => {
  it("reduces a full plan task lifecycle: start, calls, approval, pause, handover, handback, end", () => {
    let state = emptyAiState();
    state = aiApplyEvent(state, ev("task.started", { task_id: "task-a", title: "修复 checkout 布局", plan: ["打开", "填写", "点击"], origin: "api", started_at_ms: 1_000 }), 1_000);
    expect(state.tasks["task-a"]).toMatchObject({ title: "修复 checkout 布局", state: "running", plan: ["打开", "填写", "点击"], origin: "api" });
    expect(aiRecentTasks(state).map((entry) => entry.id)).toEqual(["task-a"]);

    state = aiApplyEvent(state, ev("call.started", { trace: "tr-1", task_id: "task-a", tool: "browser.open", plan_step: 0, step_title: "打开", args_summary: "url=localhost:3000/checkout", started_at_ms: 1_000, session_id: "browser:1" }, "2026-12-19T00:00:01.000Z"), 2_000);
    expect(state.tasks["task-a"]!.calls[0]).toMatchObject({ trace: "tr-1", rawState: "running", planStep: 0, window: "browser", tool: "browser.open" });
    state = aiApplyEvent(state, ev("call.finished", { trace: "tr-1", task_id: "task-a", ok: true, ms: 800, state: "completed" }, "2026-12-19T00:00:01.800Z"), 2_000);
    expect(aiTaskView(state.tasks["task-a"]!, { nowMs: 2_000 }).steps[0]!.state).toBe("done");

    state = aiApplyEvent(state, ev("call.started", { trace: "tr-4", task_id: "task-a", tool: "terminal.write", plan_step: 1, args_summary: "text=npm run build", started_at_ms: 3_000 }, "2026-12-19T00:00:03.000Z"), 3_000);
    state = aiApplyEvent(state, ev("approval.requested", { approval_id: "apr_1", task_id: "task-a", call: "tr-4", tool: "terminal.write", args_summary: "text=npm run build", state: "pending", created_at_ms: 3_000, expires_at_ms: 63_000, session_id: "term-1" }, "2026-12-19T00:00:03.000Z"), 3_000);
    expect(aiPendingApprovals(state)).toHaveLength(1);
    let view = aiTaskView(state.tasks["task-a"]!, { nowMs: 4_000, approvals: aiPendingApprovals(state) });
    expect(view.steps.map((step) => step.state)).toEqual(["done", "waiting", "pending"]);
    expect(view.pendingApprovals).toBe(1);
    expect(view.summary).toBe("3 步 · 1 个等待确认");

    state = aiApplyEvent(state, ev("approval.decided", { approval_id: "apr_1", task_id: "task-a", call: "tr-4", decision: "allow_once", decided_at_ms: 4_000 }, "2026-12-19T00:00:04.000Z"), 4_000);
    expect(state.approvals["apr_1"]!.state).toBe("allowed_once");
    expect(state.tasks["task-a"]!.calls.find((entry) => entry.trace === "tr-4")!.rawState).toBe("running");
    state = aiApplyEvent(state, ev("call.finished", { trace: "tr-4", task_id: "task-a", ok: true, ms: 500, state: "completed" }, "2026-12-19T00:00:04.500Z"), 4_500);
    expect(aiTaskView(state.tasks["task-a"]!, { nowMs: 4_500 }).steps[1]!.state).toBe("done");

    // Pause task and pause all.
    state = aiApplyEvent(state, ev("operator.paused", { scope: "task", task_id: "task-a", paused: true, paused_at_ms: 5_000 }), 5_000);
    expect(state.tasks["task-a"]!.paused).toBe(true);
    expect(state.pausedTasks["task-a"]).toBe(5_000);
    expect(state.operatorPaused).toBe(false);
    state = aiApplyEvent(state, ev("operator.paused", { scope: "all", paused: true }), 5_100);
    expect(state.operatorPaused).toBe(true);
    state = aiApplyEvent(state, ev("operator.resumed", { scope: "all", paused: false }), 5_200);
    expect(state.operatorPaused).toBe(false);
    state = aiApplyEvent(state, ev("task.resumed", { task_id: "task-a", paused: false }), 5_300);
    expect(state.tasks["task-a"]!.paused).toBe(false);
    expect(state.pausedTasks["task-a"]).toBeUndefined();

    // Handover ends pause/follow semantics and hands back.
    state = aiApplyEvent(state, ev("task.handed_over", { task_id: "task-a", handover_id: "hnd_1", handed_over_at_ms: 6_000 }), 6_000);
    expect(state.tasks["task-a"]).toMatchObject({ state: "handed_over", paused: false, handedOverAtMs: 6_000 });
    state = aiApplyEvent(state, ev("task.handback", { task_id: "task-a" }), 7_000);
    expect(state.tasks["task-a"]).toMatchObject({ state: "running", paused: false, handedOverAtMs: null });

    state = aiApplyEvent(state, ev("call.denied", { trace: "tr-9", task_id: "task-a", tool: "runs.exec", reason: "task_paused", ms: 0 }), 7_100);
    const refused = state.tasks["task-a"]!.calls.find((entry) => entry.trace === "tr-9")!;
    expect(aiCallState(refused)).toBe("refused");
    expect(aiTaskView(state.tasks["task-a"]!, { nowMs: 7_100 }).cards.find((entry) => entry.trace === "tr-9")).toMatchObject({ refusal: "任务已暂停" });

    state = aiApplyEvent(state, ev("task.ended", { task_id: "task-a", state: "completed", outcome: "completed", ended_at_ms: 8_000, calls: 4, failures: 0, refusals: 1 }, "2026-12-19T00:00:08.000Z"), 8_000);
    expect(state.tasks["task-a"]).toMatchObject({ state: "completed", endedAtMs: 8_000 });
  });

  it("reduces ad-hoc tasks, failed calls with outcome, denial, expiry, and ignores unknown kinds", () => {
    let state = emptyAiState();
    // A call can arrive before task.started (snapshot/replay): it creates a placeholder task.
    state = aiApplyEvent(state, ev("call.started", { trace: "tr-0", task_id: "task-auto", tool: "browser.open", args_summary: "url=localhost:3000", started_at_ms: 1_000 }), 1_000);
    expect(state.tasks["task-auto"]).toBeDefined();
    expect(state.tasks["task-auto"]!.plan).toBeNull();
    state = aiApplyEvent(state, ev("call.finished", { trace: "tr-0", task_id: "task-auto", ok: false, error_kind: "exit", outcome: "exit 7", ms: 321 }, "2026-12-19T00:00:01.321Z"), 1_321);
    const failed = state.tasks["task-auto"]!.calls[0]!;
    expect(aiCallState(failed)).toBe("failed");
    expect(failed).toMatchObject({ errorKind: "exit", outcome: "exit 7", ms: 321 });
    state = aiApplyEvent(state, ev("task.ended", { task_id: "task-auto", outcome: "aborted", ended_at_ms: 2_000 }), 2_000);
    expect(state.tasks["task-auto"]!.state).toBe("aborted");

    // Approval denial marks the bound call denied; expiry and cancel map to their states.
    state = aiApplyEvent(state, ev("call.started", { trace: "tr-2", task_id: "task-b", tool: "terminal.write" }), 3_000);
    state = aiApplyEvent(state, ev("approval.requested", { approval_id: "apr_2", task_id: "task-b", call: "tr-2", tool: "terminal.write", state: "pending", expires_at_ms: 63_000 }), 3_000);
    state = aiApplyEvent(state, ev("approval.decided", { approval_id: "apr_2", task_id: "task-b", call: "tr-2", decision: "deny", decided_at_ms: 3_100 }), 3_100);
    expect(state.approvals["apr_2"]!.state).toBe("denied");
    expect(state.tasks["task-b"]!.calls[0]).toMatchObject({ rawState: "denied", reason: "approval_denied" });

    state = aiApplyEvent(state, ev("call.started", { trace: "tr-3", task_id: "task-b", tool: "terminal.write" }), 4_000);
    state = aiApplyEvent(state, ev("approval.requested", { approval_id: "apr_3", task_id: "task-b", call: "tr-3", tool: "terminal.write", state: "pending", expires_at_ms: 64_000 }), 4_000);
    state = aiApplyEvent(state, ev("approval.decided", { approval_id: "apr_3", task_id: "task-b", call: "tr-3", decision: "expired", decided_at_ms: 4_100 }), 4_100);
    expect(state.approvals["apr_3"]!.state).toBe("expired");
    expect(state.tasks["task-b"]!.calls.find((entry) => entry.trace === "tr-3")!.rawState).toBe("expired");

    state = aiApplyEvent(state, ev("call.started", { trace: "tr-4", task_id: "task-b", tool: "terminal.write" }), 5_000);
    state = aiApplyEvent(state, ev("approval.requested", { approval_id: "apr_4", task_id: "task-b", call: "tr-4", tool: "terminal.write", state: "pending", expires_at_ms: 65_000 }), 5_000);
    state = aiApplyEvent(state, ev("approval.decided", { approval_id: "apr_4", task_id: "task-b", call: "tr-4", decision: "cancelled", decided_at_ms: 5_100 }), 5_100);
    expect(state.approvals["apr_4"]!.state).toBe("cancelled");
    expect(state.tasks["task-b"]!.calls.find((entry) => entry.trace === "tr-4")!.rawState).toBe("cancelled");

    // Unknown kinds and malformed frames never change state.
    const before = state;
    expect(aiApplyEvent(state, ev("session.opened", { id: "s1" }))).toBe(before);
    expect(aiApplyEvent(state, ev("some.future.kind", { task_id: "task-b" }))).toBe(before);
    expect(aiApplyEvent(state, { type: "task.started", payload: "not-an-object" })).toBe(before);
    expect(aiApplyEvent(state, null)).toBe(before);
    expect(aiApplyEvent(state, { type: "call.started" })).toBe(state);
  });

  it("maps call.denied executed failures to failed, matching the task snapshot", () => {
    let state = emptyAiState();
    state = aiApplyEvent(state, ev("call.started", { trace: "tr-f", task_id: "task-f", tool: "runs.exec", title: "Run powershell.exe", started_at_ms: 1_000 }), 1_000);
    state = aiApplyEvent(state, ev("call.denied", { trace: "tr-f", task_id: "task-f", tool: "runs.exec", reason: "executed_failure", ms: 1_342 }, "2026-12-19T00:00:02.342Z"), 2_342);
    const live = state.tasks["task-f"]!.calls[0]!;
    // A nonzero `runs.exec` exit is a real run with exit_code 1; the device's live event is still
    // named `call.denied`, but the snapshot records `failed` + error_kind executed_failure.
    expect(live).toMatchObject({ rawState: "failed", reason: "executed_failure", errorKind: "executed_failure", ms: 1_342 });
    expect(aiCallState(live)).toBe("failed");
    expect(aiTaskView(state.tasks["task-f"]!, { nowMs: 2_342 }).cards[0]).toMatchObject({ state: "failed" });
    const snap = parseAiCall({ trace: "tr-f", task_id: "task-f", tool: "runs.exec", state: "failed", error_kind: "executed_failure", ms: 1_342 });
    expect(snap).not.toBeNull();
    expect(snap === null ? null : aiCallState(snap)).toBe("failed");

    // Closed failures from the same event path are failed too, while approval denials and pause
    // refusals keep their own labels.
    for (const reason of ["arguments", "internal", "timeout"]) {
      const trace = `tr-${reason}`;
      state = aiApplyEvent(state, ev("call.started", { trace, task_id: "task-f", tool: "runs.exec" }), 3_000);
      state = aiApplyEvent(state, ev("call.denied", { trace, task_id: "task-f", tool: "runs.exec", reason }), 3_100);
      expect(aiCallState(state.tasks["task-f"]!.calls.find((entry) => entry.trace === trace)!)).toBe("failed");
    }
    state = aiApplyEvent(state, ev("call.started", { trace: "tr-a", task_id: "task-f", tool: "runs.exec" }), 4_000);
    state = aiApplyEvent(state, ev("call.denied", { trace: "tr-a", task_id: "task-f", tool: "runs.exec", reason: "approval_denied" }), 4_100);
    expect(aiCallState(state.tasks["task-f"]!.calls.find((entry) => entry.trace === "tr-a")!)).toBe("denied");
    state = aiApplyEvent(state, ev("call.started", { trace: "tr-p", task_id: "task-f", tool: "runs.exec" }), 5_000);
    state = aiApplyEvent(state, ev("call.denied", { trace: "tr-p", task_id: "task-f", tool: "runs.exec", reason: "task_paused" }), 5_100);
    expect(aiCallState(state.tasks["task-f"]!.calls.find((entry) => entry.trace === "tr-p")!)).toBe("refused");
  });

  it("applies task.updated title/plan, task.expired, task.session and the handover spellings", () => {
    let state = emptyAiState();
    state = aiApplyEvent(state, ev("task.started", { task_id: "task-c", title: "one", plan: ["a"], started_at_ms: 1_000 }), 1_000);
    state = aiApplyEvent(state, ev("task.updated", { task_id: "task-c", title: "two", plan: [{ title: "a2" }, "b2"] }), 2_000);
    expect(state.tasks["task-c"]).toMatchObject({ title: "two", plan: ["a2", "b2"] });
    state = aiApplyEvent(state, ev("task.updated", { task_id: "task-c", plan: [] }), 2_100);
    expect(state.tasks["task-c"]!.plan).toBeNull();
    state = aiApplyEvent(state, ev("task.session", { task_id: "task-c", session_id: "term-9", kind: "terminal", tool: "terminal.create", state: "open" }), 2_200);
    expect(state.tasks["task-c"]!.sessions).toHaveLength(1);
    expect(state.tasks["task-c"]!.sessions[0]).toMatchObject({ sessionId: "term-9", kind: "terminal", tool: "terminal.create", state: "open" });
    expect(state.tasks["task-c"]!.sessions[0]!.startedAtMs).toBe(Date.parse("2026-12-19T00:00:00.000Z"));
    state = aiApplyEvent(state, ev("task.session", { task_id: "task-c", session_id: "term-9", state: "closed" }), 2_300);
    expect(state.tasks["task-c"]!.sessions[0]!.state).toBe("closed");
    state = aiApplyEvent(state, ev("handover", { task_id: "task-c", handover_id: "h1" }), 2_400);
    expect(state.tasks["task-c"]!.state).toBe("handed_over");
    state = aiApplyEvent(state, ev("task.expired", { task_id: "task-c", ended_at_ms: 9_000 }), 9_000);
    expect(state.tasks["task-c"]).toMatchObject({ state: "expired", endedAtMs: 9_000 });
  });

  it("merges task reads, approvals and operator state without losing richer events", () => {
    let state = emptyAiState();
    state = aiApplyEvent(state, ev("task.started", { task_id: "task-r", title: "read", plan: ["a", "b"], started_at_ms: 1_000 }), 1_000);
    state = aiApplyEvent(state, ev("call.started", { trace: "tr-1", task_id: "task-r", tool: "browser.open", plan_step: 0 }), 1_100);
    // A list read (no calls) must not wipe the event-fed calls.
    state = aiMergeTaskList(state, [parseAiTask({ task_id: "task-r", title: "read (list)", state: "running", updated_at_ms: 2_000 })!]);
    expect(state.tasks["task-r"]!.title).toBe("read (list)");
    expect(state.tasks["task-r"]!.calls.map((entry) => entry.trace)).toEqual(["tr-1"]);
    // A full task read replaces calls.
    state = aiMergeTaskRead(state, parseAiTask({ task_id: "task-r", title: "read (doc)", plan: ["a", "b"], calls: [{ trace: "tr-2", tool: "terminal.write", state: "completed", ms: 5 }] })!);
    expect(state.tasks["task-r"]!.calls.map((entry) => entry.trace)).toEqual(["tr-2"]);
    state = aiMergeOperator(state, parseAiOperatorSnapshot({ revision: 9, operator_paused: true, paused_tasks: [{ task_id: "task-r", paused_at_ms: 5 }], tasks: [{ task_id: "task-r", state: "running", held_by: "ai", paused: true }] }));
    expect(state.operatorPaused).toBe(true);
    expect(state.tasks["task-r"]!.paused).toBe(true);
    expect(state.revision).toBe(9);
    // Snapshot frames: tasks/approvals merge; unknown frames no-op.
    const snap = aiApplySnapshot(state, { tasks: [{ task_id: "task-s", state: "running" }], approvals: [{ approval_id: "apr_s", task_id: "task-s", state: "pending", expires_at_ms: 90_000 }] });
    expect(snap.tasks["task-s"]).toBeDefined();
    expect(snap.approvals["apr_s"]!.state).toBe("pending");
    expect(aiApplySnapshot(state, { lines: [] })).toBe(state);
    expect(aiApplySnapshot(state, null)).toBe(state);
  });

  it("keeps run attribution from call.finished run_id and task.session call through full task reads", () => {
    let state = emptyAiState();
    state = aiApplyEvent(state, ev("call.started", { trace: "tr-run", task_id: "task-run", tool: "runs.exec", title: "Run powershell.exe", started_at_ms: 1_000 }), 1_000);
    state = aiApplyEvent(state, ev("task.session", { task_id: "task-run", state: "open", session_id: "run:run-9", kind: "run", target: "run-9", tool: "runs.exec", started_at_ms: 2_000, call: "tr-run" }), 2_000);
    state = aiApplyEvent(state, ev("call.finished", { trace: "tr-run", task_id: "task-run", ok: true, state: "completed", outcome: "exit 0", run_id: "run-9", ms: 900 }), 2_950);
    expect(state.tasks["task-run"]!.calls[0]!.runId).toBe("run-9");
    expect(state.tasks["task-run"]!.sessions[0]!.call).toBe("tr-run");

    // A full task read carries no event-only links: preserve them on the matching call/session.
    state = aiMergeTaskRead(state, parseAiTask({
      task_id: "task-run",
      title: "Run",
      state: "running",
      calls: [{ trace: "tr-run", tool: "runs.exec", title: "Run powershell.exe", state: "completed", ms: 900 }],
      sessions: [{ session_id: "run:run-9", kind: "run", tool: "runs.exec", target: "run-9", state: "open", started_at_ms: 2_000 }]
    })!);
    expect(state.tasks["task-run"]!.calls[0]!.runId).toBe("run-9");
    expect(state.tasks["task-run"]!.sessions[0]!.call).toBe("tr-run");

    // The API document's own run_id and call fields parse directly too.
    const parsed = parseAiTask({
      task_id: "task-run",
      calls: [{ trace: "tr-run", tool: "runs.exec", state: "completed", run_id: "run-9" }],
      sessions: [{ session_id: "run:run-9", kind: "run", tool: "runs.exec", target: "run-9", call: "tr-run" }]
    })!;
    expect(parsed.calls[0]!.runId).toBe("run-9");
    expect(parsed.sessions[0]!.call).toBe("tr-run");
  });
});

describe("reconnect delay, clocks and copy", () => {
  it("backs off 1, 2, 4, 8, 15 s with bounded jitter and never exceeds 18 s", () => {
    expect([0, 1, 2, 3, 4, 5, 99].map((attempt) => aiReconnectDelay(attempt, () => 0))).toEqual([1_000, 2_000, 4_000, 8_000, 15_000, 15_000, 15_000]);
    expect(aiReconnectDelay(0, () => 1)).toBe(1_200);
    expect(aiReconnectDelay(4, () => 1)).toBe(18_000);
    expect(aiReconnectDelay(4, () => 0.5)).toBe(16_500);
  });

  it("formats clocks and elapsed time from milliseconds", () => {
    expect(aiClock(0)).toMatch(/^\d{2}:\d{2}:\d{2}$/);
    expect(aiClock(null)).toBe("--:--:--");
    expect(aiElapsedClock(0)).toBe("00:00");
    expect(aiElapsedClock(42_900)).toBe("00:42");
    expect(aiElapsedClock(3_661_000)).toBe("61:01");
    expect(aiElapsedMs(1_000, 4_500)).toBe(3_500);
    expect(aiElapsedMs(null, 4_500)).toBe(0);
    expect(aiElapsedMs(5_000, 4_000)).toBe(0);
  });

  it("keeps every new label in one Chinese copy table and maps every error code", () => {
    expect(AI_COPY.ops).toBe("AI 操作");
    expect(AI_COPY.empty).toBe("当前没有 AI 任务");
    expect(AI_COPY.allowOnce).toBe("允许一次");
    expect(AI_COPY.deny).toBe("拒绝");
    for (const code of ["timeout", "network", "approval_unknown", "approval_not_pending", "approval_expired", "approval_cancelled", "rate_limited", "invalid_policy", "policy_conflict", "audit_unavailable", "task_unknown", "task_ended", "task_handed_over", "task_not_handed_over", "task_not_paused", "handover_busy", "no_handover_sessions", "calls_in_flight", "session_not_held_by_operator", "call_unknown", "invalid_request", "not_available", "http_error"] as const) {
      expect(aiErrorSentence(code).length).toBeGreaterThan(0);
    }
    expect(aiErrorSentence("rate_limited")).toBe("操作过于频繁 · 稍后重试");
    expect(AI_COPY.error.network).toBe("本机 Summrise 服务暂时没有响应 · 稍后重试");
    expect(AI_COPY.taskState.running).toBe("进行中");
    expect(AI_COPY.callState.waiting).toBe("等待确认");
    expect(AI_COPY.callState.refused).toBe("已拒绝");
    expect(AI_COPY.observeBrowser).toBe("只读观察 · 浏览器会话");
    expect(AI_COPY.observeTerminal(2)).toBe("只读观察 · 终端会话 #2");
  });

  it("adds the real server reason when an action failure falls through to http_error", () => {
    const failure = {
      code: "http_error" as const,
      status: 500,
      reason: "the audit log is not writable",
      serverCode: "audit_unwritable"
    };
    expect(aiActionFailure(failure, AI_COPY, "zh")).toBe(
      "操作没有成功：the audit log is not writable · HTTP 500 · audit_unwritable"
    );
    expect(aiActionFailure(failure, AI_COPY_EN, "en")).toBe(
      "Action did not succeed: the audit log is not writable · HTTP 500 · audit_unwritable"
    );
    // A closed code keeps its own concrete next step and does not append the raw bucket detail.
    expect(aiActionFailure({ code: "rate_limited", status: 429, reason: "slow down" }, AI_COPY, "zh")).toBe(
      "操作过于频繁 · 稍后重试"
    );
  });

  it("reduces D10 detached/attached events and additive activity fields without changing state", () => {
    let state = emptyAiState();
    state = aiApplyEvent(state, ev("task.started", { task_id: "task-d", title: "D", started_at_ms: 1_000, idle_expires_at_ms: 1_801_000, last_activity_ms: 1_000 }), 1_000);
    expect(state.tasks["task-d"]).toMatchObject({ aiDetached: false, detachedAtMs: null, lastActivityMs: 1_000, idleExpiresAtMs: 1_801_000 });
    state = aiApplyEvent(state, ev("call.started", { trace: "tr-1", task_id: "task-d", tool: "browser.open" }, "2026-12-19T00:00:02.000Z"), 2_000);
    expect(state.tasks["task-d"]!.lastActivityMs).toBe(Date.parse("2026-12-19T00:00:02.000Z"));
    state = aiApplyEvent(state, ev("task.detached", { task_id: "task-d", detached_at_ms: 3_000 }, "2026-12-19T00:00:03.000Z"), 3_000);
    expect(state.tasks["task-d"]).toMatchObject({ aiDetached: true, detachedAtMs: 3_000, state: "running" });
    expect(aiLiveStatus(state.tasks["task-d"]!, false, false)).toBe("detached");
    expect(aiLiveStatus(state.tasks["task-d"]!, true, false)).toBe("paused");
    expect(aiLiveStatus(state.tasks["task-d"]!, false, true)).toBe("observe");
    state = aiApplyEvent(state, ev("task.attached", { task_id: "task-d" }, "2026-12-19T00:00:04.000Z"), 4_000);
    expect(state.tasks["task-d"]).toMatchObject({ aiDetached: false, detachedAtMs: null });
    expect(aiLiveStatus(state.tasks["task-d"]!, false, false)).toBe("operating");
    expect(aiLiveStatus(null, false, false)).toBe("none");
    expect(aiLiveStatus(task({ state: "handed_over" }), false, false)).toBe("none");
    // Additive read fields parse tolerantly.
    const parsed = parseAiTask({ task_id: "task-d2", ai_detached: true, detached_at_ms: 9, last_activity_ms: 10, idle_expires_at_ms: 11 })!;
    expect(parsed).toMatchObject({ aiDetached: true, detachedAtMs: 9, lastActivityMs: 10, idleExpiresAtMs: 11 });
  });
});

describe("AI task auto-follow selection", () => {
  function stateWith(...tasks: AiTask[]) {
    const state = emptyAiState();
    for (const entry of tasks) state.tasks[entry.id] = entry;
    state.taskOrder = tasks.map((entry) => entry.id);
    return state;
  }

  it("moves from an ended selection to a newly active task, including a stored id", () => {
    const state = stateWith(task({ id: "old", state: "completed", startedAtMs: 1_000 }), task({ id: "new", state: "running", startedAtMs: 2_000 }));
    expect(aiNextTaskSelection({ selectedTaskId: "old", state, seenActiveTaskIds: [] })).toEqual({
      selectedTaskId: "new", seenActiveTaskIds: ["new"], changed: true
    });
    expect(aiNextTaskSelection({ selectedTaskId: null, state, seenActiveTaskIds: [] })).toEqual({
      selectedTaskId: "new", seenActiveTaskIds: ["new"], changed: true
    });
  });

  it("keeps an active selection when it ends beside a concurrent active task, and leaves a viewed old task alone", () => {
    const bothActive = stateWith(task({ id: "demo", state: "completed", startedAtMs: 2_000 }), task({ id: "auto", state: "running", startedAtMs: 1_000 }));
    // demo was selected and just ended; auto was already seen while demo ran → stay on the ended note.
    expect(aiNextTaskSelection({ selectedTaskId: "demo", state: bothActive, seenActiveTaskIds: ["demo", "auto"] })).toEqual({
      selectedTaskId: "demo", seenActiveTaskIds: ["auto"], changed: false
    });
    // The same active set with a freshly started task takes over from an ended selection.
    const freshState = stateWith(task({ id: "old", state: "completed", startedAtMs: 1_000 }), task({ id: "auto", state: "running", startedAtMs: 1_500 }), task({ id: "fresh", state: "running", startedAtMs: 2_000 }));
    expect(aiNextTaskSelection({ selectedTaskId: "old", state: freshState, seenActiveTaskIds: ["auto"] })).toEqual({
      selectedTaskId: "fresh", seenActiveTaskIds: ["auto", "fresh"], changed: true
    });
    // A manually viewed old task is not stolen by an already-seen active task.
    expect(aiNextTaskSelection({ selectedTaskId: "old", state: bothActive, seenActiveTaskIds: ["demo", "auto"] })).toEqual({
      selectedTaskId: "old", seenActiveTaskIds: ["auto"], changed: false
    });
    // Nothing active: the ended selection stays and the seen set empties.
    const ended = stateWith(task({ id: "old", state: "completed", startedAtMs: 1_000 }), task({ id: "new", state: "completed", startedAtMs: 2_000 }));
    expect(aiNextTaskSelection({ selectedTaskId: "new", state: ended, seenActiveTaskIds: ["old", "new"] })).toEqual({
      selectedTaskId: "new", seenActiveTaskIds: [], changed: false
    });
  });

  it("moves to a newly active task over an auto-selected running task, but keeps an explicitly pinned one", () => {
    const bothActive = stateWith(
      task({ id: "old", state: "running", startedAtMs: 1_000 }),
      task({ id: "fresh", state: "running", startedAtMs: 2_000 })
    );
    // The page booted onto an automatic task and another AI's task starts while it still runs.
    expect(aiNextTaskSelection({ selectedTaskId: "old", state: bothActive, seenActiveTaskIds: ["old"] })).toEqual({
      selectedTaskId: "fresh", seenActiveTaskIds: ["fresh", "old"], changed: true
    });
    // An explicit task-picker choice pins the running task until it ends.
    expect(aiNextTaskSelection({ selectedTaskId: "old", state: bothActive, seenActiveTaskIds: ["old"], pinned: true })).toEqual({
      selectedTaskId: "old", seenActiveTaskIds: ["fresh", "old"], changed: false
    });
    // Once the pinned task has ended, a fresh task still takes over.
    const pinnedEnded = stateWith(
      task({ id: "old", state: "completed", startedAtMs: 1_000 }),
      task({ id: "fresh", state: "running", startedAtMs: 2_000 })
    );
    expect(aiNextTaskSelection({ selectedTaskId: "old", state: pinnedEnded, seenActiveTaskIds: ["old"], pinned: true })).toEqual({
      selectedTaskId: "fresh", seenActiveTaskIds: ["fresh"], changed: true
    });
  });
});

describe("task session quota", () => {
  const sessions = (count: number) =>
    Array.from({ length: count }, (_, index) => ({
      sessionId: `sess-${index}`,
      kind: "terminal",
      tool: "terminal.create",
      state: "open",
      startedAtMs: 1_000
    }));

  it("parses session_limit from task reads and falls back to the default cap", () => {
    expect(parseAiTask({ task_id: "task-q", session_limit: 200 })!.sessionLimit).toBe(200);
    expect(parseAiTask({ task_id: "task-q", session_limit: 0 })!.sessionLimit).toBe(AI_TASK_SESSION_LIMIT);
    expect(parseAiTask({ task_id: "task-q", session_limit: -5 })!.sessionLimit).toBe(AI_TASK_SESSION_LIMIT);
    expect(parseAiTask({ task_id: "task-q", session_limit: "nope" })!.sessionLimit).toBe(AI_TASK_SESSION_LIMIT);
    expect(parseAiTask({ task_id: "task-q" })!.sessionLimit).toBe(AI_TASK_SESSION_LIMIT);
    const doc = parseAiTaskDoc({ task: { task_id: "task-q", sessions: [{ id: "sess-0", kind: "terminal", tool: "terminal.create", state: "open" }], session_limit: 16 } })!;
    expect(doc.task.sessionLimit).toBe(16);
    expect(doc.task.sessions).toHaveLength(1);
  });

  it("reports ok / near / full from the live session count and limit", () => {
    expect(aiTaskSessionQuota(task({ sessions: sessions(102), sessionLimit: 128 }))).toEqual({ used: 102, limit: 128, state: "ok" });
    expect(aiTaskSessionQuota(task({ sessions: sessions(103), sessionLimit: 128 }))).toEqual({ used: 103, limit: 128, state: "near" });
    expect(aiTaskSessionQuota(task({ sessions: sessions(128), sessionLimit: 128 }))).toEqual({ used: 128, limit: 128, state: "full" });
    expect(aiTaskSessionQuota(task({ sessions: sessions(129), sessionLimit: 128 })).state).toBe("full");
    expect(aiTaskSessionQuota(task({ sessions: sessions(8), sessionLimit: 10 })).state).toBe("near");
    expect(aiTaskSessionQuota(task({ sessions: sessions(7), sessionLimit: 10 })).state).toBe("ok");
    expect(aiTaskSessionQuota(task({ sessions: sessions(10), sessionLimit: 10 })).state).toBe("full");
    expect(aiTaskSessionQuota(task({ sessions: sessions(1), sessionLimit: 0 }))).toEqual({ used: 1, limit: AI_TASK_SESSION_LIMIT, state: "ok" });
  });

  it("folds session_limit from task.started and counts live task.session events", () => {
    let state = aiApplyEvent(
      emptyAiState(),
      ev("task.started", { task_id: "task-q", title: "Rotate", origin: "auto", state: "running", started_at_ms: 1_000, session_limit: 10 }),
      1_000
    );
    const started = state.tasks["task-q"]!;
    expect(started.sessionLimit).toBe(10);
    expect(aiTaskSessionQuota(started)).toEqual({ used: 0, limit: 10, state: "ok" });

    for (let index = 0; index < 8; index += 1) {
      state = aiApplyEvent(
        state,
        ev("task.session", { task_id: "task-q", session_id: `sess-${index}`, kind: "terminal", tool: "terminal.create", state: "open", started_at_ms: 1_100 + index }),
        2_000
      );
    }
    expect(aiTaskSessionQuota(state.tasks["task-q"]!)).toEqual({ used: 8, limit: 10, state: "near" });

    // A repeated row updates that session's state instead of adding a second count.
    state = aiApplyEvent(
      state,
      ev("task.session", { task_id: "task-q", session_id: "sess-0", kind: "terminal", tool: "terminal.create", state: "closed", started_at_ms: 1_100 }),
      2_100
    );
    expect(state.tasks["task-q"]!.sessions).toHaveLength(8);
    expect(aiTaskSessionQuota(state.tasks["task-q"]!).used).toBe(8);

    for (let index = 8; index < 10; index += 1) {
      state = aiApplyEvent(
        state,
        ev("task.session", { task_id: "task-q", session_id: `sess-${index}`, kind: "terminal", tool: "terminal.create", state: "open", started_at_ms: 1_100 + index }),
        2_200
      );
    }
    expect(aiTaskSessionQuota(state.tasks["task-q"]!)).toEqual({ used: 10, limit: 10, state: "full" });
  });

  it("keeps the default cap when task.started carries no session_limit", () => {
    const state = aiApplyEvent(
      emptyAiState(),
      ev("task.started", { task_id: "task-old", title: "Older device", origin: "api", state: "running", started_at_ms: 1_000 }),
      1_000
    );
    expect(state.tasks["task-old"]!.sessionLimit).toBe(AI_TASK_SESSION_LIMIT);
    expect(AI_TASK_SESSION_LIMIT).toBe(128);
  });
});

describe("C2 summary extras (failures / lastTool / activeCall)", () => {
  it("parses C2 fields defensively and leaves them absent when the device does not send them", () => {
    const parsed = parseAiTask({
      task_id: "task-c2",
      failures: 2,
      last_tool: "runs.exec",
      active_call: { tool: "runs.exec", title: "运行端到端测试", started_at_ms: 1_200 }
    })!;
    expect(parsed.failures).toBe(2);
    expect(parsed.lastTool).toBe("runs.exec");
    expect(parsed.activeCall).toEqual({ tool: "runs.exec", title: "运行端到端测试", startedAtMs: 1_200 });

    // Older devices send none of the extras: no field is invented.
    const bare = parseAiTask({ task_id: "task-bare" })!;
    expect(bare.failures).toBeUndefined();
    expect(bare.lastTool).toBeUndefined();
    expect(bare.activeCall).toBeUndefined();
    expect("failures" in bare).toBe(false);
    expect("lastTool" in bare).toBe(false);
    expect("activeCall" in bare).toBe(false);

    // Malformed values never invent a count, tool or active call.
    const junk = parseAiTask({ task_id: "task-junk", failures: -3, last_tool: "   ", active_call: { title: "no tool" } })!;
    expect(junk.failures).toBeUndefined();
    expect(junk.lastTool).toBeNull();
    expect(junk.activeCall).toBeNull();
    const moreJunk = parseAiTask({ task_id: "task-junk2", failures: "nope", last_tool: 7, active_call: "x" })!;
    expect(moreJunk.failures).toBeUndefined();
    expect(moreJunk.lastTool).toBeNull();
    expect(moreJunk.activeCall).toBeNull();

    // Numeric strings and camelCase fallbacks are tolerated; counts are floored.
    const alt = parseAiTask({ task_id: "task-alt", failures: "3", lastTool: "browser.eval", activeCall: { tool: "browser.eval", startedAtMs: 900 } })!;
    expect(alt.failures).toBe(3);
    expect(alt.lastTool).toBe("browser.eval");
    expect(alt.activeCall).toEqual({ tool: "browser.eval", title: null, startedAtMs: 900 });
    expect(parseAiTask({ task_id: "task-floor", failures: 2.9 })!.failures).toBe(2);

    // Explicit nulls mean "no active call / no tool yet".
    const explicitNull = parseAiTask({ task_id: "task-null", active_call: null, last_tool: null })!;
    expect(explicitNull.activeCall).toBeNull();
    expect(explicitNull.lastTool).toBeNull();
  });

  it("keeps C2 extras in sync with call events so a stale summary cannot override live changes", () => {
    let state = aiMergeTaskList(emptyAiState(), [
      parseAiTask({
        task_id: "task-c2",
        title: "C2",
        state: "running",
        failures: 0,
        last_tool: "browser.open",
        active_call: null,
        started_at_ms: 1_000
      })!
    ]);
    expect(state.tasks["task-c2"]!.failures).toBe(0);
    expect(state.tasks["task-c2"]!.lastTool).toBe("browser.open");

    state = aiApplyEvent(state, ev("call.started", { trace: "tr-run", task_id: "task-c2", tool: "runs.exec", title: "Run tests", args_summary: "cmd=npm test", started_at_ms: 2_000 }), 2_000);
    expect(state.tasks["task-c2"]!.lastTool).toBe("runs.exec");
    expect(state.tasks["task-c2"]!.activeCall).toEqual({ tool: "runs.exec", title: "Run tests", startedAtMs: 2_000 });

    // A successful finish clears the active seed and never increments failures.
    state = aiApplyEvent(state, ev("call.finished", { trace: "tr-run", task_id: "task-c2", ok: true, state: "completed", ended_at_ms: 3_000, ms: 1_000 }), 3_000);
    expect(state.tasks["task-c2"]!.activeCall).toBeNull();
    expect(state.tasks["task-c2"]!.failures).toBe(0);
    expect(state.tasks["task-c2"]!.lastTool).toBe("runs.exec");

    // A failed finish increments the existing counter once; a repeat of the same failure does not.
    state = aiApplyEvent(state, ev("call.started", { trace: "tr-fail", task_id: "task-c2", tool: "runs.exec", started_at_ms: 3_500 }), 3_500);
    state = aiApplyEvent(state, ev("call.finished", { trace: "tr-fail", task_id: "task-c2", ok: false, state: "failed", reason: "executed_failure", ended_at_ms: 4_000, ms: 500 }), 4_000);
    expect(state.tasks["task-c2"]!.failures).toBe(1);
    expect(state.tasks["task-c2"]!.activeCall).toBeNull();
    state = aiApplyEvent(state, ev("call.finished", { trace: "tr-fail", task_id: "task-c2", ok: false, state: "failed", reason: "executed_failure", ended_at_ms: 4_100, ms: 600 }), 4_100);
    expect(state.tasks["task-c2"]!.failures).toBe(1);

    // A denied call with a failure reason is a failure (counted once); a policy refusal is not.
    state = aiApplyEvent(state, ev("call.started", { trace: "tr-den", task_id: "task-c2", tool: "runs.exec", started_at_ms: 4_500 }), 4_500);
    state = aiApplyEvent(state, ev("call.denied", { trace: "tr-den", task_id: "task-c2", tool: "runs.exec", reason: "executed_failure", ended_at_ms: 5_000, ms: 500 }), 5_000);
    expect(state.tasks["task-c2"]!.failures).toBe(2);
    expect(state.tasks["task-c2"]!.activeCall).toBeNull();
    state = aiApplyEvent(state, ev("call.started", { trace: "tr-ref", task_id: "task-c2", tool: "terminal.write", started_at_ms: 5_500 }), 5_500);
    state = aiApplyEvent(state, ev("call.denied", { trace: "tr-ref", task_id: "task-c2", tool: "terminal.write", reason: "operator_paused", ended_at_ms: 5_600 }), 5_600);
    expect(state.tasks["task-c2"]!.failures).toBe(2);
    expect(state.tasks["task-c2"]!.activeCall).toBeNull();
    expect(aiCallState(state.tasks["task-c2"]!.calls.find((entry) => entry.trace === "tr-ref")!)).toBe("refused");
  });

  it("leaves an event-only task without a C2 counter so the failure count falls back to call cards", () => {
    let state = emptyAiState();
    state = aiApplyEvent(state, ev("task.started", { task_id: "task-ev", title: "Ev", started_at_ms: 1_000 }), 1_000);
    state = aiApplyEvent(state, ev("call.started", { trace: "tr-ev", task_id: "task-ev", tool: "runs.exec", started_at_ms: 1_000 }), 1_000);
    expect(state.tasks["task-ev"]!.lastTool).toBe("runs.exec");
    expect(state.tasks["task-ev"]!.activeCall).toEqual({ tool: "runs.exec", title: null, startedAtMs: 1_000 });
    expect(state.tasks["task-ev"]!.failures).toBeUndefined();
    state = aiApplyEvent(state, ev("call.finished", { trace: "tr-ev", task_id: "task-ev", ok: false, state: "failed", ended_at_ms: 2_000, ms: 1_000 }), 2_000);
    expect(state.tasks["task-ev"]!.failures).toBeUndefined();
    expect(state.tasks["task-ev"]!.activeCall).toBeNull();
  });

  it("keeps C2 fields across list/detail merges and prefers event-maintained values on races", () => {
    // A list summary seeds C2 extras; a detail read without last_tool/active_call keeps them.
    let state = aiMergeTaskList(emptyAiState(), [
      parseAiTask({
        task_id: "task-m",
        title: "M",
        state: "running",
        failures: 1,
        last_tool: "browser.eval",
        active_call: { tool: "browser.eval", title: "Eval", started_at_ms: 2_000 }
      })!
    ]);
    state = aiMergeTaskRead(state, parseAiTask({ task_id: "task-m", title: "M", state: "running", failures: 1, calls: [{ trace: "tr-1", tool: "browser.eval", state: "running" }] })!);
    expect(state.tasks["task-m"]!.failures).toBe(1);
    expect(state.tasks["task-m"]!.lastTool).toBe("browser.eval");
    expect(state.tasks["task-m"]!.activeCall).toEqual({ tool: "browser.eval", title: "Eval", startedAtMs: 2_000 });

    // A list summary with no C2 fields (older device) must not wipe the known extras.
    state = aiMergeTaskList(state, [parseAiTask({ task_id: "task-m", title: "M (list)", state: "running" })!]);
    expect(state.tasks["task-m"]!.failures).toBe(1);
    expect(state.tasks["task-m"]!.lastTool).toBe("browser.eval");
    expect(state.tasks["task-m"]!.activeCall).toEqual({ tool: "browser.eval", title: "Eval", startedAtMs: 2_000 });

    // A newer summary's explicit nulls win.
    state = aiMergeTaskList(state, [parseAiTask({ task_id: "task-m", title: "M (list 2)", state: "running", failures: 2, last_tool: null, active_call: null })!]);
    expect(state.tasks["task-m"]!.failures).toBe(2);
    expect(state.tasks["task-m"]!.lastTool).toBeNull();
    expect(state.tasks["task-m"]!.activeCall).toBeNull();

    // Detail read while events landed: the event-maintained extras win over the older read.
    let raced = aiMergeTaskList(emptyAiState(), [
      parseAiTask({ task_id: "task-r", title: "R", state: "running", failures: 0, last_tool: "browser.open", active_call: null })!
    ]);
    raced = aiApplyEvent(raced, ev("call.started", { trace: "tr-r", task_id: "task-r", tool: "runs.exec", started_at_ms: 2_000 }), 2_000);
    raced = aiApplyEvent(raced, ev("call.finished", { trace: "tr-r", task_id: "task-r", ok: false, state: "failed", ended_at_ms: 3_000 }), 3_000);
    expect(raced.tasks["task-r"]!.failures).toBe(1);
    raced = aiMergeTaskReadUnderEvents(
      raced,
      parseAiTask({
        task_id: "task-r",
        title: "R",
        state: "running",
        failures: 0,
        last_tool: "browser.open",
        active_call: null,
        calls: [{ trace: "tr-old", tool: "files.read", state: "completed" }]
      })!
    );
    expect(raced.tasks["task-r"]!.failures).toBe(1);
    expect(raced.tasks["task-r"]!.lastTool).toBe("runs.exec");
    expect(raced.tasks["task-r"]!.activeCall).toBeNull();
    expect(raced.tasks["task-r"]!.calls.map((entry) => entry.trace)).toEqual(["tr-r", "tr-old"]);
  });

  it("does not let a boot list read older than live events regress activity order or C2", () => {
    // The 2.2.14 live strip is ordered newest-activity-first. A list response built before three
    // events can resolve after them (the AI-revision guard lags a render); it must not reset
    // `lastActivityMs`/`updatedAtMs` or blank the event-maintained C2 extras.
    const staleRows = [
      parseAiTask({ task_id: "task-auto", title: "Auto", state: "running", last_activity_ms: 1_000, updated_at_ms: 1_000, failures: 0, last_tool: "runs.exec", active_call: null })!,
      parseAiTask({ task_id: "task-verify", title: "Verify", state: "running", last_activity_ms: 900, updated_at_ms: 900, failures: 0, last_tool: "files.read", active_call: null })!,
      parseAiTask({ task_id: "task-release", title: "Release", state: "running", last_activity_ms: 800, updated_at_ms: 800, failures: 0, last_tool: "runs.exec", active_call: null })!
    ];
    const base = Date.parse("2026-12-19T00:00:00.000Z");
    const ts = (ms: number) => new Date(base + ms).toISOString();
    let state = aiMergeTaskList(emptyAiState(), staleRows);
    state = aiApplyEvent(state, ev("call.started", { trace: "tr-release", task_id: "task-release", tool: "runs.exec", title: "Release", started_at_ms: base + 4_500 }, ts(4_500)), base + 4_500);
    state = aiApplyEvent(state, ev("task.updated", { task_id: "task-verify", last_activity_ms: base + 4_000, updated_at_ms: base + 4_000 }, ts(4_000)), base + 4_000);
    state = aiApplyEvent(state, ev("call.started", { trace: "tr-auto", task_id: "task-auto", tool: "runs.exec", title: "Auto", started_at_ms: base + 5_000 }, ts(5_000)), base + 5_000);
    state = aiMergeTaskList(state, staleRows);
    expect(state.tasks["task-auto"]!.lastActivityMs).toBe(base + 5_000);
    expect(state.tasks["task-release"]!.lastActivityMs).toBe(base + 4_500);
    expect(state.tasks["task-verify"]!.lastActivityMs).toBe(base + 4_000);
    expect(state.tasks["task-auto"]!.activeCall).toMatchObject({ tool: "runs.exec", title: "Auto", startedAtMs: base + 5_000 });
    expect(state.tasks["task-release"]!.activeCall).toMatchObject({ tool: "runs.exec", title: "Release", startedAtMs: base + 4_500 });
    const order = [...Object.values(state.tasks)].sort((a, b) => (b.lastActivityMs ?? 0) - (a.lastActivityMs ?? 0)).map((task) => task.id);
    expect(order).toEqual(["task-auto", "task-release", "task-verify"]);

    // A genuinely newer list (after a reconnect) wins, including its explicit null C2 fields.
    state = aiMergeTaskList(state, [
      parseAiTask({ task_id: "task-auto", title: "Auto", state: "running", last_activity_ms: base + 9_000, updated_at_ms: base + 9_000, failures: 0, last_tool: null, active_call: null })!
    ]);
    expect(state.tasks["task-auto"]!.lastActivityMs).toBe(base + 9_000);
    expect(state.tasks["task-auto"]!.lastTool).toBeNull();
    expect(state.tasks["task-auto"]!.activeCall).toBeNull();
  });

  it("takes task.ended failures and clears an in-flight seed", () => {
    let state = aiMergeTaskList(emptyAiState(), [
      parseAiTask({
        task_id: "task-e",
        title: "E",
        state: "running",
        failures: 1,
        last_tool: "runs.exec",
        active_call: { tool: "runs.exec", title: "Run", started_at_ms: 2_000 }
      })!
    ]);
    state = aiApplyEvent(state, ev("task.ended", { task_id: "task-e", state: "aborted", outcome: "aborted", ended_at_ms: 3_000, failures: 2 }), 3_000);
    expect(state.tasks["task-e"]!.state).toBe("aborted");
    expect(state.tasks["task-e"]!.failures).toBe(2);
    expect(state.tasks["task-e"]!.lastTool).toBe("runs.exec");
    expect(state.tasks["task-e"]!.activeCall).toBeNull();
  });

  it("removes cleared tasks, recomputes newest-first order and leaves approvals/operator state alone", () => {
    let state = aiMergeTaskList(emptyAiState(), [
      parseAiTask({ task_id: "task-a", title: "A", state: "completed", updated_at_ms: 1_000 })!,
      parseAiTask({ task_id: "task-b", title: "B", state: "running", updated_at_ms: 3_000 })!,
      parseAiTask({ task_id: "task-c", title: "C", state: "completed", updated_at_ms: 2_000 })!
    ]);
    state = aiMergeApprovals(state, [parseAiApproval({ approval_id: "apr-1", state: "allowed_once", task_id: "task-a" })!]);
    state = { ...state, operatorPaused: true, pausedTasks: { "task-b": 5 } };
    const revision = state.revision;

    const removed = aiRemoveTasks(state, ["task-a", "missing"]);
    expect(Object.keys(removed.tasks).sort()).toEqual(["task-b", "task-c"]);
    expect(removed.taskOrder).toEqual(["task-b", "task-c"]);
    expect(removed.revision).toBe(revision + 1);
    expect(removed.approvals).toBe(state.approvals);
    expect(removed.operatorPaused).toBe(true);
    expect(removed.pausedTasks).toBe(state.pausedTasks);

    // Unknown ids and an empty id list are no-ops (same state object, no revision bump).
    expect(aiRemoveTasks(removed, [])).toBe(removed);
    expect(aiRemoveTasks(removed, ["missing"])).toBe(removed);

    // Removing the newest task recomputes the order from the remaining records.
    const withoutNewest = aiRemoveTasks(removed, ["task-b"]);
    expect(withoutNewest.taskOrder).toEqual(["task-c"]);
    expect(withoutNewest.tasks["task-b"]).toBeUndefined();
  });

  it("drops rows a fresh task-list read no longer lists, keeping only tasks live events added during the read", () => {
    const base = aiMergeTaskList(emptyAiState(), [
        parseAiTask({ task_id: "task-ghost", title: "Release probe", state: "completed", updated_at_ms: 1_000 })!,
        parseAiTask({ task_id: "task-kept", title: "Kept", state: "running", updated_at_ms: 5_000 })!
    ]);
    // A task a live event delivered while the list read was in flight (newer than its start).
    const state = aiMergeTaskList(base, [
      parseAiTask({ task_id: "task-during-read", title: "New work", state: "running", updated_at_ms: 6_000 })!
    ]);
    const read = [parseAiTask({ task_id: "task-kept", title: "Kept", state: "running", updated_at_ms: 5_000 })!];
    const reconciled = aiReconcileTaskList(state, read, 4_000);
    expect(Object.keys(reconciled.tasks).sort()).toEqual(["task-during-read", "task-kept"]);
    expect(reconciled.taskOrder).toEqual(["task-during-read", "task-kept"]);

    // An empty authoritative list (clear-tests or a service restart) leaves only in-flight rows.
    const emptyRead = aiReconcileTaskList(reconciled, [], 5_500);
    expect(Object.keys(emptyRead.tasks)).toEqual(["task-during-read"]);

    // Events landing during the read win over the older list rows, and old ghosts still go.
    const newer = aiMergeTaskList(reconciled, [parseAiTask({ task_id: "task-kept", title: "Kept (event)", state: "running", updated_at_ms: 7_000 })!]);
    const older = [parseAiTask({ task_id: "task-kept", title: "Kept (read)", state: "running", updated_at_ms: 5_000 })!];
    const merged = aiReconcileTaskList(newer, older, 6_500, false);
    expect(merged.tasks["task-kept"]!.title).toBe("Kept (event)");
    expect(merged.tasks["task-during-read"]).toBeUndefined();

    // Nothing to prune leaves the merged state object untouched by the prune step.
    const stable = aiReconcileTaskList(aiMergeTaskList(emptyAiState(), read), read, 4_000);
    expect(Object.keys(stable.tasks)).toEqual(["task-kept"]);

    // A selected task outside the read window stays for its own detail read to confirm or 404.
    const selectedKept = aiReconcileTaskList(reconciled, [], 9_000, true, ["task-kept"]);
    expect(Object.keys(selectedKept.tasks)).toEqual(["task-kept"]);
  });

  it("removes the rows a live operator.tasks_cleared frame names", () => {
    const state = aiMergeTaskList(emptyAiState(), [
      parseAiTask({ task_id: "task-a", title: "Release A", state: "completed", updated_at_ms: 1_000 })!,
      parseAiTask({ task_id: "task-b", title: "Real work", state: "completed", updated_at_ms: 2_000 })!
    ]);
    const cleared = aiApplyEvent(state, ev("operator.tasks_cleared", { count: 1, task_ids: ["task-a"], kept_running: 0, at_ms: 3_000 }), 3_000);
    expect(Object.keys(cleared.tasks)).toEqual(["task-b"]);

    const malformed = aiApplyEvent(state, ev("operator.tasks_cleared", { task_ids: "nope" }), 3_000);
    expect(malformed).toBe(state);
  });
});
