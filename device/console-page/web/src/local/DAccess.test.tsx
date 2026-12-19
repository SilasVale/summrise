import { cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FetchLike } from "../localApi";
import type { HostlessStatus } from "./localGroupModel";
import type { AiApproval, AiApprovalPolicy } from "./localAiModel";
import { DAccess } from "./DAccess";

const DEFAULT_ASK = ["terminal.write", "runs.exec", "files.write", "files.mkdir", "host.restart"];

function policyDoc(patch: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    v: 1,
    revision: 2,
    updated_at_ms: 1_700_000_000_000,
    default: { ask_tools: [...DEFAULT_ASK], browser_actions: "allow" },
    clients: { "token:tok1": { ask_tools: [...DEFAULT_ASK], browser_actions: "allow", label: "laptop-agent" } },
    limits: { max_pending: 32, max_pending_per_holder: 4, max_pending_per_task: 4, ttl_max_ms: 60_000 },
    page_present: true,
    pending: 0,
    ...patch
  };
}

function clientsDoc() {
  return {
    v: 1,
    profiles: {
      core: { tools: ["task.begin", "browser.open", "terminal.write", "txn.begin"] },
      full: { tools: ["forward.add", "monitor.add", "host.restart", "txn.begin"] }
    },
    clients: [
      {
        client_key: "install",
        credential: { kind: "install_token", id: "install" },
        label: "DeepSeek Harness 0.4.0",
        client: { name: "DeepSeek Harness", version: "0.4.0" },
        connected: true,
        tools_profile: "core",
        last_seen_ms: 1_700_000_000_000,
        recent_task: { task_id: "task-demo", title: "修复 checkout 布局", state: "running" }
      },
      {
        client_key: "token:tok1",
        credential: { kind: "fleet_token", id: "tok1" },
        label: "laptop-agent",
        client: null,
        connected: false,
        tools_profile: "full",
        last_seen_ms: null,
        recent_task: null
      }
    ]
  };
}

const tokenDoc = {
  tokens: [
    { id: "tok1", name: "laptop-agent", kind: "fleet", device_ids: ["dev-1", "dev-2"], allow_destructive: true, created_ms: 1_700_000_000_000, expires_ms: null, revoked: false }
  ],
  token_epoch: 7,
  synced_ms: 1_700_000_000_000,
  pending_ops: 0
};

function statusDoc(role: "admin" | "member" = "admin"): HostlessStatus {
  return {
    joined: true,
    removed: false,
    left: false,
    group: { id: "grp-1", name: "home" },
    role,
    thisDeviceId: "dev-1",
    fenceId: "f".repeat(64),
    generation: 4,
    admins: role === "admin" ? ["dev-1"] : ["dev-2"],
    tokenEpoch: 7,
    members: [
      { id: "dev-1", name: "workshop", role, isSelf: true },
      { id: "dev-2", name: "attic", role: "member", isSelf: false }
    ]
  } as unknown as HostlessStatus;
}

function approval(patch: Partial<AiApproval> = {}): AiApproval {
  return {
    approvalId: "apr_1",
    taskId: "task-demo",
    call: "tr-4",
    tool: "terminal.write",
    argsSummary: "npm run build",
    state: "pending",
    createdAtMs: Date.now() - 1000,
    expiresAtMs: Date.now() + 50_000,
    sessionId: "sess-term-1",
    client: { name: "DeepSeek Harness", version: "0.4.0" },
    decidedAtMs: null,
    decision: null,
    ...patch
  };
}

type Route = { method: string; match: string | RegExp; handler: (body: unknown, url: string) => { status: number; body: unknown } };

function mockFetch(routes: Route[]) {
  const calls: { method: string; url: string; body: unknown }[] = [];
  const fetchFn: FetchLike = async (input, init) => {
    const url = String(input);
    const method = (init?.method ?? "GET").toUpperCase();
    let body: unknown = null;
    try {
      body = typeof init?.body === "string" && init.body !== "" ? JSON.parse(init.body) : null;
    } catch {
      body = init?.body ?? null;
    }
    calls.push({ method, url, body });
    const route = routes.find((candidate) => candidate.method === method && (typeof candidate.match === "string" ? candidate.match === url : candidate.match.test(url)));
    const answer = route !== undefined ? route.handler(body, url) : { status: 404, body: { error: "not_found" } };
    return {
      ok: answer.status >= 200 && answer.status < 300,
      status: answer.status,
      text: async () => JSON.stringify(answer.body)
    } as unknown as Response;
  };
  return { fetchFn, calls };
}

function renderAccess(overrides: Partial<Parameters<typeof DAccess>[0]> = {}) {
  const props = {
    joined: true,
    groupName: "home",
    thisId: "dev-1",
    thisName: "workshop",
    status: statusDoc("admin"),
    localEndpoint: "http://127.0.0.1:7777/mcp",
    groupEndpoint: "http://127.0.0.1:7777/mcp/all",
    tokenFile: "/data/token",
    tokenCommand: "cat /data/token",
    pendingApprovals: [] as AiApproval[],
    historyApprovals: [] as AiApproval[],
    fetchFn: mockFetch([]).fetchFn,
    onChanged: vi.fn(),
    onOpenGroupPanel: vi.fn(),
    onOpenRecovery: vi.fn(),
    onOpenActivity: vi.fn(),
    ...overrides
  };
  return { ...render(<DAccess {...props} />), props };
}

const policyOk = (status = 200, body: unknown = policyDoc()) => ({ handler: () => ({ status, body }) });

afterEach(() => {
  cleanup();
});

describe("DAccess: endpoints and Chinese D chrome", () => {
  it("renders the four endpoints, install token facts and the pending count linkage", async () => {
    const routes: Route[] = [
      { method: "GET", match: "/api/local/approvals/policy", ...policyOk() },
      { method: "GET", match: "/api/local/clients", handler: () => ({ status: 200, body: clientsDoc() }) },
      { method: "GET", match: "/api/local/approvals", handler: () => ({ status: 200, body: { pending: [], recent: [], limits: {}, revision: 1 } }) },
      { method: "GET", match: "/api/group/tokens", handler: () => ({ status: 200, body: tokenDoc }) }
    ];
    const { fetchFn } = mockFetch(routes);
    const pending = [approval({ approvalId: "apr_a" }), approval({ approvalId: "apr_b", tool: "runs.exec", argsSummary: "npm test" })];
    renderAccess({ fetchFn, pendingApprovals: pending });
    await waitFor(() => expect(document.querySelector('[data-lf-access-pending-count="2"]')).toBeTruthy());
    const text = (document.querySelector("[data-lf-access]") as HTMLElement).textContent ?? "";
    expect(text).toContain("接入与策略");
    expect(text).toContain("接入端点");
    expect(text).toContain("http://127.0.0.1:7777/mcp");
    expect(text).toContain("http://127.0.0.1:7777/mcp/all");
    expect(text).toContain("/api/local/mcp");
    expect(text).toContain("/api/group/mcp");
    expect(text).toContain("/data/token");
    expect(text).toContain("等待确认 2");
    await waitFor(() => expect(document.querySelectorAll("[data-lf-access-pending]").length).toBe(2));
    expect(document.querySelector("[data-lf-access-pending][data-lf-access-pending-tool='terminal.write']")).toBeTruthy();
    // Page-only controls are labelled; the AI cannot approve.
    expect(text).toContain("只有目标机器本机页面能确认");
    expect(text).toContain("AI 不能自行批准");
  });
});

describe("DAccess: clients, tools profiles and recent activity", () => {
  it("lists clients with profile, activity and switches the credential profile", async () => {
    let currentProfile: "core" | "full" = "core";
    const routes: Route[] = [
      { method: "GET", match: "/api/local/approvals/policy", ...policyOk() },
      { method: "GET", match: "/api/local/clients", handler: () => ({ status: 200, body: clientsDoc() }) },
      { method: "GET", match: "/api/local/approvals", handler: () => ({ status: 200, body: { pending: [], recent: [], limits: {}, revision: 1 } }) },
      {
        method: "POST",
        match: "/api/local/clients/profile",
        handler: (body) => {
          currentProfile = (body as { profile: "core" | "full" }).profile;
          return { status: 200, body: { client_key: "install", tools_profile: currentProfile } };
        }
      }
    ];
    const { fetchFn, calls } = mockFetch(routes);
    renderAccess({ fetchFn });
    await waitFor(() => expect(document.querySelector('[data-lf-client-row="install"]')).toBeTruthy());
    const row = document.querySelector('[data-lf-client-row="install"]') as HTMLElement;
    expect(row.textContent).toContain("DeepSeek Harness 0.4.0");
    expect(row.textContent).toContain("本机安装令牌");
    expect(row.textContent).toContain("已连接");
    expect(row.textContent).toContain("修复 checkout 布局");
    expect(document.querySelector('[data-lf-client-row="token:tok1"]')?.textContent ?? "").toContain("已知");
    // txn.* is never advertised or shown, even if an answer carried it.
    const bodyText = (document.querySelector("[data-lf-access]") as HTMLElement).textContent ?? "";
    expect(bodyText).not.toContain("txn.begin");
    expect(bodyText).toContain("核心 core（默认）");
    expect(bodyText).toContain("完整 full（按凭据开启）");
    expect(document.querySelector('[data-lf-profile-card="core"]')?.textContent ?? "").not.toContain("txn.");

    fireEvent.click(document.querySelector('[data-lf-client-profile-btn="install:full"]')!);
    await waitFor(() => expect(currentProfile).toBe("full"));
    const post = calls.find((call) => call.method === "POST" && call.url === "/api/local/clients/profile");
    expect(post?.body).toEqual({ client_key: "install", profile: "full" });
    await waitFor(() => expect(document.querySelector('[data-lf-profile-notice]')?.textContent ?? "").toContain("完整 full"));
    expect(document.querySelector('[data-lf-client-row="install"]')?.getAttribute("data-lf-client-profile")).toBe("full");
  });

  it("degrades honestly when /api/local/clients is not offered by the backend and disables profile switching", async () => {
    const routes: Route[] = [
      { method: "GET", match: "/api/local/approvals/policy", ...policyOk() },
      { method: "GET", match: "/api/local/approvals", handler: () => ({ status: 200, body: { pending: [], recent: [], limits: {}, revision: 1 } }) },
      { method: "GET", match: "/api/group/tokens", handler: () => ({ status: 200, body: tokenDoc }) }
    ];
    const { fetchFn, calls } = mockFetch(routes);
    renderAccess({ fetchFn });
    await waitFor(() => expect(document.querySelector("[data-lf-clients-needed]")).toBeTruthy());
    const note = document.querySelector("[data-lf-clients-needed]")!.textContent ?? "";
    expect(note).toContain("GET /api/local/clients");
    expect(note).toContain("POST /api/local/clients/profile");
    // The list falls back to the credentials the policy already names (install + token:tok1).
    await waitFor(() => expect(document.querySelectorAll("[data-lf-client-row]").length).toBe(2));
    const btn = document.querySelector('[data-lf-client-profile-btn="install:full"]') as HTMLButtonElement;
    expect(btn.disabled).toBe(true);
    expect(calls.some((call) => call.method === "POST")).toBe(false);
  });
});

describe("DAccess: confirmation policy editor with revision CAS", () => {
  it("saves the default policy with expected_revision and shows the new revision", async () => {
    let saved: unknown = null;
    const routes: Route[] = [
      { method: "GET", match: "/api/local/approvals/policy", ...policyOk() },
      { method: "GET", match: "/api/local/clients", handler: () => ({ status: 200, body: clientsDoc() }) },
      { method: "GET", match: "/api/local/approvals", handler: () => ({ status: 200, body: { pending: [], recent: [], limits: {}, revision: 1 } }) },
      { method: "GET", match: "/api/group/tokens", handler: () => ({ status: 200, body: tokenDoc }) },
      {
        method: "POST",
        match: "/api/local/approvals/policy",
        handler: (body) => {
          saved = body;
          return { status: 200, body: policyDoc({ revision: 3, default: { ask_tools: ["terminal.write", "runs.exec", "files.write", "files.mkdir"], browser_actions: "ask" } }) };
        }
      }
    ];
    const { fetchFn, calls } = mockFetch(routes);
    renderAccess({ fetchFn });
    await waitFor(() => expect(document.querySelector('[data-lf-policy-tool="host.restart"] input')).toBeTruthy());
    const save = document.querySelector("[data-lf-policy-save]") as HTMLButtonElement;
    expect(save.disabled).toBe(true);
    // Defaults: the five destructive tools are checked, browser actions allow.
    expect((document.querySelector('[data-lf-policy-tool="terminal.write"] input') as HTMLInputElement).checked).toBe(true);
    expect((document.querySelector('[data-lf-policy-browser="allow"] input') as HTMLInputElement).checked).toBe(true);
    fireEvent.click(document.querySelector('[data-lf-policy-tool="host.restart"] input')!);
    fireEvent.click(document.querySelector('[data-lf-policy-browser="ask"] input')!);
    expect(save.disabled).toBe(false);
    fireEvent.click(save);
    await waitFor(() => expect(saved).not.toBeNull());
    expect(saved).toEqual({
      ask_tools: ["terminal.write", "runs.exec", "files.write", "files.mkdir"],
      browser_actions: "ask",
      expected_revision: 2
    });
    await waitFor(() => expect(document.querySelector("[data-lf-policy-notice]")?.textContent ?? "").toContain("修订 3"));
    expect(document.querySelector("[data-lf-policy-revision]")?.textContent ?? "").toContain("修订 3");
    // No re-read after a successful save: exactly one GET of the policy so far.
    expect(calls.filter((call) => call.method === "GET" && call.url === "/api/local/approvals/policy").length).toBe(1);
  });

  it("handles 409 policy_conflict: keeps the draft, shows the server revision and reloads on demand", async () => {
    let policyRevision = 2;
    const routes: Route[] = [
      {
        method: "GET",
        match: "/api/local/approvals/policy",
        handler: () => ({ status: 200, body: policyDoc({ revision: policyRevision, default: { ask_tools: [...DEFAULT_ASK], browser_actions: policyRevision === 2 ? "allow" : "ask" } }) })
      },
      { method: "GET", match: "/api/local/clients", handler: () => ({ status: 200, body: clientsDoc() }) },
      { method: "GET", match: "/api/local/approvals", handler: () => ({ status: 200, body: { pending: [], recent: [], limits: {}, revision: 1 } }) },
      { method: "GET", match: "/api/group/tokens", handler: () => ({ status: 200, body: tokenDoc }) },
      {
        method: "POST",
        match: "/api/local/approvals/policy",
        handler: () => {
          policyRevision = 4;
          return { status: 409, body: { error: { code: "policy_conflict", message: "the policy changed since it was read" }, message: "the policy changed since it was read", revision: 4 } };
        }
      }
    ];
    const { fetchFn, calls } = mockFetch(routes);
    renderAccess({ fetchFn });
    await waitFor(() => expect(document.querySelector('[data-lf-policy-tool="host.restart"] input')).toBeTruthy());
    fireEvent.click(document.querySelector('[data-lf-policy-tool="runs.exec"] input')!);
    fireEvent.click(document.querySelector("[data-lf-policy-save]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-policy-conflict]")).toBeTruthy());
    const conflict = document.querySelector("[data-lf-policy-conflict]")!;
    expect(conflict.textContent).toContain("策略冲突");
    expect(conflict.textContent).toContain("4");
    expect(conflict.getAttribute("data-lf-policy-conflict-revision")).toBe("4");
    // Draft is kept: runs.exec is still unchecked locally.
    expect((document.querySelector('[data-lf-policy-tool="runs.exec"] input') as HTMLInputElement).checked).toBe(false);
    expect((document.querySelector("[data-lf-policy-save]") as HTMLButtonElement).disabled).toBe(false);

    fireEvent.click(document.querySelector("[data-lf-policy-reload]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-policy-conflict]")).toBeNull());
    await waitFor(() => expect(document.querySelector("[data-lf-policy-revision]")?.textContent ?? "").toContain("修订 4"));
    // The reloaded policy has browser_actions ask; the draft follows it and runs.exec is checked again.
    await waitFor(() => expect((document.querySelector('[data-lf-policy-browser="ask"] input') as HTMLInputElement).checked).toBe(true));
    expect((document.querySelector('[data-lf-policy-tool="runs.exec"] input') as HTMLInputElement).checked).toBe(true);
    expect(calls.filter((call) => call.method === "GET" && call.url === "/api/local/approvals/policy").length).toBe(2);
  });

  it("shows the corrupt-fallback note and edits a per-credential override with its verified key", async () => {
    let saved: unknown = null;
    const routes: Route[] = [
      { method: "GET", match: "/api/local/approvals/policy", handler: () => ({ status: 200, body: policyDoc({ fallback: "defaults" }) }) },
      { method: "GET", match: "/api/local/clients", handler: () => ({ status: 200, body: clientsDoc() }) },
      { method: "GET", match: "/api/local/approvals", handler: () => ({ status: 200, body: { pending: [], recent: [], limits: {}, revision: 1 } }) },
      { method: "GET", match: "/api/group/tokens", handler: () => ({ status: 200, body: tokenDoc }) },
      {
        method: "POST",
        match: "/api/local/approvals/policy",
        handler: (body) => {
          saved = body;
          return { status: 200, body: policyDoc({ revision: 3, clients: { "token:tok1": { ask_tools: [...DEFAULT_ASK], browser_actions: "ask", label: "laptop-agent" } } }) };
        }
      }
    ];
    const { fetchFn } = mockFetch(routes);
    renderAccess({ fetchFn });
    await waitFor(() => expect(document.querySelector("[data-lf-policy-fallback]")).toBeTruthy());
    expect(document.querySelector("[data-lf-policy-fallback]")!.textContent).toContain("回退为默认策略");
    fireEvent.click(document.querySelector('[data-lf-policy-scope="token:tok1"]')!);
    await waitFor(() => expect((document.querySelector('[data-lf-policy-browser="allow"] input') as HTMLInputElement).checked).toBe(true));
    fireEvent.click(document.querySelector('[data-lf-policy-browser="ask"] input')!);
    fireEvent.click(document.querySelector("[data-lf-policy-save]")!);
    await waitFor(() => expect(saved).not.toBeNull());
    expect(saved).toEqual({ client_key: "token:tok1", ask_tools: [...DEFAULT_ASK], browser_actions: "ask", expected_revision: 2 });
  });
});

describe("DAccess: pending approvals and history", () => {
  it("shows pending approvals from event state, recent decisions from the bounded read, and merges without clobbering events", async () => {
    const pending = [approval({ approvalId: "apr_live" })];
    const history = [approval({ approvalId: "apr_done", state: "allowed_once", decidedAtMs: Date.now() - 5000, expiresAtMs: null })];
    const routes: Route[] = [
      { method: "GET", match: "/api/local/approvals/policy", ...policyOk() },
      { method: "GET", match: "/api/local/clients", handler: () => ({ status: 200, body: clientsDoc() }) },
      {
        method: "GET",
        match: "/api/local/approvals",
        handler: () => ({
          status: 200,
          body: {
            pending: [
              { approval_id: "apr_live", task_id: "task-demo", call: "tr-4", tool: "terminal.write", args_summary: "npm run build", state: "pending", created_at_ms: Date.now() - 1000, expires_at_ms: Date.now() + 50_000 },
              { approval_id: "apr_old", task_id: "task-demo", call: "tr-9", tool: "runs.exec", args_summary: "npm test", state: "pending", created_at_ms: Date.now() - 2000, expires_at_ms: Date.now() + 40_000 }
            ],
            recent: [
              { approval_id: "apr_read", task_id: "task-demo", call: "tr-8", tool: "files.write", args_summary: "a.txt", state: "denied", created_at_ms: Date.now() - 9000, decided_at_ms: Date.now() - 1000 }
            ]
          }
        })
      },
      { method: "GET", match: "/api/group/tokens", handler: () => ({ status: 200, body: tokenDoc }) }
    ];
    const { fetchFn } = mockFetch(routes);
    renderAccess({ fetchFn, pendingApprovals: pending, historyApprovals: history });
    await waitFor(() => expect(document.querySelectorAll("[data-lf-access-pending]").length).toBe(2));
    expect(document.querySelector("[data-lf-access-history]")?.textContent ?? "").toContain("已允许一次");
    await waitFor(() => expect(document.querySelector('[data-lf-access-history-row="apr_read"]')).toBeTruthy());
    expect(document.querySelector('[data-lf-access-history-row="apr_read"]')?.getAttribute("data-lf-access-history-state")).toBe("denied");
    // The event-decided row is not downgraded by the read's pending copy.
    expect(document.querySelector('[data-lf-access-pending="apr_live"]')).toBeTruthy();
  });
});

describe("DAccess: tokens and admin gate", () => {
  it("mints a scoped fleet token, reveals it once, revokes with confirmation and rotates the epoch", async () => {
    const routes: Route[] = [
      { method: "GET", match: "/api/local/approvals/policy", ...policyOk() },
      { method: "GET", match: "/api/local/clients", handler: () => ({ status: 200, body: clientsDoc() }) },
      { method: "GET", match: "/api/local/approvals", handler: () => ({ status: 200, body: { pending: [], recent: [], limits: {}, revision: 1 } }) },
      { method: "GET", match: "/api/group/tokens", handler: () => ({ status: 200, body: tokenDoc }) },
      {
        method: "POST",
        match: "/api/group/tokens",
        handler: () => ({ status: 200, body: { token: "fleet-secret-xyz", token_record: { name: "new-agent", device_ids: ["dev-1"] }, pending_sync: false } })
      },
      { method: "DELETE", match: "/api/group/tokens/tok1", handler: () => ({ status: 200, body: { revoked: true } }) },
      { method: "POST", match: "/api/group/epoch/bump", handler: () => ({ status: 200, body: { epoch: 8 } }) }
    ];
    const { fetchFn, calls } = mockFetch(routes);
    renderAccess({ fetchFn });
    await waitFor(() => expect(document.querySelector('[data-lf-token-row="tok1"]')).toBeTruthy());
    expect(document.querySelector('[data-lf-token-epoch]')?.textContent).toBe("7");

    // Empty name / no machine is refused locally with no request.
    const postsBefore = calls.filter((call) => call.method === "POST" && call.url === "/api/group/tokens").length;
    fireEvent.click(document.querySelector("[data-lf-token-mint-submit]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-token-error]")?.textContent ?? "").toContain("令牌名称"));
    fireEvent.change(document.querySelector("[data-lf-token-name]")!, { target: { value: "new-agent" } });
    fireEvent.click(document.querySelector("[data-lf-token-mint-submit]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-token-error]")?.textContent ?? "").toContain("至少选择一台机器"));
    expect(calls.filter((call) => call.method === "POST" && call.url === "/api/group/tokens").length).toBe(postsBefore);
    expect(calls.some((call) => call.url === "/api/group/tokens" && call.method === "POST" && (call.body as { token?: unknown })?.token !== undefined)).toBe(false);

    fireEvent.click(document.querySelector('[data-lf-token-device="dev-1"] input')!);
    fireEvent.click(document.querySelector("[data-lf-token-allow-destructive] input")!);
    fireEvent.click(document.querySelector("[data-lf-token-mint-submit]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-token-reveal]")).toBeTruthy());
    expect(document.querySelector("[data-lf-token-reveal]")!.textContent).toContain("fleet-secret-xyz");
    const mintCall = calls.find((call) => call.method === "POST" && call.url === "/api/group/tokens");
    expect(mintCall?.body).toMatchObject({ name: "new-agent", device_ids: ["dev-1"], allow_destructive: true });

    fireEvent.click(document.querySelector('[data-lf-token-revoke="tok1"]')!);
    fireEvent.click(document.querySelector("[data-lf-token-confirm-revoke]")!);
    await waitFor(() => expect(calls.some((call) => call.method === "DELETE" && call.url === "/api/group/tokens/tok1")).toBe(true));
    await waitFor(() => expect(document.querySelector("[data-lf-token-notice]")?.textContent ?? "").toContain("令牌已撤销"));

    fireEvent.click(document.querySelector("[data-lf-token-rotate]")!);
    fireEvent.click(document.querySelector("[data-lf-token-rotate-confirm]")!);
    await waitFor(() => expect(calls.some((call) => call.method === "POST" && call.url === "/api/group/epoch/bump")).toBe(true));
    await waitFor(() => expect(document.querySelector("[data-lf-token-notice]")?.textContent ?? "").toContain("令牌世代已推进"));
  });

  it("is a member: no token read at all, admin gate shown, and no join means a local-only token note", async () => {
    const routes: Route[] = [
      { method: "GET", match: "/api/local/approvals/policy", ...policyOk() },
      { method: "GET", match: "/api/local/clients", handler: () => ({ status: 200, body: clientsDoc() }) },
      { method: "GET", match: "/api/local/approvals", handler: () => ({ status: 200, body: { pending: [], recent: [], limits: {}, revision: 1 } }) }
    ];
    const { fetchFn, calls } = mockFetch(routes);
    renderAccess({ fetchFn, status: statusDoc("member") });
    await waitFor(() => expect(document.querySelector('[data-lf-access-admin-gate="member"]')).toBeTruthy());
    expect(calls.some((call) => call.url === "/api/group/tokens")).toBe(false);
    cleanup();

    const local = mockFetch([{ method: "GET", match: "/api/local/approvals/policy", ...policyOk(200, policyDoc({ pending: 0 })) }, { method: "GET", match: "/api/local/approvals", handler: () => ({ status: 200, body: { pending: [], recent: [], limits: {}, revision: 1 } }) }]);
    renderAccess({ fetchFn: local.fetchFn, joined: false, groupName: null, status: null });
    await waitFor(() => expect(document.querySelector("[data-lf-access-tokens-local]")).toBeTruthy());
    expect(document.querySelector("[data-lf-mcp-group]")?.textContent ?? "").toContain("加入群组后可用");
    expect(local.calls.some((call) => call.url === "/api/group/tokens")).toBe(false);
  });
});

describe("DAccess policy model surface", () => {
  it("keeps the pinned policy type round-trippable (page presence, pending, fallback)", () => {
    const parsed: AiApprovalPolicy = {
      v: 1,
      revision: 2,
      updatedAtMs: 1,
      default: { askTools: [...DEFAULT_ASK], browserActions: "allow" },
      clients: {},
      limits: { maxPending: 32, maxPendingPerHolder: 4, maxPendingPerTask: 4, ttlMaxMs: 60_000 },
      pagePresent: true,
      pendingCount: 0,
      fallback: null
    };
    expect(parsed.default.askTools).toHaveLength(5);
  });
});
