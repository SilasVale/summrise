/**
 * The hostless group read model (design 2026-12-18 §7; slice-4 contract §1–§2).
 *
 * Pure types, tolerant parsers and the state derivation the local page shell draws from. There is
 * no `fetch`, no React and no storage here: `localApi.ts` owns the I/O and the action endpoints,
 * `LocalApp.tsx`/group/Fleet components own the rendering.
 *
 * **HOSTLESS ONLY — NO RETIRED AUTHORITY FIELDS.** A hostless status never carries the old
 * authority fields (`host`, the 64-hex peer id, `reachable`); `joined` is local membership and
 * every other state (out-of-sync,
 * admin conflict, recovery needed, removed, migration) is derived from the fields parsed here.
 * Parsers stay tolerant (unknown fields ignored, alternate spellings accepted, missing fields
 * null), because the page must not turn a backend name change into a blank page. The host-shaped
 * legacy status (2.2.0 host group, old fixture) is detected by `parseHostlessStatus` returning
 * `null`; `localApi.ts` keeps its legacy parser alongside for the transition.
 */

function isObject(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function trimmed(value: unknown): string {
  return typeof value === "string" ? value.trim() : "";
}

function text(value: unknown): string | null {
  const value_ = trimmed(value);
  return value_ === "" ? null : value_;
}

function finite(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function bool(value: unknown): boolean | null {
  return typeof value === "boolean" ? value : null;
}

function strings(value: unknown): string[] {
  if (!Array.isArray(value)) return [];
  const out: string[] = [];
  for (const entry of value) {
    const item = trimmed(entry);
    if (item !== "") out.push(item);
  }
  return out;
}

/** One device id, from a row that may spell it `id`, `device_id` or `machine_id`. */
function deviceIdOf(value: Record<string, unknown>): string {
  return (
    trimmed(value.id) ||
    trimmed(value.device_id) ||
    trimmed(value.deviceId) ||
    trimmed(value.machine_id) ||
    trimmed(value.machineId)
  );
}

function deviceNameOf(value: Record<string, unknown>, id: string): string {
  return (
    trimmed(value.name) ||
    trimmed(value.hostname) ||
    trimmed(value.device_name) ||
    (id !== "" ? id.slice(0, 12) : "")
  );
}

// ── Status ─────────────────────────────────────────────────────────────────────────────────────

export type SyncState = "fresh" | "stale" | "syncing" | "waiting_for_peers";
export type Presence = "online" | "offline" | "unknown";
export type GroupRole = "admin" | "member";

export type HostlessMember = {
  id: string;
  name: string;
  role: string;
  isSelf: boolean;
  addedMs: number | null;
};

export type AdminConflictCandidate = {
  recordId: string;
  reason: string;
  targetDeviceId: string | null;
  eligibleSigners: string[];
  observedMs: number | null;
};

export type AdminConflict = {
  generation: number | null;
  baseFenceId: string | null;
  observedMs: number | null;
  resolution: string;
  candidates: AdminConflictCandidate[];
};

export type HostlessPolicy = {
  memberPageDestructive: boolean | null;
  inviteTtlS: number | null;
  pageGrantTtlS: number | null;
  maxMembers: number | null;
  maxInvites: number | null;
  maxTokens: number | null;
};

export type HostlessSync = {
  state: SyncState;
  lastMergedFence: string | null;
  lastSyncedMs: number | null;
  reachablePeers: number | null;
  totalPeers: number | null;
  pendingProposals: number;
  pendingOps: number;
  adminConflict: AdminConflict | null;
};

export type HostlessAnchor = {
  configured: boolean;
  pubkey: string | null;
  fingerprint: string | null;
};

export type MissingAcceptance = { id: string; name: string };

export type RecoveryPending = {
  fenceId: string;
  state: string;
  needsMyAcceptance: boolean;
  missingAcceptance: MissingAcceptance[];
  importedMs: number | null;
};

export type RecoveryLast = {
  fenceId: string;
  finalizedMs: number | null;
  epoch: number | null;
};

export type HostlessRecovery = {
  needed: boolean;
  reason: string | null;
  pending: RecoveryPending | null;
  lastRecovery: RecoveryLast | null;
};

export type PendingAcceptance = {
  kind: string;
  proposalId: string | null;
  fenceId: string | null;
  fromDeviceId: string | null;
  fromName: string | null;
  targetDeviceId: string | null;
  expiresAtMs: number | null;
  summary: string;
};

export type InvitesSummary = {
  live: number;
  cap: number | null;
  clearedAtMs: number | null;
  clearedByFenceId: string | null;
  clearedReason: string | null;
};

export type HostlessMigration = {
  migrated: boolean;
  from: string | null;
  epoch: number | null;
  bundleHash: string | null;
  migratedMs: number | null;
  pilot: boolean;
};

export type HostlessLegacy = {
  hostConfigPresent: boolean;
  hostAuthority: string | null;
};

export type McpEndpoints = { local: string | null; group: string | null };

export type HostlessGroup = {
  id: string;
  name: string;
  generation: number | null;
  fenceId: string | null;
  epoch: number | null;
};

export type HostlessStatus = {
  /** True only when the parsed answer is hostless-shaped (never for a 2.2.0 host status). */
  hostless: true;
  joined: boolean;
  removed: boolean;
  removedAtMs: number | null;
  left: boolean;
  group: HostlessGroup | null;
  role: string;
  thisDeviceId: string | null;
  fenceId: string | null;
  generation: number | null;
  admins: string[];
  policy: HostlessPolicy | null;
  tokenEpoch: number | null;
  members: HostlessMember[];
  sync: HostlessSync;
  inviteReissueRequired: boolean;
  invites: InvitesSummary;
  anchor: HostlessAnchor;
  recovery: HostlessRecovery;
  pendingAcceptance: PendingAcceptance[];
  migration: HostlessMigration | null;
  legacy: HostlessLegacy | null;
  mcp: McpEndpoints;
  version: string | null;
  updatedAtMs: number | null;
};

const HOSTLESS_MARKERS = [
  "sync",
  "admins",
  "anchor",
  "recovery",
  "invites",
  "pending_acceptance",
  "migration",
  "legacy",
  "token_epoch",
  "fence_id",
  "policy",
  "removed",
  "left"
] as const;

/**
 * Whether a status answer is the hostless contract at all.
 *
 * The transition tree still serves the 2.2.0 host-shaped status (with `reachable` and the old
 * authority fields) for machines without hostless state; that payload is left to the legacy
 * parser. A hostless payload carries at least one hostless marker, or is a `joined:false` answer
 * with none of the retired fields but with `this_device_id`/`mcp`/`removed`/`left`.
 */
export function isHostlessStatusPayload(value: unknown): boolean {
  if (!isObject(value)) return false;
  if (HOSTLESS_MARKERS.some((key) => key in value)) return true;
  const retiredPeerField = "host_" + "peer_id";
  if (
    bool(value.joined) === false &&
    !("host" in value) &&
    !(retiredPeerField in value) &&
    !("reachable" in value) &&
    ("this_device_id" in value || "mcp" in value || "policy" in value)
  ) {
    return true;
  }
  return false;
}

function parseSyncState(raw: unknown, fallback: SyncState): SyncState {
  switch (trimmed(raw)) {
    case "fresh":
      return "fresh";
    case "stale":
      return "stale";
    case "syncing":
      return "syncing";
    case "waiting_for_peers":
      return "waiting_for_peers";
    default:
      return fallback;
  }
}

function parseAdminConflict(raw: unknown): AdminConflict | null {
  if (!isObject(raw)) return null;
  const candidateRows = Array.isArray(raw.candidates)
    ? raw.candidates
    : Array.isArray(raw.fences)
      ? raw.fences
      : [];
  const candidates: AdminConflictCandidate[] = [];
  for (const row of candidateRows) {
    if (!isObject(row)) continue;
    const recordId = trimmed(row.record_id) || trimmed(row.recordId) || trimmed(row.fence_id);
    if (recordId === "") continue;
    candidates.push({
      recordId,
      reason: trimmed(row.reason) || "admin",
      targetDeviceId: text(row.target_device_id) ?? text(row.targetDeviceId),
      eligibleSigners: strings(row.eligible_signers ?? row.eligibleSigners),
      observedMs: finite(row.observed_ms) ?? finite(row.observedMs)
    });
  }
  const generation = finite(raw.generation);
  return {
    generation,
    baseFenceId: text(raw.base_fence_id) ?? text(raw.baseFenceId),
    observedMs: finite(raw.observed_ms) ?? finite(raw.observedMs),
    resolution: trimmed(raw.resolution) || "anchor_recovery",
    candidates
  };
}

function parseSync(raw: unknown, fallbackState: SyncState): HostlessSync {
  const sync = isObject(raw) ? raw : {};
  const state = parseSyncState(sync.state, fallbackState);
  return {
    state,
    lastMergedFence: text(sync.last_merged_fence) ?? text(sync.lastMergedFence),
    lastSyncedMs: finite(sync.last_synced_ms) ?? finite(sync.lastSyncedMs),
    reachablePeers: finite(sync.reachable_peers) ?? finite(sync.reachablePeers),
    totalPeers: finite(sync.total_peers) ?? finite(sync.totalPeers),
    pendingProposals: finite(sync.pending_proposals) ?? finite(sync.pendingProposals) ?? 0,
    pendingOps: finite(sync.pending_ops) ?? finite(sync.pendingOps) ?? 0,
    adminConflict: parseAdminConflict(sync.admin_conflict ?? sync.adminConflict)
  };
}

function parseAnchor(raw: unknown): HostlessAnchor {
  const anchor = isObject(raw) ? raw : {};
  const pubkey = text(anchor.pubkey) ?? text(anchor.public_key) ?? text(anchor.key);
  return {
    configured: bool(anchor.configured) ?? pubkey !== null,
    pubkey,
    fingerprint: text(anchor.fingerprint)
  };
}

function parseMissingAcceptance(raw: unknown): MissingAcceptance[] {
  if (!Array.isArray(raw)) return [];
  const out: MissingAcceptance[] = [];
  for (const row of raw) {
    if (isObject(row)) {
      const id = deviceIdOf(row);
      if (id !== "") out.push({ id, name: deviceNameOf(row, id) });
    } else if (typeof row === "string" && row.trim() !== "") {
      out.push({ id: row.trim(), name: row.trim().slice(0, 12) });
    }
  }
  return out;
}

function parseRecoveryPending(raw: unknown): RecoveryPending | null {
  if (!isObject(raw)) return null;
  const fenceId = text(raw.fence_id) ?? text(raw.fenceId) ?? text(raw.id);
  if (fenceId === null) return null;
  return {
    fenceId,
    state: trimmed(raw.state) || "awaiting_acceptance",
    needsMyAcceptance: bool(raw.needs_my_acceptance) ?? bool(raw.needsMyAcceptance) ?? false,
    missingAcceptance: parseMissingAcceptance(raw.missing_acceptance ?? raw.missingAcceptance),
    importedMs: finite(raw.imported_ms) ?? finite(raw.importedMs)
  };
}

function parseRecoveryLast(raw: unknown): RecoveryLast | null {
  if (!isObject(raw)) return null;
  const fenceId = text(raw.fence_id) ?? text(raw.fenceId);
  if (fenceId === null) return null;
  return {
    fenceId,
    finalizedMs: finite(raw.finalized_ms) ?? finite(raw.finalizedMs),
    epoch: finite(raw.epoch)
  };
}

function parseRecovery(raw: unknown): HostlessRecovery {
  const recovery = isObject(raw) ? raw : {};
  return {
    needed: bool(recovery.needed) ?? false,
    reason: text(recovery.reason),
    pending: parseRecoveryPending(recovery.pending),
    lastRecovery: parseRecoveryLast(recovery.last_recovery ?? recovery.lastRecovery)
  };
}

function parsePendingAcceptance(raw: unknown): PendingAcceptance[] {
  if (!Array.isArray(raw)) return [];
  const out: PendingAcceptance[] = [];
  for (const row of raw) {
    if (!isObject(row)) continue;
    const kind = trimmed(row.kind) || "admin_add";
    const proposalId = text(row.proposal_id) ?? text(row.proposalId);
    const fenceId = text(row.fence_id) ?? text(row.fenceId);
    if (proposalId === null && fenceId === null) continue;
    const kindLabel = kind === "recovery" ? "recovery" : "admin_add";
    out.push({
      kind: kindLabel,
      proposalId,
      fenceId,
      fromDeviceId: text(row.from_device_id) ?? text(row.fromDeviceId),
      fromName: text(row.from_name) ?? text(row.fromName),
      targetDeviceId: text(row.target_device_id) ?? text(row.targetDeviceId),
      expiresAtMs: finite(row.expires_at_ms) ?? finite(row.expiresAtMs),
      summary:
        text(row.summary) ??
        (kindLabel === "recovery"
          ? "An anchor recovery change includes this machine"
          : `${text(row.from_name) ?? text(row.fromName) ?? "An admin"} asked to make this machine an admin`)
    });
  }
  return out;
}

function parseInvitesSummary(raw: unknown): InvitesSummary {
  const invites = isObject(raw) ? raw : {};
  const cleared = isObject(invites.cleared) ? invites.cleared : {};
  return {
    live: finite(invites.live) ?? 0,
    cap: finite(invites.cap),
    clearedAtMs: finite(invites.cleared_at_ms) ?? finite(invites.clearedAtMs) ?? finite(cleared.at_ms),
    clearedByFenceId:
      text(invites.cleared_by_fence_id) ?? text(invites.clearedByFenceId) ?? text(cleared.at_fence_id),
    clearedReason: text(invites.cleared_reason) ?? text(invites.clearedReason) ?? text(cleared.reason)
  };
}

function parseMigration(raw: unknown): HostlessMigration | null {
  if (!isObject(raw)) return null;
  const migrated = bool(raw.migrated) ?? true;
  return {
    migrated,
    from: text(raw.from),
    epoch: finite(raw.epoch),
    bundleHash: text(raw.bundle_hash) ?? text(raw.bundleHash),
    migratedMs: finite(raw.migrated_ms) ?? finite(raw.migratedMs),
    pilot: bool(raw.pilot) ?? false
  };
}

function parseLegacy(raw: unknown): HostlessLegacy | null {
  if (!isObject(raw)) return null;
  return {
    hostConfigPresent: bool(raw.host_config_present) ?? bool(raw.hostConfigPresent) ?? false,
    hostAuthority: text(raw.host_authority) ?? text(raw.hostAuthority)
  };
}

function parsePolicy(raw: unknown): HostlessPolicy | null {
  if (!isObject(raw)) return null;
  return {
    memberPageDestructive: bool(raw.member_page_destructive) ?? bool(raw.memberPageDestructive),
    inviteTtlS: finite(raw.invite_ttl_s) ?? finite(raw.inviteTtlS),
    pageGrantTtlS: finite(raw.page_grant_ttl_s) ?? finite(raw.pageGrantTtlS),
    maxMembers: finite(raw.max_members) ?? finite(raw.maxMembers),
    maxInvites: finite(raw.max_invites) ?? finite(raw.maxInvites),
    maxTokens: finite(raw.max_tokens) ?? finite(raw.maxTokens)
  };
}

function parseMcp(raw: unknown): McpEndpoints {
  const mcp = isObject(raw) ? raw : {};
  return {
    local: text(mcp.local) ?? text(mcp.mcp_local),
    group: text(mcp.group) ?? text(mcp.mcp_group)
  };
}

function parseMembers(raw: unknown, thisDeviceId: string | null): HostlessMember[] {
  if (!Array.isArray(raw)) return [];
  const out: HostlessMember[] = [];
  for (const row of raw) {
    if (!isObject(row)) continue;
    const id = deviceIdOf(row);
    if (id === "") continue;
    out.push({
      id,
      name: deviceNameOf(row, id),
      role: trimmed(row.role) || "member",
      isSelf: bool(row.is_self) ?? bool(row.isSelf) ?? (thisDeviceId !== null && id === thisDeviceId),
      addedMs: finite(row.added_ms) ?? finite(row.addedMs)
    });
  }
  return out;
}

/**
 * Parse one hostless `GET /api/group/status` answer.
 *
 * Returns `null` for a legacy host-shaped answer (or a non-object); the caller keeps the legacy
 * parser for that. `hostless: true` marks the parsed model.
 */
export function parseHostlessStatus(value: unknown): HostlessStatus | null {
  if (!isObject(value) || !isHostlessStatusPayload(value)) return null;
  const joined = bool(value.joined) === true;
  const removed = bool(value.removed) === true;
  const left = bool(value.left) === true && !removed;
  const rawGroup = isObject(value.group) ? value.group : isObject(value.group_info) ? value.group_info : {};
  const thisDeviceId = text(value.this_device_id) ?? text(value.thisDeviceId);
  const groupId = trimmed(rawGroup.id) || trimmed(rawGroup.group_id) || trimmed(value.group_id);
  const groupName = trimmed(rawGroup.name) || trimmed(rawGroup.group_name) || trimmed(value.group_name);
  const membersRaw = Array.isArray(value.members)
    ? value.members
    : Array.isArray(rawGroup.members)
      ? rawGroup.members
      : [];
  const members = parseMembers(membersRaw, thisDeviceId);
  const adminsRaw = strings(value.admins);
  const admins = adminsRaw.length > 0 ? adminsRaw : members.filter((m) => m.role === "admin").map((m) => m.id);
  const group: HostlessGroup | null =
    groupId !== "" || groupName !== ""
      ? {
          id: groupId,
          name: groupName || (groupId !== "" ? groupId.slice(0, 12) : ""),
          generation: finite(rawGroup.generation),
          fenceId: text(rawGroup.fence_id) ?? text(rawGroup.fenceId),
          epoch: finite(rawGroup.epoch)
        }
      : null;
  const syncRaw = value.sync;
  const totalPeersFallback =
    members.length > 0 ? Math.max(0, members.length - 1) : null;
  const syncFallback: SyncState = joined ? "fresh" : "fresh";
  const sync = parseSync(syncRaw, syncFallback);
  if (sync.totalPeers === null) sync.totalPeers = totalPeersFallback;
  const roleRaw = trimmed(value.role) || (thisDeviceId !== null && admins.includes(thisDeviceId) ? "admin" : "member");
  const tokenEpoch = finite(value.token_epoch) ?? finite(value.tokenEpoch) ?? group?.epoch ?? null;
  const migration = parseMigration(value.migration);
  const legacy = parseLegacy(value.legacy);
  const anchor = parseAnchor(value.anchor);
  const recovery = parseRecovery(value.recovery);
  const pendingAcceptance = parsePendingAcceptance(
    Array.isArray(value.pending_acceptance) && value.pending_acceptance.length > 0
      ? value.pending_acceptance
      : value.pendingAcceptance ?? value.pending_acceptance
  );
  const syncConflict = sync.adminConflict;
  if (syncConflict !== null && !recovery.needed) {
    recovery.needed = true;
    recovery.reason = recovery.reason ?? "admin_conflict";
  }
  return {
    hostless: true,
    joined,
    removed,
    removedAtMs: finite(value.removed_at_ms) ?? finite(value.removedAtMs),
    left,
    group,
    role: roleRaw,
    thisDeviceId,
    fenceId: text(value.fence_id) ?? text(value.fenceId) ?? group?.fenceId ?? null,
    generation: finite(value.generation) ?? group?.generation ?? null,
    admins,
    policy: parsePolicy(value.policy),
    tokenEpoch,
    members,
    sync,
    inviteReissueRequired:
      bool(value.invite_reissue_required) ?? bool(value.inviteReissueRequired) ?? false,
    invites: parseInvitesSummary(value.invites),
    anchor,
    recovery,
    pendingAcceptance,
    migration,
    legacy,
    mcp: parseMcp(value.mcp),
    version: text(value.version),
    updatedAtMs: finite(value.updated_at_ms) ?? finite(value.updatedAtMs)
  };
}

/** A local-only status for tests and for a shell that has not read yet. */
export function emptyHostlessStatus(overrides: Partial<HostlessStatus> = {}): HostlessStatus {
  return {
    hostless: true,
    joined: false,
    removed: false,
    removedAtMs: null,
    left: false,
    group: null,
    role: "member",
    thisDeviceId: null,
    fenceId: null,
    generation: null,
    admins: [],
    policy: null,
    tokenEpoch: null,
    members: [],
    sync: {
      state: "fresh",
      lastMergedFence: null,
      lastSyncedMs: null,
      reachablePeers: 0,
      totalPeers: 0,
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
    mcp: { local: null, group: null },
    version: null,
    updatedAtMs: null,
    ...overrides
  };
}

// ── Fleet ──────────────────────────────────────────────────────────────────────────────────────

export type HostlessFleetMachine = {
  id: string;
  name: string;
  role: string;
  isSelf: boolean;
  presence: Presence;
  lastSeenMs: number | null;
  observedMs: number | null;
  version: string | null;
  error: string | null;
};

export type HostlessUnreachable = {
  id: string;
  name: string;
  error: string | null;
  observedMs: number | null;
};

export type HostlessFleet = {
  machines: HostlessFleetMachine[];
  online: number;
  peerOnline: number;
  total: number;
  thisDeviceId: string | null;
  observedMs: number | null;
  partial: boolean;
  unreachable: HostlessUnreachable[];
};

export function emptyHostlessFleet(): HostlessFleet {
  return {
    machines: [],
    online: 0,
    peerOnline: 0,
    total: 0,
    thisDeviceId: null,
    observedMs: null,
    partial: false,
    unreachable: []
  };
}

function parsePresence(row: Record<string, unknown>): Presence {
  const raw = trimmed(row.presence) || trimmed(row.state) || trimmed(row.reachability);
  if (raw === "online" || raw === "connected" || raw === "reachable") return "online";
  if (raw === "offline" || raw === "unreachable" || raw === "disconnected") return "offline";
  if (raw === "unknown" || raw === "not_observed" || raw === "unobserved") return "unknown";
  const online = bool(row.online);
  if (online === true) return "online";
  if (online === false) return "offline";
  return "unknown";
}

/** Parse `GET /api/group/fleet` (local membership + this machine's observations). */
export function parseHostlessFleet(value: unknown): HostlessFleet {
  if (!isObject(value)) return emptyHostlessFleet();
  const rawRows = Array.isArray(value.machines)
    ? value.machines
    : Array.isArray(value.devices)
      ? value.devices
      : Array.isArray(value.members)
        ? value.members
        : [];
  const machines: HostlessFleetMachine[] = [];
  for (const row of rawRows) {
    if (!isObject(row)) continue;
    const id = deviceIdOf(row);
    if (id === "") continue;
    machines.push({
      id,
      name: deviceNameOf(row, id),
      role: trimmed(row.role) || "member",
      isSelf: bool(row.is_self) ?? bool(row.isSelf) ?? false,
      presence: parsePresence(row),
      lastSeenMs: finite(row.last_seen_ms) ?? finite(row.lastSeenMs),
      observedMs: finite(row.observed_ms) ?? finite(row.observedMs),
      version: text(row.version),
      error: text(row.error)
    });
  }
  const unreachableRaw = Array.isArray(value.unreachable) ? value.unreachable : [];
  const unreachable: HostlessUnreachable[] = [];
  for (const row of unreachableRaw) {
    if (!isObject(row)) continue;
    const id = deviceIdOf(row);
    if (id === "") continue;
    unreachable.push({
      id,
      name: deviceNameOf(row, id),
      error: text(row.error),
      observedMs: finite(row.observed_ms) ?? finite(row.observedMs)
    });
  }
  if (unreachable.length === 0) {
    for (const machine of machines) {
      if (machine.presence !== "online" && machine.error !== null) {
        unreachable.push({
          id: machine.id,
          name: machine.name,
          error: machine.error,
          observedMs: machine.observedMs
        });
      }
    }
  }
  const online = finite(value.online) ?? machines.filter((m) => m.presence === "online").length;
  const peerOnline =
    finite(value.peer_online) ??
    finite(value.peerOnline) ??
    machines.filter((m) => !m.isSelf && m.presence === "online").length;
  return {
    machines,
    online,
    peerOnline,
    total: finite(value.total) ?? machines.length,
    thisDeviceId: text(value.this_device_id) ?? text(value.thisDeviceId),
    observedMs: finite(value.observed_ms) ?? finite(value.observedMs),
    partial: bool(value.partial) ?? unreachable.length > 0,
    unreachable
  };
}

// ── Audit ──────────────────────────────────────────────────────────────────────────────────────

export type HostlessAuditRow = {
  tsMs: number | null;
  kind: string;
  outcome: string;
  status: number | null;
  tool: string;
  deviceId: string;
  caller: string;
  callerDeviceId: string | null;
  targetDeviceId: string | null;
  credentialKind: string | null;
  credentialId: string;
  credentialName: string | null;
  tokenId: string;
  sessionId: string | null;
  txnId: string | null;
  trace: string | null;
  durationMs: number | null;
  /** Slice-3 optional row extras: the fence epoch and a refusal's kind word, when emitted. */
  epoch?: number | null;
  refusalKind?: string | null;
  errorKind: string | null;
  runId: string | null;
  exitCode: number | null;
  sentence: string;
  scope: string;
};

export type HostlessAuditMember = {
  id: string;
  name: string;
  reachable: boolean;
  rows: number | null;
  observedMs: number | null;
  error: string | null;
};

export type HostlessAudit = {
  lines: HostlessAuditRow[];
  window: { limit: number | null; returned: number; beforeMs: number | null; oldestMs: number | null; hasMore: boolean };
  partial: boolean;
  observedMs: number | null;
  members: HostlessAuditMember[];
  unreachable: HostlessUnreachable[];
  note: string | null;
};

export function emptyHostlessAudit(): HostlessAudit {
  return {
    lines: [],
    window: { limit: null, returned: 0, beforeMs: null, oldestMs: null, hasMore: false },
    partial: false,
    observedMs: null,
    members: [],
    unreachable: [],
    note: null
  };
}

/** Parse `GET /api/group/audit` (group-scope fanout result; partial aware). */
export function parseHostlessAudit(value: unknown): HostlessAudit {
  if (!isObject(value)) return emptyHostlessAudit();
  const rawRows = Array.isArray(value.lines)
    ? value.lines
    : Array.isArray(value.rows)
      ? value.rows
      : [];
  const lines: HostlessAuditRow[] = [];
  for (const row of rawRows) {
    if (!isObject(row)) continue;
    const tokenId = trimmed(row.token_id) || trimmed(row.tokenId);
    const credentialId = trimmed(row.credential_id) || trimmed(row.credentialId) || tokenId;
    lines.push({
      tsMs: finite(row.ts_ms) ?? finite(row.tsMs),
      kind: trimmed(row.kind) || "call",
      outcome: trimmed(row.outcome) || "ok",
      status: finite(row.status),
      tool: trimmed(row.tool),
      deviceId: trimmed(row.device_id) || trimmed(row.target_device_id) || trimmed(row.targetDeviceId),
      caller: trimmed(row.caller) || trimmed(row.actor),
      callerDeviceId: text(row.caller_device_id) ?? text(row.callerDeviceId),
      targetDeviceId: text(row.target_device_id) ?? text(row.targetDeviceId),
      credentialKind: text(row.credential_kind) ?? text(row.credentialKind),
      credentialId,
      credentialName: text(row.credential_name) ?? text(row.credentialName),
      tokenId: tokenId || credentialId,
      sessionId: text(row.session_id) ?? text(row.sessionId),
      txnId: text(row.txn_id) ?? text(row.txnId),
      trace: text(row.trace),
      durationMs: finite(row.duration_ms) ?? finite(row.durationMs),
      epoch: finite(row.epoch),
      // The hostless row calls the field `refusal`; older/legacy reads used `refusal_kind`.
      // Parse both so a denied call keeps its reason instead of rendering a bare "Denied".
      refusalKind: text(row.refusal_kind) ?? text(row.refusalKind) ?? text(row.refusal),
      errorKind: text(row.error_kind) ?? text(row.errorKind),
      runId: text(row.run_id) ?? text(row.runId),
      exitCode: finite(row.exit_code) ?? finite(row.exitCode),
      sentence: trimmed(row.sentence),
      scope: trimmed(row.scope) || "group"
    });
  }
  const membersRaw = Array.isArray(value.members) ? value.members : [];
  const members: HostlessAuditMember[] = [];
  for (const row of membersRaw) {
    if (!isObject(row)) continue;
    const id = deviceIdOf(row);
    if (id === "") continue;
    members.push({
      id,
      name: deviceNameOf(row, id),
      reachable: bool(row.reachable) ?? bool(row.online) ?? false,
      rows: finite(row.rows),
      observedMs: finite(row.observed_ms) ?? finite(row.observedMs),
      error: text(row.error)
    });
  }
  const unreachableRaw = Array.isArray(value.unreachable) ? value.unreachable : [];
  const unreachable: HostlessUnreachable[] = [];
  for (const row of unreachableRaw) {
    if (!isObject(row)) continue;
    const id = deviceIdOf(row);
    if (id === "") continue;
    unreachable.push({
      id,
      name: deviceNameOf(row, id),
      error: text(row.error),
      observedMs: finite(row.observed_ms) ?? finite(row.observedMs)
    });
  }
  const windowRaw = isObject(value.window) ? value.window : {};
  const windowLimit = finite(windowRaw.limit);
  const windowReturned = finite(windowRaw.returned) ?? lines.length;
  const parsedHasMore = bool(windowRaw.has_more) ?? bool(windowRaw.hasMore);
  return {
    lines,
    window: {
      limit: windowLimit,
      returned: windowReturned,
      beforeMs: finite(windowRaw.before_ms) ?? finite(windowRaw.beforeMs),
      oldestMs: finite(windowRaw.oldest_ms) ?? finite(windowRaw.oldestMs),
      hasMore:
        parsedHasMore ??
        (windowLimit !== null && windowLimit > 0 && windowReturned >= windowLimit)
    },
    partial: bool(value.partial) ?? (members.some((m) => !m.reachable) || unreachable.length > 0),
    observedMs: finite(value.observed_ms) ?? finite(value.observedMs),
    members,
    unreachable,
    note: text(value.note)
  };
}

// ── Tokens ─────────────────────────────────────────────────────────────────────────────────────

export type HostlessToken = {
  id: string;
  name: string;
  kind: string;
  deviceIds: string[];
  tools: string[];
  toolCount: number;
  missingTools: string[];
  extraTools: string[];
  scopeStale: boolean;
  allowDestructive: boolean | null;
  createdMs: number | null;
  expiresMs: number | null;
  issuer: string | null;
  epoch: number | null;
  revoked: boolean;
  revokedMs: number | null;
  /** Hostless tokens do not replicate per-token last-used; the page says "not tracked". */
  lastUsedTracked: boolean;
};

export type HostlessTokens = {
  tokens: HostlessToken[];
  defaultToolCount: number | null;
  tokenEpoch: number | null;
  syncedMs: number | null;
  pendingOps: number;
};

export function emptyHostlessTokens(): HostlessTokens {
  return { tokens: [], defaultToolCount: null, tokenEpoch: null, syncedMs: null, pendingOps: 0 };
}

/** Parse `GET /api/group/tokens` (admin-only; explicit machine scopes; no all-machines). */
export function parseHostlessTokens(value: unknown): HostlessTokens {
  if (!isObject(value)) return emptyHostlessTokens();
  const rawRows = Array.isArray(value.tokens) ? value.tokens : [];
  const tokens: HostlessToken[] = [];
  for (const row of rawRows) {
    if (!isObject(row)) continue;
    const id = trimmed(row.id);
    if (id === "") continue;
    const deviceIds = strings(row.device_ids ?? row.deviceIds);
    const tools = strings(row.tools);
    const missingTools = strings(row.missing_tools ?? row.missingTools);
    const extraTools = strings(row.extra_tools ?? row.extraTools);
    const parsedStale = bool(row.scope_stale) ?? bool(row.scopeStale);
    tokens.push({
      id,
      name: trimmed(row.name) || id,
      kind: trimmed(row.kind) || "fleet",
      deviceIds,
      tools,
      toolCount: finite(row.tool_count) ?? finite(row.toolCount) ?? tools.length,
      missingTools,
      extraTools,
      scopeStale: parsedStale ?? (missingTools.length > 0 || extraTools.length > 0),
      allowDestructive: bool(row.allow_destructive) ?? bool(row.allowDestructive),
      createdMs: finite(row.created_ms) ?? finite(row.createdAtMs),
      expiresMs: finite(row.expires_ms) ?? finite(row.expiresMs),
      issuer: text(row.issuer),
      epoch: finite(row.epoch),
      revoked: bool(row.revoked) ?? false,
      revokedMs: finite(row.revoked_ms) ?? finite(row.revokedMs),
      lastUsedTracked:
        finite(row.last_used_ms) !== null || finite(row.lastUsedMs) !== null
    });
  }
  return {
    tokens,
    defaultToolCount: finite(value.default_tool_count) ?? finite(value.defaultToolCount),
    tokenEpoch: finite(value.token_epoch) ?? finite(value.tokenEpoch) ?? finite(value.epoch),
    syncedMs: finite(value.synced_ms) ?? finite(value.syncedMs),
    pendingOps: finite(value.pending_ops) ?? finite(value.pendingOps) ?? 0
  };
}

// ── Epoch (local compat alias) ────────────────────────────────────────────────────────────────

export type HostlessEpoch = {
  epoch: number | null;
  state: string;
  anchor: HostlessAnchor;
  fenceId: string | null;
  generation: number | null;
  updatedAtMs: number | null;
  custody: string | null;
  migration: HostlessMigration | null;
};

export function parseHostlessEpoch(value: unknown): HostlessEpoch {
  const body = isObject(value) ? value : {};
  return {
    epoch: finite(body.epoch) ?? finite(body.token_epoch),
    state: trimmed(body.state) || "fresh",
    anchor: parseAnchor(body.anchor ?? { configured: body.anchor_configured, pubkey: body.anchor_pubkey, fingerprint: body.anchor_fingerprint }),
    fenceId: text(body.fence_id) ?? text(body.fenceId),
    generation: finite(body.generation),
    updatedAtMs: finite(body.updated_at_ms) ?? finite(body.updatedAtMs),
    custody: text(body.custody),
    migration: parseMigration(body.migration)
  };
}

// ── Invites ───────────────────────────────────────────────────────────────────────────────────

export type HintPeer = {
  id: string;
  name: string;
  addresses: string[];
  broker: Record<string, unknown> | null;
};

export type InviteHints = {
  peers: HintPeer[];
  broker: { url: string; pin: string | null } | null;
};

export type HostlessInvite = {
  id: string;
  state: string;
  createdMs: number | null;
  expiresMs: number | null;
  createdBy: string | null;
  expectedDeviceId: string | null;
  bound: boolean;
  closedMs: number | null;
  closedByFenceId: string | null;
  reason: string | null;
};

export type HostlessInvites = {
  invites: HostlessInvite[];
  live: number;
  cap: number | null;
  cleared: { atMs: number | null; atFenceId: string | null; reason: string | null } | null;
  reissueRequired: boolean;
  epoch: number | null;
  hints: InviteHints | null;
};

export type HostlessInviteCreated = {
  inviteId: string;
  code: string;
  inviteUri: string;
  groupId: string;
  groupName: string;
  expectedDeviceId: string | null;
  createdMs: number | null;
  expiresAtMs: number | null;
  epoch: number | null;
  createdBy: string | null;
  hints: InviteHints | null;
};

export function parseInviteHints(value: unknown): InviteHints | null {
  if (!isObject(value)) return null;
  const peersRaw = Array.isArray(value.peers) ? value.peers : [];
  const peers: HintPeer[] = [];
  for (const row of peersRaw) {
    if (!isObject(row)) continue;
    const id = deviceIdOf(row);
    if (id === "") continue;
    peers.push({
      id,
      name: deviceNameOf(row, id),
      addresses: strings(row.addresses ?? row.addrs),
      broker: isObject(row.broker) ? row.broker : null
    });
  }
  const brokerRaw = isObject(value.broker) ? value.broker : null;
  const broker =
    brokerRaw !== null && (text(brokerRaw.url) !== null || text(brokerRaw.pin) !== null)
      ? { url: text(brokerRaw.url) ?? "", pin: text(brokerRaw.pin) }
      : null;
  if (peers.length === 0 && broker === null) return null;
  return { peers, broker };
}

export function parseHostlessInvites(value: unknown): HostlessInvites {
  const body = isObject(value) ? value : {};
  const rawRows = Array.isArray(body.invites) ? body.invites : [];
  const invites: HostlessInvite[] = [];
  for (const row of rawRows) {
    if (!isObject(row)) continue;
    const id = trimmed(row.id);
    if (id === "") continue;
    const expected = text(row.expected_device_id) ?? text(row.target_device_id);
    invites.push({
      id,
      state: trimmed(row.state) || "live",
      createdMs: finite(row.created_ms) ?? finite(row.createdMs),
      expiresMs: finite(row.expires_ms) ?? finite(row.expiresMs),
      createdBy: text(row.created_by) ?? text(row.createdBy),
      expectedDeviceId: expected,
      bound: bool(row.bound) ?? expected !== null,
      closedMs: finite(row.closed_ms) ?? finite(row.closedMs),
      closedByFenceId: text(row.closed_by_fence_id) ?? text(row.closedByFenceId),
      reason: text(row.reason)
    });
  }
  const clearedRaw = isObject(body.cleared) ? body.cleared : null;
  return {
    invites,
    live:
      finite(body.live) ?? invites.filter((invite) => invite.state === "live").length,
    cap: finite(body.cap),
    cleared:
      clearedRaw !== null
        ? {
            atMs: finite(clearedRaw.at_ms) ?? finite(clearedRaw.atMs),
            atFenceId: text(clearedRaw.at_fence_id) ?? text(clearedRaw.atFenceId),
            reason: text(clearedRaw.reason)
          }
        : null,
    reissueRequired: bool(body.reissue_required) ?? bool(body.reissueRequired) ?? false,
    epoch: finite(body.epoch),
    hints: parseInviteHints(body.hints)
  };
}

export function parseInviteCreated(value: unknown): HostlessInviteCreated | null {
  if (!isObject(value)) return null;
  const invite = isObject(value.invite) ? value.invite : value;
  const inviteId = trimmed(invite.invite_id) || trimmed(invite.inviteId) || trimmed(invite.id);
  const code = trimmed(invite.code) || trimmed(value.code);
  const inviteUri =
    trimmed(invite.invite_uri) ||
    trimmed(invite.inviteUri) ||
    trimmed(invite.uri) ||
    trimmed(value.invite_uri);
  if (inviteId === "" && code === "" && inviteUri === "") return null;
  const expectedDeviceId =
    text(invite.expected_device_id) ?? text(invite.target_device_id) ?? text(invite.expectedDeviceId);
  return {
    inviteId,
    code,
    inviteUri,
    groupId: trimmed(invite.group_id) || trimmed(value.group_id),
    groupName: trimmed(invite.group_name) || trimmed(value.group_name),
    expectedDeviceId,
    createdMs: finite(invite.created_ms) ?? finite(invite.createdMs),
    expiresAtMs: finite(invite.expires_at_ms) ?? finite(invite.expiresAtMs) ?? finite(invite.expires_ms),
    epoch: finite(invite.epoch),
    createdBy: text(invite.created_by) ?? text(invite.createdBy),
    hints: parseInviteHints(invite.hints ?? value.hints)
  };
}

// ── Proposals ─────────────────────────────────────────────────────────────────────────────────

export type HostlessProposal = {
  proposalId: string;
  kind: string;
  fenceId: string | null;
  generation: number | null;
  baseFenceId: string | null;
  summary: string;
  targetDeviceId: string | null;
  targetName: string | null;
  proposedBy: string | null;
  createdMs: number | null;
  expiresMs: number | null;
  state: string;
  requiredSigners: string[];
  collectedSigners: string[];
  missingSigners: string[];
  targetAccepted: boolean;
  needsMySignature: boolean;
  needsMyAcceptance: boolean;
  signable: boolean;
  blockedReason: string | null;
  pairingCode: string | null;
};

export type HostlessProposals = {
  proposals: HostlessProposal[];
  incoming: HostlessProposal[];
  pending: number;
  observedMs: number | null;
};

export function parseProposal(value: unknown): HostlessProposal | null {
  if (!isObject(value)) return null;
  const raw = isObject(value.proposal) ? value.proposal : value;
  const proposalId =
    trimmed(raw.proposal_id) ||
    trimmed(raw.proposalId) ||
    trimmed(raw.fence_id) ||
    trimmed(raw.id);
  if (proposalId === "") return null;
  const kind = trimmed(raw.kind) || "fence";
  const targetDeviceId = text(raw.target_device_id) ?? text(raw.targetDeviceId);
  const targetName = text(raw.target_name) ?? text(raw.targetName);
  const required = strings(raw.required_signers ?? raw.requiredSigners);
  const collected = strings(raw.collected_signers ?? raw.collectedSigners);
  const missingRaw = raw.missing_signers ?? raw.missingSigners;
  const missing = Array.isArray(missingRaw)
    ? strings(missingRaw)
    : required.filter((id) => !collected.includes(id));
  return {
    proposalId,
    kind,
    fenceId: text(raw.fence_id) ?? text(raw.fenceId),
    generation: finite(raw.generation),
    baseFenceId: text(raw.base_fence_id) ?? text(raw.baseFenceId),
    summary:
      text(raw.summary) ||
      (kind === "admin_add" && targetName !== null
        ? `Promote ${targetName} to admin`
        : kind === "admin_remove" && targetName !== null
          ? `Remove ${targetName} from admins`
          : kind === "admin_leave"
            ? "Leave admin role"
            : kind),
    targetDeviceId,
    targetName: targetName ?? (targetDeviceId !== null ? targetDeviceId.slice(0, 12) : null),
    proposedBy: text(raw.proposed_by) ?? text(raw.proposedBy),
    createdMs: finite(raw.created_ms) ?? finite(raw.createdMs),
    expiresMs: finite(raw.expires_ms) ?? finite(raw.expiresMs),
    state: trimmed(raw.state) || "pending_signatures",
    requiredSigners: required,
    collectedSigners: collected,
    missingSigners: missing,
    targetAccepted: bool(raw.target_accepted) ?? bool(raw.targetAccepted) ?? false,
    needsMySignature: bool(raw.needs_my_signature) ?? bool(raw.needsMySignature) ?? false,
    needsMyAcceptance: bool(raw.needs_my_acceptance) ?? bool(raw.needsMyAcceptance) ?? false,
    signable: bool(raw.signable) ?? false,
    blockedReason: text(raw.blocked_reason) ?? text(raw.blockedReason),
    pairingCode: text(raw.pairing_code) ?? text(raw.pairingCode)
  };
}

export function parseHostlessProposals(value: unknown): HostlessProposals {
  const body = isObject(value) ? value : {};
  const rawRows = Array.isArray(body.proposals) ? body.proposals : [];
  const proposals: HostlessProposal[] = [];
  for (const row of rawRows) {
    const parsed = parseProposal(row);
    if (parsed !== null) proposals.push(parsed);
  }
  const incomingRaw = Array.isArray(body.incoming) ? body.incoming : [];
  const incoming: HostlessProposal[] = [];
  for (const row of incomingRaw) {
    const parsed = parseProposal(row);
    if (parsed !== null) incoming.push(parsed);
  }
  if (incoming.length === 0) {
    for (const proposal of proposals) {
      if (proposal.needsMyAcceptance) incoming.push(proposal);
    }
  }
  return {
    proposals,
    incoming,
    pending: finite(body.pending_proposals) ?? finite(body.pendingProposals) ?? proposals.length,
    observedMs: finite(body.observed_ms) ?? finite(body.observedMs)
  };
}

// ── Recovery ──────────────────────────────────────────────────────────────────────────────────

export type RecoveryHead = {
  fenceId: string | null;
  generation: number | null;
  epoch: number | null;
  groupId: string | null;
  groupName: string | null;
  verified: boolean;
};

export type HostlessRecoveryView = {
  needed: boolean;
  reason: string | null;
  anchor: HostlessAnchor;
  head: RecoveryHead | null;
  conflict: AdminConflict | null;
  pending: RecoveryPending | null;
  lastRecovery: RecoveryLast | null;
};

export type RecoveryExport = {
  blob: string;
  kind: string;
  createdMs: number | null;
  head: RecoveryHead | null;
  anchorPubkey: string | null;
  groupId: string | null;
  groupName: string | null;
};

export type RecoveryImportResult = {
  applied: boolean;
  state: string;
  fenceId: string | null;
  generation: number | null;
  epoch: number | null;
  groupId: string | null;
  groupName: string | null;
  joined: boolean | null;
  removed: boolean | null;
  needsAcceptanceFrom: MissingAcceptance[];
  message: string | null;
};

export type RecoveryAcceptResult = {
  accepted: boolean;
  already: boolean;
  fenceId: string | null;
  state: string;
  applied: boolean;
  joined: boolean | null;
  missingAcceptance: MissingAcceptance[];
};

export function parseHostlessRecoveryView(value: unknown): HostlessRecoveryView {
  const body = isObject(value) ? value : {};
  const headRaw = isObject(body.head) ? body.head : null;
  const head: RecoveryHead | null =
    headRaw !== null
      ? {
          fenceId: text(headRaw.fence_id) ?? text(headRaw.fenceId),
          generation: finite(headRaw.generation),
          epoch: finite(headRaw.epoch),
          groupId: text(headRaw.group_id) ?? text(headRaw.groupId),
          groupName: text(headRaw.group_name) ?? text(headRaw.groupName),
          verified: bool(headRaw.verified) ?? true
        }
      : null;
  return {
    needed: bool(body.needed) ?? false,
    reason: text(body.reason),
    anchor: parseAnchor(body.anchor),
    head,
    conflict: parseAdminConflict(body.conflict),
    pending: parseRecoveryPending(body.pending),
    lastRecovery: parseRecoveryLast(body.last_recovery ?? body.lastRecovery)
  };
}

export function parseRecoveryExport(value: unknown): RecoveryExport | null {
  if (!isObject(value)) return null;
  const blob = trimmed(value.blob);
  if (blob === "") return null;
  const headRaw = isObject(value.head) ? value.head : null;
  return {
    blob,
    kind: trimmed(value.kind) || "recovery_head",
    createdMs: finite(value.created_ms) ?? finite(value.createdMs),
    head:
      headRaw !== null
        ? {
            fenceId: text(headRaw.fence_id) ?? text(headRaw.fenceId),
            generation: finite(headRaw.generation),
            epoch: finite(headRaw.epoch),
            groupId: text(headRaw.group_id) ?? text(headRaw.groupId),
            groupName: text(headRaw.group_name) ?? text(headRaw.groupName),
            verified: bool(headRaw.verified) ?? true
          }
        : null,
    anchorPubkey: text(value.anchor_pubkey) ?? text(value.anchorPubkey),
    groupId: text(value.group_id) ?? text(value.groupId),
    groupName: text(value.group_name) ?? text(value.groupName)
  };
}

export function parseRecoveryImport(value: unknown): RecoveryImportResult {
  const body = isObject(value) ? value : {};
  const group = isObject(body.group) ? body.group : {};
  return {
    applied: bool(body.applied) ?? false,
    state: trimmed(body.state) || (bool(body.applied) === true ? "applied" : "awaiting_acceptance"),
    fenceId: text(body.fence_id) ?? text(body.fenceId),
    generation: finite(body.generation),
    epoch: finite(body.epoch),
    groupId: text(group.id) ?? text(body.group_id),
    groupName: text(group.name) ?? text(body.group_name),
    joined: bool(body.joined),
    removed: bool(body.removed),
    needsAcceptanceFrom: parseMissingAcceptance(body.needs_acceptance_from ?? body.needsAcceptanceFrom),
    message: text(body.message)
  };
}

export function parseRecoveryAccept(value: unknown): RecoveryAcceptResult {
  const body = isObject(value) ? value : {};
  return {
    accepted: bool(body.accepted) ?? true,
    already: bool(body.already) ?? false,
    fenceId: text(body.fence_id) ?? text(body.fenceId),
    state: trimmed(body.state) || "applied",
    applied: bool(body.applied) ?? false,
    joined: bool(body.joined),
    missingAcceptance: parseMissingAcceptance(body.missing_acceptance ?? body.missingAcceptance)
  };
}

// ── Sync ──────────────────────────────────────────────────────────────────────────────────────

export type SyncPeer = {
  id: string;
  name: string;
  reachable: boolean;
  error: string | null;
  ms: number | null;
};

export type SyncResult = {
  ok: boolean;
  sync: HostlessSync;
  peers: SyncPeer[];
  observedMs: number | null;
};

export function parseSyncResult(value: unknown): SyncResult {
  const body = isObject(value) ? value : {};
  const peersRaw = Array.isArray(body.peers) ? body.peers : [];
  const peers: SyncPeer[] = [];
  for (const row of peersRaw) {
    if (!isObject(row)) continue;
    const id = deviceIdOf(row);
    if (id === "") continue;
    peers.push({
      id,
      name: deviceNameOf(row, id),
      reachable: bool(row.reachable) ?? false,
      error: text(row.error),
      ms: finite(row.ms)
    });
  }
  return {
    ok: bool(body.ok) ?? true,
    sync: parseSync(body.sync, "fresh"),
    peers,
    observedMs: finite(body.observed_ms) ?? finite(body.observedMs)
  };
}

// ── Invite input + local helpers ─────────────────────────────────────────────────────────────

export type InviteInput =
  | { kind: "uri"; inviteUri: string }
  | { kind: "code"; code: string }
  | { kind: "invalid"; reason: string };

const INVITE_URI_SCHEME = /^summrise:\/\/join\?/i;
const INVITE_COMPACT_SCHEME = /^summrise-invite:v1:/i;
const INVITE_CODE_PATTERN = /^[A-Za-z0-9][A-Za-z0-9._~-]{5,127}$/;

/**
 * What the operator pasted into the Join sheet: an invite link (preferred — it carries the group
 * id, invite id, code and unsigned bootstrap hints), a compact invite token, or a bare code.
 *
 * There is no dial target here: a 64-hex group id or an `IP:port` is refused locally with the
 * sentence that says to paste the invite link an admin sent. The server still validates
 * everything; this only keeps a clearly wrong paste from leaving the page.
 */
export function parseInviteInput(raw: string): InviteInput {
  const value = raw.trim();
  if (value === "") return { kind: "invalid", reason: "Paste the invite link or code an admin sent you." };
  if (INVITE_URI_SCHEME.test(value) || INVITE_COMPACT_SCHEME.test(value)) {
    return { kind: "uri", inviteUri: value };
  }
  if (/^[0-9a-f]{64}$/i.test(value)) {
    return {
      kind: "invalid",
      reason:
        "That is a 64-hex id from an older group setup, not an invite. Paste the invite link or code an admin sent you."
    };
  }
  if (/^[^\s:]+:\d+$/.test(value)) {
    return {
      kind: "invalid",
      reason:
        "That looks like a dial address, not an invite. Paste the invite link or code an admin sent you; joining uses the invite's bootstrap hints."
    };
  }
  if (INVITE_CODE_PATTERN.test(value)) return { kind: "code", code: value };
  return {
    kind: "invalid",
    reason: "That does not look like an invite link or code. Paste the link an admin sent you."
  };
}

/** A 64-hex recovery-anchor public key (create requires one; the page only ever sees the public key). */
export function isAnchorPubkey(value: string): boolean {
  return /^[0-9a-f]{64}$/i.test(value.trim());
}

export function syncStateLabel(state: SyncState): string {
  switch (state) {
    case "fresh":
      return "Fresh";
    case "stale":
      return "Out of sync";
    case "syncing":
      return "Syncing…";
    case "waiting_for_peers":
      return "Waiting for peers";
  }
}

export function roleWord(role: string): string {
  return role === "admin" ? "Admin" : "Member";
}

export function adminWord(count: number): string {
  return `${count} admin${count === 1 ? "" : "s"}`;
}

export function memberWord(count: number): string {
  return `${count} machine${count === 1 ? "" : "s"}`;
}

export function shortDeviceName(id: string): string {
  return id.length > 12 ? id.slice(0, 12) : id;
}

// ── Group view: the state derivation LocalApp/group/tray draw from ──────────────────────────

export type GroupPhase = "checking" | "local-only" | "joined" | "removed" | "left" | "legacy-pending" | "failed";
export type GroupTone = "ok" | "warn" | "neutral";
export type BannerAction = "retry" | "sync" | "recovery" | "accept" | "join" | "create" | null;

export type HostlessBanner = {
  id:
    | "read-failed"
    | "out-of-sync"
    | "admin-conflict"
    | "recovery-needed"
    | "pending-acceptance"
    | "invite-reissue"
    | "removed"
    | "left"
    | "legacy-pending"
    | "migration";
  tone: "warn" | "info" | "error";
  title: string;
  body: string;
  action: BannerAction;
};

export type GroupView = {
  phase: GroupPhase;
  joined: boolean;
  removed: boolean;
  left: boolean;
  legacyPending: boolean;
  localOnly: boolean;
  groupId: string | null;
  groupName: string | null;
  role: string;
  isAdmin: boolean;
  admins: string[];
  memberCount: number;
  sync: HostlessSync;
  lastSyncedMs: number | null;
  lastMergedFence: string | null;
  outOfSync: boolean;
  syncing: boolean;
  waitingForPeers: boolean;
  adminConflict: AdminConflict | null;
  recoveryNeeded: boolean;
  recoveryReason: string | null;
  recoveryPendingAcceptance: boolean;
  pendingAcceptance: PendingAcceptance[];
  inviteReissueRequired: boolean;
  migration: HostlessMigration | null;
  migrationNote: string | null;
  anchorLabel: string;
  chipLabel: string;
  chipTone: GroupTone;
  chipKind: "local" | "checking" | "group" | "warn";
  footerTitle: string;
  footerSub: string;
  syncLine: string;
  trayGroup: string;
  banners: HostlessBanner[];
  canReadFleet: boolean;
  routeJoined: boolean;
  /** True when this view is the cached fallback after a failed status read. */
  readFailed: boolean;
};

export type DeriveGroupViewOptions = {
  readFailed?: boolean;
  readReason?: string | null;
};

function describeRecoveryReason(reason: string | null): string {
  switch (reason) {
    case "admin_conflict":
      return "Two valid admin changes at the same generation conflict, so admin changes are paused at the previous group state. Only an anchor-signed recovery change resolves it.";
    case "anchor_required":
      return "This admin change needs the offline recovery anchor. Export the chain-proof recovery head under Recovery (or run anchor-head --proof-out), prepare and sign a recovery proposal offline with the anchor tools, and import the signed change.";
    case "lost_admin":
      return "The admins needed for this change are lost or offline. Export the chain-proof recovery head under Recovery (or run anchor-head --proof-out), prepare and sign a recovery proposal offline with the anchor tools, and import the signed change.";
    default:
      return "The group needs an anchor-signed recovery change before admin changes can continue.";
  }
}

/**
 * Derive every shell fact from one hostless status. Pure: no clock, no storage, no fetch. The page
 * renders `chipLabel`/`footerTitle`/`footerSub`/`banners` and gates Fleet on `joined`/`canReadFleet`.
 */
export function deriveGroupView(
  status: HostlessStatus,
  options: DeriveGroupViewOptions = {}
): GroupView {
  const joined = status.joined && !status.removed && !status.left;
  const conflict = status.sync.adminConflict;
  const recoveryNeeded = status.recovery.needed || conflict !== null;
  const outOfSync =
    joined &&
    !options.readFailed &&
    (status.sync.state !== "fresh" ||
      status.sync.pendingOps > 0 ||
      conflict !== null ||
      status.recovery.needed);
  const syncing = joined && !options.readFailed && status.sync.state === "syncing";
  const waitingForPeers =
    joined &&
    !options.readFailed &&
    (status.sync.state === "waiting_for_peers" ||
      (status.sync.totalPeers !== null &&
        status.sync.totalPeers > 0 &&
        status.sync.reachablePeers === 0));
  const pendingProposals = status.sync.pendingProposals;
  const pendingAcceptance = status.pendingAcceptance;
  const recoveryPendingAcceptance =
    status.recovery.pending?.needsMyAcceptance === true ||
    pendingAcceptance.some((entry) => entry.kind === "recovery");
  const hasPending = pendingProposals > 0 || pendingAcceptance.length > 0 || recoveryPendingAcceptance;
  const groupName = status.group?.name ?? null;
  const phase: GroupPhase = options.readFailed
    ? "failed"
    : status.removed
      ? "removed"
      : status.left
        ? "left"
        : !joined
          ? status.legacy?.hostConfigPresent === true
            ? "legacy-pending"
            : "local-only"
          : "joined";
  const legacyPending = phase === "legacy-pending" && status.legacy?.hostConfigPresent === true;
  const memberCount = status.members.length;
  const syncedMs = status.sync.lastSyncedMs;
  const syncLine = joined
    ? `${syncStateLabel(status.sync.state)}${
        syncedMs !== null ? ` · last merged ${new Date(syncedMs).toISOString().replace("T", " ").slice(0, 16)} UTC` : ""
      }`
    : "";
  const anchorLabel = status.anchor.configured
    ? `Configured${status.anchor.fingerprint !== null ? ` · ${status.anchor.fingerprint}` : ""}`
    : "Not configured";
  const migrationNote =
    status.migration !== null
      ? `Migrated from ${status.migration.from ?? "a 2.2.0 host group"}${
          status.migration.epoch !== null ? ` · epoch ${status.migration.epoch}` : ""
        }${status.migration.pilot ? " · pilot group" : ""}`
      : null;

  const chipFor = (): { label: string; tone: GroupTone; kind: GroupView["chipKind"] } => {
    if (options.readFailed) return { label: "Group unavailable", tone: "warn", kind: "warn" };
    if (!joined) {
      if (status.removed) return { label: "Local only", tone: "neutral", kind: "local" };
      if (status.left) return { label: "Local only", tone: "neutral", kind: "local" };
      return { label: "Local only", tone: "neutral", kind: "local" };
    }
    const name = groupName ?? "group";
    if (conflict !== null || recoveryNeeded) {
      return { label: `Group: ${name} · Recovery needed`, tone: "warn", kind: "warn" };
    }
    if (outOfSync) return { label: `Group: ${name} · Out of sync`, tone: "warn", kind: "warn" };
    if (hasPending) return { label: `Group: ${name} · Pending`, tone: "ok", kind: "group" };
    return { label: `Group: ${name}`, tone: "ok", kind: "group" };
  };
  const chip = chipFor();

  const footerTitle =
    options.readFailed
      ? groupName !== null
        ? `Group: ${groupName}`
        : "Not in a group"
      : phase === "removed"
      ? groupName !== null
        ? `Removed from group ${groupName}`
        : "Removed from group"
      : phase === "left"
        ? groupName !== null
          ? `Left group ${groupName}`
          : "Left group"
        : joined
          ? `Group: ${groupName ?? "group"}`
          : "Not in a group";
  const footerSub =
    options.readFailed
      ? "Could not read group state · Local only"
      : phase === "removed" || phase === "left"
      ? "Local data is kept · Local only"
      : joined
        ? `${roleWord(status.role)} · ${adminWord(status.admins.length)} · ${memberWord(memberCount)} · ${syncStateLabel(status.sync.state)}`
        : "Local only — Create or join";

  const trayGroup =
    options.readFailed || phase === "removed" || phase === "left" || !joined
      ? "Local"
      : conflict !== null || recoveryNeeded
        ? `Group: ${groupName ?? "group"} (recovery needed)`
        : outOfSync
          ? `Group: ${groupName ?? "group"} (out of sync)`
          : `Group: ${groupName ?? "group"}`;

  const banners: HostlessBanner[] = [];
  if (options.readFailed) {
    banners.push({
      id: "read-failed",
      tone: "error",
      title: "Could not read this machine's group state",
      body: `The group read failed: ${options.readReason ?? "no answer"}. Local machine tabs still work.`,
      action: "retry"
    });
  }
  if (!options.readFailed && phase === "removed") {
    banners.push({
      id: "removed",
      tone: "warn",
      title: "Removed from the group",
      body: `This machine was removed from group ${groupName ?? ""}. Local data is kept. Re-joining needs a fresh invite from an admin.`,
      action: "join"
    });
  } else if (!options.readFailed && phase === "left") {
    banners.push({
      id: "left",
      tone: "info",
      title: "Left the group",
      body: `This machine left group ${groupName ?? ""}. Local data is kept.`,
      action: "join"
    });
  } else if (!options.readFailed && phase === "legacy-pending") {
    banners.push({
      id: "legacy-pending",
      tone: "warn",
      title: "Old host group on this machine",
      body: "This machine was in a 2.2.0 host group. The old host authority is retired or being migrated; join the hostless group with a fresh invite once migration completes.",
      action: null
    });
  }
  if (joined && !options.readFailed) {
    if (conflict !== null) {
      const candidates = conflict.candidates
        .map((candidate) => `${candidate.recordId.slice(0, 12)} (${candidate.reason})`)
        .join(", ");
      banners.push({
        id: "admin-conflict",
        tone: "warn",
        title: "Admin changes are paused: two valid admin changes conflict",
        body: `Two valid admin changes at the same generation conflict${
          candidates !== "" ? `: ${candidates}` : ""
        }. The group stays at the previous state; only an anchor-signed recovery change resolves it. Changes and invites from the retracted change were dropped and must be reissued.`,
        action: "recovery"
      });
    } else if (recoveryNeeded) {
      banners.push({
        id: "recovery-needed",
        tone: "warn",
        title: "Recovery needed",
        body: describeRecoveryReason(status.recovery.reason),
        action: "recovery"
      });
    }
    if (outOfSync && conflict === null && !recoveryNeeded) {
      banners.push({
        id: "out-of-sync",
        tone: "warn",
        title: "Group state is out of sync",
        body: `Showing the last state this machine merged${
          syncedMs !== null ? ` (${new Date(syncedMs).toISOString().replace("T", " ").slice(0, 16)} UTC)` : ""
        }. ${status.sync.pendingOps > 0 ? `${status.sync.pendingOps} pending change${status.sync.pendingOps === 1 ? "" : "s"} may need to be reissued. ` : ""}Local tabs still work; peers are reached when they return.`,
        action: "sync"
      });
    } else if (syncing) {
      banners.push({
        id: "out-of-sync",
        tone: "info",
        title: "Syncing group state",
        body: "This machine is merging the latest group state from its peers. Local tabs keep working.",
        action: null
      });
    }
    if (pendingAcceptance.length > 0 || recoveryPendingAcceptance) {
      const first = pendingAcceptance[0] ?? null;
      banners.push({
        id: "pending-acceptance",
        tone: "info",
        title:
          first === null || first.kind === "recovery"
            ? "A recovery change includes this machine"
            : "An admin change needs this machine's acceptance",
        body:
          first?.summary ??
          "Review and accept the recovery change on this machine under Recovery.",
        action: "accept"
      });
    }
    if (status.inviteReissueRequired) {
      banners.push({
        id: "invite-reissue",
        tone: "warn",
        title: "Invite codes were cleared",
        body: "An admin change cleared the outstanding invite codes. Reissue them before sharing an invite.",
        action: null
      });
    }
    if (status.migration !== null) {
      banners.push({
        id: "migration",
        tone: "info",
        title: status.migration.pilot ? "Pilot group · migrated" : "Migrated from a 2.2.0 host group",
        body: `${migrationNote ?? "Migrated"}. Existing fleet tokens were carried over; device-kind tokens were retired and must be re-minted as fleet tokens (or replaced by local /mcp).`,
        action: null
      });
    }
  }

  return {
    phase,
    joined,
    removed: status.removed,
    left: status.left,
    legacyPending,
    localOnly: phase === "local-only",
    groupId: status.group?.id ?? null,
    groupName,
    role: status.role,
    isAdmin: status.role === "admin",
    admins: status.admins,
    memberCount,
    sync: status.sync,
    lastSyncedMs: syncedMs,
    lastMergedFence: status.sync.lastMergedFence,
    outOfSync,
    syncing,
    waitingForPeers,
    adminConflict: conflict,
    recoveryNeeded,
    recoveryReason: status.recovery.reason,
    recoveryPendingAcceptance,
    pendingAcceptance,
    inviteReissueRequired: status.inviteReissueRequired,
    migration: status.migration,
    migrationNote,
    anchorLabel,
    chipLabel: chip.label,
    chipTone: chip.tone,
    chipKind: chip.kind,
    footerTitle,
    footerSub,
    syncLine,
    trayGroup,
    banners,
    canReadFleet: joined && !options.readFailed,
    routeJoined: joined && !options.readFailed,
    readFailed: options.readFailed === true
  };
}

// ── Legacy bridge (for the old child components during the transition) ─────────────────────

/** The legacy `GroupInfo` shape the current LocalGroup/LocalFleet still read (no host value). */
export type LegacyGroupInfoShape = {
  id: string;
  name: string;
  host: string;
  role: string;
  thisDeviceId: string | null;
  members: { id: string; name: string; online: boolean; role: string; lastSeenMs: number | null }[];
  mcpLocal: string | null;
  mcpGroup: string | null;
};

/**
 * Map a hostless status (and optional local fleet observations) to the old `GroupInfo` shape so the
 * not-yet-rewritten group panel/Fleet components keep rendering. `host` is always `""`: the
 * hostless shape carries no dial address. T2/T3 replace the panels and this bridge is removed.
 */
export function hostlessToLegacyGroupInfo(
  status: HostlessStatus,
  fleet?: HostlessFleet | null
): LegacyGroupInfoShape | null {
  if (status.group === null && status.members.length === 0) return null;
  const presence = new Map<string, HostlessFleetMachine>();
  if (fleet) for (const machine of fleet.machines) presence.set(machine.id, machine);
  return {
    id: status.group?.id ?? "",
    name: status.group?.name ?? status.group?.id ?? "group",
    host: "",
    role: status.role,
    thisDeviceId: status.thisDeviceId,
    members: status.members.map((member) => {
      const observed = presence.get(member.id);
      return {
        id: member.id,
        name: member.name,
        online: observed !== undefined ? observed.presence === "online" : member.isSelf,
        role: member.role,
        lastSeenMs: observed?.lastSeenMs ?? null
      };
    }),
    mcpLocal: status.mcp.local,
    mcpGroup: status.mcp.group
  };
}

/** Map hostless fleet rows to the legacy `GroupMachine` shape the current Fleet pages read. */
export function hostlessFleetToLegacyMachines(fleet: HostlessFleet): {
  id: string;
  name: string;
  online: boolean;
  version: string | null;
  lastSeenMs: number | null;
  role: string | null;
}[] {
  return fleet.machines.map((machine) => ({
    id: machine.id,
    name: machine.name,
    online: machine.presence === "online",
    version: machine.version,
    lastSeenMs: machine.lastSeenMs,
    role: machine.role
  }));
}

/** Map hostless audit rows to the legacy `GroupAuditLine` shape the current Activity page reads. */
export function hostlessAuditToLegacyLines(audit: HostlessAudit): {
  tsMs: number;
  kind: string;
  deviceId: string;
  tool: string;
  status: number | null;
  sentence: string;
  caller: string;
  tokenId: string;
}[] {
  return audit.lines
    .filter((line) => line.tsMs !== null)
    .map((line) => ({
      tsMs: line.tsMs as number,
      kind: line.kind,
      deviceId: line.deviceId,
      tool: line.tool,
      status: line.status,
      sentence: line.sentence,
      caller: line.caller,
      tokenId: line.tokenId
    }));
}

/** Map hostless tokens to the legacy `GroupToken` shape the current Access page reads. */
export function hostlessTokensToLegacyTokens(tokens: HostlessTokens): {
  id: string;
  name: string;
  kind: string;
  deviceIds: string[];
  allowDestructive: boolean | null;
  createdAtMs: number | null;
  lastUsedMs: number | null;
}[] {
  return tokens.tokens.map((token) => ({
    id: token.id,
    name: token.name,
    kind: token.kind,
    deviceIds: token.deviceIds,
    allowDestructive: token.allowDestructive,
    createdAtMs: token.createdMs,
    lastUsedMs: null
  }));
}
