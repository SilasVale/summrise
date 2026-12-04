/**
 * Ops rail. Activity is a filter preset of Ops, not a hidden route; Machine is a single details
 * drawer opened from the rail, never a second page. The active Ops entry is the document's only
 * `aria-current="page"`; frame selection elsewhere uses `aria-selected`.
 */
/**
 * The drawer is controlled by OpsWorkspace so the rail and the 390 app bar open the same one
 * Machine destination — never two drawers, never a second page (audit 1.2).
 */
export function OpsRail({
  version,
  machine,
  detailsOpen = false,
  onToggleDetails,
  onActivity,
  onFleet,
  onClearFilters
}: {
  version?: string;
  machine?: string;
  detailsOpen?: boolean;
  onToggleDetails?: () => void;
  onActivity?: () => void;
  onFleet?: () => void;
  onClearFilters?: () => void;
}) {
  return (
    <nav className="ops-rail" aria-label="Ops sections">
      <div className="ops-rail-items">
        <button type="button" className="ops-rail-btn" aria-current="page" data-ops-nav="ops">
          <span aria-hidden="true">◫</span><span>Ops</span>
        </button>
        <button type="button" className="ops-rail-btn" data-ops-nav="activity" onClick={() => onActivity?.()}>
          <span aria-hidden="true">⌁</span><span>Activity</span>
        </button>
        <button type="button" className="ops-rail-btn" data-ops-nav="fleet" onClick={() => onFleet?.()}>
          <span aria-hidden="true">▦</span><span>Fleet</span>
        </button>
        <button type="button" className="ops-rail-btn" data-ops-nav="clear" onClick={() => onClearFilters?.()}>
          <span aria-hidden="true">×</span><span>Clear filters</span>
        </button>
      </div>
      <div className="ops-rail-context">
        <p className="ops-rail-label">Machine</p>
        <button type="button" className="ops-rail-btn" data-ops-nav="machine-details"
          aria-expanded={detailsOpen} aria-controls="ops-machine-details"
          onClick={() => onToggleDetails?.()}>
          <span aria-hidden="true">▤</span><span>Machine details</span>
        </button>
        {detailsOpen && (
          <div className="ops-machine-drawer" id="ops-machine-details" role="dialog" aria-label="Machine details">
            <p>{machine ?? "This machine"}</p>
            {version && <p className="ops-machine-version">Version {version}</p>}
          </div>
        )}
      </div>
    </nav>
  );
}
