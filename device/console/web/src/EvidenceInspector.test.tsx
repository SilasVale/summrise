import { fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { EvidenceInspector } from "./EvidenceInspector";

// The inspector is a modal below 1024 px, so jsdom is told the phone query matches.
const originalMatchMedia = window.matchMedia;

beforeEach(() => {
  window.matchMedia = vi.fn((query: string) => ({
    matches: query.includes("max-width: 1023px"),
    media: query,
    onchange: null,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    addListener: vi.fn(),
    removeListener: vi.fn(),
    dispatchEvent: vi.fn()
  })) as unknown as typeof window.matchMedia;
});

afterEach(() => {
  if (originalMatchMedia) window.matchMedia = originalMatchMedia;
  else delete (window as unknown as { matchMedia?: unknown }).matchMedia;
});

function Harness() {
  const [selected, setSelected] = useState<string | null>(null);
  return (
    <>
      <button type="button" onClick={() => setSelected("row-1")}>open evidence</button>
      <EvidenceInspector
        id="evidence"
        selectedKey={selected}
        summary="row 1"
        onClose={() => setSelected(null)}
      >
        <p>detail</p>
      </EvidenceInspector>
    </>
  );
}

describe("EvidenceInspector — the phone modal", () => {
  it("returns focus to the opener when the modal closes", () => {
    // round18/a11y-static-audit.md S2 #3: close/Escape left focus on a removed button, unlike
    // Modal/Sheet, which restore the trigger.
    render(<Harness />);
    const opener = screen.getByRole("button", { name: "open evidence" });
    opener.focus();
    fireEvent.click(opener);

    expect(screen.getByRole("dialog", { name: "Selected activity evidence" })).toBeInTheDocument();
    const close = screen.getByRole("button", { name: "Close evidence" });
    expect(close).toHaveFocus();

    fireEvent.keyDown(close, { key: "Escape" });

    expect(screen.queryByRole("dialog")).toBeNull();
    expect(opener).toHaveFocus();
  });
});
