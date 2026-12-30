import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { RelatedRecordsChips, SaveAsRecordForm } from "./DRecordsWorkbenchBits";
import { normalizeRelatedRecordChips, prefillRecordForm } from "./dRecordsModel";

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
  });

  it("renders nothing without related records and localizes the group label", () => {
    const { container, rerender } = render(<RelatedRecordsChips records={[]} onOpen={() => {}} tr={trZh} />);
    expect(container.textContent).toBe("");
    rerender(<RelatedRecordsChips records={chips.slice(0, 1)} onOpen={() => {}} tr={trEn} />);
    expect(screen.getByText("Operation records: 1")).toBeInTheDocument();
    expect(screen.getByText(/used 4×/)).toBeInTheDocument();
  });
});

describe("SaveAsRecordForm", () => {
  it("prefills the task title and plan steps, validates locally and submits validated fields", async () => {
    const onCreate = vi.fn().mockResolvedValue(undefined);
    render(
      <SaveAsRecordForm
        prefill={prefillRecordForm({ title: "修复 checkout 布局", steps: ["读取样式", "写入修复"] })}
        onCreate={onCreate}
        onCancel={() => {}}
        tr={trZh}
      />
    );
    expect(screen.getByRole("heading", { name: "保存为操作档案" })).toBeInTheDocument();
    expect((screen.getByLabelText("标题") as HTMLInputElement).value).toBe("修复 checkout 布局");
    expect((screen.getByLabelText("步骤（每行一条）") as HTMLTextAreaElement).value).toBe("读取样式\n写入修复");
    expect(screen.getByText(/可选兜底/)).toBeInTheDocument();

    // Scenario is required; nothing is sent until it is filled.
    fireEvent.click(screen.getByRole("button", { name: "保存为操作档案" }));
    expect(screen.getByText(/场景必填/)).toBeInTheDocument();
    expect(onCreate).not.toHaveBeenCalled();

    fireEvent.change(screen.getByLabelText("场景"), { target: { value: "checkout 布局错位时使用。" } });
    fireEvent.change(screen.getByLabelText("标签（逗号分隔，可选）"), { target: { value: "page, page, layout" } });
    fireEvent.click(screen.getByRole("button", { name: "保存为操作档案" }));
    expect(onCreate).toHaveBeenCalledTimes(1);
    expect(onCreate).toHaveBeenCalledWith({
      title: "修复 checkout 布局",
      scenario: "checkout 布局错位时使用。",
      steps: ["读取样式", "写入修复"],
      verification: "",
      notes: "",
      tags: ["page", "layout"],
      repro: null
    });
  });

  it("shows a parent error, disables while busy and cancels", () => {
    const onCancel = vi.fn();
    const { rerender } = render(
      <SaveAsRecordForm
        prefill={prefillRecordForm({ title: "t", steps: ["s"] })}
        onCreate={() => {}}
        onCancel={onCancel}
        error={<p role="alert">保存失败：档案已满；先删除旧档案再重试。</p>}
        tr={trZh}
      />
    );
    expect(screen.getByRole("alert").textContent).toContain("档案已满");
    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    expect(onCancel).toHaveBeenCalledTimes(1);

    rerender(
      <SaveAsRecordForm
        prefill={prefillRecordForm({ title: "t", steps: ["s"] })}
        onCreate={() => {}}
        busy
        tr={trZh}
      />
    );
    expect(screen.getByRole("button", { name: "保存中…" })).toBeDisabled();
    expect(screen.getByLabelText("标题")).toBeDisabled();
  });

  it("shows a field error for a missing scenario and keeps wording free of review/approval copy", () => {
    render(<SaveAsRecordForm prefill={prefillRecordForm({ steps: ["a"] })} onCreate={() => {}} tr={trEn} />);
    fireEvent.click(screen.getByRole("button", { name: "Save as operation record" }));
    expect(screen.getByText(/Scenario is required/)).toBeInTheDocument();
    for (const word of ["\u5f85\u6821\u5bf9", "\u5df2\u6821\u5bf9", "\u6279\u51c6", "\u4eba\u5de5\u786e\u8ba4", "\u542f\u7528\u6302\u673a"]) {
      expect(document.body.textContent).not.toContain(word);
    }
  });
});
