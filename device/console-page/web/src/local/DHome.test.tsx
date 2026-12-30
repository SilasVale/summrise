import { cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DHome } from "./DHome";
import { resetLocaleForTest } from "./locale";
import { aiTaskView, type AiCall, type AiTask } from "./localAiModel";
import { emptyObserveState, observeApplyFrame, observeApplyReady, type ObserveState } from "./observeState";

function call(patch: Partial<AiCall> & { trace: string; tool: string }): AiCall {
  return {
    taskId: "task-real",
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
    id: "task-real",
    title: "核对 checkout 页面",
    state: "completed",
    origin: "api",
    paused: false,
    plan: null,
    startedAtMs: 1_000,
    updatedAtMs: 2_000,
    endedAtMs: 2_000,
    handedOverAtMs: null,
    reason: null,
    aiDetached: false,
    detachedAtMs: null,
    lastActivityMs: 2_000,
    idleExpiresAtMs: null,
    calls: [],
    sessions: [],
    sessionLimit: 128,
    client: { name: "claude-code", version: "1.0" },
    ...patch
  };
}

const NOW = 10_000;

function probe(ended = true): AiTask {
  return task({
    id: "task-probe",
    title: "Release probe 2.2.19",
    state: ended ? "completed" : "running",
    endedAtMs: ended ? 8_000 : null,
    lastActivityMs: ended ? 8_000 : 2_500,
    client: { name: "Summrise Release Probe 2.2.19", version: "2.2.19" }
  });
}

function running(id = "task-run", lastActivityMs = 2_000): AiTask {
  return task({
    id,
    title: "修复 checkout 布局",
    state: "running",
    endedAtMs: null,
    lastActivityMs,
    client: { name: "claude-code", version: "1.0" }
  });
}

function renderHome(options: {
  tasks?: AiTask[];
  selected?: AiTask | null;
  remote?: boolean;
  clearTestBusy?: boolean;
  clearTestError?: string | null;
  clearTestResult?: { cleared: number; keptRunning: number; selectedCleared: boolean } | null;
  tasksState?: "connecting" | "ok" | "failed";
  tasksReadDetail?: string | null;
  onRetryTasks?: () => void;
  detailState?: "loading" | "ok" | "failed";
  detailError?: string | null;
  onRetryDetail?: () => void;
  connectedClients?: number | null;
  operatorPaused?: boolean;
  feedLive?: boolean;
  feedConnecting?: boolean;
  feedEverLive?: boolean;
  observation?: ObserveState;
} = {}) {
  const tasks = options.tasks ?? [task()];
  const selected = options.selected === undefined ? tasks[0] ?? null : options.selected;
  const onSelectTask = vi.fn();
  const onClearTestTasks = vi.fn();
  const onOpenAccess = vi.fn();
  const onOpenTools = vi.fn();
  const utils = render(
    <DHome
      machineName="workshop"
      tasks={tasks}
      selectedTask={selected}
      selectedView={selected !== null ? aiTaskView(selected, { nowMs: NOW }) : null}
      onSelectTask={onSelectTask}
      observation={options.observation ?? emptyObserveState()}
      feedLive={options.feedLive ?? true}
      feedConnecting={options.feedConnecting}
      feedEverLive={options.feedEverLive}
      operatorPaused={options.operatorPaused ?? false}
      remote={options.remote === true}
      nowMs={NOW}
      onOpenAccess={onOpenAccess}
      onOpenTools={onOpenTools}
      onClearTestTasks={onClearTestTasks}
      clearTestBusy={options.clearTestBusy}
      clearTestError={options.clearTestError}
      clearTestResult={options.clearTestResult}
      tasksState={options.tasksState}
      tasksReadDetail={options.tasksReadDetail}
      onRetryTasks={options.onRetryTasks}
      detailState={options.detailState}
      detailError={options.detailError}
      onRetryDetail={options.onRetryDetail}
      connectedClients={options.connectedClients}
    />
  );
  return { ...utils, onSelectTask, onClearTestTasks };
}

describe("DHome: clear test tasks action", () => {
  beforeEach(() => {
    resetLocaleForTest("zh");
  });
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
    resetLocaleForTest("zh");
  });

  it("shows the action only for nonzero ended test tasks, calls the handler once and never confirms", () => {
    const confirmSpy = vi.spyOn(window, "confirm").mockReturnValue(false);
    const { onClearTestTasks } = renderHome({ tasks: [running(), probe(), task()], selected: task() });
    const button = document.querySelector("[data-lf-clear-test-tasks]") as HTMLButtonElement;
    expect(button).toBeTruthy();
    expect(button.textContent).toBe("清除发布测试任务 (1)");
    expect(button.disabled).toBe(false);
    expect(button.getAttribute("title") ?? "").toContain("已结束");
    expect(button.getAttribute("title") ?? "").toContain("不会中断");
    expect(button.getAttribute("title") ?? "").toContain("真实任务或记录");
    // Scope is readable without hovering; the probe row itself is marked as a test task.
    const scope = document.querySelector("[data-lf-clear-test-scope]");
    expect(scope?.textContent).toBe("将清除 1 条已结束的发布验证测试任务；正在运行的任务会保留。");
    expect(document.querySelector('[data-lf-recent-task="task-probe"] [data-lf-test-task-tag]')?.textContent).toBe(
      "测试"
    );
    expect(document.querySelector('[data-lf-recent-task="task-real"] [data-lf-test-task-tag]')).toBeNull();
    fireEvent.click(button);
    expect(onClearTestTasks).toHaveBeenCalledTimes(1);
    expect(confirmSpy).not.toHaveBeenCalled();
  });

  it("uses the English label and tooltip when the locale is English", () => {
    resetLocaleForTest("en");
    renderHome({ tasks: [running(), probe(), task()], selected: task() });
    const button = document.querySelector("[data-lf-clear-test-tasks]") as HTMLButtonElement;
    expect(button.textContent).toBe("Clear release test tasks (1)");
    expect(button.getAttribute("title") ?? "").toContain("ended release-check test tasks");
    expect(button.getAttribute("title") ?? "").toContain("never interrupts running tasks");
    expect(button.getAttribute("title") ?? "").toContain("real tasks or records");
    expect(document.querySelector("[data-lf-clear-test-scope]")?.textContent).toBe(
      "Clears 1 ended release-check test task; running tasks are kept."
    );
    expect(document.querySelector('[data-lf-recent-task="task-probe"] [data-lf-test-task-tag]')?.textContent).toBe(
      "Test"
    );
    cleanup();
    renderHome({ tasks: [running(), probe(), task()], selected: task(), clearTestBusy: true });
    expect(document.querySelector("[data-lf-clear-test-tasks]")?.textContent).toBe("Clearing…");
  });

  it("hides the action when only running probes or real ended tasks exist, or the machine is remote", () => {
    const { unmount } = renderHome({ tasks: [running(), probe(false), task()], selected: task() });
    expect(document.querySelector("[data-lf-clear-test-tasks]")).toBeNull();
    unmount();
    renderHome({ tasks: [running(), probe(), task()], selected: task(), remote: true });
    expect(document.querySelector("[data-lf-clear-test-tasks]")).toBeNull();
  });

  it("disables the action while busy, shows the clearing label, and renders a plain inline error", () => {
    const busy = renderHome({ tasks: [running(), probe(), task()], selected: task(), clearTestBusy: true, clearTestError: "清除发布测试任务失败：任务不存在或已失效" });
    const busyButton = busy.container.querySelector("[data-lf-clear-test-tasks]") as HTMLButtonElement;
    expect(busyButton.disabled).toBe(true);
    expect(busyButton.textContent).toBe("正在清除…");
    fireEvent.click(busyButton);
    expect(busy.onClearTestTasks).not.toHaveBeenCalled();
    expect(busy.container.textContent ?? "").toContain("清除发布测试任务失败：任务不存在或已失效");

    busy.unmount();
    renderHome({ tasks: [running(), probe(), task()], selected: task(), clearTestError: "清除失败" });
    const button = document.querySelector("[data-lf-clear-test-tasks]") as HTMLButtonElement;
    expect(button.disabled).toBe(false);
    expect(button.textContent).toBe("清除发布测试任务 (1)");
    expect(document.body.textContent ?? "").toContain("清除失败");
  });

  it("counts running test tasks in the scope and reports what was cleared or kept", () => {
    const runningProbe = task({
      id: "task-probe-run",
      title: "Release probe 2.2.20",
      state: "running",
      endedAtMs: null,
      lastActivityMs: 2_500,
      client: { name: "Summrise Release Probe 2.2.20", version: "2.2.20" }
    });
    const first = renderHome({ tasks: [runningProbe, probe(), task()], selected: task() });
    expect(document.querySelector("[data-lf-clear-test-scope]")?.textContent).toBe(
      "将清除 1 条已结束的发布验证测试任务；另有 1 条运行中的测试任务会保留。"
    );
    expect(document.querySelectorAll("[data-lf-test-task-tag]")).toHaveLength(2);
    first.unmount();

    const second = renderHome({
      tasks: [runningProbe, task()],
      selected: task(),
      clearTestResult: { cleared: 1, keptRunning: 1, selectedCleared: true }
    });
    expect(second.container.querySelector("[data-lf-clear-test-tasks]")).toBeNull();
    expect(second.container.querySelector("[data-lf-clear-test-notice]")?.textContent).toBe(
      "已清除 1 条发布验证测试任务；另有 1 条运行中的测试任务保留。原选中的测试任务已清除，页面已切换到剩余任务或空状态。"
    );
    second.unmount();

    resetLocaleForTest("en");
    renderHome({
      tasks: [task()],
      selected: task(),
      clearTestResult: { cleared: 1, keptRunning: 1, selectedCleared: true }
    });
    expect(document.querySelector("[data-lf-clear-test-notice]")?.textContent).toBe(
      "Cleared 1 release-check test task; 1 running test task kept. The selected test task was removed; the view moved to a remaining task or the empty state."
    );
  });
});

describe("DHome: running task state truth", () => {
  beforeEach(() => {
    resetLocaleForTest("zh");
  });
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
    resetLocaleForTest("zh");
  });

  it("shows the local pause on running task rows and the title chip", () => {
    const active = running();
    renderHome({ tasks: [active], selected: active, operatorPaused: true });
    const row = document.querySelector('[data-lf-recent-task="task-run"]') as HTMLElement;
    expect(row.textContent).toContain("已暂停");
    expect(row.getAttribute("data-lf-recent-tone")).toBe("warn");
    const chip = document.querySelector("[data-lf-thread-state-tag]") as HTMLElement;
    expect(chip.textContent).toContain("已暂停");
    expect(chip.className).toContain("is-warn");
    expect(document.querySelector("[data-lf-home-paused]")).not.toBeNull();
  });

  it("does not apply the local pause to a remote task's row or title chip", () => {
    const remoteRunning = task({ id: "task-remote", title: "远端发布检查", state: "running", endedAtMs: null });
    renderHome({ tasks: [remoteRunning], selected: remoteRunning, remote: true, operatorPaused: true });
    expect(document.querySelector('[data-lf-recent-task="task-remote"]')?.textContent).toContain("进行中");
    expect(document.querySelector("[data-lf-thread-state-tag]")?.textContent).toContain("进行中");
    expect(document.querySelector("[data-lf-home-paused]")).toBeNull();
  });

  it("shows the read-only live card for a running remote task and points Stop AI at that computer", () => {
    const remoteTask = task({
      id: "task-remote",
      title: "远端发布检查",
      state: "running",
      endedAtMs: null,
      calls: [
        call({
          trace: "tr-remote",
          taskId: "task-remote",
          tool: "terminal.write",
          title: "查看远程终端",
          rawState: "running",
          sessionId: "remote-term-1",
          window: "terminal",
          endedAtMs: null,
          ms: null
        })
      ]
    });
    let observation = emptyObserveState();
    observation = observeApplyReady(observation, {
      source: "group",
      deviceId: "dev-remote",
      taskId: "task-remote",
      state: "running",
      paused: false,
      sessions: [
        {
          sessionId: "remote-term-1",
          kind: "terminal",
          tool: "terminal.write",
          call: "tr-remote",
          client: null,
          state: "running"
        }
      ],
      pendingApprovals: 0,
      fps: 2,
      maxFrameBytes: 524_288
    });
    observation = observeApplyFrame(
      observation,
      {
        taskId: "task-remote",
        sessionId: "remote-term-1",
        kind: "terminal",
        tool: "terminal.write",
        call: "tr-remote",
        client: null,
        state: "running",
        seq: 1,
        atMs: NOW,
        frame: { format: "text", text: "remote output", lines: 1, bytes: 13, truncated: false }
      },
      NOW
    );
    renderHome({ tasks: [remoteTask], selected: remoteTask, remote: true, observation });
    const card = document.querySelector('[data-lf-live-display="true"]');
    expect(card).not.toBeNull();
    expect(card?.getAttribute("data-lf-live-kind")).toBe("terminal");
    expect(card?.getAttribute("data-lf-live-badge")).toBe("live");
    expect(document.querySelector("[data-lf-live-action]")?.textContent).toBe("AI 正在：查看远程终端");
    expect(document.querySelector('[data-lf-live-output="terminal"]')?.textContent).toContain("remote output");
    expect(card?.textContent).toContain("任务所在电脑上右键点击屏幕右下角任务栏的 Summrise 图标");
    expect(card?.textContent).not.toContain("停止 AI：");
  });

  it("marks a running task with a failed step in its row and title chip, and names it in the topbar", () => {
    const failedTask = task({
      id: "task-failed",
      title: "发布前检查",
      state: "running",
      endedAtMs: null,
      calls: [
        call({
          trace: "tr-fail",
          tool: "runs.exec",
          rawState: "failed",
          startedAtMs: 1_000,
          endedAtMs: 1_100,
          ms: 100
        })
      ]
    });
    renderHome({ tasks: [failedTask], selected: failedTask, detailState: "ok" });
    const row = document.querySelector('[data-lf-recent-task="task-failed"]') as HTMLElement;
    expect(row.textContent).toContain("进行中 · 有失败步骤");
    expect(row.getAttribute("data-lf-recent-tone")).toBe("warn");
    expect(row.getAttribute("data-lf-recent-has-failure")).toBe("true");
    expect(document.querySelector("[data-lf-thread-state-tag]")?.textContent).toContain("进行中 · 有失败步骤");
    expect(document.querySelector("[data-lf-thread-has-failure]")).not.toBeNull();
  });
});

describe("DHome: noise reduction copy and threads", () => {
  beforeEach(() => {
    resetLocaleForTest("zh");
  });
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
    resetLocaleForTest("zh");
  });

  it("shows short eyebrow/foot copy, hides lifecycle rows and runs.exec args, and offers a one-line read-only note", () => {
    const detailed = task({
      calls: [
        call({ trace: "tr-begin", tool: "task.begin", title: "Start task", startedAtMs: 1_000, endedAtMs: 1_050, ms: 50 }),
        call({ trace: "tr-handback", tool: "task.handback", title: "交还任务", argsSummary: "all", startedAtMs: 1_100, endedAtMs: 1_200, ms: 100 }),
        call({ trace: "tr-run", tool: "runs.exec", title: "npm run test:e2e", argsSummary: JSON.stringify({ command: "npm", args: ["run", "test:e2e"] }), rawState: "completed", startedAtMs: 1_300, endedAtMs: 1_800, ms: 500 }),
        call({ trace: "tr-read", tool: "files.read", title: "读取文件", argsSummary: "src/a.ts", startedAtMs: 1_900, endedAtMs: 2_000, ms: 100 })
      ]
    });
    const { container } = renderHome({ tasks: [detailed], selected: detailed });
    expect(container.querySelector("[data-lf-thread-eyebrow]")?.textContent).toBe("历史任务");
    expect(container.querySelector(".dh-foot-note")).toBeNull();
    expect((container.querySelector(".dh-tasks-foot")?.textContent ?? "")).toBe("点一条任务回看记录。");
    const note = container.querySelector("[data-lf-readonly-note]")?.textContent ?? "";
    expect(note).toBe("只读记录；任务已结束。");
    expect(note).not.toContain("DSH");
    expect(note).not.toContain("Stop AI Work");
    expect(container.querySelector('[data-lf-thread-entry="tr-begin"]')).toBeNull();
    expect(container.querySelector('[data-lf-thread-entry="tr-handback"]')).toBeTruthy();
    expect(container.querySelector('[data-lf-thread-entry="tr-run"] [data-lf-thread-args]')).toBeNull();
    expect(container.querySelector('[data-lf-thread-entry="tr-read"] [data-lf-thread-args]')?.textContent ?? "").toContain("src/a.ts");
  });

  it("renders an active task eyebrow without the read-only suffix", () => {
    const active = task({ id: "task-run", title: "修复 checkout 布局", state: "running", endedAtMs: null });
    const { container } = renderHome({ tasks: [active], selected: active });
    expect(container.querySelector("[data-lf-thread-eyebrow]")?.textContent).toBe("AI 任务");
    expect(container.querySelector("[data-lf-home-others]")).toBeNull();
  });

  it("makes the other-running indicator a button that selects the first other running task", () => {
    const ended = task();
    const older = running("task-run-old", 2_000);
    const newer = running("task-run-new", 3_000);
    const { onSelectTask } = renderHome({ tasks: [ended, older, newer], selected: ended });
    const others = document.querySelector("[data-lf-home-others]") as HTMLButtonElement;
    expect(others).toBeTruthy();
    expect(others.tagName).toBe("BUTTON");
    expect(others.getAttribute("type")).toBe("button");
    expect(others.getAttribute("data-lf-home-others")).toBe("2");
    expect(others.textContent).toBe("另外 2 个任务在运行");
    fireEvent.click(others);
    expect(onSelectTask).toHaveBeenCalledWith("task-run-new");
  });
});

describe("DHome: truthful states for a zero-knowledge operator", () => {
  beforeEach(() => {
    resetLocaleForTest("zh");
  });
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
    resetLocaleForTest("zh");
  });

  it("shows connected-but-idle instead of the connect onboarding when an AI is connected", () => {
    renderHome({ tasks: [], selected: null, connectedClients: 1 });
    const text = document.body.textContent ?? "";
    expect(text).toContain("AI 已连接，当前没有任务");
    expect(text).not.toContain("让 AI 可以操作这台电脑");
    expect(document.querySelector('[data-lf-home-connected="true"]')).toBeTruthy();
    expect(document.querySelector("[data-lf-home-tools]")?.textContent).toBe("本机工具");
    expect(document.querySelector("[data-lf-home-connect]")?.textContent).toBe("查看 AI 接入");
  });

  it("keeps the first-run connect card when no AI is connected", () => {
    renderHome({ tasks: [], selected: null, connectedClients: 0 });
    expect(document.body.textContent ?? "").toContain("让 AI 可以操作这台电脑");
    expect(document.querySelector("[data-lf-home-connect]")?.textContent).toBe("连接 AI");
  });

  it("never offers the local connect card on a remote machine with no tasks", () => {
    renderHome({ tasks: [], selected: null, remote: true, connectedClients: 0 });
    const text = document.body.textContent ?? "";
    expect(text).toContain("这台电脑上没有 AI 任务");
    expect(text).toContain("那台电脑上右键点击屏幕右下角任务栏的 Summrise 图标");
    expect(text).toContain("Stop AI Work 或 Resume AI Work");
    expect(text).not.toContain("连接 AI");
    expect(document.querySelector("[data-lf-home-connect]")).toBeNull();
    expect(document.querySelector("[data-lf-home-tools]")).toBeNull();
  });

  it("renders a failed task-list read as a named error with Retry, not an empty state", () => {
    const onRetryTasks = vi.fn();
    renderHome({ tasks: [], selected: null, tasksState: "failed", tasksReadDetail: "本机服务没有响应", onRetryTasks });
    const text = document.body.textContent ?? "";
    expect(text).toContain("任务列表读取失败");
    expect(text).toContain("本机服务没有响应");
    expect(text).not.toContain("让 AI 可以操作这台电脑");
    expect(text).not.toContain("还没有任务");
    const retries = document.querySelectorAll("[data-lf-tasks-retry]");
    expect(retries.length).toBe(2);
    fireEvent.click(retries[0]!);
    expect(onRetryTasks).toHaveBeenCalledTimes(1);
  });

  it("shows a reading state, not 'no tasks', while the first list read is pending", () => {
    renderHome({ tasks: [], selected: null, tasksState: "connecting" });
    const text = document.body.textContent ?? "";
    expect(text).toContain("正在读取任务…");
    expect(text).not.toContain("还没有任务");
    expect(text).not.toContain("让 AI 可以操作这台电脑");
  });

  it("does not call the first pending live connection a lost connection", () => {
    const view = renderHome({ feedLive: false, feedEverLive: false, feedConnecting: true });
    expect(document.querySelector("[data-lf-home-reconnect]")).toBeNull();
    expect(document.querySelector("[data-lf-home-feed-pending]")).toBeNull();
    view.unmount();

    renderHome({ feedLive: false, feedEverLive: false, feedConnecting: false });
    expect(document.querySelector("[data-lf-home-reconnect]")).toBeNull();
    expect(document.querySelector("[data-lf-home-feed-pending]")?.textContent ?? "").toContain("实时连接尚未建立");
    cleanup();
  });

  it("keeps the reconnect banner once the feed has been live", () => {
    renderHome({ feedLive: false, feedEverLive: true });
    expect(document.querySelector("[data-lf-home-reconnect]")?.textContent ?? "").toContain("实时连接中断");
    expect(document.querySelector("[data-lf-home-feed-pending]")).toBeNull();
  });

  it("names a failed remote task-list read as the target machine's, not the local service", () => {
    renderHome({
      tasks: [],
      selected: null,
      remote: true,
      tasksState: "failed",
      tasksReadDetail: "群组任务读取失败（HTTP 503）",
      onRetryTasks: vi.fn()
    });
    const text = document.body.textContent ?? "";
    expect(text).toContain("远程任务列表读取失败");
    expect(text).toContain("目标机器");
    expect(text).toContain("群组任务读取失败（HTTP 503）");
    expect(text).toContain("请确认目标机器在线，然后重试");
    expect(text).not.toContain("本机服务");
  });

  it("says it is reading the target machine's tasks while a remote list is pending", () => {
    renderHome({ tasks: [], selected: null, remote: true, tasksState: "connecting" });
    const text = document.body.textContent ?? "";
    expect(text).toContain("正在读取远程只读任务");
    expect(text).toContain("正在向目标机器读取任务列表");
    expect(text).not.toContain("正在向本机服务读取");
  });

  it("keeps the last rows but marks them stale when a later list read fails", () => {
    const ended = task();
    renderHome({ tasks: [ended], selected: null, tasksState: "failed", tasksReadDetail: "HTTP 500" });
    expect(document.querySelector("[data-lf-tasks-error]")?.textContent ?? "").toContain("下面显示的是上次读取到的任务");
    expect(document.querySelectorAll("[data-lf-recent-task]").length).toBe(1);
    expect(document.body.textContent ?? "").toContain("当前没有 AI 任务");
  });

  it("renders a failed activity read with Retry and does not claim there is no activity", () => {
    const onRetryDetail = vi.fn();
    const selected = task({ state: "running", endedAtMs: null, title: "读取文件" });
    renderHome({ tasks: [selected], selected, detailState: "failed", detailError: "本机服务没有响应", onRetryDetail });
    const text = document.body.textContent ?? "";
    expect(text).toContain("活动记录读取失败");
    expect(text).toContain("本机服务没有响应");
    expect(text).not.toContain("还没有活动记录");
    fireEvent.click(document.querySelector("[data-lf-thread-retry]")!);
    expect(onRetryDetail).toHaveBeenCalledTimes(1);
  });

  it("shows a reading state for the activity record while its read is pending", () => {
    const selected = task({ state: "running", endedAtMs: null });
    renderHome({ tasks: [selected], selected, detailState: "loading" });
    const text = document.body.textContent ?? "";
    expect(text).toContain("正在读取活动记录…");
    expect(text).not.toContain("还没有活动记录");
  });

  it("maps a known refusal to plain language and keeps an unknown code as a visible diagnostics note", () => {
    const known = task({
      id: "task-known",
      state: "running",
      endedAtMs: null,
      calls: [
        call({
          trace: "tr-refused",
          tool: "terminal.write",
          rawState: "refused",
          reason: "session_not_owned",
          startedAtMs: 1_000,
          endedAtMs: 1_100,
          ms: 100
        })
      ]
    });
    const first = renderHome({ tasks: [known], selected: known, detailState: "ok" });
    const knownFailure = document.querySelector('[data-lf-thread-failure="tr-refused"]');
    expect(knownFailure?.textContent).toBe("会话已交接");
    expect(knownFailure?.querySelector("[data-lf-thread-failure-code]")).toBeNull();
    first.unmount();
    const unknown = task({
      id: "task-unknown",
      state: "running",
      endedAtMs: null,
      calls: [
        call({
          trace: "tr-weird",
          tool: "runs.exec",
          rawState: "failed",
          reason: "weird_code",
          startedAtMs: 1_000,
          endedAtMs: 1_100,
          ms: 100
        })
      ]
    });
    renderHome({ tasks: [unknown], selected: unknown, detailState: "ok" });
    const weirdFailure = document.querySelector('[data-lf-thread-failure="tr-weird"]');
    expect(weirdFailure?.textContent ?? "").toContain("失败");
    expect(weirdFailure?.querySelector("[data-lf-thread-failure-code]")?.textContent ?? "").toContain("weird_code");
  });

  it("offers a real Retry control for a failed clear-test action", () => {
    const { onClearTestTasks } = renderHome({
      tasks: [running(), probe(), task()],
      selected: task(),
      clearTestError: "清除发布测试任务失败：本机服务没有响应"
    });
    const retry = document.querySelector("[data-lf-clear-test-retry]");
    expect(retry).toBeTruthy();
    fireEvent.click(retry!);
    expect(onClearTestTasks).toHaveBeenCalledTimes(1);
  });

  it("does not apply the local pause to a remote task, and points remote resume at that computer's tray", () => {
    const remoteRunning = task({ id: "task-remote", state: "running", endedAtMs: null, paused: false });
    renderHome({ tasks: [remoteRunning], selected: remoteRunning, remote: true, operatorPaused: true });
    expect(document.querySelector("[data-lf-home-paused]")).toBeNull();
    cleanup();
    const remotePaused = task({ id: "task-remote", state: "running", endedAtMs: null, paused: true });
    renderHome({ tasks: [remotePaused], selected: remotePaused, remote: true });
    const banner = document.querySelector("[data-lf-home-paused]");
    expect(banner?.textContent ?? "").toContain("那台电脑上右键点击屏幕右下角任务栏的 Summrise 图标");
    expect(banner?.textContent ?? "").toContain("Resume AI Work");
    expect(banner?.textContent ?? "").not.toContain("恢复 AI：");
  });
});

function retainedObservation(
  taskId: string,
  trace: string,
  sessionId: string,
  kind: "run" | "browser" = "browser"
): ObserveState {
  let state = emptyObserveState();
  state = observeApplyReady(state, {
    source: "local",
    deviceId: "dev-this",
    taskId,
    state: "running",
    paused: false,
    sessions: [],
    pendingApprovals: 0,
    fps: 2,
    maxFrameBytes: 524_288
  });
  state = observeApplyFrame(
    state,
    {
      taskId,
      sessionId,
      kind,
      tool: kind === "run" ? "runs.exec" : "browser.eval",
      call: trace,
      client: null,
      state: "done",
      seq: 1,
      atMs: 1_500,
      frame:
        kind === "run"
          ? { format: "run", tail: "final output line", lines: 1, bytes: 17, truncated: false }
          : { format: "image", mime: "image/png", data: "aGVsbG8=", bytes: 5, width: 1, height: 1 }
    },
    5_000
  );
  return state;
}

describe("DHome: final frame and screenshot lightbox accessibility", () => {
  beforeEach(() => {
    resetLocaleForTest("zh");
  });
  afterEach(() => {
    cleanup();
    resetLocaleForTest("zh");
  });

  it("keeps the final frame in an ended card for a watched task and omits it for a past or remote task", () => {
    const ended = task({
      id: "task-ended",
      state: "completed",
      endedAtMs: 2_000,
      calls: [
        call({
          trace: "tr-final",
          taskId: "task-ended",
          tool: "runs.exec",
          rawState: "completed",
          sessionId: "run-final",
          runId: "run-final",
          endedAtMs: 2_000,
          ms: 1_000
        })
      ]
    });
    const observed = retainedObservation("task-ended", "tr-final", "run-final", "run");
    renderHome({ tasks: [ended], selected: ended, observation: observed });
    const card = document.querySelector('[data-lf-live-display="true"]');
    expect(card).toBeTruthy();
    expect(card?.getAttribute("data-lf-live-badge")).toBe("ended");
    expect(card?.getAttribute("data-lf-live-ended")).toBe("true");
    expect(document.querySelector("[data-lf-live-action]")?.textContent).toBe("任务已结束");
    expect(document.querySelector('[data-lf-live-output="run"]')?.textContent).toContain("final output line");
    expect(card?.textContent).toContain("只读记录；任务已结束。");

    cleanup();
    renderHome({ tasks: [ended], selected: ended });
    expect(document.querySelector('[data-lf-live-display="true"]')).toBeNull();

    cleanup();
    renderHome({ tasks: [ended], selected: ended, observation: observed, remote: true });
    expect(document.querySelector('[data-lf-live-display="true"]')).toBeNull();
  });

  it("focus-traps the screenshot lightbox and restores focus to the thumbnail", () => {
    const shotTask = task({
      id: "task-shot",
      state: "completed",
      endedAtMs: 2_000,
      calls: [
        call({
          trace: "tr-shot",
          taskId: "task-shot",
          tool: "browser.eval",
          rawState: "completed",
          sessionId: "sess-shot",
          endedAtMs: 2_000,
          ms: 400
        })
      ]
    });
    const observed = retainedObservation("task-shot", "tr-shot", "sess-shot");
    renderHome({ tasks: [shotTask], selected: shotTask, observation: observed });
    const thumb = document.querySelector("[data-lf-thread-image]") as HTMLButtonElement;
    expect(thumb).toBeTruthy();
    thumb.focus();
    fireEvent.click(thumb);
    const dialog = document.querySelector('[data-lf-thread-image-large="true"]') as HTMLElement;
    expect(dialog).toBeTruthy();
    const close = dialog.querySelector("button") as HTMLButtonElement;
    expect(document.activeElement).toBe(close);
    fireEvent.keyDown(close, { key: "Tab" });
    expect(document.activeElement).toBe(close);
    fireEvent.keyDown(close, { key: "Tab", shiftKey: true });
    expect(document.activeElement).toBe(close);
    fireEvent.keyDown(close, { key: "Escape" });
    expect(document.querySelector('[data-lf-thread-image-large="true"]')).toBeNull();
    expect(document.activeElement).toBe(thumb);
  });
});
