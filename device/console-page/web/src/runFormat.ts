/**
 * The `runs.*` wire shapes and the way this console spells them.
 *
 * The exec form (now under Tools) and the history page are two readers of the same three tools, so
 * the shapes and the formatting rules live once, here, instead of being copied into both.
 */

import {
  runBytes,
  runCommandLine,
  runExitChip,
  runExitSentence,
  runIsTerminal,
  runShortCommand,
  runSpellDuration,
  runStateChip as runStateChipWasm,
  runStateOf as runStateOfWasm,
  runStateSentence as runStateSentenceWasm
} from "./logic";

/**
 * `runs.exec`'s answer: the run's outcome and the retained head of each stream.
 *
 * `exit_code` is null both when the timeout killed the process group (`timed_out`) and when the
 * process ended from a signal; the two nulls are different facts and the result panel says which.
 */
export type RunResult = {
  id: string;
  exit_code: number | null;
  timed_out: boolean;
  duration_ms: number;
  stdout: string;
  stderr: string;
  truncated: boolean;
  history_recorded: boolean;
};

/**
 * A freshly accepted run: the device acknowledged the request but has no exit to report.
 * An accept is boot-scoped, so it is never a finished result.
 */
export type RunAccept = { id: string; state: "accepted"; accepted: true };

/** The `runs.status` answer: an observed state and the bounded tail the device retained. */
export type RunStatus = {
  id: string;
  state: "running" | "succeeded" | "failed" | "unknown";
  exit_code: number | null;
  output: string;
  cursor: number;
  next_cursor: number | null;
  truncated: boolean;
  pruned: boolean;
  history_recorded: boolean;
};

/** The closed vocabulary, ordered by honesty; `unknown` is never a success word. */
export type RunState = "accepted" | "running" | "succeeded" | "failed" | "unknown" | "no_such_run";

/** One constant owns the six names, so the parser and the spelling cannot drift apart. */
/**
 * Read one device answer into the closed vocabulary. Strict: a shape that cannot be fully
 * confirmed becomes `unknown`, never `succeeded`. No coercion, no I/O, no clock.
 */
export function runStateOf(value: unknown): RunState {
  return runStateOfWasm(value);
}

/** Only an observed result, or the device saying the id does not exist, ends the search. */
export function isTerminalRunState(s: RunState): boolean {
  return runIsTerminal(s);
}

/** Fixed copy: no command, argument, path, secret, output body or invented exit code. */
export function runStateSentence(s: RunState, tr?: (zh: string, en: string) => string): string {
  const en = runStateSentenceWasm(s);
  if (!tr) return en;
  const zh: Record<string, string> = {
    "The machine accepted this run; the result is not recorded yet": "机器已接受这次运行；结果尚未记录",
    "The run is still running": "运行仍在进行中",
    "The run completed with exit 0": "运行已完成，退出码为 0",
    "The run failed with a non-zero exit": "运行失败，退出码非 0",
    "No run has that id": "没有这个 ID 的运行",
    "The result is not confirmed": "结果未确认"
  };
  return tr(zh[en] ?? en, en);
}

/** The matching chip: only an observed exit may claim `chip-ok`. */
export function runStateChip(s: RunState): string {
  return runStateChipWasm(s);
}

/**
 * One run as the device's history keeps it: the metadata, and the output only as byte counts.
 *
 * `runs.list` and `runs.get` return this same shape; neither carries stdout or stderr, because the
 * history never stored them.
 */
export type RunRecord = {
  id: string;
  command: string;
  args: string[];
  cwd: string;
  exit_code: number | null;
  timed_out: boolean;
  duration_ms: number;
  started_at_ms: number;
  stdout_bytes: number;
  stderr_bytes: number;
};

/// The rows one history read asks for: `runs.list` defaults to 20 and refuses more than 100.
export const HISTORY_LIMIT = 20;

/// `runs.exec`'s timeout default and ceiling, mirrored from the device so the form states them.
export const DEFAULT_TIMEOUT_MS = 60_000;
export const MAX_TIMEOUT_MS = 600_000;

/** A row's command, shortened for the table; the full line is the button's title and the detail. */
export function shortCommand(line: string): string {
  return runShortCommand(line);
}

/// A history row's command line: a shell line as it was, or an argv array quoted only where a word
/// would otherwise split. The history does not record whether the shell was used, so this is a
/// readable spelling of the row, not a reconstruction of the request.
export function commandLine(row: RunRecord): string {
  // Only the two fields the spelling reads cross; the rest of the row is not its business.
  return runCommandLine(JSON.stringify({ command: row.command, args: row.args }));
}

/// The exit as one phrase. A timed-out run and a run killed by a signal both have no exit code, and
/// the timeout is the one the page can name.
export function exitSentence(
  run: { exit_code: number | null; timed_out: boolean },
  tr?: (zh: string, en: string) => string
): string {
  const en = runExitSentence(JSON.stringify(run));
  if (!tr) return en;
  if (en === "timed out") return tr("已超时", en);
  if (en === "no exit status") return tr("无退出状态", en);
  if (en.startsWith("exit ")) return tr(`退出码 ${en.slice(5)}`, en);
  return en;
}

/// The chip that colours the same phrase: 0 is success, any other exit is a failure, and a run with
/// no exit status (a timeout or a signal) is neither.
export function exitChip(run: { exit_code: number | null; timed_out: boolean }): string {
  return runExitChip(JSON.stringify(run));
}

/// "42 ms", "1.5 s", "2m 03s" — a duration, read at a glance next to a byte count.
export function spellDuration(ms: number): string {
  return runSpellDuration(ms);
}

/// "0 B", "812 B", "4.2 KiB", "1.0 MiB" — the history stores bytes, so the row reports them as such.
/// Binary units, because the rest of the console (a file's size, a process's resident memory) reads
/// the same 1024-based number as KiB/MiB; `KB` over a 1024 divisor was a third name for one quantity.
export function bytes(count: number): string {
  return runBytes(count);
}
