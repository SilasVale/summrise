/**
 * The operation-records page's one client for the `records.*` and `loops.*` tools.
 *
 * Every call rides the page's existing `callTool(grant, name, args)` transport (the local door
 * for the operator's own machine). Tool answers are JSON text; refusals arrive either as a thrown
 * `ToolError` (with `structuredContent` carrying `{code, message, next, ...}`) or as an
 * `{ok:false, error:{…}}` / `{isError:true}` body. This module normalizes both into the typed
 * model shapes and one `RecordsToolFailure`, and maps the design's closed error codes to a real
 * cause plus a concrete next step (unknown codes keep the machine's own words).
 *
 * Wire shapes were taken from the records capability's declarations and implementation:
 * list/search answer `{records:[…], total, usage:{active, active_max, active_bytes,
 * active_max_bytes, deleted, deleted_max, deleted_bytes, deleted_max_bytes, skipped_lines, …}}`;
 * `records.get` answers the record plus `last_loop` / `active_loop`.
 */
import { callTool, ToolError, type Grant } from "../terminal";
import {
  EMPTY_USAGE,
  isLoopLive,
  RECORDS_LIMITS,
  recordContentWire,
  type ActiveLoop,
  type LastLoop,
  type LoopActionOutcome,
  type LoopIteration,
  type LoopList,
  type LoopSummary,
  type OperationRecord,
  type RecordActor,
  type RecordClient,
  type RecordFields,
  type RecordSummary,
  type RecordsUsage,
  type Repro,
  type ReproAction,
  type ReproExpect,
  type Tr
} from "./dRecordsModel";

/** Re-exported for callers that only import the API module. */
export type {
  ActiveLoop,
  LastLoop,
  LoopActionOutcome,
  LoopIteration,
  LoopList,
  LoopSummary,
  OperationRecord,
  RecordActor,
  RecordClient,
  RecordFields,
  RecordSummary,
  RecordsUsage,
  Repro,
  ReproAction,
  ReproExpect
} from "./dRecordsModel";

export type RecordsToolInvoker = (grant: Grant, name: string, args: Record<string, unknown>) => Promise<string>;

export type RecordsFailureKind = "refused" | "transport" | "protocol";

/** One normalized refusal: the machine's code/message/next plus any structured facts it named. */
export type RecordsFailure = {
  kind: RecordsFailureKind;
  code: string | null;
  /** The machine's own sentence (or the transport's), never paraphrased. */
  message: string;
  /** The machine's own next-step sentence when it sent one. */
  next: string | null;
  field: string | null;
  detail: Record<string, unknown>;
  raw: string;
};

/** A rejected record/loop call, thrown by every function below. */
export class RecordsToolFailure extends Error {
  readonly failure: RecordsFailure;

  constructor(failure: RecordsFailure) {
    super(failure.message === "" ? "operation records call failed" : failure.message);
    this.name = "RecordsToolFailure";
    this.failure = failure;
  }
}

const KNOWN_CODES = [
  "record_invalid",
  "record_not_found",
  "record_conflict",
  "record_key_conflict",
  "records_full",
  "records_unwritable",
  "record_state",
  "task_required",
  "loop_not_ready",
  "loop_tool_denied",
  "loop_limit",
  "loop_not_found",
  "loop_invalid",
  "rate_limited",
  "client_identity_required"
] as const;

function isObject(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function pick(source: Record<string, unknown>, keys: readonly string[]): unknown {
  for (const key of keys) {
    const value = source[key];
    if (value !== undefined && value !== null) return value;
  }
  return undefined;
}

function str(value: unknown): string {
  return typeof value === "string" ? value : "";
}

function strOrNull(value: unknown): string | null {
  return typeof value === "string" && value !== "" ? value : null;
}

function num(value: unknown): number | null {
  if (typeof value === "number" && Number.isFinite(value)) return value;
  if (typeof value === "string" && value.trim() !== "") {
    const parsed = Number(value);
    if (Number.isFinite(parsed)) return parsed;
  }
  return null;
}

function boolOrNull(value: unknown): boolean | null {
  return typeof value === "boolean" ? value : null;
}

/** Find the machine's structured refusal body in an error, a JSON message or resultData. */
function structuredCandidate(cause: unknown): { detail: Record<string, unknown>; raw: string; toolError: ToolError | null } {
  const toolError = cause instanceof ToolError ? cause : null;
  const raw = cause instanceof Error ? cause.message : typeof cause === "string" ? cause : cause === null || cause === undefined ? "" : JSON.stringify(cause);
  let detail: Record<string, unknown> = {};
  const merge = (value: unknown) => {
    if (!isObject(value)) return;
    const nested = value.error;
    detail = { ...detail, ...(isObject(nested) ? nested : {}), ...value };
  };
  if (toolError) {
    merge(toolError.resultData);
    const extra = (toolError as unknown as { data?: unknown }).data;
    merge(extra);
  } else if (isObject(cause)) {
    merge(cause);
    const failure = (cause as { failure?: unknown }).failure;
    if (isObject(failure)) merge(failure);
  }
  // The message may itself be the JSON body (`{"code":…}`) or end with one after a prefix.
  let parsedMessage: unknown = null;
  try {
    parsedMessage = JSON.parse(raw);
  } catch {
    const at = raw.indexOf("{");
    if (at > 0) {
      try {
        parsedMessage = JSON.parse(raw.slice(at));
      } catch {
        parsedMessage = null;
      }
    }
  }
  merge(parsedMessage);
  return { detail, raw, toolError };
}

function failureFrom(cause: unknown): RecordsFailure {
  if (cause instanceof RecordsToolFailure) return cause.failure;
  const { detail, raw, toolError } = structuredCandidate(cause);
  let code = strOrNull(pick(detail, ["code", "error_code", "errorCode", "refusal_code"]));
  let message = strOrNull(pick(detail, ["message", "error", "detail"]));
  if (message === null && typeof detail.error === "string") message = detail.error;
  if (code === null) {
    for (const known of KNOWN_CODES) {
      if (raw.includes(known)) {
        code = known;
        break;
      }
    }
  }
  const next = strOrNull(pick(detail, ["next", "next_step", "nextStep", "action_next", "hint"]));
  const field = strOrNull(pick(detail, ["field"]));
  let kind: RecordsFailureKind;
  if (toolError) kind = toolError.fromDevice ? "refused" : "transport";
  else if (code !== null) kind = "refused";
  else kind = "transport";
  return {
    kind,
    code,
    message: message ?? raw,
    next,
    field,
    detail,
    raw
  };
}

function protocolFailure(tool: string, message: string, raw: string): RecordsFailure {
  return {
    kind: "protocol",
    code: null,
    message,
    next: null,
    field: null,
    detail: { tool },
    raw
  };
}

function refusedFromPayload(payload: unknown, raw: string, fallbackKind: RecordsFailureKind): RecordsFailure {
  const holder = isObject(payload) ? payload : {};
  const inner = isObject(holder.error) ? holder.error : holder;
  const code = strOrNull(pick(inner, ["code", "error_code", "errorCode"]));
  const message = strOrNull(pick(inner, ["message", "detail"])) ?? (typeof holder.error === "string" ? holder.error : "") ?? "";
  const next = strOrNull(pick(inner, ["next", "next_step", "nextStep", "hint"]));
  const field = strOrNull(pick(inner, ["field"]));
  return {
    kind: fallbackKind,
    code,
    message: message === "" ? raw : message,
    next,
    field,
    detail: inner,
    raw
  };
}

/** Parse one tool answer: JSON text, possibly double-encoded, unwrapping `isError` / `ok:false`. */
function parseToolText(text: string, tool: string): unknown {
  const raw = typeof text === "string" ? text.trim() : "";
  if (raw === "") {
    throw new RecordsToolFailure(protocolFailure(tool, "the machine answered with an empty body", ""));
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    throw new RecordsToolFailure(protocolFailure(tool, "the machine answered with text, not JSON", raw.slice(0, 4000)));
  }
  // Some doors double-encode the JSON string; unwrap one string layer when it is valid JSON.
  if (typeof parsed === "string") {
    try {
      parsed = JSON.parse(parsed);
    } catch {
      throw new RecordsToolFailure(protocolFailure(tool, "the machine answered with a string, not a JSON object", raw.slice(0, 4000)));
    }
  }
  if (isObject(parsed)) {
    const isError = parsed.isError === true || parsed.is_error === true;
    const okFalse = parsed.ok === false;
    if (isError || okFalse) {
      let payload: unknown = parsed;
      if (isError) {
        const content = Array.isArray(parsed.content) ? parsed.content : [];
        const texts = content
          .map((block) => (isObject(block) && typeof block.text === "string" ? block.text : ""))
          .filter((text) => text !== "");
        const joined = texts.join("\n");
        let fromText: unknown = null;
        if (joined !== "") {
          try {
            fromText = JSON.parse(joined);
          } catch {
            fromText = null;
          }
        }
        if (isObject(parsed.structuredContent)) payload = parsed.structuredContent;
        else if (isObject(fromText)) payload = fromText;
        else payload = { message: joined, ...(isObject(parsed.error) ? parsed.error : {}) };
        const failure = refusedFromPayload(payload, joined === "" ? raw.slice(0, 4000) : joined.slice(0, 4000), "refused");
        // `structuredContent` may omit the message; keep the text block's sentence too.
        if (failure.code === null && joined !== "") failure.message = joined;
        throw new RecordsToolFailure(failure);
      }
      const failure = refusedFromPayload(payload, raw.slice(0, 4000), "refused");
      if (failure.message === "" || failure.message === raw) {
        // `{ok:false}` without an error object still yields a readable refusal.
        throw new RecordsToolFailure({
          ...failure,
          message: failure.code === null ? "the machine refused the record operation" : failure.code
        });
      }
      throw new RecordsToolFailure(failure);
    }
  }
  return parsed;
}

// ── normalizers ──────────────────────────────────────────────────────────────────────────────

function normalizeActor(value: unknown): RecordActor | null {
  if (typeof value === "string" && value !== "") return { kind: "", name: value };
  if (!isObject(value)) return null;
  const kind = str(pick(value, ["kind"]));
  const name = str(pick(value, ["name"]));
  if (kind === "" && name === "") return null;
  return { kind, name };
}

function normalizeClient(value: unknown): RecordClient | null {
  if (typeof value === "string" && value !== "") return { name: value, version: null };
  if (!isObject(value)) return null;
  const name = str(pick(value, ["name"]));
  if (name === "") return null;
  return { name, version: strOrNull(pick(value, ["version"])) };
}

function normalizeTags(value: unknown): string[] {
  return Array.isArray(value) ? value.filter((tag): tag is string => typeof tag === "string" && tag !== "") : [];
}

function normalizeStringList(value: unknown): string[] {
  return Array.isArray(value) ? value.filter((item): item is string => typeof item === "string") : [];
}

function normalizeExpect(value: unknown): ReproExpect | null {
  if (!isObject(value)) return null;
  const expect: ReproExpect = {};
  const exitCode = num(value.exit_code);
  if (exitCode !== null) expect.exit_code = exitCode;
  if (typeof value.output_matches === "string") expect.output_matches = value.output_matches;
  if (typeof value.output_not_matches === "string") expect.output_not_matches = value.output_not_matches;
  if (value.ok === true) expect.ok = true;
  return Object.keys(expect).length === 0 ? null : expect;
}

function normalizeRepro(value: unknown): Repro | null {
  if (!isObject(value)) return null;
  const workspaceRoot = str(pick(value, ["workspace_root", "workspaceRoot"]));
  const actionsRaw = value.actions;
  if (!Array.isArray(actionsRaw) || actionsRaw.length === 0) return null;
  const actions: ReproAction[] = [];
  for (const row of actionsRaw) {
    if (!isObject(row)) continue;
    const tool = str(row.tool);
    if (tool === "") continue;
    actions.push({
      tool,
      arguments: isObject(row.arguments) ? row.arguments : {},
      expect: normalizeExpect(row.expect)
    });
  }
  if (actions.length === 0) return null;
  return { workspaceRoot, actions };
}

function normalizeLastLoop(value: unknown): LastLoop | null {
  if (!isObject(value)) return null;
  const loopId = str(pick(value, ["loop_id", "loopId", "id"]));
  const state = str(pick(value, ["state"]));
  if (loopId === "" && state === "") return null;
  return {
    loopId,
    state,
    failedIteration: num(pick(value, ["failed_iteration", "failedIteration"])),
    atMs: num(pick(value, ["at_ms", "atMs", "ended_at_ms"])),
    recordRevision: num(pick(value, ["record_revision", "recordRevision"]))
  };
}

function normalizeActiveLoop(value: unknown): ActiveLoop | null {
  if (!isObject(value)) return null;
  const loopId = str(pick(value, ["loop_id", "loopId", "id"]));
  if (loopId === "") return null;
  return {
    loopId,
    iteration: num(pick(value, ["iteration", "current_iteration"])),
    iterations: num(pick(value, ["iterations", "planned_iterations"])),
    failures: num(pick(value, ["failures", "failure_count"])),
    startedAtMs: num(pick(value, ["started_at_ms", "startedAtMs"])),
    state: strOrNull(pick(value, ["state"]))
  };
}

function normalizeOutcome(value: unknown): LoopActionOutcome {
  if (!isObject(value)) return { tool: "", outcome: null, exitCode: null, runId: null, error: null };
  return {
    tool: str(pick(value, ["tool", "name", "tool_name"])),
    outcome: strOrNull(pick(value, ["outcome", "status", "result"])),
    exitCode: num(pick(value, ["exit_code", "exitCode"])),
    runId: strOrNull(pick(value, ["run_id", "runId"])),
    error: strOrNull(pick(value, ["error", "message"]))
  };
}

function normalizeIteration(value: unknown): LoopIteration | null {
  if (!isObject(value)) return null;
  const actionsRaw = pick(value, ["actions", "outcomes"]);
  return {
    iteration: num(pick(value, ["iteration", "index"])),
    startedAtMs: num(pick(value, ["started_at_ms", "startedAtMs"])),
    durationMs: num(pick(value, ["duration_ms", "durationMs"])),
    ok: boolOrNull(value.ok),
    actions: Array.isArray(actionsRaw) ? actionsRaw.map(normalizeOutcome) : [],
    failurePreview: strOrNull(pick(value, ["failure_preview", "failurePreview", "error"]))
  };
}

function normalizeLoop(value: unknown): LoopSummary | null {
  if (!isObject(value)) return null;
  const loopId = str(pick(value, ["loop_id", "loopId", "id"]));
  if (loopId === "") return null;
  const state = str(pick(value, ["state"])) || "unknown";
  const logRaw = pick(value, ["iteration_log", "iterations_log", "iteration_reports", "iterations_detail", "reports", "history", "iterations"]);
  let reports: LoopIteration[] = [];
  if (Array.isArray(logRaw)) {
    reports = logRaw.map(normalizeIteration).filter((report): report is LoopIteration => report !== null);
  } else if (isObject(logRaw) && Array.isArray(logRaw.reports)) {
    reports = logRaw.reports.map(normalizeIteration).filter((report): report is LoopIteration => report !== null);
  }
  // `iterations` is the planned count in start/status/list; a numeric field is read as that.
  const plannedRaw = pick(value, ["iterations", "planned_iterations", "total_iterations"]);
  let iterations: number | null = Array.isArray(plannedRaw) ? null : num(plannedRaw);
  if (isObject(plannedRaw)) iterations = num(pick(plannedRaw, ["planned", "total"]));
  // `loops.list` summaries carry `last_iteration` + `failed_iteration_log` instead of the full
  // `iterations_log`; keep the failed iteration as a report so its failing actions stay visible
  // even when a later iteration succeeded (stop_on_failure: false).
  if (reports.length === 0) {
    const failedLog = normalizeIteration(value.failed_iteration_log);
    if (failedLog !== null) reports = [failedLog];
  }
  let lastIteration = normalizeIteration(value.last_iteration);
  if (lastIteration === null) {
    const topActionsRaw = pick(value, ["last_iteration_actions", "actions", "last_actions"]);
    const failurePreview = strOrNull(pick(value, ["failure_preview", "failurePreview"]));
    if (Array.isArray(topActionsRaw) || failurePreview !== null) {
      lastIteration = {
        iteration: num(pick(value, ["failed_iteration", "iteration", "completed_iterations"])),
        startedAtMs: null,
        durationMs: num(pick(value, ["duration_ms", "last_duration_ms"])),
        ok: state === "ok" ? true : state === "failed" ? false : null,
        actions: Array.isArray(topActionsRaw) ? topActionsRaw.map(normalizeOutcome) : [],
        failurePreview
      };
    }
  }
  let failedIteration = num(pick(value, ["failed_iteration", "failure_iteration"]));
  if (failedIteration === null) {
    const failedReport = [...reports].reverse().find((report) => report.ok === false);
    if (failedReport) failedIteration = failedReport.iteration;
    else if (lastIteration !== null && lastIteration.ok === false) failedIteration = lastIteration.iteration;
  }
  return {
    loopId,
    state,
    recordId: strOrNull(pick(value, ["record_id", "recordId"])),
    recordTitle: strOrNull(pick(value, ["record_title", "recordTitle", "title"])),
    recordRevision: num(pick(value, ["record_revision", "recordRevision"])),
    iterations,
    iteration: num(pick(value, ["iteration", "current_iteration"])),
    completedIterations: num(pick(value, ["completed_iterations", "completedIterations"])),
    failures: num(pick(value, ["failures", "failure_count"])),
    failedIteration,
    lastError: strOrNull(pick(value, ["last_error", "lastError"])),
    startedAtMs: num(pick(value, ["started_at_ms", "startedAtMs"])),
    endedAtMs: num(pick(value, ["ended_at_ms", "endedAtMs"])),
    stopReason: strOrNull(pick(value, ["stop_reason", "stopReason"])),
    stopOnFailure: boolOrNull(pick(value, ["stop_on_failure", "stopOnFailure"])),
    startedBy: actorText(pick(value, ["started_by", "startedBy"])),
    taskId: strOrNull(pick(value, ["task_id", "taskId"])),
    reports,
    lastIteration
  };
}

function actorText(value: unknown): string | null {
  if (typeof value === "string" && value !== "") return value;
  if (isObject(value)) {
    const parts = [str(value.kind), str(value.name)].filter((part) => part !== "");
    return parts.length === 0 ? null : parts.join(" · ");
  }
  return null;
}

export function normalizeRecordSummary(value: unknown): RecordSummary | null {
  if (!isObject(value)) return null;
  const id = str(value.id);
  if (id === "") return null;
  return {
    id,
    title: str(pick(value, ["title"])) || id,
    scenarioPreview: str(pick(value, ["scenario_preview", "scenarioPreview", "scenario"])),
    tags: normalizeTags(value.tags),
    revision: num(value.revision) ?? 1,
    source: str(pick(value, ["source"])) || "ai",
    author: normalizeActor(value.author),
    useCount: num(pick(value, ["use_count", "useCount"])) ?? 0,
    lastUsedAtMs: num(pick(value, ["last_used_at_ms", "lastUsedAtMs"])),
    updatedAtMs: num(pick(value, ["updated_at_ms", "updatedAtMs"])),
    taskId: strOrNull(pick(value, ["task_id", "taskId"])),
    machineId: strOrNull(pick(value, ["machine_id", "machineId"])),
    deleted: value.deleted === true,
    redacted: value.redacted === true,
    hasRepro: value.has_repro === true || value.repro !== undefined || value.hasRepro === true,
    lastLoopState: strOrNull(pick(value, ["last_loop_state", "lastLoopState"])) ?? (isObject(value.last_loop) ? strOrNull(value.last_loop.state) : null),
    lastLoopAtMs: num(pick(value, ["last_loop_at_ms", "lastLoopAtMs"])) ?? (isObject(value.last_loop) ? num(pick(value.last_loop, ["at_ms", "ended_at_ms"])) : null)
  };
}

export function normalizeOperationRecord(value: unknown, outer?: Record<string, unknown>): OperationRecord | null {
  if (!isObject(value)) return null;
  const raw = isObject(value.record) ? value.record : value;
  const wrapper = isObject(value.record) ? value : outer ?? {};
  const id = str(raw.id);
  if (id === "") return null;
  const repro = normalizeRepro(raw.repro);
  const steps = normalizeStringList(raw.steps);
  const lastLoopRaw = pick(raw, ["last_loop", "lastLoop"]) ?? pick(wrapper, ["last_loop", "lastLoop"]);
  const activeLoopRaw = pick(raw, ["active_loop", "activeLoop"]) ?? pick(wrapper, ["active_loop", "activeLoop"]);
  return {
    id,
    revision: num(raw.revision) ?? 1,
    title: str(raw.title),
    scenario: str(raw.scenario),
    steps,
    verification: str(raw.verification),
    notes: str(raw.notes),
    tags: normalizeTags(raw.tags),
    createdAtMs: num(pick(raw, ["created_at_ms", "createdAtMs"])),
    updatedAtMs: num(pick(raw, ["updated_at_ms", "updatedAtMs"])),
    machineId: strOrNull(pick(raw, ["machine_id", "machineId"])),
    taskId: strOrNull(pick(raw, ["task_id", "taskId"])),
    client: normalizeClient(raw.client),
    runIds: normalizeStringList(raw.run_ids),
    source: str(pick(raw, ["source"])) || "ai",
    author: normalizeActor(raw.author),
    updatedBy: normalizeActor(pick(raw, ["updated_by", "updatedBy"])),
    useCount: num(pick(raw, ["use_count", "useCount"])) ?? 0,
    lastUsedAtMs: num(pick(raw, ["last_used_at_ms", "lastUsedAtMs"])),
    redacted: raw.redacted === true,
    deleted: raw.deleted === true,
    repro,
    hasRepro: repro !== null,
    lastLoop: normalizeLastLoop(lastLoopRaw),
    activeLoop: normalizeActiveLoop(activeLoopRaw)
  };
}

/** The usage block `records.list` / `records.search` report, with the design caps as defaults. */
export function normalizeUsage(value: unknown, fallbackCounts?: { activeCount?: number | null; deletedCount?: number | null }): RecordsUsage {
  const usage = isObject(value) ? value : {};
  const fallbackActive = fallbackCounts?.activeCount;
  const fallbackDeleted = fallbackCounts?.deletedCount;
  return {
    activeCount: num(pick(usage, ["active", "active_count", "activeCount"])) ?? fallbackActive ?? null,
    activeBytes: num(pick(usage, ["active_bytes", "activeBytes", "bytes", "used_bytes"])),
    deletedCount: num(pick(usage, ["deleted", "deleted_count", "deletedCount", "trash"])) ?? fallbackDeleted ?? null,
    deletedBytes: num(pick(usage, ["deleted_bytes", "deletedBytes", "trash_bytes"])),
    maxActiveCount: num(pick(usage, ["active_max", "max_active", "activeMax"])) ?? RECORDS_LIMITS.activeCount,
    maxActiveBytes: num(pick(usage, ["active_max_bytes", "max_active_bytes", "activeMaxBytes"])) ?? RECORDS_LIMITS.activeBytes,
    maxDeletedCount: num(pick(usage, ["deleted_max", "max_deleted", "deletedMax"])) ?? RECORDS_LIMITS.deletedCount,
    maxDeletedBytes: num(pick(usage, ["deleted_max_bytes", "max_deleted_bytes", "deletedMaxBytes"])) ?? RECORDS_LIMITS.deletedBytes,
    skippedLines: num(pick(usage, ["skipped_lines", "skippedLines", "skipped", "corrupt_lines", "bad_lines"])) ?? 0,
    compactionFailures: num(pick(usage, ["compaction_failures", "compactionFailures", "compaction_error"])),
    loadError: strOrNull(pick(usage, ["load_error", "loadError"]))
  };
}

export type RecordsPage = {
  records: RecordSummary[];
  total: number | null;
  usage: RecordsUsage;
  skipped: number;
};

function pageRows(parsed: unknown): unknown[] | null {
  if (Array.isArray(parsed)) return parsed;
  if (!isObject(parsed)) return null;
  for (const key of ["records", "items", "results", "summaries", "list"]) {
    if (Array.isArray(parsed[key])) return parsed[key] as unknown[];
  }
  if (isObject(parsed.data)) return pageRows(parsed.data);
  if (isObject(parsed.result)) return pageRows(parsed.result);
  return null;
}

function normalizePage(parsed: unknown, deleted: boolean): RecordsPage {
  const rows = pageRows(parsed);
  if (rows === null) {
    throw new RecordsToolFailure(protocolFailure("records.list", "the machine answered without a records list", JSON.stringify(parsed).slice(0, 4000)));
  }
  const records = rows.map(normalizeRecordSummary).filter((row): row is RecordSummary => row !== null);
  const holder = isObject(parsed) ? parsed : {};
  const usageRaw = isObject(holder.usage) ? holder.usage : holder;
  const usage = normalizeUsage(usageRaw, deleted ? { deletedCount: records.length } : { activeCount: records.length });
  if (usage.skippedLines === 0) {
    const skipped = num(pick(holder, ["skipped", "skipped_lines", "corrupt_lines"]));
    if (skipped !== null) usage.skippedLines = skipped;
  }
  // Merge the usage block in the nested `data`/`result` wrapper when the response is wrapped.
  if (usage.activeCount === null && isObject(holder.data)) {
    const inner = normalizeUsage(holder.data);
    if (inner.activeCount !== null) usage.activeCount = inner.activeCount;
  }
  return {
    records,
    total: num(holder.total),
    usage,
    skipped: usage.skippedLines
  };
}

export function normalizeLoopSummary(value: unknown): LoopSummary | null {
  return normalizeLoop(value);
}

export function normalizeLoopsList(parsed: unknown): LoopList {
  let rows: unknown[] | null = null;
  if (Array.isArray(parsed)) rows = parsed;
  else if (isObject(parsed)) {
    for (const key of ["loops", "items", "results", "list"]) {
      if (Array.isArray(parsed[key])) {
        rows = parsed[key] as unknown[];
        break;
      }
    }
    if (rows === null && isObject(parsed.data)) {
      const inner = parsed.data;
      for (const key of ["loops", "items", "results", "list"]) {
        if (Array.isArray(inner[key])) {
          rows = inner[key] as unknown[];
          break;
        }
      }
    }
  }
  if (rows === null) {
    throw new RecordsToolFailure(protocolFailure("loops.list", "the machine answered without a loop list", JSON.stringify(parsed).slice(0, 4000)));
  }
  const loops = rows.map(normalizeLoop).filter((loop): loop is LoopSummary => loop !== null);
  return { loops, running: loops.find((loop) => isLoopLive(loop.state)) ?? null };
}

export type MutationResult = { id: string; revision: number | null };

function mutationFrom(parsed: unknown, tool: string): MutationResult {
  const holder = isObject(parsed) ? parsed : Array.isArray(parsed) ? (parsed[0] as unknown) : null;
  if (!isObject(holder)) {
    throw new RecordsToolFailure(protocolFailure(tool, "the machine answered without a record id", JSON.stringify(parsed).slice(0, 4000)));
  }
  const inner = isObject(holder.record) ? holder.record : holder;
  const id = str(pick(inner, ["id"])) || str(pick(holder, ["id"]));
  if (id === "") {
    throw new RecordsToolFailure(protocolFailure(tool, "the machine answered without a record id", JSON.stringify(parsed).slice(0, 4000)));
  }
  return { id, revision: num(pick(inner, ["revision"])) ?? num(pick(holder, ["revision"])) };
}

/** Record content as `records.update` arguments (repro is always present so `null` clears it). */
export function updateContentArguments(fields: RecordFields): Record<string, unknown> {
  return recordContentWire(fields);
}

/** Record content as `records.save` arguments (an absent repro is omitted, matching its schema). */
export function saveContentArguments(fields: RecordFields): Record<string, unknown> {
  const content = recordContentWire(fields);
  if (content.repro === null) delete content.repro;
  return content;
}

// ── the client ───────────────────────────────────────────────────────────────────────────────

export type RecordsApi = {
  list(args?: { limit?: number; deleted?: boolean; tag?: string }): Promise<RecordsPage>;
  search(args: { query?: string; tags?: string[]; deleted?: boolean; limit?: number; taskId?: string }): Promise<RecordsPage>;
  get(id: string): Promise<OperationRecord>;
  /** `taskId` links the record to a task; an empty or absent value sends no `task_id`. */
  save(fields: RecordFields, key?: string, taskId?: string): Promise<MutationResult & { saved: boolean }>;
  update(id: string, revision: number, fields: RecordFields): Promise<MutationResult>;
  remove(id: string, revision: number): Promise<MutationResult>;
  restore(id: string, revision: number): Promise<MutationResult>;
  purge(id: string): Promise<{ id: string }>;
  loops: {
    start(args: {
      recordId: string;
      iterations?: number;
      intervalMs?: number;
      stopOnFailure?: boolean;
      maxDurationMs?: number;
      dryRun?: boolean;
      key?: string;
    }): Promise<LoopSummary>;
    status(loopId: string, waitMs?: number): Promise<LoopSummary>;
    stop(loopId: string): Promise<LoopSummary>;
    list(limit?: number): Promise<LoopList>;
  };
};

async function toolText(grant: Grant, call: RecordsToolInvoker, name: string, args: Record<string, unknown>): Promise<unknown> {
  let text: string;
  try {
    text = await call(grant, name, args);
  } catch (cause) {
    throw new RecordsToolFailure(failureFrom(cause));
  }
  return parseToolText(text, name);
}

/**
 * Build the records client over one grant. `call` defaults to the page's real `callTool`; tests and
 * the workbench pass an injected caller with the same signature.
 */
export function createRecordsApi(grant: Grant, call: RecordsToolInvoker = callTool): RecordsApi {
  return {
    async list(args = {}) {
      const wire: Record<string, unknown> = { limit: args.limit ?? 50 };
      if (args.deleted === true) wire.deleted = true;
      if (args.tag !== undefined && args.tag !== "") wire.tag = args.tag;
      const parsed = await toolText(grant, call, "records.list", wire);
      return normalizePage(parsed, args.deleted === true);
    },
    async search(args) {
      const wire: Record<string, unknown> = { limit: args.limit ?? 50 };
      if (args.query !== undefined && args.query.trim() !== "") wire.query = args.query.trim();
      if (args.tags !== undefined && args.tags.length > 0) wire.tags = args.tags;
      if (args.taskId !== undefined && args.taskId !== "") wire.task_id = args.taskId;
      if (args.deleted === true) wire.deleted = true;
      const parsed = await toolText(grant, call, "records.search", wire);
      return normalizePage(parsed, args.deleted === true);
    },
    async get(id) {
      const parsed = await toolText(grant, call, "records.get", { id });
      const outer = isObject(parsed) ? parsed : undefined;
      const record = normalizeOperationRecord(parsed, outer);
      if (record === null) {
        throw new RecordsToolFailure(protocolFailure("records.get", "the machine answered without a record", JSON.stringify(parsed).slice(0, 4000)));
      }
      return record;
    },
    async save(fields, key, taskId) {
      const wire = saveContentArguments(fields);
      if (key !== undefined && key !== "") wire.key = key;
      if (taskId !== undefined && taskId !== "") wire.task_id = taskId;
      const parsed = await toolText(grant, call, "records.save", wire);
      const holder = isObject(parsed) ? parsed : {};
      const result = mutationFrom(parsed, "records.save");
      return { ...result, saved: holder.saved !== false };
    },
    async update(id, revision, fields) {
      const wire: Record<string, unknown> = { id, revision, ...updateContentArguments(fields) };
      const parsed = await toolText(grant, call, "records.update", wire);
      return mutationFrom(parsed, "records.update");
    },
    async remove(id, revision) {
      const parsed = await toolText(grant, call, "records.delete", { id, revision });
      return mutationFrom(parsed, "records.delete");
    },
    async restore(id, revision) {
      const parsed = await toolText(grant, call, "records.restore", { id, revision });
      return mutationFrom(parsed, "records.restore");
    },
    async purge(id) {
      const parsed = await toolText(grant, call, "records.manage", { id, op: "purge" });
      const result = mutationFrom(parsed, "records.manage");
      return { id: result.id };
    },
    loops: {
      async start(args) {
        const wire: Record<string, unknown> = { record_id: args.recordId };
        if (args.iterations !== undefined) wire.iterations = args.iterations;
        if (args.intervalMs !== undefined) wire.interval_ms = args.intervalMs;
        if (args.stopOnFailure !== undefined) wire.stop_on_failure = args.stopOnFailure;
        if (args.maxDurationMs !== undefined) wire.max_duration_ms = args.maxDurationMs;
        if (args.dryRun !== undefined) wire.dry_run = args.dryRun;
        if (args.key !== undefined && args.key !== "") wire.key = args.key;
        const parsed = await toolText(grant, call, "loops.start", wire);
        const loop = normalizeLoop(parsed);
        if (loop === null) {
          throw new RecordsToolFailure(protocolFailure("loops.start", "the machine answered without a loop", JSON.stringify(parsed).slice(0, 4000)));
        }
        return loop;
      },
      async status(loopId, waitMs = 0) {
        const parsed = await toolText(grant, call, "loops.status", { loop_id: loopId, wait_ms: waitMs });
        const loop = normalizeLoop(parsed);
        if (loop === null) {
          throw new RecordsToolFailure(protocolFailure("loops.status", "the machine answered without a loop", JSON.stringify(parsed).slice(0, 4000)));
        }
        return loop;
      },
      async stop(loopId) {
        const parsed = await toolText(grant, call, "loops.stop", { loop_id: loopId });
        const loop = normalizeLoop(parsed);
        if (loop === null) {
          throw new RecordsToolFailure(protocolFailure("loops.stop", "the machine answered without a loop", JSON.stringify(parsed).slice(0, 4000)));
        }
        return loop;
      },
      async list(limit = 50) {
        const parsed = await toolText(grant, call, "loops.list", { limit });
        return normalizeLoopsList(parsed);
      }
    }
  };
}

// ── error mapping: real cause + concrete next step ────────────────────────────────────────────

export type RecordsFailureCopy = {
  /** The visible cause sentence (known codes are localized; unknown codes keep the machine's words). */
  text: string;
  /** The concrete next step, always visible beside the cause. */
  next: string;
  /** The machine's raw sentence for the disclosure block, or null when the visible text is already it. */
  raw: string | null;
  code: string | null;
  field: string | null;
  /** The current revision a `record_conflict` named, when it sent one. */
  latestRevision: number | null;
  detail: Record<string, unknown>;
};

function withField(text: string, field: string | null, tr: Tr): string {
  if (field === null || field === "") return text;
  return `${text}${tr(`（字段：${field}）`, ` (field: ${field})`)}`;
}

/** Turn a normalized refusal into the visible cause and the next step the operator/AI should take. */
export function failureCopy(failure: RecordsFailure, tr: Tr): RecordsFailureCopy {
  const base = {
    code: failure.code,
    field: failure.field,
    detail: failure.detail,
    latestRevision: num(failure.detail.current_revision) ?? num(failure.detail.revision)
  };
  const rawOf = (text: string): string | null => {
    const raw = failure.message.trim();
    if (raw === "" || raw === text || failure.kind === "protocol") return null;
    return raw;
  };
  switch (failure.code) {
    case "record_invalid": {
      const text = withField(tr("档案内容未通过校验", "The record content failed validation"), failure.field, tr);
      return {
        ...base,
        text,
        next: tr("按上面的字段提示修改（必填、长度、步骤 1–20 条、单条不超过 16 KiB）后重试；这次没有写入任何内容。", "Fix the named field (required, length, 1–20 steps, at most 16 KiB) and retry; nothing was written."),
        raw: rawOf(text)
      };
    }
    case "record_not_found": {
      const text = tr("未找到这条操作档案（可能已被永久删除或自动清理）。", "This operation record was not found (it may have been purged or auto-cleaned).");
      return {
        ...base,
        text,
        next: tr("刷新列表；若列表里也没有，它已不在本机，请从列表另选一条。", "Refresh the list; if it is gone there too, pick another record from the list."),
        raw: rawOf(text)
      };
    }
    case "record_conflict": {
      const latest = base.latestRevision;
      const text =
        latest !== null
          ? tr(`档案已被更新，你的修改没有保存（最新 revision 为 ${latest}）。`, `The record changed and your edit was not saved (current revision is ${latest}).`)
          : tr("档案已被更新，你的修改没有保存（revision 已过期）。", "The record changed and your edit was not saved (stale revision).");
      return {
        ...base,
        text,
        next: tr("载入最新版本（revision 见上），核对差异后再保存；不会静默覆盖。", "Load the latest revision (named above), compare, then save again; nothing was overwritten silently."),
        raw: rawOf(text)
      };
    }
    case "record_key_conflict": {
      const text = tr("相同的幂等 key 已用于不同内容的档案。", "This idempotency key was already used for different content.");
      return {
        ...base,
        text,
        next: tr("换一个新的 key，或原样重发已保存的内容。", "Use a new key, or resend the identical content."),
        raw: rawOf(text)
      };
    }
    case "records_full": {
      const recycle = strOrNull(failure.detail.bucket) !== null && String(failure.detail.bucket).toLowerCase().includes("recycle");
      const text = recycle
        ? tr("回收站已满（200 条或 8 MiB）。", "The recycle bin is full (200 records or 8 MiB).")
        : tr("活跃档案已满（5,000 条或 64 MiB）。", "Active records are full (5,000 records or 64 MiB).");
      return {
        ...base,
        text,
        next: recycle
          ? tr("恢复或永久删除回收站里的旧档案；回收站会自动清理最旧的已删除档案。", "Restore or permanently delete old recycle-bin records; the bin also auto-cleans the oldest deleted ones.")
          : tr("先删除旧的/低价值档案（移入回收站，自动清理最旧项）释放额度，再重试保存；回收站不占活跃额度。", "Delete old or low-value records (they move to the recycle bin, which auto-cleans) to free active space, then retry; the recycle bin does not count against active space."),
        raw: rawOf(text)
      };
    }
    case "records_unwritable": {
      const text = tr("档案文件写入失败，本次改动没有保存。", "The records file could not be written; this change was not saved.");
      return {
        ...base,
        text,
        next: tr("检查数据目录（data/records.jsonl）的权限与磁盘空间，然后重试。", "Check the data directory's permissions and free disk space (data/records.jsonl), then retry."),
        raw: rawOf(text)
      };
    }
    case "record_state": {
      const text = tr("档案当前状态不允许这个操作（例如永久删除活跃档案，或修改已删除档案）。", "The record's current state does not allow this action (for example purging an active record or editing a deleted one).");
      return {
        ...base,
        text,
        next: tr("先删除（移入回收站）再永久删除；已删除的档案先恢复再修改。", "Move the record to the recycle bin before purging it; restore a deleted record before editing it."),
        raw: rawOf(text)
      };
    }
    case "task_required": {
      const text = tr("这个操作需要运行中的 AI 任务。", "This operation needs a running AI task.");
      return {
        ...base,
        text,
        next: tr("本机页面操作不受此限制；若由 AI 调用，请先 task.begin 再重试。", "Page actions are not limited by this; for an AI call, start a task with task.begin and retry."),
        raw: rawOf(text)
      };
    }
    case "loop_not_ready": {
      const text = tr("这条档案还没有可运行的复现动作（repro.actions），或者它已被删除。", "This record has no runnable repro actions (repro.actions), or it is deleted.");
      return {
        ...base,
        text,
        next: tr("在档案里保存有效的 repro 动作（工作目录 + 1–20 个动作），并确认档案处于活跃状态。", "Save valid repro actions on the record (workspace root + 1–20 actions) and make sure the record is active."),
        raw: rawOf(text)
      };
    }
    case "loop_tool_denied": {
      const text = tr("循环里的某个工具当前不允许使用（不在循环白名单、当前凭据无该工具权限，或该工具需要逐次审批）。", "A loop action's tool is not currently allowed (not on the loop whitelist, not allowed to this holder, or it needs a per-call decision).");
      return {
        ...base,
        text,
        next: tr("换用已允许的工具，或调整现有工具权限/策略后重试；这是工具权限边界。", "Use an allowed tool, or adjust the existing tool permissions/policy and retry; this is a tool-permission boundary."),
        raw: rawOf(text)
      };
    }
    case "loop_limit": {
      const text = tr("循环超出限制（已有运行中的循环、迭代/时长越界，或并发超限）。", "The loop hit a limit (a loop is already running, iterations/duration out of range, or too many concurrent loops).");
      return {
        ...base,
        text,
        next: tr("等当前循环结束再启动，或把迭代次数/时长调到上限内（≤1000 次、≤8 小时）。", "Wait for the current loop to finish, or bring iterations/duration inside the caps (≤1,000 iterations, ≤8 hours)."),
        raw: rawOf(text)
      };
    }
    case "loop_not_found": {
      const text = tr("找不到这次循环记录。", "This loop was not found.");
      return {
        ...base,
        text,
        next: tr("刷新循环列表；只保留最近 50 次循环，更早的已被淘汰。", "Refresh the loop list; only the newest 50 loops are kept, older ones are evicted."),
        raw: rawOf(text)
      };
    }
    case "loop_invalid": {
      const text = withField(tr("循环参数未通过校验", "The loop arguments failed validation"), failure.field, tr);
      return {
        ...base,
        text,
        next: tr("按工具 schema 修正循环参数后重试。", "Fix the loop arguments against the tool schema and retry."),
        raw: rawOf(text)
      };
    }
    case null: {
      if (failure.kind === "protocol") {
        const text = tr("机器返回了无法识别的内容，本次操作没有确认成功。", "The machine answered in an unexpected shape; this operation is not confirmed.");
        const raw = failure.raw.trim();
        return {
          ...base,
          text,
          next: tr("重试；若持续出现，确认设备版本包含操作档案能力。", "Retry; if it keeps happening, check that the device version includes operation records."),
          raw: raw === "" ? null : raw.slice(0, 400)
        };
      }
      // Transport or unknown: keep the machine's own words as the visible cause.
      const original = failure.message.trim() || failure.raw.trim();
      const text = original === "" ? tr("操作没有完成，机器没有给出原因。", "The operation did not complete and the machine gave no reason.") : original;
      return {
        ...base,
        text,
        next:
          failure.next ??
          (failure.kind === "transport"
            ? tr("确认本机服务仍在运行后重试；若刚才的操作可能已经执行，先刷新再决定是否重复提交。", "Confirm the local service is still running and retry; if the action may already have run, refresh before repeating it.")
            : tr("重试；若仍失败，请带上下面的原始回答排查。", "Retry; if it still fails, investigate with the machine's original answer below.")),
        raw: original === text ? null : original
      };
    }
    default: {
      // Unknown code: keep the machine's message and next step as-is.
      const text = failure.message.trim() || failure.raw.trim() || tr("操作失败。", "The operation failed.");
      return {
        ...base,
        text,
        next: failure.next ?? tr("重试；若仍失败，请带上下面的原始回答排查。", "Retry; if it still fails, investigate with the machine's original answer below."),
        raw: rawOf(text)
      };
    }
  }
}

/** Convenience: the normalized failure from any thrown value, for callers that hold a catch. */
export function recordsFailureFrom(cause: unknown): RecordsFailure {
  return failureFrom(cause);
}

export { EMPTY_USAGE };
