/**
 * O1-L3 live takeover control. A single click only OPENS the confirmation step; the POST is sent
 * by a second, deliberate action. The receipt shown afterwards is the one the L2 API read back
 * from audit.jsonl: an audited ownership *request*, never a claim that the device switched.
 */
import { useId, useState } from "react";
import "./opsTakeover.css";
import type { OpsTakeoverResponse } from "./opsApi";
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

export function TakeoverConfirm({ target, leaseMs, api }: TakeoverConfirmProps) {
  const confirmId = useId();
  const [stage, setStage] = useState<Stage>("review");
  const [checked, setChecked] = useState(false);
  const [answer, setAnswer] = useState<OpsTakeoverResponse>();
  const [error, setError] = useState<string>();
  const ack = answer ? deviceAckCopy(answer.device_ack) : undefined;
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
      <h3 className="ops-takeover-confirm-title">Browser takeover · {target}</h3>
      <p className="ops-takeover-confirm-scope">
        Lease {leaseMs ?? 30_000} ms · existing operator session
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
          {stage === "refused" && (
            <p className="ops-takeover-confirm-error" role="alert">
              Takeover refused · {error ?? "takeover_refused"}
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
