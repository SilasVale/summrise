// THE ORACLE FOR THE TOOL CATALOGUE MIGRATION.
//
// `capabilities.ts`'s grouping metadata and filter now come from wasm (`capability_*` in
// device/console-logic). This file keeps the pre-migration TypeScript verbatim as the oracle and
// asserts the migrated functions answer exactly the same over a matrix. The sorting stays in the
// shell on both sides (ICU collation is a platform service), so this compares everything except
// what neither version decides.
import { describe, expect, it } from "vitest";
import type { LiveTool } from "./api";
import { filterTools, groupByCapability } from "./capabilities";

// ── The pre-migration TypeScript, as the oracle ──────────────────────────────────────────────

const BUILTIN_ORDER = ["terminal", "files", "screen", "browser", "runs", "host", "plugins"];

const JOBS: Record<string, string> = {
  terminal: "Run commands in a real shell.",
  files: "Read, write and create files.",
  screen: "See and capture the machine's screen.",
  browser: "Drive a browser page.",
  runs: "Run a command and keep its result.",
  host: "Read the machine's facts and restart the app.",
  plugins: "Install and supervise plugin tools.",
  state: "Read and set state the AI can resume.",
  memory: "Remember facts across calls.",
  monitor: "Watch a port or path for a change.",
  system: "List and end processes, test a port."
};

function oracleGroupByCapability(tools: LiveTool[]) {
  const groups = new Map<string, LiveTool[]>();
  for (const tool of tools) {
    const name = tool.capability || tool.name.split(".")[0] || "other";
    const list = groups.get(name);
    if (list) list.push(tool);
    else groups.set(name, [tool]);
  }

  const built: any[] = [];
  const plugins: any[] = [];
  for (const [name, list] of groups) {
    const sorted = [...list].sort((left, right) => left.name.localeCompare(right.name));
    const source = sorted[0]?.source ?? "builtin";
    const plugin = source.startsWith("plugin:") ? source.slice("plugin:".length) : null;
    const group = {
      name,
      source,
      plugin,
      description: JOBS[name] ?? (plugin ? `Tools from the ${plugin} plugin.` : `Tools in ${name}.`),
      tools: sorted,
      destructive: sorted.filter((tool) => tool.destructive).length
    };
    if (plugin) plugins.push(group);
    else built.push(group);
  }

  const rank = (name: string) => {
    const at = BUILTIN_ORDER.indexOf(name);
    return at >= 0 ? at : BUILTIN_ORDER.length;
  };
  built.sort((left, right) => rank(left.name) - rank(right.name) || left.name.localeCompare(right.name));
  plugins.sort((left, right) => left.name.localeCompare(right.name));
  return [...built, ...plugins];
}

function oracleFilterTools(tools: LiveTool[], query: string): LiveTool[] {
  const needle = query.trim().toLowerCase();
  if (needle === "") return tools;
  return tools.filter((tool) =>
    `${tool.name} ${tool.description} ${tool.capability}`.toLowerCase().includes(needle)
  );
}

// ── The matrix ─────────────────────────────────────────────────────────────────────────────

const tool = (name: string, capability: string, source = "builtin", destructive = false): LiveTool => ({
  name,
  description: `About ${name}`,
  inputSchema: {},
  capability,
  source,
  destructive
});

const catalogues: LiveTool[][] = [
  [],
  [tool("terminal.exec", "terminal")],
  [
    tool("files.write", "files", "builtin", true),
    tool("files.read", "files"),
    tool("terminal.exec", "terminal"),
    tool("mystery.run", "", "plugin:mystery", true),
    tool("plain", ""),
    tool("runs.list", "", "plugin:"),
    tool("memory.search", "memory", "plugin:memory"),
    tool("zzz.last", "unknown-capability")
  ],
  [
    tool("b.two", "b"),
    tool("a.one", "b", "plugin:shared"),
    tool("c.three", "a")
  ]
];

describe("the wasm tool catalogue matches the pre-migration TypeScript", () => {
  it.each(catalogues.map((tools, index) => [index, tools]))("groupByCapability case %s", (_index, tools) => {
    expect(groupByCapability(tools)).toEqual(oracleGroupByCapability(tools));
  });

  it.each(
    catalogues.flatMap((tools, index) =>
      ["", " ", "read", "FILE", "terminal", "run", "plugin", "undefined", "zzz"].map(
        (query) => [index, query, tools] as const
      )
    )
  )("filterTools case %s query %j", (_index, query, tools) => {
    expect(filterTools(tools, query)).toEqual(oracleFilterTools(tools, query));
  });
});
