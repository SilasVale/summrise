/**
 * Task-scoped run derivation for the Run window in the task stage.
 *
 * A task Run is the task's own `runs.exec` execution: it is attributed to the task by its
 * `task.session` (`kind: "run"`, id `run:<run id>`) or observed on the task's own stream. Machine
 * run history is never consulted here — the local Runs tool owns that list. This module is pure
 * so the stage, the gate and unit tests derive the same runs.
 */
import {
  aiCallState,
  aiOrderedCalls,
  type AiCall,
  type AiCallState,
  type AiTask,
  type AiTaskSession
} from "./localAiModel";
import type { ObserveSession } from "./observeApi";
import type { ObserveState, ObservedFrame } from "./observeState";

export type TaskRunEntry = {
  /** Stable selection key: `run:<id>` when the run id is known, else `call:<trace>`. */
  key: string;
  runId: string | null;
  /** 1-based ordinal after ordering by start time. */
  ordinal: number;
  call: AiCall | null;
  callTrace: string | null;
  session: AiTaskSession | null;
  observed: ObserveSession | null;
  frame: ObservedFrame | null;
  /** The scrubbed command summary from the call, when no run record is available yet. */
  commandHint: string;
  startedAtMs: number | null;
  /** Wire call state for a not-yet-finished execution. */
  callState: AiCallState | null;
  /** Raw observed run/session state (`running`, `succeeded`, `open`, `closed`, …). */
  stateWord: string;
};

/** The run id in a `run:<id>` session id, or null when the id is not a run session. */
export function runIdFromSessionId(sessionId: string): string | null {
  return sessionId.startsWith("run:") && sessionId.length > 4 ? sessionId.slice(4) : null;
}

function commandHintOf(call: AiCall | null): string {
  if (call === null) return "";
  const summary = call.argsSummary.trim();
  if (summary.startsWith("{")) {
    try {
      const parsed: unknown = JSON.parse(summary);
      if (typeof parsed === "object" && parsed !== null && !Array.isArray(parsed)) {
        const record = parsed as Record<string, unknown>;
        if (typeof record.command === "string" && record.command !== "") {
          const args = Array.isArray(record.args)
            ? record.args.filter((entry): entry is string => typeof entry === "string")
            : [];
          return [record.command, ...args].join(" ").replace(/\s+/g, " ").trim();
        }
        if (typeof record.text === "string" && record.text !== "") return record.text.replace(/\s+/g, " ").trim();
      }
    } catch {
      /* not JSON: fall through to the scrubbed summary */
    }
  }
  if (summary.startsWith("command=")) return summary.slice("command=".length).replace(/\s+/g, " ").trim();
  return summary;
}

function frameRunId(frame: ObservedFrame): string | null {
  const body = frame.frame;
  if (body?.runId !== undefined && body.runId !== "") return body.runId;
  return runIdFromSessionId(frame.sessionId);
}

/**
 * Derive this task's Run executions, oldest first. Runs come from task run sessions, the task's
 * observed run sessions/frames and its `runs.exec` calls; a call whose run id has not been
 * attributed yet is kept as a call-only execution so the window can show that it is running.
 */
export function taskRunEntries(task: AiTask, observation: ObserveState): TaskRunEntry[] {
  const calls = aiOrderedCalls(task).filter((call) => call.tool === "runs.exec");

  const framesByRun = new Map<string, ObservedFrame>();
  for (const frame of Object.values(observation.frames)) {
    if (frame.kind !== "run" && frame.kind !== "runs" && frame.frame?.format !== "run") continue;
    const runId = frameRunId(frame);
    if (runId === null) continue;
    const previous = framesByRun.get(runId);
    if (previous === undefined || frame.revision >= previous.revision) framesByRun.set(runId, frame);
  }

  const observedByRun = new Map<string, ObserveSession>();
  for (const session of observation.ready?.sessions ?? []) {
    if (session.kind !== "run" && session.kind !== "runs") continue;
    const runId = runIdFromSessionId(session.sessionId) ?? session.sessionId;
    if (runId !== "" && runId !== "run" && !observedByRun.has(runId)) observedByRun.set(runId, session);
  }

  const taskSessionByRun = new Map<string, AiTaskSession>();
  for (const session of task.sessions) {
    if (session.kind !== "run" && session.kind !== "runs") continue;
    const runId = session.target ?? runIdFromSessionId(session.sessionId);
    if (runId !== null && runId !== "") taskSessionByRun.set(runId, session);
  }

  const runByCall = new Map<string, string>();
  for (const [runId, frame] of framesByRun) if (frame.call !== null) runByCall.set(frame.call, runId);
  for (const [runId, session] of observedByRun) if (session.call !== null && !runByCall.has(session.call)) runByCall.set(session.call, runId);

  const callByRun = new Map<string, AiCall>();
  const unmatchedCalls: AiCall[] = [];
  for (const call of calls) {
    const fromSession = call.sessionId !== null ? runIdFromSessionId(call.sessionId) : null;
    const runId = fromSession ?? runByCall.get(call.trace) ?? null;
    if (runId !== null && runId !== "") {
      if (!callByRun.has(runId)) callByRun.set(runId, call);
    } else {
      unmatchedCalls.push(call);
    }
  }

  const runIds = new Set<string>([
    ...taskSessionByRun.keys(),
    ...observedByRun.keys(),
    ...framesByRun.keys(),
    ...callByRun.keys()
  ]);

  const entries: { entry: TaskRunEntry; order: number; sequence: number }[] = [];
  let sequence = 0;
  for (const runId of runIds) {
    const call = callByRun.get(runId) ?? null;
    const session = taskSessionByRun.get(runId) ?? null;
    const observed = observedByRun.get(runId) ?? null;
    const frame = framesByRun.get(runId) ?? null;
    const startedAtMs = call?.startedAtMs ?? session?.startedAtMs ?? frame?.atMs ?? null;
    const frameState = frame?.frame?.runState?.toLowerCase() ?? "";
    const sessionState = session?.state ?? observed?.state ?? "";
    const stateWord = frameState !== "" ? frameState : sessionState !== "" ? sessionState.toLowerCase() : "";
    entries.push({
      order: startedAtMs ?? Number.MAX_SAFE_INTEGER,
      sequence: sequence++,
      entry: {
        key: `run:${runId}`,
        runId,
        ordinal: 0,
        call,
        callTrace: call?.trace ?? frame?.call ?? observed?.call ?? null,
        session,
        observed,
        frame,
        commandHint: commandHintOf(call),
        startedAtMs,
        callState: call !== null ? aiCallState(call) : null,
        stateWord
      }
    });
  }
  for (const call of unmatchedCalls) {
    entries.push({
      order: call.startedAtMs ?? Number.MAX_SAFE_INTEGER,
      sequence: sequence++,
      entry: {
        key: `call:${call.trace}`,
        runId: null,
        ordinal: 0,
        call,
        callTrace: call.trace,
        session: null,
        observed: null,
        frame: null,
        commandHint: commandHintOf(call),
        startedAtMs: call.startedAtMs,
        callState: aiCallState(call),
        stateWord: ""
      }
    });
  }
  entries.sort((left, right) => left.order - right.order || left.sequence - right.sequence);
  return entries.map((item, index) => ({ ...item.entry, ordinal: index + 1 }));
}

/** The newest run, selected when the operator has not picked an older one. */
export function defaultTaskRun(entries: readonly TaskRunEntry[]): TaskRunEntry | null {
  return entries.length > 0 ? entries[entries.length - 1]! : null;
}
