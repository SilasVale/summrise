import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Session } from "../api";
import { resetLocalDoorForTest } from "../localDoor";
import { resetPageTxnForTest } from "../terminalTxn";
import { CACHED_GROUP_KEY, CACHED_HOSTLESS_GROUP_KEY, ONBOARDED_KEY, REMEMBERED_ROUTE_KEY } from "../localRoutes";
import { LocalApp, resetLocalPageForTest } from "./LocalApp";

const SESSION: Session = {
  authenticated: true,
  via: "local",
  scope: "local",
  device_id: "dev-this-0001",
  name: "workshop",
  version: "2.2.1"
};

const GROUP_ADDRESS = "9f2c4e7a1b6d8f0a3c5e7b9d1f2a4c6e8b0d2f4a6c8e0b2d4f6a8c0e2b4d6f8a";
const ANCHOR = "3333333333333333333333333333333333333333333333333333333333333333";
const FENCE = "4444444444444444444444444444444444444444444444444444444444444444";
const GROUP_MCP = { local: "http://127.0.0.1:7777/mcp", group: "http://127.0.0.1:7777/mcp/all" };

const freshSync = () => ({
  state: "fresh",
  last_merged_fence: FENCE,
  last_synced_ms: 1_766_000_000_000,
  reachable_peers: 1,
  total_peers: 1,
  pending_proposals: 0,
  pending_ops: 0,
  admin_conflict: null
});

/** A hostless status document (the slice-4 contract). */
function hostlessDoc(
  role: "admin" | "member" = "admin",
  patch: Record<string, unknown> = {}
): Record<string, unknown> {
  const members =
    role === "admin"
      ? [
          { id: "dev-this-0001", name: "workshop", role: "admin", is_self: true },
          { id: "dev-attic-0002", name: "attic", role: "member", is_self: false }
        ]
      : [
          { id: "dev-this-0001", name: "workshop", role: "member", is_self: true },
          { id: "dev-attic-0002", name: "attic", role: "admin", is_self: false }
        ];
  return {
    joined: true,
    removed: false,
    group: { id: "grp-hostless-0001", name: "home" },
    role,
    this_device_id: "dev-this-0001",
    fence_id: FENCE,
    generation: 4,
    admins: role === "admin" ? ["dev-this-0001"] : ["dev-attic-0002"],
    token_epoch: 2,
    members,
    sync: freshSync(),
    invite_reissue_required: false,
    invites: { live: 0, cap: 16 },
    anchor: { configured: true, pubkey: ANCHOR, fingerprint: "sha256:abcd1234" },
    recovery: { needed: false, reason: null, pending: null, last_recovery: null },
    pending_acceptance: [],
    migration: null,
    legacy: null,
    mcp: GROUP_MCP,
    version: "2.2.1",
    ...patch
  };
}

/** The 2.2.0 host-shaped status a not-yet-hostless machine still answers. */
function legacyHostDoc(role: "admin" | "member" = "admin") {
  return {
    joined: true,
    reachable: true,
    host_peer_id: GROUP_ADDRESS,
    group_name: "home",
    role,
    this_device_id: "dev-this-0001",
    host: GROUP_ADDRESS,
    group: {
      id: "grp-home-0001",
      name: "home",
      host: GROUP_ADDRESS,
      role,
      this_device_id: "dev-this-0001",
      members: [
        { id: "dev-this-0001", name: "workshop", online: true, role, last_seen_ms: Date.now() - 4_000 },
        { id: "dev-attic-0002", name: "attic", online: false, role: "member", last_seen_ms: Date.now() - 620_000 }
      ],
      mcp: GROUP_MCP
    },
    mcp: GROUP_MCP
  };
}

function reply(status: number, body: unknown, statusText = ""): Response {
  return {
    ok: status >= 200 && status < 300,
    status,
    statusText,
    text: async () => (typeof body === "string" ? body : JSON.stringify(body)),
    json: async () => body
  } as unknown as Response;
}

type FakeRecords = {
  store: Record<string, unknown>[];
  calls: { name: string; args: Record<string, unknown> }[];
  seq: number;
};

function recordsPageWire(records: Record<string, unknown>[]) {
  return {
    records,
    count: records.length,
    total: records.length,
    limit: 50,
    deleted: false,
    usage: { active: records.length, active_max: 5_000, deleted: 0, deleted_max: 200, skipped_lines: 0 }
  };
}

function localMcpReply(
  body: { id?: number; method?: string; params?: { name?: string; arguments?: Record<string, unknown> } },
  records: FakeRecords
): Response {
  if (body.method === "tools/list") {
    return reply(200, {
      jsonrpc: "2.0",
      id: body.id ?? 1,
      result: {
        tools: [
          { name: "files.list", description: "List files", annotations: { readOnlyHint: true } },
          { name: "runs.exec", annotations: { destructiveHint: true } },
          { name: "system.process_list", annotations: { readOnlyHint: true } }
        ]
      }
    });
  }
  const name = body.params?.name;
  const args = body.params?.arguments ?? {};
  let text = "{}";
  if (name === "txn.begin") text = JSON.stringify({ txn: "txn-local-1" });
  if (name === "terminal.list") text = "[]";
  if (name === "files.list") text = JSON.stringify({ entries: [] });
  if (name === "runs.list") text = "[]";
  if (name === "system.process_list") text = "[]";
  if (name === "memory.list") text = JSON.stringify({ ok: true, results: [] });
  if (name === "plugins.list") text = "[]";
  if (name === "records.list" || name === "records.search" || name === "records.save") {
    records.calls.push({ name, args });
    if (name === "records.save") {
      const id = `rec-local-${++records.seq}`;
      const record = {
        id,
        revision: 1,
        title: String(args.title ?? ""),
        scenario: String(args.scenario ?? ""),
        steps: Array.isArray(args.steps) ? args.steps : [],
        verification: String(args.verification ?? ""),
        notes: String(args.notes ?? ""),
        tags: Array.isArray(args.tags) ? args.tags : [],
        task_id: typeof args.task_id === "string" && args.task_id !== "" ? args.task_id : null,
        use_count: 0,
        last_used_at_ms: null,
        updated_at_ms: Date.now(),
        machine_id: "dev-this-0001",
        deleted: false,
        redacted: false,
        source: "operator",
        author: { kind: "operator", name: "operator" },
        has_repro: false,
        last_loop_state: null
      };
      records.store.push(record);
      text = JSON.stringify({ saved: true, id, revision: 1, redacted: false, task_id: record.task_id });
    } else {
      const taskId = typeof args.task_id === "string" && args.task_id !== "" ? args.task_id : null;
      const rows = records.store.filter(
        (record) => record.deleted !== true && (taskId === null || record.task_id === taskId)
      );
      text = JSON.stringify(recordsPageWire(rows));
    }
  }
  if (name === "records.get") {
    records.calls.push({ name, args });
    const record = records.store.find((entry) => entry.id === args.id);
    text = JSON.stringify(record === undefined ? {} : { ...record, steps: [], scenario: "", verification: "", notes: "", last_loop: null, active_loop: null });
  }
  if (name === "loops.list") text = JSON.stringify({ loops: [], count: 0, limit: 50 });
  return reply(200, {
    jsonrpc: "2.0",
    id: body.id ?? 1,
    result: { content: [{ type: "text", text }] }
  });
}

type Mode = "local" | "joined" | "out-of-sync" | "deadlock" | "pending" | "removed" | "unreachable" | "legacy";

function makeServer(initial: Mode = "local", initialRole: "admin" | "member" = "admin") {
  let mode: Mode = initial;
  let role: "admin" | "member" = initialRole;
  let fleetMode: "healthy" | "error" = "healthy";
  let clientsConnected = false;
  let statusHold: Promise<void> | null = null;
  const records: FakeRecords = { store: [], calls: [], seq: 0 };
  let tasksFixture: Record<string, unknown>[] = [];
  const urls: string[] = [];
  const bodies: { url: string; body: unknown }[] = [];

  const statusDoc = (): Record<string, unknown> => {
    if (mode === "local") {
      return {
        joined: false,
        removed: false,
        left: false,
        this_device_id: "dev-this-0001",
        role: "member",
        anchor: { configured: false },
        legacy: { host_config_present: false, host_authority: "retired" },
        mcp: GROUP_MCP
      };
    }
    if (mode === "removed") {
      return {
        joined: false,
        removed: true,
        removed_at_ms: 1_766_000_000_000,
        group: { id: "grp-hostless-0001", name: "home" },
        role,
        this_device_id: "dev-this-0001",
        anchor: { configured: true, pubkey: ANCHOR, fingerprint: "sha256:abcd1234" },
        recovery: { needed: false, reason: null, pending: null, last_recovery: null },
        mcp: GROUP_MCP
      };
    }
    if (mode === "legacy") return legacyHostDoc(role);
    if (mode === "out-of-sync") {
      return hostlessDoc(role, {
        sync: {
          ...freshSync(),
          state: "stale",
          reachable_peers: 1,
          pending_ops: 2
        }
      });
    }
    if (mode === "deadlock") {
      return hostlessDoc(role, {
        sync: {
          ...freshSync(),
          state: "stale",
          admin_conflict: {
            generation: 5,
            base_fence_id: FENCE,
            observed_ms: 1_766_000_002_000,
            resolution: "anchor_recovery",
            candidates: [
              { record_id: "aaaa1111bbbb2222cccc3333dddd4444eeee5555ffff6666aaaa1111bbbb2222", reason: "admin.remove", target_device_id: "dev-attic-0002", eligible_signers: ["dev-this-0001"] },
              { record_id: "bbbb1111cccc2222dddd3333eeee4444ffff5555aaaa6666bbbb1111cccc2222", reason: "admin.add", target_device_id: "dev-attic-0002", eligible_signers: ["dev-this-0001", "dev-attic-0002"] }
            ]
          }
        },
        recovery: { needed: true, reason: "admin_conflict", pending: null, last_recovery: null }
      });
    }
    if (mode === "pending") {
      return hostlessDoc(role, {
        pending_acceptance: [
          {
            kind: "admin_add",
            proposal_id: "prop-1",
            fence_id: FENCE,
            from_device_id: "dev-attic-0002",
            from_name: "attic",
            summary: "attic asked to make this machine an admin"
          }
        ]
      });
    }
    return hostlessDoc(role);
  };

  const fetchMock = vi.fn(async (input: string | URL | Request, init?: RequestInit) => {
    const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
    urls.push(url);
    const body = init?.body === undefined ? undefined : JSON.parse(String(init.body));
    if (body !== undefined) bodies.push({ url, body });
    if (url === "/api/group/status") {
      if (statusHold !== null) await statusHold;
      if (mode === "unreachable") {
        return reply(503, { error: "group_state_unavailable", message: "the group state could not be read" }, "Service Unavailable");
      }
      return reply(200, statusDoc());
    }
    if (url === "/api/group/sync") {
      mode = "joined";
      return reply(200, { ok: true, sync: freshSync(), peers: [{ id: "dev-attic-0002", name: "attic", reachable: true, ms: 12 }] });
    }
    if (url.startsWith("/api/group/fleet")) {
      if (fleetMode === "error") {
        return reply(500, { error: "fleet_unavailable", message: "the fleet read failed" }, "Internal Server Error");
      }
      return reply(200, {
        machines: [
          { id: "dev-this-0001", name: "workshop", role, is_self: true, presence: "online", observed_ms: 100 },
          { id: "dev-attic-0002", name: "attic", role: role === "admin" ? "member" : "admin", is_self: false, presence: "offline", observed_ms: 100, error: "unreachable" }
        ],
        online: 1,
        peer_online: 0,
        total: 2,
        partial: false,
        unreachable: [{ id: "dev-attic-0002", name: "attic", error: "unreachable", observed_ms: 100 }]
      });
    }
    if (url.startsWith("/api/group/audit")) {
      return reply(200, {
        lines: [
          {
            ts_ms: 1_766_000_000_000,
            kind: "call",
            outcome: "ok",
            status: 200,
            tool: "files.list",
            device_id: "dev-attic-0002",
            target_device_id: "dev-attic-0002",
            target_name: "attic",
            caller: "group:dev-this-0001",
            caller_device_id: "dev-this-0001",
            caller_name: "workshop",
            credential_kind: "page_grant",
            credential_id: "page:dev-this-0001:holder-1",
            trace: "trace-1",
            duration_ms: 42,
            sentence: "Listed files on attic",
            scope: "group"
          }
        ],
        window: { limit: 200, returned: 1 },
        partial: false,
        members: [
          { id: "dev-this-0001", name: "workshop", reachable: true, rows: 1, observed_ms: 100, error: null },
          { id: "dev-attic-0002", name: "attic", reachable: true, rows: 0, observed_ms: 100, error: null }
        ],
        unreachable: []
      });
    }
    if (url.startsWith("/api/group/tokens")) {
      if (url === "/api/group/tokens" && init?.method === "POST") {
        return reply(200, { token: "srm_new_token_value", token_id: "tok-2", name: body?.name, device_ids: body?.device_ids });
      }
      if (init?.method === "DELETE") return reply(200, { revoked: true });
      return reply(200, {
        tokens: [
          {
            id: "tok-fleet-0001",
            name: "laptop-dsh",
            kind: "fleet",
            device_ids: ["dev-attic-0002"],
            allow_destructive: false,
            created_ms: 1_765_900_000_000,
            issuer: "dev-this-0001",
            epoch: 2,
            revoked: false
          },
          {
            id: "tok-invite-0001",
            name: "李工的 DSH",
            kind: "fleet",
            device_ids: ["dev-this-0001"],
            allow_destructive: false,
            created_ms: Date.now() - 60_000,
            expires_ms: Date.now() + 1_700_000,
            issuer: "dev-this-0001",
            epoch: 2,
            revoked: false
          }
        ],
        token_epoch: 2,
        synced_ms: 1_766_000_000_000,
        pending_ops: 0
      });
    }
    if (url.startsWith("/api/group/epoch")) {
      return reply(200, { epoch: 2, state: "ready", fence_id: FENCE, generation: 4, token_epoch: 2, anchor: { configured: true, pubkey: ANCHOR, fingerprint: "sha256:abcd1234" } });
    }
    if (url === "/api/group/recovery") {
      return reply(200, { needed: role === "admin" && mode === "deadlock", reason: mode === "deadlock" ? "admin_conflict" : null, anchor: { configured: true, pubkey: ANCHOR, fingerprint: "sha256:abcd1234" }, head: { fence_id: FENCE, generation: 5, epoch: 2, group_id: "grp-hostless-0001", group_name: "home", verified: true }, conflict: null, pending: null, last_recovery: null });
    }
    if (url === "/api/group/recovery/import") {
      return reply(200, { applied: true, fence_id: FENCE, needs_acceptance_from: [] });
    }
    if (url === "/api/group/proposals") {
      return reply(200, {
        proposals: [],
        incoming: mode === "pending"
          ? [{ proposal_id: "prop-1", kind: "admin_add", fence_id: FENCE, generation: 5, summary: "attic asked to make this machine an admin", target_device_id: "dev-this-0001", target_name: "workshop", proposed_by: "dev-attic-0002", state: "pending", required_signers: ["dev-attic-0002"], collected_signers: [], missing_signers: ["dev-attic-0002"], target_accepted: false, needs_my_signature: false, needs_my_acceptance: true, signable: false }]
          : [],
        pending: mode === "pending" ? 1 : 0,
        observed_ms: Date.now()
      });
    }
    if (url === "/api/group/invites") {
      return reply(200, {
        invites: [],
        live: 0,
        cap: 16,
        cleared: null,
        reissue_required: false,
        epoch: 2,
        hints: null
      });
    }
    if (url === "/api/group/join") {
      mode = "joined";
      role = "member";
      return reply(200, { joined: true, role: "member" });
    }
    if (url === "/api/group/create") {
      mode = "joined";
      role = "admin";
      return reply(200, { joined: true, role: "admin" });
    }
    if (url === "/api/group/invite") {
      return reply(200, {
        invite_id: "inv-1",
        code: "deadbeef",
        invite_uri: "summrise://join?g=grp-hostless-0001&i=inv-1&c=deadbeef&h=e30",
        group_id: "grp-hostless-0001",
        group_name: "home",
        expires_at_ms: Date.now() + 600_000,
        hints: { peers: [{ id: "dev-attic-0002", name: "attic", addresses: ["100.112.30.126:7737"] }] }
      });
    }
    if (url === "/api/local/mcp") {
      return localMcpReply(body as { id?: number; method?: string; params?: { name?: string; arguments?: Record<string, unknown> } }, records);
    }
    if (url === "/api/group/mcp") {
      return reply(200, { jsonrpc: "2.0", id: 1, result: { content: [{ type: "text", text: "{}" }] } });
    }
    if (url === "/api/panel") {
      return reply(200, {
        version: "2.2.8",
        channel: "gate",
        pid: 4242,
        state: {
          service: { state: "running", pid: 4242, startedAt: new Date(Date.now() - 3_600_000).toISOString() },
          install: { dir: "/tmp/gate", version: "2.2.8", channel: "gate" },
          update: {
            phase: "idle",
            to: "2.2.8",
            outcome: "applied",
            lastResultAtMs: Date.now() - 3_600_000,
            lastCheck: { atMs: Date.now() - 120_000, trigger: "schedule" }
          }
        },
        events: [],
        updateEvents: [],
        forwardEvents: [],
        mcp_endpoint: GROUP_MCP.local,
        token_file: "/home/op/.summrise/install-token",
        token_command: "cat /home/op/.summrise/install-token",
        data_dir: "/home/op/.summrise"
      });
    }
    if (url === "/api/local/clients") {
      return reply(200, {
        v: 1,
        profiles: { core: { tools: ["task.begin", "runs.exec"] }, full: { tools: ["task.begin", "runs.exec", "plugins.list"] } },
        clients: [
          { client_key: "install", credential: { kind: "install_token", id: "install" }, label: "DeepSeek Harness 0.9.0", client: { name: "DSH", version: "0.9.0" }, connected: clientsConnected, tools_profile: "core", last_seen_ms: clientsConnected ? Date.now() - 5_000 : null }
        ]
      });
    }
    if (url === "/api/local/update") {
      return reply(200, {
        current: { version: "2.2.16", channel: "canary" },
        previous: { version: "2.2.15", channel: "canary" },
        can_rollback: true,
        rollback_version: "2.2.15",
        reason: null,
        install_root: "/opt/summrise"
      });
    }
    if (url.split("?")[0] === "/api/local/tasks") return reply(200, { tasks: tasksFixture });
    if (url.startsWith("/api/local/tasks/")) {
      const taskId = decodeURIComponent(url.split("?")[0]!.slice("/api/local/tasks/".length));
      const found = tasksFixture.find((task) => task.task_id === taskId || task.id === taskId);
      if (found !== undefined) return reply(200, { ...found, calls: [] });
      return reply(404, { error: "task_unknown", message: "no such task" }, "Not Found");
    }
    if (url.startsWith("/api/local/approvals")) return reply(200, { pending: [], recent: [], limits: {}, revision: 1 });
    if (url === "/api/local/operator/pause") return reply(200, { paused: true, revision: 2 });
    if (url.startsWith("/api/panel/ops")) return reply(200, { operations: [], missing_session: false, truncated: false });
    if (url.startsWith("/api/panel/txns")) return reply(200, { txns_working: 0, txns_max: 32, txns: [] });
    if (url.startsWith("/api/panel/")) return reply(200, {});
    if (url.startsWith("/api/group/")) {
      return reply(404, { error: "not_found", message: "the group fixture has no such route" }, "Not Found");
    }
    return reply(404, { message: `mock: no route for ${url}` }, "Not Found");
  });
  vi.stubGlobal("fetch", fetchMock);
  const paths = () => urls.map((url) => url.split("?")[0]!);
  return {
    fetchMock,
    urls,
    paths,
    bodies,
    setMode: (next: Mode) => {
      mode = next;
    },
    setRole: (next: "admin" | "member") => {
      role = next;
    },
    setFleetMode: (next: "healthy" | "error") => {
      fleetMode = next;
    },
    setClientsConnected: (next: boolean) => {
      clientsConnected = next;
    },
    setTasks: (next: Record<string, unknown>[]) => {
      tasksFixture = next;
    },
    recordsCalls: () => records.calls,
    recordsStore: () => records.store,
    statusCalls: () => paths().filter((path) => path === "/api/group/status").length,
    fleetCalls: () => paths().filter((path) => path === "/api/group/fleet").length,
    auditCalls: () => paths().filter((path) => path === "/api/group/audit").length,
    tokenCalls: () => paths().filter((path) => path.startsWith("/api/group/tokens")).length,
    syncBodies: () => bodies.filter((entry) => entry.url === "/api/group/sync").map((entry) => entry.body),
    holdStatus: () => {
      let release!: () => void;
      statusHold = new Promise<void>((resolve) => {
        release = resolve;
      });
      return () => {
        statusHold = null;
        release();
      };
    }
  };
}

function seedOnboarded(): void {
  localStorage.setItem(ONBOARDED_KEY, "1");
}

async function waitChip(text: string): Promise<void> {
  await waitFor(
    () => {
      const shell = document.querySelector("[data-lf-shell]");
      expect(shell).toBeTruthy();
      if (text.includes("待同步")) {
        expect(document.querySelector('[data-lf-banner="out-of-sync"], [data-lf-banner="admin-conflict"]')).toBeTruthy();
      } else if (text.includes("离线")) {
        expect(shell?.getAttribute("data-group-state")).toBe("unreachable");
      } else {
        expect(shell?.getAttribute("data-group-state")).toBe("joined");
        // The rail has no group entry; group pages live in 设置 → 设备与群组.
        expect([...document.querySelectorAll("[data-lf-rail] [data-lf-rail-btn]")].map((el) => el.getAttribute("data-lf-rail-btn"))).toEqual(["home", "records", "settings"]);
      }
    },
    { timeout: 4_000 }
  );
}

async function waitLocal(): Promise<void> {
  await waitFor(
    () => expect(document.querySelector("[data-lf-shell]")?.getAttribute("data-group-state")).toBe("local"),
    { timeout: 4_000 }
  );
}

beforeEach(() => {
  localStorage.clear();
  window.history.replaceState(null, "", "/");
  resetLocalPageForTest();
  resetLocalDoorForTest();
  resetPageTxnForTest();
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  resetLocalPageForTest();
  resetLocalDoorForTest();
  resetPageTxnForTest();
  window.history.replaceState(null, "", "/");
});

describe("the one-task workbench shell", () => {
  it("enters the local workbench with three rail destinations, an empty connect CTA and no operator actions", async () => {
    seedOnboarded();
    const server = makeServer("local");
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitLocal();
    expect(document.querySelector("[data-lf-machine-text]")?.textContent ?? "").toContain("workshop");
    // Three rail destinations: 工作台 / 操作档案 / 设置; one aria-current, always on the active one.
    expect([...document.querySelectorAll("[data-lf-rail] [data-lf-rail-btn]")].map((entry) => entry.getAttribute("data-lf-rail-btn"))).toEqual(["home", "records", "settings"]);
    expect(document.querySelectorAll("[data-lf-rail] [aria-current='page']").length).toBe(1);
    expect(document.querySelector("[data-lf-rail] [aria-current='page']")?.getAttribute("data-lf-rail-btn")).toBe("home");
    const railText = document.querySelector("[data-lf-rail]")?.textContent ?? "";
    expect(railText).toContain("工作台");
    expect(railText).toContain("操作档案");
    expect(railText).toContain("设置");
    expect(document.querySelector("[data-lf-rail]")?.textContent ?? "").not.toContain("接入与策略");
    expect(document.querySelector("[data-lf-topbar] [data-lf-brand]")?.textContent ?? "").toContain("Summrise");
    // Local-only idle state: no client yet, the connect CTA, and the 2.2.14 live workbench NOT mounted.
    await waitFor(() => expect(document.querySelector('[data-lf-home-idle="true"]')).toBeTruthy());
    expect(document.querySelector("[data-lf-home-empty]")?.textContent ?? "").toContain("让 AI 可以操作这台电脑");
    expect(document.querySelector("[data-lf-home-connect]")?.textContent ?? "").toContain("连接 AI");
    // Without a live SSE stream in jsdom the honest status is reconnecting/connecting; with the
    // real stream and no connections it is waiting. Never a fake running state.
    expect(["waiting", "connecting", "reconnecting"]).toContain(
      document.querySelector("[data-lf-home-status]")?.getAttribute("data-lf-home-status")
    );
    expect(document.querySelector("[data-lf-overlay]")).toBeNull();
    expect(document.querySelector("[data-lf-desktop]")).toBeNull();
    expect(document.querySelector("[data-lf-ops]")).toBeNull();
    expect(window.location.hash).toBe("#home");
    // One bounded boot read of the task list; no approvals read and no AI action before Access opens.
    const bootPaths = server.paths();
    expect(bootPaths.filter((path) => path === "/api/local/tasks").length).toBe(1);
    expect(bootPaths).not.toContain("/api/local/approvals");
    expect(bootPaths).not.toContain("/api/local/operator/pause");
    expect(server.fleetCalls()).toBe(0);

    // 查看接入方式 opens 设置 → AI 接入 with the page access panel (not the old Access page/sheet).
    fireEvent.click(document.querySelector("[data-lf-home-connect]")!);
    await waitFor(() => expect(document.querySelector('[data-lf-page="settings"]')).toBeTruthy());
    expect(window.location.hash).toBe("#settings/access");
    expect(document.querySelector('[data-lf-settings-tab="access"]')?.getAttribute("aria-selected")).toBe("true");
    expect(document.querySelector("[data-lf-invite-access]")).toBeTruthy();
    expect(document.querySelector("[data-lf-access-page]")).toBeNull();
    expect(document.querySelector("[data-lf-access-sheet]")).toBeNull();
    expect(document.querySelector("[data-lf-rail] [aria-current='page']")?.getAttribute("data-lf-rail-btn")).toBe("settings");
    const accessText = document.querySelector("[data-lf-settings-panel='access']")?.textContent ?? "";
    expect(accessText).toContain("连接 AI");
    expect(accessText).toContain("AI 连接");
    expect(accessText).toContain("手动配置 MCP");
    expect(accessText).toContain("此版本没有逐次审批入口");
    expect(accessText).not.toMatch(/允许一次|拒绝/);
    await waitFor(() => expect(document.querySelector("[data-lf-ai-list]")).toBeTruthy());
    // The 设置 rail returns to the workbench.
    fireEvent.click(document.querySelector('[data-lf-rail-btn="home"]')!);
    await waitFor(() => expect(document.querySelector('[data-lf-home="true"]')).toBeTruthy());
    expect(window.location.hash).toBe("#home");
  });

  it("shows connected-but-idle when a client is connected and no task is running", async () => {
    seedOnboarded();
    const server = makeServer("local");
    server.setClientsConnected(true);
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitLocal();
    await waitFor(() => expect(document.querySelector('[data-lf-home-connected="true"]')).toBeTruthy());
    const text = document.querySelector("[data-lf-home]")?.textContent ?? "";
    expect(text).toContain("AI 已连接，当前没有任务");
    expect(text).not.toContain("让 AI 可以操作这台电脑");
    expect(document.querySelector("[data-lf-home-connect]")?.textContent).toBe("查看 AI 接入");
    expect(document.querySelectorAll("[data-lf-home-connect]").length).toBe(1);
    // The topbar must never claim it is waiting for a client while one is connected.
    expect(document.querySelector("[data-lf-live-chip]")?.textContent ?? "").not.toContain("等待 AI 客户端");
    expect(server.paths().filter((path) => path === "/api/local/clients").length).toBeGreaterThanOrEqual(1);
  });

  it("opens this machine's operation records from the rail, remembers the address and returns home", async () => {
    seedOnboarded();
    const server = makeServer("local");
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitLocal();

    fireEvent.click(document.querySelector('[data-lf-rail-btn="records"]')!);
    await waitFor(() => expect(document.querySelector('[data-lf-page="records"]')).toBeTruthy());
    expect(window.location.hash).toBe("#records");
    expect(document.querySelector("[data-lf-rail] [aria-current='page']")?.getAttribute("data-lf-rail-btn")).toBe("records");
    expect(localStorage.getItem(REMEMBERED_ROUTE_KEY)).toBe("#records");
    expect(document.title).toContain("操作档案");
    // No task/approval/group reads are added just by opening the records page; its own tool calls
    // fail honestly in jsdom (no /api/local/mcp fixture) instead of taking over the page.
    expect(server.paths()).not.toContain("/api/local/approvals");
    expect(server.fleetCalls()).toBe(0);
    await waitFor(() =>
      expect(document.querySelector('[data-lf-records-state="error"], [data-lf-records-state="ready"], [data-lf-records-state="empty"]')).toBeTruthy()
    );

    fireEvent.click(document.querySelector('[data-lf-rail-btn="home"]')!);
    await waitFor(() => expect(document.querySelector('[data-lf-home="true"]')).toBeTruthy());
    expect(window.location.hash).toBe("#home");
  });

  it("loads workbench records for the selected local task and opens the record from its chip", async () => {
    seedOnboarded();
    const server = makeServer("local");
    server.setTasks([
      {
        task_id: "task-local-1",
        title: "核对 checkout 页面",
        state: "running",
        origin: "api",
        plan: ["打开页面", "核对摘要"],
        started_at_ms: 1_000,
        updated_at_ms: 2_000,
        last_activity_ms: 2_000,
        paused: false,
        ai_detached: false,
        sessions: [],
        calls: [],
        client: { name: "claude-code", version: "1.0" }
      }
    ]);
    server.recordsStore().push({
      id: "rec-local-seed",
      title: "修复 checkout 布局",
      revision: 1,
      tags: [],
      use_count: 0,
      last_used_at_ms: null,
      updated_at_ms: 1_500,
      task_id: "task-local-1",
      machine_id: "dev-this-0001",
      deleted: false,
      redacted: false
    });
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitLocal();
    await waitFor(() => expect(document.querySelector('[data-lf-recent-task="task-local-1"]')).toBeTruthy());
    await waitFor(() => expect(document.querySelector('[data-lf-related-record="rec-local-seed"]')).toBeTruthy());
    const listCall = server.recordsCalls().find((call) => call.name === "records.list");
    const searchCall = server.recordsCalls().find((call) => call.name === "records.search");
    expect(listCall?.args).toMatchObject({ limit: 50 });
    expect(searchCall?.args).toMatchObject({ limit: 50, task_id: "task-local-1" });
    expect(
      document.querySelector('[data-lf-recent-task="task-local-1"] [data-lf-task-record-count]')?.getAttribute("data-lf-task-record-count")
    ).toBe("1");
    fireEvent.click(document.querySelector('[data-lf-related-record="rec-local-seed"]')!);
    await waitFor(() => expect(window.location.hash).toBe("#records/rec-local-seed"));
    expect(document.title).toContain("操作档案");
  });

  it("draws the joined shell from canonical state; 设备与群组 hosts the read-only group pages and group panel", async () => {
    seedOnboarded();
    const server = makeServer("joined", "admin");
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitChip("Group: home");
    expect(document.querySelector("[data-lf-shell]")?.getAttribute("data-group-state")).toBe("joined");
    expect(document.querySelector('[data-lf-rail-btn="group"]')).toBeNull();
    // Audit/token reads wait until the settings group page / AI 接入 is open (the joined boot
    // still performs its one bounded Fleet read for the machine selector).
    expect(server.fleetCalls()).toBeGreaterThanOrEqual(1);
    expect(server.auditCalls()).toBe(0);
    expect(server.tokenCalls()).toBe(0);

    fireEvent.click(document.querySelector('[data-lf-rail-btn="settings"]')!);
    await waitFor(() => expect(document.querySelector('[data-lf-settings="true"]')).toBeTruthy());
    // 设置 opens on AI 接入, which reads this device's invite token list once.
    await waitFor(() => expect(server.tokenCalls()).toBeGreaterThanOrEqual(1));
    const tokensAfterAccess = server.tokenCalls();
    fireEvent.click(document.querySelector('[data-lf-settings-tab="devices"]')!);
    await waitFor(() => expect(document.querySelector("[data-lf-group-card]")).toBeTruthy());
    expect(window.location.hash).toBe("#settings/devices");
    expect(document.querySelector("[data-lf-device-name]")?.textContent ?? "").toContain("workshop");
    expect(document.querySelector("[data-lf-device-data-dir]")?.textContent ?? "").toContain("/home/op/.summrise");
    expect(document.querySelector('[data-lf-fleet-page="overview"]')).toBeTruthy();
    await waitFor(() => expect(document.querySelector("[data-lf-overview-machine]")).toBeTruthy());
    await waitFor(() => expect(server.auditCalls()).toBeGreaterThanOrEqual(1));
    const auditAfterOverview = server.auditCalls();
    expect(server.tokenCalls()).toBe(tokensAfterAccess);
    fireEvent.click(document.querySelector('[data-lf-group-subtab="machines"]')!);
    await waitFor(() => expect(document.querySelector('[data-lf-fleet-page="machines"]')).toBeTruthy());
    expect(server.auditCalls()).toBe(auditAfterOverview);
    expect(server.tokenCalls()).toBe(tokensAfterAccess);
    fireEvent.click(document.querySelector('[data-lf-group-subtab="activity"]')!);
    await waitFor(() => expect(server.auditCalls()).toBeGreaterThan(auditAfterOverview));
    await waitFor(() => expect(document.querySelector("[data-lf-activity-row]")).toBeTruthy());
    expect(document.querySelector('[data-lf-fleet-page="activity"]')).toBeTruthy();
    expect(server.tokenCalls()).toBe(tokensAfterAccess);

    // Group management opens the existing panel; group pages stay read-only.
    fireEvent.click(document.querySelector('[data-lf-page-group-manage]')!);
    const panel = await screen.findByRole("dialog");
    await waitFor(() => expect(panel.querySelector("[data-lf-group-panel]")).toBeTruthy());
    expect(panel.querySelector("[data-lf-group-id]")?.textContent ?? "").toContain("grp-hostless-0001");
    expect(panel.querySelector("[data-lf-group-name]")?.textContent ?? "").toContain("home");
    expect(panel.querySelector("[data-lf-anchor-state]")?.textContent ?? "").toMatch(/已配置/);
    expect(panel.querySelector("[data-lf-admin-actions]")?.getAttribute("data-lf-admin-actions")).toBe("true");
    expect(panel.textContent ?? "").not.toMatch(/Group address|host_peer_id|group host|MCP \(all machines\)/i);
    expect(panel.textContent ?? "").not.toContain(GROUP_ADDRESS);
    fireEvent.click(within(panel).getByRole("button", { name: "关闭" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

    // 设置 → AI 接入 reads the invite token list (admin) and mounts the page access panel.
    fireEvent.click(document.querySelector('[data-lf-settings-tab="access"]')!);
    await waitFor(() => expect(document.querySelector("[data-lf-invite-access]")).toBeTruthy());
    await waitFor(() => expect(server.tokenCalls()).toBeGreaterThan(tokensAfterAccess));
    await waitFor(() => expect(document.querySelector("[data-lf-ai-client]")).toBeTruthy());
    expect(server.paths()).not.toContain("/fleet");
  });

  it("gates admin group actions for a member; group pages stay read-only", async () => {
    seedOnboarded();
    makeServer("joined", "member");
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitChip("Group: home");
    fireEvent.click(document.querySelector('[data-lf-rail-btn="settings"]')!);
    fireEvent.click(document.querySelector('[data-lf-settings-tab="devices"]')!);
    await waitFor(() => expect(document.querySelector("[data-lf-group-card]")).toBeTruthy());
    fireEvent.click(document.querySelector('[data-lf-page-group-manage]')!);
    const panel = await screen.findByRole("dialog");
    await waitFor(() => expect(panel.querySelector("[data-lf-group-panel]")).toBeTruthy());
    expect(panel.querySelector("[data-lf-admin-actions]")?.getAttribute("data-lf-admin-actions")).toBe("false");
    expect(panel.querySelector("[data-lf-gated-note]")).toBeTruthy();
    expect(panel.querySelector("[data-lf-group-leave]")?.hasAttribute("disabled")).toBe(false);
    expect(panel.querySelector("[data-lf-group-promote]")).toBeNull();
    fireEvent.click(within(panel).getByRole("button", { name: "关闭" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    // No approval policy editor anywhere on the new product path.
    expect(document.querySelector("[data-lf-policy]")).toBeNull();
  });

  it("shows the out-of-sync banner and 立即同步 recovers to fresh", async () => {
    seedOnboarded();
    const server = makeServer("out-of-sync", "admin");
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitChip("Group: home · 待同步");
    const shell = document.querySelector("[data-lf-shell]")!;
    expect(shell.getAttribute("data-lf-out-of-sync")).toBe("true");
    expect(shell.getAttribute("data-group-state")).toBe("joined");
    const banner = document.querySelector('[data-lf-banner="out-of-sync"]')!;
    expect(banner).toBeTruthy();
    expect(banner.textContent ?? "").toMatch(/pending changes|待同步|同步/);
    const syncButton = document.querySelector('[data-lf-banner-action="sync"]') as HTMLButtonElement;
    expect(syncButton.textContent).toBe("立即同步");
    fireEvent.click(syncButton);
    await waitFor(() => expect(server.syncBodies()).toEqual([{ wait_ms: 1500 }]));
    await waitChip("Group: home");
    expect(document.querySelector('[data-lf-banner="out-of-sync"]')).toBeNull();
  });

  it("shows the admin-conflict deadlock banner and opens Recovery from it", async () => {
    seedOnboarded();
    makeServer("deadlock", "admin");
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitChip("Group: home · 待同步");
    const banner = document.querySelector('[data-lf-banner="admin-conflict"]')!;
    expect(banner).toBeTruthy();
    expect(banner.textContent ?? "").toMatch(/锚点签名的恢复/);
    fireEvent.click(document.querySelector('[data-lf-banner-action="recovery"]') as HTMLButtonElement);
    const panel = await screen.findByRole("dialog");
    await waitFor(() => expect(panel.querySelector('[data-lf-panel-view="recovery"]')).toBeTruthy());
    await waitFor(() => expect(panel.querySelector("[data-lf-recovery-facts]")).toBeTruthy());
    expect(panel.querySelector('[data-lf-recovery-needed="true"]')).toBeTruthy();
  });

  it("confirms before applying a recovery import, defaults focus to Cancel, and posts only on confirm", async () => {
    seedOnboarded();
    const server = makeServer("deadlock", "admin");
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitChip("Group: home · 待同步");
    fireEvent.click(document.querySelector('[data-lf-banner-action="recovery"]') as HTMLButtonElement);
    const panel = await screen.findByRole("dialog");
    await waitFor(() => expect(panel.querySelector("[data-lf-recovery-facts]")).toBeTruthy());
    expect(panel.querySelector('[data-lf-panel-view="recovery"]')).toBeTruthy();
    expect(panel.textContent ?? "").toContain("锚点恢复");
    const input = panel.querySelector('[data-lf-recovery-input="true"]') as HTMLTextAreaElement;
    // An empty paste cannot be submitted; the button says so by staying disabled.
    expect((panel.querySelector('[data-lf-recovery-import-submit="true"]') as HTMLButtonElement).disabled).toBe(true);
    fireEvent.change(input, { target: { value: '{"snapshot":{"fence_id":"f","generation":5}}' } });
    expect((panel.querySelector('[data-lf-recovery-import-submit="true"]') as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(panel.querySelector('[data-lf-recovery-import-submit="true"]') as HTMLButtonElement);
    // The first click only opens the consequence panel; nothing is posted yet and focus defaults
    // to Cancel.
    expect(panel.querySelector('[data-lf-recovery-confirm="true"]')).toBeTruthy();
    const warning = panel.querySelector('[data-lf-recovery-confirm-warning="true"]')?.textContent ?? "";
    for (const needle of ["重置群组成员与管理员", "重新接纳", "轮换恢复锚点", "重新签发", "撤回"]) {
      expect(warning).toContain(needle);
    }
    expect(server.paths()).not.toContain("/api/group/recovery/import");
    expect(document.activeElement).toBe(panel.querySelector("[data-lf-recovery-import-cancel]"));
    fireEvent.click(panel.querySelector('[data-lf-recovery-import-cancel="true"]') as HTMLButtonElement);
    expect(panel.querySelector('[data-lf-recovery-confirm="true"]')).toBeNull();
    expect(server.paths()).not.toContain("/api/group/recovery/import");

    fireEvent.click(panel.querySelector('[data-lf-recovery-import-submit="true"]') as HTMLButtonElement);
    fireEvent.click(panel.querySelector('[data-lf-recovery-import-confirm="true"]') as HTMLButtonElement);
    await waitFor(() => expect(server.paths()).toContain("/api/group/recovery/import"));
  });

  it("keeps cached facts on a failed status read, sends no Fleet read, and recovers on 重试", async () => {
    seedOnboarded();
    localStorage.setItem(CACHED_HOSTLESS_GROUP_KEY, JSON.stringify(hostlessDoc("admin")));
    const server = makeServer("unreachable", "admin");
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitChip("Group: home · 离线");
    await waitFor(() => expect(document.querySelector('[data-lf-shell]')?.getAttribute("data-group-state")).toBe("unreachable"));
    expect(document.querySelector('[data-lf-banner="read-failed"]')).toBeTruthy();
    expect(server.fleetCalls()).toBe(0);
    expect(server.paths()).not.toContain("/api/group/fleet");
    const retry = document.querySelector('[data-lf-banner-action="retry"]') as HTMLButtonElement;
    expect(retry.textContent).toBe("重试");
    server.setMode("joined");
    fireEvent.click(retry);
    await waitChip("Group: home");
    expect(document.querySelector('[data-lf-banner="read-failed"]')).toBeNull();
  });

  it("renders a removed machine as local only with a fresh-invite notice and Join sheet", async () => {
    seedOnboarded();
    makeServer("removed", "admin");
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitLocal();
    await waitFor(() => expect(document.querySelector('[data-lf-shell]')?.getAttribute("data-lf-group-phase")).toBe("removed"));
    const banner = document.querySelector('[data-lf-banner="removed"]')!;
    expect(banner.textContent ?? "").toContain("新邀请");
    expect(document.querySelector('[data-lf-rail-btn="group"]')).toBeNull();
    expect(document.querySelector("[data-lf-overlay]")).toBeNull();
    expect(document.querySelector('[data-lf-home-idle="true"]')).toBeTruthy();
    fireEvent.click(document.querySelector('[data-lf-banner-action="join"]') as HTMLButtonElement);
    const panel = await screen.findByRole("dialog");
    await waitFor(() => expect(panel.querySelector('[data-lf-panel-view="join"]')).toBeTruthy());
    expect(panel.querySelector("[data-lf-join-input]")).toBeTruthy();
  });

  it("shows pending acceptance as its own banner with a 查看 action", async () => {
    seedOnboarded();
    makeServer("pending", "member");
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitChip("Group: home");
    const banner = document.querySelector('[data-lf-banner="pending-acceptance"]')!;
    expect(banner.textContent ?? "").toContain("等待这台机器接受");
    fireEvent.click(document.querySelector('[data-lf-banner-action="accept"]') as HTMLButtonElement);
    const panel = await screen.findByRole("dialog");
    await waitFor(() => expect(panel.querySelector('[data-lf-panel-view="proposals"]')).toBeTruthy());
    await waitFor(() => expect(panel.querySelector('[data-lf-proposal-row="prop-1"]')).toBeTruthy());
    expect(panel.querySelector('[data-lf-proposal-accept="prop-1"]')).toBeTruthy();
  });

  it("bridges a legacy host-shaped status into the hostless shell without host facts or old cache", async () => {
    seedOnboarded();
    makeServer("legacy", "admin");
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitChip("Group: home");
    const bodyText = document.querySelector("[data-lf-shell]")?.textContent ?? "";
    expect(bodyText).not.toContain("Group address");
    expect(bodyText).not.toContain(GROUP_ADDRESS);
    expect(localStorage.getItem(CACHED_GROUP_KEY)).toBeNull();
    expect(localStorage.getItem(CACHED_HOSTLESS_GROUP_KEY)).not.toBeNull();
    // Group pages are reachable from 设置 → 设备与群组 (no avatar menu in the new topbar).
    expect(document.querySelector("[data-lf-avatar]")).toBeNull();
    fireEvent.click(document.querySelector('[data-lf-rail-btn="settings"]')!);
    fireEvent.click(document.querySelector('[data-lf-settings-tab="devices"]')!);
    await waitFor(() => expect(document.querySelector('[data-lf-fleet-page="overview"]')).toBeTruthy());
    expect(document.querySelector('[data-lf-group-card]')).toBeTruthy();
  });

  it("picks up a state change on window focus without a manual Retry and without re-reading Fleet", async () => {
    seedOnboarded();
    const server = makeServer("joined", "admin");
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitChip("Group: home");
    await waitFor(() => expect(server.fleetCalls()).toBeGreaterThanOrEqual(1));
    const fleetBefore = server.fleetCalls();
    server.setMode("out-of-sync");
    await act(async () => {
      window.dispatchEvent(new Event("focus"));
    });
    await waitChip("Group: home · 待同步");
    expect(document.querySelector('[data-lf-banner="out-of-sync"]')).toBeTruthy();
    expect(server.fleetCalls()).toBe(fleetBefore);
  });
});

describe("the local page redirects", () => {
  it("settles #access on 设置 → AI 接入 and #fleet/machines on 设备与群组's machines page while joined", async () => {
    seedOnboarded();
    window.history.replaceState(null, "", "/#access");
    makeServer("local");
    const first = render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitLocal();
    await waitFor(() => expect(window.location.hash).toBe("#settings/access"));
    expect(document.querySelector('[data-lf-settings-tab="access"]')?.getAttribute("aria-selected")).toBe("true");
    expect(document.querySelector("[data-lf-invite-access]")).toBeTruthy();
    expect(document.querySelector("[data-lf-access-page]")).toBeNull();
    first.unmount();
    cleanup();
    window.history.replaceState(null, "", "/#fleet/machines");
    const server = makeServer("joined", "admin");
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitChip("Group: home");
    await waitFor(() => expect(window.location.hash).toBe("#settings/devices"));
    await waitFor(() => expect(document.querySelector('[data-lf-fleet-page="machines"]')).toBeTruthy());
    expect(document.querySelector('[data-lf-settings="true"]')).toBeTruthy();
    expect(document.querySelector("[data-lf-rail] [aria-current='page']")?.getAttribute("data-lf-rail-btn")).toBe("settings");
    expect(server.fleetCalls()).toBeGreaterThanOrEqual(1);
  });

  it("redirects #machine/this/tools and #capabilities to 高级, #machine/this/machine to 设备与群组, and retired tabs to the workbench", async () => {
    seedOnboarded();
    window.history.replaceState(null, "", "/#machine/this/tools");
    makeServer("local");
    const first = render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitLocal();
    await waitFor(() => expect(window.location.hash).toBe("#settings/advanced"));
    expect(document.querySelector('[data-lf-settings-tab="advanced"]')?.getAttribute("aria-selected")).toBe("true");
    await waitFor(() => expect(document.querySelector("[data-lf-machine-tools]")).toBeTruthy());
    first.unmount();
    cleanup();
    window.history.replaceState(null, "", "/#machine/this/files");
    makeServer("local");
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitLocal();
    await waitFor(() => expect(window.location.hash).toBe("#home"));
    expect(document.querySelector('[data-lf-home="true"]')).toBeTruthy();
  });

  it("restores the remembered settings route on first run and keeps the home honest", async () => {
    seedOnboarded();
    localStorage.setItem(REMEMBERED_ROUTE_KEY, "#settings/update");
    makeServer("local");
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitLocal();
    await waitFor(() => expect(window.location.hash).toBe("#settings/update"));
    expect(document.querySelector('[data-lf-settings-panel="update"]')).toBeTruthy();
    await waitFor(() => expect(document.querySelector("[data-lf-update-current]")).toBeTruthy());
    expect(document.querySelector("[data-lf-overlay]")).toBeNull();
  });
});
