import { render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { Grant } from "./terminal";
import {
  TerminalLoading,
  TerminalModuleBoundary,
  TerminalWorkspaceLazy
} from "./TerminalWorkspaceLazy";

// The workspace itself is 3,000 lines of terminal behaviour with its own suite; this file is the
// boundary: that the lazy import still forwards the page's props, and that both non-arrival states
// say something instead of drawing an empty panel.
vi.mock("./TerminalWorkspace", () => ({
  TerminalWorkspace: ({ deviceName }: { deviceName?: string }) => (
    <div data-testid="terminal-stub">{deviceName}</div>
  )
}));

const grant = { deviceId: "device-a" } as Grant;

describe("the terminal's lazy boundary", () => {
  it("draws the workspace with the page's props once its module arrives", async () => {
    render(<TerminalWorkspaceLazy grant={grant} deviceName="workshop" />);
    expect(await screen.findByTestId("terminal-stub")).toHaveTextContent("workshop");
  });

  it("announces that the terminal is loading", () => {
    render(<TerminalLoading />);
    expect(screen.getByRole("status")).toHaveTextContent("Loading the terminal…");
  });

  it("turns a module that never arrived into a sentence, a detail and a reload", () => {
    const logged = vi.spyOn(console, "error").mockImplementation(() => {});
    const Never = () => {
      throw new Error("Failed to fetch dynamically imported module");
    };
    render(
      <TerminalModuleBoundary>
        <Never />
      </TerminalModuleBoundary>
    );
    const alert = screen.getByRole("alert");
    expect(alert).toHaveTextContent("The terminal could not be loaded. The rest of the console still works.");
    expect(alert).toHaveTextContent("Failed to fetch dynamically imported module");
    expect(screen.getByRole("button", { name: "Reload" })).toBeInTheDocument();
    // The boundary reports to the browser console for a bug report; the panel is the operator's half.
    expect(logged).toHaveBeenCalled();
    logged.mockRestore();
  });
});
