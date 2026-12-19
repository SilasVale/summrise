import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Session } from "../api";
import { resetLocalDoorForTest } from "../localDoor";
import { resetPageTxnForTest } from "../terminalTxn";
import { ONBOARDED_KEY } from "../localRoutes";
import { emptyAiState, aiTaskView, type AiTask } from "./localAiModel";
import { ActionCard } from "./ActionCard";
import { ApprovalCard } from "./ApprovalCard";
import { AiOpsSidebar } from "./AiOpsSidebar";
import { LocalApp, resetLocalPageForTest } from "./LocalApp";

const SESSION: Session = {
  authenticated: true,
  via: "local",
  scope: "local",
  device_id: "dev-this-0001",
  name: "workshop",
  version: "2.2.1"
};

const GROUP_MCP = { local: "http://127.0.0.1:7738/mcp/local", group: "http://127.0.0.1:7738/mcp/all" };
const ACTION_SUMMARY = "text=npm run build, cwd=~/summrise-product";
const PLAN = ["读取布局", "定位溢出元素", "修复样式", "运行构建", "验证结果页"];

function reply(status: number, body: unknown, statusText = ""): Response {
  return {
    ok: status >= 200 && status < 300,
    status,
    statusText,
    text: async () => (typeof body === "string" ? body : JSON.stringify(body)),
    json: async () => body
  } as unknown as Response;
}

/** A task + calls + pending approval fixture, with times relative to `now`. */
function aiFixture(now: number) {
  const task = {
    task_id: "task-1",
    title: "修复 checkout 布局",
    state: "running",
    origin: "api",
    plan: PLAN,
    started_at_ms: now - 42_000,
    updated_at_ms: now - 2_000,
    last_activity_ms: now - 2_000,
    client: { name: "claude-code", version: "1.0" }
  };
  const calls = [
    { trace: "tr-1", tool: "files.list", plan_step: 0, args_summary: "path=apps/checkout", state: "done", started_at_ms: now - 8_000, ended_at_ms: now - 7_200, ms: 800 },
    { trace: "tr-2", tool: "files.read", plan_step: 1, args_summary: "path=apps/checkout/cart.css", state: "done", started_at_ms: now - 7_100, ended_at_ms: now - 6_200, ms: 900 },
    { trace: "tr-4", tool: "terminal.write", plan_step: 3, args_summary: ACTION_SUMMARY, state: "waiting_approval", started_at_ms: now - 5_000, session_id: "sess-term-1", approval_id: "apr_1" },
    { trace: "tr-3", tool: "browser.eval", plan_step: 2, args_summary: "expression=document.querySelector('.checkout').scrollWidth", state: "running", started_at_ms: now - 2_000 }
  ];
  const approval = {
    approval_id: "apr_1",
    task_id: "task-1",
    call: "tr-4",
    tool: "terminal.write",
    args_summary: ACTION_SUMMARY,
    state: "pending",
    created_at_ms: now - 4_000,
    expires_at_ms: now + 26_000,
    session_id: "sess-term-1"
  };
  return { task, calls, approval };
}

type FetchRecord = { url: string; path: string; method: string; body: unknown };
type WorkbenchOptions = {
  tasks?: unknown[];
  taskDetail?: { task: unknown; calls: unknown[] } | null;
  pending?: unknown[];
  recent?: unknown[];
  operator?: unknown;
  tasksStatus?: number;
  decisionStatus?: number;
  pauseStatus?: number;
};

function makeWorkbench(options: WorkbenchOptions = {}) {
  let tasksStatus = options.tasksStatus ?? 200;
  const records: FetchRecord[] = [];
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
    records.push({ url, path, method, body });
    if (init?.method === "GET" && tasksStatus !== 200 && path === "/api/local/tasks") {
      return reply(tasksStatus, { error: "internal", message: "fixture failure" }, "Error");
    }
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
    if (path === "/api/panel") {
      return reply(200, { version: "2.2.1", mcp_endpoint: GROUP_MCP.local, token_file: "/tmp/token", token_command: "cat /tmp/token", data_dir: "/tmp/ai" });
    }
    if (path === "/api/local/tasks" && method === "GET") return reply(200, { tasks: options.tasks ?? [] });
    if (path.startsWith("/api/local/tasks/") && method === "GET") {
      if (options.taskDetail !== undefined && options.taskDetail !== null) return reply(200, options.taskDetail);
      return reply(404, { error: "task_unknown", message: "no such task" }, "Not Found");
    }
    if (path === "/api/local/approvals" && method === "GET") {
      return reply(200, { pending: options.pending ?? [], recent: options.recent ?? [], limits: { max_pending: 32, max_pending_per_holder: 4, max_pending_per_task: 4, ttl_max_ms: 3_600_000 }, revision: 4 });
    }
    if (/^\/api\/local\/approvals\/[^/]+\/decision$/.test(path) && method === "POST") {
      if ((options.decisionStatus ?? 200) !== 200) return reply(options.decisionStatus ?? 200, { error: "approval_not_pending", state: "expired" }, "Conflict");
      return reply(200, { approval_id: "apr_1", state: (body as { decision?: string })?.decision === "deny" ? "denied" : "allowed_once", decided_at_ms: Date.now(), call: "tr-4", tool: "terminal.write", task_id: "task-1", session_id: "sess-term-1" });
    }
    if (path === "/api/local/operator" && method === "GET") {
      return reply(200, options.operator ?? { v: 1, revision: 2, operator_paused: false, paused_tasks: [], pending_approvals: 0, observe_connections: 0, tasks: [] });
    }
    if (path === "/api/local/operator/pause" && method === "POST") {
      if ((options.pauseStatus ?? 200) !== 200) return reply(options.pauseStatus ?? 200, { error: "task_ended" }, "Conflict");
      return reply(200, { operator_paused: true, changed: true, revision: 3, task_id: "task-1", paused: true });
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
    fetchMock,
    records,
    count: (path: string, method = "GET") => records.filter((entry) => entry.path === path && entry.method === method).length,
    posts: (path: string) => records.filter((entry) => entry.path === path && entry.method === "POST").map((entry) => entry.body),
    setTasksStatus: (next: number) => {
      tasksStatus = next;
    }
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

function seed(): void {
  localStorage.setItem(ONBOARDED_KEY, "1");
  localStorage.setItem("summrise.local.task", "task-1");
}

async function waitOpsTitle(title: string): Promise<void> {
  await waitFor(() => expect(document.querySelector("[data-lf-ops-task-title]")?.textContent ?? "").toContain(title), { timeout: 4_000 });
}

/** Open the stubbed `/events` stream and deliver its opening snapshot so the feed is `live`. */
async function goLive(): Promise<void> {
  await waitFor(() => expect(FakeSource.instances.length).toBeGreaterThan(0), { timeout: 4_000 });
  act(() => {
    FakeSource.instances[0]!.emit("snapshot", { lines: [], running: [] });
  });
  await waitFor(() => expect(document.querySelector("[data-lf-ai-feed]")?.getAttribute("data-lf-ai-feed")).toBe("live"));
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

describe("AI-ops workbench on the local page", () => {
  it("shows the task picker, plan/steps/cards, approval card and window stage for a running task", async () => {
    seed();
    const fixture = aiFixture(Date.now());
    const server = makeWorkbench({ tasks: [fixture.task], taskDetail: { task: fixture.task, calls: fixture.calls }, pending: [fixture.approval] });
    vi.stubGlobal("EventSource", FakeSource);
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitOpsTitle("修复 checkout 布局");
    await goLive();

    // Topbar: task chip, live chip with elapsed clock, machine-wide pause, no empty state.
    const topbar = document.querySelector("[data-lf-topbar]")!;
    expect(topbar.querySelector("[data-lf-task-chip]")?.textContent ?? "").toContain("任务 / 修复 checkout 布局");
    const live = document.querySelector("[data-lf-live-chip]")!;
    expect(live.getAttribute("data-lf-live")).toBe("operating");
    expect(live.textContent ?? "").toContain("AI 正在操作");
    expect(live.querySelector("[data-lf-live-time]")?.textContent ?? "").toMatch(/^00:4[0-9]$/);
    expect(document.querySelector("[data-lf-pause]")?.textContent ?? "").toContain("暂停");
    expect(document.querySelector("[data-lf-ai-empty]")).toBeNull();

    // Sidebar: summary, plan/steps, action cards, approval card.
    const ops = document.querySelector("[data-lf-ops]")!;
    expect(ops.textContent ?? "").toContain("任务：修复 checkout 布局");
    expect(document.querySelector("[data-lf-ops-summary]")?.textContent ?? "").toContain("5 步 · 1 个等待确认");
    const steps = [...document.querySelectorAll("[data-lf-step]")];
    expect(steps.map((step) => step.getAttribute("data-lf-step-state"))).toEqual(["done", "done", "active", "waiting", "pending"]);
    expect(steps[0]!.textContent ?? "").toContain("读取布局");
    expect(document.querySelector("[data-lf-plan-count]")?.textContent ?? "").toContain("2 / 5");
    expect(document.querySelector("[data-lf-steps]")?.getAttribute("data-lf-steps-kind")).toBe("plan");
    // The waiting call is drawn by its approval card in call position, not by an ActionCard.
    const calls = [...document.querySelectorAll("[data-lf-call]")];
    expect(calls.map((card) => card.getAttribute("data-lf-call-state"))).toEqual(["done", "done", "running"]);
    // browser.eval title is pure (tool + scrubbed expression), never AI copy.
    expect(calls[2]!.textContent ?? "").toContain("页面内执行");
    expect(calls[2]!.textContent ?? "").toContain("document.querySelector");
    const approval = document.querySelector("[data-lf-approval]")!;
    expect(approval.getAttribute("data-lf-approval")).toBe("apr_1");
    expect(approval.getAttribute("data-lf-approval-actionable")).toBe("true");
    const args = approval.querySelector("[data-lf-approval-args]")!.textContent ?? "";
    expect(args).toContain("npm run build");
    expect(args).toContain("cwd ~/summrise-product");
    expect(approval.textContent ?? "").not.toContain("apr_1");
    expect(approval.textContent ?? "").toContain("仅本次调用 · 参数不可改");
    expect(within(approval as HTMLElement).getByRole("button", { name: "允许一次" })).toBeTruthy();
    expect(within(approval as HTMLElement).getByRole("button", { name: "拒绝" })).toBeTruthy();

    // Pending chip in the topbar.
    expect(document.querySelector("[data-lf-pending-chip]")?.textContent ?? "").toContain("等待确认 1");

    // Task window mode: window strip + focused browser/screen, rail follows via the mapped tab.
    expect(document.querySelector("[data-lf-window-mode]")?.getAttribute("data-lf-window-mode")).toBe("task");
    expect([...document.querySelectorAll("[data-lf-window-tab]")].map((tab) => tab.getAttribute("data-lf-window-tab"))).toEqual(["browser", "terminal", "files"]);
    expect(document.querySelector('[data-lf-window-tab="browser"]')?.getAttribute("aria-selected")).toBe("true");
    expect(document.querySelector("[data-lf-window]")?.getAttribute("data-lf-window")).toBe("browser");
    expect(document.querySelector('aside.lf-rail [data-lf-tab="screen"]')?.getAttribute("aria-current")).toBe("page");
    // The window strip never uses aria-current; each nav group has exactly one.
    expect(document.querySelector("[data-lf-window-tabs] [aria-current]")).toBeNull();
    expect(document.querySelectorAll('aside.lf-rail nav[aria-label="Machine"] [aria-current="page"]').length).toBe(1);
    await waitFor(() => expect(window.location.hash).toBe("#machine/this/screen"));
    expect(document.querySelector('[data-lf-breadcrumb-destination="true"]')?.textContent).toBe("Screen");
    expect(document.querySelector('[data-lf-stage] [data-lf-tab-body][data-lf-tab="screen"]')).toBeTruthy();

    // One bounded boot read each; no action posts until the operator acts; no observe calls in P1.
    expect(server.count("/api/local/tasks")).toBe(1);
    expect(server.count("/api/local/tasks/task-1")).toBe(1);
    expect(server.count("/api/local/approvals")).toBe(1);
    expect(server.count("/api/local/operator")).toBe(1);
    expect(server.count("/api/local/operator/pause", "POST")).toBe(0);
    expect(server.records.some((entry) => entry.path.includes("observe") || entry.path.includes("presence"))).toBe(false);
  });

  it("locks follow on window clicks, opens Mission Control, and snaps back on 跟随 AI", async () => {
    seed();
    const fixture = aiFixture(Date.now());
    makeWorkbench({ tasks: [fixture.task], taskDetail: { task: fixture.task, calls: fixture.calls }, pending: [fixture.approval] });
    vi.stubGlobal("EventSource", FakeSource);
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitOpsTitle("修复 checkout 布局");
    await goLive();
    await waitFor(() => expect(window.location.hash).toBe("#machine/this/screen"));

    // Window tab click = lock to that window (follow off), mapped destination and rail current.
    fireEvent.click(document.querySelector('[data-lf-window-tab="terminal"]')!);
    const follow = document.querySelector("[data-lf-follow]")!;
    expect(follow.getAttribute("aria-checked")).toBe("false");
    expect(document.querySelector("[data-lf-window]")?.getAttribute("data-lf-window")).toBe("terminal");
    expect(document.querySelector("[data-lf-win-title]")?.textContent ?? "").toContain("终端会话 #1");
    expect(document.querySelector("aside.lf-rail [data-lf-tab='terminal']")?.getAttribute("aria-current")).toBe("page");
    await waitFor(() => expect(window.location.hash).toBe("#machine/this/terminal"));

    // Dock icon locks too (window mode keeps the strip).
    fireEvent.click(document.querySelector('[data-lf-dock] [data-lf-dock-active], [data-lf-dock]')!);
    const dockTerminal = document.querySelector('[data-lf-dock] [data-lf-dock-window="terminal"]');
    if (dockTerminal !== null) fireEvent.click(dockTerminal);
    expect(document.querySelector("[data-lf-window]")?.getAttribute("data-lf-window")).toBe("terminal");

    // Mission Control: Dock button opens the dialog; the focused window's card is selected.
    const missionOpener = document.querySelector("[data-lf-mission-open]") as HTMLElement;
    missionOpener.focus();
    fireEvent.click(missionOpener);
    expect(screen.getByRole("dialog", { name: "窗口总览" })).toBeTruthy();
    const selectedCard = document.querySelector('[data-lf-mc-selected="true"]');
    expect(selectedCard?.getAttribute("data-lf-mc-window")).toBe("terminal");
    expect(document.querySelectorAll('[data-lf-mc-selected="true"]').length).toBe(1);
    // Esc closes Mission Control without pausing or locking (focus returns to the opener).
    fireEvent.keyDown(document.activeElement ?? window, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "窗口总览" })).toBeNull());
    expect(document.activeElement?.getAttribute("data-lf-mission-open")).not.toBeNull();

    // Alt+M reopens; selecting a card moves the stage (and keeps follow off).
    fireEvent.keyDown(window, { key: "m", altKey: true });
    const reopened = screen.getByRole("dialog", { name: "窗口总览" });
    expect(reopened).toBeTruthy();
    fireEvent.click(within(reopened).getByRole("button", { name: /Files/ }));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "窗口总览" })).toBeNull());
    expect(document.querySelector("[data-lf-window]")?.getAttribute("data-lf-window")).toBe("files");
    expect(document.querySelector("[data-lf-follow]")?.getAttribute("aria-checked")).toBe("false");

    // 跟随 AI re-enables follow and snaps back to the newest running call's window (browser).
    fireEvent.click(document.querySelector("[data-lf-follow]")!);
    expect(document.querySelector("[data-lf-follow]")?.getAttribute("aria-checked")).toBe("true");
    await waitFor(() => expect(document.querySelector("[data-lf-window]")?.getAttribute("data-lf-window")).toBe("browser"));
    await waitFor(() => expect(window.location.hash).toBe("#machine/this/screen"));

    // Alt+2 focuses the terminal window; Esc pauses the local task (scope task), not a lock.
    fireEvent.keyDown(window, { key: "2", altKey: true });
    expect(document.querySelector("[data-lf-window]")?.getAttribute("data-lf-window")).toBe("terminal");
    expect(document.querySelector("[data-lf-follow]")?.getAttribute("aria-checked")).toBe("false");
  });

  it("sends allow-once once, pauses via Esc with scope task, and never polls while idle", async () => {
    seed();
    const fixture = aiFixture(Date.now());
    const server = makeWorkbench({ tasks: [fixture.task], taskDetail: { task: fixture.task, calls: fixture.calls }, pending: [fixture.approval] });
    vi.stubGlobal("EventSource", FakeSource);
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitOpsTitle("修复 checkout 布局");
    await goLive();
    await waitFor(() => expect(document.querySelector("[data-lf-approval-allow]")).toBeTruthy());

    const allow = document.querySelector("[data-lf-approval-allow]") as HTMLButtonElement;
    fireEvent.click(allow);
    await waitFor(() => expect(server.posts("/api/local/approvals/apr_1/decision").length).toBe(1));
    expect(server.posts("/api/local/approvals/apr_1/decision")[0]).toEqual({ decision: "allow_once" });
    // Never resends the same decision on its own; without an event the card stays as it was until
    // an event/read updates it.
    await new Promise((resolve) => setTimeout(resolve, 80));
    expect(server.posts("/api/local/approvals/apr_1/decision").length).toBe(1);

    // Deny is a separate decision, also exactly one POST.
    const deny = document.querySelector("[data-lf-approval-deny]") as HTMLButtonElement;
    fireEvent.click(deny);
    await waitFor(() => expect(server.posts("/api/local/approvals/apr_1/decision").length).toBe(2));
    expect(server.posts("/api/local/approvals/apr_1/decision")[1]).toEqual({ decision: "deny" });

    // Esc in the stage pauses the selected task (`scope:"task"`), never machine-wide.
    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() => expect(server.posts("/api/local/operator/pause").length).toBe(1));
    expect(server.posts("/api/local/operator/pause")[0]).toEqual({ scope: "task", task_id: "task-1", paused: true });

    // Topbar pause is the machine-wide operator pause.
    fireEvent.click(document.querySelector("[data-lf-pause]")!);
    await waitFor(() => expect(server.posts("/api/local/operator/pause").length).toBe(2));
    expect(server.posts("/api/local/operator/pause")[1]).toEqual({ scope: "all", paused: true });

    // The only local timer is the 1 Hz UI clock: after >1 s nothing is re-read and nothing is posted.
    const before = { tasks: server.count("/api/local/tasks"), detail: server.count("/api/local/tasks/task-1"), approvals: server.count("/api/local/approvals"), operator: server.count("/api/local/operator") };
    await new Promise((resolve) => setTimeout(resolve, 1_150));
    expect(server.count("/api/local/tasks")).toBe(before.tasks);
    expect(server.count("/api/local/tasks/task-1")).toBe(before.detail);
    expect(server.count("/api/local/approvals")).toBe(before.approvals);
    expect(server.count("/api/local/operator")).toBe(before.operator);
    expect(server.records.some((entry) => entry.path.includes("presence"))).toBe(false);
  });

  it("drives the live/pending/approval state from D10 event frames without rereading", async () => {
    seed();
    const now = Date.now();
    const fixture = aiFixture(now);
    const server = makeWorkbench({ tasks: [fixture.task], taskDetail: { task: fixture.task, calls: fixture.calls }, pending: [fixture.approval] });
    vi.stubGlobal("EventSource", FakeSource);
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitOpsTitle("修复 checkout 布局");
    await goLive();
    const source = FakeSource.instances[0]!;
    expect(source.url).toBe("/events");
    const readsBefore = server.records.length;

    const ts = (offset: number) => new Date(now + offset).toISOString();
    const device = (type: string, payload: Record<string, unknown>, seq: number) =>
      act(() => {
        source.emit("device", {
          device_event: {
            device: "dev-this-0001",
            event: { v: 1, plane: "control", seq, ts: ts(seq), type, payload }
          }
        });
      });

    // Stateful disconnect → AI 已断开; reattach → AI 正在操作; operator pause → AI 已暂停.
    device("task.detached", { task_id: "task-1", detached_at_ms: now + 1_000 }, 1);
    await waitFor(() => expect(document.querySelector("[data-lf-live-chip]")?.getAttribute("data-lf-live")).toBe("detached"), { timeout: 2_000 });
    expect(document.querySelector("[data-lf-live-chip]")?.textContent ?? "").toContain("AI 已断开");
    device("task.attached", { task_id: "task-1" }, 2);
    await waitFor(() => expect(document.querySelector("[data-lf-live-chip]")?.textContent ?? "").toContain("AI 正在操作"));
    device("operator.paused", { scope: "all", paused: true }, 3);
    await waitFor(() => expect(document.querySelector("[data-lf-live-chip]")?.getAttribute("data-lf-live")).toBe("paused"));
    expect(document.querySelector("[data-lf-live-chip]")?.textContent ?? "").toContain("AI 已暂停");
    device("operator.resumed", { scope: "all", paused: false }, 4);
    await waitFor(() => expect(document.querySelector("[data-lf-live-chip]")?.getAttribute("data-lf-live")).toBe("operating"));

    // A new pending approval frame adds the pending chip and a card in call position, no read.
    device(
      "approval.requested",
      { approval_id: "apr_evt", task_id: "task-1", call: "tr-5", tool: "runs.exec", args_summary: "text=npm test", state: "pending", created_at_ms: now, expires_at_ms: now + 60_000 },
      5
    );
    await waitFor(() => expect(document.querySelector("[data-lf-pending-chip]")?.textContent ?? "").toContain("等待确认 2"));
    expect(document.querySelector('[data-lf-approval="apr_evt"]')).toBeTruthy();
    device("approval.decided", { approval_id: "apr_evt", task_id: "task-1", decision: "allow_once", state: "allowed_once", decided_at_ms: now + 1_500 }, 6);
    // The decision resolves the approval out of the pending set; the card leaves call position and
    // the pending chip drops back to the one still waiting.
    await waitFor(() => expect(document.querySelector('[data-lf-approval="apr_evt"]')).toBeNull());
    await waitFor(() => expect(document.querySelector("[data-lf-pending-chip]")?.textContent ?? "").toBe("等待确认 1"));

    // Event frames never trigger a bounded read by themselves (the reconnect snapshot is the cue).
    expect(server.records.length).toBe(readsBefore);
  });

  it("shows the empty AI state with access entry and no approvals read when no task exists", async () => {
    localStorage.setItem(ONBOARDED_KEY, "1");
    const server = makeWorkbench({ tasks: [] });
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitFor(() => expect(document.querySelector("[data-lf-ai-empty]")?.textContent ?? "").toContain("当前没有 AI 任务"), { timeout: 4_000 });
    expect(document.querySelector("[data-lf-ai-empty]")?.textContent ?? "").toContain("查看接入方式");
    expect(document.querySelector("[data-lf-task-chip]")).toBeNull();
    expect(document.querySelector("[data-lf-live-chip]")).toBeNull();
    expect(document.querySelector("[data-lf-pause]")).toBeNull();
    expect(document.querySelector("[data-lf-pending-chip]")).toBeNull();
    // Stage stays on the machine's normal terminal tab (no window mode, no window strip).
    expect(document.querySelector("[data-lf-window-mode]")?.getAttribute("data-lf-window-mode")).toBe("tab");
    expect(document.querySelector("[data-lf-window-tabs]")).toBeNull();
    expect(document.querySelector("[data-lf-stage] [data-lf-tab-body][data-lf-tab='terminal']")).toBeTruthy();
    expect(server.count("/api/local/tasks")).toBe(1);
    expect(server.count("/api/local/approvals")).toBe(0);
    expect(server.records.some((entry) => entry.path.includes("/api/local/tasks/"))).toBe(false);
    // 查看接入方式 opens the Access panel.
    fireEvent.click(document.querySelector("[data-lf-ai-open-access]")!);
    await waitFor(() => expect(screen.getAllByRole("dialog").length).toBeGreaterThan(0));
  });

  it("shows a failed task read with Retry and recovers on the next read", async () => {
    localStorage.setItem(ONBOARDED_KEY, "1");
    const server = makeWorkbench({ tasks: [], tasksStatus: 500 });
    render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
    await waitFor(() => expect(document.querySelector("[data-lf-ai-error]")?.textContent ?? "").toContain("AI 操作读取失败"), { timeout: 4_000 });
    expect(document.querySelector("[data-lf-ai-empty]")).toBeNull();
    expect(document.querySelector("[data-lf-ai-retry]")).toBeTruthy();
    expect(document.querySelector("[data-lf-ai-fallback]")).toBeNull();
    server.setTasksStatus(200);
    fireEvent.click(document.querySelector("[data-lf-ai-retry]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-ai-empty]")?.textContent ?? "").toContain("当前没有 AI 任务"));
    expect(server.count("/api/local/tasks")).toBe(2);
  });
});

describe("AI-ops components (ApprovalCard / ActionCard / remote sidebar)", () => {
  it("renders the approval card read-only for remote, offline, expired and non-running states", () => {
    const now = 1_000_000;
    const approval = {
      approvalId: "apr_x",
      taskId: "task-1",
      call: "tr-1",
      tool: "terminal.write",
      argsSummary: ACTION_SUMMARY,
      state: "pending" as const,
      createdAtMs: now - 1_000,
      expiresAtMs: now + 30_000,
      sessionId: "sess-1",
      client: null,
      decidedAtMs: null,
      decision: null
    };
    const props = { approval, call: null, nowMs: now, targetLocal: true, feedLive: true, taskState: "running" as const, onDecide: vi.fn() };

    // Local + live + running: both buttons, one confirm CTA.
    const { rerender } = render(<ApprovalCard {...props} />);
    expect(document.querySelector("[data-lf-approval-allow]")).toBeTruthy();
    expect(document.querySelector("[data-lf-approval-deny]")).toBeTruthy();
    expect(document.querySelector("[data-lf-approval-countdown]")?.textContent ?? "").toContain("剩余");
    fireEvent.click(document.querySelector("[data-lf-approval-allow]")!);
    expect(props.onDecide).toHaveBeenCalledWith("apr_x", "allow_once");
    fireEvent.click(document.querySelector("[data-lf-approval-deny]")!);
    expect(props.onDecide).toHaveBeenCalledWith("apr_x", "deny");

    // Remote target: read-only note, no buttons.
    rerender(<ApprovalCard {...props} targetLocal={false} />);
    expect(document.querySelector("[data-lf-approval-allow]")).toBeNull();
    expect(document.querySelector("[data-lf-approval-deny]")).toBeNull();
    expect(document.querySelector("[data-lf-approval-blocked]")?.textContent ?? "").toContain("目标机器本机");

    // Feed offline: pending but not actionable; explains why.
    rerender(<ApprovalCard {...props} feedLive={false} />);
    expect(document.querySelector("[data-lf-approval-actionable]")?.getAttribute("data-lf-approval-actionable")).toBe("false");
    expect(document.querySelector("[data-lf-approval-blocked]")?.textContent ?? "").toContain("离线");

    // Expired past TTL: no buttons, says expired and waits for sync.
    rerender(<ApprovalCard {...props} nowMs={now + 31_000} />);
    expect(document.querySelector("[data-lf-approval-allow]")).toBeNull();
    expect(document.querySelector("[data-lf-approval-state]")?.getAttribute("data-lf-approval-state")).toBe("expired");
    expect(document.querySelector("[data-lf-approval-tag]")?.textContent).toBe("已过期");

    // Busy + error: disabled buttons and a named error line, never the raw id.
    rerender(<ApprovalCard {...props} busy error="决定没有送达 · 重试" />);
    expect((document.querySelector("[data-lf-approval-allow]") as HTMLButtonElement).disabled).toBe(true);
    expect(document.querySelector("[data-lf-approval-error]")?.textContent).toBe("决定没有送达 · 重试");
    expect(document.body.textContent ?? "").not.toContain("apr_x");
  });

  it("renders action cards as disclosure buttons with pure titles and no aria-current", () => {
    const now = 1_000_000;
    const task: AiTask = {
      id: "task-1",
      title: "T",
      state: "running",
      origin: "api",
      paused: false,
      plan: null,
      startedAtMs: now - 10_000,
      updatedAtMs: now,
      endedAtMs: null,
      handedOverAtMs: null,
      reason: null,
      aiDetached: false,
      detachedAtMs: null,
      lastActivityMs: now,
      idleExpiresAtMs: null,
      calls: [
        {
          trace: "tr-a",
          taskId: "task-1",
          tool: "browser.type",
          planStep: null,
          stepTitle: null,
          title: null,
          argsSummary: "selector=#checkout",
          rawState: "running",
          reason: null,
          errorKind: null,
          outcome: null,
          startedAtMs: now - 3_000,
          endedAtMs: null,
          ms: null,
          sessionId: null,
          window: "browser",
          approvalId: null,
          client: null
        },
        {
          trace: "tr-b",
          taskId: "task-1",
          tool: "runs.exec",
          planStep: null,
          stepTitle: null,
          title: null,
          argsSummary: "command=exit 7",
          rawState: "failed",
          reason: null,
          errorKind: "exit",
          outcome: "exit 7",
          startedAtMs: now - 9_000,
          endedAtMs: now - 8_000,
          ms: 1_000,
          sessionId: null,
          window: "runs",
          approvalId: null,
          client: null
        }
      ],
      sessions: [],
      client: null
    };
    const view = aiTaskView(task, { nowMs: now });
    expect(view.hasPlan).toBe(false);
    expect(view.progress).toBeNull();
    expect(view.summary).toContain("已执行");
    const onFocus = vi.fn();
    render(
      <div>
        {view.cards.map((call) => (
          <ActionCard key={call.trace} call={call} onFocusWindow={onFocus} />
        ))}
      </div>
    );
    const toggle = document.querySelector('[data-lf-call="tr-a"] [data-lf-call-toggle]') as HTMLButtonElement;
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    expect(document.querySelector("[data-lf-call-detail]")).toBeTruthy();
    // browser.type text is never echoed (neither collapsed nor expanded).
    expect(document.querySelector("[data-lf-call='tr-a']")?.textContent ?? "").toContain("填写");
    expect(document.querySelector("[data-lf-call='tr-a'] [data-lf-call-detail]")?.textContent ?? "").toContain("selector=#checkout");
    // Failed run keeps its closed outcome phrase and duration.
    const failed = document.querySelector('[data-lf-call="tr-b"]')!;
    expect(failed.getAttribute("data-lf-call-state")).toBe("failed");
    expect(failed.textContent ?? "").toContain("运行");
    expect(failed.textContent ?? "").toContain("exit 7");
    expect(failed.querySelector("[aria-current]")).toBeNull();
  });

  it("shows the remote read-only discovery-pending state without any action controls", () => {
    const onToggleOps = vi.fn();
    render(
      <AiOpsSidebar
        ai={emptyAiState()}
        selectedTaskId={null}
        task={null}
        view={null}
        readState="ok"
        remote
        remoteListPending
        liveStatus="observe"
        feedState="live"
        operatorPaused={false}
        nowMs={1_000_000}
        opsOpen
        onToggleOps={onToggleOps}
        onSelectTask={vi.fn()}
        onOpenAccess={vi.fn()}
        onRetry={vi.fn()}
      />
    );
    const ops = document.querySelector("[data-lf-ops]")!;
    expect(ops.textContent ?? "").toContain("只读");
    expect(ops.textContent ?? "").toContain("此机器的 AI 任务列表尚未接入");
    expect(document.querySelector("[data-lf-ai-remote-pending]")).toBeTruthy();
    expect(document.querySelector("[data-lf-task-pause]")).toBeNull();
    expect(document.querySelector("[data-lf-task-takeover]")).toBeNull();
    expect(document.querySelector("[data-lf-ai-empty]")).toBeNull();
    // Collapse/expand stays a real button with aria-expanded on the shell header.
    const toggle = document.querySelector("[data-lf-ops-toggle]") as HTMLButtonElement;
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    fireEvent.click(toggle);
    expect(onToggleOps).toHaveBeenCalledTimes(1);
  });
});
