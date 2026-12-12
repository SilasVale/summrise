import { describe, expect, it } from "vitest";
import type { LiveLine } from "./liveActivity";
import type { Actor, SessionHolder } from "./sessionActivity";
import {
  actorOf,
  holderLabel,
  outcomeOf,
  sessionOf,
  toneOf,
  writeActorKey
} from "./sessionActivity";
import { tokenLabel } from "./tokenFact";

/**
 * Dual-run equivalence for the session-activity attribution vocabulary: the pre-migration
 * sessionActivity.ts logic, copied verbatim below as an oracle, against the wasm-backed candidate
 * in `sessionActivity.ts`, over the same tables. `tokenLabel` is a dependency, not part of this
 * migration: the oracle calls the TypeScript one, so the Rust copy is pinned against it too.
 */

// ── Oracle: the pre-migration sessionActivity.ts logic, verbatim ───────────────────────────

const YOU: Actor = {
  label: "You",
  kind: "you",
  title: "This console made the call on your operator session."
};

const UNATTRIBUTED: Actor = {
  label: "Not recorded",
  kind: "unknown",
  title: "Attribution is not recorded for this call; the record names no caller."
};

function clientActor(label: string | null): Actor {
  return {
    label: label ?? "Client",
    kind: "client",
    title:
      label === null
        ? "A client made this call with a signed grant; the record names no token, so it is not proof of a person or a model."
        : `A client made this call with the token ${label}; a token is not proof of a person or a model.`
  };
}

function sessionOfO(v: { session?: string; evidence?: Record<string, unknown> }): string | null {
  if (typeof v.session === "string" && v.session !== "") return v.session;
  const evidence = v.evidence;
  if (!evidence || typeof evidence !== "object" || Array.isArray(evidence)) return null;
  const session = evidence.session;
  return typeof session === "string" && session !== "" ? session : null;
}

function actorOfO(
  line: Pick<LiveLine, "caller" | "token_id">,
  names: ReadonlyMap<string, string>
): Actor {
  if (line.caller === "console") return YOU;
  if (line.caller === "client") {
    return clientActor(line.token_id ? tokenLabel(line.token_id, names) : null);
  }
  return UNATTRIBUTED;
}

function toneOfO(line: LiveLine): "running" | "ok" | "failed" | "unknown" | "session" {
  if (line.kind === "session") return "session";
  if (line.error_kind === "unknown_result") return "unknown";
  if (line.error_kind === "run_failed" || line.error_kind === "executed_failure") return "failed";
  return line.ok === false || line.status >= 400 ? "failed" : "ok";
}

function outcomeOfO(line: LiveLine): string {
  if (line.kind === "session") return "session";
  if (line.error_kind === "unknown_result") return "unknown_result";
  if (line.error_kind === "run_failed" || line.error_kind === "executed_failure") return "failed";
  const kind = line.row_kind;
  if (kind !== undefined) {
    switch (kind) {
      case "txn.started":
        return "working";
      case "txn.committed":
        return "committed";
      case "txn.aborted":
        return "aborted";
      case "call.denied":
        return "refused";
      case "goal.set":
      case "goal.cleared":
      case "call":
      case "call.started":
      case "call.finished":
      case "session.opened":
      case "session.closed":
        return line.ok === false || line.status >= 400 ? "failed" : "ok";
      default:
        return "unknown";
    }
  }
  switch (line.tool) {
    case "txn.begin":
      return "working";
    case "txn.commit":
      return "committed";
    case "txn.abort":
      return "aborted";
    default:
      return line.ok === false || line.status >= 400 ? "failed" : "ok";
  }
}

function writeActorKeyO(line: Pick<LiveLine, "caller" | "token_id">): string | null {
  if (line.caller === "console") return "console";
  if (line.caller === "client" && typeof line.token_id === "string" && line.token_id !== "") {
    return `client\u0000${line.token_id}`;
  }
  return null;
}

function holderLabelO(
  holder: SessionHolder | undefined,
  names: ReadonlyMap<string, string>
): string {
  if (!holder || typeof holder.kind !== "string" || holder.kind === "") {
    return "an unrecorded author";
  }
  const id = typeof holder.token_id === "string" && holder.token_id !== "" ? holder.token_id : null;
  switch (holder.kind) {
    case "console":
      return id === null || id === "operator" ? "you" : tokenLabel(id, names);
    case "token":
      return id === null ? "a client" : tokenLabel(id, names);
    case "install":
      return "the install door";
    case "panel":
      return "the panel";
    case "grant":
      return "a grant";
    case "mesh":
      return "a paired machine";
    default:
      return "an unrecorded author";
  }
}

// ── The tables ─────────────────────────────────────────────────────────────────────────────

function line(over: Partial<LiveLine>): LiveLine {
  return { ts_ms: 1, kind: "mcp", status: 200, sentence: "", ...over };
}

const NAMES: ReadonlyMap<string, string>[] = [
  new Map(),
  new Map([["tok", "Token Name"]]),
  new Map([
    ["__proto__", "Proto"],
    ["abcdefghijklmnop", "Long Name"]
  ])
];

const LINES: LiveLine[] = [
  line({}),
  line({ caller: "console" }),
  line({ caller: "client" }),
  line({ caller: "client", token_id: "" }),
  line({ caller: "client", token_id: "tok" }),
  line({ caller: "client", token_id: "abcdefghijklmnop" }),
  line({ caller: "client", token_id: "__proto__" }),
  line({ kind: "session", caller: "client", token_id: "tok" }),
  line({ error_kind: "unknown_result" }),
  line({ error_kind: "run_failed", ok: true, status: 200 }),
  line({ error_kind: "executed_failure", ok: false }),
  line({ ok: false }),
  line({ status: 500 }),
  line({ status: 399, ok: true }),
  line({ row_kind: "txn.started" }),
  line({ row_kind: "txn.committed" }),
  line({ row_kind: "txn.aborted" }),
  line({ row_kind: "call.denied" }),
  line({ row_kind: "goal.set" }),
  line({ row_kind: "goal.cleared", status: 500 }),
  line({ row_kind: "call" }),
  line({ row_kind: "call.started", ok: false }),
  line({ row_kind: "call.finished" }),
  line({ row_kind: "session.opened" }),
  line({ row_kind: "session.closed" }),
  line({ row_kind: "future.kind" }),
  line({ row_kind: null as unknown as string, tool: "txn.begin" }),
  line({ tool: "txn.begin" }),
  line({ tool: "txn.commit" }),
  line({ tool: "txn.abort" }),
  line({ tool: "files.read", ok: false }),
  line({ tool: "files.read" }),
  line({ session: "s1" }),
  line({ session: "", evidence: { session: "s2" } }),
  line({ evidence: { session: "" } }),
  line({ evidence: {} }),
  line({ evidence: [] as unknown as Record<string, unknown> })
];

const HOLDERS: (SessionHolder | undefined)[] = [
  undefined,
  {},
  { kind: "" },
  { kind: "console" },
  { kind: "console", token_id: "operator" },
  { kind: "console", token_id: "tok" },
  { kind: "console", token_id: "" },
  { kind: "token" },
  { kind: "token", token_id: "tok" },
  { kind: "token", token_id: "abcdefghijklmnop" },
  { kind: "install" },
  { kind: "panel" },
  { kind: "grant" },
  { kind: "mesh" },
  { kind: "future" }
];

describe("sessionActivity wasm dual-run", () => {
  it("sessionOf matches the oracle over every line", () => {
    for (const value of LINES) expect(sessionOf(value)).toEqual(sessionOfO(value));
  });

  it("actorOf matches the oracle over every line × name map", () => {
    for (const names of NAMES) {
      for (const value of LINES) expect(actorOf(value, names)).toEqual(actorOfO(value, names));
    }
  });

  it("writeActorKey matches the oracle over every line", () => {
    for (const value of LINES) expect(writeActorKey(value)).toEqual(writeActorKeyO(value));
  });

  it("toneOf and outcomeOf match the oracle over every line", () => {
    for (const value of LINES) {
      expect(toneOf(value)).toEqual(toneOfO(value));
      expect(outcomeOf(value)).toEqual(outcomeOfO(value));
    }
  });

  it("holderLabel matches the oracle over every holder × name map", () => {
    for (const names of NAMES) {
      for (const holder of HOLDERS) expect(holderLabel(holder, names)).toEqual(holderLabelO(holder, names));
    }
  });
});
