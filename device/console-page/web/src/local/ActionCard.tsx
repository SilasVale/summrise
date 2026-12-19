/**
 * One action card in the AI-ops sidebar (design/page.md §3.2): the readable unit of work.
 *
 * A card is title + tool + scrubbed args summary + closed state word + duration/elapsed; tapping
 * expands the detail without changing the route or any task state. It never carries an
 * `aria-current` (only the navigation groups do), never renders HTML from task/args text, never
 * shows `browser.type` text (the server's scrubbed summary omits it; the pure title never reads
 * it) and never offers an "always allow".
 */
import { useState } from "react";
import { AI_COPY } from "./localAiCopy";
import { aiElapsedClock, type AiCallState, type AiCallView, type AiWindowKind } from "./localAiModel";
import { CheckIcon, EyeIcon, XIcon } from "./aiIcons";

export type ActionCardProps = {
  call: AiCallView;
  defaultOpen?: boolean;
  onFocusWindow?: (window: AiWindowKind) => void;
};

function formatDuration(call: AiCallView): string | null {
  if (call.state === "running" && call.elapsedMs !== null) return aiElapsedClock(call.elapsedMs);
  if (call.durationMs !== null) {
    if (call.durationMs < 60_000) return `${(call.durationMs / 1000).toFixed(1)}s`;
    return aiElapsedClock(call.durationMs);
  }
  return null;
}

function StateIcon({ state }: { state: AiCallState }) {
  if (state === "running") return <span className="lf-spin" aria-hidden="true" />;
  if (state === "done") return <CheckIcon size={10} />;
  if (state === "failed" || state === "denied" || state === "refused" || state === "expired") return <XIcon size={9} />;
  if (state === "waiting") return <EyeIcon size={10} />;
  return <span aria-hidden="true">·</span>;
}

function windowLabel(window: AiWindowKind | null): string | null {
  if (window === null) return null;
  return window === "browser"
    ? AI_COPY.browserSession
    : window === "terminal"
      ? AI_COPY.terminalSession(1)
      : window === "files"
        ? AI_COPY.filesWindow
        : window === "runs"
          ? AI_COPY.runsWindow
          : AI_COPY.screenWindow;
}

export function ActionCard({ call, defaultOpen = false, onFocusWindow }: ActionCardProps) {
  const [open, setOpen] = useState(defaultOpen);
  const stateLabel = AI_COPY.callState[call.state];
  const duration = formatDuration(call);
  const target = windowLabel(call.window);
  const detailId = `lf-call-detail-${call.trace.replace(/[^A-Za-z0-9_-]/g, "_")}`;
  return (
    <article className="lf-call" data-lf-call={call.trace} data-lf-call-state={call.state}>
      <button
        type="button"
        className="lf-call-head"
        aria-expanded={open}
        aria-controls={detailId}
        data-lf-call-toggle="true"
        onClick={() => setOpen((value) => !value)}
      >
        <span className="lf-call-ico" aria-hidden="true">
          <StateIcon state={call.state} />
        </span>
        <span className="lf-call-main">
          <span className="lf-call-row">
            <span className="lf-call-title">{call.title}</span>
            <span className="lf-call-state">{stateLabel}</span>
          </span>
          <span className="lf-call-meta">
            <code>{call.tool || "tool"}</code>
            {call.meta !== "" ? (
              <>
                <span className="lf-call-meta-sep" aria-hidden="true">
                  ·
                </span>
                <span>{call.meta}</span>
              </>
            ) : null}
          </span>
        </span>
        {duration !== null ? (
          <span className="lf-call-time" aria-hidden="true">
            {duration}
          </span>
        ) : null}
      </button>
      {open ? (
        <div className="lf-call-detail" id={detailId} data-lf-call-detail="true">
          <span>
            <b>{AI_COPY.operationDisplay}</b> · {call.tool || "tool"}
            {call.call.planStep !== null ? ` · 步骤 ${call.call.planStep + 1}` : ""}
          </span>
          {call.meta !== "" ? <span>{call.meta}</span> : null}
          {target !== null ? <span>{target}</span> : null}
          {call.call.errorKind !== null ? <span>error_kind: {call.call.errorKind}</span> : null}
          {call.call.outcome !== null ? <span>outcome: {call.call.outcome}</span> : null}
          {call.call.reason !== null ? <span>{call.refusal ?? `reason: ${call.call.reason}`}</span> : null}
          {call.refusal !== null ? <span className="lf-call-refusal">{call.refusal}</span> : null}
          {onFocusWindow !== undefined && call.window !== null ? (
            <button type="button" className="lf-link" data-lf-call-focus={call.trace} onClick={() => onFocusWindow(call.window!)}>
              {target ?? AI_COPY.operationDisplay}
            </button>
          ) : null}
        </div>
      ) : null}
    </article>
  );
}
