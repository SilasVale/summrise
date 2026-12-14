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
});
