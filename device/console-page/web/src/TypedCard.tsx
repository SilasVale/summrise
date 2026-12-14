/**
 * The single renderer switch for the 10 server-derived `ui_card` values (ui-design §4).
 * Collapsed by default: time + status dot + kind + verb + redacted summary + duration + frame link.
 * Expanded: redacted args/results, closed error_kind, links, type-specific fields, artifacts.
 * Frame selection uses `aria-pressed` + `data-active-frame` — never `aria-current`.
 */
import { useEffect, useState, type ReactNode } from "react";
import { FrameAnchor } from "./FrameAnchor";
import { InteractiveCard, type InteractiveRequest } from "./InteractiveCard";
import { opsClock } from "./opsTime";
import { TakeoverActions } from "./TakeoverActions";
import type { OpsDecision, OpsEventView, OpsTakeoverRequest } from "./opsTypes";

function clock(event: OpsEventView): string {
  return event.time ?? opsClock(event.at_ms);
}

export function opsDuration(event: OpsEventView): string {
  if (event.status === "running") return "running";
  if (event.duration_ms == null) return "";
  if (event.duration_ms < 1000) return `${event.duration_ms}ms`;
  return `${(event.duration_ms / 1000).toFixed(event.duration_ms % 1000 === 0 ? 0 : 1)}s`;
}

/** The collapsed summary line, shared by all ten variants. */
export function CardSummaryLine({ event }: { event: OpsEventView }) {
  const duration = opsDuration(event);
  return (
    <span className="ops-summary">
      <time className="ops-summary-time" dateTime={new Date(event.at_ms).toISOString()}>{clock(event)}</time>
      <span className="ops-status-dot" data-status={event.status} aria-hidden="true" />
      <span className="sr-only">{event.status}</span>
      <span className="ops-summary-kind">{event.step_label || event.ui_card}</span>
      <span className="ops-summary-verb">{event.args_summary}</span>
      {duration && <span className="ops-summary-duration">{duration}</span>}
      {event.lifecycle !== "recorded" && <span className="ops-lifecycle">{event.lifecycle}</span>}
    </span>
  );
}

function Fields({ entries }: { entries: readonly [string, ReactNode][] }) {
  return (
    <dl className="ops-card-fields">
      {entries.map(([label, value]) => (
        <div className="ops-field" key={label}>
          <dt>{label}</dt>
          <dd>{value}</dd>
        </div>
      ))}
    </dl>
  );
}

/** Type-specific expanded content: exactly one branch per `ui_card`. */
export function variantFields(event: OpsEventView): ReactNode {
  switch (event.ui_card) {
    case "agent_step":
      return <Fields entries={[
        ["Step", event.step_label ?? "(unlabelled)"],
        ["Goal", event.goal_ref ?? "No goal recorded"],
        ["Plan", event.plan_ref ?? "No plan recorded"]
      ]} />;
    case "browser":
      return <Fields entries={[
        ["URL", event.url ?? "(none)"],
        ["Viewport", event.viewport_w && event.viewport_h ? `${event.viewport_w}×${event.viewport_h}` : "(unknown)"],
        ["Frame", event.frame_id ?? "(no frame captured)"],
        ["Takeover", event.takeover_state ?? "idle"]
      ]} />;
    case "screenshot":
      return <Fields entries={[
        ["Shot", event.shot_id ?? "(none)"],
        ["Captured", event.captured_at_ms ? clock({ ...event, at_ms: event.captured_at_ms }) : "(unknown)"],
        ["Size", event.size ?? "(unknown)"]
      ]} />;
    case "terminal":
      return <Fields entries={[
        ["Session", event.session_id ?? "(none)"],
        ["Command", event.command ?? "(redacted)"],
        ["Output", event.output_summary ?? "(none)"],
        ["Approval", event.approval_ref ?? "(none)"]
      ]} />;
    case "file_diff":
      return <Fields entries={[
        ["Path", event.path ?? "(none)"],
        ["Hunks", event.hunks ?? 0],
        ["Added", event.added ?? 0],
        ["Removed", event.removed ?? 0]
      ]} />;
    case "screen_op":
      return <Fields entries={[
        ["Target", event.target ?? "(none)"],
        ["Verb", event.verb ?? "(none)"],
        ["Scope", event.scope ?? "(none)"]
      ]} />;
    case "file_op":
      return <Fields entries={[
        ["Path", event.path ?? event.target ?? "(none)"],
        ["Op", event.verb ?? "(none)"],
        ["Scope", event.scope ?? "(none)"]
      ]} />;
    case "release_ci":
      return <Fields entries={[
        ["Pipeline", event.pipeline ?? "(none)"],
        ["Run", event.run_id ?? "(none)"],
        ["Stage", event.stage ?? "(none)"],
        ["Conclusion", event.conclusion ?? "(unknown)"]
      ]} />;
    case "approval":
      return <Fields entries={[
        ["Request", event.request_id ?? event.id],
        ["Action", event.action ?? "(none)"],
        ["Rationale", event.rationale ?? "(none)"],
        ["Expires", event.expires_at ? clock({ ...event, at_ms: event.expires_at }) : "(unknown)"]
      ]} />;
    case "decision":
      return <Fields entries={[
        ["Decision", event.decision ?? "(none)"],
        ["Error", event.error_kind ?? "(none)"],
        ["Actor", event.actor]
      ]} />;
  }
}

function approvalRequest(event: OpsEventView): InteractiveRequest {
  return {
    id: event.request_id ?? event.id,
    title: `Approval · ${event.action ?? "request"}`,
    description: event.args_summary,
    scope: event.scope ?? "Machine scope",
    rationale: event.rationale,
    expires: event.expires_at ? `Expires at ${clock({ ...event, at_ms: event.expires_at })}` : undefined,
    // §5.3 dangerous-op confirmation: the operator must type the actual requested action name.
    // No name means the guard cannot be satisfied, so Allow stays disabled.
    confirmName: event.action ?? event.verb,
    requireConfirm: event.ui_card === "approval" && Boolean(event.scope)
  };
}

export function TypedCard({
  event,
  expanded = false,
  onToggle,
  onOpenFrame,
  onDecision,
  activeFrameId,
  decisionPending = false,
  onTakeover,
  takeoverWired = false,
  m1Mounted = false,
  availableFrameIds
}: {
  event: OpsEventView;
  expanded?: boolean;
  onToggle?: (id: string) => void;
  onOpenFrame?: (event: OpsEventView) => void;
  onDecision?: (requestId: string, value: OpsDecision) => void;
  activeFrameId?: string;
  decisionPending?: boolean;
  /** M1 seam: takeover request shape is fixed here; inert until a backend is wired. */
  onTakeover?: (request: OpsTakeoverRequest) => void;
  takeoverWired?: boolean;
  /** M1 flag gate. Off/absent keeps the legacy card tree byte-for-byte. */
  m1Mounted?: boolean;
  availableFrameIds?: readonly string[] | ReadonlySet<string>;
}) {
  const bodyId = `ops-card-body-${event.id}`;
  // Controlled when a parent owns expansion (the Timeline); locally toggleable when used alone.
  const [ownExpanded, setOwnExpanded] = useState(expanded);
  useEffect(() => setOwnExpanded(expanded), [expanded]);
  const isExpanded = onToggle ? expanded : ownExpanded;
  const active = Boolean(event.frame && activeFrameId === event.frame.id);
  return (
    <article className="ops-card" data-ui-card={event.ui_card} data-status={event.status}
      data-lifecycle={event.lifecycle} aria-label={`${event.ui_card} ${event.args_summary}`}>
      <div className="ops-card-head">
        <button type="button" className="ops-card-toggle" aria-expanded={isExpanded} aria-controls={bodyId}
          onClick={() => onToggle ? onToggle(event.id) : setOwnExpanded((value) => !value)}>
          <CardSummaryLine event={event} />
        </button>
        {m1Mounted ? (
          <FrameAnchor frame={event.frame} step={event.step} availableFrameIds={availableFrameIds}
            active={active} onJump={() => onOpenFrame?.(event)} />
        ) : event.frame ? (
          <button type="button" className="ops-frame-link" data-active-frame={active ? "true" : undefined}
            aria-pressed={active} aria-label={`Open frame ${event.frame.id}`}
            onClick={() => onOpenFrame?.(event)}>▸ {event.frame.id}</button>
        ) : (
          <span className="ops-no-frame">No frame captured</span>
        )}
      </div>
      {isExpanded && (
        <div className="ops-card-body" id={bodyId}>
          <p className="ops-card-result">{event.result_summary || "No result recorded"}</p>
          {event.error_kind && (
            // The body mounts when the operator expands the card, so this is announced once,
            // politely: the card's error is a fact to read, not an interruption.
            <p className="ops-card-error" data-error-kind={event.error_kind} role="status">{event.error_kind}</p>
          )}
          {variantFields(event)}
          {event.ui_card === "browser" && (m1Mounted ? (
            <TakeoverActions
              request={{ target: event.frame_id ?? event.id }}
              wired={Boolean(takeoverWired && onTakeover)}
              receipt={event.receipt}
              onTakeover={(attempt) => onTakeover?.(attempt.request)} />
          ) : (
            <div className="ops-takeover" data-takeover-seam="true">
              <button type="button" className="ops-takeover-btn" disabled={!takeoverWired}
                title={takeoverWired ? "Take over the managed browser" : "Takeover not wired in M0"}
                onClick={() => onTakeover?.({ target: event.frame_id ?? event.id, lease_ms: 30_000 })}>
                {event.takeover_state === "you-control" ? "Release" : "Take over"}
              </button>
              {!takeoverWired && <span className="ops-takeover-note">Takeover seam only · not wired in M0</span>}
            </div>
          ))}
          {event.links && Object.keys(event.links).length > 0 && (
            <ul className="ops-card-links" aria-label="Artifacts and audit links">
              {Object.entries(event.links).map(([name, href]) => href && (
                <li key={name}><a href={href} data-link={name}>{name}</a></li>
              ))}
            </ul>
          )}
          {event.ui_card === "approval" && (
            <InteractiveCard request={approvalRequest(event)} receipt={event.receipt}
              pending={decisionPending && !event.receipt}
              onDecision={(value) => onDecision?.(event.request_id ?? event.id, value)} />
          )}
          {event.ui_card === "decision" && event.receipt && (
            <p className="ops-card-receipt" data-decision={event.receipt.value} data-audit={event.receipt.audit}>
              {event.receipt.value} · audit {event.receipt.audit}
            </p>
          )}
        </div>
      )}
    </article>
  );
}
