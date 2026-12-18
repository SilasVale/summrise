import { describe, expect, it, vi } from "vitest";
import type { Session } from "../api";
import { exactMoment } from "../format";
import {
  GROUP_ACTION_REQUEST_MS,
  GROUP_READ_REQUEST_MS,
  HOST_UNREACHABLE_REASON,
  SHIPPED_GROUP_REQUEST_MS,
  acceptProposal,
  acceptRecovery,
  createGroup,
  createInvite,
  declineProposal,
  encodeRecoveryImport,
  exportRecovery,
  groupErrorOf,
  groupAction,
  hostlessStatusFromLegacy,
  importRecovery,
  isGroupAddress,
  joinBodyFor,
  joinGroup,
  leaveGroupAction,
  localMachineFacts,
  mintFleetToken,
  mergeGroupFacts,
  parseGroupInfo,
  parseGroupStatus,
  promoteMember,
  readGroupStatusModel,
  readGroupAudit,
  readGroupEpoch,
  readGroupFleet,
  readGroupStatus,
  readGroupTokens,
  readHostlessAudit,
  readHostlessFleet,
  readHostlessInvites,
  readHostlessProposals,
  readHostlessRecovery,
  readHostlessStatus,
  readHostlessTokens,
  readLocalSnapshot,
  readLocalToolList,
  recoveryHeadJsonFromBlob,
  removeMachine,
  renameGroup,
  revokeFleetToken,
  signProposal,
  syncGroup,
  unreachableReasonDetail,
  withdrawProposal,
  type FetchLike
} from "../localApi";

function reply(status: number, body: unknown, statusText = ""): Response {
  return {
    ok: status >= 200 && status < 300,
    status,
    statusText,
    text: async () => (typeof body === "string" ? body : JSON.stringify(body)),
    json: async () => body
  } as unknown as Response;
}

const session = (extra: Partial<Session> = {}): Session =>
  ({ authenticated: true, via: "local", scope: "local", ...extra }) as Session;

const GROUP_ADDRESS = "9f2c4e7a1b6d8f0a3c5e7b9d1f2a4c6e8b0d2f4a6c8e0b2d4f6a8c0e2b4d6f8a";

const GROUP = {
  joined: true,
  reachable: true,
  host_peer_id: GROUP_ADDRESS,
  role: "admin",
  group: {
    id: "grp-home-0001",
    name: "home",
    host: GROUP_ADDRESS,
    role: "admin",
    this_device_id: "dev-this-0001",
    members: [
      { id: "dev-this-0001", name: "workshop", online: true, role: "admin", last_seen_ms: 1_000 },
      { id: "dev-attic-0002", name: "attic", online: false, role: "member", last_seen_ms: 900 }
    ],
    mcp: { local: "http://127.0.0.1:7777/mcp", group: "http://127.0.0.1:7777/mcp/all" }
  }
};

/** The proxy's bounded host-down answer: joined membership, cached facts, empty member list. */
const HOST_DOWN_STATUS = {
  joined: true,
  reachable: false,
  cached: true,
  host_peer_id: GROUP_ADDRESS,
  group_name: "home",
  role: "member",
  this_device_id: "dev-this-0001",
  host: GROUP_ADDRESS,
  group: {
    name: "home",
    host: GROUP_ADDRESS,
    role: "member",
    this_device_id: "dev-this-0001",
    members: [],
    mcp: { local: "http://127.0.0.1:7777/mcp", group: "http://127.0.0.1:7777/mcp/all" }
  },
  mcp: { local: "http://127.0.0.1:7777/mcp", group: "http://127.0.0.1:7777/mcp/all" }
};

describe("local session facts", () => {
  it("names the machine from /session name/version and keeps a synthetic fallback id", () => {
    const facts = localMachineFacts(
      session({ device_id: "dev-this-0001", name: "workshop", version: "2.2.0", hub_origin: "https://hub.example" })
    );
    expect(facts).toEqual({
      id: "dev-this-0001",
      name: "workshop",
      version: "2.2.0",
      hubOrigin: "https://hub.example",
      syntheticId: false
    });
    const older = localMachineFacts(session());
    expect(older.id).toBe("this-machine");
    expect(older.syntheticId).toBe(true);
    expect(older.name).toBe("This machine");
    expect(older.version).toBeNull();
    expect(older.hubOrigin).toBeNull();
    const hostname = localMachineFacts(session({ hostname: "vm2" } as Partial<Session>));
    expect(hostname.name).toBe("vm2");
  });
});

describe("the local snapshot and tool list", () => {
  it("reads the loopback snapshot's endpoint and token facts without the token", async () => {
    const fetchFn = vi.fn<FetchLike>(async () =>
      reply(200, {
        version: "2.2.0",
        mcp_endpoint: "http://127.0.0.1:7777/mcp",
        token_file: "/home/z/.summrise/install-token",
        token_command: "cat /home/z/.summrise/install-token",
        data_dir: "/home/z/.summrise"
      })
    );
    await expect(readLocalSnapshot(fetchFn)).resolves.toEqual({
      version: "2.2.0",
      mcpEndpoint: "http://127.0.0.1:7777/mcp",
      tokenFile: "/home/z/.summrise/install-token",
      tokenCommand: "cat /home/z/.summrise/install-token",
      dataDir: "/home/z/.summrise"
    });
    expect(fetchFn.mock.calls[0]?.[0]).toBe("/api/panel");
    // A missing or refusing snapshot is null, never an exception the card must catch.
    expect(await readLocalSnapshot(async () => reply(404, {}, "Not Found"))).toBeNull();
    expect(await readLocalSnapshot(async () => reply(500, {}))).toBeNull();
    expect(await readLocalSnapshot(async () => Promise.reject(new Error("offline")))).toBeNull();
  });

  it("reads the local tool list over raw JSON-RPC and exposes destructive hints", async () => {
    const fetchFn = vi.fn<FetchLike>(async () =>
      reply(200, {
        jsonrpc: "2.0",
        id: 1,
        result: {
          tools: [
            { name: "files.list", description: "List files", annotations: { readOnlyHint: true } },
            { name: "files.delete", annotations: { destructiveHint: true } },
            { name: "state.get" },
            { name: "runs.exec", annotations: { readOnlyHint: false, destructiveHint: false } }
          ]
        }
      })
    );
    const tools = await readLocalToolList(fetchFn);
    expect(tools).toEqual([
      { name: "files.list", destructive: false, description: "List files" },
      { name: "files.delete", destructive: true },
      { name: "state.get", destructive: null },
      { name: "runs.exec", destructive: false }
    ]);
    const [url, init] = fetchFn.mock.calls[0]!;
    expect(url).toBe("/api/local/mcp");
    expect(init?.method).toBe("POST");
    expect(JSON.parse(String(init?.body))).toEqual({ jsonrpc: "2.0", id: 1, method: "tools/list", params: {} });
  });

  it("names a tool-list refusal or a malformed answer as an error", async () => {
    await expect(readLocalToolList(async () => reply(405, {}, "Method Not Allowed"))).rejects.toThrow(
      /HTTP 405/
    );
    await expect(
      readLocalToolList(async () => reply(200, { jsonrpc: "2.0", id: 1, error: { code: -32601, message: "no such method" } }))
    ).rejects.toThrow("no such method");
    await expect(readLocalToolList(async () => reply(200, { jsonrpc: "2.0", id: 1, result: {} }))).rejects.toThrow(
      /without a tool list/
    );
    await expect(readLocalToolList(async () => reply(200, "not json"))).rejects.toThrow(/without a JSON-RPC body/);
    await expect(readLocalToolList(async () => Promise.reject(new Error("offline")))).rejects.toThrow(/did not answer/);
  });
});

describe("group facts tolerance", () => {
  it("parses the nested group document and the flat member forms", () => {
    const info = parseGroupInfo(GROUP)!;
    expect(info).toMatchObject({
      id: "grp-home-0001",
      name: "home",
      host: GROUP_ADDRESS,
      role: "admin",
      thisDeviceId: "dev-this-0001",
      mcpLocal: "http://127.0.0.1:7777/mcp",
      mcpGroup: "http://127.0.0.1:7777/mcp/all"
    });
    expect(info.members.map((member) => [member.name, member.online, member.role])).toEqual([
      ["workshop", true, "admin"],
      ["attic", false, "member"]
    ]);
    // Flat alternate spellings from the group host's earlier documents.
    expect(
      parseGroupInfo({
        joined: true,
        group_id: "g2",
        group_name: "lab",
        role: "member",
        machines: [{ device_id: "dev-1", hostname: "one", state: "online" }],
        mcp_local: "http://local/mcp",
        mcp_group: "http://group/mcp/all"
      })
    ).toMatchObject({
      id: "g2",
      name: "lab",
      role: "member",
      mcpLocal: "http://local/mcp",
      mcpGroup: "http://group/mcp/all"
    });
    expect(parseGroupInfo({ joined: false })).toBeNull();
    expect(parseGroupInfo({})).toBeNull();
    expect(parseGroupInfo("nope")).toBeNull();
  });
});

describe("group reads", () => {
  it("maps 404/405/501 and {joined:false} to not joined, and a reachable joined document to GroupInfo", async () => {
    for (const status of [404, 405, 501]) {
      await expect(readGroupStatus(async () => reply(status, {}))).resolves.toEqual({ kind: "not_joined" });
    }
    await expect(readGroupStatus(async () => reply(200, { joined: false }))).resolves.toEqual({ kind: "not_joined" });
    const joined = await readGroupStatus(async () => reply(200, GROUP));
    expect(joined).toEqual({ kind: "joined", group: parseGroupInfo(GROUP) });
    // A bare group document from an older proxy is still joined; a missing `reachable` is not down.
    await expect(readGroupStatus(async () => reply(200, GROUP.group))).resolves.toEqual({
      kind: "joined",
      group: parseGroupInfo(GROUP.group)
    });
  });

  it("treats 200 {joined:true, reachable:false} as unreachable with the cached facts it carried, never joined", async () => {
    const read = await readGroupStatus(async () => reply(200, HOST_DOWN_STATUS));
    expect(read.kind).toBe("unreachable");
    if (read.kind !== "unreachable") return;
    expect(read.reason).toBe(HOST_UNREACHABLE_REASON);
    // The proxy's cached document has no group id and lists no members; what it does carry is
    // parsed (name, group address, role, MCP endpoints) so the panel can show real facts.
    expect(read.group).toMatchObject({
      id: "—",
      name: "home",
      host: GROUP_ADDRESS,
      role: "member",
      members: [],
      mcpLocal: "http://127.0.0.1:7777/mcp",
      mcpGroup: "http://127.0.0.1:7777/mcp/all"
    });
    expect(parseGroupStatus(HOST_DOWN_STATUS)).toEqual(read);
    // reachable:false without any group facts is still unreachable, but carries no facts.
    expect(parseGroupStatus({ joined: true, reachable: false })).toEqual({
      kind: "unreachable",
      group: null,
      reason: HOST_UNREACHABLE_REASON
    });
    // A bare auto-join candidate the host could not confirm is not joined at all.
    await expect(
      readGroupStatus(async () => reply(200, { joined: false, reachable: false, host_peer_id: GROUP_ADDRESS }))
    ).resolves.toEqual({ kind: "not_joined" });
    expect(parseGroupStatus(null)).toEqual({ kind: "not_joined" });
    expect(parseGroupStatus({})).toEqual({ kind: "not_joined" });
  });

  it("merges unreachable cached facts over the last confirmed cache without inventing fields", () => {
    const cached = parseGroupInfo(GROUP)!;
    const returned = parseGroupStatus(HOST_DOWN_STATUS);
    const merged = mergeGroupFacts(returned.kind === "unreachable" ? returned.group : null, cached)!;
    // The live cache keeps the group id and member list the host-down document omits.
    expect(merged.id).toBe("grp-home-0001");
    expect(merged.members.map((member) => member.name)).toEqual(["workshop", "attic"]);
    // The status answer stays authoritative for the facts it does carry.
    expect(merged.name).toBe("home");
    expect(merged.host).toBe(GROUP_ADDRESS);
    expect(merged.role).toBe("member");
    expect(merged.mcpGroup).toBe("http://127.0.0.1:7777/mcp/all");
    // No cache: the returned facts are kept as they are; no facts either side: null.
    expect(mergeGroupFacts(returned.kind === "unreachable" ? returned.group : null, null)).toEqual(
      returned.kind === "unreachable" ? returned.group : null
    );
    expect(mergeGroupFacts(null, cached)).toEqual(cached);
    expect(mergeGroupFacts(null, null)).toBeNull();
  });

  it("validates a group address as the host's 64-hex peer id, never an IP:port", () => {
    expect(isGroupAddress(GROUP_ADDRESS)).toBe(true);
    expect(isGroupAddress(`  ${GROUP_ADDRESS.toUpperCase()}  `)).toBe(true);
    expect(isGroupAddress("100.64.0.9:7738")).toBe(false);
    expect(isGroupAddress("100.64.0.9")).toBe(false);
    expect(isGroupAddress("9f2c4e7a1b6d8f0a")).toBe(false);
    expect(isGroupAddress(`${GROUP_ADDRESS}0`)).toBe(false);
    expect(isGroupAddress("zzzz".repeat(16))).toBe(false);
    expect(isGroupAddress("")).toBe(false);
  });

  it("keeps the ordinary reachable:false report out of the failure-reason parenthetical", () => {
    expect(unreachableReasonDetail(HOST_UNREACHABLE_REASON)).toBe("");
    expect(unreachableReasonDetail("")).toBe("");
    expect(unreachableReasonDetail("the group host did not answer in time")).toBe("the group host did not answer in time");
  });

  it("names a refusing or unreachable group status read without throwing", async () => {
    await expect(readGroupStatus(async () => reply(500, { message: "host is down" }))).resolves.toEqual({
      kind: "failed",
      reason: "host is down"
    });
    await expect(readGroupStatus(async () => reply(503, {}, "Service Unavailable"))).resolves.toEqual({
      kind: "failed",
      reason: "HTTP 503 Service Unavailable"
    });
    await expect(readGroupStatus(async () => Promise.reject(new TypeError("Failed to fetch")))).resolves.toEqual({
      kind: "failed",
      reason: "Failed to fetch"
    });
  });

  it("keeps both group bounds above the device budgets and bounds a silent read and action", async () => {
    // The device gives group RPC reads 5 s and actions 8 s (group_client.rs READ_BUDGET /
    // ACTION_BUDGET) and answers with a named result; the page waits 7 s / 10 s so the device's
    // answer arrives before the page abandons the fetch. A silent host still ends in a failure.
    expect(SHIPPED_GROUP_REQUEST_MS.read).toBeGreaterThan(5_000);
    expect(SHIPPED_GROUP_REQUEST_MS.action).toBeGreaterThan(8_000);
    expect(SHIPPED_GROUP_REQUEST_MS.action).toBeGreaterThan(SHIPPED_GROUP_REQUEST_MS.read);
    expect(GROUP_READ_REQUEST_MS).toBeLessThanOrEqual(500);
    expect(GROUP_ACTION_REQUEST_MS).toBeLessThanOrEqual(500);

    const silent: FetchLike = (_input, init) =>
      new Promise((_resolve, reject) => {
        init?.signal?.addEventListener("abort", () => reject(new Error("the request did not answer in time")));
      });

    const started = Date.now();
    const result = await readGroupStatus(silent);
    expect(result).toEqual({ kind: "failed", reason: "the request did not answer in time" });
    expect(Date.now() - started).toBeLessThan(2_000);

    const actionStarted = Date.now();
    await expect(groupAction("/api/group/leave", {}, silent)).resolves.toEqual({
      kind: "failed",
      status: 0,
      reason: "the request did not answer in time"
    });
    expect(Date.now() - actionStarted).toBeLessThan(2_000);
  });

  it("reads group machines from {machines}, {devices}, {members} or a bare array", async () => {
    const machines = [
      { id: "dev-this-0001", name: "workshop", online: true, version: "2.2.0", role: "admin" },
      { id: "dev-attic-0002", name: "attic", online: false }
    ];
    for (const body of [{ machines }, { devices: machines }, { members: machines }, machines]) {
      const read = await readGroupFleet(async () => reply(200, body));
      expect(read).toEqual({
        kind: "ok",
        machines: [
          { id: "dev-this-0001", name: "workshop", online: true, version: "2.2.0", lastSeenMs: null, role: "admin" },
          { id: "dev-attic-0002", name: "attic", online: false, version: null, lastSeenMs: null, role: null }
        ]
      });
    }
    await expect(readGroupFleet(async () => reply(404, {}))).resolves.toEqual({ kind: "unavailable" });
    await expect(readGroupFleet(async () => reply(500, { error: "boom" }))).resolves.toEqual({
      kind: "failed",
      reason: "boom"
    });
  });

  it("reads and normalizes group audit lines, dropping rows without a timestamp", async () => {
    const read = await readGroupAudit(50, async () =>
      reply(200, {
        lines: [
          { ts_ms: 1_700_000_000_000, kind: "mcp", device_id: "dev-attic-0002", tool: "files.list", status: 200, sentence: "Listed files", caller: "client", token_id: "tok1" },
          { ts: 1_700_000_001_000, tool: "runs.exec", status: "500", detail: "Ran a command" },
          { tool: "no timestamp" }
        ]
      })
    );
    expect(read).toEqual({
      kind: "ok",
      lines: [
        { tsMs: 1_700_000_000_000, kind: "mcp", deviceId: "dev-attic-0002", tool: "files.list", status: 200, sentence: "Listed files", caller: "client", tokenId: "tok1" },
        { tsMs: 1_700_000_001_000, kind: "call", deviceId: "", tool: "runs.exec", status: 500, sentence: "Ran a command", caller: "group", tokenId: "" }
      ]
    });
    await expect(readGroupAudit(50, async () => reply(404, {}))).resolves.toEqual({ kind: "unavailable" });
  });

  it("reads tokens, epoch fields and keeps admin-refusal status for the page's 403 sentence", async () => {
    const tokens = await readGroupTokens(async () =>
      reply(200, {
        tokens: [
          { id: "tok1", name: "laptop", kind: "fleet", device_ids: ["dev-attic-0002"], allow_destructive: false, created_at_ms: 1_000, last_used_ms: 2_000 },
          { id: "tok2" }
        ]
      })
    );
    expect(tokens).toEqual({
      kind: "ok",
      tokens: [
        { id: "tok1", name: "laptop", kind: "fleet", deviceIds: ["dev-attic-0002"], allowDestructive: false, createdAtMs: 1_000, lastUsedMs: 2_000 },
        { id: "tok2", name: "tok2", kind: "fleet", deviceIds: [], allowDestructive: null, createdAtMs: null, lastUsedMs: null }
      ]
    });
    await expect(readGroupTokens(async () => reply(403, { message: "admin only" }))).resolves.toEqual({
      kind: "failed",
      status: 403,
      reason: "admin only"
    });
    await expect(readGroupTokens(async () => reply(404, {}))).resolves.toEqual({ kind: "unavailable" });

    const epoch = await readGroupEpoch(async () =>
      reply(200, { epoch: 7, state: "ready", custody: "host", updated_at_ms: 1234 })
    );
    expect(epoch).toEqual({
      kind: "ok",
      fields: [
        { label: "Epoch", value: "7" },
        { label: "State", value: "ready" },
        { label: "Custody", value: "host" },
        { label: "Updated", value: exactMoment(1234) }
      ]
    });
    // The raw epoch milliseconds never reach the card: Updated is a readable local time + UTC instant.
    const updated = (epoch as { kind: "ok"; fields: { label: string; value: string }[] }).fields.find(
      (field) => field.label === "Updated"
    );
    expect(updated?.value).not.toBe("1234");
    expect(updated?.value).toContain("1970-01-01T00:00:01.234Z");
    await expect(readGroupEpoch(async () => reply(404, {}))).resolves.toEqual({ kind: "unavailable" });
  });

  it("posts a group action and separates unavailable, refused and accepted", async () => {
    const fetchFn = vi.fn<FetchLike>(async () => reply(200, { ok: true }));
    await expect(
      groupAction("/api/group/join", { host_peer_id: GROUP_ADDRESS, code: "abc" }, fetchFn)
    ).resolves.toEqual({
      kind: "ok",
      value: { ok: true }
    });
    const [url, init] = fetchFn.mock.calls[0]!;
    expect(url).toBe("/api/group/join");
    expect(init?.method).toBe("POST");
    expect(JSON.parse(String(init?.body))).toEqual({ host_peer_id: GROUP_ADDRESS, code: "abc" });
    await expect(groupAction("/api/group/leave", {}, async () => reply(404, {}))).resolves.toEqual({
      kind: "unavailable"
    });
    await expect(
      groupAction("/api/group/tokens/revoke", { id: "tok1" }, async () => reply(403, { message: "admin only" }))
    ).resolves.toEqual({ kind: "failed", status: 403, reason: "admin only" });
  });
});

const DEVICE = "1111111111111111111111111111111111111111111111111111111111111111";
const PEER = "2222222222222222222222222222222222222222222222222222222222222222";
const ANCHOR = "3333333333333333333333333333333333333333333333333333333333333333";
const FENCE = "4444444444444444444444444444444444444444444444444444444444444444";

const HOSTLESS_STATUS = {
  joined: true,
  removed: false,
  group: { id: "grp-hostless", name: "home" },
  role: "admin",
  this_device_id: DEVICE,
  fence_id: FENCE,
  generation: 4,
  admins: [DEVICE],
  token_epoch: 2,
  members: [
    { id: DEVICE, name: "workshop", role: "admin", is_self: true },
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
  invites: { live: 0, cap: 16 },
  anchor: { configured: true, pubkey: ANCHOR, fingerprint: "sha256:abcd1234" },
  recovery: { needed: false, reason: null, pending: null, last_recovery: null },
  pending_acceptance: [],
  migration: null,
  legacy: null,
  mcp: { local: "http://127.0.0.1:7777/mcp", group: "http://127.0.0.1:7777/mcp/all" }
};

describe("hostless status model adapter", () => {
  it("reads a hostless status, and falls back to the legacy parser for a 2.2.0 host status", async () => {
    const hostless = await readGroupStatusModel(async () => reply(200, HOSTLESS_STATUS));
    expect(hostless.kind).toBe("hostless");
    if (hostless.kind === "hostless") {
      expect(hostless.status.group?.name).toBe("home");
      expect(hostless.status.sync.state).toBe("fresh");
      expect(hostless.status.anchor.pubkey).toBe(ANCHOR);
    }
    const legacy = await readGroupStatusModel(async () => reply(200, GROUP));
    expect(legacy.kind).toBe("legacy");
    if (legacy.kind === "legacy") {
      expect(legacy.legacy.kind).toBe("joined");
      if (legacy.legacy.kind === "joined") expect(legacy.legacy.group.host).toBe(GROUP_ADDRESS);
    }
    await expect(readGroupStatusModel(async () => reply(404, {}))).resolves.toEqual({
      kind: "legacy",
      legacy: { kind: "not_joined" }
    });
    await expect(readGroupStatusModel(async () => reply(500, { message: "boom" }))).resolves.toEqual({
      kind: "failed",
      reason: "boom"
    });
  });

  it("refuses a 2.2.0 host status on the hostless-only status reader", async () => {
    const answer = await readHostlessStatus(async () => reply(200, GROUP));
    expect(answer.kind).toBe("failed");
    if (answer.kind === "failed") {
      expect(answer.code).toBe("legacy_host_status");
      expect(answer.reason).toContain("2.2.0 host-shaped group status");
    }
  });

  it("bridges a legacy host status to hostless facts without a host or anchor", () => {
    const joined = hostlessStatusFromLegacy({
      kind: "joined",
      group: {
        id: "grp-home-0001",
        name: "home",
        host: GROUP_ADDRESS,
        role: "host",
        thisDeviceId: DEVICE,
        members: [
          { id: DEVICE, name: "workshop", online: true, role: "host", lastSeenMs: 10 },
          { id: PEER, name: "attic", online: false, role: "member", lastSeenMs: 5 }
        ],
        mcpLocal: "http://127.0.0.1:7777/mcp",
        mcpGroup: "http://127.0.0.1:7777/mcp/all"
      }
    });
    expect(joined.hostless).toBe(true);
    expect(joined.joined).toBe(true);
    expect(joined.group?.id).toBe("grp-home-0001");
    expect(joined.role).toBe("admin");
    expect(joined.sync.state).toBe("fresh");
    expect(joined.anchor.configured).toBe(false);
    expect(joined.members.map((member) => [member.name, member.isSelf])).toEqual([
      ["workshop", true],
      ["attic", false]
    ]);
    expect("host" in joined || "host_peer_id" in joined).toBe(false);

    const unreachable = hostlessStatusFromLegacy({
      kind: "unreachable",
      group: {
        id: "—",
        name: "home",
        host: "—",
        role: "member",
        thisDeviceId: DEVICE,
        members: [],
        mcpLocal: null,
        mcpGroup: null
      },
      reason: "the group host did not answer"
    });
    expect(unreachable.joined).toBe(true);
    expect(unreachable.sync.state).toBe("waiting_for_peers");
    expect(unreachable.group?.name).toBe("home");
    expect(hostlessStatusFromLegacy({ kind: "not_joined" }).joined).toBe(false);
  });

  it("maps 501 slice-3 gaps and 403 admin-only refusals to named failures", async () => {
    const audit = await readHostlessAudit(50, async () =>
      reply(501, { error: "audit_not_available", message: "group audit fanout lands in slice 3" })
    );
    expect(audit).toEqual({ kind: "unavailable", status: 501, code: "audit_not_available" });

    const tokens = await readHostlessTokens(async () =>
      reply(403, { error: "admin_required", message: "only a group admin can list AI tokens" })
    );
    expect(tokens.kind).toBe("failed");
    if (tokens.kind === "failed") {
      expect(tokens.code).toBe("admin_required");
      expect(tokens.status).toBe(403);
      expect(groupErrorOf(tokens)).toMatchObject({ code: "admin_required", status: 403 });
    }
  });

  it("carries retry-after from the body and the header", async () => {
    const bodyRetry = await syncGroup(1500, async () =>
      reply(429, { error: "rate_limited", message: "slow down", retry_after_ms: 2500 })
    );
    expect(bodyRetry.kind).toBe("failed");
    if (bodyRetry.kind === "failed") expect(bodyRetry.retryAfterMs).toBe(2500);

    const headerRetry = await syncGroup(1500, async () => {
      const base = reply(503, { error: "target_unreachable", message: "no route" });
      return { ...base, headers: { get: (name: string) => (name === "retry-after" ? "3" : null) } } as unknown as Response;
    });
    expect(headerRetry.kind).toBe("failed");
    if (headerRetry.kind === "failed") expect(headerRetry.retryAfterMs).toBe(3000);
  });

  it("parses fleet, audit, tokens, invites, proposals, recovery and sync shapes", async () => {
    const fleet = await readHostlessFleet(async () =>
      reply(200, {
        machines: [{ id: DEVICE, name: "workshop", is_self: true, role: "admin", presence: "online", observed_ms: 10 }],
        online: 1,
        peer_online: 0,
        total: 1
      })
    );
    expect(fleet.kind).toBe("ok");
    if (fleet.kind === "ok") expect(fleet.value.machines[0].presence).toBe("online");

    const audit = await readHostlessAudit(50, async () =>
      reply(200, {
        lines: [{ ts_ms: 1, kind: "call", device_id: PEER, tool: "files.list", status: 200, caller: "group:1", sentence: "ok" }],
        partial: true,
        members: [{ id: PEER, name: "attic", reachable: false, error: "unreachable" }]
      })
    );
    expect(audit.kind).toBe("ok");
    if (audit.kind === "ok") {
      expect(audit.value.partial).toBe(true);
      expect(audit.value.lines[0].tool).toBe("files.list");
    }

    const tokens = await readHostlessTokens(async () =>
      reply(200, { tokens: [{ id: "tok-1", name: "work", kind: "fleet", device_ids: [DEVICE] }], token_epoch: 2 })
    );
    expect(tokens.kind).toBe("ok");
    if (tokens.kind === "ok") {
      expect(tokens.value.tokens[0].deviceIds).toEqual([DEVICE]);
      expect(tokens.value.tokens[0].lastUsedTracked).toBe(false);
    }

    const invites = await readHostlessInvites(async () =>
      reply(200, { invites: [{ id: "inv-1", state: "live" }], live: 1, reissue_required: true })
    );
    expect(invites.kind).toBe("ok");
    if (invites.kind === "ok") expect(invites.value.invites[0].state).toBe("live");

    const proposals = await readHostlessProposals(async () =>
      reply(200, {
        proposals: [
          {
            proposal_id: "prop-1",
            kind: "admin_add",
            target_device_id: PEER,
            state: "pending_signatures",
            required_signers: [DEVICE, PEER],
            collected_signers: [DEVICE],
            needs_my_signature: true
          }
        ]
      })
    );
    expect(proposals.kind).toBe("ok");
    if (proposals.kind === "ok") {
      expect(proposals.value.proposals[0].missingSigners).toEqual([PEER]);
      expect(proposals.value.proposals[0].needsMySignature).toBe(true);
    }

    const recovery = await readHostlessRecovery(async () =>
      reply(200, {
        needed: true,
        reason: "admin_conflict",
        anchor: { configured: true, pubkey: ANCHOR },
        head: { fence_id: FENCE, generation: 4, epoch: 2, group_id: "grp", group_name: "home" }
      })
    );
    expect(recovery.kind).toBe("ok");
    if (recovery.kind === "ok") {
      expect(recovery.value.needed).toBe(true);
      expect(recovery.value.head?.verified).toBe(true);
    }

    const synced = await syncGroup(9_999, async () =>
      reply(200, { ok: true, sync: { state: "fresh", reachable_peers: 1, total_peers: 1 }, peers: [{ id: PEER, reachable: true }] })
    );
    expect(synced.kind).toBe("ok");
    if (synced.kind === "ok") expect(synced.value.peers[0].reachable).toBe(true);
  });
});

describe("hostless action adapters", () => {
  it("creates with a required anchor public key and never sends a host field", async () => {
    const fetchFn = vi.fn<FetchLike>(async () => reply(200, HOSTLESS_STATUS));
    const result = await createGroup({ name: " home ", anchorPubkey: ` ${ANCHOR} ` }, fetchFn);
    expect(result.kind).toBe("ok");
    const [url, init] = fetchFn.mock.calls[0]!;
    expect(url).toBe("/api/group/create");
    expect(JSON.parse(String(init?.body))).toEqual({ name: "home", anchor_pubkey: ANCHOR });
    expect(String(init?.body)).not.toContain("host");
  });

  it("joins by invite link or structured code and never sends host_peer_id", async () => {
    expect(joinBodyFor({ kind: "uri", inviteUri: "summrise://join?g=grp&i=inv-1&c=deadbeef" })).toEqual({
      invite: "summrise://join?g=grp&i=inv-1&c=deadbeef"
    });
    expect(joinBodyFor({ kind: "code", code: "deadbeef" })).toEqual({ code: "deadbeef" });
    expect(
      joinBodyFor({
        code: "deadbeef",
        groupId: "grp",
        inviteId: "inv-1",
        hints: { peers: [{ id: PEER, addresses: ["100.112.30.126:7737"] }] },
        expectedDeviceId: DEVICE
      })
    ).toEqual({
      code: "deadbeef",
      group_id: "grp",
      invite_id: "inv-1",
      hints: { peers: [{ id: PEER, addresses: ["100.112.30.126:7737"] }] },
      expected_device_id: DEVICE
    });
    expect(joinBodyFor({ kind: "invalid", reason: "nope" })).toEqual({});

    const fetchFn = vi.fn<FetchLike>(async () => reply(200, HOSTLESS_STATUS));
    await joinGroup({ kind: "uri", inviteUri: "summrise://join?g=grp&i=inv-1&c=deadbeef" }, fetchFn);
    const [url, init] = fetchFn.mock.calls[0]!;
    expect(url).toBe("/api/group/join");
    const body = JSON.parse(String(init?.body)) as Record<string, unknown>;
    expect(body).toEqual({ invite: "summrise://join?g=grp&i=inv-1&c=deadbeef" });
    expect("host_peer_id" in body || "host" in body).toBe(false);
  });

  it("calls invite, promote/pair/accept/decline, sign/withdraw, remove, leave and rename on their routes", async () => {
    const calls: { url: string; method: string | undefined; body: unknown }[] = [];
    const fetchFn = vi.fn<FetchLike>(async (input, init) => {
      calls.push({ url: String(input), method: init?.method, body: init?.body === undefined ? null : JSON.parse(String(init.body)) });
      return reply(200, { ok: true });
    });
    await createInvite({ expiresInS: 600, expectedDeviceId: PEER }, fetchFn);
    await promoteMember(PEER, {}, fetchFn);
    await promoteMember(PEER, { pair: true }, fetchFn);
    await acceptProposal("prop-1", fetchFn);
    await declineProposal("prop-1", fetchFn);
    await signProposal("prop-1", fetchFn);
    await withdrawProposal("prop-1", fetchFn);
    await removeMachine(PEER, fetchFn);
    await leaveGroupAction(fetchFn);
    await renameGroup(" new name ", fetchFn);
    expect(calls.map((call) => call.url)).toEqual([
      "/api/group/invite",
      "/api/group/promote",
      "/api/group/pair",
      "/api/group/accept",
      "/api/group/proposals/prop-1/decline",
      "/api/group/proposals/prop-1/sign",
      "/api/group/proposals/prop-1/withdraw",
      `/api/group/machines/${PEER}/remove`,
      "/api/group/leave",
      "/api/group/rename"
    ]);
    expect(calls[0].body).toEqual({ expires_in_s: 600, expected_device_id: PEER });
    expect(calls[1].body).toEqual({ device_id: PEER });
    expect(calls[3].body).toEqual({ proposal_id: "prop-1" });
    expect(calls[9].body).toEqual({ name: "new name" });
  });

  it("requires an explicit non-empty device list for a fleet token and never fills all machines", async () => {
    const fetchFn = vi.fn<FetchLike>(async () => reply(200, { token: "srm_x" }));
    const refused = await mintFleetToken({ name: "work", deviceIds: [] }, fetchFn);
    expect(refused.kind).toBe("failed");
    if (refused.kind === "failed") expect(refused.code).toBe("explicit_scope_required");
    expect(fetchFn).not.toHaveBeenCalled();

    await mintFleetToken({ name: "work", deviceIds: [DEVICE, PEER], allowDestructive: true, expiresInS: 3600 }, fetchFn);
    const [url, init] = fetchFn.mock.calls[0]!;
    expect(url).toBe("/api/group/tokens");
    expect(JSON.parse(String(init?.body))).toEqual({
      name: "work",
      device_ids: [DEVICE, PEER],
      allow_destructive: true,
      expires_in_s: 3600
    });
    expect(fetchFn).toHaveBeenCalledTimes(1);

    const revokeFn = vi.fn<FetchLike>(async () => reply(200, { revoked: true }));
    await revokeFleetToken("tok-1", revokeFn);
    expect(revokeFn.mock.calls[0]![0]).toBe("/api/group/tokens/tok-1");
    expect(revokeFn.mock.calls[0]![1]?.method).toBe("DELETE");
  });

  it("exports, imports and accepts recovery blobs", async () => {
    const exportFn = vi.fn<FetchLike>(async () =>
      reply(200, { blob: "cmVjb3Zlcnk", kind: "recovery_head", head: { fence_id: FENCE, generation: 4, epoch: 2 } })
    );
    const exported = await exportRecovery(exportFn);
    expect(exported.kind).toBe("ok");
    if (exported.kind === "ok") expect(exported.value.blob).toBe("cmVjb3Zlcnk");

    const importFn = vi.fn<FetchLike>(async () =>
      reply(200, { applied: true, state: "applied", fence_id: FENCE, epoch: 3, joined: true })
    );
    const imported = await importRecovery("cmVjb3Zlcnk", importFn);
    expect(imported.kind).toBe("ok");
    if (imported.kind === "ok") {
      expect(imported.value.applied).toBe(true);
      expect(imported.value.joined).toBe(true);
    }
    expect(JSON.parse(String(importFn.mock.calls[0]![1]?.body))).toEqual({ blob: "cmVjb3Zlcnk" });

    const acceptFn = vi.fn<FetchLike>(async () =>
      reply(200, { accepted: true, fence_id: FENCE, state: "applied", applied: true, joined: true })
    );
    const accepted = await acceptRecovery({ fenceId: FENCE }, acceptFn);
    expect(accepted.kind).toBe("ok");
    if (accepted.kind === "ok") expect(accepted.value.accepted).toBe(true);
    expect(JSON.parse(String(acceptFn.mock.calls[0]![1]?.body))).toEqual({ fence_id: FENCE });
  });

  it("normalizes raw signed recovery fence JSON and chain-proof wrappers into blob bodies", async () => {
    const fence = {
      id: FENCE,
      group_id: PEER,
      kind: "fence",
      reason: "recovery",
      generation: 5,
      prev_fence: ANCHOR,
      snapshot: { epoch: 3, name: "home", members: [DEVICE], admins: [DEVICE], tokens: [], revocations: [] }
    };
    const importFn = vi.fn<FetchLike>(async () =>
      reply(200, { applied: false, state: "awaiting_acceptance", fence_id: FENCE, needs_acceptance_from: [] })
    );
    // The plain signed fence JSON `anchor-sign --out` writes, pretty-printed with a trailing newline.
    const raw = await importRecovery(`${JSON.stringify(fence, null, 2)}\n`, importFn);
    expect(raw.kind).toBe("ok");
    const rawBody = JSON.parse(String(importFn.mock.calls[0]![1]?.body)) as { blob: string };
    expect(Object.keys(rawBody)).toEqual(["blob"]);
    expect(JSON.parse(Buffer.from(rawBody.blob, "base64url").toString("utf8"))).toEqual(fence);

    // Non-ASCII JSON (a group name) survives the UTF-8 base64url round trip.
    const unicodeFence = { ...fence, snapshot: { ...fence.snapshot, name: "小组" } };
    await importRecovery(JSON.stringify(unicodeFence), importFn);
    const unicodeBody = JSON.parse(String(importFn.mock.calls[1]![1]?.body)) as { blob: string };
    expect(JSON.parse(Buffer.from(unicodeBody.blob, "base64url").toString("utf8"))).toEqual(unicodeFence);

    // A wrapper carrying the chain proof and operations for a fresh machine (`{fence, genesis, fences, ops}`)
    // encodes as-is; the node accepts it with or without ops (older op-free wrappers still work).
    const wrapper = {
      fence,
      genesis: { id: "0".repeat(64), group_id: PEER },
      fences: [{ id: ANCHOR, group_id: PEER }],
      ops: [{ id: "op-1", kind: "token_revoke" }]
    };
    const wrapped = await importRecovery(JSON.stringify(wrapper), importFn);
    expect(wrapped.kind).toBe("ok");
    const wrappedBody = JSON.parse(String(importFn.mock.calls[2]![1]?.body)) as { blob: string };
    expect(JSON.parse(Buffer.from(wrappedBody.blob, "base64url").toString("utf8"))).toEqual(wrapper);
  });

  it("refuses malformed recovery import input locally with a named error and no request", async () => {
    const importFn = vi.fn<FetchLike>(async () => reply(200, { applied: true }));
    const cases: [string, string, RegExp][] = [
      ["{not json", "recovery_import_json_invalid", /not valid JSON/],
      ['{"hello":"world"}', "recovery_import_not_fence", /not a signed recovery fence/],
      ['{"fence":{"bad":"shape"}}', "recovery_import_not_fence", /not a signed recovery fence/],
      ["not a recovery blob!", "recovery_import_not_blob", /neither a signed recovery fence JSON nor a base64url recovery blob/],
      ["", "recovery_import_not_blob", /neither a signed recovery fence JSON nor a base64url recovery blob/]
    ];
    for (const [input, code, pattern] of cases) {
      const result = await importRecovery(input, importFn);
      expect(result.kind, input).toBe("failed");
      if (result.kind === "failed") {
        expect(result.code, input).toBe(code);
        expect(result.reason, input).toMatch(pattern);
        expect(result.status, input).toBe(0);
      }
    }
    expect(importFn).not.toHaveBeenCalled();
  });

  it("decodes an export blob into the display-only plain canonical-head fence JSON", () => {
    const fence = { id: FENCE, group_id: PEER, generation: 4, snapshot: { epoch: 2, name: "home", members: [DEVICE] } };
    const envelope = {
      v: 1,
      kind: "recovery_head",
      fence,
      genesis: { id: "0".repeat(64) },
      fences: [],
      ops: [{ id: "op-1", kind: "token_revoke" }],
      created_ms: 1
    };
    const blob = Buffer.from(JSON.stringify(envelope)).toString("base64url");
    const decoded = recoveryHeadJsonFromBlob(blob);
    expect(decoded.ok).toBe(true);
    if (decoded.ok) {
      expect(JSON.parse(decoded.json)).toEqual(fence);
      expect(decoded.fenceId).toBe(fence.id);
      expect(decoded.json.endsWith("\n")).toBe(true);
    }
    expect(recoveryHeadJsonFromBlob("not base64!").ok).toBe(false);
    const jsonWithoutFence = Buffer.from(JSON.stringify({ kind: "recovery_head", chain: [] })).toString("base64url");
    expect(recoveryHeadJsonFromBlob(jsonWithoutFence).ok).toBe(false);
    const notJson = Buffer.from("not json").toString("base64url");
    expect(recoveryHeadJsonFromBlob(notJson).ok).toBe(false);
  });

  it("classifies inputs without sending and names blob-shaped inputs as blobs", () => {
    const fence = { snapshot: { epoch: 2 } };
    const raw = encodeRecoveryImport(JSON.stringify(fence));
    expect(raw.ok && raw.shape).toBe("fence");
    const wrapper = encodeRecoveryImport(JSON.stringify({ fence: { id: FENCE, snapshot: { epoch: 2 } } }));
    expect(wrapper.ok && wrapper.shape).toBe("wrapper");
    const blob = encodeRecoveryImport("cmVjb3Zlcnk");
    expect(blob.ok).toBe(true);
    if (blob.ok) {
      expect(blob.blob).toBe("cmVjb3Zlcnk");
      expect(blob.shape).toBe("blob");
    }
  });

  it("clamps the sync wait and surfaces a join refusal as a named error", async () => {
    const fetchFn = vi.fn<FetchLike>(async (input) => {
      if (String(input) === "/api/group/sync") return reply(200, { ok: true, sync: { state: "fresh" } });
      return reply(409, { error: "invite_cleared", message: "ask an admin to reissue the invite" });
    });
    await syncGroup(99_999, fetchFn);
    expect(JSON.parse(String(fetchFn.mock.calls[0]![1]?.body))).toEqual({ wait_ms: 3000 });
    const joined = await joinGroup({ kind: "code", code: "deadbeef" }, fetchFn);
    expect(joined.kind).toBe("failed");
    if (joined.kind === "failed") {
      expect(joined.code).toBe("invite_cleared");
      expect(joined.status).toBe(409);
      expect(groupErrorOf(joined)?.reason).toBe("ask an admin to reissue the invite");
    }
  });
});
