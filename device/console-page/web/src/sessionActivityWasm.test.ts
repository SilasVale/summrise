import { describe, expect, it } from "vitest";
import type { LiveLine, StartedCall } from "./liveActivity";
import type { Actor, SessionHolder } from "./sessionActivity";
import {
  actorOf,
  holderLabel,
  outcomeOf,
  sessionActivity,
  sessionOf,
  toneOf,
  writeActorKey
} from "./sessionActivity";
import { typedText, WRITE_BURST_MS } from "./terminalInput";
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

// ── Oracle: the pre-migration row derivation and rail merge, verbatim ──────────────────────

type RailRow = {
  id: string;
  atMs: number;
  actor: Actor;
  tone: "running" | "ok" | "failed" | "unknown" | "session";
  title: string;
  facts: string[];
  jump?: string;
  rowKind?: string;
  txn?: string | null;
  purpose?: string | null;
  goal?: { text: string } | null;
  receipt?: unknown;
  outcome: string;
};

const SESSION_ACTOR_O: Actor = {
  label: "Session",
  kind: "session",
  title: "The machine's own session event; it is not a call made by you or a client."
};

function isCallO(line: LiveLine): boolean {
  return line.kind === "mcp" || line.kind === "poll" || line.tool !== undefined;
}

function evidenceTextO(evidence: Record<string, unknown> | undefined, key: string): string | null {
  const value = evidence?.[key];
  return typeof value === "string" && value !== "" ? value : null;
}

function evidenceListO(evidence: Record<string, unknown> | undefined, key: string): string[] {
  const value = evidence?.[key];
  return Array.isArray(value)
    ? value.filter((entry): entry is string => typeof entry === "string")
    : [];
}

function commandLineO(evidence: Record<string, unknown> | undefined): string | null {
  const command = evidenceTextO(evidence, "command");
  if (command === null) return null;
  return [command, ...evidenceListO(evidence, "args")].join(" ");
}

function typedInputOfO(evidence: Record<string, unknown> | undefined): string | null {
  const input = evidence?.input;
  if (typeof input !== "string") return null;
  return input === "" ? " " : typedText(input);
}

function titleOfO(line: LiveLine, typed: string | null): string {
  if (typed !== null) return typed;
  const command = commandLineO(line.evidence);
  if (command !== null) return command;
  const path = evidenceTextO(line.evidence, "path");
  if (path !== null) return path;
  return line.sentence;
}

function factsOfO(line: LiveLine): string[] {
  const facts: string[] = [];
  if (typeof line.tool === "string" && line.tool !== "") facts.push(line.tool);
  if (typeof line.evidence?.exit_code === "number") facts.push(`exit ${line.evidence.exit_code}`);
  if (line.evidence?.timed_out === true) facts.push("timed out");
  if (typeof line.detail === "string" && line.detail !== "") facts.push(line.detail);
  if (typeof line.ms === "number") facts.push(`${line.ms} ms`);
  return facts;
}

function goalOfLineO(line: LiveLine): { text: string } | null | undefined {
  if (line.goal === undefined) return undefined;
  if (line.goal === null) return null;
  return line.goal.text !== "" ? { text: line.goal.text } : undefined;
}

function rowFromLineO(
  line: LiveLine,
  names: ReadonlyMap<string, string>,
  id: string
): RailRow | null {
  const typed = typedInputOfO(line.evidence);
  if (line.tool === "terminal.write" && typed === null) return null;
  const goal = goalOfLineO(line);
  return {
    id,
    atMs: line.ts_ms,
    actor: line.kind === "session" ? SESSION_ACTOR_O : actorOfO(line, names),
    tone: toneOfO(line),
    title: titleOfO(line, typed),
    facts: factsOfO(line),
    ...(typed !== null ? { jump: typed } : {}),
    ...(line.row_kind !== undefined ? { rowKind: line.row_kind } : {}),
    ...(typeof line.txn === "string" && line.txn !== "" ? { txn: line.txn } : {}),
    ...(typeof line.purpose === "string" && line.purpose !== ""
      ? { purpose: line.purpose }
      : {}),
    ...(goal !== undefined ? { goal } : {}),
    ...(line.receipt !== undefined ? { receipt: line.receipt } : {}),
    outcome: outcomeOfO(line)
  };
}

function rowFromRunningO(call: StartedCall, names: ReadonlyMap<string, string>): RailRow | null {
  const typed = typedInputOfO(call.evidence);
  if (call.tool === "terminal.write" && (typed === null || typed.trim() === "")) return null;
  const title = typed ?? commandLineO(call.evidence) ?? evidenceTextO(call.evidence, "path") ?? call.tool;
  return {
    id: `running:${call.id}`,
    atMs: call.at_ms,
    actor: actorOfO(call, names),
    tone: "running",
    title,
    facts: title === call.tool ? [] : [call.tool],
    ...(typeof call.txn === "string" && call.txn !== "" ? { txn: call.txn } : {}),
    outcome: "working"
  };
}

function sessionActivityO(
  lines: readonly LiveLine[],
  running: readonly StartedCall[],
  deviceId: string,
  session: string,
  names: ReadonlyMap<string, string>
): { rows: RailRow[]; withheld: number } {
  let withheld = 0;
  const scoped: LiveLine[] = [];
  for (const line of lines) {
    if (line.device_id !== deviceId) continue;
    const owner = sessionOfO(line);
    if (owner === null) {
      if (isCallO(line)) withheld += 1;
      continue;
    }
    if (owner !== session) continue;
    scoped.push(line);
  }
  type Entry = { row: RailRow; write: { key: string; atMs: number } | null };
  const entries: Entry[] = [];
  const openWrites = new Map<string, Entry>();
  const seenWrites = new Set<string>();
  const ordered = [...scoped].sort((left, right) => left.ts_ms - right.ts_ms);
  for (const line of ordered) {
    const typed = typedInputOfO(line.evidence);
    if (line.tool === "terminal.write" && typed === null) {
      const actor = writeActorKeyO(line);
      if (actor === null) openWrites.clear();
      else openWrites.delete(actor);
      continue;
    }
    if (typed !== null) {
      const raw = line.evidence?.input;
      const key = `${line.ts_ms}\u0000${line.tool ?? ""}\u0000${line.caller ?? ""}\u0000${
        line.token_id ?? ""
      }\u0000${typeof raw === "string" ? raw : ""}`;
      if (seenWrites.has(key)) continue;
      seenWrites.add(key);
    }
    const id = `line:${line.ts_ms}:${entries.length}`;
    const row = rowFromLineO(line, names, id);
    if (row === null) continue;
    const key = typed !== null ? writeActorKeyO(line) : null;
    const previous = key !== null ? openWrites.get(key) : undefined;
    if (
      key !== null &&
      typed !== null &&
      previous !== undefined &&
      previous.write !== null &&
      line.ts_ms - previous.write.atMs <= WRITE_BURST_MS
    ) {
      previous.row.atMs = line.ts_ms;
      previous.row.title += typed;
      previous.row.jump = `${previous.row.jump ?? ""}${typed}`;
      previous.write.atMs = line.ts_ms;
      continue;
    }
    const entry: Entry = { row, write: key !== null ? { key, atMs: line.ts_ms } : null };
    entries.push(entry);
    if (key !== null) openWrites.set(key, entry);
  }
  for (const call of running) {
    if (call.device_id !== deviceId) continue;
    const owner = sessionOfO(call);
    if (owner === null) {
      withheld += 1;
      continue;
    }
    if (owner !== session) continue;
    const row = rowFromRunningO(call, names);
    if (row !== null) entries.push({ row, write: null });
  }
  const visible = entries.filter((entry) => entry.write === null || entry.row.title.trim() !== "");
  visible.sort((left, right) => right.row.atMs - left.row.atMs);
  return { rows: visible.map((entry) => entry.row), withheld };
}

// ── The rail tables ───────────────────────────────────────────────────────────────────────

function railLine(over: Partial<LiveLine>): LiveLine {
  return { ts_ms: 1, kind: "mcp", status: 200, sentence: "ok", device_id: "d", ...over };
}

const RAIL_LINES: LiveLine[] = [
  railLine({ evidence: { session: "s" } }),
  railLine({ evidence: { session: "s" }, caller: "client", token_id: "tok" }),
  railLine({ evidence: { session: "s" }, caller: "client" }),
  railLine({ evidence: { session: "s" }, tool: "files.read", detail: "why", ms: 12 }),
  railLine({ evidence: { session: "s", exit_code: 7, timed_out: true }, tool: "runs.exec" }),
  railLine({ ts_ms: 100, evidence: { session: "s", input: "ec" }, tool: "terminal.write", caller: "console" }),
  railLine({ ts_ms: 200, evidence: { session: "s", input: "ho" }, tool: "terminal.write", caller: "console" }),
  railLine({ ts_ms: 300, evidence: { session: "s" }, tool: "terminal.write", caller: "console" }),
  railLine({ ts_ms: 400, evidence: { session: "s", input: "ls" }, tool: "terminal.write", caller: "console" }),
  railLine({ ts_ms: 500, evidence: { session: "s", input: "" }, tool: "terminal.write", caller: "client", token_id: "tok" }),
  railLine({ ts_ms: 500, evidence: { session: "s", input: "" }, tool: "terminal.write", caller: "client", token_id: "tok" }),
  railLine({ evidence: { session: "other" } }),
  railLine({}),
  railLine({ kind: "grant" }),
  railLine({ device_id: "other", evidence: { session: "s" } }),
  railLine({ ts_ms: 50, kind: "session", session: "s", caller: "console" }),
  railLine({ ts_ms: 60, session: "", evidence: { session: "s" }, row_kind: "txn.started", txn: "t1", purpose: "p" }),
  railLine({ ts_ms: 70, evidence: { session: "s" }, row_kind: "call", goal: { text: "g" }, receipt: { txn: "t1", state: "committed", observed: { calls: 1 } } }),
  railLine({ ts_ms: 80, evidence: { session: "s" }, goal: null }),
  railLine({ ts_ms: 90, evidence: { session: "s" }, goal: { text: "" } }),
  railLine({ ts_ms: 95, evidence: { session: "s", command: "npm", args: ["test"], path: "p" } })
];

const RAIL_RUNNING: StartedCall[] = [
  { id: "r1", tool: "files.read", at_ms: 1000, device_id: "d", evidence: { session: "s" } },
  { id: "r2", tool: "terminal.write", at_ms: 1100, device_id: "d", evidence: { session: "s", input: "  " } },
  { id: "r3", tool: "terminal.write", at_ms: 1200, device_id: "d", evidence: { session: "s", input: "x" } },
  { id: "r4", tool: "runs.exec", at_ms: 1300, device_id: "d" },
  { id: "r5", tool: "files.read", at_ms: 1400, device_id: "other", evidence: { session: "s" } }
];

describe("sessionActivity wasm dual-run: rail derivation", () => {
  it("sessionActivity matches the oracle over the rail table", () => {
    for (const names of NAMES) {
      expect(sessionActivity(RAIL_LINES, RAIL_RUNNING, "d", "s", names)).toEqual(
        sessionActivityO(RAIL_LINES, RAIL_RUNNING, "d", "s", names)
      );
    }
  });

  it("an empty window stays empty", () => {
    expect(sessionActivity([], [], "d", "s", new Map())).toEqual(
      sessionActivityO([], [], "d", "s", new Map())
    );
  });
});
