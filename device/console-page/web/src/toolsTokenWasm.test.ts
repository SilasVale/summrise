// THE ORACLE FOR THE TOOLS READ + TOKEN FACT MICRO FACES.
//
// `toolsRead.ts`'s three-state ruling and `tokenFact.ts`'s label/fact naming now come from
// wasm (`tools_read_state_json`, `token_*` in device/console-logic). This file keeps the
// pre-migration TypeScript verbatim as the oracle and asserts the migrated functions answer
// exactly the same over a matrix. What stays at the seam on both sides is only the facts
// handed over: the tool count and read flags, the name table (as a `Map` here, as a record
// across the seam), and the format family's short-id spelling.
import { describe, expect, it } from "vitest";
import type { ToolCatalogueState } from "./useToolCatalogue";
import { toolsReadState, type ToolsReadState } from "./toolsRead";
import { tokenFact, tokenLabel } from "./tokenFact";

// ── The pre-migration TypeScript, as the oracle ──────────────────────────────────────────────

function oracleToolsReadState(live: Pick<ToolCatalogueState, "tools" | "loading" | "error">): ToolsReadState {
  if (live.tools.length > 0) return "ready";
  if (live.loading) return "reading";
  return live.error === null ? "ready" : "failed";
}

function oracleShortId(id: string): string {
  return id.length <= 12 ? id : `${id.slice(0, 12)}…`;
}

function oracleTokenLabel(id: string, names: ReadonlyMap<string, string>): string {
  const name = names.get(id);
  return name != null && name !== "" ? name : oracleShortId(id);
}

function oracleTokenFact(
  line: { token_id?: string | null; caller?: string },
  names: ReadonlyMap<string, string>
): string {
  if (line.token_id) return oracleTokenLabel(line.token_id, names);
  if (line.caller === "console") return "operator session";
  if (line.caller === "client") return "signed grant";
  return "—";
}

// ── The matrix ───────────────────────────────────────────────────────────────────────────────

const readCases: Pick<ToolCatalogueState, "tools" | "loading" | "error">[] = [
  { tools: [], loading: true, error: null },
  { tools: [], loading: true, error: "boom" },
  { tools: [], loading: false, error: null },
  { tools: [], loading: false, error: "the tools read failed" },
  { tools: [], loading: false, error: undefined as unknown as null },
  { tools: [{} as never], loading: true, error: null },
  { tools: [{} as never, {} as never], loading: false, error: "stale but present" }
];

const NAMES = new Map<string, string>([
  ["tok-1", "operator laptop"],
  ["tok-empty", ""],
  ["tok-uni", "laptöp 😀"]
]);

const labelCases: { id: string; names: ReadonlyMap<string, string> }[] = [
  { id: "tok-1", names: NAMES },
  { id: "tok-empty", names: NAMES },
  { id: "tok-uni", names: NAMES },
  { id: "revoked-token-0123456789", names: NAMES },
  { id: "short", names: new Map() },
  { id: "", names: NAMES }
];

const factCases: { line: { token_id?: string | null; caller?: string }; names: ReadonlyMap<string, string> }[] = [
  { line: { token_id: "tok-1", caller: "client" }, names: NAMES },
  { line: { token_id: "revoked-token-0123456789", caller: "console" }, names: NAMES },
  { line: { token_id: null, caller: "console" }, names: NAMES },
  { line: { token_id: "", caller: "client" }, names: NAMES },
  { line: { token_id: null, caller: "operator" }, names: NAMES },
  { line: {}, names: NAMES },
  { line: { token_id: "tok-empty" }, names: NAMES }
];

describe("the wasm micro faces match the pre-migration TypeScript", () => {
  it.each(readCases.map((live, index) => [index, live] as const))("toolsReadState case %s", (_index, live) => {
    expect(toolsReadState(live)).toBe(oracleToolsReadState(live));
  });

  it.each(labelCases.map((scenario, index) => [index, scenario] as const))("tokenLabel case %s", (_index, scenario) => {
    expect(tokenLabel(scenario.id, scenario.names)).toBe(oracleTokenLabel(scenario.id, scenario.names));
  });

  it.each(factCases.map((scenario, index) => [index, scenario] as const))("tokenFact case %s", (_index, scenario) => {
    expect(tokenFact(scenario.line as never, scenario.names)).toBe(oracleTokenFact(scenario.line, scenario.names));
  });
});
