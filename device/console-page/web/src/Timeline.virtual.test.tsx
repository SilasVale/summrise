// Variable-height virtualization with a stubbed layout engine: jsdom has no real geometry, so the
// test supplies measured heights and asserts the window is derived from them (not row_count * 28).
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import { Timeline } from "./Timeline";
import { groupOpsEvents } from "./opsMerge";
import { makeOpsEvent } from "./opsFixture";

const rows = groupOpsEvents(Array.from({ length: 20 }, (_, i) =>
  makeOpsEvent("terminal", { id: `e${i}`, seq: i, session: "s1", txn: "t1", call: `c${i}` })));

let originalClientHeight: PropertyDescriptor | undefined;

beforeEach(() => {
  originalClientHeight = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "clientHeight");
  Object.defineProperty(HTMLElement.prototype, "clientHeight", { value: 80, configurable: true });
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
    const key = this.dataset.rowKey ?? "";
    const height = key === "e:e3" ? 220 : key === "e:e2" ? 96 : 28;
    return { height, width: 300, top: 0, left: 0, right: 300, bottom: height, x: 0, y: 0, toJSON: () => ({}) } as DOMRect;
  });
  (globalThis as unknown as { ResizeObserver: unknown }).ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
});

afterEach(() => {
  vi.restoreAllMocks();
  if (originalClientHeight) Object.defineProperty(HTMLElement.prototype, "clientHeight", originalClientHeight);
  else delete (HTMLElement.prototype as unknown as Record<string, unknown>).clientHeight;
});

describe("Timeline — measured variable-height windows", () => {
  it("exposes the keyboard scroller as a named group, not an unnamed tab stop", () => {
    // round18/a11y-static-audit.md S2 #1: `aria-label` on a generic div is ignored, so the tab stop
    // announced nothing. The group role gives the instruction a voice.
    const { container } = render(<Timeline rows={rows} expandedIds={new Set()} />);
    const scroller = container.querySelector(".ops-timeline-scroll") as HTMLElement;
    expect(scroller).toHaveAttribute("role", "group");
    expect(screen.getByRole("group", { name: "Timeline rows; use arrow keys to move" })).toBe(scroller);
  });

  it("prints the real step count and names the cap only when it was hit (O8)", () => {
    const { container, unmount } = render(
      <Timeline rows={rows} expandedIds={new Set()} counts={{ sessions: 1, txns: 1, calls: 20, steps: 20 }} />);
    const tail = container.querySelector(".ops-tail") as HTMLElement;
    expect(tail.textContent).toContain("Showing newest 20 steps");
    expect(tail.textContent).not.toContain("older not retained");
    expect(tail).toHaveAttribute("data-cap-reached", "false");
    unmount();
    const { container: capped } = render(
      <Timeline rows={rows} expandedIds={new Set()} capReached
        counts={{ sessions: 1, txns: 1, calls: 20, steps: 20, cap: 50 }} />);
    expect(capped.querySelector(".ops-tail")?.textContent)
      .toContain("the 50-step cap dropped older steps");
  });

  it("counts the Unassigned group's own events instead of printing the cap (O9)", () => {
    const unassigned = groupOpsEvents([
      makeOpsEvent("terminal", { id: "u1", session: undefined }),
      makeOpsEvent("file_op", { id: "u2", session: undefined })
    ]);
    const { container } = render(<Timeline rows={unassigned} expandedIds={new Set()}
      counts={{ sessions: 1, txns: 1, calls: 2, steps: 2, cap: 200 }} />);
    const group = container.querySelector('[data-group="session"]') as HTMLElement;
    expect(group.textContent).toContain("Unassigned · machine scope · 2 events");
    expect(group.textContent).not.toContain("200");
  });

  it("derives the visible window from real row heights, including an expanded card", () => {
    const { container } = render(<Timeline rows={rows} expandedIds={new Set(["e3"])} />);
    const scroller = container.querySelector(".ops-timeline-scroll") as HTMLElement;
    fireEvent.scroll(scroller, { target: { scrollTop: 400 } });

    // e0 is above the measured expanded card and wrapped summary; e3/e6 remain in view.
    expect(container.querySelector('[data-row-key="e:e0"]')).toBeNull();
    expect(container.querySelector('[data-row-key="e:e3"]')).not.toBeNull();
    expect(container.querySelector('[data-row-key="e:e6"]')).not.toBeNull();
    expect(Number(scroller.getAttribute("data-virtual-start"))).toBeGreaterThanOrEqual(4);
    expect(Number(scroller.getAttribute("data-virtual-end"))).toBeLessThan(rows.length);
  });

  it("keeps spacers honest when a summary wraps to a taller measured row", () => {
    const { container } = render(<Timeline rows={rows} expandedIds={new Set()} />);
    const scroller = container.querySelector(".ops-timeline-scroll") as HTMLElement;
    fireEvent.scroll(scroller, { target: { scrollTop: 400 } });
    const [topSpacer, bottomSpacer] = [...scroller.querySelectorAll<HTMLElement>("div[aria-hidden='true']")];
    expect(topSpacer.style.height).not.toBe("0px");
    expect(parseInt(topSpacer.style.height, 10)).toBeGreaterThan(0);
    expect(bottomSpacer).toBeDefined();
    expect(parseInt(bottomSpacer.style.height, 10)).toBeGreaterThan(0);
  });
});
