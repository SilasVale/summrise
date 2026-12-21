import { fireEvent, render, screen, within } from "@testing-library/react";
import { useRef, useState, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  DLocalToolsDrawer,
  type DLocalTool,
  type DLocalToolsDrawerProps
} from "./DLocalToolsDrawer";
import { resetLocaleForTest } from "./locale";

const NORMAL_NOTE_ZH = "任务继续运行，这里的操作不会加入任务舞台";
const HANDED_OVER_NOTE_ZH = "任务的 Terminal 窗口已接手为本机终端；这里提供 Files、Runs 和 Screen。";
const FOOT_NOTE_ZH =
  "提示：文件、终端与运行都是本机工具；任务里的观测内容只属于该任务，不会写进这里的历史。";
const FOOT_KEYS_ZH = "Esc 关闭 · 切换标签不会中断任务 · 交接后终端不可用";

function makeDrawer(props: Partial<DLocalToolsDrawerProps> = {}) {
  const { children = <p>本机工具内容</p>, ...rest } = props;
  return (
    <DLocalToolsDrawer
      handedOver={false}
      activeTab="files"
      onSelectTab={vi.fn()}
      onClose={vi.fn()}
      {...rest}
    >
      {children}
    </DLocalToolsDrawer>
  );
}

function ControlledDrawer({
  handedOver = false,
  initialTab,
  onSelectTab,
  onClose,
  runsCount,
  children
}: {
  handedOver?: boolean;
  initialTab: DLocalTool;
  onSelectTab?: (tab: DLocalTool) => void;
  onClose?: () => void;
  runsCount?: number | null;
  children?: ReactNode;
}) {
  const [tab, setTab] = useState<DLocalTool>(initialTab);
  return (
    <DLocalToolsDrawer
      handedOver={handedOver}
      activeTab={tab}
      onSelectTab={(next) => {
        onSelectTab?.(next);
        setTab(next);
      }}
      onClose={onClose ?? (() => undefined)}
      runsCount={runsCount}
    >
      {children ?? <p>{`Body: ${tab}`}</p>}
    </DLocalToolsDrawer>
  );
}

/** Opens the drawer from a focused trigger so focus capture/restore can be observed. */
function FocusHarness({ namedReturn = false }: { namedReturn?: boolean }) {
  const [open, setOpen] = useState(false);
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const namedRef = useRef<HTMLButtonElement | null>(null);
  return (
    <div>
      <button ref={triggerRef} type="button" onClick={() => setOpen(true)}>
        打开本机工具
      </button>
      {namedReturn && (
        <button ref={namedRef} type="button">
          指定返回位置
        </button>
      )}
      {open && (
        <DLocalToolsDrawer
          handedOver={false}
          activeTab="files"
          onSelectTab={() => undefined}
          onClose={() => setOpen(false)}
          returnFocusTo={namedReturn ? namedRef.current : undefined}
        >
          <p>body</p>
        </DLocalToolsDrawer>
      )}
    </div>
  );
}

function runKey(target: Element | Document, key: string, shiftKey = false): KeyboardEvent {
  const event = new KeyboardEvent("keydown", { key, shiftKey, bubbles: true, cancelable: true });
  fireEvent(target, event);
  return event;
}

beforeEach(() => {
  resetLocaleForTest("zh");
});

afterEach(() => {
  resetLocaleForTest("zh");
});

describe("DLocalToolsDrawer chrome and structure", () => {
  it("renders the header hierarchy, tabs, note, body and footer", () => {
    render(makeDrawer({ activeTab: "files", runsCount: 3 }));

    const backdrop = document.querySelector('[data-lf-local-tools="true"]');
    expect(backdrop).not.toBeNull();
    const dialog = screen.getByRole("dialog");
    expect(backdrop?.contains(dialog)).toBe(true);
    expect(dialog).toHaveAttribute("aria-modal", "true");

    const titleId = dialog.getAttribute("aria-labelledby");
    expect(titleId).toBeTruthy();
    expect(document.getElementById(titleId!)).toHaveTextContent("本机工具");
    const noteId = dialog.getAttribute("aria-describedby");
    expect(noteId).toBeTruthy();
    expect(document.getElementById(noteId!)).toHaveTextContent(NORMAL_NOTE_ZH);

    expect(within(dialog).getByText("当前机器 · 手动操作")).toBeInTheDocument();
    expect(within(dialog).getByRole("heading", { level: 2, name: "本机工具" })).toBeInTheDocument();

    const tablist = within(dialog).getByRole("tablist", { name: "本机工具" });
    const tabs = within(tablist).getAllByRole("tab");
    expect(tabs.map((tab) => tab.getAttribute("data-lf-local-tools-tab"))).toEqual([
      "terminal",
      "files",
      "runs",
      "screen"
    ]);
    expect(tabs.map((tab) => tab.textContent)).toEqual(["Terminal", "Files", "Runs 3", "Screen"]);

    const filesTab = within(dialog).getByRole("tab", { name: "Files" });
    const runsTab = within(dialog).getByRole("tab", { name: "Runs 3" });
    expect(filesTab).toHaveAttribute("aria-selected", "true");
    expect(filesTab).toHaveAttribute("tabindex", "0");
    expect(runsTab).toHaveAttribute("aria-selected", "false");
    expect(runsTab).toHaveAttribute("tabindex", "-1");
    expect(runsTab.querySelector('[data-lf-local-tools-runs-count="true"]')).toHaveTextContent("3");

    const panel = within(dialog).getByRole("tabpanel");
    expect(panel).toHaveAttribute("data-lf-local-tools-body", "files");
    expect(panel).toHaveAttribute("id", filesTab.getAttribute("aria-controls"));
    expect(panel).toHaveAttribute("aria-labelledby", filesTab.id);
    expect(panel).toHaveTextContent("本机工具内容");

    const note = dialog.querySelector('[data-lf-local-tools-note="true"]');
    expect(note).not.toBeNull();
    expect(note).toHaveTextContent(NORMAL_NOTE_ZH);

    const close = within(dialog).getByRole("button", { name: "关闭本机工具" });
    expect(close).toHaveAttribute("data-lf-local-tools-close", "true");

    const foot = dialog.querySelector('[data-lf-local-tools-foot="true"]');
    expect(foot).not.toBeNull();
    expect(foot).toHaveTextContent(FOOT_NOTE_ZH);
    expect(foot).toHaveTextContent(FOOT_KEYS_ZH);
    expect(within(foot as HTMLElement).getByText("Esc")).toBeInTheDocument();
  });

  it("keeps the background click-through surface as the only close-on-backdrop target", () => {
    const onClose = vi.fn();
    render(makeDrawer({ activeTab: "files", onClose, children: <button type="button">Body action</button> }));
    const dialog = screen.getByRole("dialog");
    const backdrop = document.querySelector('[data-lf-local-tools="true"]') as HTMLElement;

    fireEvent.click(dialog);
    fireEvent.click(within(dialog).getByText("本机工具"));
    fireEvent.click(within(dialog).getByRole("button", { name: "Body action" }));
    expect(onClose).not.toHaveBeenCalled();

    fireEvent.click(backdrop);
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});

describe("DLocalToolsDrawer tabs", () => {
  it("calls onSelectTab on click and follows the controlled active tab", () => {
    const onSelectTab = vi.fn();
    render(<ControlledDrawer initialTab="files" onSelectTab={onSelectTab} />);
    const dialog = screen.getByRole("dialog");

    fireEvent.click(within(dialog).getByRole("tab", { name: "Runs" }));
    expect(onSelectTab).toHaveBeenLastCalledWith("runs");
    expect(within(dialog).getByRole("tab", { name: "Runs" })).toHaveAttribute("aria-selected", "true");
    expect(within(dialog).getByRole("tab", { name: "Files" })).toHaveAttribute("aria-selected", "false");
    expect(within(dialog).getByRole("tabpanel")).toHaveAttribute("data-lf-local-tools-body", "runs");
    expect(within(dialog).getByRole("tabpanel")).toHaveTextContent("Body: runs");

    fireEvent.click(within(dialog).getByRole("tab", { name: "Files" }));
    expect(onSelectTab).toHaveBeenLastCalledWith("files");

    fireEvent.click(within(dialog).getByRole("tab", { name: "Terminal" }));
    expect(onSelectTab).toHaveBeenLastCalledWith("terminal");
    expect(within(dialog).getByRole("tab", { name: "Terminal" })).toHaveAttribute("aria-selected", "true");
    expect(within(dialog).getByRole("tabpanel")).toHaveAttribute("data-lf-local-tools-body", "terminal");
    expect(within(dialog).getByRole("tabpanel")).toHaveTextContent("Body: terminal");
  });

  it("moves between tabs with ArrowLeft/ArrowRight/Home/End", () => {
    const onSelectTab = vi.fn();
    render(<ControlledDrawer initialTab="files" onSelectTab={onSelectTab} />);
    const dialog = screen.getByRole("dialog");
    const tab = (name: string) => within(dialog).getByRole("tab", { name });

    tab("Files").focus();
    fireEvent.keyDown(tab("Files"), { key: "ArrowRight" });
    expect(onSelectTab).toHaveBeenLastCalledWith("runs");
    expect(tab("Runs")).toHaveFocus();

    fireEvent.keyDown(tab("Runs"), { key: "ArrowRight" });
    expect(onSelectTab).toHaveBeenLastCalledWith("screen");
    expect(tab("Screen")).toHaveFocus();

    fireEvent.keyDown(tab("Screen"), { key: "Home" });
    expect(onSelectTab).toHaveBeenLastCalledWith("terminal");
    expect(tab("Terminal")).toHaveFocus();

    fireEvent.keyDown(tab("Terminal"), { key: "ArrowLeft" });
    expect(onSelectTab).toHaveBeenLastCalledWith("screen");
    expect(tab("Screen")).toHaveFocus();

    fireEvent.keyDown(tab("Screen"), { key: "End" });
    expect(tab("Screen")).toHaveFocus();
  });

  it("shows the handed-over note and hides Terminal", () => {
    const onSelectTab = vi.fn();
    render(<ControlledDrawer handedOver initialTab="terminal" onSelectTab={onSelectTab} runsCount={2} />);
    const dialog = screen.getByRole("dialog");

    const tabs = within(dialog).getAllByRole("tab");
    expect(tabs.map((item) => item.getAttribute("data-lf-local-tools-tab"))).toEqual(["files", "runs", "screen"]);
    expect(within(dialog).queryByRole("tab", { name: "Terminal" })).toBeNull();
    expect(onSelectTab).toHaveBeenCalledTimes(1);
    expect(onSelectTab).toHaveBeenCalledWith("files");

    expect(within(dialog).getByRole("tab", { name: "Files" })).toHaveAttribute("aria-selected", "true");
    expect(within(dialog).getByRole("tab", { name: "Runs 2" })).toBeInTheDocument();
    expect(within(dialog).getByRole("tabpanel")).toHaveAttribute("data-lf-local-tools-body", "files");
    expect(within(dialog).getByRole("tabpanel")).toHaveTextContent("Body: files");
    expect(within(dialog).getByText(HANDED_OVER_NOTE_ZH)).toBeInTheDocument();
    // The hidden Terminal tab cannot hold initial focus: Files is the first selected tab.
    expect(within(dialog).getByRole("tab", { name: "Files" })).toHaveFocus();
  });

  it("asks for Files once when handed over, even if the caller keeps Terminal active", () => {
    const onSelectTab = vi.fn();
    const { rerender } = render(makeDrawer({ handedOver: true, activeTab: "terminal", onSelectTab }));
    const dialog = screen.getByRole("dialog");

    expect(onSelectTab).toHaveBeenCalledTimes(1);
    expect(onSelectTab).toHaveBeenCalledWith("files");
    expect(within(dialog).getByRole("tab", { name: "Files" })).toHaveAttribute("aria-selected", "true");
    expect(within(dialog).getByRole("tabpanel")).toHaveAttribute("data-lf-local-tools-body", "files");
    expect(within(dialog).getByRole("tab", { name: "Files" })).toHaveFocus();

    // A parent that has not caught up yet must not trigger repeated redirects or a render loop.
    rerender(makeDrawer({ handedOver: true, activeTab: "terminal", onSelectTab }));
    expect(onSelectTab).toHaveBeenCalledTimes(1);
    expect(within(screen.getByRole("dialog")).queryByRole("tab", { name: "Terminal" })).toBeNull();
  });

  it("keeps Terminal available and selected when the task is not handed over", () => {
    const onSelectTab = vi.fn();
    render(makeDrawer({ activeTab: "terminal", onSelectTab }));
    const dialog = screen.getByRole("dialog");

    expect(within(dialog).getAllByRole("tab").map((tab) => tab.getAttribute("data-lf-local-tools-tab"))).toEqual([
      "terminal",
      "files",
      "runs",
      "screen"
    ]);
    expect(within(dialog).getByRole("tab", { name: "Terminal" })).toHaveAttribute("aria-selected", "true");
    expect(within(dialog).getByRole("tabpanel")).toHaveAttribute("data-lf-local-tools-body", "terminal");
    expect(within(dialog).getByText(NORMAL_NOTE_ZH)).toBeInTheDocument();
    expect(onSelectTab).not.toHaveBeenCalled();
  });

  it("renders the Runs count only when the caller supplies a number", () => {
    const { rerender } = render(makeDrawer({ activeTab: "files", runsCount: 3 }));
    const runsTab = () => within(screen.getByRole("dialog")).getByRole("tab", { name: /^Runs/ });

    expect(runsTab()).toHaveTextContent(/^Runs\s*3$/);
    expect(runsTab().querySelector('[data-lf-local-tools-runs-count="true"]')).toHaveTextContent("3");

    rerender(makeDrawer({ activeTab: "files", runsCount: 0 }));
    expect(runsTab()).toHaveTextContent(/^Runs\s*0$/);

    rerender(makeDrawer({ activeTab: "files", runsCount: null }));
    expect(runsTab()).toHaveTextContent(/^Runs$/);
    expect(runsTab().querySelector('[data-lf-local-tools-runs-count="true"]')).toBeNull();

    rerender(makeDrawer({ activeTab: "files" }));
    expect(runsTab()).toHaveTextContent(/^Runs$/);
  });
});

describe("DLocalToolsDrawer dismissal and focus", () => {
  it("closes on the close button, Escape and the backdrop", () => {
    const onClose = vi.fn();
    render(makeDrawer({ activeTab: "files", onClose }));
    const dialog = screen.getByRole("dialog");
    const backdrop = document.querySelector('[data-lf-local-tools="true"]') as HTMLElement;

    fireEvent.click(within(dialog).getByRole("button", { name: "关闭本机工具" }));
    expect(onClose).toHaveBeenCalledTimes(1);

    runKey(within(dialog).getByRole("tab", { name: "Files" }), "Escape");
    expect(onClose).toHaveBeenCalledTimes(2);

    runKey(document, "Escape");
    expect(onClose).toHaveBeenCalledTimes(3);

    runKey(document, "Enter");
    expect(onClose).toHaveBeenCalledTimes(3);

    fireEvent.click(backdrop);
    expect(onClose).toHaveBeenCalledTimes(4);
  });

  it("moves focus to the active tab and wraps Tab / Shift+Tab at the dialog edges", () => {
    render(makeDrawer({ activeTab: "files", children: <button type="button">Body action</button> }));
    const dialog = screen.getByRole("dialog");
    const files = within(dialog).getByRole("tab", { name: "Files" });
    const close = within(dialog).getByRole("button", { name: "关闭本机工具" });
    const action = within(dialog).getByRole("button", { name: "Body action" });

    expect(files).toHaveFocus();

    action.focus();
    const forwardWrap = runKey(action, "Tab");
    expect(forwardWrap.defaultPrevented).toBe(true);
    expect(close).toHaveFocus();

    const backwardWrap = runKey(close, "Tab", true);
    expect(backwardWrap.defaultPrevented).toBe(true);
    expect(action).toHaveFocus();

    // An interior step is left to the browser's own Tab traversal.
    files.focus();
    const interior = runKey(files, "Tab");
    expect(interior.defaultPrevented).toBe(false);
    expect(files).toHaveFocus();
  });

  it("traps focus without assuming the body has interactive children", () => {
    render(makeDrawer({ activeTab: "files", children: <p>纯文本内容</p> }));
    const dialog = screen.getByRole("dialog");
    const files = within(dialog).getByRole("tab", { name: "Files" });
    const close = within(dialog).getByRole("button", { name: "关闭本机工具" });

    // Only Close and the active tab are sequential targets; Files is the last one.
    expect(files).toHaveFocus();
    const forward = runKey(files, "Tab");
    expect(forward.defaultPrevented).toBe(true);
    expect(close).toHaveFocus();

    const backward = runKey(close, "Tab", true);
    expect(backward.defaultPrevented).toBe(true);
    expect(files).toHaveFocus();
  });

  it("pulls focus back into the dialog when Tab is pressed outside it", () => {
    const outside = document.createElement("button");
    outside.type = "button";
    outside.textContent = "Outside";
    document.body.append(outside);
    try {
      render(makeDrawer({ activeTab: "files" }));
      const dialog = screen.getByRole("dialog");
      const close = within(dialog).getByRole("button", { name: "关闭本机工具" });
      const files = within(dialog).getByRole("tab", { name: "Files" });

      outside.focus();
      const forward = runKey(outside, "Tab");
      expect(forward.defaultPrevented).toBe(true);
      expect(close).toHaveFocus();

      outside.focus();
      const backward = runKey(outside, "Tab", true);
      expect(backward.defaultPrevented).toBe(true);
      expect(files).toHaveFocus();
    } finally {
      outside.remove();
    }
  });

  it("restores focus to the previously focused opener after close and unmount", () => {
    render(<FocusHarness />);
    const trigger = screen.getByRole("button", { name: "打开本机工具" });
    trigger.focus();
    fireEvent.click(trigger);
    const dialog = screen.getByRole("dialog");
    expect(within(dialog).getByRole("tab", { name: "Files" })).toHaveFocus();

    fireEvent.click(within(dialog).getByRole("button", { name: "关闭本机工具" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(trigger).toHaveFocus();
  });

  it("restores focus to returnFocusTo when the caller names the target", () => {
    render(<FocusHarness namedReturn />);
    const trigger = screen.getByRole("button", { name: "打开本机工具" });
    const named = screen.getByRole("button", { name: "指定返回位置" });
    trigger.focus();
    fireEvent.click(trigger);
    const dialog = screen.getByRole("dialog");
    fireEvent.click(within(dialog).getByRole("button", { name: "关闭本机工具" }));
    expect(named).toHaveFocus();
    expect(trigger).not.toHaveFocus();
  });

  it("restores focus when the drawer unmounts without a close click", () => {
    const opener = document.createElement("button");
    opener.type = "button";
    opener.textContent = "Opener";
    document.body.append(opener);
    opener.focus();
    try {
      const { unmount } = render(makeDrawer({ activeTab: "files" }));
      expect(screen.getByRole("dialog")).toBeInTheDocument();
      unmount();
      expect(opener).toHaveFocus();
    } finally {
      opener.remove();
    }
  });

  it("falls back to the opener when returnFocusTo is no longer in the document", () => {
    const opener = document.createElement("button");
    opener.type = "button";
    opener.textContent = "Opener";
    document.body.append(opener);
    opener.focus();
    const stale = document.createElement("button");
    try {
      const { unmount } = render(makeDrawer({ activeTab: "files", returnFocusTo: stale }));
      expect(screen.getByRole("dialog")).toBeInTheDocument();
      unmount();
      expect(opener).toHaveFocus();
    } finally {
      opener.remove();
      stale.remove();
    }
  });
});

describe("DLocalToolsDrawer English copy", () => {
  it("renders complete English chrome without a Chinese leak", () => {
    resetLocaleForTest("en");
    const { unmount } = render(
      makeDrawer({ activeTab: "files", runsCount: 3, children: <p>Local tool body</p> })
    );
    const dialog = screen.getByRole("dialog");

    expect(within(dialog).getByText("This machine · manual actions")).toBeInTheDocument();
    expect(within(dialog).getByRole("heading", { level: 2, name: "Local tools" })).toBeInTheDocument();
    expect(within(dialog).getByRole("tablist", { name: "Local tools" })).toBeInTheDocument();
    expect(within(dialog).getAllByRole("tab").map((tab) => tab.textContent)).toEqual([
      "Terminal",
      "Files",
      "Runs 3",
      "Screen"
    ]);
    expect(
      within(dialog).getByText("The task keeps running; actions here never join the task stage.")
    ).toBeInTheDocument();
    expect(within(dialog).getByRole("button", { name: "Close local tools" })).toBeInTheDocument();
    expect(within(dialog).getByText(/^Note: Files, Terminal and Runs are local tools;/)).toBeInTheDocument();
    expect(within(dialog).getByText(/to close · switching tabs never interrupts the task/)).toBeInTheDocument();
    expect(dialog.textContent ?? "").not.toMatch(/[\u4e00-\u9fff]/);
    unmount();

    render(
      makeDrawer({
        handedOver: true,
        activeTab: "files",
        runsCount: null,
        children: <p>Local tool body</p>
      })
    );
    const handed = screen.getByRole("dialog");
    expect(
      within(handed).getByText(
        "The task's Terminal window is now the local terminal; Files, Runs and Screen are available here."
      )
    ).toBeInTheDocument();
    expect(within(handed).getAllByRole("tab").map((tab) => tab.textContent)).toEqual([
      "Files",
      "Runs",
      "Screen"
    ]);
    expect(handed.textContent ?? "").not.toMatch(/[\u4e00-\u9fff]/);
  });
});
