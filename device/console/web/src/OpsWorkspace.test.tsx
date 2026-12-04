import { describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen, within } from "@testing-library/react";
import { OpsWorkspace } from "./OpsWorkspace";
import { makeOpsEvent, TEN_CARDS } from "./opsFixture";

describe("OpsWorkspace — one workspace, one source of truth", () => {
  it("renders all 10 card types with exactly one aria-current in the document", () => {
    const { container } = render(<OpsWorkspace machine="DESKTOP-9VH92BJ" session="7f3a" run="4c1e" events={TEN_CARDS} />);
    for (const card of TEN_CARDS) {
      expect(container.querySelector(`article[data-ui-card="${card.ui_card}"]`)).not.toBeNull();
    }
    const current = document.querySelectorAll('[aria-current="page"]');
    expect(current).toHaveLength(1);
    expect(current[0]).toHaveAttribute("data-ops-nav", "ops");
  });

  it("names device, session and run once each in the status bar", () => {
    render(<OpsWorkspace machine="DESKTOP-9VH92BJ" session="7f3a" run="4c1e" events={TEN_CARDS} />);
    const status = screen.getByRole("banner", { name: "Ops status" });
    expect(within(status).getByText("DESKTOP-9VH92BJ")).toBeInTheDocument();
    expect(within(status).getAllByText("7f3a")).toHaveLength(1);
    expect(within(status).getAllByText("4c1e")).toHaveLength(1);
    expect(status.querySelectorAll(".ops-status-machine")).toHaveLength(1);
  });

  it("keeps version in one place (Machine details) and Machine in one entry", () => {
    render(<OpsWorkspace machine="DESKTOP-9VH92BJ" version="2.0.40" events={TEN_CARDS} />);
    expect(screen.queryByText("Version 2.0.40")).toBeNull();
    expect(document.querySelectorAll('[data-ops-nav="machine-details"]')).toHaveLength(1);
    fireEvent.click(screen.getByRole("button", { name: /Machine details/ }));
    expect(screen.getAllByText("Version 2.0.40")).toHaveLength(1);
    expect(document.querySelector("#ops-machine-details")).not.toBeNull();
  });

  it("separates status facts from real action items", () => {
    const approval = makeOpsEvent("approval", { request_id: "req-812", scope: undefined });
    render(<OpsWorkspace machine="m" events={[approval]} />);
    expect(screen.queryByText(/Needs your attention/i)).toBeNull();
    expect(screen.getByText("1 action item")).toBeInTheDocument();
  });

  it("writes a real receipt for allow / deny / cancel", () => {
    for (const decision of ["allow", "deny", "cancel"] as const) {
      const approval = makeOpsEvent("approval", { request_id: "req-1", scope: undefined });
      const onDecision = vi.fn();
      const { container, unmount } = render(
        <OpsWorkspace machine="m" events={[approval]} onDecision={onDecision} />
      );
      fireEvent.click(container.querySelector(".ops-card-toggle") as HTMLElement);
      fireEvent.click(container.querySelector(`[data-decision="${decision}"]`) as HTMLElement);
      expect(onDecision).toHaveBeenCalledWith("req-1", decision);
      const receipt = container.querySelector(".ops-interactive-receipt") as HTMLElement;
      expect(receipt).not.toBeNull();
      expect(receipt).toHaveAttribute("data-decision", decision);
      expect(receipt.textContent).toContain("audit");
      expect(container.querySelector(".ops-interactive-actions")).toBeNull();
      unmount();
    }
  });

  it("has one aria-live region and a sane focus order", () => {
    const { container } = render(<OpsWorkspace machine="m" events={TEN_CARDS} />);
    expect(document.querySelectorAll("[aria-live]")).toHaveLength(1);
    expect(container.querySelector("main")).toHaveAttribute("tabindex", "-1");
    const focusable = [...container.querySelectorAll<HTMLElement>("button, a[href], [tabindex]")];
    expect(focusable.length).toBeGreaterThan(10);
    focusable[0].focus();
    expect(document.activeElement).toBe(focusable[0]);
  });

  it("routes empty states through the closed 7-key kit", () => {
    const { container } = render(<OpsWorkspace machine="m" events={[]} counts={{ sessions: 1, txns: 0, calls: 0, steps: 0 }} />);
    expect(container.querySelector('[data-empty-key="E1"]')).not.toBeNull();
    const { container: noSession } = render(<OpsWorkspace machine="m" events={[]} />);
    expect(noSession.querySelector('[data-empty-key="E7"]')).not.toBeNull();
  });

  it("escapes the artifact sheet and updates mode without a second live region", () => {
    const { container } = render(<OpsWorkspace machine="m" events={TEN_CARDS} />);
    fireEvent.click(container.querySelector(".ops-appbar button:nth-child(3)") as HTMLElement);
    expect(container.querySelector(".ops-artifact-sheet")).toHaveAttribute("data-open", "true");
    fireEvent.keyDown(window, { key: "Escape" });
    expect(container.querySelector(".ops-artifact-sheet")).toHaveAttribute("data-open", "false");
    fireEvent.click(container.querySelector('[data-mode="replay"]') as HTMLElement);
    expect(container.querySelector('[data-mode="replay"]')).toHaveAttribute("aria-pressed", "true");
    expect(document.querySelectorAll("[aria-live]")).toHaveLength(1);
  });
});
