/**
 * The console's takeover wire surface, moved out of the Ops workspace when it retired: browser
 * takeover is an action of Device > Screen now. The request carries the narrow `ops:takeover`
 * capability header beside the operator's own HttpOnly cookie session, and nothing here supplies a
 * default ack or receipt: every returned field is what the backend answered.
 */
import { opsLeaseTextDecision, opsShortIdDecision } from "./logic";

export interface TakeoverRequest {
  target: string;
  lease_ms?: number;
}

export interface TakeoverReceipt {
  kind: string;
  trace: string;
  ts_ms: number;
  status: number;
  device_id?: string | null;
  audited: boolean;
  recorded: Record<string, unknown>;
}

export interface TakeoverResponse {
  receipt: TakeoverReceipt;
  viewer?: string;
  lease_ms?: number;
  ownership: string;
  device_ack: string;
}

export class TakeoverHttpError extends Error {
  constructor(readonly status: number, readonly code: string) {
    super(code);
    this.name = "TakeoverHttpError";
  }
}

/**
 * `POST /ops/takeover`. The confirmation is a required second argument: a caller cannot take
 * ownership by omitting it, and a missing confirmation never reaches the wire.
 */
export async function postTakeover(
  request: TakeoverRequest,
  confirm: true
): Promise<TakeoverResponse> {
  if (confirm !== true) {
    throw new Error("takeover requires an explicit confirmation");
  }
  const headers = new Headers();
  headers.set("x-summrise-ops-capability", "ops:takeover");
  headers.set("content-type", "application/json");
  const response = await fetch("/ops/takeover", {
    method: "POST",
    headers,
    body: JSON.stringify({ ...request, confirm: true })
  });
  const text = await response.text();
  let body: TakeoverResponse | { error?: string } | null = null;
  try {
    body = text ? (JSON.parse(text) as TakeoverResponse | { error?: string }) : null;
  } catch {
    throw new TakeoverHttpError(response.status, "no_answer");
  }
  if (!response.ok) {
    throw new TakeoverHttpError(
      response.status,
      (body as { error?: string } | null)?.error ?? response.statusText
    );
  }
  return body as TakeoverResponse;
}

/** O13: a lease is a duration, not a timestamp. 30_000 ms reads as "30 s". */
export function leaseText(ms: number): string {
  return opsLeaseTextDecision(ms);
}

/** O12: a wire id is not a label. The full id stays in `title`; the label shows the 8-unit cut. */
export function takeoverShortId(id: string): string {
  return opsShortIdDecision(id);
}
