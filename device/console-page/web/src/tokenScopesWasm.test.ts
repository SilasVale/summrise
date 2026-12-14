// THE ORACLE FOR THE TOKEN SCOPES MIGRATION.
//
// `tokenScopes.ts`'s scope decision, Scope-cell words and registry merge now come from wasm
// (`token_*` in device/console-logic). This file keeps the pre-migration TypeScript verbatim as
// the oracle and asserts the migrated functions answer exactly the same over a matrix. Two
// spellings stay at the seam on both sides, as they did before the migration: `shortId` is the
// format family's cut (replicated here as the pre-migration JS `slice`), and the merge's
// `localeCompare` tie-break is ICU collation — the oracle sorts with it in one pass, the
// migrated code stable-re-sorts Rust's primary order with it, and this file pins that the two
// orders agree, collate-equal distinct ids included.
import { describe, expect, it } from "vitest";
import type { Device, TokenKind, TokenMeta } from "./api";
import { mergeTokenRows, scopeLabel, tokenScope, type TokenScope } from "./tokenScopes";

// ── The pre-migration TypeScript, as the oracle ──────────────────────────────────────────────

function oracleShortId(id: string): string {
  return id.length <= 12 ? id : `${id.slice(0, 12)}…`;
}

function oracleTokenScope(
  entry: Pick<TokenMeta, "kind" | "device_id" | "device_ids">
): TokenScope {
  if (entry.kind === "device" || entry.kind === "fleet") return entry.kind;
  if ((entry.device_ids?.length ?? 0) > 0) return "fleet";
  if (entry.device_id) return "device";
  return "unknown";
}

function oracleScopeLabel(
  entry: Pick<TokenMeta, "kind" | "device_id" | "device_ids">,
  machines: readonly Pick<Device, "id" | "name">[] = [],
  currentDeviceId: string | null = null
): { door: string; label: string; title: string } {
  const kind = oracleTokenScope(entry);
  if (kind === "fleet") {
    const ids = entry.device_ids ?? [];
    const names = ids.map(
      (id) => machines.find((machine) => machine.id === id)?.name || oracleShortId(id)
    );
    const shown = names.slice(0, 3);
    const more = names.length - shown.length;
    return {
      door: "fleet · /mcp/all",
      label:
        names.length === 0
          ? "no machines recorded"
          : `${shown.join(", ")}${more > 0 ? ` and ${more} more` : ""}`,
      title:
        `This token is accepted at /mcp/all. Covers ${names.length} machine${names.length === 1 ? "" : "s"}: ${names.join(", ")}. ` +
        "It reaches only the machines recorded on it; a machine enrolled after it was minted is not covered."
    };
  }
  if (kind === "unknown") {
    return {
      door: "unknown · endpoint not recorded",
      label: "scope not recorded",
      title:
        "This record carries neither a token kind nor a device, so the page cannot name the endpoint it opens."
    };
  }
  if (!entry.device_id) {
    return {
      door: "device · endpoint not recorded",
      label: "machine not recorded",
      title:
        "This record says it is a device token but names no machine, so the page cannot name the URL it opens."
    };
  }
  const door = `device · /mcp/${oracleShortId(entry.device_id)}`;
  if (entry.device_id === currentDeviceId) {
    return {
      door,
      label: "this machine",
      title: `This token is accepted at /mcp/${entry.device_id}. Minted for the machine this sheet was opened on.`
    };
  }
  const machine = machines.find((candidate) => candidate.id === entry.device_id);
  const named = machine?.name || oracleShortId(entry.device_id);
  return {
    door,
    label: named,
    title: `This token is accepted at /mcp/${entry.device_id}. Minted for ${named}.`
  };
}

function oracleMergeTokenRows(...sources: readonly TokenMeta[][]): TokenMeta[] {
  const byId = new Map<string, TokenMeta>();
  for (const source of sources) {
    for (const entry of source) {
      if (!byId.has(entry.id)) byId.set(entry.id, entry);
    }
  }
  return [...byId.values()].sort(
    (left, right) => right.created_at_ms - left.created_at_ms || left.id.localeCompare(right.id)
  );
}

// ── The matrix ───────────────────────────────────────────────────────────────────────────────

type ScopeEntry = Pick<TokenMeta, "kind" | "device_id" | "device_ids">;

const MACHINES: Pick<Device, "id" | "name">[] = [
  { id: "device-1", name: "workshop" },
  { id: "device-2", name: "attic" },
  { id: "device-3", name: "" },
  { id: "device-4", name: null as unknown as string }
];

const scopeEntries: ScopeEntry[] = [
  { device_id: "device-1" },
  { kind: "device", device_id: "device-2" },
  { kind: "fleet", device_id: "device-1", device_ids: ["device-2"] },
  { device_id: "", device_ids: ["device-1", "device-2"] },
  { device_id: "device-1", device_ids: [] },
  { device_id: "device-1", device_ids: ["device-2"] },
  { kind: "other" as TokenKind, device_id: "device-1" },
  { kind: "other" as TokenKind, device_id: "", device_ids: [] },
  { kind: "device", device_id: "" },
  { kind: "fleet", device_id: "" },
  { kind: "fleet", device_id: "device-1" },
  { device_id: "" },
  { device_id: "", device_ids: ["device-1", "device-2", "device-3", "device-4", "device-5"] },
  { device_id: "", device_ids: ["device-1", "device-1", "device-3"] },
  { device_id: "device-3" },
  { device_id: "device-4" },
  { device_id: "retired-device-0123456789" },
  { device_id: "0123456789ab" },
  { device_id: "0123456789abc" },
  { device_id: "😀".repeat(7) }
];

const machineSets: readonly Pick<Device, "id" | "name">[][] = [MACHINES, [], MACHINES.slice(0, 2)];
const currents: (string | null)[] = [null, "device-1", "device-2", "retired-device-0123456789"];

function token(overrides: Partial<TokenMeta> = {}): TokenMeta {
  return {
    id: "tok",
    name: "laptop",
    device_id: "device-1",
    tools: ["files.read"],
    allow_destructive: false,
    created_at_ms: 1_000,
    ...overrides
  };
}

const mergeCases: TokenMeta[][][] = [
  [],
  [[]],
  [[], []],
  [[token({ id: "b", created_at_ms: 1 }), token({ id: "a", created_at_ms: 3 }), token({ id: "c", created_at_ms: 2 })]],
  // A record both sources carry appears once, keeping the first source's copy.
  [
    [token({ id: "same", name: "from read", created_at_ms: 5 })],
    [token({ id: "same", name: "from create", created_at_ms: 5 }), token({ id: "new", created_at_ms: 9 })]
  ],
  // A duplicate inside one source also keeps its first copy.
  [[token({ id: "x", name: "first", created_at_ms: 1 }), token({ id: "x", name: "second", created_at_ms: 2 })]],
  // One creation millisecond: the localeCompare tie-break alone decides.
  [
    [token({ id: "b", created_at_ms: 5_000 }), token({ id: "A", created_at_ms: 5_000 })],
    [token({ id: "a", created_at_ms: 5_000 }), token({ id: "tok-2", created_at_ms: 5_000 }), token({ id: "tok-10", created_at_ms: 5_000 })]
  ],
  // Ties across sources, with newer and older rows interleaved.
  [
    [token({ id: "z", created_at_ms: 7 }), token({ id: "m", created_at_ms: 7 })],
    [token({ id: "a", created_at_ms: 7 }), token({ id: "newest", created_at_ms: 8 }), token({ id: "oldest", created_at_ms: 0 })]
  ],
  // Zero and negative creation moments order numerically like any other.
  [[token({ id: "neg", created_at_ms: -5 }), token({ id: "zero", created_at_ms: 0 }), token({ id: "pos", created_at_ms: 5 })]]
];

describe("the wasm token scopes match the pre-migration TypeScript", () => {
  it.each(scopeEntries.map((entryValue, index) => [index, entryValue] as const))(
    "tokenScope case %s",
    (_index, entryValue) => {
      expect(tokenScope(entryValue)).toBe(oracleTokenScope(entryValue));
    }
  );

  it.each(
    scopeEntries.flatMap((entryValue, entryIndex) =>
      machineSets.flatMap((machines, machineIndex) =>
        currents.map((current, currentIndex) => [entryIndex, machineIndex, currentIndex, entryValue, machines, current] as const)
      )
    )
  )("scopeLabel case %s machines %s current %s", (_e, _m, _c, entryValue, machines, current) => {
    expect(scopeLabel(entryValue, machines, current)).toEqual(oracleScopeLabel(entryValue, machines, current));
  });

  it.each(mergeCases.map((sources, index) => [index, sources] as const))(
    "mergeTokenRows case %s",
    (_index, sources) => {
      expect(mergeTokenRows(...sources)).toEqual(oracleMergeTokenRows(...sources));
    }
  );
});
