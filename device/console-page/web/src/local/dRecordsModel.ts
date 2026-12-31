/**
 * Pure model for the operation-records page: the record and loop shapes the page draws, the
 * client-side list filter/order rules, display formatting, the create/edit form validation and
 * the Markdown copy text. Nothing here touches the network or React, so every rule is testable
 * on its own and the component only wires state to these functions.
 *
 * The wire shape follows the records capability (`device/core/src/capabilities/records.rs` and
 * `device/device/src/capabilities/records/`): a summary carries a scenario preview and the derived
 * `last_loop_state`; a full record adds content, provenance and `last_loop` / `active_loop`.
 */
import type { Locale } from "./locale";

export type Tr = (zh: string, en: string) => string;

/** Caps from the design: active 5,000 records / 64 MiB, recycle bin 200 records / 8 MiB. */
export const RECORDS_LIMITS = {
  activeCount: 5_000,
  activeBytes: 64 * 1024 * 1024,
  deletedCount: 200,
  deletedBytes: 8 * 1024 * 1024,
  titleChars: 120,
  scenarioChars: 1_000,
  stepsMax: 20,
  stepChars: 500,
  verificationChars: 1_000,
  notesChars: 1_000,
  tagsMax: 16,
  tagChars: 64,
  recordBytes: 16 * 1024,
  reproActionsMax: 20
} as const;

export type RecordActor = { kind: string; name: string };
export type RecordClient = { name: string; version: string | null };

export type ReproExpect = {
  exit_code?: number;
  output_matches?: string;
  output_not_matches?: string;
  ok?: boolean;
};

export type ReproAction = {
  tool: string;
  arguments: Record<string, unknown>;
  expect: ReproExpect | null;
};

export type Repro = {
  workspaceRoot: string;
  actions: ReproAction[];
};

export type LastLoopState = "ok" | "failed" | "stopped" | "interrupted";

export type LastLoop = {
  loopId: string;
  state: string;
  failedIteration: number | null;
  atMs: number | null;
  recordRevision: number | null;
};

export type ActiveLoop = {
  loopId: string;
  iteration: number | null;
  iterations: number | null;
  failures: number | null;
  startedAtMs: number | null;
  state: string | null;
};

/** One complete record, as `records.get` answers it. */
export type OperationRecord = {
  id: string;
  revision: number;
  title: string;
  scenario: string;
  steps: string[];
  verification: string;
  notes: string;
  tags: string[];
  createdAtMs: number | null;
  updatedAtMs: number | null;
  machineId: string | null;
  taskId: string | null;
  client: RecordClient | null;
  runIds: string[];
  source: string;
  author: RecordActor | null;
  updatedBy: RecordActor | null;
  useCount: number;
  lastUsedAtMs: number | null;
  redacted: boolean;
  deleted: boolean;
  repro: Repro | null;
  hasRepro: boolean;
  lastLoop: LastLoop | null;
  activeLoop: ActiveLoop | null;
};

/** One row of `records.list` / `records.search`. */
export type RecordSummary = {
  id: string;
  title: string;
  scenarioPreview: string;
  tags: string[];
  revision: number;
  source: string;
  author: RecordActor | null;
  useCount: number;
  lastUsedAtMs: number | null;
  updatedAtMs: number | null;
  taskId: string | null;
  machineId: string | null;
  deleted: boolean;
  redacted: boolean;
  hasRepro: boolean;
  lastLoopState: string | null;
  lastLoopAtMs: number | null;
};

export type RecordsUsage = {
  activeCount: number | null;
  activeBytes: number | null;
  deletedCount: number | null;
  deletedBytes: number | null;
  maxActiveCount: number;
  maxActiveBytes: number;
  maxDeletedCount: number;
  maxDeletedBytes: number;
  skippedLines: number;
  compactionFailures: number | null;
  loadError: string | null;
};

export const EMPTY_USAGE: RecordsUsage = {
  activeCount: null,
  activeBytes: null,
  deletedCount: null,
  deletedBytes: null,
  maxActiveCount: RECORDS_LIMITS.activeCount,
  maxActiveBytes: RECORDS_LIMITS.activeBytes,
  maxDeletedCount: RECORDS_LIMITS.deletedCount,
  maxDeletedBytes: RECORDS_LIMITS.deletedBytes,
  skippedLines: 0,
  compactionFailures: null,
  loadError: null
};

export type LoopActionOutcome = {
  tool: string;
  outcome: string | null;
  exitCode: number | null;
  runId: string | null;
  error: string | null;
};

export type LoopIteration = {
  iteration: number | null;
  startedAtMs: number | null;
  durationMs: number | null;
  ok: boolean | null;
  actions: LoopActionOutcome[];
  failurePreview: string | null;
};

export type LoopSummary = {
  loopId: string;
  state: string;
  recordId: string | null;
  recordTitle: string | null;
  recordRevision: number | null;
  /** Planned iteration count when the loop was started. */
  iterations: number | null;
  /** Current iteration while running. */
  iteration: number | null;
  completedIterations: number | null;
  failures: number | null;
  failedIteration: number | null;
  lastError: string | null;
  startedAtMs: number | null;
  endedAtMs: number | null;
  stopReason: string | null;
  stopOnFailure: boolean | null;
  startedBy: string | null;
  taskId: string | null;
  reports: LoopIteration[];
  lastIteration: LoopIteration | null;
};

export type LoopList = {
  loops: LoopSummary[];
  running: LoopSummary | null;
};

export type RecordStatusFilter = "all" | "failed" | "deleted";
export type RecordSort = "recent" | "most_used";

export type RecordFilter = {
  query: string;
  status: RecordStatusFilter;
  tags: readonly string[];
};

export type RecordFieldKey = "title" | "scenario" | "steps" | "verification" | "notes" | "tags" | "repro" | "form";
export type RecordFormErrors = Partial<Record<RecordFieldKey, string>>;

/** The editable form text, before validation turns it into content fields. */
export type RecordFormValues = {
  title: string;
  scenario: string;
  stepsText: string;
  verification: string;
  notes: string;
  tagsText: string;
  reproWorkspaceRoot: string;
  reproActionsText: string;
};

/** Validated record content, ready to send as `records.save` / `records.update` arguments. */
export type RecordFields = {
  title: string;
  scenario: string;
  steps: string[];
  verification: string;
  notes: string;
  tags: string[];
  repro: Repro | null;
};

export type RecordValidation = {
  ok: boolean;
  errors: RecordFormErrors;
  fields: RecordFields | null;
};

/** Which validation key each text-form field clears/owns. */
export const FORM_FIELD_TO_ERROR: Record<keyof RecordFormValues, RecordFieldKey> = {
  title: "title",
  scenario: "scenario",
  stepsText: "steps",
  verification: "verification",
  notes: "notes",
  tagsText: "tags",
  reproWorkspaceRoot: "repro",
  reproActionsText: "repro"
};

export function emptyRecordForm(): RecordFormValues {
  return {
    title: "",
    scenario: "",
    stepsText: "",
    verification: "",
    notes: "",
    tagsText: "",
    reproWorkspaceRoot: "",
    reproActionsText: ""
  };
}

/** The JSON the `repro` textarea edits: the actions array (the workspace root has its own field). */
export function reproToText(repro: Repro | null): string {
  if (repro === null || repro.actions.length === 0) return "";
  return JSON.stringify(
    repro.actions.map((action) => ({
      tool: action.tool,
      arguments: action.arguments,
      ...(action.expect === null ? {} : { expect: action.expect })
    })),
    null,
    2
  );
}

export function recordToForm(record: OperationRecord): RecordFormValues {
  return {
    title: record.title,
    scenario: record.scenario,
    stepsText: record.steps.join("\n"),
    verification: record.verification,
    notes: record.notes,
    tagsText: record.tags.join(", "),
    reproWorkspaceRoot: record.repro?.workspaceRoot ?? "",
    reproActionsText: reproToText(record.repro)
  };
}

/** Prefill for the optional workbench "save as operation record" form. */
export function prefillRecordForm(input: {
  title?: string;
  scenario?: string;
  steps?: readonly string[];
  verification?: string;
  notes?: string;
  tags?: readonly string[];
}): RecordFormValues {
  return {
    ...emptyRecordForm(),
    title: input.title ?? "",
    scenario: input.scenario ?? "",
    stepsText: (input.steps ?? []).join("\n"),
    verification: input.verification ?? "",
    notes: input.notes ?? "",
    tagsText: (input.tags ?? []).join(", ")
  };
}

/** Split the tags textarea into trimmed, de-duplicated tags (case-insensitive). */
export function parseTagInput(text: string): string[] {
  const seen = new Set<string>();
  const tags: string[] = [];
  for (const part of text.split(/[,，\n]/)) {
    const tag = part.trim();
    if (tag === "") continue;
    const key = tag.toLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    tags.push(tag);
  }
  return tags;
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function parseReproInput(workspaceRootText: string, actionsText: string, tr: Tr): { repro: Repro | null; error: string | null } {
  const fieldRoot = workspaceRootText.trim();
  const text = actionsText.trim();
  if (text === "") {
    if (fieldRoot !== "") {
      return { repro: null, error: tr("请填写复现动作（JSON 数组）；不需要复现就清空工作目录。", "Add repro actions (a JSON array), or clear the workspace root to remove the repro.") };
    }
    return { repro: null, error: null };
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    return { repro: null, error: tr("复现动作不是合法 JSON：请填写动作数组，例如 [{\"tool\":\"runs.exec\",\"arguments\":{…}}]。", "The repro actions are not valid JSON: enter an array such as [{\"tool\":\"runs.exec\",\"arguments\":{…}}].") };
  }
  // Accept the array itself (the textarea's shape) and, for a pasted repro block, `{workspace_root, actions}`.
  const pasted = isPlainObject(parsed) && Array.isArray(parsed.actions) ? parsed : null;
  const rawActions: unknown[] | null = Array.isArray(parsed) ? parsed : pasted !== null ? (pasted.actions as unknown[]) : null;
  if (rawActions === null) {
    return { repro: null, error: tr("复现动作必须是 JSON 数组（1–20 个动作）。", "Repro actions must be a JSON array of 1–20 actions.") };
  }
  const pastedRoot = pasted !== null && typeof pasted.workspace_root === "string" ? pasted.workspace_root.trim() : "";
  const workspaceRoot = fieldRoot !== "" ? fieldRoot : pastedRoot;
  if (workspaceRoot === "") {
    return { repro: null, error: tr("请填写工作目录（workspace_root），动作里的路径必须位于其中。", "Add a workspace root; every action path must stay inside it.") };
  }
  if (rawActions.length < 1 || rawActions.length > RECORDS_LIMITS.reproActionsMax) {
    return {
      repro: null,
      error: tr(`复现动作需要 1–${RECORDS_LIMITS.reproActionsMax} 个（当前 ${rawActions.length} 个）。`, `Repro actions must be 1–${RECORDS_LIMITS.reproActionsMax} (currently ${rawActions.length}).`)
    };
  }
  const actions: ReproAction[] = [];
  for (let index = 0; index < rawActions.length; index += 1) {
    const raw = rawActions[index];
    const at = index + 1;
    if (!isPlainObject(raw)) {
      return { repro: null, error: tr(`第 ${at} 个动作必须是对象 {tool, arguments, expect?}。`, `Action ${at} must be an object {tool, arguments, expect?}.`) };
    }
    if (typeof raw.tool !== "string" || raw.tool.trim() === "") {
      return { repro: null, error: tr(`第 ${at} 个动作缺少工具名 tool。`, `Action ${at} needs a tool name.`) };
    }
    if (!isPlainObject(raw.arguments)) {
      return { repro: null, error: tr(`第 ${at} 个动作的 arguments 必须是对象。`, `Action ${at}'s arguments must be an object.`) };
    }
    let expect: ReproExpect | null = null;
    if (raw.expect !== undefined && raw.expect !== null) {
      if (!isPlainObject(raw.expect)) {
        return { repro: null, error: tr(`第 ${at} 个动作的 expect 必须是对象。`, `Action ${at}'s expect must be an object.`) };
      }
      const allowed = new Set(["exit_code", "output_matches", "output_not_matches", "ok"]);
      for (const key of Object.keys(raw.expect)) {
        if (!allowed.has(key)) {
          return { repro: null, error: tr(`第 ${at} 个动作的 expect 不支持字段 ${key}（可用：exit_code、output_matches、output_not_matches、ok）。`, `Action ${at}'s expect does not take ${key} (allowed: exit_code, output_matches, output_not_matches, ok).`) };
        }
      }
      const value: ReproExpect = {};
      if (raw.expect.exit_code !== undefined) {
        if (typeof raw.expect.exit_code !== "number" || !Number.isInteger(raw.expect.exit_code)) {
          return { repro: null, error: tr(`第 ${at} 个动作的 expect.exit_code 必须是整数。`, `Action ${at}'s expect.exit_code must be an integer.`) };
        }
        value.exit_code = raw.expect.exit_code;
      }
      if (raw.expect.output_matches !== undefined) {
        if (typeof raw.expect.output_matches !== "string") {
          return { repro: null, error: tr(`第 ${at} 个动作的 expect.output_matches 必须是字符串（正则）。`, `Action ${at}'s expect.output_matches must be a regex string.`) };
        }
        value.output_matches = raw.expect.output_matches;
      }
      if (raw.expect.output_not_matches !== undefined) {
        if (typeof raw.expect.output_not_matches !== "string") {
          return { repro: null, error: tr(`第 ${at} 个动作的 expect.output_not_matches 必须是字符串（正则）。`, `Action ${at}'s expect.output_not_matches must be a regex string.`) };
        }
        value.output_not_matches = raw.expect.output_not_matches;
      }
      if (raw.expect.ok !== undefined) {
        if (raw.expect.ok !== true) {
          return { repro: null, error: tr(`第 ${at} 个动作的 expect.ok 只能是 true（或省略）。`, `Action ${at}'s expect.ok can only be true (or omitted).`) };
        }
        value.ok = true;
      }
      expect = Object.keys(value).length === 0 ? null : value;
    }
    actions.push({ tool: raw.tool.trim(), arguments: raw.arguments as Record<string, unknown>, expect });
  }
  return { repro: { workspaceRoot, actions }, error: null };
}

/** Validate the form text into record content, naming each failing field with its measured value. */
export function validateRecordForm(form: RecordFormValues, tr: Tr): RecordValidation {
  const errors: RecordFormErrors = {};
  const title = form.title.trim();
  if (title === "") errors.title = tr("标题必填（1–120 字符，单行）。", "Title is required (1–120 characters, one line).");
  else if (title.length > RECORDS_LIMITS.titleChars) errors.title = tr(`标题最多 ${RECORDS_LIMITS.titleChars} 字符（当前 ${title.length}）。`, `Title is at most ${RECORDS_LIMITS.titleChars} characters (currently ${title.length}).`);
  else if (/[\r\n]/.test(title)) errors.title = tr("标题必须是一行。", "The title must be a single line.");

  const scenario = form.scenario.trim();
  if (scenario === "") errors.scenario = tr("场景必填（1–1000 字符）：什么时候用、症状或触发条件。", "Scenario is required (1–1,000 characters): when to use it, the symptom or trigger.");
  else if (scenario.length > RECORDS_LIMITS.scenarioChars) errors.scenario = tr(`场景最多 ${RECORDS_LIMITS.scenarioChars} 字符（当前 ${scenario.length}）。`, `Scenario is at most ${RECORDS_LIMITS.scenarioChars} characters (currently ${scenario.length}).`);

  const steps = form.stepsText
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line !== "");
  if (steps.length === 0) errors.steps = tr("至少写 1 条步骤（每行一条，1–20 条）。", "Write at least one step (one per line, 1–20 steps).");
  else if (steps.length > RECORDS_LIMITS.stepsMax) errors.steps = tr(`最多 ${RECORDS_LIMITS.stepsMax} 条步骤（当前 ${steps.length} 条）。`, `At most ${RECORDS_LIMITS.stepsMax} steps (currently ${steps.length}).`);
  else {
    const tooLong = steps.findIndex((step) => step.length > RECORDS_LIMITS.stepChars);
    if (tooLong >= 0) {
      errors.steps = tr(`第 ${tooLong + 1} 条步骤超过 ${RECORDS_LIMITS.stepChars} 字符（当前 ${steps[tooLong]!.length}）。`, `Step ${tooLong + 1} is longer than ${RECORDS_LIMITS.stepChars} characters (currently ${steps[tooLong]!.length}).`);
    }
  }

  const verification = form.verification.trim();
  if (verification.length > RECORDS_LIMITS.verificationChars) {
    errors.verification = tr(`验证最多 ${RECORDS_LIMITS.verificationChars} 字符（当前 ${verification.length}）。`, `Verification is at most ${RECORDS_LIMITS.verificationChars} characters (currently ${verification.length}).`);
  }
  const notes = form.notes.trim();
  if (notes.length > RECORDS_LIMITS.notesChars) {
    errors.notes = tr(`注意最多 ${RECORDS_LIMITS.notesChars} 字符（当前 ${notes.length}）。`, `Notes are at most ${RECORDS_LIMITS.notesChars} characters (currently ${notes.length}).`);
  }

  const tags = parseTagInput(form.tagsText);
  if (tags.length > RECORDS_LIMITS.tagsMax) {
    errors.tags = tr(`最多 ${RECORDS_LIMITS.tagsMax} 个标签（当前 ${tags.length} 个）。`, `At most ${RECORDS_LIMITS.tagsMax} tags (currently ${tags.length}).`);
  } else {
    const tooLong = tags.find((tag) => tag.length > RECORDS_LIMITS.tagChars);
    if (tooLong !== undefined) {
      errors.tags = tr(`标签「${tooLong.slice(0, 24)}…」超过 ${RECORDS_LIMITS.tagChars} 字符（当前 ${tooLong.length}）。`, `Tag "${tooLong.slice(0, 24)}…" is longer than ${RECORDS_LIMITS.tagChars} characters (currently ${tooLong.length}).`);
    }
  }

  const repro = parseReproInput(form.reproWorkspaceRoot, form.reproActionsText, tr);
  if (repro.error !== null) errors.repro = repro.error;

  const fields: RecordFields = {
    title,
    scenario,
    steps,
    verification,
    notes,
    tags,
    repro: repro.repro
  };

  // A single record is capped at 16 KiB; measure the serialized content like the device does.
  const bytes = new TextEncoder().encode(JSON.stringify(recordContentWire(fields))).length;
  if (bytes > RECORDS_LIMITS.recordBytes) {
    errors.form = tr(`单条档案超过 16 KiB（当前 ${(bytes / 1024).toFixed(1)} KiB）；请精简步骤、注意点或复现动作。`, `The record is over 16 KiB (currently ${(bytes / 1024).toFixed(1)} KiB); shorten the steps, notes or repro actions.`);
  }

  const ok = Object.keys(errors).length === 0;
  return { ok, errors, fields: ok ? fields : null };
}

/** The content fields in wire casing, for `records.save` / `records.update`. */
export function recordContentWire(fields: RecordFields): Record<string, unknown> {
  return {
    title: fields.title,
    scenario: fields.scenario,
    steps: fields.steps,
    verification: fields.verification,
    notes: fields.notes,
    tags: fields.tags,
    repro:
      fields.repro === null
        ? null
        : {
            workspace_root: fields.repro.workspaceRoot,
            actions: fields.repro.actions.map((action) => ({
              tool: action.tool,
              arguments: action.arguments,
              ...(action.expect === null ? {} : { expect: action.expect })
            }))
          }
  };
}

// ── list filtering and ordering ───────────────────────────────────────────────────────────────

export function normalizeQuery(query: string): string {
  return query.trim().toLowerCase();
}

function countOccurrences(haystack: string, needle: string): number {
  if (needle === "" || haystack === "") return 0;
  let count = 0;
  let at = haystack.indexOf(needle);
  while (at >= 0) {
    count += 1;
    at = haystack.indexOf(needle, at + needle.length);
  }
  return count;
}

/**
 * Relevance over the summary's own text. A query matches case-insensitively across the title, the
 * scenario preview, the tags and any full-text field a caller attached; the weighted score only
 * orders results, and evidence/use/recency break ties (design §3.3).
 */
export function relevanceScore(record: RecordSummary, query: string): number {
  const needle = normalizeQuery(query);
  if (needle === "") return 0;
  let score = 0;
  score += 8 * countOccurrences(record.title.toLowerCase(), needle);
  score += 4 * record.tags.reduce((sum, tag) => sum + countOccurrences(tag.toLowerCase(), needle), 0);
  score += 2 * countOccurrences(record.scenarioPreview.toLowerCase(), needle);
  return score;
}

export function matchesQuery(record: RecordSummary, query: string): boolean {
  if (normalizeQuery(query) === "") return true;
  return relevanceScore(record, query) > 0;
}

export function matchesTags(record: RecordSummary, tags: readonly string[]): boolean {
  if (tags.length === 0) return true;
  const own = new Set(record.tags.map((tag) => tag.toLowerCase()));
  return tags.every((tag) => own.has(tag.toLowerCase()));
}

export function filterRecords(records: readonly RecordSummary[], filter: RecordFilter): RecordSummary[] {
  return records.filter((record) => {
    if (filter.status === "all" && record.deleted) return false;
    if (filter.status === "failed" && (record.deleted || record.lastLoopState !== "failed")) return false;
    if (filter.status === "deleted" && !record.deleted) return false;
    if (!matchesTags(record, filter.tags)) return false;
    return matchesQuery(record, filter.query);
  });
}

function byRecent(a: RecordSummary, b: RecordSummary): number {
  return (b.updatedAtMs ?? 0) - (a.updatedAtMs ?? 0) || a.id.localeCompare(b.id);
}

function byMostUsed(a: RecordSummary, b: RecordSummary): number {
  return b.useCount - a.useCount || byRecent(a, b);
}

/**
 * Design §3.3 ordering: with a query, relevance first, then a successful repro (`last_loop_state
 * === "ok"`), then use count, then recency. Without a query: recency, or most-used on request.
 */
export function compareRecords(a: RecordSummary, b: RecordSummary, query: string, sort: RecordSort): number {
  if (normalizeQuery(query) !== "") {
    const relevance = relevanceScore(b, query) - relevanceScore(a, query);
    if (relevance !== 0) return relevance;
    const evidence = Number(b.lastLoopState === "ok") - Number(a.lastLoopState === "ok");
    if (evidence !== 0) return evidence;
    return byMostUsed(a, b);
  }
  return sort === "most_used" ? byMostUsed(a, b) : byRecent(a, b);
}

export function sortRecords(records: readonly RecordSummary[], query: string, sort: RecordSort): RecordSummary[] {
  return [...records].sort((a, b) => compareRecords(a, b, query, sort));
}

export function visibleRecords(records: readonly RecordSummary[], filter: RecordFilter, sort: RecordSort): RecordSummary[] {
  return sortRecords(filterRecords(records, filter), filter.query, sort);
}

export type TagOption = { tag: string; count: number };

/** Tag choices from the loaded scope, merged with currently selected tags so they can be cleared. */
export function tagOptions(records: readonly RecordSummary[], selected: readonly string[]): TagOption[] {
  const counts = new Map<string, { tag: string; count: number }>();
  for (const record of records) {
    for (const tag of record.tags) {
      const key = tag.toLowerCase();
      const existing = counts.get(key);
      if (existing) existing.count += 1;
      else counts.set(key, { tag, count: 1 });
    }
  }
  const options = [...counts.values()].sort((a, b) => b.count - a.count || a.tag.localeCompare(b.tag));
  const lowered = new Set(options.map((option) => option.tag.toLowerCase()));
  for (const tag of selected) {
    const key = tag.toLowerCase();
    if (!lowered.has(key)) {
      options.push({ tag, count: 0 });
      lowered.add(key);
    }
  }
  return options;
}

// ── display formatting ────────────────────────────────────────────────────────────────────────

export function formatCount(value: number): string {
  return Math.max(0, Math.round(value)).toLocaleString("en-US");
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 MiB";
  const mib = bytes / (1024 * 1024);
  if (mib < 0.1) return `${Math.max(1, Math.round(bytes / 1024))} KiB`;
  const rounded = Math.round(mib * 10) / 10;
  return `${Number.isInteger(rounded) ? rounded : rounded.toFixed(1)} MiB`;
}

export type UsageDisplay = {
  active: string;
  bytes: string;
  deleted: string | null;
  full: boolean;
  nearFull: boolean;
  fullReason: "count" | "bytes" | null;
};

/** The header usage line: active `N / 5,000 条 · X / 64 MiB` and the recycle bin count when non-empty. */
export function usageDisplay(usage: RecordsUsage, tr: Tr): UsageDisplay {
  const active =
    usage.activeCount === null
      ? tr("— 条", "— records")
      : tr(
          `${formatCount(usage.activeCount)} / ${formatCount(usage.maxActiveCount)} 条`,
          `${formatCount(usage.activeCount)} / ${formatCount(usage.maxActiveCount)} records`
        );
  const capText = formatBytes(usage.maxActiveBytes);
  const usedText = usage.activeBytes === null ? "—" : formatBytes(usage.activeBytes);
  const capUnit = / (MiB|KiB|B)$/.exec(capText)?.[0] ?? "";
  const bytes = `${capUnit !== "" && usedText.endsWith(capUnit) ? usedText.slice(0, -capUnit.length) : usedText} / ${capText}`;
  const deleted =
    usage.deletedCount !== null && usage.deletedCount > 0
      ? tr(
          `回收站 ${formatCount(usage.deletedCount)} / ${formatCount(usage.maxDeletedCount)} 条`,
          `Recycle bin ${formatCount(usage.deletedCount)} / ${formatCount(usage.maxDeletedCount)} records`
        )
      : null;
  const countFull = usage.activeCount !== null && usage.activeCount >= usage.maxActiveCount;
  const bytesFull = usage.activeBytes !== null && usage.activeBytes >= usage.maxActiveBytes;
  const full = countFull || bytesFull;
  const nearFull =
    !full &&
    ((usage.activeCount !== null && usage.activeCount / usage.maxActiveCount >= 0.9) ||
      (usage.activeBytes !== null && usage.activeBytes / usage.maxActiveBytes >= 0.9));
  return {
    active,
    bytes,
    deleted,
    full,
    nearFull,
    fullReason: countFull ? "count" : bytesFull ? "bytes" : null
  };
}

export function formatDuration(ms: number): string {
  const total = Math.max(0, Math.floor(ms / 1000));
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const seconds = total % 60;
  const mm = String(minutes).padStart(2, "0");
  const ss = String(seconds).padStart(2, "0");
  return hours > 0 ? `${hours}:${mm}:${ss}` : `${mm}:${ss}`;
}

export function formatStamp(ms: number | null, locale: Locale): string {
  if (ms === null || !Number.isFinite(ms)) return "—";
  const date = new Date(ms);
  try {
    return new Intl.DateTimeFormat(locale === "zh" ? "zh-CN" : "en-US", {
      year: "numeric",
      month: "2-digit",
      day: "2-digit",
      hour: "2-digit",
      minute: "2-digit"
    }).format(date);
  } catch {
    return date.toISOString().slice(0, 16).replace("T", " ");
  }
}

export function formatRelative(ms: number | null, nowMs: number, tr: Tr, locale: Locale): string {
  if (ms === null || !Number.isFinite(ms)) return "—";
  const diff = Math.max(0, nowMs - ms);
  if (diff < 60_000) return tr("刚刚", "just now");
  const minutes = Math.floor(diff / 60_000);
  if (minutes < 60) return tr(`${minutes} 分钟前`, `${minutes} min ago`);
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return tr(`${hours} 小时前`, `${hours} h ago`);
  const days = Math.floor(hours / 24);
  if (days < 30) return tr(`${days} 天前`, `${days} d ago`);
  return formatStamp(ms, locale);
}

export function lastLoopStateLabel(state: string | null, tr: Tr): string {
  switch (state) {
    case "ok":
      return tr("已复现", "Reproduced");
    case "failed":
      return tr("上次循环失败", "Last loop failed");
    case "stopped":
      return tr("上次循环已停止", "Last loop stopped");
    case "interrupted":
      return tr("上次循环已中断", "Last loop interrupted");
    default:
      return tr("未复现", "Not reproduced");
  }
}

/** `上次循环失败 · 第 N 次` when the failed iteration is known, otherwise the plain state label. */
export function lastLoopLabel(state: string | null, failedIteration: number | null, tr: Tr): string {
  if (state === "failed" && failedIteration !== null) {
    return tr(`上次循环失败 · 第 ${failedIteration} 次`, `Last loop failed · iteration ${failedIteration}`);
  }
  return lastLoopStateLabel(state, tr);
}

export type LoopTone = "ok" | "failed" | "warn" | "neutral";

export function lastLoopTone(state: string | null): LoopTone {
  switch (state) {
    case "ok":
      return "ok";
    case "failed":
      return "failed";
    case "stopped":
    case "interrupted":
      return "warn";
    default:
      return "neutral";
  }
}

/** The list row's loop label, enriched with the latest failed iteration from the loop list when known. */
export function summaryLoopLabel(summary: RecordSummary, loops: readonly LoopSummary[], tr: Tr): string {
  if (summary.lastLoopState !== "failed") return lastLoopStateLabel(summary.lastLoopState, tr);
  const failed = loops.find((loop) => loop.recordId === summary.id && loop.state === "failed");
  return lastLoopLabel("failed", failed?.failedIteration ?? null, tr);
}

export function loopStateLabel(state: string, tr: Tr): string {
  switch (state) {
    case "running":
      return tr("运行中", "Running");
    case "stopping":
      return tr("正在停止", "Stopping");
    case "dry_run":
      return tr("预检", "Dry run");
    case "ok":
      return tr("成功", "Succeeded");
    case "failed":
      return tr("失败", "Failed");
    case "stopped":
      return tr("已停止", "Stopped");
    case "interrupted":
      return tr("已中断", "Interrupted");
    default:
      return state;
  }
}

export function loopTone(state: string): LoopTone {
  switch (state) {
    case "running":
    case "stopping":
    case "dry_run":
      return "warn";
    case "ok":
      return "ok";
    case "failed":
      return "failed";
    case "stopped":
    case "interrupted":
      return "warn";
    default:
      return "neutral";
  }
}

export function actorLabel(actor: RecordActor | null, tr: Tr): string {
  if (actor === null) return tr("未知", "Unknown");
  const kind = actor.kind === "operator" ? tr("操作者", "Operator") : actor.kind === "ai" ? "AI" : actor.kind || tr("未知", "Unknown");
  if (actor.name === "" || actor.name === actor.kind || (actor.name === "operator" && actor.kind === "operator")) return kind;
  return `${kind} · ${actor.name}`;
}

export function sourceLabel(source: string, tr: Tr): string {
  if (source === "operator") return tr("操作者创建", "Operator-created");
  if (source === "ai") return tr("AI 记录", "AI-recorded");
  return source || tr("未知", "Unknown");
}

export function expectText(expect: ReproExpect | null, tr: Tr): string {
  if (expect === null) return tr("调用不报错（runs.exec 退出码 0）", "the call succeeds (runs.exec exits 0)");
  const parts: string[] = [];
  if (expect.exit_code !== undefined) parts.push(`exit_code = ${expect.exit_code}`);
  if (expect.ok === true) parts.push("ok = true");
  if (expect.output_matches !== undefined) parts.push(tr(`输出匹配 /${expect.output_matches}/`, `output matches /${expect.output_matches}/`));
  if (expect.output_not_matches !== undefined) parts.push(tr(`输出不匹配 /${expect.output_not_matches}/`, `output does not match /${expect.output_not_matches}/`));
  return parts.length === 0 ? tr("调用不报错", "the call succeeds") : parts.join(tr("；", "; "));
}

export function isRedactedNotice(record: { redacted: boolean }, tr: Tr): string | null {
  return record.redacted ? tr("已脱敏，请核对步骤是否仍可读。", "Redacted — check that the steps are still readable.") : null;
}

/** The last-loop line in the detail panel, taken from the full record or the summary state. */
export function lastLoopDetailLabel(lastLoop: LastLoop | null, summaryState: string | null, tr: Tr): string {
  if (lastLoop !== null) return lastLoopLabel(lastLoop.state, lastLoop.failedIteration, tr);
  return lastLoopStateLabel(summaryState, tr);
}

// ── loops ─────────────────────────────────────────────────────────────────────────────────────

export function isLoopLive(state: string): boolean {
  return state === "running" || state === "stopping";
}

export function findRunningLoop(loops: readonly LoopSummary[]): LoopSummary | null {
  return loops.find((loop) => isLoopLive(loop.state)) ?? null;
}

export function loopsForRecord(loops: readonly LoopSummary[], recordId: string): LoopSummary[] {
  return loops.filter((loop) => loop.recordId === recordId).sort((a, b) => (b.startedAtMs ?? 0) - (a.startedAtMs ?? 0));
}

export type LoopProgress = {
  current: number | null;
  total: number | null;
  elapsedMs: number | null;
  failures: number;
};

export function loopProgress(loop: LoopSummary, nowMs: number): LoopProgress {
  const current = loop.iteration ?? (loop.completedIterations !== null ? loop.completedIterations + (isLoopLive(loop.state) ? 1 : 0) : null);
  const elapsedMs =
    loop.startedAtMs === null ? null : Math.max(0, (loop.endedAtMs ?? nowMs) - loop.startedAtMs);
  return {
    current,
    total: loop.iterations,
    elapsedMs,
    failures: loop.failures ?? 0
  };
}

/** `第 12 / 500 次` (or `第 12 次` / `已完成 12 次` when a bound is unknown). */
export function loopIterationText(loop: LoopSummary, tr: Tr): string {
  const completed = loop.completedIterations;
  const planned = loop.iterations;
  if (completed !== null && planned !== null) return tr(`第 ${completed} / ${planned} 次`, `iteration ${completed} / ${planned}`);
  if (completed !== null) return tr(`已完成 ${completed} 次`, `${completed} iterations done`);
  if (loop.iteration !== null && planned !== null) return tr(`第 ${loop.iteration} / ${planned} 次`, `iteration ${loop.iteration} / ${planned}`);
  if (loop.iteration !== null) return tr(`第 ${loop.iteration} 次`, `iteration ${loop.iteration}`);
  return tr("次数未知", "iteration unknown");
}

/** The running card's progress line: `第 12 / 500 次 · 已运行 00:35 · 失败 0`. */
export function loopRunningLine(loop: LoopSummary, nowMs: number, tr: Tr): string {
  const progress = loopProgress(loop, nowMs);
  const parts = [
    tr(
      `第 ${progress.current ?? "—"} / ${progress.total ?? "—"} 次`,
      `iteration ${progress.current ?? "—"} / ${progress.total ?? "—"}`
    )
  ];
  if (progress.elapsedMs !== null) parts.push(tr(`已运行 ${formatDuration(progress.elapsedMs)}`, `running ${formatDuration(progress.elapsedMs)}`));
  parts.push(tr(`失败 ${progress.failures}`, `failures ${progress.failures}`));
  return parts.join(" · ");
}

/** Merge fetched `loops.status` details over the list summaries (keyed by loop id). */
export function mergeLoopDetails(loops: readonly LoopSummary[], details: Readonly<Record<string, LoopSummary>>): LoopSummary[] {
  return loops.map((loop) => mergeLoopSummary(loop, details[loop.loopId]));
}

function actionFailed(action: LoopActionOutcome): boolean {
  if (action.error !== null && action.error.trim() !== "") return true;
  if (action.exitCode !== null && action.exitCode !== 0) return true;
  if (action.outcome !== null && action.outcome.trim() !== "") {
    const outcome = action.outcome.trim().toLowerCase();
    return !["ok", "success", "succeeded", "completed", "passed", "done"].includes(outcome);
  }
  return false;
}

export type FailedAction = { iteration: number | null } & LoopActionOutcome;

/** The latest failed iteration of a loop and its failing actions (empty when the report is not present). */
export function loopFailedIteration(loop: LoopSummary): LoopIteration | null {
  if (loop.failedIteration !== null) {
    const match = loop.reports.find((report) => report.iteration === loop.failedIteration);
    if (match) return match;
  }
  const newestFailed = [...loop.reports].reverse().find((report) => report.ok === false);
  if (newestFailed) return newestFailed;
  if (loop.lastIteration !== null && loop.lastIteration.ok === false) return loop.lastIteration;
  return null;
}

/** The newest iteration report a loop summary carries (status log tail, or the list's last_iteration). */
export function latestLoopIteration(loop: LoopSummary): LoopIteration | null {
  if (loop.reports.length > 0) return loop.reports[loop.reports.length - 1] ?? null;
  return loop.lastIteration;
}

export function loopFailedActions(loop: LoopSummary): FailedAction[] {
  const iteration = loopFailedIteration(loop);
  if (iteration === null) return [];
  return iteration.actions.filter(actionFailed).map((action) => ({ iteration: iteration.iteration, ...action }));
}

export function loopFailurePreview(loop: LoopSummary): string | null {
  const iteration = loopFailedIteration(loop);
  return iteration?.failurePreview ?? null;
}

/** Merge a `loops.status` detail over the list summary of the same loop, keeping list facts it lacks. */
export function mergeLoopSummary(summary: LoopSummary, detail: LoopSummary | null | undefined): LoopSummary {
  if (!detail) return summary;
  return {
    loopId: summary.loopId,
    state: detail.state !== "" && detail.state !== "unknown" ? detail.state : summary.state,
    recordId: detail.recordId ?? summary.recordId,
    recordTitle: detail.recordTitle ?? summary.recordTitle,
    recordRevision: detail.recordRevision ?? summary.recordRevision,
    iterations: detail.iterations ?? summary.iterations,
    iteration: detail.iteration ?? summary.iteration,
    completedIterations: detail.completedIterations ?? summary.completedIterations,
    failures: detail.failures ?? summary.failures,
    failedIteration: detail.failedIteration ?? summary.failedIteration,
    lastError: detail.lastError ?? summary.lastError,
    startedAtMs: detail.startedAtMs ?? summary.startedAtMs,
    endedAtMs: detail.endedAtMs ?? summary.endedAtMs,
    stopReason: detail.stopReason ?? summary.stopReason,
    stopOnFailure: detail.stopOnFailure ?? summary.stopOnFailure,
    startedBy: detail.startedBy ?? summary.startedBy,
    taskId: detail.taskId ?? summary.taskId,
    reports: detail.reports.length > 0 ? detail.reports : summary.reports,
    lastIteration: detail.lastIteration ?? summary.lastIteration
  };
}

/** A loop summary built from a record's `active_loop` when the loop list does not include it. */
export function loopFromActiveLoop(
  active: ActiveLoop,
  record: { id: string; title: string; revision: number } | null
): LoopSummary {
  return {
    loopId: active.loopId,
    state: active.state ?? "running",
    recordId: record?.id ?? null,
    recordTitle: record?.title ?? null,
    recordRevision: record?.revision ?? null,
    iterations: active.iterations,
    iteration: active.iteration,
    completedIterations: active.iteration !== null ? Math.max(0, active.iteration - 1) : null,
    failures: active.failures,
    failedIteration: null,
    lastError: null,
    startedAtMs: active.startedAtMs,
    endedAtMs: null,
    stopReason: null,
    stopOnFailure: null,
    startedBy: null,
    taskId: null,
    reports: [],
    lastIteration: null
  };
}

/** The title of the record a loop belongs to, falling back to the loaded detail record. */
export function loopRecordTitle(loop: LoopSummary, records: readonly RecordSummary[], selected: OperationRecord | null): string {
  if (loop.recordTitle !== null && loop.recordTitle !== "") return loop.recordTitle;
  const fromList = loop.recordId === null ? undefined : records.find((record) => record.id === loop.recordId);
  if (fromList) return fromList.title;
  if (selected !== null && loop.recordId === selected.id) return selected.title;
  return loop.recordId ?? "";
}

// ── Markdown copy ─────────────────────────────────────────────────────────────────────────────

/** The plain-text Markdown that "复制 Markdown" writes to the clipboard. */
export function recordMarkdown(record: OperationRecord, tr: Tr, locale: Locale): string {
  const lines: string[] = [`# ${record.title}`, "", record.scenario, ""];
  lines.push(`## ${tr("步骤", "Steps")}`, "");
  record.steps.forEach((step, index) => lines.push(`${index + 1}. ${step}`));
  lines.push("");
  if (record.verification !== "") {
    lines.push(`## ${tr("验证", "Verification")}`, "", record.verification, "");
  }
  if (record.notes !== "") {
    lines.push(`## ${tr("注意", "Notes")}`, "", record.notes, "");
  }
  if (record.tags.length > 0) {
    lines.push(`## ${tr("标签", "Tags")}`, "", record.tags.map((tag) => `\`${tag}\``).join(" "), "");
  }
  if (record.repro !== null) {
    lines.push(`## ${tr("复现动作", "Repro actions")}`, "", `${tr("工作目录", "Workspace root")}: \`${record.repro.workspaceRoot}\``, "");
    record.repro.actions.forEach((action, index) => {
      lines.push(`${index + 1}. \`${action.tool}\` — ${expectText(action.expect, tr)}`);
      lines.push("```json", JSON.stringify(action.arguments), "```");
    });
    lines.push("");
  }
  lines.push(`## ${tr("来源", "Source")}`, "");
  lines.push(`- ${tr("作者", "Author")}: ${actorLabel(record.author, tr)}`);
  lines.push(`- ${tr("创建方式", "Created by")}: ${sourceLabel(record.source, tr)}`);
  if (record.taskId !== null) lines.push(`- ${tr("任务", "Task")}: \`${record.taskId}\``);
  if (record.runIds.length > 0) lines.push(`- ${tr("运行", "Runs")}: ${record.runIds.map((id) => `\`${id}\``).join(", ")}`);
  if (record.machineId !== null) lines.push(`- ${tr("机器", "Machine")}: \`${record.machineId}\``);
  lines.push(`- ${tr("更新时间", "Updated")}: ${formatStamp(record.updatedAtMs, locale)}`);
  lines.push(`- ${tr("使用次数", "Uses")}: ${record.useCount}`);
  lines.push(`- revision: ${record.revision}`);
  return lines.join("\n");
}

// ── workbench related-record chips ────────────────────────────────────────────────────────────

export type RelatedRecordChip = {
  id: string;
  title: string;
  tags: string[];
  useCount: number;
  lastLoopState: string | null;
  updatedAtMs: number | null;
};

/** Normalize `task.begin`'s `related_records` (at most 3) into workbench chips; rows without an id/title drop out. */
export function normalizeRelatedRecordChips(value: unknown): RelatedRecordChip[] {
  if (!Array.isArray(value)) return [];
  const chips: RelatedRecordChip[] = [];
  for (const row of value) {
    if (!isPlainObject(row)) continue;
    const id = typeof row.id === "string" ? row.id : "";
    const title = typeof row.title === "string" ? row.title : "";
    if (id === "" || title === "") continue;
    chips.push({
      id,
      title,
      tags: Array.isArray(row.tags) ? row.tags.filter((tag): tag is string => typeof tag === "string") : [],
      useCount: typeof row.use_count === "number" && Number.isFinite(row.use_count) ? row.use_count : 0,
      lastLoopState: typeof row.last_loop_state === "string" ? row.last_loop_state : null,
      updatedAtMs: typeof row.updated_at_ms === "number" ? row.updated_at_ms : null
    });
  }
  return chips;
}

export function relatedGroupLabel(count: number, tr: Tr): string {
  return tr(`操作档案 ${count} 条`, `Operation records: ${count}`);
}

/** Map loaded `RecordSummary` rows (records.list/search) to the same chip shape task.begin returns. */
export function relatedChipsFromSummaries(rows: readonly RecordSummary[]): RelatedRecordChip[] {
  const chips: RelatedRecordChip[] = [];
  for (const row of rows) {
    if (row.id === "" || row.title === "") continue;
    chips.push({
      id: row.id,
      title: row.title,
      tags: [...row.tags],
      useCount: row.useCount,
      lastLoopState: row.lastLoopState,
      updatedAtMs: row.updatedAtMs
    });
  }
  return chips;
}

/** The compact chip label: title + loop evidence + use count, for the workbench's related-records line. */
export function relatedChipLabel(chip: RelatedRecordChip, tr: Tr): string {
  const evidence = chip.lastLoopState === null ? null : lastLoopStateLabel(chip.lastLoopState, tr);
  return evidence === null ? chip.title : `${chip.title} · ${evidence}`;
}
