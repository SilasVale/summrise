/**
 * The Fleet pages (slice 4 hostless contract): Overview, Machines, Activity and Access.
 *
 * They render only while this machine is joined; LocalApp mounts one at a time under `#fleet/<page>`
 * and owns the shell (group chip, footer, banners, route). Every fact here is drawn from the hostless
 * group read model: local canonical membership (`status`), this machine's own mesh observations
 * (`fleet`), the bounded group audit fanout (`audit`) and the admin-only fleet-token records
 * (`tokens`). Group state is shared by its members with no fixed authority: remote page calls go
 * directly from this machine to the target (`POST /api/group/mcp`), and `/mcp/all` accepts fleet
 * tokens only.
 *
 * Every read has a bounded loading state that becomes a named state with one Retry — never an
 * open-ended skeleton, never a blank page and never an infinite spinner. Activity and token reads
 * happen only while their page is open (no 1 Hz polling anywhere); a manual refresh runs the bounded
 * `POST /api/group/sync` first and then re-reads. Presence is explicitly "as seen by this machine"
 * and advisory: it never grants authority and never claims a global online view.
 *
 * Mutating actions are gated by the local role: a member sees admin-only controls disabled with the
 * reason (never hidden), and Access issues no token read at all for a member. A token scope is an
 * explicit non-empty list of current members chosen on the form — the page never fills all machines
 * and an empty selection is refused locally without a request. The one-time token value lives in
 * component state only until dismissed; it is never written to storage or logs.
 */
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { age } from "../age";
import { lineTimeLabel } from "../auditTime";
import { clientConfig, CLIENT_IDS, CLIENT_LABELS, type ClientId } from "../clientConfig";
import { copyText } from "../copy";
import { clockTime, exactMoment, shortId as formatShortId } from "../format";
import type {
  FetchLike,
  GroupView,
  HostlessAudit,
  HostlessActionResult,
  HostlessAuditRow,
  HostlessEpoch,
  HostlessFailure,
  HostlessFleet,
  HostlessFleetMachine,
  HostlessMember,
  HostlessRead,
  HostlessStatus,
  HostlessToken,
  HostlessTokens
} from "../localApi";
import {
  adminWord,
  deriveGroupView,
  memberWord,
  mintFleetToken,
  promoteMember,
  readHostlessAudit,
  readHostlessEpoch,
  readHostlessTokens,
  removeMachine,
  revokeFleetToken,
  syncGroup
} from "../localApi";

/** The Activity read bound: at most 200 rows per machine and per page (slice 4 §1.1/§2.4.3). */
export const AUDIT_PAGE_LIMIT = 200;

/** The bounded sync wait the page asks for on an explicit Retry / manual refresh (clamped ≤3 s). */
const SYNC_WAIT_MS = 1500;

export type FleetPageKind = "overview" | "machines" | "activity" | "access";
export type ErrorSlot = "fleet" | "group" | "access";
export type ReadKind = "fleet" | "audit" | "tokens" | "epoch";
export type HostlessFleetRead = HostlessRead<HostlessFleet> | null;

// ── Small pure spellings and read-state helpers ────────────────────────────────────────────────

/** Role for display: `admin` / `member` only (hostless groups have no host role); other words are capitalised. */
export function roleLabel(role: string | null | undefined): string {
  const value = (role ?? "").trim().toLowerCase();
  if (value === "admin") return "Admin";
  if (value === "member" || value === "") return "Member";
  return value.charAt(0).toUpperCase() + value.slice(1);
}

/** Presence for display, always in the context of "as seen by this machine". */
export function presenceLabel(presence: string | null | undefined): string {
  if (presence === "online") return "Online";
  if (presence === "offline") return "Offline";
  return "Not observed yet";
}

function presenceTone(presence: string | null | undefined): { pill: string; dot: string } {
  if (presence === "online") return { pill: "lf-pill-ok", dot: "lf-dot-ok" };
  if (presence === "offline") return { pill: "lf-pill-off", dot: "lf-dot-off" };
  return { pill: "lf-pill-neutral", dot: "lf-dot-neutral" };
}

function PresencePill({ presence }: { presence: string }) {
  const tone = presenceTone(presence);
  return (
    <span className={"lf-pill " + tone.pill}>
      <span className={"lf-dot " + tone.dot} aria-hidden="true" />
      {presenceLabel(presence)}
    </span>
  );
}

function lastSeenText(ms: number | null): string {
  if (ms === null) return "Not observed yet";
  return `${age(Math.max(0, Date.now() - ms))} ago · ${clockTime(ms)}`;
}

function observedText(ms: number | null): string {
  if (ms === null) return "Not observed yet";
  return `${clockTime(ms)} (${age(Math.max(0, Date.now() - ms))} ago)`;
}

function absoluteTime(ms: number | null): string {
  if (ms === null) return "not observed";
  return `${clockTime(ms)} · ${exactMoment(ms)}`;
}

/** The summary sentence Overview and the group facts share: `n machines · m reachable as seen by this machine`. */
export function membersSentence(
  machines: readonly { presence?: string | null }[],
  fleet?: Pick<HostlessFleet, "online" | "total"> | null
): string {
  const total = fleet !== undefined && fleet !== null ? fleet.total : machines.length;
  const online =
    fleet !== undefined && fleet !== null
      ? fleet.online
      : machines.filter((machine) => machine.presence === "online").length;
  return `${total} machine${total === 1 ? "" : "s"} · ${online} reachable as seen by this machine`;
}

export type ReadState = {
  state: "loading" | "ready" | "failed" | "unavailable";
  reason?: string | null;
  code?: string | null;
  status?: number | null;
  retryAfterMs?: number | null;
};

function stateForFailure(failure: HostlessFailure): ReadState {
  if (failure.kind === "unavailable") {
    return { state: "unavailable", code: failure.code, status: failure.status, reason: null, retryAfterMs: null };
  }
  return {
    state: "failed",
    code: failure.code,
    status: failure.status,
    reason: failure.reason,
    retryAfterMs: failure.retryAfterMs
  };
}

/**
 * The sentence one unavailable/failed read draws; the Retry sits beside it. Unavailable covers
 * 404/405/501 (the route is not on this build); a named 501 `audit_not_available` is the pending
 * slice-3 audit fanout and is spelled out rather than shown as an empty history.
 */
export function groupReadSentence(kind: ReadKind, state: ReadState): string | null {
  if (state.state === "loading" || state.state === "ready") return null;
  const status = state.status ?? null;
  if (state.state === "unavailable") {
    if (state.code === "audit_not_available") {
      return "Group activity is not available on this build yet: the audit fanout from peers is still being finished. No rows are shown rather than an empty record.";
    }
    if (kind === "audit") {
      return `Group activity is not available on this build's group service${status !== null ? ` (HTTP ${status})` : ""}. No rows are shown rather than an empty record.`;
    }
    if (kind === "epoch") {
      return "Epoch and anchor facts are not available from this build's group service. Group state facts are shown instead.";
    }
    return `This build's group service does not answer this ${kind} read${status !== null ? ` (HTTP ${status})` : ""}. Nothing is shown rather than an empty group.`;
  }
  const code = state.code ?? null;
  if (code === "admin_required" || state.status === 403) {
    return `Only a group admin can read this ${kind}. This machine's role may have changed; refresh the group state.`;
  }
  if (code === "not_a_member") {
    return "This machine is no longer a member of the group; sync the group state, then Retry.";
  }
  if (code === "rate_limited" || state.status === 429) {
    const wait = state.retryAfterMs !== null && state.retryAfterMs !== undefined ? ` Retry after ${Math.max(1, Math.ceil(state.retryAfterMs / 1000))} s.` : "";
    return `The group service rate-limited this ${kind} read.${wait}`;
  }
  const reason = state.reason ?? "no answer";
  if (code === "legacy_host_status") {
    return "This machine still answers with the 2.2.0 host group status; the hostless group state is not available on it yet.";
  }
  return `The group service could not read this ${kind}: ${reason}.`;
}

/** One error notice with the page's Retry: the failure's one statement and one action. */
export function GroupError({
  message,
  onRetry,
  slot = "fleet"
}: {
  message: string;
  onRetry?: () => void;
  slot?: ErrorSlot;
}) {
  return (
    <div
      className="lf-error"
      role="alert"
      data-lf-fleet-error={slot === "fleet" ? "true" : undefined}
      data-lf-group-error={slot === "group" ? "true" : undefined}
      data-lf-access-error={slot === "access" ? "true" : undefined}
    >
      <span>{message}</span>
      {onRetry && (
        <button type="button" className="lf-btn lf-btn-small" onClick={onRetry}>
          Retry
        </button>
      )}
    </div>
  );
}

function FailureNotice({
  kind,
  failure,
  onRetry,
  slot = "fleet"
}: {
  kind: ReadKind;
  failure: HostlessFailure;
  onRetry?: () => void;
  slot?: ErrorSlot;
}) {
  const sentence = groupReadSentence(kind, stateForFailure(failure));
  return (
    <GroupError
      message={sentence ?? `The group service could not read this ${kind}.`}
      onRetry={onRetry}
      slot={slot}
    />
  );
}

type FailureInfo = {
  unavailable: boolean;
  code: string | null;
  status: number;
  reason: string;
  retryAfterMs: number | null;
};

function failureInfo(failure: HostlessFailure): FailureInfo {
  if (failure.kind === "unavailable") {
    return {
      unavailable: true,
      code: failure.code,
      status: failure.status,
      reason: "the group service is not available on this build",
      retryAfterMs: null
    };
  }
  return {
    unavailable: false,
    code: failure.code,
    status: failure.status,
    reason: failure.reason,
    retryAfterMs: failure.retryAfterMs
  };
}

function retryClause(retryAfterMs: number | null): string {
  return retryAfterMs !== null ? ` Retry after ${Math.max(1, Math.ceil(retryAfterMs / 1000))} s.` : "";
}

/** The sentence for a failed sync (`POST /api/group/sync`): rate limits keep Retry-After. */
export function syncFailureSentence(failure: HostlessFailure): string {
  const info = failureInfo(failure);
  if (info.unavailable) return "Syncing group state is not available on this build; cached group facts stay on screen.";
  if (info.code === "rate_limited" || info.status === 429) {
    return `The group service rate-limited sync requests.${retryClause(info.retryAfterMs)}`;
  }
  if (info.code === "storage_error" || info.status >= 500) {
    return `The group state could not be synced: ${info.reason}. Cached group facts stay on screen.`;
  }
  return `Could not sync group state: ${info.reason}. Cached group facts stay on screen.`;
}

function isRecoveryFailure(failure: HostlessFailure): boolean {
  if (failure.kind !== "failed") return false;
  return [
    "anchor_recovery_required",
    "recovery_required",
    "admin_conflict",
    "sole_admin_anchor_required",
    "last_admin"
  ].includes(failure.code ?? "");
}

function isProposalFailure(failure: HostlessFailure): boolean {
  if (failure.kind !== "failed") return false;
  return ["admin_change_in_progress", "not_eligible", "not_target", "already_signed", "already_published"].includes(
    failure.code ?? ""
  );
}

/** The refusal sentence for a mutating group action; each named code maps to its next step. */
export function actionRefusalSentence(failure: HostlessFailure, action: string): string {
  const info = failureInfo(failure);
  if (info.unavailable) return `The group service is not available on this build; nothing was changed (${action}).`;
  switch (info.code) {
    case "admin_required":
      return `Only a group admin can ${action}. Refresh the group state; your role may have changed.`;
    case "not_a_member":
      return "This machine is no longer a member of the group; sync the group state, then Retry.";
    case "admin_change_in_progress":
      return "Another admin change is still in progress; finish or withdraw it before starting another. Track it under Admin changes.";
    case "admin_conflict":
      return "Admin changes are paused by a conflict at the same generation; only an anchor-signed recovery change resolves it. Open Recovery.";
    case "anchor_recovery_required":
    case "recovery_required":
    case "sole_admin_anchor_required":
    case "last_admin":
      return "This change needs anchor recovery; open Recovery to export the recovery head and import the anchor-signed change.";
    case "rate_limited":
      return `The group service rate-limited this request to ${action}.${retryClause(info.retryAfterMs)}`;
    case "unknown_device":
    case "no_such_token":
      return "That record is no longer in the group state; refresh the list and try again.";
    case "payload_too_large":
      return "The request is too large; reduce the payload and try again.";
    case "explicit_scope_required":
      return "Choose at least one machine this token can reach; the all-machines scope is retired. Nothing was sent.";
    case "invalid_name":
      return "Enter a token name before minting.";
    case "timeout":
      return "The bounded group action timed out; Retry to try again. No change was applied.";
    default:
      return `The group refused to ${action}: ${info.reason}.`;
  }
}

type ActionOutcome = "applied" | "pending" | "pending_sync";

function actionOutcome(result: HostlessActionResult): ActionOutcome {
  if (result.kind !== "ok") return "applied";
  const value = result.value as { state?: unknown; pending_sync?: unknown; applied?: unknown } | null;
  if (value !== null && typeof value === "object") {
    if (value.pending_sync === true || value.state === "pending_sync") return "pending_sync";
    if (value.applied === false) return "pending";
    if (typeof value.state === "string" && /pending|await|proposed|signature|acceptance/.test(value.state)) {
      return "pending";
    }
  }
  return "applied";
}

// ── Machine rows (canonical members + this machine's observations) ─────────────────────────────

export type MachineRow = {
  id: string;
  name: string;
  role: string;
  isSelf: boolean;
  presence: HostlessFleetMachine["presence"];
  lastSeenMs: number | null;
  observedMs: number | null;
  version: string | null;
  error: string | null;
};

/**
 * Members come from this machine's canonical group state; presence/last-seen/observed/version/error
 * come from this machine's own fleet observation when it has one. A canonical member with no
 * observation yet is `unknown` ("Not observed yet"), never guessed offline. An observation for a
 * member the canonical state no longer lists is dropped: membership is authoritative locally.
 */
export function mergeMachines(
  status: HostlessStatus,
  fleet: HostlessFleet | null,
  thisId: string
): MachineRow[] {
  const observed = new Map<string, HostlessFleetMachine>();
  if (fleet !== null) {
    for (const machine of fleet.machines) observed.set(machine.id, machine);
  }
  const rows: MachineRow[] = [];
  const seen = new Set<string>();
  for (const member of status.members) {
    const obs = observed.get(member.id);
    const isSelf = member.isSelf || (thisId !== "" && member.id === thisId) || obs?.isSelf === true;
    rows.push({
      id: member.id,
      name: member.name || obs?.name || formatShortId(member.id),
      role: member.role || obs?.role || "member",
      isSelf,
      presence: obs?.presence ?? "unknown",
      lastSeenMs: obs?.lastSeenMs ?? null,
      observedMs: obs?.observedMs ?? null,
      version: obs?.version ?? null,
      error: obs?.error ?? null
    });
    seen.add(member.id);
  }
  if (fleet !== null) {
    for (const obs of fleet.machines) {
      if (seen.has(obs.id)) continue;
      rows.push({
        id: obs.id,
        name: obs.name || formatShortId(obs.id),
        role: obs.role || "member",
        isSelf: obs.isSelf || (thisId !== "" && obs.id === thisId),
        presence: obs.presence,
        lastSeenMs: obs.lastSeenMs,
        observedMs: obs.observedMs,
        version: obs.version,
        error: obs.error
      });
    }
  }
  return rows;
}

function machineNameMap(status: HostlessStatus, fleet: HostlessFleet | null): Map<string, string> {
  const names = new Map<string, string>();
  for (const member of status.members) names.set(member.id, member.name || formatShortId(member.id));
  if (fleet !== null) {
    for (const machine of fleet.machines) {
      if (!names.has(machine.id)) names.set(machine.id, machine.name || formatShortId(machine.id));
    }
  }
  return names;
}

function nameFor(id: string | null | undefined, names: Map<string, string>): string {
  if (id === null || id === undefined || id === "") return "";
  return names.get(id) ?? formatShortId(id);
}

function scopeTextForIds(ids: readonly string[], members: readonly HostlessMember[]): string {
  if (ids.length === 0) return "No machines (invalid scope; re-mint)";
  const labels = ids.map((id) => {
    const member = members.find((entry) => entry.id === id);
    return member ? `${member.name || formatShortId(id)} (${formatShortId(id)})` : formatShortId(id);
  });
  return `${ids.length} machine${ids.length === 1 ? "" : "s"} · ${labels.join(", ")}`;
}

// ── Local-only state (removed / left / not joined) ─────────────────────────────────────────────

function FleetLocalOnly({
  page,
  status,
  view
}: {
  page: FleetPageKind;
  status: HostlessStatus;
  view: GroupView;
}) {
  const name = view.groupName ?? status.group?.name ?? "the group";
  const title = status.removed ? "Removed from the group" : status.left ? "Left the group" : "Not in a group";
  const body = status.removed
    ? `This machine was removed from group ${name}. Local data is kept. Re-joining needs a fresh invite from an admin.`
    : status.left
      ? `This machine left group ${name}. Local data is kept.`
      : "This machine is not in a group. Local data is kept; joining needs an invite link or code from an admin.";
  return (
    <div className="lf-stack" data-lf-fleet-page={page} data-lf-fleet-local-only="true">
      <section className="lf-card" aria-labelledby="lf-fleet-local-only">
        <header className="lf-card-head">
          <h2 id="lf-fleet-local-only">{title}</h2>
          <span className="lf-pill lf-pill-neutral">Local only</span>
        </header>
        <p className="lf-verdict">{body}</p>
        {status.removed && status.removedAtMs !== null && (
          <p className="lf-muted" data-lf-removed-at="true">
            Removed at {clockTime(status.removedAtMs)} ({exactMoment(status.removedAtMs)}).
          </p>
        )}
        {status.removed && (
          <p className="lf-muted">
            This machine&rsquo;s <code>/mcp/all</code> cannot forward for the group. Local machine tabs and this
            machine&rsquo;s own <code>/mcp</code> keep working.
          </p>
        )}
        <p className="lf-muted">
          Fleet reads are off while this machine is not a member. Local machine tabs keep working; an anchor
          recovery that re-admits this machine can be imported from the group panel.
        </p>
      </section>
    </div>
  );
}

// ── MCP client card ───────────────────────────────────────────────────────────────────────────

function ClientConfigBlock({
  url,
  tokenHint,
  label
}: {
  url: string;
  tokenHint: string;
  label: string;
}) {
  const [client, setClient] = useState<ClientId>("dsh");
  const [copied, setCopied] = useState(false);
  const config = clientConfig(client, url);
  const copy = async () => {
    const ok = await copyText(config);
    setCopied(ok);
  };
  return (
    <div className="lf-client-config">
      <div className="lf-client-tabs" role="group" aria-label={`${label} client`}>
        {CLIENT_IDS.map((id) => (
          <button
            key={id}
            type="button"
            className={"lf-seg" + (id === client ? " is-on" : "")}
            aria-pressed={id === client}
            onClick={() => {
              setClient(id);
              setCopied(false);
            }}
          >
            {CLIENT_LABELS[id]}
          </button>
        ))}
      </div>
      <pre className="lf-code" aria-label={`${label} configuration for ${CLIENT_LABELS[client]}`}>{config}</pre>
      <div className="lf-copy-row">
        <span className="lf-muted">{tokenHint}</span>
        <button type="button" className="lf-btn lf-btn-small" onClick={() => void copy()}>
          {copied ? "Copied" : "Copy config"}
        </button>
      </div>
    </div>
  );
}

/**
 * The Access/MCP client card: this machine's `/mcp` door with the local install token, the group's
 * `/mcp/all` door with a fleet token, and the page's own direct path `POST /api/group/mcp`.
 *
 * `/mcp/all` reaches only the machines a fleet token explicitly names; the page never uses a fleet
 * token and never calls `/mcp/all`. Remote machine tabs call `/api/group/mcp` on this machine, which
 * sends one direct call to the target machine — no relay, and if the target is offline or slow the
 * call fails as a named target-unreachable or timeout state that the operator can Retry.
 */
export function McpClientsCard({
  localEndpoint,
  tokenFile,
  tokenCommand,
  groupName,
  groupEndpoint,
  slot
}: {
  localEndpoint: string;
  tokenFile?: string | null;
  tokenCommand?: string | null;
  groupName: string;
  groupEndpoint: string;
  slot?: "access" | "panel";
}) {
  const file = typeof tokenFile === "string" && tokenFile !== "" ? tokenFile : null;
  const command = typeof tokenCommand === "string" && tokenCommand !== "" ? tokenCommand : null;
  const groupLabel = groupName.trim() === "" ? "Group" : `Group · ${groupName}`;
  return (
    <section className="lf-mcp-card" aria-labelledby={`lf-mcp-title-${slot ?? "x"}`} data-lf-mcp-section={slot}>
      <header>
        <h3 id={`lf-mcp-title-${slot ?? "x"}`}>MCP clients</h3>
        <p className="lf-muted">
          AI clients connect to these localhost endpoints with a token. They are not a sign-in: this page
          needs no token and stores none.
        </p>
      </header>
      <div className="lf-mcp-row">
        <div className="lf-mcp-facts">
          <span className="lf-label">This machine</span>
          <code className="lf-endpoint" data-lf-mcp-local={slot === "panel" ? "true" : undefined}>
            {localEndpoint}
          </code>
          <span className="lf-muted">
            Reaches this machine only · device install token
            {file !== null ? (
              <>
                {" "}from <code>{file}</code>
                {command !== null ? <> ({command})</> : null}
              </>
            ) : (
              " from this machine's install-token file"
            )}
            .
          </span>
        </div>
        <ClientConfigBlock
          url={localEndpoint}
          label="This machine"
          tokenHint="Replace <token> with the contents of the token file."
        />
      </div>
      <div className="lf-mcp-row lf-mcp-row-group">
        <div className="lf-mcp-facts">
          <span className="lf-label" data-lf-mcp-group-label="true">{groupLabel}</span>
          <code className="lf-endpoint" data-lf-mcp-group={slot === "panel" ? "true" : undefined}>
            {groupEndpoint}
          </code>
          <span className="lf-muted" data-lf-mcp-group-copy="true">
            Reaches only the machines the fleet token names · fleet token minted under AI tokens. AI clients
            only — the page never uses this token; the page&rsquo;s remote machine tabs call{" "}
            <code>POST /api/group/mcp</code> directly. The token&rsquo;s <code>device</code> argument picks the
            target; a call is refused unless the token names that machine.
          </span>
        </div>
        <ClientConfigBlock
          url={groupEndpoint}
          label={groupLabel}
          tokenHint="Replace <token> with a fleet token; its scope is the explicit machine list it was minted with."
        />
      </div>
      <div className="lf-mcp-row lf-mcp-row-page" data-lf-mcp-page-path="true">
        <div className="lf-mcp-facts">
          <span className="lf-label">This page</span>
          <code className="lf-endpoint">POST /api/group/mcp</code>
          <span className="lf-muted">
            Remote machine tabs call this endpoint on this machine; each call goes directly from this
            machine to the target machine (one hop, no relay). The page sends no token or Authorization
            header and never calls <code>/mcp/all</code>. If the target is offline or slow, the call fails
            as a named target-unreachable or timeout state and can be retried; nothing in between retries
            it for you.
          </span>
        </div>
      </div>
    </section>
  );
}

/** Fleet page shell: one h1, one-line purpose, an optional header badge/actions and the page body. */
export function FleetPage({
  page,
  groupName,
  syncBadge,
  children,
  actions
}: {
  page: FleetPageKind;
  groupName: string;
  syncBadge?: React.ReactNode;
  children: React.ReactNode;
  actions?: React.ReactNode;
}) {
  const copy = {
    overview: {
      title: "Overview",
      description: `Group facts, members and sync state for group "${groupName}".`
    },
    machines: {
      title: "Machines",
      description: `Every machine in group "${groupName}" and its presence as seen by this machine.`
    },
    activity: {
      title: "Activity",
      description: `Group calls in group "${groupName}" as reported by reachable machines — not a complete record.`
    },
    access: {
      title: "Access",
      description: `MCP endpoints and AI-client tokens for this machine and group "${groupName}".`
    }
  }[page];
  return (
    <div className="lf-page" data-lf-fleet="true">
      <header className="lf-page-head">
        <div>
          <h1 className="lf-title" data-lf-page-title>{copy.title}</h1>
          <p className="lf-sub">{copy.description}</p>
        </div>
        {(syncBadge !== undefined || actions !== undefined) && (
          <div className="lf-page-actions">
            {syncBadge}
            {actions}
          </div>
        )}
      </header>
      {children}
    </div>
  );
}

// ── Overview ──────────────────────────────────────────────────────────────────────────────────

export type LocalOverviewProps = {
  status: HostlessStatus;
  view: GroupView;
  thisId: string;
  thisName: string;
  fleet: HostlessFleetRead;
  fetchFn?: FetchLike;
  onRetryFleet: () => void;
  onOpenMachine: (id: string) => void;
  onOpenAddMachine: () => void;
  onOpenProposals: () => void;
  onOpenRecovery: () => void;
  onOpenActivity: () => void;
  onOpenAccess?: () => void;
};

function recoveryReasonSentence(reason: string | null): string {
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

function adminHint(status: HostlessStatus, view: GroupView): string {
  if (!view.isAdmin) {
    return "Only a group admin can propose admin changes or invite machines.";
  }
  const admins = status.admins.length;
  if (admins <= 1) {
    return "You are the only admin: losing this machine's admin role needs anchor recovery. Promote a second admin before inviting machines.";
  }
  if (admins === 2) {
    return "Admin changes need both admins; neither admin can remove the other without anchor recovery.";
  }
  return "Admin changes need a quorum of admins; an anchor-free recovery tolerates one lost admin.";
}

export function LocalOverview({
  status,
  view,
  thisId,
  thisName,
  fleet,
  fetchFn,
  onRetryFleet,
  onOpenMachine,
  onOpenAddMachine,
  onOpenProposals,
  onOpenRecovery,
  onOpenActivity,
  onOpenAccess
}: LocalOverviewProps) {
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);
  const [syncing, setSyncing] = useState(false);
  const [syncFailure, setSyncFailure] = useState<HostlessFailure | null>(null);

  const fleetValue = fleet !== null && fleet.kind === "ok" ? fleet.value : null;
  const names = useMemo(() => machineNameMap(status, fleetValue), [status, fleetValue]);
  const machineRows = useMemo(() => mergeMachines(status, fleetValue, thisId), [status, fleetValue, thisId]);

  const reloadFleet = useCallback(async () => {
    if (syncing) return;
    setSyncing(true);
    setSyncFailure(null);
    const result = await syncGroup(SYNC_WAIT_MS, fetchFn);
    if (!alive.current) return;
    setSyncing(false);
    if (result.kind !== "ok") setSyncFailure(result);
    onRetryFleet();
  }, [alive, fetchFn, onRetryFleet, syncing]);

  if (!view.canReadFleet) {
    return <FleetLocalOnly page="overview" status={status} view={view} />;
  }

  const groupName = view.groupName ?? status.group?.name ?? "group";
  const conflict = view.adminConflict;
  const recoveryNeeded = view.recoveryNeeded;
  const syncTone = conflict !== null || recoveryNeeded ? "lf-pill-warn" : view.outOfSync ? "lf-pill-warn" : "lf-pill-ok";
  const syncLabel = conflict !== null || recoveryNeeded ? "Recovery needed" : view.outOfSync ? "Out of sync" : "In sync";
  const syncFact = `${view.syncLine}${view.waitingForPeers ? " · no peer reachable; this machine is still a member" : ""}`;
  const adminsText =
    status.admins.length === 0
      ? "None listed"
      : `${adminWord(status.admins.length)} · ${status.admins.map((id) => nameFor(id, names)).join(", ")}`;
  const verdict =
    fleetValue !== null
      ? `Group "${groupName}" · ${roleLabel(status.role)} · ${membersSentence(machineRows, fleetValue)}.`
      : fleet !== null && (fleet.kind === "failed" || fleet.kind === "unavailable")
        ? `Group "${groupName}" · ${roleLabel(status.role)} · reachability from this machine could not be read.`
        : `Group "${groupName}" · ${roleLabel(status.role)} · reading reachability from this machine…`;
  const pendingAcceptance = status.pendingAcceptance;
  const pendingCount = status.sync.pendingProposals;
  const hasPending = pendingCount > 0 || pendingAcceptance.length > 0;
  const showRecovery = conflict !== null || recoveryNeeded || view.recoveryPendingAcceptance;
  const adminPaused = conflict !== null || recoveryNeeded;
  const partial =
    fleetValue !== null &&
    (fleetValue.partial || fleetValue.unreachable.length > 0 || fleetValue.machines.some((m) => m.presence !== "online" && m.error !== null));
  const unreachableNames =
    fleetValue !== null
      ? fleetValue.unreachable.length > 0
        ? fleetValue.unreachable.map((u) => `${u.name || formatShortId(u.id)}${u.error ? ` (${u.error})` : ""}`)
        : fleetValue.machines
            .filter((m) => m.presence !== "online" && m.error !== null)
            .map((m) => `${m.name || formatShortId(m.id)}${m.error ? ` (${m.error})` : ""}`)
      : [];

  return (
    <div className="lf-stack" data-lf-fleet-page="overview">
      <section className="lf-card" aria-labelledby="lf-overview-group">
        <header className="lf-card-head">
          <h2 id="lf-overview-group">Group facts</h2>
          <span
            className={"lf-pill " + syncTone}
            data-lf-overview-sync={view.outOfSync ? "out-of-sync" : "fresh"}
            data-lf-overview-recovery-needed={conflict !== null || recoveryNeeded ? "true" : undefined}
          >
            <span className={"lf-dot " + (view.outOfSync ? "lf-dot-warn" : "lf-dot-ok")} aria-hidden="true" />
            {syncLabel}
          </span>
        </header>
        <p className="lf-verdict" role="status" data-lf-fleet-verdict="true">{verdict}</p>
        <dl className="lf-facts">
          <div><dt>Group</dt><dd data-lf-group-name="true">{groupName}</dd></div>
          <div><dt>Group ID</dt><dd><code className="lf-id" data-lf-group-id="true">{status.group?.id ?? "—"}</code></dd></div>
          <div><dt>Your role</dt><dd data-lf-group-role="true">{roleLabel(status.role)}</dd></div>
          <div><dt>Admins</dt><dd data-lf-group-admins="true">{adminsText}</dd></div>
          <div><dt>Members</dt><dd data-lf-group-members="true">{memberWord(status.members.length)}</dd></div>
          <div><dt>Sync</dt><dd data-lf-overview-sync-line="true">{syncFact}</dd></div>
          <div><dt>Token epoch</dt><dd data-lf-group-epoch="true">{status.tokenEpoch ?? status.group?.epoch ?? "—"}</dd></div>
          <div><dt>Recovery anchor</dt><dd data-lf-anchor="true">{view.anchorLabel}</dd></div>
          <div>
            <dt>Last merged fence</dt>
            <dd data-lf-overview-fence="true">
              {status.fenceId !== null ? <code className="lf-id">{formatShortId(status.fenceId)}</code> : "—"}
              {status.generation !== null ? ` · generation ${status.generation}` : ""}
            </dd>
          </div>
          <div><dt>This machine</dt><dd>{thisName} · {roleLabel(status.role)}</dd></div>
        </dl>
        {view.outOfSync && conflict === null && !recoveryNeeded && (
          <div className="lf-warning" data-lf-overview-sync-notice="true" data-lf-overview-sync-state={status.sync.state}>
            <p>
              {view.syncing
                ? "Syncing group state…"
                : "This machine has not merged the latest group state."}{" "}
              Showing the last state it merged
              {view.lastSyncedMs !== null ? ` (${clockTime(view.lastSyncedMs)} · ${exactMoment(view.lastSyncedMs)})` : ""}.
              {status.sync.pendingOps > 0
                ? ` ${status.sync.pendingOps} pending change${status.sync.pendingOps === 1 ? "" : "s"} may need to be reissued.`
                : ""}
              {view.waitingForPeers
                ? " No peer is reachable right now; this machine is still a member and local tabs keep working."
                : " Local tabs still work; peers are reached when they return."}
            </p>
            <div className="lf-actions-row">
              <button
                type="button"
                className="lf-btn lf-btn-small"
                data-lf-overview-sync-now="true"
                disabled={syncing || view.syncing}
                onClick={() => void reloadFleet()}
              >
                {syncing ? "Syncing…" : "Sync now"}
              </button>
            </div>
          </div>
        )}
        {syncFailure !== null && (
          <GroupError message={syncFailureSentence(syncFailure)} onRetry={() => void reloadFleet()} />
        )}
        <div className="lf-actions-row">
          <button
            type="button"
            className="lf-btn lf-btn-primary lf-btn-small"
            data-lf-overview-invite="true"
            disabled={!view.isAdmin || adminPaused}
            title={
              !view.isAdmin
                ? "Only a group admin can invite machines."
                : adminPaused
                  ? "Admin changes are paused until an anchor-signed recovery change is imported."
                  : undefined
            }
            onClick={onOpenAddMachine}
          >
            Invite a machine
          </button>
          <button type="button" className="lf-btn lf-btn-small" data-lf-overview-activity-link="true" onClick={onOpenActivity}>
            Open Activity
          </button>
          {onOpenAccess && (
            <button type="button" className="lf-btn lf-btn-small" data-lf-overview-access-link="true" onClick={onOpenAccess}>
              Open Access
            </button>
          )}
        </div>
      </section>

      {showRecovery && (
        <section
          className="lf-card"
          aria-labelledby="lf-overview-recovery"
          data-lf-overview-recovery="true"
          data-lf-admin-conflict={conflict !== null ? "true" : undefined}
          data-lf-recovery-reason={view.recoveryReason ?? undefined}
        >
          <header className="lf-card-head">
            <h2 id="lf-overview-recovery">{conflict !== null ? "Admin conflict — recovery needed" : "Recovery needed"}</h2>
            <span className="lf-pill lf-pill-warn">
              <span className="lf-dot lf-dot-warn" aria-hidden="true" />
              Recovery needed
            </span>
          </header>
          {conflict !== null ? (
            <>
              <p className="lf-verdict" data-lf-conflict-summary="true">
                Admin changes are paused: two valid admin changes at the same generation conflict.
              </p>
              <p className="lf-muted">
                The group stays at the previous state
                {conflict.generation !== null ? ` (generation ${conflict.generation}` : " ("}
                {conflict.baseFenceId !== null ? `${conflict.generation !== null ? ", " : ""}base fence ${formatShortId(conflict.baseFenceId)}` : ""}
                ). Local machine tabs still work; admin changes stay disabled until an anchor-signed recovery
                change is imported.
              </p>
              {conflict.candidates.length > 0 && (
                <ul className="lf-candidate-list" data-lf-conflict-candidates="true">
                  {conflict.candidates.map((candidate, index) => (
                    <li key={`${candidate.recordId}-${index}`}>
                      <code>{formatShortId(candidate.recordId)}</code> · {candidate.reason || "admin change"}
                      {candidate.targetDeviceId !== null ? <> · target {nameFor(candidate.targetDeviceId, names)}</> : null}
                      {candidate.eligibleSigners.length > 0 ? (
                        <> · eligible signers {candidate.eligibleSigners.map((id) => nameFor(id, names)).join(", ")}</>
                      ) : null}
                    </li>
                  ))}
                </ul>
              )}
              <p className="lf-muted">
                Changes and invites from the retracted admin change were dropped and must be reissued.
              </p>
              <p className="lf-warning" data-lf-anchor-missing={!status.anchor.configured ? "true" : "false"}>
                {status.anchor.configured
                  ? "Only a recovery change signed with the offline anchor resolves this conflict: export the chain-proof recovery head (or run anchor-head --proof-out), prepare and sign a recovery proposal offline, and import the signed change."
                  : "No recovery anchor is on record for this group, so the anchor cannot resolve this conflict — restore from backup or create a new group."}
              </p>
            </>
          ) : recoveryNeeded ? (
            <>
              <p className="lf-verdict">
                The group needs an anchor-signed recovery change before admin changes can continue.
              </p>
              <p className="lf-muted" data-lf-recovery-reason-text="true">{recoveryReasonSentence(view.recoveryReason)}</p>
              {!status.anchor.configured && (
                <p className="lf-warning" data-lf-anchor-missing="true">
                  No recovery anchor is on record for this group; without it there is no break-glass recovery —
                  restore from backup or create a new group.
                </p>
              )}
            </>
          ) : null}
          {view.recoveryPendingAcceptance && (
            <p className="lf-warning" data-lf-recovery-pending="true">
              A recovery change includes this machine — review and accept it under Recovery before it applies.
            </p>
          )}
          <div className="lf-actions-row">
            <button
              type="button"
              className="lf-btn lf-btn-primary lf-btn-small"
              data-lf-overview-open-recovery="true"
              onClick={onOpenRecovery}
            >
              Open Recovery
            </button>
          </div>
        </section>
      )}

      <section className="lf-card" aria-labelledby="lf-overview-reachability" data-lf-overview-reachability="true">
        <header className="lf-card-head">
          <h2 id="lf-overview-reachability">Reachability from this machine</h2>
          <div className="lf-actions-row">
            <button
              type="button"
              className="lf-btn lf-btn-small"
              data-lf-overview-refresh="true"
              disabled={syncing}
              onClick={() => void reloadFleet()}
            >
              {syncing ? "Refreshing…" : "Refresh"}
            </button>
          </div>
        </header>
        <p className="lf-muted" data-lf-reachability-advisory="true">
          Presence is what this machine observed over its own mesh links; it is advisory and never grants
          authority. Last seen and observed are this machine&rsquo;s local observation times.
        </p>
        {fleet === null ? (
          <p className="lf-muted" role="status" data-lf-overview-fleet-loading="true">
            Reading the group&rsquo;s machines as seen by this machine…
          </p>
        ) : fleet.kind === "failed" || fleet.kind === "unavailable" ? (
          <FailureNotice kind="fleet" failure={fleet} onRetry={() => void reloadFleet()} />
        ) : (
          <>
            <p className="lf-verdict" data-lf-overview-reachability-count="true">
              {fleetValue !== null ? membersSentence(machineRows, fleetValue) : membersSentence(machineRows)}.
            </p>
            {partial && (
              <p className="lf-warning" role="status" data-lf-fleet-partial="true">
                {unreachableNames.length > 0
                  ? `Some peers could not be observed: ${unreachableNames.join(", ")}. `
                  : "Some peer observations failed. "}
                Presence may be incomplete
                {fleetValue !== null && fleetValue.observedMs !== null ? ` · observed ${absoluteTime(fleetValue.observedMs)}` : ""}.
              </p>
            )}
            {!partial && fleetValue !== null && fleetValue.observedMs !== null && (
              <p className="lf-muted" data-lf-fleet-observed="true">
                Observed {absoluteTime(fleetValue.observedMs)}.
              </p>
            )}
            {machineRows.length === 0 ? (
              <p className="lf-muted">No machines in this group yet.</p>
            ) : (
              <table className="lf-table">
                <caption className="sr-only">Group machines as seen by this machine</caption>
                <thead>
                  <tr>
                    <th scope="col">Machine</th>
                    <th scope="col">Presence · this machine</th>
                    <th scope="col">Last seen</th>
                    <th scope="col">Observed</th>
                    <th scope="col">Role</th>
                    <th scope="col">Open</th>
                  </tr>
                </thead>
                <tbody>
                  {machineRows.map((machine) => (
                    <tr
                      key={machine.id}
                      data-lf-overview-machine={machine.id}
                      data-lf-machine-presence={machine.presence}
                    >
                      <th scope="row">
                        <span className="lf-machine-name">{machine.name}</span>
                        {machine.isSelf && <span className="lf-tag">this machine</span>}
                      </th>
                      <td>
                        <PresencePill presence={machine.presence} />
                        {machine.error !== null && (
                          <span className="lf-muted lf-id" data-lf-machine-error="true"> · {machine.error}</span>
                        )}
                      </td>
                      <td>{lastSeenText(machine.lastSeenMs)}</td>
                      <td>{observedText(machine.observedMs)}</td>
                      <td>{roleLabel(machine.role)}</td>
                      <td>
                        <button
                          type="button"
                          className="lf-btn lf-btn-small"
                          data-lf-overview-open-machine={machine.id}
                          onClick={() => onOpenMachine(machine.id)}
                        >
                          Open
                        </button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </>
        )}
      </section>

      <section className="lf-card" aria-labelledby="lf-overview-admin" data-lf-overview-proposals="true">
        <header className="lf-card-head">
          <h2 id="lf-overview-admin">Admin changes &amp; co-sign</h2>
          <span
            className={"lf-pill " + (hasPending ? "lf-pill-warn" : "lf-pill-neutral")}
            data-lf-pending-proposals={pendingCount}
            data-lf-pending-acceptance={pendingAcceptance.length}
          >
            {hasPending ? "Pending" : "None pending"}
          </span>
        </header>
        {pendingCount > 0 && (
          <p className="lf-verdict" data-lf-overview-pending-proposals="true">
            {pendingCount} pending admin change{pendingCount === 1 ? "" : "s"} — waiting for co-signatures or
            target acceptance.
          </p>
        )}
        {pendingAcceptance.length > 0 && (
          <ul className="lf-activity-list" data-lf-pending-acceptance="true">
            {pendingAcceptance.map((entry, index) => (
              <li key={`${entry.kind}-${entry.proposalId ?? entry.fenceId ?? index}`}>
                <span className="lf-activity-tool">
                  {entry.kind === "recovery" ? "recovery" : entry.kind === "admin_add" ? "promote" : entry.kind || "change"}
                </span>
                <span className="lf-activity-sentence">
                  {entry.summary || "This machine must review and accept an admin change."}
                  {entry.fromName !== null ? ` — from ${entry.fromName}` : ""}
                </span>
              </li>
            ))}
          </ul>
        )}
        {status.inviteReissueRequired && (
          <p className="lf-warning" data-lf-overview-invite-reissue="true">
            An admin change cleared the outstanding invite codes. Reissue them before sharing an invite.
          </p>
        )}
        {view.migration !== null && view.inviteReissueRequired === false && (
          <p className="lf-muted" data-lf-overview-invites="true">
            {status.invites.live} live invite{status.invites.live === 1 ? "" : "s"}
            {status.invites.cap !== null ? ` · cap ${status.invites.cap}` : ""}.
          </p>
        )}
        <p className="lf-muted" data-lf-overview-admin-hint="true">{adminHint(status, view)}</p>
        <div className="lf-actions-row">
          {hasPending && (
            <button
              type="button"
              className="lf-btn lf-btn-small"
              data-lf-overview-review-proposals="true"
              onClick={onOpenProposals}
            >
              Review admin changes
            </button>
          )}
          {view.recoveryPendingAcceptance && !showRecovery && (
            <button type="button" className="lf-btn lf-btn-small" onClick={onOpenRecovery}>
              Open Recovery
            </button>
          )}
        </div>
      </section>

      <section
        className="lf-card"
        aria-labelledby="lf-overview-epoch"
        data-lf-overview-epoch="true"
        data-lf-overview-migration={status.migration !== null ? "true" : undefined}
      >
        <header className="lf-card-head">
          <h2 id="lf-overview-epoch">Epoch, anchor &amp; migration</h2>
          {status.migration?.pilot === true && <span className="lf-pill lf-pill-warn">Pilot group</span>}
        </header>
        <dl className="lf-facts">
          <div><dt>Token epoch</dt><dd data-lf-overview-token-epoch="true">{status.tokenEpoch ?? status.group?.epoch ?? "—"}</dd></div>
          <div><dt>Recovery anchor</dt><dd data-lf-overview-anchor="true">{view.anchorLabel}</dd></div>
          <div>
            <dt>Generation</dt>
            <dd>
              {status.generation ?? "—"}
              {status.fenceId !== null ? ` · fence ${formatShortId(status.fenceId)}` : ""}
            </dd>
          </div>
          <div><dt>Migration</dt><dd data-lf-migration-note="true">{view.migrationNote ?? "Not migrated — created as a hostless group"}</dd></div>
        </dl>
        {status.migration !== null && (
          <p className="lf-muted" data-lf-overview-migration-copy="true">
            {status.migration.pilot ? "Pilot group. " : ""}Existing fleet tokens were carried over with
            explicit machine scopes. Legacy device tokens were retired; re-mint them as fleet tokens or use
            local <code>/mcp</code>.
          </p>
        )}
        {status.legacy?.hostConfigPresent === true && (
          <p className="lf-warning" data-lf-legacy-config="true">
            This machine still has a 2.2.0 host group config. The old authority is retired; the hostless group
            state is what this page shows.
          </p>
        )}
        <p className="lf-muted">
          Advancing the token epoch invalidates every existing fleet token and page grant — re-mint tokens
          after an epoch change. Anchor recovery is signed offline with the anchor key; the page never holds
          the private key.
        </p>
      </section>
    </div>
  );
}

// ── Machines ──────────────────────────────────────────────────────────────────────────────────

export type LocalMachinesProps = {
  status: HostlessStatus;
  view: GroupView;
  thisId: string;
  thisName: string;
  fleet: HostlessFleetRead;
  fetchFn?: FetchLike;
  onRetryFleet: () => void;
  onOpenMachine: (id: string) => void;
  onOpenAddMachine: () => void;
  onOpenProposals?: () => void;
  onOpenRecovery?: () => void;
  onOpenGroupPanel?: () => void;
  onChanged: () => void;
};

type ActionNotice = {
  message: string;
  showProposals?: boolean;
  showRecovery?: boolean;
};

type ActionError = {
  message: string;
  retry?: () => void;
  showProposals?: boolean;
  showRecovery?: boolean;
};

function removeWarning(machine: MachineRow, status: HostlessStatus): string {
  const target = machine.name || formatShortId(machine.id);
  if (machine.role === "admin") {
    const admins = status.admins.length;
    const clause =
      admins <= 2
        ? "needs co-signatures; with only one or two admins it needs anchor recovery"
        : "needs co-signatures from a quorum of admins";
    return `Removing admin ${target} advances the token epoch: existing fleet tokens must be re-minted, and the change ${clause}. ${target} keeps local data; re-joining needs a fresh invite from an admin.`;
  }
  return `Removing ${target} tombstones the fleet tokens scoped to it. ${target} keeps local data; re-joining needs a fresh invite from an admin.`;
}

export function LocalMachines({
  status,
  view,
  thisId,
  thisName,
  fleet,
  fetchFn,
  onRetryFleet,
  onOpenMachine,
  onOpenAddMachine,
  onOpenProposals,
  onOpenRecovery,
  onOpenGroupPanel,
  onChanged
}: LocalMachinesProps) {
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);
  const [syncing, setSyncing] = useState(false);
  const [syncFailure, setSyncFailure] = useState<HostlessFailure | null>(null);
  const [confirmingRemove, setConfirmingRemove] = useState<string | null>(null);
  const [confirmingPromote, setConfirmingPromote] = useState<string | null>(null);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [actionError, setActionError] = useState<ActionError | null>(null);
  const [actionNotice, setActionNotice] = useState<ActionNotice | null>(null);

  const fleetValue = fleet !== null && fleet.kind === "ok" ? fleet.value : null;
  const machineRows = useMemo(() => mergeMachines(status, fleetValue, thisId), [status, fleetValue, thisId]);

  const reloadFleet = useCallback(async () => {
    if (syncing) return;
    setSyncing(true);
    setSyncFailure(null);
    const result = await syncGroup(SYNC_WAIT_MS, fetchFn);
    if (!alive.current) return;
    setSyncing(false);
    if (result.kind !== "ok") setSyncFailure(result);
    onRetryFleet();
  }, [alive, fetchFn, onRetryFleet, syncing]);

  const remove = async (machine: MachineRow) => {
    if (busyId !== null) return;
    setBusyId(machine.id);
    setActionError(null);
    setActionNotice(null);
    const result = await removeMachine(machine.id, fetchFn);
    if (!alive.current) return;
    setBusyId(null);
    if (result.kind === "ok") {
      const outcome = actionOutcome(result);
      const target = machine.name || formatShortId(machine.id);
      setActionNotice({
        message:
          outcome === "pending"
            ? `Removal proposed for ${target}; it applies after the required co-signatures and acceptance. Track it under Admin changes.`
            : outcome === "pending_sync"
              ? `Removal applied here for ${target}, pending sync; other machines enforce it as they sync.`
              : `Removal applied here for ${target}. Other machines enforce it as they sync; tokens scoped to it are tombstoned.`,
        showProposals: outcome === "pending"
      });
      setConfirmingRemove(null);
      onChanged();
      return;
    }
    setActionError({
      message: actionRefusalSentence(result, "remove this machine"),
      retry: () => void remove(machine),
      showRecovery: isRecoveryFailure(result),
      showProposals: isProposalFailure(result)
    });
  };

  const promote = async (machine: MachineRow) => {
    if (busyId !== null) return;
    setBusyId(machine.id);
    setActionError(null);
    setActionNotice(null);
    const result = await promoteMember(machine.id, {}, fetchFn);
    if (!alive.current) return;
    setBusyId(null);
    if (result.kind === "ok") {
      const target = machine.name || formatShortId(machine.id);
      setActionNotice({
        message: `Promotion proposed for ${target}; it applies after the required co-signatures and the target's acceptance. Track it under Admin changes.`,
        showProposals: true
      });
      setConfirmingPromote(null);
      onChanged();
      return;
    }
    setActionError({
      message: actionRefusalSentence(result, "promote this member to admin"),
      retry: () => void promote(machine),
      showRecovery: isRecoveryFailure(result),
      showProposals: isProposalFailure(result)
    });
  };

  if (!view.canReadFleet) {
    return <FleetLocalOnly page="machines" status={status} view={view} />;
  }

  const groupName = view.groupName ?? status.group?.name ?? "group";
  const adminPaused = view.adminConflict !== null || view.recoveryNeeded;
  const partial =
    fleetValue !== null &&
    (fleetValue.partial || fleetValue.unreachable.length > 0 || fleetValue.machines.some((m) => m.presence !== "online" && m.error !== null));
  const unreachableNames =
    fleetValue !== null
      ? fleetValue.unreachable.length > 0
        ? fleetValue.unreachable.map((u) => `${u.name || formatShortId(u.id)}${u.error ? ` (${u.error})` : ""}`)
        : fleetValue.machines
            .filter((m) => m.presence !== "online" && m.error !== null)
            .map((m) => `${m.name || formatShortId(m.id)}${m.error ? ` (${m.error})` : ""}`)
      : [];

  return (
    <div className="lf-stack" data-lf-fleet-page="machines">
      <section className="lf-card" aria-labelledby="lf-machines-list">
        <header className="lf-card-head">
          <h2 id="lf-machines-list">Machines in group &ldquo;{groupName}&rdquo;</h2>
          <div className="lf-actions-row">
            <button
              type="button"
              className="lf-btn lf-btn-small"
              data-lf-machines-refresh="true"
              disabled={syncing}
              onClick={() => void reloadFleet()}
            >
              {syncing ? "Refreshing…" : "Refresh"}
            </button>
            <button
              type="button"
              className="lf-btn lf-btn-primary lf-btn-small"
              data-lf-machines-invite="true"
              disabled={!view.isAdmin || adminPaused}
              title={
                !view.isAdmin
                  ? "Only a group admin can invite machines."
                  : adminPaused
                    ? "Admin changes are paused until an anchor-signed recovery change is imported."
                    : undefined
              }
              onClick={onOpenAddMachine}
            >
              Invite a machine
            </button>
          </div>
        </header>
        <p className="lf-muted" data-lf-machines-advisory="true">
          Members come from this machine&rsquo;s canonical group state. Presence, last seen and observed are as
          seen by this machine: its own mesh observation, advisory only, never an authority and never a global
          online count.
        </p>
        {syncFailure !== null && (
          <GroupError message={syncFailureSentence(syncFailure)} onRetry={() => void reloadFleet()} />
        )}
        {fleet === null && (
          <p className="lf-muted" role="status" data-lf-machines-fleet-loading="true">
            Reading presence as seen by this machine…
          </p>
        )}
        {fleet !== null && (fleet.kind === "failed" || fleet.kind === "unavailable") && (
          <FailureNotice kind="fleet" failure={fleet} onRetry={() => void reloadFleet()} />
        )}
        {fleetValue !== null && partial && (
          <p className="lf-warning" role="status" data-lf-fleet-partial="true">
            {unreachableNames.length > 0
              ? `Some peers could not be observed: ${unreachableNames.join(", ")}. `
              : "Some peer observations failed. "}
            Presence may be incomplete
            {fleetValue.observedMs !== null ? ` · observed ${absoluteTime(fleetValue.observedMs)}` : ""}.
          </p>
        )}
        {fleetValue !== null && !partial && fleetValue.observedMs !== null && (
          <p className="lf-muted" data-lf-fleet-observed="true">
            Observed {absoluteTime(fleetValue.observedMs)}.
          </p>
        )}

        {actionError !== null && (
          <div className="lf-stack">
            <GroupError message={actionError.message} onRetry={actionError.retry} slot="fleet" />
            {(actionError.showRecovery || actionError.showProposals) && (
              <div className="lf-actions-row">
                {actionError.showRecovery && onOpenRecovery && (
                  <button type="button" className="lf-btn lf-btn-small" onClick={onOpenRecovery}>
                    Open Recovery
                  </button>
                )}
                {actionError.showProposals && onOpenProposals && (
                  <button type="button" className="lf-btn lf-btn-small" onClick={onOpenProposals}>
                    Review admin changes
                  </button>
                )}
              </div>
            )}
          </div>
        )}
        {actionNotice !== null && (
          <div className="lf-stack">
            <p className="lf-notice" role="status" data-lf-machines-notice="true">{actionNotice.message}</p>
            {actionNotice.showProposals && onOpenProposals && (
              <div className="lf-actions-row">
                <button type="button" className="lf-btn lf-btn-small" onClick={onOpenProposals}>
                  Review admin changes
                </button>
              </div>
            )}
            {actionNotice.showRecovery && onOpenRecovery && (
              <div className="lf-actions-row">
                <button type="button" className="lf-btn lf-btn-small" onClick={onOpenRecovery}>
                  Open Recovery
                </button>
              </div>
            )}
          </div>
        )}

        {adminPaused && (
          <p className="lf-warning" data-lf-machines-paused="true">
            Admin changes are paused until an anchor-signed recovery change is imported under Recovery;
            promote and remove are disabled. Local machine tabs still work.
          </p>
        )}

        {machineRows.length === 0 ? (
          <p className="lf-muted" data-lf-machines-empty="true">
            No machines in this group yet. Use Invite a machine to create a one-time invite link for an admin.
          </p>
        ) : (
          <table className="lf-table">
            <caption className="sr-only">Machines in this group, presence as seen by this machine</caption>
            <thead>
              <tr>
                <th scope="col">Machine</th>
                <th scope="col">Presence · this machine</th>
                <th scope="col">Last seen</th>
                <th scope="col">Observed</th>
                <th scope="col">Version</th>
                <th scope="col">Role</th>
                <th scope="col">Actions</th>
              </tr>
            </thead>
            <tbody>
              {machineRows.map((machine) => {
                const isThis = machine.isSelf;
                const confirmingThis = confirmingRemove === machine.id;
                const promotingThis = confirmingPromote === machine.id;
                const busy = busyId === machine.id;
                const canPromote = !isThis && view.isAdmin && machine.role !== "admin" && !adminPaused;
                return (
                  <tr
                    key={machine.id}
                    data-lf-machine-row={machine.id}
                    data-lf-machine-presence={machine.presence}
                    data-lf-machine-self={isThis ? "true" : undefined}
                  >
                    <th scope="row">
                      <span className="lf-machine-name">{machine.name}</span>
                      {isThis && <span className="lf-tag">this machine</span>}
                      <span className="lf-muted lf-id">{formatShortId(machine.id)}</span>
                    </th>
                    <td>
                      <PresencePill presence={machine.presence} />
                      {machine.error !== null && (
                        <span className="lf-muted lf-id" data-lf-machine-error="true"> · {machine.error}</span>
                      )}
                    </td>
                    <td data-lf-machine-last-seen="true">{lastSeenText(machine.lastSeenMs)}</td>
                    <td data-lf-machine-observed="true">{observedText(machine.observedMs)}</td>
                    <td>{machine.version ?? "unknown"}</td>
                    <td>{roleLabel(machine.role)}</td>
                    <td>
                      <div className="lf-row-actions">
                        <button
                          type="button"
                          className="lf-btn lf-btn-small"
                          data-lf-machine-open={machine.id}
                          onClick={() => onOpenMachine(machine.id)}
                        >
                          Open
                        </button>
                        {!isThis && !view.isAdmin && (
                          <span
                            className="lf-muted lf-gated"
                            title="Only a group admin can promote or remove machines."
                            data-lf-machine-admin-only="true"
                          >
                            Admin only
                          </span>
                        )}
                        {canPromote &&
                          (promotingThis ? (
                            <>
                              <button
                                type="button"
                                className="lf-btn lf-btn-danger lf-btn-small"
                                data-lf-promote-confirm="true"
                                disabled={busy}
                                onClick={() => void promote(machine)}
                              >
                                {busy ? "Promoting…" : "Confirm promote"}
                              </button>
                              <button type="button" className="lf-btn lf-btn-small" onClick={() => setConfirmingPromote(null)}>
                                Cancel
                              </button>
                            </>
                          ) : (
                            <button
                              type="button"
                              className="lf-btn lf-btn-small"
                              data-lf-machine-promote={machine.id}
                              disabled={busyId !== null}
                              onClick={() => {
                                setConfirmingPromote(machine.id);
                                setConfirmingRemove(null);
                                setActionError(null);
                                setActionNotice(null);
                              }}
                            >
                              Promote
                            </button>
                          ))}
                        {isThis ? (
                          onOpenGroupPanel ? (
                            <button
                              type="button"
                              className="lf-btn lf-btn-small"
                              data-lf-self-leave="true"
                              onClick={onOpenGroupPanel}
                            >
                              Leave in group panel
                            </button>
                          ) : (
                            <span className="lf-muted lf-gated" data-lf-self-leave="true">
                              Leave in group panel
                            </span>
                          )
                        ) : confirmingThis ? (
                          <>
                            <button
                              type="button"
                              className="lf-btn lf-btn-danger lf-btn-small"
                              data-lf-remove-confirm="true"
                              disabled={busy}
                              onClick={() => void remove(machine)}
                            >
                              {busy ? "Removing…" : "Confirm remove"}
                            </button>
                            <button type="button" className="lf-btn lf-btn-small" onClick={() => setConfirmingRemove(null)}>
                              Cancel
                            </button>
                          </>
                        ) : (
                          <button
                            type="button"
                            className="lf-btn lf-btn-small"
                            data-lf-machine-remove={machine.id}
                            disabled={!view.isAdmin || busyId !== null || adminPaused}
                            title={
                              !view.isAdmin
                                ? "Only a group admin can remove a machine."
                                : adminPaused
                                  ? "Admin changes are paused until an anchor-signed recovery change is imported."
                                  : undefined
                            }
                            onClick={() => {
                              setConfirmingRemove(machine.id);
                              setConfirmingPromote(null);
                              setActionError(null);
                              setActionNotice(null);
                            }}
                          >
                            Remove
                          </button>
                        )}
                      </div>
                      {confirmingThis && (
                        <p className="lf-warning" data-lf-remove-warning="true">{removeWarning(machine, status)}</p>
                      )}
                      {promotingThis && (
                        <p className="lf-muted" data-lf-promote-warning="true">
                          {machine.name || formatShortId(machine.id)} will be proposed as an admin; the change
                          applies after the required co-signatures and the target&rsquo;s acceptance.
                        </p>
                      )}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        )}

        {view.outOfSync && status.sync.pendingOps > 0 && (
          <p className="lf-warning" data-lf-removal-pending="true">
            A removal or leave applied here is enforced by other machines as they sync; tokens scoped to a
            removed machine stay pending until that removal merges.
          </p>
        )}
        {!view.isAdmin && (
          <p className="lf-gated-note" data-lf-machines-gated="true">
            Only a group admin can invite or remove machines and promote members. Admin changes are proposed
            and approved together by the group&rsquo;s admins; an admin can promote a member from this page.
          </p>
        )}
        <p className="lf-muted" data-lf-machines-footnote="true">
          To remove this machine ({thisName}), use Leave in the group panel. A removed machine keeps its local
          data and is local-only; re-joining needs a fresh invite from an admin.
        </p>
      </section>
    </div>
  );
}

// ── Activity ──────────────────────────────────────────────────────────────────────────────────

export type LocalActivityProps = {
  status: HostlessStatus;
  thisId: string;
  thisName: string;
  fleet: HostlessFleetRead;
  fetchFn?: FetchLike;
  /** Reload the shell's status and fleet after a manual refresh; the audit read is owned here. */
  onRefresh: () => void;
  view?: GroupView;
  onOpenMachine?: (id: string) => void;
};

type StripMember = {
  id: string;
  name: string;
  reachable: boolean;
  rows: number | null;
  observedMs: number | null;
  error: string | null;
};

/** Per-row slice-3 extras (epoch, refusal kind): optional on the row and rendered when present. */
export function rowEpoch(row: HostlessAuditRow): number | null {
  const raw: unknown = row.epoch;
  return typeof raw === "number" && Number.isFinite(raw) ? raw : null;
}

export function rowRefusalKind(row: HostlessAuditRow): string | null {
  const raw: unknown = row.refusalKind ?? (row as HostlessAuditRow & { refusal_kind?: unknown }).refusal_kind;
  return typeof raw === "string" && raw.trim() !== "" ? raw.trim() : null;
}

function isFailedOutcome(row: HostlessAuditRow): boolean {
  return (
    row.outcome === "sent_unacked" ||
    row.outcome === "refused" ||
    row.outcome === "error" ||
    (row.status !== null && row.status >= 400)
  );
}

function traceScore(row: HostlessAuditRow): number {
  let score = 0;
  if (row.outcome !== "sent_unacked") score += 16;
  if (row.deviceId !== "" && row.deviceId === row.targetDeviceId) score += 8;
  if (row.status !== null) score += 4;
  if (row.durationMs !== null) score += 2;
  if (row.sessionId !== null || row.txnId !== null) score += 1;
  if (row.credentialKind !== null || row.credentialId !== "") score += 1;
  return score;
}

/** Collapse one trace group into its authoritative row: the target row wins; caller outbound data fills gaps. */
function mergeTraceGroup(rows: HostlessAuditRow[]): HostlessAuditRow {
  if (rows.length === 1) return rows[0]!;
  const unacked = rows.filter((row) => row.outcome === "sent_unacked");
  const authoritative = rows.filter((row) => row.outcome !== "sent_unacked");
  const targetRows = authoritative.filter(
    (row) => row.targetDeviceId !== null && row.deviceId !== "" && row.deviceId === row.targetDeviceId
  );
  const pool = targetRows.length > 0 ? targetRows : authoritative.length > 0 ? authoritative : rows;
  const best = [...pool].sort((a, b) => traceScore(b) - traceScore(a))[0]!;
  const outbound = unacked[0] ?? null;
  const callerRow =
    rows.find(
      (row) =>
        (row.callerDeviceId !== null || row.caller !== "") &&
        row.callerDeviceId !== best.callerDeviceId &&
        row.callerDeviceId !== null
    ) ?? null;
  return {
    ...best,
    caller: best.caller || outbound?.caller || callerRow?.caller || "",
    callerDeviceId: best.callerDeviceId ?? outbound?.callerDeviceId ?? callerRow?.callerDeviceId ?? null,
    targetDeviceId: best.targetDeviceId ?? outbound?.targetDeviceId ?? outbound?.deviceId ?? null,
    trace: best.trace ?? outbound?.trace ?? null,
    tsMs: best.tsMs ?? outbound?.tsMs ?? callerRow?.tsMs ?? null
  };
}

/**
 * Collapse caller/target rows of one call by trace (target row authoritative; `sent_unacked` kept when
 * the target never acknowledged). Rows without a trace are de-duplicated by an exact key.
 */
export function mergeAuditRows(lines: readonly HostlessAuditRow[]): HostlessAuditRow[] {
  const sorted = [...lines].sort((a, b) => (b.tsMs ?? 0) - (a.tsMs ?? 0));
  const traceGroups = new Map<string, HostlessAuditRow[]>();
  const plain: HostlessAuditRow[] = [];
  const seen = new Set<string>();
  for (const row of sorted) {
    const trace = (row.trace ?? "").trim();
    if (trace !== "") {
      const existing = traceGroups.get(trace);
      if (existing) existing.push(row);
      else traceGroups.set(trace, [row]);
      continue;
    }
    const key = [
      row.tsMs ?? "",
      row.tool,
      row.callerDeviceId ?? "",
      row.targetDeviceId ?? row.deviceId,
      row.credentialId,
      row.outcome,
      row.status ?? "",
      row.sentence
    ].join("|");
    if (seen.has(key)) continue;
    seen.add(key);
    plain.push(row);
  }
  const merged: HostlessAuditRow[] = [];
  for (const group of traceGroups.values()) merged.push(mergeTraceGroup(group));
  for (const row of plain) merged.push(row);
  merged.sort((a, b) => (b.tsMs ?? 0) - (a.tsMs ?? 0));
  return merged;
}

function credentialKindLabel(kind: string | null): string {
  if (kind === null || kind === "") return "credential";
  if (kind === "page_grant") return "page grant";
  if (kind === "fleet_token") return "fleet token";
  return kind;
}

export function LocalActivity({
  status,
  thisId,
  thisName,
  fleet,
  fetchFn,
  onRefresh,
  view,
  onOpenMachine
}: LocalActivityProps) {
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);
  const [audit, setAudit] = useState<HostlessRead<HostlessAudit> | null>(null);
  const [loading, setLoading] = useState(true);
  const [syncing, setSyncing] = useState(false);
  const [syncFailure, setSyncFailure] = useState<HostlessFailure | null>(null);
  const [reloadTick, setReloadTick] = useState(0);
  const [outcomeFilter, setOutcomeFilter] = useState<"all" | "failed">("all");
  const [targetFilter, setTargetFilter] = useState("all");
  const canReadAudit = view !== undefined ? view.canReadFleet : status.joined && !status.removed && !status.left;

  // One bounded read when Activity is open or the operator asks for a refresh; no polling timer.
  useEffect(() => {
    if (!canReadAudit) {
      setAudit(null);
      setLoading(false);
      return;
    }
    let live = true;
    setLoading(true);
    void readHostlessAudit(AUDIT_PAGE_LIMIT, fetchFn).then((result) => {
      if (!live) return;
      setAudit(result);
      setLoading(false);
    });
    return () => {
      live = false;
    };
  }, [canReadAudit, fetchFn, reloadTick]);

  const refresh = useCallback(async () => {
    if (syncing) return;
    setSyncing(true);
    setSyncFailure(null);
    const result = await syncGroup(SYNC_WAIT_MS, fetchFn);
    if (!alive.current) return;
    setSyncing(false);
    if (result.kind !== "ok") setSyncFailure(result);
    onRefresh();
    setReloadTick((value) => value + 1);
  }, [alive, fetchFn, onRefresh, syncing]);

  const derivedView = useMemo(() => view ?? deriveGroupView(status), [view, status]);
  const fleetValue = fleet !== null && fleet.kind === "ok" ? fleet.value : null;
  const names = useMemo(() => machineNameMap(status, fleetValue), [status, fleetValue]);
  const auditData = audit !== null && audit.kind === "ok" ? audit.value : null;
  const merged = useMemo(
    () => mergeAuditRows((auditData?.lines ?? []).filter((row) => row.scope === "" || row.scope === "group")),
    [auditData]
  );
  const visible = useMemo(
    () =>
      merged.filter((row) => {
        if (outcomeFilter === "failed" && !isFailedOutcome(row)) return false;
        if (targetFilter !== "all") {
          const target = row.targetDeviceId ?? row.deviceId;
          if (target !== targetFilter) return false;
        }
        return true;
      }),
    [merged, outcomeFilter, targetFilter]
  );
  const stripMembers = useMemo<StripMember[]>(() => {
    if (auditData === null) return [];
    if (auditData.members.length > 0) {
      return auditData.members.map((member) => ({
        id: member.id,
        name: member.name || formatShortId(member.id),
        reachable: member.reachable,
        rows: member.rows,
        observedMs: member.observedMs,
        error: member.error
      }));
    }
    return auditData.unreachable.map((entry) => ({
      id: entry.id,
      name: entry.name || formatShortId(entry.id),
      reachable: false,
      rows: null,
      observedMs: entry.observedMs,
      error: entry.error
    }));
  }, [auditData]);
  const peerMembers = stripMembers.filter((member) => member.id !== thisId);
  const noPeerReachable = peerMembers.length > 0 && peerMembers.every((member) => !member.reachable);
  const emptyState: "no-peers" | "no-calls" | "filters" | null =
    merged.length === 0 ? (noPeerReachable ? "no-peers" : "no-calls") : visible.length === 0 ? "filters" : null;

  if (!derivedView.canReadFleet) {
    return <FleetLocalOnly page="activity" status={status} view={derivedView} />;
  }

  const groupName = derivedView.groupName ?? status.group?.name ?? "group";
  const unavailableNames =
    auditData !== null
      ? auditData.unreachable.length > 0
        ? auditData.unreachable.map((entry) => `${entry.name || formatShortId(entry.id)}${entry.error ? ` (${entry.error})` : ""}`)
        : auditData.members
            .filter((member) => !member.reachable)
            .map((member) => `${member.name || formatShortId(member.id)}${member.error ? ` (${member.error})` : ""}`)
      : [];
  const partial = auditData !== null && (auditData.partial || unavailableNames.length > 0);
  const stale =
    status.sync.state !== "fresh" ||
    status.sync.pendingOps > 0 ||
    status.sync.adminConflict !== null ||
    status.recovery.needed;
  const now = Date.now();
  const auditUnavailableCode = audit !== null && audit.kind === "unavailable" ? audit.code : null;

  return (
    <div className="lf-stack" data-lf-fleet-page="activity">
      <section className="lf-card" aria-labelledby="lf-activity-list">
        <header className="lf-card-head">
          <h2 id="lf-activity-list">Group activity</h2>
          <div className="lf-actions-row">
            <label className="lf-field-inline">
              <span>Outcome</span>
              <select
                aria-label="Outcome filter"
                data-lf-audit-outcome-filter="true"
                value={outcomeFilter}
                onChange={(event) => setOutcomeFilter(event.target.value as "all" | "failed")}
              >
                <option value="all">All outcomes</option>
                <option value="failed">Failed only</option>
              </select>
            </label>
            <label className="lf-field-inline">
              <span>Target</span>
              <select
                aria-label="Target machine filter"
                data-lf-audit-target-filter="true"
                value={targetFilter}
                onChange={(event) => setTargetFilter(event.target.value)}
              >
                <option value="all">All targets</option>
                {status.members.map((member) => (
                  <option key={member.id} value={member.id}>
                    {member.name || formatShortId(member.id)}
                  </option>
                ))}
              </select>
            </label>
            <button
              type="button"
              className="lf-btn lf-btn-small"
              data-lf-audit-refresh="true"
              disabled={syncing || loading}
              onClick={() => void refresh()}
            >
              {syncing || loading ? "Refreshing…" : "Refresh"}
            </button>
          </div>
        </header>
        <p className="lf-muted" data-lf-audit-advisory="true">
          Group activity from reachable machines — not a complete record. Local-only history stays on this
          machine ({thisName}); rows are group-scope calls only.
        </p>
        {auditData !== null && (
          <p className="lf-muted" data-lf-audit-observed="true">
            Group &ldquo;{groupName}&rdquo; · token epoch {status.tokenEpoch ?? "—"} · observed{" "}
            {absoluteTime(auditData.observedMs)} · newest {auditData.window.limit ?? AUDIT_PAGE_LIMIT} rows per
            machine and page; older rows may have been pruned.
          </p>
        )}
        {syncFailure !== null && (
          <GroupError message={syncFailureSentence(syncFailure)} onRetry={() => void refresh()} />
        )}
        {auditData === null && loading && (
          <p className="lf-muted" role="status" data-lf-audit-loading="true">
            Reading group activity from reachable machines…
          </p>
        )}
        {auditData === null && !loading && audit !== null && audit.kind !== "ok" && (
          <div
            data-lf-audit-unavailable={
              audit.kind === "unavailable" ? (auditUnavailableCode === "audit_not_available" ? "audit_not_available" : "true") : undefined
            }
            data-lf-audit-failed={audit.kind === "failed" ? "true" : undefined}
          >
            <FailureNotice kind="audit" failure={audit} onRetry={() => void refresh()} />
          </div>
        )}
        {auditData !== null && (
          <>
            {loading && (
              <p className="lf-muted" role="status" data-lf-audit-refreshing="true">
                Refreshing group activity…
              </p>
            )}
            {stale && (
              <p className="lf-warning" data-lf-audit-stale="true">
                This machine has not merged the latest group state; rows and peer availability may be
                incomplete until it syncs
                {status.sync.lastSyncedMs !== null
                  ? ` (last merged ${clockTime(status.sync.lastSyncedMs)} · ${exactMoment(status.sync.lastSyncedMs)})`
                  : ""}
                .
              </p>
            )}
            {partial && (
              <p className="lf-warning" role="status" data-lf-audit-partial="true">
                From reachable machines only — not a complete record.
                {unavailableNames.length > 0 ? ` Unreachable: ${unavailableNames.join(", ")}.` : ""}
                {auditData.observedMs !== null ? ` Observed ${absoluteTime(auditData.observedMs)}.` : ""}
              </p>
            )}
            {stripMembers.length > 0 && (
              <div className="lf-stack" data-lf-audit-members="true" role="group" aria-label="Per-machine availability">
                <span className="lf-label">Machines read</span>
                <ul className="lf-activity-list">
                  {stripMembers.map((member) => (
                    <li
                      key={member.id}
                      data-lf-audit-member={member.id}
                      data-lf-audit-member-reachable={member.reachable ? "true" : "false"}
                    >
                      <span className="lf-activity-machine">{member.name}</span>
                      <span className={"lf-pill " + (member.reachable ? "lf-pill-ok" : "lf-pill-warn")}>
                        {member.reachable ? "Reachable" : "Unreachable"}
                      </span>
                      <span className="lf-muted">
                        {member.rows !== null ? `${member.rows} row${member.rows === 1 ? "" : "s"}` : "rows unknown"}
                        {member.error !== null ? ` · ${member.error}` : ""}
                        {member.observedMs !== null ? ` · observed ${clockTime(member.observedMs)}` : ""}
                      </span>
                    </li>
                  ))}
                </ul>
              </div>
            )}
            {emptyState !== null ? (
              <p className="lf-muted" data-lf-audit-empty={emptyState}>
                {emptyState === "no-peers"
                  ? "No peers reachable to read activity from. This machine has no group-scope calls of its own to show."
                  : emptyState === "no-calls"
                    ? "No group calls yet. Calls between machines in this group appear here once they are made."
                    : "No calls match these filters."}
              </p>
            ) : (
              <>
                <table className="lf-table">
                  <caption className="sr-only">Group-scope activity merged by trace</caption>
                  <thead>
                    <tr>
                      <th scope="col">Time</th>
                      <th scope="col">Tool</th>
                      <th scope="col">Caller → target</th>
                      <th scope="col">Credential</th>
                      <th scope="col">Session / txn</th>
                      <th scope="col">Duration</th>
                      <th scope="col">Outcome</th>
                      <th scope="col">Result</th>
                    </tr>
                  </thead>
                  <tbody>
                    {visible.slice(0, AUDIT_PAGE_LIMIT).map((row, index) => {
                      const sentUnacked = row.outcome === "sent_unacked";
                      const failed = isFailedOutcome(row);
                      const targetId = row.targetDeviceId ?? row.deviceId;
                      const callerName = nameFor(row.callerDeviceId, names);
                      const targetName = nameFor(targetId, names);
                      const callerText = callerName || row.caller || "unknown caller";
                      const targetText = targetName || "group";
                      const credentialId = row.credentialId || row.tokenId;
                      const refusal = rowRefusalKind(row);
                      const epoch = rowEpoch(row);
                      return (
                        <tr
                          key={`${row.trace ?? "no-trace"}-${row.tsMs ?? "no-ts"}-${index}`}
                          data-lf-activity-row={row.trace ?? ""}
                          data-lf-audit-outcome={row.outcome}
                          data-lf-audit-sent-unacked={sentUnacked ? "true" : undefined}
                        >
                          <td>
                            {row.tsMs !== null ? (
                              <time dateTime={new Date(row.tsMs).toISOString()} title={exactMoment(row.tsMs)}>
                                {lineTimeLabel(row.tsMs, now)}
                              </time>
                            ) : (
                              "—"
                            )}
                          </td>
                          <td>
                            <code className="lf-tool">{row.tool || row.kind || "call"}</code>
                            {row.kind !== "" && row.kind !== "call" && (
                              <span className="lf-muted lf-id"> · {row.kind}</span>
                            )}
                          </td>
                          <td>
                            <span className="lf-activity-machine" data-lf-audit-caller="true" title={row.caller || undefined}>
                              {callerText}
                            </span>
                            {" → "}
                            <span className="lf-activity-machine" data-lf-audit-target="true" title={targetId || undefined}>
                              {targetText}
                            </span>
                            {onOpenMachine !== undefined && targetId !== "" && (
                              <button
                                type="button"
                                className="lf-btn lf-btn-small"
                                data-lf-audit-open-machine={targetId}
                                onClick={() => onOpenMachine(targetId)}
                              >
                                Open
                              </button>
                            )}
                          </td>
                          <td data-lf-audit-credential={credentialId}>
                            <span className="lf-tag">{credentialKindLabel(row.credentialKind)}</span>
                            {credentialId !== "" && (
                              <span className="lf-muted lf-id"> {formatShortId(credentialId)}</span>
                            )}
                          </td>
                          <td>
                            {row.sessionId !== null ? (
                              <span className="lf-id" data-lf-audit-session="true">session {formatShortId(row.sessionId)}</span>
                            ) : null}
                            {row.sessionId !== null && row.txnId !== null ? " · " : null}
                            {row.txnId !== null ? (
                              <span className="lf-id" data-lf-audit-txn="true">txn {formatShortId(row.txnId)}</span>
                            ) : null}
                            {row.sessionId === null && row.txnId === null ? <span className="lf-muted">—</span> : null}
                          </td>
                          <td data-lf-audit-duration="true">{row.durationMs !== null ? `${row.durationMs} ms` : "—"}</td>
                          <td>
                            <span
                              className={"lf-status-code" + (failed ? " is-failed" : "")}
                              data-lf-audit-status={row.status !== null ? String(row.status) : ""}
                            >
                              {sentUnacked
                                ? "sent, unacknowledged"
                                : `${row.outcome || "unknown"}${row.status !== null ? ` · ${row.status}` : ""}`}
                            </span>
                          </td>
                          <td className="lf-result-cell">
                            {refusal !== null && (
                              <>
                                <span className="lf-tag" data-lf-audit-refusal={refusal}>refusal: {refusal}</span>{" "}
                              </>
                            )}
                            {row.sentence}
                            {epoch !== null && (
                              <span className="lf-muted lf-id" data-lf-audit-epoch={String(epoch)}> · epoch {epoch}</span>
                            )}
                            {row.trace !== null && row.trace !== "" && (
                              <span className="lf-muted lf-id" data-lf-audit-trace="true">
                                {" "}· trace {formatShortId(row.trace)}
                              </span>
                            )}
                          </td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
                <p className="lf-muted" data-lf-audit-window="true">
                  Showing {Math.min(visible.length, AUDIT_PAGE_LIMIT)} of {merged.length} group-scope call
                  {merged.length === 1 ? "" : "s"}; the page reads at most {AUDIT_PAGE_LIMIT} rows per machine
                  and never polls in the background.
                </p>
              </>
            )}
          </>
        )}
      </section>
    </div>
  );
}

// ── Access ────────────────────────────────────────────────────────────────────────────────────

export type LocalAccessProps = {
  status: HostlessStatus;
  view: GroupView;
  thisId: string;
  thisName: string;
  localEndpoint: string;
  tokenFile?: string | null;
  tokenCommand?: string | null;
  groupEndpoint: string;
  fetchFn?: FetchLike;
  onChanged: () => void;
  onOpenGroupPanel: () => void;
  onOpenRecovery?: () => void;
  onOpenActivity?: () => void;
};

type CreatedToken = {
  token: string;
  name: string;
  deviceIds: string[];
  pendingSync: boolean;
};

type TokenActionError = {
  message: string;
  retry?: () => void;
  showRecovery?: boolean;
  showProposals?: boolean;
};

function tokenExpiryText(token: HostlessToken): string {
  if (token.expiresMs === null) return "Never";
  return `${clockTime(token.expiresMs)} · ${exactMoment(token.expiresMs)}`;
}

function isTokenExpired(token: HostlessToken): boolean {
  return token.expiresMs !== null && token.expiresMs <= Date.now();
}

export function LocalAccess({
  status,
  view,
  thisId,
  thisName,
  localEndpoint,
  tokenFile,
  tokenCommand,
  groupEndpoint,
  fetchFn,
  onChanged,
  onOpenGroupPanel,
  onOpenRecovery,
  onOpenActivity
}: LocalAccessProps) {
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);
  const [tokens, setTokens] = useState<HostlessRead<HostlessTokens> | null>(null);
  const [tokensLoading, setTokensLoading] = useState(false);
  const [epoch, setEpoch] = useState<HostlessEpoch | null>(null);
  const [epochFailure, setEpochFailure] = useState<HostlessFailure | null>(null);
  const [epochLoading, setEpochLoading] = useState(false);
  const [reloadTick, setReloadTick] = useState(0);
  const [name, setName] = useState("");
  const [selected, setSelected] = useState<string[]>([]);
  const [allowDestructive, setAllowDestructive] = useState(false);
  const [expiry, setExpiry] = useState("");
  const [minting, setMinting] = useState(false);
  const [created, setCreated] = useState<CreatedToken | null>(null);
  const [actionError, setActionError] = useState<TokenActionError | null>(null);
  const [actionNotice, setActionNotice] = useState<{ message: string } | null>(null);
  const [revoking, setRevoking] = useState<string | null>(null);
  const [confirmRevoke, setConfirmRevoke] = useState<string | null>(null);

  const hasStatusEpochFacts = status.tokenEpoch !== null || status.anchor.configured || status.migration !== null;

  // Tokens are admin-only. A member issues no token read at all; an admin whose role changed on the
  // server gets the named 403 gate instead of a broken table.
  useEffect(() => {
    if (!view.isAdmin || !view.canReadFleet) {
      setTokens(null);
      setTokensLoading(false);
      return;
    }
    let live = true;
    setTokensLoading(true);
    void readHostlessTokens(fetchFn).then((result) => {
      if (!live) return;
      setTokens(result);
      setTokensLoading(false);
    });
    return () => {
      live = false;
    };
  }, [fetchFn, reloadTick, view.isAdmin, view.canReadFleet]);

  // The epoch compat alias is read only when the status carries no epoch/anchor/migration facts.
  useEffect(() => {
    if (!view.canReadFleet || hasStatusEpochFacts) {
      setEpoch(null);
      setEpochFailure(null);
      setEpochLoading(false);
      return;
    }
    let live = true;
    setEpochLoading(true);
    void readHostlessEpoch(fetchFn).then((result) => {
      if (!live) return;
      setEpochLoading(false);
      if (result.kind === "ok") {
        setEpoch(result.value);
        setEpochFailure(null);
      } else {
        setEpoch(null);
        setEpochFailure(result);
      }
    });
    return () => {
      live = false;
    };
  }, [fetchFn, reloadTick, view.canReadFleet, hasStatusEpochFacts]);

  // Keep only still-current members selected; never add a member the operator did not check.
  useEffect(() => {
    const valid = new Set(status.members.map((member) => member.id));
    setSelected((current) => {
      const next = current.filter((id) => valid.has(id));
      return next.length === current.length ? current : next;
    });
  }, [status.members]);

  const toggleDevice = (id: string, checked: boolean) => {
    setSelected((current) => {
      if (checked) return current.includes(id) ? current : [...current, id];
      return current.filter((value) => value !== id);
    });
    setActionError(null);
  };

  const submitMint = async () => {
    if (minting) return;
    const trimmedName = name.trim();
    const deviceIds = selected.filter((id) => status.members.some((member) => member.id === id));
    if (trimmedName === "") {
      setActionError({ message: "Enter a token name before minting." });
      return;
    }
    if (deviceIds.length === 0) {
      setActionError({
        message: "Choose at least one machine for this token; the all-machines scope is retired. Nothing was sent."
      });
      return;
    }
    setMinting(true);
    setActionError(null);
    setActionNotice(null);
    setCreated(null);
    const expiresInS = expiry === "" ? undefined : Number(expiry);
    const result = await mintFleetToken(
      {
        name: trimmedName,
        deviceIds,
        allowDestructive,
        ...(expiresInS !== undefined && Number.isFinite(expiresInS) ? { expiresInS } : {})
      },
      fetchFn
    );
    if (!alive.current) return;
    setMinting(false);
    if (result.kind === "ok") {
      const body = result.value as
        | {
            token?: unknown;
            token_record?: unknown;
            name?: unknown;
            state?: unknown;
            pending_sync?: unknown;
          }
        | null;
      const token = body !== null && typeof body.token === "string" ? body.token : "";
      const record =
        body !== null && body.token_record !== null && typeof body.token_record === "object"
          ? (body.token_record as { name?: unknown; device_ids?: unknown })
          : null;
      const recordName =
        record !== null && typeof record.name === "string" && record.name.trim() !== ""
          ? record.name
          : trimmedName;
      const recordIds =
        record !== null && Array.isArray(record.device_ids)
          ? record.device_ids.filter((value): value is string => typeof value === "string")
          : deviceIds;
      const pendingSync = body !== null && (body.pending_sync === true || body.state === "pending_sync");
      setCreated({ token, name: recordName, deviceIds: recordIds, pendingSync });
      setName("");
      setSelected([]);
      setAllowDestructive(false);
      setExpiry("");
      setReloadTick((value) => value + 1);
      onChanged();
      return;
    }
    setActionError({
      message: actionRefusalSentence(result, "mint a token"),
      retry: () => void submitMint(),
      showRecovery: isRecoveryFailure(result),
      showProposals: isProposalFailure(result)
    });
  };

  const revoke = async (token: HostlessToken) => {
    if (revoking !== null) return;
    setRevoking(token.id);
    setActionError(null);
    setActionNotice(null);
    const result = await revokeFleetToken(token.id, fetchFn);
    if (!alive.current) return;
    setRevoking(null);
    setConfirmRevoke(null);
    if (result.kind === "ok") {
      const body = result.value as { already?: unknown; state?: unknown; pending_sync?: unknown } | null;
      const already = body !== null && body.already === true;
      const pendingSync = body !== null && (body.pending_sync === true || body.state === "pending_sync");
      setActionNotice({
        message: already
          ? "That token was already revoked; it is gone from the active list."
          : pendingSync
            ? "Revocation is pending sync; it applies on other machines as they sync."
            : "Token revoked. AI clients using it stop working immediately."
      });
      setReloadTick((value) => value + 1);
      onChanged();
      return;
    }
    const gone = result.code === "no_such_token" || (result.kind === "failed" && result.status === 404);
    if (gone) {
      setActionNotice({ message: "That token is no longer in the group state; the list was refreshed." });
      setConfirmRevoke(null);
      setReloadTick((value) => value + 1);
      onChanged();
      return;
    }
    setActionError({
      message: actionRefusalSentence(result, "revoke this token"),
      retry: () => void revoke(token),
      showRecovery: isRecoveryFailure(result),
      showProposals: isProposalFailure(result)
    });
  };

  if (!view.canReadFleet) {
    return <FleetLocalOnly page="access" status={status} view={view} />;
  }

  const groupName = view.groupName ?? status.group?.name ?? "group";
  const tokenData = tokens !== null && tokens.kind === "ok" ? tokens.value : null;
  const roleRefused =
    tokens !== null && tokens.kind === "failed" && (tokens.status === 403 || tokens.code === "admin_required");
  const showTokenUi = view.isAdmin;
  const canMint = view.isAdmin && !roleRefused;
  const visibleTokens = tokenData !== null ? tokenData.tokens.filter((token) => token.kind !== "device") : [];
  const retiredTokens = tokenData !== null ? tokenData.tokens.filter((token) => token.kind === "device") : [];
  const names = useMemo(() => machineNameMap(status, null), [status]);
  const epochValue = status.tokenEpoch ?? epoch?.epoch ?? status.group?.epoch ?? null;
  const anchorConfigured = status.anchor.configured || epoch?.anchor.configured === true;
  const anchorValue = anchorConfigured
    ? status.anchor.configured
      ? view.anchorLabel
      : `Configured${epoch?.anchor.fingerprint ? ` · ${epoch.anchor.fingerprint}` : ""}`
    : view.anchorLabel;
  const generationValue = status.generation ?? epoch?.generation ?? null;
  const fenceValue = status.fenceId ?? epoch?.fenceId ?? null;
  const epochMigration = epoch?.migration ?? null;
  const hasMigration = status.migration !== null || epochMigration !== null;
  const migrationText =
    view.migrationNote ??
    (epochMigration !== null
      ? `Migrated from ${epochMigration.from ?? "a 2.2.0 host group"}${
          epochMigration.epoch !== null ? ` · epoch ${epochMigration.epoch}` : ""
        }${epochMigration.pilot ? " · pilot group" : ""}`
      : null);
  const tokenEpochMismatch =
    tokenData !== null &&
    tokenData.tokenEpoch !== null &&
    status.tokenEpoch !== null &&
    tokenData.tokenEpoch !== status.tokenEpoch;
  const confirmToken = confirmRevoke !== null ? visibleTokens.find((token) => token.id === confirmRevoke) ?? null : null;
  const pendingTokenApproval = status.sync.pendingProposals > 0 || status.inviteReissueRequired;

  return (
    <div className="lf-stack" data-lf-fleet-page="access">
      <McpClientsCard
        localEndpoint={localEndpoint}
        tokenFile={tokenFile}
        tokenCommand={tokenCommand}
        groupName={groupName}
        groupEndpoint={groupEndpoint}
        slot="access"
      />

      <section className="lf-card" aria-labelledby="lf-access-tokens" data-lf-access-tokens="true">
        <header className="lf-card-head">
          <h2 id="lf-access-tokens">AI tokens</h2>
          <button
            type="button"
            className="lf-btn lf-btn-small"
            data-lf-tokens-refresh="true"
            disabled={!showTokenUi || tokensLoading}
            title={showTokenUi ? undefined : "Only a group admin can read AI tokens."}
            onClick={() => {
              setActionError(null);
              setActionNotice(null);
              setReloadTick((value) => value + 1);
            }}
          >
            Refresh
          </button>
        </header>
        <p className="lf-muted" data-lf-tokens-intro="true">
          Fleet tokens authorize an AI client against group &ldquo;{groupName}&rdquo; through{" "}
          <code>{groupEndpoint}</code>. They are not an operator sign-in and cannot open this page. Each
          token names the machines it can reach; a target refuses a call when the token does not name it.
        </p>

        {!showTokenUi && (
          <div className="lf-gated-note" data-lf-access-admin-gate="member">
            <p><strong>Only a group admin can view or mint AI tokens.</strong></p>
            <p>
              This machine is a member of the group. Ask an admin to mint a fleet token with an explicit
              machine list, or use this machine&rsquo;s local <code>/mcp</code> with its install token.
            </p>
          </div>
        )}

        {showTokenUi && roleRefused && (
          <div className="lf-gated-note" data-lf-access-admin-gate="role">
            <p><strong>Only a group admin can view or mint AI tokens.</strong></p>
            <p>
              The group service refused the token read for this machine. Refresh the group state if this
              machine&rsquo;s role changed.
            </p>
            <div className="lf-actions-row">
              <button
                type="button"
                className="lf-btn lf-btn-small"
                data-lf-access-retry="true"
                onClick={() => setReloadTick((value) => value + 1)}
              >
                Retry
              </button>
            </div>
          </div>
        )}

        {canMint && (
          <form
            className="lf-mint-form"
            data-lf-token-form="true"
            onSubmit={(event) => {
              event.preventDefault();
              void submitMint();
            }}
          >
            <label>
              <span>Token name</span>
              <input
                value={name}
                onChange={(event) => {
                  setName(event.target.value);
                  setActionError(null);
                }}
                placeholder="e.g. workstation agent"
                aria-label="Token name"
                data-lf-token-name="true"
              />
            </label>
            <div
              className="lf-stack"
              role="group"
              aria-labelledby="lf-token-scope-label"
              data-lf-token-device-picker="true"
            >
              <span className="lf-label" id="lf-token-scope-label">Machines this token can reach</span>
              {status.members.length === 0 ? (
                <span className="lf-muted">No current members to scope this token to.</span>
              ) : (
                <div className="lf-stack">
                  {status.members.map((member) => {
                    const label = `${member.name || formatShortId(member.id)} · ${roleLabel(member.role)}`;
                    return (
                      <label className="lf-check" key={member.id}>
                        <input
                          type="checkbox"
                          data-lf-token-device={member.id}
                          checked={selected.includes(member.id)}
                          onChange={(event) => toggleDevice(member.id, event.target.checked)}
                          aria-label={label}
                        />
                        <span>
                          {member.name || formatShortId(member.id)}
                          {member.isSelf || member.id === thisId ? " (this machine)" : ""} ·{" "}
                          {roleLabel(member.role)}{" "}
                          <span className="lf-muted lf-id">{formatShortId(member.id)}</span>
                        </span>
                      </label>
                    );
                  })}
                </div>
              )}
              <span className="lf-field-help" data-lf-token-scope-hint="true">
                Choose at least one machine — the all-machines scope is retired. A token reaches only the
                machines checked here; nothing is filled in for you.
              </span>
            </div>
            <label className="lf-check">
              <input
                type="checkbox"
                checked={allowDestructive}
                onChange={(event) => setAllowDestructive(event.target.checked)}
                aria-label="Allow tools that can change machines"
                data-lf-token-allow-destructive="true"
              />
              <span>Allow tools that can change machines</span>
            </label>
            <label>
              <span>Expires</span>
              <select
                value={expiry}
                onChange={(event) => setExpiry(event.target.value)}
                aria-label="Token expiry"
                data-lf-token-expiry="true"
              >
                <option value="">Never</option>
                <option value="3600">In 1 hour</option>
                <option value="86400">In 24 hours</option>
                <option value="604800">In 7 days</option>
              </select>
            </label>
            <button
              type="submit"
              className="lf-btn lf-btn-primary"
              data-lf-token-mint="true"
              disabled={minting || name.trim() === "" || selected.length === 0}
              title={
                selected.length === 0
                  ? "Choose at least one machine; the all-machines scope is retired."
                  : name.trim() === ""
                    ? "Enter a token name."
                    : undefined
              }
            >
              {minting ? "Minting…" : "Mint token"}
            </button>
          </form>
        )}

        {created !== null && (
          <div className="lf-created" role="status" data-lf-created-token="true">
            <p>
              <strong>{created.name}</strong> was created{created.pendingSync ? " (pending sync)" : ""}. Copy
              this token now: it is shown once and never again; this page does not store it or log it.
            </p>
            {created.token !== "" ? (
              <>
                <code className="lf-token-value" data-lf-token-reveal="true">{created.token}</code>
                <div className="lf-copy-row">
                  <span className="lf-muted">
                    Scope: {scopeTextForIds(created.deviceIds, status.members)}. Paste it into the AI client
                    configuration as the bearer token.
                  </span>
                  <button
                    type="button"
                    className="lf-btn lf-btn-small"
                    data-lf-token-copy="true"
                    onClick={() => void copyText(created.token)}
                  >
                    Copy token
                  </button>
                  <button
                    type="button"
                    className="lf-btn lf-btn-small"
                    data-lf-token-dismiss="true"
                    onClick={() => setCreated(null)}
                  >
                    Dismiss
                  </button>
                </div>
              </>
            ) : (
              <div className="lf-copy-row">
                <span className="lf-muted">
                  The group did not return the token value; revoke this token and mint again.
                </span>
                <button
                  type="button"
                  className="lf-btn lf-btn-small"
                  data-lf-token-dismiss="true"
                  onClick={() => setCreated(null)}
                >
                  Dismiss
                </button>
              </div>
            )}
            {created.pendingSync && (
              <p className="lf-warning" data-lf-token-pending-sync="true">
                The mint is pending sync; an admin change landing first may drop it. Re-read the token list
                after syncing.
              </p>
            )}
            <p className="lf-muted">
              Fleet tokens are AI-client credentials only. They cannot open this page, mint tokens or change
              the group.
            </p>
          </div>
        )}

        {actionNotice !== null && (
          <p className="lf-notice" role="status" data-lf-access-notice="true">{actionNotice.message}</p>
        )}
        {actionError !== null && (
          <div className="lf-stack">
            <GroupError message={actionError.message} onRetry={actionError.retry} slot="access" />
            {(actionError.showRecovery || actionError.showProposals) && (
              <div className="lf-actions-row">
                {actionError.showRecovery && onOpenRecovery && (
                  <button type="button" className="lf-btn lf-btn-small" onClick={onOpenRecovery}>
                    Review recovery
                  </button>
                )}
                {actionError.showProposals && onOpenGroupPanel && (
                  <button type="button" className="lf-btn lf-btn-small" onClick={onOpenGroupPanel}>
                    Open admin changes in group panel
                  </button>
                )}
              </div>
            )}
          </div>
        )}

        {showTokenUi && !roleRefused && (
          <>
            {tokens === null && tokensLoading && (
              <p className="lf-muted" role="status" data-lf-tokens-loading="true">Reading fleet tokens…</p>
            )}
            {tokens === null && !tokensLoading && (
              <p className="lf-muted" role="status">Reading fleet tokens…</p>
            )}
            {tokens !== null && tokens.kind !== "ok" && !roleRefused && (
              <div data-lf-tokens-failed={tokens.kind === "failed" ? "true" : undefined} data-lf-tokens-unavailable={tokens.kind === "unavailable" ? "true" : undefined}>
                <FailureNotice
                  kind="tokens"
                  failure={tokens}
                  onRetry={() => setReloadTick((value) => value + 1)}
                  slot="access"
                />
              </div>
            )}
            {tokenData !== null && (
              <>
                {tokensLoading && (
                  <p className="lf-muted" role="status" data-lf-tokens-refreshing="true">Refreshing fleet tokens…</p>
                )}
                {tokenEpochMismatch && (
                  <p className="lf-warning" data-lf-token-epoch-warning="true">
                    Fleet tokens are at epoch {tokenData.tokenEpoch}, but the group is at epoch{" "}
                    {status.tokenEpoch}. Re-mint tokens after an epoch change; older tokens are refused.
                  </p>
                )}
                {tokenData.pendingOps > 0 && (
                  <p className="lf-warning" data-lf-token-pending-ops="true">
                    {tokenData.pendingOps} token change{tokenData.pendingOps === 1 ? "" : "s"} still syncing;
                    re-read the list after syncing.
                  </p>
                )}
                {retiredTokens.length > 0 && (
                  <p className="lf-warning" data-lf-retired-tokens="true">
                    Legacy device tokens were retired; they are not shown here. Re-mint them as fleet tokens
                    or use local <code>/mcp</code>.
                  </p>
                )}
                {pendingTokenApproval && (
                  <p className="lf-muted" data-lf-token-admin-change-warning="true">
                    An admin change is in progress or cleared invites; a token minted now may be dropped if
                    that change lands first.
                  </p>
                )}
                {confirmToken !== null && (
                  <p className="lf-warning" data-lf-revoke-warning="true">
                    Revoke &ldquo;{confirmToken.name || formatShortId(confirmToken.id)}&rdquo;? AI clients using
                    it stop working immediately; calls already made stay in Activity. Re-mint a replacement if
                    needed.
                  </p>
                )}
                {visibleTokens.length === 0 ? (
                  <p className="lf-muted" data-lf-tokens-empty="true">No fleet tokens minted yet.</p>
                ) : (
                  <table className="lf-table">
                    <caption className="sr-only">Fleet tokens with explicit machine scopes</caption>
                    <thead>
                      <tr>
                        <th scope="col">Name</th>
                        <th scope="col">Machines (explicit scope)</th>
                        <th scope="col">Tools &amp; changes</th>
                        <th scope="col">Epoch &amp; issuer</th>
                        <th scope="col">Expires</th>
                        <th scope="col">Last used</th>
                        <th scope="col">Status</th>
                        <th scope="col">Action</th>
                      </tr>
                    </thead>
                    <tbody>
                      {visibleTokens.map((token) => {
                        const expired = !token.revoked && isTokenExpired(token);
                        const confirming = confirmRevoke === token.id;
                        return (
                          <tr key={token.id} data-lf-token-row={token.id} data-lf-token-kind={token.kind}>
                            <th scope="row">
                              {token.name || formatShortId(token.id)}
                              <span className="lf-muted lf-id"> {formatShortId(token.id)}</span>
                            </th>
                            <td data-lf-token-scope={token.deviceIds.join(",")}>
                              {scopeTextForIds(token.deviceIds, status.members)}
                            </td>
                            <td>
                              <span>
                                {token.tools.length === 0 ? "All registry tools" : token.tools.join(", ")}
                              </span>
                              <br />
                              <span className="lf-muted">
                                {token.allowDestructive === true
                                  ? "destructive allowed"
                                  : token.allowDestructive === false
                                    ? "read-only"
                                    : "changes unknown"}
                              </span>
                            </td>
                            <td data-lf-token-epoch="true">
                              Epoch {token.epoch ?? tokenData.tokenEpoch ?? "—"} · issuer{" "}
                              {nameFor(token.issuer, names) || "—"}
                            </td>
                            <td data-lf-token-expires="true">
                              {tokenExpiryText(token)}
                              {expired && <span className="lf-pill lf-pill-warn"> Expired</span>}
                            </td>
                            <td data-lf-last-used="not-tracked">Not tracked — see Activity</td>
                            <td>
                              <span className={"lf-pill " + (token.revoked ? "lf-pill-off" : "lf-pill-ok")}>
                                {token.revoked ? "Revoked" : "Active"}
                              </span>
                              {token.revoked && token.revokedMs !== null && (
                                <span className="lf-muted lf-id"> · {clockTime(token.revokedMs)}</span>
                              )}
                            </td>
                            <td>
                              {token.revoked ? (
                                <span className="lf-muted">—</span>
                              ) : confirming ? (
                                <div className="lf-row-actions">
                                  <button
                                    type="button"
                                    className="lf-btn lf-btn-danger lf-btn-small"
                                    data-lf-token-revoke-confirm="true"
                                    disabled={revoking === token.id}
                                    onClick={() => void revoke(token)}
                                  >
                                    {revoking === token.id ? "Revoking…" : "Confirm revoke"}
                                  </button>
                                  <button
                                    type="button"
                                    className="lf-btn lf-btn-small"
                                    onClick={() => setConfirmRevoke(null)}
                                  >
                                    Cancel
                                  </button>
                                </div>
                              ) : (
                                <button
                                  type="button"
                                  className="lf-btn lf-btn-small"
                                  data-lf-token-revoke={token.id}
                                  disabled={revoking !== null}
                                  onClick={() => {
                                    setConfirmRevoke(token.id);
                                    setActionError(null);
                                    setActionNotice(null);
                                  }}
                                >
                                  Revoke
                                </button>
                              )}
                            </td>
                          </tr>
                        );
                      })}
                    </tbody>
                  </table>
                )}
              </>
            )}
          </>
        )}
      </section>

      <section className="lf-card" aria-labelledby="lf-access-epoch" data-lf-access-epoch="true">
        <header className="lf-card-head">
          <h2 id="lf-access-epoch">Epoch, anchor &amp; recovery</h2>
          {hasMigration && <span className="lf-pill lf-pill-warn">Migrated</span>}
        </header>
        <dl className="lf-facts">
          <div>
            <dt>Token epoch</dt>
            <dd data-lf-access-epoch-value="true">{epochValue ?? "—"}</dd>
          </div>
          <div>
            <dt>Recovery anchor</dt>
            <dd data-lf-access-anchor="true">{anchorValue}</dd>
          </div>
          <div>
            <dt>Generation</dt>
            <dd data-lf-access-generation="true">
              {generationValue ?? "—"}
              {fenceValue !== null ? ` · fence ${formatShortId(fenceValue)}` : ""}
            </dd>
          </div>
          <div>
            <dt>Sync</dt>
            <dd data-lf-access-sync="true">{view.syncLine || view.footerSub}</dd>
          </div>
          <div>
            <dt>This machine</dt>
            <dd data-lf-access-this-machine="true">{thisName}</dd>
          </div>
        </dl>
        <p className="lf-warning" data-lf-epoch-warning="true">
          Advancing the token epoch invalidates every existing fleet token and page grant — re-mint tokens
          after an epoch change. Epoch bump and compaction are tooling actions; this page shows the facts.
        </p>
        {hasMigration ? (
          <p className="lf-muted" data-lf-access-migration="true">
            {migrationText ?? "Migrated from a 2.2.0 host group"}.
            {status.migration?.pilot === true || epochMigration?.pilot === true ? " Pilot group. " : " "}
            Existing fleet tokens were carried over with explicit machine scopes. Legacy device tokens were
            retired; re-mint them as fleet tokens or use local <code>/mcp</code>.
          </p>
        ) : (
          <p className="lf-muted" data-lf-access-migration="none">
            Created as a hostless group: each fleet token is scoped to an explicit machine list.
          </p>
        )}
        {status.legacy?.hostConfigPresent === true && (
          <p className="lf-warning" data-lf-access-legacy-config="true">
            This machine still has a 2.2.0 host group config. The old authority is retired; no host dial is
            attempted and the hostless group state is what this page shows.
          </p>
        )}
        {!anchorConfigured && (
          <p className="lf-warning" data-lf-access-anchor-missing="true">
            No recovery anchor is on record for this group. Hostless groups configure one at creation;
            without it there is no break-glass recovery — restore from backup or create a new group.
          </p>
        )}
        {(view.recoveryNeeded || view.adminConflict !== null) && (
          <p className="lf-warning" data-lf-access-recovery-needed="true">
            Admin changes are paused until an anchor-signed recovery change is imported under Recovery.
          </p>
        )}
        <p className="lf-muted">
          Anchor recovery is signed offline with the anchor key; import the signed change under Recovery.
          The page never holds the anchor private key.
        </p>
        {epochLoading && (
          <p className="lf-muted" role="status" data-lf-access-epoch-loading="true">
            Reading epoch facts from the compat endpoint…
          </p>
        )}
        {epochFailure !== null && (
          <FailureNotice kind="epoch" failure={epochFailure} onRetry={() => setReloadTick((value) => value + 1)} slot="access" />
        )}
        <div className="lf-actions-row">
          <button type="button" className="lf-btn lf-btn-small" data-lf-access-open-panel="true" onClick={onOpenGroupPanel}>
            Open group panel
          </button>
          {onOpenRecovery && (
            <button type="button" className="lf-btn lf-btn-small" data-lf-access-open-recovery="true" onClick={onOpenRecovery}>
              Open Recovery
            </button>
          )}
          {onOpenActivity && (
            <button type="button" className="lf-btn lf-btn-small" data-lf-access-open-activity="true" onClick={onOpenActivity}>
              Open Activity
            </button>
          )}
        </div>
      </section>
    </div>
  );
}
