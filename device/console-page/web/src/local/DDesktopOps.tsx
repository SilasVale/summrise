/**
 * 2.2.14 desktop workbench — the read-only AI operations sidebar.
 *
 * One component covers the three approved sidebars (see CONTRACT.md and the v2 design):
 *  - A multi-task: current task + status/sessions, the standard 5-step plan with tool meta, and
 *    the 3 most recent calls;
 *  - B single-task: task + `任务会话 N / 128` + `调用/文件/运行` filters + the calls feed + the plan;
 *  - C failure / disconnect / idle: the same task/plan blocks marked `含失败` / `已断开`, a derived
 *    run history (`taskRunEntries` + call state, never invented exit codes), or the newest recent
 *    tasks with `查看接入方式`.
 *
 * The AI is automatic and the operator only observes: nothing here pauses, approves, takes over,
 * ends, retries or cancels a task. The only interactivity is read-only navigation (filter chips,
 * selecting a recent task, opening the local Runs view, opening Access). The page `h1` lives here:
 * the selected task title in the running/failed/disconnected states, and `空闲` in the idle state.
 */
import { useEffect, useMemo, useState } from "react";
import type { ReactNode } from "react";
import { aiTaskSessionQuota } from "./localAiModel";
import type {
  AiCallState,
  AiCallView,
  AiStepState,
  AiStepView,
  AiTaskState,
  AiTaskView
} from "./localAiModel";
import { dCallMeta, dClockMinutes, dClockSeconds, dPlanDisplay } from "./dModel";
import { useAiCopy } from "./localAiCopy";
import { useLocale, type Locale } from "./locale";
import { taskRunEntries, type TaskRunEntry } from "./taskRuns";
import {
  desktopRunningTasks,
  desktopSelectedSummary,
  desktopTaskFailures,
  desktopTaskHasFailure,
  desktopTaskLastTool,
  desktopTaskSummaries
} from "./dDesktopModel";
import type { DDesktopProps, DesktopTaskSummary } from "./dDesktopTypes";

type OpsFilter = "all" | "files" | "runs";
type OpsMode = "multi" | "single" | "failure" | "disconnect" | "idle" | "empty";
type CallTone = "done" | "live" | "fail" | "wait" | "pending" | "idle";
type RunTone = "done" | "failed" | "running" | "neutral";
type GlyphKind = "check" | "x" | "warn" | "play" | "shield" | "reconnect" | "arrow" | "film" | "dot" | "hollow";

/** Local copy for the new sidebar strings; technical nouns stay as-is in both languages. */
type DesktopCopy = {
  autoMode: string;
  currentTask: string;
  stepOf: (handled: number, total: number) => string;
  taskSessions: (used: number, limit: number) => string;
  stepsDone: (done: number, total: number) => string;
  stepFailed: (step: number) => string;
  stepsDoneLastKnown: (done: number, total: number) => string;
  failurePill: (count: number) => string;
  failureTag: string;
  failedRuns: (count: number) => string;
  lastFailure: string;
  disconnected: string;
  idle: string;
  connecting: string;
  running: string;
  staleTitle: string;
  staleUpdate: (clock: string) => string;
  staleAria: string;
  recentCalls: string;
  noCalls: string;
  recentTasks: string;
  taskCount: (count: number) => string;
  viewAllRuns: string;
  runsMeta: string;
  runHistory: string;
  runHistoryCount: (count: number) => string;
  runPrefix: string;
  runUnknown: string;
  filterLabel: string;
  filter: { all: string; files: string; runs: string };
  listAria: string;
  feedNote: (count: number) => string;
  footer: string;
  emptyTitle: string;
  emptyHint: string;
  untitled: string;
  outputLive: string;
  planTitle: string;
  planListAria: string;
  planCount: (count: number) => string;
  frozenAt: (clock: string) => string;
  viewRecentPrefix: string;
  currentTaskPrefix: string;
  callGroupPrefix: string;
  planAria: (done: number, failed: number, pending: number, total: number) => string;
  stepWord: {
    full: Record<AiStepState, string>;
    compact: Record<AiStepState, string>;
    stale: Record<AiStepState, string>;
  };
  taskWord: Record<AiTaskState, string>;
  callWord: Record<AiCallState, string>;
  runWord: {
    done: string;
    failed: string;
    timedOut: string;
    cancelled: string;
    signalled: string;
    running: string;
    expired: string;
    unknown: string;
  };
};

const desktopCopy: Record<Locale, DesktopCopy> = {
  zh: {
    autoMode: "全自动",
    currentTask: "当前任务",
    stepOf: (handled, total) => `步骤 ${handled} / ${total}`,
    taskSessions: (used, limit) => `任务会话 ${used} / ${limit}`,
    stepsDone: (done, total) => `执行步骤 ${done} / ${total} 完成`,
    stepFailed: (step) => `第 ${step} 步失败`,
    stepsDoneLastKnown: (done, total) => `步骤 ${done} / ${total} 完成（最后已知）`,
    failurePill: (count) => `含失败 ${count}`,
    failureTag: "含失败",
    failedRuns: (count) => `含 ${count} 次失败`,
    lastFailure: "最近失败",
    disconnected: "已断开",
    idle: "空闲",
    connecting: "正在连接",
    running: "运行中",
    staleTitle: "实时连接中断 · 正在重连",
    staleUpdate: (clock) => `最后更新 ${clock}`,
    staleAria: "实时连接中断，正在自动重连",
    recentCalls: "最近调用",
    noCalls: "暂无调用",
    recentTasks: "最近任务",
    taskCount: (count) => `${count} 条`,
    viewAllRuns: "查看全部运行记录",
    runsMeta: "Runs 只保留运行元数据",
    runHistory: "历史运行",
    runHistoryCount: (count) => `${count} 条`,
    runPrefix: "运行",
    runUnknown: "—",
    filterLabel: "调用筛选",
    filter: { all: "调用", files: "文件", runs: "运行" },
    listAria: "当前任务的调用",
    feedNote: (count) => `另 ${count} 次已完成运行已收进执行胶片`,
    footer: "AI 自动执行 · 操作员仅观察 · 当前无需操作",
    emptyTitle: "当前没有 AI 任务",
    emptyHint: "等待 AI 客户端通过 MCP 接入本机",
    untitled: "未命名任务",
    outputLive: "输出实时更新",
    planTitle: "AI 计划",
    planListAria: "AI 计划",
    planCount: (count) => `${count} 步`,
    frozenAt: (clock) => `停于 ${clock}`,
    viewRecentPrefix: "查看最近任务",
    currentTaskPrefix: "当前任务",
    callGroupPrefix: "当前调用",
    planAria: (done, failed, pending, total) => `AI 计划：${done} 完成 / ${failed} 失败 / ${pending} 待执行（共 ${total} 步）`,
    stepWord: {
      full: { pending: "待执行", active: "进行中", done: "已完成", failed: "失败", waiting: "等待中" },
      compact: { pending: "待执行", active: "进行中", done: "完成", failed: "失败", waiting: "等待中" },
      stale: { pending: "待执行", active: "运行中", done: "完成", failed: "失败", waiting: "等待中" }
    },
    taskWord: { running: "运行中", handed_over: "已交接", completed: "已完成", aborted: "已中止", expired: "已过期" },
    callWord: {
      pending: "待执行",
      running: "进行中",
      waiting: "等待中",
      done: "已完成",
      failed: "失败",
      denied: "未执行",
      cancelled: "已取消",
      expired: "已过期",
      refused: "未执行"
    },
    runWord: {
      done: "完成",
      failed: "失败",
      timedOut: "超时",
      cancelled: "已取消",
      signalled: "已终止",
      running: "运行中",
      expired: "已过期",
      unknown: "未知"
    }
  },
  en: {
    autoMode: "Automatic",
    currentTask: "Current task",
    stepOf: (handled, total) => `Step ${handled} / ${total}`,
    taskSessions: (used, limit) => `Task sessions ${used} / ${limit}`,
    stepsDone: (done, total) => `${done} / ${total} steps done`,
    stepFailed: (step) => `step ${step} failed`,
    stepsDoneLastKnown: (done, total) => `${done} / ${total} steps done (last known)`,
    failurePill: (count) => `${count} failed run${count === 1 ? "" : "s"}`,
    failureTag: "Failed run",
    failedRuns: (count) => `${count} failed run${count === 1 ? "" : "s"}`,
    lastFailure: "Last failure",
    disconnected: "Disconnected",
    idle: "Idle",
    connecting: "Connecting",
    running: "Running",
    staleTitle: "Live connection lost · Reconnecting",
    staleUpdate: (clock) => `Last update ${clock}`,
    staleAria: "Live connection lost; reconnecting automatically",
    recentCalls: "Recent calls",
    noCalls: "No calls yet",
    recentTasks: "Recent tasks",
    taskCount: (count) => `${count}`,
    viewAllRuns: "View all run history",
    runsMeta: "Runs keeps run metadata only",
    runHistory: "Run history",
    runHistoryCount: (count) => `${count}`,
    runPrefix: "Run",
    runUnknown: "—",
    filterLabel: "Filter calls",
    filter: { all: "Calls", files: "Files", runs: "Runs" },
    listAria: "Calls in this task",
    feedNote: (count) => `${count} earlier completed run${count === 1 ? " is" : "s are"} in the execution film`,
    footer: "AI runs automatically · Operator observes only · No action needed",
    emptyTitle: "No AI task right now",
    emptyHint: "Waiting for an AI client to connect through MCP on this machine",
    untitled: "Untitled task",
    outputLive: "Output updating live",
    planTitle: "AI plan",
    planListAria: "AI plan",
    planCount: (count) => `${count} steps`,
    frozenAt: (clock) => `Stopped at ${clock}`,
    viewRecentPrefix: "View recent task",
    currentTaskPrefix: "Current task",
    callGroupPrefix: "Current call",
    planAria: (done, failed, pending, total) => `AI plan: ${done} done / ${failed} failed / ${pending} pending (${total} steps)`,
    stepWord: {
      full: { pending: "Pending", active: "In progress", done: "Done", failed: "Failed", waiting: "Waiting" },
      compact: { pending: "Pending", active: "In progress", done: "Done", failed: "Failed", waiting: "Waiting" },
      stale: { pending: "Pending", active: "Running", done: "Done", failed: "Failed", waiting: "Waiting" }
    },
    taskWord: { running: "Running", handed_over: "Handed over", completed: "Completed", aborted: "Aborted", expired: "Expired" },
    callWord: {
      pending: "Pending",
      running: "In progress",
      waiting: "Waiting",
      done: "Done",
      failed: "Failed",
      denied: "Not run",
      cancelled: "Cancelled",
      expired: "Expired",
      refused: "Not run"
    },
    runWord: {
      done: "Done",
      failed: "Failed",
      timedOut: "Timed out",
      cancelled: "Cancelled",
      signalled: "Terminated",
      running: "Running",
      expired: "Expired",
      unknown: "Unknown"
    }
  }
};

/* ── Pure formatting helpers ─────────────────────────────────────────────────────────────── */

function joinAria(locale: Locale, parts: Array<string | null | undefined | false>): string {
  return parts.filter((part): part is string => typeof part === "string" && part !== "").join(locale === "zh" ? "，" : ", ");
}

function pad2(value: number): string {
  return String(value).padStart(2, "0");
}

/** `00:18` (or `1:02:03` past an hour) for task timers; null when unknown. */
function formatElapsed(ms: number | null): string | null {
  if (ms === null || !Number.isFinite(ms)) return null;
  const total = Math.max(0, Math.floor(ms / 1000));
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const seconds = total % 60;
  return hours > 0 ? `${hours}:${pad2(minutes)}:${pad2(seconds)}` : `${pad2(minutes)}:${pad2(seconds)}`;
}

/** `0.3s`, `12s`, `2m 5s` for a finished call; empty when the duration is not known. */
function formatShortDuration(ms: number | null): string {
  if (ms === null || !Number.isFinite(ms) || ms < 0) return "";
  if (ms < 10_000) return `${(Math.round(ms / 100) / 10).toFixed(1)}s`;
  if (ms < 60_000) return `${Math.round(ms / 1000)}s`;
  const minutes = Math.floor(ms / 60_000);
  const seconds = Math.round((ms % 60_000) / 1000);
  return seconds > 0 ? `${minutes}m ${seconds}s` : `${minutes}m`;
}

function callTone(state: AiCallState): CallTone {
  switch (state) {
    case "done":
      return "done";
    case "running":
      return "live";
    case "failed":
      return "fail";
    case "waiting":
      return "wait";
    case "pending":
      return "pending";
    default:
      return "idle";
  }
}

/** The 3 newest calls for A. Settled calls win (the active one already sits in the plan), and the
 *  result is shown in chronological order like the mockup. Pending calls never pad the list. */
function pickRecentCalls(view: AiTaskView | null): AiCallView[] {
  if (view === null) return [];
  const indexed = view.cards.map((call, index) => ({ call, index }));
  const newest = [...indexed].sort((left, right) => {
    const a = left.call.call.startedAtMs ?? -Infinity;
    const b = right.call.call.startedAtMs ?? -Infinity;
    if (a !== b) return b - a;
    return right.index - left.index;
  });
  const active = (call: AiCallView): boolean => call.state === "running" || call.state === "waiting";
  const settled = newest.filter((entry) => !active(entry.call) && entry.call.state !== "pending");
  const pool = settled.length >= 3 ? settled : newest.filter((entry) => entry.call.state !== "pending");
  return pool.slice(0, 3).reverse().map((entry) => entry.call);
}

/** A terminal `runs.exec` call is a Run already indexed by the execution film / run history: B's
 *  calls feed leaves it out (the mockup's `调用 6` = 5 files + 1 current run, with the 4 earlier
 *  runs in the film), and a pending card is not a call yet. */
function isFeedHidden(call: AiCallView): boolean {
  if (call.state === "pending") return true;
  return call.tool === "runs.exec" && call.state !== "running" && call.state !== "waiting";
}

function filterBucket(call: AiCallView, filter: OpsFilter): boolean {
  if (filter === "files") return call.tool.startsWith("files.");
  if (filter === "runs") return call.tool.startsWith("runs.");
  return true;
}

/** B's calls feed: planned calls in plan order (step by step), then unplanned calls newest-first;
 *  a flat (unplanned) task is a timeline and reads newest-first. */
function orderedCallCards(view: AiTaskView, filter: OpsFilter): AiCallView[] {
  const pool = view.cards.filter((call) => !isFeedHidden(call) && filterBucket(call, filter));
  if (!view.hasPlan) return [...pool].reverse();
  const plannedTraces = new Set(view.steps.flatMap((step) => step.calls.map((call) => call.trace)));
  const planned = pool.filter((call) => plannedTraces.has(call.trace));
  const matched = new Set(pool.map((call) => call.trace));
  const unplanned = [...view.unplanned].reverse().filter((call) => matched.has(call.trace));
  return [...planned, ...unplanned];
}

/** B's filter chip counts, over the same feed cards (pending cards and film runs excluded). */
function feedCounts(view: AiTaskView): { all: number; files: number; runs: number } {
  const cards = view.cards.filter((call) => !isFeedHidden(call));
  return {
    all: cards.length,
    files: cards.filter((call) => call.tool.startsWith("files.")).length,
    runs: cards.filter((call) => call.tool.startsWith("runs.")).length
  };
}

/** Tool chips (+ the active call's sentence for the running step) for A's full plan. Terminal
 *  `runs.exec` calls are indexed by the execution film, so they do not clutter a step's tools;
 *  a step that only has such a run still names `runs.exec` rather than showing nothing. */
function stepMetaContent(step: AiStepView, withTitle: boolean): ReactNode {
  const visible = step.calls.filter((call) => !isFeedHidden(call));
  const source = visible.length > 0 ? visible : step.calls.filter((call) => call.state !== "pending");
  const tools: string[] = [];
  for (const call of source) if (!tools.includes(call.tool)) tools.push(call.tool);
  const active = step.state === "active" || step.state === "waiting";
  const focus = active ? [...source].reverse().find((call) => call.state === "running" || call.state === "waiting") ?? null : null;
  const detail = withTitle && focus !== null && focus.title !== "" && focus.title !== step.title ? focus.title : null;
  if (tools.length === 0 && detail === null) return null;
  return (
    <>
      {tools.slice(0, 3).map((tool) => (
        <code key={tool}>{tool}</code>
      ))}
      {tools.length > 3 && <span className="dx-step-more">+{tools.length - 3}</span>}
      {detail !== null && <span className="dx-step-detail">{detail}</span>}
    </>
  );
}

type RunRow = {
  key: string;
  trace: string | null;
  ordinal: number;
  command: string;
  atMs: number | null;
  tone: RunTone;
  word: string;
};

/** One derived run entry → read-only history row. Never invents an exit code or a state:
 *  the frame/session word and the call state are the only sources. */
function runRowOf(entry: TaskRunEntry, copy: DesktopCopy): RunRow {
  const raw = entry.stateWord.toLowerCase();
  const call = entry.callState;
  let tone: RunTone = "neutral";
  let word = copy.runWord.unknown;
  if (raw === "timed_out" || raw === "timeout") {
    tone = "failed";
    word = copy.runWord.timedOut;
  } else if (raw === "signalled") {
    tone = "failed";
    word = copy.runWord.signalled;
  } else if (raw === "failed" || raw === "error") {
    tone = "failed";
    word = copy.runWord.failed;
  } else if (call === "failed" || call === "denied" || call === "refused") {
    tone = "failed";
    word = copy.runWord.failed;
  } else if (raw === "cancelled" || raw === "canceled" || call === "cancelled") {
    tone = "neutral";
    word = copy.runWord.cancelled;
  } else if (
    raw === "succeeded" ||
    raw === "success" ||
    raw === "ok" ||
    raw === "completed" ||
    raw === "complete" ||
    raw === "done" ||
    call === "done"
  ) {
    tone = "done";
    word = copy.runWord.done;
  } else if (
    call === "running" ||
    call === "waiting" ||
    call === "pending" ||
    raw === "running" ||
    raw === "open" ||
    raw === "started" ||
    raw === "pending"
  ) {
    tone = "running";
    word = copy.runWord.running;
  } else if (call === "expired" || raw === "expired") {
    tone = "neutral";
    word = copy.runWord.expired;
  }
  const fallback = entry.call !== null && entry.call.tool !== "" ? entry.call.tool : copy.runUnknown;
  const command = entry.commandHint.trim() !== "" ? entry.commandHint.trim() : fallback;
  return { key: entry.key, trace: entry.callTrace, ordinal: entry.ordinal, command, atMs: entry.startedAtMs ?? null, tone, word };
}

/* ── Icons ────────────────────────────────────────────────────────────────────────────────── */

function Glyph({ kind, size = 12 }: { kind: GlyphKind; size?: number }) {
  if (kind === "hollow") return <i className="dx-hollow" aria-hidden="true" />;
  if (kind === "dot") return <i className="dx-dot" aria-hidden="true" />;
  const base = { width: size, height: size, viewBox: "0 0 24 24", "aria-hidden": true, focusable: "false" } as const;
  switch (kind) {
    case "play":
      return (
        <svg {...base} fill="currentColor">
          <path d="M8 5.5v13l11-6.5-11-6.5Z" />
        </svg>
      );
    case "check":
      return (
        <svg {...base} fill="none" stroke="currentColor" strokeWidth={3} strokeLinecap="round" strokeLinejoin="round">
          <path d="m5 12.5 4.5 4.5L19 7" />
        </svg>
      );
    case "x":
      return (
        <svg {...base} fill="none" stroke="currentColor" strokeWidth={3} strokeLinecap="round">
          <path d="M6 6l12 12M18 6 6 18" />
        </svg>
      );
    case "warn":
      return (
        <svg {...base} fill="none" stroke="currentColor" strokeWidth={1.8} strokeLinecap="round" strokeLinejoin="round">
          <path d="M12 4 3.5 19h17L12 4Z" />
          <path d="M12 10v4.4M12 17.2v.1" />
        </svg>
      );
    case "shield":
      return (
        <svg {...base} fill="none" stroke="currentColor" strokeWidth={1.8} strokeLinecap="round" strokeLinejoin="round">
          <path d="M12 3 5.2 5.9v5.2c0 4.4 2.8 7.6 6.8 9 4-1.4 6.8-4.6 6.8-9V5.9L12 3Z" />
          <path d="m9 11.6 2.2 2.2 4-4.2" />
        </svg>
      );
    case "reconnect":
      return (
        <svg {...base} fill="none" stroke="currentColor" strokeWidth={1.8} strokeLinecap="round" strokeLinejoin="round">
          <path d="M20 11a8 8 0 0 0-14.9-2M4 5v4h4M4 13a8 8 0 0 0 14.9 2M20 19v-4h-4" />
        </svg>
      );
    case "arrow":
      return (
        <svg {...base} fill="none" stroke="currentColor" strokeWidth={2} strokeLinecap="round" strokeLinejoin="round">
          <path d="M5 12h13M13 6l6 6-6 6" />
        </svg>
      );
    case "film":
      return (
        <svg {...base} fill="none" stroke="currentColor" strokeWidth={1.8} strokeLinecap="round" strokeLinejoin="round">
          <rect x="3" y="5" width="18" height="14" rx="2.5" />
          <path d="M7.5 5v14M16.5 5v14" />
        </svg>
      );
    default:
      return null;
  }
}

function StepCircle({ state, stale }: { state: AiStepState; stale: boolean }) {
  if (state === "done") {
    return (
      <span className="dx-step-ico dx-step-ico-done" aria-hidden="true">
        <Glyph kind="check" size={10} />
      </span>
    );
  }
  if (state === "failed") {
    return (
      <span className="dx-step-ico dx-step-ico-failed" aria-hidden="true">
        <Glyph kind="x" size={10} />
      </span>
    );
  }
  if (state === "pending") return <span className="dx-step-ico dx-step-ico-pending" aria-hidden="true" />;
  return (
    <span className={`dx-step-ico ${stale ? "dx-step-ico-stale" : "dx-step-ico-current"}`} aria-hidden="true">
      {stale ? <i className="dx-ring" /> : <i className="dx-dot" />}
    </span>
  );
}

function PlanIcon({ state, stale = false }: { state: AiStepState; stale?: boolean }) {
  if (state === "done") {
    return (
      <span className="dx-plan-ico dx-plan-ico-done" aria-hidden="true">
        <Glyph kind="check" size={11} />
      </span>
    );
  }
  if (state === "failed") {
    return (
      <span className="dx-plan-ico dx-plan-ico-failed" aria-hidden="true">
        <Glyph kind="x" size={11} />
      </span>
    );
  }
  if (state === "pending" || stale) return <span className="dx-plan-ico" aria-hidden="true"><i className="dx-ring" /></span>;
  return (
    <span className="dx-plan-ico" aria-hidden="true">
      <i className={`dx-dot${state === "active" ? " dx-dot-pulse" : ""}`} />
    </span>
  );
}

function CallIcon({ state }: { state: AiCallState }) {
  const tone = callTone(state);
  return (
    <span className={`dx-call-ico dx-call-ico-${tone}`} aria-hidden="true">
      {tone === "done" ? <Glyph kind="check" size={10} /> : null}
      {tone === "live" ? <Glyph kind="play" size={10} /> : null}
      {tone === "fail" ? <Glyph kind="x" size={10} /> : null}
      {tone === "wait" ? <i className="dx-dot" /> : null}
    </span>
  );
}

/* ── Small read-only pieces ──────────────────────────────────────────────────────────────── */

/** A's `最近调用` card: title + duration/state, then tool + state. */
function RecentCallCard({ call, copy }: { call: AiCallView; copy: DesktopCopy }) {
  const tone = callTone(call.state);
  const stateWord = copy.callWord[call.state];
  const duration = call.state === "done" ? formatShortDuration(call.durationMs ?? call.call.ms) : "";
  return (
    <div className={`dx-call dx-call-${tone}`} data-lf-recent-call={call.trace} data-lf-call={call.trace} data-lf-call-state={call.state}>
      <CallIcon state={call.state} />
      <div className="dx-call-main">
        <div className="dx-call-head">
          <span className="dx-call-title">{call.title}</span>
          {tone === "done" ? (
            duration !== "" ? <span className="dx-call-time">{duration}</span> : <span className="dx-call-state dx-call-state-done">{stateWord}</span>
          ) : (
            <span className={`dx-call-state dx-call-state-${tone}`}>{tone === "live" && <i className="dx-dot dx-dot-ink dx-dot-pulse" aria-hidden="true" />}{stateWord}</span>
          )}
        </div>
        <div className="dx-call-meta">
          <code>{call.tool}</code>
          {tone === "done" && <span className="dx-call-state dx-call-state-done">{stateWord}</span>}
        </div>
      </div>
    </div>
  );
}

/** B's calls feed card: title + duration/state, then tool + argument digest (or the live hint). */
function FeedCallCard({ call, copy, locale }: { call: AiCallView; copy: DesktopCopy; locale: Locale }) {
  const tone = callTone(call.state);
  const stateWord = copy.callWord[call.state];
  const duration = call.state === "done" ? formatShortDuration(call.durationMs ?? call.call.ms) : "";
  const meta = dCallMeta(call);
  const runsTool = call.tool.startsWith("runs.");
  // Runs calls never repeat the command here (the Run window owns it); a running run says the
  // output is updating, every other call shows its scrubbed argument digest.
  const target =
    tone === "live"
      ? runsTool
        ? copy.outputLive
        : meta !== call.title
          ? meta
          : ""
      : runsTool
        ? ""
        : meta !== call.title
          ? meta
          : "";
  const liveAria = tone === "live" ? joinAria(locale, [copy.callGroupPrefix, call.title, stateWord]) : undefined;
  return (
    <div
      className={`dx-call dx-call-${tone}`}
      data-lf-call={call.trace}
      data-lf-call-state={call.state}
      role={tone === "live" ? "group" : undefined}
      aria-label={liveAria}
    >
      <CallIcon state={call.state} />
      <div className="dx-call-main">
        <div className="dx-call-head">
          <span className="dx-call-title">{call.title}</span>
          {tone === "live" || tone === "wait" ? (
            <span className="dx-call-state dx-call-state-live">
              {tone === "live" && <i className="dx-dot dx-dot-ink dx-dot-pulse" aria-hidden="true" />}
              {stateWord}
            </span>
          ) : tone === "fail" ? (
            <span className="dx-call-state dx-call-state-fail">{stateWord}</span>
          ) : tone === "done" ? (
            duration !== "" ? <span className="dx-call-time">{duration}</span> : <span className="dx-call-state dx-call-state-done">{stateWord}</span>
          ) : (
            <span className="dx-call-state">{stateWord}</span>
          )}
        </div>
        <div className="dx-call-meta">
          <code>{call.tool}</code>
          {target !== "" && <span className="dx-call-target">{target}</span>}
        </div>
      </div>
    </div>
  );
}

/** One run-history row: `#4 npm run build 19:54 完成` — metadata only, no fabricated exit code. */
function RunHistoryRow({ row }: { row: RunRow }) {
  const time = row.atMs !== null ? dClockMinutes(row.atMs) : null;
  return (
    <div className="dx-hist-row" data-lf-ops-hist-row={row.key} data-lf-ops-hist-state={row.tone}>
      <span className="dx-hist-id">#{row.ordinal}</span>
      <span className="dx-hist-cmd" title={row.command}>{row.command}</span>
      {time !== null && <span className="dx-hist-time">{time}</span>}
      <span className={`dx-hist-st dx-hist-st-${row.tone}`}>
        {row.tone === "done" && <Glyph kind="check" size={11} />}
        {row.tone === "failed" && <Glyph kind="x" size={11} />}
        {row.word}
      </span>
    </div>
  );
}

/** The plan's segmented bar in the failed state: done · failed · in flight · pending (text nearby). */
function PlanBar({ view, copy }: { view: AiTaskView; copy: DesktopCopy }) {
  const total = view.progress?.total ?? view.steps.length;
  if (total <= 0) return null;
  const done = view.progress?.done ?? 0;
  const failed = view.steps.filter((step) => step.state === "failed").length;
  const active = view.steps.filter((step) => step.state === "active" || step.state === "waiting").length;
  const pending = Math.max(0, total - done - failed - active);
  const segments: Array<{ cls: string; count: number }> = [
    { cls: "done", count: done },
    { cls: "failed", count: failed },
    { cls: "active", count: active },
    { cls: "pending", count: pending }
  ].filter((segment) => segment.count > 0);
  return (
    <div className="dx-planbar-block">
      <div className="dx-plan-head">
        <span className="dx-plan-label">{copy.planTitle}</span>
      </div>
      <div
        className="dx-planbar"
        role="progressbar"
        aria-valuemin={0}
        aria-valuemax={total}
        aria-valuenow={done}
        aria-label={copy.planAria(done, failed, pending, total)}
        data-lf-plan-progress="true"
      >
        {segments.map((segment) => (
          <i key={segment.cls} className={`dx-planbar-seg dx-planbar-${segment.cls}`} style={{ flexGrow: segment.count }} />
        ))}
      </div>
    </div>
  );
}

/** One idle recent task row: read-only select, task name + state, failure count / tool + ended time. */
function RecentTaskRow({
  summary,
  copy,
  locale,
  onSelect
}: {
  summary: DesktopTaskSummary;
  copy: DesktopCopy;
  locale: Locale;
  onSelect: (id: string) => void;
}) {
  const task = summary.task;
  const title = task.title.trim() !== "" ? task.title.trim() : copy.untitled;
  const stateWord = summary.running ? copy.taskWord.running : copy.taskWord[task.state];
  const endedAt = task.endedAtMs ?? task.lastActivityMs ?? task.updatedAtMs ?? null;
  const time = endedAt !== null ? dClockSeconds(endedAt) : null;
  const failedCount = summary.failures > 0 ? summary.failures : 1;
  const tool = desktopTaskLastTool(task);
  const stateClass =
    summary.running || task.state === "completed" ? "ok" : task.state === "aborted" || task.state === "expired" ? "aborted" : "neutral";
  return (
    <button
      type="button"
      className="dx-recent-row"
      data-lf-recent-task={task.id}
      data-lf-ops-recent-task={task.id}
      aria-label={joinAria(locale, [copy.viewRecentPrefix, title, stateWord, summary.hasFailure ? copy.failedRuns(failedCount) : null, time])}
      onClick={() => onSelect(task.id)}
    >
      <span className="dx-recent-top">
        <span className="dx-recent-name">{title}</span>
        <span className={`dx-recent-state dx-recent-state-${stateClass}`}>
          {summary.running ? <i className="dx-dot dx-dot-ok" aria-hidden="true" /> : null}
          {task.state === "completed" && !summary.running ? <Glyph kind="check" size={11} /> : null}
          {!summary.running && (task.state === "aborted" || task.state === "expired") ? <i className="dx-hollow" aria-hidden="true" /> : null}
          {stateWord}
        </span>
      </span>
      <span className="dx-recent-bottom">
        <span className="dx-recent-meta">
          {summary.hasFailure && (
            <span className="dx-recent-fail">
              <Glyph kind="warn" size={11} />
              {copy.failedRuns(failedCount)}
            </span>
          )}
          {tool !== null && <code>{tool}</code>}
        </span>
        {time !== null && <span className="dx-recent-time">{time}</span>}
      </span>
    </button>
  );
}

/* ── Sidebar ──────────────────────────────────────────────────────────────────────────────── */

export function DDesktopOps(props: DDesktopProps) {
  const C = useAiCopy();
  const [locale] = useLocale();
  const copy = desktopCopy[locale];
  const { task, view, nowMs } = props;
  const [filter, setFilter] = useState<OpsFilter>("all");

  const running = useMemo(() => desktopRunningTasks(props.allTasks), [props.allTasks]);
  const hasRunning = running.length > 0;
  const disconnected = !props.feedLive && props.tasksState !== "connecting";
  const selectedRunning = task !== null && (task.state === "running" || task.state === "handed_over");
  const selectedHasFailure = task !== null && desktopTaskHasFailure(task);

  let mode: OpsMode;
  if (task === null || view === null) mode = hasRunning ? "empty" : "idle";
  else if (!hasRunning && !selectedRunning) mode = "idle";
  else if (disconnected) mode = "disconnect";
  else if (selectedRunning && selectedHasFailure) mode = "failure";
  else if (running.length >= 2) mode = "multi";
  else mode = "single";
  const idleLike = mode === "idle" || mode === "empty";

  useEffect(() => {
    setFilter("all");
  }, [task?.id]);

  const tail = task !== null ? props.tails.byTask[task.id] ?? null : null;
  const selected = useMemo(
    () => (task !== null ? desktopSelectedSummary(task, tail, nowMs) : null),
    [task, tail, nowMs]
  );
  const idleRows = useMemo(
    () => (idleLike && props.allTasks.length > 0 ? desktopTaskSummaries(props.allTasks.slice(0, 8), props.tails, nowMs) : []),
    [idleLike, props.allTasks, props.tails, nowMs]
  );

  const quota = task !== null ? aiTaskSessionQuota(task) : null;
  const title = task !== null && task.title.trim() !== "" ? task.title.trim() : C.untitledTask;
  const taskWord = task !== null ? copy.taskWord[task.state] : copy.idle;

  const failures = selected?.failures ?? (task !== null ? desktopTaskFailures(task) : 0);
  const shownFailures = failures > 0 ? failures : 1;
  const plan = dPlanDisplay(view);
  const doneSteps = view?.progress?.done ?? 0;
  const totalSteps = view?.progress?.total ?? (view !== null ? view.steps.length : 0);
  const failedStep = view !== null ? view.steps.find((step) => step.state === "failed") ?? null : null;
  const failedCall = view !== null ? [...view.cards].reverse().find((call) => call.state === "failed") ?? null : null;
  const focusCall =
    selected?.activeCall ?? (view !== null && view.cards.length > 0 ? view.cards[view.cards.length - 1]! : null);
  const focusMeta = focusCall !== null ? dCallMeta(focusCall) : "";

  const failureElapsed =
    selected?.elapsedMs ??
    (task !== null && task.startedAtMs !== null && selectedRunning ? Math.max(0, nowMs - task.startedAtMs) : null);
  const failureElapsedText = formatElapsed(failureElapsed);
  // Same last-known reference as the stage (observation update, else task activity), so the
  // sidebar `停于` and the Run `计时停于` agree during disconnect.
  const frozenRef = props.observation.updatedAtMs ?? task?.updatedAtMs ?? task?.lastActivityMs ?? null;
  const frozenElapsed =
    task !== null && task.startedAtMs !== null && frozenRef !== null ? Math.max(0, frozenRef - task.startedAtMs) : null;
  const frozenText = formatElapsed(frozenElapsed);
  const lastUpdate = frozenRef !== null ? dClockSeconds(frozenRef) : null;

  const runViews = useMemo(() => {
    if (task === null || (mode !== "failure" && mode !== "disconnect" && mode !== "single")) return [];
    return taskRunEntries(task, props.observation).map((entry) => runRowOf(entry, copy));
  }, [task, mode, props.observation, copy]);
  const terminalRuns = useMemo(() => runViews.filter((row) => row.tone !== "running"), [runViews]);
  const historyRows = useMemo(() => [...terminalRuns].reverse().slice(0, 4), [terminalRuns]);
  const completedRunCount = useMemo(() => runViews.filter((row) => row.tone === "done").length, [runViews]);

  // A run's task-row command comes from the derived run entry (`npm run test:e2e …`) rather than
  // the raw JSON args summary; other tools keep their scrubbed argument digest.
  const focusCommand =
    focusCall !== null && focusCall.tool === "runs.exec"
      ? runViews.find((row) => row.trace === focusCall.trace)?.command ?? ""
      : focusMeta;

  const feed = view !== null ? feedCounts(view) : { all: 0, files: 0, runs: 0 };
  const filterDefs: Array<[OpsFilter, string, number]> = [
    ["all", copy.filter.all, feed.all],
    ["files", copy.filter.files, feed.files],
    ["runs", copy.filter.runs, feed.runs]
  ];
  const orderedCards = view !== null ? orderedCallCards(view, filter) : [];
  const recentCalls = pickRecentCalls(view);

  /** Footer for the idle/empty sidebar: read-only exits plus the automatic-mode line. */
  const idleFooter = (
    <div className="dx-ops-foot dx-ops-foot-idle" data-lf-ops-foot="true">
      <div className="dx-ops-links">
        <button
          type="button"
          className="dx-link"
          data-lf-view-access="true"
          data-lf-ops-view-access="true"
          onClick={props.onOpenMCP}
        >
          {C.viewAccess}
          <Glyph kind="arrow" size={11} />
        </button>
        {!props.remote && (
          <button
            type="button"
            className="dx-link"
            data-lf-ops-runs-link="true"
            onClick={() => props.onOpenLocalTool("runs")}
          >
            {copy.viewAllRuns}
            <Glyph kind="arrow" size={11} />
          </button>
        )}
      </div>
      {!props.remote && (
        <div className="dx-ops-meta" data-lf-ops-runs-meta="true">
          {copy.runsMeta}
        </div>
      )}
      <div className="dx-ops-auto" data-lf-ops-footer="true">
        <Glyph kind="shield" size={14} />
        <span>{copy.footer}</span>
      </div>
    </div>
  );

  /** The idle / no-selection sidebar shares the recent-task list and the read-only exits. */
  if (task === null || view === null || mode === "idle") {
    const staleLine =
      disconnected ? (
        <div className="dx-stale" role="status" data-lf-ops-stale="true" aria-label={copy.staleAria}>
          <Glyph kind="reconnect" size={13} />
          <span className="dx-stale-title">{copy.staleTitle}</span>
          {lastUpdate !== null && <span className="dx-stale-time">{copy.staleUpdate(lastUpdate)}</span>}
        </div>
      ) : null;
    const idleConnecting = mode === "idle" && task === null && view === null && props.tasksState === "connecting";
    const idlePillIsH1 = mode === "idle" && !idleConnecting;
    const pill = idlePillIsH1 ? (
      <h1 className="dx-ops-pill dx-ops-pill-idle" data-lf-ops-pill="idle">
        <i className="dx-hollow" aria-hidden="true" />
        {copy.idle}
      </h1>
    ) : idleConnecting ? (
      <span className="dx-ops-pill dx-ops-pill-idle" data-lf-ops-pill="connecting">
        <i className="dx-hollow" aria-hidden="true" />
        {copy.connecting}
      </span>
    ) : disconnected ? (
        <span className="dx-ops-pill dx-ops-pill-stale" data-lf-ops-pill="disconnect">
          <i className="dx-hollow" aria-hidden="true" />
          {copy.disconnected}
        </span>
      ) : (
        <span className="dx-ops-pill dx-ops-pill-idle" data-lf-ops-pill="running">
          <i className="dx-dot dx-dot-ok" aria-hidden="true" />
          {copy.running}
        </span>
      );
    return (
      <aside
        className={`dx-ops ops dx-ops-${mode}`}
        data-lf-ops="true"
        data-lf-ops-state={mode}
        data-lf-ops-task={task?.id}
        data-lf-ops-disconnect={disconnected ? "true" : undefined}
        data-lf-ops-idle={mode === "idle" ? "true" : undefined}
        aria-label={C.ops}
      >
        <div className="dx-ops-head">
          <div className="dx-ops-brand">{C.ops}</div>
          {pill}
        </div>
        <div className="dx-ops-body" data-lf-ops-body="true">
          {staleLine}
          {mode === "empty" || idleConnecting ? (
            <div className="dx-recents-head">
              <h1 className="dx-h1 dx-recents-h1" data-lf-ops-title="true">{copy.recentTasks}</h1>
              {idleRows.length > 0 && <span className="dx-recents-count">{copy.taskCount(idleRows.length)}</span>}
            </div>
          ) : (
            <div className="dx-recents-head">
              <span className="dx-recents-title">{copy.recentTasks}</span>
              {idleRows.length > 0 && <span className="dx-recents-count">{copy.taskCount(idleRows.length)}</span>}
            </div>
          )}
          {idleRows.length === 0 ? (
            <div className="dx-ops-empty" data-lf-ops-empty="true">
              <div className="dx-ops-empty-title">{copy.emptyTitle}</div>
              <p className="dx-ops-empty-hint">{copy.emptyHint}</p>
            </div>
          ) : (
            <div className="dx-recents" data-lf-ops-recents="true">
              {idleRows.map((summary) => (
                <RecentTaskRow key={summary.task.id} summary={summary} copy={copy} locale={locale} onSelect={props.onSelectTask} />
              ))}
            </div>
          )}
        </div>
        {idleFooter}
      </aside>
    );
  }

  /* From here the selected task and its view exist; modes are multi / single / failure / disconnect. */
  const pill =
    mode === "failure" ? (
      <span className="dx-ops-pill dx-ops-pill-fail" data-lf-ops-pill="failure">
        <Glyph kind="x" size={10} />
        {copy.failurePill(shownFailures)}
      </span>
    ) : mode === "disconnect" ? (
      <span className="dx-ops-pill dx-ops-pill-stale" data-lf-ops-pill="disconnect">
        <i className="dx-hollow" aria-hidden="true" />
        {copy.disconnected}
      </span>
    ) : (
      <span className="dx-ops-pill dx-ops-pill-auto" data-lf-ops-pill={mode}>
        {copy.autoMode}
      </span>
    );

  const taskSub =
    focusCall !== null ? (
      <div className="dx-task-sub">
        <code>{focusCall.tool}</code>
        {focusCommand !== "" && <span className="dx-task-cmd" title={focusCommand}>{focusCommand}</span>}
      </div>
    ) : null;

  const staleBlock =
    mode === "disconnect" ? (
      <div className="dx-stale" role="status" data-lf-ops-stale="true" aria-label={copy.staleAria}>
        <Glyph kind="reconnect" size={13} />
        <span className="dx-stale-title">{copy.staleTitle}</span>
        {lastUpdate !== null && <span className="dx-stale-time">{copy.staleUpdate(lastUpdate)}</span>}
      </div>
    ) : null;

  const planSteps =
    view.hasPlan && view.steps.length > 0 ? (
      <>
        {mode === "failure" && (
          <div className="dx-ops-label" data-lf-ops-plan-label="true">
            <span>{copy.stepsDone(doneSteps, totalSteps)}</span>
            {failedStep !== null && (
              <>
                <span className="dx-sep" aria-hidden="true">·</span>
                <b className="dx-bad">{copy.stepFailed(failedStep.index + 1)}</b>
              </>
            )}
          </div>
        )}
        {mode === "disconnect" && (
          <div className="dx-ops-label" data-lf-ops-plan-label="true">
            <span>{copy.stepsDoneLastKnown(doneSteps, totalSteps)}</span>
          </div>
        )}
        {mode === "failure" || mode === "disconnect" ? (
          <ol className="dx-steps" aria-label={copy.planTitle} data-lf-ops-steps="true">
            {view.steps.map((step) => (
              <li
                key={step.index}
                className={`dx-steps-row dx-steps-row-${step.state}${mode === "disconnect" ? " dx-steps-row-stale" : ""}`}
                data-lf-step={step.index}
                data-lf-step-state={step.state}
                aria-current={step.state === "active" ? "step" : undefined}
              >
                <PlanIcon state={step.state} stale={mode === "disconnect"} />
                <span className="dx-steps-name">{step.title}</span>
                <span className={`dx-steps-right${step.state === "failed" ? " dx-bad" : ""}`}>
                  {copy.stepWord.stale[step.state]}
                </span>
              </li>
            ))}
          </ol>
        ) : null}
      </>
    ) : null;

  const historyBlock =
    (mode === "failure" || mode === "disconnect") && historyRows.length > 0 ? (
      <section className="dx-hist" data-lf-ops-hist="true" aria-label={copy.runHistory}>
        <div className="dx-hist-head">
          <span className="dx-hist-title">{copy.runHistory}</span>
          <span className="dx-hist-count">{copy.runHistoryCount(terminalRuns.length)}</span>
        </div>
        <div className="dx-hist-rows">
          {historyRows.map((row) => (
            <RunHistoryRow key={row.key} row={row} />
          ))}
        </div>
        <div className="dx-hist-note">{copy.runsMeta}</div>
      </section>
    ) : null;

  return (
    <aside
      className={`dx-ops ops dx-ops-${mode}`}
      data-lf-ops="true"
      data-lf-ops-state={mode}
      data-lf-ops-task={task.id}
      data-lf-ops-failure={mode === "failure" ? "true" : undefined}
      data-lf-ops-disconnect={mode === "disconnect" ? "true" : undefined}
      aria-label={C.ops}
    >
      <div className="dx-ops-head">
        <div className="dx-ops-brand">{C.ops}</div>
        {pill}
      </div>
      <div className="dx-ops-body" data-lf-ops-body="true">
        {staleBlock}

        {mode === "multi" && (
          <>
            <div className="dx-cur" data-lf-ops-current="true">
              <div className="dx-cur-top">
                <span className="dx-eyebrow">{copy.currentTask}</span>
                {plan !== null && <span className="dx-cur-plan">{copy.stepOf(plan.handled, plan.total)}</span>}
              </div>
              <h1 className="dx-h1 dx-cur-title" data-lf-ops-title="true" title={title}>{title}</h1>
              <div className="dx-cur-meta">
                <span className={`dx-status dx-status-${selectedRunning ? "ok" : "neutral"}`}>
                  {selectedRunning ? <i className="dx-dot dx-dot-ok" aria-hidden="true" /> : <i className="dx-hollow" aria-hidden="true" />}
                  {taskWord}
                </span>
                {selectedHasFailure && <span className="dx-tag dx-tag-fail">{copy.failureTag}</span>}
                {quota !== null && (
                  <>
                    <span className="dx-sep" aria-hidden="true">·</span>
                    <span className="dx-cur-sessions">{copy.taskSessions(quota.used, quota.limit)}</span>
                  </>
                )}
              </div>
            </div>
            {view.hasPlan && view.steps.length > 0 && (
              <ol className="dx-plan" aria-label={copy.planListAria} data-lf-plan="true" data-lf-ops-plan="true">
                {view.steps.map((step) => {
                  const meta = stepMetaContent(step, true);
                  return (
                    <li
                      key={step.index}
                      className={`dx-step dx-step-${step.state}`}
                      data-lf-step={step.index}
                      data-lf-step-state={step.state}
                      data-lf-step-wrap="true"
                      aria-current={step.state === "active" ? "step" : undefined}
                    >
                      <StepCircle state={step.state} stale={false} />
                      <div className="dx-step-main">
                        <div className="dx-step-top">
                          <span className="dx-step-title">{step.title}</span>
                          <span className={`dx-step-state dx-step-state-${step.state}`}>{copy.stepWord.full[step.state]}</span>
                        </div>
                        {meta !== null && <div className="dx-step-meta">{meta}</div>}
                      </div>
                    </li>
                  );
                })}
              </ol>
            )}
            <section className="dx-recent" aria-label={copy.recentCalls} data-lf-ops-recent-calls="true">
              <div className="dx-recent-head">{copy.recentCalls}</div>
              {recentCalls.length === 0 ? (
                <div className="dx-ops-note">{copy.noCalls}</div>
              ) : (
                <div className="dx-recent-list">
                  {recentCalls.map((call) => (
                    <RecentCallCard key={call.trace} call={call} copy={copy} />
                  ))}
                </div>
              )}
            </section>
          </>
        )}

        {mode === "single" && (
          <>
            <div className="dx-solo" data-lf-ops-current="true">
              <h1 className="dx-h1 dx-solo-title" data-lf-ops-title="true" title={title}>{title}</h1>
              <div className="dx-task-meta">
                {quota !== null && <span>{copy.taskSessions(quota.used, quota.limit)}</span>}
                {plan !== null && (
                  <>
                    <span className="dx-sep" aria-hidden="true">·</span>
                    <span>{copy.stepOf(plan.handled, plan.total)}</span>
                  </>
                )}
                {task.state !== "running" && (
                  <>
                    <span className="dx-sep" aria-hidden="true">·</span>
                    <span className="dx-status dx-status-neutral">
                      <i className="dx-hollow" aria-hidden="true" />
                      {taskWord}
                    </span>
                  </>
                )}
                {selectedHasFailure && (
                  <>
                    <span className="dx-sep" aria-hidden="true">·</span>
                    <span className="dx-tag dx-tag-fail">{copy.failureTag}</span>
                  </>
                )}
              </div>
            </div>
            <div className="dx-filters" role="tablist" aria-label={copy.filterLabel} data-lf-ops-filters="true">
              {filterDefs.map(([key, label, count]) => (
                <button
                  key={key}
                  type="button"
                  role="tab"
                  aria-selected={filter === key}
                  className={`dx-filter${filter === key ? " dx-filter-on" : ""}`}
                  data-lf-ops-filter={key}
                  onClick={() => setFilter(key)}
                >
                  {label}
                  <span className="dx-filter-count">{count}</span>
                </button>
              ))}
            </div>
            <section className="dx-calls" aria-label={copy.listAria} data-lf-ops-calls="true">
              {orderedCards.length === 0 ? (
                <div className="dx-ops-note" data-lf-ops-filter-empty="true">{C.filterEmpty}</div>
              ) : (
                orderedCards.map((call) => <FeedCallCard key={call.trace} call={call} copy={copy} locale={locale} />)
              )}
            </section>
            {completedRunCount > 0 && (
              <div className="dx-feed-note" data-lf-ops-feed-note="true">
                <Glyph kind="film" size={12} />
                <span>{copy.feedNote(completedRunCount)}</span>
              </div>
            )}
            {view.hasPlan && view.steps.length > 0 && (
              <section className="dx-plan-compact" aria-label={copy.planTitle} data-lf-plan="true" data-lf-ops-plan="true">
                <div className="dx-plan-head">
                  <h2 className="dx-plan-title">{copy.planTitle}</h2>
                  <span className="dx-plan-count">{copy.planCount(view.steps.length)}</span>
                </div>
                <ol className="dx-plan-list">
                  {view.steps.map((step) => (
                    <li
                      key={step.index}
                      className={`dx-plan-row dx-plan-row-${step.state}`}
                      data-lf-step={step.index}
                      data-lf-step-state={step.state}
                      aria-current={step.state === "active" ? "step" : undefined}
                    >
                      <PlanIcon state={step.state} />
                      <span className="dx-plan-row-title">{step.title}</span>
                      <span className="dx-sr-only">{copy.stepWord.compact[step.state]}</span>
                    </li>
                  ))}
                </ol>
              </section>
            )}
          </>
        )}

        {mode === "failure" && (
          <>
            <div
              className="dx-task dx-task-fail"
              role="group"
              data-lf-ops-current="true"
              aria-label={joinAria(locale, [
                copy.currentTaskPrefix,
                title,
                taskWord,
                selectedHasFailure ? copy.failureTag : null,
                failureElapsedText
              ])}
            >
              <div className="dx-task-main">
                <div className="dx-task-line">
                  <h1 className="dx-h1 dx-task-title" data-lf-ops-title="true" title={title}>{title}</h1>
                  {selectedHasFailure && <span className="dx-tag dx-tag-fail">{copy.failureTag}</span>}
                </div>
                {taskSub}
              </div>
              <div className="dx-task-side">
                <span className="dx-task-state dx-task-state-ok">
                  <i className="dx-dot dx-dot-ok" aria-hidden="true" />
                  {taskWord}
                </span>
                {failureElapsedText !== null && <span className="dx-task-time">{failureElapsedText}</span>}
              </div>
            </div>
            <div className="dx-failnote" data-lf-ops-failure-summary="true" role="status">
              <Glyph kind="warn" size={13} />
              <div className="dx-failnote-main">
                <span className="dx-failnote-title">{copy.failedRuns(shownFailures)}</span>
                {failedCall !== null && (
                  <span className="dx-failnote-sub">
                    {copy.lastFailure} · {failedCall.title} <code>{failedCall.tool}</code>
                  </span>
                )}
              </div>
            </div>
            {planSteps}
            {historyBlock}
            {view.hasPlan && view.steps.length > 0 && <PlanBar view={view} copy={copy} />}
          </>
        )}

        {mode === "disconnect" && (
          <>
            <div
              className="dx-task dx-task-stale"
              role="group"
              data-lf-ops-current="true"
              aria-label={joinAria(locale, [
                copy.currentTaskPrefix,
                title,
                taskWord,
                frozenText !== null ? copy.frozenAt(frozenText) : null
              ])}
            >
              <div className="dx-task-main">
                <h1 className="dx-h1 dx-task-title" data-lf-ops-title="true" title={title}>{title}</h1>
                {taskSub}
              </div>
              <div className="dx-task-side">
                <span className="dx-task-state dx-task-state-stale">
                  <i className="dx-hollow" aria-hidden="true" />
                  {taskWord}
                </span>
                {frozenText !== null && <span className="dx-task-time">{copy.frozenAt(frozenText)}</span>}
              </div>
            </div>
            {planSteps}
            {historyBlock}
          </>
        )}
      </div>
      <div className="dx-ops-foot" data-lf-ops-foot="true">
        <div className="dx-ops-auto" data-lf-ops-footer="true">
          <Glyph kind="shield" size={14} />
          <span>{copy.footer}</span>
        </div>
      </div>
    </aside>
  );
}
