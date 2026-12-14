/**
 * Browser takeover action set (ui-design §5.1, master §8.3). The switch reuses the operator
 * session — no second login — and a receipt is displayed ONLY when a wired caller supplies a real
 * audited OpsReceipt. Nothing here invents an audit id, an ownership claim or a timing number.
 */
import { useState } from "react";
import { shortId } from "./opsMerge";
import { leaseText, opsClock } from "./opsTime";
import type { OpsReceipt, OpsTakeoverRequest } from "./opsTypes";

export interface TakeoverAttempt {
  request: OpsTakeoverRequest;
  startedAtMs: number;
}

const DECISION_LABEL: Record<OpsReceipt["value"], string> = {
  allow: "Allowed", deny: "Denied", cancel: "Cancelled"
};

export function TakeoverActions({
  request,
  wired = false,
  receipt,
  pending = false,
  onTakeover,
  onRelease,
  nowMs
}: {
  request: OpsTakeoverRequest;
  /** A backend seam must exist before the button can do anything. */
  wired?: boolean;
  /** Real, audited receipt supplied by the backend; never synthesised here. */
  receipt?: OpsReceipt;
  /** The caller knows a request was sent and no receipt has come back. */
  pending?: boolean;
  onTakeover?: (attempt: TakeoverAttempt) => void;
  onRelease?: () => void;
  /** Clock seam for a caller that already recorded the attempt; defaults to Date.now(). */
  nowMs?: () => number;
}) {
  const [startedAt, setStartedAt] = useState<number | undefined>(undefined);
  const canTakeover = wired && Boolean(onTakeover);
  const take = () => {
    const at = nowMs?.() ?? Date.now();
    setStartedAt(at);
    onTakeover?.({ request, startedAtMs: at });
  };
  // A receipt without a local click can still be timed when the caller supplies its clock seam;
  // with no clock at all the switch duration stays unmeasured rather than guessed.
  const reference = startedAt ?? (receipt ? nowMs?.() : undefined);
  const switchMs = receipt && reference !== undefined && receipt.at_ms >= reference
    ? receipt.at_ms - reference
    : undefined;

  return (
    <div className="ops-interactive ops-takeover-card" data-takeover-target={request.target}
      data-wired={wired ? "true" : "false"}>
      {/* O13: a wire id is not a label, and a lease is a duration. Full values stay in title/data. */}
      <p className="ops-interactive-title" title={request.target}>Browser takeover · {shortId(request.target)}</p>
      <p className="ops-interactive-scope" data-lease-ms={request.lease_ms ?? 30_000}>
        You keep control for {leaseText(request.lease_ms ?? 30_000)}; your sign-in is reused.
      </p>
      {receipt ? (
        <>
          {receipt.value === "allow" ? (
            <p className="m1t2-controlled" data-controlled="true">You control the browser</p>
          ) : (
            <p className="m1t2-takeover-denied">
              {receipt.value === "deny" ? "Takeover denied" : "Takeover cancelled"}
            </p>
          )}
          <p className="ops-interactive-receipt" data-decision={receipt.value} data-audit={receipt.audit}>
            <span aria-hidden="true">{receipt.value === "allow" ? "✓" : "⊗"}</span>{" "}
            {DECISION_LABEL[receipt.value]} by {receipt.by} · {opsClock(receipt.at_ms)} · audit {receipt.audit}
          </p>
          {switchMs !== undefined && (
            <p className="m1t2-switch-ms" data-switch-ms={switchMs}>
              {switchMs <= 300
                ? `Target switched within 300 ms (${switchMs} ms measured)`
                : `Switch took ${switchMs} ms · exceeded 300 ms target`}
            </p>
          )}
          {receipt.value === "allow" && (onRelease
            ? <button type="button" className="ops-takeover-btn m1t2-release" onClick={onRelease}>Release</button>
            : <span className="ops-takeover-note">Release is not available in this build.</span>)}
        </>
      ) : (
        <>
          {(pending || startedAt !== undefined) && (
            <p className="ops-receipt-pending" data-receipt-pending="true" role="status">
              The decision has not been confirmed yet.
            </p>
          )}
          <div className="ops-takeover" role="group" aria-label="Takeover actions">
            <button type="button" className="ops-takeover-btn" disabled={!canTakeover}
              title={canTakeover ? "Take over the managed browser" : "Browser takeover is not available in this build."}
              onClick={take}>
              Take over
            </button>
            {!canTakeover && <span className="ops-takeover-note">Browser takeover is not available in this build.</span>}
          </div>
        </>
      )}
    </div>
  );
}
