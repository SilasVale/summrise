/**
 * Bounded client-side C1 for the desktop workbench live strip: one latest output line per
 * non-main running task, read from at most three read-only `openObserve` streams.
 *
 * This is the C1b-session-filtered variant (a documented deviation: no backend tail-summary
 * push exists in 2.2.14). Each target prefers an observe `session` filter derived from the
 * current call's session/run id, so a browser-only call never streams image frames and a task
 * with a known run/terminal session is observed through that session alone. Tasks are skipped
 * when their current work is browser-only or has no observable text session; a task-wide stream
 * is opened only when the session is not yet known and the task has no browser work at all.
 *
 * Only text/run frames are reduced, via `desktopTailLine` (≤160 chars, ANSI stripped); each new
 * line replaces the previous one (latest-wins, no history). Streams close on target change, tab
 * hidden, disabled or unmount; `openObserve` owns transport reconnect backoff — this hook never
 * polls or replays, and never throws.
 */
import { useEffect, useMemo, useRef, useState } from "react";
import { openObserve } from "./observeApi";
import {
  aiCallState,
  aiCallTitle,
  aiOrderedCalls,
  aiWindowOfTool,
  type AiCall,
  type AiTask,
  type AiTaskSession
} from "./localAiModel";
import { desktopTailLine } from "./dDesktopModel";
import type { DesktopTail, TaskTails } from "./dDesktopTypes";

/** Hard ceiling on concurrent observe streams opened by this hook (the caller also limits). */
export const TASK_TAILS_MAX_STREAMS = 3;

const RUN_SESSION_KINDS: readonly string[] = ["run", "runs"];
const TERMINAL_SESSION_KINDS: readonly string[] = ["terminal"];
const TEXT_SESSION_KINDS: readonly string[] = ["run", "runs", "terminal", "text"];
const CJK_TITLE_RE = /[\u3400-\u9fff]/;

/** One observe stream target: the task id plus the preferred `session` filter, when known. */
export type TaskTailTarget = {
  taskId: string;
  session: string | null;
};

export type TaskTailsOptions = {
  /** Running tasks other than the main stage task; the caller passes them limited and sorted. */
  targets: readonly AiTask[];
  enabled: boolean;
};

function documentVisible(): boolean {
  return typeof document === "undefined" || document.visibilityState !== "hidden";
}

function isTextSession(session: AiTaskSession): boolean {
  return TEXT_SESSION_KINDS.includes(session.kind);
}

function hasBrowserWork(task: AiTask): boolean {
  return task.calls.some((call) => aiWindowOfTool(call.tool) === "browser") || task.sessions.some((session) => session.kind === "browser" || session.kind === "browser_session");
}

function sessionIdForRun(runId: string): string | null {
  const trimmed = runId.trim();
  if (trimmed === "") return null;
  return trimmed.startsWith("run:") ? trimmed : `run:${trimmed}`;
}

function newestTextSession(task: AiTask, kinds?: readonly string[]): AiTaskSession | null {
  const candidates = task.sessions.filter((session) => isTextSession(session) && (kinds === undefined || kinds.includes(session.kind)));
  if (candidates.length === 0) return null;
  const open = candidates.filter((session) => session.state !== "closed" && session.state !== "ended");
  const pool = open.length > 0 ? open : candidates;
  return pool[pool.length - 1] ?? null;
}

/**
 * Prefer a session filter derived from the call: its session id, its attributed run id, or the
 * task session that named the call; never guess a session id that is not in the task document.
 */
function sessionForCall(task: AiTask, call: AiCall): string | null {
  const window = aiWindowOfTool(call.tool);
  if (call.sessionId !== null && call.sessionId !== "") {
    if (window === "runs" && !call.sessionId.startsWith("run:")) return sessionIdForRun(call.sessionId);
    return call.sessionId;
  }
  if (call.runId !== null && call.runId !== "") return sessionIdForRun(call.runId);
  const byCall = task.sessions.find((session) => session.call === call.trace && isTextSession(session));
  if (byCall !== undefined) return byCall.sessionId;
  const kind = window === "runs" ? RUN_SESSION_KINDS : window === "terminal" ? TERMINAL_SESSION_KINDS : null;
  if (kind !== null) {
    const open = [...task.sessions].reverse().find((session) => kind.includes(session.kind) && session.state !== "closed" && session.state !== "ended");
    if (open !== undefined) return open.sessionId;
  }
  return null;
}

/**
 * The observe target for one running task, or null when the task is not observable as a text
 * tail (not running, browser-only current work, or no text session/call known yet).
 */
export function taskTailTarget(task: AiTask): TaskTailTarget | null {
  if (task.state !== "running" && task.state !== "handed_over") return null;
  const calls = aiOrderedCalls(task);
  const active = calls.filter((call) => {
    const state = aiCallState(call);
    return state === "running" || state === "waiting";
  });
  const activeBrowser = active.filter((call) => aiWindowOfTool(call.tool) === "browser");
  // Only runs.exec and terminal calls produce an observe text/run tail; files/screen/history
  // calls have no session to stream.
  const activeObservable = active.filter((call) => {
    const window = aiWindowOfTool(call.tool);
    return window === "runs" || window === "terminal";
  });
  // Browser-only in-flight work streams image frames, not a text tail: skip it.
  if (active.length > 0 && activeBrowser.length === active.length) return null;
  const activeCall = activeObservable.length > 0 ? activeObservable[activeObservable.length - 1]! : null;
  const lastCall = calls.length > 0 ? calls[calls.length - 1]! : null;
  const lastWindow = lastCall !== null ? aiWindowOfTool(lastCall.tool) : null;
  // Between calls with browser as the newest work: no text tail to follow.
  if (activeCall === null && lastWindow === "browser") return null;
  const call = activeCall ?? (lastCall !== null && (lastWindow === "runs" || lastWindow === "terminal") ? lastCall : null);
  if (call !== null) {
    const session = sessionForCall(task, call);
    if (session !== null) return { taskId: task.id, session };
    // Session/run not attributed yet: task-wide observation is only safe when no browser work
    // exists on the task (browser sessions would push image frames on the unfiltered stream).
    if (!hasBrowserWork(task)) return { taskId: task.id, session: null };
    const fallback = newestTextSession(task, aiWindowOfTool(call.tool) === "runs" ? RUN_SESSION_KINDS : TERMINAL_SESSION_KINDS);
    return fallback !== null ? { taskId: task.id, session: fallback.sessionId } : null;
  }
  // A local-tool call (files/screen/runs history) or a call-free task: only a known text
  // session carries a tail; otherwise there is nothing to observe yet.
  const fallback = newestTextSession(task);
  return fallback !== null ? { taskId: task.id, session: fallback.sessionId } : null;
}

/** The bounded, ordered set of streams this hook will open (at most three, de-duplicated). */
export function taskTailPlan(targets: readonly AiTask[]): TaskTailTarget[] {
  const seen = new Set<string>();
  const plan: TaskTailTarget[] = [];
  for (const task of targets) {
    if (task === null || typeof task !== "object") continue;
    if (seen.has(task.id)) continue;
    seen.add(task.id);
    const target = taskTailTarget(task);
    if (target === null) continue;
    plan.push(target);
    if (plan.length >= TASK_TAILS_MAX_STREAMS) break;
  }
  return plan;
}

function callTailTitle(call: AiCall): string | null {
  const server = call.title ?? "";
  if (server !== "" && CJK_TITLE_RE.test(server)) return server;
  const derived = aiCallTitle(call.tool, call.argsSummary);
  const title = derived !== "" ? derived : server;
  return title === "" ? null : title;
}

type StreamStatus = "connecting" | "live" | "ended" | "unavailable";

function aggregatePhase(statuses: readonly StreamStatus[]): TaskTails["phase"] {
  if (statuses.length === 0) return "idle";
  if (statuses.some((status) => status === "live")) return "live";
  if (statuses.every((status) => status === "unavailable" || status === "ended")) return "unavailable";
  return "connecting";
}

/**
 * Open bounded observe streams for the supplied running tasks and return their latest lines.
 * The returned `phase` is `idle` when disabled/hidden/without targets, `connecting` while no
 * stream has delivered, `live` once any stream is live, `unavailable` when none could open or
 * all ended. Observe tails are bounded and latest-wins; no stream is opened for a browser-only
 * task and no more than three streams are ever open at once.
 */
export function useTaskTails(options: TaskTailsOptions): TaskTails {
  const { targets, enabled } = options;
  const [visible, setVisible] = useState<boolean>(() => documentVisible());
  const [tails, setTails] = useState<TaskTails>({ phase: "idle", byTask: {} });
  const targetsRef = useRef(targets);
  targetsRef.current = targets;

  useEffect(() => {
    if (typeof document === "undefined") return;
    const onVisibility = () => setVisible(documentVisible());
    document.addEventListener("visibilitychange", onVisibility);
    return () => document.removeEventListener("visibilitychange", onVisibility);
  }, []);

  const plan = useMemo(() => taskTailPlan(targets), [targets]);
  const planKey = plan.map((entry) => `${entry.taskId}\u0000${entry.session ?? ""}`).join("\u0001");

  useEffect(() => {
    if (!enabled || !visible || planKey === "") {
      setTails({ phase: "idle", byTask: {} });
      return;
    }
    const entries = taskTailPlan(targetsRef.current);
    if (entries.length === 0) {
      setTails({ phase: "idle", byTask: {} });
      return;
    }
    let cancelled = false;
    const statuses: StreamStatus[] = entries.map(() => "connecting");
    const lines: Record<string, DesktopTail> = {};
    const publish = () => {
      if (cancelled) return;
      setTails({ phase: aggregatePhase(statuses), byTask: { ...lines } });
    };
    publish();

    const feeds: { close: () => void }[] = [];
    entries.forEach((entry, index) => {
      const setStatus = (status: StreamStatus) => {
        if (cancelled) return;
        statuses[index] = status;
        publish();
      };
      let feed: { close: () => void } | null = null;
      try {
        feed = openObserve({
          taskId: entry.taskId,
          session: entry.session ?? undefined,
          handlers: {
            onReady: () => setStatus("live"),
            onFrame: (frame) => {
              const body = frame.frame;
              if (body === null) return;
              if (body.format !== "text" && body.format !== "run") return;
              const line = desktopTailLine(body.tail ?? body.text ?? "");
              if (line === "") return;
              const task = targetsRef.current.find((item) => item.id === entry.taskId) ?? null;
              const call = task !== null && frame.call !== null ? task.calls.find((item) => item.trace === frame.call) ?? null : null;
              const tool = frame.tool !== "" ? frame.tool : call?.tool ?? null;
              lines[entry.taskId] = {
                line,
                atMs: frame.atMs ?? Date.now(),
                tool,
                title: call !== null ? callTailTitle(call) : null
              };
              statuses[index] = "live";
              publish();
            },
            onError: () => setStatus("connecting"),
            onReconnect: () => setStatus("connecting"),
            onEnd: () => setStatus("ended"),
            // A session ending is not the task's observe stream ending; the ready frame/session
            // filter already keeps frames scoped.
            onSessionEnd: () => undefined
          }
        });
      } catch {
        feed = null;
      }
      if (feed === null) {
        setStatus("unavailable");
        return;
      }
      feeds.push(feed);
    });
    if (feeds.length === 0) publish();

    return () => {
      cancelled = true;
      for (const feed of feeds) {
        try {
          feed.close();
        } catch {
          /* closing is best effort; a fake source may not implement close */
        }
      }
    };
    // `planKey` captures the target ids/session filters; the latest task data is read through
    // `targetsRef` so an unchanged plan does not reopen streams when only call details change.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [enabled, visible, planKey]);

  return tails;
}
