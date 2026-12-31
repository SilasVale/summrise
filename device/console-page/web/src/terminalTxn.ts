// THE PAGE'S OWN WORK TRANSACTION (B2b).
//
// The device classifies the page's `/mcp` principal as a client (`HolderKind::Mesh`), and a client
// credential may only work inside a session-bound transaction. `terminal.*` on a B2 tab inherits
// the tab's session transaction, but every other `TxnPolicy::Required` tool that names no session
// (`files.*`, `runs.exec`, `plugins.*`, `browser.*`, `monitor.*`, `host.restart`, `system.*`,
// `screen.capture`, `memory.*`) is refused `session_required` unless the call carries that
// session's transaction id explicitly.
//
// This module owns one dedicated hidden pty session per device for the page's own work: it is
// created lazily on the first Required no-session call, carries `PAGE_TXN_SESSION_GOAL` so the
// page (and a person reading another client's session list) can tell it is not an operator shell,
// and holds one persistent session-bound transaction begun inside it. The transaction id is
// injected into the arguments of every Required no-session call and reused across actions; it is
// never injected into `terminal.*`, `txn.*`, Bootstrap/ExemptRead tools, calls that name a session,
// or calls that already carry `txn`.
//
// The device's own rules are honoured rather than bypassed:
// - `txn_already_open` for our hidden session with our purpose is adopted from the refusal's
//   `structuredContent` (the device names the open record there so a lost begin can be recovered);
// - `txn_ended` / `txn_unknown` on an action earns exactly one re-begin and one retry;
// - session/txn caps and offline errors are thrown as the device's own sentence, for the existing
//   per-action error line, never silently swallowed and never worked around with a second path.
//
// Cleanup is `terminal.close` on the hidden session: the device's `close_with_txn` ends the
// session's working transaction with it (an audited owner abort), so one call frees both the
// session slot and the transaction slot. Cleanup runs on device switch/unmount (the workspace is
// keyed by device), on `pagehide`, and after `PAGE_TXN_IDLE_MS` without work. A page that dies
// without any of those leaves the hidden session to the device's own session idle reaper (30 min)
// and transaction reaper (24 h); the next page creates a fresh hidden session rather than riding a
// listed one.
import { sendToolCall, ToolError, type CallOptions, type Grant } from "./terminal";
import { transportFor } from "./localDoor";
import {
  readTerminalShell,
  TERMINAL_SHELL_MISSING_DETAIL,
  withTerminalShell
} from "./terminalShell";

/** The purpose the device records for the page's hidden work transaction. */
export const PAGE_TXN_PURPOSE = "the operator's page work on this machine";

/**
 * The goal on the hidden session. It is unmistakable on purpose: other clients and the CLI can
 * still see the session in `terminal.list` (the device does not hide it), so its one sentence says
 * what it is and that it must not be attached. The page's own `terminal.list` readers filter it.
 */
export const PAGE_TXN_SESSION_GOAL =
  "the operator page's hidden work-transaction session — do not attach";

/**
 * How long the page keeps an unused umbrella before closing it.
 *
 * The old console's `TxnBook` used a 15-minute idle window; this matches it and stays below the
 * device's 30-minute session reaper, so an idle page does not hold a shell and a txn slot for half
 * an hour. The next Required call after cleanup creates a fresh hidden session.
 */
export const PAGE_TXN_IDLE_MS = 15 * 60_000;

/**
 * The page's `TxnPolicy::Required` tools that name no session, verified against
 * `device/core/src/registry/txn.rs` and the capability declarations by `terminalTxn.test.ts`.
 *
 * `terminal.*` and `txn.*` are deliberately absent: `terminal.read/write/resize/close/screen` name
 * their session with `id` and inherit its working transaction (B2), while `txn.*` is the protocol's
 * control plane. A tool that names no session but is not listed here (the page does not call
 * `browser.cast`, `forward.*` or `memory.export`) would be passed through untouched; adding a
 * call site means adding it here and to the registry-comparison test. The memory writers, the six
 * records tools the page calls directly (list, search, get, delete, restore, manage) and the two
 * loop controls are listed because the records page, its recycle bin, its running-loop card and
 * the workbench's JSON-RPC reads call them. `records.save` and `records.update` are AI-only (the
 * AI saves and updates operation records through MCP; the page never writes record content), so
 * they are deliberately absent.
 */
export const PAGE_REQUIRED_NO_SESSION_TOOLS = [
  "browser.close",
  "browser.eval",
  "browser.navigate",
  "browser.open",
  "browser.screenshot",
  "browser.shutdown",
  "files.list",
  "files.mkdir",
  "files.read",
  "files.write",
  "host.restart",
  "loops.start",
  "loops.stop",
  "memory.append",
  "memory.delete",
  "memory.list",
  "memory.search",
  "memory.update",
  "monitor.add",
  "monitor.probe",
  "monitor.remove",
  "plugins.add",
  "plugins.logs",
  "plugins.remove",
  "plugins.restart",
  "records.delete",
  "records.get",
  "records.list",
  "records.manage",
  "records.restore",
  "records.search",
  "runs.exec",
  "screen.capture",
  "system.net_test",
  "system.process_kill"
] as const;

const REQUIRED_NO_SESSION = new Set<string>(PAGE_REQUIRED_NO_SESSION_TOOLS);

/**
 * Whether one call should ride the page's work transaction.
 *
 * An explicit `txn` (even `null`) is the caller's own choice and is left exactly as written; a call
 * that names a session is not ours to tag. Everything else is the explicit table above.
 */
export function pageTxnNeeded(name: string, args: Record<string, unknown>): boolean {
  if (!REQUIRED_NO_SESSION.has(name)) return false;
  if (Object.prototype.hasOwnProperty.call(args, "txn")) return false;
  if (Object.prototype.hasOwnProperty.call(args, "session")) return false;
  return true;
}

type Opened = { sessionId: string | null; txnId: string };

type ReleaseOptions = { keepalive?: boolean; reason?: string };

type UmbrellaEntry = {
  deviceId: string;
  /** The latest grant this device's work used; cleanup runs with it. */
  grant: Grant;
  sessionId: string | null;
  txnId: string | null;
  /** One in-flight create/begin/re-begin, shared by every concurrent caller. */
  opening: Promise<Opened> | null;
  /** Calls currently using the umbrella; cleanup waits for them to settle. */
  busy: number;
  idleTimer: ReturnType<typeof setTimeout> | null;
  released: boolean;
  releaseKeepalive: boolean;
  releaseReason: string;
};

const entries = new Map<string, UmbrellaEntry>();
/**
 * Hidden session ids this page created, keyed by device.
 *
 * Session ids are per-device (`session-1`, ...), so a single module-level set would let a hidden
 * `session-1` on device A hide a real operator/AI `session-1` on device B while A's release waits
 * for an in-flight call. Rows are matched by the goal text as well; this per-device id set is the
 * fallback for a row that arrived without its goal.
 */
const hiddenSessionIdsByDevice = new Map<string, Set<string>>();
let pagehideListening = false;

function rememberHiddenSession(deviceId: string, sessionId: string): void {
  let ids = hiddenSessionIdsByDevice.get(deviceId);
  if (ids === undefined) {
    ids = new Set<string>();
    hiddenSessionIdsByDevice.set(deviceId, ids);
  }
  ids.add(sessionId);
}

function forgetHiddenSession(deviceId: string, sessionId: string): void {
  const ids = hiddenSessionIdsByDevice.get(deviceId);
  if (ids === undefined) return;
  ids.delete(sessionId);
  if (ids.size === 0) hiddenSessionIdsByDevice.delete(deviceId);
}

function newEntry(grant: Grant): UmbrellaEntry {
  return {
    deviceId: grant.deviceId,
    grant,
    sessionId: null,
    txnId: null,
    opening: null,
    busy: 0,
    idleTimer: null,
    released: false,
    releaseKeepalive: false,
    releaseReason: ""
  };
}

function entryFor(grant: Grant): UmbrellaEntry {
  let entry = entries.get(grant.deviceId);
  if (entry === undefined || entry.released) {
    entry = newEntry(grant);
    entries.set(grant.deviceId, entry);
  } else {
    entry.grant = grant;
  }
  return entry;
}

function clearIdle(entry: UmbrellaEntry): void {
  if (entry.idleTimer !== null) {
    clearTimeout(entry.idleTimer);
    entry.idleTimer = null;
  }
}

function scheduleIdle(entry: UmbrellaEntry): void {
  clearIdle(entry);
  if (entry.released || entry.busy > 0 || entry.txnId === null) return;
  entry.idleTimer = setTimeout(() => {
    entry.idleTimer = null;
    void releasePageTxn(entry.deviceId, { reason: "idle" });
  }, PAGE_TXN_IDLE_MS);
}

function listenForPageHide(): void {
  if (pagehideListening || typeof window === "undefined" || typeof window.addEventListener !== "function") {
    return;
  }
  pagehideListening = true;
  window.addEventListener("pagehide", () => {
    for (const deviceId of [...entries.keys()]) {
      void releasePageTxn(deviceId, { keepalive: true, reason: "page-unload" });
    }
  });
}

function parseAnswer(raw: string): unknown {
  try {
    return JSON.parse(raw);
  } catch {
    return undefined;
  }
}

function isTxnAlreadyOpen(cause: unknown): boolean {
  return cause instanceof ToolError && cause.fromDevice && /\btxn_already_open\b/.test(cause.message);
}

function isUnknownSession(cause: unknown): boolean {
  return cause instanceof ToolError && cause.fromDevice && /\bunknown_session\b/.test(cause.message);
}

/**
 * Which transaction failure the action itself reported, if any.
 *
 * The device's gate prefixes its refusal with the tool name it refused
 * (`files.read: txn_ended: ...`), so matching the tool's own prefix cannot mistake a file's
 * contents or a command's output for a transaction failure.
 */
function txnFailureOf(cause: unknown, name: string): "txn_ended" | "txn_unknown" | null {
  if (!(cause instanceof ToolError) || !cause.fromDevice) return null;
  const prefix = `${name}: `;
  if (!cause.message.startsWith(prefix)) return null;
  const rest = cause.message.slice(prefix.length);
  if (rest.startsWith("txn_ended:")) return "txn_ended";
  if (rest.startsWith("txn_unknown:")) return "txn_unknown";
  return null;
}

async function createHiddenSession(grant: Grant): Promise<string> {
  // A Windows device has no implicit shell. Pass the operator-configured `host.facts.terminal_shell`
  // when the machine reports one; when it reports none, fail with the env-var next action before
  // asking `terminal.create` for a session the device would refuse anyway.
  const shell = await readTerminalShell((name, args) => sendToolCall(grant, name, args));
  if (shell.kind === "missing") throw new Error(TERMINAL_SHELL_MISSING_DETAIL);
  const raw = await sendToolCall(
    grant,
    "terminal.create",
    withTerminalShell({ kind: "pty", goal: PAGE_TXN_SESSION_GOAL }, shell)
  );
  const answer = parseAnswer(raw) as { id?: unknown } | undefined;
  if (answer === undefined || answer === null || typeof answer.id !== "string" || answer.id === "") {
    throw new Error("The machine did not return a session for the page's work.");
  }
  return answer.id;
}

/** Close the hidden session (and with it its working transaction); best effort, never throws. */
async function closeHiddenSession(grant: Grant, sessionId: string, keepalive = false): Promise<void> {
  try {
    await sendToolCall(grant, "terminal.close", { id: sessionId }, { keepalive });
  } catch {
    /* best effort: the device's own session reaper closes an unreachable hidden session */
  }
}

type BeginOutcome =
  | { kind: "opened"; opened: Opened }
  | { kind: "dead-session"; error: unknown }
  | { kind: "failed"; error: unknown };

/** Begin (or adopt) the working transaction on the entry's existing hidden session. */
async function beginOn(entry: UmbrellaEntry): Promise<BeginOutcome> {
  const sessionId = entry.sessionId;
  if (sessionId === null) {
    return { kind: "failed", error: new Error("The page's work session is missing.") };
  }
  try {
    const raw = await sendToolCall(entry.grant, "txn.begin", {
      session: sessionId,
      purpose: PAGE_TXN_PURPOSE
    });
    const answer = parseAnswer(raw) as { txn?: unknown } | undefined;
    if (answer === undefined || answer === null || typeof answer.txn !== "string" || answer.txn === "") {
      return {
        kind: "failed",
        error: new Error("The machine did not return a transaction for the page's work.")
      };
    }
    entry.txnId = answer.txn;
    return { kind: "opened", opened: { sessionId, txnId: answer.txn } };
  } catch (cause) {
    if (isTxnAlreadyOpen(cause)) {
      // The device names the record holding the session's slot in the refusal's structured facts.
      // Adopt it only when it is our purpose: another actor's transaction on the session is not
      // ours to ride or end.
      const data =
        cause instanceof ToolError
          ? (cause.resultData as { txn?: unknown; purpose?: unknown } | undefined)
          : undefined;
      if (
        data !== undefined &&
        data !== null &&
        typeof data.txn === "string" &&
        data.txn !== "" &&
        data.purpose === PAGE_TXN_PURPOSE
      ) {
        entry.txnId = data.txn;
        return { kind: "opened", opened: { sessionId, txnId: data.txn } };
      }
      return { kind: "failed", error: cause };
    }
    if (isUnknownSession(cause)) return { kind: "dead-session", error: cause };
    return { kind: "failed", error: cause };
  }
}

/**
 * The local-first page's work transaction: one device-scope record on this machine.
 *
 * `POST /api/local/mcp` is the device's `Caller::Owner` door, so a Required no-session call
 * (`files.*`, `runs.exec`, `browser.*`, `memory.*`, `plugins.*`, `monitor.*`, `system.*`) rides a
 * device-scope `txn.begin {purpose}` — no hidden shell and no session-bound record, which is the
 * shape the install door admits. The purpose is the page's own so a lost begin can be adopted and
 * another actor's record is never ridden.
 */
async function openLocalUmbrella(entry: UmbrellaEntry): Promise<Opened> {
  try {
    const raw = await sendToolCall(entry.grant, "txn.begin", { purpose: PAGE_TXN_PURPOSE });
    const answer = parseAnswer(raw) as { txn?: unknown } | undefined;
    if (answer === undefined || answer === null || typeof answer.txn !== "string" || answer.txn === "") {
      throw new Error("The machine did not return a transaction for the page's work.");
    }
    entry.txnId = answer.txn;
    return { sessionId: null, txnId: answer.txn };
  } catch (cause) {
    if (isTxnAlreadyOpen(cause)) {
      const data =
        cause instanceof ToolError
          ? (cause.resultData as { txn?: unknown; purpose?: unknown } | undefined)
          : undefined;
      if (
        data !== undefined &&
        data !== null &&
        typeof data.txn === "string" &&
        data.txn !== "" &&
        data.purpose === PAGE_TXN_PURPOSE
      ) {
        entry.txnId = data.txn;
        return { sessionId: null, txnId: data.txn };
      }
    }
    throw cause;
  }
}

async function ensureLocalUmbrella(entry: UmbrellaEntry): Promise<Opened> {
  if (entry.txnId !== null && entry.opening === null) {
    return { sessionId: null, txnId: entry.txnId };
  }
  if (entry.opening !== null) return entry.opening;
  const target = entry;
  const opening = openLocalUmbrella(target).finally(() => {
    if (target.opening === opening) target.opening = null;
    if (target.released && target.busy === 0) void finishRelease(target);
  });
  target.opening = opening;
  return opening;
}

/**
 * Establish the entry's session + working transaction.
 *
 * A session we already own is re-used first (after an idle/txn failure cleanup, or a lost begin):
 * beginning on it either opens a fresh record or adopts ours. A session the device reports dead
 * (`unknown_session`) is replaced with one fresh hidden session. A non-dead begin failure is thrown
 * with the device's own sentence and keeps the session id for the next call to re-begin on.
 */
async function openUmbrella(entry: UmbrellaEntry): Promise<Opened> {
  if (entry.sessionId !== null) {
    const existing = await beginOn(entry);
    if (existing.kind === "opened") return existing.opened;
    if (existing.kind === "failed") throw existing.error;
    forgetHiddenSession(entry.deviceId, entry.sessionId);
    entry.sessionId = null;
    entry.txnId = null;
  }
  const sessionId = await createHiddenSession(entry.grant);
  entry.sessionId = sessionId;
  rememberHiddenSession(entry.deviceId, sessionId);
  listenForPageHide();
  const begun = await beginOn(entry);
  if (begun.kind === "opened") return begun.opened;
  if (begun.kind === "dead-session") {
    // The session we just created is already gone; report the device's own sentence.
    forgetHiddenSession(entry.deviceId, sessionId);
    entry.sessionId = null;
    entry.txnId = null;
    throw begun.error;
  }
  // A non-dead begin refusal (too_many_txns, lost answer, foreign purpose) KEEPS the session id:
  // the next Required call re-begins on this same hidden session rather than creating another.
  // A client's `terminal.close` is itself gated without a working transaction, so trying to close
  // it here would only add a refused call; if the page never calls again, the device's session
  // reaper remains the backstop. The begin refusal is the sentence to report.
  throw begun.error;
}

async function ensureUmbrella(grant: Grant): Promise<Opened> {
  const entry = entryFor(grant);
  if (transportFor(grant.deviceId) === "local") return ensureLocalUmbrella(entry);
  if (entry.sessionId !== null && entry.txnId !== null && entry.opening === null) {
    return { sessionId: entry.sessionId, txnId: entry.txnId };
  }
  if (entry.opening !== null) return entry.opening;
  const target = entry;
  const opening = openUmbrella(target).finally(() => {
    if (target.opening === opening) target.opening = null;
    if (target.released && target.busy === 0) void finishRelease(target);
  });
  target.opening = opening;
  return opening;
}

/**
 * Re-begin once for an action whose transaction ended or vanished, sharing one in-flight recovery
 * among concurrent callers. If another caller already replaced the stale transaction, that newer
 * one is returned without another begin.
 */
async function recoverUmbrella(entry: UmbrellaEntry, staleTxnId: string): Promise<Opened> {
  if (transportFor(entry.deviceId) === "local") {
    if (entry.txnId !== null && entry.txnId !== staleTxnId) {
      return { sessionId: null, txnId: entry.txnId };
    }
    if (entry.txnId === staleTxnId) entry.txnId = null;
    if (entry.opening !== null) return entry.opening;
    const target = entry;
    const opening = openLocalUmbrella(target).finally(() => {
      if (target.opening === opening) target.opening = null;
      if (target.released && target.busy === 0) void finishRelease(target);
    });
    target.opening = opening;
    return opening;
  }
  if (entry.txnId !== null && entry.txnId !== staleTxnId && entry.sessionId !== null) {
    return { sessionId: entry.sessionId, txnId: entry.txnId };
  }
  if (entry.txnId === staleTxnId) entry.txnId = null;
  if (entry.opening !== null) return entry.opening;
  const target = entry;
  const opening = openUmbrella(target).finally(() => {
    if (target.opening === opening) target.opening = null;
    if (target.released && target.busy === 0) void finishRelease(target);
  });
  target.opening = opening;
  return opening;
}

async function finishRelease(entry: UmbrellaEntry): Promise<void> {
  clearIdle(entry);
  const sessionId = entry.sessionId;
  const txnId = entry.txnId;
  entry.sessionId = null;
  entry.txnId = null;
  if (sessionId !== null) {
    forgetHiddenSession(entry.deviceId, sessionId);
    await closeHiddenSession(entry.grant, sessionId, entry.releaseKeepalive);
    return;
  }
  // The local page's device-scope record has no hidden session to close; the owner's cleanup is
  // its own abort, which ends the working record without reverting anything it did.
  if (txnId !== null && transportFor(entry.deviceId) === "local") {
    try {
      await sendToolCall(
        entry.grant,
        "txn.abort",
        {
          txn: txnId,
          reason:
            entry.releaseReason === "idle"
              ? "the operator page's work transaction was idle"
              : "the operator page released its work transaction"
        },
        { keepalive: entry.releaseKeepalive }
      );
    } catch {
      /* best effort: the device's own transaction reaper ends an unreachable record */
    }
  }
}

function finishAction(entry: UmbrellaEntry): void {
  if (entry.busy > 0) return;
  if (entry.released) {
    void finishRelease(entry);
    return;
  }
  scheduleIdle(entry);
}

/**
 * Close one device's hidden session now (or as soon as its in-flight calls settle), freeing its
 * session and transaction slots. A later Required call on that device creates a fresh umbrella.
 * Never rejects; cleanup failures are the device reaper's to finish.
 */
export async function releasePageTxn(deviceId: string, options: ReleaseOptions = {}): Promise<void> {
  const entry = entries.get(deviceId);
  if (entry === undefined) return;
  entries.delete(deviceId);
  entry.released = true;
  entry.releaseKeepalive = options.keepalive === true;
  entry.releaseReason = options.reason ?? "release";
  clearIdle(entry);
  if (entry.busy > 0 || entry.opening !== null) return; // finishAction / the opener's finally closes it
  await finishRelease(entry);
}

/** Test seam: forget every umbrella without issuing calls or leaving timers behind. */
export function resetPageTxnForTest(): void {
  for (const entry of entries.values()) clearIdle(entry);
  entries.clear();
  hiddenSessionIdsByDevice.clear();
}

/** Whether a `terminal.list` row is the page's hidden work session. */
export function isHiddenPageSessionRow(row: unknown, deviceId?: string): boolean {
  if (row === null || typeof row !== "object") return false;
  const candidate = row as { id?: unknown; goal?: unknown };
  if (
    typeof candidate.id === "string" &&
    deviceId !== undefined &&
    hiddenSessionIdsByDevice.get(deviceId)?.has(candidate.id) === true
  ) {
    return true;
  }
  const goal = candidate.goal;
  if (typeof goal === "string") return goal === PAGE_TXN_SESSION_GOAL;
  if (goal !== null && typeof goal === "object") {
    const text = (goal as { text?: unknown }).text;
    return typeof text === "string" && text === PAGE_TXN_SESSION_GOAL;
  }
  return false;
}

/** Remove the hidden session from a `terminal.list` row list (UI filter; transport also filters). */
export function filterPageSessions<T>(rows: readonly T[], deviceId?: string): T[] {
  return rows.filter((row) => !isHiddenPageSessionRow(row, deviceId));
}

/**
 * Remove the hidden session from a raw `terminal.list` answer. The device still lists it (and other
 * clients may see it); the page's own readers must never draw or auto-attach it. Both the full-list
 * and the revision-delta shapes are filtered; any other answer is returned untouched.
 */
export function filterTerminalListAnswer(text: string, deviceId?: string): string {
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    return text;
  }
  if (Array.isArray(parsed)) {
    const kept = filterPageSessions(parsed, deviceId);
    return kept.length === parsed.length ? text : JSON.stringify(kept);
  }
  if (parsed !== null && typeof parsed === "object") {
    const record = parsed as { items?: unknown };
    if (Array.isArray(record.items)) {
      const kept = filterPageSessions(record.items, deviceId);
      return kept.length === record.items.length ? text : JSON.stringify({ ...record, items: kept });
    }
  }
  return text;
}

/**
 * The page's one transport entry: `callTool`.
 *
 * Required no-session calls ride the per-device umbrella; everything else is the same `/mcp`
 * exchange as before. The manager's own `terminal.create`/`txn.begin`/`terminal.close` calls go
 * through `sendToolCall`, so they never recurse or get tagged.
 */
export async function runPageTxnCall(
  grant: Grant,
  name: string,
  args: Record<string, unknown>,
  options: CallOptions = {}
): Promise<string> {
  if (!pageTxnNeeded(name, args)) {
    const answer = await sendToolCall(grant, name, args, options);
    return name === "terminal.list" ? filterTerminalListAnswer(answer, grant.deviceId) : answer;
  }
  const entry = entryFor(grant);
  entry.busy += 1;
  clearIdle(entry);
  try {
    const opened = await ensureUmbrella(grant);
    try {
      return await sendToolCall(grant, name, { ...args, txn: opened.txnId }, options);
    } catch (cause) {
      if (txnFailureOf(cause, name) === null) throw cause;
      // One re-begin and one retry. A second transaction failure is the answer: no loop.
      const recovered = await recoverUmbrella(entry, opened.txnId);
      try {
        return await sendToolCall(grant, name, { ...args, txn: recovered.txnId }, options);
      } catch (retryCause) {
        if (txnFailureOf(retryCause, name) !== null && entry.txnId === recovered.txnId) {
          entry.txnId = null;
        }
        throw retryCause;
      }
    }
  } finally {
    entry.busy -= 1;
    finishAction(entry);
  }
}
