import { afterEach, describe, expect, it, vi } from "vitest";
import { fireEvent, render } from "@testing-library/react";
import { clearOpsStream, setOpsStream } from "./opsFlag";
import { OpsWorkspace } from "./OpsWorkspace";
import { TEN_CARDS } from "./opsFixture";
import type { OpsReceipt } from "./opsTypes";

const events = TEN_CARDS;
const browserEvent = events.find((event) => event.ui_card === "browser")!;
const receiptKey = browserEvent.request_id ?? browserEvent.id;
const receipt: OpsReceipt = { value: "allow", by: "operator", at_ms: 1_735_000_000_000, audit: "#42" };
const toggleBrowser = (container: HTMLElement) =>
  fireEvent.click(container.querySelector('[data-ui-card="browser"] .ops-card-toggle') as HTMLElement);

afterEach(() => clearOpsStream());

describe("M1 mounting behind SUMMRISE_OPS_STREAM", () => {
  it("keeps the off path byte-identical: none of the four components mount", () => {
    clearOpsStream();
    const { container } = render(<OpsWorkspace machine="m" events={events} wired />);
    expect(container.querySelector("[data-viewport-state]")).toBeNull();
    expect(container.querySelector("[data-anchor-status]")).toBeNull();
    expect(container.querySelector("[data-frame-status]")).toBeNull();
    expect(container.querySelector(".ops-takeover-card")).toBeNull();
    expect(container.querySelector(".ops-frame-link")).not.toBeNull();
    toggleBrowser(container);
    expect(container.querySelector('[data-takeover-seam="true"]')).not.toBeNull();
  });

  it("mounts viewport, frame anchor and an inert takeover when the flag is local but no backend exists", () => {
    setOpsStream("local");
    const { container } = render(<OpsWorkspace machine="m" events={events} wired />);
    const viewport = container.querySelector("[data-viewport-state]") as HTMLElement;
    expect(viewport).not.toBeNull();
    expect(viewport.getAttribute("data-viewport-state")).toBe("not-wired");
    expect(viewport.textContent).toContain("No live view in this build");
    expect(container.querySelector("[data-frame-status]")).not.toBeNull();
    toggleBrowser(container);
    const takeover = container.querySelector(".ops-takeover-card") as HTMLElement;
    expect(takeover).not.toBeNull();
    expect(takeover.getAttribute("data-wired")).toBe("false");
    expect((container.querySelector(".ops-takeover-btn") as HTMLButtonElement).disabled).toBe(true);
    expect(container.querySelector(".ops-interactive-receipt")).toBeNull();
    expect(container.textContent).toContain("not available in this build");
  });

  it("binds the takeover card only to a real backend receipt and callback", () => {
    setOpsStream("local");
    const onTakeover = vi.fn();
    const { container } = render(<OpsWorkspace machine="m" events={events} wired
      onTakeover={onTakeover} receipts={{ [receiptKey]: receipt }} />);
    toggleBrowser(container);
    const shown = container.querySelector(".ops-interactive-receipt") as HTMLElement;
    expect(shown).not.toBeNull();
    expect(shown.getAttribute("data-audit")).toBe("#42");
    expect(shown.textContent).toContain("Allowed by operator");
    expect(onTakeover).not.toHaveBeenCalled();
  });

  it("forwards only a real takeover request when a backend callback exists and no receipt is claimed", () => {
    setOpsStream("local");
    const onTakeover = vi.fn();
    const { container } = render(<OpsWorkspace machine="m" events={events} wired onTakeover={onTakeover} />);
    toggleBrowser(container);
    const button = container.querySelector(".ops-takeover-btn") as HTMLButtonElement;
    expect(button.disabled).toBe(false);
    fireEvent.click(button);
    expect(onTakeover).toHaveBeenCalledWith({ target: browserEvent.frame_id });
    expect(container.querySelector(".ops-interactive-receipt")).toBeNull();
    expect(container.textContent).toContain("The decision has not been confirmed yet.");
  });
});
