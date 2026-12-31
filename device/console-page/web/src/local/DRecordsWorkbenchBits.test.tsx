import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { RelatedRecordsChips } from "./DRecordsWorkbenchBits";
import { normalizeRelatedRecordChips } from "./dRecordsModel";

const trZh = (zh: string) => zh;
const trEn = (_zh: string, en: string) => en;

describe("RelatedRecordsChips", () => {
  const chips = normalizeRelatedRecordChips([
    { id: "rec-1", title: "发布前检查本机页面", tags: ["runbook"], use_count: 4, last_loop_state: "ok", updated_at_ms: 1 },
    { id: "rec-2", title: "修复登录失败", tags: [], use_count: 1, last_loop_state: "failed", updated_at_ms: 2 }
  ]);

  it("shows the group count and each record's evidence, and opens the chosen record", () => {
    const onOpen = vi.fn();
    render(<RelatedRecordsChips records={chips} onOpen={onOpen} tr={trZh} />);
    expect(screen.getByText("操作档案 2 条")).toBeInTheDocument();
    const first = screen.getByRole("button", { name: "打开操作档案：发布前检查本机页面" });
    expect(first.textContent).toContain("已复现");
    expect(first.textContent).toContain("使用 4 次");
    const second = screen.getByRole("button", { name: "打开操作档案：修复登录失败" });
    expect(second.textContent).toContain("上次循环失败");
    fireEvent.click(second);
    expect(onOpen).toHaveBeenCalledWith("rec-2");
    // The chips are read-only navigation; no save/new/edit write surface exists.
    for (const selector of [
      "[data-lf-save-record-open]",
      "[data-lf-record-preset]",
      "[data-lf-record-saved]",
      "[data-lf-records-new]",
      "[data-lf-records-edit]",
      "[data-lf-records-form]"
    ]) {
      expect(document.querySelector(selector)).toBeNull();
    }
  });

  it("renders nothing without related records and localizes the group label", () => {
    const { container, rerender } = render(<RelatedRecordsChips records={[]} onOpen={() => {}} tr={trZh} />);
    expect(container.textContent).toBe("");
    rerender(<RelatedRecordsChips records={chips.slice(0, 1)} onOpen={() => {}} tr={trEn} />);
    expect(screen.getByText("Operation records: 1")).toBeInTheDocument();
    expect(screen.getByText(/used 4×/)).toBeInTheDocument();
  });
});
