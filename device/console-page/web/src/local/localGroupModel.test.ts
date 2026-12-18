import { describe, expect, it } from "vitest";
import {
  deriveGroupView,
  emptyHostlessStatus,
  hostlessAuditToLegacyLines,
  hostlessFleetToLegacyMachines,
  hostlessToLegacyGroupInfo,
  hostlessTokensToLegacyTokens,
  isAnchorPubkey,
  parseHostlessAudit,
  parseHostlessFleet,
  parseHostlessInvites,
  parseHostlessProposals,
  parseHostlessRecoveryView,
  parseHostlessStatus,
  parseHostlessTokens,
  parseInviteCreated,
  parseInviteInput,
  parseRecoveryImport,
  parseSyncResult,
} from "./localGroupModel";

const SELF = "1111111111111111111111111111111111111111111111111111111111111111";
const PEER = "2222222222222222222222222222222222222222222222222222222222222222";
const ANCHOR = "3333333333333333333333333333333333333333333333333333333333333333";
const FENCE = "4444444444444444444444444444444444444444444444444444444444444444";

/** A joined hostless status; every test overrides only the state it is about. */
function joinedStatus(overrides: Record<string, unknown> = {}) {
  return {
    joined: true,
    removed: false,
    group: { id: "grp-hostless", name: "home" },
    role: "admin",
    this_device_id: SELF,
    fence_id: FENCE,
    generation: 4,
    admins: [SELF],
    policy: {
      member_page_destructive: true,
      invite_ttl_s: 600,
      page_grant_ttl_s: 300,
      max_members: 16,
      max_invites: 16,
      max_tokens: 64
    },
    token_epoch: 2,
    members: [
      { id: SELF, name: "workshop", role: "admin", is_self: true },
      { id: PEER, name: "attic", role: "member", is_self: false }
    ],
    sync: {
      state: "fresh",
      last_merged_fence: FENCE,
      last_synced_ms: 1_766_000_000_000,
      reachable_peers: 1,
      total_peers: 1,
      pending_proposals: 0,
      pending_ops: 0,
      admin_conflict: null
    },
    invite_reissue_required: false,
    invites: { live: 0, cap: 16, cleared_at_ms: null, cleared_by_fence_id: null, cleared_reason: null },
    anchor: { configured: true, pubkey: ANCHOR, fingerprint: "sha256:abcd1234" },
    recovery: { needed: false, reason: null, pending: null, last_recovery: null },
    pending_acceptance: [],
    migration: null,
    legacy: null,
    mcp: { local: "http://127.0.0.1:7777/mcp", group: "http://127.0.0.1:7777/mcp/all" },
    version: "2.2.1",
    updated_at_ms: 1_766_000_001_000,
    ...overrides
  };
}

function conflictStatus() {
  return joinedStatus({
    sync: {
      state: "stale",
      last_merged_fence: FENCE,
      last_synced_ms: 1_766_000_000_000,
      reachable_peers: 1,
      total_peers: 1,
      pending_proposals: 0,
      pending_ops: 0,
      admin_conflict: {
        generation: 5,
        base_fence_id: FENCE,
        observed_ms: 1_766_000_002_000,
        resolution: "anchor_recovery",
        candidates: [
          {
            record_id: "aaaa1111bbbb2222cccc3333dddd4444eeee5555ffff6666aaaa1111bbbb2222",
            reason: "admin.remove",
            target_device_id: PEER,
            eligible_signers: [SELF]
          },
          {
            record_id: "bbbb1111cccc2222dddd3333eeee4444ffff5555aaaa6666bbbb1111cccc2222",
            reason: "admin.add",
            target_device_id: PEER,
            eligible_signers: [SELF, PEER]
          }
        ]
      }
    },
    recovery: {
      needed: true,
      reason: "admin_conflict",
      pending: null,
      last_recovery: null
    }
  });
}

describe("parseHostlessStatus", () => {
  it("parses a joined hostless status and never carries a host field", () => {
    const parsed = parseHostlessStatus(joinedStatus({ host: "should be ignored", host_peer_id: "ignored" }));
    expect(parsed).not.toBeNull();
    expect(parsed!.hostless).toBe(true);
    expect(parsed!.joined).toBe(true);
    expect(parsed!.group).toEqual({ id: "grp-hostless", name: "home", generation: null, fenceId: null, epoch: null });
    expect(parsed!.admins).toEqual([SELF]);
    expect(parsed!.members.map((member) => [member.name, member.role, member.isSelf])).toEqual([
      ["workshop", "admin", true],
      ["attic", "member", false]
    ]);
    expect(parsed!.sync.state).toBe("fresh");
    expect(parsed!.sync.reachablePeers).toBe(1);
    expect(parsed!.sync.totalPeers).toBe(1);
    expect(parsed!.anchor).toEqual({ configured: true, pubkey: ANCHOR, fingerprint: "sha256:abcd1234" });
    expect(parsed!.mcp.local).toBe("http://127.0.0.1:7777/mcp");
    expect(parsed!.tokenEpoch).toBe(2);
    expect("host" in parsed! || "host_peer_id" in parsed!).toBe(false);
  });

  it("returns null for the 2.2.0 host-shaped status so the legacy parser stays in charge", () => {
    const legacy = {
      joined: true,
      reachable: true,
      host_peer_id: ANCHOR,
      role: "admin",
      group: { id: "grp-home", name: "home", host: ANCHOR, members: [{ id: SELF, name: "workshop", online: true }] }
    };
    expect(parseHostlessStatus(legacy)).toBeNull();
    expect(parseHostlessStatus({ joined: true, reachable: false, cached: true, host_peer_id: ANCHOR })).toBeNull();
    expect(parseHostlessStatus({ joined: false })).toBeNull();
  });

  it("parses removed local-only and left states", () => {
    const removed = parseHostlessStatus({
      joined: false,
      removed: true,
      removed_at_ms: 1_766_000_000_000,
      group: { id: "grp-hostless", name: "home" },
      epoch: 3,
      anchor: { configured: true, pubkey: ANCHOR },
      recovery: { needed: false, reason: null, pending: null, last_recovery: null },
      mcp: { local: "http://127.0.0.1:7777/mcp", group: "http://127.0.0.1:7777/mcp/all" }
    });
    expect(removed).not.toBeNull();
    expect(removed!.joined).toBe(false);
    expect(removed!.removed).toBe(true);
    expect(removed!.removedAtMs).toBe(1_766_000_000_000);
    expect(removed!.group?.name).toBe("home");
    expect(removed!.anchor.configured).toBe(true);

    const left = parseHostlessStatus({ joined: false, removed: false, left: true, group: { id: "g", name: "home" } });
    expect(left!.left).toBe(true);
    expect(left!.removed).toBe(false);
  });

  it("parses legacy-config migration-pending and migration/pilot metadata", () => {
    const pending = parseHostlessStatus({
      joined: false,
      removed: false,
      left: false,
      this_device_id: SELF,
      legacy: { host_config_present: true, host_authority: "retired" }
    });
    expect(pending!.legacy).toEqual({ hostConfigPresent: true, hostAuthority: "retired" });
    expect(deriveGroupView(pending!).phase).toBe("legacy-pending");

    const migrated = parseHostlessStatus(
      joinedStatus({
        migration: { migrated: true, from: "2.2.0-host", epoch: 2, bundle_hash: "bundlehash", migrated_ms: 1_766_000_000_000, pilot: true }
      })
    );
    expect(migrated!.migration).toEqual({
      migrated: true,
      from: "2.2.0-host",
      epoch: 2,
      bundleHash: "bundlehash",
      migratedMs: 1_766_000_000_000,
      pilot: true
    });
  });

  it("parses admin conflict, recovery pending, acceptance, invite reissue and tolerant spellings", () => {
    const conflict = parseHostlessStatus(conflictStatus())!;
    expect(conflict.sync.adminConflict).not.toBeNull();
    expect(conflict.sync.adminConflict!.candidates).toHaveLength(2);
    expect(conflict.sync.adminConflict!.candidates[0].eligibleSigners).toEqual([SELF]);
    expect(conflict.recovery.needed).toBe(true);
    expect(conflict.recovery.reason).toBe("admin_conflict");

    const tolerant = parseHostlessStatus(
      joinedStatus({
        invite_reissue_required: true,
        invites: { live: 0, cleared_at_ms: 1_766_000_000_000, cleared_by_fence_id: FENCE, cleared_reason: "admin_add" },
        pending_acceptance: [
          { kind: "admin_add", proposalId: "prop-1", fenceId: FENCE, from_name: "attic", summary: "attic asked to make this machine an admin" }
        ],
        recovery: {
          needed: false,
          reason: null,
          pending: { fence_id: FENCE, state: "awaiting_acceptance", needs_my_acceptance: true, missing_acceptance: [{ id: PEER, name: "attic" }], imported_ms: 1 }
        }
      })
    )!;
    expect(tolerant.inviteReissueRequired).toBe(true);
    expect(tolerant.invites.clearedByFenceId).toBe(FENCE);
    expect(tolerant.pendingAcceptance[0].proposalId).toBe("prop-1");
    expect(tolerant.recovery.pending?.needsMyAcceptance).toBe(true);
    expect(tolerant.recovery.pending?.missingAcceptance).toEqual([{ id: PEER, name: "attic" }]);
  });
});

describe("deriveGroupView", () => {
  it("derives the fresh joined admin shell", () => {
    const view = deriveGroupView(parseHostlessStatus(joinedStatus())!);
    expect(view.phase).toBe("joined");
    expect(view.chipLabel).toBe("Group: home");
    expect(view.chipTone).toBe("ok");
    expect(view.chipKind).toBe("group");
    expect(view.isAdmin).toBe(true);
    expect(view.footerTitle).toBe("Group: home");
    expect(view.footerSub).toContain("Admin · 1 admin · 2 machines · Fresh");
    expect(view.trayGroup).toBe("Group: home");
    expect(view.canReadFleet).toBe(true);
    expect(view.routeJoined).toBe(true);
    expect(view.banners).toEqual([]);
  });

  it("derives out-of-sync (stale / pending ops / waiting for peers) with Sync now", () => {
    for (const state of ["stale", "waiting_for_peers"] as const) {
      const status = parseHostlessStatus(
        joinedStatus({
          sync: {
            state,
            last_merged_fence: FENCE,
            last_synced_ms: 1_766_000_000_000,
            reachable_peers: state === "waiting_for_peers" ? 0 : 1,
            total_peers: 1,
            pending_proposals: 0,
            pending_ops: 2,
            admin_conflict: null
          }
        })
      )!;
      const view = deriveGroupView(status);
      expect(view.outOfSync).toBe(true);
      expect(view.chipLabel).toBe("Group: home · Out of sync");
      expect(view.trayGroup).toBe("Group: home (out of sync)");
      const banner = view.banners.find((entry) => entry.id === "out-of-sync");
      expect(banner).toBeDefined();
      expect(banner!.action).toBe("sync");
      expect(banner!.body).toContain("2 pending changes");
      expect(view.canReadFleet).toBe(true);
    }
  });

  it("keeps a sole-member group fresh, not waiting", () => {
    const status = parseHostlessStatus(
      joinedStatus({
        members: [{ id: SELF, name: "workshop", role: "admin", is_self: true }],
        sync: {
          state: "fresh",
          last_merged_fence: FENCE,
          last_synced_ms: 1_766_000_000_000,
          reachable_peers: 0,
          total_peers: 0,
          pending_proposals: 0,
          pending_ops: 0,
          admin_conflict: null
        }
      })
    )!;
    const view = deriveGroupView(status);
    expect(view.outOfSync).toBe(false);
    expect(view.waitingForPeers).toBe(false);
    expect(view.chipLabel).toBe("Group: home");
  });

  it("derives the admin-conflict deadlock shell and keeps Fleet canonical", () => {
    const view = deriveGroupView(parseHostlessStatus(conflictStatus())!);
    expect(view.adminConflict).not.toBeNull();
    expect(view.recoveryNeeded).toBe(true);
    expect(view.chipLabel).toBe("Group: home · Recovery needed");
    expect(view.chipTone).toBe("warn");
    expect(view.trayGroup).toBe("Group: home (recovery needed)");
    const banner = view.banners.find((entry) => entry.id === "admin-conflict");
    expect(banner).toBeDefined();
    expect(banner!.body).toContain("anchor-signed recovery");
    expect(banner!.body).toContain("must be reissued");
    expect(banner!.action).toBe("recovery");
    expect(view.canReadFleet).toBe(true);
    expect(view.banners.find((entry) => entry.id === "out-of-sync")).toBeUndefined();
  });

  it("derives recovery-needed without a conflict", () => {
    const status = parseHostlessStatus(
      joinedStatus({
        sync: { ...joinedStatus().sync, state: "stale" },
        recovery: { needed: true, reason: "anchor_required", pending: null, last_recovery: null }
      })
    )!;
    const view = deriveGroupView(status);
    expect(view.recoveryNeeded).toBe(true);
    expect(view.recoveryReason).toBe("anchor_required");
    expect(view.chipLabel).toBe("Group: home · Recovery needed");
    expect(view.banners.find((entry) => entry.id === "recovery-needed")?.action).toBe("recovery");
  });

  it("derives pending acceptance and recovery acceptance", () => {
    const adminAccept = parseHostlessStatus(
      joinedStatus({
        pending_acceptance: [
          { kind: "admin_add", proposal_id: "prop-1", from_device_id: PEER, from_name: "attic", summary: "attic asked to make this machine an admin" }
        ]
      })
    )!;
    const view = deriveGroupView(adminAccept);
    expect(view.chipLabel).toBe("Group: home · Pending");
    expect(view.pendingAcceptance).toHaveLength(1);
    const banner = view.banners.find((entry) => entry.id === "pending-acceptance");
    expect(banner?.action).toBe("accept");
    expect(banner?.title).toBe("An admin change needs this machine's acceptance");

    const recoveryAccept = parseHostlessStatus(
      joinedStatus({
        recovery: {
          needed: false,
          reason: null,
          pending: { fence_id: FENCE, state: "awaiting_acceptance", needs_my_acceptance: true, missing_acceptance: [], imported_ms: 1 },
          last_recovery: null
        }
      })
    )!;
    const recoveryView = deriveGroupView(recoveryAccept);
    expect(recoveryView.recoveryPendingAcceptance).toBe(true);
    expect(recoveryView.banners.find((entry) => entry.id === "pending-acceptance")?.title).toBe(
      "A recovery change includes this machine"
    );
  });

  it("derives the invite-reissue warning and migration note", () => {
    const status = parseHostlessStatus(
      joinedStatus({
        invite_reissue_required: true,
        migration: { migrated: true, from: "2.2.0-host", epoch: 2, pilot: true }
      })
    )!;
    const view = deriveGroupView(status);
    expect(view.inviteReissueRequired).toBe(true);
    expect(view.banners.find((entry) => entry.id === "invite-reissue")?.body).toContain("Reissue them");
    expect(view.migrationNote).toBe("Migrated from 2.2.0-host · epoch 2 · pilot group");
    expect(view.banners.find((entry) => entry.id === "migration")?.body).toContain("device-kind tokens were retired");
  });

  it("derives removed, left and legacy-pending as local-only with no Fleet", () => {
    const removed = parseHostlessStatus({
      joined: false,
      removed: true,
      group: { id: "grp-hostless", name: "home" },
      anchor: { configured: true, pubkey: ANCHOR },
      recovery: { needed: false, reason: null, pending: null, last_recovery: null }
    })!;
    const removedView = deriveGroupView(removed);
    expect(removedView.phase).toBe("removed");
    expect(removedView.joined).toBe(false);
    expect(removedView.canReadFleet).toBe(false);
    expect(removedView.routeJoined).toBe(false);
    expect(removedView.chipLabel).toBe("Local only");
    expect(removedView.footerTitle).toBe("Removed from group home");
    expect(removedView.trayGroup).toBe("Local");
    expect(removedView.banners.find((entry) => entry.id === "removed")?.body).toContain("fresh invite");
    expect(removedView.banners.find((entry) => entry.id === "removed")?.action).toBe("join");

    const left = parseHostlessStatus({ joined: false, removed: false, left: true, group: { id: "g", name: "home" } })!;
    const leftView = deriveGroupView(left);
    expect(leftView.phase).toBe("left");
    expect(leftView.canReadFleet).toBe(false);
    expect(leftView.footerTitle).toBe("Left group home");
    expect(leftView.banners.find((entry) => entry.id === "left")?.body).toContain("Local data is kept");

    const legacy = parseHostlessStatus({
      joined: false,
      removed: false,
      left: false,
      this_device_id: SELF,
      legacy: { host_config_present: true, host_authority: "retired" }
    })!;
    const legacyView = deriveGroupView(legacy);
    expect(legacyView.phase).toBe("legacy-pending");
    expect(legacyView.legacyPending).toBe(true);
    expect(legacyView.canReadFleet).toBe(false);
    expect(legacyView.banners.find((entry) => entry.id === "legacy-pending")?.body).toContain("2.2.0 host group");
  });

  it("derives local-only and read-failed shells", () => {
    const local = deriveGroupView(emptyHostlessStatus());
    expect(local.phase).toBe("local-only");
    expect(local.localOnly).toBe(true);
    expect(local.chipLabel).toBe("Local only");
    expect(local.footerTitle).toBe("Not in a group");
    expect(local.canReadFleet).toBe(false);
    expect(local.banners).toEqual([]);

    const failed = deriveGroupView(parseHostlessStatus(joinedStatus())!, {
      readFailed: true,
      readReason: "the request did not answer in time"
    });
    expect(failed.phase).toBe("failed");
    expect(failed.chipLabel).toBe("Group unavailable");
    expect(failed.chipTone).toBe("warn");
    expect(failed.readFailed).toBe(true);
    // A failed read keeps cached facts for the group panel/footer but never opens Fleet reads.
    expect(failed.canReadFleet).toBe(false);
    expect(failed.routeJoined).toBe(false);
    expect(failed.trayGroup).toBe("Local");
    expect(failed.footerTitle).toBe("Group: home");
    expect(failed.footerSub).toContain("Could not read group state");
    expect(failed.banners.find((entry) => entry.id === "read-failed")).toMatchObject({
      tone: "error",
      action: "retry"
    });
    expect(failed.banners.map((entry) => entry.id)).toEqual(["read-failed"]);
  });
});

describe("parseInviteInput and anchor validation", () => {
  it("accepts an invite link, a compact invite and a bare code", () => {
    expect(parseInviteInput("summrise://join?g=abc&i=inv-1&c=deadbeef&h=e30")).toEqual({
      kind: "uri",
      inviteUri: "summrise://join?g=abc&i=inv-1&c=deadbeef&h=e30"
    });
    expect(parseInviteInput("summrise-invite:v1:eyJhIjoxfQ")).toEqual({
      kind: "uri",
      inviteUri: "summrise-invite:v1:eyJhIjoxfQ"
    });
    expect(parseInviteInput("deadbeefcafebabe")).toEqual({ kind: "code", code: "deadbeefcafebabe" });
  });

  it("refuses a 64-hex host address and an IP:port locally, naming the invite", () => {
    const address = parseInviteInput("9f2c4e7a1b6d8f0a3c5e7b9d1f2a4c6e8b0d2f4a6c8e0b2d4f6a8c0e2b4d6f8a");
    expect(address.kind).toBe("invalid");
    expect(address.kind === "invalid" && address.reason).toContain("not an invite");
    const ip = parseInviteInput("100.112.30.125:7737");
    expect(ip.kind).toBe("invalid");
    expect(ip.kind === "invalid" && ip.reason).toContain("no group host");
    expect(parseInviteInput("   ").kind).toBe("invalid");
    expect(parseInviteInput("two words").kind).toBe("invalid");
  });

  it("recognises a 64-hex anchor public key", () => {
    expect(isAnchorPubkey(ANCHOR)).toBe(true);
    expect(isAnchorPubkey(ANCHOR.toUpperCase())).toBe(true);
    expect(isAnchorPubkey("abc")).toBe(false);
    expect(isAnchorPubkey("")).toBe(false);
  });
});

describe("fleet, audit, tokens, invites, proposals, recovery and sync parsers", () => {
  it("parses fleet presence as this machine's observations", () => {
    const fleet = parseHostlessFleet({
      machines: [
        { id: SELF, name: "workshop", role: "admin", is_self: true, presence: "online", last_seen_ms: 10, observed_ms: 11 },
        { id: PEER, name: "attic", role: "member", presence: "offline", last_seen_ms: 5, observed_ms: 11, error: "unreachable" }
      ],
      online: 1,
      peer_online: 0,
      total: 2,
      partial: true,
      unreachable: [{ id: PEER, name: "attic", error: "unreachable", observed_ms: 11 }]
    });
    expect(fleet.machines.map((machine) => [machine.name, machine.presence, machine.isSelf])).toEqual([
      ["workshop", "online", true],
      ["attic", "offline", false]
    ]);
    expect(fleet.peerOnline).toBe(0);
    expect(fleet.partial).toBe(true);
    expect(hostlessFleetToLegacyMachines(fleet).map((machine) => [machine.name, machine.online])).toEqual([
      ["workshop", true],
      ["attic", false]
    ]);
  });

  it("parses audit fanout with partial warning and per-member availability", () => {
    const audit = parseHostlessAudit({
      lines: [
        {
          ts_ms: 1_766_000_000_000,
          kind: "call",
          outcome: "ok",
          status: 200,
          tool: "files.list",
          device_id: PEER,
          caller: "group:111",
          caller_device_id: SELF,
          target_device_id: PEER,
          credential_kind: "page_grant",
          credential_id: "page:holder-1",
          trace: "trace-1",
          duration_ms: 42,
          sentence: "listed files",
          scope: "group"
        }
      ],
      window: { limit: 50, returned: 1 },
      partial: true,
      members: [
        { id: SELF, name: "workshop", reachable: true, rows: 1, observed_ms: 11, error: null },
        { id: PEER, name: "attic", reachable: false, rows: 0, observed_ms: 11, error: "unreachable" }
      ],
      unreachable: [{ id: PEER, name: "attic", error: "unreachable" }]
    });
    expect(audit.partial).toBe(true);
    expect(audit.lines[0]).toMatchObject({ tool: "files.list", credentialKind: "page_grant", trace: "trace-1", durationMs: 42 });
    expect(audit.members.map((member) => [member.name, member.reachable])).toEqual([
      ["workshop", true],
      ["attic", false]
    ]);
    expect(hostlessAuditToLegacyLines(audit)[0]).toMatchObject({ deviceId: PEER, tokenId: "page:holder-1" });
  });

  it("parses tokens with explicit scopes and no replicated last-used", () => {
    const tokens = parseHostlessTokens({
      tokens: [
        {
          id: "tok-1",
          name: "work-dsh-mcp",
          kind: "fleet",
          device_ids: [SELF, PEER],
          tools: ["files.list"],
          allow_destructive: false,
          created_ms: 1,
          issuer: SELF,
          epoch: 2,
          revoked: false
        }
      ],
      token_epoch: 2,
      synced_ms: 2,
      pending_ops: 0
    });
    expect(tokens.tokens[0].deviceIds).toEqual([SELF, PEER]);
    expect(tokens.tokens[0].lastUsedTracked).toBe(false);
    expect(hostlessTokensToLegacyTokens(tokens)[0].lastUsedMs).toBeNull();
  });

  it("parses invites, invite creation, proposals, recovery and sync results", () => {
    const invites = parseHostlessInvites({
      invites: [
        { id: "inv-1", state: "cleared", created_ms: 1, closed_ms: 2, closed_by_fence_id: FENCE, reason: "fence" }
      ],
      live: 0,
      cap: 16,
      cleared: { at_ms: 2, at_fence_id: FENCE, reason: "admin_add" },
      reissue_required: true,
      epoch: 2,
      hints: { peers: [{ id: PEER, name: "attic", addresses: ["100.112.30.126:7737"] }], broker: null }
    });
    expect(invites.reissueRequired).toBe(true);
    expect(invites.cleared?.atFenceId).toBe(FENCE);
    expect(invites.hints?.peers[0].addresses).toEqual(["100.112.30.126:7737"]);

    const created = parseInviteCreated({
      invite_id: "inv-2",
      code: "deadbeef",
      invite_uri: "summrise://join?g=grp&i=inv-2&c=deadbeef&h=e30",
      group_id: "grp",
      group_name: "home",
      expires_at_ms: 123,
      hints: { peers: [{ id: SELF, name: "workshop", addresses: [] }] }
    });
    expect(created).toMatchObject({ inviteId: "inv-2", code: "deadbeef", groupName: "home", expiresAtMs: 123 });

    const proposals = parseHostlessProposals({
      proposals: [
        {
          proposal_id: "prop-1",
          kind: "admin_add",
          fence_id: FENCE,
          generation: 5,
          base_fence_id: FENCE,
          target_device_id: PEER,
          target_name: "attic",
          state: "pending_acceptance",
          required_signers: [SELF],
          collected_signers: [SELF],
          target_accepted: false,
          needs_my_signature: false,
          needs_my_acceptance: true,
          signable: false
        }
      ],
      pending_proposals: 1
    });
    expect(proposals.pending).toBe(1);
    expect(proposals.proposals[0].summary).toBe("Promote attic to admin");
    expect(proposals.proposals[0].missingSigners).toEqual([]);
    expect(proposals.incoming.map((proposal) => proposal.proposalId)).toEqual(["prop-1"]);

    const recovery = parseHostlessRecoveryView({
      needed: true,
      reason: "admin_conflict",
      anchor: { configured: true, pubkey: ANCHOR, fingerprint: "sha256:abcd1234" },
      head: { fence_id: FENCE, generation: 4, epoch: 2, group_id: "grp", group_name: "home", verified: true },
      conflict: { generation: 5, base_fence_id: FENCE, candidates: [] },
      pending: null,
      last_recovery: null
    });
    expect(recovery.needed).toBe(true);
    expect(recovery.head?.fenceId).toBe(FENCE);
    expect(recovery.conflict?.generation).toBe(5);

    const imported = parseRecoveryImport({
      applied: false,
      state: "awaiting_acceptance",
      fence_id: FENCE,
      generation: 5,
      epoch: 3,
      needs_acceptance_from: [{ id: PEER, name: "attic" }],
      joined: false
    });
    expect(imported.applied).toBe(false);
    expect(imported.needsAcceptanceFrom).toEqual([{ id: PEER, name: "attic" }]);

    const sync = parseSyncResult({
      ok: true,
      sync: { state: "fresh", last_merged_fence: FENCE, last_synced_ms: 5, reachable_peers: 1, total_peers: 1, pending_proposals: 0, pending_ops: 0, admin_conflict: null },
      peers: [{ id: PEER, name: "attic", reachable: true, ms: 20 }]
    });
    expect(sync.sync.state).toBe("fresh");
    expect(sync.peers[0].reachable).toBe(true);
  });
});

describe("legacy bridge (transition only)", () => {
  it("maps a hostless status to the legacy GroupInfo shape without a host value", () => {
    const fleet = parseHostlessFleet({
      machines: [
        { id: SELF, name: "workshop", is_self: true, presence: "online" },
        { id: PEER, name: "attic", presence: "offline" }
      ]
    });
    const info = hostlessToLegacyGroupInfo(parseHostlessStatus(joinedStatus())!, fleet)!;
    expect(info).toMatchObject({
      id: "grp-hostless",
      name: "home",
      host: "",
      role: "admin",
      thisDeviceId: SELF,
      mcpLocal: "http://127.0.0.1:7777/mcp",
      mcpGroup: "http://127.0.0.1:7777/mcp/all"
    });
    expect(info.members.map((member) => [member.name, member.online])).toEqual([
      ["workshop", true],
      ["attic", false]
    ]);
  });
});
