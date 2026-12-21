/**
 * Pure derivations for the Option D workbench (design/d-monochrome board-1/board-2):
 * D-side counts/progress/next-step note, step/call display meta, approval command + note,
 * browser address and terminal line classification, observation placeholders, and the
 * no-task / no-plan wording. Kept out of the component so the demo fixture and unit tests
 * can assert the same facts the stage renders.
 */
import {
  aiCallTitle,
  type AiApproval,
  type AiCallView,
  type AiStepView,
  type AiTask,
  type AiTaskView
} from "./localAiModel";
import type { ObserveState } from "./observeState";
import { tr } from "./locale";

export type DOpsFilter = "all" | "browser" | "terminal" | "files" | "runs";

export type DOpsCounts = { all: number; browser: number; terminal: number; files: number; runs: number };

/** The sidebar filter follows the tool prefix: Files and Runs are local-tool calls, not windows. */
function windowBucket(call: AiCallView): DOpsFilter | null {
  if (call.tool.startsWith("browser.")) return "browser";
  if (call.tool.startsWith("terminal.")) return "terminal";
  if (call.tool.startsWith("files.")) return "files";
  if (call.tool.startsWith("runs.")) return "runs";
  return null;
}

/** Sidebar filter chip counts: 全部 counts plan steps (or calls without a plan); category counts are calls. */
export function dOpsCounts(view: AiTaskView): DOpsCounts {
  const counts: DOpsCounts = {
    all: view.hasPlan ? view.steps.length : view.cards.length,
    browser: 0,
    terminal: 0,
    files: 0,
    runs: 0
  };
  for (const card of view.cards) {
    // A pending card is not a call the AI has made yet: the board-1 chips count the three
    // browser calls that ran/run, the one terminal call waiting, and no files calls.
    if (card.state === "pending") continue;
    const bucket = windowBucket(card);
    if (bucket !== null && bucket !== "all") counts[bucket] += 1;
  }
  return counts;
}

export function dFilteredSteps(view: AiTaskView, filter: DOpsFilter): AiStepView[] {
  if (filter === "all") return view.steps;
  return view.steps.filter((step) => step.calls.some((call) => windowBucket(call) === filter));
}

export function dFilteredCards(view: AiTaskView, filter: DOpsFilter): AiCallView[] {
  if (filter === "all") return view.cards;
  return view.cards.filter((call) => windowBucket(call) === filter);
}

/**
 * D progress: the mockup counts the current (active/waiting) step as reached, so
 * 2 done + 1 in flight of 5 renders `3 / 5` and a 60% bar. A finished plan is N / N.
 */
export function dPlanDisplay(view: AiTaskView | null): { handled: number; total: number; pct: number } | null {
  if (view === null || !view.hasPlan || view.progress === null) return null;
  const total = view.progress.total;
  if (total <= 0) return null;
  let handled = view.progress.done;
  const current = view.currentStep !== null ? view.steps[view.currentStep] : undefined;
  if (current !== undefined && current.state !== "done" && current.state !== "pending" && current.state !== "failed") {
    handled = Math.min(total, handled + 1);
  }
  return { handled, total, pct: Math.round((handled / total) * 100) };
}

/** The plan note's next step: the first step after the current one that is waiting, else pending. */
export function dNextStepNote(view: AiTaskView | null): string | null {
  if (view === null || !view.hasPlan || view.steps.length === 0) return null;
  const current = view.currentStep ?? -1;
  const after = view.steps.filter((step) => step.index > current && step.state !== "done");
  const next = after.find((step) => step.state === "waiting") ?? after.find((step) => step.state === "pending") ?? after[0] ?? null;
  if (next === null) return null;
  const call = next.calls[0];
  // The server title (if any) is the step's human sentence; never AI prose.
  const text = call !== undefined && call.call.title !== null && call.call.title !== "" ? call.call.title : next.title;
  return tr(`下一步：${text}`, `Next: ${text}`);
}

/** `0.8s` style duration for a finished step; the latest finished call wins. */
export function dStepDuration(step: AiStepView): string | null {
  const call = [...step.calls].reverse().find((entry) => entry.state === "done" && (entry.durationMs !== null || entry.call.ms !== null));
  if (call === undefined) return null;
  const ms = call.durationMs ?? call.call.ms ?? 0;
  if (!Number.isFinite(ms) || ms < 0) return null;
  if (ms >= 10_000) return `${Math.round(ms / 1000)}s`;
  return `${(Math.round(ms / 100) / 10).toFixed(1)}s`;
}

/** `HH:MM` for the mockup menu-bar clock. */
export function dClockMinutes(nowMs: number): string {
  const date = new Date(nowMs);
  return `${String(date.getHours()).padStart(2, "0")}:${String(date.getMinutes()).padStart(2, "0")}`;
}

/** `HH:MM:SS` for observation status lines. */
export function dClockSeconds(atMs: number | null): string {
  if (atMs === null || !Number.isFinite(atMs)) return "--:--:--";
  const date = new Date(atMs);
  return [date.getHours(), date.getMinutes(), date.getSeconds()].map((value) => String(value).padStart(2, "0")).join(":");
}

/** The sidebar meta for a call: tool + a scrubbed argument digest (`本机 Terminal` for terminal). */
export function dCallMeta(call: AiCallView): string {
  if (call.tool.startsWith("terminal.")) return tr("本机 Terminal", "Local Terminal");
  return call.meta !== "" ? call.meta : call.title;
}

/** Parse a terminal approval/args summary into a command + optional cwd. */
export function dTerminalCommand(argsSummary: string): { command: string; cwd: string | null } {
  const raw = argsSummary.trim();
  if (raw === "") return { command: "", cwd: null };
  if (raw.startsWith("{")) {
    try {
      const parsed = JSON.parse(raw) as Record<string, unknown>;
      const text = parsed.text ?? parsed.command ?? parsed.cmd ?? parsed.input ?? "";
      const cwd = parsed.cwd ?? parsed.path ?? null;
      const command = typeof text === "string" ? text.split(/\r?\n/)[0]!.trim() : "";
      return { command, cwd: typeof cwd === "string" && cwd !== "" ? cwd : null };
    } catch {
      /* fall through to plain text */
    }
  }
  const first = raw.split(/\r?\n/)[0]!.trim();
  const cwdMatch = first.match(/\bcwd\s+([^\s,;]+)/);
  const command = first.replace(/\s*·?\s*cwd\s+[^\s,;]+/, "").replace(/^[$>]\s*/, "").trim();
  return { command, cwd: cwdMatch !== null ? cwdMatch[1]! : null };
}

/** The terminal title suffix: the running command from the pending approval or latest terminal call. */
export function dTerminalTitleCommand(task: AiTask | null, approvals: readonly AiApproval[]): string | null {
  if (task === null) return null;
  const pending = approvals.find((approval) => approval.state === "pending" && approval.tool.startsWith("terminal."));
  if (pending !== undefined) {
    const parsed = dTerminalCommand(pending.argsSummary);
    if (parsed.command !== "") return parsed.command;
  }
  const terminalCalls = task.calls.filter((call) => call.tool.startsWith("terminal."));
  for (const call of [...terminalCalls].reverse()) {
    const parsed = dTerminalCommand(call.argsSummary);
    if (parsed.command !== "") return parsed.command;
  }
  return null;
}

export type DBrowserAddress = { host: string; path: string; page: string };

const URL_RE = /(?:https?:\/\/)?((?:localhost|127\.0\.0\.1|\[::1\]|[a-z0-9-]+(?:\.[a-z0-9-]+)+)(?::\d+)?)(\/[^\s"'`<>)]*)?/i;

/** Extract the safe browser address shown in the mockup URL bar/title from browser call args. */
export function dBrowserAddress(task: AiTask | null): DBrowserAddress {
  if (task === null) return { host: "", path: "", page: "" };
  // Only navigation calls carry an address; eval expressions (`#pay-btn.click()`) are not URLs.
  const navigationCalls = task.calls.filter((call) => call.tool === "browser.open" || call.tool === "browser.navigate");
  for (const call of [...navigationCalls].reverse()) {
    const raw = call.argsSummary;
    if (raw === "" || raw.startsWith("{")) continue;
    const match = raw.match(URL_RE);
    if (match === null) continue;
    const host = match[1] ?? "";
    if (host === "") continue;
    const schemeOrLoopback = /^(?:https?:\/\/|localhost\b|127\.0\.0\.1\b)/i.test(raw.trim());
    const path = (match[2] ?? "").replace(/\/+$/, "");
    if (!schemeOrLoopback && path === "") continue;
    const last = path.split("/").filter(Boolean).pop() ?? "";
    return { host, path: path === "/" ? "" : path, page: last };
  }
  return { host: "", path: "", page: "" };
}

/** Browser window title: `浏览器会话 — <page> · <host><path>`. */
export function dBrowserTitle(task: AiTask | null): string {
  const address = dBrowserAddress(task);
  if (address.host === "") return task !== null && task.title !== "" ? task.title : "";
  return address.page !== "" ? `${address.page} · ${address.host}${address.path}` : `${address.host}${address.path}`;
}

export type DTerminalSegment = { text: string; cls: string };

/** Small deterministic classifier so real PTY/observe text gets the mockup's prompt/green/dim palette. */
export function dTerminalSegments(line: string): DTerminalSegment[] {
  const raw = line.replace(/\r$/, "");
  if (raw === "") return [{ text: "", cls: "out" }];
  const prompt = raw.match(/^([➜$#])\s+(.*)$/);
  if (prompt !== null) {
    const rest = prompt[2]!;
    const pathMatch = rest.match(/^(~?\/[^\s]*)(?:\s+(.*))?$/);
    if (pathMatch !== null) {
      const segments: DTerminalSegment[] = [{ text: prompt[1]!, cls: "prompt" }, { text: pathMatch[1]!, cls: "path" }];
      if (pathMatch[2] !== undefined && pathMatch[2] !== "") segments.push({ text: pathMatch[2], cls: "cmd2" });
      return segments;
    }
    return [{ text: prompt[1]!, cls: "prompt" }, { text: ` ${rest}`, cls: "cmd2" }];
  }
  if (/^(Last login|>|npm |vite |\s*$)/.test(raw)) return [{ text: raw, cls: "dim" }];
  if (/^[✓✔]/.test(raw)) return [{ text: raw, cls: "ok" }];
  const fileLine = raw.match(/^(\S+\.(?:html|js|mjs|cjs|css|json|ts|tsx|rs|md))\s+(.*)$/i);
  if (fileLine !== null) return [{ text: fileLine[1]!, cls: "ok" }, { text: ` ${fileLine[2]}`, cls: "out" }];
  return [{ text: raw, cls: "out" }];
}

export type DPlaceholder = { kind: "waiting" | "empty" | "error" | "ended" | "unavailable"; title: string; note: string };

export type DFrameSlot = {
  /** Present when there is a valid latest frame to draw. */
  frame: NonNullable<ObserveState["frames"][string]> | null;
  placeholder: DPlaceholder | null;
  /** The session reached `observe.session_end`. */
  ended: boolean;
  /** Frame/lag notes shown alongside a frame. */
  note: string | null;
};

/**
 * Resolve one window's displayed observation slot:
 *  - a valid latest frame wins; oversized/malformed frames turn into a named placeholder;
 *  - otherwise connecting/reconnecting/ended/unavailable states and the bounded
 *    `等待第一帧…` → `暂无画面` switch (after `NO_FRAME_MS`) are named honestly.
 */
export const D_NO_FRAME_MS = 8_000;

export function dFrameSlot(input: {
  observation: ObserveState;
  sessionId: string | null;
  endedReason?: string | null;
  nowMs: number;
  liveSinceMs: number | null;
  taskEnded?: boolean;
  taskHandedOver?: boolean;
  remainingApprovals?: number;
}): DFrameSlot {
  const { observation, sessionId, nowMs, liveSinceMs, taskEnded, taskHandedOver } = input;
  const ended = sessionId !== null && observation.endedSessions[sessionId] !== undefined;
  const picked = sessionId !== null ? observation.frames[sessionId] : undefined;
  if (taskEnded === true) {
    return {
      frame: null,
      placeholder: { kind: "ended", title: tr("任务已结束", "Task ended"), note: tr("只读观察已结束，窗口保留到关闭", "Read-only observation ended; the window stays until you close it") },
      ended: true,
      note: null
    };
  }
  if (taskHandedOver === true) {
    return {
      frame: null,
      placeholder: { kind: "ended", title: tr("你已接手", "You took over"), note: tr("AI 已暂停；本窗口现在是操作者会话", "AI is paused; this window is now your operator session") },
      ended: false,
      note: null
    };
  }
  if (picked !== undefined) {
    if (picked.problem === "too_large") {
      return {
        frame: null,
        placeholder: { kind: "error", title: tr("画面过大", "Frame too large"), note: tr("单帧超过上限，已跳过；不重放旧帧", "This frame exceeded the size limit and was skipped; old frames are not replayed") },
        ended,
        note: null
      };
    }
    if (picked.problem === "malformed") {
      return {
        frame: null,
        placeholder: { kind: "error", title: tr("画面不可用", "Frame unavailable"), note: tr("这一帧格式无效，已忽略", "This frame was malformed and ignored") },
        ended,
        note: null
      };
    }
    const notes: string[] = [];
    if (observation.lagged > 0) notes.push(tr("画面可能不完整", "The frame may be incomplete"));
    if (ended) notes.push(tr("会话已结束", "Session ended"));
    return { frame: picked, placeholder: null, ended, note: notes.length > 0 ? notes.join(" · ") : null };
  }
  if (ended) {
    return {
      frame: null,
      placeholder: { kind: "ended", title: tr("会话已结束", "Session ended"), note: tr("该会话的只读观察已结束", "Read-only observation for this session has ended") },
      ended: true,
      note: null
    };
  }
  switch (observation.phase) {
    case "idle":
      return { frame: null, placeholder: { kind: "waiting", title: tr("等待第一帧…", "Waiting for the first frame…"), note: tr("观察连接尚未开始", "Observation has not started yet") }, ended: false, note: null };
    case "connecting":
      return { frame: null, placeholder: { kind: "waiting", title: tr("等待第一帧…", "Waiting for the first frame…"), note: tr("只读观察连接中", "Connecting read-only observation") }, ended: false, note: null };
    case "reconnecting":
      return {
        frame: null,
        placeholder: {
          kind: "error",
          title: tr("观察连接已断开", "Observation disconnected"),
          note: observation.attempt > 1 ? tr(`正在重新连接（第 ${observation.attempt} 次）…`, `Reconnecting (attempt ${observation.attempt})…`) : tr("正在重新连接…", "Reconnecting…")
        },
        ended: false,
        note: null
      };
    case "unavailable":
      return { frame: null, placeholder: { kind: "unavailable", title: tr("只读观察暂不可用", "Read-only observation unavailable"), note: tr("此环境没有可用的观察连接", "No observation connection is available in this environment") }, ended: false, note: null };
    case "ended":
      return {
        frame: null,
        placeholder: {
          kind: "ended",
          title: tr("只读观察已结束", "Read-only observation ended"),
          note: input.endedReason !== null && input.endedReason !== undefined ? dEndReasonSentence(input.endedReason) : tr("任务已结束", "Task ended")
        },
        ended: true,
        note: null
      };
    case "live": {
      const since = liveSinceMs ?? nowMs;
      if (nowMs - since >= D_NO_FRAME_MS) {
        return { frame: null, placeholder: { kind: "empty", title: tr("暂无画面", "No frame yet"), note: tr("还没有收到这一会话的画面帧", "No frames received for this session yet") }, ended: false, note: null };
      }
      return { frame: null, placeholder: { kind: "waiting", title: tr("等待第一帧…", "Waiting for the first frame…"), note: tr("已连接，等待画面帧", "Connected; waiting for frames") }, ended: false, note: null };
    }
  }
}

export function dEndReasonSentence(reason: string): string {
  switch (reason) {
    case "task_ended":
    case "task_completed":
    case "task_aborted":
      return tr("任务已结束", "Task ended");
    case "task_expired":
      return tr("任务已过期", "Task expired");
    case "task_handed_over":
      return tr("任务已被接手", "Task was taken over");
    case "holder_changed":
      return tr("会话持有者已变化", "Session holder changed");
    case "server_stop":
      return tr("服务已停止", "Service stopped");
    case "target_unreachable":
      return tr("目标机器不可达", "Target machine unreachable");
    case "not_a_member":
      return tr("已不再是群组成员", "No longer a group member");
    case "stale_epoch":
      return tr("群组状态已更新", "Group state was updated");
    default:
      return tr("只读观察已结束", "Read-only observation ended");
  }
}

/** Approval note: `预计 Ns · 只读构建/只读` when the call is read-only, else `等待确认`. */
export function dApprovalNote(approval: AiApproval, _remainingSeconds: number, command: string): { readonly: boolean; text: string } {
  const tool = approval.tool;
  const build = tool.startsWith("terminal.") && /\bbuild\b|npm run|pnpm |yarn |cargo build|vite build/i.test(command);
  if (build) return { readonly: true, text: tr("只读构建", "Read-only build") };
  if (tool.startsWith("browser.") || tool.startsWith("files.") || tool.startsWith("screen.") || tool === "terminal.read" || tool === "runs.read") {
    return { readonly: true, text: tr("只读", "Read-only") };
  }
  return { readonly: false, text: tr("等待确认", "Awaiting confirmation") };
}

/** Compact fallback label for a call that only has a tool. */
export function dCallTitle(tool: string, argsSummary: string): string {
  return aiCallTitle(tool, argsSummary);
}

/** Live-chip text fragments so the topbar and tests share one derivation. */
export type DLiveChip = { text: string; timer: string | null; tone: "operating" | "paused" | "detached" | "handed" | "muted" | "none" };

export function dLiveChip(input: {
  task: AiTask | null;
  liveStatus: "operating" | "paused" | "detached" | "observe" | "none";
  operatorPaused: boolean;
  elapsedMs: number;
}): DLiveChip {
  const { task, liveStatus, operatorPaused, elapsedMs } = input;
  if (task === null) return { text: "", timer: null, tone: "none" };
  if (task.state === "handed_over") return { text: tr("你已接手 · AI 已暂停", "You took over · AI paused"), timer: null, tone: "handed" };
  if (task.state === "completed") return { text: tr("任务已完成", "Task completed"), timer: null, tone: "muted" };
  if (task.state === "aborted") return { text: tr("任务已中止", "Task aborted"), timer: null, tone: "muted" };
  if (task.state === "expired") return { text: tr("任务已过期", "Task expired"), timer: null, tone: "muted" };
  if (liveStatus === "observe") return { text: tr("只读观察", "Read-only observation"), timer: null, tone: "muted" };
  if (liveStatus === "detached") return { text: tr("AI 已断开", "AI disconnected"), timer: null, tone: "detached" };
  if (liveStatus === "paused" || task.paused || operatorPaused) return { text: tr("AI 已暂停", "AI paused"), timer: null, tone: "paused" };
  return {
    text: tr("AI 正在操作", "AI is working"),
    timer: `${String(Math.floor(Math.max(0, elapsedMs) / 60000)).padStart(2, "0")}:${String(Math.floor((Math.max(0, elapsedMs) % 60000) / 1000)).padStart(2, "0")}`,
    tone: "operating"
  };
}
