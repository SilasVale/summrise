/**
 * Remote (group) read-only observation for one selected remote machine:
 *
 *  - discovery: `GET /api/group/observe?device=<id>` pushed `observe.tasks` / `observe.task`
 *    frames; the bounded `GET /api/group/tasks?device=<id>` read runs only when the stream errors
 *    or answers with no tasks (reconnect fallback), never on a timer.
 *  - task observation: `GET /api/group/observe?device=<id>&task=<id>` with the same event schema
 *    as the local stream; `observe.ready` is a fresh snapshot on every (re)connect. Approvals
 *    arrive as `observe.approval` frames and are display-only — the remote page has no decision
 *    route, so the cards are rendered read-only by the workbench (`remote`).
 *
 * Nothing here writes: no pause, takeover, handback, end, decision or input. No polling: the only
 * timer is the bounded discovery fallback and reconnect (owned by `openObserve`).
 */
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { FetchLike } from "../localApi";
import { openObserve, type ObserveApproval, type ObserveFeed } from "./observeApi";
import { tr } from "./locale";
import {
  emptyObserveState,
  observeApplyApproval,
  observeApplyEnd,
  observeApplyError,
  observeApplyFrame,
  observeApplyLagged,
  observeApplyReady,
  observeApplyReconnect,
  observeApplySessionEnd,
  type ObserveState
} from "./observeState";
import {
  parseAiTaskList,
  type AiApproval,
  type AiCall,
  type AiTask,
  type AiTaskSession,
  type AiWindowKind
} from "./localAiModel";

export type RemoteTasksState = "idle" | "connecting" | "ok" | "failed";

export type RemoteObserve = {
  tasks: AiTask[];
  tasksState: RemoteTasksState;
  tasksError: string | null;
  selectedTaskId: string | null;
  selectTask: (id: string | null) => void;
  /** Discovery fallback read (bounded) — used by Retry / reconnect, never by a timer. */
  retryTasks: () => void;
  observe: ObserveState;
  retryObserve: () => void;
  /** Display-only approvals learned from `observe.ready`/`observe.approval`. */
  approvals: AiApproval[];
};

const DISCOVERY_FALLBACK_MS = 2500;
const REMOTE_WINDOW: Record<string, AiWindowKind> = { browser: "browser", terminal: "terminal", run: "runs", runs: "runs" };

function observeStateToRaw(state: string): string {
  switch (state) {
    case "running":
      return "running";
    case "waiting_approval":
      return "waiting_approval";
    case "paused":
      return "paused";
    case "ended":
      return "completed";
    case "failed":
      return "failed";
    default:
      return state;
  }
}

function remoteApprovalOf(approval: ObserveApproval, taskId: string | null): AiApproval {
  const key = `${approval.call ?? approval.tool}:${approval.tool}`;
  return {
    approvalId: `remote:${key}`,
    taskId: approval.taskId ?? taskId,
    call: approval.call,
    tool: approval.tool,
    argsSummary: approval.argsSummary,
    state: approval.state,
    createdAtMs: null,
    expiresAtMs: approval.expiresAtMs,
    sessionId: approval.sessionId,
    client: null,
    decidedAtMs: approval.state === "pending" ? null : Date.now(),
    decision: approval.state === "pending" ? null : approval.state
  };
}

/** Display overlay: merge observed sessions/frames/approvals into the pushed task summary. */
export function overlayRemoteTask(base: AiTask, observation: ObserveState, approvals: readonly AiApproval[]): AiTask {
  const ready = observation.ready;
  const sessionMap = new Map<string, AiTaskSession>();
  for (const session of base.sessions) sessionMap.set(session.sessionId, session);
  const calls: AiCall[] = base.calls.map((call) => ({ ...call }));
  const callByTrace = new Map(calls.map((call) => [call.trace, call]));

  const applySession = (sessionId: string, kind: string, tool: string, call: string | null, state: string, atMs: number | null) => {
    if (!sessionMap.has(sessionId)) {
      sessionMap.set(sessionId, { sessionId, kind, tool, state, startedAtMs: atMs });
    } else {
      sessionMap.set(sessionId, { ...sessionMap.get(sessionId)!, kind, tool, state });
    }
    const trace = call !== null && call !== "" ? call : sessionId;
    const raw = observeStateToRaw(state);
    const existing = callByTrace.get(trace);
    if (existing !== undefined) {
      existing.rawState = raw;
      existing.sessionId = existing.sessionId ?? sessionId;
    } else if (call !== null || base.calls.length === 0) {
      const created: AiCall = {
        trace,
        taskId: base.id,
        tool,
        planStep: null,
        stepTitle: null,
        title: null,
        argsSummary: "",
        rawState: raw,
        reason: null,
        errorKind: null,
        outcome: null,
        startedAtMs: atMs,
        endedAtMs: null,
        ms: null,
        sessionId,
        runId: null,
        window: REMOTE_WINDOW[kind] ?? null,
        approvalId: null,
        client: null
      };
      calls.push(created);
      callByTrace.set(trace, created);
    }
  };

  if (ready !== null) {
    for (const session of ready.sessions) applySession(session.sessionId, session.kind, session.tool, session.call, session.state, null);
  }
  for (const frame of Object.values(observation.frames)) {
    applySession(frame.sessionId, frame.kind, frame.tool, frame.call, frame.state, frame.atMs);
  }
  // Bind pending approvals to their calls so the call card shows them read-only.
  const pendingApprovalCalls = new Set(approvals.filter((approval) => approval.state === "pending" && approval.call !== null).map((approval) => approval.call!));
  for (const call of calls) {
    if (pendingApprovalCalls.has(call.trace) && call.rawState === "running") call.rawState = "waiting_approval";
  }
  const state = base.state;
  return {
    ...base,
    state,
    paused: ready !== null ? ready.paused : base.paused,
    calls,
    sessions: [...sessionMap.values()]
  };
}

export function useRemoteObserve(options: {
  targetId: string | null;
  enabled: boolean;
  fetchFn: FetchLike;
}): RemoteObserve {
  const { targetId, enabled, fetchFn } = options;
  const [tasks, setTasks] = useState<AiTask[]>([]);
  const [tasksState, setTasksState] = useState<RemoteTasksState>("idle");
  const [tasksError, setTasksError] = useState<string | null>(null);
  const [selectedTaskId, setSelectedTaskId] = useState<string | null>(null);
  const [observe, setObserve] = useState<ObserveState>(() => emptyObserveState());
  const [approvals, setApprovals] = useState<Record<string, AiApproval>>({});
  const [tasksTick, setTasksTick] = useState(0);
  const [observeTick, setObserveTick] = useState(0);
  const alive = useRef(true);
  const fallbackInFlight = useRef(false);
  const fallbackDone = useRef(false);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  // Reset everything when the target changes or remote mode ends.
  const targetRef = useRef<string | null>(null);
  useEffect(() => {
    if (targetRef.current === targetId && enabled) return;
    targetRef.current = targetId;
    setTasks([]);
    setTasksState(enabled ? "connecting" : "idle");
    setTasksError(null);
    setSelectedTaskId(null);
    setObserve(emptyObserveState());
    setApprovals({});
    fallbackDone.current = false;
  }, [targetId, enabled]);

  // ── Discovery: pushed task summaries; bounded GET only as reconnect/error/no-push fallback ──
  useEffect(() => {
    if (!enabled || targetId === null || targetId === "") return;
    let cancelled = false;
    let feed: ObserveFeed | null = null;
    let fallbackTimer: ReturnType<typeof setTimeout> | null = null;
    setTasksError(null);
    setTasksState((current) => (current === "ok" ? current : "connecting"));

    const mergeTask = (incoming: AiTask) => {
      if (cancelled || !alive.current) return;
      setTasks((current) => {
        const map = new Map(current.map((task) => [task.id, task]));
        map.set(incoming.id, incoming);
        return [...map.values()].sort((a, b) => (b.updatedAtMs ?? 0) - (a.updatedAtMs ?? 0));
      });
      setTasksState("ok");
    };

    const fallbackRead = async () => {
      if (cancelled || fallbackInFlight.current) return;
      fallbackInFlight.current = true;
      try {
        const response = await fetchFn(`/api/group/tasks?device=${encodeURIComponent(targetId)}`, { method: "GET", headers: { accept: "application/json" } });
        let body: unknown = null;
        try {
          body = await response.json();
        } catch {
          body = null;
        }
        if (cancelled || !alive.current) return;
        if (!response.ok) {
          setTasksState((current) => (current === "ok" ? current : "failed"));
          setTasksError(tr("远程任务列表读取失败；只读观察会在重新连接后重试。", "Could not read remote tasks; read-only observation will retry after reconnecting."));
          return;
        }
        const list = parseAiTaskList(body);
        setTasks((current) => {
          const map = new Map(current.map((task) => [task.id, task]));
          for (const task of list) map.set(task.id, task);
          return [...map.values()].sort((a, b) => (b.updatedAtMs ?? 0) - (a.updatedAtMs ?? 0));
        });
        setTasksState("ok");
        setTasksError(null);
      } catch {
        if (cancelled || !alive.current) return;
        setTasksState((current) => (current === "ok" ? current : "failed"));
        setTasksError(tr("远程任务列表读取失败；请确认目标机器在线后重试。", "Could not read remote tasks; check that the target machine is online and try again."));
      } finally {
        fallbackInFlight.current = false;
      }
    };

    feed = openObserve({
      groupDevice: targetId,
      handlers: {
        onTasks: (list) => {
          if (cancelled || !alive.current) return;
          fallbackDone.current = true;
          setTasks((current) => {
            const map = new Map(current.map((task) => [task.id, task]));
            for (const task of list) map.set(task.id, task);
            return [...map.values()].sort((a, b) => (b.updatedAtMs ?? 0) - (a.updatedAtMs ?? 0));
          });
          setTasksState("ok");
          setTasksError(null);
        },
        onTask: (task) => {
          fallbackDone.current = true;
          mergeTask(task);
        },
        onError: () => {
          // Transport error: the stream reconnects on its own; do one bounded fallback read now.
          void fallbackRead();
        },
        onReconnect: () => {
          // Reconnect: a bounded read is the only catch-up read; the stream then pushes fresh tasks.
          void fallbackRead();
        },
        onEnd: (end) => {
          if (cancelled || !alive.current) return;
          setTasksState((current) => (current === "ok" ? current : "failed"));
          if (end.reason === "not_a_member" || end.reason === "stale_epoch") {
            setTasksError(tr("这台机器已不是群组成员或群组世代已变化；请同步群组后重试。", "This machine is no longer a group member or the group epoch changed; sync the group and try again."));
          } else if (end.reason !== "server_stop") {
            setTasksError(tr("远程任务推送已结束；可重试读取或等待重新连接。", "Remote task streaming ended; retry or wait for a reconnect."));
          }
        }
      }
    });
    if (feed === null) {
      setTasksState("failed");
      setTasksError(tr("当前环境无法打开群组观察流。", "Group observation cannot be opened in this environment."));
    } else {
      // If the stream is open but pushes nothing within a short bound, fall back to one bounded
      // read (a backend may only implement the read form of discovery).
      fallbackTimer = setTimeout(() => {
        if (!fallbackDone.current && !cancelled) void fallbackRead();
      }, DISCOVERY_FALLBACK_MS);
    }
    return () => {
      cancelled = true;
      if (fallbackTimer !== null) clearTimeout(fallbackTimer);
      feed?.close();
    };
  }, [enabled, targetId, fetchFn, tasksTick]);

  // ── Observation of the selected remote task ────────────────────────────────────────────────
  useEffect(() => {
    if (!enabled || targetId === null || targetId === "" || selectedTaskId === null) {
      setObserve(emptyObserveState());
      return;
    }
    let cancelled = false;
    setObserve(emptyObserveState());
    setApprovals({});
    const feed = openObserve({
      groupDevice: targetId,
      taskId: selectedTaskId,
      handlers: {
        onReady: (ready) => {
          if (cancelled || !alive.current) return;
          setObserve((current) => observeApplyReady(current, ready));
          setApprovals((current) => {
            // A fresh snapshot wins for pending state on reconnect; keep recent decided rows for display.
            const next: Record<string, AiApproval> = { ...current };
            for (const key of Object.keys(next)) {
              if (next[key]!.state === "pending") delete next[key];
            }
            return next;
          });
        },
        onFrame: (frame) => {
          if (!cancelled && alive.current) setObserve((current) => observeApplyFrame(current, frame, Date.now()));
        },
        onApproval: (approval) => {
          if (cancelled || !alive.current) return;
          setObserve((current) => observeApplyApproval(current, approval));
          const mapped = remoteApprovalOf(approval, selectedTaskId);
          setApprovals((current) => ({ ...current, [mapped.approvalId]: mapped }));
        },
        onSessionEnd: (end) => {
          if (!cancelled && alive.current) setObserve((current) => observeApplySessionEnd(current, end));
        },
        onLagged: (lagged) => {
          if (!cancelled && alive.current) setObserve((current) => observeApplyLagged(current, lagged));
        },
        onEnd: (end) => {
          if (!cancelled && alive.current) setObserve((current) => observeApplyEnd(current, end));
        },
        onError: (error) => {
          if (!cancelled && alive.current) setObserve((current) => observeApplyError(current, error.attempt));
        },
        onReconnect: (attempt) => {
          if (!cancelled && alive.current) setObserve((current) => observeApplyReconnect(current, attempt));
        }
      }
    });
    if (feed === null) {
      setObserve((current) => ({ ...current, phase: "unavailable", error: "unavailable" }));
    }
    return () => {
      cancelled = true;
      feed?.close();
    };
  }, [enabled, targetId, selectedTaskId, observeTick]);

  const retryTasks = useCallback(() => {
    fallbackDone.current = false;
    setTasksState((current) => (current === "ok" ? current : "connecting"));
    setTasksTick((value) => value + 1);
  }, []);
  const retryObserve = useCallback(() => setObserveTick((value) => value + 1), []);
  const selectTask = useCallback((id: string | null) => setSelectedTaskId(id), []);

  const approvalList = useMemo(() => Object.values(approvals).sort((a, b) => (b.decidedAtMs ?? b.expiresAtMs ?? 0) - (a.decidedAtMs ?? a.expiresAtMs ?? 0)), [approvals]);

  return { tasks, tasksState, tasksError, selectedTaskId, selectTask, retryTasks, observe, retryObserve, approvals: approvalList };
}
