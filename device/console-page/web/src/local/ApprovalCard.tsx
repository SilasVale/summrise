/**
 * One approval card (design/page.md §3.3): amber wait tint, `等待确认` tag, countdown, the
 * scrubbed args block, and — only on this local machine while the feed is live and the task state
 * allows — the two decisions `允许一次` (the one confirm CTA, #c2410c) and `拒绝`.
 *
 * The card never shows `approval_id`, never offers "always allow" and never edits arguments: the
 * note `仅本次调用 · 参数不可改` is linked to both buttons. A remote target renders read-only with
 * no buttons; an offline feed disables decisions until the event stream is back; a pending card
 * past its expiry reads `已过期` and waits for the record to reconcile.
 */
import { AI_COPY } from "./localAiCopy";
import {
  aiApprovalView,
  type AiApproval,
  type AiApprovalState,
  type AiCallView,
  type AiTaskState
} from "./localAiModel";

export type ApprovalCardProps = {
  approval: AiApproval;
  /** The bound call view, when the call is in the task's call list (title/plan step). */
  call?: AiCallView | null;
  targetLocal: boolean;
  feedLive: boolean;
  taskState: AiTaskState | null;
  nowMs: number;
  busy?: boolean;
  /** One named failure sentence from the last decision attempt (never the raw server text). */
  error?: string | null;
  onDecide?: (approvalId: string, decision: "allow_once" | "deny") => void;
};

const APPROVAL_STATE_TEXT: Record<AiApprovalState, string> = {
  pending: AI_COPY.pendingTag,
  allowed_once: AI_COPY.allowedOnce,
  denied: AI_COPY.denied,
  expired: "已过期",
  cancelled: "已取消",
  unavailable: AI_COPY.unavailable
};

/**
 * Split a scrubbed args summary into the dark args block's lines: the command/first line and an
 * optional `cwd`. Parses `key=value` pairs or JSON; never treats the text as markup.
 */
export function approvalArgsLines(argsSummary: string): { command: string; cwd: string | null } {
  const raw = (argsSummary ?? "").replace(/[\u0000-\u001f\u007f]+/g, " ").trim();
  if (raw === "") return { command: "", cwd: null };
  let fields: Record<string, string> = {};
  if (raw.startsWith("{")) {
    try {
      const parsed = JSON.parse(raw) as unknown;
      if (parsed !== null && typeof parsed === "object" && !Array.isArray(parsed)) {
        for (const [key, value] of Object.entries(parsed as Record<string, unknown>)) {
          if (typeof value === "string") fields[key] = value;
        }
      }
    } catch {
      fields = {};
    }
  }
  if (Object.keys(fields).length === 0) {
    const pair = /([A-Za-z_][\w.-]*)\s*[=:]\s*("[^"]*"|'[^']*'|[^,;]+)/g;
    let match: RegExpExecArray | null;
    while ((match = pair.exec(raw)) !== null) {
      fields[match[1]!] = (match[2] ?? "").trim().replace(/^["']|["']$/g, "");
    }
  }
  const pick = (...keys: string[]): string => {
    for (const key of keys) {
      const value = fields[key];
      if (typeof value === "string" && value.trim() !== "") return value.trim();
    }
    return "";
  };
  const cwd = pick("cwd", "workdir", "dir") || null;
  const command = (pick("text", "command", "cmd", "script", "expression", "selector") || raw).split(/\r?\n/)[0] ?? "";
  const clamp = (value: string, max: number) => (value.length > max ? value.slice(0, max) : value);
  return { command: clamp(command, 100), cwd: cwd === null ? null : clamp(cwd, 100) };
}

function blockedNote(blockedBy: ReturnType<typeof aiApprovalView>["blockedBy"]): string | null {
  switch (blockedBy) {
    case "remote":
      return AI_COPY.remoteReadOnly;
    case "offline":
      return AI_COPY.offlineDecision;
    case "task_ended":
      return AI_COPY.taskEnded;
    case "handed_over":
      return AI_COPY.handedOverPause;
    case "expired":
      return AI_COPY.expiredSync;
    default:
      return null;
  }
}

export function ApprovalCard({ approval, call, targetLocal, feedLive, taskState, nowMs, busy = false, error = null, onDecide }: ApprovalCardProps) {
  const view = aiApprovalView(approval, { targetLocal, nowMs, feedLive, taskState });
  const title = call?.title ?? `${approval.tool || "tool"}${approval.argsSummary !== "" ? ` · ${approval.argsSummary}` : ""}`;
  const args = approvalArgsLines(approval.argsSummary);
  const noteId = `lf-approval-note-${approval.approvalId.replace(/[^A-Za-z0-9_-]/g, "_")}`;
  const stateLabel = APPROVAL_STATE_TEXT[view.state];
  const showCountdown = approval.expiresAtMs !== null && (view.state === "pending" || view.state === "expired");
  const showButtons = view.state === "pending" && view.actionable;
  const blocked = blockedNote(view.blockedBy);
  const decide = (decision: "allow_once" | "deny") => {
    if (!view.actionable || busy || onDecide === undefined) return;
    onDecide(approval.approvalId, decision);
  };
  return (
    <article
      className="lf-approval"
      data-lf-approval={approval.approvalId}
      data-lf-approval-state={view.state}
      data-lf-approval-actionable={view.actionable ? "true" : "false"}
      aria-label={`${AI_COPY.pendingTag} · ${title}`}
    >
      <div className="lf-approval-head">
        <span className="lf-approval-title">{title}</span>
        <span className="lf-approval-tag" data-lf-approval-tag="true">
          {stateLabel}
        </span>
        {showCountdown && approval.expiresAtMs !== null ? (
          <span className="lf-approval-countdown" data-lf-approval-countdown="true">
            {view.state === "expired" ? AI_COPY.expiredSync : AI_COPY.remaining(view.remainingSeconds)}
          </span>
        ) : null}
      </div>
      <div className="lf-approval-meta">
        <code>{approval.tool || "tool"}</code>
        {approval.client !== null ? <span>· {approval.client.name}</span> : null}
        {approval.sessionId !== null ? <span>· {approval.sessionId}</span> : null}
      </div>
      {args.command !== "" || args.cwd !== null ? (
        <div className="lf-approval-args" data-lf-approval-args="true">
          {args.command !== "" ? (
            <div>
              <span className="lf-approval-prompt" aria-hidden="true">
                $
              </span>
              {args.command}
            </div>
          ) : null}
          {args.cwd !== null ? <div className="lf-approval-cwd">cwd {args.cwd}</div> : null}
        </div>
      ) : null}
      {showButtons && onDecide !== undefined ? (
        <div className="lf-approval-actions">
          <button
            type="button"
            className="lf-approval-btn lf-approval-btn-confirm"
            data-lf-approval-allow="true"
            disabled={busy}
            aria-describedby={noteId}
            onClick={() => decide("allow_once")}
          >
            {busy ? AI_COPY.deciding : AI_COPY.allowOnce}
          </button>
          <button
            type="button"
            className="lf-approval-btn"
            data-lf-approval-deny="true"
            disabled={busy}
            aria-describedby={noteId}
            onClick={() => decide("deny")}
          >
            {AI_COPY.deny}
          </button>
          <span className="lf-approval-actions-gap" />
        </div>
      ) : null}
      {view.state === "pending" && blocked !== null ? (
        <p className="lf-approval-readonly" data-lf-approval-blocked={view.blockedBy ?? ""}>
          {blocked}
        </p>
      ) : null}
      {error !== null && error !== "" ? (
        <p className="lf-approval-error" role="alert" data-lf-approval-error="true">
          {error}
        </p>
      ) : null}
      <p className="lf-approval-note" id={noteId}>
        {AI_COPY.immutableNote}
        {approval.expiresAtMs !== null && view.state === "pending" ? ` · ${AI_COPY.remaining(view.remainingSeconds)}` : ""}
      </p>
    </article>
  );
}
