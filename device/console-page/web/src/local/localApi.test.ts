import { describe, expect, it, vi } from "vitest";
import type { Session } from "../api";
import { exactMoment } from "../format";
import {
  GROUP_REQUEST_MS,
  groupAction,
  localMachineFacts,
  parseGroupInfo,
  readGroupAudit,
  readGroupEpoch,
  readGroupFleet,
  readGroupStatus,
  readGroupTokens,
  readLocalSnapshot,
  readLocalToolList,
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

const GROUP = {
  joined: true,
  group: {
    id: "grp-home-0001",
    name: "home",
    host: "100.64.0.9:7738",
    role: "admin",
    this_device_id: "dev-this-0001",
    members: [
      { id: "dev-this-0001", name: "workshop", online: true, role: "admin", last_seen_ms: 1_000 },
      { id: "dev-attic-0002", name: "attic", online: false, role: "member", last_seen_ms: 900 }
    ],
    mcp: { local: "http://127.0.0.1:7777/mcp", group: "http://100.64.0.9:7738/mcp/all" }
  }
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
      host: "100.64.0.9:7738",
      role: "admin",
      thisDeviceId: "dev-this-0001",
      mcpLocal: "http://127.0.0.1:7777/mcp",
      mcpGroup: "http://100.64.0.9:7738/mcp/all"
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
  it("maps 404/405/501 and {joined:false} to not joined, and a joined document to GroupInfo", async () => {
    for (const status of [404, 405, 501]) {
      await expect(readGroupStatus(async () => reply(status, {}))).resolves.toEqual({ kind: "not_joined" });
    }
    await expect(readGroupStatus(async () => reply(200, { joined: false }))).resolves.toEqual({ kind: "not_joined" });
    const joined = await readGroupStatus(async () => reply(200, GROUP));
    expect(joined).toEqual({ kind: "joined", group: parseGroupInfo(GROUP) });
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

  it("bounds a silent group read so an unreachable host cannot hang the page", async () => {
    expect(GROUP_REQUEST_MS).toBeLessThanOrEqual(500);
    const started = Date.now();
    const fetchFn: FetchLike = (_input, init) =>
      new Promise((_resolve, reject) => {
        init?.signal?.addEventListener("abort", () => reject(new Error("the request did not answer in time")));
      });
    const result = await readGroupStatus(fetchFn);
    expect(result).toEqual({ kind: "failed", reason: "the request did not answer in time" });
    expect(Date.now() - started).toBeLessThan(2_000);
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
    await expect(groupAction("/api/group/join", { code: "abc", host: "h" }, fetchFn)).resolves.toEqual({
      kind: "ok",
      value: { ok: true }
    });
    const [url, init] = fetchFn.mock.calls[0]!;
    expect(url).toBe("/api/group/join");
    expect(init?.method).toBe("POST");
    expect(JSON.parse(String(init?.body))).toEqual({ code: "abc", host: "h" });
    await expect(groupAction("/api/group/leave", {}, async () => reply(404, {}))).resolves.toEqual({
      kind: "unavailable"
    });
    await expect(
      groupAction("/api/group/tokens/revoke", { id: "tok1" }, async () => reply(403, { message: "admin only" }))
    ).resolves.toEqual({ kind: "failed", status: 403, reason: "admin only" });
  });
});
