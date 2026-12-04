/**
 * Non-silent stall / fallback banner (ui-design §6 `frame-stale`, §8 performance awareness).
 * A stalled live view or a fallback to 1.5 s screenshot polling is NEVER described as live:
 * both carry "polled, not live". One polite live region per hint; no per-card announcements.
 */
export type StallState = "live" | "stalled" | "polling";

function clock(ms: number): string {
  return new Date(ms).toISOString().slice(11, 19);
}

export function StallHint({
  state,
  lastFrameAtMs,
  pollIntervalMs = 1500,
  degradedReason,
  onAction
}: {
  state: StallState;
  lastFrameAtMs?: number;
  /** Documented last-resort screenshot poll interval; never presented as a live frame rate. */
  pollIntervalMs?: number;
  degradedReason?: string;
  onAction?: (state: Exclude<StallState, "live">) => void;
}) {
  if (state === "live") return null;
  const polling = state === "polling";
  const seconds = (pollIntervalMs / 1000).toFixed(1).replace(/\.0$/, "");
  const message = polling
    ? `Polling frames every ${seconds} s · live stream unavailable`
    : `Frame stale · last ${lastFrameAtMs != null ? clock(lastFrameAtMs) : "an unknown time"} · waiting…`;
  return (
    <div className="ops-banner m1t2-stall" data-stall-state={state} data-announce="status"
      role="status" aria-live="polite">
      <span className="ops-banner-text">{message}</span>
      <span className="m1t2-polled-label" data-polled="true">polled, not live</span>
      {degradedReason && (
        <span className="m1t2-degraded-chip" data-degraded-reason={degradedReason}>
          degraded: {degradedReason}
        </span>
      )}
      {onAction && (
        <button type="button" className="ops-banner-action" onClick={() => onAction(state)}>
          {polling ? "Resume live" : "Refresh frame"}
        </button>
      )}
    </div>
  );
}
