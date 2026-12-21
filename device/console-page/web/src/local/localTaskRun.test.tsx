import { cleanup, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { TaskRunWindow } from "./localTaskRun";
import { resetLocaleForTest } from "./locale";
import type { TaskRunEntry } from "./taskRuns";

function entry(n: number, over: Partial<TaskRunEntry> = {}): TaskRunEntry {
  return {
    key: `run:run-${n}`,
    runId: `run-${n}`,
    ordinal: n,
    call: null,
    callTrace: `tr-${n}`,
    session: null,
    observed: null,
    frame: null,
    commandHint: `echo ${n}`,
    startedAtMs: 1_000 + n,
    callState: "done",
    stateWord: "succeeded",
    ...over
  };
}

const scrolled: string[] = [];
const originalScrollIntoView = HTMLElement.prototype.scrollIntoView;

beforeEach(() => {
  resetLocaleForTest("zh");
  scrolled.length = 0;
  HTMLElement.prototype.scrollIntoView = function scrollIntoView(this: HTMLElement) {
    scrolled.push(this.getAttribute("data-lf-task-run-tab") ?? "");
  };
});

afterEach(() => {
  cleanup();
  if (originalScrollIntoView === undefined) {
    delete (HTMLElement.prototype as unknown as { scrollIntoView?: unknown }).scrollIntoView;
  } else {
    HTMLElement.prototype.scrollIntoView = originalScrollIntoView;
  }
});

function mount(entries: readonly TaskRunEntry[], selected: TaskRunEntry | null) {
  return render(
    <TaskRunWindow
      entries={entries}
      selected={selected}
      remote={false}
      loadRunRecord={null}
      onSelect={() => {}}
      onOpenRuns={() => {}}
    />
  );
}

describe("TaskRunWindow", () => {
  it("shows one compact numbered tab per run, keeps the selected tab in view and never repeats the run id in the strip", () => {
    const entries = Array.from({ length: 15 }, (_, index) => entry(index + 1));
    const { rerender, container } = mount(entries, entries[14]!);
    const tabs = [...container.querySelectorAll("[data-lf-task-run-tab]")];
    expect(tabs).toHaveLength(15);
    expect(tabs.map((tab) => tab.textContent)).toEqual(Array.from({ length: 15 }, (_, index) => `运行 #${index + 1}`));
    expect(tabs[14]!.getAttribute("aria-selected")).toBe("true");
    expect(tabs[14]!.getAttribute("data-lf-task-run-tab")).toBe("run-15");
    expect(scrolled).toContain("run-15");

    rerender(
      <TaskRunWindow
        entries={entries}
        selected={entries[0]!}
        remote={false}
        loadRunRecord={null}
        onSelect={() => {}}
        onOpenRuns={() => {}}
      />
    );
    expect(container.querySelector('[data-lf-task-run-tab="run-1"]')!.getAttribute("aria-selected")).toBe("true");
    expect(scrolled[scrolled.length - 1]).toBe("run-1");
    expect(container.textContent ?? "").not.toContain("run-15 —");
  });

  it("shows the running command and an honest pending-output note instead of waiting for a frame", () => {
    const running = entry(1, {
      key: "call:tr-run",
      runId: null,
      callTrace: "tr-run",
      commandHint: "powershell.exe",
      callState: "running",
      stateWord: ""
    });
    const { container } = mount([running], running);
    const text = container.textContent ?? "";
    expect(container.querySelector('[data-lf-task-run-command="true"]')?.textContent).toBe("powershell.exe");
    expect(container.querySelector('[data-lf-task-run-tabs="true"]')).toBeNull();
    expect(text).toContain("运行中");
    expect(text).toContain("命令仍在运行，输出会在运行结束后显示。");
    expect(text).not.toContain("等待第一帧");
    expect(text).toContain("Runs 只保留运行元数据；此处的输出尾部来自只读观察。");
    expect(text).not.toContain("Runs 记录只有元数据，不保留输出正文");
  });

  it("states the same running note in English", () => {
    resetLocaleForTest("en");
    const running = entry(1, {
      key: "call:tr-run",
      runId: null,
      callTrace: "tr-run",
      commandHint: "powershell.exe",
      callState: "running",
      stateWord: ""
    });
    const { container } = mount([running], running);
    const text = container.textContent ?? "";
    expect(text).toContain("Running");
    expect(text).toContain("The command is still running; its output appears when the run finishes.");
    expect(text).not.toContain("Waiting for first frame");
    expect(text).toContain("Runs keeps run metadata only; the tail here comes from read-only observation.");
  });
});
