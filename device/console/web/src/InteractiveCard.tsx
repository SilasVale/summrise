/**
 * One interactive card for takeover / approval / dangerous confirmation (ui-design §5).
 * The decision set is closed: allow | deny | cancel. Every value writes a real receipt — including
 * `cancel` (status `cancelled` plus an audit line). Secrets and raw host prompt text are never echoed.
 */
import { useState } from "react";
import type { OpsDecision, OpsReceipt } from "./opsTypes";

export interface InteractiveRequest {
  id: string;
  title: string;
  description: string;
  scope: string;
  rationale?: string;
  expires?: string;
  /** Dangerous ops require typing the operation name before Allow enables. */
  requireConfirm?: boolean;
  confirmName?: string;
}

const DECISION_LABEL: Record<OpsDecision, string> = {
  allow: "Allowed", deny: "Denied", cancel: "Cancelled"
};

function receiptClock(ms: number): string {
  return new Date(ms).toISOString().slice(11, 19);
}

export function InteractiveCard({
  request,
  receipt,
  pending = false,
  onDecision
}: {
  request: InteractiveRequest;
  receipt?: OpsReceipt;
  /** No backend write has confirmed the decision yet: never invent an audit line. */
  pending?: boolean;
  onDecision?: (value: OpsDecision) => void;
}) {
  const [confirmation, setConfirmation] = useState("");
  // An absent confirmName is not an empty password — it means confirmation cannot be satisfied.
  const confirmed = !request.requireConfirm ||
    (Boolean(request.confirmName) && confirmation.trim() === request.confirmName);
  return (
    <div className="ops-interactive" data-interactive-id={request.id} data-request-id={request.id}>
      <p className="ops-interactive-title">{request.title}</p>
      <p className="ops-interactive-desc">{request.description}</p>
      <p className="ops-interactive-scope">{request.scope}</p>
      {request.rationale && <p className="ops-interactive-rationale">{request.rationale}</p>}
      {request.expires && <p className="ops-interactive-expires">{request.expires}</p>}

      {receipt ? (
        <p className="ops-interactive-receipt" data-decision={receipt.value} data-audit={receipt.audit}>
          <span aria-hidden="true">{receipt.value === "allow" ? "✓" : "⊗"}</span>{" "}
          {DECISION_LABEL[receipt.value]} by {receipt.by} · {receiptClock(receipt.at_ms)} · audit {receipt.audit}
        </p>
      ) : pending ? (
        <p className="ops-receipt-pending" data-receipt-pending="true" role="status">
          Receipt pending · not wired
        </p>
      ) : (
        <>
          {request.requireConfirm && (
            <label className="ops-confirm-label">
              Type <span className="mono">{request.confirmName || "(operation name not supplied)"}</span> to confirm
              <input className="ops-confirm-input" value={confirmation} aria-label="Confirmation"
                onChange={(event) => setConfirmation(event.target.value)} />
            </label>
          )}
          <div className="ops-interactive-actions" role="group" aria-label="Decision actions">
            <button type="button" className="ops-decision allow" data-decision="allow" disabled={!confirmed}
              onClick={() => onDecision?.("allow")}>Allow</button>
            <button type="button" className="ops-decision deny" data-decision="deny"
              onClick={() => onDecision?.("deny")}>Deny</button>
            <button type="button" className="ops-decision cancel" data-decision="cancel"
              onClick={() => onDecision?.("cancel")}>Cancel</button>
          </div>
        </>
      )}
    </div>
  );
}
