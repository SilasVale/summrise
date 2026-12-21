/**
 * The inline-page shell's tab contract: one tablist, roving tabindex, arrow/Home/End movement,
 * aria-controls/aria-labelledby pairing with the single tabpanel, and the rendered header actions.
 * The real-browser gate covers the same tabs inside each page; this is the fast jsdom contract.
 */
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { DPageShell, type DPageTabRow } from "./DNavPages";

afterEach(cleanup);

function Shell(props: { onSelect?: (key: string) => void }) {
  const tabs: DPageTabRow = {
    label: "页面",
    active: "tools",
    items: [
      { key: "tools", label: "工具", count: 12 },
      { key: "machine", label: "机器" },
      { key: "extra", label: "额外" }
    ],
    onSelect: props.onSelect ?? (() => {})
  };
  return (
    <DPageShell
      page="machine"
      eyebrow="本机 · DEV"
      title="本机"
      description="说明"
      onBack={() => {}}
      actions={<button type="button">刷新</button>}
      tabs={tabs}
    >
      <p>正文</p>
    </DPageShell>
  );
}

describe("DPageShell tabs", () => {
  it("pairs each tab with the panel and keeps one tab in the tab order", () => {
    render(<Shell onSelect={() => {}} />);
    const tablist = screen.getByRole("tablist", { name: "页面" });
    expect(tablist).toBeTruthy();
    const tabs = screen.getAllByRole("tab");
    expect(tabs.map((tab) => tab.textContent)).toEqual(["工具12", "机器", "额外"]);
    expect(tabs[0]!.getAttribute("aria-selected")).toBe("true");
    expect(tabs[0]!.getAttribute("tabindex")).toBe("0");
    expect(tabs[1]!.getAttribute("tabindex")).toBe("-1");
    const panel = screen.getByRole("tabpanel");
    expect(panel.getAttribute("id")).toBe("d-page-panel-machine");
    expect(tabs[0]!.getAttribute("aria-controls")).toBe(panel.getAttribute("id"));
    expect(panel.getAttribute("aria-labelledby")).toBe(tabs[0]!.getAttribute("id"));
    expect(panel.textContent).toBe("正文");
    expect(screen.getByRole("button", { name: "刷新" })).toBeTruthy();
  });

  it("moves selection and focus with ArrowRight / ArrowLeft / Home / End", () => {
    const selected: string[] = [];
    render(<Shell onSelect={(key) => selected.push(key)} />);
    const tabs = screen.getAllByRole("tab");
    tabs[0]!.focus();
    fireEvent.keyDown(tabs[0]!, { key: "ArrowRight" });
    expect(selected).toEqual(["machine"]);
    expect(document.activeElement).toBe(tabs[1]);
    fireEvent.keyDown(tabs[1]!, { key: "End" });
    expect(selected).toEqual(["machine", "extra"]);
    expect(document.activeElement).toBe(tabs[2]);
    fireEvent.keyDown(tabs[2]!, { key: "ArrowRight" });
    expect(selected).toEqual(["machine", "extra", "tools"]);
    expect(document.activeElement).toBe(tabs[0]);
    fireEvent.keyDown(tabs[0]!, { key: "ArrowLeft" });
    expect(selected).toEqual(["machine", "extra", "tools", "extra"]);
    expect(document.activeElement).toBe(tabs[2]);
    fireEvent.keyDown(tabs[2]!, { key: "Home" });
    expect(selected).toEqual(["machine", "extra", "tools", "extra", "tools"]);
    expect(document.activeElement).toBe(tabs[0]);
    fireEvent.keyDown(tabs[0]!, { key: "Enter" });
    expect(selected).toEqual(["machine", "extra", "tools", "extra", "tools"]);
  });

  it("renders header actions and callback wiring without duplicate back controls", () => {
    const onBack = vi.fn();
    const onPending = vi.fn();
    render(
      <DPageShell
        page="access"
        eyebrow="本机 · 页面设置"
        title="接入与策略"
        description="说明"
        pendingCount={2}
        onPending={onPending}
        onBack={onBack}
        actions={<button type="button">刷新</button>}
      >
        <p>正文</p>
      </DPageShell>
    );
    expect(screen.getAllByRole("button", { name: /返回 AI 工作台/ })).toHaveLength(1);
    expect(screen.getByRole("button", { name: /等待确认 2/ })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: /等待确认 2/ }));
    expect(onPending).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole("button", { name: /返回 AI 工作台/ }));
    expect(onBack).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("tablist")).toBeNull();
    expect(screen.queryByRole("tabpanel")).toBeNull();
  });
});
