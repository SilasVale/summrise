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
    expect(card.textContent).toContain("停止 AI：桌面托盘 Stop AI Work");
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
    expect(container.querySelector("[data-lf-live-placeholder]")!.textContent).toContain("AI 正在准备下一步");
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

  it("says the last step failed instead of inventing a running action", () => {
    const failingTask = task({
      calls: [call({ trace: "tr-f", planStep: 0, tool: "runs.exec", title: "端到端测试", rawState: "failed", reason: "exit_1", outcome: "failed" })]
    });
    const p = props({ task: failingTask, view: aiTaskView(failingTask, { nowMs: AT + 1_000 }) });
    const { container } = render(<DLiveDisplay {...p} />);
    expect(container.querySelector("[data-lf-live-action]")!.textContent).toBe("最近一步失败，AI 正在继续处理");
    expect(container.querySelector("[data-lf-live-step]")).toBeNull();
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
    fireEvent.click(dialog.querySelector('[data-lf-live-tab="terminal"]')!);
    expect(dialog.querySelector('[data-lf-live-panel-stage] [data-lf-live-output="terminal"]')!.textContent).toContain("npm run build");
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

  it("renders English copy for the en locale", () => {
    resetLocaleForTest("en");
    const { container } = render(<DLiveDisplay {...props()} />);
    expect(container.querySelector("[data-lf-live-action]")!.textContent).toBe("AI is doing: 端到端测试");
    expect(container.querySelector('[data-lf-live-display="true"]')!.getAttribute("data-lf-live-badge")).toBe("live");
    expect(container.textContent).toContain("Live view");
    expect(container.textContent).toContain("Read-only; it never interrupts the AI.");
    expect(container.textContent).toContain("Stop AI: desktop tray Stop AI Work");
  });
});
