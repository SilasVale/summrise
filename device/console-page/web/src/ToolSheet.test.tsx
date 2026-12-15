import { render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { CatalogueTool } from "./useToolCatalogue";
import { ToolSheet } from "./ToolSheet";

function tool(overrides: Partial<CatalogueTool> & { name: string }): CatalogueTool {
  return {
    description: "list a directory",
    source: "builtin",
    capability: "files",
    destructive: false,
    ...overrides
  };
}

function draw(overrides: Partial<Parameters<typeof ToolSheet>[0]> = {}) {
  const onClose = vi.fn();
  const view = render(
    <ToolSheet tool={tool({ name: "files.list" })} onClose={onClose} {...overrides} />
  );
  return { ...view, onClose };
}

describe("ToolSheet — one tool's catalogue entry", () => {
  it("shows the name, capability, source, destructive flag and the registry's description", () => {
    draw();

    expect(screen.getByRole("dialog", { name: "files.list" })).toBeInTheDocument();
    expect(screen.getByText("files", { selector: ".tool-meta .mono" })).toBeInTheDocument();
    expect(screen.getByText(/Built-in/)).toBeInTheDocument();
    expect(screen.getByText("Read-only")).toBeInTheDocument();
    expect(screen.getByText("list a directory")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Close" })).toBeInTheDocument();
  });

  it("never draws an empty argument list as 'takes no arguments'", () => {
    // The static `/tools` registry carries no input schema. The sheet says where a client reads
    // it instead of claiming the tool takes no arguments.
    draw();

    expect(screen.queryByText("This tool takes no arguments.")).not.toBeInTheDocument();
    expect(screen.queryByRole("list")).not.toBeInTheDocument();
    const input = screen.getByRole("region", { name: "Input schema" });
    expect(input).toHaveTextContent(
      "The console registry does not carry this tool's input schema; a client reads it from the machine's tools/list."
    );
    expect(screen.queryByText("Required")).not.toBeInTheDocument();
  });

  it("renders the description, but no Try it, Raw JSON or Run control", () => {
    draw();

    expect(screen.getByText("list a directory")).toBeInTheDocument();
    expect(screen.queryByText("Try it")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Raw JSON" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Run" })).not.toBeInTheDocument();
    expect(screen.queryByRole("textbox")).not.toBeInTheDocument();
  });

  it("states a destructive tool and leaves an unread fallback flag unclaimed", () => {
    const { rerender } = draw({ tool: tool({ name: "terminal.write", capability: "terminal", destructive: true }) });
    expect(screen.getByText("Destructive")).toBeInTheDocument();
    expect(screen.queryByText("Read-only")).not.toBeInTheDocument();

    // The fallback list has names only: a missing flag is not "Read-only".
    rerender(
      <ToolSheet
        tool={tool({ name: "terminal.write", capability: "terminal", destructive: null, description: undefined })}
        onClose={vi.fn()}
      />
    );
    expect(screen.queryByText("Read-only")).not.toBeInTheDocument();
    expect(screen.queryByText("Destructive")).not.toBeInTheDocument();
    expect(screen.queryByText("list a directory")).not.toBeInTheDocument();
  });
});
