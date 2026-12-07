import { describe, expect, it, vi } from "vitest";
import { render, screen } from "@testing-library/react";
import { EmptyStateKit, OpsBanner } from "./EmptyStateKit";
import { OPS_BANNER_KEYS, OPS_EMPTY_KEYS, OPS_EMPTY_SPECS } from "./opsTypes";

describe("EmptyStateKit — closed 7-key set (no eighth key)", () => {
  it("declares exactly E1–E7", () => {
    expect(OPS_EMPTY_KEYS).toEqual(["E1", "E2", "E3", "E4", "E5", "E6", "E7"]);
  });

  it.each(OPS_EMPTY_KEYS)("%s renders the exact documented sentence and one action", (key) => {
    const onAction = vi.fn();
    const { container } = render(<EmptyStateKit emptyKey={key} onAction={onAction} />);
    const kit = container.querySelector(`[data-empty-key="${key}"]`) as HTMLElement;
    expect(kit).not.toBeNull();
    expect(kit).toHaveAttribute("data-announce", OPS_EMPTY_SPECS[key].announce);
    expect(screen.getByText(OPS_EMPTY_SPECS[key].message)).toBeInTheDocument();
    const action = screen.getByRole("button", { name: OPS_EMPTY_SPECS[key].action });
    action.click();
    expect(onAction).toHaveBeenCalledWith(key);
    // One hairline icon, one sentence, one action — no decorative grey dot element.
    expect(kit.querySelectorAll("svg")).toHaveLength(1);
    expect(kit.querySelectorAll("button")).toHaveLength(1);
    expect(kit.querySelector(".final-empty")).toBeNull();
    expect(kit.querySelector(".ops-empty-dot")).toBeNull();
  });

  it("uses alert semantics only for the unreadable record", () => {
    const { container: e3 } = render(<EmptyStateKit emptyKey="E3" />);
    expect(e3.querySelector('[data-empty-key="E3"]')).toHaveAttribute("role", "alert");
    const { container: e1 } = render(<EmptyStateKit emptyKey="E1" />);
    expect(e1.querySelector('[data-empty-key="E1"]')).toHaveAttribute("role", "status");
  });

  it("prints the server's real cap in E4 instead of a hardcoded 200 (O10)", () => {
    const { container } = render(<EmptyStateKit emptyKey="E4" cap={500} />);
    const kit = container.querySelector('[data-empty-key="E4"]') as HTMLElement;
    expect(kit.textContent).toContain("Showing newest 500 steps · older not retained");
    // One noun for one quantity: the timeline says "steps", never "records".
    expect(kit.textContent).not.toContain("records");
    expect(kit.textContent).not.toContain("200");
  });

  it("keeps runtime banners distinct from empty states", () => {
    expect(OPS_BANNER_KEYS).toEqual([
      "connecting", "relay-lost", "frame-overrun", "frame-stale", "replay", "ended", "unassigned"
    ]);
    for (const key of OPS_BANNER_KEYS) {
      const { container, unmount } = render(<OpsBanner bannerKey={key} />);
      const banner = container.querySelector(`[data-banner-key="${key}"]`);
      expect(banner).not.toBeNull();
      expect(container.querySelector(".ops-empty")).toBeNull();
      unmount();
    }
    const { container } = render(<OpsBanner bannerKey="relay-lost" />);
    expect(container.querySelector('[data-banner-key="relay-lost"]')).toHaveAttribute("role", "alert");
    expect(screen.getByRole("button", { name: "Reconnect" })).toBeInTheDocument();
  });
});
