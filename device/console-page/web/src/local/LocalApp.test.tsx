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

function localMcpReply(body: { id?: number; method?: string; params?: { name?: string } }): Response {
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
  let text = "{}";
  if (name === "txn.begin") text = JSON.stringify({ txn: "txn-local-1" });
  if (name === "terminal.list") text = "[]";
  if (name === "files.list") text = JSON.stringify({ entries: [] });
  if (name === "runs.list") text = "[]";
  if (name === "system.process_list") text = "[]";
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
  let statusHold: Promise<void> | null = null;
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
      return localMcpReply(body as { id?: number; method?: string; params?: { name?: string } });
    }
    if (url === "/api/group/mcp") {
      return reply(200, { jsonrpc: "2.0", id: 1, result: { content: [{ type: "text", text: "{}" }] } });
    }
    if (url === "/api/panel") {
      return reply(200, {
        version: "2.2.1",
        mcp_endpoint: GROUP_MCP.local,
        token_file: "/home/op/.summrise/install-token",
        token_command: "cat /home/op/.summrise/install-token",
        data_dir: "/home/op/.summrise"
      });
    }
    if (url === "/api/local/tasks") return reply(200, { tasks: [] });
    if (url.startsWith("/api/local/tasks/")) return reply(404, { error: "task_unknown", message: "no such task" }, "Not Found");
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
      const chip = document.querySelector("[data-lf-group-chip]");
      expect(chip?.textContent ?? "").toContain(text);
    },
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

describe("the hostless page shell", () => {
  it("shows the three-choice onboarding on first run with no group reads and no sign-in", async () => {
    const server = makeServer("local");
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    expect(await screen.findByRole("heading", { name: "This machine is ready" })).toBeTruthy();
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20));
    });
    const onboarding = document.querySelector("[data-lf-onboarding]")!;
    const buttons = [...onboarding.querySelectorAll("button")].map((button) => button.textContent?.trim());
    expect(buttons).toEqual(["Use this machine only", "Create a group", "Join a group"]);
    expect(onboarding.querySelector('input[type="password"]')).toBeNull();
    expect(screen.queryByRole("button", { name: /^(sign in|log in)$/i })).toBeNull();
    expect(document.body.textContent ?? "").not.toContain("console.saisi.online");
    expect(server.statusCalls()).toBeGreaterThanOrEqual(1);
    expect(server.fleetCalls()).toBe(0);
  });

  it("enters the local-only workspace with six Machine tabs, Local only chip and no Fleet nav", async () => {
    seedOnboarded();
    const server = makeServer("local");
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitChip("Local only");
    await waitFor(() => expect(document.querySelector('[data-lf-shell]')?.getAttribute("data-group-state")).toBe("local"));
    // The rail is the only Machine navigation (the old in-page tab strip is gone); each group has
    // exactly one aria-current and the window strip never claims it.
    expect(document.querySelector("nav.lf-tabs")).toBeNull();
    expect(document.querySelectorAll("[data-lf-workspace-tab]").length).toBe(0);
    const tabs = [...document.querySelectorAll("aside.lf-rail nav[aria-label='Machine'] [data-lf-tab]")].map((entry) =>
      entry.getAttribute("data-lf-tab")
    );
    expect(tabs).toEqual(["terminal", "screen", "files", "runs", "tools", "machine"]);
    const current = [...document.querySelectorAll("aside.lf-rail [data-lf-tab][aria-current='page']")].map((entry) => entry.getAttribute("data-lf-tab"));
    expect(current).toEqual(["terminal"]);
    expect(document.querySelectorAll("[data-lf-fleet]").length).toBe(0);
    // D shell: the brand lives in the topbar (before the breadcrumb), the ops sidebar shows the
    // empty AI state only after the first successful task read, and the stage holds the tab body.
    const brand = document.querySelector("[data-lf-topbar] .lf-brand");
    expect(brand?.textContent).toContain("Summrise");
    expect(document.querySelector("aside.lf-rail .lf-brand")).toBeNull();
    expect(document.querySelector("[data-lf-topbar] [data-lf-breadcrumb]")).toBeTruthy();
    await waitFor(() => expect(document.querySelector("[data-lf-ai-empty]")?.textContent).toContain("当前没有 AI 任务"));
    const ops = document.querySelector("[data-lf-ops]")!;
    expect(ops.textContent).toContain("AI 操作");
    expect(ops.textContent).toContain("查看接入方式");
    expect(document.querySelector("[data-lf-stage]")).toBeTruthy();
    expect(document.querySelector("[data-lf-stage] [data-lf-tab-body][data-lf-tab='terminal']")).toBeTruthy();
    expect(document.querySelector("[data-lf-dock]")).toBeTruthy();
    const footer = document.querySelector("[data-lf-rail-footer]")!.textContent ?? "";
    expect(footer).toContain("Not in a group");
    // One bounded boot read of the task list; no AI action posts, no approvals read with no task.
    expect(server.paths().filter((path) => path === "/api/local/tasks").length).toBe(1);
    expect(server.paths()).not.toContain("/api/local/approvals");
    expect(server.paths()).not.toContain("/api/local/operator/pause");
    expect(server.fleetCalls()).toBe(0);
    expect(server.paths()).not.toContain("/fleet");
  });

  it("draws the joined admin shell from local canonical state, with Fleet pages reading only while open", async () => {
    seedOnboarded();
    const server = makeServer("joined", "admin");
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitChip("Group: home");
    const shell = document.querySelector("[data-lf-shell]")!;
    expect(shell.getAttribute("data-group-state")).toBe("joined");
    expect(shell.getAttribute("data-lf-group-phase")).toBe("joined");
    expect([...document.querySelectorAll("[data-lf-fleet]")].map((entry) => entry.getAttribute("data-lf-fleet"))).toEqual([
      "overview",
      "machines",
      "activity",
      "access"
    ]);
    const footer = document.querySelector("[data-lf-rail-footer]")!.textContent ?? "";
    expect(footer).toContain("Group: home");
    expect(footer).toContain("Admin");
    expect(footer).toContain("1 admin");
    expect(footer).toContain("2 machines");
    expect(footer).toContain("Fresh");
    expect(footer).not.toContain("Group address");
    expect(footer).not.toContain(GROUP_ADDRESS);
    expect(server.paths()).not.toContain("/api/group/audit");
    expect(server.tokenCalls()).toBe(0);

    // Group panel: group id/name, anchor, endpoints and admin actions; no host address anywhere.
    fireEvent.click(document.querySelector("[data-lf-group-chip]")!);
    const panel = await screen.findByRole("dialog");
    const body = within(panel);
    await waitFor(() => expect(panel.querySelector("[data-lf-group-panel]")).toBeTruthy());
    expect(panel.querySelector("[data-lf-group-panel]")?.getAttribute("data-lf-panel-view")).toBe("group");
    expect(panel.querySelector("[data-lf-group-id]")?.textContent ?? "").toContain("grp-hostless-0001");
    expect(panel.querySelector("[data-lf-group-name]")?.textContent ?? "").toContain("home");
    expect(panel.querySelector("[data-lf-anchor-state]")?.textContent ?? "").toMatch(/Configured/);
    expect(panel.querySelector("[data-lf-mcp-local]")?.textContent ?? "").toContain("/mcp");
    expect(panel.querySelector("[data-lf-mcp-group]")?.textContent ?? "").toContain("/mcp/all");
    expect(panel.querySelector("[data-lf-admin-actions]")?.getAttribute("data-lf-admin-actions")).toBe("true");
    expect(panel.textContent ?? "").not.toMatch(/Group address|host_peer_id|group host|MCP \(all machines\)/i);
    expect(panel.textContent ?? "").not.toContain(GROUP_ADDRESS);
    fireEvent.click(body.getByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

    // Activity is the only page that reads the audit window; Access is the only one that reads tokens.
    fireEvent.click(document.querySelector('[data-lf-fleet="overview"]')!);
    await waitFor(() => expect(document.querySelector('[data-lf-fleet-page="overview"]')).toBeTruthy());
    await waitFor(() => expect(document.querySelector("[data-lf-overview-machine]")).toBeTruthy());
    expect(server.auditCalls()).toBe(0);
    expect(server.tokenCalls()).toBe(0);
    fireEvent.click(document.querySelector('[data-lf-fleet="activity"]')!);
    await waitFor(() => expect(server.auditCalls()).toBeGreaterThanOrEqual(1));
    await waitFor(() => expect(document.querySelector("[data-lf-activity-row]")).toBeTruthy());
    expect(server.tokenCalls()).toBe(0);
    fireEvent.click(document.querySelector('[data-lf-fleet="access"]')!);
    await waitFor(() => expect(server.tokenCalls()).toBeGreaterThanOrEqual(1));
    await waitFor(() => expect(document.querySelector("[data-lf-token-row]")).toBeTruthy());
    expect(server.paths()).not.toContain("/fleet");
  });

  it("gates admin actions for a member and issues no token read on Access", async () => {
    seedOnboarded();
    const server = makeServer("joined", "member");
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitChip("Group: home");
    expect(document.querySelectorAll("[data-lf-fleet]").length).toBe(4);
    fireEvent.click(document.querySelector("[data-lf-group-chip]")!);
    const panel = await screen.findByRole("dialog");
    await waitFor(() => expect(panel.querySelector("[data-lf-group-panel]")).toBeTruthy());
    expect(panel.querySelector("[data-lf-admin-actions]")?.getAttribute("data-lf-admin-actions")).toBe("false");
    expect(panel.querySelector("[data-lf-gated-note]")).toBeTruthy();
    expect(within(panel).getByRole("button", { name: "Leave group" }).hasAttribute("disabled")).toBe(false);
    expect(within(panel).getByRole("button", { name: "Pair this machine as admin" })).toBeTruthy();
    expect(within(panel).queryByRole("button", { name: "Promote member" })).toBeNull();
    fireEvent.click(within(panel).getByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

    fireEvent.click(document.querySelector('[data-lf-fleet="access"]')!);
    await waitFor(() => expect(document.querySelector("[data-lf-access-admin-gate]")).toBeTruthy());
    expect(document.querySelector("[data-lf-access-admin-gate]")?.getAttribute("data-lf-access-admin-gate")).toBe("member");
    expect(server.tokenCalls()).toBe(0);
  });

  it("shows the out-of-sync banner, keeps Fleet canonical, and Sync now recovers to fresh", async () => {
    seedOnboarded();
    const server = makeServer("out-of-sync", "admin");
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitChip("Group: home · Out of sync");
    const shell = document.querySelector("[data-lf-shell]")!;
    expect(shell.getAttribute("data-lf-out-of-sync")).toBe("true");
    expect(document.querySelectorAll("[data-lf-fleet]").length).toBe(4);
    const banner = document.querySelector('[data-lf-banner="out-of-sync"]')!;
    expect(banner).toBeTruthy();
    expect(banner.textContent ?? "").toContain("2 pending changes");
    // Local tabs keep working and the terminal still mounts; the rail marks the one current tab.
    expect(document.querySelector('aside.lf-rail [data-lf-tab="terminal"]')?.getAttribute("aria-current")).toBe("page");
    const syncButton = document.querySelector('[data-lf-banner-action="sync"]') as HTMLButtonElement;
    expect(syncButton.textContent).toBe("Sync now");
    fireEvent.click(syncButton);
    await waitFor(() => expect(server.syncBodies()).toEqual([{ wait_ms: 1500 }]));
    await waitChip("Group: home");
    expect(document.querySelector('[data-lf-banner="out-of-sync"]')).toBeNull();
    expect(document.querySelectorAll("[data-lf-fleet]").length).toBe(4);
  });

  it("shows the admin-conflict deadlock banner and opens Recovery from it", async () => {
    seedOnboarded();
    makeServer("deadlock", "admin");
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitChip("Group: home · Recovery needed");
    const banner = document.querySelector('[data-lf-banner="admin-conflict"]')!;
    expect(banner).toBeTruthy();
    expect(banner.textContent ?? "").toMatch(/anchor-signed recovery/);
    expect(document.querySelectorAll("[data-lf-fleet]").length).toBe(4);
    fireEvent.click(document.querySelector('[data-lf-banner-action="recovery"]') as HTMLButtonElement);
    const panel = await screen.findByRole("dialog");
    await waitFor(() => expect(panel.querySelector('[data-lf-panel-view="recovery"]')).toBeTruthy());
    expect(panel.querySelector("[data-lf-recovery]")).toBeTruthy();
  });

  it("keeps cached facts on a failed status read, sends no Fleet read, and recovers on Retry", async () => {
    seedOnboarded();
    localStorage.setItem(CACHED_HOSTLESS_GROUP_KEY, JSON.stringify(hostlessDoc("admin")));
    const server = makeServer("unreachable", "admin");
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitChip("Group unavailable");
    await waitFor(() => expect(document.querySelector('[data-lf-shell]')?.getAttribute("data-group-state")).toBe("unreachable"));
    expect(document.querySelector('[data-lf-banner="read-failed"]')).toBeTruthy();
    expect(document.querySelectorAll("[data-lf-fleet]").length).toBe(0);
    const footer = document.querySelector("[data-lf-rail-footer]")!.textContent ?? "";
    expect(footer).toContain("Group: home");
    expect(footer).toContain("Could not read group state");
    expect(server.fleetCalls()).toBe(0);
    expect(server.paths()).not.toContain("/api/group/fleet");

    server.setMode("joined");
    fireEvent.click(document.querySelector('[data-lf-banner-action="retry"]') as HTMLButtonElement);
    await waitChip("Group: home");
    await waitFor(() => expect(document.querySelectorAll("[data-lf-fleet]").length).toBe(4));
    expect(document.querySelector('[data-lf-banner="read-failed"]')).toBeNull();
  });

  it("renders a removed machine as local only with a fresh-invite notice and Join sheet", async () => {
    seedOnboarded();
    makeServer("removed", "admin");
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitChip("Local only");
    await waitFor(() => expect(document.querySelector('[data-lf-shell]')?.getAttribute("data-lf-group-phase")).toBe("removed"));
    const banner = document.querySelector('[data-lf-banner="removed"]')!;
    expect(banner.textContent ?? "").toContain("fresh invite");
    expect(document.querySelectorAll("[data-lf-fleet]").length).toBe(0);
    const footer = document.querySelector("[data-lf-rail-footer]")!.textContent ?? "";
    expect(footer).toContain("Removed from group home");
    expect(document.querySelector('[data-lf-tab="terminal"]')).toBeTruthy();
    fireEvent.click(document.querySelector('[data-lf-banner-action="join"]') as HTMLButtonElement);
    const panel = await screen.findByRole("dialog");
    await waitFor(() => expect(panel.querySelector('[data-lf-panel-view="join"]')).toBeTruthy());
    expect(panel.querySelector("[data-lf-join-input]")).toBeTruthy();
  });

  it("shows pending acceptance as its own banner with a review action", async () => {
    seedOnboarded();
    makeServer("pending", "member");
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitChip("Group: home · Pending");
    const banner = document.querySelector('[data-lf-banner="pending-acceptance"]')!;
    expect(banner.textContent ?? "").toContain("needs this machine's acceptance");
    fireEvent.click(document.querySelector('[data-lf-banner-action="accept"]') as HTMLButtonElement);
    const panel = await screen.findByRole("dialog");
    await waitFor(() => expect(panel.querySelector('[data-lf-panel-view="proposals"]')).toBeTruthy());
    expect(panel.querySelector("[data-lf-incoming-acceptance]")).toBeTruthy();
  });

  it("bridges a legacy host-shaped status into the hostless shell without host facts or old cache", async () => {
    seedOnboarded();
    makeServer("legacy", "admin");
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitChip("Group: home");
    const footer = document.querySelector("[data-lf-rail-footer]")!.textContent ?? "";
    expect(footer).not.toContain("Group address");
    expect(footer).not.toContain(GROUP_ADDRESS);
    expect(localStorage.getItem(CACHED_GROUP_KEY)).toBeNull();
    expect(localStorage.getItem(CACHED_HOSTLESS_GROUP_KEY)).not.toBeNull();
    expect(document.querySelectorAll("[data-lf-fleet]").length).toBe(4);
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
    await waitChip("Group: home · Out of sync");
    expect(document.querySelector('[data-lf-banner="out-of-sync"]')).toBeTruthy();
    expect(server.fleetCalls()).toBe(fleetBefore);
  });

  it("opens the MCP access card from the avatar menu even when local only", async () => {
    seedOnboarded();
    makeServer("local");
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitChip("Local only");
    fireEvent.click(document.querySelector("[data-lf-avatar]")!);
    fireEvent.click(screen.getByRole("button", { name: "MCP access" }));
    const panel = await screen.findByRole("dialog");
    await waitFor(() => expect(panel.querySelector('[data-lf-panel-view="mcp"]')).toBeTruthy());
    expect(panel.querySelector("[data-lf-mcp-page]")?.textContent ?? "").toContain("/mcp");
    expect(panel.querySelector("[data-lf-mcp-group]")?.textContent ?? "").toContain("/mcp/all");
  });
});

describe("the hostless page route table", () => {
  it("settles a Fleet bookmark on a joined machine and falls back to the machine Terminal when removed", async () => {
    seedOnboarded();
    window.history.replaceState(null, "", "/#fleet/machines");
    const server = makeServer("joined", "admin");
    const first = render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitFor(() => expect(document.querySelector('[data-lf-fleet-page="machines"]')).toBeTruthy());
    first.unmount();
    cleanup();
    window.history.replaceState(null, "", "/#fleet/machines");
    makeServer("removed", "admin");
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitChip("Local only");
    await waitFor(() => expect(document.querySelector('[data-lf-page="machine"]')).toBeTruthy());
    expect(window.location.hash).toBe("#machine/this/terminal");
    expect(server.statusCalls()).toBeGreaterThanOrEqual(1);
  });

  it("restores the remembered machine route on first run", async () => {
    seedOnboarded();
    localStorage.setItem(REMEMBERED_ROUTE_KEY, "#machine/this/files");
    makeServer("local");
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitChip("Local only");
    await waitFor(() => expect(window.location.hash).toBe("#machine/this/files"));
    expect(document.querySelector('aside.lf-rail [data-lf-tab="files"]')?.getAttribute("aria-current")).toBe("page");
    expect(document.querySelector('[data-lf-stage] [data-lf-tab-body][data-lf-tab="files"]')).toBeTruthy();
  });
});
