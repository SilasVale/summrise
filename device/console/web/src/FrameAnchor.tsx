/**
 * Step ↔ frame anchor (ui-design §3/§4.1, master §8.1). A step with no captured frame says so;
 * a step whose frame is no longer retained says "Frame evicted · re-capture". Selection uses
 * aria-selected + data-active-frame — never aria-current, which belongs to the one active route.
 */
import type { OpsFrame } from "./opsTypes";

export type FrameAnchorStatus = "ready" | "no-frame" | "evicted";

export function resolveFrameAnchor(
  frame?: OpsFrame,
  availableFrameIds?: readonly string[] | ReadonlySet<string>
): FrameAnchorStatus {
  if (!frame) return "no-frame";
  if (!availableFrameIds) return "ready";
  const retained = availableFrameIds instanceof Set
    ? availableFrameIds.has(frame.id)
    : (availableFrameIds as readonly string[]).includes(frame.id);
  return retained ? "ready" : "evicted";
}

export interface FrameJump {
  frame: OpsFrame;
  step?: number;
}

/** Row-end link shown on a timeline step. */
export function FrameAnchor({
  frame,
  step,
  availableFrameIds,
  active = false,
  onJump
}: {
  frame?: OpsFrame;
  step?: number;
  availableFrameIds?: readonly string[] | ReadonlySet<string>;
  active?: boolean;
  onJump?: (jump: FrameJump) => void;
}) {
  const status = resolveFrameAnchor(frame, availableFrameIds);
  if (status === "no-frame") {
    return <span className="ops-no-frame" data-frame-status="no-frame">No frame captured</span>;
  }
  if (status === "evicted") {
    return <span className="ops-no-frame" data-frame-status="evicted">Frame evicted · re-capture</span>;
  }
  const label = step === undefined ? `Open frame ${frame!.id}` : `Open frame ${frame!.id} at step ${step}`;
  return (
    <button type="button" className="ops-frame-link" data-frame-status="ready"
      data-active-frame={active ? "true" : undefined} aria-selected={active} aria-label={label}
      onClick={() => onJump?.({ frame: frame!, step })}>
      ▸ {frame!.id}{step === undefined ? "" : ` · step ${step}`}
    </button>
  );
}

/** Pane-side counterpart: shows the anchored frame and jumps back to its timeline step. */
export function FrameAnchorTarget({
  frame,
  step,
  availableFrameIds,
  active = true,
  onJumpStep
}: {
  frame?: OpsFrame;
  step?: number;
  availableFrameIds?: readonly string[] | ReadonlySet<string>;
  active?: boolean;
  onJumpStep?: (step: number) => void;
}) {
  const status = resolveFrameAnchor(frame, availableFrameIds);
  const sentence = status === "ready"
    ? `Frame ${frame!.id} · step ${step ?? "unknown"}`
    : status === "no-frame" ? "No frame captured" : "Frame evicted · re-capture";
  return (
    <div className="m1t2-anchor-target" data-anchor-status={status} data-anchor-frame-id={frame?.id ?? ""}>
      <p className="m1t2-anchor-state" role="status" aria-live="polite">{sentence}</p>
      {status === "ready" && step !== undefined && (
        <button type="button" className="ops-frame-link m1t2-step-jump"
          data-active-frame={active ? "true" : undefined} aria-selected={active}
          onClick={() => onJumpStep?.(step)}>
          Jump to step {step}
        </button>
      )}
    </div>
  );
}
