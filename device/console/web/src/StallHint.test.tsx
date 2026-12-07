import { describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import { clockTimeSeconds } from "./format";
import { StallHint } from "./StallHint";

describe("StallHint — non-silent stalls and labelled polling fallback", () => {
  it("labels the 1.5 s polling fallback as polled, not live", () => {
    const { container } = render(<StallHint state="polling" pollIntervalMs={1500} />);
    expect(container.querySelector('[data-stall-state="polling"]')).not.toBeNull();
    expect(screen.getByText(/Polling frames every 1\.5 s · live stream unavailable/)).toBeInTheDocument();
    expect(screen.getByText("polled, not live")).toBeInTheDocument();
  });

  it("names the last frame when a live viewport stalls", () => {
    const onAction = vi.fn();
    const at = Date.UTC(2025, 0, 1, 14, 1, 58);
    render(<StallHint state="stalled" lastFrameAtMs={at} onAction={onAction} />);
    // The console's own clock, not the UTC slice the wire timestamp is written in (audit X3).
    expect(screen.getByText(`Frame stale · last ${clockTimeSeconds(at)} · waiting…`)).toBeInTheDocument();
    expect(screen.getByText("polled, not live")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Refresh frame" }));
    expect(onAction).toHaveBeenCalledWith("stalled");
  });

  it("announces state changes in one polite live region", () => {
    const { container } = render(<StallHint state="polling" />);
    const region = screen.getByRole("status");
    expect(region).toHaveAttribute("aria-live", "polite");
    expect(container.querySelectorAll('[aria-live="polite"]')).toHaveLength(1);
  });

  it("shows the degraded reason instead of a silent quality drop", () => {
    render(<StallHint state="polling" degradedReason="no-hw-encoder" />);
    expect(screen.getByText(/degraded: no-hw-encoder/)).toBeInTheDocument();
  });

  it("renders nothing while frames are actually live", () => {
    const { container } = render(<StallHint state="live" />);
    expect(container.firstChild).toBeNull();
  });
});
