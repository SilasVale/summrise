// The picker may only offer what the relay listed: ids it never received must not appear, and a
// redacted entry (id only) is labelled by id rather than with an invented title.
import { describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import { FrameTargetPicker } from "./FrameTargetPicker";

describe("FrameTargetPicker", () => {
  it("lists the relay's targets, marks the current one and reports a selection", () => {
    const onSelect = vi.fn();
    render(<FrameTargetPicker deviceId="dev-a" current="cdp-1" onSelect={onSelect}
      targets={[{ id: "cdp-1", title: "One" }, { id: "cdp-2", title: "Two" }]} />);
    const select = screen.getByLabelText("Frame target") as HTMLSelectElement;
    expect(Array.from(select.options).map((option) => option.value)).toEqual(["cdp-1", "cdp-2"]);
    expect(select.value).toBe("cdp-1");
    expect(screen.getByRole("option", { name: "cdp-2 · Two" })).toBeTruthy();
    fireEvent.change(select, { target: { value: "cdp-2" } });
    expect(onSelect).toHaveBeenCalledWith("cdp-2");
  });

  it("keeps a bound target selectable before the list arrives and shows a refusal reason", () => {
    render(<FrameTargetPicker current="cdp-9" error={{ code: "capability_refused", required: "ops:takeover" }} />);
    const select = screen.getByLabelText("Frame target") as HTMLSelectElement;
    expect(Array.from(select.options).map((option) => option.value)).toEqual(["cdp-9"]);
    expect(screen.getByText("capability_refused (needs ops:takeover)")).toBeTruthy();
  });

  it("names a device target by id when the viewer is redacted (no title or url)", () => {
    render(<FrameTargetPicker targets={[{ id: "cdp-1" }]} />);
    const select = screen.getByLabelText("Frame target") as HTMLSelectElement;
    expect(select.options[0].textContent).toBe("cdp-1");
  });
});
