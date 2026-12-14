import { describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import { clockTimeSeconds } from "./format";
import { TakeoverActions } from "./TakeoverActions";
import type { OpsReceipt, OpsTakeoverRequest } from "./opsTypes";

const REQUEST: OpsTakeoverRequest = { target: "session-7f3a", lease_ms: 30_000 };
const START = 1_735_000_000_000;

describe("TakeoverActions — real receipts only, no re-auth", () => {
  it("stays inert when the takeover seam is not wired", () => {
    const { container } = render(<TakeoverActions request={REQUEST} />);
    const button = screen.getByRole("button", { name: "Take over" }) as HTMLButtonElement;
    expect(button).toBeDisabled();
    expect(screen.getByText(/Browser takeover is not available in this build/)).toBeInTheDocument();
    expect(container.querySelector("input")).toBeNull();
    expect(screen.getByText(/your sign-in is reused/)).toBeInTheDocument();
  });

  it("shortens the target id and the lease but keeps the full values addressable", () => {
    const target = "7f3a".repeat(16);
    const { container } = render(<TakeoverActions request={{ target, lease_ms: 30_000 }} />);
    const heading = container.querySelector(".ops-interactive-title") as HTMLElement;
    expect(heading.textContent).toBe("Browser takeover · 7f3a7f3a…");
    expect(heading).toHaveAttribute("title", target);
    const scope = container.querySelector("[data-lease-ms]") as HTMLElement;
    expect(scope).toHaveAttribute("data-lease-ms", "30000");
    expect(scope.textContent).toContain("You keep control for 30 s;");
  });

  it("calls the seam with target, lease and a start timestamp when wired", () => {
    const onTakeover = vi.fn();
    render(<TakeoverActions request={REQUEST} wired onTakeover={onTakeover} nowMs={() => START} />);
    fireEvent.click(screen.getByRole("button", { name: "Take over" }));
    expect(onTakeover).toHaveBeenCalledWith({ request: REQUEST, startedAtMs: START });
  });

  it("shows receipt pending after a click instead of claiming control", () => {
    render(<TakeoverActions request={REQUEST} wired onTakeover={vi.fn()} nowMs={() => START} />);
    fireEvent.click(screen.getByRole("button", { name: "Take over" }));
    expect(screen.getByText("The decision has not been confirmed yet.")).toBeInTheDocument();
    expect(screen.queryByText("You control the browser")).toBeNull();
  });

  it("shows a real audited receipt and a timed switch under 300 ms only when supplied", () => {
    const receipt: OpsReceipt = { value: "allow", by: "operator", at_ms: START + 142, audit: "#812" };
    const onRelease = vi.fn();
    const { container } = render(
      <TakeoverActions request={REQUEST} wired receipt={receipt} onRelease={onRelease} nowMs={() => START} />
    );
    expect(screen.getByText("You control the browser")).toBeInTheDocument();
    expect(screen.getByText(/Allowed by operator/)).toBeInTheDocument();
    // The receipt's time is the console's clock, not a UTC slice shown as local (audit X3).
    expect(screen.getByText(/Allowed by operator/).textContent).toContain(clockTimeSeconds(receipt.at_ms));
    expect(container.querySelector('[data-audit="#812"]')).not.toBeNull();
    expect(container.querySelector("[data-switch-ms]")).toHaveAttribute("data-switch-ms", "142");
    expect(screen.getByText(/switched within 300 ms/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Release" }));
    expect(onRelease).toHaveBeenCalledTimes(1);
  });

  it("reports a slow switch honestly rather than calling it within budget", () => {
    const receipt: OpsReceipt = { value: "allow", by: "operator", at_ms: START + 420, audit: "#813" };
    const { container } = render(
      <TakeoverActions request={REQUEST} wired receipt={receipt} nowMs={() => START} />
    );
    expect(container.querySelector("[data-switch-ms]")).toHaveAttribute("data-switch-ms", "420");
    expect(screen.getByText(/exceeded 300 ms target/)).toBeInTheDocument();
  });

  it("does not claim control for a real deny or cancel receipt", () => {
    const receipt: OpsReceipt = { value: "deny", by: "operator", at_ms: START + 90, audit: "#814" };
    render(<TakeoverActions request={REQUEST} wired receipt={receipt} nowMs={() => START} />);
    expect(screen.getByText("Takeover denied")).toBeInTheDocument();
    expect(screen.queryByText("You control the browser")).toBeNull();
    expect(screen.queryByRole("button", { name: "Release" })).toBeNull();
  });

  it("never fabricates a receipt from a pending callback", () => {
    const { container } = render(<TakeoverActions request={REQUEST} wired onTakeover={vi.fn()} pending />);
    expect(container.querySelector(".ops-interactive-receipt")).toBeNull();
    expect(container.textContent).not.toContain("audit #");
    expect(screen.getByText("The decision has not been confirmed yet.")).toBeInTheDocument();
  });
});
