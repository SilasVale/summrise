import { cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { DGroupPanel } from "./DGroupPanel";

afterEach(cleanup);

describe("DGroupPanel create view", () => {
  it("returns to the previous step instead of opening the join form", () => {
    const onClose = vi.fn();
    const fetchFn = vi.fn(() => Promise.reject(new Error("no fetch expected in the create view")));
    const { container } = render(
      <DGroupPanel view="create" status={null} fetchFn={fetchFn} onClose={onClose} />
    );
    const back = container.querySelector("[data-lf-create-back]") as HTMLButtonElement;
    expect(back).toBeTruthy();
    expect(back.textContent).toBe("返回选择");
    fireEvent.click(back);
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(container.querySelector("[data-lf-join-submit]")).toBeNull();
    expect(fetchFn).not.toHaveBeenCalled();
  });
});
