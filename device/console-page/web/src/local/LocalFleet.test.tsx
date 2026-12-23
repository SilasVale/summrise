/**
 * Hostless Fleet pages: Overview, Machines, Activity and Access (slice 4 T3).
 *
 * These tests render the real components against hostless-shaped fixtures (parsed through T1's
 * tolerant read model) and a recording fetch, and assert the states the contract promises:
 * presence "as seen by this machine" (advisory, never a global online claim), out-of-sync/deadlock/
 * recovery, partial/unreachable audit with named unavailable and Retry, group-scope trace joining,
 * explicit non-empty token scopes with no auto-fill, one-time token reveal never stored, admin/member
 * gating, and no host-shaped authority wording or endpoints. A source scan keeps the retired
 * host-shaped phrases out of LocalFleet.tsx (the copy ban-list gate also scans this file).
 */
import type { ComponentProps } from "react";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { clockTime, shortId } from "../format";
import {
  deriveGroupView,
  parseHostlessFleet,
  parseHostlessStatus,
  type FetchLike,
  type GroupView,
  type HostlessAuditRow,
  type HostlessFleet,
  type HostlessStatus
} from "../localApi";
import {
  AUDIT_PAGE_LIMIT,
  FleetPage,
  GroupError,
  LocalAccess,
  LocalActivity,
  LocalMachines,
  LocalOverview,
  McpClientsCard,
  actionRefusalSentence,
  groupReadSentence,
  membersSentence,
  mergeAuditRows,
  mergeMachines,
  presenceLabel,
  roleLabel,
  rowEpoch,
  rowRefusalKind,
  syncFailureSentence
} from "./LocalFleet";

// ── Fixtures ────────────────────────────────────────────────────────────────────────────────────

const THIS_ID = "a".repeat(64);
const PEER_ID = "b".repeat(64);
const OLD_ID = "c".repeat(64);
const GROUP_ID = "d".repeat(64);
const FENCE_ID = "f".repeat(64);
const ANCHOR = "e".repeat(64);
const OTHER_SIGNER = "9".repeat(64);
const EARLIER = Date.now() - 3_600_000;

function freshSync(overrides: Record<string, unknown> = {}) {
  return {
    state: "fresh",
    last_merged_fence: FENCE_ID,
    last_synced_ms: Date.now() - 5_000,
    reachable_peers: 2,
    total_peers: 2,
    pending_proposals: 0,
    pending_ops: 0,
    admin_conflict: null,
    ...overrides
  };
}

function rawStatus(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    joined: true,
    removed: false,
    left: false,
    group: { id: GROUP_ID, name: "Local" },
    role: "admin",
    this_device_id: THIS_ID,
    fence_id: FENCE_ID,
    generation: 4,
    admins: [THIS_ID, PEER_ID],
    members: [
      { id: THIS_ID, name: "DESKTOP-84T3LIN", role: "admin", is_self: true },
      { id: PEER_ID, name: "DESKTOP-9VH92BJ", role: "admin", is_self: false },
      { id: OLD_ID, name: "DESKTOP-OLD", role: "member", is_self: false }
    ],
    token_epoch: 2,
    anchor: { configured: true, pubkey: ANCHOR, fingerprint: "sha256:abcd1234" },
    sync: freshSync(),
    recovery: { needed: false, reason: null, pending: null },
    pending_acceptance: [],
    invite_reissue_required: false,
    invites: { live: 2, cap: 10, cleared_at_ms: null },
    mcp: { local: "http://127.0.0.1:7737/mcp", group: "http://127.0.0.1:7737/mcp/all" },
    ...overrides
  };
}

function statusOf(overrides: Record<string, unknown> = {}): { status: HostlessStatus; view: GroupView } {
  const status = parseHostlessStatus(rawStatus(overrides));
  if (status === null) throw new Error("status fixture is not hostless-shaped");
  return { status, view: deriveGroupView(status) };
}

function memberStatus(overrides: Record<string, unknown> = {}): { status: HostlessStatus; view: GroupView } {
  return statusOf({
    role: "member",
    admins: [PEER_ID],
    members: [
      { id: THIS_ID, name: "DESKTOP-84T3LIN", role: "member", is_self: true },
      { id: PEER_ID, name: "DESKTOP-9VH92BJ", role: "admin", is_self: false },
      { id: OLD_ID, name: "DESKTOP-OLD", role: "member", is_self: false }
    ],
    ...overrides
  });
}

function rawFleet(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    machines: [
      {
        id: THIS_ID,
        name: "DESKTOP-84T3LIN",
        role: "admin",
        is_self: true,
        presence: "online",
        last_seen_ms: Date.now() - 5_000,
        observed_ms: Date.now() - 1_000,
        version: "2.2.1",
        error: null
      },
      {
        id: PEER_ID,
        name: "DESKTOP-9VH92BJ",
        role: "admin",
        is_self: false,
        presence: "online",
        last_seen_ms: Date.now() - 8_000,
        observed_ms: Date.now() - 1_000,
        version: "2.2.1",
        error: null
      },
      {
        id: OLD_ID,
        name: "DESKTOP-OLD",
        role: "member",
        is_self: false,
        presence: "offline",
        last_seen_ms: Date.now() - 3_600_000,
        observed_ms: Date.now() - 1_000,
        version: "2.2.0",
        error: "unreachable"
      }
    ],
    online: 2,
    peer_online: 1,
    total: 3,
    this_device_id: THIS_ID,
    observed_ms: Date.now() - 1_000,
    partial: true,
    unreachable: [{ id: OLD_ID, name: "DESKTOP-OLD", error: "unreachable", observed_ms: Date.now() - 1_000 }],
    ...overrides
  };
}

function fleetOf(overrides: Record<string, unknown> = {}): HostlessFleet {
  return parseHostlessFleet(rawFleet(overrides));
}

function cleanFleet(): HostlessFleet {
  return fleetOf({
    machines: [
      {
        id: THIS_ID,
        name: "DESKTOP-84T3LIN",
        role: "admin",
        is_self: true,
        presence: "online",
        last_seen_ms: Date.now() - 5_000,
        observed_ms: Date.now() - 1_000,
        version: "2.2.1",
        error: null
      },
      {
        id: PEER_ID,
        name: "DESKTOP-9VH92BJ",
        role: "admin",
        is_self: false,
        presence: "online",
        last_seen_ms: Date.now() - 8_000,
        observed_ms: Date.now() - 1_000,
        version: "2.2.1",
        error: null
      }
    ],
    online: 2,
    peer_online: 1,
    total: 2,
    partial: false,
    unreachable: []
  });
}

type RowExtra = HostlessAuditRow & { epoch?: number; refusal_kind?: string };

function auditRow(overrides: Partial<RowExtra> = {}): RowExtra {
  return {
    tsMs: Date.now() - 60_000,
    kind: "call",
    outcome: "ok",
    status: 200,
    tool: "files.list",
    deviceId: PEER_ID,
    caller: "group:wire-peer",
    callerDeviceId: THIS_ID,
    targetDeviceId: PEER_ID,
    credentialKind: "page_grant",
    credentialId: `page:${THIS_ID.slice(0, 8)}:${PEER_ID.slice(0, 8)}`,
    credentialName: null,
    tokenId: "",
    sessionId: null,
    txnId: null,
    trace: null,
    durationMs: 42,
    errorKind: null,
    runId: null,
    exitCode: null,
    sentence: "listed files",
    scope: "group",
    ...overrides
  };
}

function rawLine(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  const row = auditRow();
  return {
    ts_ms: row.tsMs,
    kind: row.kind,
    outcome: row.outcome,
    status: row.status,
    tool: row.tool,
    device_id: row.deviceId,
    caller: row.caller,
    caller_device_id: row.callerDeviceId,
    target_device_id: row.targetDeviceId,
    credential_kind: row.credentialKind,
    credential_id: row.credentialId,
    token_id: row.tokenId,
    session_id: row.sessionId,
    txn_id: row.txnId,
    trace: row.trace,
    duration_ms: row.durationMs,
    sentence: row.sentence,
    scope: "group",
    ...overrides
  };
}

function rawAudit(
  lines: Record<string, unknown>[],
  overrides: Record<string, unknown> = {}
): Record<string, unknown> {
  return {
    lines,
    window: { limit: 200, returned: lines.length },
    partial: false,
    observed_ms: Date.now() - 500,
    members: [
      { id: THIS_ID, name: "DESKTOP-84T3LIN", reachable: true, rows: lines.length, observed_ms: Date.now() - 500, error: null },
      { id: PEER_ID, name: "DESKTOP-9VH92BJ", reachable: true, rows: lines.length, observed_ms: Date.now() - 500, error: null }
    ],
    unreachable: [],
    note: "group rows from reachable machines only",
    ...overrides
  };
}

function rawToken(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    id: "tok-1",
    name: "work-dsh-mcp",
    kind: "fleet",
    device_ids: [THIS_ID, PEER_ID],
    tools: ["files.list"],
    allow_destructive: false,
    created_ms: Date.now() - 3600_000,
    expires_ms: null,
    issuer: THIS_ID,
    epoch: 2,
    revoked: false,
    revoked_ms: null,
    last_used: null,
    ...overrides
  };
}

function rawTokens(tokens: Record<string, unknown>[], overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return { tokens, token_epoch: 2, synced_ms: Date.now() - 5_000, pending_ops: 0, ...overrides };
}

// ── Fetch double ────────────────────────────────────────────────────────────────────────────────

type RecordedCall = { url: string; method: string; body: unknown };

function reply(status: number, body: unknown): Response {
  return {
    ok: status >= 200 && status < 300,
    status,
    text: async () => (typeof body === "string" ? body : JSON.stringify(body)),
    json: async () => body,
    headers: new Headers()
  } as unknown as Response;
}

function makeFetch(
  handler: (url: string, init: RequestInit | undefined, call: RecordedCall) => Response | Promise<Response>
) {
  const calls: RecordedCall[] = [];
  const fn: FetchLike = async (url, init) => {
    let body: unknown = null;
    if (typeof init?.body === "string" && init.body !== "") {
      try {
        body = JSON.parse(init.body);
      } catch {
        body = init.body;
      }
    }
    const call = { url, method: init?.method ?? "GET", body };
    calls.push(call);
    return handler(url, init, call);
  };
  return { fn, calls };
}

const syncOk = {
  ok: true,
  sync: freshSync(),
  peers: [],
  observed_ms: Date.now()
};

function okFetch() {
  return makeFetch((url) => {
    if (url === "/api/group/sync") return reply(200, syncOk);
    return reply(404, { error: "not_found", message: "not found" });
  });
}

// ── LocalOverview ───────────────────────────────────────────────────────────────────────────────

describe("LocalOverview", () => {
  it("renders hostless group facts, per-peer reachability as seen by this machine, and the partial warning", async () => {
    const { status, view } = statusOf();
    const fleet = fleetOf();
    const fetch = okFetch();
    const onRetryFleet = vi.fn();
    const { container } = render(
      <LocalOverview
        status={status}
        view={view}
        thisId={THIS_ID}
        thisName="DESKTOP-84T3LIN"
        fleet={{ kind: "ok", value: fleet }}
        fetchFn={fetch.fn}
        onRetryFleet={onRetryFleet}
        onOpenMachine={vi.fn()}
        onOpenAddMachine={vi.fn()}
        onOpenProposals={vi.fn()}
        onOpenRecovery={vi.fn()}
        onOpenActivity={vi.fn()}
        onOpenAccess={vi.fn()}
      />
    );
    const root = within(container);
    // Group facts come from local canonical state; no host/address facts exist.
    expect(container.querySelector('[data-lf-group-name="true"]')).toHaveTextContent("Local");
    expect(container.querySelector('[data-lf-group-id="true"]')).toHaveTextContent(GROUP_ID);
    expect(container.querySelector('[data-lf-group-role="true"]')).toHaveTextContent("Admin");
    expect(container.querySelector('[data-lf-group-admins="true"]')).toHaveTextContent(
      "2 admins · DESKTOP-84T3LIN, DESKTOP-9VH92BJ"
    );
    expect(container.querySelector('[data-lf-group-members="true"]')).toHaveTextContent("3 machines");
    expect(container.querySelector('[data-lf-overview-sync="true"], [data-lf-overview-sync="fresh"]')).toBeTruthy();
    expect(container.querySelector('[data-lf-overview-sync="fresh"]')).toBeTruthy();
    expect(container.querySelector('[data-lf-group-epoch="true"]')).toHaveTextContent("2");
    expect(container.querySelector('[data-lf-anchor="true"]')).toHaveTextContent("Configured · sha256:abcd1234");
    expect(container.querySelector('[data-lf-overview-sync-line="true"]')).toHaveTextContent(/Fresh · last merged/);
    // Reachability is this machine's observation, never a global online claim.
    expect(container.querySelector('[data-lf-fleet-verdict="true"]')).toHaveTextContent(
      /Group "Local" · Admin · 3 machines · 2 reachable as seen by this machine\./
    );
    expect(container.querySelector('[data-lf-overview-reachability-count="true"]')).toHaveTextContent(
      "3 machines · 2 reachable as seen by this machine"
    );
    expect(root.getByText(/Presence is what this machine observed over its own mesh links/)).toBeInTheDocument();
    expect(root.getByText(/never grants authority/)).toBeInTheDocument();
    // Per-peer rows: online/offline with the local error word, and observed/last-seen times.
    const oldRow = container.querySelector(`[data-lf-overview-machine="${OLD_ID}"]`) as HTMLElement;
    expect(oldRow).toHaveAttribute("data-lf-machine-presence", "offline");
    expect(within(oldRow).getByText("Offline")).toBeInTheDocument();
    expect(within(oldRow).getByText(/unreachable/)).toBeInTheDocument();
    const selfRow = container.querySelector(`[data-lf-overview-machine="${THIS_ID}"]`) as HTMLElement;
    expect(within(selfRow).getByText("this machine")).toBeInTheDocument();
    expect(within(selfRow).getByText("Online")).toBeInTheDocument();
    // Partial fanout is named, not hidden.
    const partial = container.querySelector('[data-lf-fleet-partial="true"]') as HTMLElement;
    expect(partial).toHaveTextContent("Some peers could not be observed: DESKTOP-OLD (unreachable).");
    expect(partial).toHaveTextContent("Presence may be incomplete");
    // No retired host-shaped surface or wording in the rendered overview.
    const text = container.textContent ?? "";
    for (const banned of [
      "host_peer_id",
      "group host",
      "Group host",
      "host address",
      "Group address",
      "Host unreachable",
      "host-down",
      "MCP (all machines)",
      "all group machines",
      "/mcp/:device",
      "all machines"
    ]) {
      expect(text, `overview must not say ${banned}`).not.toContain(banned);
    }
    // Overview does not fetch audit/tokens; it only draws the shell-supplied fleet read.
    expect(fetch.calls).toEqual([]);
  });

  it("shows out-of-sync stale + waiting-for-peers copy and Sync now runs bounded syncGroup before reload", async () => {
    const { status, view } = statusOf({
      sync: freshSync({ state: "stale", pending_ops: 2, last_synced_ms: EARLIER, reachable_peers: 0, total_peers: 2 })
    });
    const fetch = okFetch();
    const onRetryFleet = vi.fn();
    render(
      <LocalOverview
        status={status}
        view={view}
        thisId={THIS_ID}
        thisName="DESKTOP-84T3LIN"
        fleet={null}
        fetchFn={fetch.fn}
        onRetryFleet={onRetryFleet}
        onOpenMachine={vi.fn()}
        onOpenAddMachine={vi.fn()}
        onOpenProposals={vi.fn()}
        onOpenRecovery={vi.fn()}
        onOpenActivity={vi.fn()}
      />
    );
    expect(document.querySelector('[data-lf-overview-sync="out-of-sync"]')).toBeTruthy();
    expect(document.querySelector('[data-lf-overview-sync-notice="true"]')).toHaveTextContent(
      "This machine has not merged the latest group state."
    );
    expect(document.querySelector('[data-lf-overview-sync-notice="true"]')).toHaveTextContent(
      "2 pending changes may need to be reissued."
    );
    expect(document.querySelector('[data-lf-overview-sync-notice="true"]')).toHaveTextContent(
      "No peer is reachable right now; this machine is still a member"
    );
    expect(document.querySelector('[data-lf-overview-sync-line="true"]')).toHaveTextContent(
      /Out of sync · last merged .*no peer reachable; this machine is still a member/
    );
    fireEvent.click(screen.getByRole("button", { name: "Sync now" }));
    await waitFor(() => expect(onRetryFleet).toHaveBeenCalledTimes(1));
    const syncCall = fetch.calls.find((call) => call.url === "/api/group/sync");
    expect(syncCall).toBeDefined();
    expect(syncCall!.method).toBe("POST");
    expect(syncCall!.body).toEqual({ wait_ms: 1500 });
  });

  it("names a rate-limited sync failure with Retry-After and still reloads local facts", async () => {
    const { status, view } = statusOf({ sync: freshSync({ state: "stale" }) });
    const fetch = makeFetch(() =>
      reply(429, { error: "rate_limited", message: "slow down", retry_after_ms: 5000 })
    );
    const onRetryFleet = vi.fn();
    render(
      <LocalOverview
        status={status}
        view={view}
        thisId={THIS_ID}
        thisName="DESKTOP-84T3LIN"
        fleet={{ kind: "ok", value: cleanFleet() }}
        fetchFn={fetch.fn}
        onRetryFleet={onRetryFleet}
        onOpenMachine={vi.fn()}
        onOpenAddMachine={vi.fn()}
        onOpenProposals={vi.fn()}
        onOpenRecovery={vi.fn()}
        onOpenActivity={vi.fn()}
      />
    );
    fireEvent.click(screen.getByRole("button", { name: "Sync now" }));
    await screen.findByText(/rate-limited sync requests\. Retry after 5 s\./);
    expect(onRetryFleet).toHaveBeenCalledTimes(1);
    expect(fetch.calls.filter((call) => call.url === "/api/group/sync").length).toBeGreaterThanOrEqual(1);
  });

  it("renders a deadlock: conflicting admin candidates, anchor-recovery pointer, paused admin actions and no-anchor copy", async () => {
    const conflict = {
      generation: 4,
      base_fence_id: FENCE_ID,
      observed_ms: Date.now() - 1000,
      resolution: "anchor_recovery",
      candidates: [
        {
          record_id: "1".repeat(64),
          reason: "admin_remove",
          target_device_id: OLD_ID,
          eligible_signers: [THIS_ID, OTHER_SIGNER]
        },
        {
          record_id: "2".repeat(64),
          reason: "admin_add",
          target_device_id: PEER_ID,
          eligible_signers: [PEER_ID]
        }
      ]
    };
    const { status, view } = statusOf({
      sync: freshSync({ state: "fresh", admin_conflict: conflict }),
      recovery: { needed: true, reason: "admin_conflict", pending: null }
    });
    const onOpenRecovery = vi.fn();
    const onOpenAddMachine = vi.fn();
    render(
      <LocalOverview
        status={status}
        view={view}
        thisId={THIS_ID}
        thisName="DESKTOP-84T3LIN"
        fleet={{ kind: "ok", value: cleanFleet() }}
        fetchFn={okFetch().fn}
        onRetryFleet={vi.fn()}
        onOpenMachine={vi.fn()}
        onOpenAddMachine={onOpenAddMachine}
        onOpenProposals={vi.fn()}
        onOpenRecovery={onOpenRecovery}
        onOpenActivity={vi.fn()}
      />
    );
    const card = document.querySelector('[data-lf-admin-conflict="true"]') as HTMLElement;
    expect(card).toBeTruthy();
    expect(card).toHaveTextContent("Admin changes are paused: two valid admin changes at the same generation conflict.");
    expect(card).toHaveTextContent("generation 4");
    expect(card).toHaveTextContent(`base fence ${shortId(FENCE_ID)}`);
    expect(card).toHaveTextContent("target DESKTOP-OLD");
    expect(card).toHaveTextContent("eligible signers DESKTOP-84T3LIN, 999999999999…");
    expect(card).toHaveTextContent("Changes and invites from the retracted admin change were dropped and must be reissued.");
    expect(card).toHaveTextContent("Only a recovery change signed with the offline anchor resolves this conflict");
    expect(document.querySelector('[data-lf-overview-sync="out-of-sync"]')).toBeTruthy();
    // Admin actions are paused while the conflict stands; the recovery pointer stays live.
    const invite = screen.getByRole("button", { name: "Invite a machine" }) as HTMLButtonElement;
    expect(invite).toBeDisabled();
    expect(invite.title).toContain("Admin changes are paused");
    fireEvent.click(screen.getByRole("button", { name: "Open Recovery" }));
    expect(onOpenRecovery).toHaveBeenCalledTimes(1);
    expect(onOpenAddMachine).not.toHaveBeenCalled();

    // Without an anchor on record the conflict cannot be resolved by the anchor.
    const noAnchor = statusOf({
      sync: freshSync({ admin_conflict: conflict }),
      recovery: { needed: true, reason: "admin_conflict", pending: null },
      anchor: { configured: false, pubkey: null, fingerprint: null }
    });
    const { container } = render(
      <LocalOverview
        status={noAnchor.status}
        view={noAnchor.view}
        thisId={THIS_ID}
        thisName="DESKTOP-84T3LIN"
        fleet={{ kind: "ok", value: cleanFleet() }}
        fetchFn={okFetch().fn}
        onRetryFleet={vi.fn()}
        onOpenMachine={vi.fn()}
        onOpenAddMachine={vi.fn()}
        onOpenProposals={vi.fn()}
        onOpenRecovery={vi.fn()}
        onOpenActivity={vi.fn()}
      />
    );
    expect(container.querySelector('[data-lf-anchor-missing="true"]')).toHaveTextContent(
      "No recovery anchor is on record for this group, so the anchor cannot resolve this conflict"
    );
    expect(container.querySelector('[data-lf-anchor="true"]')).toHaveTextContent("Not configured");
  });

  it("renders recovery-needed reasons and pending recovery acceptance with a Recovery pointer", () => {
    const anchorRequired = statusOf({
      recovery: { needed: true, reason: "anchor_required", pending: null }
    });
    const first = render(
      <LocalOverview
        status={anchorRequired.status}
        view={anchorRequired.view}
        thisId={THIS_ID}
        thisName="DESKTOP-84T3LIN"
        fleet={{ kind: "ok", value: cleanFleet() }}
        fetchFn={okFetch().fn}
        onRetryFleet={vi.fn()}
        onOpenMachine={vi.fn()}
        onOpenAddMachine={vi.fn()}
        onOpenProposals={vi.fn()}
        onOpenRecovery={vi.fn()}
        onOpenActivity={vi.fn()}
      />
    );
    expect(first.container.querySelector('[data-lf-overview-recovery="true"]')).toHaveTextContent(
      "This admin change needs the offline recovery anchor."
    );
    first.unmount();

    const pending = statusOf({
      recovery: {
        needed: false,
        reason: null,
        pending: {
          fence_id: FENCE_ID,
          state: "awaiting_acceptance",
          needs_my_acceptance: true,
          missing_acceptance: []
        }
      }
    });
    const second = render(
      <LocalOverview
        status={pending.status}
        view={pending.view}
        thisId={THIS_ID}
        thisName="DESKTOP-84T3LIN"
        fleet={{ kind: "ok", value: cleanFleet() }}
        fetchFn={okFetch().fn}
        onRetryFleet={vi.fn()}
        onOpenMachine={vi.fn()}
        onOpenAddMachine={vi.fn()}
        onOpenProposals={vi.fn()}
        onOpenRecovery={vi.fn()}
        onOpenActivity={vi.fn()}
      />
    );
    expect(second.container.querySelector('[data-lf-recovery-pending="true"]')).toHaveTextContent(
      "A recovery change includes this machine — review and accept it under Recovery before it applies."
    );
  });

  it("shows pending admin changes, pending acceptance, invite reissue and role-aware admin hints", () => {
    const pending = statusOf({
      sync: freshSync({ pending_proposals: 2 }),
      pending_acceptance: [
        {
          kind: "admin_add",
          proposal_id: "p-1",
          from_device_id: PEER_ID,
          from_name: "DESKTOP-9VH92BJ",
          summary: "DESKTOP-9VH92BJ asked to make this machine an admin"
        }
      ],
      invite_reissue_required: true,
      invites: { live: 0, cap: 10, cleared_at_ms: Date.now() - 60_000, cleared_by_fence_id: FENCE_ID }
    });
    const onOpenProposals = vi.fn();
    const mainRender = render(
      <LocalOverview
        status={pending.status}
        view={pending.view}
        thisId={THIS_ID}
        thisName="DESKTOP-84T3LIN"
        fleet={{ kind: "ok", value: cleanFleet() }}
        fetchFn={okFetch().fn}
        onRetryFleet={vi.fn()}
        onOpenMachine={vi.fn()}
        onOpenAddMachine={vi.fn()}
        onOpenProposals={onOpenProposals}
        onOpenRecovery={vi.fn()}
        onOpenActivity={vi.fn()}
      />
    );
    const { container } = mainRender;
    const card = container.querySelector('[data-lf-overview-proposals="true"]') as HTMLElement;
    expect(card).toHaveTextContent("2 pending admin changes — waiting for co-signatures or target acceptance.");
    expect(card).toHaveTextContent("DESKTOP-9VH92BJ asked to make this machine an admin — from DESKTOP-9VH92BJ");
    expect(card).toHaveTextContent(
      "An admin change cleared the outstanding invite codes. Reissue them before sharing an invite."
    );
    expect(card).toHaveTextContent("Admin changes need both admins; neither admin can remove the other without anchor recovery.");
    fireEvent.click(screen.getByRole("button", { name: "Review admin changes" }));
    expect(onOpenProposals).toHaveBeenCalledTimes(1);
    expect(container.querySelector('[data-lf-pending-proposals="2"]')).toBeTruthy();
    expect(container.querySelector('[data-lf-pending-acceptance="1"]')).toBeTruthy();
    mainRender.unmount();

    // A sole admin gets the sole-admin / anchor hint; a 3-admin group gets the quorum hint.
    const sole = statusOf({ admins: [THIS_ID], members: [{ id: THIS_ID, name: "DESKTOP-84T3LIN", role: "admin", is_self: true }] });
    const soleRender = render(
      <LocalOverview
        status={sole.status}
        view={sole.view}
        thisId={THIS_ID}
        thisName="DESKTOP-84T3LIN"
        fleet={{ kind: "ok", value: cleanFleet() }}
        fetchFn={okFetch().fn}
        onRetryFleet={vi.fn()}
        onOpenMachine={vi.fn()}
        onOpenAddMachine={vi.fn()}
        onOpenProposals={vi.fn()}
        onOpenRecovery={vi.fn()}
        onOpenActivity={vi.fn()}
      />
    );
    expect(soleRender.container.querySelector('[data-lf-overview-admin-hint="true"]')).toHaveTextContent(
      "You are the only admin"
    );
    expect(soleRender.container.querySelector('[data-lf-overview-admin-hint="true"]')).toHaveTextContent(
      "needs anchor recovery"
    );
    soleRender.unmount();

    const three = statusOf({
      admins: [THIS_ID, PEER_ID, OTHER_SIGNER],
      members: [
        { id: THIS_ID, name: "DESKTOP-84T3LIN", role: "admin", is_self: true },
        { id: PEER_ID, name: "DESKTOP-9VH92BJ", role: "admin", is_self: false },
        { id: OTHER_SIGNER, name: "DESKTOP-3", role: "admin", is_self: false },
        { id: OLD_ID, name: "DESKTOP-OLD", role: "member", is_self: false }
      ]
    });
    const threeRender = render(
      <LocalOverview
        status={three.status}
        view={three.view}
        thisId={THIS_ID}
        thisName="DESKTOP-84T3LIN"
        fleet={{ kind: "ok", value: cleanFleet() }}
        fetchFn={okFetch().fn}
        onRetryFleet={vi.fn()}
        onOpenMachine={vi.fn()}
        onOpenAddMachine={vi.fn()}
        onOpenProposals={vi.fn()}
        onOpenRecovery={vi.fn()}
        onOpenActivity={vi.fn()}
      />
    );
    expect(threeRender.container.querySelector('[data-lf-overview-admin-hint="true"]')).toHaveTextContent(
      "Admin changes need a quorum of admins; an anchor-free recovery tolerates one lost admin."
    );
    threeRender.unmount();

    // A member sees no admin action enabled and the member hint.
    const member = memberStatus();
    const memberRender = render(
      <LocalOverview
        status={member.status}
        view={member.view}
        thisId={THIS_ID}
        thisName="DESKTOP-84T3LIN"
        fleet={{ kind: "ok", value: cleanFleet() }}
        fetchFn={okFetch().fn}
        onRetryFleet={vi.fn()}
        onOpenMachine={vi.fn()}
        onOpenAddMachine={vi.fn()}
        onOpenProposals={vi.fn()}
        onOpenRecovery={vi.fn()}
        onOpenActivity={vi.fn()}
      />
    );
    const invite = memberRender.getByRole("button", { name: "Invite a machine" }) as HTMLButtonElement;
    expect(invite).toBeDisabled();
    expect(invite.title).toContain("Only a group admin can invite machines.");
    expect(memberRender.container.querySelector('[data-lf-overview-admin-hint="true"]')).toHaveTextContent(
      "Only a group admin can propose admin changes or invite machines."
    );
    expect(memberRender.container.querySelector('[data-lf-group-role="true"]')).toHaveTextContent("Member");
  });

  it("renders the epoch/anchor/migration card, pilot note and retired device-token note", () => {
    const migrated = statusOf({
      migration: {
        migrated: true,
        from: "2.2.0 host",
        epoch: 2,
        bundle_hash: "abc123def456",
        migrated_ms: Date.now() - 86_400_000,
        pilot: true
      },
      legacy: { host_config_present: true, host_authority: "retired" }
    });
    const { container } = render(
      <LocalOverview
        status={migrated.status}
        view={migrated.view}
        thisId={THIS_ID}
        thisName="DESKTOP-84T3LIN"
        fleet={{ kind: "ok", value: cleanFleet() }}
        fetchFn={okFetch().fn}
        onRetryFleet={vi.fn()}
        onOpenMachine={vi.fn()}
        onOpenAddMachine={vi.fn()}
        onOpenProposals={vi.fn()}
        onOpenRecovery={vi.fn()}
        onOpenActivity={vi.fn()}
      />
    );
    const card = container.querySelector('[data-lf-overview-migration="true"]') as HTMLElement;
    expect(card).toBeTruthy();
    expect(card).toHaveTextContent("Pilot group");
    expect(container.querySelector('[data-lf-migration-note="true"]')).toHaveTextContent(
      "Migrated from 2.2.0 host · epoch 2 · pilot group"
    );
    expect(card).toHaveTextContent("Existing fleet tokens were carried over with explicit machine scopes.");
    expect(card).toHaveTextContent("Legacy device tokens were retired; re-mint them as fleet tokens or use local /mcp.");
    expect(card).toHaveTextContent("Advancing the token epoch invalidates every existing fleet token and page grant");
    expect(card).toHaveTextContent("the page never holds the private key");
    expect(card).toHaveTextContent(/2.2.0 host group config/);
    expect(card).toHaveTextContent("The old authority is retired");

    const plain = statusOf();
    const plainRender = render(
      <LocalOverview
        status={plain.status}
        view={plain.view}
        thisId={THIS_ID}
        thisName="DESKTOP-84T3LIN"
        fleet={{ kind: "ok", value: cleanFleet() }}
        fetchFn={okFetch().fn}
        onRetryFleet={vi.fn()}
        onOpenMachine={vi.fn()}
        onOpenAddMachine={vi.fn()}
        onOpenProposals={vi.fn()}
        onOpenRecovery={vi.fn()}
        onOpenActivity={vi.fn()}
      />
    );
    expect(plainRender.container.querySelector('[data-lf-migration-note="true"]')).toHaveTextContent(
      "Not migrated — created as a hostless group"
    );
    expect(plainRender.container.querySelector('[data-lf-overview-migration]')).toBeNull();
  });

  it("renders removed and left machines as local-only with no fleet reads or machine table", () => {
    const removed = statusOf({
      joined: false,
      removed: true,
      removed_at_ms: EARLIER,
      group: { id: GROUP_ID, name: "Local" },
      legacy: { host_config_present: true }
    });
    const onRetryFleet = vi.fn();
    const fetch = okFetch();
    const { container } = render(
      <LocalOverview
        status={removed.status}
        view={removed.view}
        thisId={THIS_ID}
        thisName="DESKTOP-84T3LIN"
        fleet={null}
        fetchFn={fetch.fn}
        onRetryFleet={onRetryFleet}
        onOpenMachine={vi.fn()}
        onOpenAddMachine={vi.fn()}
        onOpenProposals={vi.fn()}
        onOpenRecovery={vi.fn()}
        onOpenActivity={vi.fn()}
      />
    );
    const local = container.querySelector('[data-lf-fleet-local-only="true"]') as HTMLElement;
    expect(local).toHaveTextContent("Removed from the group");
    expect(local).toHaveTextContent(
      "This machine was removed from group Local. Local data is kept. Re-joining needs a fresh invite from an admin."
    );
    expect(local).toHaveTextContent(`Removed at ${clockTime(EARLIER)}`);
    expect(local).toHaveTextContent("/mcp/all cannot forward for the group");
    expect(container.querySelector('[data-lf-overview-reachability="true"]')).toBeNull();
    expect(fetch.calls).toEqual([]);
    expect(onRetryFleet).not.toHaveBeenCalled();

    const left = statusOf({
      joined: false,
      removed: false,
      left: true,
      group: { id: GROUP_ID, name: "Local" }
    });
    const leftRender = render(
      <LocalOverview
        status={left.status}
        view={left.view}
        thisId={THIS_ID}
        thisName="DESKTOP-84T3LIN"
        fleet={null}
        fetchFn={fetch.fn}
        onRetryFleet={vi.fn()}
        onOpenMachine={vi.fn()}
        onOpenAddMachine={vi.fn()}
        onOpenProposals={vi.fn()}
        onOpenRecovery={vi.fn()}
        onOpenActivity={vi.fn()}
      />
    );
    expect(leftRender.container.querySelector('[data-lf-fleet-local-only="true"]')).toHaveTextContent(
      "This machine left group Local. Local data is kept."
    );
  });

  it("renders fleet loading, failed and unavailable states with a named error and Retry", async () => {
    const { status, view } = statusOf();
    const loading = render(
      <LocalOverview
        status={status}
        view={view}
        thisId={THIS_ID}
        thisName="DESKTOP-84T3LIN"
        fleet={null}
        fetchFn={okFetch().fn}
        onRetryFleet={vi.fn()}
        onOpenMachine={vi.fn()}
        onOpenAddMachine={vi.fn()}
        onOpenProposals={vi.fn()}
        onOpenRecovery={vi.fn()}
        onOpenActivity={vi.fn()}
      />
    );
    expect(loading.container.querySelector('[data-lf-overview-fleet-loading="true"]')).toHaveTextContent(
      "Reading the group\u2019s machines as seen by this machine…"
    );
    expect(loading.container.querySelector('[data-lf-fleet-verdict="true"]')).toHaveTextContent(/reading reachability/);
    loading.unmount();

    const fetch = okFetch();
    const onRetryFleet = vi.fn();
    const failed = render(
      <LocalOverview
        status={status}
        view={view}
        thisId={THIS_ID}
        thisName="DESKTOP-84T3LIN"
        fleet={{ kind: "failed", status: 429, reason: "slow down", code: "rate_limited", retryAfterMs: 3000 }}
        fetchFn={fetch.fn}
        onRetryFleet={onRetryFleet}
        onOpenMachine={vi.fn()}
        onOpenAddMachine={vi.fn()}
        onOpenProposals={vi.fn()}
        onOpenRecovery={vi.fn()}
        onOpenActivity={vi.fn()}
      />
    );
    expect(failed.container.querySelector('[data-lf-fleet-error="true"]')).toHaveTextContent(
      "rate-limited this fleet read. Retry after 3 s."
    );
    expect(failed.container.querySelector('[data-lf-fleet-verdict="true"]')).toHaveTextContent(
      /reachability from this machine could not be read/
    );
    fireEvent.click(failed.getByRole("button", { name: "Retry" }));
    await waitFor(() => expect(onRetryFleet).toHaveBeenCalledTimes(1));
    expect(fetch.calls.some((call) => call.url === "/api/group/sync")).toBe(true);
    failed.unmount();

    const unavailable = render(
      <LocalOverview
        status={status}
        view={view}
        thisId={THIS_ID}
        thisName="DESKTOP-84T3LIN"
        fleet={{ kind: "unavailable", status: 501, code: "fleet_not_available" }}
        fetchFn={okFetch().fn}
        onRetryFleet={vi.fn()}
        onOpenMachine={vi.fn()}
        onOpenAddMachine={vi.fn()}
        onOpenProposals={vi.fn()}
        onOpenRecovery={vi.fn()}
        onOpenActivity={vi.fn()}
      />
    );
    expect(unavailable.container.querySelector('[data-lf-fleet-error="true"]')).toHaveTextContent(
      "does not answer this fleet read (HTTP 501)"
    );
  });

  it("calls Open Activity / Open Access / Invite callbacks from the facts card", () => {
    const { status, view } = statusOf();
    const onOpenActivity = vi.fn();
    const onOpenAccess = vi.fn();
    const onOpenAddMachine = vi.fn();
    render(
      <LocalOverview
        status={status}
        view={view}
        thisId={THIS_ID}
        thisName="DESKTOP-84T3LIN"
        fleet={{ kind: "ok", value: cleanFleet() }}
        fetchFn={okFetch().fn}
        onRetryFleet={vi.fn()}
        onOpenMachine={vi.fn()}
        onOpenAddMachine={onOpenAddMachine}
        onOpenProposals={vi.fn()}
        onOpenRecovery={vi.fn()}
        onOpenActivity={onOpenActivity}
        onOpenAccess={onOpenAccess}
      />
    );
    fireEvent.click(screen.getByRole("button", { name: "Invite a machine" }));
    fireEvent.click(screen.getByRole("button", { name: "Open Activity" }));
    fireEvent.click(screen.getByRole("button", { name: "Open Access" }));
    expect(onOpenAddMachine).toHaveBeenCalledTimes(1);
    expect(onOpenActivity).toHaveBeenCalledTimes(1);
    expect(onOpenAccess).toHaveBeenCalledTimes(1);
  });
});

// ── LocalMachines ───────────────────────────────────────────────────────────────────────────────

function renderMachines(
  status: HostlessStatus,
  view: GroupView,
  fleet: HostlessFleet | null | { kind: "ok"; value: HostlessFleet },
  overrides: Partial<ComponentProps<typeof LocalMachines>> = {}
) {
  const fetch = okFetch();
  const props = {
    status,
    view,
    thisId: THIS_ID,
    thisName: "DESKTOP-84T3LIN",
    fleet: fleet === null ? null : "kind" in fleet && fleet.kind === "ok" ? fleet : { kind: "ok" as const, value: fleet as HostlessFleet },
    fetchFn: fetch.fn,
    onRetryFleet: vi.fn(),
    onOpenMachine: vi.fn(),
    onOpenAddMachine: vi.fn(),
    onOpenProposals: vi.fn(),
    onOpenRecovery: vi.fn(),
    onOpenGroupPanel: vi.fn(),
    onChanged: vi.fn(),
    ...overrides
  };
  const utils = render(<LocalMachines {...props} />);
  return { ...utils, props, fetch };
}

describe("LocalMachines", () => {
  it("lists canonical members with presence, last seen, observed, version, role and per-peer errors", () => {
    const { status, view } = memberStatus();
    const fleet = fleetOf();
    const { container, props } = renderMachines(status, view, fleet, { onChanged: vi.fn() });
    expect(container.querySelectorAll("[data-lf-machine-row]").length).toBe(3);
    const rows = mergeMachines(status, fleet, THIS_ID);
    expect(rows.map((row) => row.id)).toEqual([THIS_ID, PEER_ID, OLD_ID]);
    const oldRow = container.querySelector(`[data-lf-machine-row="${OLD_ID}"]`) as HTMLElement;
    expect(oldRow).toHaveAttribute("data-lf-machine-presence", "offline");
    expect(within(oldRow).getByText("Offline")).toBeInTheDocument();
    expect(within(oldRow).getByText(/unreachable/)).toBeInTheDocument();
    expect(oldRow.querySelector('[data-lf-machine-last-seen="true"]')).toHaveTextContent(
      `${clockTime(Date.now() - 3_600_000)}`
    );
    expect(oldRow.querySelector('[data-lf-machine-observed="true"]')).toHaveTextContent(/ago/);
    const selfRow = container.querySelector(`[data-lf-machine-row="${THIS_ID}"]`) as HTMLElement;
    expect(selfRow).toHaveAttribute("data-lf-machine-self", "true");
    expect(within(selfRow).getByText("Online")).toBeInTheDocument();
    const peerRow = container.querySelector(`[data-lf-machine-row="${PEER_ID}"]`) as HTMLElement;
    expect(within(peerRow).getByText("Online")).toBeInTheDocument();
    // Advisory wording is explicit: as seen by this machine, never global.
    expect(container.querySelector('[data-lf-machines-advisory="true"]')).toHaveTextContent(
      "Presence, last seen and observed are as seen by this machine"
    );
    expect(container.querySelector('[data-lf-machines-advisory="true"]')).toHaveTextContent("advisory only");
    expect(container.querySelector('[data-lf-fleet-partial="true"]')).toHaveTextContent(
      "Some peers could not be observed: DESKTOP-OLD (unreachable)."
    );
    // The self row offers Leave from the group panel; other rows carry admin-only controls.
    expect(selfRow.querySelector('[data-lf-self-leave="true"]')).toHaveTextContent("Leave in group panel");
    const removeButton = oldRow.querySelector(`[data-lf-machine-remove="${OLD_ID}"]`) as HTMLButtonElement;
    expect(removeButton).toBeDisabled();
    expect(removeButton.title).toContain("Only a group admin can remove a machine.");
    expect(peerRow.querySelector("[data-lf-machine-promote]")).toBeNull();
    expect(container.querySelector('[data-lf-machines-gated="true"]')).toHaveTextContent(
      "Only a group admin can invite or remove machines and promote members."
    );
    expect((container.querySelector('[data-lf-machines-invite="true"]') as HTMLButtonElement).disabled).toBe(true);
    expect(container.textContent).not.toContain("host_peer_id");
    expect(container.textContent).not.toContain("group host");
    expect(container.textContent).not.toContain("Host unreachable");
    expect(props.onChanged).not.toHaveBeenCalled();
  });

  it("admin removes a member: tombstone warning, confirm, POST, applied notice and onChanged", async () => {
    const { status, view } = statusOf();
    const fetch = makeFetch((url, init) => {
      if (url === `/api/group/machines/${OLD_ID}/remove` && init?.method === "POST") {
        return reply(200, { state: "applied", removed: true });
      }
      return reply(404, { error: "not_found" });
    });
    const onChanged = vi.fn();
    const { container } = renderMachines(status, view, cleanFleet(), { fetchFn: fetch.fn, onChanged });
    const row = container.querySelector(`[data-lf-machine-row="${OLD_ID}"]`) as HTMLElement;
    fireEvent.click(within(row).getByRole("button", { name: "Remove" }));
    const warning = row.querySelector('[data-lf-remove-warning="true"]') as HTMLElement;
    expect(warning).toHaveTextContent(
      "Removing DESKTOP-OLD tombstones the fleet tokens scoped to it. DESKTOP-OLD keeps local data; re-joining needs a fresh invite from an admin."
    );
    fireEvent.click(within(row).getByRole("button", { name: "Confirm remove" }));
    await waitFor(() => expect(onChanged).toHaveBeenCalledTimes(1));
    expect(fetch.calls).toHaveLength(1);
    expect(fetch.calls[0]).toMatchObject({ url: `/api/group/machines/${OLD_ID}/remove`, method: "POST" });
    expect(container.querySelector('[data-lf-machines-notice="true"]')).toHaveTextContent(
      "Removal applied here for DESKTOP-OLD. Other machines enforce it as they sync; tokens scoped to it are tombstoned."
    );
    expect(row.querySelector('[data-lf-remove-warning="true"]')).toBeNull();
  });

  it("admin removes an admin: epoch warning, pending-signatures outcome and Review admin changes pointer", async () => {
    const { status, view } = statusOf();
    const fetch = makeFetch((url, init) => {
      if (url === `/api/group/machines/${PEER_ID}/remove` && init?.method === "POST") {
        return reply(200, { state: "pending_signatures" });
      }
      return reply(404, { error: "not_found" });
    });
    const onOpenProposals = vi.fn();
    const onChanged = vi.fn();
    const { container } = renderMachines(status, view, cleanFleet(), {
      fetchFn: fetch.fn,
      onOpenProposals,
      onChanged
    });
    const row = container.querySelector(`[data-lf-machine-row="${PEER_ID}"]`) as HTMLElement;
    fireEvent.click(within(row).getByRole("button", { name: "Remove" }));
    const warning = row.querySelector('[data-lf-remove-warning="true"]') as HTMLElement;
    expect(warning).toHaveTextContent(
      "Removing admin DESKTOP-9VH92BJ advances the token epoch: existing fleet tokens must be re-minted"
    );
    expect(warning).toHaveTextContent("co-signatures");
    expect(warning).toHaveTextContent("anchor recovery");
    fireEvent.click(within(row).getByRole("button", { name: "Confirm remove" }));
    await screen.findByText(/Removal proposed for DESKTOP-9VH92BJ; it applies after the required co-signatures and acceptance/);
    expect(onChanged).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole("button", { name: "Review admin changes" }));
    expect(onOpenProposals).toHaveBeenCalledTimes(1);
  });

  it("admin promotes a member through a confirm step and reports target acceptance pending", async () => {
    const { status, view } = statusOf();
    const fetch = makeFetch((url, init) => {
      if (url === "/api/group/promote" && init?.method === "POST") {
        return reply(200, { state: "pending_acceptance", proposal_id: "p-2" });
      }
      return reply(404, { error: "not_found" });
    });
    const onChanged = vi.fn();
    const { container } = renderMachines(status, view, cleanFleet(), { fetchFn: fetch.fn, onChanged });
    const row = container.querySelector(`[data-lf-machine-row="${OLD_ID}"]`) as HTMLElement;
    fireEvent.click(within(row).getByRole("button", { name: "Promote" }));
    expect(row.querySelector('[data-lf-promote-warning="true"]')).toHaveTextContent(
      "DESKTOP-OLD will be proposed as an admin; the change applies after the required co-signatures and the target\u2019s acceptance."
    );
    fireEvent.click(within(row).getByRole("button", { name: "Confirm promote" }));
    await screen.findByText(/Promotion proposed for DESKTOP-OLD/);
    expect(fetch.calls[0]).toMatchObject({ url: "/api/group/promote", method: "POST", body: { device_id: OLD_ID } });
    expect(onChanged).toHaveBeenCalledTimes(1);
    // A pending promotion does not mutate the row optimistically.
    expect(row.querySelector("[data-lf-machine-promote]")).toBeTruthy();
  });

  it("surfaces anchor recovery and in-progress refusals with pointers and Retry, without optimistic changes", async () => {
    const { status, view } = statusOf();
    let attempt = 0;
    const fetch = makeFetch((url, init) => {
      if (url === `/api/group/machines/${OLD_ID}/remove` && init?.method === "POST") {
        attempt += 1;
        if (attempt === 1) {
          return reply(409, {
            error: "anchor_recovery_required",
            message: "an admin removal in a 1-2 admin group needs the anchor"
          });
        }
        return reply(200, { state: "pending_signatures" });
      }
      if (url === `/api/group/machines/${PEER_ID}/remove` && init?.method === "POST") {
        return reply(409, { error: "admin_change_in_progress", message: "finish the pending change first" });
      }
      return reply(404, { error: "not_found" });
    });
    const onOpenRecovery = vi.fn();
    const onOpenProposals = vi.fn();
    const onChanged = vi.fn();
    const { container } = renderMachines(status, view, cleanFleet(), {
      fetchFn: fetch.fn,
      onOpenRecovery,
      onOpenProposals,
      onChanged
    });
    const oldRow = container.querySelector(`[data-lf-machine-row="${OLD_ID}"]`) as HTMLElement;
    fireEvent.click(within(oldRow).getByRole("button", { name: "Remove" }));
    fireEvent.click(within(oldRow).getByRole("button", { name: "Confirm remove" }));
    const error = await screen.findByText(/This change needs anchor recovery; open Recovery/);
    expect(error).toBeInTheDocument();
    expect(onChanged).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Open Recovery" }));
    expect(onOpenRecovery).toHaveBeenCalledTimes(1);
    // Retry repeats the action; the second attempt succeeds with a pending proposal notice.
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    await screen.findByText(/Removal proposed for DESKTOP-OLD/);
    expect(attempt).toBe(2);
    expect(onChanged).toHaveBeenCalledTimes(1);

    const peerRow = container.querySelector(`[data-lf-machine-row="${PEER_ID}"]`) as HTMLElement;
    fireEvent.click(within(peerRow).getByRole("button", { name: "Remove" }));
    fireEvent.click(within(peerRow).getByRole("button", { name: "Confirm remove" }));
    await screen.findByText(
      "Another admin change is still in progress; finish or withdraw it before starting another. Track it under Admin changes."
    );
    fireEvent.click(screen.getByRole("button", { name: "Review admin changes" }));
    expect(onOpenProposals).toHaveBeenCalledTimes(1);
  });

  it("pauses admin controls during an admin conflict / recovery-needed state and explains why", () => {
    const { status, view } = statusOf({
      sync: freshSync({
        admin_conflict: {
          generation: 4,
          base_fence_id: FENCE_ID,
          candidates: [{ record_id: "1".repeat(64), reason: "admin_remove", eligible_signers: [THIS_ID] }]
        }
      }),
      recovery: { needed: true, reason: "admin_conflict", pending: null }
    });
    const { container } = renderMachines(status, view, cleanFleet());
    expect(container.querySelector('[data-lf-machines-paused="true"]')).toHaveTextContent(
      "Admin changes are paused until an anchor-signed recovery change is imported under Recovery"
    );
    expect((container.querySelector('[data-lf-machines-invite="true"]') as HTMLButtonElement).disabled).toBe(true);
    for (const id of [PEER_ID, OLD_ID]) {
      const row = container.querySelector(`[data-lf-machine-row="${id}"]`) as HTMLElement;
      expect((row.querySelector(`[data-lf-machine-remove="${id}"]`) as HTMLButtonElement).disabled).toBe(true);
    }
    expect(container.querySelector(`[data-lf-machine-promote="${PEER_ID}"]`)).toBeNull();
  });

  it("shows canonical rows while fleet is loading/failed, keeps the named error and Retry, and notes pending removals", async () => {
    const { status, view } = statusOf({ sync: freshSync({ state: "stale", pending_ops: 1 }) });
    const fetch = okFetch();
    const onRetryFleet = vi.fn();
    const loading = renderMachines(status, view, null, { fetchFn: fetch.fn, onRetryFleet });
    expect(loading.container.querySelector('[data-lf-machines-fleet-loading="true"]')).toHaveTextContent(
      "Reading presence as seen by this machine…"
    );
    expect(loading.container.querySelectorAll("[data-lf-machine-row]").length).toBe(3);
    expect(loading.container.querySelector('[data-lf-machine-row]')).toHaveAttribute("data-lf-machine-presence", "unknown");
    expect(loading.container.querySelector('[data-lf-removal-pending="true"]')).toHaveTextContent(
      "A removal or leave applied here is enforced by other machines as they sync"
    );
    loading.unmount();

    const failed = renderMachines(status, view, { kind: "ok", value: cleanFleet() }, {
      fleet: { kind: "failed", status: 503, reason: "storage error", code: "storage_error", retryAfterMs: null } as never,
      fetchFn: fetch.fn,
      onRetryFleet
    });
    expect(failed.container.querySelector('[data-lf-fleet-error="true"]')).toHaveTextContent(
      "could not read this fleet: storage error."
    );
    fireEvent.click(failed.getByRole("button", { name: "Retry" }));
    await waitFor(() => expect(onRetryFleet).toHaveBeenCalledTimes(1));
    expect(fetch.calls.some((call) => call.url === "/api/group/sync")).toBe(true);
  });

  it("renders a removed machine as local-only with no machine reads", () => {
    const { status, view } = statusOf({ joined: false, removed: true, removed_at_ms: EARLIER });
    const fetch = okFetch();
    const { container } = renderMachines(status, view, null, { fetchFn: fetch.fn });
    expect(container.querySelector('[data-lf-fleet-local-only="true"]')).toHaveTextContent("Removed from the group");
    expect(container.querySelector("[data-lf-machine-row]")).toBeNull();
    expect(fetch.calls).toEqual([]);
  });

  it("offers Invite a machine and Open actions and calls the shell callbacks", () => {
    const { status, view } = statusOf();
    const onOpenAddMachine = vi.fn();
    const onOpenMachine = vi.fn();
    const { container } = renderMachines(status, view, cleanFleet(), {
      onOpenAddMachine,
      onOpenMachine,
      onOpenGroupPanel: vi.fn()
    });
    fireEvent.click(screen.getByRole("button", { name: "Invite a machine" }));
    expect(onOpenAddMachine).toHaveBeenCalledTimes(1);
    const oldRow = container.querySelector(`[data-lf-machine-row="${OLD_ID}"]`) as HTMLElement;
    fireEvent.click(within(oldRow).getByRole("button", { name: "Open" }));
    expect(onOpenMachine).toHaveBeenCalledWith(OLD_ID);
  });
});

// ── LocalActivity ───────────────────────────────────────────────────────────────────────────────

function renderActivity(
  status: HostlessStatus,
  view: GroupView,
  fetchFn: FetchLike,
  overrides: Partial<ComponentProps<typeof LocalActivity>> = {}
) {
  const props = {
    status,
    thisId: THIS_ID,
    thisName: "DESKTOP-84T3LIN",
    fleet: { kind: "ok" as const, value: cleanFleet() },
    fetchFn,
    onRefresh: vi.fn(),
    view,
    ...overrides
  };
  const utils = render(<LocalActivity {...props} />);
  return { ...utils, props };
}

describe("LocalActivity", () => {
  it("reads at most 200 rows once on mount with no polling timer, joins caller/target rows by trace and exposes honest fields", async () => {
    const { status, view } = statusOf();
    const targetRow = rawLine({
      trace: "trace-abc123456789",
      ts_ms: Date.now() - 20_000,
      tool: "files.list",
      outcome: "ok",
      status: 200,
      caller_device_id: THIS_ID,
      target_device_id: PEER_ID,
      device_id: PEER_ID,
      credential_kind: "page_grant",
      credential_id: `page:${THIS_ID}:${PEER_ID}`,
      session_id: "sess-abcdef123456",
      txn_id: "txn-123456789",
      duration_ms: 42,
      sentence: "listed files"
    });
    const outboundRow = rawLine({
      trace: "trace-abc123456789",
      ts_ms: Date.now() - 20_500,
      tool: "files.list",
      outcome: "sent_unacked",
      status: null,
      device_id: THIS_ID,
      caller_device_id: THIS_ID,
      target_device_id: PEER_ID,
      credential_kind: "page_grant",
      credential_id: `page:${THIS_ID}:${PEER_ID}`,
      duration_ms: null,
      sentence: "sent to target"
    });
    const refusedRow = rawLine({
      trace: "trace-refused-1234",
      ts_ms: Date.now() - 30_000,
      tool: "terminal.create",
      outcome: "refused",
      status: 403,
      device_id: PEER_ID,
      caller: "group:wire-token",
      caller_device_id: PEER_ID,
      target_device_id: PEER_ID,
      credential_kind: "fleet_token",
      credential_id: "tok-1",
      token_id: "tok-1",
      duration_ms: 3,
      epoch: 2,
      refusal_kind: "tool_not_in_scope",
      sentence: "tool not in token scope"
    });
    const localRow = rawLine({
      trace: "trace-local-only",
      ts_ms: Date.now() - 10_000,
      scope: "local",
      tool: "local.files.list",
      sentence: "local-only row must never appear"
    });
    const raw = rawAudit([targetRow, outboundRow, refusedRow, localRow]);
    const fetch = makeFetch((url) => {
      if (url.startsWith("/api/group/audit")) return reply(200, raw);
      return reply(404, { error: "not_found" });
    });
    const { container } = renderActivity(status, view, fetch.fn);
    await screen.findByRole("table");
    // No polling timer: the read happens once and the source uses no interval/timeout at all.
    await new Promise((resolve) => setTimeout(resolve, 30));
    expect(fetch.calls).toHaveLength(1);
    expect(fetch.calls[0].url).toBe(`/api/group/audit?limit=${AUDIT_PAGE_LIMIT}`);
    expect(AUDIT_PAGE_LIMIT).toBe(200);
    // Advisory wording and observed/window facts.
    const advisory = container.querySelector('[data-lf-audit-advisory="true"]') as HTMLElement;
    expect(advisory).toHaveTextContent("Group activity from reachable machines — not a complete record.");
    expect(advisory).toHaveTextContent("Local-only history stays on this machine (DESKTOP-84T3LIN)");
    expect(container.querySelector('[data-lf-audit-observed="true"]')).toHaveTextContent(
      "newest 200 rows per machine and page; older rows may have been pruned."
    );
    // Three group-scope lines collapse by trace into two rows; the local-only row never appears.
    const rows = container.querySelectorAll("[data-lf-activity-row]");
    expect(rows).toHaveLength(2);
    expect(container.textContent).not.toContain("local-only row must never appear");
    expect(container.textContent).not.toContain("local.files.list");
    expect(container.querySelector('[data-lf-audit-window="true"]')).toHaveTextContent("Showing 2 of 2 group-scope calls");
    // The target row is authoritative: outcome ok · 200, duration 42 ms, target row's txn/session survive.
    const okRow = container.querySelector('[data-lf-activity-row="trace-abc123456789"]') as HTMLElement;
    expect(okRow.querySelector('[data-lf-audit-caller="true"]')).toHaveTextContent("DESKTOP-84T3LIN");
    expect(okRow.querySelector('[data-lf-audit-target="true"]')).toHaveTextContent("DESKTOP-9VH92BJ");
    expect(okRow.querySelector('[data-lf-audit-credential]')).toHaveAttribute("data-lf-audit-credential", `page:${THIS_ID}:${PEER_ID}`);
    expect(okRow).toHaveTextContent("page grant");
    expect(okRow.querySelector('[data-lf-audit-session="true"]')).toHaveTextContent(`session ${shortId("sess-abcdef123456")}`);
    expect(okRow.querySelector('[data-lf-audit-txn="true"]')).toHaveTextContent(`txn ${shortId("txn-123456789")}`);
    expect(okRow.querySelector('[data-lf-audit-duration="true"]')).toHaveTextContent("42 ms");
    expect(okRow.querySelector("[data-lf-audit-status]")).toHaveTextContent("ok · 200");
    expect(okRow.querySelector('[data-lf-audit-trace="true"]')).toHaveTextContent(`trace ${shortId("trace-abc123456789")}`);
    expect(okRow).not.toHaveAttribute("data-lf-audit-sent-unacked");
    // The refusal row names its tool, credential kind/id, status, sentence and refusal styling.
    const refused = container.querySelector('[data-lf-activity-row="trace-refused-1234"]') as HTMLElement;
    expect(refused.querySelector('[data-lf-audit-target="true"]')).toHaveTextContent("DESKTOP-9VH92BJ");
    expect(refused).toHaveTextContent("fleet token");
    expect(refused.querySelector("[data-lf-audit-status]")).toHaveTextContent("refused · 403");
    expect(refused.querySelector("[data-lf-audit-status]")).toHaveClass("is-failed");
    // Per-row slice-3 extras render when the row carries them (epoch + refusal kind).
    expect(refused.querySelector('[data-lf-audit-refusal="tool_not_in_scope"]')).toHaveTextContent(
      "refusal: tool_not_in_scope"
    );
    expect(refused.querySelector('[data-lf-audit-epoch="2"]')).toHaveTextContent("epoch 2");
    expect(refused).toHaveTextContent("tool not in token scope");
    // No token plaintext or credentials beyond the id/kind may appear.
    expect(container.textContent).not.toContain("srm_");
  });

  it("keeps a caller-only outbound row as sent, unacknowledged and opens the target machine on demand", async () => {
    const { status, view } = statusOf();
    const onOpenMachine = vi.fn();
    const raw = rawAudit([
      rawLine({
        trace: "trace-unacked",
        outcome: "sent_unacked",
        status: null,
        tool: "terminal.create",
        device_id: THIS_ID,
        caller_device_id: THIS_ID,
        target_device_id: PEER_ID,
        credential_kind: "page_grant",
        credential_id: "page-1",
        duration_ms: null,
        sentence: "target unreachable"
      })
    ]);
    const fetch = makeFetch((url) => (url.startsWith("/api/group/audit") ? reply(200, raw) : reply(404, {})));
    const { container } = renderActivity(status, view, fetch.fn, { onOpenMachine });
    await screen.findByRole("table");
    const row = container.querySelector('[data-lf-activity-row="trace-unacked"]') as HTMLElement;
    expect(row).toHaveAttribute("data-lf-audit-sent-unacked", "true");
    expect(row).toHaveTextContent("sent, unacknowledged");
    expect(row.querySelector('[data-lf-audit-caller="true"]')).toHaveTextContent("DESKTOP-84T3LIN");
    expect(row.querySelector('[data-lf-audit-target="true"]')).toHaveTextContent("DESKTOP-9VH92BJ");
    expect(row.querySelector('[data-lf-audit-duration="true"]')).toHaveTextContent("—");
    fireEvent.click(within(row).getByRole("button", { name: "Open" }));
    expect(onOpenMachine).toHaveBeenCalledWith(PEER_ID);
  });

  it("marks partial/unreachable audit honestly with the per-machine availability strip", async () => {
    const { status, view } = statusOf();
    const raw = rawAudit([rawLine({ trace: "trace-1" })], {
      partial: true,
      members: [
        { id: THIS_ID, name: "DESKTOP-84T3LIN", reachable: true, rows: 1, observed_ms: Date.now() - 500, error: null },
        { id: PEER_ID, name: "DESKTOP-9VH92BJ", reachable: false, rows: 0, observed_ms: Date.now() - 500, error: "unreachable" }
      ],
      unreachable: [{ id: PEER_ID, name: "DESKTOP-9VH92BJ", error: "unreachable" }]
    });
    const fetch = makeFetch((url) => (url.startsWith("/api/group/audit") ? reply(200, raw) : reply(404, {})));
    const { container } = renderActivity(status, view, fetch.fn);
    await screen.findByRole("table");
    const partial = container.querySelector('[data-lf-audit-partial="true"]') as HTMLElement;
    expect(partial).toHaveTextContent("From reachable machines only — not a complete record.");
    expect(partial).toHaveTextContent("Unreachable: DESKTOP-9VH92BJ (unreachable).");
    expect(partial).toHaveTextContent("Observed");
    const strip = container.querySelector('[data-lf-audit-members="true"]') as HTMLElement;
    expect(strip).toHaveTextContent("Machines read");
    const self = strip.querySelector(`[data-lf-audit-member="${THIS_ID}"]`) as HTMLElement;
    expect(self).toHaveAttribute("data-lf-audit-member-reachable", "true");
    expect(self).toHaveTextContent("Reachable");
    expect(self).toHaveTextContent("1 row");
    const peer = strip.querySelector(`[data-lf-audit-member="${PEER_ID}"]`) as HTMLElement;
    expect(peer).toHaveAttribute("data-lf-audit-member-reachable", "false");
    expect(peer).toHaveTextContent("Unreachable");
    expect(peer).toHaveTextContent("unreachable");
  });

  it("separates the empty states: no calls yet, no peers reachable, and no filter matches", async () => {
    // No calls yet (peers reachable).
    const { status, view } = statusOf();
    const noCalls = makeFetch((url) =>
      url.startsWith("/api/group/audit") ? reply(200, rawAudit([])) : reply(404, {})
    );
    const first = renderActivity(status, view, noCalls.fn);
    expect(await screen.findByText(/No group calls yet\./)).toBeInTheDocument();
    expect(first.container.querySelector('[data-lf-audit-empty="no-calls"]')).toBeTruthy();
    first.unmount();

    // No peers reachable to read activity from.
    const noPeers = makeFetch((url) =>
      url.startsWith("/api/group/audit")
        ? reply(
            200,
            rawAudit([], {
              partial: true,
              members: [
                { id: THIS_ID, name: "DESKTOP-84T3LIN", reachable: true, rows: 0, observed_ms: Date.now() - 500, error: null },
                { id: PEER_ID, name: "DESKTOP-9VH92BJ", reachable: false, rows: 0, observed_ms: Date.now() - 500, error: "unreachable" }
              ],
              unreachable: [{ id: PEER_ID, name: "DESKTOP-9VH92BJ", error: "unreachable" }]
            })
          )
        : reply(404, {})
    );
    const second = renderActivity(status, view, noPeers.fn);
    expect(await screen.findByText(/No peers reachable to read activity from\./)).toBeInTheDocument();
    expect(second.container.querySelector('[data-lf-audit-empty="no-peers"]')).toBeTruthy();
    second.unmount();

    // Rows exist, but the failed-only filter matches none.
    const withOk = makeFetch((url) =>
      url.startsWith("/api/group/audit")
        ? reply(200, rawAudit([rawLine({ trace: "trace-ok", outcome: "ok", status: 200 })]))
        : reply(404, {})
    );
    const third = renderActivity(status, view, withOk.fn);
    await screen.findByRole("table");
    fireEvent.change(screen.getByLabelText("Outcome filter"), { target: { value: "failed" } });
    expect(screen.getByText("No calls match these filters.")).toBeInTheDocument();
    expect(third.container.querySelector('[data-lf-audit-empty="filters"]')).toBeTruthy();
    // The target filter also narrows without a new read.
    fireEvent.change(screen.getByLabelText("Outcome filter"), { target: { value: "all" } });
    expect(screen.getByRole("table")).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("Target machine filter"), { target: { value: OLD_ID } });
    expect(screen.getByText("No calls match these filters.")).toBeInTheDocument();
    expect(withOk.calls).toHaveLength(1);
  });

  it("names the pending 501 audit_not_available state and recovers through Sync + Retry", async () => {
    const { status, view } = statusOf();
    let auditCalls = 0;
    const fetch = makeFetch((url) => {
      if (url === "/api/group/sync") return reply(200, syncOk);
      if (url.startsWith("/api/group/audit")) {
        auditCalls += 1;
        if (auditCalls === 1) {
          return reply(501, { error: "audit_not_available", message: "audit fanout is not wired on this build" });
        }
        return reply(200, rawAudit([rawLine({ trace: "trace-recovered" })]));
      }
      return reply(404, {});
    });
    const onRefresh = vi.fn();
    const { container } = renderActivity(status, view, fetch.fn, { onRefresh });
    const unavailable = await screen.findByText(
      "Group activity is not available on this build yet: the audit fanout from peers is still being finished. No rows are shown rather than an empty record."
    );
    expect(unavailable).toBeInTheDocument();
    expect(container.querySelector('[data-lf-audit-unavailable="audit_not_available"]')).toBeTruthy();
    expect(screen.queryByRole("table")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    await screen.findByRole("table");
    expect(auditCalls).toBe(2);
    expect(fetch.calls.some((call) => call.url === "/api/group/sync" && call.method === "POST")).toBe(true);
    expect(onRefresh).toHaveBeenCalledTimes(1);
    expect(container.querySelector('[data-lf-activity-row="trace-recovered"]')).toBeTruthy();
  });

  it("names failed (rate-limited) and unavailable audit reads with Retry and kept bounds", async () => {
    const { status, view } = statusOf();
    const limited = makeFetch((url) =>
      url.startsWith("/api/group/audit")
        ? reply(429, { error: "rate_limited", message: "slow down", retry_after_ms: 3000 })
        : reply(200, syncOk)
    );
    const first = renderActivity(status, view, limited.fn);
    expect(
      await screen.findByText("The group service rate-limited this audit read. Retry after 3 s.")
    ).toBeInTheDocument();
    expect(first.container.querySelector('[data-lf-audit-failed="true"]')).toBeTruthy();
    first.unmount();

    const gone = makeFetch((url) =>
      url.startsWith("/api/group/audit") ? reply(404, { error: "not_found", message: "no audit route" }) : reply(200, syncOk)
    );
    const second = renderActivity(status, view, gone.fn);
    expect(
      await screen.findByText(/Group activity is not available on this build's group service \(HTTP 404\)/)
    ).toBeInTheDocument();
    expect(second.container.querySelector('[data-lf-audit-unavailable="true"]')).toBeTruthy();
  });

  it("manual refresh syncs first, re-reads audit once, marks staleness and retention, and surfaces a sync failure", async () => {
    const { status, view } = statusOf({ sync: freshSync({ state: "stale", pending_ops: 1 }) });
    let syncAttempt = 0;
    const fetch = makeFetch((url) => {
      if (url === "/api/group/sync") {
        syncAttempt += 1;
        if (syncAttempt === 1) return reply(200, syncOk);
        return reply(429, { error: "rate_limited", message: "slow down", retry_after_ms: 4000 });
      }
      if (url.startsWith("/api/group/audit")) return reply(200, rawAudit([rawLine({ trace: "trace-refresh" })]));
      return reply(404, {});
    });
    const onRefresh = vi.fn();
    const { container } = renderActivity(status, view, fetch.fn, { onRefresh });
    await screen.findByRole("table");
    await waitFor(() => expect(container.querySelector('[data-lf-audit-stale="true"]')).toBeTruthy());
    expect(container.querySelector('[data-lf-audit-stale="true"]')).toHaveTextContent(
      "This machine has not merged the latest group state; rows and peer availability may be incomplete until it syncs"
    );
    expect(container.querySelector('[data-lf-audit-observed="true"]')).toHaveTextContent("token epoch 2");
    // Wait for the initial loading state to clear before the manual refresh.
    await waitFor(() =>
      expect((screen.getByRole("button", { name: "Refresh" }) as HTMLButtonElement).disabled).toBe(false)
    );
    fireEvent.click(screen.getByRole("button", { name: "Refresh" }));
    await waitFor(() => expect(onRefresh).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(fetch.calls.filter((call) => call.url.startsWith("/api/group/audit")).length).toBe(2));
    expect(fetch.calls.filter((call) => call.url === "/api/group/sync")).toHaveLength(1);
    // A second refresh whose sync is rate-limited keeps the named sync error and still re-reads the audit.
    await waitFor(() =>
      expect((screen.getByRole("button", { name: "Refresh" }) as HTMLButtonElement).disabled).toBe(false)
    );
    fireEvent.click(screen.getByRole("button", { name: "Refresh" }));
    await screen.findByText(/rate-limited sync requests\. Retry after 4 s\./);
    await waitFor(() => expect(fetch.calls.filter((call) => call.url.startsWith("/api/group/audit")).length).toBe(3));
    expect(onRefresh).toHaveBeenCalledTimes(2);
    // The table still shows the rows from the re-read after the sync failure.
    expect(container.querySelector('[data-lf-activity-row="trace-refresh"]')).toBeTruthy();
  });

  it("renders a removed machine local-only and issues no audit read", () => {
    const { status, view } = statusOf({ joined: false, removed: true, removed_at_ms: EARLIER });
    const fetch = makeFetch(() => reply(500, {}));
    const { container } = renderActivity(status, view, fetch.fn);
    expect(container.querySelector('[data-lf-fleet-local-only="true"]')).toHaveTextContent("Removed from the group");
    expect(fetch.calls).toEqual([]);
  });
});

// ── LocalAccess ─────────────────────────────────────────────────────────────────────────────────

const LOCAL_ENDPOINT = "http://127.0.0.1:7737/mcp";
const GROUP_ENDPOINT = "http://127.0.0.1:7737/mcp/all";

function renderAccess(
  status: HostlessStatus,
  view: GroupView,
  fetchFn: FetchLike,
  overrides: Partial<ComponentProps<typeof LocalAccess>> = {}
) {
  const props = {
    status,
    view,
    thisId: THIS_ID,
    thisName: "DESKTOP-84T3LIN",
    localEndpoint: LOCAL_ENDPOINT,
    tokenFile: "/home/operator/.summrise/install-token",
    tokenCommand: "summrise token show",
    groupEndpoint: GROUP_ENDPOINT,
    fetchFn,
    onChanged: vi.fn(),
    onOpenGroupPanel: vi.fn(),
    onOpenRecovery: vi.fn(),
    onOpenActivity: vi.fn(),
    ...overrides
  };
  const utils = render(<LocalAccess {...props} />);
  return { ...utils, props };
}

describe("LocalAccess", () => {
  it("gates a member behind the admin-only notice, issues no token read, and explains the MCP doors without host surfaces", () => {
    const { status, view } = memberStatus();
    const fetch = okFetch();
    const { container } = renderAccess(status, view, fetch.fn);
    expect(container.querySelector('[data-lf-access-admin-gate="member"]')).toHaveTextContent(
      "Only a group admin can view or mint AI tokens."
    );
    expect(container.querySelector('[data-lf-access-admin-gate="member"]')).toHaveTextContent(
      "Ask an admin to mint a fleet token with an explicit machine list"
    );
    // No token read, no table, no mint form, no picker for a member.
    expect(fetch.calls).toEqual([]);
    expect(screen.queryByRole("table")).toBeNull();
    expect(screen.queryByRole("button", { name: "Mint token" })).toBeNull();
    expect(container.querySelector('[data-lf-token-device-picker="true"]')).toBeNull();
    // Both endpoints and the page's own direct path are explained, with the fleet-token limits.
    const mcp = container.querySelector('[data-lf-mcp-section="access"]') as HTMLElement;
    expect(mcp).toHaveTextContent(LOCAL_ENDPOINT);
    expect(mcp).toHaveTextContent(GROUP_ENDPOINT);
    expect(mcp).toHaveTextContent("POST /api/group/mcp");
    expect(mcp).toHaveTextContent("Reaches only the machines the fleet token names · fleet token minted under AI tokens.");
    expect(mcp).toHaveTextContent("AI clients only — the page never uses this token");
    expect(mcp).toHaveTextContent(
      "The token\u2019s device argument picks the target; a call is refused unless the token names that machine."
    );
    expect(mcp).toHaveTextContent("each call goes directly from this machine to the target machine (one hop, no relay)");
    expect(mcp).toHaveTextContent("If the target is offline or slow, the call fails as a named target-unreachable or timeout state");
    expect(mcp).toHaveTextContent("never calls /mcp/all");
    expect(mcp).toHaveTextContent("from /home/operator/.summrise/install-token");
    const text = container.textContent ?? "";
    for (const banned of [
      "host_peer_id",
      "group host",
      "Group host",
      "Group address",
      "host address",
      "Host unreachable",
      "host-down",
      "MCP (all machines)",
      "all group machines",
      "any machine in",
      "every machine in",
      "/mcp/:device",
      "custody ceremonies"
    ]) {
      expect(text, `access must not say ${banned}`).not.toContain(banned);
    }
  });

  it("lists admin tokens with explicit scopes, tools/changes, epoch/issuer, expiry, not-tracked last-used and retired device-token note", async () => {
    const { status, view } = statusOf();
    const raw = rawTokens([
      rawToken({
        id: "tok-1",
        name: "work-dsh-mcp",
        device_ids: [THIS_ID, PEER_ID],
        tools: ["files.list", "terminal.create"],
        allow_destructive: true,
        expires_ms: Date.now() + 86_400_000
      }),
      rawToken({
        id: "tok-2",
        name: "readonly-agent",
        device_ids: [OLD_ID],
        tools: [],
        allow_destructive: false,
        expires_ms: Date.now() - 3600_000,
        epoch: 1
      }),
      rawToken({
        id: "tok-3",
        name: "old-agent",
        device_ids: [OLD_ID],
        revoked: true,
        revoked_ms: Date.now() - 60_000
      }),
      rawToken({ id: "tok-4", name: "retired-device", kind: "device", device_ids: [PEER_ID] })
    ]);
    const fetch = makeFetch((url) => {
      if (url === "/api/group/tokens") return reply(200, raw);
      return reply(404, {});
    });
    const { container } = renderAccess(status, view, fetch.fn);
    await screen.findByRole("table");
    expect(fetch.calls).toEqual([{ url: "/api/group/tokens", method: "GET", body: null }]);
    // The retired device-kind token is absent and named in the note instead.
    expect(container.querySelectorAll("[data-lf-token-row]")).toHaveLength(3);
    expect(container.querySelector('[data-lf-token-row="tok-4"]')).toBeNull();
    expect(container.querySelector('[data-lf-retired-tokens="true"]')).toHaveTextContent(
      "Legacy device tokens were retired; they are not shown here."
    );
    const first = container.querySelector('[data-lf-token-row="tok-1"]') as HTMLElement;
    expect(first.querySelector('[data-lf-token-scope]')).toHaveTextContent(
      `2 machines · DESKTOP-84T3LIN (${shortId(THIS_ID)}), DESKTOP-9VH92BJ (${shortId(PEER_ID)})`
    );
    expect(first.querySelector('[data-lf-token-scope]')).not.toHaveTextContent(/all/i);
    expect(first).toHaveTextContent("files.list, terminal.create");
    expect(first).toHaveTextContent("destructive allowed");
    expect(first).toHaveTextContent("Epoch 2 · issuer DESKTOP-84T3LIN");
    expect(first.querySelector('[data-lf-token-expires="true"]')).toHaveTextContent(clockTime(Date.now() + 86_400_000));
    expect(first.querySelector('[data-lf-last-used="not-tracked"]')).toHaveTextContent("Not tracked — see Activity");
    expect(first).toHaveTextContent("Active");
    const second = container.querySelector('[data-lf-token-row="tok-2"]') as HTMLElement;
    expect(second.querySelector('[data-lf-token-scope]')).toHaveTextContent(`1 machine · DESKTOP-OLD (${shortId(OLD_ID)})`);
    expect(second).toHaveTextContent("All registry tools");
    expect(second).toHaveTextContent("read-only");
    expect(second).toHaveTextContent("Epoch 1 · issuer DESKTOP-84T3LIN");
    expect(second).toHaveTextContent("Expired");
    const third = container.querySelector('[data-lf-token-row="tok-3"]') as HTMLElement;
    expect(third).toHaveTextContent("Revoked");
    expect(third.querySelector("[data-lf-token-revoke]")).toBeNull();
    // No all-machines claims for scope.
    expect(container.textContent).not.toContain("all group machines");
    // The epoch/anchor card is populated from status facts (no compat read needed).
    const epochCard = container.querySelector('[data-lf-access-epoch="true"]') as HTMLElement;
    expect(epochCard).toHaveTextContent("Token epoch");
    expect(epochCard.querySelector('[data-lf-access-epoch-value="true"]')).toHaveTextContent("2");
    expect(epochCard.querySelector('[data-lf-access-anchor="true"]')).toHaveTextContent("Configured · sha256:abcd1234");
    expect(epochCard).toHaveTextContent(
      "Advancing the token epoch invalidates every existing fleet token and page grant — re-mint tokens after an epoch change."
    );
    expect(epochCard).toHaveTextContent("Anchor recovery is signed offline with the anchor key");
    expect(epochCard).toHaveTextContent("The page never holds the anchor private key.");
    expect(epochCard.querySelector('[data-lf-access-migration="none"]')).toHaveTextContent(
      "Created as a hostless group: each fleet token is scoped to an explicit machine list."
    );
    expect(fetch.calls.some((call) => call.url === "/api/group/epoch")).toBe(false);
  });

  it("shows the 403 admin-only gate when an admin's token read is refused by the server", async () => {
    const { status, view } = statusOf();
    const fetch = makeFetch((url) =>
      url === "/api/group/tokens"
        ? reply(403, { error: "admin_required", message: "only a group admin can list tokens" })
        : reply(404, {})
    );
    const { container } = renderAccess(status, view, fetch.fn);
    expect(await screen.findByText("Only a group admin can view or mint AI tokens.")).toBeInTheDocument();
    expect(container.querySelector('[data-lf-access-admin-gate="role"]')).toBeTruthy();
    expect(container.querySelector('[data-lf-token-form="true"]')).toBeNull();
    expect(container.querySelector("[data-lf-token-row]")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    await waitFor(() => expect(fetch.calls.filter((call) => call.url === "/api/group/tokens")).toHaveLength(2));
  });

  it("mints with an explicit machine picker, refuses an empty scope locally, reveals the token once and never stores it", async () => {
    const { status, view } = statusOf();
    const mintedRecord = {
      id: "tok-2",
      name: "work-dsh-mcp",
      kind: "fleet",
      device_ids: [THIS_ID],
      tools: [],
      allow_destructive: true,
      created_ms: Date.now(),
      expires_ms: null,
      issuer: THIS_ID,
      epoch: 2,
      revoked: false,
      revoked_ms: null
    };
    const fetch = makeFetch((url, init) => {
      if (url === "/api/group/tokens" && (init?.method ?? "GET") === "GET") {
        return reply(200, rawTokens([rawToken({ id: "tok-1" }), mintedRecord]));
      }
      if (url === "/api/group/tokens" && init?.method === "POST") {
        return reply(200, {
          token: "srm_once_secret_value_123",
          token_record: mintedRecord,
          state: "applied",
          pending_sync: false
        });
      }
      return reply(404, {});
    });
    const onChanged = vi.fn();
    const { container } = renderAccess(status, view, fetch.fn, { onChanged });
    await screen.findByRole("table");
    // Nothing is pre-selected: the page never auto-fills all machines.
    const boxes = Array.from(
      container.querySelectorAll('[data-lf-token-picker] input[type="checkbox"], [data-lf-token-device-picker="true"] input[type="checkbox"]')
    ) as HTMLInputElement[];
    expect(boxes).toHaveLength(3);
    expect(boxes.every((box) => !box.checked)).toBe(true);
    const mint = screen.getByRole("button", { name: "Mint token" }) as HTMLButtonElement;
    expect(mint).toBeDisabled();
    expect(container.querySelector('[data-lf-token-scope-hint="true"]')).toHaveTextContent(
      "Choose at least one machine — the all-machines scope is retired."
    );
    // A direct submit with no selection is refused locally: nothing is posted.
    const form = container.querySelector('[data-lf-token-form="true"]') as HTMLFormElement;
    fireEvent.change(screen.getByLabelText("Token name"), { target: { value: "work-dsh-mcp" } });
    expect((screen.getByRole("button", { name: "Mint token" }) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.submit(form);
    expect(await screen.findByText(/Choose at least one machine for this token; the all-machines scope is retired\. Nothing was sent\./)).toBeInTheDocument();
    expect(fetch.calls.filter((call) => call.method === "POST")).toHaveLength(0);
    // Check exactly one machine; the others stay unchecked.
    fireEvent.click(container.querySelector(`[data-lf-token-device="${THIS_ID}"]`) as HTMLInputElement);
    const boxesAfter = Array.from(
      container.querySelectorAll('[data-lf-token-device-picker="true"] input[type="checkbox"]')
    ) as HTMLInputElement[];
    expect(boxesAfter.map((box) => box.checked)).toEqual([true, false, false]);
    expect((screen.getByRole("button", { name: "Mint token" }) as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(screen.getByLabelText("Allow tools that can change machines"));
    fireEvent.change(screen.getByLabelText("Token expiry"), { target: { value: "3600" } });
    fireEvent.click(screen.getByRole("button", { name: "Mint token" }));
    const reveal = await screen.findByText("srm_once_secret_value_123");
    expect(reveal).toBeInTheDocument();
    const post = fetch.calls.find((call) => call.method === "POST");
    expect(post).toMatchObject({
      url: "/api/group/tokens",
      body: { name: "work-dsh-mcp", device_ids: [THIS_ID], allow_destructive: true, expires_in_s: 3600 }
    });
    expect(JSON.stringify(post!.body)).not.toContain(OLD_ID);
    expect(JSON.stringify(post!.body)).not.toContain(PEER_ID);
    // Reveal card copy, one-time wording and storage hygiene.
    const created = container.querySelector('[data-lf-created-token="true"]') as HTMLElement;
    expect(created).toHaveTextContent("Copy this token now: it is shown once and never again; this page does not store it or log it.");
    expect(created).toHaveTextContent("Scope: 1 machine · DESKTOP-84T3LIN");
    expect(created).toHaveTextContent("Fleet tokens are AI-client credentials only.");
    expect(window.localStorage.length).toBe(0);
    expect(window.sessionStorage.length).toBe(0);
    expect(document.body.textContent).not.toMatch(/srm_once_secret_value_123[\s\S]{0,20}work-dsh-mcp.*srm_once_secret_value_123/);
    // The form reset: name empty, selection empty (no auto all-machines fill), controls reset.
    expect((screen.getByLabelText("Token name") as HTMLInputElement).value).toBe("");
    const boxesReset = Array.from(
      container.querySelectorAll('[data-lf-token-device-picker="true"] input[type="checkbox"]')
    ) as HTMLInputElement[];
    expect(boxesReset.every((box) => !box.checked)).toBe(true);
    expect((screen.getByLabelText("Allow tools that can change machines") as HTMLInputElement).checked).toBe(false);
    expect(onChanged).toHaveBeenCalledTimes(1);
    await waitFor(
      () =>
        expect(
          fetch.calls.filter((call) => call.url === "/api/group/tokens" && call.method === "GET").length
        ).toBe(2)
    );
    // Dismiss clears the plaintext from the DOM; storage stays empty.
    fireEvent.click(screen.getByRole("button", { name: "Dismiss" }));
    expect(screen.queryByText("srm_once_secret_value_123")).toBeNull();
    expect(container.querySelector('[data-lf-created-token="true"]')).toBeNull();
    expect(window.localStorage.length).toBe(0);
    expect(window.sessionStorage.length).toBe(0);
  });

  it("shows a pending-sync mint warning and a missing-token value honestly", async () => {
    const { status, view } = statusOf();
    let minted = 0;
    const fetch = makeFetch((url, init) => {
      if (url === "/api/group/tokens" && (init?.method ?? "GET") === "GET") {
        return reply(200, rawTokens([rawToken({ id: "tok-1" })]));
      }
      if (url === "/api/group/tokens" && init?.method === "POST") {
        minted += 1;
        if (minted === 1) {
          return reply(200, {
            token: "srm_pending_123",
            token_record: { id: "tok-3", name: "pending-agent", device_ids: [THIS_ID] },
            state: "pending_sync",
            pending_sync: true
          });
        }
        return reply(200, { token_record: { id: "tok-4", name: "no-value", device_ids: [THIS_ID] }, state: "applied" });
      }
      return reply(404, {});
    });
    const { container } = renderAccess(status, view, fetch.fn);
    await screen.findByRole("table");
    fireEvent.change(screen.getByLabelText("Token name"), { target: { value: "pending-agent" } });
    fireEvent.click(container.querySelector(`[data-lf-token-device="${THIS_ID}"]`) as HTMLInputElement);
    fireEvent.click(screen.getByRole("button", { name: "Mint token" }));
    expect(await screen.findByText("srm_pending_123")).toBeInTheDocument();
    expect(container.querySelector('[data-lf-token-pending-sync="true"]')).toHaveTextContent(
      "The mint is pending sync; an admin change landing first may drop it."
    );
    fireEvent.click(screen.getByRole("button", { name: "Dismiss" }));
    fireEvent.change(screen.getByLabelText("Token name"), { target: { value: "no-value" } });
    fireEvent.click(container.querySelector(`[data-lf-token-device="${THIS_ID}"]`) as HTMLInputElement);
    fireEvent.click(screen.getByRole("button", { name: "Mint token" }));
    expect(
      await screen.findByText("The group did not return the token value; revoke this token and mint again.")
    ).toBeInTheDocument();
    expect(container.querySelector('[data-lf-token-reveal="true"]')).toBeNull();
  });

  it("refuses an empty name locally and maps mint refusals to named states with Retry and pointers", async () => {
    const { status, view } = statusOf();
    let attempts = 0;
    const fetch = makeFetch((url, init) => {
      if (url === "/api/group/tokens" && (init?.method ?? "GET") === "GET") {
        return reply(200, rawTokens([]));
      }
      if (url === "/api/group/tokens" && init?.method === "POST") {
        attempts += 1;
        if (attempts === 1) {
          return reply(409, { error: "admin_change_in_progress", message: "finish the pending change first" });
        }
        if (attempts === 2) {
          return reply(409, { error: "anchor_recovery_required", message: "recovery required" });
        }
        return reply(403, { error: "admin_required", message: "only a group admin can mint tokens" });
      }
      return reply(404, {});
    });
    const onOpenGroupPanel = vi.fn();
    const onOpenRecovery = vi.fn();
    const { container } = renderAccess(status, view, fetch.fn, { onOpenGroupPanel, onOpenRecovery });
    await screen.findByText("No fleet tokens minted yet.");
    const form = container.querySelector('[data-lf-token-form="true"]') as HTMLFormElement;
    fireEvent.change(screen.getByLabelText("Token name"), { target: { value: "   " } });
    fireEvent.submit(form);
    expect(await screen.findByText("Enter a token name before minting.")).toBeInTheDocument();
    expect(fetch.calls.filter((call) => call.method === "POST")).toHaveLength(0);
    fireEvent.change(screen.getByLabelText("Token name"), { target: { value: "agent" } });
    fireEvent.click(container.querySelector(`[data-lf-token-device="${THIS_ID}"]`) as HTMLInputElement);
    fireEvent.click(screen.getByRole("button", { name: "Mint token" }));
    await screen.findByText(/Another admin change is still in progress/);
    fireEvent.click(screen.getByRole("button", { name: "Open admin changes in group panel" }));
    expect(onOpenGroupPanel).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    await screen.findByText(/This change needs anchor recovery/);
    fireEvent.click(screen.getByRole("button", { name: "Review recovery" }));
    expect(onOpenRecovery).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    await screen.findByText(/Only a group admin can mint a token\. Refresh the group state; your role may have changed\./);
    expect(attempts).toBe(3);
  });

  it("revokes through a confirm warning with cancel, already-revoked, 404-gone and 403 paths", async () => {
    const { status, view } = statusOf();
    let revokeAttempt = 0;
    const fetch = makeFetch((url, init) => {
      if (url === "/api/group/tokens" && (init?.method ?? "GET") === "GET") {
        return reply(200, rawTokens([rawToken({ id: "tok-1", name: "work-dsh-mcp" })]));
      }
      if (url === "/api/group/tokens/tok-1" && init?.method === "DELETE") {
        revokeAttempt += 1;
        if (revokeAttempt === 1) return reply(200, { revoked: true, id: "tok-1", already: false, state: "applied" });
        if (revokeAttempt === 2) return reply(200, { revoked: true, id: "tok-1", already: true });
        if (revokeAttempt === 3) return reply(404, { error: "no_such_token", message: "no such token" });
        return reply(403, { error: "admin_required", message: "only a group admin can revoke tokens" });
      }
      return reply(404, {});
    });
    const onChanged = vi.fn();
    const { container } = renderAccess(status, view, fetch.fn, { onChanged });
    await screen.findByRole("table");
    const row = container.querySelector('[data-lf-token-row="tok-1"]') as HTMLElement;
    // Cancel keeps the token and sends nothing.
    fireEvent.click(within(row).getByRole("button", { name: "Revoke" }));
    expect(container.querySelector('[data-lf-revoke-warning="true"]')).toHaveTextContent(
      "Revoke “work-dsh-mcp”? AI clients using it stop working immediately; calls already made stay in Activity."
    );
    fireEvent.click(within(row).getByRole("button", { name: "Cancel" }));
    expect(container.querySelector('[data-lf-revoke-warning="true"]')).toBeNull();
    expect(fetch.calls.filter((call) => call.method === "DELETE")).toHaveLength(0);
    // Confirm revoke.
    fireEvent.click(within(row).getByRole("button", { name: "Revoke" }));
    fireEvent.click(within(row).getByRole("button", { name: "Confirm revoke" }));
    await screen.findByText("Token revoked. AI clients using it stop working immediately.");
    expect(fetch.calls.find((call) => call.method === "DELETE")).toMatchObject({
      url: "/api/group/tokens/tok-1",
      body: null
    });
    expect(onChanged).toHaveBeenCalledTimes(1);
    expect(revokeAttempt).toBe(1);
    // Already revoked is a success notice, not an error.
    await waitFor(() =>
      expect(container.querySelector('[data-lf-tokens-refresh="true"]')).toBeTruthy()
    );
    await waitFor(() => expect(container.querySelectorAll("[data-lf-token-row]")).toHaveLength(1));
    await waitFor(() =>
      expect((screen.getByRole("button", { name: "Revoke" }) as HTMLButtonElement).disabled).toBe(false)
    );
    fireEvent.click(screen.getByRole("button", { name: "Revoke" }));
    fireEvent.click(screen.getByRole("button", { name: "Confirm revoke" }));
    await screen.findByText("That token was already revoked; it is gone from the active list.");
    // A 404 means it is gone: refresh and notice, no error.
    await waitFor(() =>
      expect((screen.getByRole("button", { name: "Revoke" }) as HTMLButtonElement).disabled).toBe(false)
    );
    fireEvent.click(screen.getByRole("button", { name: "Revoke" }));
    fireEvent.click(screen.getByRole("button", { name: "Confirm revoke" }));
    await screen.findByText("That token is no longer in the group state; the list was refreshed.");
    expect(container.querySelector('[data-lf-access-error="true"]')).toBeNull();
    // A 403 on revoke is a named admin-only error with Retry.
    await waitFor(() =>
      expect((screen.getByRole("button", { name: "Revoke" }) as HTMLButtonElement).disabled).toBe(false)
    );
    fireEvent.click(screen.getByRole("button", { name: "Revoke" }));
    fireEvent.click(screen.getByRole("button", { name: "Confirm revoke" }));
    await screen.findByText(/Only a group admin can revoke this token\./);
    expect(container.querySelector('[data-lf-access-error="true"]')).toBeTruthy();
    expect(revokeAttempt).toBe(4);
  });

  it("renders epoch/anchor/migration with alias fallback, unconfigured anchor, conflict pause and legacy config notes", async () => {
    // Migration facts on status: no compat epoch read is issued.
    const migrated = statusOf({
      token_epoch: 2,
      migration: {
        migrated: true,
        from: "2.2.0 host",
        epoch: 2,
        bundle_hash: "abc123def456",
        migrated_ms: Date.now() - 86_400_000,
        pilot: true
      },
      legacy: { host_config_present: true, host_authority: "retired" }
    });
    const fetch = makeFetch((url) => (url === "/api/group/tokens" ? reply(200, rawTokens([])) : reply(404, {})));
    const first = renderAccess(migrated.status, migrated.view, fetch.fn);
    await screen.findByText("No fleet tokens minted yet.");
    const card = first.container.querySelector('[data-lf-access-epoch="true"]') as HTMLElement;
    expect(card.querySelector('[data-lf-access-migration="true"]')).toHaveTextContent(
      "Migrated from 2.2.0 host · epoch 2 · pilot group."
    );
    expect(card.querySelector('[data-lf-access-migration="true"]')).toHaveTextContent("Pilot group.");
    expect(card.querySelector('[data-lf-access-migration="true"]')).toHaveTextContent(
      "Legacy device tokens were retired; re-mint them as fleet tokens or use local /mcp."
    );
    expect(card.querySelector('[data-lf-access-legacy-config="true"]')).toHaveTextContent(
      "This machine still has a 2.2.0 host group config. The old authority is retired"
    );
    expect(fetch.calls.some((call) => call.url === "/api/group/epoch")).toBe(false);
    first.unmount();

    // No epoch/anchor/migration facts on status: the compat alias is read and fills the card.
    const alias = statusOf({
      token_epoch: undefined,
      anchor: { configured: false, pubkey: null, fingerprint: null },
      migration: null,
      fence_id: undefined,
      generation: undefined
    });
    const aliasFetch = makeFetch((url) => {
      if (url === "/api/group/epoch") {
        return reply(200, {
          epoch: 3,
          state: "fresh",
          anchor_pubkey: ANCHOR,
          anchor_configured: true,
          anchor_fingerprint: "sha256:alias",
          fence_id: FENCE_ID,
          generation: 7,
          custody: "anchor"
        });
      }
      if (url === "/api/group/tokens") return reply(200, rawTokens([]));
      return reply(404, {});
    });
    const second = renderAccess(alias.status, alias.view, aliasFetch.fn);
    await screen.findByText("No fleet tokens minted yet.");
    await waitFor(() =>
      expect(second.container.querySelector('[data-lf-access-epoch-value="true"]')).toHaveTextContent("3")
    );
    expect(aliasFetch.calls.some((call) => call.url === "/api/group/epoch")).toBe(true);
    expect(second.container.querySelector('[data-lf-access-anchor="true"]')).toHaveTextContent("Configured");
    expect(second.container.querySelector('[data-lf-access-generation="true"]')).toHaveTextContent(`7 · fence ${shortId(FENCE_ID)}`);
    second.unmount();

    // Alias failure keeps status facts and names the unavailable read.
    const aliasFails = makeFetch((url) => {
      if (url === "/api/group/epoch") return reply(404, { error: "not_found", message: "no epoch route" });
      if (url === "/api/group/tokens") return reply(200, rawTokens([]));
      return reply(404, {});
    });
    const third = renderAccess(alias.status, alias.view, aliasFails.fn);
    await screen.findByText("No fleet tokens minted yet.");
    expect(await screen.findByText(/Epoch and anchor facts are not available from this build's group service/)).toBeInTheDocument();
    expect(third.container.querySelector('[data-lf-access-epoch-value="true"]')).toHaveTextContent("—");
    third.unmount();

    // Unconfigured anchor + recovery needed: the break-glass gap and paused admin changes are named.
    const broken = statusOf({
      anchor: { configured: false, pubkey: null, fingerprint: null },
      recovery: { needed: true, reason: "lost_admin", pending: null }
    });
    const brokenFetch = makeFetch((url) => (url === "/api/group/tokens" ? reply(200, rawTokens([])) : reply(404, {})));
    const fourth = renderAccess(broken.status, broken.view, brokenFetch.fn);
    await screen.findByText("No fleet tokens minted yet.");
    const brokenCard = fourth.container.querySelector('[data-lf-access-epoch="true"]') as HTMLElement;
    expect(brokenCard.querySelector('[data-lf-access-anchor-missing="true"]')).toHaveTextContent(
      "No recovery anchor is on record for this group."
    );
    expect(brokenCard.querySelector('[data-lf-access-recovery-needed="true"]')).toHaveTextContent(
      "Admin changes are paused until an anchor-signed recovery change is imported under Recovery."
    );
    expect(brokenCard.querySelector('[data-lf-access-anchor="true"]')).toHaveTextContent("Not configured");
    fourth.unmount();

    // Epoch mismatch and pending token ops are named on the list.
    const mismatch = statusOf({ token_epoch: 3 });
    const mismatchFetch = makeFetch((url) =>
      url === "/api/group/tokens"
        ? reply(200, rawTokens([rawToken({ id: "tok-1", epoch: 2 })], { token_epoch: 2, pending_ops: 2 }))
        : reply(404, {})
    );
    const fifth = renderAccess(mismatch.status, mismatch.view, mismatchFetch.fn);
    await screen.findByRole("table");
    expect(fifth.container.querySelector('[data-lf-token-epoch-warning="true"]')).toHaveTextContent(
      "Fleet tokens are at epoch 2, but the group is at epoch 3."
    );
    expect(fifth.container.querySelector('[data-lf-token-pending-ops="true"]')).toHaveTextContent(
      "2 token changes still syncing"
    );
    expect((fifth.container.querySelector('[data-lf-access-epoch-value="true"]') as HTMLElement)).toHaveTextContent("3");
  });

  it("renders the epoch card actions and a removed machine local-only with no token read", () => {
    const { status, view } = statusOf();
    const fetch = makeFetch((url) => (url === "/api/group/tokens" ? reply(200, rawTokens([])) : reply(404, {})));
    const onOpenGroupPanel = vi.fn();
    const onOpenRecovery = vi.fn();
    const onOpenActivity = vi.fn();
    const first = renderAccess(status, view, fetch.fn, { onOpenGroupPanel, onOpenRecovery, onOpenActivity });
    fireEvent.click(screen.getByRole("button", { name: "Open group panel" }));
    fireEvent.click(screen.getByRole("button", { name: "Open Recovery" }));
    fireEvent.click(screen.getByRole("button", { name: "Open Activity" }));
    expect(onOpenGroupPanel).toHaveBeenCalledTimes(1);
    expect(onOpenRecovery).toHaveBeenCalledTimes(1);
    expect(onOpenActivity).toHaveBeenCalledTimes(1);
    first.unmount();

    const removed = statusOf({ joined: false, removed: true, removed_at_ms: EARLIER });
    const removedFetch = makeFetch(() => reply(500, {}));
    const second = renderAccess(removed.status, removed.view, removedFetch.fn);
    expect(second.container.querySelector('[data-lf-fleet-local-only="true"]')).toHaveTextContent(
      "Removed from the group"
    );
    expect(removedFetch.calls).toEqual([]);
    expect(screen.queryByRole("table")).toBeNull();
  });
});

// ── Standalone card, shell, and pure helpers ────────────────────────────────────────────────────

describe("McpClientsCard and FleetPage", () => {
  it("renders both AI doors and the page direct path without all-machines or host wording", () => {
    const { container } = render(
      <McpClientsCard
        localEndpoint={LOCAL_ENDPOINT}
        tokenFile={null}
        tokenCommand={null}
        groupName="Local"
        groupEndpoint={GROUP_ENDPOINT}
        slot="panel"
      />
    );
    expect(container.querySelector('[data-lf-mcp-local="true"]')).toHaveTextContent(LOCAL_ENDPOINT);
    expect(container.querySelector('[data-lf-mcp-group="true"]')).toHaveTextContent(GROUP_ENDPOINT);
    expect(container.querySelector('[data-lf-mcp-group-label="true"]')).toHaveTextContent("Group · Local");
    expect(container.querySelector('[data-lf-mcp-group-copy="true"]')).toHaveTextContent(
      "Reaches only the machines the fleet token names"
    );
    expect(container.querySelector('[data-lf-mcp-page-path="true"]')).toHaveTextContent("POST /api/group/mcp");
    expect(container.querySelector('[data-lf-mcp-page-path="true"]')).toHaveTextContent("one hop, no relay");
    expect(container.querySelector('[data-lf-mcp-page-path="true"]')).toHaveTextContent("never calls /mcp/all");
    expect(container.textContent).not.toContain("MCP (all machines)");
    expect(container.textContent).not.toContain("all group machines");
    expect(container.textContent).not.toContain("/mcp/:device");
    expect(container.textContent).not.toContain("host_peer_id");
  });

  it("draws the page shell with descriptions and an optional sync badge", () => {
    render(
      <FleetPage page="machines" groupName="Local" syncBadge={<span>Out of sync</span>}>
        <p>body</p>
      </FleetPage>
    );
    expect(screen.getByRole("heading", { level: 1, name: "Machines" })).toBeInTheDocument();
    expect(screen.getByText('Every machine in group "Local" and its presence as seen by this machine.')).toBeInTheDocument();
    expect(screen.getByText("Out of sync")).toBeInTheDocument();
    expect(screen.getByText("body")).toBeInTheDocument();
  });
});

describe("pure helpers", () => {
  it("spells roles and presence without a host role", () => {
    expect(roleLabel("admin")).toBe("Admin");
    expect(roleLabel("member")).toBe("Member");
    expect(roleLabel("")).toBe("Member");
    expect(roleLabel("treasurer")).toBe("Treasurer");
    expect(presenceLabel("online")).toBe("Online");
    expect(presenceLabel("offline")).toBe("Offline");
    expect(presenceLabel("unknown")).toBe("Not observed yet");
    expect(presenceLabel(undefined)).toBe("Not observed yet");
  });

  it("summarises machines from canonical rows and fleet counts", () => {
    expect(membersSentence([{ presence: "online" }, { presence: "online" }, { presence: "offline" }])).toBe(
      "3 machines · 2 reachable as seen by this machine"
    );
    expect(
      membersSentence([{ presence: "online" }], { online: 2, total: 3 })
    ).toBe("3 machines · 2 reachable as seen by this machine");
    expect(membersSentence([{ presence: "online" }], { online: 1, total: 1 })).toBe(
      "1 machine · 1 reachable as seen by this machine"
    );
  });

  it("merges caller/target rows by trace with the target row authoritative", () => {
    const target = auditRow({
      trace: "trace-1",
      tsMs: 2_000,
      outcome: "ok",
      status: 200,
      tool: "files.list",
      caller: "group:caller",
      callerDeviceId: THIS_ID,
      targetDeviceId: PEER_ID,
      deviceId: PEER_ID,
      sessionId: "sess-1",
      txnId: "txn-1",
      durationMs: 42
    });
    const outbound = auditRow({
      trace: "trace-1",
      tsMs: 1_900,
      outcome: "sent_unacked",
      status: null,
      deviceId: THIS_ID,
      targetDeviceId: PEER_ID,
      caller: "",
      callerDeviceId: THIS_ID,
      durationMs: null
    });
    const merged = mergeAuditRows([outbound, target]);
    expect(merged).toHaveLength(1);
    expect(merged[0]).toMatchObject({ outcome: "ok", status: 200, durationMs: 42, txnId: "txn-1", trace: "trace-1" });
    // A sole outbound row stays sent_unacked.
    const unacked = mergeAuditRows([outbound]);
    expect(unacked).toHaveLength(1);
    expect(unacked[0].outcome).toBe("sent_unacked");
    // A target row without a caller adopts the outbound caller id; an authoritative target row wins
    // over a richer-looking caller row.
    const targetNoCaller = auditRow({
      trace: "trace-2",
      tsMs: 3_000,
      caller: "",
      callerDeviceId: null,
      targetDeviceId: PEER_ID,
      deviceId: PEER_ID,
      outcome: "refused",
      status: 403,
      sentence: "tool not in token scope"
    });
    const callerForTwo = auditRow({
      trace: "trace-2",
      tsMs: 2_900,
      caller: "group:wire",
      callerDeviceId: THIS_ID,
      targetDeviceId: PEER_ID,
      deviceId: THIS_ID,
      outcome: "sent_unacked",
      status: null
    });
    expect(mergeAuditRows([callerForTwo, targetNoCaller])[0]).toMatchObject({
      outcome: "refused",
      status: 403,
      sentence: "tool not in token scope",
      callerDeviceId: THIS_ID,
      targetDeviceId: PEER_ID
    });
    // Rows without a trace are deduplicated by an exact key and sorted newest first.
    const noTraceA = auditRow({ trace: null, tsMs: 1_000, sentence: "same" });
    const noTraceB = auditRow({ trace: null, tsMs: 1_000, sentence: "same" });
    const noTraceC = auditRow({ trace: null, tsMs: 4_000, sentence: "newer" });
    const plain = mergeAuditRows([noTraceA, noTraceB, noTraceC]);
    expect(plain).toHaveLength(2);
    expect(plain[0].sentence).toBe("newer");
  });

  it("reads per-row epoch and refusal kind when slice 3 emits them, and tolerates their absence", () => {
    const plain = auditRow({ trace: "t" });
    expect(rowEpoch(plain)).toBeNull();
    expect(rowRefusalKind(plain)).toBeNull();
    const rich = { ...auditRow({ trace: "t" }), epoch: 2, refusal_kind: "tool_not_in_scope" } as HostlessAuditRow;
    expect(rowEpoch(rich)).toBe(2);
    expect(rowRefusalKind(rich)).toBe("tool_not_in_scope");
    const camel = { ...auditRow({ trace: "t" }), refusalKind: "rate_limited" } as HostlessAuditRow;
    expect(rowRefusalKind(camel)).toBe("rate_limited");
    expect(rowEpoch({ ...plain, epoch: "2" } as unknown as HostlessAuditRow)).toBeNull();
  });

  it("maps read failures and sync failures to named sentences with Retry-After", () => {
    expect(groupReadSentence("audit", { state: "loading" })).toBeNull();
    expect(groupReadSentence("audit", { state: "ready" })).toBeNull();
    expect(
      groupReadSentence("audit", { state: "unavailable", code: "audit_not_available", status: 501 })
    ).toBe(
      "Group activity is not available on this build yet: the audit fanout from peers is still being finished. No rows are shown rather than an empty record."
    );
    expect(groupReadSentence("fleet", { state: "unavailable", status: 404, code: null })).toContain("HTTP 404");
    expect(
      groupReadSentence("tokens", { state: "failed", status: 429, code: "rate_limited", reason: "slow", retryAfterMs: 3000 })
    ).toBe("The group service rate-limited this tokens read. Retry after 3 s.");
    expect(
      groupReadSentence("tokens", { state: "failed", status: 403, code: "admin_required", reason: "no" })
    ).toBe("Only a group admin can read this tokens. This machine's role may have changed; refresh the group state.");
    expect(groupReadSentence("epoch", { state: "unavailable", status: 501, code: null })).toContain(
      "Group state facts are shown instead"
    );
    expect(syncFailureSentence({ kind: "failed", status: 429, reason: "slow", code: "rate_limited", retryAfterMs: 2000 })).toBe(
      "The group service rate-limited sync requests. Retry after 2 s."
    );
    expect(syncFailureSentence({ kind: "unavailable", status: 501, code: null })).toContain(
      "cached group facts stay on screen"
    );
    expect(actionRefusalSentence({ kind: "failed", status: 403, reason: "no", code: "admin_required", retryAfterMs: null }, "mint a token")).toContain(
      "Only a group admin can mint a token."
    );
    expect(actionRefusalSentence({ kind: "failed", status: 409, reason: "no", code: "explicit_scope_required", retryAfterMs: null }, "mint a token")).toContain(
      "the all-machines scope is retired"
    );
  });

  it("GroupError carries the slot hooks and an optional Retry", () => {
    const onRetry = vi.fn();
    const { container } = render(<GroupError message="named failure" onRetry={onRetry} slot="access" />);
    expect(container.querySelector('[data-lf-access-error="true"]')).toBeTruthy();
    expect(container.querySelector('[data-lf-fleet-error]')).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    expect(onRetry).toHaveBeenCalledTimes(1);
  });

  it("source scan: LocalFleet.tsx carries none of the retired host-shaped phrases or authorities", async () => {
    const { readFileSync } = await import("node:fs");
    const { resolve } = await import("node:path");
    const source = readFileSync(resolve(process.cwd(), "src/local/LocalFleet.tsx"), "utf8");
    expect(source).not.toMatch(/setInterval|setTimeout/);
    for (const [label, re] of [
      ["host_peer_id", /host[_ -]?peer[_ -]?id/i],
      ["hub_peer_id", /hub[_ -]?peer[_ -]?id/i],
      ["group host as authority", /\bgroup[- ]host(?:ed|s)?\b/i],
      ["host address", /\b(?:group|host) address\b/i],
      ["host unreachable / host-down", /host[ _-]?unreachable|host[ _-]?down/i],
      ["group_host_required", /group_host_required/i],
      ["MCP (all machines)", /MCP\s*[·(]\s*all machines/i],
      ["all group machines", /all group machines/i],
      ["/mcp/:device", /mcp\/(?::device|<device)/i],
      ["admin pairing", /\badmin pairing\b/i],
      ["self-hosted group", /\bself[- ]hosted\b/i]
    ]) {
      expect(source, `LocalFleet.tsx must not name ${label}`).not.toMatch(re);
    }
    // The only "host" wording left is explicitly historical (2.2.0 migration) or the "hostless" word.
    const hostLines = source.split("\n").filter((line) => /\bhost\b/i.test(line) && !/hostless/i.test(line));
    for (const line of hostLines) {
      expect(line, `unexplained host wording: ${line.trim()}`).toMatch(/2\.2\.0|legacy|retired|old authority/i);
    }
  });
});
