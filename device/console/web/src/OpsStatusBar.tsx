/**
 * The one identity strip: device (machine), session and run each appear exactly once.
 * Mode is one segmented control, not three buttons, and never carries `aria-current`.
 * Version lives only in Machine details (audit P1 1.1); health is text plus a dot, never colour alone.
 */
export type OpsMode = "live" | "paused" | "replay";

const MODES: readonly OpsMode[] = ["live", "paused", "replay"];

export function OpsStatusBar({
  machine,
  session,
  run,
  mode = "live",
  onMode,
  health = "Online",
  attention = 0,
  liveMessage = ""
}: {
  machine: string;
  session?: string;
  run?: string;
  mode?: OpsMode;
  onMode?: (mode: OpsMode) => void;
  health?: string;
  attention?: number;
  liveMessage?: string;
}) {
  return (
    <header className="ops-status" aria-label="Ops status">
      <div className="ops-status-identity">
        <span className="ops-status-brand">Summrise</span>
        <span className="ops-status-machine">{machine}</span>
        <span className="ops-status-sep" aria-hidden="true">·</span>
        {session ? <span className="ops-status-session">{session}</span> : <span className="ops-status-session">No session</span>}
        {run && <><span className="ops-status-sep" aria-hidden="true">·</span><span className="ops-status-run">{run}</span></>}
      </div>
      <div className="ops-status-right">
        <span className="ops-status-health" data-health={health}>
          <span className="ops-status-health-dot" aria-hidden="true" />{health}
        </span>
        {attention > 0 && <span className="ops-status-attention">{attention} action item{attention === 1 ? "" : "s"}</span>}
        <div className="ops-modes" role="group" aria-label="Stream mode">
          {MODES.map((entry) => (
            <button key={entry} type="button" className="ops-mode" data-mode={entry}
              aria-pressed={entry === mode} onClick={() => onMode?.(entry)}>
              {entry === "live" ? "● Live" : entry === "paused" ? "⏸ Paused" : "⏱ Replay"}
            </button>
          ))}
        </div>
      </div>
      {/* The only aria-live region in the workspace: one sentence, not one per card. */}
      <p className="ops-live-region" role="status" aria-live="polite" aria-atomic="true">{liveMessage}</p>
    </header>
  );
}
