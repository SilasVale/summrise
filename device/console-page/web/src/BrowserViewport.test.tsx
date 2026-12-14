import { describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import { BrowserViewport, adaptFrameMessage, toArtifactFrame } from "./BrowserViewport";
import type { ViewportStats } from "./BrowserViewport";

const WIRE_FRAME = {
  frame: { frame_id: "frame31", ts: 1_735_000_000_000, w: 1920, h: 1080, codec: "h264", gen: 2, keyframe: true }
};

describe("BrowserViewport — documented frame adapter and honest states", () => {
  it("adapts the /ops/frames envelope without inventing pixels", () => {
    const frame = adaptFrameMessage(WIRE_FRAME);
    expect(frame).toMatchObject({ frame_id: "frame31", w: 1920, h: 1080, codec: "h264", gen: 2, keyframe: true });
    expect(frame?.src).toBeUndefined();
    expect(adaptFrameMessage({ frame: { frame_id: "bad" } })).toBeNull();
    expect(adaptFrameMessage(null)).toBeNull();
  });

  it("projects a real wire frame onto the M0 artifact frame contract", () => {
    const frame = adaptFrameMessage(WIRE_FRAME)!;
    expect(toArtifactFrame(frame)).toEqual({
      kind: "viewport", id: "frame31", seq: undefined, ts_ms: 1_735_000_000_000
    });
  });

  it("shows native dimensions and measured fps/bandwidth/degradation, with no artificial cap", () => {
    const frame = adaptFrameMessage({
      frame: { ...WIRE_FRAME.frame, src: "blob:real-frame-31" }
    })!;
    const stats: ViewportStats = { fps: 27.4, bytesPerSecond: 2_200_000, degradedReason: "no-hw-encoder" };
    const { container } = render(<BrowserViewport state="live" frame={frame} stats={stats} />);
    expect(container.querySelector('[data-viewport-state="live"]')).not.toBeNull();
    expect(container.querySelector('[data-fps-cap="none"]')).not.toBeNull();
    const image = screen.getByRole("img", { name: /frame31/ }) as HTMLImageElement;
    expect(image).toHaveAttribute("width", "1920");
    expect(image).toHaveAttribute("height", "1080");
    expect(image).toHaveAttribute("src", "blob:real-frame-31");
    expect(container.querySelector("[data-fps]")).toHaveAttribute("data-fps", "27.4");
    expect(container.querySelector("[data-bandwidth-bps]")).toHaveAttribute("data-bandwidth-bps", "2200000");
    expect(screen.getByText(/27\.4 fps/)).toBeInTheDocument();
    expect(screen.getByText(/degraded: no-hw-encoder/)).toBeInTheDocument();
    expect(container.querySelector('[data-degraded-reason="no-hw-encoder"]')).not.toBeNull();
  });

  it("never paints a fake image when the stream supplies metadata only", () => {
    const frame = adaptFrameMessage(WIRE_FRAME)!;
    const { container } = render(<BrowserViewport state="live" frame={frame} />);
    expect(container.querySelector("img")).toBeNull();
    expect(screen.getByText(/frame 1920×1080 · pixels not supplied/)).toBeInTheDocument();
    expect(screen.getByText(/fps: — \(not measured\)/)).toBeInTheDocument();
  });

  it("reports a stalled viewport with the last frame time and an actionable refresh", () => {
    const onRefresh = vi.fn();
    const at = Date.UTC(2025, 0, 1, 14, 1, 58);
    render(<BrowserViewport state="stalled" lastFrameAtMs={at} onRefreshFrame={onRefresh} />);
    // X3: the operator's clock plus its zone, never a bare UTC HH:MM:SS slice.
    const date = new Date(at);
    const local = [date.getHours(), date.getMinutes(), date.getSeconds()]
      .map((part) => String(part).padStart(2, "0")).join(":");
    const zone = date.getTimezoneOffset() === 0 ? "UTC" : "local";
    expect(screen.getByText(new RegExp(`Frame stale · last ${local} ${zone} · waiting…`))).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Refresh frame" }));
    expect(onRefresh).toHaveBeenCalledTimes(1);
  });

  it("labels the 1.5 s polling fallback as polled, not live", () => {
    render(<BrowserViewport state="polling" pollIntervalMs={1500} />);
    expect(screen.getByText(/Polling frames every 1\.5 s · live stream unavailable/)).toBeInTheDocument();
    expect(screen.getAllByText(/polled, not live/).length).toBeGreaterThan(0);
  });

  it("shows E6 instead of a dead viewport when no managed pack exists", () => {
    const onInstall = vi.fn();
    const { container } = render(<BrowserViewport state="no-pack" onHowToInstall={onInstall} />);
    expect(container.querySelector('[data-empty-key="E6"]')).not.toBeNull();
    expect(screen.getByText(/No managed Chrome pack on this machine/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "How to install" }));
    expect(onInstall).toHaveBeenCalledWith("E6");
  });

  it("keeps layout rules local and bounded for 390 and 1280 without overflow", () => {
    const { container } = render(<BrowserViewport state="live" frame={adaptFrameMessage(WIRE_FRAME)!} />);
    const style = container.querySelector("style[data-m1t2-viewport-style]");
    expect(style).not.toBeNull();
    expect(style!.textContent).toContain("@media (max-width: 480px)");
    expect(style!.textContent).toContain("@media (min-width: 1280px)");
    expect(style!.textContent).toContain("max-width: 100%");
  });

  it("paints the frame and degraded text with S5 tokens, never the UA Canvas system colours", () => {
    const { container } = render(<BrowserViewport state="live" frame={adaptFrameMessage(WIRE_FRAME)!} />);
    const css = container.querySelector("style[data-m1t2-viewport-style]")!.textContent!;
    // D7: `Canvas`/`CanvasText` are color-scheme system colours, not the product palette.
    expect(css).not.toContain("CanvasText");
    expect(css).not.toMatch(/(^|[^-\w])Canvas([^\w]|$)/);
    expect(css).toMatch(/\.m1t2-viewport-frame\s*\{[^}]*background: var\(--surface-solid\)/);
    expect(css).toMatch(/\.m1t2-degraded\s*\{[^}]*color: var\(--ink\)/);
  });
});
