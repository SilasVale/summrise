import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { ToolCatalogue } from "./ToolCatalogue";
import {
  FALLBACK_CATALOGUE,
  type CatalogueTool,
  type ToolCatalogueState
} from "./useToolCatalogue";

function tool(overrides: Partial<CatalogueTool> & { name: string }): CatalogueTool {
  return {
    description: "",
    source: "builtin",
    capability: overrides.name.split(".")[0],
    destructive: false,
    ...overrides
  };
}

const TOOLS = [
  tool({ name: "terminal.create", description: "open a shell", destructive: true }),
  tool({ name: "files.list", description: "list a directory" }),
  tool({ name: "files.read", description: "read a file" }),
  tool({ name: "host.facts", description: "read the machine facts" })
];

function state(overrides: Partial<ToolCatalogueState> = {}): ToolCatalogueState {
  return {
    tools: TOOLS,
    source: "registry",
    loading: false,
    error: null,
    retry: vi.fn(),
    ...overrides
  };
}

function draw(
  {
    catalogue = state(),
    tool = null,
    onTool = vi.fn(),
    onBrowser = vi.fn()
  }: {
    catalogue?: ToolCatalogueState;
    tool?: string | null;
    onTool?: (name: string | null) => void;
    onBrowser?: () => void;
  } = {}
) {
  const view = render(
    <ToolCatalogue
      catalogue={catalogue}
      tool={tool}
      onTool={onTool}
      onBrowser={onBrowser}
    />
  );
  return { ...view, onTool, onBrowser };
}

describe("ToolCatalogue", () => {
  it("lists every registry tool by capability, built-ins first, with the description", () => {
    draw();

    expect(screen.getByText("4 tools · 3 capabilities")).toBeInTheDocument();
    const groups = screen.getAllByRole("heading", { level: 3 }).map((heading) => heading.textContent);
    expect(groups).toEqual(["terminal", "files", "host"]);

    expect(screen.getByText("terminal", { selector: ".cap-group-head h3" })).toBeInTheDocument();
    expect(screen.getAllByText("Built-in")).toHaveLength(3);
    const terminal = screen
      .getByRole("heading", { name: "terminal" })
      .closest("section") as HTMLElement;
    expect(terminal).toHaveTextContent("1 tool · 1 can change this machine");
    // A group with no destructive tool says only its count; it never claims "0 can change".
    const files = screen.getByRole("heading", { name: "files" }).closest("section") as HTMLElement;
    expect(files).toHaveTextContent("2 tools");
    expect(files).not.toHaveTextContent("can change this machine");
    // The Destructive chip belongs to the sheet, not to every row.
    expect(screen.queryByText("Destructive")).not.toBeInTheDocument();
  });

  it("filters across name, description and capability, and teaches the clear", () => {
    draw();
    const search = screen.getByLabelText("Search tools");

    fireEvent.change(search, { target: { value: "shell" } });
    expect(screen.getByRole("button", { name: /terminal\.create/ })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /files\.list/ })).not.toBeInTheDocument();

    fireEvent.change(search, { target: { value: "nothing-like-this" } });
    expect(screen.getByText('No tool matches “nothing-like-this”.')).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Clear the search" }));
    expect(screen.getByRole("button", { name: /files\.list/ })).toBeInTheDocument();
  });

  it("opens a tool's sheet from its row and from a deep link", () => {
    const { onTool } = draw();
    fireEvent.click(screen.getByRole("button", { name: /terminal\.create/ }));
    expect(onTool).toHaveBeenCalledWith("terminal.create");

    draw({ tool: "files.read" });
    expect(screen.getByRole("dialog", { name: "files.read" })).toBeInTheDocument();
  });

  it("says a deep-linked tool is not in the catalogue, instead of opening an empty sheet", () => {
    draw({ tool: "gone.tool" });
    expect(screen.getByText("That tool is not on this machine.")).toBeInTheDocument();
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("renders three skeleton rows while the console registry is on the wire", () => {
    draw({ catalogue: state({ tools: [], source: "fallback", loading: true }) });
    expect(screen.getByRole("status", { name: "Reading the tool registry" })).toBeInTheDocument();
    expect(document.querySelectorAll(".skeleton-row")).toHaveLength(3);
    expect(screen.getByText("Reading the console's tool registry…")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /files\.list/ })).not.toBeInTheDocument();
  });

  it("keeps the fallback names beside one failure notice and one Retry", () => {
    const retry = vi.fn();
    draw({
      catalogue: state({
        tools: FALLBACK_CATALOGUE,
        source: "fallback",
        error: "the registry read failed",
        retry
      })
    });

    const notice = screen.getByRole("status");
    expect(notice).toHaveTextContent(
      "The console could not read its tool registry; this is the built-in fallback list."
    );
    // The raw answer is evidence, not the page's sentence.
    expect(notice).toHaveAttribute("title", "the registry read failed");
    expect(screen.getByText("40 tools · 11 capabilities")).toBeInTheDocument();
    // The fallback carries names only: no descriptions and no fabricated destructive count.
    expect(document.querySelectorAll(".tool-description")).toHaveLength(0);
    expect(document.body).not.toHaveTextContent(/can change this machine/);
    expect(screen.queryByText(/0 can change/)).not.toBeInTheDocument();

    const retries = screen.getAllByRole("button", { name: "Retry" });
    expect(retries).toHaveLength(1);
    fireEvent.click(retries[0]);
    expect(retry).toHaveBeenCalledTimes(1);
  });

  it("shows the fallback for an empty registry answer too, with the answer's reason as evidence", () => {
    draw({
      catalogue: state({
        tools: FALLBACK_CATALOGUE,
        source: "fallback",
        error: "the console registry answered no tools"
      })
    });
    expect(screen.getByRole("status")).toHaveAttribute("title", "the console registry answered no tools");
    expect(screen.getByRole("button", { name: /files\.read/ })).toBeInTheDocument();
  });

  it("shows no destructive count when registry flags were unread", () => {
    draw({
      catalogue: state({
        tools: [
          { name: "files.read", destructive: null, capability: "files", source: "builtin" },
          { name: "terminal.write", destructive: null, capability: "terminal", source: "builtin" }
        ]
      })
    });
    expect(screen.getByText("2 tools · 2 capabilities")).toBeInTheDocument();
    expect(document.body).not.toHaveTextContent(/can change this machine/);
  });

  it("keeps the catalogue independent of a machine being offline", () => {
    // O21: the static registry does not depend on the selected machine, so there is no offline
    // catalogue state, no "no tool list" sentence, and no Retry an offline machine cannot use.
    const catalogue = state();
    draw({ catalogue });
    expect(screen.getByRole("button", { name: /files\.read/ })).toBeInTheDocument();
    expect(screen.queryByText(/no tool list from this machine/i)).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Retry" })).toBeNull();
  });
});
