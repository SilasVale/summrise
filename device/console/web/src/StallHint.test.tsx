import { describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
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
    // X3: local time with the zone named; the bare UTC slice is gone.
    const date = new Date(at);
    const local = [date.getHours(), date.getMinutes(), date.getSeconds()]
      .map((part) => String(part).padStart(2, "0")).join(":");
    const zone = date.getTimezoneOffset() === 0 ? "UTC" : "local";
    expect(screen.getByText(new RegExp(`Frame stale · last ${local} ${zone} · waiting…`))).toBeInTheDocument();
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
