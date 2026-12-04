/**
 * S5 empty-state kit: one hairline icon + one sentence (≤2 lines) + one action.
 * The decorative grey dot (`.final-empty::before`, ~1.11:1) is deleted, not restyled.
 * The closed key set is exactly E1–E7; runtime banners are a different object with their own copy.
 */
import type { OpsBannerKey, OpsEmptyKey } from "./opsTypes";
import { OPS_BANNER_SPECS, OPS_EMPTY_SPECS } from "./opsTypes";

const HAIRLINE = "M4 12h16M12 4v16";

export function EmptyStateKit({
  emptyKey,
  machine,
  onAction
}: {
  emptyKey: OpsEmptyKey;
  machine?: string;
  onAction?: (key: OpsEmptyKey) => void;
}) {
  const spec = OPS_EMPTY_SPECS[emptyKey];
  const message = emptyKey === "E1" && machine
    ? `No call has been recorded on ${machine} yet.`
    : spec.message;
  return (
    <div className="ops-empty" data-empty-key={emptyKey} data-announce={spec.announce}
      role={spec.announce === "alert" ? "alert" : "status"}>
      <svg className="ops-empty-icon" width="24" height="24" viewBox="0 0 24 24" fill="none"
        stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" aria-hidden="true">
        <path d={HAIRLINE} />
      </svg>
      <p className="ops-empty-message">{message}</p>
      <button type="button" className="ops-empty-action" onClick={() => onAction?.(emptyKey)}>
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
