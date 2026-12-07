/**
 * Ops rail. Steps is a filter preset of Ops, not a hidden route; Machine is a single details
 * drawer opened from the rail, never a second page. The rail entries change the card filter, so
 * they carry `aria-pressed` bound to the active filter (O17), and the one active entry also keeps
 * the document's single `aria-current="page"` marker (C-04 / PG-7). Clearing filters is a toolbar
 * action, not a rail destination (O16).
 */
/**
 * The drawer is controlled by OpsWorkspace so the rail and the 390 app bar open the same one
 * Machine destination — never two drawers, never a second page (audit 1.2).
 */
import { useEffect, useRef } from "react";

export function OpsRail({
  version,
  machine,
  detailsOpen = false,
  active,
  onOps,
  onSteps,
  onFleet,
  onToggleDetails
}: {
  version?: string;
  machine?: string;
  detailsOpen?: boolean;
  /** Which rail filter is active; undefined means a card-type filter is selected. */
  active?: "ops" | "steps";
  onOps?: () => void;
  onSteps?: () => void;
  onFleet?: () => void;
  onToggleDetails?: () => void;
}) {
  const trigger = useRef<HTMLButtonElement>(null);
  const close = useRef<HTMLButtonElement>(null);
  // The latest toggle without re-running the focus effect on every parent render.
  const toggle = useRef(onToggleDetails);
  toggle.current = onToggleDetails;

  // O18: the drawer is a disclosure, not a dead dialog. Opening moves focus into it; Escape and
  // Close both close it and return focus to the trigger that opened it.
  useEffect(() => {
    if (!detailsOpen) return;
    close.current?.focus();
    const onKey = (event: globalThis.KeyboardEvent) => {
      if (event.key !== "Escape") return;
      toggle.current?.();
      trigger.current?.focus();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [detailsOpen]);

  return (
    <nav className="ops-rail" aria-label="Ops sections">
      <div className="ops-rail-items">
        <button type="button" className="ops-rail-btn" data-ops-nav="ops"
          aria-pressed={active === "ops"} aria-current={active === "ops" ? "page" : undefined}
          onClick={() => onOps?.()}>
          <span aria-hidden="true">◫</span><span>Activity</span>
        </button>
        <button type="button" className="ops-rail-btn" data-ops-nav="steps"
          aria-pressed={active === "steps"} aria-current={active === "steps" ? "page" : undefined}
          onClick={() => onSteps?.()}>
          <span aria-hidden="true">⌁</span><span>Steps</span>
        </button>
        {/* O5: Fleet has no view yet. A disabled entry with a build title is honest; an enabled
            button that only answers with a milestone name is a dead end. */}
        <button type="button" className="ops-rail-btn" data-ops-nav="fleet"
          disabled title="Fleet view is not available yet" onClick={() => onFleet?.()}>
          <span aria-hidden="true">▦</span><span>Machines</span>
        </button>
      </div>
      <div className="ops-rail-context">
        <p className="ops-rail-label">Machine</p>
        <button type="button" className="ops-rail-btn" ref={trigger} data-ops-nav="machine-details"
          aria-expanded={detailsOpen} aria-controls="ops-machine-details"
          onClick={() => onToggleDetails?.()}>
          <span aria-hidden="true">▤</span><span>Machine details</span>
        </button>
        {detailsOpen && (
          <div className="ops-machine-drawer" id="ops-machine-details" role="dialog" aria-label="Machine details">
            <button type="button" className="ops-machine-drawer-close" ref={close}
              aria-label="Close machine details"
              onClick={() => { onToggleDetails?.(); trigger.current?.focus(); }}>Close</button>
            <p>{machine ?? "This machine"}</p>
            {version && <p className="ops-machine-version">Version {version}</p>}
          </div>
        )}
      </div>
    </nav>
  );
}
