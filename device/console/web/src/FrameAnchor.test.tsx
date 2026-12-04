import { describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import { FrameAnchor, FrameAnchorTarget, resolveFrameAnchor } from "./FrameAnchor";
import type { OpsFrame } from "./opsTypes";

const FRAME: OpsFrame = { kind: "viewport", id: "frame31", seq: 31, ts_ms: 1_735_000_000_000 };

describe("FrameAnchor — timeline step ↔ frame jump", () => {
  it("resolves ready, no-frame and evicted anchors honestly", () => {
    expect(resolveFrameAnchor(FRAME, ["frame31"])).toBe("ready");
    expect(resolveFrameAnchor(undefined)).toBe("no-frame");
    expect(resolveFrameAnchor(FRAME, ["frame30"])).toBe("evicted");
  });

  it("jumps from a timeline step to its frame with the step number", () => {
    const onJump = vi.fn();
    render(<FrameAnchor frame={FRAME} step={31} onJump={onJump} />);
    const link = screen.getByRole("button", { name: "Open frame frame31 at step 31" });
    expect(link.tagName).toBe("BUTTON");
    fireEvent.click(link);
    expect(onJump).toHaveBeenCalledWith({ frame: FRAME, step: 31 });
  });

  it("marks only the active frame with aria-selected and data-active-frame", () => {
    const { container } = render(<FrameAnchor frame={FRAME} step={31} active availableFrameIds={["frame31"]} />);
    const link = container.querySelector(".ops-frame-link") as HTMLElement;
    expect(link).toHaveAttribute("aria-selected", "true");
    expect(link).toHaveAttribute("data-active-frame", "true");
    expect(link).not.toHaveAttribute("aria-current");
  });

  it("says No frame captured instead of rendering a dead link", () => {
    const { container } = render(<FrameAnchor />);
    expect(screen.getByText("No frame captured")).toBeInTheDocument();
    expect(container.querySelector(".ops-frame-link")).toBeNull();
  });

  it("says Frame evicted when the referenced frame is no longer retained", () => {
    render(<FrameAnchor frame={FRAME} availableFrameIds={["frame30"]} />);
    expect(screen.getByText("Frame evicted · re-capture")).toBeInTheDocument();
  });

  it("jumps back from the pane-side target to the anchored step", () => {
    const onJumpStep = vi.fn();
    render(<FrameAnchorTarget frame={FRAME} step={31} availableFrameIds={["frame31"]} onJumpStep={onJumpStep} />);
    fireEvent.click(screen.getByRole("button", { name: "Jump to step 31" }));
    expect(onJumpStep).toHaveBeenCalledWith(31);
    expect(screen.getByRole("status").textContent).toContain("frame31");
  });

  it("keeps the pane-side target honest when no frame was captured", () => {
    render(<FrameAnchorTarget />);
    expect(screen.getByText("No frame captured")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Jump to step/ })).toBeNull();
  });
});
