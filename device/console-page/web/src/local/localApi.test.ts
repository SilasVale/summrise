import { describe, expect, it, vi } from "vitest";
import type { Session } from "../api";
import { exactMoment } from "../format";
import {
  GROUP_ACTION_REQUEST_MS,
  GROUP_READ_REQUEST_MS,
  HOST_UNREACHABLE_REASON,
  SHIPPED_GROUP_REQUEST_MS,
  groupAction,
  isGroupAddress,
  localMachineFacts,
  mergeGroupFacts,
  parseGroupInfo,
  parseGroupStatus,
  readGroupAudit,
  readGroupEpoch,
  readGroupFleet,
  readGroupStatus,
  readGroupTokens,
  readLocalSnapshot,
  readLocalToolList,
  unreachableReasonDetail,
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
