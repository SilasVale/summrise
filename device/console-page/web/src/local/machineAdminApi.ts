/**
 * The 本机 · 机器 page's extended local read: `GET /api/panel` plus its bounded readers and pure
 * projections (update story, recent operations, log tail).
 *
 * Why this file exists beside `localApi.ts`: `readLocalSnapshot` deliberately exposes only the
 * Access card's endpoint/token facts. The Machine page needs the rest of the same document —
 * release identity, the state document's `service`/`update`, and the event tails — and the
 * update-check request (`POST /api/panel/update`). Nothing here alters `readLocalSnapshot` or the
 * group readers; the group rows reuse `readGroupStatus` / `readGroupFleet` from `localApi.ts`.
 *
 * Every field is read defensively. The real device serializes `summrise_core::State` with
 * `rename_all = "camelCase"` (`state.service.startedAt`, `state.update.lastCheck.atMs`,
 * `state.update.lastResultAtMs`), while some fixtures and older shapes spell the same facts
 * snake_case; this reader accepts both and reports `null` for anything absent — never a default
 * that would read as a fact. `events: null` means the device could not read its log, which is a
 * different claim from `[]` ("nothing was recorded").
 */
import type { FetchLike } from "../localApi";

// ── Bounds ───────────────────────────────────────────────────────────────────────────────────

/** One `/api/panel` read may not hang the page. */
export const PANEL_READ_TIMEOUT_MS = 8_000;
/** One `POST /api/panel/update` request may not hang the page. */
export const UPDATE_REQUEST_TIMEOUT_MS = 10_000;
/** How often the update-check confirmation re-reads `/api/panel` while it waits. */
export const UPDATE_CHECK_POLL_MS = 1_000;
/** How long the update-check confirmation waits for the device to record the check. */
export const UPDATE_CHECK_WAIT_MS = 12_000;
/**
 * How old a recorded check must be before "已是最新" may be claimed.
 *
 * The device records `update.check` BEFORE the network probe runs, and a failed probe writes
 * nothing more (it only starts a 30-minute backoff), so a fresh check record alone cannot prove
 * the machine is current. A few seconds of grace lets a staged/handed-off update fold into
 * `state.update.phase` before the page reads "up to date"; a check newer than this stays
 * `已检查` instead. See `deriveUpdateStatus` for the exact rule.
 */
export const UPDATE_SETTLE_MS = 5_000;
/** Newest operations shown in the 最近操作 card. */
export const RECENT_OPERATION_LIMIT = 5;
/** Bounded rows shown in the 本机日志 dialog. */
export const PANEL_LOG_LIMIT = 20;

const defaultFetch: FetchLike = (input, init) => fetch(input, init);

// ── Small value readers ──────────────────────────────────────────────────────────────────────

type Obj = Record<string, unknown>;

const isObj = (value: unknown): value is Obj =>
  value !== null && typeof value === "object" && !Array.isArray(value);

function text(value: unknown): string | null {
  return typeof value === "string" && value.trim() !== "" ? value.trim() : null;
}

function finite(value: unknown): number | null {
  if (typeof value === "number" && Number.isFinite(value)) return value;
  if (typeof value === "string" && value.trim() !== "") {
    const parsed = Number(value);
    return Number.isFinite(parsed) ? parsed : null;
  }
  return null;
}

/** A millisecond Unix stamp from the document; second-resolution inputs are scaled. */
function epochMs(value: unknown): number | null {
  const raw = finite(value);
  if (raw === null || raw <= 0) return null;
  return Math.round(raw > 1e11 ? raw : raw * 1000);
}

/** An RFC 3339 timestamp (or numeric epoch) as milliseconds, or `null`. */
function momentMs(value: unknown): number | null {
  if (typeof value === "number") return epochMs(value);
  const raw = text(value);
  if (raw === null) return null;
  if (/^\d+$/.test(raw)) return epochMs(Number(raw));
  const parsed = Date.parse(raw);
  return Number.isFinite(parsed) ? parsed : null;
}

/** An event row's moment in milliseconds; `/api/panel` rows carry `ts_ms` (or `at_ms`). */
function rowTsMs(row: Obj): number | null {
  const raw = finite(row.ts_ms) ?? finite(row.tsMs) ?? finite(row.at_ms) ?? finite(row.atMs) ?? finite(row.ts);
  return raw === null || raw <= 0 ? null : Math.round(raw);
}

function errorText(cause: unknown): string {
  if (cause instanceof Error && cause.message.trim() !== "") return cause.message.trim();
  const raw = String(cause ?? "").trim();
  return raw === "" ? "request failed" : raw;
}

/**
 * One real deadline shared by a fetch and its body read: the timer aborts the request (releasing a
 * silent socket) and rejects the race even if a test double ignores the signal. `clear()` must run
 * in a `finally` so a completed request leaves no timer behind.
 */
function deadline(ms: number, controller: AbortController) {
  let fired = false;
  let rejectExpired: ((error: Error) => void) | null = null;
  const expired = new Promise<never>((_, reject) => {
    rejectExpired = reject;
  });
  // A rejection that lands after the request already finished is expected; do not report it.
  expired.catch(() => undefined);
  const timer = setTimeout(() => {
    fired = true;
    controller.abort();
    rejectExpired?.(new Error(`timed out after ${ms} ms`));
  }, ms);
  return {
    race: <T>(promise: Promise<T>): Promise<T> => Promise.race([promise, expired]),
    timedOut: (): boolean => fired,
    clear: (): void => {
      clearTimeout(timer);
    }
  };
}

// ── /api/panel snapshot ──────────────────────────────────────────────────────────────────────

export type PanelEvent = unknown;

export type PanelServiceInfo = {
  /** `running` / `starting` / `stopping` / `stopped`, or `null` when the document does not say. */
  state: string | null;
  pid: number | null;
  /** The service's start moment (`state.service.startedAt`, RFC 3339), as milliseconds. */
  startedAtMs: number | null;
};

export type UpdatePhase = "idle" | "downloading" | "staged" | "applying";
export type UpdateOutcome = "applied" | "rolled_back" | "refused";

export type PanelUpdateInfo = {
  phase: UpdatePhase | null;
  /** The version the update last named (target while in flight, last result otherwise). */
  to: string | null;
  outcome: UpdateOutcome | null;
  lastResultAtMs: number | null;
  lastCheckAtMs: number | null;
  lastCheckTrigger: string | null;
};

export type PanelVerdict = {
  outcome: string | null;
  detail: string | null;
  tsMs: number | null;
};

export type PanelSnapshot = {
  version: string | null;
  channel: string | null;
  sha256: string | null;
  pid: number | null;
  dataDir: string | null;
  mcpEndpoint: string | null;
  tokenFile: string | null;
  tokenCommand: string | null;
  installVersion: string | null;
  service: PanelServiceInfo;
  update: PanelUpdateInfo;
  lastVerdict: PanelVerdict | null;
  /** `null` = the device could not read its event log; `[]` = it read it and it is empty. */
  events: PanelEvent[] | null;
  updateEvents: PanelEvent[] | null;
  forwardEvents: PanelEvent[] | null;
};

export type PanelRead =
  | { ok: true; snapshot: PanelSnapshot; latencyMs: number }
  | { ok: false; error: string; latencyMs: number };

const PHASES: readonly UpdatePhase[] = ["idle", "downloading", "staged", "applying"];
const OUTCOMES: readonly UpdateOutcome[] = ["applied", "rolled_back", "refused"];

function readService(raw: Obj | null, fallbackPid: number | null): PanelServiceInfo {
  const service = raw !== null && isObj(raw.service) ? raw.service : null;
  const state = text(service?.state) ?? text(raw?.state);
  const pid = finite(service?.pid) ?? finite(raw?.pid) ?? fallbackPid;
  const startedAtMs =
    momentMs(service?.startedAt) ??
    momentMs(service?.started_at) ??
    momentMs(raw?.startedAt) ??
    momentMs(raw?.started_at);
  return { state, pid, startedAtMs };
}

function readUpdate(raw: Obj | null): PanelUpdateInfo {
  const update = raw !== null && isObj(raw.update) ? raw.update : null;
  const phaseRaw = text(update?.phase);
  const phase = phaseRaw !== null && (PHASES as readonly string[]).includes(phaseRaw) ? (phaseRaw as UpdatePhase) : null;
  const outcomeRaw = text(update?.outcome);
  const outcome =
    outcomeRaw !== null && (OUTCOMES as readonly string[]).includes(outcomeRaw) ? (outcomeRaw as UpdateOutcome) : null;
  const checkRaw = isObj(update?.lastCheck)
    ? update.lastCheck
    : isObj(update?.last_check)
      ? update.last_check
      : null;
  const lastCheckAtMs = finite(checkRaw?.atMs) ?? finite(checkRaw?.at_ms);
  const lastCheckTrigger = text(checkRaw?.trigger);
  return {
    phase,
    to: text(update?.to),
    outcome,
    lastResultAtMs: finite(update?.lastResultAtMs) ?? finite(update?.last_result_at_ms),
    lastCheckAtMs: lastCheckAtMs !== null && lastCheckAtMs > 0 ? lastCheckAtMs : null,
    lastCheckTrigger
  };
}

function readVerdict(raw: Obj | null): PanelVerdict | null {
  const verdict = raw !== null && isObj(raw.lastVerdict) ? raw.lastVerdict : raw !== null && isObj(raw.last_verdict) ? raw.last_verdict : null;
  if (verdict === null) return null;
  return {
    outcome: text(verdict.outcome),
    detail: text(verdict.detail),
    tsMs: momentMs(verdict.ts)
  };
}

function readEventTail(value: unknown): PanelEvent[] | null {
  return Array.isArray(value) ? value : null;
}

/**
 * Read the extended local panel document (`GET /api/panel`).
 *
 * A failed read is `{ok:false, error}`; it never returns a partially-invented snapshot. `latencyMs`
 * is the real wall time of this request, measured on the page (it is the only latency the page can
 * honestly report: the API carries no group round-trip figure).
 */
export async function readPanelSnapshot(fetchFn: FetchLike = defaultFetch): Promise<PanelRead> {
  const startedAt = Date.now();
  const elapsed = () => Math.max(0, Date.now() - startedAt);
  const controller = new AbortController();
  const limit = deadline(PANEL_READ_TIMEOUT_MS, controller);
  let response: Response;
  let body: unknown;
  try {
    try {
      response = await limit.race(
        fetchFn("/api/panel", { headers: { accept: "application/json" }, signal: controller.signal })
      );
    } catch (cause) {
      return {
        ok: false,
        error: limit.timedOut() ? `timed out after ${PANEL_READ_TIMEOUT_MS} ms` : errorText(cause),
        latencyMs: elapsed()
      };
    }
    if (!response.ok) {
      // Read the refusal body when it is JSON: the local gate names its reason (`loopback_only`,
      // `host_not_allowed`, ...) and a bare "HTTP 403" would throw that answer away.
      let error = `HTTP ${response.status}`;
      try {
        const answer = await limit.race(response.json());
        if (isObj(answer)) {
          const code = typeof answer.error === "string" ? answer.error.trim() : "";
          const detail = typeof answer.detail === "string" ? answer.detail.trim() : "";
          if (code !== "") {
            error = `HTTP ${response.status} ${code}${detail !== "" ? `: ${detail}` : ""}`;
          }
        }
      } catch (cause) {
        if (limit.timedOut()) {
          return { ok: false, error: `timed out after ${PANEL_READ_TIMEOUT_MS} ms`, latencyMs: elapsed() };
        }
        // Not JSON: keep the honest status-only line.
      }
      return { ok: false, error, latencyMs: elapsed() };
    }
    try {
      body = await limit.race(response.json());
    } catch (cause) {
      return {
        ok: false,
        error: limit.timedOut() ? `timed out after ${PANEL_READ_TIMEOUT_MS} ms` : errorText(cause),
        latencyMs: elapsed()
      };
    }
  } finally {
    limit.clear();
  }
  if (!isObj(body)) {
    return { ok: false, error: "the panel answered without an object", latencyMs: elapsed() };
  }
  const state = isObj(body.state) ? body.state : null;
  const install = state !== null && isObj(state.install) ? state.install : null;
  const pid = finite(body.pid);
  const snapshot: PanelSnapshot = {
    version: text(body.version),
    channel: text(body.channel) ?? text(install?.channel),
    sha256: text(body.sha256),
    pid,
    dataDir: text(body.data_dir) ?? text(body.dataDir),
    mcpEndpoint: text(body.mcp_endpoint) ?? text(body.mcpEndpoint),
    tokenFile: text(body.token_file) ?? text(body.tokenFile),
    tokenCommand: text(body.token_command) ?? text(body.tokenCommand),
    installVersion: text(install?.version),
    service: readService(state, pid),
    update: readUpdate(state),
    lastVerdict: readVerdict(state),
    events: readEventTail(body.events),
    updateEvents: readEventTail(body.updateEvents ?? body.update_events),
    forwardEvents: readEventTail(body.forwardEvents ?? body.forward_events)
  };
  return { ok: true, snapshot, latencyMs: elapsed() };
}

// ── Update check request ─────────────────────────────────────────────────────────────────────

export type UpdateCheckRequest =
  | { ok: true; status: number | null; redirected: boolean }
  | { ok: false; status: number | null; unconfigured: boolean; detail: string | null; error: string | null };

/** Turn an HTML error page (the device's refusal/error answer) into one line of plain text. */
export function htmlToText(html: string, max = 320): string {
  const plain = html
    .replace(/<(script|style)\b[\s\S]*?<\/\1>/gi, " ")
    .replace(/<[^>]*>/g, " ")
    .replace(/&nbsp;/gi, " ")
    .replace(/&amp;/gi, "&")
    .replace(/&lt;/gi, "<")
    .replace(/&gt;/gi, ">")
    .replace(/&quot;/gi, '"')
    .replace(/&#39;|&apos;/gi, "'")
    .replace(/\s+/g, " ")
    .trim();
  return plain.length > max ? `${plain.slice(0, max - 1).trimEnd()}…` : plain;
}

/**
 * `POST /api/panel/update`: ask the scheduler to check now.
 *
 * The device answers a redirect on success (so a reload does not repeat the request) and an HTML
 * error page on refusal (`400` no update source configured, `500` source unreadable/unwritable).
 * With `redirect: "manual"` a browser answers the redirect as an opaque redirect (`status 0`), so
 * that — and a following/mocked 2xx–3xx — is success; `400`/`500` carries the device's reason and
 * is a failure, never folded into "checked".
 */
export async function requestUpdateCheck(fetchFn: FetchLike = defaultFetch): Promise<UpdateCheckRequest> {
  const controller = new AbortController();
  const limit = deadline(UPDATE_REQUEST_TIMEOUT_MS, controller);
  let response: Response;
  try {
    try {
      response = await limit.race(
        fetchFn("/api/panel/update", {
          method: "POST",
          redirect: "manual",
          headers: {
            "content-type": "application/x-www-form-urlencoded",
            accept: "text/html, application/json"
          },
          body: "",
          signal: controller.signal
        })
      );
    } catch (cause) {
      return {
        ok: false,
        status: null,
        unconfigured: false,
        detail: null,
        error: limit.timedOut() ? `timed out after ${UPDATE_REQUEST_TIMEOUT_MS} ms` : errorText(cause)
      };
    }
    const type = (response as { type?: unknown }).type;
    if (type === "opaqueredirect" || response.status === 0) {
      return { ok: true, status: null, redirected: true };
    }
    if (response.status >= 200 && response.status < 400) {
      return { ok: true, status: response.status, redirected: response.status >= 300 };
    }
    let detail: string | null = null;
    try {
      const raw = await limit.race(response.text());
      detail = htmlToText(raw) || null;
    } catch {
      detail = null;
    }
    return {
      ok: false,
      status: response.status,
      unconfigured: response.status === 400,
      detail,
      error: null
    };
  } finally {
    limit.clear();
  }
}

// ── Update story ─────────────────────────────────────────────────────────────────────────────

export type UpdateStatusKind =
  | "updating"
  | "checking"
  | "up-to-date"
  | "checked"
  | "applied"
  | "rolled-back"
  | "refused"
  | "never"
  | "unknown";

export type UpdateStatus = {
  kind: UpdateStatusKind;
  phase: UpdatePhase | null;
  /** True while an update is in flight or a check request is being awaited; both buttons lock. */
  busy: boolean;
  /** The version an in-flight update targets, or the version a recorded result names. */
  target: string | null;
  current: string | null;
  resultOutcome: UpdateOutcome | null;
  resultAtMs: number | null;
  resultTarget: string | null;
  reasonKind: string | null;
  checkAtMs: number | null;
  checkTrigger: string | null;
  checkedEver: boolean;
  settleMs: number;
};

export type UpdateStatusInput = {
  panel: PanelSnapshot | null;
  /** The version the page should treat as running (prop, then panel install/release version). */
  currentVersion: string | null;
  /** True while the page's own bounded check request/poll is running. */
  checking?: boolean;
  nowMs?: number;
  settleMs?: number;
};

type UpdateEventRow = {
  name: "update.check" | "update.applied" | "update.refused";
  tsMs: number;
  from: string | null;
  to: string | null;
  outcome: UpdateOutcome | null;
  reasonKind: string | null;
};

function updateEventRows(panel: PanelSnapshot | null): UpdateEventRow[] {
  if (panel === null) return [];
  const rows: UpdateEventRow[] = [];
  const seen = new Set<string>();
  const push = (value: unknown) => {
    if (!isObj(value)) return;
    const name = text(value.event);
    if (name !== "update.check" && name !== "update.applied" && name !== "update.refused") return;
    const tsMs = rowTsMs(value);
    if (tsMs === null) return;
    const outcomeRaw = text(value.outcome);
    const outcome: UpdateOutcome | null =
      name === "update.applied"
        ? "applied"
        : name === "update.refused"
          ? outcomeRaw === "rolled_back"
            ? "rolled_back"
            : "refused"
          : null;
    const row: UpdateEventRow = {
      name,
      tsMs,
      from: text(value.from),
      to: text(value.to),
      outcome,
      reasonKind: text(value.reason_kind) ?? text(value.reasonKind)
    };
    const signature = `${row.name}|${row.tsMs}|${row.to ?? ""}|${row.outcome ?? ""}`;
    if (seen.has(signature)) return;
    seen.add(signature);
    rows.push(row);
  };
  for (const row of panel.updateEvents ?? []) push(row);
  for (const row of panel.events ?? []) push(row);
  return rows.sort((left, right) => left.tsMs - right.tsMs);
}

/** The newest recorded update-lifecycle moment in either event tail, or `null`. */
export function newestUpdateEventTs(panel: PanelSnapshot | null): number | null {
  const rows = updateEventRows(panel);
  return rows.length === 0 ? null : rows[rows.length - 1].tsMs;
}

/** The newest check moment: `update.check` rows plus `state.update.lastCheck.atMs`. */
export function newestCheckAtMs(panel: PanelSnapshot | null): number | null {
  if (panel === null) return null;
  let newest: number | null = panel.update.lastCheckAtMs;
  for (const row of updateEventRows(panel)) {
    if (row.name !== "update.check") continue;
    if (newest === null || row.tsMs > newest) newest = row.tsMs;
  }
  return newest;
}

/** The running version, with the panel's own report ahead of the fleet/snapshot prop. */
export function effectiveVersion(panel: PanelSnapshot | null, fallback: string | null): string | null {
  return panel?.installVersion ?? panel?.version ?? fallback;
}

/**
 * The update answer the 本机 · 机器 page draws, derived only from facts the device reports:
 * `state.update.phase`, `state.update.to`/`outcome`/`lastResultAtMs`/`lastCheck`, and the
 * `update.*` rows in `events`/`updateEvents`.
 *
 * Exact rule (highest precedence first):
 * 1. `phase` is `downloading`/`staged`/`applying` → `updating` (busy; buttons lock).
 * 2. The page is awaiting its own check request → `checking` (busy; buttons lock).
 * 3. The newest recorded result (`update.applied`/`update.refused` row, or state `outcome` at
 *    `lastResultAtMs`) is at least as new as the newest check → `applied` / `rolled-back` /
 *    `refused`, naming the target.
 * 4. A check record exists, and `phase === "idle"` (reported by the document), and `to` is absent
 *    or equals the running version, and the newest result is older than the check, and the check
 *    is at least `settleMs` old, and no target is reported → `up-to-date` ("已是最新").
 * 5. A check record exists but rule 4 cannot be proved (phase missing/not idle, target differs,
 *    check younger than `settleMs`) → `checked` ("已检查").
 * 6. No check and no result, `phase === "idle"` → `never` ("尚未检查"); otherwise → `unknown`.
 *
 * A probe that fails writes no event and no outcome (only a backoff), so a check record alone is
 * never enough to say "up to date": the settle window and the idle/no-target conditions are what
 * keep "已检查" between the two. The card always shows the check moment so the operator can judge.
 */
export function deriveUpdateStatus(input: UpdateStatusInput): UpdateStatus {
  const { panel, currentVersion } = input;
  const nowMs = input.nowMs ?? Date.now();
  const settleMs = input.settleMs ?? UPDATE_SETTLE_MS;
  const checking = input.checking === true;
  const phase = panel?.update.phase ?? null;
  const target = panel?.update.to ?? null;
  const rows = updateEventRows(panel);
  const checks = rows.filter((row) => row.name === "update.check");
  const results = rows.filter((row) => row.name !== "update.check");

  // The state document's result is a second view of the same fact; the event row keeps the target.
  let resultOutcome: UpdateOutcome | null = panel?.update.outcome ?? null;
  let resultAtMs: number | null = panel?.update.lastResultAtMs ?? null;
  let resultTarget: string | null = resultOutcome !== null ? target : null;
  let reasonKind: string | null = null;
  const newestResultRow = results.length > 0 ? results[results.length - 1] : null;
  if (newestResultRow !== null && (resultAtMs === null || newestResultRow.tsMs >= resultAtMs)) {
    resultOutcome = newestResultRow.outcome;
    resultAtMs = newestResultRow.tsMs;
    resultTarget = newestResultRow.to ?? resultTarget;
    reasonKind = newestResultRow.reasonKind;
  }

  const eventCheck = checks.length > 0 ? checks[checks.length - 1].tsMs : null;
  const stateCheck = panel?.update.lastCheckAtMs ?? null;
  const checkAtMs = eventCheck !== null && stateCheck !== null ? Math.max(eventCheck, stateCheck) : (eventCheck ?? stateCheck);
  const checkTrigger = panel?.update.lastCheckTrigger ?? null;
  const checkedEver = checkAtMs !== null;

  const phaseBusy = phase === "downloading" || phase === "staged" || phase === "applying";
  const base = {
    phase,
    current: currentVersion,
    resultOutcome,
    resultAtMs,
    resultTarget,
    reasonKind,
    checkAtMs,
    checkTrigger,
    checkedEver,
    settleMs
  };

  if (phaseBusy) {
    return { ...base, kind: "updating", busy: true, target };
  }
  if (checking) {
    return { ...base, kind: "checking", busy: true, target: null };
  }
  const resultIsNewest = resultOutcome !== null && resultAtMs !== null && (checkAtMs === null || resultAtMs >= checkAtMs);
  if (resultIsNewest) {
    const kind: UpdateStatusKind =
      resultOutcome === "applied" ? "applied" : resultOutcome === "rolled_back" ? "rolled-back" : "refused";
    return { ...base, kind, busy: false, target: resultTarget };
  }
  if (checkAtMs !== null) {
    const targetDiffers = target !== null && target !== currentVersion;
    const settled = nowMs - checkAtMs >= settleMs;
    if (phase === "idle" && settled && !targetDiffers) {
      return { ...base, kind: "up-to-date", busy: false, target: null };
    }
    return { ...base, kind: "checked", busy: false, target: null };
  }
  if (phase === "idle" && resultOutcome === null) {
    return { ...base, kind: "never", busy: false, target: null };
  }
  return { ...base, kind: "unknown", busy: false, target: null };
}

// ── Recent operations (events + updateEvents) ───────────────────────────────────────────────

export type RecentOp =
  | { kind: "update-check"; tsMs: number; from: string | null }
  | { kind: "update-applied"; tsMs: number; version: string | null }
  | { kind: "update-rolled-back"; tsMs: number; version: string | null }
  | { kind: "update-refused"; tsMs: number; version: string | null }
  | { kind: "operator-paused"; tsMs: number; scope: "all" | "task" | "unknown" }
  | { kind: "operator-resumed"; tsMs: number; scope: "all" | "task" | "unknown" }
  | { kind: "policy-updated"; tsMs: number }
  | { kind: "profile-updated"; tsMs: number; fromProfile: string | null; toProfile: string | null }
  | { kind: "approval-requested"; tsMs: number; tool: string | null }
  | { kind: "approval-decided"; tsMs: number; tool: string | null; decision: string | null }
  | { kind: "takeover"; tsMs: number; taskId: string | null }
  | { kind: "handback"; tsMs: number; taskId: string | null }
  | { kind: "task-ended"; tsMs: number; taskId: string | null; outcome: string | null }
  | { kind: "task-detached"; tsMs: number; taskId: string | null }
  | { kind: "task-expired"; tsMs: number; taskId: string | null }
  | { kind: "operator-tool"; tsMs: number; tool: string; args: string | null; ok: boolean | null }
  | {
      kind: "ai-tool";
      tsMs: number;
      tool: string;
      args: string | null;
      ok: boolean | null;
      clientName: string | null;
      clientVersion: string | null;
      taskId: string | null;
    }
  | { kind: "call-refused"; tsMs: number; tool: string; actor: "operator" | "ai" | "unknown"; reason: string | null };

export type PanelLogLine = {
  key: string;
  tsMs: number | null;
  event: string | null;
  op: RecentOp | null;
  raw: string | null;
};

/** Tools whose calls are reads; the 最近操作 list omits them so the card shows actions, not page refreshes. */
const READ_ONLY_TOOLS: ReadonlySet<string> = new Set([
  "files.read",
  "files.list",
  "state.get",
  "host.facts",
  "terminal.read",
  "terminal.list",
  "terminal.screen",
  "browser.list",
  "browser.screenshot",
  "runs.list",
  "runs.status",
  "runs.get",
  "memory.search",
  "memory.list",
  "memory.export",
  "monitor.list",
  "monitor.status",
  "forward.list",
  "plugins.list",
  "plugins.inspect",
  "plugins.logs",
  "system.process_list",
  "journal.get",
  "journal.read",
  "journal.day",
  "task.status",
  "task.list"
]);

type RawEvent = { row: Obj | null; rawText: string | null; tsMs: number | null; order: number };

function isInternalTxn(row: Obj): boolean {
  const event = text(row.event) ?? "";
  const tool = text(row.tool) ?? "";
  return event.startsWith("txn.") || tool.startsWith("txn.");
}

/**
 * The two event tails as one deduplicated, sanitized, newest-first list.
 *
 * `txn.*` bookkeeping rows are dropped (the page never shows the internal transaction machinery);
 * an object row with no `event` is skipped; a legacy plain-text line is kept as raw text for the
 * log dialog and skipped by the operation mapping.
 */
function collectEvents(panel: PanelSnapshot | null): RawEvent[] {
  if (panel === null) return [];
  const seen = new Set<string>();
  const out: RawEvent[] = [];
  const push = (value: unknown) => {
    if (typeof value === "string") {
      const trimmed = value.trim();
      if (trimmed === "" || seen.has(trimmed)) return;
      seen.add(trimmed);
      out.push({ row: null, rawText: trimmed, tsMs: null, order: out.length });
      return;
    }
    if (!isObj(value)) return;
    const event = text(value.event);
    if (event === null || isInternalTxn(value)) return;
    const signature = JSON.stringify(value);
    if (seen.has(signature)) return;
    seen.add(signature);
    out.push({ row: value, rawText: null, tsMs: rowTsMs(value), order: out.length });
  };
  for (const value of panel.updateEvents ?? []) push(value);
  for (const value of panel.events ?? []) push(value);
  return out.sort((left, right) => {
    const l = left.tsMs ?? Number.NEGATIVE_INFINITY;
    const r = right.tsMs ?? Number.NEGATIVE_INFINITY;
    return r - l || right.order - left.order;
  });
}

function scopeOf(row: Obj): "all" | "task" | "unknown" {
  // Real `operator.paused` rows put the pause scope in the payload, but the emitted row's own
  // top-level `scope` is the audience (`local`) and overwrites it; a task pause still names its
  // `task_id`, while the global pause keeps the `paused`/`operator_paused` booleans. Fixtures that
  // write `scope: "all" | "task"` are honoured too.
  const scope = text(row.scope);
  const hasTask = text(row.task_id) !== null || text(row.taskId) !== null;
  if (hasTask) return "task";
  if (scope === "task") return "task";
  if (scope === "all" || typeof row.paused === "boolean" || typeof row.operator_paused === "boolean") return "all";
  return "unknown";
}

function actorOf(row: Obj): "operator" | "ai" | "unknown" {
  const holderKind = text(row.holder_kind) ?? text(row.holderKind);
  const credentialKind = text(row.credential_kind) ?? text(row.credentialKind);
  if (
    holderKind === "panel" ||
    holderKind === "console" ||
    credentialKind === "local_page" ||
    credentialKind === "console_operator"
  ) {
    return "operator";
  }
  if (holderKind !== null || credentialKind !== null || text(row.caller_device_id) !== null) return "ai";
  return "unknown";
}

function mapRow(row: Obj, beginById: ReadonlyMap<number, Obj>): RecentOp | null {
  const event = text(row.event) ?? "";
  const tsMs = rowTsMs(row) ?? 0;
  const actor = actorOf(row);

  switch (event) {
    case "update.check":
      return { kind: "update-check", tsMs, from: text(row.from) };
    case "update.applied":
      return { kind: "update-applied", tsMs, version: text(row.to) };
    case "update.refused": {
      const outcome = text(row.outcome);
      if (outcome === "rolled_back") return { kind: "update-rolled-back", tsMs, version: text(row.to) };
      return { kind: "update-refused", tsMs, version: text(row.to) };
    }
    case "operator.paused":
    case "task.paused":
      return { kind: "operator-paused", tsMs, scope: scopeOf(row) };
    case "operator.resumed":
    case "task.resumed":
      return { kind: "operator-resumed", tsMs, scope: scopeOf(row) };
    case "approval.policy.updated":
      return { kind: "policy-updated", tsMs };
    case "profile.updated":
      return {
        kind: "profile-updated",
        tsMs,
        fromProfile: text(row.previous_profile),
        toProfile: text(row.tools_profile)
      };
    case "approval.requested":
      return { kind: "approval-requested", tsMs, tool: text(row.tool) };
    case "approval.decided":
      return {
        kind: "approval-decided",
        tsMs,
        tool: text(row.tool),
        decision: text(row.decision) ?? text(row.state)
      };
    case "handover": {
      const taskId = text(row.task_id);
      return text(row.mode) === "handback"
        ? { kind: "handback", tsMs, taskId }
        : { kind: "takeover", tsMs, taskId };
    }
    case "task.handed_over":
      // The same transition is also written as `handover`; each row is decoded on its own and
      // `panelOperations` keeps one recent row per transition (the log dialog may show both).
      return { kind: "takeover", tsMs, taskId: text(row.task_id) };
    case "task.handback":
      return { kind: "handback", tsMs, taskId: text(row.task_id) };
    case "task.ended_by_operator":
      return { kind: "task-ended", tsMs, taskId: text(row.task_id), outcome: text(row.outcome) };
    case "task.detached":
      return { kind: "task-detached", tsMs, taskId: text(row.task_id) };
    case "task.expired":
      return { kind: "task-expired", tsMs, taskId: text(row.task_id) };
    default:
      break;
  }

  if (event === "begin") {
    const decision = text(row.decision);
    const refused = text(row.refused);
    if (decision !== "refuse" && refused === null) return null;
    const tool = text(row.tool);
    if (tool === null) return null;
    return { kind: "call-refused", tsMs, tool, actor, reason: refused };
  }

  if (event === "end") {
    const tool = text(row.tool);
    if (tool === null) return null;
    if (tool === "task.expired") return { kind: "task-expired", tsMs, taskId: null };
    const ok = typeof row.ok === "boolean" ? row.ok : null;
    const id = finite(row.id);
    const begin = id !== null ? beginById.get(id) : undefined;
    const args = begin !== undefined ? text(begin.args) : null;
    // An end row normally carries its own enriched identity; when it does not, the paired begin
    // row is the same call and names the actor — never guess "AI" from a missing field.
    const endActor = actor === "unknown" && begin !== undefined ? actorOf(begin) : actor;
    if (endActor === "operator") {
      return { kind: "operator-tool", tsMs, tool, args, ok };
    }
    // Neither the end row nor its begin row names who made the call: skip it rather than
    // attributing the call to the operator or to AI (the log dialog still shows the raw row).
    if (endActor === "unknown") return null;
    return {
      kind: "ai-tool",
      tsMs,
      tool,
      args,
      ok,
      clientName: text(row.client_name) ?? text(row.clientName) ?? (begin !== undefined ? text(begin.client_name) ?? text(begin.clientName) : null),
      clientVersion: text(row.client_version) ?? text(row.clientVersion) ?? (begin !== undefined ? text(begin.client_version) ?? text(begin.clientVersion) : null),
      taskId: text(row.task_id) ?? text(row.taskId) ?? (begin !== undefined ? text(begin.task_id) ?? text(begin.taskId) : null)
    };
  }

  return null;
}

function beginMap(events: RawEvent[]): Map<number, Obj> {
  const map = new Map<number, Obj>();
  for (const entry of events) {
    if (entry.row === null) continue;
    if (text(entry.row.event) !== "begin") continue;
    const id = finite(entry.row.id);
    if (id !== null) map.set(id, entry.row);
  }
  return map;
}

/**
 * The newest recognisable operations, newest first. Only rows whose event kind is understood are
 * mapped; read-only tool calls are omitted (they are page refreshes, not operator actions) and an
 * unknown row is never turned into an invented sentence.
 */
export function panelOperations(
  panel: PanelSnapshot | null,
  options: { limit?: number; includeReadTools?: boolean } = {}
): RecentOp[] {
  const limit = options.limit ?? RECENT_OPERATION_LIMIT;
  const includeReadTools = options.includeReadTools === true;
  const events = collectEvents(panel);
  const begins = beginMap(events);
  const ops: RecentOp[] = [];
  const transitions = new Set<string>();
  for (const entry of events) {
    if (entry.row === null) continue;
    const op = mapRow(entry.row, begins);
    if (op === null) continue;
    if (
      !includeReadTools &&
      (op.kind === "operator-tool" || op.kind === "ai-tool") &&
      READ_ONLY_TOOLS.has(op.tool)
    ) {
      continue;
    }
    // `handover` and `task.handed_over`/`task.handback` describe one transition at one moment.
    if (op.kind === "takeover" || op.kind === "handback") {
      const key = `${op.kind}:${op.tsMs}:${op.taskId ?? ""}`;
      if (transitions.has(key)) continue;
      transitions.add(key);
    }
    ops.push(op);
    if (ops.length >= limit) break;
  }
  return ops;
}

/** Drop transaction bookkeeping keys from a raw row before it is shown in the log dialog. */
function sanitizeRaw(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(sanitizeRaw);
  if (isObj(value)) {
    const out: Obj = {};
    for (const [key, entry] of Object.entries(value)) {
      if (key === "txn" || key === "txn_id" || key === "txnId") continue;
      out[key] = sanitizeRaw(entry);
    }
    return out;
  }
  return value;
}

function summarizeRaw(entry: RawEvent): string {
  if (entry.row === null) {
    const raw = entry.rawText ?? "";
    return raw.length > 300 ? `${raw.slice(0, 299)}…` : raw;
  }
  let raw: string;
  try {
    raw = JSON.stringify(sanitizeRaw(entry.row));
  } catch {
    raw = String(entry.row);
  }
  return raw.length > 300 ? `${raw.slice(0, 299)}…` : raw;
}

/**
 * The bounded read-only log view: every row of the returned event tails (newest first, at most
 * `limit`), mapped to a sentence where the kind is understood and shown as sanitized raw JSON
 * otherwise. Rows that are not an object still appear as a raw line.
 */
export function panelLogLines(panel: PanelSnapshot | null, limit = PANEL_LOG_LIMIT): PanelLogLine[] {
  const events = collectEvents(panel);
  const begins = beginMap(events);
  return events.slice(0, limit).map((entry, index) => {
    const op = entry.row !== null ? mapRow(entry.row, begins) : null;
    return {
      key: `log-${index}-${entry.tsMs ?? 0}`,
      tsMs: entry.tsMs,
      event: entry.row !== null ? text(entry.row.event) : null,
      op,
      raw: op === null ? summarizeRaw(entry) : null
    };
  });
}
