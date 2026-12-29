import { cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DHome } from "./DHome";
import { resetLocaleForTest } from "./locale";
import { aiTaskView, type AiCall, type AiTask } from "./localAiModel";
import { emptyObserveState } from "./observeState";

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
      observation={emptyObserveState()}
      feedLive
      operatorPaused={false}
      remote={options.remote === true}
      nowMs={NOW}
      onOpenAccess={onOpenAccess}
      onOpenTools={onOpenTools}
      onClearTestTasks={onClearTestTasks}
      clearTestBusy={options.clearTestBusy}
      clearTestError={options.clearTestError}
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
    expect(button.textContent).toBe("清除测试任务 (1)");
    expect(button.disabled).toBe(false);
    expect(button.getAttribute("title") ?? "").toContain("已结束");
    expect(button.getAttribute("title") ?? "").toContain("不会中断");
    expect(button.getAttribute("title") ?? "").toContain("真实记录");
    fireEvent.click(button);
    expect(onClearTestTasks).toHaveBeenCalledTimes(1);
    expect(confirmSpy).not.toHaveBeenCalled();
  });

  it("uses the English label and tooltip when the locale is English", () => {
    resetLocaleForTest("en");
    renderHome({ tasks: [running(), probe(), task()], selected: task() });
    const button = document.querySelector("[data-lf-clear-test-tasks]") as HTMLButtonElement;
    expect(button.textContent).toBe("Clear test tasks (1)");
    expect(button.getAttribute("title") ?? "").toContain("ended release test tasks");
    expect(button.getAttribute("title") ?? "").toContain("never interrupts running tasks");
    expect(button.getAttribute("title") ?? "").toContain("real records");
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
    const busy = renderHome({ tasks: [running(), probe(), task()], selected: task(), clearTestBusy: true, clearTestError: "清除测试任务失败：任务不存在或已失效" });
    const busyButton = busy.container.querySelector("[data-lf-clear-test-tasks]") as HTMLButtonElement;
    expect(busyButton.disabled).toBe(true);
    expect(busyButton.textContent).toBe("正在清除…");
    fireEvent.click(busyButton);
    expect(busy.onClearTestTasks).not.toHaveBeenCalled();
    expect(busy.container.textContent ?? "").toContain("清除测试任务失败：任务不存在或已失效");

    busy.unmount();
    renderHome({ tasks: [running(), probe(), task()], selected: task(), clearTestError: "清除失败" });
    const button = document.querySelector("[data-lf-clear-test-tasks]") as HTMLButtonElement;
    expect(button.disabled).toBe(false);
    expect(button.textContent).toBe("清除测试任务 (1)");
    expect(document.body.textContent ?? "").toContain("清除失败");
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
    for (const needle of ["只读查看", "DSH", "Stop AI Work"]) expect(note).toContain(needle);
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
