import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { NOTIFY_PREF_KEY } from "./browserNotify";
import { aggregateMonitors, MonitorChip } from "./MonitorChip";
import type { MonitorTarget } from "./monitorApi";
import type { Grant } from "./terminal";

const read = vi.hoisted(() => vi.fn());
vi.mock("./monitorApi", () => ({ readMonitors: read }));

const GRANT: Grant = { deviceId: "device-1", envelope: null };

const target = (id: string, upNow: boolean | null): MonitorTarget => ({
  id,
  host: "127.0.0.1",
  port: 19000,
  path: "/health",
  summary: {
    probes: null,
    up: null,
    down: null,
    upPct: null,
    upNow,
    sinceMs: null,
    lastStatus: null,
    drops: null
  }
});

class FakeNotification {
  static permission: NotificationPermission = "default";
  static requestPermission = vi.fn(async () => FakeNotification.permission);
  static instances: Array<{ title: string; body: string | undefined }> = [];
  constructor(title: string, options?: NotificationOptions) {
    FakeNotification.instances.push({ title, body: options?.body });
  }
}

beforeEach(() => {
  read.mockReset();
  localStorage.removeItem(NOTIFY_PREF_KEY);
  FakeNotification.permission = "default";
  FakeNotification.instances = [];
  FakeNotification.requestPermission.mockClear();
  vi.stubGlobal("Notification", FakeNotification);
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("aggregateMonitors", () => {
  it("counts a never-probed target as unknown, never as down", () => {
    expect(
      aggregateMonitors([target("a", true), target("b", false), target("c", null)])
    ).toEqual({ total: 3, up: 1, down: 1, unknown: 1 });
  });
});

describe("MonitorChip", () => {
  it("draws the counts from monitor.list and appends the running count it is handed", async () => {
    read.mockResolvedValue({
      targets: [target("a", true), target("b", true)],
      intervalSecs: 15
    });
    render(<MonitorChip grant={GRANT} runningCount={2} />);
    await waitFor(() => expect(screen.getByText("2 up · 2 running")).toBeInTheDocument());
    expect(read).toHaveBeenCalledWith(GRANT);
  });

  it("marks a down watch in the bad tone and opens the machine page on click", async () => {
    const onOpen = vi.fn();
    read.mockResolvedValue({
      targets: [target("a", true), target("b", false)],
      intervalSecs: 15
    });
    render(<MonitorChip grant={GRANT} onOpen={onOpen} />);
    const chip = await screen.findByRole("button", { name: /Monitor status: 1 up · 1 down/ });
    expect(chip.className).toContain("chip-bad");
    fireEvent.click(chip);
    expect(onOpen).toHaveBeenCalledTimes(1);
  });

  it("says not probed — not down — before the first probe", async () => {
    read.mockResolvedValue({ targets: [target("a", null)], intervalSecs: 15 });
    render(<MonitorChip grant={GRANT} />);
    await waitFor(() => expect(screen.getByText("Not probed")).toBeInTheDocument());
  });

  it("does not ask an offline machine or a missing grant", async () => {
    const offline = render(<MonitorChip grant={GRANT} online={false} />);
    expect(screen.getByText("Machine offline")).toBeInTheDocument();
    offline.unmount();
    render(<MonitorChip grant={null} />);
    expect(screen.getByText("No machine")).toBeInTheDocument();
    expect(read).not.toHaveBeenCalled();
  });

  it("draws monitor unavailable when the read fails, without a banner or a throw", async () => {
    read.mockRejectedValue(new Error("the machine answered with text"));
    render(<MonitorChip grant={GRANT} />);
    await waitFor(() => expect(screen.getByText("Monitor unavailable")).toBeInTheDocument());
  });

  it("keeps alerts off by default and asks permission only from the toggle click", async () => {
    read.mockResolvedValue({ targets: [target("a", true)], intervalSecs: 15 });
    render(<MonitorChip grant={GRANT} />);
    await waitFor(() => expect(screen.getByText("1 up")).toBeInTheDocument());
    expect(FakeNotification.requestPermission).not.toHaveBeenCalled();

    await screen.findByRole("button", { name: "Alerts off" });
    fireEvent.click(screen.getByRole("button", { name: "Alerts off" }));
    // Permission still "default" after the ask: nothing is stored, the toggle stays off.
    await waitFor(() => expect(FakeNotification.requestPermission).toHaveBeenCalledTimes(1));
    expect(screen.getByRole("button", { name: "Alerts off" })).toBeInTheDocument();
    expect(localStorage.getItem(NOTIFY_PREF_KEY)).toBeNull();

    FakeNotification.permission = "granted";
    fireEvent.click(screen.getByRole("button", { name: "Alerts off" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Alerts on" })).toBeInTheDocument());
    expect(localStorage.getItem(NOTIFY_PREF_KEY)).toBe("1");

    fireEvent.click(screen.getByRole("button", { name: "Alerts on" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Alerts off" })).toBeInTheDocument());
    expect(localStorage.getItem(NOTIFY_PREF_KEY)).toBeNull();
  });
});
