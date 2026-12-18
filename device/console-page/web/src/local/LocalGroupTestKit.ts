/**
 * Test kit for the hostless group panel suites: a hostless status fixture builder, a recording
 * fetch mock, a panel/onboarding render harness and a clipboard stub. Test-only; not shipped.
 */
import { createElement } from "react";
import { render } from "@testing-library/react";
import { vi } from "vitest";
import type { FetchLike } from "../localApi";
import { parseHostlessStatus, type GroupView, type HostlessStatus } from "./localGroupModel";
import { LocalGroupPanel, LocalOnboarding, type LocalGroupPanelProps, type PanelView } from "./LocalGroup";
import { restoreGlobal } from "../test/dom";

export const DEV_A = "a".repeat(64);
export const DEV_B = "b".repeat(64);
export const DEV_C = "c".repeat(64);
export const ANCHOR_PUB = "d".repeat(64);
export const GROUP_ID = "e".repeat(64);
export const FENCE_1 = "1".repeat(64);
export const FENCE_2 = "2".repeat(64);
export const ANCHOR_FP = "sha256:0123456789abcdef";
export const GROUP_MCP = { local: "http://127.0.0.1:7737/mcp", group: "http://127.0.0.1:7737/mcp/all" };
/** Fixture clocks are relative to the real clock so expiry notes read as "expires in about 10 minutes". */
export const NOW_MS = Date.now();
export const EXPIRES_MS = NOW_MS + 10 * 60_000;
export const INVITE_CODE = "c0de1234abcd5678ef90c0de1234abcd";
export const INVITE_ID = "inv-7";
export const INVITE_URI = `summrise://join?g=${GROUP_ID}&i=${INVITE_ID}&c=${INVITE_CODE}&h=e30`;

export const INVITE_HINTS = {
  peers: [
    { id: DEV_A, name: "workshop", addresses: ["100.112.30.125:7737"], broker: null },
    { id: DEV_B, name: "attic", addresses: ["100.112.30.126:7737"], broker: null }
  ],
  broker: null
};

export type MemberInput = { id: string; name: string; role: string; isSelf?: boolean };

export type StatusOptions = {
  joined?: boolean;
  removed?: boolean;
  left?: boolean;
  removedAtMs?: number | null;
  group?: { id: string; name: string } | null;
  role?: string;
  admins?: string[];
  members?: MemberInput[];
  deviceId?: string;
  sync?: {
    state?: string;
    lastMergedFence?: string | null;
    lastSyncedMs?: number | null;
    reachablePeers?: number | null;
    totalPeers?: number | null;
    pendingProposals?: number;
    pendingOps?: number;
    adminConflict?: unknown;
  };
  anchor?: { configured?: boolean; pubkey?: string | null; fingerprint?: string | null };
  recovery?: { needed?: boolean; reason?: string | null; pending?: unknown; lastRecovery?: unknown };
  invites?: { live?: number; cap?: number | null; clearedAtMs?: number | null; clearedByFenceId?: string | null; clearedReason?: string | null };
  inviteReissueRequired?: boolean;
  pendingAcceptance?: unknown[];
  migration?: unknown;
  legacy?: unknown;
  tokenEpoch?: number;
  fenceId?: string | null;
  generation?: number | null;
  policy?: Record<string, unknown> | null;
  sequence?: number;
};

const DEFAULT_POLICY = {
  member_page_destructive: true,
  invite_ttl_s: 600,
  page_grant_ttl_s: 300,
  max_members: 16,
  max_invites: 16,
  max_tokens: 64
};

/** Default members for a joined group: this machine "workshop", the member "attic" and "loft". */
export function membersFor(_role: string = "admin", admins?: string[]): MemberInput[] {
  const adminIds = admins ?? [DEV_A];
  return [
    { id: DEV_A, name: "workshop", role: adminIds.includes(DEV_A) ? "admin" : "member", isSelf: true },
    { id: DEV_B, name: "attic", role: adminIds.includes(DEV_B) ? "admin" : "member" },
    { id: DEV_C, name: "loft", role: adminIds.includes(DEV_C) ? "admin" : "member" }
  ];
}

/** Raw hostless `GET /api/group/status` JSON for a fixture. */
export function rawStatus(options: StatusOptions = {}): Record<string, unknown> {
  const joined = options.joined ?? true;
  const role = options.role ?? "admin";
  const admins = options.admins ?? (role === "admin" ? [DEV_A] : [DEV_B]);
  const members = options.members ?? membersFor(role, admins);
  const anchor = options.anchor;
  const anchorJson = {
    configured: anchor?.configured ?? joined,
    pubkey: anchor !== undefined ? (anchor.pubkey ?? null) : joined ? ANCHOR_PUB : null,
    fingerprint: anchor !== undefined ? (anchor.fingerprint ?? null) : joined ? ANCHOR_FP : null
  };
  const removed = options.removed ?? false;
  const left = options.left ?? false;
  const group =
    options.group !== undefined
      ? options.group
      : joined || removed || left
        ? { id: GROUP_ID, name: "Local" }
        : null;
  const syncInput = options.sync ?? {};
  const sync = {
    state: syncInput.state ?? "fresh",
    last_merged_fence: syncInput.lastMergedFence !== undefined ? syncInput.lastMergedFence : joined ? FENCE_1 : null,
    last_synced_ms: syncInput.lastSyncedMs !== undefined ? syncInput.lastSyncedMs : joined ? NOW_MS : null,
    reachable_peers: syncInput.reachablePeers !== undefined ? syncInput.reachablePeers : joined ? 1 : 0,
    total_peers: syncInput.totalPeers !== undefined ? syncInput.totalPeers : joined ? 1 : 0,
    pending_proposals: syncInput.pendingProposals ?? 0,
    pending_ops: syncInput.pendingOps ?? 0,
    admin_conflict: syncInput.adminConflict ?? null
  };
  const invitesInput = options.invites ?? {};
  const recoveryInput = options.recovery ?? {};
  const invitesJson = {
    live: invitesInput.live ?? 0,
    cap: invitesInput.cap !== undefined ? invitesInput.cap : 16,
    cleared_at_ms: invitesInput.clearedAtMs ?? null,
    cleared_by_fence_id: invitesInput.clearedByFenceId ?? null,
    cleared_reason: invitesInput.clearedReason ?? null
  };
  const recoveryJson = {
    needed: recoveryInput.needed ?? false,
    reason: recoveryInput.reason ?? null,
    pending: recoveryInput.pending ?? null,
    last_recovery: recoveryInput.lastRecovery ?? null
  };
  return {
    joined,
    removed,
    removed_at_ms: options.removedAtMs ?? null,
    left,
    group,
    role: joined ? role : "",
    this_device_id: options.deviceId ?? DEV_A,
    fence_id: options.fenceId ?? (joined ? FENCE_1 : removed || left ? FENCE_2 : null),
    generation: options.generation ?? (joined ? 4 : removed || left ? 5 : null),
    admins: joined ? admins : [],
    policy: options.policy === undefined ? DEFAULT_POLICY : options.policy,
    token_epoch: joined ? (options.tokenEpoch ?? 2) : null,
    members: joined ? members : [],
    sync,
    invite_reissue_required: options.inviteReissueRequired ?? false,
    invites: invitesJson,
    anchor: anchorJson,
    recovery: recoveryJson,
    pending_acceptance: options.pendingAcceptance ?? [],
    migration: options.migration ?? null,
    legacy: options.legacy ?? null,
    mcp: GROUP_MCP,
    version: "2.2.1",
    updated_at_ms: NOW_MS + (options.sequence ?? 0)
  };
}

/** The parsed `HostlessStatus` a component receives in tests. */
export function parsedStatus(options: StatusOptions = {}): HostlessStatus {
  const parsed = parseHostlessStatus(rawStatus(options));
  if (parsed === null) throw new Error("fixture is not a hostless status");
  return parsed;
}

export function localOnlyStatus(extra: StatusOptions = {}): HostlessStatus {
  return parsedStatus({
    joined: false,
    group: null,
    legacy: { host_config_present: false, host_authority: "retired" },
    ...extra
  });
}

export function removedStatus(extra: StatusOptions = {}): HostlessStatus {
  return parsedStatus({ joined: false, removed: true, removedAtMs: NOW_MS - 60_000, ...extra });
}

export function leftStatus(extra: StatusOptions = {}): HostlessStatus {
  return parsedStatus({ joined: false, left: true, ...extra });
}

export type RecordedCall = { method: string; url: string; body: unknown; headers: Record<string, string> };
export type Route = (call: RecordedCall) => Response | Promise<Response>;

/** A Response stand-in the localApi bounded fetch accepts (text/json/status/headers). */
export function reply(status: number, body: unknown, headers: Record<string, string> = {}): Response {
  return {
    ok: status >= 200 && status < 300,
    status,
    statusText: "",
    text: async () => (typeof body === "string" ? body : JSON.stringify(body)),
    json: async () => body,
    headers: {
      get: (name: string) => headers[name.toLowerCase()] ?? headers[name] ?? null
    }
  } as unknown as Response;
}

/** Failure JSON with a code, a sentence and an optional Retry-After. */
export function failReply(status: number, code: string, message = "refused", retryAfterMs?: number): Response {
  const body: Record<string, unknown> = { error: { code, message }, code, message };
  if (retryAfterMs !== undefined) body.retry_after_ms = retryAfterMs;
  return reply(status, body, retryAfterMs !== undefined ? { "retry-after": String(Math.ceil(retryAfterMs / 1000)) } : {});
}

export function makeFetch(routes: Record<string, Route>): { fetchFn: FetchLike; calls: RecordedCall[] } {
  const calls: RecordedCall[] = [];
  const fetchFn: FetchLike = async (input, init) => {
    const url = typeof input === "string" ? input : String(input);
    const method = (init?.method ?? "GET").toUpperCase();
    let body: unknown = null;
    if (typeof init?.body === "string" && init.body !== "") {
      try {
        body = JSON.parse(init.body) as unknown;
      } catch {
        body = init.body;
      }
    }
    const headers: Record<string, string> = {};
    const rawHeaders = init?.headers as Record<string, string> | undefined;
    if (rawHeaders !== undefined) {
      for (const [key, value] of Object.entries(rawHeaders)) headers[key.toLowerCase()] = String(value);
    }
    const call: RecordedCall = { method, url, body, headers };
    calls.push(call);
    const route = routes[`${method} ${url}`] ?? routes[url];
    if (route === undefined) return reply(404, { message: "no route for test", error: "no_route" });
    return route(call);
  };
  return { fetchFn, calls };
}

export type PanelRenderOptions = {
  view: PanelView;
  status: HostlessStatus | null;
  fetchFn: FetchLike;
  groupView?: GroupView | null;
  localEndpoint?: string | null;
  groupEndpoint?: string | null;
  readFailed?: boolean;
  readReason?: string | null;
  onChanged?: () => void | Promise<void>;
};

/** Render `LocalGroupPanel` with spies for every callback; returns the spies beside the queries. */
export function renderPanel(options: PanelRenderOptions) {
  const onClose = vi.fn();
  const onChanged = vi.fn(async () => {});
  const onJoined = vi.fn();
  const onLeft = vi.fn();
  const onRetryStatus = vi.fn();
  const props: LocalGroupPanelProps = {
    view: options.view,
    status: options.status,
    groupView: options.groupView,
    localEndpoint: options.localEndpoint,
    groupEndpoint: options.groupEndpoint,
    fetchFn: options.fetchFn,
    onClose,
    onRetryStatus,
    onChanged: options.onChanged ?? onChanged,
    onJoined,
    onLeft,
    readFailed: options.readFailed,
    readReason: options.readReason
  };
  // No JSX in the test kit: keeping this helper a .ts file means the design-ratchet tsx
  // inventory counts only shipping UI components, not test fixtures.
  const utils = render(createElement(LocalGroupPanel, props));
  return { ...utils, onClose, onChanged, onJoined, onLeft, onRetryStatus };
}

/** Render the onboarding card with spies for the three choices. */
export function renderOnboarding() {
  const onUseAlone = vi.fn();
  const onCreate = vi.fn();
  const onJoin = vi.fn();
  const utils = render(createElement(LocalOnboarding, { onUseAlone, onCreate, onJoin }));
  return { ...utils, onUseAlone, onCreate, onJoin };
}

/** Install a clipboard stub and return the texts written plus a restore function. */
export function stubClipboard(): { written: string[]; restore: () => void } {
  const written: string[] = [];
  const descriptor = Object.getOwnPropertyDescriptor(navigator, "clipboard");
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: {
      writeText: async (text: string) => {
        written.push(text);
      }
    }
  });
  return {
    written,
    restore: () => restoreGlobal(navigator, "clipboard", descriptor)
  };
}
