import { describe, expect, it } from "vitest";
import type { CatalogueTool } from "./useToolCatalogue";
import { toolsReadState } from "./toolsRead";

function tool(name: string): CatalogueTool {
  return {
    name,
    destructive: null,
    capability: name.split(".")[0],
    source: "builtin"
  };
}

const TOOLS = [tool("files.read"), tool("terminal.create")];

describe("toolsReadState", () => {
  it("is reading while the empty registry read is on the wire", () => {
    expect(toolsReadState({ tools: [], loading: true, error: null })).toBe("reading");
  });

  it("is failed when the read did not answer and left no list", () => {
    expect(
      toolsReadState({ tools: [], loading: false, error: "the registry read failed" })
    ).toBe("failed");
  });

  it("is ready once a list is in hand, even while a refresh is in flight", () => {
    expect(toolsReadState({ tools: TOOLS, loading: true, error: null })).toBe("ready");
  });

  it("is ready for the fallback list a failed read keeps, with error set", () => {
    // The fallback names are a list in hand: the failure is a notice over them, never an empty
    // catalogue.
    expect(
      toolsReadState({ tools: TOOLS, loading: false, error: "the registry answered no tools" })
    ).toBe("ready");
  });

  it("is ready when the registry answered with tools", () => {
    expect(toolsReadState({ tools: TOOLS, loading: false, error: null })).toBe("ready");
  });
});
