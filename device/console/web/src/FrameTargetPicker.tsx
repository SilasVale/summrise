/**
 * Artifact-pane target picker (live viewport Stage B, B4). It lists only what the relay actually
 * returned (`{"targets":...}` over the frames WS) and asks for the list explicitly; it never
 * derives a CDP target from a session id, a log stream name or a device display name.
 *
 * Choosing a target is the caller's decision: this component reports the id and renders the
 * selected one. A target the relay lists but the viewer cannot see is the server's refusal to
 * make, not a label this picker invents.
 */
import type { FrameStreamError, FrameTarget } from "./frame";

export function FrameTargetPicker({
  targets = [],
  current,
  deviceId,
  error,
  onSelect,
  onRefresh
}: {
  targets?: readonly FrameTarget[];
  /** The target the connection is bound to; kept selectable even before the list arrives. */
  current?: string;
  /** Real device id, so the picker names the machine whose targets these are. */
  deviceId?: string;
  error?: FrameStreamError;
  onSelect?: (target: string) => void;
  onRefresh?: () => void;
}) {
  // The list is authoritative once it arrives; before that the bound target is still a real
  // option (the relay bound it), and a target with no title is shown by id alone.
  const options: readonly FrameTarget[] = targets.length > 0
    ? targets
    : current
      ? [{ id: current }]
      : [];
  const selected = current !== undefined && options.some((target) => target.id === current)
    ? current
    : options[0]?.id ?? "";

  return (
    <div className="m1t2-target-picker" data-target-picker="true"
      data-device-id={deviceId ?? ""} data-current-target={current ?? ""}>
      <label className="m1t2-target-label" htmlFor="m1t2-frame-target">Frame target</label>
      <select id="m1t2-frame-target" className="m1t2-target-select" value={selected}
        onChange={(event) => onSelect?.(event.target.value)}>
        {options.length === 0 && <option value="">No target listed</option>}
        {options.map((target) => (
          <option key={target.id} value={target.id}>
            {target.title ? `${target.id} · ${target.title}` : target.id}
          </option>
        ))}
      </select>
      {onRefresh && (
        <button type="button" className="m1t2-target-refresh" onClick={() => onRefresh()}>
          Refresh targets
        </button>
      )}
      {error && (
        <p className="m1t2-target-error" role="status" data-target-error={error.code}>
          {error.required ? `${error.code} (needs ${error.required})` : error.code}
        </p>
      )}
    </div>
  );
}
