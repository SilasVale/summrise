import { cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FetchLike } from "../localApi";
import type { HostlessStatus } from "./localGroupModel";
import type { AiApproval, AiApprovalPolicy } from "./localAiModel";
import { DAccess } from "./DAccess";
import { resetLocaleForTest } from "./locale";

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

function baseRoutes(options: { tokens?: boolean } = {}): Route[] {
  const routes: Route[] = [
    { method: "GET", match: "/api/local/approvals/policy", ...policyOk() },
    { method: "GET", match: "/api/local/clients", handler: () => ({ status: 200, body: clientsDoc() }) },
    {
      method: "GET",
      match: "/api/local/approvals",
      handler: () => ({ status: 200, body: { pending: [], recent: [], limits: {}, revision: 1 } })
    }
  ];
  if (options.tokens !== false) {
    routes.push({ method: "GET", match: "/api/group/tokens", handler: () => ({ status: 200, body: tokenDoc }) });
  }
  return routes;
}

/** Install a clipboard stub that either succeeds (recording texts) or rejects like a denied browser. */
function stubClipboard(mode: "ok" | "fail" = "ok"): { written: string[]; restore: () => void } {
  const written: string[] = [];
  const descriptor = Object.getOwnPropertyDescriptor(navigator, "clipboard");
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: {
      writeText: async (text: string) => {
        if (mode === "fail") throw new Error("clipboard permission denied");
        written.push(text);
      }
    }
  });
  return {
    written,
    restore: () => {
      if (descriptor === undefined) {
        delete (navigator as unknown as { clipboard?: unknown }).clipboard;
      } else {
        Object.defineProperty(navigator, "clipboard", descriptor);
      }
    }
  };
}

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

describe("DAccess: confirmation policy warning for the approval-less workbench", () => {
  const warning = () => document.querySelector("[data-lf-policy-approval-unavailable]");

  it("warns when the default ask_tools list is non-empty, and keeps the editor usable", async () => {
    const { fetchFn } = mockFetch(baseRoutes());
    renderAccess({ fetchFn });
    await waitFor(() => expect(warning()).toBeTruthy());
    const text = warning()!.textContent ?? "";
    for (const needle of [
      "本界面的 AI 工作台没有逐次确认入口",
      "ask_tools",
      "browser_actions",
      "allow",
      "approval_unavailable",
      "不会等待或留下待确认项",
      "策略编辑器保留以兼容旧版本与 API"
    ]) {
      expect(text, needle).toContain(needle);
    }
    // The editor stays functional for compatibility: changing the draft still enables Save. The
    // warning can paint a tick before the editor's ask-tool picker (the W6->W5 warning is in the
    // read block above the editor), so wait for the picker before clicking it — CI caught a
    // fireEvent.click on null when the test raced the editor render.
    await waitFor(() => expect(document.querySelector('[data-lf-policy-tool="host.restart"] input')).toBeTruthy());
    fireEvent.click(document.querySelector('[data-lf-policy-tool="host.restart"] input')!);
    expect((document.querySelector("[data-lf-policy-save]") as HTMLButtonElement).disabled).toBe(false);
  });

  it("warns for browser actions other than allow (ask and inherit) with an empty ask_tools list", async () => {
    for (const browserActions of ["ask", "inherit"] as const) {
      const routes: Route[] = [
        {
          method: "GET",
          match: "/api/local/approvals/policy",
          ...policyOk(
            200,
            policyDoc({
              default: { ask_tools: [], browser_actions: browserActions },
              clients: { "token:tok1": { ask_tools: [], browser_actions: "allow", label: "laptop-agent" } }
            })
          )
        },
        ...baseRoutes().filter((route) => !(route.method === "GET" && route.match === "/api/local/approvals/policy"))
      ];
      const { fetchFn } = mockFetch(routes);
      renderAccess({ fetchFn });
      await waitFor(() => expect(warning()).toBeTruthy());
      expect(warning()!.textContent ?? "").toContain("approval_unavailable");
      cleanup();
    }
  });

  it("stays quiet for the supported default and warns for the current edited or overridden scope", async () => {
    const routes: Route[] = [
      {
        method: "GET",
        match: "/api/local/approvals/policy",
        ...policyOk(
          200,
          policyDoc({
            default: { ask_tools: [], browser_actions: "allow" },
            clients: { "token:tok1": { ask_tools: [], browser_actions: "ask", label: "laptop-agent" } }
          })
        )
      },
      ...baseRoutes().filter((route) => !(route.method === "GET" && route.match === "/api/local/approvals/policy"))
    ];
    const { fetchFn } = mockFetch(routes);
    renderAccess({ fetchFn });
    await waitFor(() => expect(document.querySelector('[data-lf-policy-tool="terminal.write"] input')).toBeTruthy());
    expect(warning()).toBeNull();

    // Editing the default scope into a risky draft warns immediately and clears when reverted.
    fireEvent.click(document.querySelector('[data-lf-policy-tool="terminal.write"] input')!);
    await waitFor(() => expect(warning()).toBeTruthy());
    fireEvent.click(document.querySelector('[data-lf-policy-tool="terminal.write"] input')!);
    await waitFor(() => expect(warning()).toBeNull());

    // The current scope's saved override asks even though the default is safe.
    fireEvent.click(document.querySelector('[data-lf-policy-scope="token:tok1"]')!);
    await waitFor(() => expect(warning()).toBeTruthy());
    expect(warning()!.textContent ?? "").toContain("approval_unavailable");

    // Switching back to the safe default hides it again.
    fireEvent.click(document.querySelector('[data-lf-policy-scope="default"]')!);
    await waitFor(() => expect(warning()).toBeNull());
  });

  it("renders the warning in English with the technical nouns preserved", async () => {
    resetLocaleForTest("en");
    try {
      const { fetchFn } = mockFetch(baseRoutes());
      renderAccess({ fetchFn });
      await waitFor(() => expect(warning()).toBeTruthy());
      const text = warning()!.textContent ?? "";
      for (const needle of [
        "no approval card",
        "fail immediately with approval_unavailable",
        "ask_tools",
        "browser_actions",
        "allow",
        "compatibility"
      ]) {
        expect(text, needle).toContain(needle);
      }
      expect(text).not.toMatch(/[\u4e00-\u9fff]/);
    } finally {
      resetLocaleForTest("zh");
    }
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

describe("DAccess page mode: header refresh, status strip, endpoint copy and reading order", () => {
  it("draws the page-mode status strip with the current page, group, role, pending count and local-only note", async () => {
    const { fetchFn } = mockFetch(baseRoutes());
    const pending = [approval({ approvalId: "apr_live" })];
    renderAccess({ fetchFn, pageMode: true, pendingApprovals: pending });
    await waitFor(() => expect(document.querySelector('[data-lf-access-strip] [data-lf-access-pending-count="1"]')).toBeTruthy());
    const strip = document.querySelector("[data-lf-access-strip]") as HTMLElement;
    expect(strip.textContent ?? "").toContain("接入与策略");
    expect(strip.textContent ?? "").toContain("Local");
    expect(strip.textContent ?? "").toContain("Group: home");
    expect(strip.querySelector('[data-lf-access-role="true"]')?.textContent ?? "").toContain("本机角色：管理员");
    expect(strip.textContent ?? "").toContain("等待确认 1");
    expect(strip.textContent ?? "").toContain("仅本机页面可修改 · AI 客户端不能读取或更改策略");
  });

  it("marks a local-only page as not in a group and hides the zero pending pill", async () => {
    const { fetchFn } = mockFetch(baseRoutes({ tokens: false }));
    renderAccess({ fetchFn, pageMode: true, joined: false, groupName: null, status: null });
    await waitFor(() => expect(document.querySelector("[data-lf-access-strip]")).toBeTruthy());
    const strip = document.querySelector("[data-lf-access-strip]") as HTMLElement;
    expect(strip.textContent ?? "").toContain("未加入群组");
    expect(strip.textContent ?? "").not.toContain("Group:");
    expect(strip.textContent ?? "").not.toContain("本机角色：");
    expect(strip.querySelector('[data-lf-access-pending-count="0"]')).toBeTruthy();
    expect(strip.textContent ?? "").not.toContain("等待确认 0");
  });

  it("shows the member role honestly when joined as a member", async () => {
    const { fetchFn } = mockFetch(baseRoutes({ tokens: false }));
    renderAccess({ fetchFn, pageMode: true, status: statusDoc("member") });
    await waitFor(() => expect(document.querySelector("[data-lf-access-strip]")).toBeTruthy());
    const strip = document.querySelector("[data-lf-access-strip]") as HTMLElement;
    expect(strip.querySelector('[data-lf-access-role="true"]')?.textContent ?? "").toContain("本机角色：成员");
    expect(strip.textContent ?? "").toContain("Group: home");
  });

  it("keeps the reading order endpoints, clients, policy, install token, approvals and group tokens last", async () => {
    const { fetchFn } = mockFetch(baseRoutes());
    renderAccess({ fetchFn, pageMode: true });
    await waitFor(() => expect(document.querySelector('[data-lf-token-row="tok1"]')).toBeTruthy());
    const order = [...document.querySelectorAll("[data-lf-access] > [data-lf-access-section]")].map((node) =>
      node.getAttribute("data-lf-access-section")
    );
    expect(order).toEqual(["endpoints", "clients", "policy", "install-token", "approvals", "tokens"]);
  });

  it("shows endpoints ①③ for a local-only page and marks ②④ unavailable without fake copy buttons", async () => {
    const { fetchFn } = mockFetch(baseRoutes({ tokens: false }));
    renderAccess({ fetchFn, pageMode: true, joined: false, groupName: null, status: null });
    await waitFor(() => expect(document.querySelector("[data-lf-mcp-local]")).toBeTruthy());
    expect(document.querySelector("[data-lf-mcp-local]")?.textContent ?? "").toContain("http://127.0.0.1:7777/mcp");
    expect(document.querySelector("[data-lf-mcp-page]")?.textContent ?? "").toContain("/api/local/mcp");
    expect(document.querySelector("[data-lf-mcp-group]")?.textContent ?? "").toContain("加入群组后可用");
    expect(document.querySelector("[data-lf-mcp-remote]")?.textContent ?? "").toContain("加入群组后可用");
    expect(document.querySelector('[data-lf-mcp-local] [data-lf-copy="mcp-local"]')).toBeTruthy();
    expect(document.querySelector('[data-lf-mcp-page] [data-lf-copy="mcp-page"]')).toBeTruthy();
    expect(document.querySelector("[data-lf-mcp-group] [data-lf-copy]")).toBeNull();
    expect(document.querySelector("[data-lf-mcp-remote] [data-lf-copy]")).toBeNull();
    const clipboard = stubClipboard("ok");
    try {
      fireEvent.click(document.querySelector("[data-lf-access-copy-all]")!);
      await waitFor(() => expect(clipboard.written).toHaveLength(1));
      expect(clipboard.written[0]).toContain("http://127.0.0.1:7777/mcp");
      expect(clipboard.written[0]).toContain("/api/local/mcp");
      expect(clipboard.written[0]).not.toContain("/mcp/all");
      expect(clipboard.written[0]).not.toContain("POST /api/group/mcp");
    } finally {
      clipboard.restore();
    }
  });

  it("copies all available endpoints and each bridge card with feedback, and reports a copy failure honestly", async () => {
    const clipboard = stubClipboard("ok");
    try {
      const { fetchFn } = mockFetch(baseRoutes());
      renderAccess({ fetchFn, pageMode: true });
      await waitFor(() => expect(document.querySelector('[data-lf-mcp-group] [data-lf-copy="mcp-group"]')).toBeTruthy());
      const copyAll = document.querySelector("[data-lf-access-copy-all]") as HTMLButtonElement;
      expect(copyAll).toBeTruthy();
      fireEvent.click(copyAll);
      await waitFor(() => expect(clipboard.written).toHaveLength(1));
      expect(clipboard.written[0]).toContain("http://127.0.0.1:7777/mcp");
      expect(clipboard.written[0]).toContain("http://127.0.0.1:7777/mcp/all");
      expect(clipboard.written[0]).toContain("/api/local/mcp");
      expect(clipboard.written[0]).toContain("POST /api/group/mcp");
      await waitFor(() => expect(copyAll.textContent ?? "").toContain("已复制"));
      await waitFor(() => expect(document.querySelector("[data-lf-copy-live]")?.textContent ?? "").toContain("已复制"));
      fireEvent.click(document.querySelector('[data-lf-copy="mcp-page"]')!);
      await waitFor(() => expect(clipboard.written[1]).toBe("/api/local/mcp"));
      fireEvent.click(document.querySelector('[data-lf-copy="mcp-remote"]')!);
      await waitFor(() => expect(clipboard.written[2]).toBe("POST /api/group/mcp"));
      cleanup();
    } finally {
      clipboard.restore();
    }

    const failing = stubClipboard("fail");
    try {
      const { fetchFn } = mockFetch(baseRoutes());
      renderAccess({ fetchFn, pageMode: true });
      await waitFor(() => expect(document.querySelector("[data-lf-access-copy-all]")).toBeTruthy());
      fireEvent.click(document.querySelector("[data-lf-access-copy-all]")!);
      await waitFor(() => expect(document.querySelector("[data-lf-copy-error]")).toBeTruthy());
      expect(document.querySelector("[data-lf-copy-error]")?.textContent ?? "").toContain("手动");
      expect(document.querySelector("[data-lf-access-copy-all]")?.textContent ?? "").not.toContain("已复制");
      expect(document.querySelector("[data-lf-copy-live]")?.textContent ?? "").toContain("复制失败");
    } finally {
      failing.restore();
    }
  });

  it("re-fetches policy, clients, approvals and group tokens only when refreshSignal advances", async () => {
    let phase = 0;
    const routes: Route[] = [
      {
        method: "GET",
        match: "/api/local/approvals/policy",
        handler: () => ({
          status: 200,
          body: policyDoc({
            revision: phase === 0 ? 2 : 3,
            default: { ask_tools: phase === 0 ? [...DEFAULT_ASK] : ["terminal.write"], browser_actions: phase === 0 ? "allow" : "ask" }
          })
        })
      },
      {
        method: "GET",
        match: "/api/local/clients",
        handler: () => {
          const doc = clientsDoc();
          if (phase === 0) return { status: 200, body: doc };
          return {
            status: 200,
            body: {
              ...doc,
              clients: [
                { ...doc.clients[0], label: "DeepSeek Harness 0.4.1", tools_profile: "full" },
                doc.clients[1]
              ]
            }
          };
        }
      },
      {
        method: "GET",
        match: "/api/local/approvals",
        handler: () => ({
          status: 200,
          body: {
            pending:
              phase === 0
                ? []
                : [
                    {
                      approval_id: "apr_refresh",
                      task_id: "task-demo",
                      call: "tr-7",
                      tool: "runs.exec",
                      args_summary: "npm test",
                      state: "pending",
                      created_at_ms: Date.now(),
                      expires_at_ms: Date.now() + 50_000
                    }
                  ],
            recent: [],
            limits: {},
            revision: 1
          }
        })
      },
      {
        method: "GET",
        match: "/api/group/tokens",
        handler: () => ({
          status: 200,
          body: {
            ...tokenDoc,
            tokens:
              phase === 0
                ? tokenDoc.tokens
                : [...tokenDoc.tokens, { id: "tok2", name: "release-bot", kind: "fleet", device_ids: ["dev-1"], allow_destructive: false, created_ms: 1_700_000_000_000, expires_ms: null, revoked: false }]
          }
        })
      }
    ];
    const { fetchFn, calls } = mockFetch(routes);
    const view = renderAccess({ fetchFn, pageMode: true, refreshSignal: 3 });
    await waitFor(() => expect(document.querySelector('[data-lf-policy-revision="2"]')).toBeTruthy());
    await waitFor(() => expect(document.querySelector('[data-lf-token-row="tok1"]')).toBeTruthy());
    await waitFor(() => expect(document.querySelector('[data-lf-client-row="install"]')?.textContent ?? "").toContain("DeepSeek Harness 0.4.0"));
    const reads = (path: string) => calls.filter((call) => call.method === "GET" && call.url === path).length;
    const snapshotReads = () => [
      reads("/api/local/approvals/policy"),
      reads("/api/local/clients"),
      reads("/api/local/approvals"),
      reads("/api/group/tokens")
    ];
    // The initial value is the baseline: mounting does not read twice, and a lower value is ignored.
    expect(snapshotReads()).toEqual([1, 1, 1, 1]);
    view.rerender(<DAccess {...view.props} refreshSignal={2} />);
    await Promise.resolve();
    expect(snapshotReads()).toEqual([1, 1, 1, 1]);
    expect(document.querySelector('[data-lf-policy-revision="2"]')).toBeTruthy();

    phase = 1;
    view.rerender(<DAccess {...view.props} refreshSignal={4} />);
    await waitFor(() => expect(document.querySelector('[data-lf-policy-revision="3"]')).toBeTruthy());
    await waitFor(() => expect(document.querySelector('[data-lf-access-pending="apr_refresh"]')).toBeTruthy());
    await waitFor(() => expect(document.querySelector('[data-lf-client-row="install"]')?.getAttribute("data-lf-client-profile")).toBe("full"));
    await waitFor(() => expect(document.querySelector('[data-lf-token-row="tok2"]')).toBeTruthy());
    expect(document.querySelector('[data-lf-client-row="install"]')?.textContent ?? "").toContain("DeepSeek Harness 0.4.1");
    expect(snapshotReads()).toEqual([2, 2, 2, 2]);
  });

  it("keeps valid data and surfaces every error when a manual refresh fails transiently", async () => {
    let fail = false;
    const routes: Route[] = [
      {
        method: "GET",
        match: "/api/local/approvals/policy",
        handler: () => (fail ? { status: 503, body: { error: "unavailable" } } : { status: 200, body: policyDoc() })
      },
      {
        method: "GET",
        match: "/api/local/clients",
        handler: () => (fail ? { status: 500, body: { error: "boom" } } : { status: 200, body: clientsDoc() })
      },
      {
        method: "GET",
        match: "/api/local/approvals",
        handler: () => (fail ? { status: 503, body: { error: "unavailable" } } : { status: 200, body: { pending: [], recent: [], limits: {}, revision: 1 } })
      },
      {
        method: "GET",
        match: "/api/group/tokens",
        handler: () => (fail ? { status: 503, body: { error: "unavailable" } } : { status: 200, body: tokenDoc })
      }
    ];
    const { fetchFn } = mockFetch(routes);
    const view = renderAccess({ fetchFn, pageMode: true, refreshSignal: 0 });
    await waitFor(() => expect(document.querySelector('[data-lf-token-row="tok1"]')).toBeTruthy());
    await waitFor(() => expect(document.querySelector('[data-lf-client-row="install"]')?.textContent ?? "").toContain("DeepSeek Harness 0.4.0"));
    expect(document.querySelector('[data-lf-policy-tool="terminal.write"] input')).toBeTruthy();

    fail = true;
    view.rerender(<DAccess {...view.props} refreshSignal={1} />);
    await waitFor(() => expect(document.querySelector("[data-lf-policy-error]")).toBeTruthy());
    await waitFor(() => expect(document.querySelector("[data-lf-clients-error]")).toBeTruthy());
    await waitFor(() => expect(document.querySelector("[data-lf-approvals-error]")).toBeTruthy());
    await waitFor(() => expect(document.querySelector("[data-lf-tokens-error]")).toBeTruthy());
    // Old valid data stays on screen while the errors are shown; nothing is silently cleared.
    expect(document.querySelector('[data-lf-policy-tool="terminal.write"] input')).toBeTruthy();
    expect(document.querySelector('[data-lf-client-row="install"]')?.textContent ?? "").toContain("DeepSeek Harness 0.4.0");
    expect(document.querySelector('[data-lf-token-row="tok1"]')).toBeTruthy();
  });

  it("re-reads only AI clients from the AI clients refresh button", async () => {
    const routes = baseRoutes();
    const { fetchFn, calls } = mockFetch(routes);
    renderAccess({ fetchFn, pageMode: true });
    await waitFor(() => expect(document.querySelector('[data-lf-client-row="install"]')).toBeTruthy());
    const reads = (path: string) => calls.filter((call) => call.method === "GET" && call.url === path).length;
    expect(document.querySelectorAll("[data-lf-clients-refresh]")).toHaveLength(1);
    fireEvent.click(document.querySelector("[data-lf-clients-refresh]")!);
    await waitFor(() => expect(reads("/api/local/clients")).toBe(2));
    expect(reads("/api/local/approvals/policy")).toBe(1);
    expect(reads("/api/local/approvals")).toBe(1);
    expect(reads("/api/group/tokens")).toBe(1);
  });

  it("refreshes policy, clients and approvals for a member without ever reading group tokens", async () => {
    const { fetchFn, calls } = mockFetch(baseRoutes({ tokens: false }));
    const view = renderAccess({ fetchFn, pageMode: true, status: statusDoc("member"), refreshSignal: 0 });
    await waitFor(() => expect(document.querySelector('[data-lf-access-admin-gate="member"]')).toBeTruthy());
    const reads = (path: string) => calls.filter((call) => call.method === "GET" && call.url === path).length;
    expect([reads("/api/local/approvals/policy"), reads("/api/local/clients"), reads("/api/local/approvals")]).toEqual([1, 1, 1]);
    view.rerender(<DAccess {...view.props} refreshSignal={1} />);
    await waitFor(() => expect(reads("/api/local/clients")).toBe(2));
    await waitFor(() => expect(reads("/api/local/approvals/policy")).toBe(2));
    await waitFor(() => expect(reads("/api/local/approvals")).toBe(2));
    expect(reads("/api/group/tokens")).toBe(0);
    expect(document.querySelector('[data-lf-access-admin-gate="member"]')).toBeTruthy();
  });

  it("copies the install token path, read command and setup snippet, and shows an honest missing state", async () => {
    const clipboard = stubClipboard("ok");
    try {
      const { fetchFn } = mockFetch(baseRoutes());
      renderAccess({ fetchFn, pageMode: true });
      await waitFor(() => expect(document.querySelector('[data-lf-copy="token-file"]')).toBeTruthy());
      fireEvent.click(document.querySelector('[data-lf-copy="token-file"]')!);
      await waitFor(() => expect(clipboard.written[0]).toBe("/data/token"));
      await waitFor(() => expect(document.querySelector('[data-lf-copy="token-file"]')?.textContent ?? "").toContain("已复制"));
      fireEvent.click(document.querySelector('[data-lf-copy="token-command"]')!);
      await waitFor(() => expect(clipboard.written[1]).toBe("cat /data/token"));
      fireEvent.click(document.querySelector('[data-lf-copy="mcp-snippet"]')!);
      await waitFor(() => expect(clipboard.written[2]).toContain("claude mcp add summrise --transport http"));
      await waitFor(() => expect(clipboard.written[2]).toContain("http://127.0.0.1:7777/mcp"));
      cleanup();

      renderAccess({ fetchFn, pageMode: true, tokenFile: null, tokenCommand: null });
      await waitFor(() => expect(document.querySelector("[data-lf-token-missing]")).toBeTruthy());
      expect(document.querySelector("[data-lf-token-missing]")?.textContent ?? "").toContain("尚未生成安装令牌");
      expect(document.querySelector("[data-lf-token-file]")).toBeNull();
      expect(document.querySelector('[data-lf-copy="token-command"]')).toBeNull();
      expect(document.querySelector("[data-lf-access-snippet]")).toBeNull();
      expect(document.querySelector("[data-lf-token-recovery]")).toBeTruthy();
    } finally {
      clipboard.restore();
    }
  });

  it("renders the page-mode Access chrome in English with no Chinese leak", async () => {
    resetLocaleForTest("en");
    try {
      const routes: Route[] = [
        { method: "GET", match: "/api/local/approvals/policy", ...policyOk() },
        {
          method: "GET",
          match: "/api/local/clients",
          handler: () => ({ status: 200, body: { ...clientsDoc(), clients: [] } })
        },
        { method: "GET", match: "/api/local/approvals", handler: () => ({ status: 200, body: { pending: [], recent: [], limits: {}, revision: 1 } }) },
        { method: "GET", match: "/api/group/tokens", handler: () => ({ status: 200, body: tokenDoc }) }
      ];
      const { fetchFn } = mockFetch(routes);
      renderAccess({ fetchFn, pageMode: true });
      await waitFor(() => expect(document.querySelector("[data-lf-mcp-local]")).toBeTruthy());
      const text = document.querySelector("[data-lf-access]")?.textContent ?? "";
      for (const needle of ["Access & policy", "Access endpoints", "Copy all endpoints", "Local install token", "Approvals & history", "Group tokens"]) {
        expect(text, needle).toContain(needle);
      }
      const copyAll = document.querySelector("[data-lf-access-copy-all]") as HTMLElement | null;
      expect(copyAll?.getAttribute("aria-label") ?? "").toMatch(/Copy all endpoints/i);
      expect(text).not.toMatch(/[\u4e00-\u9fff]/);
    } finally {
      resetLocaleForTest("zh");
    }
  });
});

describe("DAccess policy controls: add-tool picker and keyboard scope tabs", () => {
  it("adds a non-default tool from the + Add tool picker and saves it in ask_tools", async () => {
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
          return {
            status: 200,
            body: policyDoc({
              revision: 3,
              default: { ask_tools: [...DEFAULT_ASK, "forward.add"], browser_actions: "allow" }
            })
          };
        }
      }
    ];
    const { fetchFn } = mockFetch(routes);
    renderAccess({ fetchFn, pageMode: true });
    await waitFor(() => expect(document.querySelector('[data-lf-policy-tool="host.restart"] input')).toBeTruthy());
    const addSelect = document.querySelector("[data-lf-policy-add-tool]") as HTMLSelectElement;
    expect(addSelect).toBeTruthy();
    expect([...addSelect.options].some((option) => option.value === "forward.add")).toBe(true);
    fireEvent.change(addSelect, { target: { value: "forward.add" } });
    await waitFor(() => expect(document.querySelector('[data-lf-policy-tool-extra="forward.add"] input')).toBeTruthy());
    expect((document.querySelector('[data-lf-policy-tool-extra="forward.add"] input') as HTMLInputElement).checked).toBe(true);
    const save = document.querySelector("[data-lf-policy-save]") as HTMLButtonElement;
    expect(save.disabled).toBe(false);
    fireEvent.click(save);
    await waitFor(() => expect(saved).not.toBeNull());
    expect((saved as { ask_tools: string[] }).ask_tools).toEqual([...DEFAULT_ASK, "forward.add"]);
    await waitFor(() => expect(document.querySelector("[data-lf-policy-revision]")?.textContent ?? "").toContain("修订 3"));
  });

  it("moves across policy scope tabs with ArrowRight and keeps roving focus", async () => {
    const { fetchFn } = mockFetch(baseRoutes());
    renderAccess({ fetchFn, pageMode: true });
    await waitFor(() => expect(document.querySelector('[data-lf-policy-scope="default"]')).toBeTruthy());
    const defaultTab = document.querySelector('[data-lf-policy-scope="default"]') as HTMLButtonElement;
    defaultTab.focus();
    fireEvent.keyDown(defaultTab, { key: "ArrowRight" });
    await waitFor(() => expect(document.querySelector('[data-lf-policy-scope="token:tok1"]')?.getAttribute("aria-selected")).toBe("true"));
    expect(document.activeElement).toBe(document.querySelector('[data-lf-policy-scope="token:tok1"]'));
    expect(document.querySelector('[data-lf-policy-scope="default"]')?.getAttribute("tabindex")).toBe("-1");
    expect(document.querySelector('[data-lf-policy-scope="token:tok1"]')?.getAttribute("tabindex")).toBe("0");
  });
});

describe("DAccess: token tool-scope visibility", () => {
  it("shows the tool count and warns about a stale scope with missing and extra tools", async () => {
    const scopedDoc = {
      ...tokenDoc,
      default_tool_count: 57,
      tokens: [
        {
          ...tokenDoc.tokens[0],
          tools: ["files.read", "txn.begin"],
          tool_count: 54,
          default_tool_count: 57,
          missing_tools: ["task.begin", "browser.click"],
          extra_tools: ["txn.begin"],
          scope_stale: true
        }
      ]
    };
    const routes: Route[] = [
      { method: "GET", match: "/api/local/approvals/policy", ...policyOk() },
      { method: "GET", match: "/api/local/clients", handler: () => ({ status: 200, body: clientsDoc() }) },
      { method: "GET", match: "/api/local/approvals", handler: () => ({ status: 200, body: { pending: [], recent: [], limits: {}, revision: 1 } }) },
      { method: "GET", match: "/api/group/tokens", handler: () => ({ status: 200, body: scopedDoc }) }
    ];
    const { fetchFn } = mockFetch(routes);
    renderAccess({ fetchFn });
    await waitFor(() => expect(document.querySelector('[data-lf-token-row="tok1"]')).toBeTruthy());
    expect(document.querySelector("[data-lf-token-scope]")?.textContent).toContain("54 / 57");
    const warning = document.querySelector('[data-lf-token-scope-warning="tok1"]');
    expect(warning?.textContent).toContain("缺少 2 个工具");
    expect(warning?.textContent).toContain("task.begin");
    expect(warning?.textContent).toContain("多出 1 个");
    expect(warning?.textContent).toContain("txn.begin");
    expect(document.querySelector("[data-lf-token-scope-note]")?.textContent).toContain("新令牌使用当前默认工具范围");
  });
});
