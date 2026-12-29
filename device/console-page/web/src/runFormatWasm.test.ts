// THE ORACLE FOR THE RUNS VOCABULARY MIGRATION.
//
// `runFormat.ts`'s decisions now come from wasm (`run_*` in device/console-logic). This file keeps
// the pre-migration TypeScript verbatim as the oracle and asserts the migrated functions answer
// exactly the same over a matrix. The formatting cases include a seeded random sweep, because
// `toFixed`'s tie rule is the one place a naive Rust `{:.2}` would disagree.
import { describe, expect, it, beforeEach, afterEach } from "vitest";
import { resetLocaleForTest } from "./local/locale";

// The shared test setup pins the legacy suite to Chinese; these English assertions pin English.
beforeEach(() => {
  resetLocaleForTest("en");
});

afterEach(() => {
  resetLocaleForTest("en");
});
import {
  bytes,
  commandLine,
  exitChip,
  exitSentence,
  isTerminalRunState,
  runStateChip,
  runStateOf,
  runStateSentence,
  shortCommand,
  spellDuration,
  type RunRecord,
  type RunState
} from "./runFormat";

// ── The pre-migration TypeScript, as the oracle ──────────────────────────────────────────────

const RUN_STATES: readonly RunState[] = ["accepted", "running", "succeeded", "failed", "unknown", "no_such_run"];

const RUN_STATE_SENTENCES: Record<RunState, string> = {
  accepted: "The machine accepted this run; the result is not recorded yet",
  running: "The run is still running",
  succeeded: "The run completed with exit 0",
  failed: "The run failed with a non-zero exit",
  unknown: "The result is not confirmed",
  no_such_run: "No run has that id"
};

const RUN_STATE_CHIPS: Record<RunState, string> = {
  accepted: "chip chip-warn",
  running: "chip chip-warn",
  succeeded: "chip chip-ok",
  failed: "chip chip-bad",
  unknown: "chip chip-warn",
  no_such_run: "chip chip-warn"
};

function isRunObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function oracleRunStateOf(value: unknown): RunState {
  if (!isRunObject(value)) return "unknown";
  if (value.code === "no_such_run") return "no_such_run";
  if (typeof value.id !== "string" || value.id.length === 0) return "unknown";
  const state = value.state;
  if (typeof state !== "string" || !RUN_STATES.includes(state as RunState)) return "unknown";
  if (state === "accepted") return value.accepted === true ? "accepted" : "unknown";
  if (state === "no_such_run") return "no_such_run";
  if (state !== "running" && state !== "succeeded" && state !== "failed" && state !== "unknown") return "unknown";
  const exit = value.exit_code;
  if (exit !== null && !(typeof exit === "number" && Number.isSafeInteger(exit))) return "unknown";
  if ((state === "succeeded" || state === "failed") && exit === null) return "unknown";
  if (typeof value.output !== "string") return "unknown";
  if (typeof value.cursor !== "number" || !Number.isSafeInteger(value.cursor) || value.cursor < 0) return "unknown";
  if (value.next_cursor !== null && !(typeof value.next_cursor === "number" && Number.isSafeInteger(value.next_cursor))) return "unknown";
  if (typeof value.truncated !== "boolean") return "unknown";
  if (typeof value.pruned !== "boolean") return "unknown";
  if (typeof value.history_recorded !== "boolean") return "unknown";
  return state;
}

const oracleIsTerminal = (s: RunState) => s === "succeeded" || s === "failed" || s === "no_such_run";
const oracleStateSentence = (s: RunState) => (RUN_STATES.includes(s) ? RUN_STATE_SENTENCES[s] : RUN_STATE_SENTENCES.unknown);
const oracleStateChip = (s: RunState) => (RUN_STATES.includes(s) ? RUN_STATE_CHIPS[s] : RUN_STATE_CHIPS.unknown);

function oracleShortCommand(line: string): string {
  const one = line.replace(/\s+/g, " ").trim();
  return one.length <= 110 ? one : one.slice(0, 109) + "…";
}

function oracleCommandLine(row: RunRecord): string {
  if (row.args.length === 0) return row.command;
  return [row.command, ...row.args]
    .map((part) => (/[\s"']/.test(part) ? JSON.stringify(part) : part))
    .join(" ");
}

function oracleExitSentence(run: { exit_code: number | null; timed_out: boolean }): string {
  if (run.timed_out) return "timed out";
  if (run.exit_code === null) return "no exit status";
  return "exit " + String(run.exit_code);
}

function oracleExitChip(run: { exit_code: number | null; timed_out: boolean }): string {
  if (run.timed_out || run.exit_code === null) return "chip chip-warn";
  return "chip " + (run.exit_code === 0 ? "chip-ok" : "chip-bad");
}

function oracleSpellDuration(ms: number): string {
  if (ms < 1000) return `${ms} ms`;
  if (ms < 60_000) {
    const seconds = (ms / 1000).toFixed(2).replace(/\.?0+$/, "");
    return `${seconds} s`;
  }
  const seconds = Math.floor(ms / 1000);
  const minutes = Math.floor(seconds / 60);
  return `${minutes}m ${String(seconds % 60).padStart(2, "0")}s`;
}

function oracleBytes(count: number): string {
  if (count < 1024) return `${count} B`;
  if (count < 1024 * 1024) return `${(count / 1024).toFixed(1)} KiB`;
  return `${(count / (1024 * 1024)).toFixed(1)} MiB`;
}

// ── The matrix ─────────────────────────────────────────────────────────────────────────────

/** A deterministic generator so a failure names the same value every run. */
function seeded(seed: number): () => number {
  let state = seed;
  return () => {
    state = (state + 0x6d2b79f5) | 0;
    let t = Math.imul(state ^ (state >>> 15), 1 | state);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

const fullWindow = {
  output: "",
  cursor: 0,
  next_cursor: null,
  truncated: false,
  pruned: false,
  history_recorded: false
};

const stateCases: unknown[] = [
  undefined,
  null,
  [],
  "x",
  5,
  {},
  { code: "no_such_run" },
  { id: "", state: "running" },
  { id: "r1", state: "accepted", accepted: true },
  { id: "r1", state: "accepted", accepted: false },
  { id: "r1", state: "no_such_run" },
  { id: "r1", state: "running", exit_code: null, ...fullWindow },
  { id: "r1", state: "succeeded", exit_code: 0, ...fullWindow },
  { id: "r1", state: "failed", exit_code: 7, ...fullWindow },
  { id: "r1", state: "succeeded", exit_code: null, ...fullWindow },
  { id: "r1", state: "failed", ...fullWindow },
  { id: "r1", state: "running", exit_code: 1.5, ...fullWindow },
  { id: "r1", state: "running", exit_code: "0", ...fullWindow },
  { id: "r1", state: "running", exit_code: 0, ...fullWindow, cursor: -1 },
  { id: "r1", state: "running", exit_code: 0, ...fullWindow, cursor: 1.5 },
  { id: "r1", state: "running", exit_code: 0, ...fullWindow, cursor: "0" },
  { id: "r1", state: "running", exit_code: 0, ...fullWindow, next_cursor: 5 },
  { id: "r1", state: "running", exit_code: 0, ...fullWindow, next_cursor: "5" },
  { id: "r1", state: "running", exit_code: 0, ...fullWindow, truncated: "false" },
  { id: "r1", state: "running", exit_code: 0, ...fullWindow, pruned: 0 },
  { id: "r1", state: "unknown", exit_code: null, ...fullWindow },
  { id: "r1", state: "bogus", ...fullWindow },
  { id: "r1", state: "running", exit_code: 9007199254740992, ...fullWindow },
  { id: "r1", state: "running", exit_code: 0, ...fullWindow, cursor: 9007199254740991 }
];

const record: RunRecord = {
  id: "run-1",
  command: "cargo",
  args: [],
  cwd: "/work",
  exit_code: 0,
  timed_out: false,
  duration_ms: 5,
  started_at_ms: 1,
  stdout_bytes: 2,
  stderr_bytes: 3
};

describe("the wasm runs vocabulary matches the pre-migration TypeScript", () => {
  it.each(stateCases.map((value, index) => [index, value]))("runStateOf case %s", (_index, value) => {
    expect(runStateOf(value)).toBe(oracleRunStateOf(value));
  });

  it.each([...RUN_STATES, "bogus" as RunState])("state copy for %s", (state) => {
    expect(isTerminalRunState(state)).toBe(oracleIsTerminal(state));
    expect(runStateSentence(state)).toBe(oracleStateSentence(state));
    expect(runStateChip(state)).toBe(oracleStateChip(state));
  });

  it.each([
    "",
    "  a   b\t\n c  ",
    "ls -la",
    "x".repeat(110),
    "x".repeat(111),
    "line\u{FEFF}with\u{00A0}spaces"
  ])("shortCommand(%j)", (line) => {
    expect(shortCommand(line)).toBe(oracleShortCommand(line));
  });

  it("cuts astral text at a UTF-16 boundary, which Rust reads lossily", () => {
    // JS keeps the lone high surrogate of a split pair; a Rust String cannot hold it, and the
    // lossy read answers U+FFFD instead. The one documented divergence (see `short_id`).
    const line = "😀".repeat(60);
    expect(shortCommand(line)).toBe("😀".repeat(54) + "\u{FFFD}…");
  });

  it.each([
    record,
    { ...record, args: ["-la", "a b", 'q"x', "it's", "中文"] },
    { ...record, command: "/bin/sh", args: ["-c", "echo hi"] }
  ])("commandLine(%j)", (row) => {
    expect(commandLine(row)).toBe(oracleCommandLine(row));
  });

  it.each([
    { exit_code: 0, timed_out: false },
    { exit_code: 7, timed_out: false },
    { exit_code: null, timed_out: false },
    { exit_code: 0, timed_out: true },
    { exit_code: null, timed_out: true }
  ])("exit copy for %j", (run) => {
    expect(exitSentence(run)).toBe(oracleExitSentence(run));
    expect(exitChip(run)).toBe(oracleExitChip(run));
  });

  it.each([0, 1, 999, 1000, 1001, 1125, 1500, 2675, 59999, 60000, 61000, 125000, 1234.5, -5])(
    "spellDuration(%s)",
    (ms) => {
      expect(spellDuration(ms)).toBe(oracleSpellDuration(ms));
    }
  );

  it("spellDuration matches toFixed's tie rule over a seeded sweep", () => {
    const next = seeded(20261212);
    for (let index = 0; index < 300; index += 1) {
      // Fractions hit the toFixed branch; the range also crosses its 60 s edge.
      const ms = next() * 120_000;
      expect(spellDuration(ms), `ms=${ms}`).toBe(oracleSpellDuration(ms));
    }
  });

  it.each([0, 1, 1023, 1024, 1536, 1048575, 1048576, 1234567, 1e9])("bytes(%s)", (count) => {
    expect(bytes(count)).toBe(oracleBytes(count));
  });

  it("bytes matches toFixed's tie rule over a seeded sweep", () => {
    const next = seeded(424242);
    for (let index = 0; index < 300; index += 1) {
      const count = next() * 5_000_000;
      expect(bytes(count), `count=${count}`).toBe(oracleBytes(count));
    }
  });
});
