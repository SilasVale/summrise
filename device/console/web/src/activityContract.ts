export type ResourceGroup = "terminal" | "browser" | "files" | "runs" | "other";
export type CallStatus = "running" | "ok" | "failed" | "refused" | "unknown";
export type ActivityActorV1 = "console" | "client" | "session" | "unknown";
export type SessionStateV1 = "created" | "idle" | "working" | "closed" | "unknown";

export interface SessionFactsV1 {
  kind: string;
  shell: string;
  id: string;
  holder: string;
  goal: string | null;
  goal_by: string | null;
  open_txn: string | null;
  open_purpose: string | null;
  last_call: string | null;
  last_call_at_ms: number | null;
  alive: boolean;
}

export interface TxnFactV1 {
  id: string;
  purpose: string;
  author: string;
  session: string | null;
  work_session: string | null;
  state: string;
  reason: string | null;
  started_at_ms: number;
  ended_at_ms: number | null;
  calls: number;
  failures: number;
  refusals: number;
  duration_ms: number;
  retained: boolean;
}

export interface AuditLineV1 {
  id: number;
  ts_ms: number;
  event: string;
  tool?: string | null;
  decision?: string | null;
  transport?: string | null;
  args?: string | null;
  txn?: string | null;
  ok?: boolean | null;
  outcome?: string | null;
  error_kind?: string | null;
  run_id?: string | null;
  [field: string]: unknown;
}

export interface WorkspaceFactsV1 {
  source_boot: string;
  now_ms: number;
  sessions: SessionFactsV1[];
  txns: TxnFactV1[];
  audit: AuditLineV1[] | null;
  audit_truncated: boolean;
}

export interface WorkspaceQueryV1 {
  requested_session: string | null;
  limit: number;
}

export interface WorkspaceSessionV1 {
  id: string;
  kind: string;
  shell: string;
  holder: string;
  goal: string | null;
  goal_by: string | null;
  state: SessionStateV1;
  open_txn: string | null;
  open_purpose: string | null;
  last_call: string | null;
  last_call_at_ms: number | null;
  alive: boolean;
  started_at_ms: number;
}

export interface WorkspaceEventV1 {
  id: number;
  at_ms: number;
  time: string;
  tool: string;
  group: ResourceGroup;
  summary: string;
  status: CallStatus;
  session: string | null;
  txn: string | null;
  args: string;
  outcome: string;
  source_boot: string;
  key: string;
}

export interface WorkspaceCountsV1 {
  calls: number;
  failures: number;
  refusals: number;
}

export interface WorkspaceViewV1 {
  schema_version: 1;
  selected_session: string | null;
  machine_work: boolean;
  missing_session: boolean;
  audit_unreadable: boolean;
  sessions: WorkspaceSessionV1[];
  events: WorkspaceEventV1[];
  counts: WorkspaceCountsV1;
  truncated: boolean;
}

export interface ActivityEventV1 {
  key: string;
  source_boot: string;
  call_id: number | null;
  source_seq: number;
  end_seq: number | null;
  at_ms: number;
  ended_at_ms: number | null;
  tool: string;
  group: ResourceGroup;
  summary: string;
  status: CallStatus;
  session: string | null;
  txn: string | null;
  args_summary: string | null;
  outcome_summary: string | null;
  actor: ActivityActorV1 | null;
}

export interface CanonicalActivityRecordV1 {
  event: ActivityEventV1;
  decision: string | null;
  transport: string | null;
  args: string;
  outcome: string;
  error_kind: string | null;
  run_id: string | null;
  duration_ms: number;
  started: string;
}

export interface ActivityRowV1 {
  id: number;
  seq: number;
  end_seq: number | null;
  at_ms: number;
  time: string;
  started: string;
  duration_ms: number;
  running: boolean;
  tool: string;
  verb: string;
  group: string;
  decision: string;
  status: string;
  failed: boolean;
  caller: string;
  args: string;
  outcome: string;
  error: string;
  run_id: string;
  session: string;
  turn: boolean;
  turn_label: string;
}

const RESOURCE_GROUPS = ["terminal", "browser", "files", "runs", "other"] as const;
const CALL_STATUSES = ["running", "ok", "failed", "refused", "unknown"] as const;
const SESSION_STATES = ["created", "idle", "working", "closed", "unknown"] as const;
const WORKSPACE_EVENT_CAP = 50;

function invalid(path: string, expectation: string): never {
  throw new TypeError(`Invalid WorkspaceViewV1 at ${path}: expected ${expectation}`);
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function assertRecord(
  value: unknown,
  path: string,
  fields: readonly string[]
): asserts value is Record<string, unknown> {
  if (!isRecord(value)) invalid(path, "an object");
  const keys = Object.keys(value);
  if (keys.length !== fields.length || fields.some((field) => !Object.prototype.hasOwnProperty.call(value, field))) {
    invalid(path, `exactly the fields ${fields.join(", ")}`);
  }
}

function assertString(value: unknown, path: string, nonEmpty = false): asserts value is string {
  if (typeof value !== "string" || (nonEmpty && value.length === 0)) {
    invalid(path, nonEmpty ? "a non-empty string" : "a string");
  }
}

function assertNullableString(value: unknown, path: string): asserts value is string | null {
  if (value !== null) assertString(value, path);
}

function assertBoolean(value: unknown, path: string): asserts value is boolean {
  if (typeof value !== "boolean") invalid(path, "a boolean");
}

function assertUnsignedInteger(value: unknown, path: string): asserts value is number {
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < 0) {
    invalid(path, "a non-negative safe integer");
  }
}

function assertNullableUnsignedInteger(value: unknown, path: string): asserts value is number | null {
  if (value !== null) assertUnsignedInteger(value, path);
}

function assertOneOf<T extends string>(
  value: unknown,
  allowed: readonly T[],
  path: string
): asserts value is T {
  if (typeof value !== "string" || !allowed.includes(value as T)) {
    invalid(path, `one of ${allowed.join(", ")}`);
  }
}

function assertArray(value: unknown, path: string): asserts value is unknown[] {
  if (!Array.isArray(value)) invalid(path, "an array");
}

function parseSession(value: unknown, path: string): WorkspaceSessionV1 {
  assertRecord(value, path, [
    "id", "kind", "shell", "holder", "goal", "goal_by", "state", "open_txn", "open_purpose",
    "last_call", "last_call_at_ms", "alive", "started_at_ms"
  ]);
  assertString(value.id, `${path}.id`);
  assertString(value.kind, `${path}.kind`);
  assertString(value.shell, `${path}.shell`);
  assertString(value.holder, `${path}.holder`);
  assertNullableString(value.goal, `${path}.goal`);
  assertNullableString(value.goal_by, `${path}.goal_by`);
  assertOneOf(value.state, SESSION_STATES, `${path}.state`);
  assertNullableString(value.open_txn, `${path}.open_txn`);
  assertNullableString(value.open_purpose, `${path}.open_purpose`);
  assertNullableString(value.last_call, `${path}.last_call`);
  assertNullableUnsignedInteger(value.last_call_at_ms, `${path}.last_call_at_ms`);
  assertBoolean(value.alive, `${path}.alive`);
  assertUnsignedInteger(value.started_at_ms, `${path}.started_at_ms`);
  return value as unknown as WorkspaceSessionV1;
}

export function parseWorkspaceEventV1(value: unknown, path = "$"): WorkspaceEventV1 {
  assertRecord(value, path, [
    "id", "at_ms", "time", "tool", "group", "summary", "status", "session", "txn", "args",
    "outcome", "source_boot", "key"
  ]);
  assertUnsignedInteger(value.id, `${path}.id`);
  assertUnsignedInteger(value.at_ms, `${path}.at_ms`);
  assertString(value.time, `${path}.time`);
  assertString(value.tool, `${path}.tool`);
  assertOneOf(value.group, RESOURCE_GROUPS, `${path}.group`);
  assertString(value.summary, `${path}.summary`);
  assertOneOf(value.status, CALL_STATUSES, `${path}.status`);
  assertNullableString(value.session, `${path}.session`);
  assertNullableString(value.txn, `${path}.txn`);
  assertString(value.args, `${path}.args`);
  assertString(value.outcome, `${path}.outcome`);
  assertString(value.source_boot, `${path}.source_boot`, true);
  assertString(value.key, `${path}.key`);
  if (value.key !== `${value.source_boot}:${value.id}`) {
    invalid(`${path}.key`, `"${value.source_boot}:${value.id}"`);
  }
  return value as unknown as WorkspaceEventV1;
}

function parseCounts(value: unknown, path: string): WorkspaceCountsV1 {
  assertRecord(value, path, ["calls", "failures", "refusals"]);
  assertUnsignedInteger(value.calls, `${path}.calls`);
  assertUnsignedInteger(value.failures, `${path}.failures`);
  assertUnsignedInteger(value.refusals, `${path}.refusals`);
  return value as unknown as WorkspaceCountsV1;
}

/** Validate an untrusted `/api/panel/workspace` v1 payload without projecting or copying it. */
export function parseWorkspaceViewV1(value: unknown): WorkspaceViewV1 {
  assertRecord(value, "$", [
    "schema_version", "selected_session", "machine_work", "missing_session", "audit_unreadable",
    "sessions", "events", "counts", "truncated"
  ]);
  if (value.schema_version !== 1) invalid("$.schema_version", "1");
  assertNullableString(value.selected_session, "$.selected_session");
  assertBoolean(value.machine_work, "$.machine_work");
  assertBoolean(value.missing_session, "$.missing_session");
  assertBoolean(value.audit_unreadable, "$.audit_unreadable");
  assertBoolean(value.truncated, "$.truncated");
  // Keep the untrusted payload's selection vocabulary in lockstep with the canonical checker.
  if (value.machine_work && value.selected_session !== null) {
    invalid("$.machine_work", "false when a Session is selected");
  }
  if (value.machine_work && value.missing_session) {
    invalid("$.machine_work", "false when the selected Session is missing");
  }
  if (value.missing_session && value.selected_session !== null) {
    invalid("$.missing_session", "false when a Session is selected");
  }
  if (value.selected_session === null && !value.missing_session && !value.machine_work) {
    invalid("$", "Machine work when no Session is selected and no Session is missing");
  }
  assertArray(value.sessions, "$.sessions");
  assertArray(value.events, "$.events");
  if (value.events.length > WORKSPACE_EVENT_CAP) invalid("$.events", `at most ${WORKSPACE_EVENT_CAP} events`);

  const sessions = Array.from(value.sessions, (session, index) => parseSession(session, `$.sessions[${index}]`));
  const sessionIds = new Set<string>();
  for (const session of sessions) {
    if (sessionIds.has(session.id)) invalid("$.sessions", `unique ids; duplicate ${session.id}`);
    sessionIds.add(session.id);
  }
  if (value.selected_session !== null && !sessionIds.has(value.selected_session)) {
    invalid("$.selected_session", "an id present in sessions");
  }
  const events = Array.from(value.events, (event, index) => parseWorkspaceEventV1(event, `$.events[${index}]`));
  if (new Set(events.map((event) => event.source_boot)).size > 1) {
    invalid("$.events", "one source_boot for the whole WorkspaceView");
  }
  const counts = parseCounts(value.counts, "$.counts");
  const keys = new Set<string>();
  for (const event of events) {
    if (keys.has(event.key)) invalid(`$.events key`, `unique keys; duplicate ${event.key}`);
    keys.add(event.key);
  }

  if (counts.calls < events.length) invalid("$.counts.calls", "at least the returned event count");
  if (counts.failures > counts.calls) invalid("$.counts.failures", "no more than counts.calls");
  if (counts.refusals > counts.calls) invalid("$.counts.refusals", "no more than counts.calls");
  if (counts.failures + counts.refusals > counts.calls) {
    invalid("$.counts", "failures plus refusals no greater than calls");
  }
  if (!value.truncated && counts.calls !== events.length) {
    invalid("$.truncated", "true when whole-window calls exceed the returned page");
  }
  const returnedFailures = events.filter((event) => event.status === "failed").length;
  const returnedRefusals = events.filter((event) => event.status === "refused").length;
  if (counts.failures < returnedFailures) invalid("$.counts.failures", "at least the returned failure count");
  if (counts.refusals < returnedRefusals) invalid("$.counts.refusals", "at least the returned refusal count");
  if (value.machine_work && events.some((event) => event.session !== null)) {
    invalid("$.events", "no Session attribution for Machine work");
  }
  if (value.selected_session !== null && events.some((event) => event.session !== value.selected_session)) {
    invalid("$.events", "Session attribution matching selected_session");
  }
  if (value.missing_session || value.audit_unreadable) {
    if (events.length !== 0) invalid("$.events", "empty when Session is missing or audit is unreadable");
    if (counts.calls !== 0 || counts.failures !== 0 || counts.refusals !== 0) {
      invalid("$.counts", "zero when Session is missing or audit is unreadable");
    }
  }

  return value as unknown as WorkspaceViewV1;
}
