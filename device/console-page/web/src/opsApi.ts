/**
 * The console's ops wire surface (O1-L2 contract). Reads and the takeover action carry the narrow
 * capability header beside the operator's own HttpOnly cookie session. Nothing here supplies a
 * default event, frame, ack or receipt: every returned field is what the backend actually answered.
 */
import type {
  OpsEventView, OpsGap, OpsGroupCounts, OpsSourceStates, OpsTakeoverRequest
} from "./opsTypes";
import { fetchWithTimeout, requestKind } from "./net/timeouts";

const READ_CAPABILITY = "ops:view:redacted";
const TAKEOVER_CAPABILITY = "ops:takeover";

export class OpsHttpError extends Error {
  constructor(readonly status: number, readonly code: string) {
    super(code);
    this.name = "OpsHttpError";
  }
}

export interface OpsQueryParams {
  device?: string;
  after?: string;
  limit?: number;
}

export interface OpsQueryResponse {
  events?: readonly OpsEventView[];
  frames?: readonly Record<string, unknown>[];
  next?: string | null;
  more?: boolean;
  counts?: OpsGroupCounts;
  source_states?: OpsSourceStates;
  gaps?: readonly OpsGap[];
  rejected_cursor?: boolean;
  redacted?: string[];
  viewer?: string;
}

export interface OpsTakeoverReceipt {
  kind: string;
  trace: string;
  ts_ms: number;
  status: number;
  device_id?: string | null;
  audited: boolean;
  recorded: Record<string, unknown>;
}

export interface OpsTakeoverResponse {
  receipt: OpsTakeoverReceipt;
  viewer?: string;
  lease_ms?: number;
  ownership: string;
  device_ack: string;
}

/** The frame facts `/ops/health` reports from the console's startup configuration. */
export interface OpsHealthFrames {
  /** Whether a frame upstream is configured at all. */
  configured?: boolean;
  /** The CDP target the configured upstream names; null when it names none. */
  target?: string | null;
}

export interface OpsHealthResponse {
  mode?: string;
  state?: string;
  frames?: OpsHealthFrames;
  [key: string]: unknown;
}

async function call<T>(path: string, capability: string, init: RequestInit = {}): Promise<T> {
  const headers = new Headers(init.headers);
  headers.set("x-summrise-ops-capability", capability);
  if (init.body !== undefined) headers.set("content-type", "application/json");
  const response = await fetchWithTimeout(path, { ...init, headers }, requestKind(init));
  const text = await response.text();
  let body: T | { error?: string } | null = null;
  try {
    body = text ? JSON.parse(text) as T | { error?: string } : null;
  } catch {
    throw new OpsHttpError(response.status, "no_answer");
  }
  if (!response.ok) {
    throw new OpsHttpError(response.status,
      (body as { error?: string } | null)?.error ?? response.statusText);
  }
  return body as T;
}

/** `/ops/query?device=&after=&limit=1..200` — bounded, so a bad caller cannot ask for everything. */
export function readOpsQuery(params: OpsQueryParams = {}): Promise<OpsQueryResponse> {
  const query = new URLSearchParams();
  if (params.device) query.set("device", params.device);
  if (params.after) query.set("after", params.after);
  if (params.limit !== undefined && Number.isFinite(params.limit)) {
    query.set("limit", String(Math.min(200, Math.max(1, Math.trunc(params.limit)))));
  }
  const suffix = query.toString();
  return call<OpsQueryResponse>(`/ops/query${suffix ? `?${suffix}` : ""}`, READ_CAPABILITY);
}

/**
 * `GET /ops/health` — the diagnostic shape. It answers at every mode and needs no capability
 * header. It is read-only: nothing here can set the target or the mode.
 */
export async function readOpsHealth(): Promise<OpsHealthResponse> {
  const response = await fetchWithTimeout("/ops/health", {}, "read");
  const text = await response.text();
  let body: OpsHealthResponse | null = null;
  try {
    body = text ? JSON.parse(text) as OpsHealthResponse : null;
  } catch {
    throw new OpsHttpError(response.status, "no_answer");
  }
  if (!response.ok) {
    throw new OpsHttpError(response.status,
      (body as { error?: string } | null)?.error ?? response.statusText);
  }
  return body ?? {};
}

/**
 * `POST /ops/takeover`. The confirmation is a required second argument: a caller cannot take
 * ownership by omitting it, and a missing confirmation never reaches the wire.
 */
export function postOpsTakeover(
  request: OpsTakeoverRequest,
  confirm: true
): Promise<OpsTakeoverResponse> {
  if (confirm !== true) {
    return Promise.reject(new Error("takeover requires an explicit confirmation"));
  }
  return call<OpsTakeoverResponse>("/ops/takeover", TAKEOVER_CAPABILITY, {
    method: "POST",
    body: JSON.stringify({ ...request, confirm: true })
  });
}
