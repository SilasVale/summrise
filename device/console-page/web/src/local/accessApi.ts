/**
 * Access page API helpers: AI clients, their per-credential tools profile, and the pinned tool
 * profile tables (`core` default / `full` adds management; `txn.*` is never advertised or shown).
 *
 * Pinned shape (final contract §5/§9; the backend endpoint is not in tree yet — the Access
 * surface degrades honestly when it answers 404):
 *
 *   GET /api/local/clients
 *   → { v: 1,
 *       profiles: { core: { tools: string[] }, full: { tools: string[] } },
 *       clients: [ { client_key: "install" | "token:<id>",
 *                    credential: { kind: "install_token" | "fleet_token", id: string },
 *                    label: "DeepSeek Harness 0.4.0" | null,
 *                    client: { name, version } | null,
 *                    connected: boolean,
 *                    tools_profile: "core" | "full",
 *                    last_seen_ms: number | null,
 *                    recent_task: { task_id, title, state } | null } ] }
 *
 *   POST /api/local/clients/profile  { client_key, profile: "core" | "full" }
 *   → { client_key, tools_profile }
 *
 * `client_key` is always the verified credential key (never `clientInfo.name`); `clientInfo` is
 * display attribution only. No request here carries a credential, cookie or token.
 */
import type { FetchLike } from "../localApi";

export type AccessProfile = "core" | "full";

export type AccessClient = {
  clientKey: string;
  credentialKind: string;
  credentialId: string;
  label: string;
  client: { name: string; version: string } | null;
  connected: boolean;
  profile: AccessProfile;
  lastSeenMs: number | null;
  recentTask: { id: string; title: string; state: string } | null;
};

export type AccessProfiles = { core: string[]; full: string[] };

export type AccessClientsRead = {
  clients: AccessClient[];
  profiles: AccessProfiles;
};

export type AccessResult<T> =
  | { kind: "ok"; value: T }
  | { kind: "failed"; status: number; code: string | null; reason: string; offline: boolean };

/** The pinned core/full tool profile tables (final contract §5; no `txn.*` anywhere). */
export const PINNED_PROFILES: AccessProfiles = {
  core: [
    "task.begin",
    "task.update",
    "task.end",
    "task.status",
    "task.list",
    "browser.open",
    "browser.navigate",
    "browser.eval",
    "browser.click",
    "browser.type",
    "browser.screenshot",
    "browser.close",
    "browser.list",
    "terminal.create",
    "terminal.write",
    "terminal.read",
    "terminal.resize",
    "terminal.close",
    "terminal.list",
    "terminal.screen",
    "terminal.goal",
    "runs.exec",
    "runs.status",
    "runs.list",
    "runs.get",
    "files.read",
    "files.write",
    "files.mkdir",
    "files.list",
    "memory.append",
    "memory.update",
    "memory.delete",
    "memory.search",
    "memory.list",
    "memory.export",
    "state.get",
    "host.facts",
    "screen.capture"
  ],
  full: [
    "forward.add",
    "forward.remove",
    "forward.list",
    "monitor.add",
    "monitor.remove",
    "monitor.list",
    "monitor.probe",
    "monitor.status",
    "plugins.add",
    "plugins.remove",
    "plugins.restart",
    "plugins.list",
    "plugins.inspect",
    "plugins.logs",
    "system.process_list",
    "system.process_kill",
    "system.net_test",
    "journal.get",
    "journal.read",
    "journal.day",
    "host.restart",
    "browser.shutdown"
  ]
};

/** Never advertised and never shown: drop any `txn.*` row a buggy answer might carry. */
export function withoutTxn(tools: readonly string[]): string[] {
  return tools.filter((tool) => typeof tool === "string" && tool !== "" && !tool.startsWith("txn."));
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function text(value: unknown): string {
  return typeof value === "string" ? value.trim() : "";
}

function num(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function profileOf(value: unknown): AccessProfile {
  return value === "full" ? "full" : "core";
}

export function parseAccessClient(value: unknown): AccessClient | null {
  if (!isRecord(value)) return null;
  const clientKey = text(value.client_key) || text(value.clientKey);
  if (clientKey === "") return null;
  const credential = isRecord(value.credential) ? value.credential : {};
  const rawClient = isRecord(value.client) ? value.client : null;
  const client =
    rawClient !== null && (text(rawClient.name) !== "" || text(rawClient.version) !== "")
      ? { name: text(rawClient.name), version: text(rawClient.version) }
      : null;
  const rawTask = isRecord(value.recent_task) ? value.recent_task : null;
  const recentTask =
    rawTask !== null && text(rawTask.task_id) !== ""
      ? { id: text(rawTask.task_id), title: text(rawTask.title), state: text(rawTask.state) }
      : null;
  const label = text(value.label) || (client !== null ? `${client.name}${client.version !== "" ? ` ${client.version}` : ""}`.trim() : "") || clientKey;
  return {
    clientKey,
    credentialKind: text(credential.kind) || "credential",
    credentialId: text(credential.id) || clientKey,
    label,
    client,
    connected: value.connected === true,
    profile: profileOf(value.tools_profile),
    lastSeenMs: num(value.last_seen_ms),
    recentTask
  };
}

export function parseAccessProfiles(value: unknown): AccessProfiles {
  if (!isRecord(value)) return { core: [...PINNED_PROFILES.core], full: [...PINNED_PROFILES.full] };
  const coreRaw = isRecord(value.core) && Array.isArray(value.core.tools) ? value.core.tools : Array.isArray(value.core) ? value.core : null;
  const fullRaw = isRecord(value.full) && Array.isArray(value.full.tools) ? value.full.tools : Array.isArray(value.full) ? value.full : null;
  const core = coreRaw !== null ? withoutTxn(coreRaw.filter((tool): tool is string => typeof tool === "string")) : [...PINNED_PROFILES.core];
  const full = fullRaw !== null ? withoutTxn(fullRaw.filter((tool): tool is string => typeof tool === "string")) : [...PINNED_PROFILES.full];
  return { core, full };
}

export function parseAccessClients(value: unknown): AccessClientsRead {
  const record = isRecord(value) ? value : {};
  const rows = Array.isArray(record.clients) ? record.clients : [];
  const clients: AccessClient[] = [];
  for (const row of rows) {
    const client = parseAccessClient(row);
    if (client !== null) clients.push(client);
  }
  return { clients, profiles: parseAccessProfiles(record.profiles) };
}

async function accessRequest(method: "GET" | "POST", path: string, body: unknown, fetchFn: FetchLike): Promise<{ ok: true; value: unknown; status: number } | { ok: false; status: number; code: string | null; reason: string; offline: boolean }> {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 7_000);
  let response: Response;
  try {
    response = await fetchFn(path, {
      method,
      signal: controller.signal,
      headers: { accept: "application/json", ...(body !== undefined ? { "content-type": "application/json" } : {}) },
      ...(body !== undefined ? { body: JSON.stringify(body) } : {})
    });
  } catch (cause) {
    return { ok: false, status: 0, code: "network", reason: cause instanceof Error ? cause.message : "network error", offline: true };
  } finally {
    clearTimeout(timer);
  }
  let raw = "";
  try {
    raw = await response.text();
  } catch {
    raw = "";
  }
  let parsed: unknown = null;
  try {
    parsed = raw === "" ? null : (JSON.parse(raw) as unknown);
  } catch {
    parsed = null;
  }
  if (!response.ok) {
    const nested = isRecord(parsed) && isRecord(parsed.error) ? parsed.error : null;
    const code = nested !== null && typeof nested.code === "string" ? nested.code : isRecord(parsed) && typeof parsed.error === "string" ? parsed.error : null;
    const reason = nested !== null && typeof nested.message === "string" ? nested.message : isRecord(parsed) && typeof parsed.message === "string" ? parsed.message : `HTTP ${response.status}`;
    return { ok: false, status: response.status, code, reason, offline: false };
  }
  return { ok: true, value: parsed, status: response.status };
}

/** `GET /api/local/clients` — known AI credentials, profiles and the profile tool tables. */
export async function readAccessClients(fetchFn: FetchLike = (input, init) => fetch(input, init)): Promise<AccessResult<AccessClientsRead>> {
  const answer = await accessRequest("GET", "/api/local/clients", undefined, fetchFn);
  if (!answer.ok) return { kind: "failed", status: answer.status, code: answer.code, reason: answer.reason, offline: answer.offline };
  return { kind: "ok", value: parseAccessClients(answer.value) };
}

/** `POST /api/local/clients/profile` — switch one verified credential between `core` and `full`. */
export async function setClientProfile(clientKey: string, profile: AccessProfile, fetchFn: FetchLike = (input, init) => fetch(input, init)): Promise<AccessResult<{ clientKey: string; profile: AccessProfile }>> {
  const answer = await accessRequest("POST", "/api/local/clients/profile", { client_key: clientKey, profile }, fetchFn);
  if (!answer.ok) return { kind: "failed", status: answer.status, code: answer.code, reason: answer.reason, offline: answer.offline };
  const value = isRecord(answer.value) ? answer.value : {};
  return { kind: "ok", value: { clientKey: text(value.client_key) || clientKey, profile: profileOf(value.tools_profile) } };
}
