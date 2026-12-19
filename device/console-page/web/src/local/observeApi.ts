/**
 * Read-only observation stream helper (design/page.md §3.4, §4.1; operator.md §4).
 *
 * One `EventSource` on the selected task's stream — `GET /api/local/observe?task=<id>[&session=]`
 * locally, `GET /api/group/observe?device=<target>&task=<id>[&session=]` for a remote machine —
 * same-origin, GET only, with no token, no header and no `/mcp/all`. The server events are
 * `observe.ready`, `observe.frame`, `observe.approval`, `observe.session_end`, `observe.lagged`
 * and `observe.end`; unknown events are ignored.
 *
 * Remote task discovery (D10 §3): the group observe stream is a push stream. Opened without a
 * `task` (`GET /api/group/observe?device=<target>`), it also pushes the target's read-only task
 * summaries; the page accepts them as `observe.tasks` (list) / `observe.task` (one summary) and
 * never polls `GET /api/group/tasks` (a one-shot read stays only as reconnect fallback).
 *
 * Reconnection is owned here, not by `EventSource`: a transport error closes the source and
 * retries with the 1/2/4/8/15 s backoff plus bounded jitter (`aiReconnectDelay`). A server
 * `observe.end` is terminal — it ends the stream and no retry happens until a new task/state
 * opens a new stream. No replay or history is claimed: a reconnect starts with a fresh
 * `observe.ready`.
 */
import { aiReconnectDelay, parseAiTask, parseAiTaskList, type AiTask } from "./localAiModel";
import type { EventSourceLike } from "../liveActivity";

export type ObserveSource = "local" | "group";

export type ObserveSession = {
  sessionId: string;
  kind: string;
  tool: string;
  call: string | null;
  client: string | null;
  state: string;
};

export type ObserveReady = {
  source: string;
  deviceId: string;
  taskId: string;
  state: string;
  paused: boolean;
  sessions: ObserveSession[];
  pendingApprovals: number;
  fps: number;
  maxFrameBytes: number;
};

export type ObserveFrameKind = "text" | "image" | "run";

export type ObserveFrameBody = {
  format: string;
  /** text / run */
  text?: string;
  lines?: number;
  bytes?: number;
  truncated?: boolean;
  runId?: string;
  runState?: string;
  tail?: string;
  /** image */
  mime?: string;
  data?: string;
  width?: number;
  height?: number;
  stream?: string;
};

export type ObserveFrame = {
  taskId: string;
  sessionId: string;
  kind: string;
  tool: string;
  call: string | null;
  client: string | null;
  state: string;
  seq: number;
  atMs: number | null;
  frame: ObserveFrameBody | null;
};

export type ObserveApproval = {
  taskId: string | null;
  sessionId: string | null;
  call: string | null;
  tool: string;
  argsSummary: string;
  state: "pending" | "allowed_once" | "denied" | "expired" | "cancelled" | "unavailable";
  expiresAtMs: number | null;
};

export type ObserveSessionEnd = { taskId: string | null; sessionId: string; reason: string };
export type ObserveLagged = { dropped: number; taskId: string | null };
export type ObserveEnd = { reason: string; taskId: string | null };

export type ObserveErrorInfo = { kind: "transport"; attempt: number };

export type ObserveHandlers = {
  onReady?: (ready: ObserveReady) => void;
  onFrame?: (frame: ObserveFrame) => void;
  onApproval?: (approval: ObserveApproval) => void;
  onSessionEnd?: (end: ObserveSessionEnd) => void;
  onLagged?: (lagged: ObserveLagged) => void;
  onEnd?: (end: ObserveEnd) => void;
  onError?: (error: ObserveErrorInfo) => void;
  /** A reconnect was scheduled after a transport error (attempt is 0-based). */
  onReconnect?: (attempt: number, delayMs: number) => void;
  /** Remote discovery over the group push stream: read-only task summaries. */
  onTask?: (task: AiTask) => void;
  onTasks?: (tasks: AiTask[]) => void;
};

export type OpenObserveInput = {
  /** Required for a local stream; optional for a group stream (absent = task discovery push). */
  taskId?: string;
  session?: string;
  /** When set, the stream is the group read-only observe route for this target device. */
  groupDevice?: string;
  handlers: ObserveHandlers;
  eventSourceFactory?: (url: string) => EventSourceLike;
  rng?: () => number;
};

export type ObserveFeed = { close: () => void; url: string };

/** The exact same-origin URL for one observation stream (no credentials, no extra paths). */
export function observeUrl(input: { taskId?: string; session?: string; groupDevice?: string }): string {
  const taskId = input.taskId ?? "";
  if (input.groupDevice !== undefined && input.groupDevice !== "") {
    const params = [`device=${encodeURIComponent(input.groupDevice)}`];
    if (taskId !== "") params.push(`task=${encodeURIComponent(taskId)}`);
    if (input.session !== undefined && input.session !== "") params.push(`session=${encodeURIComponent(input.session)}`);
    return `/api/group/observe?${params.join("&")}`;
  }
  const params = [`task=${encodeURIComponent(taskId)}`];
  if (input.session !== undefined && input.session !== "") params.push(`session=${encodeURIComponent(input.session)}`);
  return `/api/local/observe?${params.join("&")}`;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function str(value: unknown): string {
  return typeof value === "string" ? value : typeof value === "number" ? String(value) : "";
}

function num(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function parseJson(text: unknown): Record<string, unknown> | null {
  if (typeof text !== "string" || text === "") return null;
  try {
    const parsed = JSON.parse(text) as unknown;
    return isRecord(parsed) ? parsed : null;
  } catch {
    return null;
  }
}

export function parseObserveReady(value: unknown): ObserveReady | null {
  if (!isRecord(value)) return null;
  const sessions: ObserveSession[] = [];
  if (Array.isArray(value.sessions)) {
    for (const entry of value.sessions) {
      if (!isRecord(entry)) continue;
      const sessionId = str(entry.session_id);
      if (sessionId === "") continue;
      sessions.push({
        sessionId,
        kind: str(entry.kind),
        tool: str(entry.tool),
        call: str(entry.call) || null,
        client: str(entry.client) || null,
        state: str(entry.state)
      });
    }
  }
  return {
    source: str(value.source),
    deviceId: str(value.device_id),
    taskId: str(value.task_id),
    state: str(value.state),
    paused: value.paused === true,
    sessions,
    pendingApprovals: num(value.pending_approvals) ?? 0,
    fps: num(value.fps) ?? 2,
    maxFrameBytes: num(value.max_frame_bytes) ?? 524_288
  };
}

function parseFrameBody(value: unknown): ObserveFrameBody | null {
  if (!isRecord(value)) return null;
  const body: ObserveFrameBody = { format: str(value.format) };
  if (typeof value.text === "string") body.text = value.text;
  if (typeof value.lines === "number") body.lines = value.lines;
  if (typeof value.bytes === "number") body.bytes = value.bytes;
  if (typeof value.truncated === "boolean") body.truncated = value.truncated;
  if (typeof value.run_id === "string") body.runId = value.run_id;
  if (typeof value.run_state === "string") body.runState = value.run_state;
  if (typeof value.tail === "string") body.tail = value.tail;
  if (typeof value.mime === "string") body.mime = value.mime;
  if (typeof value.data === "string") body.data = value.data;
  if (typeof value.width === "number") body.width = value.width;
  if (typeof value.height === "number") body.height = value.height;
  if (typeof value.stream === "string") body.stream = value.stream;
  return body;
}

export function parseObserveFrame(value: unknown): ObserveFrame | null {
  if (!isRecord(value)) return null;
  const sessionId = str(value.session_id);
  if (sessionId === "") return null;
  return {
    taskId: str(value.task_id),
    sessionId,
    kind: str(value.kind),
    tool: str(value.tool),
    call: str(value.call) || null,
    client: str(value.client) || null,
    state: str(value.state),
    seq: num(value.seq) ?? 0,
    atMs: num(value.at_ms),
    frame: parseFrameBody(value.frame)
  };
}

export function parseObserveApproval(value: unknown): ObserveApproval | null {
  if (!isRecord(value)) return null;
  const stateRaw = str(value.state);
  const state = stateRaw === "allowed_once" || stateRaw === "denied" || stateRaw === "expired" || stateRaw === "cancelled" || stateRaw === "unavailable" || stateRaw === "pending" ? stateRaw : "pending";
  return {
    taskId: str(value.task_id) || null,
    sessionId: str(value.session_id) || null,
    call: str(value.call) || null,
    tool: str(value.tool),
    argsSummary: str(value.args_summary),
    state,
    expiresAtMs: num(value.expires_at_ms)
  };
}

export function parseObserveSessionEnd(value: unknown): ObserveSessionEnd | null {
  if (!isRecord(value)) return null;
  const sessionId = str(value.session_id);
  if (sessionId === "") return null;
  return { taskId: str(value.task_id) || null, sessionId, reason: str(value.reason) };
}

export function parseObserveLagged(value: unknown): ObserveLagged {
  const record = isRecord(value) ? value : {};
  const dropped = num(record.dropped);
  return { dropped: dropped === null ? 0 : Math.max(0, Math.floor(dropped)), taskId: str(record.task_id) || null };
}

export function parseObserveEnd(value: unknown): ObserveEnd {
  const record = isRecord(value) ? value : {};
  return { reason: str(record.reason) || "unknown", taskId: str(record.task_id) || null };
}

/** One pushed task summary (`observe.task`): a task document or `{task}` wrapper. */
export function parseObserveTask(value: unknown): AiTask | null {
  if (!isRecord(value)) return null;
  return parseAiTask(isRecord(value.task) ? value.task : value);
}

/** Pushed task summaries (`observe.tasks`): a list or `{tasks}` wrapper. */
export function parseObserveTasks(value: unknown): AiTask[] {
  if (Array.isArray(value)) return parseAiTaskList(value);
  if (isRecord(value)) return parseAiTaskList(value);
  return [];
}

/**
 * Open one observation stream with reconnect-on-transport-error only.
 *
 * The `factory` defaults to `EventSource` when the runtime has one; the page's tests inject a
 * fake source. Returns a handle whose `close()` ends the stream and cancels any pending retry.
 */
export function openObserve(input: OpenObserveInput): ObserveFeed | null {
  const factory: ((url: string) => EventSourceLike) | null =
    input.eventSourceFactory ??
    (() => {
      const global = globalThis as { EventSource?: new (url: string) => EventSourceLike };
      return typeof global.EventSource === "function" ? (url: string) => new global.EventSource!(url) : null;
    })();
  if (factory === null) return null;
  // A local stream always names its task; a group stream may omit it for task discovery.
  if ((input.groupDevice === undefined || input.groupDevice === "") && (input.taskId === undefined || input.taskId === "")) return null;
  const url = observeUrl(input);
  const rng = input.rng ?? Math.random;
  let closed = false;
  let terminal = false;
  let attempt = 0;
  let source: EventSourceLike | null = null;
  let timer: ReturnType<typeof setTimeout> | null = null;

  const detach = () => {
    if (source !== null) {
      try {
        source.close();
      } catch {
        /* a fake source without close is tolerated */
      }
      source = null;
    }
  };

  const connect = () => {
    if (closed || terminal) return;
    let current: EventSourceLike;
    try {
      current = factory(url);
    } catch {
      schedule();
      return;
    }
    source = current;
    const on = (name: string, handler: (body: Record<string, unknown>) => void) => {
      current.addEventListener(name, (event: MessageEvent) => {
        if (closed || source !== current) return;
        const body = parseJson(event.data);
        if (body !== null) handler(body);
      });
    };
    on("observe.ready", (body) => {
      const ready = parseObserveReady(body);
      if (ready === null) return;
      attempt = 0;
      input.handlers.onReady?.(ready);
    });
    on("observe.frame", (body) => {
      const frame = parseObserveFrame(body);
      if (frame !== null) input.handlers.onFrame?.(frame);
    });
    on("observe.approval", (body) => {
      const approval = parseObserveApproval(body);
      if (approval !== null) input.handlers.onApproval?.(approval);
    });
    on("observe.session_end", (body) => {
      const end = parseObserveSessionEnd(body);
      if (end !== null) input.handlers.onSessionEnd?.(end);
    });
    on("observe.lagged", (body) => input.handlers.onLagged?.(parseObserveLagged(body)));
    on("observe.task", (body) => {
      const task = parseObserveTask(body);
      if (task !== null) input.handlers.onTask?.(task);
    });
    on("observe.tasks", (body) => {
      input.handlers.onTasks?.(parseObserveTasks(body));
    });
    on("observe.end", (body) => {
      // A server end is terminal: close and do not reconnect until a new task/state opens one.
      terminal = true;
      detach();
      input.handlers.onEnd?.(parseObserveEnd(body));
    });
    current.onerror = () => {
      if (closed || terminal || source !== current) return;
      detach();
      input.handlers.onError?.({ kind: "transport", attempt });
      schedule();
    };
  };

  const schedule = () => {
    if (closed || terminal) return;
    const delay = aiReconnectDelay(attempt, rng);
    const index = attempt;
    attempt += 1;
    input.handlers.onReconnect?.(index, delay);
    timer = setTimeout(() => {
      timer = null;
      connect();
    }, delay);
  };

  connect();

  return {
    url,
    close: () => {
      if (closed) return;
      closed = true;
      if (timer !== null) clearTimeout(timer);
      timer = null;
      detach();
    }
  };
}
