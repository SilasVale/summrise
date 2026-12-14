/**
 * The one identity strip: device (machine), session and run each appear exactly once.
 * Mode is one segmented control, not three buttons, and never carries `aria-current`.
 * Version lives only in Machine details (audit P1 1.1); health is text plus a dot, never colour alone.
 */
import type { OpsSourceStates } from "./opsTypes";

export type OpsMode = "live" | "paused" | "replay";

const MODES: readonly OpsMode[] = ["live", "paused", "replay"];

/** The four honest states of the one identity strip. `Unknown` is never drawn as green. */
export type OpsHealth = "Online" | "Degraded" | "Offline" | "Unknown";

export interface OpsHealthState {
  state: OpsHealth;
  /** Why the state is not plain Online; rendered beside the state, not hidden in a title alone. */
  reason?: string;
}

/**
 * Derive health from what this workspace actually knows. An unwired stream or a missing source
 * state is `Unknown`, never the old green `Online` default; the device source decides `Offline`;
 * a host that is unavailable or stale makes a reachable device `Degraded`. `relay` is deliberately
 * ignored: in local mode there is no relay, so `relay:"down"` beside a live device is not an outage.
 */
export function deriveOpsHealth({
  wired,
  sourceStates
}: {
  wired: boolean;
  sourceStates?: OpsSourceStates;
}): OpsHealthState {
  if (!wired) return { state: "Unknown", reason: "ops stream not connected" };
  if (!sourceStates) return { state: "Unknown", reason: "machine has not reported source state" };
  if (sourceStates.device === "down") return { state: "Offline", reason: "machine stopped sending" };
  if (sourceStates.host === "unavailable") return { state: "Degraded", reason: "machine facts unavailable" };
  if (sourceStates.host === "stale") return { state: "Degraded", reason: "machine facts stale" };
  if (sourceStates.device === "up") return { state: "Online" };
  return { state: "Unknown", reason: "machine source state unknown" };
}

export function OpsStatusBar({
  machine,
  session,
  run,
  mode = "live",
  onMode,
  health,
  attention = 0,
  liveMessage = ""
}: {
  machine: string;
  session?: string;
  run?: string;
  mode?: OpsMode;
  onMode?: (mode: OpsMode) => void;
  /** Required: a caller cannot fall back to a green default by forgetting to pass it. */
  health: OpsHealthState;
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
        <span className="ops-status-health" data-health={health.state.toLowerCase()}
          title={health.reason ? `${health.state}: ${health.reason}` : health.state}>
          <span className="ops-status-health-dot" aria-hidden="true" />
          {health.state}
          {health.reason && <span className="ops-status-health-reason"> · {health.reason}</span>}
        </span>
        {attention > 0 && <span className="ops-status-attention">{attention} action item{attention === 1 ? "" : "s"}</span>}
        <div className="ops-modes" role="group" aria-label="Stream mode">
          {MODES.map((entry) => (
            <button key={entry} type="button" className="ops-mode" data-mode={entry}
              disabled={entry !== "live"}
              title={entry === "live" ? undefined : "Not available yet"}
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
