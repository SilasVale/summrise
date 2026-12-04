import { describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen, within } from "@testing-library/react";
import { TypedCard, opsDuration } from "./TypedCard";
import { makeOpsEvent, TEN_CARDS } from "./opsFixture";
import { OPS_UI_CARDS, type OpsUiCard } from "./opsTypes";

/** One distinctive expanded field per variant — proves the renderer switch really dispatched. */
const EXPECTED: Record<OpsUiCard, string> = {
  agent_step: "plan item 3",
  browser: "https://example.invalid/installer",
  screenshot: "144 KB",
  terminal: "session-7f3a",
  file_diff: "src/a.rs",
  screen_op: "write",
  file_op: "write",
  release_ci: "ci-812",
  approval: "reported by host",
  decision: "allow"
};

describe("TypedCard — 10 server-derived variants", () => {
  it("has exactly 10 card values and renders one collapsed line for each", () => {
    expect(OPS_UI_CARDS).toHaveLength(10);
    for (const event of TEN_CARDS) {
      const { container, unmount } = render(<TypedCard event={event} />);
      const card = container.querySelector(`article[data-ui-card="${event.ui_card}"]`);
      expect(card).not.toBeNull();
      expect(within(card as HTMLElement).getByText(event.args_summary)).toBeInTheDocument();
      expect(container.querySelector(".ops-card-body")).toBeNull();
      expect(container.querySelector('[aria-current]')).toBeNull();
      unmount();
    }
  });

  it.each(OPS_UI_CARDS)("expands %s to its own typed fields", (card) => {
    const event = makeOpsEvent(card);
    const { container } = render(<TypedCard event={event} />);
    const toggle = container.querySelector(".ops-card-toggle") as HTMLButtonElement;
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(toggle).toHaveAttribute("aria-controls", `ops-card-body-${event.id}`);
    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    const body = container.querySelector(".ops-card-body") as HTMLElement;
    expect(body).not.toBeNull();
    expect(body.textContent).toContain(EXPECTED[card]);
    expect(within(body).getByText(`redacted ${card} result`)).not.toBeNull();
  });

  it("shows a closed error_kind, links and a lifecycle badge only when earned", () => {
    const failed = makeOpsEvent("terminal", { error_kind: "approval_required", lifecycle: "reported" });
    const { container } = render(<TypedCard event={failed} expanded />);
    expect(container.querySelector('[data-error-kind="approval_required"]')).not.toBeNull();
    expect(container.querySelector(".ops-lifecycle")?.textContent).toBe("reported");
    expect(container.querySelector('a[data-link="evidence"]')).not.toBeNull();
  });

  it("uses aria-selected/data-active-frame for the current frame, never aria-current", () => {
    const event = makeOpsEvent("screenshot", { frame: { kind: "screenshot", id: "frame31", seq: 31, ts_ms: 0 } });
    const onOpenFrame = vi.fn();
    const { container } = render(<TypedCard event={event} onOpenFrame={onOpenFrame} activeFrameId="frame31" />);
    const link = container.querySelector(".ops-frame-link") as HTMLButtonElement;
    expect(link).toHaveAttribute("aria-selected", "true");
    expect(link).toHaveAttribute("data-active-frame", "true");
    expect(container.querySelector('[aria-current]')).toBeNull();
    link.click();
    expect(onOpenFrame).toHaveBeenCalledWith(event);
  });

  it("says 'No frame captured' for a decision with no anchor", () => {
    const event = makeOpsEvent("decision", { frame: undefined });
    render(<TypedCard event={event} />);
    expect(screen.getByText("No frame captured")).toBeInTheDocument();
  });

  it("reports running and duration honestly", () => {
    expect(opsDuration(makeOpsEvent("terminal", { status: "running", duration_ms: undefined }))).toBe("running");
    expect(opsDuration(makeOpsEvent("terminal", { status: "ok", duration_ms: 12 }))).toBe("12ms");
    expect(opsDuration(makeOpsEvent("terminal", { status: "ok", duration_ms: 2000 }))).toBe("2s");
  });

  it("is keyboard reachable through the disclosure button", () => {
    const event = makeOpsEvent("agent_step");
    const onToggle = vi.fn();
    render(<TypedCard event={event} onToggle={onToggle} />);
    const toggle = screen.getByRole("button", { expanded: false });
    toggle.focus();
    expect(document.activeElement).toBe(toggle);
    fireEvent.keyDown(toggle, { key: "Enter" });
    toggle.click();
    expect(onToggle).toHaveBeenCalledWith(event.id);
  });
});

describe("TypedCard — dangerous-op confirmation and pending receipt", () => {
  const dangerous = () => makeOpsEvent("approval", {
    request_id: "req-9", scope: "DESKTOP-9VH92BJ · writes ./dist", action: "terminal.ask"
  });

  it("names the requested operation and keeps Allow disabled until it is typed", () => {
    const event = dangerous();
    const onDecision = vi.fn();
    const { container } = render(<TypedCard event={event} expanded onDecision={onDecision} />);
    expect(container.querySelector(".ops-confirm-label")?.textContent).toContain("terminal.ask");
    const allow = container.querySelector('[data-decision="allow"]') as HTMLButtonElement;
    expect(allow.disabled).toBe(true);
    fireEvent.change(screen.getByLabelText("Confirmation"), { target: { value: "terminal.ask " } });
    expect(allow.disabled).toBe(false);
    fireEvent.click(allow);
    expect(onDecision).toHaveBeenCalledWith("req-9", "allow");
  });

  it("never enables Allow on a wrong name, and stays disabled with no name supplied", () => {
    const onDecision = vi.fn();
    const { container } = render(<TypedCard event={dangerous()} expanded onDecision={onDecision} />);
    const allow = container.querySelector('[data-decision="allow"]') as HTMLButtonElement;
    fireEvent.change(screen.getByLabelText("Confirmation"), { target: { value: "something else" } });
    expect(allow.disabled).toBe(true);
    fireEvent.click(allow);
    expect(onDecision).not.toHaveBeenCalled();
    // Deny and Cancel remain available; a wrong confirmation must not trap the operator.
    expect((container.querySelector('[data-decision="deny"]') as HTMLButtonElement).disabled).toBe(false);
    expect((container.querySelector('[data-decision="cancel"]') as HTMLButtonElement).disabled).toBe(false);
  });

  it("renders a pending receipt instead of inventing an audit line", () => {
    const { container } = render(<TypedCard event={dangerous()} expanded decisionPending />);
    expect(container.querySelector('[data-receipt-pending="true"]')).not.toBeNull();
    expect(container.querySelector(".ops-interactive-receipt")).toBeNull();
    expect(container.textContent).not.toContain("#req-9");
  });

  it("keeps the takeover seam inert until a backend is wired", () => {
    const onTakeover = vi.fn();
    const event = makeOpsEvent("browser");
    const { container, unmount } = render(<TypedCard event={event} expanded onTakeover={onTakeover} />);
    const button = container.querySelector(".ops-takeover-btn") as HTMLButtonElement;
    expect(button.disabled).toBe(true);
    fireEvent.click(button);
    expect(onTakeover).not.toHaveBeenCalled();
    unmount();
    const { container: wired } = render(<TypedCard event={event} expanded onTakeover={onTakeover} takeoverWired />);
    fireEvent.click(wired.querySelector(".ops-takeover-btn") as HTMLElement);
    expect(onTakeover).toHaveBeenCalledWith({ target: event.frame_id, lease_ms: 30_000 });
  });
});
