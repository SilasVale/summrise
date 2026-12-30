/**
 * Pure data/model helpers for the 2.2.14 desktop AI workbench (A/B/C designs).
 *
 * Everything here is derived, never invented: missing data yields null/""/— at the view layer,
 * and no helper polls, writes or fakes live output. The UI lanes import these by name; the shared
 * result shapes live in `dDesktopTypes.ts`. See `/home/zss/lf-evidence/2.2.14-implementation/
 * CONTRACT.md` §"Data contract" and DESIGN-SPEC §6–§7 for the semantics implemented here.
 */
import {
  aiCallState,
  aiCallTitle,
  aiCurrentCallView,
  aiOrderedCalls,
  aiTaskView,
  aiWindowOfTool,
  type AiCall,
  type AiCallState,
  type AiCallView,
  type AiTask,
  type AiTaskActiveCall
} from "./localAiModel";
import type {
  DesktopRunFacts,
  DesktopStatus,
  DesktopTaskSummary,
  DesktopTail,
  TaskTails
} from "./dDesktopTypes";
import type { RunRecord } from "../runFormat";
import type { TaskRunEntry } from "./taskRuns";

/** Follow hysteresis: a newly selected main task holds for at least this long before switching. */
export const DESKTOP_FOLLOW_HYSTERESIS_MS = 3_000;
/** A running main task whose last activity is newer than this is held (busy hold). */
export const DESKTOP_FOLLOW_IDLE_MS = 3_000;
/** One live-strip output line is clamped to this many characters. */
export const DESKTOP_TAIL_LINE_MAX = 160;

// ── Task sets and summaries ─────────────────────────────────────────────────────────────────

/**
 * Whether the AI is still operating this task. A legacy `handed_over` row was taken over by the
 * operator: it remains visible as active work, but the AI is paused and has no live card, so it
 * must never be counted or announced as running.
 */
export function desktopTaskIsRunning(task: AiTask): boolean {
  return task.state === "running";
}

function compareActivityNewestFirst(left: AiTask, right: AiTask): number {
  const leftActivity = left.lastActivityMs ?? Number.NEGATIVE_INFINITY;
  const rightActivity = right.lastActivityMs ?? Number.NEGATIVE_INFINITY;
  if (leftActivity !== rightActivity) return rightActivity - leftActivity;
  const leftStart = left.startedAtMs ?? Number.NEGATIVE_INFINITY;
  const rightStart = right.startedAtMs ?? Number.NEGATIVE_INFINITY;
  if (leftStart !== rightStart) return rightStart - leftStart;
  return left.id < right.id ? -1 : left.id > right.id ? 1 : 0;
}

/** AI-running tasks, newest activity first; pure and stable. Legacy handed-over rows are excluded. */
export function desktopRunningTasks(tasks: readonly AiTask[]): AiTask[] {
  return tasks.filter(desktopTaskIsRunning).sort(compareActivityNewestFirst);
}

/**
 * The task's failure count: the C2 `failures` counter when the device sends it, else the count
 * of call cards whose closed state is `failed` (never a guessed or synthesized failure).
 */
export function desktopTaskFailures(task: AiTask): number {
  if (typeof task.failures === "number" && Number.isFinite(task.failures) && task.failures >= 0) {
    return Math.floor(task.failures);
  }
  return task.calls.filter((call) => aiCallState(call) === "failed").length;
}

/** A task has a failure when its counter is positive or any known call card failed. */
export function desktopTaskHasFailure(task: AiTask): boolean {
  return desktopTaskFailures(task) > 0 || task.calls.some((call) => aiCallState(call) === "failed");
}

/**
 * The newest call card's tool: the C2 `last_tool` when the device sends it, else the newest known
 * call card's tool, else null (unknown — the view shows `—`). Never invents a tool name.
 */
export function desktopTaskLastTool(task: AiTask): string | null {
  if (task.lastTool !== undefined) return task.lastTool;
  const calls = aiOrderedCalls(task);
  for (let index = calls.length - 1; index >= 0; index -= 1) {
    const tool = calls[index]!.tool;
    if (tool !== "") return tool;
  }
  return null;
}

/**
 * A summary-only task (list summary: no `calls` array) carries the C2 `active_call` seed; turn it
 * into the same view shape the UI already consumes for a running/waiting call card. The trace is
 * synthetic (`seed:<tool>`), so nothing downstream can mistake it for a journal call id.
 */
function seedCallView(task: AiTask, seed: AiTaskActiveCall, nowMs: number): AiCallView {
  const window = aiWindowOfTool(seed.tool);
  const title = seed.title !== null && seed.title !== "" ? seed.title : aiCallTitle(seed.tool, undefined);
  const call: AiCall = {
    trace: `seed:${seed.tool}`,
    taskId: task.id,
    tool: seed.tool,
    planStep: null,
    stepTitle: null,
    title: seed.title,
    argsSummary: "",
    rawState: "running",
    reason: null,
    errorKind: null,
    outcome: null,
    startedAtMs: seed.startedAtMs,
    endedAtMs: null,
    ms: null,
    sessionId: null,
    runId: null,
    window,
    approvalId: null,
    client: null
  };
  return {
    call,
    trace: call.trace,
    state: "running",
    title,
    tool: seed.tool,
    meta: "",
    window,
    refusal: null,
    durationMs: null,
    elapsedMs: seed.startedAtMs !== null ? Math.max(0, nowMs - seed.startedAtMs) : null,
    approvalId: null
  };
}

function summaryOf(task: AiTask, tail: DesktopTail | null, nowMs: number): DesktopTaskSummary {
  const view = aiTaskView(task, { nowMs });
  const viewedCall = aiCurrentCallView(view);
  // A real running/waiting call card always wins; otherwise the C2 active-call seed drives the
  // live card until calls/detail arrive (summary-only tasks have no calls array); the latest
  // known card is the last fallback.
  const activeCall =
    viewedCall !== null && (viewedCall.state === "running" || viewedCall.state === "waiting")
      ? viewedCall
      : task.activeCall !== undefined && task.activeCall !== null && task.activeCall.tool !== ""
        ? seedCallView(task, task.activeCall, nowMs)
        : viewedCall;
  const failures = desktopTaskFailures(task);
  const hasFailure = desktopTaskHasFailure(task);
  const running = desktopTaskIsRunning(task);
  const elapsedMs = running && task.startedAtMs !== null ? Math.max(0, nowMs - task.startedAtMs) : null;
  return { task, view, activeCall, failures, hasFailure, running, elapsedMs, tail };
}

/** One derived summary per task (same order as the input), with its live-strip tail when known. */
export function desktopTaskSummaries(tasks: readonly AiTask[], tails: TaskTails, nowMs: number): DesktopTaskSummary[] {
  return tasks.map((task) => summaryOf(task, tails.byTask[task.id] ?? null, nowMs));
}

/** The summary for the stage's selected task (null when nothing is selected). */
export function desktopSelectedSummary(task: AiTask | null, tail: DesktopTail | null, nowMs: number): DesktopTaskSummary | null {
  return task === null ? null : summaryOf(task, tail, nowMs);
}

// ── Topbar status ───────────────────────────────────────────────────────────────────────────

/**
 * The one global topbar status (DESIGN-SPEC §5.2): connection truth first, then failure, then
 * running count/idle. Remote read-only observation never claims local AI activity (`AI 正在操作`)
 * and keeps a failure text without a read-only prefix.
 */
export function desktopTopbarStatus(input: {
  tasks: readonly AiTask[];
  selected: AiTask | null;
  feedLive: boolean;
  tasksState: "connecting" | "ok" | "failed";
  remote: boolean;
  /** UI language for the status copy; defaults to Chinese (the data-lane tests and default). */
  locale?: "zh" | "en";
}): DesktopStatus {
  const { tasks, selected, feedLive, tasksState, remote } = input;
  const en = input.locale === "en";
  const t = (zh: string, english: string): string => (en ? english : zh);
  if (!feedLive && tasksState !== "connecting") return { tone: "stale", text: t("实时连接中断 · 正在重连", "Live connection lost · Reconnecting") };
  if (tasksState === "connecting" && !feedLive) return { tone: "muted", text: t("连接中…", "Connecting…") };
  // The selected task can be ahead of the task list; count it when it is running.
  const known = selected !== null && !tasks.some((task) => task.id === selected.id) ? [...tasks, selected] : tasks;
  const running = desktopRunningTasks(known);
  const count = running.length;
  const failure = running.some(desktopTaskHasFailure);
  if (count === 0) {
    // A legacy handed-over card has no live card and the AI is paused: say so instead of claiming
    // AI activity or an idle machine that still holds a handed-over task.
    if (known.some((task) => task.state === "handed_over")) {
      return {
        tone: "muted",
        text: remote
          ? t("只读观察 · 已交接", "Read-only · handed over")
          : t("已交接 · AI 已暂停", "Handed over · AI paused")
      };
    }
    return {
      tone: "idle",
      text: remote ? t("只读观察 · 空闲 · 无任务运行中", "Read-only · Idle · no task running") : t("空闲 · 无任务运行中", "Idle · no task running")
    };
  }
  if (failure) {
    const failureText =
      count === 1
        ? t("1 个任务运行中 · 有步骤失败", "1 task running · a step failed")
        : en
          ? `${count} tasks running · a step failed`
          : `${count} 个任务运行中 · 有步骤失败`;
    return { tone: "warn", text: failureText };
  }
  if (remote) {
    return {
      tone: "operating",
      text: en ? `Read-only · ${count} ${count === 1 ? "task" : "tasks"} running` : `只读观察 · ${count} 个任务运行中`
    };
  }
  if (count === 1) return { tone: "operating", text: t("AI 正在操作", "AI is working") };
  return { tone: "operating", text: en ? `${count} tasks running` : `${count} 个任务运行中` };
}

// ── Follow AI (auto main-stage selection) ───────────────────────────────────────────────────

function hasInFlightCall(task: AiTask): boolean {
  // The C2 `active_call` seed covers summary-only tasks (no call cards yet); live events keep it
  // in sync with the cards.
  if (task.activeCall !== undefined && task.activeCall !== null) return true;
  return task.calls.some((call) => {
    const state = aiCallState(call);
    return state === "running" || state === "waiting";
  });
}

/**
 * Auto-follow target selection per DESIGN-SPEC §6.1:
 *  - fixed (`follow === false`) or no running task → keep the selected task;
 *  - a running selected task with in-flight work (`currentBusy`) or recent activity (<3s) is held;
 *  - otherwise pick the running task with an in-flight call first, then the latest activity,
 *    then the earliest start (stable) and the id;
 *  - hysteresis: never switch within 3s of the previous switch (`switchedAtMs`).
 * `changed` is true and `switchedAtMs` becomes `nowMs` only when the selection actually moves.
 */
export function desktopFollowTarget(input: {
  selectedTaskId: string | null;
  tasks: readonly AiTask[];
  follow: boolean;
  nowMs: number;
  switchedAtMs: number | null;
  currentBusy: boolean;
}): { taskId: string | null; changed: boolean; switchedAtMs: number | null } {
  const { selectedTaskId, tasks, follow, nowMs, switchedAtMs, currentBusy } = input;
  const keep = { taskId: selectedTaskId, changed: false, switchedAtMs };
  if (!follow) return keep;
  const running = desktopRunningTasks(tasks);
  if (running.length === 0) return keep;
  const selectedRunning = selectedTaskId !== null ? running.find((task) => task.id === selectedTaskId) ?? null : null;
  if (selectedRunning !== null) {
    const lastActivity = selectedRunning.lastActivityMs ?? selectedRunning.startedAtMs;
    const idleMs = lastActivity !== null ? Math.max(0, nowMs - lastActivity) : Number.POSITIVE_INFINITY;
    if (currentBusy || idleMs < DESKTOP_FOLLOW_IDLE_MS) return keep;
  }
  const ordered = [...running].sort((left, right) => {
    const leftBusy = hasInFlightCall(left) ? 1 : 0;
    const rightBusy = hasInFlightCall(right) ? 1 : 0;
    if (leftBusy !== rightBusy) return rightBusy - leftBusy;
    const leftActivity = left.lastActivityMs ?? Number.NEGATIVE_INFINITY;
    const rightActivity = right.lastActivityMs ?? Number.NEGATIVE_INFINITY;
    if (leftActivity !== rightActivity) return rightActivity - leftActivity;
    const leftStart = left.startedAtMs ?? Number.POSITIVE_INFINITY;
    const rightStart = right.startedAtMs ?? Number.POSITIVE_INFINITY;
    if (leftStart !== rightStart) return leftStart - rightStart;
    return left.id < right.id ? -1 : left.id > right.id ? 1 : 0;
  });
  const target = ordered[0]!;
  if (target.id === selectedTaskId) return keep;
  const sinceSwitch = switchedAtMs !== null ? nowMs - switchedAtMs : Number.POSITIVE_INFINITY;
  if (sinceSwitch < DESKTOP_FOLLOW_HYSTERESIS_MS) return keep;
  return { taskId: target.id, changed: true, switchedAtMs: nowMs };
}

// ── Output text helpers ─────────────────────────────────────────────────────────────────────

// CSI/OSC/short escape sequences: strip display control codes without touching the content.
const ANSI_ESCAPE_RE = /\u001b(?:\[[0-?]*[ -/]*[@-~]|\][^\u0007\u001b]*(?:\u0007|\u001b\\)|[@-Z\\-_])/g;

function stripAnsi(text: string): string {
  return text.replace(ANSI_ESCAPE_RE, "");
}

/**
 * Playwright progress from the observed tail, or null when either side is missing. Honest
 * heuristic only: `Running N tests` gives the total, lines starting with `✓`/`√` (after optional
 * whitespace) count the passed ones; anything else yields null and the view shows `—`.
 */
export function desktopPlaywrightProgress(text: string): { passed: number; total: number } | null {
  if (typeof text !== "string" || text === "") return null;
  const lines = stripAnsi(text).split(/\r?\n/);
  let total: number | null = null;
  for (const line of lines) {
    const match = /Running\s+(\d+)\s+tests?\b/.exec(line);
    if (match === null) continue;
    const parsed = Number(match[1]);
    if (Number.isFinite(parsed)) total = parsed;
  }
  let passed = 0;
  for (const line of lines) {
    if (/^\s*[✓√]/.test(line)) passed += 1;
  }
  if (total === null || total <= 0 || passed === 0) return null;
  return { passed, total };
}

/** The last non-empty line of a bounded tail: ANSI stripped, `\r` normalized, trimmed, ≤160 chars. */
export function desktopTailLine(text: string): string {
  if (typeof text !== "string" || text === "") return "";
  const lines = stripAnsi(text).replace(/\r\n?/g, "\n").split("\n");
  for (let index = lines.length - 1; index >= 0; index -= 1) {
    const line = lines[index]!.trim();
    if (line !== "") return line.slice(0, DESKTOP_TAIL_LINE_MAX);
  }
  return "";
}

// ── Run facts ───────────────────────────────────────────────────────────────────────────────

const TERMINAL_CALL_STATES: readonly AiCallState[] = ["done", "failed", "denied", "cancelled", "expired", "refused"];

function utf8ByteLength(text: string): number {
  if (typeof TextEncoder !== "undefined") return new TextEncoder().encode(text).length;
  return new Blob([text]).size;
}

function countNonEmptyLines(text: string): number {
  if (text === "") return 0;
  let count = 0;
  for (const line of text.split(/\r?\n/)) if (line.trim() !== "") count += 1;
  return count;
}

/**
 * Per-run facts for the Run window, derived from the selected run entry, its metadata record
 * (`runs.get`) and the observed tail. Missing data stays null/false; a missing exit code is
 * never treated as failure, and nothing here invents output or a duration from the clock.
 * `remote` means read-only remote observation, which has no local `runs.get` record: a record
 * passed for a remote task is not attributed.
 */
export function desktopRunFacts(input: {
  entry: TaskRunEntry | null;
  record: RunRecord | undefined;
  nowMs: number;
  remote: boolean;
}): DesktopRunFacts {
  const { entry, record, nowMs, remote } = input;
  // `nowMs` is the stage's live clock for timers; run facts report recorded durations only.
  void nowMs;
  const body = entry?.frame?.frame ?? null;
  const outputText = body?.tail ?? body?.text ?? "";
  const runRecord = remote ? undefined : record;
  const startedAtMs = runRecord?.started_at_ms ?? entry?.startedAtMs ?? null;
  const frameAtMs = entry?.frame?.firstAtMs ?? entry?.frame?.atMs ?? null;
  const firstLineMs = frameAtMs !== null && startedAtMs !== null ? Math.max(0, frameAtMs - startedAtMs) : null;
  const outputBytes = outputText === "" ? null : utf8ByteLength(outputText);
  const progress = desktopPlaywrightProgress(outputText);
  const lines =
    typeof body?.lines === "number" && Number.isFinite(body.lines) && body.lines >= 0
      ? Math.floor(body.lines)
      : countNonEmptyLines(outputText);
  const exitCode = runRecord?.exit_code ?? null;
  const timedOut = runRecord?.timed_out === true;
  const callState: AiCallState | null = entry?.callState ?? null;
  const frameState = (entry?.frame?.frame?.runState ?? "").trim().toLowerCase();
  const sessionState = (entry?.stateWord ?? "").trim().toLowerCase();
  const stateWord = frameState !== "" ? frameState : callState ?? sessionState;
  const callLive = callState === "running" || callState === "pending" || callState === "waiting";
  const callTerminal = callState !== null && TERMINAL_CALL_STATES.includes(callState);
  // A history record means the run is over; a live call without one is still running.
  const hasRecord = runRecord !== undefined;
  const recordFailed =
    runRecord !== undefined &&
    (runRecord.timed_out === true || (typeof runRecord.exit_code === "number" && runRecord.exit_code !== 0));
  const frameFailed = /^(failed|failure|timed_out|timeout)$/.test(frameState);
  const failed = recordFailed || callState === "failed" || (!hasRecord && frameFailed);
  const frameRunning = /^(running|open|started|in_progress)$/.test(frameState);
  const sessionRunning = sessionState === "running" || sessionState === "open";
  const running = !hasRecord && (callLive || (callState === null && (frameRunning || sessionRunning)));
  const finishedCallMs = callState !== null && callTerminal ? entry?.call?.ms ?? null : null;
  const durationMs = runRecord !== undefined ? runRecord.duration_ms : finishedCallMs;
  const updatedAtMs = entry?.frame?.atMs ?? null;
  return {
    startedAtMs,
    firstLineMs,
    outputBytes,
    outputText,
    passed: progress?.passed ?? null,
    total: progress?.total ?? null,
    lines,
    exitCode,
    timedOut,
    durationMs,
    stateWord,
    failed,
    running,
    updatedAtMs
  };
}
