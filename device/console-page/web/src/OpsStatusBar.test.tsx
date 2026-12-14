// O1: the one identity strip states real health; `Unknown` is never a green default.
import { describe, expect, it } from "vitest";
import { render } from "@testing-library/react";
import { deriveOpsHealth, OpsStatusBar } from "./OpsStatusBar";

describe("OpsStatusBar health", () => {
  it("is Unknown, with a reason, when the stream is not wired", () => {
    expect(deriveOpsHealth({ wired: false }))
      .toEqual({ state: "Unknown", reason: "ops stream not connected" });
  });

  it("is Unknown when a wired stream has no source state yet", () => {
    expect(deriveOpsHealth({ wired: true }))
      .toEqual({ state: "Unknown", reason: "machine has not reported source state" });
  });

  it("is Online only when the device source is up", () => {
    expect(deriveOpsHealth({ wired: true, sourceStates: { device: "up" } }))
      .toEqual({ state: "Online" });
  });

  it("is Offline when the device source is down", () => {
    expect(deriveOpsHealth({ wired: true, sourceStates: { device: "down" } }))
      .toEqual({ state: "Offline", reason: "machine stopped sending" });
  });

  it("degrades on an unavailable or stale host but not on a relay that local mode does not have", () => {
    expect(deriveOpsHealth({ wired: true, sourceStates: { device: "up", host: "unavailable" } }))
      .toEqual({ state: "Degraded", reason: "machine facts unavailable" });
    expect(deriveOpsHealth({ wired: true, sourceStates: { device: "up", host: "stale" } }))
      .toEqual({ state: "Degraded", reason: "machine facts stale" });
    expect(deriveOpsHealth({ wired: true, sourceStates: { device: "up", relay: "down" } }))
      .toEqual({ state: "Online" });
  });

  it("keeps Offline when the device is down even if the host is also stale", () => {
    expect(deriveOpsHealth({ wired: true, sourceStates: { device: "down", host: "stale" } }).state)
      .toBe("Offline");
  });

  it("renders the state and its reason as text, with a non-green unknown", () => {
    const { container } = render(
      <OpsStatusBar machine="m" health={deriveOpsHealth({ wired: false })} />
    );
    const health = container.querySelector(".ops-status-health") as HTMLElement;
    expect(health).toHaveAttribute("data-health", "unknown");
    expect(health).toHaveAttribute("title", "Unknown: ops stream not connected");
    expect(health.textContent).toContain("Unknown");
    expect(health.textContent).toContain("ops stream not connected");
  });

  it("renders Offline and Degraded with their own data-health values", () => {
    const { container } = render(
      <OpsStatusBar machine="m" health={deriveOpsHealth({ wired: true, sourceStates: { device: "down" } })} />
    );
    expect(container.querySelector(".ops-status-health")).toHaveAttribute("data-health", "offline");
    const { container: degraded } = render(
      <OpsStatusBar machine="m" health={deriveOpsHealth({ wired: true, sourceStates: { device: "up", host: "stale" } })} />
    );
    expect(degraded.querySelector(".ops-status-health")).toHaveAttribute("data-health", "degraded");
    expect(degraded.textContent).toContain("machine facts stale");
  });
});
