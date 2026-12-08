/**
 * S5 empty-state kit: one hairline icon + one sentence (≤2 lines) + one action.
 * The decorative grey dot (`.final-empty::before`, ~1.11:1) is deleted, not restyled.
 * The closed key set is exactly E1–E7; runtime banners are a different object with their own copy.
 */
import type { OpsBannerKey, OpsEmptyKey } from "./opsTypes";
import { OPS_BANNER_SPECS, OPS_EMPTY_SPECS } from "./opsTypes";

const HAIRLINE = "M4 12h16M12 4v16";

/** E1 names the machine; E4 carries the server's real cap when the caller knows it (O10). */
function emptyMessage(key: OpsEmptyKey, machine?: string, cap?: number): string {
  if (key === "E1" && machine) return `No call has been recorded on ${machine} yet.`;
  if (key === "E4" && cap != null) return `Showing newest ${cap} steps · older not retained`;
  return OPS_EMPTY_SPECS[key].message;
}

export function EmptyStateKit({
  emptyKey,
  machine,
  cap,
  actionDisabled = false,
  onAction
}: {
  emptyKey: OpsEmptyKey;
  machine?: string;
  /** The server's retained-step cap; absent means it is not known, never 200 as a stand-in. */
  cap?: number;
  /** True when the caller has no handler for this key: the action is drawn disabled, not inert. */
  actionDisabled?: boolean;
  onAction?: (key: OpsEmptyKey) => void;
}) {
  const spec = OPS_EMPTY_SPECS[emptyKey];
  const message = emptyMessage(emptyKey, machine, cap);
  return (
    <div className="ops-empty" data-empty-key={emptyKey} data-announce={spec.announce}
      role={spec.announce === "alert" ? "alert" : "status"}>
      <svg className="ops-empty-icon" width="24" height="24" viewBox="0 0 24 24" fill="none"
        stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" aria-hidden="true">
        <path d={HAIRLINE} />
      </svg>
      <p className="ops-empty-message">{message}</p>
      <button type="button" className="ops-empty-action" disabled={actionDisabled}
        title={actionDisabled ? "Not available yet" : undefined}
        onClick={() => onAction?.(emptyKey)}>
        {spec.action}
      </button>
    </div>
  );
}

export function OpsBanner({
  bannerKey,
  message,
  onAction
}: {
  bannerKey: OpsBannerKey;
  message?: string;
  onAction?: (key: OpsBannerKey) => void;
}) {
  const spec = OPS_BANNER_SPECS[bannerKey];
  return (
    <div className="ops-banner" data-banner-key={bannerKey} data-announce={spec.announce}
      role={spec.announce === "alert" ? "alert" : "status"}>
      <span className="ops-banner-text">{message ?? spec.message}</span>
      {spec.action && (
        <button type="button" className="ops-banner-action" onClick={() => onAction?.(bannerKey)}>
          {spec.action}
        </button>
      )}
    </div>
  );
}
