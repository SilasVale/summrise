/**
 * The local-first page's data layer: local session facts, the group proxy client, and the local
 * MCP reads the shell itself needs.
 *
 * **GROUP ENDPOINTS ARE TOLERATED, NOT ASSUMED.** The page is the consumer of the loopback
 * `/api/group/*` proxy (design 2026-12-17 §5.3); the proxy shapes its answers for this module:
 *   - `GET /api/group/status` 404/405/501 (or `{joined:false}`) is **not joined**: no Fleet nav,
 *     no error banner, nothing stuck on "Reading…".
 *   - `200 {joined:true, reachable:true, group:{…}}` is **joined**: the group state answered and
 *     the facts are live.
 *   - `200 {joined:true, reachable:false, group:{…}}` is **unreachable**, not joined: the group
 *     state could not be read, so the page keeps the cached facts from that document (merged with
 *     the last known local cache) and draws an explicit error + Retry, while Fleet reads stay
 *     suppressed.
 *   - any other refusal/timeout on a read is **failed**: a named reason + Retry, bounded by
 *     {@link GROUP_READ_REQUEST_MS} so a silent host can never hold a pill or a page in loading.
 *   - an action's 404/405/501 is **unavailable**: the panel says the group service is not on this
 *     machine yet, explicitly.
 *
 * Every parser here is deliberately tolerant of nesting and field spelling: the page is the
 * consumer of a proxy that does not exist yet, and refusing a reasonable payload would turn a
 * future backend mismatch into a blank page. Fields the page cannot read are null / empty, never
 * invented.
 */
import type { Session } from "./api";
import { exactMoment } from "./format";
import { shortId } from "./logic";
import {
  emptyHostlessStatus,
  parseHostlessAudit,
  parseHostlessEpoch,
  parseHostlessFleet,
  parseHostlessInvites,
  parseHostlessProposals,
  parseHostlessRecoveryView,
  parseHostlessStatus,
  parseHostlessTokens,
  parseInviteCreated,
  parseProposal,
  parseRecoveryAccept,
  parseRecoveryExport,
  parseRecoveryImport,
  parseSyncResult,
  type HostlessAudit,
  type HostlessEpoch,
  type HostlessFleet,
  type HostlessInvites,
  type HostlessInviteCreated,
  type HostlessMember,
  type HostlessProposals,
  type HostlessRecoveryView,
  type HostlessStatus,
  type HostlessTokens,
  type InviteInput,
  type RecoveryAcceptResult,
  type RecoveryExport,
  type RecoveryImportResult,
  type SyncResult
} from "./local/localGroupModel";

export * from "./local/localGroupModel";

export type FetchLike = (input: string, init?: RequestInit) => Promise<Response>;

const defaultFetch: FetchLike = (input, init) => fetch(input, init);

/**
 * The shipped group-request bounds, in milliseconds, exported for the policy test.
 *
 * **THE PAGE BOUND MUST STAY ABOVE THE DEVICE BUDGET.** The device gives group RPC reads
 * `READ_BUDGET = 5 s` and mutating actions `ACTION_BUDGET = 8 s` (`device/device/src/http/group_client.rs`),
 * then answers with a named result (status `200 {reachable:false, cached:true}`, other reads
 * `503 group_unavailable`, actions a group refusal). The page's read bound is 7 s and its action
 * bound is 10 s, so each device answer has 2 s to reach the page and be parsed before the page
 * abandons the fetch: a dead or slow group state is a named failure, never a silent abort, and a
 * mutating action is not abandoned before the device can say whether it happened.
 *
 * These bounds are only for `/api/group/*`. The page's remote MCP calls ride O10's own MCP
 * classes (35 s / 65 s / 640 s floors), not these two.
 */
export const SHIPPED_GROUP_REQUEST_MS = {
  read: 7_000,
  action: 10_000
} as const;

/** How long a group read may stay silent before it becomes a named failure. */
export const GROUP_READ_REQUEST_MS =
  import.meta.env.MODE === "test" ? 400 : SHIPPED_GROUP_REQUEST_MS.read;

/** How long a group action may stay silent before it becomes a named failure. */
export const GROUP_ACTION_REQUEST_MS =
  import.meta.env.MODE === "test" ? 400 : SHIPPED_GROUP_REQUEST_MS.action;

/**
 * The legacy 64-hex group identifier (the 2.2.0 authority role's mesh peer id, shown in the old
 * panel). It is not an IP address and carries no port; only the legacy tolerant parser reads it.
 */
export const GROUP_ADDRESS_PATTERN = /^[0-9a-f]{64}$/i;

export function isGroupAddress(value: string): boolean {
  return GROUP_ADDRESS_PATTERN.test(value.trim());
}

/**
 * The reason the page carries for a `200 {joined:true, reachable:false}` status answer. The proxy
 * has no message on that shape: "joined but unreachable" is the whole statement, and the legacy
 * copy already says it, so {@link unreachableReasonDetail} keeps it out of the parenthetical while
 * still showing a real transport failure's own sentence.
 */
export const HOST_UNREACHABLE_REASON = "the group state is not answering";

/** A failure's own sentence, or `""` for the ordinary reachable:false status report. */
export function unreachableReasonDetail(reason: string): string {
  const text = reason.trim();
  return text !== "" && text !== HOST_UNREACHABLE_REASON ? text : "";
}
/** Bound on the local `/api/panel` snapshot read (Access card facts). */
const SNAPSHOT_REQUEST_MS = import.meta.env.MODE === "test" ? 400 : 8_000;
/** Bound on the local `tools/list` read (Tools tab catalogue). */
const LOCAL_TOOLS_REQUEST_MS = import.meta.env.MODE === "test" ? 400 : 10_000;

function isObject(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function trimmed(value: unknown): string {
  return typeof value === "string" ? value.trim() : "";
}

function finite(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function bool(value: unknown): boolean | null {
  return typeof value === "boolean" ? value : null;
}

function describeError(cause: unknown): string {
  if (cause instanceof Error && cause.message) return cause.message;
  return String(cause);
}

/** One request bounded by `timeoutMs`; a silent endpoint becomes a rejected promise, never a hang. */
async function bounded(
  fetchFn: FetchLike,
  input: string,
  init: RequestInit,
  timeoutMs: number
): Promise<Response> {
  const controller = new AbortController();
  const timer = setTimeout(() => {
    controller.abort(Object.assign(new Error("the request did not answer in time"), { name: "TimeoutError" }));
  }, timeoutMs);
  try {
    return await fetchFn(input, { ...init, signal: controller.signal });
  } finally {
    clearTimeout(timer);
  }
}

/** A failed group request: unavailable (no group service on this build), or a named failure. */
export type GroupAnswer<T> =
  | { kind: "ok"; value: T }
  | { kind: "unavailable"; status: number }
  | { kind: "failed"; status: number; reason: string };

function messageOf(body: unknown): string | null {
  if (!isObject(body)) return null;
  const message = trimmed(body.message);
  if (message !== "") return message;
  const error = trimmed(body.error);
  return error !== "" ? error : null;
}

async function groupRequest<T>(
  path: string,
  init: RequestInit = {},
  fetchFn: FetchLike = defaultFetch,
  timeoutMs: number = GROUP_READ_REQUEST_MS
): Promise<GroupAnswer<T>> {
  let response: Response;
  try {
    response = await bounded(
      fetchFn,
      path,
      {
        ...init,
        headers: {
          accept: "application/json",
          ...(init.body !== undefined && init.body !== null ? { "content-type": "application/json" } : {}),
          ...((init.headers as Record<string, string> | undefined) ?? {})
        }
      },
      timeoutMs
    );
  } catch (cause) {
    return { kind: "failed", status: 0, reason: describeError(cause) };
  }
  // The group backend is a later slice: a missing route is "not here yet", not a page error.
  if (response.status === 404 || response.status === 405 || response.status === 501) {
    return { kind: "unavailable", status: response.status };
  }
  let raw = "";
  try {
    raw = await response.text();
  } catch {
    raw = "";
  }
  let body: unknown = null;
  if (raw !== "") {
    try {
      body = JSON.parse(raw) as unknown;
    } catch {
      body = null;
    }
  }
  if (!response.ok) {
    return {
      kind: "failed",
      status: response.status,
      reason: messageOf(body) ?? `HTTP ${response.status} ${response.statusText}`.trim()
    };
  }
  return { kind: "ok", value: body as T };
}

// ── Local session facts and snapshot ──────────────────────────────────────────────────────────

export type LocalMachineFacts = {
  /** This machine's node id; a stable stand-in when an older `/session` carries none. */
  id: string;
  name: string;
  version: string | null;
  hubOrigin: string | null;
  /** True when `/session` did not carry a real device id (older local binary). */
  syntheticId: boolean;
};

export function localMachineFacts(session: Session): LocalMachineFacts {
  const rawSession = session as Session & { hostname?: unknown };
  const id = trimmed(session.device_id);
  const name = trimmed(session.name) !== "" ? trimmed(session.name) : trimmed(rawSession.hostname);
  const version = trimmed(session.version);
  const hubOrigin = typeof session.hub_origin === "string" && session.hub_origin !== "" ? session.hub_origin : null;
  return {
    id: id !== "" ? id : "this-machine",
    name: name !== "" ? name : "This machine",
    version: version !== "" ? version : null,
    hubOrigin,
    syntheticId: id === ""
  };
}

export type LocalSnapshot = {
  version: string | null;
  mcpEndpoint: string | null;
  tokenFile: string | null;
  tokenCommand: string | null;
  dataDir: string | null;
};

/**
 * Read the loopback snapshot (`GET /api/panel`): the Access card's endpoint, token file path and
 * read command. It never carries the token itself. A failed read is `null`; the Access card then
 * derives the endpoint from the origin and says the token file could not be read.
 */
export async function readLocalSnapshot(fetchFn: FetchLike = defaultFetch): Promise<LocalSnapshot | null> {
  try {
    const response = await bounded(
      fetchFn,
      "/api/panel",
      { headers: { accept: "application/json" } },
      SNAPSHOT_REQUEST_MS
    );
    if (!response.ok) return null;
    const body = (await response.json()) as unknown;
    if (!isObject(body)) return null;
    return {
      version: trimmed(body.version) || null,
      mcpEndpoint: trimmed(body.mcp_endpoint) || null,
      tokenFile: trimmed(body.token_file) || null,
      tokenCommand: trimmed(body.token_command) || null,
      dataDir: trimmed(body.data_dir) || null
    };
  } catch {
    return null;
  }
}

// ── Group facts ───────────────────────────────────────────────────────────────────────────────

export type GroupMember = {
  id: string;
  name: string;
  online: boolean;
  role: string;
  lastSeenMs: number | null;
};

export type GroupInfo = {
  id: string;
  name: string;
  host: string;
  role: string;
  thisDeviceId: string | null;
  members: GroupMember[];
  mcpLocal: string | null;
  mcpGroup: string | null;
};

export function parseGroupMember(value: unknown): GroupMember | null {
  if (!isObject(value)) return null;
  const id = trimmed(value.id) || trimmed(value.device_id) || trimmed(value.machine_id);
  const name = trimmed(value.name) || trimmed(value.hostname) || (id !== "" ? shortId(id) : "");
  if (id === "" && name === "") return null;
  const state = trimmed(value.state);
  const presence = trimmed(value.presence);
  const online =
    bool(value.online) ??
    (state === "online" || state === "connected" || presence === "online" || presence === "reachable");
  const lastSeenMs =
    finite(value.last_seen_ms) ?? finite(value.lastSeenMs) ?? finite(value.last_frame_ms) ?? null;
  return {
    id: id !== "" ? id : name,
    name: name !== "" ? name : id,
    online,
    role: trimmed(value.role) || "member",
    lastSeenMs
  };
}

/**
 * Parse the group facts inside a `/api/group/status` answer (or a cached copy). This reads facts,
 * not membership: `{joined:true, reachable:false}` carries the cached group facts and parses here
 * too, while {@link parseGroupStatus} is what decides that such an answer is **unreachable**, not
 * joined. A `{joined:false}` document has no facts and returns null.
 */
export function parseGroupInfo(value: unknown): GroupInfo | null {
  if (!isObject(value)) return null;
  if (value.joined === false) return null;
  const nested = isObject(value.group) ? value.group : null;
  const raw = nested ?? (isObject(value.group_info) ? value.group_info : value);
  const membersRaw = Array.isArray(raw.members)
    ? raw.members
    : Array.isArray(raw.machines)
      ? raw.machines
      : Array.isArray(value.members)
        ? value.members
        : [];
  const members = membersRaw.map(parseGroupMember).filter((entry): entry is GroupMember => entry !== null);
  const id = trimmed(raw.id) || trimmed(raw.group_id) || trimmed(value.group_id);
  const name = trimmed(raw.name) || trimmed(raw.group_name) || trimmed(value.group_name) || trimmed(value.name);
  const host = trimmed(raw.host) || trimmed(raw.host_address) || trimmed(raw.private_address) || trimmed(raw.host_private_address);
  const role = trimmed(raw.role) || trimmed(raw.your_role) || trimmed(value.role);
  const thisDeviceId =
    trimmed(raw.this_device_id) ||
    trimmed(raw.this_machine_id) ||
    trimmed(raw.thisDeviceId) ||
    trimmed(value.this_device_id) ||
    trimmed(value.thisDeviceId);
  const mcpRaw = isObject(raw.mcp) ? raw.mcp : isObject(value.mcp) ? value.mcp : null;
  const mcpLocal = (mcpRaw && trimmed(mcpRaw.local)) || trimmed(raw.mcp_local) || trimmed(raw.mcpLocal) || null;
  const mcpGroup = (mcpRaw && trimmed(mcpRaw.group)) || trimmed(raw.mcp_group) || trimmed(raw.mcpGroup) || null;
  const hasFacts = value.joined === true || id !== "" || name !== "" || host !== "" || members.length > 0;
  if (!hasFacts) return null;
  return {
    id: id !== "" ? id : "—",
    name: name !== "" ? name : "group",
    host: host !== "" ? host : "—",
    role: role !== "" ? role : "member",
    thisDeviceId: thisDeviceId !== "" ? thisDeviceId : null,
    members,
    mcpLocal,
    mcpGroup
  };
}

export type GroupStatusRead =
  | { kind: "joined"; group: GroupInfo }
  | { kind: "unreachable"; group: GroupInfo | null; reason: string }
  | { kind: "not_joined" }
  | { kind: "failed"; reason: string };

/** Whether a status document carries any group facts at all (an unreachable status may carry none). */
function groupFactsPresent(value: Record<string, unknown>): boolean {
  const nested = isObject(value.group) ? value.group : null;
  if (nested !== null) {
    if (trimmed(nested.id) !== "" || trimmed(nested.name) !== "" || trimmed(nested.host) !== "") return true;
    if (Array.isArray(nested.members) && nested.members.length > 0) return true;
  }
  return (
    trimmed(value.group_id) !== "" ||
    trimmed(value.group_name) !== "" ||
    trimmed(value["host_" + "peer_id"]) !== "" ||
    trimmed(value.host) !== ""
  );
}

/**
 * Parse one `/api/group/status` answer. The proxy contract has three 200 shapes: joined with live
 * facts, joined-but-unreadable with cached facts (`reachable:false`, never treated as joined), and
 * `{joined:false}` for not joined. A bare group document (older proxy) still parses as joined so
 * a tolerated shape does not become a blank page.
 */
export function parseGroupStatus(value: unknown): GroupStatusRead {
  if (!isObject(value)) return { kind: "not_joined" };
  if (value.joined === false) return { kind: "not_joined" };
  if (value.joined === true && value.reachable === false) {
    const group = parseGroupInfo(value);
    return {
      kind: "unreachable",
      group: group !== null && groupFactsPresent(value) ? group : null,
      reason: HOST_UNREACHABLE_REASON
    };
  }
  const info = parseGroupInfo(value);
  return info === null ? { kind: "not_joined" } : { kind: "joined", group: info };
}

/**
 * Fill the facts an unreachable status could not carry from the last confirmed local cache.
 *
 * The proxy's `reachable:false` document is authoritative for the group's name, identifier and
 * role, but it may omit the group id and lists no members while the group state is unreadable. The
 * page's own cache (written on every live status) still has them, so the cached group panel keeps
 * its id and member list instead of dropping to "—" / empty for the duration of an outage. Nothing
 * is invented: a field stays empty when neither source has it.
 */
export function mergeGroupFacts(returned: GroupInfo | null, cached: GroupInfo | null): GroupInfo | null {
  if (returned === null) return cached;
  if (cached === null) return returned;
  return {
    id: returned.id !== "—" ? returned.id : cached.id,
    name: returned.name,
    host: returned.host !== "—" ? returned.host : cached.host,
    role: returned.role,
    thisDeviceId: returned.thisDeviceId ?? cached.thisDeviceId,
    members: returned.members.length > 0 ? returned.members : cached.members,
    mcpLocal: returned.mcpLocal ?? cached.mcpLocal,
    mcpGroup: returned.mcpGroup ?? cached.mcpGroup
  };
}

/**
 * Read this machine's membership. 404/405/501 and `{joined:false}` are not joined; a 200
 * `{joined:true, reachable:false}` is `unreachable` with the cached group facts it carried; a slow,
 * unreachable or refusing service is `failed` with a sentence the page can name and retry.
 */
export async function readGroupStatus(fetchFn: FetchLike = defaultFetch): Promise<GroupStatusRead> {
  const answer = await groupRequest<unknown>("/api/group/status", { method: "GET" }, fetchFn);
  if (answer.kind === "unavailable") return { kind: "not_joined" };
  if (answer.kind === "failed") return { kind: "failed", reason: answer.reason };
  return parseGroupStatus(answer.value);
}

export type GroupMachine = {
  id: string;
  name: string;
  online: boolean;
  version: string | null;
  lastSeenMs: number | null;
  role: string | null;
};

function parseGroupMachine(value: unknown): GroupMachine | null {
  const member = parseGroupMember(value);
  if (member === null || !isObject(value)) return null;
  return {
    id: member.id,
    name: member.name,
    online: member.online,
    version: trimmed(value.version) || null,
    lastSeenMs: member.lastSeenMs,
    role: trimmed(value.role) || null
  };
}

export type GroupMachinesRead =
  | { kind: "ok"; machines: GroupMachine[] }
  | { kind: "unavailable" }
  | { kind: "failed"; reason: string };

/** Read the group's machines (`GET /api/group/fleet`). */
export async function readGroupFleet(fetchFn: FetchLike = defaultFetch): Promise<GroupMachinesRead> {
  const answer = await groupRequest<unknown>("/api/group/fleet", { method: "GET" }, fetchFn);
  if (answer.kind === "unavailable") return { kind: "unavailable" };
  if (answer.kind === "failed") return { kind: "failed", reason: answer.reason };
  const body = answer.value;
  const raw = Array.isArray(body)
    ? body
    : isObject(body)
      ? Array.isArray(body.machines)
        ? body.machines
        : Array.isArray(body.devices)
          ? body.devices
          : Array.isArray(body.members)
            ? body.members
            : []
      : [];
  return { kind: "ok", machines: raw.map(parseGroupMachine).filter((entry): entry is GroupMachine => entry !== null) };
}

export type GroupAuditLine = {
  tsMs: number;
  kind: string;
  deviceId: string;
  tool: string;
  status: number | null;
  sentence: string;
  caller: string;
  tokenId: string;
};

function parseAuditLine(value: unknown): GroupAuditLine | null {
  if (!isObject(value)) return null;
  const tsMs = finite(value.ts_ms) ?? finite(value.tsMs) ?? finite(value.ts) ?? null;
  if (tsMs === null) return null;
  const statusRaw = value.status;
  const status =
    typeof statusRaw === "number" && Number.isFinite(statusRaw)
      ? statusRaw
      : typeof statusRaw === "string" && /^\d+$/.test(statusRaw)
        ? Number(statusRaw)
        : null;
  return {
    tsMs,
    kind: trimmed(value.kind) || "call",
    deviceId:
      trimmed(value.device_id) ||
      trimmed(value.deviceId) ||
      trimmed(value.target_device_id) ||
      trimmed(value.targetDeviceId),
    tool: trimmed(value.tool),
    status,
    sentence: trimmed(value.sentence) || trimmed(value.detail) || trimmed(value.message),
    caller: trimmed(value.caller) || "group",
    tokenId:
      trimmed(value.token_id) ||
      trimmed(value.tokenId) ||
      trimmed(value.credential_id) ||
      trimmed(value.credentialId)
  };
}

export type GroupAuditRead =
  | { kind: "ok"; lines: GroupAuditLine[] }
  | { kind: "unavailable" }
  | { kind: "failed"; reason: string };

/** Read the group audit window (`GET /api/group/audit?limit=`). */
export async function readGroupAudit(
  limit = 50,
  fetchFn: FetchLike = defaultFetch
): Promise<GroupAuditRead> {
  const answer = await groupRequest<unknown>(
    `/api/group/audit?limit=${encodeURIComponent(String(limit))}`,
    { method: "GET" },
    fetchFn
  );
  if (answer.kind === "unavailable") return { kind: "unavailable" };
  if (answer.kind === "failed") return { kind: "failed", reason: answer.reason };
  const body = answer.value;
  const raw = Array.isArray(body)
    ? body
    : isObject(body)
      ? Array.isArray(body.lines)
        ? body.lines
        : Array.isArray(body.audit)
          ? body.audit
          : Array.isArray(body.rows)
            ? body.rows
            : []
      : [];
  return { kind: "ok", lines: raw.map(parseAuditLine).filter((entry): entry is GroupAuditLine => entry !== null) };
}

export type GroupToken = {
  id: string;
  name: string;
  kind: string;
  deviceIds: string[];
  allowDestructive: boolean | null;
  createdAtMs: number | null;
  lastUsedMs: number | null;
};

function parseToken(value: unknown): GroupToken | null {
  if (!isObject(value)) return null;
  const id = trimmed(value.id);
  if (id === "") return null;
  const deviceIds = Array.isArray(value.device_ids)
    ? value.device_ids.filter((entry): entry is string => typeof entry === "string")
    : [];
  return {
    id,
    name: trimmed(value.name) || id,
    kind: trimmed(value.kind) || (deviceIds.length > 0 ? "fleet" : "fleet"),
    deviceIds,
    allowDestructive: bool(value.allow_destructive),
    createdAtMs: finite(value.created_at_ms) ?? finite(value.createdAtMs),
    lastUsedMs: finite(value.last_used_ms) ?? finite(value.lastUsedMs)
  };
}

export type GroupTokensRead =
  | { kind: "ok"; tokens: GroupToken[] }
  | { kind: "unavailable" }
  | { kind: "failed"; status: number; reason: string };

/** Read the group's AI-client tokens (`GET /api/group/tokens`). Admin-only. */
export async function readGroupTokens(fetchFn: FetchLike = defaultFetch): Promise<GroupTokensRead> {
  const answer = await groupRequest<unknown>("/api/group/tokens", { method: "GET" }, fetchFn);
  if (answer.kind === "unavailable") return { kind: "unavailable" };
  if (answer.kind === "failed") return { kind: "failed", status: answer.status, reason: answer.reason };
  const body = answer.value;
  const raw = Array.isArray(body)
    ? body
    : isObject(body)
      ? Array.isArray(body.tokens)
        ? body.tokens
        : Array.isArray(body.items)
          ? body.items
          : []
      : [];
  return { kind: "ok", tokens: raw.map(parseToken).filter((entry): entry is GroupToken => entry !== null) };
}

export type GroupEpoch =
  | { kind: "ok"; fields: { label: string; value: string }[] }
  | { kind: "unavailable" }
  | { kind: "failed"; reason: string };

/** Read the group's epoch / custody facts (`GET /api/group/epoch`). */
export async function readGroupEpoch(fetchFn: FetchLike = defaultFetch): Promise<GroupEpoch> {
  const answer = await groupRequest<unknown>("/api/group/epoch", { method: "GET" }, fetchFn);
  if (answer.kind === "unavailable") return { kind: "unavailable" };
  if (answer.kind === "failed") return { kind: "failed", reason: answer.reason };
  const body = answer.value;
  if (!isObject(body)) return { kind: "ok", fields: [] };
  const fields: { label: string; value: string }[] = [];
  const add = (label: string, value: unknown) => {
    if (typeof value === "string" && value.trim() !== "") fields.push({ label, value: value.trim() });
    else if (typeof value === "number" && Number.isFinite(value)) fields.push({ label, value: String(value) });
    else if (typeof value === "boolean") fields.push({ label, value: value ? "yes" : "no" });
  };
  add("Epoch", body.epoch);
  add("State", body.state);
  add("Custody", body.custody ?? body.custody_state);
  // `updated_at_ms` is Unix milliseconds: print the readable moment, never the raw 13-digit
  // number. A string `updated_at` (or a malformed value) keeps the tolerant string spelling.
  const updatedMs =
    typeof body.updated_at_ms === "number" && Number.isFinite(body.updated_at_ms) ? body.updated_at_ms : null;
  if (updatedMs !== null) fields.push({ label: "Updated", value: exactMoment(updatedMs) });
  else add("Updated", body.updated_at_ms ?? body.updated_at);
  return { kind: "ok", fields };
}

export type GroupActionResult =
  | { kind: "ok"; value: unknown }
  | { kind: "unavailable" }
  | { kind: "failed"; status: number; reason: string };

/** POST a group action and name the three outcomes the page draws differently. */
export async function groupAction(
  path: string,
  body: unknown = {},
  fetchFn: FetchLike = defaultFetch,
  method = "POST"
): Promise<GroupActionResult> {
  const answer = await groupRequest<unknown>(
    path,
    {
      method,
      ...(method === "DELETE" ? {} : { body: JSON.stringify(body ?? {}) })
    },
    fetchFn,
    GROUP_ACTION_REQUEST_MS
  );
  if (answer.kind === "unavailable") return { kind: "unavailable" };
  if (answer.kind === "failed") return { kind: "failed", status: answer.status, reason: answer.reason };
  return { kind: "ok", value: answer.value };
}

// ── Hostless group read model and actions (slice 4 §1–§2) ────────────────────────────────────

/**
 * A hostless group request's failure, named the way the page draws it.
 *
 * `code` is the server's error word (`invite_not_synced`, `anchor_recovery_required`, …);
 * `retryAfterMs` comes from the body or the `Retry-After` header for 429/503/504. An unavailable
 * (404/405/501) route is the no-group-service compatibility answer; on the hostless contract a
 * 501 can also mean a slice-3 gap (`audit_not_available` / `direct_mcp_not_available`).
 */
export type HostlessFailure =
  | { kind: "unavailable"; status: number; code: string | null }
  | { kind: "failed"; status: number; reason: string; code: string | null; retryAfterMs: number | null };

export type HostlessRead<T> = { kind: "ok"; value: T } | HostlessFailure;

export type HostlessActionResult =
  | { kind: "ok"; value: unknown; status: number }
  | HostlessFailure;

function retryAfterMsOf(body: unknown, response: Response): number | null {
  const fromBody = isObject(body) ? finite(body.retry_after_ms) : null;
  if (fromBody !== null) return fromBody;
  const header =
    typeof response.headers?.get === "function" ? response.headers.get("retry-after") : null;
  if (header === null || header === undefined || header.trim() === "") return null;
  const seconds = Number(header.trim());
  return Number.isFinite(seconds) && seconds >= 0 ? Math.round(seconds * 1000) : null;
}

type RawGroupAnswer =
  | { kind: "ok"; value: unknown; status: number }
  | HostlessFailure;

/**
 * One hostless `/api/group/*` request: bounded, tolerant, and carrying the error word and
 * retry-after the page needs to draw the right state. The legacy `groupRequest` above stays for
 * the 2.2.0 host components/tests during the transition.
 */
async function hostlessRaw(
  path: string,
  init: RequestInit,
  fetchFn: FetchLike,
  timeoutMs: number
): Promise<RawGroupAnswer> {
  let response: Response;
  try {
    response = await bounded(
      fetchFn,
      path,
      {
        ...init,
        headers: {
          accept: "application/json",
          ...(init.body !== undefined && init.body !== null ? { "content-type": "application/json" } : {}),
          ...((init.headers as Record<string, string> | undefined) ?? {})
        }
      },
      timeoutMs
    );
  } catch (cause) {
    return { kind: "failed", status: 0, reason: describeError(cause), code: null, retryAfterMs: null };
  }
  let raw = "";
  try {
    raw = await response.text();
  } catch {
    raw = "";
  }
  let body: unknown = null;
  try {
    body = raw === "" ? null : (JSON.parse(raw) as unknown);
  } catch {
    body = null;
  }
  const codeOf = (): string | null => {
    if (!isObject(body)) return null;
    if (typeof body.error === "string" && body.error.trim() !== "") return body.error.trim();
    if (isObject(body.error) && typeof body.error.code === "string") return body.error.code.trim();
    return null;
  };
  if (response.status === 404 || response.status === 405 || response.status === 501) {
    return { kind: "unavailable", status: response.status, code: codeOf() };
  }
  if (!response.ok) {
    return {
      kind: "failed",
      status: response.status,
      reason: messageOf(body) ?? `HTTP ${response.status}`,
      code: codeOf(),
      retryAfterMs: retryAfterMsOf(body, response)
    };
  }
  return { kind: "ok", value: body, status: response.status };
}

async function hostlessRead<T>(
  path: string,
  parse: (value: unknown) => T,
  fetchFn: FetchLike,
  timeoutMs: number = GROUP_READ_REQUEST_MS
): Promise<HostlessRead<T>> {
  const answer = await hostlessRaw(path, { method: "GET" }, fetchFn, timeoutMs);
  if (answer.kind !== "ok") return answer;
  return { kind: "ok", value: parse(answer.value) };
}

async function hostlessAction(
  path: string,
  body: unknown,
  fetchFn: FetchLike,
  method = "POST"
): Promise<HostlessActionResult> {
  const answer = await hostlessRaw(
    path,
    {
      method,
      ...(method === "DELETE" ? {} : { body: JSON.stringify(body ?? {}) })
    },
    fetchFn,
    GROUP_ACTION_REQUEST_MS
  );
  if (answer.kind !== "ok") return answer;
  return { kind: "ok", value: answer.value, status: answer.status };
}

/** One read's value or its failure; callers that only need a value can switch on `kind`. */
export function groupErrorOf(
  result: HostlessFailure | HostlessRead<unknown> | HostlessActionResult
): { code: string | null; status: number; reason: string; retryAfterMs: number | null } | null {
  if (result.kind === "ok") return null;
  if (result.kind === "unavailable") {
    return { code: result.code, status: result.status, reason: "the group service is not available on this build", retryAfterMs: null };
  }
  return { code: result.code, status: result.status, reason: result.reason, retryAfterMs: result.retryAfterMs };
}

/**
 * The unified status read: a hostless answer parses into `HostlessStatus`; a 2.2.0 host-shaped
 * answer (no hostless state on the machine yet) falls through to the legacy parser so the
 * transition fixtures and old behaviour keep working. Unavailable/404 is "not joined" as before.
 */
export type GroupStatusModelRead =
  | { kind: "hostless"; status: HostlessStatus }
  | { kind: "legacy"; legacy: GroupStatusRead }
  | { kind: "failed"; reason: string };

export async function readGroupStatusModel(
  fetchFn: FetchLike = defaultFetch
): Promise<GroupStatusModelRead> {
  const answer = await hostlessRaw("/api/group/status", { method: "GET" }, fetchFn, GROUP_READ_REQUEST_MS);
  if (answer.kind === "unavailable") return { kind: "legacy", legacy: { kind: "not_joined" } };
  if (answer.kind === "failed") return { kind: "failed", reason: answer.reason };
  const hostless = parseHostlessStatus(answer.value);
  if (hostless !== null) return { kind: "hostless", status: hostless };
  return { kind: "legacy", legacy: parseGroupStatus(answer.value) };
}

export async function readHostlessStatus(fetchFn: FetchLike = defaultFetch): Promise<HostlessRead<HostlessStatus>> {
  const answer = await hostlessRaw("/api/group/status", { method: "GET" }, fetchFn, GROUP_READ_REQUEST_MS);
  if (answer.kind !== "ok") return answer;
  const status = parseHostlessStatus(answer.value);
  if (status === null) {
    return {
      kind: "failed",
      status: 0,
      reason: "this machine answered with a 2.2.0 host-shaped group status, not a hostless group state",
      code: "legacy_host_status",
      retryAfterMs: null
    };
  }
  return { kind: "ok", value: status };
}

/**
 * Transition bridge: a 2.2.0 host-shaped status shaped for the hostless page.
 *
 * Only used while the page can still meet a 2.2.0 machine that has no hostless state. The result
 * never carries a retired authority fact: the legacy 64-hex identifier is dropped, an unreadable
 * state becomes an out-of-sync membership (the hostless state where peers are not answering), and
 * the anchor is "not configured" because a 2.2.0 group has none. The old cache key is read only to
 * supply the cached facts an unreachable answer could not echo; the hostless page never writes it.
 */
export function hostlessStatusFromLegacy(
  read: GroupStatusRead,
  cached: GroupInfo | null = null
): HostlessStatus {
  if (read.kind === "not_joined" || read.kind === "failed") return emptyHostlessStatus();
  const info = read.kind === "joined" ? read.group : mergeGroupFacts(read.group, cached);
  if (info === null) return emptyHostlessStatus();
  const waiting = read.kind === "unreachable";
  const thisId = info.thisDeviceId;
  const members: HostlessMember[] = info.members.map((member) => ({
    id: member.id,
    name: member.name,
    role: member.role === "host" ? "admin" : member.role,
    isSelf: thisId !== null && member.id !== "" && member.id === thisId,
    addedMs: null
  }));
  const groupName = info.name === "group" ? "" : info.name;
  const groupId = info.id === "—" ? "" : info.id;
  return emptyHostlessStatus({
    joined: true,
    removed: false,
    left: false,
    group: { id: groupId, name: groupName, generation: null, fenceId: null, epoch: null },
    role: info.role === "host" ? "admin" : info.role,
    thisDeviceId: thisId,
    fenceId: null,
    generation: null,
    admins: [],
    tokenEpoch: null,
    members,
    sync: {
      state: waiting ? "waiting_for_peers" : "fresh",
      lastMergedFence: null,
      lastSyncedMs: null,
      reachablePeers: waiting ? 0 : members.length,
      totalPeers: Math.max(0, members.length - 1),
      pendingProposals: 0,
      pendingOps: 0,
      adminConflict: null
    },
    inviteReissueRequired: false,
    invites: { live: 0, cap: null, clearedAtMs: null, clearedByFenceId: null, clearedReason: null },
    anchor: { configured: false, pubkey: null, fingerprint: null },
    recovery: { needed: false, reason: null, pending: null, lastRecovery: null },
    pendingAcceptance: [],
    migration: null,
    legacy: null,
    mcp: { local: info.mcpLocal, group: info.mcpGroup }
  });
}

export async function readHostlessFleet(fetchFn: FetchLike = defaultFetch): Promise<HostlessRead<HostlessFleet>> {
  return hostlessRead("/api/group/fleet", parseHostlessFleet, fetchFn);
}

export async function readHostlessAudit(
  limit = 50,
  fetchFn: FetchLike = defaultFetch,
  beforeMs?: number | null
): Promise<HostlessRead<HostlessAudit>> {
  const before = beforeMs === undefined || beforeMs === null ? "" : `&before_ms=${encodeURIComponent(String(beforeMs))}`;
  return hostlessRead(
    `/api/group/audit?limit=${encodeURIComponent(String(limit))}${before}`,
    parseHostlessAudit,
    fetchFn
  );
}

export async function readHostlessTokens(fetchFn: FetchLike = defaultFetch): Promise<HostlessRead<HostlessTokens>> {
  return hostlessRead("/api/group/tokens", parseHostlessTokens, fetchFn);
}

export async function readHostlessEpoch(fetchFn: FetchLike = defaultFetch): Promise<HostlessRead<HostlessEpoch>> {
  return hostlessRead("/api/group/epoch", parseHostlessEpoch, fetchFn);
}

export async function readHostlessInvites(fetchFn: FetchLike = defaultFetch): Promise<HostlessRead<HostlessInvites>> {
  return hostlessRead("/api/group/invites", parseHostlessInvites, fetchFn);
}

export async function readHostlessProposals(
  fetchFn: FetchLike = defaultFetch
): Promise<HostlessRead<HostlessProposals>> {
  return hostlessRead("/api/group/proposals", parseHostlessProposals, fetchFn);
}

export async function readHostlessRecovery(
  fetchFn: FetchLike = defaultFetch
): Promise<HostlessRead<HostlessRecoveryView>> {
  return hostlessRead("/api/group/recovery", parseHostlessRecoveryView, fetchFn);
}

// ── Hostless actions (local; no host RPC) ──────────────────────────────────────────────────────

/** `POST /api/group/create`: local genesis; a 64-hex `anchor_pubkey` is required (no keygen here). */
export async function createGroup(
  input: { name: string; anchorPubkey: string },
  fetchFn: FetchLike = defaultFetch
): Promise<HostlessActionResult> {
  return hostlessAction(
    "/api/group/create",
    { name: input.name.trim(), anchor_pubkey: input.anchorPubkey.trim() },
    fetchFn
  );
}

/** The wire body for a join: an invite link/URI, or the structured pieces; never the retired peer-id field. */
export function joinBodyFor(
  input:
    | InviteInput
    | { inviteUri?: string; code?: string; groupId?: string; inviteId?: string; hints?: unknown; expectedDeviceId?: string }
): Record<string, unknown> {
  if ("kind" in input) {
    if (input.kind === "uri") return { invite: input.inviteUri };
    if (input.kind === "code") return { code: input.code };
    return {};
  }
  if (typeof input.inviteUri === "string" && input.inviteUri.trim() !== "") {
    return { invite: input.inviteUri.trim() };
  }
  const body: Record<string, unknown> = {};
  if (typeof input.code === "string" && input.code.trim() !== "") body.code = input.code.trim();
  if (typeof input.groupId === "string" && input.groupId.trim() !== "") body.group_id = input.groupId.trim();
  if (typeof input.inviteId === "string" && input.inviteId.trim() !== "") body.invite_id = input.inviteId.trim();
  if (input.hints !== undefined) body.hints = input.hints;
  if (typeof input.expectedDeviceId === "string" && input.expectedDeviceId.trim() !== "") {
    body.expected_device_id = input.expectedDeviceId.trim();
  }
  return body;
}

/** `POST /api/group/join`: join with an invite link/code; a dial address is rejected server-side. */
export async function joinGroup(
  input:
    | InviteInput
    | { inviteUri?: string; code?: string; groupId?: string; inviteId?: string; hints?: unknown; expectedDeviceId?: string },
  fetchFn: FetchLike = defaultFetch
): Promise<HostlessActionResult> {
  return hostlessAction("/api/group/join", joinBodyFor(input), fetchFn);
}

/** `POST /api/group/invite`: mint a one-time member invite; response carries code/URI/hints once. */
export async function createInvite(
  input: { expiresInS?: number; expectedDeviceId?: string; note?: string } = {},
  fetchFn: FetchLike = defaultFetch
): Promise<HostlessActionResult> {
  const body: Record<string, unknown> = {};
  if (input.expiresInS !== undefined) body.expires_in_s = input.expiresInS;
  if (input.expectedDeviceId !== undefined && input.expectedDeviceId.trim() !== "") {
    body.expected_device_id = input.expectedDeviceId.trim();
  }
  if (input.note !== undefined && input.note.trim() !== "") body.note = input.note.trim();
  return hostlessAction("/api/group/invite", body, fetchFn);
}

export async function revokeInvite(id: string, fetchFn: FetchLike = defaultFetch): Promise<HostlessActionResult> {
  return hostlessAction(`/api/group/invites/${encodeURIComponent(id)}/revoke`, {}, fetchFn);
}

/** `POST /api/group/promote` (or `/pair` to add a correlation code): admin proposes a member as admin. */
export async function promoteMember(
  deviceId: string,
  options: { pair?: boolean } = {},
  fetchFn: FetchLike = defaultFetch
): Promise<HostlessActionResult> {
  return hostlessAction(options.pair === true ? "/api/group/pair" : "/api/group/promote", { device_id: deviceId }, fetchFn);
}

/** `POST /api/group/accept`: this machine accepts an incoming admin promotion. */
export async function acceptProposal(
  proposalId: string,
  fetchFn: FetchLike = defaultFetch
): Promise<HostlessActionResult> {
  return hostlessAction("/api/group/accept", { proposal_id: proposalId }, fetchFn);
}

/** `POST /api/group/pair/redeem`: accept the promotion matched by the correlation code. */
export async function redeemPairingCode(code: string, fetchFn: FetchLike = defaultFetch): Promise<HostlessActionResult> {
  return hostlessAction("/api/group/pair/redeem", { code: code.trim() }, fetchFn);
}

export async function declineProposal(
  proposalId: string,
  fetchFn: FetchLike = defaultFetch
): Promise<HostlessActionResult> {
  return hostlessAction(`/api/group/proposals/${encodeURIComponent(proposalId)}/decline`, {}, fetchFn);
}

export async function signProposal(
  proposalId: string,
  fetchFn: FetchLike = defaultFetch
): Promise<HostlessActionResult> {
  return hostlessAction(`/api/group/proposals/${encodeURIComponent(proposalId)}/sign`, {}, fetchFn);
}

export async function withdrawProposal(
  proposalId: string,
  fetchFn: FetchLike = defaultFetch
): Promise<HostlessActionResult> {
  return hostlessAction(`/api/group/proposals/${encodeURIComponent(proposalId)}/withdraw`, {}, fetchFn);
}

/** Offline co-sign blob exchange (pending slice 2: endpoints may not be exposed yet; T2 hides them). */
export async function exportProposalBlob(
  proposalId: string,
  fetchFn: FetchLike = defaultFetch
): Promise<HostlessActionResult> {
  return hostlessAction("/api/group/proposals/export", { proposal_id: proposalId }, fetchFn);
}

export async function importProposalBlob(
  blob: string,
  fetchFn: FetchLike = defaultFetch
): Promise<HostlessActionResult> {
  return hostlessAction("/api/group/proposals/import", { blob }, fetchFn);
}

/** `POST /api/group/machines/:id/remove`: member op or admin fence proposal. */
export async function removeMachine(
  deviceId: string,
  fetchFn: FetchLike = defaultFetch
): Promise<HostlessActionResult> {
  return hostlessAction(`/api/group/machines/${encodeURIComponent(deviceId)}/remove`, {}, fetchFn);
}

export async function leaveGroupAction(fetchFn: FetchLike = defaultFetch): Promise<HostlessActionResult> {
  return hostlessAction("/api/group/leave", {}, fetchFn);
}

export async function renameGroup(name: string, fetchFn: FetchLike = defaultFetch): Promise<HostlessActionResult> {
  return hostlessAction("/api/group/rename", { name: name.trim() }, fetchFn);
}

/**
 * `POST /api/group/tokens`: mint a fleet token. `device_ids` is the explicit, non-empty machine
 * list — the page never fills "all machines"; an empty list is a local refusal, nothing sent.
 */
export async function mintFleetToken(
  input: {
    name: string;
    deviceIds: readonly string[];
    allowDestructive?: boolean;
    tools?: readonly string[];
    expiresInS?: number;
  },
  fetchFn: FetchLike = defaultFetch
): Promise<HostlessActionResult> {
  const deviceIds = input.deviceIds.map((id) => id.trim()).filter((id) => id !== "");
  if (deviceIds.length === 0) {
    return {
      kind: "failed",
      status: 0,
      reason: "Choose at least one machine for this token; the all-machines scope is retired.",
      code: "explicit_scope_required",
      retryAfterMs: null
    };
  }
  const body: Record<string, unknown> = {
    name: input.name.trim(),
    device_ids: deviceIds,
    allow_destructive: input.allowDestructive === true
  };
  if (input.tools !== undefined) body.tools = [...input.tools];
  if (input.expiresInS !== undefined) body.expires_in_s = input.expiresInS;
  return hostlessAction("/api/group/tokens", body, fetchFn);
}

export async function revokeFleetToken(id: string, fetchFn: FetchLike = defaultFetch): Promise<HostlessActionResult> {
  return hostlessAction(`/api/group/tokens/${encodeURIComponent(id)}`, {}, fetchFn, "DELETE");
}

/**
 * `POST /api/local/install-token/rotate`: disconnect the `本机 AI` row by replacing the device
 * install token. The page never needs the new plaintext; a fresh `POST /api/local/connect` is the
 * only way to obtain it again. The route is local-page only (loopback + same-origin).
 */
export async function rotateInstallToken(fetchFn: FetchLike = defaultFetch): Promise<HostlessActionResult> {
  return hostlessAction("/api/local/install-token/rotate", {}, fetchFn);
}

// ── Recovery anchor ceremony helpers (raw fence JSON ↔ base64url blob) ────────────────────────

const RECOVERY_IMPORT_NOT_JSON =
  "That looks like JSON but is not valid JSON. Paste the signed recovery fence JSON from anchor-sign, or the base64url recovery blob. Nothing was imported.";
const RECOVERY_IMPORT_NOT_FENCE =
  "That JSON is not a signed recovery fence. Paste the signed recovery fence JSON from anchor-sign, or the base64url recovery blob. Nothing was imported.";
const RECOVERY_IMPORT_NOT_BLOB =
  "That is neither a signed recovery fence JSON nor a base64url recovery blob. Paste the JSON file anchor-sign wrote, or the blob. Nothing was imported.";
const BASE64URL_TEXT = /^[A-Za-z0-9_\-+/]+={0,2}$/;

/** Encode UTF-8 JSON text the way the node's `decode_blob` expects (URL-safe, no padding). */
function base64UrlEncodeUtf8(text: string): string {
  const bytes = new TextEncoder().encode(text);
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

/** Decode a base64url (or standard base64) UTF-8 blob; null when it is not decodable text. */
function base64UrlDecodeUtf8(blob: string): string | null {
  const text = blob.trim();
  if (text === "" || !BASE64URL_TEXT.test(text)) return null;
  const normalized = text.replace(/-/g, "+").replace(/_/g, "/");
  if (normalized.length % 4 === 1) return null;
  const padded = normalized + "=".repeat((4 - (normalized.length % 4)) % 4);
  try {
    const binary = atob(padded);
    const bytes = new Uint8Array(binary.length);
    for (let at = 0; at < binary.length; at += 1) bytes[at] = binary.charCodeAt(at);
    return new TextDecoder("utf-8", { fatal: true }).decode(bytes);
  } catch {
    return null;
  }
}

export type RecoveryImportEncoding =
  | { ok: true; blob: string; shape: "fence" | "wrapper" | "blob" }
  | {
      ok: false;
      code: "recovery_import_json_invalid" | "recovery_import_not_fence" | "recovery_import_not_blob";
      message: string;
    };

/**
 * Normalize what the operator pastes into the Recovery import sheet into the `{blob}` body the
 * node's `/api/group/recovery/import` decodes.
 *
 * `anchor-sign` writes a plain signed recovery fence JSON that a member already holding the ledger
 * can import; `anchor-verify --import-out`/`--blob-out` writes the `{fence, genesis, fences[, ops]}`
 * proof wrapper/blob a fresh or removed machine needs. The node expects base64url JSON (or a raw
 * JSON body); the minimal compatible path is to UTF-8/base64url-encode JSON here, so the wire body
 * stays `{blob}` for every build. A blob the operator already has is sent through unchanged.
 * Malformed input is refused locally with a named sentence.
 */
export function encodeRecoveryImport(input: string): RecoveryImportEncoding {
  const text = input.trim();
  if (text === "") {
    return { ok: false, code: "recovery_import_not_blob", message: RECOVERY_IMPORT_NOT_BLOB };
  }
  if (text.startsWith("{") || text.startsWith("[")) {
    let parsed: unknown;
    try {
      parsed = JSON.parse(text);
    } catch {
      return { ok: false, code: "recovery_import_json_invalid", message: RECOVERY_IMPORT_NOT_JSON };
    }
    const object = isObject(parsed) ? parsed : null;
    const wrapped = object !== null && isObject(object.fence) ? object.fence : null;
    const wrapper = wrapped !== null && (isObject(wrapped.snapshot) || typeof wrapped.id === "string");
    const fence = object !== null && isObject(object.snapshot);
    if (object === null || (!wrapper && !fence)) {
      return { ok: false, code: "recovery_import_not_fence", message: RECOVERY_IMPORT_NOT_FENCE };
    }
    return {
      ok: true,
      blob: base64UrlEncodeUtf8(JSON.stringify(parsed)),
      shape: wrapper ? "wrapper" : "fence"
    };
  }
  if (!BASE64URL_TEXT.test(text) || text.replace(/=+$/, "").length % 4 === 1) {
    return { ok: false, code: "recovery_import_not_blob", message: RECOVERY_IMPORT_NOT_BLOB };
  }
  return { ok: true, blob: text, shape: "blob" };
}

export type RecoveryHeadJson =
  | { ok: true; json: string; fenceId: string | null }
  | { ok: false; message: string };

/**
 * Decode the `recovery_head` export blob into the plain canonical-head fence JSON that
 * `anchor-head --out` also writes. That bare head is display-only: the anchor tools take the
 * chain-proof blob itself (or `anchor-head --proof-out` / `--data`). The page only decodes public
 * data; the anchor seed never enters this path.
 */
export function recoveryHeadJsonFromBlob(blob: string): RecoveryHeadJson {
  const text = base64UrlDecodeUtf8(blob);
  if (text === null) {
    return {
      ok: false,
      message:
        "The exported head blob could not be decoded on this page. Copy the blob and decode it offline as JSON, or export again from an honest member."
    };
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    return {
      ok: false,
      message: "The exported head blob did not contain JSON. Copy the blob and decode it offline, or export again."
    };
  }
  const object = isObject(parsed) ? parsed : null;
  const fence = object === null ? null : isObject(object.fence) ? object.fence : isObject(object.snapshot) ? object : null;
  if (fence === null) {
    return {
      ok: false,
      message: "The exported head blob did not carry a head fence. Copy the blob and decode it offline, or export again."
    };
  }
  return {
    ok: true,
    json: `${JSON.stringify(fence, null, 2)}\n`,
    fenceId: typeof fence.id === "string" ? fence.id : null
  };
}

export async function exportRecovery(fetchFn: FetchLike = defaultFetch): Promise<HostlessRead<RecoveryExport>> {
  const answer = await hostlessRaw("/api/group/recovery/export", { method: "POST", body: JSON.stringify({}) }, fetchFn, GROUP_ACTION_REQUEST_MS);
  if (answer.kind !== "ok") return answer;
  const value = parseRecoveryExport(answer.value);
  if (value === null) {
    return { kind: "failed", status: 0, reason: "the recovery export answered without a blob", code: "invalid_recovery_blob", retryAfterMs: null };
  }
  return { kind: "ok", value };
}

export async function importRecovery(
  input: string,
  fetchFn: FetchLike = defaultFetch
): Promise<HostlessRead<RecoveryImportResult>> {
  const encoded = encodeRecoveryImport(input);
  if (!encoded.ok) {
    return { kind: "failed", status: 0, reason: encoded.message, code: encoded.code, retryAfterMs: null };
  }
  const answer = await hostlessRaw(
    "/api/group/recovery/import",
    { method: "POST", body: JSON.stringify({ blob: encoded.blob }) },
    fetchFn,
    GROUP_ACTION_REQUEST_MS
  );
  if (answer.kind !== "ok") return answer;
  return { kind: "ok", value: parseRecoveryImport(answer.value) };
}

export async function acceptRecovery(
  input: { fenceId?: string; blob?: string },
  fetchFn: FetchLike = defaultFetch
): Promise<HostlessRead<RecoveryAcceptResult>> {
  const body: Record<string, unknown> = {};
  if (input.fenceId !== undefined) body.fence_id = input.fenceId;
  if (input.blob !== undefined) body.blob = input.blob;
  const answer = await hostlessRaw("/api/group/recovery/accept", { method: "POST", body: JSON.stringify(body) }, fetchFn, GROUP_ACTION_REQUEST_MS);
  if (answer.kind !== "ok") return answer;
  return { kind: "ok", value: parseRecoveryAccept(answer.value) };
}

/** `POST /api/group/sync`: bounded anti-entropy/presence refresh for Retry / Sync now. */
export async function syncGroup(
  waitMs = 1500,
  fetchFn: FetchLike = defaultFetch
): Promise<HostlessRead<SyncResult>> {
  const clamped = Math.max(0, Math.min(3000, Math.round(waitMs)));
  const answer = await hostlessRaw(
    "/api/group/sync",
    { method: "POST", body: JSON.stringify({ wait_ms: clamped }) },
    fetchFn,
    Math.max(GROUP_ACTION_REQUEST_MS, clamped + 1000)
  );
  if (answer.kind !== "ok") return answer;
  return { kind: "ok", value: parseSyncResult(answer.value) };
}

/** Tooling actions (slice 2/3): not required by the page's core flow; kept for a future action. */
export async function bumpEpoch(fetchFn: FetchLike = defaultFetch): Promise<HostlessActionResult> {
  return hostlessAction("/api/group/epoch/bump", {}, fetchFn);
}

export async function compactGroup(fetchFn: FetchLike = defaultFetch): Promise<HostlessActionResult> {
  return hostlessAction("/api/group/compact", {}, fetchFn);
}

/** Parse one action answer into a proposal when it carries one (`promote`/`pair`/`sign`/…). */
export function proposalFromAction(value: unknown): ReturnType<typeof parseProposal> {
  return parseProposal(value);
}

/** Parse one invite-create answer into the one-time code/URI/hints the sheet shows once. */
export function inviteFromAction(value: unknown): HostlessInviteCreated | null {
  return parseInviteCreated(value);
}

// ── Local MCP reads the shell itself needs ───────────────────────────────────────────────────

export type LocalToolEntry = {
  name: string;
  description?: string;
  destructive: boolean | null;
};

/**
 * Read this machine's tools over the local page door (`POST /api/local/mcp` `tools/list`).
 *
 * The group/hub `/tools` registry route does not exist on the local entry, and the embedded
 * fallback list has no destructive flags; `tools/list` is the device's own catalogue with
 * `annotations.destructiveHint`, so the Tools tab draws the real machine surface on local scope.
 */
export async function readLocalToolList(fetchFn: FetchLike = defaultFetch): Promise<LocalToolEntry[]> {
  let response: Response;
  try {
    response = await bounded(
      fetchFn,
      "/api/local/mcp",
      {
        method: "POST",
        headers: { "content-type": "application/json", accept: "application/json" },
        body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/list", params: {} })
      },
      LOCAL_TOOLS_REQUEST_MS
    );
  } catch (cause) {
    throw new Error(`the local MCP door did not answer (${describeError(cause)})`);
  }
  let raw = "";
  try {
    raw = await response.text();
  } catch {
    raw = "";
  }
  let body: unknown = null;
  try {
    body = raw === "" ? null : (JSON.parse(raw) as unknown);
  } catch {
    body = null;
  }
  if (!response.ok) {
    throw new Error(messageOf(body) ?? `the local MCP door answered HTTP ${response.status}`);
  }
  if (!isObject(body)) throw new Error("the local MCP door answered without a JSON-RPC body");
  const rpcError = isObject(body.error) ? body.error : null;
  if (rpcError !== null) throw new Error(trimmed(rpcError.message) || "the local MCP door refused tools/list");
  const result = isObject(body.result) ? body.result : null;
  const tools = result !== null && Array.isArray(result.tools) ? result.tools : null;
  if (tools === null) throw new Error("the local MCP door answered without a tool list");
  const entries: LocalToolEntry[] = [];
  for (const value of tools) {
    if (!isObject(value)) continue;
    const name = trimmed(value.name);
    if (name === "") continue;
    const annotations = isObject(value.annotations) ? value.annotations : null;
    const destructiveHint = annotations !== null ? bool(annotations.destructiveHint) : null;
    const readOnlyHint = annotations !== null ? bool(annotations.readOnlyHint) : null;
    const destructive =
      destructiveHint !== null ? destructiveHint : readOnlyHint !== null ? !readOnlyHint : null;
    const entry: LocalToolEntry = { name, destructive };
    const description = trimmed(value.description);
    if (description !== "") entry.description = description;
    entries.push(entry);
  }
  return entries;
}

// AI-operations page reads/actions and pure model (design/page.md §4): re-exported so the page's
// existing localApi import surface stays one module; the implementations live in `local/`.
export * from "./local/operatorApi";
export * from "./local/localAiModel";
export * from "./local/observeApi";
