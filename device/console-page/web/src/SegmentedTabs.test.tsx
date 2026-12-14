import { fireEvent, render, screen, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { SegmentedTabs } from "./SegmentedTabs";

const views = [{ value: "stream", label: "Timeline" }, { value: "table", label: "Table" }] as const;

describe("SegmentedTabs", () => {
  it("uses tablist/tab semantics with a roving tabindex for view switches", () => {
    const onChange = vi.fn();
    render(<SegmentedTabs label="Activity view" segments={views} value="stream" onChange={onChange} />);
    const list = screen.getByRole("tablist", { name: "Activity view" });
    const [timeline, table] = within(list).getAllByRole("tab");
    expect(timeline).toHaveAttribute("aria-selected", "true");
    expect(table).toHaveAttribute("aria-selected", "false");
    expect(timeline.tabIndex).toBe(0);
    expect(table.tabIndex).toBe(-1);
    expect(list.className).toBe("seg");
  });

  it("moves focus and activates with ArrowLeft/ArrowRight/Home/End, wrapping around", () => {
    const onChange = vi.fn();
    render(<SegmentedTabs label="Activity view" segments={views} value="stream" onChange={onChange} />);
    const [timeline, table] = screen.getAllByRole("tab");
    timeline.focus();
    fireEvent.keyDown(timeline, { key: "ArrowLeft" });
    expect(table).toHaveFocus();
    expect(onChange).toHaveBeenLastCalledWith("table");
    fireEvent.keyDown(table, { key: "ArrowRight" });
    expect(timeline).toHaveFocus();
    expect(onChange).toHaveBeenLastCalledWith("stream");
    fireEvent.keyDown(timeline, { key: "End" });
    expect(table).toHaveFocus();
    fireEvent.keyDown(table, { key: "Home" });
    expect(timeline).toHaveFocus();
  });

  it("skips disabled options when moving with the keyboard", () => {
    const onChange = vi.fn();
    render(<SegmentedTabs label="Machine status" variant="filter" value="All" onChange={onChange}
      segments={[{ value: "All", label: "All" }, { value: "Attention", label: "Needs attention", disabled: true }]} />);
    const [all] = screen.getAllByRole("button");
    all.focus();
    fireEvent.keyDown(all, { key: "ArrowRight" });
    expect(all).toHaveFocus();
    expect(onChange).not.toHaveBeenCalled();
  });

  it("keeps group/aria-pressed semantics for filters and preserves extra track classes", () => {
    render(<SegmentedTabs label="Machine status" variant="filter" className="fleet-status-filters"
      segments={[{ value: "All", label: "All" }, { value: "Online", label: "Online" }]} value="Online" onChange={vi.fn()} />);
    const group = screen.getByRole("group", { name: "Machine status" });
    expect(group.className).toBe("seg fleet-status-filters");
    expect(within(group).queryAllByRole("tab")).toHaveLength(0);
    expect(within(group).getByRole("button", { name: "Online" })).toHaveAttribute("aria-pressed", "true");
    expect(within(group).getByRole("button", { name: "All" })).toHaveAttribute("aria-pressed", "false");
    expect(within(group).getByRole("button", { name: "All" }).tabIndex).toBe(-1);
  });

  it("wires tabpanel ids from the hand-rolled tabs it replaces", () => {
    render(<SegmentedTabs label="Connect sections" value="endpoint" onChange={vi.fn()}
      segments={[{ value: "endpoint", label: "Endpoint", id: "t-section-endpoint", controls: "t-panel-endpoint" }]} />);
    const tab = screen.getByRole("tab", { name: "Endpoint" });
    expect(tab).toHaveAttribute("id", "t-section-endpoint");
    expect(tab).toHaveAttribute("aria-controls", "t-panel-endpoint");
  });

  it("keeps one Tab entry point when no segment matches the value", () => {
    render(<SegmentedTabs label="Filter by machine" variant="filter" value="not-a-chip" onChange={vi.fn()}
      segments={[{ value: "", label: "All machines" }, { value: "alpha", label: "Alpha" }]} />);
    const [all, alpha] = screen.getAllByRole("button");
    expect(all.tabIndex).toBe(0);
    expect(alpha.tabIndex).toBe(-1);
  });
});
