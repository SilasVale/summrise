import { useState } from "react";
import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { ArtifactSheet } from "./ArtifactSheet";
import type { OpsArtifact } from "./opsTypes";

const artifact: OpsArtifact = { id: "a1", kind: "log", title: "Build log" };

describe("ArtifactSheet", () => {
  it("stays hidden until it is opened", () => {
    const { container, rerender } = render(<ArtifactSheet artifact={artifact} />);
    const sheet = container.querySelector(".ops-artifact-sheet")!;

    expect(sheet).toHaveAttribute("data-open", "false");
    expect(sheet).toHaveAttribute("hidden");
    expect(screen.getByRole("dialog", { hidden: true })).toHaveAttribute("aria-label", "Artifacts");

    rerender(<ArtifactSheet artifact={artifact} open />);
    expect(sheet).toHaveAttribute("data-open", "true");
    expect(sheet).not.toHaveAttribute("hidden");
  });

  it("closes from its own button and keeps the slots in their declared order", () => {
    const onClose = vi.fn();
    const { container } = render(
      <ArtifactSheet
        artifact={artifact}
        open
        onClose={onClose}
        viewport={<div>viewport-slot</div>}
        picker={<div>picker-slot</div>}
        anchor={<div>anchor-slot</div>}
      />
    );

    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    expect(onClose).toHaveBeenCalledTimes(1);

    // viewport -> picker -> the artifact body -> anchor: the sheet is a carrier, so its slots
    // must not silently reorder around the content they frame.
    const text = container.querySelector(".ops-sheet-inner")!.textContent!;
    expect(text.indexOf("viewport-slot")).toBeLessThan(text.indexOf("picker-slot"));
    expect(text.indexOf("picker-slot")).toBeLessThan(text.indexOf("Build log"));
    expect(text.indexOf("Build log")).toBeLessThan(text.indexOf("anchor-slot"));
  });

  it("takes focus, traps Tab, closes on Escape and gives focus back to the trigger", () => {
    function Harness() {
      const [open, setOpen] = useState(false);
      return (
        <>
          <button type="button" onClick={() => setOpen(true)}>Open artifacts</button>
          <ArtifactSheet
            artifact={artifact}
            open={open}
            onClose={() => setOpen(false)}
            viewport={<button type="button">viewport action</button>}
          />
        </>
      );
    }
    render(<Harness />);
    const opener = screen.getByRole("button", { name: "Open artifacts" });
    opener.focus();
    fireEvent.click(opener);

    // The way out is the first control, so the sheet is never a focus trap behind its trigger.
    const close = screen.getByRole("button", { name: "Close" });
    expect(close).toHaveFocus();
    expect(screen.getByRole("dialog", { name: "Artifacts" })).toHaveAttribute("aria-modal", "true");

    // Tab from the last stop wraps to the first; shift+Tab from the first wraps to the last.
    const action = screen.getByRole("button", { name: "viewport action" });
    action.focus();
    fireEvent.keyDown(document, { key: "Tab" });
    expect(close).toHaveFocus();
    fireEvent.keyDown(document, { key: "Tab", shiftKey: true });
    expect(action).toHaveFocus();

    fireEvent.keyDown(document, { key: "Escape" });
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(opener).toHaveFocus();
  });
});
