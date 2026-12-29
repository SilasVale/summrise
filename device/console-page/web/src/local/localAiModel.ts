/**
 * The AI-operations page model: pure parsing, reduction and view decisions (design/page.md §3–§4).
 *
 * Everything here is deterministic and DOM-free so the same answers can be asserted in jsdom and,
 * in the wasm follow-up, mirrored in `device/console-logic` (`ai_ops.rs`): task/call/approval/pause/
 * handover reduction from `/events` journal frames, tolerant reads of `/api/local/tasks`,
 * `/api/local/approvals` and `/api/local/operator`, the action-card view (plan steps, no-plan
 * summaries, titles, progress, next step), follow/lock target selection and approval
 * actionability. The page renders untrusted task/step/arg text as text nodes only, clamped here.
 *
 * Wire notes (design/DECISIONS.md D5, backend.md):
 *  - `/events` relays journal rows as `device` frames: `{v, plane, seq, ts, type, subject, payload}`.
 *    The page consumes `task.started|updated|ended|expired|session`, `call.started|finished|denied`,
 *    `approval.requested|decided`, `operator.paused|resumed`, `handover`, `task.handed_over`,
 *    `task.handback`, `task.ended_by_operator`. Unknown kinds are ignored, never guessed at.
 *  - `/api/local/tasks` (list) and `/api/local/tasks/:id` (doc + calls) are the page's task reads;
 *    the parsers accept the pinned shapes and degrade to empty/partial rather than throwing, so a
 *    missing field never invents a fact (e.g. no plan → never a `3 / 5` progress number).
 *  - Existing English shell copy is untouched; new AI chrome labels come from `localAiCopy.ts`.
 */
import { AI_COPY, aiTaskSummaryLine } from "./localAiCopy";

// ── Closed sets ───────────────────────────────────────────────────────────────────────────────

export type AiTaskState = "running" | "handed_over" | "completed" | "aborted" | "expired";
export type AiTaskOrigin = "api" | "auto" | "legacy_txn";
export type AiWindowKind = "browser" | "terminal" | "files" | "runs" | "screen";
export type AiCallState =
  | "pending"
  | "running"
  | "waiting"
  | "done"
  | "failed"
  | "denied"
  | "cancelled"
  | "expired"
  | "refused";
export type AiStepState = "pending" | "active" | "done" | "failed" | "waiting";
export type AiApprovalState = "pending" | "allowed_once" | "denied" | "expired" | "cancelled" | "unavailable";
export type AiBrowserPolicy = "allow" | "ask" | "inherit";

/** Failure codes the page maps to one named sentence (operator.md §2–§4, page.md §4.1). */
export type AiErrorCode =
  | "timeout"
  | "network"
  | "approval_unknown"
  | "approval_not_pending"
  | "approval_expired"
  | "approval_cancelled"
  | "rate_limited"
  | "invalid_policy"
  | "policy_conflict"
  | "audit_unavailable"
  | "task_unknown"
  | "task_ended"
  | "task_handed_over"
  | "task_not_handed_over"
  | "task_not_paused"
  | "handover_busy"
  | "no_handover_sessions"
  | "calls_in_flight"
  | "session_not_held_by_operator"
  | "call_unknown"
  | "invalid_request"
  | "not_available"
  | "http_error";

export const AI_TASK_STATES: readonly AiTaskState[] = ["running", "handed_over", "completed", "aborted", "expired"];
export const AI_CALL_STATES: readonly AiCallState[] = ["pending", "running", "waiting", "done", "failed", "denied", "cancelled", "expired", "refused"];
export const AI_WINDOWS: readonly AiWindowKind[] = ["browser", "terminal", "files", "runs", "screen"];
export const AI_APPROVAL_STATES: readonly AiApprovalState[] = ["pending", "allowed_once", "denied", "expired", "cancelled", "unavailable"];
/** Refusals that close a call without being an approval denial (page.md §3.2). */
export const AI_REFUSAL_REASONS: readonly string[] = ["operator_paused", "task_paused", "task_ended", "session_not_owned"];
/**
 * Closed failure reasons the device can carry on a `call.denied` event. The live event name is
 * shared with approval/policy denials, but these are calls that produced a failed outcome (for
 * example `runs.exec` exiting nonzero): the task snapshot records them as `failed`, so the page
 * must show `Failed` for the live event too.
 */
export const AI_FAILURE_REASONS: readonly string[] = ["executed_failure", "arguments", "internal", "timeout"];

export const AI_TITLE_MAX = 200;
/** Fallback per-task session cap when an older snapshot or event carries no `session_limit`. */
export const AI_TASK_SESSION_LIMIT = 128;
/** A task's session quota enters "near" from this share of its limit upward; at the limit it is "full". */
export const AI_TASK_SESSION_NEAR_RATIO = 0.8;
export const AI_STEP_MAX = 80;
export const AI_ARGS_MAX = 200;
export const AI_RECENT_LIMIT = 5;
export const AI_PLAN_MAX = 12;
export const AI_APPROVAL_TTL_MAX_MS = 60_000;
/** Reconnect backoff for observation streams: 1, 2, 4, 8, 15 s plus bounded jitter. */
export const AI_RECONNECT_BASE_MS: readonly number[] = [1_000, 2_000, 4_000, 8_000, 15_000];

// ── Small tolerant readers ────────────────────────────────────────────────────────────────────

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function text(value: unknown): string {
  return typeof value === "string" ? value : "";
}

function num(value: unknown): number | null {
  if (typeof value === "number" && Number.isFinite(value)) return value;
  if (typeof value === "string" && value.trim() !== "") {
    const parsed = Number(value);
    if (Number.isFinite(parsed)) return parsed;
  }
  return null;
}

function bool(value: unknown): boolean | null {
  return typeof value === "boolean" ? value : null;
}

/** One-line untrusted display text: control characters stripped, whitespace folded, clamped. */
export function aiClampText(value: unknown, max: number): string {
  const raw = typeof value === "string" ? value : "";
  const clean = raw.replace(/[\u0000-\u001f\u007f]+/g, " ").replace(/\s+/g, " ").trim();
  return clean.length > max ? clean.slice(0, max) : clean;
}

function taskStateOf(value: unknown): AiTaskState {
  return typeof value === "string" && (AI_TASK_STATES as readonly string[]).includes(value) ? (value as AiTaskState) : "running";
}

function originOf(value: unknown, auto: unknown): AiTaskOrigin {
  if (value === "auto" || value === "adhoc" || value === "ad_hoc") return "auto";
  if (value === "legacy_txn" || value === "legacy") return "legacy_txn";
  if (isRecord(value)) {
    if ("legacy_txn" in value || "LegacyTxn" in value) return "legacy_txn";
    if ("auto" in value || "Auto" in value) return "auto";
  }
  if (auto === true) return "auto";
  return "api";
}

function windowOf(value: unknown): AiWindowKind | null {
  if (typeof value === "string" && (AI_WINDOWS as readonly string[]).includes(value)) return value as AiWindowKind;
  return null;
}

function clientOf(value: unknown): { name: string; version: string } | null {
  if (!isRecord(value)) return null;
  const name = aiClampText(value.name, 80);
  if (name === "") return null;
  return { name, version: aiClampText(value.version, 40) };
}

function sessionLimitOf(value: unknown): number | null {
  const limit = num(value);
  return limit !== null && Number.isFinite(limit) && limit > 0 ? Math.floor(limit) : null;
}

function parsePlan(value: unknown): string[] | null {
  if (!Array.isArray(value)) return null;
  const steps: string[] = [];
  for (const item of value) {
    const title = isRecord(item) ? aiClampText(item.title, AI_STEP_MAX) : aiClampText(item, AI_STEP_MAX);
    if (title === "") continue;
    steps.push(title);
    if (steps.length >= AI_PLAN_MAX) break;
  }
  return steps.length > 0 ? steps : null;
}

// ── C2 summary extras (failures / last_tool / active_call), parsed defensively ──────────────

/** A non-negative failure count, or undefined when the field is absent or not a count. */
function parseFailures(value: unknown): number | undefined {
  const parsed = num(value);
  return parsed !== null && parsed >= 0 ? Math.floor(parsed) : undefined;
}

/** `last_tool`: undefined when absent (unknown), null when explicitly absent/empty. */
function parseLastTool(value: unknown): string | null | undefined {
  if (value === undefined) return undefined;
  if (value === null) return null;
  const tool = aiClampText(value, 80);
  return tool === "" ? null : tool;
}

/** `active_call`: undefined when absent (unknown), null when no in-flight call is known. */
function parseActiveCall(value: unknown): AiTaskActiveCall | null | undefined {
  if (value === undefined) return undefined;
  if (!isRecord(value)) return null;
  const tool = aiClampText(value.tool, 80);
  if (tool === "") return null;
  return {
    tool,
    title: value.title !== undefined && value.title !== null ? aiClampText(value.title, AI_TITLE_MAX) || null : null,
    startedAtMs: num(value.started_at_ms) ?? num(value.startedAtMs)
  };
}

function activeCallFields(value: unknown): Pick<AiTask, "failures" | "lastTool" | "activeCall"> {
  if (!isRecord(value)) return {};
  const failures = parseFailures(value.failures);
  const lastTool = parseLastTool(value.last_tool !== undefined ? value.last_tool : value.lastTool);
  const activeCall = parseActiveCall(value.active_call !== undefined ? value.active_call : value.activeCall);
  return {
    ...(failures !== undefined ? { failures } : {}),
    ...(lastTool !== undefined ? { lastTool } : {}),
    ...(activeCall !== undefined ? { activeCall } : {})
  };
}

/** The bounded active-call seed derived from the known call cards: newest in-flight call or none. */
function activeCallSummaryOf(task: AiTask): AiTaskActiveCall | null {
  const active = aiOrderedCalls(task).filter((call) => {
    const state = aiCallState(call);
    return state === "running" || state === "waiting";
  });
  const call = active[active.length - 1];
  if (call === undefined || call.tool === "") return null;
  return { tool: call.tool, title: call.title, startedAtMs: call.startedAtMs };
}

/** The newest known call card's tool: undefined when there are no call cards at all. */
function lastToolOf(task: AiTask): string | null | undefined {
  const calls = aiOrderedCalls(task);
  const newest = calls[calls.length - 1];
  if (newest === undefined) return undefined;
  return newest.tool === "" ? null : newest.tool;
}

export function aiTaskIdOf(value: unknown): string {
  return aiClampText(value, 128);
}

// ── Types ─────────────────────────────────────────────────────────────────────────────────────

export type AiTaskSession = {
  sessionId: string;
  kind: string;
  tool: string;
  state: string;
  startedAtMs: number | null;
  /** The object's own id (a browser target or run id) when the task projection carries it. */
  target?: string | null;
  /** The call that opened or closed this session, when a `task.session` event named it. */
  call?: string | null;
};

export type AiCall = {
  trace: string;
  taskId: string;
  tool: string;
  planStep: number | null;
  stepTitle: string | null;
  title: string | null;
  argsSummary: string;
  /** Raw wire state (`running`, `completed`, `waiting_approval`, `ok`, …); mapped by callState(). */
  rawState: string;
  reason: string | null;
  errorKind: string | null;
  outcome: string | null;
  startedAtMs: number | null;
  endedAtMs: number | null;
  ms: number | null;
  sessionId: string | null;
  /** The run a finished `runs.exec` call created, from `call.finished`'s `run_id`. */
  runId: string | null;
  window: AiWindowKind | null;
  approvalId: string | null;
  client: { name: string; version: string } | null;
};

/** C2 summary extras: the in-flight call's bounded seed (no args, no trace). */
export type AiTaskActiveCall = {
  tool: string;
  title: string | null;
  startedAtMs: number | null;
};

export type AiTask = {
  id: string;
  title: string;
  state: AiTaskState;
  origin: AiTaskOrigin;
  paused: boolean;
  plan: string[] | null;
  startedAtMs: number | null;
  updatedAtMs: number | null;
  endedAtMs: number | null;
  handedOverAtMs: number | null;
  reason: string | null;
  /** Additive D10 fields: a transient transport disconnection is not a state change. */
  aiDetached: boolean;
  detachedAtMs: number | null;
  lastActivityMs: number | null;
  idleExpiresAtMs: number | null;
  calls: AiCall[];
  sessions: AiTaskSession[];
  /** The task's per-task session cap, from `session_limit` (fallback 128 for older snapshots). */
  sessionLimit: number;
  client: { name: string; version: string } | null;
  /**
   * C2 local-summary extras (optional; absent when the device does not send them):
   * the task's failure counter, the newest call card's tool, and the in-flight call seed.
   * Kept in sync with live call events so a stale summary cannot override a newer event.
   */
  failures?: number;
  lastTool?: string | null;
  activeCall?: AiTaskActiveCall | null;
};

export type AiTaskSessionQuotaState = "ok" | "near" | "full";
export type AiTaskSessionQuota = {
  used: number;
  limit: number;
  state: AiTaskSessionQuotaState;
};

/**
 * The task's session-quota read for the ops sidebar: live session count against the device's
 * per-task limit. `near` starts at 80% of the limit; `full` at the limit itself, where the next
 * bare session-creating AI call rotates an automatic task to a fresh one (an explicit task must
 * be ended and a new one begun).
 */
export function aiTaskSessionQuota(task: Pick<AiTask, "sessions" | "sessionLimit">): AiTaskSessionQuota {
  const limit = sessionLimitOf(task.sessionLimit) ?? AI_TASK_SESSION_LIMIT;
  const used = task.sessions.length;
  const state: AiTaskSessionQuotaState =
    used >= limit ? "full" : used >= Math.ceil(limit * AI_TASK_SESSION_NEAR_RATIO) ? "near" : "ok";
  return { used, limit, state };
}

export type AiApproval = {
  approvalId: string;
  taskId: string | null;
  call: string | null;
  tool: string;
  argsSummary: string;
  state: AiApprovalState;
  createdAtMs: number | null;
  expiresAtMs: number | null;
  sessionId: string | null;
  client: { name: string; version: string } | null;
  decidedAtMs: number | null;
  decision: string | null;
};

export type AiInflightCall = {
  trace: string;
  tool: string;
  sessionId: string | null;
  elapsedMs: number;
};

export type AiApprovalLimits = {
  maxPending: number;
  maxPendingPerHolder: number;
  maxPendingPerTask: number;
  ttlMaxMs: number;
};

export type AiApprovalsRead = {
  pending: AiApproval[];
  recent: AiApproval[];
  limits: AiApprovalLimits;
  revision: number | null;
};

export type AiApprovalPolicy = {
  v: number;
  revision: number;
  updatedAtMs: number | null;
  default: { askTools: string[]; browserActions: AiBrowserPolicy };
  clients: Record<string, { askTools: string[] | null; browserActions: AiBrowserPolicy | null; label: string | null }>;
  limits: AiApprovalLimits;
  /** `GET /api/local/approvals/policy` extras (optional on older answers). */
  pagePresent: boolean | null;
  pendingCount: number | null;
  /** Set when the policy file was corrupt/unreadable and the defaults were loaded. */
  fallback: string | null;
};

export type AiOperatorTask = {
  taskId: string;
  state: AiTaskState;
  heldBy: "ai" | "operator";
  paused: boolean;
};

export type AiOperatorSnapshot = {
  revision: number;
  operatorPaused: boolean;
  pausedTasks: Record<string, number>;
  pendingApprovals: number;
  observeConnections: number;
  tasks: AiOperatorTask[];
};

export type AiState = {
  tasks: Record<string, AiTask>;
  taskOrder: string[];
  approvals: Record<string, AiApproval>;
  approvalOrder: string[];
  operatorPaused: boolean;
  pausedTasks: Record<string, number>;
  revision: number;
};

export function emptyAiState(): AiState {
  return { tasks: {}, taskOrder: [], approvals: {}, approvalOrder: [], operatorPaused: false, pausedTasks: {}, revision: 0 };
}

// ── Parsers (tolerant; never throw on a partial document) ────────────────────────────────────

export function parseAiCall(value: unknown, taskId = "", traceFallback = ""): AiCall | null {
  if (!isRecord(value)) return null;
  const trace = aiClampText(value.trace ?? value.call ?? value.id, 128) || traceFallback;
  if (trace === "") return null;
  const tool = aiClampText(value.tool, 80);
  const planStepRaw = num(value.plan_step);
  const planStep = planStepRaw !== null && Number.isInteger(planStepRaw) && planStepRaw >= 0 ? planStepRaw : null;
  const startedAtMs = num(value.started_at_ms) ?? num(value.started_ms) ?? num(value.at_ms);
  const endedAtMs = num(value.ended_at_ms) ?? num(value.ended_ms);
  const ms = num(value.ms) ?? num(value.duration_ms) ?? (startedAtMs !== null && endedAtMs !== null ? Math.max(0, endedAtMs - startedAtMs) : null);
  return {
    trace,
    taskId: aiClampText(value.task_id, 128) || taskId,
    tool,
    planStep,
    stepTitle: value.step_title !== undefined ? aiClampText(value.step_title, AI_STEP_MAX) || null : null,
    title: value.title !== undefined ? aiClampText(value.title, AI_TITLE_MAX) || null : null,
    argsSummary: typeof value.args_summary === "string" ? aiClampText(value.args_summary, AI_ARGS_MAX) : isRecord(value.args_summary) ? aiClampText(JSON.stringify(value.args_summary), AI_ARGS_MAX) : "",
    rawState: aiClampText(value.state, 40),
    reason: value.reason !== undefined ? aiClampText(value.reason, 80) || null : null,
    errorKind: value.error_kind !== undefined ? aiClampText(value.error_kind, 80) || null : null,
    outcome: value.outcome !== undefined ? aiClampText(value.outcome, 120) || null : null,
    startedAtMs,
    endedAtMs,
    ms,
    sessionId: value.session_id !== undefined ? aiClampText(value.session_id, 128) || null : typeof value.session === "string" ? aiClampText(value.session, 128) || null : null,
    runId: value.run_id !== undefined ? aiClampText(value.run_id, 160) || null : value.runId !== undefined ? aiClampText(value.runId, 160) || null : null,
    window: windowOf(value.window) ?? aiWindowOfTool(tool),
    approvalId: value.approval_id !== undefined ? aiClampText(value.approval_id, 128) || null : null,
    client: clientOf(value.client)
  };
}

export function parseAiTask(value: unknown): AiTask | null {
  if (!isRecord(value)) return null;
  const id = aiTaskIdOf(value.task_id ?? value.id);
  if (id === "") return null;
  const calls: AiCall[] = [];
  if (Array.isArray(value.calls)) {
    value.calls.forEach((entry, index) => {
      const call = parseAiCall(entry, id, `${id}:${index}`);
      if (call !== null) calls.push(call);
    });
  }
  const sessions: AiTaskSession[] = [];
  if (Array.isArray(value.sessions)) {
    for (const entry of value.sessions) {
      if (!isRecord(entry)) continue;
      const sessionId = aiClampText(entry.session_id ?? entry.id, 128);
      if (sessionId === "") continue;
      sessions.push({
        sessionId,
        kind: aiClampText(entry.kind, 20),
        tool: aiClampText(entry.tool, 80),
        state: aiClampText(entry.state, 20),
        startedAtMs: num(entry.started_at_ms),
        target: aiClampText(entry.target, 160) || null,
        call: entry.call !== undefined ? aiClampText(entry.call, 128) || null : null
      });
    }
  }
  const client = clientOf(value.client) ?? (text(value.client_name) !== "" ? { name: aiClampText(value.client_name, 80), version: aiClampText(value.client_version, 40) } : null);
  return {
    id,
    title: aiClampText(value.title, AI_TITLE_MAX),
    state: taskStateOf(value.state),
    origin: originOf(value.origin, value.auto),
    paused: bool(value.paused) === true,
    plan: parsePlan(value.plan),
    startedAtMs: num(value.started_at_ms) ?? num(value.created_at_ms) ?? num(value.created_at),
    updatedAtMs: num(value.updated_at_ms),
    endedAtMs: num(value.ended_at_ms),
    handedOverAtMs: num(value.handed_over_at_ms),
    reason: value.reason !== undefined ? aiClampText(value.reason, 200) || null : null,
    aiDetached: bool(value.ai_detached) === true,
    detachedAtMs: num(value.detached_at_ms),
    lastActivityMs: num(value.last_activity_ms),
    idleExpiresAtMs: num(value.idle_expires_at_ms),
    calls,
    sessions,
    sessionLimit: sessionLimitOf(value.session_limit) ?? AI_TASK_SESSION_LIMIT,
    client,
    ...activeCallFields(value)
  };
}

export function parseAiApproval(value: unknown): AiApproval | null {
  if (!isRecord(value)) return null;
  const approvalId = aiClampText(value.approval_id, 128);
  if (approvalId === "") return null;
  const rawState = typeof value.state === "string" ? value.state : "pending";
  const state: AiApprovalState = (AI_APPROVAL_STATES as readonly string[]).includes(rawState) ? (rawState as AiApprovalState) : rawState === "allowed" ? "allowed_once" : "pending";
  return {
    approvalId,
    taskId: aiTaskIdOf(value.task_id) || null,
    call: aiClampText(value.call ?? value.trace, 128) || null,
    tool: aiClampText(value.tool, 80),
    argsSummary: typeof value.args_summary === "string" ? aiClampText(value.args_summary, AI_ARGS_MAX) : isRecord(value.args_summary) ? aiClampText(JSON.stringify(value.args_summary), AI_ARGS_MAX) : "",
    state,
    createdAtMs: num(value.created_at_ms),
    expiresAtMs: num(value.expires_at_ms),
    sessionId: value.session_id !== undefined ? aiClampText(value.session_id, 128) || null : null,
    client: clientOf(value.client),
    decidedAtMs: num(value.decided_at_ms),
    decision: value.decision !== undefined ? aiClampText(value.decision, 40) || null : null
  };
}

export function parseAiApprovalList(value: unknown): AiApproval[] {
  if (!Array.isArray(value)) return [];
  const out: AiApproval[] = [];
  for (const entry of value) {
    const approval = parseAiApproval(entry);
    if (approval !== null) out.push(approval);
  }
  return out;
}

function limitsOf(value: unknown): AiApprovalLimits {
  const record = isRecord(value) ? value : {};
  return {
    maxPending: num(record.max_pending) ?? 32,
    maxPendingPerHolder: num(record.max_pending_per_holder) ?? 4,
    maxPendingPerTask: num(record.max_pending_per_task) ?? 4,
    ttlMaxMs: num(record.ttl_max_ms) ?? AI_APPROVAL_TTL_MAX_MS
  };
}

export function parseAiApprovalsRead(value: unknown): AiApprovalsRead {
  const record = isRecord(value) ? value : {};
  return {
    pending: parseAiApprovalList(record.pending),
    recent: parseAiApprovalList(record.recent),
    limits: limitsOf(record.limits),
    revision: num(record.revision)
  };
}

function policyOf(value: unknown): { askTools: string[]; browserActions: AiBrowserPolicy } {
  const record = isRecord(value) ? value : {};
  const askTools = Array.isArray(record.ask_tools)
    ? [...new Set(record.ask_tools.filter((tool): tool is string => typeof tool === "string").map((tool) => aiClampText(tool, 80)).filter((tool) => tool !== ""))]
    : [];
  const raw = record.browser_actions;
  const browserActions: AiBrowserPolicy = raw === "allow" || raw === "ask" || raw === "inherit" ? raw : "inherit";
  return { askTools, browserActions };
}

export function parseAiApprovalPolicy(value: unknown): AiApprovalPolicy {
  const record = isRecord(value) ? value : {};
  const clients: AiApprovalPolicy["clients"] = {};
  const fallback = record.fallback === "defaults" || record.corrupt === true ? "defaults" : null;
  if (isRecord(record.clients)) {
    for (const [key, entry] of Object.entries(record.clients)) {
      if (!isRecord(entry)) continue;
      const browserActions = entry.browser_actions === "allow" || entry.browser_actions === "ask" || entry.browser_actions === "inherit" ? entry.browser_actions : null;
      const askTools = Array.isArray(entry.ask_tools) ? parsePolicyTools(entry.ask_tools) : null;
      clients[key] = { askTools, browserActions, label: text(entry.label) !== "" ? aiClampText(entry.label, 80) : null };
    }
  }
  return {
    v: num(record.v) ?? 1,
    revision: num(record.revision) ?? 0,
    updatedAtMs: num(record.updated_at_ms),
    default: policyOf(record.default),
    clients,
    limits: limitsOf(record.limits),
    pagePresent: typeof record.page_present === "boolean" ? record.page_present : null,
    pendingCount: num(record.pending),
    fallback
  };
}

function parsePolicyTools(value: unknown[]): string[] {
  return [...new Set(value.filter((tool): tool is string => typeof tool === "string").map((tool) => aiClampText(tool, 80)).filter((tool) => tool !== ""))];
}

export function parseAiOperatorSnapshot(value: unknown): AiOperatorSnapshot {
  const record = isRecord(value) ? value : {};
  const pausedTasks: Record<string, number> = {};
  if (Array.isArray(record.paused_tasks)) {
    for (const entry of record.paused_tasks) {
      if (!isRecord(entry)) continue;
      const id = aiTaskIdOf(entry.task_id);
      if (id !== "") pausedTasks[id] = num(entry.paused_at_ms) ?? 0;
    }
  } else if (isRecord(record.paused_tasks)) {
    for (const [id, at] of Object.entries(record.paused_tasks)) pausedTasks[aiTaskIdOf(id)] = num(at) ?? 0;
  }
  const tasks: AiOperatorTask[] = [];
  if (Array.isArray(record.tasks)) {
    for (const entry of record.tasks) {
      if (!isRecord(entry)) continue;
      const taskId = aiTaskIdOf(entry.task_id);
      if (taskId === "") continue;
      tasks.push({
        taskId,
        state: taskStateOf(entry.state),
        heldBy: entry.held_by === "operator" ? "operator" : "ai",
        paused: bool(entry.paused) === true
      });
    }
  }
  return {
    revision: num(record.revision) ?? 0,
    operatorPaused: bool(record.operator_paused) === true,
    pausedTasks,
    pendingApprovals: num(record.pending_approvals) ?? 0,
    observeConnections: num(record.observe_connections) ?? 0,
    tasks
  };
}

/** `GET /api/local/tasks` list: array, `{tasks:[…]}` or `{items:[…]}`. */
export function parseAiTaskList(value: unknown): AiTask[] {
  const list = Array.isArray(value) ? value : isRecord(value) && Array.isArray(value.tasks) ? value.tasks : isRecord(value) && Array.isArray(value.items) ? value.items : [];
  const tasks: AiTask[] = [];
  for (const entry of list) {
    const task = parseAiTask(entry);
    if (task !== null) tasks.push(task);
  }
  return tasks.sort(compareTasksNewestFirst);
}

/** `GET /api/local/tasks/:task_id`: `{task, calls}` or a flat task document with `calls`. */
export function parseAiTaskDoc(value: unknown): { task: AiTask; calls: AiCall[] } | null {
  if (!isRecord(value)) return null;
  const inner = isRecord(value.task) ? value.task : value;
  const task = parseAiTask(inner);
  if (task === null) return null;
  const merged = new Set(task.calls.map((call) => call.trace));
  if (Array.isArray(value.calls)) {
    value.calls.forEach((entry, index) => {
      const call = parseAiCall(entry, task.id, `${task.id}:${index}`);
      if (call === null || merged.has(call.trace)) return;
      merged.add(call.trace);
      task.calls.push(call);
    });
  }
  return { task, calls: task.calls };
}

function compareTasksNewestFirst(a: AiTask, b: AiTask): number {
  const at = a.updatedAtMs ?? a.endedAtMs ?? a.startedAtMs ?? 0;
  const bt = b.updatedAtMs ?? b.endedAtMs ?? b.startedAtMs ?? 0;
  if (at !== bt) return bt - at;
  return a.id < b.id ? -1 : a.id > b.id ? 1 : 0;
}

// ── Action-card title grammar ────────────────────────────────────────────────────────────────

/** Parse a scrubbed `args_summary` (string or object) into fields, without ever echoing raw text
 * beyond the first safe token. `browser.type` text is never read. */
function argsFields(summary: unknown): { fields: Record<string, unknown>; plain: string } {
  if (isRecord(summary)) return { fields: summary, plain: "" };
  if (typeof summary !== "string") return { fields: {}, plain: "" };
  const trimmed = summary.trim();
  if (trimmed === "") return { fields: {}, plain: "" };
  if (trimmed.startsWith("{")) {
    try {
      const parsed = JSON.parse(trimmed) as unknown;
      if (isRecord(parsed)) return { fields: parsed, plain: "" };
    } catch {
      /* fall through to the pair grammar */
    }
  }
  const fields: Record<string, unknown> = {};
  const pair = /([A-Za-z_][\w.-]*)\s*[=:]\s*("[^"]*"|'[^']*'|[^,;·]+)/g;
  let match: RegExpExecArray | null;
  let paired = false;
  while ((match = pair.exec(trimmed)) !== null) {
    const raw = (match[2] ?? "").trim().replace(/^["']|["']$/g, "");
    fields[match[1]!] = raw;
    paired = true;
  }
  return { fields, plain: paired ? "" : trimmed };
}

function fieldText(fields: Record<string, unknown>, keys: readonly string[]): string {
  for (const key of keys) {
    const value = fields[key];
    if (typeof value === "string" && value.trim() !== "") return value.trim();
    if (typeof value === "number" && Number.isFinite(value)) return String(value);
    if (Array.isArray(value)) {
      const joined = value.filter((entry): entry is string => typeof entry === "string").join(" ").trim();
      if (joined !== "") return joined;
    }
  }
  return "";
}

/** A URL/address reduced to host + path: no scheme, credentials, query or fragment. */
function safeAddress(raw: string): string {
  let value = raw.trim();
  value = value.replace(/^[a-z][a-z0-9+.-]*:\/\//i, "");
  value = value.replace(/^[^/@\s]+@/, "");
  value = value.replace(/[?#].*$/, "");
  return aiClampText(value, 80);
}

function firstLine(raw: string, max: number): string {
  return aiClampText(raw.split(/\r?\n/)[0] ?? "", max);
}

function firstToken(raw: string, max: number): string {
  const token = raw.trim().split(/\s+/)[0] ?? "";
  return aiClampText(token.replace(/[\u0000-\u001f\u007f]/g, ""), max);
}

/**
 * The pure action-card title (design/page.md §3.2): verb + scrubbed args token only.
 *
 * Never AI display copy, never result text, never `browser.type`'s `text`; the unknown-tool
 * fallback is the tool name plus its first safe argument. Clamped to 200 chars.
 */
export function aiCallTitle(tool: string, argsSummary?: unknown): string {
  const name = aiClampText(tool, 80);
  const { fields, plain } = argsFields(argsSummary);
  const first = (): string => {
    for (const key of ["selector", "url", "path", "file", "command", "cmd", "expression", "script", "name", "target", "id"]) {
      const value = fieldText(fields, [key]);
      if (value !== "") return value;
    }
    return plain;
  };
  let title: string;
  switch (name) {
    case "browser.open":
    case "browser.navigate": {
      const detail = safeAddress(fieldText(fields, ["url", "target", "href"]) || plain);
      title = detail === "" ? AI_COPY.titleVerbs.open : `${AI_COPY.titleVerbs.open} ${detail}`;
      break;
    }
    case "browser.click": {
      const detail = aiClampText(fieldText(fields, ["selector"]) || plain, 60);
      title = detail === "" ? AI_COPY.titleVerbs.click : `${AI_COPY.titleVerbs.click} ${detail}`;
      break;
    }
    case "browser.type": {
      const detail = aiClampText(fieldText(fields, ["selector"]) || plain, 60);
      title = detail === "" ? AI_COPY.titleVerbs.type : `${AI_COPY.titleVerbs.type} ${detail}`;
      break;
    }
    case "browser.eval": {
      const detail = firstToken(fieldText(fields, ["expression", "script", "code"]) || plain, 40);
      title = detail === "" ? AI_COPY.titleVerbs.evaluate : `${AI_COPY.titleVerbs.evaluate} ${detail}`;
      break;
    }
    case "browser.screenshot": {
      const detail = firstToken(fieldText(fields, ["name", "target", "selector"]) || plain, 40);
      title = detail === "" ? AI_COPY.titleVerbs.screenshot : `${AI_COPY.titleVerbs.screenshot} ${detail}`;
      break;
    }
    case "terminal.write": {
      const detail = firstLine(fieldText(fields, ["text", "data", "input", "command", "line"]) || plain, 60);
      title = detail === "" ? AI_COPY.titleVerbs.terminalInput : `${AI_COPY.titleVerbs.terminalInput} ${detail}`;
      break;
    }
    case "terminal.create":
      title = AI_COPY.titleVerbs.openTerminal;
      break;
    case "terminal.read":
      title = AI_COPY.titleVerbs.readTerminal;
      break;
    case "terminal.close":
      title = AI_COPY.titleVerbs.closeTerminal;
      break;
    case "runs.exec": {
      const detail = firstLine(fieldText(fields, ["command", "cmd", "argv"]) || plain, 60);
      title = detail === "" ? AI_COPY.titleVerbs.run : `${AI_COPY.titleVerbs.run} ${detail}`;
      break;
    }
    case "files.write":
    case "files.read":
    case "files.mkdir":
    case "files.list": {
      const verb =
        name === "files.write"
          ? AI_COPY.titleVerbs.writeFile
          : name === "files.read"
            ? AI_COPY.titleVerbs.readFile
            : name === "files.mkdir"
              ? AI_COPY.titleVerbs.makeDir
              : AI_COPY.titleVerbs.listFiles;
      const detail = aiClampText(fieldText(fields, ["path", "file", "root", "dir"]) || plain, 80);
      title = detail === "" ? verb : `${verb} ${detail}`;
      break;
    }
    case "host.restart":
      title = AI_COPY.titleVerbs.restartHost;
      break;
    case "screen.capture":
      title = AI_COPY.titleVerbs.captureScreen;
      break;
    case "task.begin":
      title = AI_COPY.titleVerbs.beginTask;
      break;
    case "task.update":
      title = AI_COPY.titleVerbs.updateTask;
      break;
    case "task.end":
      title = AI_COPY.titleVerbs.endTask;
      break;
    case "task.status":
      title = AI_COPY.titleVerbs.statusTask;
      break;
    default: {
      const detail = firstToken(first(), 60);
      title = name === "" ? detail : detail === "" ? name : `${name} ${detail}`;
    }
  }
  return aiClampText(title, AI_TITLE_MAX);
}

// ── Window / destination mapping and follow target ───────────────────────────────────────────

/**
 * The observable task window a tool acts in: Browser and Terminal sessions and a task-scoped Run
 * execution. Files, Screen and Runs history reads are local tools and never create a task window.
 */
export function aiWindowOfTool(tool: string): AiWindowKind | null {
  const name = aiClampText(tool, 80);
  if (name.startsWith("browser.")) return "browser";
  if (name.startsWith("terminal.")) return "terminal";
  if (name === "runs.exec" || name.startsWith("runs.exec.")) return "runs";
  return null;
}

/** The local tool a call opens outside the task stage, if any. */
export function aiLocalToolOf(tool: string): "files" | "runs" | "screen" | null {
  const name = aiClampText(tool, 80);
  if (name.startsWith("files.")) return "files";
  if (name.startsWith("runs.")) return "runs";
  if (name.startsWith("screen.")) return "screen";
  return null;
}

/**
 * Destination tab for a window kind (page.md §1.2). Browser maps to Screen; Files/Runs are local
 * destinations, not task windows; a task Run is the task-scoped `runs` window.
 */
export function aiWindowTab(window: AiWindowKind): "screen" | "terminal" | "files" | "runs" {
  return window === "browser" || window === "screen" ? "screen" : window;
}

/** `screenView` when the window maps to the Screen destination. */
export function aiWindowScreenView(window: AiWindowKind): "browser" | "desktop" | null {
  if (window === "browser") return "browser";
  if (window === "screen") return "desktop";
  return null;
}

/** The window whose tab is the page's current tab (no task mode): display only. */
export function aiWindowForTab(tab: string, screenView: "desktop" | "browser" = "desktop"): AiWindowKind {
  if (tab === "screen") return screenView === "browser" ? "browser" : "screen";
  if (tab === "terminal" || tab === "files" || tab === "runs") return tab;
  return "browser";
}

/** Task windows only; local Files, Runs history and Screen are never part of the task stage. */
const TASK_WINDOW_ORDER: readonly AiWindowKind[] = ["browser", "terminal", "runs"];

/**
 * The observable windows a task has actually referenced: its Browser/Terminal calls and sessions,
 * and its own Run executions. Files, Screen and machine-level Runs history never appear here, and
 * a runs.exec call is an execution the task asked for even before its run id is attributed.
 */
export function aiTaskWindows(task: AiTask | null): AiWindowKind[] {
  if (task === null) return [];
  const found = new Set<AiWindowKind>();
  for (const call of aiOrderedCalls(task)) {
    const window = aiCallWindowOf(call);
    if (window !== null) found.add(window);
  }
  for (const session of task.sessions) {
    if (session.kind === "browser") found.add("browser");
    else if (session.kind === "terminal") found.add("terminal");
    else if (session.kind === "run" || session.kind === "runs") found.add("runs");
  }
  return TASK_WINDOW_ORDER.filter((window) => found.has(window));
}

/** Order a task's calls deterministically: started order, then arrival order. */
export function aiOrderedCalls(task: AiTask): AiCall[] {
  return task.calls
    .map((call, index) => ({ call, index }))
    .sort((left, right) => {
      const a = left.call.startedAtMs;
      const b = right.call.startedAtMs;
      if (a !== null && b !== null && a !== b) return a - b;
      return left.index - right.index;
    })
    .map((entry) => entry.call);
}

/**
 * Auto-follow/lock target (page.md §1.2, §3.2): a locked window wins; otherwise the newest
 * running or waiting call that names a window; otherwise the task's latest call's window.
 */
export function aiFollowTarget(task: AiTask | null, calls: readonly AiCall[] = task?.calls ?? [], lockedWindow: AiWindowKind | null = null): { window: AiWindowKind; trace: string | null; locked: boolean } | null {
  if (lockedWindow !== null) return { window: lockedWindow, trace: null, locked: true };
  if (task === null) return null;
  const ordered = [...calls].map((call, index) => ({ call, index }));
  const newestFirst = ordered.sort((left, right) => {
    const a = left.call.startedAtMs ?? -Infinity;
    const b = right.call.startedAtMs ?? -Infinity;
    if (a !== b) return b - a;
    return right.index - left.index;
  });
  const active = newestFirst.find((entry) => {
    const state = aiCallState(entry.call);
    return (state === "running" || state === "waiting") && aiCallWindowOf(entry.call) !== null;
  });
  if (active) return { window: aiCallWindowOf(active.call)!, trace: active.call.trace, locked: false };
  for (const entry of newestFirst) {
    const window = aiCallWindowOf(entry.call);
    if (window !== null) return { window, trace: entry.call.trace, locked: false };
  }
  return null;
}

export function aiCallWindowOf(call: AiCall): AiWindowKind | null {
  // The tool decides: a server-stamped `files`/`screen`/`runs` window on a read tool is a
  // destination, not a task window, and runs.exec is the only run call that opens a task Run.
  return aiWindowOfTool(call.tool);
}

/** The first window a task references (used when nothing is focused yet). */
export function aiDefaultWindow(task: AiTask | null): AiWindowKind {
  if (task === null) return "browser";
  const calls = aiOrderedCalls(task);
  for (const call of calls) {
    const window = aiCallWindowOf(call);
    if (window !== null && TASK_WINDOW_ORDER.includes(window)) return window;
  }
  return "browser";
}

// ── Call state and task view ─────────────────────────────────────────────────────────────────

/** The closed card state for one call, from the raw wire state, refusal reason and bound approvals. */
export function aiCallState(call: AiCall, pendingApprovalCalls: ReadonlySet<string> = new Set()): AiCallState {
  const raw = call.rawState.toLowerCase();
  const reason = call.reason ?? "";
  if (raw === "waiting_approval" || raw === "approval_requested" || raw === "waiting") return "waiting";
  if (raw === "approval_required") {
    if (reason === "approval_denied") return "denied";
    return pendingApprovalCalls.has(call.trace) ? "waiting" : "denied";
  }
  if (raw === "running" || raw === "started" || raw === "in_progress") return "running";
  if (raw === "completed" || raw === "complete" || raw === "ok" || raw === "succeeded" || raw === "success" || raw === "done") return "done";
  if (raw === "failed" || raw === "failure" || raw === "error") return reason === "approval_denied" ? "denied" : "failed";
  if (raw === "denied" || raw === "refused" || raw === "rejected") {
    if (AI_FAILURE_REASONS.includes(reason)) return "failed";
    return AI_REFUSAL_REASONS.includes(reason) ? "refused" : "denied";
  }
  if (raw === "cancelled" || raw === "canceled") return "cancelled";
  if (raw === "expired") return "expired";
  if (raw === "") {
    // A read with no call state yet: a bound approval makes it waiting, a refusal reason decides
    // the refusal class, and a recorded duration/outcome means it finished.
    if (pendingApprovalCalls.has(call.trace)) return "waiting";
    if (AI_FAILURE_REASONS.includes(reason)) return "failed";
    if (AI_REFUSAL_REASONS.includes(reason)) return "refused";
    if (reason === "approval_denied") return "denied";
    if (call.errorKind !== null || call.outcome !== null) return "failed";
    if (call.endedAtMs !== null) return "done";
    if (call.startedAtMs !== null) return "running";
    return "pending";
  }
  if (AI_FAILURE_REASONS.includes(reason)) return "failed";
  return AI_REFUSAL_REASONS.includes(reason) ? "refused" : "pending";
}

function pendingApprovalCallsOf(approvals: readonly AiApproval[]): Set<string> {
  const set = new Set<string>();
  for (const approval of approvals) {
    if (approval.state === "pending" && approval.call !== null) set.add(approval.call);
  }
  return set;
}

export type AiCallView = {
  call: AiCall;
  trace: string;
  state: AiCallState;
  /** Pure title: a server title that is already Chinese, else `aiCallTitle(tool, args_summary)`. */
  title: string;
  tool: string;
  meta: string;
  window: AiWindowKind | null;
  refusal: string | null;
  durationMs: number | null;
  elapsedMs: number | null;
  approvalId: string | null;
};

export type AiStepView = {
  index: number;
  title: string;
  state: AiStepState;
  calls: AiCallView[];
};

export type AiTaskView = {
  task: AiTask;
  hasPlan: boolean;
  steps: AiStepView[];
  /** Flat call order (planned step calls then any unplanned calls). */
  cards: AiCallView[];
  /** Unplanned calls (present when a plan exists but a call carries no in-range step). */
  unplanned: AiCallView[];
  progress: { done: number; total: number } | null;
  currentStep: number | null;
  nextStep: string | null;
  pendingApprovals: number;
  waitingCalls: number;
  executedCalls: number;
  summary: string;
  state: AiTaskState;
  paused: boolean;
};

/** The call the stage caption and follow treat as current: running, else waiting, else the last. */
export function aiCurrentCallView(view: AiTaskView | null): AiCallView | null {
  if (view === null) return null;
  return (
    view.cards.find((call) => call.state === "running") ??
    view.cards.find((call) => call.state === "waiting") ??
    view.cards[view.cards.length - 1] ??
    null
  );
}

export type AiTaskViewOptions = {
  nowMs?: number;
  approvals?: readonly AiApproval[];
};

function callViewOf(call: AiCall, state: AiCallState, nowMs: number): AiCallView {
  const title = callViewTitle(call);
  const durationMs = call.ms ?? (state === "done" || state === "failed" || state === "denied" || state === "refused" || state === "cancelled" || state === "expired" ? call.ms : null);
  const elapsedMs = state === "running" && call.startedAtMs !== null ? Math.max(0, nowMs - call.startedAtMs) : null;
  const refusal = state === "refused" && call.reason !== null ? AI_COPY.refusal[call.reason] ?? call.reason : null;
  return {
    call,
    trace: call.trace,
    state,
    title: aiClampText(title, AI_TITLE_MAX),
    tool: call.tool,
    meta: call.argsSummary,
    window: aiCallWindowOf(call),
    refusal,
    durationMs,
    elapsedMs,
    approvalId: call.approvalId
  };
}

/** Server action titles are English from the real runtime (`Start task`, `Open local terminal`);
 * the Option D workbench keeps its Chinese chrome, so only an already-Chinese server title wins. */
const CJK_TITLE = /[\u3400-\u9fff]/;
function callViewTitle(call: AiCall): string {
  const server = call.title ?? "";
  if (server !== "" && CJK_TITLE.test(server)) return server;
  const derived = aiCallTitle(call.tool, call.argsSummary);
  return derived !== "" ? derived : server;
}

function stepStateOf(calls: readonly AiCallView[]): AiStepState {
  if (calls.length === 0) return "pending";
  const waiting = calls.some((call) => call.state === "waiting");
  const running = calls.some((call) => call.state === "running");
  const failed = calls.some((call) => call.state === "failed" || call.state === "denied" || call.state === "refused" || call.state === "cancelled" || call.state === "expired");
  if (failed && !running && !waiting) return "failed";
  if (waiting) return "waiting";
  if (running) return "active";
  if (calls.every((call) => call.state === "done")) return "done";
  return "pending";
}

/**
 * The full AI-ops view for one task (page.md §3.2):
 *  - plan tasks: steps with closed state, `progress = done steps / plan length` (≤12), current and
 *    next pending step, and `N 步 · M 个等待确认`;
 *  - no-plan tasks: flat cards and `已执行 N 次调用 / M 个等待确认`; `progress` is null and no
 *    `3 / 5` fraction is ever produced.
 */
export function aiTaskView(task: AiTask, options: AiTaskViewOptions = {}): AiTaskView {
  const nowMs = options.nowMs ?? Date.now();
  const approvals = options.approvals ?? [];
  const pendingCalls = pendingApprovalCallsOf(approvals);
  const ordered = aiOrderedCalls(task);
  const views = ordered.map((call) => callViewOf(call, aiCallState(call, pendingCalls), nowMs));
  const plan = task.plan !== null && task.plan.length > 0 ? task.plan.slice(0, AI_PLAN_MAX) : null;
  const cards: AiCallView[] = [];
  const unplanned: AiCallView[] = [];
  const steps: AiStepView[] = [];
  if (plan !== null) {
    const buckets: AiCallView[][] = plan.map(() => []);
    for (const view of views) {
      const step = view.call.planStep;
      if (step !== null && step >= 0 && step < plan.length) buckets[step]!.push(view);
      else unplanned.push(view);
    }
    plan.forEach((title, index) => {
      const calls = buckets[index]!;
      steps.push({ index, title, state: stepStateOf(calls), calls });
      cards.push(...calls);
    });
    cards.push(...unplanned);
  } else {
    cards.push(...views);
  }
  const waitingCalls = views.filter((view) => view.state === "waiting").length;
  const pendingFromList = approvals.filter((approval) => approval.state === "pending" && (approval.taskId === null || approval.taskId === task.id)).length;
  const pendingApprovals = Math.max(waitingCalls, pendingFromList);
  const executedCalls = views.filter((view) => view.state !== "pending").length;
  let done = 0;
  for (const step of steps) if (step.state === "done") done += 1;
  const progress = plan !== null ? { done, total: plan.length } : null;
  let currentStep: number | null = null;
  if (steps.length > 0) {
    const runningOrWaiting = steps.find((step) => step.state === "active" || step.state === "waiting");
    const pendingStep = steps.find((step) => step.state === "pending");
    const lastDone = [...steps].reverse().find((step) => step.state === "done");
    currentStep = runningOrWaiting?.index ?? pendingStep?.index ?? lastDone?.index ?? null;
  }
  const nextPending = steps.find((step) => step.state === "pending") ?? null;
  const hasPlan = plan !== null;
  const summary = aiTaskSummaryLine({ hasPlan, totalSteps: plan?.length ?? 0, executedCalls, pendingApprovals });
  return {
    task,
    hasPlan,
    steps,
    cards,
    unplanned,
    progress,
    currentStep,
    nextStep: nextPending !== null ? nextPending.title : null,
    pendingApprovals,
    waitingCalls,
    executedCalls,
    summary,
    state: task.state,
    paused: task.paused
  };
}

// ── Approval actionability ───────────────────────────────────────────────────────────────────

export type AiApprovalView = {
  approval: AiApproval;
  /** Effective state for the card: pending past its expiry reads `expired` even before reconcile. */
  state: AiApprovalState;
  actionable: boolean;
  readOnly: boolean;
  remainingMs: number;
  remainingSeconds: number;
  /** Why the page will not decide here, when it will not. */
  blockedBy: "remote" | "expired" | "not_pending" | "offline" | "task_ended" | "handed_over" | "target_missing" | null;
};

export type AiApprovalOptions = {
  targetLocal: boolean;
  nowMs?: number;
  feedLive: boolean;
  taskState: AiTaskState | null;
};

/**
 * Exact actionability (page.md §3.3): only when the target is this local machine, the approval is
 * pending and unexpired, the feed is live (never decide against a stale snapshot) and the task
 * state allows it (not ended / handed over). Remote targets render read-only with no buttons.
 */
export function aiApprovalView(approval: AiApproval, options: AiApprovalOptions): AiApprovalView {
  const nowMs = options.nowMs ?? Date.now();
  const remainingMs = approval.expiresAtMs !== null ? Math.max(0, approval.expiresAtMs - nowMs) : 0;
  const expired = approval.state === "pending" && approval.expiresAtMs !== null && approval.expiresAtMs <= nowMs;
  const state: AiApprovalState = expired ? "expired" : approval.state;
  let blockedBy: AiApprovalView["blockedBy"] = null;
  if (!options.targetLocal) blockedBy = "remote";
  else if (state === "expired") blockedBy = "expired";
  else if (state !== "pending") blockedBy = "not_pending";
  else if (!options.feedLive) blockedBy = "offline";
  else if (options.taskState === "handed_over") blockedBy = "handed_over";
  else if (options.taskState === "completed" || options.taskState === "aborted" || options.taskState === "expired") blockedBy = "task_ended";
  const actionable = blockedBy === null;
  return {
    approval,
    state,
    actionable,
    readOnly: !options.targetLocal,
    remainingMs,
    remainingSeconds: Math.ceil(remainingMs / 1000),
    blockedBy
  };
}

// ── Event reduction (`/events` device frames) ────────────────────────────────────────────────

export type AiRawEvent = {
  type?: unknown;
  ts?: unknown;
  payload?: unknown;
  subject?: unknown;
  call?: unknown;
  trace?: { call?: unknown };
};

export type AiApplied =
  | { kind: "ignored" }
  | { kind: "ai"; state: AiState };

const TASK_EVENT_KINDS = new Set([
  "task.started",
  "task.updated",
  "task.ended",
  "task.expired",
  "task.session",
  "task.paused",
  "task.resumed",
  "task.detached",
  "task.attached",
  "call.started",
  "call.finished",
  "call.denied",
  "approval.requested",
  "approval.decided",
  "operator.paused",
  "operator.resumed",
  "operator.tasks_cleared",
  "handover",
  "task.handed_over",
  "task.handback",
  "task.ended_by_operator",
  "task.detached",
  "task.attached"
]);

/** True for the journal kinds this page reduces; everything else is ignored, never guessed at. */
export function aiEventKindOf(raw: AiRawEvent): string | null {
  const type = text(raw.type);
  return TASK_EVENT_KINDS.has(type) ? type : null;
}

function payloadOf(raw: AiRawEvent): Record<string, unknown> {
  return isRecord(raw.payload) ? raw.payload : {};
}

function subjectField(raw: AiRawEvent, key: string): unknown {
  if (isRecord(raw.subject)) return raw.subject[key];
  return undefined;
}

function eventField(payload: Record<string, unknown>, raw: AiRawEvent, key: string): unknown {
  if (payload[key] !== undefined) return payload[key];
  if (raw[key as keyof AiRawEvent] !== undefined) return raw[key as keyof AiRawEvent];
  return subjectField(raw, key);
}

function eventTrace(payload: Record<string, unknown>, raw: AiRawEvent): string {
  // The real device journals put the call trace in the envelope (`trace: {call}`), while some
  // relays also copy it into the payload; both shapes name the same call. `eventField` cannot
  // pick the envelope object because it is not a string, so unwrap it explicitly.
  const candidates: unknown[] = [payload.trace, payload.call, raw.trace, raw.call, subjectField(raw, "call"), subjectField(raw, "trace")];
  for (const candidate of candidates) {
    if (typeof candidate === "string" && candidate !== "") return aiClampText(candidate, 128);
    if (isRecord(candidate) && typeof candidate.call === "string" && candidate.call !== "") return aiClampText(candidate.call, 128);
  }
  return "";
}

function eventAtMs(raw: AiRawEvent, nowMs: number): number {
  const ts = text(raw.ts);
  if (ts !== "") {
    const parsed = Date.parse(ts);
    if (Number.isFinite(parsed)) return parsed;
  }
  const payload = payloadOf(raw);
  return num(payload.at_ms) ?? num(payload.ts_ms) ?? nowMs;
}

function recomputeOrder(tasks: Record<string, AiTask>): string[] {
  return Object.values(tasks)
    .sort(compareTasksNewestFirst)
    .map((task) => task.id);
}

function ensureTask(state: AiState, id: string, raw: AiRawEvent, nowMs: number): AiTask {
  const existing = state.tasks[id];
  if (existing !== undefined) return existing;
  const payload = payloadOf(raw);
  return {
    id,
    title: aiClampText(eventField(payload, raw, "task_title") ?? eventField(payload, raw, "title"), AI_TITLE_MAX),
    state: "running",
    origin: originOf(eventField(payload, raw, "origin"), eventField(payload, raw, "auto")),
    paused: false,
    plan: null,
    startedAtMs: num(eventField(payload, raw, "started_at_ms")) ?? eventAtMs(raw, nowMs),
    updatedAtMs: null,
    endedAtMs: null,
    handedOverAtMs: null,
    reason: null,
    aiDetached: false,
    detachedAtMs: null,
    lastActivityMs: null,
    idleExpiresAtMs: null,
    calls: [],
    sessions: [],
    sessionLimit: sessionLimitOf(eventField(payload, raw, "session_limit")) ?? AI_TASK_SESSION_LIMIT,
    client: clientOf(eventField(payload, raw, "client")) ?? (text(eventField(payload, raw, "client_name")) !== "" ? { name: aiClampText(eventField(payload, raw, "client_name"), 80), version: aiClampText(eventField(payload, raw, "client_version"), 40) } : null)
  };
}

function putTask(state: AiState, task: AiTask, _nowMs: number): AiState {
  const tasks = { ...state.tasks, [task.id]: task };
  return { ...state, tasks, taskOrder: recomputeOrder(tasks), revision: state.revision + 1 };
}

function upsertCall(task: AiTask, call: AiCall): AiTask {
  const index = task.calls.findIndex((entry) => entry.trace === call.trace);
  const calls = index >= 0 ? task.calls.map((entry, at) => (at === index ? { ...entry, ...call, window: call.window ?? entry.window ?? aiWindowOfTool(call.tool || entry.tool) } : entry)) : [...task.calls, call];
  return { ...task, calls };
}

function patchCall(task: AiTask, trace: string, patch: Partial<AiCall>): AiTask {
  const index = task.calls.findIndex((entry) => entry.trace === trace);
  if (index < 0) return task;
  const calls = task.calls.map((entry, at) => (at === index ? { ...entry, ...patch } : entry));
  return { ...task, calls };
}

/**
 * Keep the C2 extras honest after a call card changes phase: a failure transition increments an
 * existing C2 counter once, `lastTool` follows the newest known card, and `activeCall` follows
 * the remaining in-flight cards (a summary seed that names another call is kept until it ends).
 */
function applyCallChangeC2(before: AiTask, after: AiTask, changed: AiCall | null): AiTask {
  const wasFailed = changed !== null && before.calls.some((call) => call.trace === changed.trace && aiCallState(call) === "failed");
  const isFailed = changed !== null && aiCallState(changed) === "failed";
  const failures = typeof before.failures === "number" ? before.failures + (isFailed && !wasFailed ? 1 : 0) : before.failures;
  const lastTool = lastToolOf(after);
  let activeCall = activeCallSummaryOf(after);
  if (activeCall === null && before.activeCall !== undefined && before.activeCall !== null) {
    const seedMatches =
      changed !== null &&
      before.activeCall.tool === changed.tool &&
      (before.activeCall.startedAtMs === null || changed.startedAtMs === null || before.activeCall.startedAtMs === changed.startedAtMs);
    if (!seedMatches) activeCall = before.activeCall;
  }
  return {
    ...after,
    ...(failures !== undefined ? { failures } : {}),
    ...(lastTool !== undefined ? { lastTool } : {}),
    activeCall
  };
}

function callForEvent(trace: string, taskId: string, tool: string, raw: AiRawEvent, nowMs: number): AiCall {
  const payload = payloadOf(raw);
  return {
    trace,
    taskId,
    tool: aiClampText(tool, 80),
    planStep: null,
    stepTitle: null,
    title: null,
    argsSummary: "",
    rawState: "running",
    reason: null,
    errorKind: null,
    outcome: null,
    startedAtMs: num(payload.started_at_ms) ?? eventAtMs(raw, nowMs),
    endedAtMs: null,
    ms: null,
    sessionId: null,
    runId: aiClampText(payload.run_id, 160) || null,
    window: windowOf(payload.window),
    approvalId: null,
    client: null
  };
}

function applyApprovalEvent(state: AiState, kind: "approval.requested" | "approval.decided", raw: AiRawEvent, nowMs: number): AiState {
  const payload = payloadOf(raw);
  const at = eventAtMs(raw, nowMs);
  if (kind === "approval.requested") {
    const approvalId = aiClampText(eventField(payload, raw, "approval_id"), 128);
    if (approvalId === "") return state;
    const taskId = aiTaskIdOf(eventField(payload, raw, "task_id")) || null;
    const trace = eventTrace(payload, raw) || null;
    const approval: AiApproval = {
      approvalId,
      taskId,
      call: trace,
      tool: aiClampText(eventField(payload, raw, "tool"), 80),
      argsSummary: aiClampText(eventField(payload, raw, "args_summary"), AI_ARGS_MAX),
      state: "pending",
      createdAtMs: num(payload.created_at_ms) ?? at,
      expiresAtMs: num(payload.expires_at_ms),
      sessionId: eventField(payload, raw, "session_id") !== undefined ? aiClampText(eventField(payload, raw, "session_id"), 128) || null : null,
      client: clientOf(eventField(payload, raw, "client")),
      decidedAtMs: null,
      decision: null
    };
    const approvals = { ...state.approvals, [approvalId]: approval };
    const approvalOrder = [approvalId, ...state.approvalOrder.filter((id) => id !== approvalId)].slice(0, 64);
    let next: AiState = { ...state, approvals, approvalOrder, revision: state.revision + 1 };
    if (taskId !== null && trace !== null) {
      const task = next.tasks[taskId];
      if (task !== undefined) {
        const patched = patchCall(task, trace, { rawState: "waiting_approval", approvalId, argsSummary: task.calls.find((c) => c.trace === trace)?.argsSummary || approval.argsSummary });
        next = putTask(next, patched, nowMs);
      }
    }
    return next;
  }
  // approval.decided
  const approvalId = aiClampText(eventField(payload, raw, "approval_id"), 128);
  const decision = aiClampText(eventField(payload, raw, "decision") ?? eventField(payload, raw, "state"), 40);
  const existing = approvalId !== "" ? state.approvals[approvalId] : undefined;
  const stateWord = aiClampText(eventField(payload, raw, "state"), 40);
  let nextState: AiApprovalState;
  if (stateWord === "allowed_once" || stateWord === "denied" || stateWord === "expired" || stateWord === "cancelled" || stateWord === "unavailable") nextState = stateWord;
  else if (decision === "allow_once" || decision === "allowed_once") nextState = "allowed_once";
  else if (decision === "deny" || decision === "denied") nextState = "denied";
  else if (decision === "expired") nextState = "expired";
  else if (decision === "cancelled" || decision === "canceled") nextState = "cancelled";
  else return state;
  const taskId = (existing?.taskId ?? aiTaskIdOf(eventField(payload, raw, "task_id"))) || null;
  const trace = existing?.call ?? eventTrace(payload, raw) ?? null;
  const decidedAtMs = num(eventField(payload, raw, "decided_at_ms")) ?? at;
  if (existing !== undefined || approvalId !== "") {
    const base: AiApproval =
      existing ??
      ({
        approvalId,
        taskId,
        call: trace,
        tool: aiClampText(eventField(payload, raw, "tool"), 80),
        argsSummary: "",
        state: nextState,
        createdAtMs: null,
        expiresAtMs: null,
        sessionId: null,
        client: null,
        decidedAtMs: null,
        decision: null
      } satisfies AiApproval);
    const updated: AiApproval = { ...base, state: nextState, decidedAtMs, decision: decision || nextState };
    const approvals = { ...state.approvals, [approvalId]: updated };
    const approvalOrder = [approvalId, ...state.approvalOrder.filter((id) => id !== approvalId)].slice(0, 64);
    let next: AiState = { ...state, approvals, approvalOrder, revision: state.revision + 1 };
    if (taskId !== null && trace !== null) {
      const task = next.tasks[taskId];
      if (task !== undefined) {
        const patch: Partial<AiCall> =
          nextState === "allowed_once"
            ? { rawState: "running" }
            : nextState === "denied"
              ? { rawState: "denied", reason: "approval_denied" }
              : nextState === "expired"
                ? { rawState: "expired" }
                : { rawState: "cancelled" };
        next = putTask(next, patchCall(task, trace, patch), nowMs);
      }
    }
    return next;
  }
  return state;
}

/**
 * Fold one `/events` journal frame into the AI state. Returns the same state for unknown or
 * irrelevant kinds (and malformed payloads) so the page never invents work from a stray row.
 */
export function aiApplyEvent(state: AiState, raw: AiRawEvent | null | undefined, nowMs: number = Date.now()): AiState {
  if (raw === null || raw === undefined || typeof raw !== "object") return state;
  const kind = aiEventKindOf(raw);
  if (kind === null) return state;
  const payload = payloadOf(raw);
  const at = eventAtMs(raw, nowMs);
  const taskId = aiTaskIdOf(eventField(payload, raw, "task_id"));
  switch (kind) {
    case "task.started": {
      if (taskId === "") return state;
      const base = ensureTask(state, taskId, raw, nowMs);
      const started = num(payload.started_at_ms) ?? base.startedAtMs ?? at;
      const task: AiTask = {
        ...base,
        title: aiClampText(eventField(payload, raw, "title") ?? base.title, AI_TITLE_MAX),
        state: taskStateOf(eventField(payload, raw, "state") ?? "running"),
        origin: originOf(eventField(payload, raw, "origin"), eventField(payload, raw, "auto")),
        plan: parsePlan(eventField(payload, raw, "plan")) ?? base.plan,
        startedAtMs: started,
        updatedAtMs: at,
        paused: false,
        aiDetached: bool(eventField(payload, raw, "ai_detached")) ?? base.aiDetached,
        detachedAtMs: num(eventField(payload, raw, "detached_at_ms")) ?? base.detachedAtMs,
        lastActivityMs: num(eventField(payload, raw, "last_activity_ms")) ?? num(eventField(payload, raw, "started_at_ms")) ?? base.lastActivityMs,
        idleExpiresAtMs: num(eventField(payload, raw, "idle_expires_at_ms")) ?? base.idleExpiresAtMs,
        sessionLimit: sessionLimitOf(eventField(payload, raw, "session_limit")) ?? base.sessionLimit,
        client: clientOf(eventField(payload, raw, "client")) ?? base.client,
        ...activeCallFields({
          failures: eventField(payload, raw, "failures"),
          last_tool: eventField(payload, raw, "last_tool"),
          active_call: eventField(payload, raw, "active_call")
        })
      };
      return putTask(state, task, nowMs);
    }
    case "task.updated": {
      if (taskId === "") return state;
      const base = ensureTask(state, taskId, raw, nowMs);
      const planRaw = eventField(payload, raw, "plan");
      const task: AiTask = {
        ...base,
        title: eventField(payload, raw, "title") !== undefined ? aiClampText(eventField(payload, raw, "title"), AI_TITLE_MAX) || base.title : base.title,
        plan: planRaw !== undefined ? parsePlan(planRaw) : base.plan,
        updatedAtMs: at,
        aiDetached: bool(eventField(payload, raw, "ai_detached")) ?? base.aiDetached,
        detachedAtMs: num(eventField(payload, raw, "detached_at_ms")) ?? base.detachedAtMs,
        lastActivityMs: num(eventField(payload, raw, "last_activity_ms")) ?? base.lastActivityMs,
        idleExpiresAtMs: num(eventField(payload, raw, "idle_expires_at_ms")) ?? base.idleExpiresAtMs,
        sessionLimit: sessionLimitOf(eventField(payload, raw, "session_limit")) ?? base.sessionLimit,
        ...activeCallFields({
          failures: eventField(payload, raw, "failures"),
          last_tool: eventField(payload, raw, "last_tool"),
          active_call: eventField(payload, raw, "active_call")
        })
      };
      return putTask(state, task, nowMs);
    }
    case "task.ended":
    case "task.expired":
    case "task.ended_by_operator": {
      if (taskId === "") return state;
      const base = ensureTask(state, taskId, raw, nowMs);
      const explicit = text(eventField(payload, raw, "state"));
      const outcome = text(eventField(payload, raw, "outcome"));
      const ended: AiTaskState =
        (AI_TASK_STATES as readonly string[]).includes(explicit)
          ? (explicit as AiTaskState)
          : kind === "task.expired"
            ? "expired"
            : outcome === "completed"
              ? "completed"
              : outcome === "aborted"
                ? "aborted"
                : "completed";
      const endedC2 = activeCallFields({
        failures: eventField(payload, raw, "failures"),
        last_tool: eventField(payload, raw, "last_tool"),
        active_call: eventField(payload, raw, "active_call")
      });
      const task: AiTask = {
        ...base,
        state: ended,
        paused: false,
        endedAtMs: num(eventField(payload, raw, "ended_at_ms")) ?? at,
        reason: eventField(payload, raw, "reason") !== undefined ? aiClampText(eventField(payload, raw, "reason"), 200) || null : base.reason,
        updatedAtMs: at,
        ...endedC2,
        // An ended task has no in-flight call; keep an explicit seed only when the event names one.
        activeCall: base.activeCall !== undefined || endedC2.activeCall !== undefined ? endedC2.activeCall ?? null : undefined
      };
      return putTask(state, task, nowMs);
    }
    case "task.detached":
    case "task.attached": {
      if (taskId === "") return state;
      const base = ensureTask(state, taskId, raw, nowMs);
      const detached = kind === "task.detached" ? (bool(eventField(payload, raw, "detached")) ?? true) : false;
      const task: AiTask = {
        ...base,
        aiDetached: detached,
        detachedAtMs: detached ? num(eventField(payload, raw, "detached_at_ms")) ?? at : null,
        updatedAtMs: at
      };
      return putTask(state, task, nowMs);
    }
    case "task.paused":
    case "task.resumed": {
      if (taskId === "") return state;
      const base = ensureTask(state, taskId, raw, nowMs);
      const paused = bool(eventField(payload, raw, "paused")) ?? kind === "task.paused";
      const pausedTasks = { ...state.pausedTasks };
      if (paused) pausedTasks[taskId] = num(eventField(payload, raw, "paused_at_ms")) ?? at;
      else delete pausedTasks[taskId];
      let next: AiState = { ...state, pausedTasks };
      return putTask(next, { ...base, paused, updatedAtMs: at }, nowMs);
    }
    case "task.session": {
      if (taskId === "") return state;
      const base = ensureTask(state, taskId, raw, nowMs);
      const sessionId = aiClampText(eventField(payload, raw, "session_id") ?? eventField(payload, raw, "id"), 128);
      if (sessionId === "") return state;
      const sessionState = aiClampText(eventField(payload, raw, "state") ?? "open", 20);
      const session: AiTaskSession = {
        sessionId,
        kind: aiClampText(eventField(payload, raw, "kind"), 20),
        tool: aiClampText(eventField(payload, raw, "tool"), 80),
        state: sessionState === "closed" || sessionState === "ended" ? "closed" : "open",
        startedAtMs: num(eventField(payload, raw, "started_at_ms")) ?? base.sessions.find((entry) => entry.sessionId === sessionId)?.startedAtMs ?? at,
        target: aiClampText(eventField(payload, raw, "target"), 160) || null,
        call: aiClampText(eventField(payload, raw, "call"), 128) || base.sessions.find((entry) => entry.sessionId === sessionId)?.call || null
      };
      const sessions = base.sessions.some((entry) => entry.sessionId === sessionId)
        ? base.sessions.map((entry) => (entry.sessionId === sessionId ? session : entry))
        : [...base.sessions, session];
      return putTask(state, { ...base, sessions, updatedAtMs: at }, nowMs);
    }
    case "call.started": {
      const trace = eventTrace(payload, raw);
      if (trace === "") return state;
      const id = taskId || aiTaskIdOf(eventField(payload, raw, "task_id"));
      if (id === "") return state;
      const base = ensureTask(state, id, raw, nowMs);
      const tool = aiClampText(eventField(payload, raw, "tool"), 80);
      const existing = base.calls.find((call) => call.trace === trace);
      const call: AiCall = {
        ...(existing ?? callForEvent(trace, id, tool, raw, nowMs)),
        trace,
        taskId: id,
        tool: tool || existing?.tool || "",
        planStep: num(eventField(payload, raw, "plan_step")) !== null && Number.isInteger(num(eventField(payload, raw, "plan_step"))) ? (num(eventField(payload, raw, "plan_step")) as number) : existing?.planStep ?? null,
        stepTitle: eventField(payload, raw, "step_title") !== undefined ? aiClampText(eventField(payload, raw, "step_title"), AI_STEP_MAX) || null : existing?.stepTitle ?? null,
        title: eventField(payload, raw, "title") !== undefined ? aiClampText(eventField(payload, raw, "title"), AI_TITLE_MAX) || null : existing?.title ?? null,
        argsSummary: eventField(payload, raw, "args_summary") !== undefined ? aiClampText(eventField(payload, raw, "args_summary"), AI_ARGS_MAX) : existing?.argsSummary ?? "",
        rawState: "running",
        startedAtMs: num(eventField(payload, raw, "started_at_ms")) ?? num(eventField(payload, raw, "started_ms")) ?? existing?.startedAtMs ?? at,
        endedAtMs: null,
        ms: null,
        reason: null,
        errorKind: null,
        outcome: null,
        sessionId: eventField(payload, raw, "session_id") !== undefined ? aiClampText(eventField(payload, raw, "session_id"), 128) || null : eventField(payload, raw, "session") !== undefined ? aiClampText(eventField(payload, raw, "session"), 128) || null : existing?.sessionId ?? null,
        runId: existing?.runId ?? (eventField(payload, raw, "run_id") !== undefined ? aiClampText(eventField(payload, raw, "run_id"), 160) || null : null),
        window: windowOf(eventField(payload, raw, "window")) ?? existing?.window ?? aiWindowOfTool(tool),
        client: clientOf(eventField(payload, raw, "client")) ?? existing?.client ?? null
      };
      const withCall = upsertCall(base, call);
      const newestTool = lastToolOf(withCall);
      return putTask(state, {
        ...withCall,
        updatedAtMs: at,
        lastActivityMs: at,
        ...(newestTool !== undefined ? { lastTool: newestTool } : {}),
        activeCall: activeCallSummaryOf(withCall) ?? base.activeCall ?? null
      }, nowMs);
    }
    case "call.finished": {
      const trace = eventTrace(payload, raw);
      if (trace === "") return state;
      const owner = taskId !== "" ? state.tasks[taskId] : Object.values(state.tasks).find((task) => task.calls.some((call) => call.trace === trace));
      if (owner === undefined) return state;
      const existing = owner.calls.find((call) => call.trace === trace);
      const ok = bool(eventField(payload, raw, "ok"));
      const okValue = ok === null ? eventField(payload, raw, "state") !== "failed" : ok;
      const rawState = okValue ? "completed" : "failed";
      const ended = num(eventField(payload, raw, "ended_at_ms")) ?? at;
      const started = existing?.startedAtMs ?? null;
      const ms = num(eventField(payload, raw, "ms")) ?? (started !== null ? Math.max(0, ended - started) : null);
      const patch: Partial<AiCall> = {
        rawState,
        endedAtMs: ended,
        ms,
        errorKind: eventField(payload, raw, "error_kind") !== undefined ? aiClampText(eventField(payload, raw, "error_kind"), 80) || null : existing?.errorKind ?? null,
        outcome: eventField(payload, raw, "outcome") !== undefined ? aiClampText(eventField(payload, raw, "outcome"), 120) || null : existing?.outcome ?? null,
        reason: eventField(payload, raw, "reason") !== undefined ? aiClampText(eventField(payload, raw, "reason"), 80) || null : existing?.reason ?? null,
        runId: eventField(payload, raw, "run_id") !== undefined ? aiClampText(eventField(payload, raw, "run_id"), 160) || null : existing?.runId ?? null
      };
      const changed =
        existing === undefined
          ? upsertCall(owner, { ...callForEvent(trace, owner.id, aiClampText(eventField(payload, raw, "tool"), 80), raw, nowMs), ...patch })
          : patchCall(owner, trace, patch);
      const finishedCall = changed.calls.find((call) => call.trace === trace) ?? null;
      return putTask(state, { ...applyCallChangeC2(owner, changed, finishedCall), updatedAtMs: at, lastActivityMs: at }, nowMs);
    }
    case "call.denied": {
      const trace = eventTrace(payload, raw);
      if (trace === "") return state;
      const owner = taskId !== "" ? state.tasks[taskId] : Object.values(state.tasks).find((task) => task.calls.some((call) => call.trace === trace));
      if (owner === undefined) return state;
      const existing = owner.calls.find((call) => call.trace === trace);
      const ended = num(eventField(payload, raw, "ended_at_ms")) ?? at;
      const reason = eventField(payload, raw, "reason") !== undefined ? aiClampText(eventField(payload, raw, "reason"), 80) || null : existing?.reason ?? null;
      // `call.denied` carries approval/policy refusals and closed failures (the device emits this
      // event for a nonzero `runs.exec` exit). A failure reason matches the snapshot's `failed`
      // state; only the genuinely refused calls stay denied.
      const failed = reason !== null && AI_FAILURE_REASONS.includes(reason);
      const patch: Partial<AiCall> = {
        rawState: failed ? "failed" : "denied",
        reason,
        errorKind: failed ? reason : existing?.errorKind ?? null,
        endedAtMs: ended,
        ms: num(eventField(payload, raw, "ms")) ?? existing?.ms ?? 0
      };
      const changed =
        existing === undefined
          ? upsertCall(owner, { ...callForEvent(trace, owner.id, aiClampText(eventField(payload, raw, "tool"), 80), raw, nowMs), ...patch })
          : patchCall(owner, trace, patch);
      const deniedCall = changed.calls.find((call) => call.trace === trace) ?? null;
      return putTask(state, { ...applyCallChangeC2(owner, changed, deniedCall), updatedAtMs: at }, nowMs);
    }
    case "approval.requested":
    case "approval.decided":
      return applyApprovalEvent(state, kind, raw, nowMs);
    case "operator.paused":
    case "operator.resumed": {
      const paused = bool(eventField(payload, raw, "paused")) ?? kind === "operator.paused";
      const scope = text(eventField(payload, raw, "scope"));
      const hasTask = taskId !== "";
      if (scope === "all" || (scope !== "task" && !hasTask)) {
        let next: AiState = { ...state, operatorPaused: paused, revision: state.revision + 1 };
        return next;
      }
      if (!hasTask) return state;
      const base = ensureTask(state, taskId, raw, nowMs);
      const pausedTasks = { ...state.pausedTasks };
      if (paused) pausedTasks[taskId] = num(eventField(payload, raw, "paused_at_ms")) ?? at;
      else delete pausedTasks[taskId];
      const next: AiState = { ...state, pausedTasks };
      return putTask(next, { ...base, paused, updatedAtMs: at }, nowMs);
    }
    case "operator.tasks_cleared": {
      // `POST /api/local/operator/tasks/clear-tests` removed ended test records from the
      // retained list (the audit/journal rows stay). Drop the named rows from the page too, so
      // a page that was open during the clear updates at once instead of waiting for a click.
      const rawIds = eventField(payload, raw, "task_ids");
      const ids = Array.isArray(rawIds)
        ? rawIds.filter((id): id is string => typeof id === "string" && id !== "")
        : [];
      return ids.length === 0 ? state : aiRemoveTasks(state, ids);
    }
    case "handover":
    case "task.handed_over": {
      if (taskId === "") return state;
      const base = ensureTask(state, taskId, raw, nowMs);
      const handedAt = num(eventField(payload, raw, "handed_over_at_ms")) ?? at;
      const pausedTasks = { ...state.pausedTasks };
      delete pausedTasks[taskId];
      const next: AiState = { ...state, pausedTasks };
      return putTask(next, { ...base, state: "handed_over", paused: false, handedOverAtMs: handedAt, updatedAtMs: at }, nowMs);
    }
    case "task.handback": {
      if (taskId === "") return state;
      const base = ensureTask(state, taskId, raw, nowMs);
      const pausedTasks = { ...state.pausedTasks };
      delete pausedTasks[taskId];
      const task: AiTask = { ...base, state: "running", paused: false, handedOverAtMs: null, updatedAtMs: at };
      return putTask({ ...state, pausedTasks }, task, nowMs);
    }
    default:
      return state;
  }
}

/** Merge a `/events` snapshot frame when it carries tasks/approvals; unknown frames are a no-op. */
export function aiApplySnapshot(state: AiState, frame: unknown): AiState {
  if (!isRecord(frame)) return state;
  const scope = isRecord(frame.ai) ? frame.ai : frame;
  let next = state;
  const tasksRaw = Array.isArray(scope.tasks) ? scope.tasks : null;
  if (tasksRaw !== null) {
    const tasks = tasksRaw.map(parseAiTask).filter((task): task is AiTask => task !== null);
    next = aiMergeTaskList(next, tasks);
  }
  const approvalsRaw = Array.isArray(scope.approvals) ? scope.approvals : null;
  if (approvalsRaw !== null) {
    next = aiMergeApprovals(next, parseAiApprovalList(approvalsRaw));
  }
  return next;
}

/** Merge task summaries from `GET /api/local/tasks` (keeping richer calls already in hand). */
export function aiMergeTaskList(state: AiState, tasks: readonly AiTask[]): AiState {
  const merged = { ...state.tasks };
  for (const incoming of tasks) {
    const existing = merged[incoming.id];
    const linked = keepEventLinks(incoming, existing);
    merged[incoming.id] = {
      ...linked,
      calls: linked.calls.length > 0 ? linked.calls : existing?.calls ?? [],
      sessions: linked.sessions.length > 0 ? linked.sessions : existing?.sessions ?? []
    };
  }
  return { ...state, tasks: merged, taskOrder: recomputeOrder(merged), revision: state.revision + 1 };
}

/**
 * Remove tasks by id (after `clear-tests` removed ended probe tasks on the device) and recompute
 * the newest-first order. Unknown ids and an empty list are a no-op; other tasks, approvals and
 * operator state stay untouched so a refresh cannot resurrect a removed row from local state.
 */
export function aiRemoveTasks(state: AiState, ids: readonly string[]): AiState {
  if (ids.length === 0) return state;
  const remove = new Set(ids);
  const tasks: Record<string, AiTask> = {};
  let changed = false;
  for (const [id, task] of Object.entries(state.tasks)) {
    if (remove.has(id)) {
      changed = true;
      continue;
    }
    tasks[id] = task;
  }
  if (!changed) return state;
  return { ...state, tasks, taskOrder: recomputeOrder(tasks), revision: state.revision + 1 };
}

/** The newest timestamp a task row carries (used to tell an in-flight live task from a ghost). */
function taskFreshnessMs(task: AiTask): number {
  return Math.max(
    task.updatedAtMs ?? 0,
    task.lastActivityMs ?? 0,
    task.startedAtMs ?? 0,
    task.endedAtMs ?? 0
  );
}

/**
 * Merge an authoritative `/api/local/tasks` read and drop rows that read no longer lists: a
 * cleared test task, a retention sweep, or a service restart's reset in-memory list. A row is
 * kept when it is absent from the read but newer than the read's start — a task a live event
 * delivered while the read was in flight — never a ghost rebuilt from an old event.
 *
 * `mergeExisting: false` is for the case where events landed during the read: incoming rows
 * then only fill gaps, so the read cannot regress richer state the events already updated.
 */
export function aiReconcileTaskList(
  state: AiState,
  tasks: readonly AiTask[],
  readStartedMs: number,
  mergeExisting = true,
  keepIds: readonly (string | null | undefined)[] = []
): AiState {
  const incoming = new Set(tasks.map((task) => task.id));
  const keep = new Set(keepIds.filter((id): id is string => typeof id === "string" && id !== ""));
  let base: AiState;
  if (mergeExisting) {
    base = aiMergeTaskList(state, tasks);
  } else {
    const missing = tasks.filter((task) => state.tasks[task.id] === undefined);
    base = missing.length > 0 ? aiMergeTaskList(state, missing) : state;
  }
  let dropped = false;
  const kept: Record<string, AiTask> = {};
  for (const [id, task] of Object.entries(base.tasks)) {
    if (incoming.has(id) || keep.has(id) || taskFreshnessMs(task) >= readStartedMs) {
      kept[id] = task;
      continue;
    }
    dropped = true;
  }
  if (!dropped) return base;
  return { ...base, tasks: kept, taskOrder: recomputeOrder(kept), revision: base.revision + 1 };
}

/**
 * A task read carries the durable call/session fields but not the transient journal links that
 * attribute a run (`call.finished`'s `run_id`, `task.session`'s `call`). Keep those links on the
 * matching rows so a refresh or selection read cannot split one run back into a call and a run.
 */
function keepEventLinks(incoming: AiTask, previous: AiTask | undefined): AiTask {
  if (previous === undefined) return incoming;
  const prevCalls = new Map(previous.calls.map((call) => [call.trace, call]));
  const prevSessions = new Map(previous.sessions.map((session) => [session.sessionId, session]));
  // A boot/reconnect read can be older than events the page already applied (the read is built
  // before the event and its promise only resolves afterwards; `loadTasks` also checks the AI
  // revision, which lags a render). Event-derived activity and C2 fields are newer in that case,
  // so the read must not regress them: a regressed `lastActivityMs` would reorder the live strip
  // and regressed C2 would blank a card's current action. A genuinely newer read still wins,
  // including its explicit nulls; when timestamps tie or are missing, the read wins as before.
  const eventNewer =
    previous.lastActivityMs !== null &&
    (incoming.lastActivityMs === null || previous.lastActivityMs > incoming.lastActivityMs);
  return {
    ...incoming,
    lastActivityMs: eventNewer ? previous.lastActivityMs : incoming.lastActivityMs,
    updatedAtMs: eventNewer ? previous.updatedAtMs ?? incoming.updatedAtMs : incoming.updatedAtMs,
    // C2 extras: a fuller read that lacks them (e.g. the per-task detail read) keeps what the
    // summary or live events already told us; an explicit null from the incoming read wins when
    // that read is not older than the event-maintained state.
    failures: eventNewer ? previous.failures ?? incoming.failures : incoming.failures ?? previous.failures,
    lastTool: eventNewer
      ? previous.lastTool !== undefined ? previous.lastTool : incoming.lastTool
      : incoming.lastTool !== undefined ? incoming.lastTool : previous.lastTool,
    activeCall: eventNewer
      ? previous.activeCall !== undefined ? previous.activeCall : incoming.activeCall
      : incoming.activeCall !== undefined ? incoming.activeCall : previous.activeCall,
    calls: incoming.calls.map((call) => {
      const prev = prevCalls.get(call.trace);
      if (prev === undefined) return call;
      return {
        ...call,
        title: call.title ?? prev.title ?? null,
        argsSummary: call.argsSummary !== "" ? call.argsSummary : prev.argsSummary,
        sessionId: call.sessionId ?? prev.sessionId ?? null,
        runId: call.runId ?? prev.runId ?? null
      };
    }),
    sessions: incoming.sessions.map((session) => {
      const prev = prevSessions.get(session.sessionId);
      if (prev === undefined) return session;
      return {
        ...session,
        target: session.target ?? prev.target ?? null,
        call: session.call ?? prev.call ?? null
      };
    })
  };
}

/** Merge one task read (`GET /api/local/tasks/:id`): the document wins and its calls replace. */
export function aiMergeTaskRead(state: AiState, task: AiTask): AiState {
  const merged = { ...state.tasks, [task.id]: keepEventLinks(task, state.tasks[task.id]) };
  return { ...state, tasks: merged, taskOrder: recomputeOrder(merged), revision: state.revision + 1 };
}

/**
 * Merge a task read that raced live events: the event-derived fields win, the read fills gaps and
 * adds calls/sessions the stream has not delivered. Used when `aiVersion` moved while the read was
 * in flight; an unraced read uses `aiMergeTaskRead` and replaces calls.
 */
export function aiMergeTaskReadUnderEvents(state: AiState, incoming: AiTask): AiState {
  const existing = state.tasks[incoming.id];
  if (existing === undefined) return aiMergeTaskRead(state, incoming);
  const seen = new Set(existing.calls.map((call) => call.trace));
  const docCalls = new Map(incoming.calls.map((call) => [call.trace, call]));
  const docSessions = new Map(incoming.sessions.map((session) => [session.sessionId, session]));
  const merged: AiTask = {
    ...incoming,
    title: existing.title || incoming.title,
    state: existing.state,
    origin: existing.origin,
    paused: existing.paused,
    plan: existing.plan ?? incoming.plan,
    startedAtMs: existing.startedAtMs ?? incoming.startedAtMs,
    updatedAtMs: existing.updatedAtMs ?? incoming.updatedAtMs,
    endedAtMs: existing.endedAtMs ?? incoming.endedAtMs,
    handedOverAtMs: existing.handedOverAtMs ?? incoming.handedOverAtMs,
    reason: existing.reason ?? incoming.reason,
    aiDetached: existing.aiDetached,
    detachedAtMs: existing.detachedAtMs ?? incoming.detachedAtMs,
    lastActivityMs: existing.lastActivityMs ?? incoming.lastActivityMs,
    idleExpiresAtMs: existing.idleExpiresAtMs ?? incoming.idleExpiresAtMs,
    calls: [
      ...existing.calls.map((call) => {
        const doc = docCalls.get(call.trace);
        if (doc === undefined) return call;
        return {
          ...call,
          title: call.title ?? doc.title ?? null,
          argsSummary: call.argsSummary !== "" ? call.argsSummary : doc.argsSummary,
          sessionId: call.sessionId ?? doc.sessionId ?? null,
          runId: call.runId ?? doc.runId ?? null
        };
      }),
      ...incoming.calls.filter((call) => !seen.has(call.trace))
    ],
    sessions: existing.sessions.length > 0
      ? existing.sessions.map((session) => {
          const doc = docSessions.get(session.sessionId);
          if (doc === undefined) return session;
          return {
            ...session,
            target: session.target ?? doc.target ?? null,
            call: session.call ?? doc.call ?? null
          };
        })
      : incoming.sessions,
    client: existing.client ?? incoming.client,
    // Events landed while the read was in flight: the event-maintained C2 extras are newer.
    failures: existing.failures ?? incoming.failures,
    lastTool: existing.lastTool !== undefined ? existing.lastTool : incoming.lastTool,
    activeCall: existing.activeCall !== undefined ? existing.activeCall : incoming.activeCall
  };
  return aiMergeTaskRead(state, merged);
}

export function aiMergeApprovals(state: AiState, approvals: readonly AiApproval[]): AiState {
  const next = { ...state.approvals };
  for (const approval of approvals) next[approval.approvalId] = approval;
  const approvalOrder = [...new Set([...approvals.map((approval) => approval.approvalId), ...state.approvalOrder])].slice(0, 64);
  return { ...state, approvals: next, approvalOrder, revision: state.revision + 1 };
}

export function aiMergeOperator(state: AiState, snapshot: AiOperatorSnapshot): AiState {
  const tasks = { ...state.tasks };
  for (const entry of snapshot.tasks) {
    const existing = tasks[entry.taskId];
    if (existing !== undefined) {
      tasks[entry.taskId] = { ...existing, state: entry.state, paused: entry.paused || entry.state === "handed_over" };
    }
  }
  return { ...state, tasks, taskOrder: recomputeOrder(tasks), operatorPaused: snapshot.operatorPaused, pausedTasks: snapshot.pausedTasks, revision: snapshot.revision };
}

// ── Selectors ────────────────────────────────────────────────────────────────────────────────

export function aiTasksNewestFirst(state: AiState): AiTask[] {
  const seen = new Set<string>();
  const out: AiTask[] = [];
  for (const id of [...state.taskOrder, ...Object.keys(state.tasks)]) {
    if (seen.has(id)) continue;
    seen.add(id);
    const task = state.tasks[id];
    if (task !== undefined) out.push(task);
  }
  return out.sort(compareTasksNewestFirst);
}

/** Recent tasks for the empty state: the newest `AI_RECENT_LIMIT` retained tasks. */
export function aiRecentTasks(state: AiState, limit: number = AI_RECENT_LIMIT): AiTask[] {
  return aiTasksNewestFirst(state).slice(0, Math.max(0, limit));
}

/**
 * Auto-follow decision for the AI-ops selection. A *newly* active task takes over from an ended
 * (or absent) selection, and from an auto-selected running task: two AI clients can operate at
 * once (for example a release/automation token and the operator's own AI), and the page must
 * follow the task that just started instead of staying on an older automatic one. An explicitly
 * pinned active selection is kept (`pinned`), an already-seen concurrent task never steals an
 * ended note, and a manually viewed old task is left alone until the next task begins.
 * `seenActiveTaskIds` is the active set from the previous decision.
 */
export function aiNextTaskSelection(args: {
  selectedTaskId: string | null;
  state: AiState;
  seenActiveTaskIds: readonly string[];
  pinned?: boolean;
}): { selectedTaskId: string | null; seenActiveTaskIds: string[]; changed: boolean } {
  const { selectedTaskId, state } = args;
  const active = aiTasksNewestFirst(state).filter((task) => task.state === "running" || task.state === "handed_over");
  const seen = new Set(args.seenActiveTaskIds);
  const fresh = active.find((task) => !seen.has(task.id)) ?? null;
  const nextSeen = active.map((task) => task.id).sort();
  const current = selectedTaskId !== null ? state.tasks[selectedTaskId] ?? null : null;
  const currentActive = current !== null && (current.state === "running" || current.state === "handed_over");
  if (fresh !== null && fresh.id !== selectedTaskId && (!currentActive || args.pinned !== true)) {
    return { selectedTaskId: fresh.id, seenActiveTaskIds: nextSeen, changed: true };
  }
  return { selectedTaskId, seenActiveTaskIds: nextSeen, changed: false };
}

export function aiPendingApprovals(state: AiState, taskId: string | null = null): AiApproval[] {
  return state.approvalOrder
    .map((id) => state.approvals[id])
    .filter((approval): approval is AiApproval => approval !== undefined && approval.state === "pending" && (taskId === null || approval.taskId === null || approval.taskId === taskId));
}

/** The task window tab list for the stage: Browser, Terminal and the task Run. */
export function aiTaskWindowTabs(task: AiTask | null): { window: AiWindowKind; label: string; tab: string }[] {
  return aiTaskWindows(task).map((window) => ({
    window,
    label:
      window === "browser"
        ? AI_COPY.browserSession
        : window === "terminal"
          ? AI_COPY.terminalSession(1)
          : AI_COPY.taskRunWindow,
    tab: aiWindowTab(window)
  }));
}

/** The topbar live chip's closed state (page.md §1.1, D10 §2). */
export type AiLiveStatus = "operating" | "paused" | "detached" | "observe" | "none";

/**
 * Derive the topbar live chip from the selected task, operator pause and whether the selected
 * machine is remote. A remote machine is always read-only observation; a handed-over or ended task
 * hides the chip; a detached AI connection (`ai_detached`, D10) says `AI 已断开` immediately even
 * though the task stays `running` and resumable; pause wins over a detached connection.
 */
export function aiLiveStatus(task: AiTask | null, operatorPaused: boolean, remote: boolean): AiLiveStatus {
  if (remote) return "observe";
  if (task === null || task.state !== "running") return "none";
  if (task.paused || operatorPaused) return "paused";
  if (task.aiDetached) return "detached";
  return "operating";
}

/** The label key for the live chip; the component maps it through `localAiCopy.ts`. */
export function aiLiveCopyKey(status: AiLiveStatus): "aiOperating" | "aiPaused" | "aiDetached" | "observe" | null {
  return status === "operating" ? "aiOperating" : status === "paused" ? "aiPaused" : status === "detached" ? "aiDetached" : status === "observe" ? "observe" : null;
}

// ── Misc pure helpers ────────────────────────────────────────────────────────────────────────

/** Deterministic reconnect delay with bounded jitter on top of 1/2/4/8/15 s (never exceeds 18 s). */
export function aiReconnectDelay(attempt: number, rng: () => number = Math.random): number {
  const index = Math.max(0, Math.min(AI_RECONNECT_BASE_MS.length - 1, Math.floor(attempt)));
  const base = AI_RECONNECT_BASE_MS[index]!;
  const jitter = Math.max(0, Math.min(1, rng()));
  return Math.min(18_000, Math.round(base * (1 + 0.2 * jitter)));
}

export function aiElapsedMs(startedAtMs: number | null, nowMs: number): number {
  return startedAtMs === null ? 0 : Math.max(0, nowMs - startedAtMs);
}

/** `HH:MM:SS` for the observation status line; `--:--:--` before the first frame. */
export function aiClock(atMs: number | null): string {
  if (atMs === null || !Number.isFinite(atMs)) return "--:--:--";
  const date = new Date(atMs);
  const pad = (value: number) => String(value).padStart(2, "0");
  return `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
}

/** `mm:ss` elapsed timer text from milliseconds. */
export function aiElapsedClock(ms: number): string {
  const total = Math.max(0, Math.floor(ms / 1000));
  const minutes = Math.floor(total / 60);
  const seconds = total % 60;
  return `${String(minutes).padStart(2, "0")}:${String(seconds).padStart(2, "0")}`;
}
