import { describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen, within } from "@testing-library/react";
import { OpsWorkspace } from "./OpsWorkspace";
import { makeOpsEvent, TEN_CARDS } from "./opsFixture";
import type { OpsReceipt } from "./opsTypes";

describe("OpsWorkspace — one workspace, one source of truth", () => {
  it("renders typed cards with exactly one current navigation marker and no pressed rail toggle", () => {
    const { container } = render(<OpsWorkspace machine="DESKTOP-9VH92BJ" session="7f3a" run="4c1e" events={TEN_CARDS} wired />);
    // The timeline windows rows by measured height; the exhaustive 10-variant switch is
    // covered by TypedCard.test.tsx. Here we assert the real workspace mounts typed cards.
    expect(container.querySelectorAll("article[data-ui-card]").length).toBeGreaterThan(4);
    expect(container.querySelector('article[data-ui-card="browser"]')).not.toBeNull();
    // O17: the rail is navigation, so the active entry is the current page and no entry is a
    // pressed toggle. A button that said both made a screen reader announce one state twice.
    expect(document.querySelectorAll('[data-ops-nav][aria-current="page"]')).toHaveLength(1);
    expect(container.querySelector('[data-ops-nav="ops"]')).toHaveAttribute("aria-current", "page");
    expect(container.querySelector('[data-ops-nav="steps"]')).not.toHaveAttribute("aria-current");
    expect(document.querySelectorAll('[data-ops-nav][aria-pressed]')).toHaveLength(0);
  });

  it("names device, session and run once each in the status bar", () => {
    render(<OpsWorkspace machine="DESKTOP-9VH92BJ" session="7f3a" run="4c1e" events={TEN_CARDS} wired />);
    const status = screen.getByRole("banner", { name: "Ops status" });
    expect(within(status).getByText("DESKTOP-9VH92BJ")).toBeInTheDocument();
    expect(within(status).getAllByText("7f3a")).toHaveLength(1);
    expect(within(status).getAllByText("4c1e")).toHaveLength(1);
    expect(status.querySelectorAll(".ops-status-machine")).toHaveLength(1);
  });

  it("feeds the status strip real health instead of a green default", () => {
    const { container, unmount } = render(<OpsWorkspace machine="m" events={[]} />);
    expect(container.querySelector(".ops-status-health")).toHaveAttribute("data-health", "unknown");
    unmount();
    const { container: wired, unmount: unmountWired } = render(
      <OpsWorkspace machine="m" events={[]} wired sourceStates={{ device: "up" }} />);
    expect(wired.querySelector(".ops-status-health")).toHaveAttribute("data-health", "online");
    unmountWired();
    const { container: down } = render(
      <OpsWorkspace machine="m" events={[]} wired sourceStates={{ device: "down" }} />);
    expect(down.querySelector(".ops-status-health")).toHaveAttribute("data-health", "offline");
    expect(down.querySelector(".ops-status-health")?.textContent).toContain("machine stopped sending");
  });

  it("keeps version in one place (Machine details) and Machine details in one drawer", () => {
    const { container } = render(<OpsWorkspace machine="DESKTOP-9VH92BJ" version="2.0.40" events={TEN_CARDS} wired />);
    expect(screen.queryByText("Version 2.0.40")).toBeNull();
    expect(document.querySelectorAll("#ops-machine-details")).toHaveLength(0);
    fireEvent.click(container.querySelector('[data-ops-nav="machine-details"]') as HTMLElement);
    expect(screen.getAllByText("Version 2.0.40")).toHaveLength(1);
    expect(document.querySelectorAll("#ops-machine-details")).toHaveLength(1);
  });

  it("separates status facts from real action items", () => {
    const approval = makeOpsEvent("approval", { request_id: "req-812", scope: undefined });
    render(<OpsWorkspace machine="m" events={[approval]} wired />);
    expect(screen.queryByText(/Needs your attention/i)).toBeNull();
    expect(screen.getByText("1 action item")).toBeInTheDocument();
  });

  it("never fabricates an audit receipt when the backend is not wired", () => {
    const approval = makeOpsEvent("approval", { request_id: "req-1", scope: undefined });
    const onDecision = vi.fn();
    const { container } = render(
      <OpsWorkspace machine="m" events={[approval]} wired onDecision={onDecision} />
    );
    fireEvent.click(container.querySelector(".ops-card-toggle") as HTMLElement);
    fireEvent.click(container.querySelector('[data-decision="deny"]') as HTMLElement);
    expect(onDecision).toHaveBeenCalledWith("req-1", "deny");
    expect(container.querySelector(".ops-interactive-receipt")).toBeNull();
    expect(container.textContent).not.toContain("#req-1");
    expect(screen.getByText("Receipt pending · not wired")).toBeInTheDocument();
    expect(container.querySelector('[data-receipt-pending="true"]')).not.toBeNull();
  });

  it("shows a real receipt only when a wired caller supplies one", () => {
    const approval = makeOpsEvent("approval", { request_id: "req-1", scope: undefined });
    const receipt: OpsReceipt = { value: "cancel", by: "operator", at_ms: 1_735_000_009_000, audit: "#812" };
    const { container } = render(
      <OpsWorkspace machine="m" events={[approval]} wired receipts={{ "req-1": receipt }} />
    );
    fireEvent.click(container.querySelector(".ops-card-toggle") as HTMLElement);
    const shown = container.querySelector(".ops-interactive-receipt") as HTMLElement;
    expect(shown).not.toBeNull();
    expect(shown).toHaveAttribute("data-audit", "#812");
    expect(shown.textContent).toContain("Cancelled by operator");
    expect(container.querySelector('[data-receipt-pending="true"]')).toBeNull();
  });

  it("has one aria-live region and a sane focus order", () => {
    const { container } = render(<OpsWorkspace machine="m" events={TEN_CARDS} wired />);
    expect(document.querySelectorAll("[aria-live]")).toHaveLength(1);
    expect(container.querySelector("main")).toHaveAttribute("tabindex", "-1");
    const focusable = [...container.querySelectorAll<HTMLElement>("button, a[href], [tabindex]")];
    expect(focusable.length).toBeGreaterThan(10);
    focusable[0].focus();
    expect(document.activeElement).toBe(focusable[0]);
  });

  it("routes empty states through the closed 7-key kit only when wired", () => {
    const { container } = render(<OpsWorkspace machine="m" events={[]} wired
      counts={{ sessions: 1, txns: 0, calls: 0, steps: 0 }} />);
    expect(container.querySelector('[data-empty-key="E1"]')).not.toBeNull();
    const { container: noSession } = render(<OpsWorkspace machine="m" events={[]} wired />);
    expect(noSession.querySelector('[data-empty-key="E7"]')).not.toBeNull();
  });

  it("names an unwired stream instead of claiming no live session", () => {
    const { container } = render(<OpsWorkspace machine="m" events={[]} />);
    const unwired = container.querySelector('[data-ops-unwired="true"]') as HTMLElement;
    expect(unwired).not.toBeNull();
    expect(unwired.textContent).toContain("The ops stream is not connected. No event data is shown.");
    expect(container.querySelector('[data-empty-key="E7"]')).toBeNull();
    expect(container.querySelector(".ops-timeline-scroll")).toBeNull();
  });

  it("shows a loading state while the first read is in flight, never an unwired claim", () => {
    const { container } = render(<OpsWorkspace machine="m" events={[]} connecting />);
    const loading = container.querySelector('[data-ops-loading="true"]') as HTMLElement;
    expect(loading).not.toBeNull();
    expect(loading.textContent).toContain("Connecting to the ops stream");
    expect(container.querySelector('[data-ops-unwired="true"]')).toBeNull();
  });

  it("disables the Machines rail entry and keeps milestone codes out of visible copy", () => {
    const { container } = render(<OpsWorkspace machine="m" events={[]} wired />);
    const fleet = container.querySelector('[data-ops-nav="fleet"]') as HTMLButtonElement;
    expect(fleet).toBeDisabled();
    expect(fleet).toHaveAttribute("title", "Fleet view is not available yet");
    expect(container.textContent).not.toContain("M0");
  });

  it("names the no-session empty state without the pty jargon", () => {
    const { container } = render(<OpsWorkspace machine="m" events={[]} wired />);
    const empty = container.querySelector('[data-empty-key="E7"]') as HTMLElement;
    expect(empty.textContent).toContain("Open a terminal session to start.");
    expect(empty.textContent).not.toContain("pty");
  });

  it("disables an empty-state action it cannot perform and retries the one it can (O15)", () => {
    const onRetry = vi.fn();
    const { container, unmount } = render(<OpsWorkspace machine="m" events={[]} wired />);
    const noSession = container.querySelector('[data-empty-key="E7"] .ops-empty-action') as HTMLButtonElement;
    expect(noSession).toBeDisabled();
    expect(noSession).toHaveAttribute("title", "Not available yet");
    unmount();

    const { container: unreadable } = render(
      <OpsWorkspace machine="m" events={[]} wired readable={false} onRetry={onRetry} />);
    const retry = unreadable.querySelector('[data-empty-key="E3"] .ops-empty-action') as HTMLButtonElement;
    expect(retry).toBeEnabled();
    fireEvent.click(retry);
    expect(onRetry).toHaveBeenCalledTimes(1);
  });

  it("offers a retry instead of a dead end when the ops read failed", () => {
    const onRetry = vi.fn();
    const { container } = render(<OpsWorkspace machine="m" events={[]} onRetry={onRetry} />);
    const unwired = container.querySelector('[data-ops-unwired="true"]') as HTMLElement;
    const retry = unwired.querySelector("button") as HTMLButtonElement;
    expect(retry.textContent).toBe("Retry");
    fireEvent.click(retry);
    expect(onRetry).toHaveBeenCalledTimes(1);
  });

  it("exposes gaps, source_states and next verbatim", () => {
    const { container } = render(<OpsWorkspace machine="m" events={[]} wired
      gaps={[{ lost: 4, reason: "relay buffer dropped" }]}
      sourceStates={{ device: "up", relay: "down" }} lastSeenMs={1_735_000_000_000}
      next="device:1:boot:42" more />);
    expect(container.querySelector('[data-gaps="1"]')?.textContent).toContain("relay buffer dropped");
    // relay is out of O1: in local mode there is no relay, so relay:"down" beside a live device
    // source must not draw a permanent "relay lost" banner.
    expect(container.querySelector('[data-banner-key="relay-lost"]')).toBeNull();
    const { container: lost } = render(<OpsWorkspace machine="m" events={[]} wired
      sourceStates={{ device: "down", relay: "down" }} />);
    expect(lost.querySelector('[data-banner-key="relay-lost"]')).not.toBeNull();
    const tail = container.querySelector(".ops-tail");
    expect(tail).toBeNull(); // no timeline rows, but the cursor slot still exists on the unwired-free branch
    const { container: c2 } = render(<OpsWorkspace machine="m" events={TEN_CARDS} wired next="cursor-9" more />);
    expect(c2.querySelector(".ops-tail")).toHaveAttribute("data-next", "cursor-9");
    expect(c2.querySelector(".ops-tail")?.textContent).toContain("more available from cursor-9");
  });

  it("prints the relay banner's last-known time on the console's clock, labelled with its zone", () => {
    // The wire timestamp is UTC; the page used to slice it into an HH:MM:SS that looked exactly
    // like the console's local clock, with no zone label (audit X3). Do not mutate process.env.TZ
    // to force a non-UTC zone: V8 caches the process zone, so the mutation is silently ineffective
    // in some workers and on some platforms, and this test then passed or failed by environment.
    // Stub the zone instead: +02:00 is fixed here, so the expected reading is a literal that
    // differs from the UTC slice on every machine, UTC runtimes included.
    const at = Date.UTC(2025, 0, 1, 14, 1, 58);
    vi.spyOn(Date.prototype, "getTimezoneOffset").mockReturnValue(-120);
    vi.spyOn(Date.prototype, "getHours").mockImplementation(function (this: Date) {
      return (this.getUTCHours() + 2) % 24;
    });
    vi.spyOn(Date.prototype, "getMinutes").mockImplementation(function (this: Date) {
      return this.getUTCMinutes();
    });
    vi.spyOn(Date.prototype, "getSeconds").mockImplementation(function (this: Date) {
      return this.getUTCSeconds();
    });
    // The relay-lost banner belongs to a down device source (relay is out of O1), so the
    // fixture that draws it is device:"down", relay:"down".
    const { container } = render(<OpsWorkspace machine="m" events={[]} wired
      sourceStates={{ device: "down", relay: "down" }} lastSeenMs={at} />);
    const banner = container.querySelector('[data-banner-key="relay-lost"]');
    expect(banner?.textContent).toContain("Last known view from 16:01:58 local");
    // The bare UTC slice is exactly the defect, and with the zone fixed it must be absent.
    expect(banner?.textContent).not.toContain("14:01:58");
  });

  it("keeps takeover inert until wired, then forwards the fixed request shape", () => {
    const onTakeover = vi.fn();
    const browser = makeOpsEvent("browser", { frame_id: "frame31" });
    const { container, unmount } = render(<OpsWorkspace machine="m" events={[browser]} />);
    expect(container.querySelector(".ops-takeover-btn")).toBeNull();
    unmount();
    const { container: wired } = render(<OpsWorkspace machine="m" events={[browser]} wired onTakeover={onTakeover} />);
    fireEvent.click(wired.querySelector(".ops-card-toggle") as HTMLElement);
    const button = wired.querySelector(".ops-takeover-btn") as HTMLButtonElement;
    expect(button).not.toBeNull();
    expect(button.disabled).toBe(false);
    fireEvent.click(button);
    expect(onTakeover).toHaveBeenCalledWith({ target: "frame31", lease_ms: 30_000 });
  });

  it("uses the specified Activity/Steps/Terminal/Machine details app bar and one drawer", () => {
    const { container } = render(<OpsWorkspace machine="m" events={TEN_CARDS} wired />);
    const labels = [...container.querySelectorAll(".ops-appbar button")].map((button) => button.textContent);
    expect(labels).toEqual(["Activity", "Steps", "Terminal", "Machine details"]);
    fireEvent.click(container.querySelector('[data-appbar="machine-details"]') as HTMLElement);
    expect(document.querySelectorAll("#ops-machine-details")).toHaveLength(1);
    // At most one current marker per navigation landmark: the drawer must not add a second.
    for (const nav of document.querySelectorAll("nav")) {
      expect(nav.querySelectorAll("[aria-current]").length).toBeLessThanOrEqual(1);
    }
  });

  it("escapes the sheet after opening a card frame", () => {
    const { container } = render(<OpsWorkspace machine="m" events={TEN_CARDS} wired />);
    fireEvent.click(container.querySelector(".ops-frame-link") as HTMLElement);
    expect(container.querySelector(".ops-artifact-sheet")).toHaveAttribute("data-open", "true");
    fireEvent.keyDown(window, { key: "Escape" });
    expect(container.querySelector(".ops-artifact-sheet")).toHaveAttribute("data-open", "false");
    expect(container.querySelector('[data-mode="replay"]')).toBeDisabled();
    expect(document.querySelectorAll("[aria-live]")).toHaveLength(1);
  });

  it("offers only the stream mode it can honour (O6)", () => {
    const { container } = render(<OpsWorkspace machine="m" events={TEN_CARDS} wired />);
    const paused = container.querySelector('[data-mode="paused"]') as HTMLButtonElement;
    const replay = container.querySelector('[data-mode="replay"]') as HTMLButtonElement;
    for (const button of [paused, replay]) {
      expect(button).toBeDisabled();
      expect(button).toHaveAttribute("title", "Not available yet");
    }
    fireEvent.click(paused);
    fireEvent.click(replay);
    expect(container.querySelector('[data-mode="live"]')).toHaveAttribute("aria-pressed", "true");
    expect(container.textContent).not.toContain("Paused · new steps waiting");
  });

  it("humanizes filter buttons while keeping the raw wire key as the value (O3)", () => {
    const { container } = render(<OpsWorkspace machine="m" events={TEN_CARDS} wired />);
    const label = (key: string) => container.querySelector(`[data-filter-value="${key}"]`)?.textContent;
    expect(label("all")).toBe("All");
    expect(label("agent_step")).toBe("Steps");
    expect(label("screenshot")).toBe("Screenshots");
    expect(label("file_diff")).toBe("File changes");
    expect(label("screen_op")).toBe("Screen actions");
    expect(label("file_op")).toBe("File actions");
    expect(label("release_ci")).toBe("Release/CI");
    expect(label("approval")).toBe("Approvals");
    expect(label("decision")).toBe("Decisions");
    // The raw key stays the machine-readable value; it is never the visible label.
    expect(screen.queryByRole("button", { name: "agent_step" })).toBeNull();
  });

  it("names the device source, not the relay, when it stops sending (O7)", () => {
    const at = Date.UTC(2026, 11, 7, 0, 59, 19);
    const { container } = render(<OpsWorkspace machine="m" events={[]} wired
      sourceStates={{ device: "down", relay: "down" }} lastSeenMs={at} />);
    const banner = container.querySelector('[data-banner-key="relay-lost"]') as HTMLElement;
    expect(banner).not.toBeNull();
    expect(banner.textContent).toContain("The machine stopped sending. Last known view from");
    expect(banner.textContent).not.toContain("Live relay lost");
    // X3: the time carries its zone, so it cannot be read as the other clock.
    expect(banner.textContent).toMatch(/\d{2}:\d{2}:\d{2} (UTC|local)/);
  });

  it("shows the real count and never claims the cap was hit when it was not (O8/O9)", () => {
    const events = [
      makeOpsEvent("terminal", { id: "a", session: undefined }),
      makeOpsEvent("file_op", { id: "b", session: undefined })
    ];
    const counts = { sessions: 1, txns: 1, calls: 2, steps: 2, cap: 200 };
    const { container } = render(<OpsWorkspace machine="m" events={events} wired counts={counts} />);
    const group = container.querySelector('[data-group="session"]') as HTMLElement;
    expect(group.textContent).toContain("Unassigned · machine scope · 2 events");
    expect(group.textContent).not.toContain("200");
    const tail = container.querySelector(".ops-tail") as HTMLElement;
    expect(tail.textContent).toContain("Showing newest 2 steps");
    expect(tail.textContent).not.toContain("older not retained");
  });

  it("clears filters from the toolbar and closes the drawer like a disclosure (O16/O18)", () => {
    const { container } = render(<OpsWorkspace machine="m" events={TEN_CARDS} wired />);
    // O16: clearing is not a rail destination any more.
    expect(container.querySelector('[data-ops-nav="clear"]')).toBeNull();
    const clear = container.querySelector(".ops-filter-clear") as HTMLButtonElement;
    expect(clear).not.toBeNull();
    expect(clear.disabled).toBe(true); // nothing to clear while "All" is active
    fireEvent.click(container.querySelector('[data-filter-value="terminal"]') as HTMLElement);
    expect(container.querySelector(".ops-workspace")).toHaveAttribute("data-filter", "terminal");
    expect(clear.disabled).toBe(false);
    fireEvent.click(clear);
    expect(container.querySelector(".ops-workspace")).toHaveAttribute("data-filter", "all");

    // O18: a real Close button, focus moved into the drawer, Escape closes it and returns focus.
    const trigger = container.querySelector('[data-ops-nav="machine-details"]') as HTMLElement;
    fireEvent.click(trigger);
    const close = document.querySelector(".ops-machine-drawer-close") as HTMLElement;
    expect(close).not.toBeNull();
    expect(document.activeElement).toBe(close);
    fireEvent.keyDown(window, { key: "Escape" });
    expect(document.querySelector("#ops-machine-details")).toBeNull();
    expect(document.activeElement).toBe(trigger);
  });
});
