import { useEffect } from "react";
import { callTool, ToolError, type Grant } from "./terminal";
import { jsonRpcFailureSentence } from "./jsonRpcFailure";
import { releasePageTxn } from "./terminalTxn";
import { message } from "./format";
import type { SessionListEntry } from "./sessionActivity";

export { filterPageSessions } from "./terminalTxn";

/** A `tr(zh, en)` picker; helpers default to English so non-localized callers and tests stay unchanged. */
export type Tr = (zh: string, en: string) => string;
const EN: Tr = (_zh, en) => en;

/**
 * Close the page's hidden work session when the device-keyed workspace unmounts.
 *
 * The workspace is keyed by device, so a machine switch or the page leaving unmounts it. The
 * device's `close_with_txn` ends the session's transaction with it; the device's idle reaper is
 * the safety net when the page dies without running this. `releasePageTxn` never throws.
 */
export function useReleasePageTxnOnUnmount(grantRef: { current: Grant }): void {
  useEffect(() => {
    const deviceId = grantRef.current.deviceId;
    return () => {
      void releasePageTxn(deviceId, { reason: "workspace-unmount" });
    };
  }, [grantRef]);
}

/**
 * Whether the empty session list may be polled right now.
 *
 * The poll is a call the console makes on its own behalf; it is marked `poll` and leaves the audit
 * and the live stream alone, so it runs only when all four facts hold: the Terminal page is the one in front (the workspace
 * stays mounted on every other page), the document itself is not hidden (a background tab is a poll
 * with no reader), the machine is reachable, and the list is empty (a session's own tab probe is what
 * notices one closing). Named as a value so the rule can be tested without a rendered page.
 */
export function shouldPollSessions(state: {
  visible: boolean;
  documentVisible: boolean;
  offline: boolean;
  sessions: number;
}): boolean {
  return state.visible && state.documentVisible && !state.offline && state.sessions === 0;
}

/** Whether the document is in front; a document that cannot answer is treated as visible. */
export function documentIsVisible(): boolean {
  return typeof document === "undefined" || document.visibilityState !== "hidden";
}

/**
 * Whether a refused `terminal.read` is a device from before one of its optional fields.
 *
 * The field is named outright by some devices and rejected as an unknown argument or against an
 * older input schema by others; both mean the same thing, and both earn the one retry that drops
 * the field for the rest of the grant.
 */
export function refusesField(cause: unknown, field: "wait_ms" | "limit"): boolean {
  return (
    cause instanceof ToolError &&
    (cause.message.includes(field) ||
      /unknown field|unknown argument|additional propert|input schema/i.test(cause.message))
  );
}

/** The purpose the device records for a shell this page opened. */
export const TERMINAL_SESSION_PURPOSE = "the operator's terminal session";

/**
 * Open one session and bind the transaction that lets this page work it.
 *
 * The device classifies the page's mesh principal as a client, so `terminal.write`/`read`/`resize`
 * require the session's working transaction (`TxnPolicy::Required`). `terminal.create` is the one
 * bootstrap that opens the session; `txn.begin` binds the transaction before a tab or read pump can
 * name the session, and `terminal.close` ends that transaction with the session.
 *
 * A session whose transaction did not begin is not a tab. The just-created session is closed when
 * the device permits it — without a working transaction that close is gated too — and the refusal
 * that stopped the open is thrown for the page to report.
 */
export async function openTerminalSession(
  grant: Grant,
  args: Record<string, unknown>,
  tr: Tr = EN
): Promise<{ session: string; kind: string; startedAtMs: number }> {
  let created: string | null = null;
  try {
    const answer = JSON.parse(await callTool(grant, "terminal.create", args));
    const session = answer.id as string;
    created = session;
    const startedAtMs = Date.now();
    const begun = JSON.parse(
      await callTool(grant, "txn.begin", { session, purpose: TERMINAL_SESSION_PURPOSE })
    );
    if (typeof begun?.txn !== "string" || begun.txn.length === 0) {
      throw new Error(tr("机器没有为此会话返回事务。", "The machine did not return a transaction for this session."));
    }
    return { session, kind: String(args.kind), startedAtMs };
  } catch (cause) {
    if (created !== null) {
      try {
        await callTool(grant, "terminal.close", { id: created });
      } catch {
        /* best effort: the refusal that stopped the open is the one to report */
      }
    }
    throw cause;
  }
}

/**
 * One `terminal.read` answer.
 *
 * `alive` and the two end facts are absent on an older device. That is not a dead tab: only an
 * explicit `alive: false` marks one ended, because a device that never sends the field is telling
 * the client nothing, not that the session is gone.
 */
export type ReadAnswer = {
  data?: string;
  cursor?: number;
  alive?: boolean;
  exit_code?: number | null;
  signal?: string | null;
};

/** The sentence a tab shows once its session ended, naming only what the device reported. */
export function endedSentence(
  read: Pick<ReadAnswer, "exit_code" | "signal">,
  tr: Tr = EN
): string {
  const tail = tr(" 以上输出是它最后打印的内容。", " The output above is what it printed.");
  if (typeof read.exit_code === "number") {
    return tr(
      `会话已结束，退出码为 ${read.exit_code}。${tail}`,
      `The session ended with exit code ${read.exit_code}.${tail}`
    );
  }
  if (typeof read.signal === "string" && read.signal !== "") {
    return tr(
      `会话已结束，终止信号为 ${read.signal}。${tail}`,
      `The session ended on signal ${read.signal}.${tail}`
    );
  }
  return tr(`会话已结束。${tail}`, `The session ended.${tail}`);
}

/** The three kinds `terminal.create` accepts, and the shape of the form each one needs. */
export type ConnectKind = "pty" | "ssh" | "serial";

/**
 * What the connect dialog holds while it is open.
 *
 * The password and the key path live here and nowhere else: they are put into one `terminal.create`
 * call and dropped when the dialog closes. Nothing about this draft is persisted — not a preset, not
 * `localStorage`, not the URL.
 */
export type ConnectDraft = {
  kind: ConnectKind;
  host: string;
  port: string;
  user: string;
  /** Exactly one credential is sent for SSH; this is which one the operator is filling in. */
  auth: "password" | "key";
  password: string;
  key_path: string;
  port_path: string;
  baud: string;
  parity: "none" | "odd" | "even";
  data_bits: "5" | "6" | "7" | "8";
  stop_bits: "1" | "2";
};

export type Connect = {
  draft: ConnectDraft;
  /** The preset this dialog was opened from, when there was one; it names the tab. */
  name: string | null;
  error: string | null;
  busy: boolean;
};

export const NEW_CONNECT: ConnectDraft = {
  kind: "pty",
  host: "",
  port: "22",
  user: "",
  auth: "password",
  password: "",
  key_path: "",
  port_path: "",
  baud: "115200",
  parity: "none",
  data_bits: "8",
  stop_bits: "1"
};

/** A preset's own form: the connection's shape, never a credential. */
export type Preset = {
  name: string;
  kind: ConnectKind;
  host: string;
  port: string;
  user: string;
  port_path: string;
  baud: string;
};

export const NEW_PRESET: Preset = { name: "", kind: "pty", host: "", port: "22", user: "", port_path: "", baud: "115200" };

/** A design token as the page computed it; the fallback only runs where the sheet is absent (jsdom). */
function token(name: string, fallback: string): string {
  if (typeof document === "undefined") return fallback;
  const value = getComputedStyle(document.documentElement).getPropertyValue(name).trim();
  return value === "" ? fallback : value;
}

/**
 * The xterm theme IS the page's palette, not a second one.
 *
 * The canvas is the page's sheet (`--term-canvas`) and the ink is the page's ink; the ANSI colours
 * are the canonical --term-* tokens (device/ui). There is one palette, so nothing here asks the OS
 * for a scheme. The old theme painted a black canvas in both themes, which is the
 * black-terminal-on-a-white-page defect the canonical palette's header records.
 */
export function terminalTheme() {
  const canvas = token("--term-canvas", "#ffffff");
  const ink = token("--ink", "#1d1d1f");
  return {
    background: canvas,
    foreground: ink,
    cursor: token("--accent", "#1d1d1f"),
    cursorAccent: canvas,
    selectionBackground: token("--term-selection", "rgba(11,98,196,.14)"),
    black: token("--term-black", "#1d1d1f"),
    red: token("--term-red", "#c0392b"),
    green: token("--term-green", "#1a7f37"),
    yellow: token("--term-yellow", "#8a5a00"),
    blue: token("--term-blue", "#0b62c4"),
    magenta: token("--term-magenta", "#8331a0"),
    cyan: token("--term-cyan", "#0e7490"),
    white: token("--term-white", "#44403c"),
    brightBlack: token("--ink-muted", "#69696e"),
    brightRed: token("--term-red", "#c0392b"),
    brightGreen: token("--term-green", "#1a7f37"),
    brightYellow: token("--term-yellow", "#8a5a00"),
    brightBlue: token("--term-blue", "#0b62c4"),
    brightMagenta: token("--term-magenta", "#8331a0"),
    brightCyan: token("--term-cyan", "#0e7490"),
    brightWhite: ink
  };
}

/**
 * How a match reads on the terminal: the page's selection wash for every match, the accent for the
 * one the search is on. The addon draws nothing without this object — a search would select a line
 * and `clearDecorations()` would have nothing to clear — so the two requirements travel together.
 */
export function searchDecorations() {
  return {
    matchBackground: token("--term-selection", "rgba(11,98,196,.14)"),
    matchBorder: token("--accent", "#1d1d1f"),
    matchOverviewRuler: token("--accent", "#1d1d1f"),
    activeMatchBackground: token("--accent-soft", "#f2f2f5"),
    activeMatchBorder: token("--accent", "#1d1d1f"),
    activeMatchColorOverviewRuler: token("--accent", "#1d1d1f")
  };
}

/** A session id as a file stem: ids are usually safe, but a name from the device is still its data. */
export function safeSession(session: string): string {
  return session.replace(/[^A-Za-z0-9._-]+/g, "_") || "session";
}

/**
 * The tail of a session id, short enough for a tab: "session-3" -> "3", "t1" -> "1".
 *
 * A tab's label is console-local ("pty · 12m"), so with two shells open the strip alone cannot say
 * which device session a tab belongs to; the Sessions list speaks in ids. This is the bridge between
 * them.
 */
export function shortSession(session: string): string {
  const digits = /(\d+)$/.exec(session);
  if (digits) return digits[1];
  return session.slice(-4);
}

/**
 * The sentence a refused call deserves, or `null` when the failure was not a refusal.
 *
 * The console checks the operator's session before the frame leaves (HTTP 403 with a code), and the
 * device checks the same session again (a JSON-RPC error, code -32001 or -32002). Both are named here
 * so a page never has to match English to know which of the three failures it is. **THE OPERATOR
 * SIGNS NO GRANT FOR A WORKSPACE PAGE**: the remedy is a fresh console session, never a form.
 */
export function sessionRefusal(cause: unknown, tr: Tr = EN): string | null {
  if (!(cause instanceof ToolError)) return null;
  if (cause.status === 403) {
    switch (cause.message) {
      case "grant_expired":
        return tr(
          "调用到达机器前会话已过期。请重新加载页面。",
          "The session expired before the call reached the machine. Reload the page."
        );
      case "invalid_grant_signature":
        return tr(
          "机器拒绝了此会话的签名。请重新加载页面。",
          "The machine refused this session's signature. Reload the page."
        );
      case "grant_device_mismatch":
        return tr(
          "此会话属于另一台机器。请重新选择机器。",
          "This session is for another machine. Pick the machine again."
        );
      case "tool not permitted by grant":
        return tr("此会话无权使用这个工具。", "This session does not cover this tool.");
      default:
        return tr(
          `机器拒绝了此调用：${cause.message}。请重新加载页面。`,
          `The machine refused this call: ${cause.message}. Reload the page.`
        );
    }
  }
  if (cause.code === -32001) {
    return (
      jsonRpcFailureSentence(cause, tr) ??
      tr(
        `机器拒绝了此调用：${cause.message}。请检查权限后重试。`,
        `The machine refused this call: ${cause.message}. Check the permissions, then try again.`
      )
    );
  }
  if (cause.code === -32002) {
    return (
      jsonRpcFailureSentence(cause, tr) ??
      tr(
        `此会话不允许破坏性调用：${cause.message}。没有执行任何操作。`,
        `This session does not consent to destructive calls: ${cause.message}. Nothing ran.`
      )
    );
  }
  return null;
}

/** The holder kinds that make a session a client's rather than this page's. */
const CLIENT_HOLDER_KINDS: ReadonlySet<string> = new Set(["mesh", "token", "grant"]);

/**
 * Whether a session belongs to a client rather than to this page.
 *
 * A session's holder names the door that opened it. `mesh` (a paired machine's page or another
 * client), `token` (an AI client's token) and `grant` (a signed grant) are client-held, so the page
 * never auto-attaches or polls one. `install`, `panel` and `console` are the machine's own doors and
 * the operator's page; a missing or unknown holder is an older device's row, which stays attachable.
 * The device still decides whether a manual attach is allowed; this keeps the page from trying one
 * on its own.
 */
export function isClientOwnedSession(entry: Pick<SessionListEntry, "holder">): boolean {
  return entry.holder?.kind !== undefined && CLIENT_HOLDER_KINDS.has(entry.holder.kind);
}

/** A refused session or transaction the page stops on, named by the device's code word. */
export type SessionAccessCode =
  | "session_not_owned"
  | "txn_required"
  | "session_required"
  | "txn_session_mismatch"
  | "txn_unknown"
  | "txn_ended";

const SESSION_ACCESS_WORDS =
  /\b(session_not_owned|txn_required|session_required|txn_session_mismatch|txn_unknown|txn_ended)\b/;

/**
 * What the page says when the machine refuses this session or its transaction.
 *
 * Every sentence names the condition and the next action. They are distinct from a console or grant
 * refusal (`sessionRefusal`): a fresh grant does not give the page a session another client owns or a
 * transaction that ended, so the page stops rather than retrying.
 */
const SESSION_ACCESS_SENTENCES: Record<SessionAccessCode, readonly [zh: string, en: string]> = {
  session_not_owned: [
    "只有打开此会话的客户端才能读取或更改它 (session_not_owned)。本页已停止使用它。请新建会话，或分离此标签页。",
    "Only the client that opened this session can read or change it (session_not_owned). The page stopped using it. Open a new session, or detach this tab."
  ],
  txn_required: [
    "此会话没有本页可用的工作事务 (txn_required)。它可能属于其他客户端，或事务已结束。本页已停止使用它。请新建会话，或重试。",
    "This session has no working transaction the page can use (txn_required). Another client may own it, or its transaction ended. The page stopped using it. Open a new session, or try again."
  ],
  session_required: [
    "此会话没有本页可用的工作事务 (session_required)。它可能属于其他客户端，或事务已结束。本页已停止使用它。请新建会话，或重试。",
    "This session has no working transaction the page can use (session_required). Another client may own it, or its transaction ended. The page stopped using it. Open a new session, or try again."
  ],
  txn_unknown: [
    "此会话的事务已不存在 (txn_unknown)。机器可能已重启。本页已停止使用它。请新建会话。",
    "The session's transaction is gone (txn_unknown). The machine may have restarted. The page stopped using it. Open a new session."
  ],
  txn_ended: [
    "此会话的事务已不存在 (txn_ended)。机器可能已重启。本页已停止使用它。请新建会话。",
    "The session's transaction is gone (txn_ended). The machine may have restarted. The page stopped using it. Open a new session."
  ],
  txn_session_mismatch: [
    "此会话的事务属于另一个会话 (txn_session_mismatch)。本页已停止使用它。请新建会话，或重试。",
    "This session's transaction belongs to another session (txn_session_mismatch). The page stopped using it. Open a new session, or try again."
  ]
};

/**
 * The sentence a refused session or transaction deserves, or `null` for any other failure.
 *
 * Sessions and transactions are bound to their holder (O9): the page cannot read or change a session
 * another client owns, and cannot use a transaction that ended or belongs to another session. The
 * device answers these with its own tool refusal (`fromDevice`) whose message carries one code word
 * (`terminal.read: txn_required: ...`). Unlike a console or grant refusal, the remedy is not a fresh
 * grant: repeating the same call only repeats the refusal, so the caller stops and says what
 * happened. A console or grant refusal and every non-device failure return `null` and take their own
 * path.
 */
export function sessionAccessRefusal(
  cause: unknown,
  tr: Tr = EN
): { code: SessionAccessCode; sentence: string } | null {
  if (!(cause instanceof ToolError) || !cause.fromDevice) return null;
  const found = SESSION_ACCESS_WORDS.exec(cause.message);
  if (!found) return null;
  const code = found[1] as SessionAccessCode;
  const [zh, en] = SESSION_ACCESS_SENTENCES[code];
  return { code, sentence: tr(zh, en) };
}

/** A failure that is the link, not the permission and not the session. */
export function unreachableSentence(cause: unknown, tr: Tr = EN): string {
  if (cause instanceof ToolError && cause.status === 401) {
    return tr(
      "会话已过期，调用未到达机器。请重新加载页面。",
      "The session expired, so the call did not reach the machine. Reload the page."
    );
  }
  if (cause instanceof ToolError && cause.status === 404) {
    return tr(
      "控制台已没有这台机器：它已从群组中移除。",
      "The console no longer has this machine: it was removed from the fleet."
    );
  }
  return tr(
    `机器无法连接：${message(cause)}。标签页会保留输出，等机器恢复响应后继续。`,
    `The machine is unreachable: ${message(cause)}. The tab keeps its output and resumes when the machine answers again.`
  );
}

/**
 * The sentence a failed `terminal.*` call deserves, whichever call asked: the refusal when the
 * console or the machine refused this session, and the link's own sentence otherwise. One mapping
 * for every call site, so the sessions list and a tab never describe the same failure two ways.
 */
export function terminalFault(cause: unknown, tr: Tr = EN): string {
  const refused = sessionRefusal(cause, tr);
  if (refused !== null) return refused;
  const access = sessionAccessRefusal(cause, tr);
  if (access !== null) return access.sentence;
  const rpc = jsonRpcFailureSentence(cause, tr);
  if (rpc !== null) return rpc;
  // A device tool refusal is an answer, not a dead link: callers that classify the failure as a
  // machine refusal label it as such, and this sentence must agree with them instead of saying
  // the machine is unreachable.
  if (cause instanceof ToolError && cause.fromDevice) {
    return tr(
      `机器拒绝了此调用：${cause.message}。请查看机器的原始应答，处理后重试。`,
      `The machine refused this call: ${cause.message}. Read the machine's answer and try again after fixing it.`
    );
  }
  return unreachableSentence(cause, tr);
}

/**
 * The arguments one dialog draft implies.
 *
 * The device's `terminal.create` has `additionalProperties: false` and refuses a field another kind
 * owns by name (`kind ssh takes host, port, user, auth …`), so each kind sends only its own fields:
 * pty nothing, ssh the four connection fields plus one `auth`, serial the port path and its framing.
 */
export function connectArguments(
  draft: ConnectDraft,
  tr: Tr = EN
): { args: Record<string, unknown> } | { error: string } {
  if (draft.kind === "ssh") {
    const host = draft.host.trim();
    const user = draft.user.trim();
    const port = Number(draft.port.trim());
    if (!host) return { error: tr("SSH 会话需要主机地址。", "An SSH session needs a host.") };
    if (!Number.isInteger(port) || port < 1 || port > 65535) {
      return {
        error: tr(
          "端口必须是 1 到 65535 之间的整数（SSH 默认 22）。",
          "The port must be a whole number from 1 to 65535 (22 is the SSH default)."
        )
      };
    }
    if (!user) return { error: tr("SSH 会话需要用户名。", "An SSH session needs a user.") };
    if (draft.auth === "password") {
      if (draft.password === "") {
        return {
          error: tr(
            "请输入密码，或改选密钥路径。",
            "Type the password, or choose a key path instead."
          )
        };
      }
      return {
        args: { kind: "ssh", host, port, user, auth: { kind: "password", password: draft.password } }
      };
    }
    const path = draft.key_path.trim();
    if (!path) {
      return {
        error: tr(
          "请输入机器上私钥的绝对路径，或改选密码。",
          "Enter the absolute path to the private key on the machine, or choose a password."
        )
      };
    }
    if (!isAbsolutePath(path)) {
      return {
        error: tr(
          "机器需要绝对路径的密钥，例如 /home/operator/.ssh/id_ed25519 或 C:\\Users\\operator\\.ssh\\id_ed25519。",
          "The machine needs an absolute key path, e.g. /home/operator/.ssh/id_ed25519 or C:\\Users\\operator\\.ssh\\id_ed25519."
        )
      };
    }
    return { args: { kind: "ssh", host, port, user, auth: { kind: "key", path } } };
  }
  if (draft.kind === "serial") {
    const port = draft.port_path.trim();
    if (!port) {
      return {
        error: tr(
          "serial 会话需要端口路径，例如 COM3 或 /dev/ttyUSB0。",
          "A serial session needs the port path, e.g. COM3 or /dev/ttyUSB0."
        )
      };
    }
    const baud = Number(draft.baud.trim());
    if (!Number.isInteger(baud) || baud < 1 || baud > 4_000_000) {
      return {
        error: tr(
          "波特率必须是 1 到 4000000 之间的整数。",
          "The baud rate must be a whole number from 1 to 4000000."
        )
      };
    }
    return {
      args: {
        kind: "serial",
        port,
        baud,
        parity: draft.parity,
        data_bits: Number(draft.data_bits),
        stop_bits: Number(draft.stop_bits)
      }
    };
  }
  return { args: { kind: "pty" } };
}

/** The device reads its keys from its own filesystem, so a relative path is a refusal, not a lookup. */
function isAbsolutePath(text: string): boolean {
  return text.startsWith("/") || /^[A-Za-z]:[\\/]/.test(text) || text.startsWith("\\\\");
}
