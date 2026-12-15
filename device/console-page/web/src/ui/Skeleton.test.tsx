import { describe, expect, it } from "vitest";
import { render, screen } from "@testing-library/react";
import { Skeleton } from "./Skeleton";

describe("Skeleton — the loading atom", () => {
  it("announces the read as one named, busy status region", () => {
    render(
      <Skeleton label="Reading the machine list">
        <Skeleton.Row />
      </Skeleton>
    );
    const status = screen.getByRole("status", { name: "Reading the machine list" });
    expect(status).toHaveAttribute("aria-busy", "true");
    expect(status).toHaveClass("skeleton-list");
    // The label is visually hidden text, not a visible sentence where the answer will go.
    expect(screen.getByText("Reading the machine list")).toHaveClass("sr-only");
  });

  it("defaults to the generic loading label", () => {
    render(<Skeleton />);
    expect(screen.getByRole("status", { name: "Loading…" })).toBeInTheDocument();
  });

  it("keeps the caller's layout class on the region", () => {
    render(<Skeleton className="timeline-skeleton" />);
    expect(screen.getByRole("status")).toHaveClass("skeleton-list", "timeline-skeleton");
  });

  it("draws a row as a name bar and a facts bar, hidden from assistive tech", () => {
    const { container } = render(
      <Skeleton>
        <Skeleton.Row />
      </Skeleton>
    );
    const row = container.querySelector(".skeleton-row") as HTMLElement;
    expect(row).toHaveAttribute("aria-hidden", "true");
    expect(row.querySelector(".skeleton-name")).not.toBeNull();
    expect(row.querySelector(".skeleton-line")).not.toBeNull();
  });

  it("draws one bar per text line, and never zero lines", () => {
    const { container, rerender } = render(
      <Skeleton>
        <Skeleton.Text lines={3} />
      </Skeleton>
    );
    expect(container.querySelectorAll(".skeleton-text .skeleton-line")).toHaveLength(3);
    rerender(
      <Skeleton>
        <Skeleton.Text lines={0} />
      </Skeleton>
    );
    expect(container.querySelectorAll(".skeleton-text .skeleton-line")).toHaveLength(1);
  });

  it("draws a block at the caller's exact height", () => {
    const { container } = render(
      <Skeleton>
        <Skeleton.Block height={132} />
      </Skeleton>
    );
    const block = container.querySelector(".skeleton-block") as HTMLElement;
    expect(block).toHaveAttribute("aria-hidden", "true");
    expect(block.style.height).toBe("132px");
  });
});
