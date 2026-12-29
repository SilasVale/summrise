/**
 * The page's operator/approval/task action helpers (design/page.md §4.1; operator.md §2–§4).
 *
 * Every call is a bounded same-origin JSON request with no credential and no page-holder header:
 * reads use 7 s, actions 10 s. Nothing here throws or auto-resends: a timeout or transport error
 * is a named failure, and the caller must reconcile from `GET /api/local/approvals` /
 * `/api/local/operator` / `/api/local/tasks` rather than sending the same decision twice. The
 * server's `{"error":{"code","message"}}` maps to the closed `AiErrorCode` set; unknown codes fall
 * back to `http_error` so no component prints a raw server string as a state.
 */
import type { FetchLike } from "../localApi";
import {
  aiClampText,
  aiTaskIdOf,
  parseAiApprovalList,
  parseAiApprovalPolicy,
  parseAiApprovalsRead,
  parseAiOperatorSnapshot,
  parseAiTaskDoc,
  parseAiTaskList,
  type AiApproval,
  type AiApprovalPolicy,
  type AiApprovalsRead,
  type AiBrowserPolicy,
  type AiCall,
  type AiErrorCode,
  type AiInflightCall,
  type AiOperatorSnapshot,
  type AiTask,
  type AiTaskState
} from "./localAiModel";

export const AI_READ_TIMEOUT_MS = 7_000;
export const AI_ACTION_TIMEOUT_MS = 10_000;

export type AiFailure = {
  kind: "failed";
  code: AiErrorCode;
  status: number;
  reason: string;
  retryAfterMs: number | null;
  /** The server's own code when it sent one not in the closed set (diagnostics only). */
  serverCode: string | null;
  /** 409 `calls_in_flight` carries the calls that must be cancelled or waited out. */
  calls?: AiInflightCall[];
  /** 409 `approval_not_pending` carries the approval's current state. */
  state?: string | null;
  /** 409 `policy_conflict` carries the current server revision (reload before retrying). */
  revision?: number | null;
};

export type AiResult<T> = { kind: "ok"; value: T } | AiFailure;

const defaultFetch: FetchLike = (input, init) => fetch(input, init);

const CLOSED_CODES: Record<string, AiErrorCode> = {
  timeout: "timeout",
  network: "network",
  approval_unknown: "approval_unknown",
  approval_not_pending: "approval_not_pending",
  approval_expired: "approval_expired",
  approval_cancelled: "approval_cancelled",
  rate_limited: "rate_limited",
  invalid_policy: "invalid_policy",
  policy_conflict: "policy_conflict",
  audit_unavailable: "audit_unavailable",
  task_unknown: "task_unknown",
  task_ended: "task_ended",
  task_handed_over: "task_handed_over",
  task_not_handed_over: "task_not_handed_over",
  handover_busy: "handover_busy",
  no_handover_sessions: "no_handover_sessions",
  calls_in_flight: "calls_in_flight",
  session_not_held_by_operator: "session_not_held_by_operator",
  call_unknown: "call_unknown",
  invalid_request: "invalid_request",
  not_available: "not_available"
};

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function describe(cause: unknown): string {
  if (cause instanceof Error && cause.message) return cause.message;
  return String(cause);
}

function timeoutFailure(): AiFailure {
  return { kind: "failed", code: "timeout", status: 0, reason: "the request did not answer in time", retryAfterMs: null, serverCode: null };
}

function networkFailure(cause: unknown): AiFailure {
  return { kind: "failed", code: "network", status: 0, reason: describe(cause), retryAfterMs: null, serverCode: null };
}

function errorCodes(body: unknown): { code: string | null; message: string | null } {
  if (!isRecord(body)) return { code: null, message: null };
  const message = typeof body.message === "string" && body.message.trim() !== "" ? body.message.trim() : null;
  if (typeof body.error === "string" && body.error.trim() !== "") return { code: body.error.trim(), message };
  if (isRecord(body.error)) {
    const nested = typeof body.error.code === "string" ? body.error.code.trim() : "";
    const nestedMessage = typeof body.error.message === "string" && body.error.message.trim() !== "" ? body.error.message.trim() : message;
    if (nested !== "") return { code: nested, message: nestedMessage };
  }
  if (typeof body.code === "string" && body.code.trim() !== "") return { code: body.code.trim(), message };
  return { code: null, message };
}

function retryAfterMsOf(body: unknown, response: Response): number | null {
  if (isRecord(body) && typeof body.retry_after_ms === "number" && Number.isFinite(body.retry_after_ms)) return body.retry_after_ms;
  const header = typeof response.headers?.get === "function" ? response.headers.get("retry-after") : null;
  if (header === null || header === undefined || header.trim() === "") return null;
  const seconds = Number(header.trim());
  return Number.isFinite(seconds) && seconds >= 0 ? Math.round(seconds * 1000) : null;
}

function inflightCallsOf(body: unknown): AiInflightCall[] | undefined {
  if (!isRecord(body) || !Array.isArray(body.calls)) return undefined;
  const calls: AiInflightCall[] = [];
  for (const entry of body.calls) {
    if (!isRecord(entry)) continue;
    const trace = aiClampText(entry.trace ?? entry.call, 128);
    if (trace === "") continue;
    calls.push({
      trace,
      tool: aiClampText(entry.tool, 80),
      sessionId: entry.session_id !== undefined ? aiClampText(entry.session_id, 128) || null : null,
      elapsedMs: typeof entry.elapsed_ms === "number" && Number.isFinite(entry.elapsed_ms) ? Math.max(0, entry.elapsed_ms) : 0
    });
  }
  return calls;
}

function failureOf(status: number, body: unknown, response: Response): AiFailure {
  const { code, message } = errorCodes(body);
  const mapped: AiErrorCode | null = code !== null ? CLOSED_CODES[code] ?? null : null;
  let closed: AiErrorCode;
  if (mapped !== null) closed = mapped;
  else if (status === 429) closed = "rate_limited";
  else if (status === 408 || status === 504) closed = "timeout";
  else if (status === 404) closed = "not_available";
  else if (status === 400) closed = "invalid_request";
  else closed = "http_error";
  const state = isRecord(body) && typeof body.state === "string" ? body.state : null;
  const calls = inflightCallsOf(body);
  const revision = isRecord(body) && typeof body.revision === "number" && Number.isFinite(body.revision) ? body.revision : null;
  return {
    kind: "failed",
    code: closed,
    status,
    reason: message ?? `HTTP ${status}`,
    retryAfterMs: retryAfterMsOf(body, response),
    serverCode: code,
    ...(state !== null ? { state } : {}),
    ...(calls !== undefined ? { calls } : {}),
    ...(revision !== null ? { revision } : {})
  };
}

async function aiRequest(
  method: "GET" | "POST",
  path: string,
  body: unknown,
  fetchFn: FetchLike,
  timeoutMs: number
): Promise<{ kind: "ok"; value: unknown; status: number } | AiFailure> {
  const controller = new AbortController();
  const timer = setTimeout(() => {
    controller.abort(Object.assign(new Error("the request did not answer in time"), { name: "TimeoutError" }));
  }, timeoutMs);
  let response: Response;
  try {
    response = await fetchFn(path, {
      method,
      signal: controller.signal,
      headers: {
        accept: "application/json",
        ...(body !== undefined ? { "content-type": "application/json" } : {})
      },
      ...(body !== undefined ? { body: JSON.stringify(body) } : {})
    });
  } catch (cause) {
    if (cause instanceof Error && (cause.name === "TimeoutError" || cause.name === "AbortError")) return timeoutFailure();
    return networkFailure(cause);
  } finally {
    clearTimeout(timer);
  }
  let raw = "";
  try {
    raw = await response.text();
  } catch {
    raw = "";
  }
  let parsed: unknown = null;
  try {
    parsed = raw === "" ? null : (JSON.parse(raw) as unknown);
  } catch {
    parsed = null;
  }
  if (!response.ok) return failureOf(response.status, parsed, response);
  return { kind: "ok", value: parsed, status: response.status };
}

// ── Task reads (`/api/local/tasks`) ───────────────────────────────────────────────────────────

/**
 * `GET /api/local/tasks` → newest-first task summaries (7 s bound). The page reads the server's
 * full retained window (max 64) so the list read can reconcile the rows it holds; it draws up to
 * 40 of them.
 */
export async function listTasks(fetchFn: FetchLike = defaultFetch): Promise<AiResult<AiTask[]>> {
  const answer = await aiRequest("GET", "/api/local/tasks?limit=64", undefined, fetchFn, AI_READ_TIMEOUT_MS);
  if (answer.kind !== "ok") return answer;
  return { kind: "ok", value: parseAiTaskList(answer.value) };
}

/** `GET /api/local/tasks/:task_id` → the task document with its calls (7 s bound). */
export async function getTask(taskId: string, fetchFn: FetchLike = defaultFetch): Promise<AiResult<{ task: AiTask; calls: AiCall[] }>> {
  const answer = await aiRequest("GET", `/api/local/tasks/${encodeURIComponent(taskId)}`, undefined, fetchFn, AI_READ_TIMEOUT_MS);
  if (answer.kind !== "ok") return answer;
  const doc = parseAiTaskDoc(answer.value);
  if (doc === null) return { kind: "failed", code: "http_error", status: answer.status, reason: "malformed task document", retryAfterMs: null, serverCode: null };
  return { kind: "ok", value: doc };
}

// ── Approvals (operator.md §2) ────────────────────────────────────────────────────────────────

/** `GET /api/local/approvals?task_id=` → pending + recent, limits and revision. */
export async function listApprovals(taskId?: string, fetchFn: FetchLike = defaultFetch): Promise<AiResult<AiApprovalsRead>> {
  const query = taskId !== undefined && taskId !== "" ? `?task_id=${encodeURIComponent(taskId)}` : "";
  const answer = await aiRequest("GET", `/api/local/approvals${query}`, undefined, fetchFn, AI_READ_TIMEOUT_MS);
  if (answer.kind !== "ok") return answer;
  return { kind: "ok", value: parseAiApprovalsRead(answer.value) };
}

export type AiDecisionResult = {
  approvalId: string;
  state: "allowed_once" | "denied";
  decidedAtMs: number | null;
  call: string | null;
  tool: string;
  taskId: string | null;
  sessionId: string | null;
};

/**
 * `POST /api/local/approvals/:id/decision {decision}` — one bounded attempt, never auto-resent.
 * 409 `approval_not_pending` carries `state` on the failure (`AiFailure.state`).
 */
export async function decideApproval(approvalId: string, decision: "allow_once" | "deny", fetchFn: FetchLike = defaultFetch): Promise<AiResult<AiDecisionResult>> {
  const answer = await aiRequest("POST", `/api/local/approvals/${encodeURIComponent(approvalId)}/decision`, { decision }, fetchFn, AI_ACTION_TIMEOUT_MS);
  if (answer.kind !== "ok") return answer;
  const body = isRecord(answer.value) ? answer.value : {};
  const state = body.state === "allowed_once" || body.state === "denied" ? body.state : decision === "allow_once" ? "allowed_once" : "denied";
  return {
    kind: "ok",
    value: {
      approvalId: aiClampText(body.approval_id ?? approvalId, 128),
      state,
      decidedAtMs: typeof body.decided_at_ms === "number" ? body.decided_at_ms : null,
      call: body.call !== undefined ? aiClampText(body.call, 128) || null : null,
      tool: aiClampText(body.tool, 80),
      taskId: body.task_id !== undefined ? aiClampText(body.task_id, 128) || null : null,
      sessionId: body.session_id !== undefined ? aiClampText(body.session_id, 128) || null : null
    }
  };
}

/** `GET /api/local/approvals/policy` → defaults, per-client overrides and limits. */
export async function getApprovalPolicy(fetchFn: FetchLike = defaultFetch): Promise<AiResult<AiApprovalPolicy>> {
  const answer = await aiRequest("GET", "/api/local/approvals/policy", undefined, fetchFn, AI_READ_TIMEOUT_MS);
  if (answer.kind !== "ok") return answer;
  return { kind: "ok", value: parseAiApprovalPolicy(answer.value) };
}

export type AiPolicyPatch = {
  client_key?: string;
  ask_tools?: string[];
  browser_actions?: AiBrowserPolicy;
  expected_revision?: number;
};

/** `POST /api/local/approvals/policy` → the saved policy (revision CAS; 409 `policy_conflict`). */
export async function setApprovalPolicy(patch: AiPolicyPatch, fetchFn: FetchLike = defaultFetch): Promise<AiResult<AiApprovalPolicy>> {
  const body: Record<string, unknown> = {};
  if (patch.client_key !== undefined) body.client_key = patch.client_key;
  if (patch.ask_tools !== undefined) body.ask_tools = patch.ask_tools;
  if (patch.browser_actions !== undefined) body.browser_actions = patch.browser_actions;
  if (patch.expected_revision !== undefined) body.expected_revision = patch.expected_revision;
  const answer = await aiRequest("POST", "/api/local/approvals/policy", body, fetchFn, AI_ACTION_TIMEOUT_MS);
  if (answer.kind !== "ok") return answer;
  return { kind: "ok", value: parseAiApprovalPolicy(answer.value) };
}

// ── Operator reads and actions (operator.md §3) ──────────────────────────────────────────────

/** `GET /api/local/operator` → pause/handover/task read model. */
export async function operatorSnapshot(fetchFn: FetchLike = defaultFetch): Promise<AiResult<AiOperatorSnapshot>> {
  const answer = await aiRequest("GET", "/api/local/operator", undefined, fetchFn, AI_READ_TIMEOUT_MS);
  if (answer.kind !== "ok") return answer;
  return { kind: "ok", value: parseAiOperatorSnapshot(answer.value) };
}

export type AiPauseResult = {
  revision: number | null;
  operatorPaused: boolean | null;
  taskId: string | null;
  paused: boolean | null;
  changed: boolean | null;
};

/** `POST /api/local/operator/pause {scope:"all"|"task", task_id?, paused}`. */
export async function pause(
  scope: "all" | "task",
  taskId: string | null,
  pausedState: boolean,
  fetchFn: FetchLike = defaultFetch
): Promise<AiResult<AiPauseResult>> {
  const body: Record<string, unknown> = scope === "all" ? { scope: "all", paused: pausedState } : { scope: "task", task_id: taskId ?? "", paused: pausedState };
  const answer = await aiRequest("POST", "/api/local/operator/pause", body, fetchFn, AI_ACTION_TIMEOUT_MS);
  if (answer.kind !== "ok") return answer;
  const value = isRecord(answer.value) ? answer.value : {};
  return {
    kind: "ok",
    value: {
      revision: typeof value.revision === "number" ? value.revision : null,
      operatorPaused: typeof value.operator_paused === "boolean" ? value.operator_paused : null,
      taskId: value.task_id !== undefined ? aiClampText(value.task_id, 128) || null : null,
      paused: typeof value.paused === "boolean" ? value.paused : null,
      changed: typeof value.changed === "boolean" ? value.changed : null
    }
  };
}

export type AiCancelCallResult = { trace: string; cancelled: boolean; state: string | null };

/** `POST /api/local/operator/calls/:trace/cancel {}` — cancels one in-flight call. */
export async function cancelCall(trace: string, fetchFn: FetchLike = defaultFetch): Promise<AiResult<AiCancelCallResult>> {
  const answer = await aiRequest("POST", `/api/local/operator/calls/${encodeURIComponent(trace)}/cancel`, {}, fetchFn, AI_ACTION_TIMEOUT_MS);
  if (answer.kind !== "ok") return answer;
  const value = isRecord(answer.value) ? answer.value : {};
  return {
    kind: "ok",
    value: {
      trace: aiClampText(value.trace ?? trace, 128),
      cancelled: value.cancelled === true,
      state: typeof value.state === "string" ? aiClampText(value.state, 40) : null
    }
  };
}

export type AiHandoverSession = { sessionId: string; kind: string };
export type AiTakeoverResult = {
  taskId: string;
  state: "handed_over";
  handoverId: string | null;
  handedOverAtMs: number | null;
  sessions: AiHandoverSession[];
};

function handoverSessionsOf(value: unknown): AiHandoverSession[] {
  if (!Array.isArray(value)) return [];
  const out: AiHandoverSession[] = [];
  for (const entry of value) {
    if (typeof entry === "string") {
      out.push({ sessionId: aiClampText(entry, 128), kind: aiClampText(entry.split(":")[0], 20) });
      continue;
    }
    if (!isRecord(entry)) continue;
    const sessionId = aiClampText(entry.session_id ?? entry.id, 128);
    if (sessionId === "") continue;
    out.push({ sessionId, kind: aiClampText(entry.kind, 20) });
  }
  return out;
}

/**
 * `POST /api/local/operator/tasks/:id/takeover {sessions?}` — absent `sessions` hands over all
 * active sessions. 409 `calls_in_flight` returns the calls on the failure (to cancel or wait out).
 */
export async function takeover(taskId: string, sessions?: string[], fetchFn: FetchLike = defaultFetch): Promise<AiResult<AiTakeoverResult>> {
  const body = sessions !== undefined ? { sessions } : {};
  const answer = await aiRequest("POST", `/api/local/operator/tasks/${encodeURIComponent(taskId)}/takeover`, body, fetchFn, AI_ACTION_TIMEOUT_MS);
  if (answer.kind !== "ok") return answer;
  const value = isRecord(answer.value) ? answer.value : {};
  return {
    kind: "ok",
    value: {
      taskId: aiClampText(value.task_id ?? taskId, 128),
      state: "handed_over",
      handoverId: value.handover_id !== undefined ? aiClampText(value.handover_id, 128) || null : null,
      handedOverAtMs: typeof value.handed_over_at_ms === "number" ? value.handed_over_at_ms : null,
      sessions: handoverSessionsOf(value.sessions)
    }
  };
}

export type AiHandbackResult = { taskId: string; state: "running"; sessions: AiHandoverSession[] };

/** `POST /api/local/operator/tasks/:id/handback {sessions?}` — only when handed over. */
export async function handback(taskId: string, sessions?: string[], fetchFn: FetchLike = defaultFetch): Promise<AiResult<AiHandbackResult>> {
  const body = sessions !== undefined ? { sessions } : {};
  const answer = await aiRequest("POST", `/api/local/operator/tasks/${encodeURIComponent(taskId)}/handback`, body, fetchFn, AI_ACTION_TIMEOUT_MS);
  if (answer.kind !== "ok") return answer;
  const value = isRecord(answer.value) ? answer.value : {};
  return {
    kind: "ok",
    value: {
      taskId: aiClampText(value.task_id ?? taskId, 128),
      state: "running",
      sessions: handoverSessionsOf(value.sessions)
    }
  };
}

export type AiEndTaskResult = { taskId: string; state: AiTaskState; endedAtMs: number | null; reason: string | null };

/** `POST /api/local/operator/tasks/:id/end {outcome, reason?}`. */
export async function endTask(
  taskId: string,
  outcome: "completed" | "aborted",
  reason?: string,
  fetchFn: FetchLike = defaultFetch
): Promise<AiResult<AiEndTaskResult>> {
  const trimmed = reason !== undefined ? aiClampText(reason, 200) : "";
  const body = trimmed === "" ? { outcome } : { outcome, reason: trimmed };
  const answer = await aiRequest("POST", `/api/local/operator/tasks/${encodeURIComponent(taskId)}/end`, body, fetchFn, AI_ACTION_TIMEOUT_MS);
  if (answer.kind !== "ok") return answer;
  const value = isRecord(answer.value) ? answer.value : {};
  const state: AiTaskState =
    value.state === "running" || value.state === "handed_over" || value.state === "completed" || value.state === "aborted" || value.state === "expired"
      ? value.state
      : outcome === "completed"
        ? "completed"
        : "aborted";
  return {
    kind: "ok",
    value: {
      taskId: aiClampText(value.task_id ?? taskId, 128),
      state,
      endedAtMs: typeof value.ended_at_ms === "number" ? value.ended_at_ms : null,
      reason: value.reason !== undefined ? aiClampText(value.reason, 200) || null : trimmed === "" ? null : trimmed
    }
  };
}

export type AiClearTestTasksResult = {
  /** Tasks actually removed by the device. */
  cleared: number;
  taskIds: string[];
  /** Running probes the device counted and deliberately kept. */
  keptRunning: number;
  atMs: number | null;
};

/**
 * `POST /api/local/operator/tasks/clear-tests {}`: clear ended release/acceptance probe tasks
 * (and only those; the device keeps running probes and all real records). A 200 must carry
 * `ok: true` and the `task_ids` it removed, otherwise the page treats it as malformed and shows
 * an error instead of guessing what disappeared.
 */
export async function clearTestTasks(fetchFn: FetchLike = defaultFetch): Promise<AiResult<AiClearTestTasksResult>> {
  const answer = await aiRequest("POST", "/api/local/operator/tasks/clear-tests", {}, fetchFn, AI_ACTION_TIMEOUT_MS);
  if (answer.kind !== "ok") return answer;
  const value = answer.value;
  if (!isRecord(value) || value.ok !== true || !Array.isArray(value.task_ids)) {
    return { kind: "failed", code: "http_error", status: answer.status, reason: "malformed clear-tests response", retryAfterMs: null, serverCode: null };
  }
  const taskIds: string[] = [];
  const seen = new Set<string>();
  for (const raw of value.task_ids) {
    const id = aiTaskIdOf(raw);
    if (id === "" || seen.has(id)) continue;
    seen.add(id);
    taskIds.push(id);
  }
  const cleared =
    typeof value.cleared === "number" && Number.isFinite(value.cleared) && value.cleared >= 0
      ? Math.floor(value.cleared)
      : taskIds.length;
  const keptRunning =
    typeof value.kept_running === "number" && Number.isFinite(value.kept_running) && value.kept_running >= 0
      ? Math.floor(value.kept_running)
      : 0;
  const atMs = typeof value.at_ms === "number" && Number.isFinite(value.at_ms) ? value.at_ms : null;
  return { kind: "ok", value: { cleared, taskIds, keptRunning, atMs } };
}

/** Parse a list of approvals from an arbitrary read (used by tests/consumers). */
export function approvalsOf(value: unknown): AiApproval[] {
  return parseAiApprovalList(value);
}
