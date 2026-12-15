import { describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import { ConnectionState } from "./ConnectionState";

describe("ConnectionState — one verdict, drawn the same way everywhere", () => {
  it("shows the worst fact, not the machine's healthy one", () => {
    render(<ConnectionState machine="online" stream="reconnecting" />);
    expect(screen.getByText("Live updates paused, retrying")).toBeInTheDocument();
    expect(screen.queryByText("Online")).toBeNull();
  });

  it("says an offline machine and a paused stream together", () => {
    render(<ConnectionState machine="offline" stream="reconnecting" />);
    expect(screen.getByText("Offline")).toBeInTheDocument();
    expect(
      screen.getByText("The machine is offline, so live updates are paused until it returns.")
    ).toBeInTheDocument();
  });

  it("is a polite live region when asked, and an assertive one for an error", () => {
    const { rerender } = render(<ConnectionState stream="reconnecting" live />);
    const region = screen.getByRole("status");
    expect(region).toHaveAttribute("aria-live", "polite");
    expect(region).toHaveAttribute("aria-atomic", "true");

    rerender(<ConnectionState stream="closed" live />);
    expect(screen.getByRole("status")).toHaveAttribute("aria-live", "assertive");
  });

  it("is not a live region by default: a badge repeated across rows must not announce", () => {
    const { container } = render(<ConnectionState machine="offline" compact />);
    expect(screen.queryByRole("status")).toBeNull();
    expect(container.querySelector("[data-connection-level]")).toHaveAttribute("data-connection-level", "bad");
  });

  it("offers Retry only when asking again can change the state", () => {
    const onRetry = vi.fn();
    const { rerender } = render(<ConnectionState stream="reconnecting" onRetry={onRetry} />);
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    expect(onRetry).toHaveBeenCalledTimes(1);

    // An offline machine must come back; a button that re-asks the fleet would be a false promise.
    rerender(<ConnectionState machine="offline" onRetry={onRetry} />);
    expect(screen.queryByRole("button", { name: "Retry" })).toBeNull();
  });

  it("carries the label in words and the state in an icon, never colour alone", () => {
    const { container } = render(<ConnectionState stream="stalled" />);
    expect(screen.getByText("Live updates stalled")).toBeInTheDocument();
    const icon = container.querySelector(".connection-state-icon");
    expect(icon).toHaveAttribute("aria-hidden", "true");
    expect(icon?.textContent).toBe("!");
  });

  it("keeps a compact chip short: label visible, sentence as its title and for a screen reader", () => {
    const { container } = render(<ConnectionState machine="unknown" compact />);
    expect(screen.getByText("Reachability unknown")).toBeInTheDocument();
    expect(container.querySelector(".connection-state")?.getAttribute("title")).toContain("last known state");
    expect(container.querySelector(".sr-only")?.textContent).toContain("last known state");
  });

  it("marks a first connection as busy", () => {
    const { container } = render(<ConnectionState stream="reconnecting" streamInitial busy />);
    expect(screen.getByText("Opening live updates")).toBeInTheDocument();
    expect(container.querySelector(".connection-state")).toHaveAttribute("aria-busy", "true");
  });

  it("appends a source's detail to the shared sentence", () => {
    render(<ConnectionState stream="reconnecting" detail="This is the last read." />);
    expect(
      screen.getByText(/The console is reconnecting; live updates are paused until it answers\. This is the last read\./)
    ).toBeInTheDocument();
  });
});
