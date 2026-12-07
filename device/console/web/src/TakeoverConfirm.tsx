/**
 * O1-L3 live takeover control. A single click only OPENS the confirmation step; the POST is sent
 * by a second, deliberate action. The receipt shown afterwards is the one the L2 API read back
 * from audit.jsonl: an audited ownership *request*, never a claim that the device switched.
 */
import { useId, useState } from "react";
import "./opsTakeover.css";
import type { OpsTakeoverResponse } from "./opsApi";
import { shortId } from "./opsMerge";
import { leaseText } from "./opsTime";
import type { OpsTakeoverRequest } from "./opsTypes";

type Stage = "review" | "confirm" | "pending" | "audited" | "refused";

export type DeviceAckState = "pending" | "acknowledged" | "refused" | "unknown";

export interface DeviceAckCopy {
  state: DeviceAckState;
  text: string;
  note: string;
}

/**
 * The receipt sentence is the backend's `device_ack`, never a fixed "pending". Anything the
 * contract does not name is `unknown` and names the raw value; it is never rounded to pending.
 */
export function deviceAckCopy(deviceAck: string): DeviceAckCopy {
  switch (deviceAck) {
    case "pending":
      return {
        state: "pending",
        text: "Takeover requested · waiting for the machine to acknowledge",
        note: "Ownership is not claimed until the machine acknowledges; no switch is asserted here."
      };
    case "acknowledged":
      return {
        state: "acknowledged",
        text: "Takeover acknowledged by the machine",
        note: "The machine acknowledged the request; no browser switch is asserted here."
      };
    case "refused":
      return {
        state: "refused",
        text: "Takeover requested · the machine did not acknowledge",
        note: "The machine refused or did not acknowledge; ownership was not granted."
      };
    default:
      return {
        state: "unknown",
        text: `Takeover requested · machine acknowledgement unknown (${deviceAck || "no value"})`,
        note: "The machine's acknowledgement is unknown; ownership is not claimed."
      };
  }
}

export interface TakeoverConfirmProps {
  target: string;
  leaseMs?: number;
  /** Bound to L2 `POST /ops/takeover` by the caller; confirmation is enforced there too. */
  api: (request: OpsTakeoverRequest) => Promise<OpsTakeoverResponse>;
}

/**
 * O14: a refusal names what happened and what to do next. The raw code stays in `title`, not as
 * the sentence the operator has to decode.
 */
const TAKEOVER_REFUSALS: Readonly<Record<string, { reason: string; next: string }>> = {
  invalid_takeover: {
    reason: "The device rejected the takeover request.",
    next: "Check that the browser target is still available, then try again."
  },
  forbidden: {
    reason: "You are not allowed to take over this browser.",
    next: "Ask an owner for access, then try again."
  },
  takeover_refused: {
    reason: "The browser did not accept the takeover.",
    next: "Try again when it is idle."
  }
};

export function refusalCopy(code: string): { reason: string; next: string } {
  return TAKEOVER_REFUSALS[code] ?? {
    reason: "The takeover did not go through.",
    next: "Try again, or open the activity record for the reason."
  };
}

export function TakeoverConfirm({ target, leaseMs, api }: TakeoverConfirmProps) {
  const confirmId = useId();
  const [stage, setStage] = useState<Stage>("review");
  const [checked, setChecked] = useState(false);
  const [answer, setAnswer] = useState<OpsTakeoverResponse>();
  const [error, setError] = useState<string>();
  const ack = answer ? deviceAckCopy(answer.device_ack) : undefined;
  const refusal = stage === "refused" ? refusalCopy(error ?? "takeover_refused") : undefined;
  const request: OpsTakeoverRequest = {
    target,
    // The lease is part of the request, not just the caption: L2's `/ops/takeover` answers 403
    // `invalid_takeover` when it is missing, so omitting it would make every takeover fail while
    // the card still promises "Lease 30_000 ms".
    lease_ms: leaseMs ?? 30_000
  };

  const send = async () => {
    if (!checked) return;
    setStage("pending");
    setError(undefined);
    try {
      const result = await api(request);
      setAnswer(result);
      setStage("audited");
    } catch (failure) {
      setError(failure instanceof Error ? failure.message : "takeover_refused");
      setStage("refused");
    }
  };

  return (
    <section className="ops-takeover-confirm" aria-label="Takeover browser"
      data-takeover-stage={stage} data-takeover-target={target}>
      {/* O13: short id in the heading, full id in title; the lease is a duration. */}
      <h3 className="ops-takeover-confirm-title" title={target}>Browser takeover · {shortId(target)}</h3>
      <p className="ops-takeover-confirm-scope" data-lease-ms={leaseMs ?? 30_000}>
        Lease {leaseText(leaseMs ?? 30_000)} · existing operator session
      </p>

      {stage === "audited" && answer && ack ? (
        <>
          <p className="ops-takeover-confirm-state" data-device-ack={answer.device_ack}
            data-device-ack-state={ack.state}>
            {ack.text}
          </p>
          <p className="ops-takeover-confirm-receipt" data-receipt-trace={answer.receipt.trace}
            data-audited={answer.receipt.audited ? "true" : "false"}>
            Audited receipt · trace <code>{answer.receipt.trace}</code> ·{" "}
            {answer.receipt.audited ? "audit line recorded" : "audit line not recorded"}
          </p>
          <p className="ops-takeover-confirm-note">{ack.note}</p>
          <button type="button" className="ops-takeover-confirm-btn" onClick={() => {
            setStage("review"); setChecked(false); setAnswer(undefined);
          }}>Done</button>
        </>
      ) : (
        <>
          {stage === "pending" && (
            <p className="ops-takeover-confirm-pending" role="status">
              Receipt pending · no ownership confirmed
            </p>
          )}
          {stage === "refused" && refusal && (
            <p className="ops-takeover-confirm-error" role="alert" title={error ?? "takeover_refused"}>
              Takeover refused. {refusal.reason} {refusal.next}
            </p>
          )}
          {stage === "review" ? (
            <button type="button" className="ops-takeover-confirm-btn"
              onClick={() => setStage("confirm")}>Take over browser</button>
          ) : (
            <div className="ops-takeover-confirm-steps" role="group" aria-label="Confirm takeover">
              <label className="ops-takeover-confirm-label" htmlFor={confirmId}>
                <input id={confirmId} type="checkbox" checked={checked}
                  onChange={(event) => setChecked(event.target.checked)} />
                Confirm browser takeover
              </label>
              <button type="button" className="ops-takeover-confirm-btn"
                disabled={!checked || stage === "pending"} onClick={send}>Confirm takeover</button>
              <button type="button" className="ops-takeover-confirm-btn secondary"
                onClick={() => { setStage("review"); setChecked(false); }}>Cancel</button>
            </div>
          )}
        </>
      )}
    </section>
  );
}
