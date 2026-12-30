/**
 * Pure model for the 2026-12-27 one-task/one-thread workbench: the home status pill and the
 * read-only task thread entries (calls + inline output/screenshot/file attachment).
 *
 * Honest by construction: every entry comes from existing records — the task document's calls,
 * the observation stream's bounded frames, and the call's own args/reason. There is no user
 * prompt (the protocol does not record one) and no fabricated output or result. A call with no
 * frame has no output; an ended call with no reason gets no invented failure sentence.
 */
import {
  desktopRunningTasks,
  desktopTaskHasFailure
} from "./dDesktopModel";
import type { AiCallState, AiTask, AiTaskView } from "./localAiModel";
import type { ObserveState, ObservedFrame } from "./observeState";

export type HomeStatusKind =
  | "waiting"
  | "idle"
  | "history"
  | "running"
  | "handed_over"
  | "paused"
  | "disconnected"
  | "reconnecting"
  | "failed"
  | "connecting";

export type HomeStatus = {
  kind: HomeStatusKind;
  tone: "operating" | "warn" | "muted" | "idle" | "stale";
  text: string;
};

export type HomeLocale = "zh" | "en";

/**
 * The home topbar status: no AI client, idle, running, paused, AI detached, reconnecting, failed,
 * history. `remote` never claims local AI activity or the local pause; `connectedClients` is the
 * number of live/recent AI credentials from `/api/local/clients` (null while unknown/unreadable),
 * so a connected-but-idle AI is not reported as "waiting for an AI client".
 */
export function homeStatus(input: {
  tasks: readonly AiTask[];
  selected: AiTask | null;
  operatorPaused: boolean;
  feedLive: boolean;
  /**
   * Whether this feed ever reached `live`. When false, a not-yet-live feed is still connecting and
   * must not be reported as a lost connection (only after a prior live period is that honest).
   * Defaults true so existing callers keep the reconnect semantics.
   */
  feedEverLive?: boolean;
  tasksState: "connecting" | "ok" | "failed";
  remote?: boolean;
  connectedClients?: number | null;
  locale?: HomeLocale;
}): HomeStatus {
  const {
    tasks,
    selected,
    operatorPaused,
    feedLive,
    feedEverLive = true,
    tasksState,
    remote = false,
    connectedClients = null
  } = input;
  const en = input.locale === "en";
  const t = (zh: string, english: string): string => (en ? english : zh);
  if (tasksState === "failed" && tasks.length === 0 && selected === null) {
    return {
      kind: "failed",
      tone: "warn",
      text: remote ? t("只读任务列表读取失败", "Could not read the remote task list") : t("任务列表读取失败", "Could not read the task list")
    };
  }
  if (!feedLive && (!feedEverLive || tasksState === "connecting")) {
    return { kind: "connecting", tone: "muted", text: t("连接中…", "Connecting…") };
  }
  if (!feedLive) {
    return { kind: "reconnecting", tone: "stale", text: t("实时连接中断 · 正在重连", "Live connection lost · Reconnecting") };
  }
  const known = selected !== null && !tasks.some((task) => task.id === selected.id) ? [...tasks, selected] : tasks;
  const running = desktopRunningTasks(known);
  if (selected !== null && selected.state === "running" && selected.aiDetached) {
    return {
      kind: "disconnected",
      tone: "warn",
      text: remote ? t("只读观察 · AI 已断开", "Read-only · AI disconnected") : t("AI 已断开", "AI disconnected")
    };
  }
  if (!remote && (operatorPaused || running.some((task) => task.paused))) {
    return { kind: "paused", tone: "warn", text: t("AI 已暂停", "AI paused") };
  }
  if (remote && running.some((task) => task.paused)) {
    return { kind: "paused", tone: "warn", text: t("只读观察 · AI 已暂停", "Read-only · AI paused") };
  }
  if (running.length > 0) {
    const count = running.length;
    const failing = running.filter(desktopTaskHasFailure);
    const selectedFailing = selected !== null && failing.some((task) => task.id === selected.id);
    if (remote) {
      if (failing.length > 0) {
        const text = en
          ? `Read-only · ${count} ${count === 1 ? "task" : "tasks"} running · a step failed`
          : `只读观察 · ${count} 个任务运行中 · 有失败步骤`;
        return { kind: "failed", tone: "warn", text };
      }
      return {
        kind: "running",
        tone: "operating",
        text: en ? `Read-only · ${count} ${count === 1 ? "task" : "tasks"} running` : `只读观察 · ${count} 个任务运行中`
      };
    }
    if (failing.length > 0) {
      const text = selectedFailing
        ? t("当前任务有失败步骤", "Current task has a failed step")
        : count === 1
          ? t("1 个任务运行中 · 有失败步骤", "1 task running · a step failed")
          : t(`${count} 个任务运行中 · 有失败步骤`, `${count} tasks running · a step failed`);
      return { kind: "failed", tone: "warn", text };
    }
    if (count === 1 && selected !== null && selected.id !== running[0]!.id) {
      // Viewing a history record while another task is still running is not "AI is working on
      // what you see": name the running task count instead. With no selection, or the selected
      // task being that one running task, the original wording stays.
      return { kind: "running", tone: "operating", text: t("1 个任务运行中", "1 task running") };
    }
    if (count === 1) return { kind: "running", tone: "operating", text: t("AI 正在操作", "AI is working") };
    return { kind: "running", tone: "operating", text: en ? `${count} tasks running` : `${count} 个任务运行中` };
  }
  // A legacy handed-over task keeps its place as active work, but the AI is paused and there is no
  // live card: report the handover instead of claiming AI activity or an empty machine.
  if (known.some((task) => task.state === "handed_over")) {
    return {
      kind: "handed_over",
      tone: "muted",
      text: remote ? t("只读观察 · 已交接", "Read-only · handed over") : t("已交接 · AI 已暂停", "Handed over · AI paused")
    };
  }
  if (remote) {
    return {
      kind: "idle",
      tone: "idle",
      text: t("只读观察 · 没有运行中的任务", "Read-only · no task running")
    };
  }
  if (tasks.length === 0) {
    if (connectedClients !== null && connectedClients > 0) {
      return { kind: "idle", tone: "idle", text: t("AI 已连接 · 当前没有任务", "AI connected · no task right now") };
    }
    if (connectedClients === 0) {
      return { kind: "waiting", tone: "idle", text: t("还没有 AI 连接", "No AI connected yet") };
    }
    // The client count has not been read (or the read failed): stay neutral instead of guessing.
    return { kind: "idle", tone: "idle", text: t("空闲 · 当前没有任务", "Idle · no task right now") };
  }
  if (selected !== null && selected.state !== "running") {
    return { kind: "history", tone: "idle", text: t("AI 空闲", "AI idle") };
  }
  return { kind: "idle", tone: "idle", text: t("AI 空闲", "AI idle") };
}

/** Two-digit clock in the page's local time: `HH:MM` or `HH:MM:SS`. */
export function formatClock(ms: number | null | undefined, seconds = false): string | null {
  if (typeof ms !== "number" || !Number.isFinite(ms)) return null;
  const date = new Date(ms);
  const hh = String(date.getHours()).padStart(2, "0");
  const mm = String(date.getMinutes()).padStart(2, "0");
  if (!seconds) return `${hh}:${mm}`;
  return `${hh}:${mm}:${String(date.getSeconds()).padStart(2, "0")}`;
}

/** A compact duration: `0.4s`, `1.8s`, `12s`, `1m 05s`. */
export function formatDuration(ms: number | null | undefined): string | null {
  if (typeof ms !== "number" || !Number.isFinite(ms) || ms < 0) return null;
  if (ms < 10_000) return `${(ms / 1000).toFixed(1)}s`;
  const total = Math.round(ms / 1000);
  if (total < 60) return `${total}s`;
  const minutes = Math.floor(total / 60);
  const seconds = total % 60;
  return `${minutes}m ${String(seconds).padStart(2, "0")}s`;
}

/** The state word for a task: the paused flag wins over the wire state. */
export function taskStateLabel(
  task: Pick<AiTask, "state" | "paused">,
  locale: HomeLocale = "zh",
  context: { globalPaused?: boolean; failed?: boolean } = {}
): { label: string; tone: "ok" | "warn" | "muted" | "bad" } {
  const en = locale === "en";
  if ((task.paused || context.globalPaused === true) && task.state === "running") {
    return { label: en ? "Paused" : "已暂停", tone: "warn" };
  }
  if (task.state === "running" && context.failed === true) {
    return { label: en ? "Running · a step failed" : "进行中 · 有失败步骤", tone: "warn" };
  }
  switch (task.state) {
    case "running":
      return { label: en ? "Running" : "进行中", tone: "ok" };
    case "handed_over":
      return { label: en ? "Handed over" : "已交接", tone: "muted" };
    case "completed":
      return { label: en ? "Completed" : "已完成", tone: "ok" };
    case "aborted":
      return { label: en ? "Stopped" : "已中止", tone: "bad" };
    default:
      return { label: en ? "Expired" : "已过期", tone: "muted" };
  }
}

/** The origin line: the credential source (always known) and the self-reported client (when present). */
export function taskOriginLabel(task: AiTask, locale: HomeLocale = "zh", remote = false, machineName = ""): string {
  const en = locale === "en";
  const source = remote
    ? en
      ? `Group${machineName !== "" ? ` · ${machineName}` : ""}`
      : `群组${machineName !== "" ? ` · ${machineName}` : ""}`
    : en
      ? "This machine AI"
      : "本机 AI";
  const client =
    task.client !== null && task.client.name !== ""
      ? `${task.client.name}${task.client.version !== "" ? ` ${task.client.version}` : ""}`
      : null;
  return client === null ? `${en ? "Source" : "来源"} ${source}` : `${en ? "Source" : "来源"} ${source} · ${en ? "Client" : "客户端"} ${client}`;
}

/** The recent-task row meta: client (or source) and the start time (`HH:MM` today, else `MM-DD HH:MM`). */
export function recentTaskMeta(task: AiTask, nowMs: number, locale: HomeLocale = "zh"): string {
  const en = locale === "en";
  const client =
    task.client !== null && task.client.name !== ""
      ? `${task.client.name}${task.client.version !== "" ? ` ${task.client.version}` : ""}`
      : en
        ? "This machine AI"
        : "本机 AI";
  const at = task.startedAtMs ?? task.updatedAtMs ?? task.lastActivityMs ?? task.endedAtMs;
  if (at === null || !Number.isFinite(at)) return `${client} · ${en ? "time unknown" : "时间未知"}`;
  const date = new Date(at);
  const clock = formatClock(at) ?? "";
  const sameDay = new Date(nowMs).toDateString() === date.toDateString();
  const when = sameDay ? clock : `${String(date.getMonth() + 1).padStart(2, "0")}-${String(date.getDate()).padStart(2, "0")} ${clock}`;
  return `${client} · ${when}`;
}

/** Running tasks besides the selected one, newest activity first (the "others" jump target order). */
export function otherRunningTasks(tasks: readonly AiTask[], selectedId: string | null): AiTask[] {
  return desktopRunningTasks(tasks).filter((task) => task.id !== selectedId);
}

/** How many other tasks besides the selected one are running still. */
export function otherRunningCount(tasks: readonly AiTask[], selectedId: string | null): number {
  return otherRunningTasks(tasks, selectedId).length;
}

/** Ended states from `AiTaskState`; running and handed_over are still live work. */
const ENDED_TASK_STATES: ReadonlySet<AiTask["state"]> = new Set(["completed", "aborted", "expired"]);

/**
 * The device's release/acceptance probe rule for `clear-tests`, mirrored exactly: an explicit
 * (`api`) task only, with the release probe client or an `R-3 … probe` title (case-insensitive
 * "probe"). A real task whose title merely starts with `Release` does not match, and neither do
 * real operator work or automatic records. Running probes still match the test predicate but are
 * not ended.
 */
export function isTestTask(task: Pick<AiTask, "origin" | "title" | "client">): boolean {
  if (task.origin !== "api") return false;
  if (task.client !== null && task.client.name.startsWith("Summrise Release Probe")) return true;
  const title = task.title.trim();
  return title.startsWith("R-3 ") && title.toLowerCase().includes("probe");
}

/** The ended probe tasks `clear-tests` would remove (running probes are counted, never selected). */
export function endedTestTasks(tasks: readonly AiTask[]): AiTask[] {
  return tasks.filter((task) => ENDED_TASK_STATES.has(task.state) && isTestTask(task));
}

/** Number shown on the "Clear test tasks (N)" action. */
export function endedTestTaskCount(tasks: readonly AiTask[]): number {
  return endedTestTasks(tasks).length;
}

/** Lifecycle/bookkeeping tools stay in the record but never render as activity rows. */
const LIFECYCLE_TOOLS: ReadonlySet<string> = new Set(["task.begin", "task.update", "task.status", "task.end", "task.list"]);

export type ThreadOutput = { kind: "text"; text: string; truncated: boolean };

export type ThreadImage = {
  mime: string;
  data: string;
  width: number | null;
  height: number | null;
};

export type ThreadEntry = {
  key: string;
  trace: string | null;
  tool: string;
  title: string;
  state: AiCallState;
  durationMs: number | null;
  elapsedMs: number | null;
  startedAtMs: number | null;
  endedAtMs: number | null;
  argsSummary: string;
  refusal: string | null;
  sessionId: string | null;
  runId: string | null;
  output: ThreadOutput | null;
  image: ThreadImage | null;
  /** A file path an attachment strip may show (only for `files.*` calls with a real path). */
  attachment: string | null;
  /** One honest failure/cancel sentence; null when there is no recorded reason. */
  failureText: string | null;
  /** The raw failure code when it is not in the known set (for the visible diagnostics line). */
  failureCode: string | null;
  /** True when this entry is a raw observation frame with no matching call card. */
  frameOnly: boolean;
};

const CALL_REASON: Record<string, { zh: string; en: string }> = {
  executed_failure: { zh: "运行失败（退出码非 0）", en: "Run failed (non-zero exit)" },
  operator_paused: { zh: "操作员已暂停", en: "Paused by the operator" },
  task_paused: { zh: "任务已暂停", en: "Task paused" },
  task_ended: { zh: "任务已结束", en: "Task ended" },
  session_not_owned: { zh: "会话已交接", en: "Session handed over" },
  worker_unavailable: { zh: "本机运行器暂时不可用，请稍后重试", en: "The local run worker is unavailable; try again shortly" },
  timeout: { zh: "超时", en: "Timed out" },
  approval_denied: { zh: "未获批准", en: "Not approved" },
  approval_expired: { zh: "确认已过期", en: "Approval expired" },
  approval_cancelled: { zh: "确认已取消", en: "Approval cancelled" },
  approval_unavailable: { zh: "此版本没有审批入口，调用被拒绝", en: "No approval surface in this build; the call was refused" },
  arguments: { zh: "参数无效", en: "Invalid arguments" },
  internal: { zh: "内部错误", en: "Internal error" }
};

const FAILED_CALL_STATES: ReadonlySet<AiCallState> = new Set(["failed", "denied", "refused", "expired"]);

/**
 * One sentence for a failed/refused call; null when the record gives no reason. Known reasons use
 * plain language; an unknown code reads as "Failed" and the code travels separately in
 * `callFailureCode` (visible as a small diagnostics note, never as the whole explanation).
 */
export function callFailureText(entry: {
  state: AiCallState;
  refusal: string | null;
  reason: string | null;
  errorKind: string | null;
}, locale: HomeLocale = "zh"): string | null {
  if (!FAILED_CALL_STATES.has(entry.state)) return null;
  const en = locale === "en";
  const raw = entry.reason ?? entry.errorKind ?? "";
  if (raw !== "") {
    const known = CALL_REASON[raw];
    if (known !== undefined) return en ? known.en : known.zh;
    return en ? "Failed" : "失败";
  }
  if (entry.refusal !== null && entry.refusal !== "") return entry.refusal;
  if (entry.state === "denied") return en ? "Not approved" : "未获批准";
  if (entry.state === "expired") return en ? "Expired" : "已过期";
  return null;
}

/** The raw code behind an unmapped failure, kept for the diagnostics line; null when known/absent. */
export function callFailureCode(entry: {
  state: AiCallState;
  refusal: string | null;
  reason: string | null;
  errorKind: string | null;
}): string | null {
  if (!FAILED_CALL_STATES.has(entry.state)) return null;
  const raw = (entry.reason ?? entry.errorKind ?? "").trim();
  if (raw === "" || CALL_REASON[raw] !== undefined) return null;
  return raw;
}

function frameBodyText(frame: ObservedFrame): { text: string; truncated: boolean } | null {
  const body = frame.frame;
  if (body === null) return null;
  if (body.format === "run") {
    const text = body.tail ?? "";
    return text === "" ? null : { text, truncated: body.truncated === true };
  }
  if (body.format === "text") {
    const text = body.text ?? "";
    return text === "" ? null : { text, truncated: body.truncated === true };
  }
  return null;
}

function frameBodyImage(frame: ObservedFrame): ThreadImage | null {
  const body = frame.frame;
  if (body === null || body.format !== "image") return null;
  const data = body.data ?? "";
  if (data === "") return null;
  const mime = body.mime === "image/png" || body.mime === "image/jpeg" ? body.mime : "image/png";
  return {
    mime,
    data,
    width: typeof body.width === "number" && Number.isFinite(body.width) ? body.width : null,
    height: typeof body.height === "number" && Number.isFinite(body.height) ? body.height : null
  };
}

/** Latest frame per call/session, in arrival order. */
function framesOf(observation: ObserveState): ObservedFrame[] {
  return Object.values(observation.frames).sort((left, right) => left.revision - right.revision);
}

function matchingFrame(
  frames: readonly ObservedFrame[],
  trace: string | null,
  sessionId: string | null,
  runId: string | null
): ObservedFrame | null {
  let found: ObservedFrame | null = null;
  for (const frame of frames) {
    const body = frame.frame;
    const byCall = trace !== null && frame.call === trace;
    const bySession = sessionId !== null && frame.sessionId === sessionId;
    const byRun = runId !== null && body !== null && body.runId === runId;
    if (byCall || bySession || byRun) found = frame;
  }
  return found;
}

/**
 * The thread's activity entries: every call card with its own observation output/screenshot when
 * one exists, plus any observation frame that belongs to no visible call card. Sorted by start
 * time (stable; entries without a start time keep their relative order at the end).
 */
export function threadEntries(input: {
  task: AiTask | null;
  view: AiTaskView | null;
  observation: ObserveState | null;
  locale?: HomeLocale;
}): ThreadEntry[] {
  const { task, view, observation, locale = "zh" } = input;
  if (task === null || view === null) return [];
  const frames = observation !== null ? framesOf(observation) : [];
  const matched = new Set<string>();
  const rows: { entry: ThreadEntry; order: number; at: number | null }[] = [];
  view.cards.forEach((card, index) => {
    const call = card.call;
    const frame = matchingFrame(frames, card.trace, call.sessionId, call.runId);
    if (frame !== null) matched.add(frame.sessionId + ":" + frame.revision);
    if (LIFECYCLE_TOOLS.has(card.tool)) return;
    const text = frame !== null ? frameBodyText(frame) : null;
    const image = frame !== null ? frameBodyImage(frame) : null;
    const attachment =
      card.tool.startsWith("files.") && card.meta.trim() !== "" ? card.meta.trim().slice(0, 240) : null;
    rows.push({
      order: index,
      at: call.startedAtMs,
      entry: {
        key: card.trace !== "" ? card.trace : `call-${index}`,
        trace: card.trace !== "" ? card.trace : null,
        tool: card.tool,
        title: card.title,
        state: card.state,
        durationMs: card.durationMs,
        elapsedMs: card.elapsedMs,
        startedAtMs: call.startedAtMs,
        endedAtMs: call.endedAtMs,
        // runs.exec titles already carry the command ("Run <command>"); its JSON args summary
        // would repeat the same line under the title. Other tools keep their args.
        argsSummary: card.tool === "runs.exec" ? "" : card.meta,
        refusal: card.refusal,
        sessionId: call.sessionId,
        runId: call.runId,
        output: text === null ? null : { kind: "text", text: text.text, truncated: text.truncated },
        image,
        attachment,
        failureText: callFailureText(
          { state: card.state, refusal: card.refusal, reason: call.reason, errorKind: call.errorKind },
          locale
        ),
        failureCode: callFailureCode({ state: card.state, refusal: card.refusal, reason: call.reason, errorKind: call.errorKind }),
        frameOnly: false
      }
    });
  });
  // Frames with no visible call card stay visible as their own read-only entry (no invented tool
  // title beyond the frame's own tool name).
  for (const frame of frames) {
    if (matched.has(frame.sessionId + ":" + frame.revision)) continue;
    const text = frameBodyText(frame);
    const image = frameBodyImage(frame);
    if (text === null && image === null) continue;
    rows.push({
      order: rows.length,
      at: frame.atMs,
      entry: {
        key: `frame-${frame.sessionId}-${frame.revision}`,
        trace: frame.call,
        tool: frame.tool,
        title: frame.kind === "browser" ? "浏览器画面" : frame.kind === "terminal" ? "终端输出" : "运行输出",
        state: "done",
        durationMs: null,
        elapsedMs: null,
        startedAtMs: frame.atMs,
        endedAtMs: null,
        argsSummary: "",
        refusal: null,
        sessionId: frame.sessionId,
        runId: null,
        output: text === null ? null : { kind: "text", text: text.text, truncated: text.truncated },
        image,
        attachment: null,
        failureText: null,
        failureCode: null,
        frameOnly: true
      }
    });
  }
  // Stable chronological order: entries with a start time first (by time), the rest keep order.
  const withTime = rows.filter((row) => row.at !== null).sort((left, right) => (left.at ?? 0) - (right.at ?? 0) || left.order - right.order);
  const withoutTime = rows.filter((row) => row.at === null).sort((left, right) => left.order - right.order);
  return [...withTime, ...withoutTime].map((row) => row.entry);
}

/** A stable, bounded copy of the task id (the raw id is copied verbatim, never truncated). */
export function taskIdForCopy(task: AiTask | null): string {
  return task === null ? "" : task.id;
}
