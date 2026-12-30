import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { AiCall, AiTask } from "./localAiModel";
import { aiTaskView } from "./localAiModel";
import { emptyObserveState, observeApplyFrame, observeApplyReady, observeConnectingState, type ObserveState } from "./observeState";
import type { ObserveFrame } from "./observeApi";
import { DLiveDisplay, type DLiveDisplayProps } from "./DLiveDisplay";
import { resetLocaleForTest } from "./locale";

const AT = 1_790_000_000_000;

beforeEach(() => resetLocaleForTest("zh"));
afterEach(() => {
  cleanup();
  resetLocaleForTest("en");
});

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
    plan: ["打开页面", "填写卡号", "验证结算流程"],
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

function frame(overrides: Partial<ObserveFrame>): ObserveFrame {
  return {
    taskId: "task-1",
    sessionId: "run-1",
    kind: "run",
    tool: "runs.exec",
    call: null,
    client: null,
    state: "running",
    seq: 1,
    atMs: AT,
    frame: null,
    ...overrides
  };
}

function observation(frames: ObserveFrame[]): ObserveState {
  let state = emptyObserveState();
  state = observeApplyReady(state, {
    source: "local",
    deviceId: "device-1",
    taskId: "task-1",
    state: "running",
    paused: false,
    sessions: [],
    pendingApprovals: 0,
    fps: 2,
    maxFrameBytes: 524_288
  });
  for (const item of frames) state = observeApplyFrame(state, item, AT + 10);
  return state;
}

function props(overrides: Partial<DLiveDisplayProps> = {}): DLiveDisplayProps {
  const calls = overrides.view?.task.calls ?? [call({ trace: "tr-b", planStep: 1, tool: "runs.exec", title: "端到端测试" })];
  const baseTask = overrides.task ?? task({ calls });
  const view = overrides.view ?? aiTaskView(baseTask, { nowMs: AT + 1_000 });
  const frames = [
    frame({ sessionId: "run-1", kind: "run", tool: "runs.exec", call: "tr-b", frame: { format: "run", tail: "line 1\nline 2\nline 3" } })
  ];
  return {
    task: baseTask,
    view,
    observation: observation(frames),
    paused: false,
    disconnected: false,
    feedLive: true,
    ...overrides
  };
}

describe("DLiveDisplay card", () => {
  it("shows the running call, its plan step, the real output and only the Expand control", () => {
    const { container } = render(<DLiveDisplay {...props()} />);
    const card = container.querySelector('[data-lf-live-display="true"]')!;
    expect(card).not.toBeNull();
    expect(card.getAttribute("data-lf-live-badge")).toBe("live");
    expect(card.getAttribute("data-lf-live-kind")).toBe("run");
    expect(container.querySelector("[data-lf-live-action]")!.textContent).toBe("AI 正在：端到端测试");
    expect(container.querySelector("[data-lf-live-step]")!.textContent).toBe("第 2 步 / 共 3 步 · 填写卡号");
    expect(container.querySelector('[data-lf-live-output="run"]')!.textContent).toContain("line 3");
    const buttons = within(card as HTMLElement).getAllByRole("button");
    expect(buttons).toHaveLength(1);
    expect(buttons[0]!.getAttribute("data-lf-live-expand")).toBe("true");
    expect(card.textContent).toContain("只读查看，不会打断 AI");
    expect(card.textContent).toContain("停止 AI：右键点击屏幕右下角任务栏的 Summrise 图标，选择 Stop AI Work");
    expect(card.textContent).toContain("实时");
  });

  it("keeps the last 10 lines in the card and says so when earlier lines were clipped", () => {
    const lines = Array.from({ length: 14 }, (_, index) => `line ${index + 1}`).join("\n");
    const p = props({
      observation: observation([frame({ sessionId: "run-1", frame: { format: "run", tail: lines } })])
    });
    const { container } = render(<DLiveDisplay {...p} />);
    const output = container.querySelector('[data-lf-live-output="run"]')!;
    expect(output.textContent).toContain("line 5");
    expect(output.textContent).not.toContain("line 4");
    expect(container.querySelector("[data-lf-live-more]")!.textContent).toContain("只显示最后 10 行");
  });

  it("draws an honest placeholder when no frame has arrived yet", () => {
    const connecting = props({ observation: observeConnectingState() });
    const { container, rerender } = render(<DLiveDisplay {...connecting} />);
    expect(container.querySelector("[data-lf-live-placeholder]")!.textContent).toContain("正在打开实时画面");
    expect(container.querySelector('[data-lf-live-display="true"]')!.getAttribute("data-lf-live-badge")).toBe("connecting");
    rerender(<DLiveDisplay {...props({ observation: observation([]) })} />);
    expect(container.querySelector("[data-lf-live-placeholder]")!.textContent).toContain(
      "正在等待这一步（端到端测试）的实时画面"
    );
    expect(container.querySelector("[data-lf-live-placeholder]")!.textContent).not.toContain("AI 正在准备下一步");
    // Only when no call is running yet is the next-step placeholder the truthful one.
    const idleTask = task({ calls: [] });
    rerender(
      <DLiveDisplay
        {...props({
          task: idleTask,
          view: aiTaskView(idleTask, { nowMs: AT + 1_000 }),
          observation: observation([])
        })}
      />
    );
    expect(container.querySelector("[data-lf-live-placeholder]")!.textContent).toContain("AI 正在准备下一步");
  });

  it("marks an earlier call's frame as the previous step and names a running step with no live view", () => {
    const filesTask = task({
      calls: [
        call({
          trace: "tr-f",
          planStep: 1,
          tool: "files.write",
          title: "写入布局修复",
          window: null,
          rawState: "running",
          sessionId: null
        })
      ]
    });
    const filesView = aiTaskView(filesTask, { nowMs: AT + 1_000 });
    const oldFrame = observation([
      frame({
        sessionId: "run-old",
        kind: "run",
        tool: "runs.exec",
        call: "tr-old",
        frame: { format: "run", tail: "old output" }
      })
    ]);
    const { container, rerender } = render(
      <DLiveDisplay {...props({ task: filesTask, view: filesView, observation: oldFrame })} />
    );
    const card = container.querySelector('[data-lf-live-display="true"]')!;
    expect(card.getAttribute("data-lf-live-badge")).toBe("stale");
    expect(card.getAttribute("data-lf-live-kind")).toBe("run");
    expect(container.querySelector("[data-lf-live-badge-label]")!.textContent).toContain("上一步");
    expect(container.querySelector('[data-lf-live-output="run"]')!.textContent).toContain("old output");
    expect(container.querySelector('[data-lf-live-output="run"]')!.getAttribute("aria-label")).toBe("上一步的命令输出");
    const note = container.querySelector("[data-lf-live-stale-note]")!;
    expect(note.textContent).toContain("这一步（写入布局修复）没有实时画面");
    expect(note.textContent).toContain("上一步的画面");
    expect(note.textContent).toContain("结果会出现在下面的活动记录里");

    // Without any frame, the placeholder names the running step instead of saying it is preparing
    // the next one while a call is already running.
    rerender(
      <DLiveDisplay {...props({ task: filesTask, view: filesView, observation: observation([]) })} />
    );
    expect(container.querySelector("[data-lf-live-stale-note]")).toBeNull();
    const placeholder = container.querySelector("[data-lf-live-placeholder]")!.textContent!;
    expect(placeholder).toContain("这一步（写入布局修复）没有实时画面");
    expect(placeholder).toContain("结果会出现在下面的活动记录里");
    expect(placeholder).not.toContain("AI 正在准备下一步");
  });

  it("waits for the current step's frame instead of calling an older same-kind frame live", () => {
    const browserTask = task({
      calls: [
        call({
          trace: "tr-new",
          planStep: 1,
          tool: "browser.open",
          title: "打开新页面",
          window: "browser",
          rawState: "running",
          sessionId: "browser-new"
        })
      ]
    });
    const browserView = aiTaskView(browserTask, { nowMs: AT + 1_000 });
    const oldBrowser = observation([
      frame({
        sessionId: "browser-old",
        kind: "browser",
        tool: "browser.open",
        call: "tr-old",
        frame: { format: "image", mime: "image/png", data: "b2xk", bytes: 3, width: 742, height: 488 }
      })
    ]);
    const { container } = render(
      <DLiveDisplay {...props({ task: browserTask, view: browserView, observation: oldBrowser })} />
    );
    const card = container.querySelector('[data-lf-live-display="true"]')!;
    expect(card.getAttribute("data-lf-live-badge")).toBe("stale");
    expect(card.getAttribute("data-lf-live-kind")).toBe("browser");
    expect(container.querySelector("[data-lf-live-image]")!.getAttribute("alt")).toBe("上一步的画面");
    expect(container.querySelector("[data-lf-live-stale-note]")!.textContent).toContain(
      "正在等待这一步（打开新页面）的画面"
    );
  });

  it("shows paused with the last frame kept, and disconnected wins over paused like the topbar", () => {
    const p = props();
    const { container, rerender } = render(<DLiveDisplay {...p} paused />);
    expect(container.querySelector('[data-lf-live-display="true"]')!.getAttribute("data-lf-live-badge")).toBe("paused");
    expect(container.querySelector("[data-lf-live-action]")!.textContent).toBe("AI 已暂停");
    expect(container.querySelector('[data-lf-live-output="run"]')!.textContent).toContain("line 3");
    rerender(<DLiveDisplay {...p} paused disconnected />);
    expect(container.querySelector('[data-lf-live-display="true"]')!.getAttribute("data-lf-live-badge")).toBe("disconnected");
    expect(container.querySelector("[data-lf-live-action]")!.textContent).toBe("AI 已断开");
    expect(container.querySelector('[data-lf-live-output="run"]')!.textContent).toContain("line 3");
    rerender(<DLiveDisplay {...p} feedLive={false} />);
    expect(container.querySelector('[data-lf-live-display="true"]')!.getAttribute("data-lf-live-badge")).toBe("reconnecting");
    expect(container.querySelector("[data-lf-live-action]")!.textContent).toBe("连接中断，正在重连");
  });

  it("shows a remote task read-only and points Stop AI at that computer, never at this page", () => {
    const { container } = render(<DLiveDisplay {...props({ remote: true })} />);
    const card = container.querySelector('[data-lf-live-display="true"]')!;
    expect(card.getAttribute("data-lf-live-badge")).toBe("live");
    expect(card.textContent).toContain("任务所在电脑上右键点击屏幕右下角任务栏的 Summrise 图标");
    expect(card.textContent).not.toContain("停止 AI：");
    fireEvent.click(container.querySelector("[data-lf-live-expand]")!);
    const dialog = screen.getByRole("dialog", { name: /操作显示/ });
    expect(dialog.textContent).toContain("不能暂停或结束远程任务");
    expect(dialog.textContent).toContain("任务所在电脑上右键点击屏幕右下角任务栏的 Summrise 图标");
    expect(within(dialog).getByRole("button", { name: "关闭" })).toBeTruthy();
  });

  it("says the last step failed instead of inventing a running action", () => {
    const failingTask = task({
      calls: [call({ trace: "tr-f", planStep: 0, tool: "runs.exec", title: "端到端测试", rawState: "failed", reason: "exit_1", outcome: "failed" })]
    });
    const p = props({ task: failingTask, view: aiTaskView(failingTask, { nowMs: AT + 1_000 }) });
    const { container } = render(<DLiveDisplay {...p} />);
    expect(container.querySelector("[data-lf-live-action]")!.textContent).toBe("最近一步失败，AI 正在继续处理");
    expect(container.querySelector("[data-lf-live-step]")).toBeNull();
  });

  it("keeps the final frame in a terminal ended card and says the final frame is unavailable otherwise", () => {
    const endedTask = task({
      state: "completed",
      endedAtMs: AT + 500,
      calls: [call({ trace: "tr-b", planStep: 1, tool: "runs.exec", title: "端到端测试" })]
    });
    const endedView = aiTaskView(endedTask, { nowMs: AT + 1_000 });
    const p = props({ task: endedTask, view: endedView });
    const { container, rerender } = render(<DLiveDisplay {...p} />);
    const card = container.querySelector('[data-lf-live-display="true"]')!;
    expect(card.getAttribute("data-lf-live-badge")).toBe("ended");
    expect(card.getAttribute("data-lf-live-ended")).toBe("true");
    expect(container.querySelector("[data-lf-live-action]")!.textContent).toBe("任务已结束");
    expect(container.querySelector("[data-lf-live-output=\"run\"]")!.textContent).toContain("line 3");
    expect(container.querySelector("[data-lf-live-step]")).toBeNull();
    expect(card.textContent).toContain("只读记录；任务已结束。");
    expect(card.textContent).not.toContain("停止 AI");
    expect(card.textContent).not.toContain("实时");

    rerender(<DLiveDisplay {...props({ task: endedTask, view: endedView, observation: emptyObserveState() })} />);
    expect(container.querySelector("[data-lf-live-placeholder]")!.textContent).toContain("没有可显示的末帧");
    expect(container.querySelector(".dh-live-pulse")).toBeNull();
  });
});

describe("DLiveDisplay expanded view", () => {
  function multiProps(): DLiveDisplayProps {
    const p = props();
    return {
      ...p,
      observation: observation([
        frame({ sessionId: "browser-1", kind: "browser", tool: "browser.open", atMs: AT - 3_000, frame: { format: "image", mime: "image/png", data: "aGVsbG8=" } }),
        frame({ sessionId: "term-1", kind: "terminal", tool: "terminal.write", atMs: AT - 2_000, frame: { format: "text", text: "npm run build" } }),
        frame({ sessionId: "run-1", kind: "run", tool: "runs.exec", call: "tr-b", frame: { format: "run", tail: "running tests" } })
      ])
    };
  }

  it("opens a dialog with 画面/终端/命令 tabs, switches to the real frames, and Esc closes returning focus", () => {
    const { container } = render(<DLiveDisplay {...multiProps()} />);
    const expand = container.querySelector("[data-lf-live-expand]") as HTMLButtonElement;
    expand.focus();
    fireEvent.click(expand);
    const dialog = screen.getByRole("dialog", { name: /操作显示/ });
    expect(dialog.getAttribute("data-lf-live-panel")).toBe("true");
    expect(within(dialog).getByText("修复 checkout 布局")).toBeTruthy();
    expect(within(dialog).getByText("AI 正在：端到端测试")).toBeTruthy();
    const tabs = dialog.querySelectorAll<HTMLButtonElement>("[data-lf-live-tab]");
    expect(Array.from(tabs, (tab) => tab.textContent)).toEqual(["画面", "终端", "命令"]);
    expect(dialog.querySelector('[role="tab"][aria-selected="true"]')!.getAttribute("data-lf-live-tab")).toBe("run");
    expect(dialog.querySelector('[data-lf-live-panel-stage] [data-lf-live-output="run"]')!.textContent).toContain("running tests");

    fireEvent.click(dialog.querySelector('[data-lf-live-tab="browser"]')!);
    expect(dialog.querySelector('[data-lf-live-panel-stage] [data-lf-live-image]')!.getAttribute("src")).toBe("data:image/png;base64,aGVsbG8=");
    expect(dialog.querySelector("[data-lf-live-panel-badge]")!.getAttribute("data-lf-live-panel-badge")).toBe("stale");
    expect(dialog.querySelector("[data-lf-live-panel-stale-note]")!.textContent).toContain("上一步的画面");
    fireEvent.click(dialog.querySelector('[data-lf-live-tab="terminal"]')!);
    expect(dialog.querySelector('[data-lf-live-panel-stage] [data-lf-live-output="terminal"]')!.textContent).toContain("npm run build");
    expect(dialog.querySelector("[data-lf-live-panel-badge]")!.getAttribute("data-lf-live-panel-badge")).toBe("stale");
    fireEvent.click(dialog.querySelector('[data-lf-live-tab="run"]')!);
    expect(dialog.querySelector("[data-lf-live-panel-badge]")!.getAttribute("data-lf-live-panel-badge")).toBe("live");
    expect(dialog.querySelector("[data-lf-live-panel-stale-note]")).toBeNull();
    expect(dialog.textContent).toContain("只读查看，不会打断 AI");
    expect(dialog.textContent).toContain("Esc");

    fireEvent.keyDown(window, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(expand);
  });

  it("hides the tab row when only one kind has a frame", () => {
    const { container } = render(<DLiveDisplay {...props()} />);
    fireEvent.click(container.querySelector("[data-lf-live-expand]")!);
    const dialog = screen.getByRole("dialog", { name: /操作显示/ });
    expect(dialog.querySelectorAll("[data-lf-live-tab]")).toHaveLength(0);
    fireEvent.click(within(dialog).getByRole("button", { name: "关闭" }));
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("closes on a backdrop click and exposes no human-control buttons", () => {
    const { container } = render(<DLiveDisplay {...multiProps()} />);
    fireEvent.click(container.querySelector("[data-lf-live-expand]")!);
    const overlay = container.querySelector('[data-lf-live-overlay="true"]')!;
    const labels = Array.from(overlay.querySelectorAll("button"), (button) => button.textContent ?? "");
    // Only the tabs and the close button: no pause, approve, takeover or end control.
    expect(labels).toEqual(["关闭", "画面", "终端", "命令"]);
    fireEvent.click(overlay);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("traps Tab inside the expanded dialog and supports arrow, Home and End tab keys", () => {
    const { container } = render(<DLiveDisplay {...multiProps()} />);
    const expand = container.querySelector("[data-lf-live-expand]") as HTMLButtonElement;
    expand.focus();
    fireEvent.click(expand);
    const dialog = screen.getByRole("dialog", { name: /操作显示/ });
    const close = within(dialog).getByRole("button", { name: "关闭" });
    const tabs = Array.from(dialog.querySelectorAll<HTMLButtonElement>("[data-lf-live-tab]"));
    const panel = dialog.querySelector('[role="tabpanel"]')!;
    expect(document.activeElement).toBe(close);
    expect(tabs.map((tab) => tab.tabIndex)).toEqual([-1, -1, 0]);
    expect(tabs[2]!.getAttribute("aria-controls")).toBe(panel.id);
    expect(tabs[2]!.id).toBe(panel.getAttribute("aria-labelledby"));

    // Focus wraps at both ends instead of escaping into the page behind the modal.
    fireEvent.keyDown(close, { key: "Tab", shiftKey: true });
    expect(document.activeElement).toBe(tabs[2]);
    fireEvent.keyDown(tabs[2]!, { key: "Tab" });
    expect(document.activeElement).toBe(close);

    // Arrow keys move both selection and focus; Home/End jump to the ends.
    tabs[2]!.focus();
    fireEvent.keyDown(tabs[2]!, { key: "ArrowLeft" });
    expect(document.activeElement).toBe(tabs[1]);
    expect(tabs[1]!.getAttribute("aria-selected")).toBe("true");
    expect(tabs[1]!.tabIndex).toBe(0);
    expect(tabs[2]!.tabIndex).toBe(-1);
    fireEvent.keyDown(tabs[1]!, { key: "Home" });
    expect(document.activeElement).toBe(tabs[0]);
    expect(tabs[0]!.getAttribute("aria-selected")).toBe("true");
    fireEvent.keyDown(tabs[0]!, { key: "End" });
    expect(document.activeElement).toBe(tabs[2]);
    expect(tabs[2]!.getAttribute("aria-selected")).toBe("true");

    fireEvent.keyDown(window, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(expand);
  });

  it("renders English copy for the en locale", () => {
    resetLocaleForTest("en");
    const { container } = render(<DLiveDisplay {...props()} />);
    expect(container.querySelector("[data-lf-live-action]")!.textContent).toBe("AI is doing: 端到端测试");
    expect(container.querySelector('[data-lf-live-display="true"]')!.getAttribute("data-lf-live-badge")).toBe("live");
    expect(container.textContent).toContain("Live view");
    expect(container.textContent).toContain("Read-only; it never interrupts the AI.");
    expect(container.textContent).toContain(
      "Stop AI: right-click the Summrise icon in the taskbar at the lower right of the screen and choose Stop AI Work"
    );
  });
});
