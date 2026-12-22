import { act, cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Session } from "../api";
import { resetLocalDoorForTest } from "../localDoor";
import { resetPageTxnForTest } from "../terminalTxn";
import { ONBOARDED_KEY } from "../localRoutes";
import { LocalApp, resetLocalPageForTest } from "./LocalApp";
import { readableArg } from "./DWorkbench";
import { LOCALE_STORAGE_KEY, resetLocaleForTest } from "./locale";

const SESSION: Session = {
  authenticated: true,
  via: "local",
  scope: "local",
  device_id: "dev-this-0001",
  name: "workshop",
  version: "2.2.1"
};
const GROUP_MCP = { local: "http://127.0.0.1:7738/mcp/local", group: "http://127.0.0.1:7738/mcp/all" };
const ACTION_SUMMARY = JSON.stringify({ text: "npm run build", cwd: "~/summrise-product" });
const PLAN = ["打开 checkout 页面", "填写卡号", "点击 “Pay” 按钮", "运行构建", "验证结果页"];
function reply(status: number, body: unknown, statusText = ""): Response {
  return {
    ok: status >= 200 && status < 300,
    status,
    statusText,
    text: async () => (typeof body === "string" ? body : JSON.stringify(body)),
    json: async () => body
  } as unknown as Response;
}

function domRect(left: number, top: number, width: number, height: number): DOMRect {
  return { left, top, width, height, right: left + width, bottom: top + height, x: left, y: top, toJSON: () => ({}) } as DOMRect;
}

/** The board-1 fixture: 5-step task, 2 done + 1 running + 1 waiting approval + 1 pending. */
function demoFixture(now: number) {
  const task = {
    task_id: "task-demo",
    title: "修复 checkout 布局",
    state: "running",
    origin: "api",
    plan: PLAN,
    started_at_ms: now - 42_000,
    updated_at_ms: now - 1_000,
    last_activity_ms: now - 1_000,
    client: { name: "claude-code", version: "1.0" }
  };
  const calls = [
    { trace: "tr-1", tool: "browser.open", plan_step: 0, title: "打开 checkout 页面", args_summary: "localhost:3000/checkout", state: "done", started_at_ms: now - 9_000, ended_at_ms: now - 8_200, ms: 800 },
    { trace: "tr-2", tool: "browser.eval", plan_step: 1, title: "填写卡号", args_summary: "#card-number · 测试卡号", state: "done", started_at_ms: now - 8_100, ended_at_ms: now - 7_200, ms: 900 },
    { trace: "tr-3", tool: "browser.eval", plan_step: 2, title: "点击 Pay 按钮", args_summary: "#pay-btn.click() · 等待页面响应", state: "running", started_at_ms: now - 2_000 },
    { trace: "tr-4", tool: "terminal.write", plan_step: 3, title: "运行本地构建，再读取页面确认结果", args_summary: ACTION_SUMMARY, state: "waiting_approval", started_at_ms: now - 5_000, session_id: "sess-term-1", approval_id: "apr_1" },
    { trace: "tr-5", tool: "browser.screenshot", plan_step: 4, title: "验证结果页", args_summary: "确认支付结果", state: "pending" }
  ];
  const approval = {
    approval_id: "apr_1",
    task_id: "task-demo",
    call: "tr-4",
    tool: "terminal.write",
    args_summary: ACTION_SUMMARY,
    state: "pending",
    created_at_ms: now - 1_000,
    expires_at_ms: now + 26_000,
    session_id: "sess-term-1",
    client: { name: "claude-code", version: "1.0" }
  };
  return { task, calls, approval };
}

function autoFixture(now: number) {
  const task = {
    task_id: "task-auto",
    title: "自动巡检测试",
    state: "running",
    origin: "auto",
    plan: null,
    started_at_ms: now - 90_000,
    updated_at_ms: now - 30_000,
    last_activity_ms: now - 1_000,
    client: { name: "summrise-auto", version: "1.0" }
  };
  const calls = [
    { trace: "tr-a1", tool: "terminal.write", title: "运行 echo ready", args_summary: "echo ready", state: "done", started_at_ms: now - 3_500, ended_at_ms: now - 3_100, ms: 400, session_id: "sess-auto-term" },
    { trace: "tr-a2", tool: "terminal.write", title: "运行 npm test", args_summary: "npm test", state: "running", started_at_ms: now - 1_500, session_id: "sess-auto-term" }
  ];
  return { task, calls };
}

type FetchRecord = { path: string; method: string; body: unknown };
type WorkbenchOptions = {
  tasks?: unknown[];
  details?: Record<string, { task: unknown; calls: unknown[] }>;
  pending?: unknown[];
  recent?: unknown[];
  decisionNetworkError?: boolean;
  cancelStatus?: number;
  handbackStatus?: number;
  endStatus?: number;
};

function makeWorkbench(options: WorkbenchOptions = {}) {
  const records: FetchRecord[] = [];
  let decisionFailuresLeft = options.decisionNetworkError === true ? 1 : 0;
  let takeoverAttempts = 0;
  let ended = false;
  const fetchMock = vi.fn(async (input: string | URL | Request, init?: RequestInit) => {
    const url = String(input);
    const path = url.split("?")[0]!;
    const method = (init?.method ?? "GET").toUpperCase();
    let body: unknown;
    if (typeof init?.body === "string") {
      try {
        body = JSON.parse(init.body);
      } catch {
        body = init.body;
      }
    }
    records.push({ path, method, body });
    if (path === "/api/group/status") {
      return reply(200, {
        joined: false,
        removed: false,
        left: false,
        this_device_id: "dev-this-0001",
        role: "member",
        anchor: { configured: false },
        legacy: { host_config_present: false, host_authority: "retired" },
        mcp: GROUP_MCP
      });
    }
    if (path === "/api/panel") return reply(200, { version: "2.2.1", mcp_endpoint: GROUP_MCP.local, token_file: "/tmp/token", token_command: "cat /tmp/token", data_dir: "/tmp/ai" });
    if (path === "/api/local/tasks" && method === "GET") return reply(200, { tasks: options.tasks ?? [] });
    if (path.startsWith("/api/local/tasks/") && method === "GET") {
      const id = decodeURIComponent(path.slice("/api/local/tasks/".length));
      const detail = options.details?.[id];
      return detail === undefined ? reply(404, { error: "task_unknown" }, "Not Found") : reply(200, detail);
    }
    if (path === "/api/local/approvals" && method === "GET") {
      return reply(200, { pending: options.pending ?? [], recent: options.recent ?? [], limits: { max_pending: 32, max_pending_per_holder: 4, max_pending_per_task: 4, ttl_max_ms: 3_600_000 }, revision: 4 });
    }
    if (/^\/api\/local\/approvals\/[^/]+\/decision$/.test(path) && method === "POST") {
      if (decisionFailuresLeft > 0) {
        decisionFailuresLeft -= 1;
        throw new TypeError("Failed to fetch");
      }
      const decision = (body as { decision?: string })?.decision;
      return reply(200, {
        approval_id: "apr_1",
        state: decision === "deny" ? "denied" : "allowed_once",
        decided_at_ms: Date.now(),
        call: "tr-4",
        tool: "terminal.write",
        task_id: "task-demo",
        session_id: "sess-term-1"
      });
    }
    if (path === "/api/local/operator" && method === "GET") {
      return reply(200, { v: 1, revision: 2, operator_paused: false, paused_tasks: [], pending_approvals: 0, observe_connections: 0, tasks: [] });
    }
    if (path === "/api/local/operator/pause" && method === "POST") {
      const paused = (body as { paused?: boolean })?.paused === true;
      return reply(200, { operator_paused: paused, changed: true, revision: 3, task_id: null, paused });
    }
    if (/^\/api\/local\/operator\/tasks\/[^/]+\/takeover$/.test(path) && method === "POST") {
      takeoverAttempts += 1;
      if (takeoverAttempts === 1) {
        return reply(409, { error: "calls_in_flight", message: "calls in flight", calls: [{ trace: "tr-3", tool: "browser.eval", session_id: "sess-browser-1", elapsed_ms: 3200 }] });
      }
      return reply(200, { task_id: "task-demo", state: "handed_over", handover_id: "ho-1", handed_over_at_ms: Date.now(), sessions: [{ session_id: "sess-term-1", kind: "terminal" }] });
    }
    if (/^\/api\/local\/operator\/calls\/[^/]+\/cancel$/.test(path) && method === "POST") {
      if ((options.cancelStatus ?? 200) !== 200) return reply(options.cancelStatus ?? 200, { error: "call_not_cancellable" }, "Conflict");
      return reply(200, { trace: "tr-3", cancelled: true, state: "cancelled" });
    }
    if (/^\/api\/local\/operator\/tasks\/[^/]+\/handback$/.test(path) && method === "POST") {
      if ((options.handbackStatus ?? 200) !== 200) return reply(options.handbackStatus ?? 200, { error: "task_not_handed_over" }, "Conflict");
      return reply(200, { task_id: "task-demo", state: "running", sessions: [] });
    }
    if (/^\/api\/local\/operator\/tasks\/[^/]+\/end$/.test(path) && method === "POST") {
      if ((options.endStatus ?? 200) !== 200) return reply(options.endStatus ?? 200, { error: "task_unknown" }, "Conflict");
      ended = true;
      const outcome = (body as { outcome?: string })?.outcome === "aborted" ? "aborted" : "completed";
      return reply(200, { task_id: "task-demo", state: outcome, ended_at_ms: Date.now(), reason: (body as { reason?: string })?.reason ?? null });
    }
    if (path === "/api/local/mcp") {
      const methodName = (body as { method?: string })?.method;
      if (methodName === "tools/list") return reply(200, { jsonrpc: "2.0", id: 1, result: { tools: [] } });
      return reply(200, { jsonrpc: "2.0", id: 1, result: { content: [{ type: "text", text: "{}" }] } });
    }
    if (path.startsWith("/api/panel/")) return reply(200, {});
    if (path.startsWith("/api/group/")) return reply(404, { error: "not_found" }, "Not Found");
    return reply(404, { error: "not_found", message: `no route ${url}` }, "Not Found");
  });
  vi.stubGlobal("fetch", fetchMock);
  return {
    records,
    ended: () => ended,
    count: (path: string, method = "GET") => records.filter((entry) => entry.path === path && entry.method === method).length,
    posts: (path: string) => records.filter((entry) => entry.path === path && entry.method === "POST").map((entry) => entry.body),
    decisionPosts: () => records.filter((entry) => entry.method === "POST" && entry.path.endsWith("/decision")).map((entry) => entry.body)
  };
}

type SourceListener = (event: MessageEvent) => void;
class FakeSource {
  static instances: FakeSource[] = [];
  readonly url: string;
  readonly listeners = new Map<string, Set<SourceListener>>();
  onerror: ((event: Event) => void) | null = null;
  closed = false;
  constructor(url: string) {
    this.url = url;
    FakeSource.instances.push(this);
  }
  addEventListener(type: string, listener: SourceListener) {
    const set = this.listeners.get(type) ?? new Set<SourceListener>();
    set.add(listener);
    this.listeners.set(type, set);
  }
  removeEventListener(type: string, listener: SourceListener) {
    this.listeners.get(type)?.delete(listener);
  }
  close() {
    this.closed = true;
  }
  emit(type: string, data: unknown) {
    const event = { data: JSON.stringify(data) } as MessageEvent;
    for (const listener of [...(this.listeners.get(type) ?? [])]) listener(event);
  }
}

function seed(taskId = "task-demo"): void {
  localStorage.setItem(ONBOARDED_KEY, "1");
  localStorage.setItem("summrise.local.task", taskId);
}
const eventsSource = () => FakeSource.instances.find((source) => source.url.includes("/events"));
const observeSource = () => FakeSource.instances.find((source) => source.url.includes("/api/local/observe"));

async function live(): Promise<void> {
  await waitFor(() => expect(eventsSource()).toBeTruthy(), { timeout: 4_000 });
  act(() => {
    eventsSource()!.emit("snapshot", { lines: [], running: [] });
  });
  await waitFor(() => expect(document.querySelector("[data-lf-live-chip]")?.textContent ?? "").toContain("AI 正在操作"), { timeout: 4_000 });
}

function mountDemo(extra: WorkbenchOptions = {}) {
  const now = Date.now();
  const demo = demoFixture(now);
  const server = makeWorkbench({ tasks: [demo.task], details: { "task-demo": { task: demo.task, calls: demo.calls } }, pending: [demo.approval], ...extra });
  vi.stubGlobal("EventSource", FakeSource);
  render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
  return { demo, server };
}

async function waitForApproval(): Promise<void> {
  await waitFor(() => expect(document.querySelector('[data-lf-approval="apr_1"]')).toBeTruthy(), { timeout: 4_000 });
}

beforeEach(() => {
  localStorage.clear();
  window.history.replaceState(null, "", "/");
  resetLocalPageForTest();
  resetLocalDoorForTest();
  resetPageTxnForTest();
  FakeSource.instances = [];
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  resetLocalPageForTest();
  resetLocalDoorForTest();
  resetPageTxnForTest();
  window.history.replaceState(null, "", "/");
});

describe("Option D workbench on the local page", () => {
  it("draws board-1: topbar, exact English+Chinese chrome, 5 steps, approval card, plan 3 / 5 and the window stage", async () => {
    seed();
    const { server } = mountDemo();
    await waitForApproval();
    await live();

    const topbar = document.querySelector("[data-lf-topbar]")!;
    expect(topbar.textContent ?? "").toContain("Summrise");
    expect(topbar.textContent ?? "").toContain("本机");
    expect(topbar.textContent ?? "").toContain("workshop");
    expect(topbar.textContent ?? "").toContain("任务");
    expect(document.querySelector("[data-lf-task-chip]")?.textContent).toContain("修复 checkout 布局");
    expect(document.querySelector("[data-lf-live-chip]")?.textContent ?? "").toMatch(/AI 正在操作\s*00:4[0-9]/);
    expect(document.querySelector("[data-lf-pause]")?.textContent ?? "").toContain("暂停");
    expect(document.querySelector("[data-lf-local-chip]")?.textContent ?? "").toContain("Local");
    expect(document.querySelector("[data-lf-group-chip]")).toBeNull();
    expect(document.querySelector("[data-lf-task-chip]")?.textContent ?? "").not.toContain("…");

    const ops = document.querySelector("[data-lf-ops]")!;
    expect(ops.textContent ?? "").toContain("AI 操作");
    expect(ops.textContent ?? "").toContain("实时");
    expect(document.querySelector("[data-lf-ops-sub]")?.textContent ?? "").toContain("任务：修复 checkout 布局 · 5 步 · 1 个等待确认");
    const steps = [...document.querySelectorAll("[data-lf-step]")];
    expect(steps.map((step) => step.getAttribute("data-lf-step-state"))).toEqual(["done", "done", "active", "waiting", "pending"]);
    expect(document.querySelector('[data-lf-step="0"]')?.textContent ?? "").toContain("0.8s");
    expect(document.querySelector('[data-lf-step="2"]')?.textContent ?? "").toContain("进行中");
    expect(document.querySelector("[data-lf-plan]")?.textContent ?? "").toContain("3 / 5");
    expect(document.querySelector("[data-lf-plan-next]")?.textContent ?? "").toContain("下一步：运行本地构建，再读取页面确认结果");
    expect(document.querySelector("[data-lf-ops]")?.textContent ?? "").toContain("接手操作");

    // Approval card: tool/meta, two-line mockup cmd (`$ npm run build` + `cwd …`), note, orange CTA.
    const approveStep = document.querySelector('[data-lf-step="3"]')!;
    expect(approveStep.textContent ?? "").toContain("运行构建");
    expect(approveStep.textContent ?? "").toContain("等待确认");
    const approval = document.querySelector('[data-lf-approval="apr_1"]')!;
    expect(approval.querySelector(".cmd")?.textContent ?? "").toContain("npm run build");
    expect(approval.querySelector(".cmd span")?.textContent ?? "").toContain("cwd ~/summrise-product");
    expect(approval.textContent ?? "").toMatch(/预计 \d+s · 只读构建/);
    expect(approval.querySelector("[data-lf-approval-allow]")?.textContent).toContain("允许一次");
    expect(approval.querySelector("[data-lf-approval-deny]")?.textContent).toContain("拒绝");
    expect(document.querySelector("[data-lf-approval-history]")).toBeNull();

    // Stage: tabs for the windows the task actually uses, follow on, real draggable windows, Dock.
    const stage = document.querySelector("[data-lf-stage]")!;
    expect(stage.textContent ?? "").toContain("操作显示");
    expect(document.querySelector("[data-lf-stage-sub]")?.textContent).toContain("Browser · 步骤 3 / 5");
    expect([...document.querySelectorAll("[data-lf-window-tab]")].map((tab) => tab.getAttribute("data-lf-window-tab"))).toEqual(["browser", "terminal"]);
    expect(document.querySelector("[data-lf-follow]")?.getAttribute("aria-checked")).toBe("true");
    expect(document.querySelector('[data-lf-window="browser"]')?.textContent ?? "").toContain("浏览器会话");
    expect(document.querySelector('[data-lf-window="terminal"]')?.textContent ?? "").toContain("终端会话 #1");
    expect(document.querySelector('[data-lf-window="terminal"]')?.textContent ?? "").toContain("下一步 · 待批准");
    expect(document.querySelector('[data-lf-dock-badge]')?.textContent).toBe("1");
    expect(document.querySelector('[data-lf-dock]')?.getAttribute("data-lf-dock-active")).toBe("browser");
    expect(document.querySelector("[data-lf-stage-caption]")?.textContent ?? "").toContain("步骤 3 / 5");
    expect(document.querySelector("[data-lf-stage-caption]")?.textContent ?? "").toContain("browser.eval");
    expect(document.querySelector("[data-lf-mission-open]")).toBeTruthy();
    // Bounded boot reads only; the observation stream is separate from the one /events stream.
    expect(server.count("/api/local/tasks")).toBe(1);
    expect(server.count("/api/local/tasks/task-demo")).toBe(1);
    expect(server.count("/api/local/approvals")).toBe(1);
    expect(FakeSource.instances.filter((source) => source.url.includes("/events")).length).toBe(1);
    expect(FakeSource.instances.filter((source) => source.url.includes("/api/local/observe")).length).toBe(1);
  });

  it("allows once: POST allow_once, optimistic card removal + 处理记录 已允许, and NO reconcile re-read", async () => {
    seed();
    const { server } = mountDemo();
    await waitForApproval();
    await live();
    fireEvent.click(document.querySelector("[data-lf-approval-allow]")!);
    await waitFor(() => expect(document.querySelector('[data-lf-approval="apr_1"]')).toBeNull(), { timeout: 4_000 });
    await waitFor(() => expect(document.querySelector('[data-lf-history-approval="apr_1"]')?.textContent ?? "").toContain("已允许"), { timeout: 4_000 });
    expect(server.decisionPosts()).toEqual([{ decision: "allow_once" }]);
    expect(document.querySelector("[data-lf-approval-history]")?.textContent ?? "").toContain("处理记录");
    expect(server.count("/api/local/approvals")).toBe(1);
    expect(server.count("/api/local/tasks/task-demo")).toBe(1);
    // The terminal call is running now: its step is active and the next step is pending.
    expect(document.querySelector('[data-lf-step="3"]')?.getAttribute("data-lf-step-state")).toBe("active");
  });

  it("denies: POST deny, history 已拒绝, no terminal run", async () => {
    seed();
    const { server } = mountDemo();
    await waitForApproval();
    await live();
    fireEvent.click(document.querySelector("[data-lf-approval-deny]")!);
    await waitFor(() => expect(document.querySelector('[data-lf-approval="apr_1"]')).toBeNull(), { timeout: 4_000 });
    await waitFor(() => expect(document.querySelector('[data-lf-history-approval="apr_1"]')?.textContent ?? "").toContain("已拒绝"), { timeout: 4_000 });
    expect(server.decisionPosts()).toEqual([{ decision: "deny" }]);
    expect(server.count("/api/local/approvals")).toBe(1);
  });

  it("shows the unknown-result error with 重新发送 after a network failure and reconciles once", async () => {
    seed();
    const { server } = mountDemo({ decisionNetworkError: true });
    await waitForApproval();
    await live();
    fireEvent.click(document.querySelector("[data-lf-approval-allow]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-approval-error]")).toBeTruthy(), { timeout: 4_000 });
    expect(document.querySelector("[data-lf-approval-error]")?.textContent ?? "").toMatch(/结果未知|重新发送|未确认|稍后/);
    expect(document.querySelector("[data-lf-approval-retry]")).toBeTruthy();
    // One bounded reconcile read, never an automatic resend.
    await waitFor(() => expect(server.count("/api/local/approvals")).toBeGreaterThanOrEqual(2), { timeout: 4_000 });
    expect(server.decisionPosts().length).toBe(1);
    fireEvent.click(document.querySelector("[data-lf-approval-retry]")!);
    await waitFor(() => expect(document.querySelector('[data-lf-approval="apr_1"]')).toBeNull(), { timeout: 4_000 });
    expect(server.decisionPosts().length).toBe(2);
  });

  it("pauses and resumes all tasks optimistically (one POST each, no re-read) and Esc pauses", async () => {
    seed();
    const { server } = mountDemo();
    await waitForApproval();
    await live();
    fireEvent.click(document.querySelector("[data-lf-pause]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-live-chip]")?.textContent ?? "").toContain("AI 已暂停"), { timeout: 4_000 });
    expect(server.posts("/api/local/operator/pause")).toEqual([{ scope: "all", paused: true }]);
    fireEvent.click(document.querySelector("[data-lf-pause]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-live-chip]")?.textContent ?? "").toContain("AI 正在操作"), { timeout: 4_000 });
    expect(server.posts("/api/local/operator/pause")).toHaveLength(2);
    expect(server.count("/api/local/operator")).toBe(1);
    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() => expect(document.querySelector("[data-lf-live-chip]")?.textContent ?? "").toContain("AI 已暂停"), { timeout: 4_000 });
    expect(server.posts("/api/local/operator/pause")).toHaveLength(3);
  });

  it("filters steps by window (terminal → 1 step, files → empty notice, all → 5)", async () => {
    seed();
    mountDemo();
    await waitForApproval();
    await live();
    fireEvent.click(document.querySelector('[data-lf-ops-filter="terminal"]')!);
    await waitFor(() => expect(document.querySelectorAll("[data-lf-step]").length).toBe(1), { timeout: 4_000 });
    expect(document.querySelector("[data-lf-step]")?.textContent ?? "").toContain("运行构建");
    fireEvent.click(document.querySelector('[data-lf-ops-filter="files"]')!);
    await waitFor(() => expect(document.querySelector("[data-lf-ops-filter-empty]")).toBeTruthy(), { timeout: 4_000 });
    fireEvent.click(document.querySelector('[data-lf-ops-filter="all"]')!);
    await waitFor(() => expect(document.querySelectorAll("[data-lf-step]").length).toBe(5), { timeout: 4_000 });
  });

  it("takeover: 409 in-flight prompt, cancels the call, hands over, makes the terminal interactive, then hands back", async () => {
    seed();
    const { server } = mountDemo();
    await waitForApproval();
    await live();
    fireEvent.click(document.querySelector("[data-lf-takeover]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-takeover-inflight]")).toBeTruthy(), { timeout: 4_000 });
    expect(document.querySelector("[data-lf-takeover-inflight]")?.textContent ?? "").toContain("browser.eval");
    fireEvent.click(document.querySelector("[data-lf-takeover-cancel]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-live-chip]")?.textContent ?? "").toContain("你已接手 · AI 已暂停"), { timeout: 5_000 });
    expect(server.posts("/api/local/operator/calls/tr-3/cancel")).toEqual([{}]);
    expect(server.posts("/api/local/operator/tasks/task-demo/takeover")).toHaveLength(2);
    expect(document.querySelector("[data-lf-handback]")).toBeTruthy();
    expect(document.querySelector("[data-lf-pause]")).toBeNull();
    expect(document.querySelector('[data-lf-window="terminal"] [data-lf-interactive="terminal"]')).toBeTruthy();
    // Observation stops while the operator holds the session; resumed on handback.
    await waitFor(() => expect(observeSource()?.closed).toBe(true), { timeout: 4_000 });
    fireEvent.click(document.querySelector("[data-lf-handback]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-live-chip]")?.textContent ?? "").toContain("AI 正在操作"), { timeout: 4_000 });
    expect(server.posts("/api/local/operator/tasks/task-demo/handback")).toHaveLength(1);
    expect(server.count("/api/local/tasks/task-demo")).toBe(1);
  });

  it("ends through the dialog: outcome + optional reason, ended note, closed observation, no re-read", async () => {
    seed();
    const { server } = mountDemo();
    await waitForApproval();
    await live();
    fireEvent.click(document.querySelector("[data-lf-end-task]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-end-dialog]")).toBeTruthy(), { timeout: 4_000 });
    const dialog = document.querySelector("[data-lf-end-dialog]")!;
    expect(dialog.textContent ?? "").toContain("标记为完成");
    expect(dialog.textContent ?? "").toContain("中止");
    fireEvent.click(dialog.querySelector('[data-lf-end-outcome="completed"]')!);
    fireEvent.change(dialog.querySelector("[data-lf-end-reason]")!, { target: { value: "构建通过，提前收尾" } });
    fireEvent.click(dialog.querySelector("[data-lf-end-confirm]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-end-dialog]")).toBeNull(), { timeout: 4_000 });
    await waitFor(() => expect(document.querySelector("[data-lf-ended-note]")).toBeTruthy(), { timeout: 4_000 });
    expect(server.posts("/api/local/operator/tasks/task-demo/end")).toEqual([{ outcome: "completed", reason: "构建通过，提前收尾" }]);
    expect(document.querySelector("[data-lf-live-chip]")?.textContent ?? "").toContain("任务已完成");
    expect(server.count("/api/local/tasks/task-demo")).toBe(1);
    expect(server.ended()).toBe(true);
    await waitFor(() => expect(observeSource()?.closed).toBe(true), { timeout: 4_000 });
  });

  it("cancels a running call from its active step card", async () => {
    seed();
    const { server } = mountDemo();
    await waitForApproval();
    await live();
    expect(document.querySelector('[data-lf-cancel-call="tr-3"]')).toBeTruthy();
    fireEvent.click(document.querySelector('[data-lf-cancel-call="tr-3"]')!);
    await waitFor(() => expect(server.posts("/api/local/operator/calls/tr-3/cancel")).toHaveLength(1), { timeout: 4_000 });
  });

  it("renders an auto task with no plan as flat call cards: 已执行 N 次调用, never a 3 / 5 fraction", async () => {
    const now = Date.now();
    const auto = autoFixture(now);
    seed("task-auto");
    makeWorkbench({ tasks: [auto.task], details: { "task-auto": { task: auto.task, calls: auto.calls } }, pending: [] });
    vi.stubGlobal("EventSource", FakeSource);
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitFor(() => expect(document.querySelector("[data-lf-ops-sub]")?.textContent ?? "").toContain("自动巡检测试"), { timeout: 4_000 });
    await live();
    const ops = document.querySelector("[data-lf-ops]")!;
    expect(ops.textContent ?? "").toContain("已执行 2 次调用");
    expect(ops.textContent ?? "").toContain("0 个等待确认");
    expect(document.querySelector("[data-lf-plan]")).toBeNull();
    expect(ops.textContent ?? "").not.toMatch(/3\s*\/\s*5/);
    expect(document.querySelectorAll("[data-lf-ops] .step").length).toBe(2);
    expect(document.querySelector("[data-lf-stage-sub]")?.textContent).toContain("已执行 2 次调用");
  });

  it("lists the newest operation first, follows it at the top, stops after scrolling down and resumes at the top", async () => {
    const now = Date.now();
    const auto = autoFixture(now);
    const longCalls = Array.from({ length: 40 }, (_, index) => ({
      trace: `tr-long-${index}`,
      task_id: "task-auto",
      tool: "terminal.write",
      title: `长操作 ${index + 1}`,
      args_summary: `echo ${index + 1}`,
      state: "done",
      started_at_ms: now - 3_000 + index,
      ended_at_ms: now - 2_900 + index,
      ms: 100,
      session_id: "sess-auto-term"
    }));
    auto.calls.push(...longCalls);
    seed("task-auto");
    makeWorkbench({ tasks: [auto.task], details: { "task-auto": { task: auto.task, calls: auto.calls } }, pending: [] });
    vi.stubGlobal("EventSource", FakeSource);
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitFor(() => expect(document.querySelector("[data-lf-ops-sub]")?.textContent ?? "").toContain("自动巡检测试"), { timeout: 4_000 });
    await live();

    const steps = () => document.querySelector("[data-lf-ops] .steps") as HTMLElement;
    expect(steps().getAttribute("data-lf-ops-following")).toBe("true");
    Object.defineProperty(steps(), "scrollHeight", { configurable: true, get: () => 6_000 });
    Object.defineProperty(steps(), "clientHeight", { configurable: true, get: () => 600 });

    let seq = 0;
    const emitCall = (trace: string) => {
      eventsSource()!.emit("device", {
        device_event: {
          device: "dev-this-0001",
          event: {
            v: 1,
            plane: "task",
            seq: ++seq,
            ts: new Date().toISOString(),
            type: "call.started",
            payload: { trace, task_id: "task-auto", tool: "terminal.write", title: `新操作 ${trace}`, args_summary: `echo ${trace}`, started_at_ms: Date.now() }
          }
        }
      });
    };

    const traces = () =>
      [...document.querySelectorAll("[data-lf-ops] .steps [data-lf-call]")].map((el) => el.getAttribute("data-lf-call"));
    // The newest operation is first in the list and the list follows at the top, not the bottom.
    expect(traces()[0]).toBe("tr-a2");
    expect(traces().slice(1, 3)).toEqual(["tr-long-39", "tr-long-38"]);
    expect(traces()[traces().length - 1]).toBe("tr-a1");
    expect(steps().scrollTop).toBe(0);
    expect(steps().getAttribute("data-lf-ops-following")).toBe("true");

    // New calls arrive at the top while following and keep the list pinned there.
    act(() => emitCall("tr-live-1"));
    await waitFor(() => expect(document.querySelector('[data-lf-call="tr-live-1"]')).toBeTruthy(), { timeout: 4_000 });
    await waitFor(() => expect(traces()[0]).toBe("tr-live-1"), { timeout: 4_000 });
    await waitFor(() => expect(steps().scrollTop).toBe(0), { timeout: 4_000 });
    expect(steps().getAttribute("data-lf-ops-following")).toBe("true");

    // Scrolling down to read older history must not be yanked back to the top by a new call.
    steps().scrollTop = 120;
    fireEvent.scroll(steps());
    await waitFor(() => expect(steps().getAttribute("data-lf-ops-following")).toBe("false"), { timeout: 4_000 });
    act(() => emitCall("tr-live-2"));
    await waitFor(() => expect(document.querySelector('[data-lf-call="tr-live-2"]')).toBeTruthy(), { timeout: 4_000 });
    expect(traces()[0]).toBe("tr-live-2");
    expect(steps().scrollTop).toBe(120);
    expect(steps().getAttribute("data-lf-ops-following")).toBe("false");

    // Returning to the top resumes following the newest call.
    steps().scrollTop = 0;
    fireEvent.scroll(steps());
    await waitFor(() => expect(steps().getAttribute("data-lf-ops-following")).toBe("true"), { timeout: 4_000 });
    act(() => emitCall("tr-live-3"));
    await waitFor(() => expect(document.querySelector('[data-lf-call="tr-live-3"]')).toBeTruthy(), { timeout: 4_000 });
    await waitFor(() => expect(steps().scrollTop).toBe(0), { timeout: 4_000 });
    expect(traces()[0]).toBe("tr-live-3");

    // Changing the filter starts again at the newest card.
    steps().scrollTop = 100;
    fireEvent.scroll(steps());
    await waitFor(() => expect(steps().getAttribute("data-lf-ops-following")).toBe("false"), { timeout: 4_000 });
    fireEvent.click(document.querySelector('[data-lf-ops-filter="terminal"]')!);
    await waitFor(() => expect(steps().getAttribute("data-lf-ops-following")).toBe("true"), { timeout: 4_000 });
    await waitFor(() => expect(steps().scrollTop).toBe(0), { timeout: 4_000 });
  });

  it("keeps following at the top when a scroll event reports the old top after the list grew", async () => {
    const now = Date.now();
    const auto = autoFixture(now);
    auto.calls.push(...Array.from({ length: 20 }, (_, index) => ({
      trace: `tr-race-${index}`,
      task_id: "task-auto",
      tool: "terminal.write",
      title: `竞态操作 ${index + 1}`,
      args_summary: `echo ${index + 1}`,
      state: "done" as const,
      started_at_ms: now - 3_000 + index,
      ended_at_ms: now - 2_900 + index,
      ms: 100,
      session_id: "sess-auto-term"
    })));
    seed("task-auto");
    makeWorkbench({ tasks: [auto.task], details: { "task-auto": { task: auto.task, calls: auto.calls } }, pending: [] });
    vi.stubGlobal("EventSource", FakeSource);
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitFor(() => expect(document.querySelector("[data-lf-ops-sub]")?.textContent ?? "").toContain("自动巡检测试"), { timeout: 4_000 });
    await live();

    const steps = () => document.querySelector("[data-lf-ops] .steps") as HTMLElement;
    let height = 6_000;
    Object.defineProperty(steps(), "scrollHeight", { configurable: true, get: () => height });
    Object.defineProperty(steps(), "clientHeight", { configurable: true, get: () => 600 });
    let seq = 0;
    const emitCall = (trace: string) => {
      eventsSource()!.emit("device", {
        device_event: {
          device: "dev-this-0001",
          event: {
            v: 1,
            plane: "task",
            seq: ++seq,
            ts: new Date().toISOString(),
            type: "call.started",
            payload: { trace, task_id: "task-auto", tool: "terminal.write", title: `新操作 ${trace}`, args_summary: `echo ${trace}`, started_at_ms: Date.now() }
          }
        }
      });
    };
    act(() => emitCall("tr-race-live-1"));
    await waitFor(() => expect(document.querySelector('[data-lf-call="tr-race-live-1"]')).toBeTruthy(), { timeout: 4_000 });
    await waitFor(() => expect(steps().scrollTop).toBe(0), { timeout: 4_000 });
    expect(steps().getAttribute("data-lf-ops-following")).toBe("true");

    // The card list grows before the scroll event from the previous pin is delivered: the old
    // top is still the newest view, so following must stay on and re-pin to the top.
    height = 7_000;
    fireEvent.scroll(steps());
    await waitFor(() => expect(steps().scrollTop).toBe(0), { timeout: 4_000 });
    expect(steps().getAttribute("data-lf-ops-following")).toBe("true");

    // A real downward move still pauses following and is not yanked back to the top.
    steps().scrollTop = 100;
    fireEvent.scroll(steps());
    await waitFor(() => expect(steps().getAttribute("data-lf-ops-following")).toBe("false"), { timeout: 4_000 });
    expect(steps().scrollTop).toBe(100);
  });

  it("switches tasks from the topbar task picker", async () => {
    const now = Date.now();
    const demo = demoFixture(now);
    const auto = autoFixture(now);
    seed("task-demo");
    makeWorkbench({
      tasks: [demo.task, auto.task],
      details: { "task-demo": { task: demo.task, calls: demo.calls }, "task-auto": { task: auto.task, calls: auto.calls } },
      pending: [demo.approval]
    });
    vi.stubGlobal("EventSource", FakeSource);
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitForApproval();
    fireEvent.click(document.querySelector("[data-lf-task-picker]")!);
    expect(document.querySelector("[data-lf-task-picker]")?.getAttribute("aria-expanded")).toBe("true");
    await waitFor(() => expect(document.querySelector("[data-lf-task-menu]")).toBeTruthy(), { timeout: 4_000 });
    fireEvent.click(document.querySelector('[data-lf-task-pick="task-auto"]')!);
    await waitFor(() => expect(document.querySelector("[data-lf-ops-sub]")?.textContent ?? "").toContain("自动巡检测试"), { timeout: 4_000 });
    expect(document.querySelector("[data-lf-task-chip]")?.textContent).toContain("自动巡检测试");
  });

  it("follows a newly started AI task over an auto-selected running task, but keeps a manually picked one", async () => {
    const now = Date.now();
    const old = autoFixture(now);
    const oldTask = { ...old.task, task_id: "task-old", title: "发布自动化巡检", started_at_ms: now - 10_000 };
    const newTask = {
      task_id: "task-new",
      title: "COM3 串口验证",
      state: "running",
      origin: "auto",
      plan: null,
      started_at_ms: now - 1_000,
      updated_at_ms: now - 500,
      last_activity_ms: now - 500,
      client: { name: "work-dsh-mcp" }
    };
    const thirdTask = { ...newTask, task_id: "task-third", title: "新的 AI 任务", started_at_ms: now - 100 };
    seed("task-old");
    makeWorkbench({
      tasks: [oldTask],
      details: {
        "task-old": { task: oldTask, calls: old.calls },
        "task-new": { task: newTask, calls: [] },
        "task-third": { task: thirdTask, calls: [] }
      },
      pending: []
    });
    vi.stubGlobal("EventSource", FakeSource);
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitFor(() => expect(document.querySelector("[data-lf-task-chip]")?.textContent ?? "").toContain("发布自动化巡检"), { timeout: 4_000 });
    await live();

    let seq = 0;
    const emitStarted = (entry: { task_id: string; title: string; state: string; origin: string; started_at_ms: number; last_activity_ms: number; client: { name: string } }) => {
      eventsSource()!.emit("device", {
        device_event: {
          device: "dev-this-0001",
          event: { v: 1, plane: "task", seq: ++seq, ts: new Date().toISOString(), type: "task.started", payload: entry }
        }
      });
    };

    // A second AI's task starts while the auto-selected task is still running: follow the new task.
    act(() => emitStarted(newTask));
    await waitFor(() => expect(document.querySelector("[data-lf-task-chip]")?.textContent ?? "").toContain("COM3 串口验证"), { timeout: 4_000 });

    // Explicitly picking the old task pins it; a third task starting must not steal the view.
    fireEvent.click(document.querySelector("[data-lf-task-picker]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-task-menu]")).toBeTruthy(), { timeout: 4_000 });
    fireEvent.click(document.querySelector('[data-lf-task-pick="task-old"]')!);
    await waitFor(() => expect(document.querySelector("[data-lf-task-chip]")?.textContent ?? "").toContain("发布自动化巡检"), { timeout: 4_000 });
    act(() => emitStarted(thirdTask));
    fireEvent.click(document.querySelector("[data-lf-task-picker]")!);
    await waitFor(() => expect(document.querySelector('[data-lf-task-pick="task-third"]')).toBeTruthy(), { timeout: 4_000 });
    expect(document.querySelector("[data-lf-task-chip]")?.textContent ?? "").toContain("发布自动化巡检");
  });

  it("collapses the AI-ops pane to a slim strip whose toggle expands it again", async () => {
    seed();
    mountDemo();
    await waitForApproval();
    await live();
    const toggle = () => document.querySelector("[data-lf-ops-toggle]") as HTMLButtonElement;
    expect(toggle().getAttribute("aria-expanded")).toBe("true");
    expect(toggle().getAttribute("aria-label")).toBe("收起");
    fireEvent.click(toggle());
    await waitFor(() => expect(document.querySelector("[data-lf-body]")?.classList.contains("ops-collapsed")).toBe(true), { timeout: 4_000 });
    expect(document.querySelector("[data-lf-ops]")?.classList.contains("ops-closed")).toBe(true);
    expect(toggle().getAttribute("aria-expanded")).toBe("false");
    expect(toggle().getAttribute("aria-label")).toBe("展开");
    fireEvent.click(toggle());
    await waitFor(() => expect(toggle().getAttribute("aria-expanded")).toBe("true"), { timeout: 4_000 });
    expect(document.querySelector("[data-lf-body]")?.classList.contains("ops-collapsed")).toBe(false);
    expect(document.querySelector("[data-lf-ops]")?.classList.contains("ops-closed")).toBe(false);
    expect(toggle().getAttribute("aria-label")).toBe("收起");
  });

  it("shows the empty no-task state with access entry and an honest idle desktop (no fabricated sessions)", async () => {
    seed();
    makeWorkbench({ tasks: [], details: {}, pending: [] });
    vi.stubGlobal("EventSource", FakeSource);
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitFor(() => expect(document.querySelector("[data-lf-ops-empty]")).toBeTruthy(), { timeout: 4_000 });
    expect(document.querySelector("[data-lf-ops-empty]")?.textContent ?? "").toContain("当前没有 AI 任务");
    expect(document.querySelector("[data-lf-ops-empty]")?.textContent ?? "").toContain("查看接入方式");
    expect(document.querySelector("[data-lf-window]")).toBeNull();
    expect(document.querySelector('[data-lf-desktop-idle="true"]')?.textContent ?? "").toContain("等待 AI 操作");
    expect(document.querySelector('[data-lf-desktop-idle="true"]')?.textContent ?? "").not.toContain("New session");
    expect(document.querySelector('[data-lf-desktop-idle="true"]')?.textContent ?? "").not.toContain("Sessions on this machine");
    expect(document.querySelector('[data-lf-dock]')?.getAttribute("data-lf-dock-mode")).toBe("local");
    expect(document.querySelector("[data-lf-window-tab]")).toBeNull();
    expect(document.querySelector("[data-lf-live-chip]")).toBeNull();
  });

  it("renders pushed observation frames (browser image + terminal text) and Mission Control", async () => {
    seed();
    mountDemo();
    await waitForApproval();
    await live();
    await waitFor(() => expect(observeSource()).toBeTruthy(), { timeout: 4_000 });
    const tinyPng = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAFgwJ/lK3r9wAAAABJRU5ErkJggg==";
    act(() => {
      observeSource()!.emit("observe.ready", {
        source: "local",
        device_id: "dev-this-0001",
        task_id: "task-demo",
        state: "running",
        paused: false,
        sessions: [
          { session_id: "sess-browser-1", kind: "browser", tool: "browser.open", state: "running" },
          { session_id: "sess-term-1", kind: "terminal", tool: "terminal.write", state: "waiting_approval" }
        ],
        pending_approvals: 1,
        fps: 2,
        max_frame_bytes: 524288
      });
      observeSource()!.emit("observe.frame", { task_id: "task-demo", session_id: "sess-browser-1", kind: "browser", tool: "browser.open", state: "running", seq: 1, at_ms: Date.now(), frame: { format: "image", mime: "image/png", data: tinyPng, bytes: 68, width: 1, height: 1 } });
      observeSource()!.emit("observe.frame", { task_id: "task-demo", session_id: "sess-term-1", kind: "terminal", tool: "terminal.write", state: "waiting_approval", seq: 2, at_ms: Date.now(), frame: { format: "text", text: "$ npm run build\n✓ built in 4.20s", lines: 2, bytes: 34 } });
    });
    await waitFor(() => expect(document.querySelector('[data-lf-window="browser"] img.obs-frame')).toBeTruthy(), { timeout: 4_000 });
    expect(document.querySelector('[data-lf-window="browser"] img.obs-frame')?.getAttribute("src") ?? "").toContain("data:image/png;base64,");
    await waitFor(() => expect(document.querySelector('[data-lf-window="terminal"] [data-lf-obs="terminal"]')?.textContent ?? "").toContain("built in 4.20s"), { timeout: 4_000 });
    expect(document.querySelector('[data-lf-window="browser"] .obs-status')).toBeTruthy();
    fireEvent.click(document.querySelector("[data-lf-mission-open]")!);
    await waitFor(() => expect(document.querySelector('[data-lf-mission="true"]')).toBeTruthy(), { timeout: 4_000 });
    expect(document.querySelector('[data-lf-mission="true"]')?.textContent ?? "").toContain("窗口总览");
    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() => expect(document.querySelector('[data-lf-mission="true"]')).toBeNull(), { timeout: 4_000 });
  });

  it("moves, closes, restores, minimizes and maximizes real desktop windows", async () => {
    seed();
    mountDemo();
    await waitForApproval();
    await live();
    const browserWin = () => document.querySelector('[data-lf-window="browser"]');
    expect(browserWin()?.getAttribute("data-lf-win-offset")).toBe("0,0");
    const bar = browserWin()?.querySelector('[data-lf-win-drag="true"]') as HTMLElement;
    expect(bar).toBeTruthy();
    fireEvent.pointerDown(bar, { button: 0, pointerId: 7, clientX: 100, clientY: 100 });
    fireEvent.pointerMove(bar, { pointerId: 7, clientX: 148, clientY: 132 });
    fireEvent.pointerUp(bar, { pointerId: 7, clientX: 148, clientY: 132 });
    await waitFor(() => expect(browserWin()?.getAttribute("data-lf-win-offset")).toBe("48,32"), { timeout: 4_000 });

    fireEvent.click(document.querySelector('[data-lf-window="terminal"] [data-lf-win-close="true"]')!);
    await waitFor(() => expect(document.querySelector('[data-lf-window="terminal"]')).toBeNull(), { timeout: 4_000 });
    expect(document.querySelector('[data-lf-dock-btn="terminal"]')?.getAttribute("aria-pressed")).toBe("false");
    fireEvent.click(document.querySelector('[data-lf-dock-btn="terminal"]')!);
    await waitFor(() => expect(document.querySelector('[data-lf-window="terminal"]')).toBeTruthy(), { timeout: 4_000 });

    fireEvent.click(document.querySelector('[data-lf-window="browser"] [data-lf-win-min="true"]')!);
    await waitFor(() => expect(document.querySelector('[data-lf-window="browser"]')).toBeNull(), { timeout: 4_000 });
    fireEvent.click(document.querySelector('[data-lf-dock-btn="browser"]')!);
    await waitFor(() => expect(document.querySelector('[data-lf-window="browser"]')).toBeTruthy(), { timeout: 4_000 });

    fireEvent.click(document.querySelector('[data-lf-window="browser"] [data-lf-win-max="true"]')!);
    await waitFor(() => expect(document.querySelector('[data-lf-window="browser"]')?.getAttribute("data-lf-win-maximized")).toBe("true"), { timeout: 4_000 });
    fireEvent.click(document.querySelector('[data-lf-window="browser"] [data-lf-win-max="true"]')!);
    await waitFor(() => expect(document.querySelector('[data-lf-window="browser"]')?.getAttribute("data-lf-win-maximized")).toBe("false"), { timeout: 4_000 });
  });

  it("resizes windows from edges and corners, clamps them, drags the resized box and keeps it across maximize", async () => {
    seed();
    mountDemo();
    await waitForApproval();
    await live();
    const browserWin = () => document.querySelector('[data-lf-window="browser"]') as HTMLElement;
    const stage = document.querySelector("[data-lf-stage-surface]") as HTMLElement;
    Object.defineProperty(stage, "getBoundingClientRect", { configurable: true, value: () => domRect(0, 0, 1000, 700) });
    Object.defineProperty(browserWin(), "getBoundingClientRect", { configurable: true, value: () => domRect(200, 100, 600, 400) });
    const handle = (edge: string) => browserWin().querySelector(`[data-lf-win-resize="${edge}"]`) as HTMLElement;
    const dragHandle = (edge: string, fromX: number, fromY: number, toX: number, toY: number, pointerId: number) => {
      const el = handle(edge);
      fireEvent.pointerDown(el, { button: 0, pointerId, clientX: fromX, clientY: fromY });
      fireEvent.pointerMove(el, { pointerId, clientX: toX, clientY: toY });
      fireEvent.pointerUp(el, { pointerId, clientX: toX, clientY: toY });
    };
    expect(browserWin().querySelectorAll("[data-lf-win-resize]").length).toBe(8);
    expect(browserWin().getAttribute("data-lf-win-box")).toBeNull();

    // SE grows from the CSS default; the box becomes explicit and the drag offset normalizes.
    dragHandle("se", 800, 500, 900, 550, 11);
    await waitFor(() => expect(browserWin().getAttribute("data-lf-win-box")).toBe("200,100,700,450"), { timeout: 4_000 });
    expect(browserWin().getAttribute("data-lf-win-offset")).toBe("0,0");

    // NW moves the origin and shrinks width/height with the opposite edges fixed.
    dragHandle("nw", 200, 100, 260, 130, 12);
    await waitFor(() => expect(browserWin().getAttribute("data-lf-win-box")).toBe("260,130,640,420"), { timeout: 4_000 });

    // SE past the opposite corner stops at the 240x160 minimum.
    dragHandle("se", 900, 550, 0, 0, 13);
    await waitFor(() => expect(browserWin().getAttribute("data-lf-win-box")).toBe("260,130,240,160"), { timeout: 4_000 });

    // SE past the stage edge stops at the stage bounds.
    dragHandle("se", 500, 290, 3000, 3000, 14);
    await waitFor(() => expect(browserWin().getAttribute("data-lf-win-box")).toBe("260,130,740,570"), { timeout: 4_000 });

    // A resized window drags as a box (no anchored-size snap-back or offset).
    const bar = browserWin().querySelector('[data-lf-win-drag="true"]') as HTMLElement;
    fireEvent.pointerDown(bar, { button: 0, pointerId: 15, clientX: 400, clientY: 160 });
    fireEvent.pointerMove(bar, { pointerId: 15, clientX: 350, clientY: 140 });
    fireEvent.pointerUp(bar, { pointerId: 15, clientX: 350, clientY: 140 });
    await waitFor(() => expect(browserWin().getAttribute("data-lf-win-box")).toBe("210,110,740,570"), { timeout: 4_000 });

    // Maximize removes the handles and fills the stage; restore keeps the resized box.
    fireEvent.click(browserWin().querySelector('[data-lf-win-max="true"]')!);
    await waitFor(() => expect(browserWin().getAttribute("data-lf-win-maximized")).toBe("true"), { timeout: 4_000 });
    expect(browserWin().querySelectorAll("[data-lf-win-resize]").length).toBe(0);
    expect(browserWin().getAttribute("data-lf-win-box")).toBe("210,110,740,570");
    fireEvent.click(browserWin().querySelector('[data-lf-win-max="true"]')!);
    await waitFor(() => expect(browserWin().getAttribute("data-lf-win-maximized")).toBe("false"), { timeout: 4_000 });
    expect(browserWin().getAttribute("data-lf-win-box")).toBe("210,110,740,570");
    expect(browserWin().querySelectorAll("[data-lf-win-resize]").length).toBe(8);
  });

  it("clamps resized boxes and dragged windows back into the stage when the stage shrinks", async () => {
    seed();
    mountDemo();
    await waitForApproval();
    await live();
    const stage = document.querySelector("[data-lf-stage-surface]") as HTMLElement;
    const browserWin = () => document.querySelector('[data-lf-window="browser"]') as HTMLElement;
    const terminalWin = () => document.querySelector('[data-lf-window="terminal"]') as HTMLElement;
    let stageRect = domRect(0, 0, 1000, 700);
    let terminalRect = domRect(0, 0, 0, 0);
    Object.defineProperty(stage, "getBoundingClientRect", { configurable: true, value: () => stageRect });
    Object.defineProperty(browserWin(), "getBoundingClientRect", { configurable: true, value: () => domRect(200, 100, 600, 400) });
    Object.defineProperty(terminalWin(), "getBoundingClientRect", { configurable: true, value: () => terminalRect });
    const handle = browserWin().querySelector('[data-lf-win-resize="se"]') as HTMLElement;
    fireEvent.pointerDown(handle, { button: 0, pointerId: 21, clientX: 800, clientY: 500 });
    fireEvent.pointerMove(handle, { pointerId: 21, clientX: 900, clientY: 550 });
    fireEvent.pointerUp(handle, { pointerId: 21, clientX: 900, clientY: 550 });
    await waitFor(() => expect(browserWin().getAttribute("data-lf-win-box")).toBe("200,100,700,450"), { timeout: 4_000 });

    // The viewport shrinks: the explicit box is clamped inside the smaller stage.
    stageRect = domRect(0, 0, 500, 400);
    fireEvent(window, new Event("resize"));
    await waitFor(() => expect(browserWin().getAttribute("data-lf-win-box")).toBe("0,0,500,400"), { timeout: 4_000 });

    // A dragged (offset) window left beyond the wide stage's right edge is pulled inside as a box.
    stageRect = domRect(0, 0, 1000, 700);
    terminalRect = domRect(700, 100, 600, 400);
    fireEvent(window, new Event("resize"));
    await waitFor(() => expect(terminalWin().getAttribute("data-lf-win-box")).toBe("400,100,600,400"), { timeout: 4_000 });
    expect(terminalWin().getAttribute("data-lf-win-offset")).toBe("0,0");
    // A box already inside the stage is left where it is.
    expect(browserWin().getAttribute("data-lf-win-box")).toBe("0,0,500,400");
  });

  it("opens Mission Control with Alt+M and toggles follow/window focus from the stage tabs", async () => {
    seed();
    mountDemo();
    await waitForApproval();
    await live();
    fireEvent.keyDown(window, { key: "m", altKey: true });
    await waitFor(() => expect(document.querySelector('[data-lf-mission="true"]')).toBeTruthy(), { timeout: 4_000 });
    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() => expect(document.querySelector('[data-lf-mission="true"]')).toBeNull(), { timeout: 4_000 });
    fireEvent.click(document.querySelector('[data-lf-window-tab="terminal"]')!);
    await waitFor(() => expect(document.querySelector("[data-lf-dock]")?.getAttribute("data-lf-dock-active")).toBe("terminal"), { timeout: 4_000 });
    expect(document.querySelector("[data-lf-follow]")?.getAttribute("aria-checked")).toBe("false");
    fireEvent.click(document.querySelector("[data-lf-follow]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-follow]")?.getAttribute("aria-checked")).toBe("true"), { timeout: 4_000 });
  });

  it("defaults to English and switches 中/EN both ways, persisting the choice", async () => {
    resetLocaleForTest("en");
    seed();
    makeWorkbench({ tasks: [], details: {}, pending: [] });
    vi.stubGlobal("EventSource", FakeSource);
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitFor(() => expect(document.querySelector('[data-lf-desktop-idle="true"]')?.textContent ?? "").toContain("Waiting for AI operations"), { timeout: 4_000 });
    expect(document.querySelector("[data-lf-ops]")?.textContent ?? "").toContain("No AI task");
    expect(document.querySelector('[data-lf-locale="en"]')?.getAttribute("aria-pressed")).toBe("true");
    expect(document.body.textContent ?? "").toContain("Operation display");
    fireEvent.click(document.querySelector('[data-lf-locale="zh"]')!);
    await waitFor(() => expect(document.querySelector('[data-lf-desktop-idle="true"]')?.textContent ?? "").toContain("等待 AI 操作"), { timeout: 4_000 });
    expect(document.querySelector("[data-lf-ops]")?.textContent ?? "").toContain("当前没有 AI 任务");
    expect(window.localStorage.getItem(LOCALE_STORAGE_KEY)).toBe("zh");
    fireEvent.click(document.querySelector('[data-lf-locale="en"]')!);
    await waitFor(() => expect(document.querySelector('[data-lf-desktop-idle="true"]')?.textContent ?? "").toContain("Waiting for AI operations"), { timeout: 4_000 });
    expect(window.localStorage.getItem(LOCALE_STORAGE_KEY)).toBe("en");
  });

  it("renders the active AI desktop in English by default and re-renders in Chinese after the switch", async () => {
    resetLocaleForTest("en");
    seed();
    mountDemo();
    await waitForApproval();
    await waitFor(() => expect(eventsSource()).toBeTruthy(), { timeout: 4_000 });
    act(() => {
      eventsSource()!.emit("snapshot", { lines: [], running: [] });
    });
    await waitFor(() => expect(document.querySelector("[data-lf-live-chip]")?.textContent ?? "").toContain("AI is working"), { timeout: 4_000 });
    await waitFor(() => expect(document.querySelector("[data-lf-approval]")?.textContent ?? "").toContain("Allow once"), { timeout: 4_000 });
    expect(document.querySelector("[data-lf-approval]")?.textContent ?? "").toContain("Deny");
    expect(document.querySelector('[data-lf-window="browser"]')?.textContent ?? "").toContain("Browser session");
    expect(document.querySelector('[data-lf-window="terminal"]')?.textContent ?? "").toContain("Terminal session #1");
    expect(document.querySelector("[data-lf-stage]")?.textContent ?? "").toContain("Operation display");
    expect(document.querySelector('[data-lf-locale="en"]')?.getAttribute("aria-pressed")).toBe("true");
    fireEvent.click(document.querySelector('[data-lf-locale="zh"]')!);
    await waitFor(() => expect(document.querySelector("[data-lf-approval]")?.textContent ?? "").toContain("允许一次"), { timeout: 4_000 });
    expect(document.querySelector('[data-lf-window="browser"]')?.textContent ?? "").toContain("浏览器会话");
    expect(document.querySelector('[data-lf-window="terminal"]')?.textContent ?? "").toContain("终端会话 #1");
    expect(document.querySelector("[data-lf-stage]")?.textContent ?? "").toContain("操作显示");
  });

});

describe("task session quota in the ops sidebar", () => {
  const quotaTask = (now: number, origin: "auto" | "api", count: number) => {
    const base = autoFixture(now);
    const sessions = Array.from({ length: count }, (_, index) => ({
      id: `quota-session-${index}`,
      kind: "terminal",
      tool: "terminal.create",
      state: "open",
      started_at_ms: now - 5_000
    }));
    return { ...base.task, origin, session_limit: 128, sessions };
  };

  it("shows the live count, warns near the limit and says an auto task rotates", async () => {
    const now = Date.now();
    const task = quotaTask(now, "auto", 103);
    seed("task-auto");
    makeWorkbench({ tasks: [task], details: { "task-auto": { task, calls: [] } }, pending: [] });
    vi.stubGlobal("EventSource", FakeSource);
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitFor(() => expect(document.querySelector('[data-lf-session-quota="true"]')).toBeTruthy(), { timeout: 4_000 });
    const quota = document.querySelector('[data-lf-session-quota="true"]')!;
    expect(quota.getAttribute("data-lf-session-quota-state")).toBe("near");
    expect(quota.textContent ?? "").toContain("会话 103/128");
    expect(quota.textContent ?? "").toContain("下一次会话调用将自动转到新任务");
    expect(document.querySelector("[data-lf-session-quota-full]")).toBeNull();
  });

  it("at the limit shows the full notice with an end entry for an explicit task", async () => {
    const now = Date.now();
    const task = quotaTask(now, "api", 128);
    seed("task-auto");
    makeWorkbench({ tasks: [task], details: { "task-auto": { task, calls: [] } }, pending: [] });
    vi.stubGlobal("EventSource", FakeSource);
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitFor(() => expect(document.querySelector("[data-lf-session-quota-full]")).toBeTruthy(), { timeout: 4_000 });
    const quota = document.querySelector('[data-lf-session-quota="true"]')!;
    expect(quota.getAttribute("data-lf-session-quota-state")).toBe("full");
    expect(quota.textContent ?? "").toContain("会话 128/128");
    const full = document.querySelector("[data-lf-session-quota-full]")!;
    expect(full.textContent ?? "").toContain("会话配额已满");
    expect(full.textContent ?? "").toContain("结束此任务后再开始新任务");
    fireEvent.click(full.querySelector("[data-lf-session-quota-end]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-end-dialog]")).toBeTruthy(), { timeout: 4_000 });
    expect(document.querySelector("[data-lf-end-dialog]")?.textContent ?? "").toContain("结束任务");
  });
});

describe("readableArg", () => {
  it("turns JSON and scrubbed call summaries into one bounded human line", () => {
    expect(readableArg('{"text":"npm run build","cwd":"~/summrise-product"}', "", "fallback")).toBe("npm run build");
    expect(readableArg('{"command":"npm","args":["run","test","--","--watch"]}', "", "fallback")).toBe("npm run test -- --watch");
    expect(readableArg('{"expression":"#pay-btn.click()"}', "", "fallback")).toBe("#pay-btn.click()");
    expect(readableArg('{"url":"http://localhost:3000/checkout"}', "", "fallback")).toBe("http://localhost:3000/checkout");
    expect(readableArg("command=echo ready", "", "fallback")).toBe("echo ready");
    expect(readableArg("#pay-btn.click() · 等待页面响应", "", "fallback")).toBe("#pay-btn.click()");
    expect(readableArg("session=pty-7", "Run npm run build", "fallback")).toBe("npm run build");
    expect(readableArg("session=pty-7", "", "terminal.write")).toBe("terminal.write");
    expect(readableArg('{"text":"npm run build"', "", "fallback")).toBe("fallback");
    const long = readableArg(JSON.stringify({ text: "x".repeat(140) }), "", "fallback");
    expect(Array.from(long)).toHaveLength(88);
    expect(long.endsWith("…")).toBe(true);
  });
});
