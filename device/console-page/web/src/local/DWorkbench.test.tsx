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
  version: "2.2.14"
};
const DEVICE_ID = "dev-this-0001";
const GROUP_MCP = { local: "http://127.0.0.1:7738/mcp/local", group: "http://127.0.0.1:7738/mcp/all" };

const MAIN_PLAN = ["复现错位并定位原因", "修复栅格与订单摘要布局", "验证结算流程（端到端）", "核对提交后的页面跳转", "记录结果并交付"];
const AUTO_TAIL = "✓ total.test.ts · 8 tests";
const RELEASE_TAIL = "manifest OK · 22 assets";
const RUN_TAIL_FIRST = [
  "> summrise@0.1.0 test:e2e",
  "> playwright test --grep checkout",
  "Running 3 tests using 1 worker",
  "✓ 打开结算页 (2.1s)"
].join("\n");
const RUN_TAIL_LIVE = [
  ...RUN_TAIL_FIRST.split("\n"),
  "✓ 填写卡号 (1.4s)",
  "提交订单 ...",
  "expect url /checkout/success",
  "等待跳转 /checkout/success…"
].join("\n");
const RUN_TAIL_FAIL = [
  ...RUN_TAIL_FIRST.split("\n"),
  "✓ 填写卡号 (1.4s)",
  "✗ 提交订单 (3.2s)",
  "Error: expected URL /checkout/success, got /checkout?step=payment",
  "expect(received).toHaveURL(/\\/checkout\\/success/)"
].join("\n");

function commandArgs(command: string, args: string[]): string {
  return JSON.stringify({ command, args });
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

type CallDoc = {
  trace: string;
  task_id: string;
  tool: string;
  plan_step: number;
  title: string;
  args_summary: string;
  state: string;
  started_at_ms: number;
  ended_at_ms?: number;
  ms?: number;
  run_id?: string;
  session_id?: string;
};
type SessionDoc = { session_id: string; kind: string; tool: string; state: string; target: string | null; call: string; started_at_ms: number };
type TaskDoc = {
  task_id: string;
  title: string;
  state: string;
  origin: string;
  plan: string[] | null;
  started_at_ms: number;
  updated_at_ms: number;
  last_activity_ms: number;
  ended_at_ms?: number;
  duration_ms?: number;
  paused: boolean;
  ai_detached: boolean;
  current_step: number | null;
  sessions: SessionDoc[];
  calls: CallDoc[];
  client: { name: string; version: string };
};
type RecordRow = { running: boolean; record: Record<string, unknown> };
type Fixture = {
  summaries: Record<string, unknown>[];
  details: Record<string, { task: TaskDoc; calls: CallDoc[] }>;
  records: Record<string, RecordRow>;
};

type Scenario = "empty" | "idle" | "single" | "multi" | "failure" | "windows";

const runCall = (taskId: string, runId: string, trace: string, title: string, command: string, args: string[], planStep: number, started: number, ended: number | null, state: string): CallDoc => ({
  trace,
  task_id: taskId,
  tool: "runs.exec",
  plan_step: planStep,
  title,
  args_summary: commandArgs(command, args),
  state,
  started_at_ms: started,
  ...(ended !== null ? { ended_at_ms: ended, ms: Math.max(0, ended - started) } : {}),
  run_id: runId,
  session_id: `run:${runId}`
});

function mainTask(now: number, scenario: Scenario): TaskDoc {
  const idle = scenario === "idle";
  const failing = scenario === "failure" || idle;
  const ended = scenario === "idle";
  const started = now - 18_000; // 19:58:12 at the design's 19:58:30
  const calls: CallDoc[] = [
    { trace: "tr-f1", task_id: "task-demo", tool: "files.list", plan_step: 0, title: "读取 checkout 组件", args_summary: "src/pages/checkout", state: "done", started_at_ms: started - 16_000, ended_at_ms: started - 15_700, ms: 300 },
    { trace: "tr-f2", task_id: "task-demo", tool: "files.read", plan_step: 1, title: "读取 checkout 页面", args_summary: "src/pages/checkout/index.tsx", state: "done", started_at_ms: started - 6_000, ended_at_ms: started - 5_800, ms: 200 },
    { trace: "tr-f3", task_id: "task-demo", tool: "files.read", plan_step: 1, title: "读取订单摘要组件", args_summary: "src/pages/checkout/OrderSummary.tsx", state: "done", started_at_ms: started - 5_000, ended_at_ms: started - 4_900, ms: 100 },
    { trace: "tr-f4", task_id: "task-demo", tool: "files.read", plan_step: 1, title: "读取 checkout 样式", args_summary: "src/pages/checkout/checkout.css", state: "done", started_at_ms: started - 4_000, ended_at_ms: started - 3_900, ms: 100 },
    { trace: "tr-f5", task_id: "task-demo", tool: "files.write", plan_step: 1, title: "写入布局修复", args_summary: "src/pages/checkout/checkout.css", state: "done", started_at_ms: started - 3_000, ended_at_ms: started - 2_600, ms: 400 },
    runCall("task-demo", "run-1", "tr-r1", "git status --short", "git", ["status", "--short"], 0, started - 40_000, started - 39_900, "done"),
    runCall("task-demo", "run-2", "tr-r2", "npm test -- --run", "npm", ["test", "--", "--run"], 1, started - 32_000, started - 28_200, "done"),
    runCall("task-demo", "run-3", "tr-r3", "npm run lint", "npm", ["run", "lint"], 1, started - 12_000, started - 10_800, "done"),
    runCall("task-demo", "run-4", "tr-r4", "npm run build", "npm", ["run", "build"], 1, started - 4_200, started, "done"),
    runCall("task-demo", "run-5", "tr-r5", "端到端测试", "npm", ["run", "test:e2e", "--", "--grep", "checkout"], 2, started, failing ? (ended ? now - 9_000 : now - 1_000) : null, failing ? "failed" : "running")
  ];
  const sessions: SessionDoc[] = [
    ...[["run-1", "tr-r1", started - 39_800], ["run-2", "tr-r2", started - 31_800], ["run-3", "tr-r3", started - 11_800], ["run-4", "tr-r4", started - 4_000]].map(([runId, trace, at]) => ({
      session_id: `run:${runId}`, kind: "run", tool: "runs.exec", state: "closed", target: runId as string, call: trace as string, started_at_ms: at as number
    })),
    { session_id: "run:run-5", kind: "run", tool: "runs.exec", state: failing ? "closed" : "running", target: "run-5", call: "tr-r5", started_at_ms: started }
  ];
  if (scenario === "windows") {
    calls.push({ trace: "tr-w1", task_id: "task-demo", tool: "browser.open", plan_step: 0, title: "打开 checkout 页面", args_summary: "localhost:3000/checkout", state: "done", started_at_ms: started - 14_000, ended_at_ms: started - 13_400, ms: 600, session_id: "sess-browser-1" });
    calls.push({ trace: "tr-w2", task_id: "task-demo", tool: "terminal.write", plan_step: 1, title: "查看构建输出", args_summary: "npm run build", state: "done", started_at_ms: started - 8_000, ended_at_ms: started - 7_600, ms: 400, session_id: "sess-term-1" });
    sessions.push({ session_id: "sess-browser-1", kind: "browser", tool: "browser.open", state: "running", target: null, call: "tr-w1", started_at_ms: started - 14_000 });
    sessions.push({ session_id: "sess-term-1", kind: "terminal", tool: "terminal.write", state: "running", target: null, call: "tr-w2", started_at_ms: started - 8_000 });
  }
  return {
    task_id: "task-demo",
    title: "修复 checkout 布局",
    state: ended ? "aborted" : "running",
    origin: "api",
    plan: MAIN_PLAN,
    started_at_ms: started,
    updated_at_ms: failing ? now - 1_000 : now - 100,
    last_activity_ms: ended ? now - 9_000 : failing ? now - 1_000 : now - 100,
    ...(ended ? { ended_at_ms: now - 9_000, duration_ms: 9_000 } : {}),
    paused: false,
    ai_detached: false,
    current_step: 2,
    sessions,
    calls,
    client: { name: "claude-code", version: "1.0" }
  };
}

function smallTask(id: string, title: string, origin: string, started: number, lastActivity: number, tool: string, actionTitle: string, plan: string[] | null, state: string, endedAt: number | null, endedState: string): TaskDoc {
  const startedAt = started;
  const ended = endedAt !== null;
  const calls: CallDoc[] = ended
    ? [runCall(id, `run-${id}`, `tr-${id}`, actionTitle, "npm", ["run", "test:unit"], 0, startedAt, endedAt, "done")]
    : [{
        trace: `tr-${id}`, task_id: id, tool, plan_step: plan !== null ? 0 : 0, title: actionTitle,
        args_summary: tool === "runs.exec" ? commandArgs("npm", ["run", "test:unit"]) : "#card-number · 测试卡号",
        state: "running", started_at_ms: startedAt,
        ...(tool === "runs.exec" ? { run_id: `run-${id}`, session_id: `run:run-${id}` } : { session_id: `sess-${id}` })
      }];
  const sessions: SessionDoc[] = ended
    ? [{ session_id: `run:run-${id}`, kind: "run", tool: "runs.exec", state: "closed", target: `run-${id}`, call: `tr-${id}`, started_at_ms: startedAt }]
    : tool === "runs.exec"
      ? [{ session_id: `run:run-${id}`, kind: "run", tool: "runs.exec", state: "running", target: `run-${id}`, call: `tr-${id}`, started_at_ms: startedAt }]
      : [{ session_id: `sess-${id}`, kind: "browser", tool: "browser.eval", state: "running", target: null, call: `tr-${id}`, started_at_ms: startedAt }];
  return {
    task_id: id,
    title,
    state: ended ? endedState : state,
    origin,
    plan,
    started_at_ms: startedAt,
    updated_at_ms: lastActivity,
    last_activity_ms: lastActivity,
    ...(ended ? { ended_at_ms: endedAt, duration_ms: endedAt - startedAt } : {}),
    paused: false,
    ai_detached: false,
    current_step: plan !== null ? 0 : null,
    sessions,
    calls,
    client: { name: origin === "auto" ? "summrise-auto" : "claude-code", version: "1.0" }
  };
}

/** The backend-faithful `/api/local/tasks` summary: counts + C2 fields, never calls/sessions. */
function summaryOf(task: TaskDoc): Record<string, unknown> {
  const calls = [...task.calls].sort((a, b) => (a.started_at_ms ?? 0) - (b.started_at_ms ?? 0));
  const active = [...calls].reverse().find((call) => call.state === "running" || call.state === "waiting") ?? null;
  const newest = calls[calls.length - 1] ?? null;
  const failures = calls.filter((call) => call.state === "failed").length;
  return {
    task_id: task.task_id,
    title: task.title,
    state: task.state,
    origin: task.origin,
    paused: task.paused,
    ai_detached: task.ai_detached,
    plan_steps: task.plan !== null ? task.plan.length : 0,
    current_step: task.current_step,
    started_at_ms: task.started_at_ms,
    last_activity_ms: task.last_activity_ms,
    sessions: task.sessions.length,
    session_limit: 128,
    failures,
    last_tool: newest !== null ? newest.tool : null,
    active_call: active !== null ? { tool: active.tool, title: active.title, started_at_ms: active.started_at_ms } : null,
    ...(task.ended_at_ms !== undefined ? { ended_at_ms: task.ended_at_ms, duration_ms: task.duration_ms } : {}),
    client: task.client
  };
}

function buildFixture(scenario: Scenario, now: number): Fixture {
  const demo = mainTask(now, scenario);
  const tasks: TaskDoc[] = [demo];
  const records: Record<string, RecordRow> = {
    "run-1": { running: false, record: { id: "run-1", command: "git", args: ["status", "--short"], cwd: "/home/operator/project", exit_code: 0, timed_out: false, duration_ms: 100, started_at_ms: demo.started_at_ms - 40_000, stdout_bytes: 40, stderr_bytes: 0 } },
    "run-2": { running: false, record: { id: "run-2", command: "npm", args: ["test", "--", "--run"], cwd: "/home/operator/project", exit_code: 0, timed_out: false, duration_ms: 3_800, started_at_ms: demo.started_at_ms - 32_000, stdout_bytes: 1_240, stderr_bytes: 0 } },
    "run-3": { running: false, record: { id: "run-3", command: "npm", args: ["run", "lint"], cwd: "/home/operator/project", exit_code: 0, timed_out: false, duration_ms: 1_200, started_at_ms: demo.started_at_ms - 12_000, stdout_bytes: 640, stderr_bytes: 0 } },
    "run-4": { running: false, record: { id: "run-4", command: "npm", args: ["run", "build"], cwd: "/home/operator/project", exit_code: 0, timed_out: false, duration_ms: 4_200, started_at_ms: demo.started_at_ms - 4_200, stdout_bytes: 1_700, stderr_bytes: 0 } },
    "run-5": { running: scenario !== "failure" && scenario !== "idle", record: { id: "run-5", command: "npm", args: ["run", "test:e2e", "--", "--grep", "checkout"], cwd: "/home/operator/project", exit_code: scenario === "failure" || scenario === "idle" ? 1 : null, timed_out: false, duration_ms: scenario === "failure" || scenario === "idle" ? 17_000 : 18_000, started_at_ms: demo.started_at_ms, stdout_bytes: 221, stderr_bytes: 0 } }
  };
  if (scenario === "multi") {
    tasks.push(
      smallTask("task-auto", "自动巡检测试", "auto", now - 7_000, now -300, "runs.exec", "npm run test:unit", null, "running", null, "completed"),
      smallTask("task-verify", "核对 checkout 页面", "api", now - 3_000, now - 500, "browser.eval", "填写卡号", ["打开 checkout 页面", "填写卡号", "确认订单摘要"], "running", null, "completed"),
      smallTask("task-release", "发布前校验", "auto", now - 2_000, now - 600, "runs.exec", "npm run verify:release", ["检查发布产物", "校验 manifest"], "running", null, "completed")
    );
  }
  if (scenario === "idle") {
    tasks.length = 0;
    tasks.push(
      smallTask("task-release", "发布前校验", "auto", now - 12_000, now - 6_000, "runs.exec", "npm run verify:release", ["检查发布产物", "校验 manifest"], "completed", now - 6_000, "completed"),
      smallTask("task-verify", "核对 checkout 页面", "api", now - 11_000, now - 7_000, "browser.eval", "填写卡号", ["打开 checkout 页面", "填写卡号", "确认订单摘要"], "completed", now - 7_000, "completed"),
      smallTask("task-auto", "自动巡检测试", "auto", now - 10_000, now - 8_000, "runs.exec", "npm run test:unit", null, "completed", now - 8_000, "completed"),
      demo
    );
  }
  if (scenario === "empty") tasks.length = 0;
  const details: Fixture["details"] = {};
  for (const task of tasks) details[task.task_id] = { task, calls: task.calls };
  return { summaries: tasks.map(summaryOf), details, records };
}

function makeServer(fixture: Fixture) {
  const records: Array<{ path: string; method: string; body: unknown }> = [];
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
        this_device_id: DEVICE_ID,
        role: "member",
        anchor: { configured: false },
        legacy: { host_config_present: false, host_authority: "retired" },
        mcp: GROUP_MCP
      });
    }
    if (path === "/api/panel") {
      return reply(200, { version: "2.2.14", mcp_endpoint: GROUP_MCP.local, token_file: "/tmp/token", token_command: "cat /tmp/token", data_dir: "/tmp/ai" });
    }
    if (path === "/api/local/tasks" && method === "GET") return reply(200, { tasks: fixture.summaries });
    if (path.startsWith("/api/local/tasks/") && method === "GET") {
      const id = decodeURIComponent(path.slice("/api/local/tasks/".length));
      const detail = fixture.details[id];
      return detail === undefined ? reply(404, { error: "task_unknown" }, "Not Found") : reply(200, detail);
    }
    if (path === "/api/local/approvals" && method === "GET") {
      return reply(200, { pending: [], recent: [], limits: { max_pending: 32, max_pending_per_holder: 4, max_pending_per_task: 4, ttl_max_ms: 3_600_000 }, revision: 1 });
    }
    if (path === "/api/local/operator" && method === "GET") {
      return reply(200, { v: 1, revision: 2, operator_paused: false, paused_tasks: [], pending_approvals: 0, observe_connections: 0, tasks: [] });
    }
    if (path === "/api/local/mcp" && method === "POST") {
      const request = (body ?? {}) as { id?: number; method?: string; params?: { name?: string; arguments?: { id?: string } } };
      const id = request.id ?? 1;
      if (request.method === "initialize") return reply(200, { jsonrpc: "2.0", id, result: { protocolVersion: "2025-06-18", capabilities: { tools: {} }, serverInfo: { name: "summrise-device", version: "2.2.14" } } });
      if (request.method === "tools/list") return reply(200, { jsonrpc: "2.0", id, result: { tools: [] } });
      if (request.method === "tools/call") {
        const name2 = request.params?.name ?? "";
        if (name2 === "runs.get") {
          const runId = request.params?.arguments?.id ?? "";
          const found = fixture.records[runId];
          if (found === undefined) return reply(200, { jsonrpc: "2.0", id, error: { code: -32602, message: `no such run: ${runId}` } });
          if (found.running) return reply(200, { jsonrpc: "2.0", id, error: { code: -32000, message: "the run is still running; no history record yet" } });
          return reply(200, { jsonrpc: "2.0", id, result: { content: [{ type: "text", text: JSON.stringify(found.record) }] } });
        }
        if (name2 === "runs.list") {
          const rows = Object.values(fixture.records).filter((row) => !row.running).map((row) => row.record);
          return reply(200, { jsonrpc: "2.0", id, result: { content: [{ type: "text", text: JSON.stringify(rows) }] } });
        }
        if (name2 === "terminal.list") {
          return reply(200, { jsonrpc: "2.0", id, result: { content: [{ type: "text", text: "[]" }] } });
        }
        if (name2 === "screen.capture") {
          return reply(200, {
            jsonrpc: "2.0",
            id,
            result: { content: [{ type: "text", text: JSON.stringify({ format: "png", data: "iVBORw0KGgo=", width: 1280, height: 720 }) }] }
          });
        }
        if (name2 === "files.list") {
          return reply(200, {
            jsonrpc: "2.0",
            id,
            result: { content: [{ type: "text", text: JSON.stringify({ entries: [], offset: 0, total: 0, next_offset: null }) }] }
          });
        }
        if (name2 === "txn.begin") return reply(200, { jsonrpc: "2.0", id, result: { content: [{ type: "text", text: JSON.stringify({ txn: "txn-test-1" }) }] } });
        return reply(200, { jsonrpc: "2.0", id, result: { content: [{ type: "text", text: "{}" }] } });
      }
      return reply(200, { jsonrpc: "2.0", id, result: {} });
    }
    if (path === "/api/panel/ops") return reply(200, { operations: [], missing_session: false, truncated: false });
    if (path === "/api/panel/txns") return reply(200, { txns_working: 0, txns_max: 32, txns: [] });
    if (path.startsWith("/api/panel/")) return reply(200, {});
    if (path.startsWith("/api/group/")) return reply(404, { error: "not_found" }, "Not Found");
    return reply(404, { error: "not_found", message: `no route ${url}` }, "Not Found");
  });
  vi.stubGlobal("fetch", fetchMock);
  return {
    records,
    paths: () => records.map((entry) => entry.path),
    operatorWrites: () => records.filter((entry) => entry.method !== "GET" && (entry.path.startsWith("/api/local/operator") || entry.path.endsWith("/decision")))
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
  fail() {
    this.onerror?.(new Event("error"));
  }
}

// A2: the workbench's one viewer stream declares that this page has no approval card.
const eventsSource = () => FakeSource.instances.find((source) => source.url === "/events?approval_ui=0");
const observeSources = () => FakeSource.instances.filter((source) => source.url.includes("/api/local/observe"));
const observeSourceFor = (taskId: string) => observeSources().find((source) => source.url.includes(`task=${encodeURIComponent(taskId)}`));
const textOf = (selector: string) => document.querySelector(selector)?.textContent ?? "";
const attrOf = (selector: string, name: string) => document.querySelector(selector)?.getAttribute(name) ?? null;

let deviceSeq = 0;
function emitDevice(type: string, payload: Record<string, unknown>): void {
  const source = eventsSource();
  if (source === undefined) throw new Error("no /events source");
  source.emit("device", {
    device_event: { device: DEVICE_ID, event: { v: 1, plane: "task", seq: ++deviceSeq, ts: new Date().toISOString(), type, payload } }
  });
}

function runFrame(taskId: string, sessionId: string, call: string, state: string, runState: string, tail: string, atMs: number) {
  return {
    task_id: taskId,
    session_id: sessionId,
    kind: "run",
    tool: "runs.exec",
    call,
    state,
    seq: ++deviceSeq,
    at_ms: atMs,
    frame: { format: "run", run_id: sessionId.startsWith("run:") ? sessionId.slice(4) : sessionId, run_state: runState, tail, lines: tail.split("\n").length, bytes: tail.length, truncated: false }
  };
}

/**
 * The 2.2.14 desktop workbench is retained only as the explicit Advanced debug entry. Navigate
 * there, open the overlay, then return the underlay to 工作台 so the shell assertions still see
 * the home page behind it (the overlay does not unmount when the rail changes).
 */
async function openLegacyView(): Promise<void> {
  fireEvent.click(document.querySelector('[data-lf-rail-btn="settings"]')!);
  await waitFor(() => expect(document.querySelector('[data-lf-settings-tab="advanced"]')).toBeTruthy(), { timeout: 4_000 });
  fireEvent.click(document.querySelector('[data-lf-settings-tab="advanced"]')!);
  await waitFor(() => expect(document.querySelector("[data-lf-open-legacy-workbench]")).toBeTruthy(), { timeout: 4_000 });
  fireEvent.click(document.querySelector("[data-lf-open-legacy-workbench]")!);
  await waitFor(() => expect(document.querySelector("[data-lf-overlay]")).toBeTruthy(), { timeout: 4_000 });
  fireEvent.click(document.querySelector('[data-lf-rail-btn="home"]')!);
  await waitFor(() => expect(document.querySelector("[data-lf-home]")).toBeTruthy(), { timeout: 4_000 });
}

async function mount(scenario: Scenario): Promise<{ server: ReturnType<typeof makeServer>; now: number }> {
  localStorage.setItem(ONBOARDED_KEY, "1");
  const now = Date.now();
  const fixture = buildFixture(scenario, now);
  const server = makeServer(fixture);
  vi.stubGlobal("EventSource", FakeSource);
  render(<LocalApp session={SESSION} statusRefreshMs={60_000} />);
  await waitFor(() => expect(eventsSource()).toBeTruthy(), { timeout: 4_000 });
  act(() => {
    eventsSource()!.emit("snapshot", { lines: [], running: [] });
  });
  await waitFor(() => expect(document.querySelector("[data-lf-home]")).toBeTruthy(), { timeout: 4_000 });
  await openLegacyView();
  return { server, now };
}

/** Feed the selected main task's observed Playwright tail over its one observe stream. */
async function feedMainTail(tail: string, failing = false, startedAtMs?: number): Promise<void> {
  await waitFor(() => expect(observeSourceFor("task-demo")).toBeTruthy(), { timeout: 4_000 });
  const source = observeSourceFor("task-demo")!;
  const at = Date.now();
  const started = (startedAtMs ?? at) - 18_000;
  act(() => {
    source.emit("observe.ready", {
      source: "local",
      device_id: DEVICE_ID,
      task_id: "task-demo",
      state: "running",
      paused: false,
      sessions: [{ session_id: "run:run-5", kind: "run", tool: "runs.exec", call: "tr-r5", state: "running", client: { name: "claude-code", version: "1.0" } }],
      pending_approvals: 0,
      fps: 2,
      max_frame_bytes: 524288
    });
    source.emit("observe.frame", runFrame("task-demo", "run:run-5", "tr-r5", failing ? "failed" : "running", failing ? "failed" : "running", RUN_TAIL_FIRST, started + 400));
    source.emit("observe.frame", runFrame("task-demo", "run:run-5", "tr-r5", failing ? "failed" : "running", failing ? "failed" : "running", tail, at));
  });
}

/** The operator's 2.2.14 page observes only: no decision/pause/takeover/end/cancel controls or text. */
function assertNoHumanControls(): void {
  const text = document.body.textContent ?? "";
  for (const word of ["允许一次", "拒绝", "接手操作", "交还操作", "结束任务", "取消调用", "重新发送", "暂停任务"]) {
    expect(text, `human control text ${word}`).not.toContain(word);
  }
  for (const hook of ["[data-lf-approval]", "[data-lf-pause]", "[data-lf-takeover]", "[data-lf-handback]", "[data-lf-end]", "[data-lf-cancel-call]", "[data-lf-cancel]"]) {
    expect(document.querySelector(hook), `human control hook ${hook}`).toBeNull();
  }
  const labels = [...document.querySelectorAll("button, [role='button']")].map(
    (el) => `${el.getAttribute("aria-label") ?? ""} ${el.getAttribute("title") ?? ""} ${el.textContent ?? ""}`
  );
  expect(labels.filter((label) => /允许一次|拒绝|暂停|接手|交还|结束任务|取消调用|重新发送/.test(label))).toEqual([]);
}

function assertNoOperatorWrites(server: ReturnType<typeof makeServer>): void {
  expect(server.operatorWrites()).toEqual([]);
}

beforeEach(() => {
  localStorage.clear();
  window.history.replaceState(null, "", "/");
  resetLocaleForTest("zh");
  resetLocalPageForTest();
  resetLocalDoorForTest();
  resetPageTxnForTest();
  FakeSource.instances = [];
  deviceSeq = 0;
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  resetLocaleForTest("zh");
  resetLocalPageForTest();
  resetLocalDoorForTest();
  resetPageTxnForTest();
  window.history.replaceState(null, "", "/");
});

describe("the 2.2.14 desktop workbench", () => {
  it("local tools keeps Terminal, Runs and Screen state across tab switches and shows the loaded Runs count", async () => {
    await mount("multi");
    // Leave the legacy debug overlay so the home workbench is the active page, then open its drawer.
    fireEvent.click(document.querySelector("[data-lf-overlay-close]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-overlay]")).toBeNull(), { timeout: 4_000 });
    fireEvent.click(document.querySelector("[data-lf-home-tools]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-local-tools]")).toBeTruthy(), { timeout: 4_000 });

    // Terminal opens first; before Runs has been read its count is unknown and no badge is shown.
    await waitFor(() => expect(document.querySelector('[data-lf-tab="terminal"]')).toBeTruthy(), { timeout: 4_000 });
    expect(document.querySelector("[data-lf-local-tools-runs-count]")).toBeNull();

    // Switching to Runs mounts its page once: the badge comes from that same history read.
    fireEvent.click(document.querySelector('[data-lf-local-tools-tab="runs"]')!);
    await waitFor(() => expect(document.querySelectorAll(".runs-open").length).toBe(4), { timeout: 4_000 });
    await waitFor(
      () => expect(document.querySelector('[data-lf-local-tools-tab="runs"] [data-lf-local-tools-runs-count]')?.textContent).toBe("4"),
      { timeout: 4_000 }
    );
    const terminalHost = document.querySelector('[data-lf-tab="terminal"]') as HTMLElement;
    expect(terminalHost).toBeTruthy();
    expect(terminalHost.hasAttribute("hidden")).toBe(true);
    expect((document.querySelector(".runs-page") as HTMLElement).hasAttribute("hidden")).toBe(false);

    // Open the first run record; its selection must survive leaving and returning to the tab.
    const rows = [...document.querySelectorAll(".runs-open")] as HTMLElement[];
    fireEvent.click(rows[0]!);
    await waitFor(() => expect(document.querySelector(".runs-detail")).toBeTruthy(), { timeout: 4_000 });
    expect(document.querySelector(".runs-detail")?.textContent).toContain("run-1");

    // Capture a screen image, switch to Runs (Screen hidden, picture kept), then come back.
    fireEvent.click(document.querySelector('[data-lf-local-tools-tab="screen"]')!);
    await waitFor(() => expect(document.querySelector(".screen-capture")).toBeTruthy(), { timeout: 4_000 });
    fireEvent.click(document.querySelector(".screen-capture")!);
    await waitFor(() => expect(document.querySelector(".screen-shot")).toBeTruthy(), { timeout: 4_000 });
    const screenRoot = document.querySelector(".screen-workspace") as HTMLElement;
    expect(screenRoot.hasAttribute("hidden")).toBe(false);

    fireEvent.click(document.querySelector('[data-lf-local-tools-tab="runs"]')!);
    await waitFor(() => expect(screenRoot.hasAttribute("hidden")).toBe(true), { timeout: 4_000 });
    expect(document.querySelector(".runs-detail")?.textContent).toContain("run-1");
    expect(document.querySelector(".screen-shot")).toBeTruthy();
    expect(terminalHost.hasAttribute("hidden")).toBe(true);

    // Returning to Terminal and Screen shows the same mounted hosts instead of remounting them.
    fireEvent.click(document.querySelector('[data-lf-local-tools-tab="terminal"]')!);
    await waitFor(() => expect(terminalHost.hasAttribute("hidden")).toBe(false), { timeout: 4_000 });
    expect(document.querySelector('[data-lf-tab="terminal"]')).toBe(terminalHost);
    expect(document.querySelector(".screen-workspace")).toBe(screenRoot);

    fireEvent.click(document.querySelector('[data-lf-local-tools-tab="screen"]')!);
    await waitFor(() => expect(screenRoot.hasAttribute("hidden")).toBe(false), { timeout: 4_000 });
    expect(document.querySelector(".screen-shot")).toBeTruthy();
  });

  it("idle: no fabricated windows, honest empty state, recent tasks and the local Dock", async () => {
    const { server } = await mount("idle");
    await waitFor(() => expect(document.querySelector('[data-lf-idle="true"]')).toBeTruthy(), { timeout: 4_000 });
    await waitFor(() => expect(document.querySelectorAll("[data-lf-ops-recent-task]").length).toBe(4), { timeout: 4_000 });

    // Global chrome: the topbar says idle, no task crumb, no green live state.
    expect(attrOf("[data-lf-live-chip]", "data-lf-live-tone")).toBe("idle");
    expect(textOf("[data-lf-live-chip]")).toContain("AI 空闲");
    expect(document.querySelector("[data-lf-task-chip]")).toBeNull();
    expect(attrOf("[data-lf-stage]", "data-lf-stage-mode")).toBe("idle");
    expect(attrOf("[data-lf-ops]", "data-lf-ops-state")).toBe("idle");
    expect(document.querySelector("[data-lf-ops-pill='idle']")?.textContent).toBe("空闲");

    // Idle stage: honest copy, access entry, no fabricated session windows.
    const idleText = textOf('[data-lf-idle="true"]');
    for (const needle of ["当前没有 AI 任务", "等待 AI 操作", "AI 全自动执行 · 操作员只读观察", "接入与策略", "查看接入方式"]) {
      expect(idleText, `idle stage ${needle}`).toContain(needle);
    }
    expect(document.querySelector("[data-lf-window]")).toBeNull();
    expect(document.querySelector("[data-lf-main-window]")).toBeNull();
    expect(document.querySelector("[data-lf-live-strip]")).toBeNull();

    // Recent tasks newest first: the aborted demo task keeps its failure count, ends never invent calls.
    const recent = [...document.querySelectorAll("[data-lf-ops-recent-task]")].map((el) => ({
      id: el.getAttribute("data-lf-ops-recent-task"),
      text: (el.textContent ?? "").replace(/\s+/g, " ").trim()
    }));
    expect(recent.map((row) => row.id)).toEqual(["task-release", "task-verify", "task-auto", "task-demo"]);
    expect(recent[0]!.text).toContain("发布前校验");
    expect(recent[0]!.text).toContain("完成");
    expect(recent[0]!.text).toContain("runs.exec");
    expect(recent[2]!.text).toContain("自动巡检测试");
    expect(recent[3]!.text).toContain("修复 checkout 布局");
    expect(recent[3]!.text).toContain("已中止");
    expect(recent[3]!.text).toContain("含 1 次失败");

    const opsText = textOf("[data-lf-ops]");
    for (const needle of ["最近任务", "4 条", "查看全部运行记录", "Runs 只保留运行元数据", "查看接入方式", "AI 自动执行 · 操作员仅观察 · 当前无需操作"]) {
      expect(opsText, `idle sidebar ${needle}`).toContain(needle);
    }

    // The local Dock: Terminal/Files/Runs/Screen, never a bare 运行.
    expect(attrOf("[data-lf-dock]", "data-lf-dock-mode")).toBe("local");
    expect([...document.querySelectorAll("[data-lf-dock-btn]")].map((el) => el.getAttribute("data-lf-dock-btn"))).toEqual([
      "local-terminal",
      "local-files",
      "local-runs",
      "local-screen"
    ]);
    expect(attrOf('[data-lf-dock-btn="local-screen"]', "aria-label")).toContain("只读");
    expect(document.body.textContent ?? "").toContain("Dock · 本机工具");

    // No task reads/streams in idle, no human controls, no operator writes.
    expect(server.paths()).not.toContain("/api/local/approvals");
    expect(server.paths().filter((path) => path.startsWith("/api/local/tasks/")).length).toBe(0);
    expect(observeSources().length).toBe(0);
    assertNoHumanControls();
    assertNoOperatorWrites(server);
  });

  it("empty: no tasks at all keeps an honest idle stage and an empty sidebar", async () => {
    const { server } = await mount("empty");
    await waitFor(() => expect(document.querySelector('[data-lf-idle="true"]')).toBeTruthy(), { timeout: 4_000 });
    await waitFor(() => expect(document.querySelector("[data-lf-ops-empty]")).toBeTruthy(), { timeout: 4_000 });
    expect(textOf("[data-lf-ops-empty]")).toContain("当前没有 AI 任务");
    expect(textOf("[data-lf-ops-empty]")).toContain("等待 AI 客户端通过 MCP 接入本机");
    expect(document.querySelectorAll("[data-lf-ops-recent-task]").length).toBe(0);
    expect(document.querySelector("[data-lf-window]")).toBeNull();
    expect(textOf("[data-lf-stage-sub]")).toBe("空闲 · 等待 AI 任务");
    assertNoHumanControls();
    assertNoOperatorWrites(server);
  });

  it("A multi: one main stage, a 3-card live strip, Run facts/tail and no human controls", async () => {
    const { server, now } = await mount("multi");
    await waitFor(() => expect(document.querySelector('[data-lf-desktop="true"]')).toBeTruthy(), { timeout: 4_000 });
    await waitFor(() => expect(document.querySelectorAll("[data-lf-live-card]").length).toBe(3), { timeout: 4_000 });
    await waitFor(() => expect(attrOf("[data-lf-ops]", "data-lf-ops-task")).toBe("task-demo"), { timeout: 4_000 });

    // Topbar global status and the one rail destination.
    await waitFor(() => expect(textOf("[data-lf-live-chip]")).toContain("4 个任务运行中"), { timeout: 4_000 });
    expect(attrOf("[data-lf-live-chip]", "data-lf-live-tone")).toBe("operating");
    // Shell: three rail destinations (工作台 / 操作档案 / 设置) and the task title on the home thread
    // under the overlay; the overlay itself carries no second rail or topbar.
    expect(document.querySelectorAll("[data-lf-rail] [aria-current='page']").length).toBe(1);
    expect(attrOf("[data-lf-rail] [aria-current='page']", "data-lf-rail-btn")).toBe("home");
    expect(document.querySelectorAll("[aria-current='page']").length).toBe(1);
    const railText = textOf("[data-lf-rail]");
    for (const label of ["工作台", "操作档案", "设置"]) expect(railText).toContain(label);
    expect(textOf("[data-lf-thread-title]")).toContain("修复 checkout 布局");
    expect(document.querySelector("[data-lf-overlay] [data-lf-topbar]")).toBeNull();

    await feedMainTail(RUN_TAIL_LIVE, false, now);
    await waitFor(() => expect(textOf("[data-lf-run-tail]")).toContain("等待跳转 /checkout/success"), { timeout: 4_000 });

    // Sidebar (A): current task, 5 standard steps, 3 recent calls, no-action footer.
    expect(attrOf("[data-lf-ops]", "data-lf-ops-state")).toBe("multi");
    const opsText = textOf("[data-lf-ops]");
    for (const needle of ["AI 操作", "全自动", "当前任务", "修复 checkout 布局", "步骤 3 / 5", "最近调用", "AI 自动执行 · 操作员仅观察 · 当前无需操作"]) {
      expect(opsText, `A sidebar ${needle}`).toContain(needle);
    }
    const steps = [...document.querySelectorAll("[data-lf-plan] [data-lf-step]")];
    expect(steps.length).toBe(5);
    expect(steps.map((el) => el.getAttribute("data-lf-step-state"))).toEqual(["done", "done", "active", "pending", "pending"]);
    for (const plan of MAIN_PLAN) expect(steps.map((el) => (el.textContent ?? "").trim()).some((text) => text.includes(plan))).toBe(true);
    expect(document.querySelectorAll("[data-lf-recent-call]").length).toBe(3);
    expect(textOf("[data-lf-ops-recent-calls]")).toContain("files.write");
    expect(textOf("[data-lf-ops-recent-calls]")).toContain("已完成");

    // Stage + live strip: 3 other running tasks in order, honest wait for a browser-only task.
    expect(attrOf("[data-lf-stage]", "data-lf-stage-mode")).toBe("multi");
    expect(textOf("[data-lf-stagebar]")).toContain("操作显示");
    expect(textOf("[data-lf-stage-sub]")).toBe("多任务 · 主舞台显示当前活跃任务");
    for (const needle of ["直播条", "其他 3 个任务", "点击任务切换并固定 · 恢复跟随在舞台栏"]) {
      expect(textOf("[data-lf-live-strip]"), `live strip ${needle}`).toContain(needle);
    }
    expect([...document.querySelectorAll("[data-lf-live-card]")].map((el) => el.getAttribute("data-lf-live-task"))).toEqual(["task-auto", "task-verify", "task-release"]);
    const autoCard = textOf('[data-lf-live-task="task-auto"]');
    for (const needle of ["运行中", "自动巡检测试", "runs.exec", "npm run test:unit", "等待最新输出"]) expect(autoCard, `auto card ${needle}`).toContain(needle);
    expect(autoCard).toMatch(/运行中\s*\d\d:\d\d/);
    const verifyCard = textOf('[data-lf-live-task="task-verify"]');
    for (const needle of ["运行中", "核对 checkout 页面", "browser.eval", "填写卡号", "等待最新输出"]) expect(verifyCard, `verify card ${needle}`).toContain(needle);
    const releaseCard = textOf('[data-lf-live-task="task-release"]');
    for (const needle of ["运行中", "发布前校验", "runs.exec", "npm run verify:release", "等待最新输出"]) expect(releaseCard, `release card ${needle}`).toContain(needle);

    // Main Run window: title, read-only pill, command, facts, action, observed tail, footer + Runs link.
    expect(document.querySelector('[data-lf-main-window="runs"]')).toBeTruthy();
    const title = textOf("[data-lf-window-title]");
    expect(title).toContain("运行 #5");
    expect(title).toContain("修复 checkout 布局");
    expect(attrOf("[data-lf-main-window='runs']", "data-lf-failure")).toBeNull();
    const mainText = textOf('[data-lf-main-window="runs"]');
    for (const needle of [
      "只读观察", "运行中", "npm run test:e2e -- --grep checkout", "开始", "首行输出", "0.4s", "已输出", "已通过", "2 / 3",
      "AI 正在执行：", "端到端测试", "runs.exec", "输出持续写入", "Running 3 tests using 1 worker", "✓ 打开结算页 (2.1s)",
      "✓ 填写卡号 (1.4s)", "提交订单 ...", "等待跳转 /checkout/success…", "最近 80 行 / 16 KiB；Runs 只保留运行元数据", "在 Runs 中查看记录"
    ]) {
      expect(mainText, `A Run window ${needle}`).toContain(needle);
    }

    // Task Dock: Run + window overview only (the main task used files.* and runs.*).
    expect(attrOf("[data-lf-dock]", "data-lf-dock-mode")).toBe("task");
    expect([...document.querySelectorAll("[data-lf-dock-btn]")].map((el) => el.getAttribute("data-lf-dock-btn"))).toEqual(["run", "mission"]);
    expect(attrOf('[data-lf-dock-btn="run"]', "aria-pressed")).toBe("true");

    assertNoHumanControls();
    assertNoOperatorWrites(server);
  });

  it("A live strip: session-filtered tails from observe streams, never a stream for a browser-only task", async () => {
    const { server } = await mount("multi");
    await waitFor(() => expect(document.querySelectorAll("[data-lf-live-card]").length).toBe(3), { timeout: 4_000 });
    await waitFor(() => expect(attrOf("[data-lf-ops]", "data-lf-ops-task")).toBe("task-demo"), { timeout: 4_000 });

    // Sessions arrive over /events (rather than in the summary, which is counts-only).
    act(() => {
      emitDevice("task.session", { task_id: "task-auto", session_id: "run:run-auto-1", kind: "run", tool: "runs.exec", state: "open", target: "run-auto-1", call: "tr-a2", started_at_ms: Date.now() - 7_000 });
      emitDevice("task.session", { task_id: "task-release", session_id: "run:run-release-1", kind: "run", tool: "runs.exec", state: "open", target: "run-release-1", call: "tr-p2", started_at_ms: Date.now() - 2_000 });
    });
    await waitFor(() => expect(observeSourceFor("task-auto")).toBeTruthy(), { timeout: 4_000 });
    await waitFor(() => expect(observeSourceFor("task-release")).toBeTruthy(), { timeout: 4_000 });

    // Bounded C1b: main + auto + release = 3 streams; verify is browser-only, so no stream for it.
    expect(observeSources().length).toBeLessThanOrEqual(4);
    expect(observeSourceFor("task-verify")).toBeUndefined();

    const at = Date.now();
    act(() => {
      observeSourceFor("task-auto")!.emit("observe.frame", runFrame("task-auto", "run:run-auto-1", "tr-a2", "running", "running", AUTO_TAIL, at));
      observeSourceFor("task-release")!.emit("observe.frame", runFrame("task-release", "run:run-release-1", "tr-p2", "running", "running", RELEASE_TAIL, at));
    });
    await waitFor(() => expect(textOf('[data-lf-live-tail="task-auto"]')).toContain(AUTO_TAIL), { timeout: 4_000 });
    await waitFor(() => expect(textOf('[data-lf-live-tail="task-release"]')).toContain(RELEASE_TAIL), { timeout: 4_000 });
    expect(textOf('[data-lf-live-task="task-verify"]')).toContain("等待最新输出");

    assertNoHumanControls();
    assertNoOperatorWrites(server);
  });

  it("follow/pin: clicking a live card pins it, Esc and 恢复跟随 restore follow (never pause), and the picker pins too", async () => {
    const { server } = await mount("multi");
    await waitFor(() => expect(document.querySelectorAll("[data-lf-live-card]").length).toBe(3), { timeout: 4_000 });
    await waitFor(() => expect(attrOf("[data-lf-ops]", "data-lf-ops-task")).toBe("task-demo"), { timeout: 4_000 });

    expect(attrOf("[data-lf-follow]", "aria-checked")).toBe("true");
    expect(attrOf("[data-lf-follow]", "data-lf-follow-state")).toBe("on");
    expect(document.querySelector("[data-lf-follow-on]")).toBeNull();
    expect(textOf("[data-lf-stagebar]")).toContain("跟随 AI");
    expect(textOf("[data-lf-stagebar]")).toContain("已开启");

    // Clicking a live-strip card switches the main stage, pins it (follow off) and shows 恢复跟随.
    fireEvent.click(document.querySelector('[data-lf-live-task="task-auto"]')!);
    await waitFor(() => expect(attrOf("[data-lf-ops]", "data-lf-ops-task")).toBe("task-auto"), { timeout: 4_000 });
    expect(attrOf("[data-lf-follow]", "aria-checked")).toBe("false");
    expect(attrOf("[data-lf-follow]", "data-lf-follow-state")).toBe("off");
    await waitFor(() => expect(document.querySelector('[data-lf-follow-on="true"]')).toBeTruthy(), { timeout: 4_000 });
    const pinnedStage = textOf("[data-lf-stagebar]");
    expect(pinnedStage).toContain("固定 · 自动巡检测试");
    expect(pinnedStage).toContain("恢复跟随");
    expect(attrOf("[data-lf-ops]", "data-lf-ops-state")).toBe("multi");

    // Esc restores follow when the stage is fixed; it never pauses the AI.
    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() => expect(attrOf("[data-lf-follow]", "aria-checked")).toBe("true"), { timeout: 4_000 });
    expect(document.querySelector("[data-lf-follow-on='true']")).toBeNull();
    expect(textOf("[data-lf-stagebar]")).not.toContain("固定 ·");
    assertNoOperatorWrites(server);

    // Picking a recent task on the home thread pins it client-side (no server write); reopening
    // the legacy debug view shows the stage fixed on the picked task.
    fireEvent.click(document.querySelector("[data-lf-overlay-close]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-overlay]")).toBeNull(), { timeout: 4_000 });
    fireEvent.click(document.querySelector('[data-lf-recent-task="task-demo"]')!);
    await waitFor(() => expect(attrOf("[data-lf-thread]", "data-lf-thread-task")).toBe("task-demo"), { timeout: 4_000 });
    await openLegacyView();
    await waitFor(() => expect(attrOf("[data-lf-ops]", "data-lf-ops-task")).toBe("task-demo"), { timeout: 4_000 });
    expect(attrOf("[data-lf-follow]", "aria-checked")).toBe("false");
    expect(textOf("[data-lf-stagebar]")).toContain("固定 · 修复 checkout 布局");

    // The follow switch resumes following; no task state is written.
    fireEvent.click(document.querySelector("[data-lf-follow]")!);
    await waitFor(() => expect(attrOf("[data-lf-follow]", "aria-checked")).toBe("true"), { timeout: 4_000 });
    expect(document.querySelector("[data-lf-follow-on='true']")).toBeNull();
    assertNoHumanControls();
    assertNoOperatorWrites(server);
  });

  it("B single: execution film, filters, run facts and film review with no human controls", async () => {
    const { server, now } = await mount("single");
    await waitFor(() => expect(document.querySelector('[data-lf-desktop="true"]')).toBeTruthy(), { timeout: 4_000 });
    await waitFor(() => expect(attrOf("[data-lf-ops]", "data-lf-ops-task")).toBe("task-demo"), { timeout: 4_000 });
    await waitFor(() => expect(textOf("[data-lf-live-chip]")).toContain("AI 正在操作"), { timeout: 4_000 });
    await feedMainTail(RUN_TAIL_LIVE, false, now);
    await waitFor(() => expect(textOf("[data-lf-run-tail]")).toContain("等待跳转 /checkout/success"), { timeout: 4_000 });

    expect(attrOf("[data-lf-ops]", "data-lf-ops-state")).toBe("single");
    expect(attrOf("[data-lf-stage]", "data-lf-stage-mode")).toBe("single");
    expect(textOf("[data-lf-stage-sub]")).toBe("单任务 · 主舞台显示当前运行");
    expect(document.querySelectorAll("[data-lf-live-strip]").length).toBe(0);

    // Sidebar (B): quota, step counter, call filters, the 6-card feed and the compact plan.
    const opsText = textOf("[data-lf-ops]");
    for (const needle of ["AI 操作", "全自动", "修复 checkout 布局", "任务会话 5 / 128", "步骤 3 / 5", "AI 计划"]) {
      expect(opsText, `B sidebar ${needle}`).toContain(needle);
    }
    const filters = [...document.querySelectorAll("[data-lf-ops-filter]")].map((el) => ({
      key: el.getAttribute("data-lf-ops-filter"),
      text: (el.textContent ?? "").replace(/\s+/g, "")
    }));
    expect(filters.map((row) => row.key)).toEqual(["all", "files", "runs"]);
    expect(filters.map((row) => row.text)).toEqual(["调用6", "文件5", "运行1"]);
    expect(document.querySelectorAll("[data-lf-ops-calls] [data-lf-call]").length).toBe(6);
    expect(textOf("[data-lf-ops-feed-note]")).toContain("另 4 次已完成运行已收进执行胶片");

    // Execution film: 5 runs (#1..#5), newest last; clicking #1 reviews its record in the main window.
    const filmItems = [...document.querySelectorAll("[data-lf-film-item]")];
    expect(filmItems.map((el) => el.getAttribute("data-lf-film-run"))).toEqual(["run-1", "run-2", "run-3", "run-4", "run-5"]);
    expect(attrOf('[data-lf-film-run="run-5"]', "data-lf-film-current")).toBe("true");
    const mainBefore = textOf('[data-lf-main-window="runs"]');
    for (const needle of ["运行 #5", "只读观察", "运行中", "已通过", "2 / 3", "首行输出", "0.4s", "退出码", "尚未退出", "心跳", "已收", "流式输出", "已贴底", "stdout · stderr"]) {
      expect(mainBefore, `B Run window ${needle}`).toContain(needle);
    }
    // The next 1s clock tick turns the fresh keep-alive into a normal heartbeat.
    await waitFor(() => expect(textOf('[data-lf-main-window="runs"]')).toContain("正常"), { timeout: 3_000 });
    fireEvent.click(document.querySelector('[data-lf-film-run="run-1"]')!);
    await waitFor(() => expect(textOf("[data-lf-window-title]")).toContain("运行 #1"), { timeout: 4_000 });
    await waitFor(() => expect(textOf('[data-lf-main-window="runs"]')).toContain("退出码"), { timeout: 4_000 });
    const run1 = textOf('[data-lf-main-window="runs"]');
    for (const needle of ["git status --short", "完成", "退出码", "0.1s", "无观察尾部（Runs 只保留运行元数据）", "在 Runs 中查看记录"]) {
      expect(run1, `run #1 record ${needle}`).toContain(needle);
    }
    expect(attrOf('[data-lf-film-run="run-1"]', "data-lf-film-current")).toBe("true");

    // Filters narrow the feed without inventing calls.
    fireEvent.click(document.querySelector('[data-lf-ops-filter="runs"]')!);
    await waitFor(() => expect(document.querySelectorAll("[data-lf-ops-calls] [data-lf-call]").length).toBe(1), { timeout: 4_000 });
    fireEvent.click(document.querySelector('[data-lf-ops-filter="files"]')!);
    await waitFor(() => expect(document.querySelectorAll("[data-lf-ops-calls] [data-lf-call]").length).toBe(5), { timeout: 4_000 });
    fireEvent.click(document.querySelector('[data-lf-ops-filter="all"]')!);
    await waitFor(() => expect(document.querySelectorAll("[data-lf-ops-calls] [data-lf-call]").length).toBe(6), { timeout: 4_000 });

    // Dock: only Run + overview; the task has no browser/terminal window.
    expect([...document.querySelectorAll("[data-lf-dock-btn]")].map((el) => el.getAttribute("data-lf-dock-btn"))).toEqual(["run", "mission"]);

    assertNoHumanControls();
    assertNoOperatorWrites(server);
  });

  it("failure: a failed run keeps the task running, shows exit 1, the error tail and 含失败 1", async () => {
    const { server, now } = await mount("failure");
    await waitFor(() => expect(document.querySelector('[data-lf-desktop="true"]')).toBeTruthy(), { timeout: 4_000 });
    await waitFor(() => expect(attrOf("[data-lf-ops]", "data-lf-ops-task")).toBe("task-demo"), { timeout: 4_000 });
    await feedMainTail(RUN_TAIL_FAIL, true, now);
    await waitFor(() => expect(document.querySelector('[data-lf-main-window="runs"][data-lf-failure="true"]')).toBeTruthy(), { timeout: 4_000 });
    await waitFor(() => expect(textOf('[data-lf-main-window="runs"]')).toContain("退出码 1"), { timeout: 4_000 });
    await waitFor(() => expect(textOf("[data-lf-run-tail]")).toContain("Error: expected URL /checkout/success"), { timeout: 4_000 });
    await waitFor(() => expect(textOf("[data-lf-live-chip]")).toContain("有失败步骤"), { timeout: 4_000 });

    expect(attrOf("[data-lf-live-chip]", "data-lf-live-tone")).toBe("warn");
    expect(attrOf("[data-lf-ops]", "data-lf-ops-state")).toBe("failure");
    const opsText = textOf("[data-lf-ops]");
    for (const needle of ["含失败 1", "修复 checkout 布局", "运行中", "含失败", "步骤 2 / 5 完成", "第 3 步失败", "历史运行", "npm run build", "npm run lint"]) {
      expect(opsText, `failure sidebar ${needle}`).toContain(needle);
    }
    expect([...document.querySelectorAll("[data-lf-ops] [data-lf-step]")].map((el) => el.getAttribute("data-lf-step-state"))).toEqual([
      "done", "done", "failed", "pending", "pending"
    ]);
    const mainText = textOf('[data-lf-main-window="runs"]');
    for (const needle of [
      "只读观察", "失败 · 退出码 1", "npm run test:e2e -- --grep checkout", "退出于", "断言", "实际停留", "/checkout?step=payment",
      "Error: expected URL /checkout/success", "✗ 提交订单 (3.2s)", "Runs 只保留运行元数据", "在 Runs 中查看记录", "操作员无需在此页操作"
    ]) {
      expect(mainText, `failure Run window ${needle}`).toContain(needle);
    }
    expect(document.querySelector("[data-lf-failure-summary]")).toBeTruthy();
    expect([...document.querySelectorAll("[data-lf-dock-btn]")].map((el) => el.getAttribute("data-lf-dock-btn"))).toEqual(["run", "mission"]);
    assertNoHumanControls();
    assertNoOperatorWrites(server);
  });

  it("disconnect: keeps the last-known frame frozen with no green state and recovers on reconnect", async () => {
    const { server, now } = await mount("multi");
    await waitFor(() => expect(document.querySelectorAll("[data-lf-live-card]").length).toBe(3), { timeout: 4_000 });
    await waitFor(() => expect(attrOf("[data-lf-ops]", "data-lf-ops-task")).toBe("task-demo"), { timeout: 4_000 });
    await feedMainTail(RUN_TAIL_LIVE, false, now);
    await waitFor(() => expect(textOf("[data-lf-run-tail]")).toContain("等待跳转 /checkout/success"), { timeout: 4_000 });

    act(() => {
      eventsSource()!.fail();
    });
    await waitFor(() => expect(textOf("[data-lf-live-chip]")).toContain("实时连接中断 · 正在重连"), { timeout: 4_000 });
    expect(attrOf("[data-lf-live-chip]", "data-lf-live-tone")).toBe("stale");
    await waitFor(() => expect(document.querySelector('[data-lf-disconnect="true"]')).toBeTruthy(), { timeout: 4_000 });
    const banner = textOf('[data-lf-disconnect="true"]');
    for (const needle of ["实时连接中断 · 正在重连", "最后更新", "最后已知 4 个任务运行中", "自动重连 · 无需操作"]) {
      expect(banner, `disconnect banner ${needle}`).toContain(needle);
    }
    expect(attrOf("[data-lf-ops]", "data-lf-ops-state")).toBe("disconnect");
    const opsText = textOf("[data-lf-ops]");
    for (const needle of ["已断开", "修复 checkout 布局", "运行中", "实时连接中断", "步骤 2 / 5 完成（最后已知）", "历史运行"]) {
      expect(opsText, `disconnect sidebar ${needle}`).toContain(needle);
    }
    const mainText = textOf('[data-lf-main-window="runs"]');
    for (const needle of ["最后状态 · 运行中", "开始", "计时停于", "最后画面 · 非实时", "最后画面取自断线前最后一条实时事件，只读保留；连上后自动回到实时", "查看历史运行记录"]) {
      expect(mainText, `disconnect Run window ${needle}`).toContain(needle);
    }
    // Sidebar 停于 and Run 计时停于 name the same frozen elapsed.
    const opsStop = /停于 (\d\d:\d\d)/.exec(opsText);
    const mainStop = /计时停于 (\d\d:\d\d)/.exec(mainText);
    expect(opsStop?.[1]).toMatch(/^00:\d\d$/);
    expect(mainStop?.[1]).toBe(opsStop?.[1]);
    // No green dot/live caption in the stage while disconnected.
    expect(document.querySelectorAll("[data-lf-live-strip] .dx-dot-ok, [data-lf-stage-surface] .dx-dot-ok, [data-lf-main-window='runs'] .dx-dot-ok").length).toBe(0);
    expect(textOf("[data-lf-stage]")).not.toContain("直播中");
    for (const card of [...document.querySelectorAll("[data-lf-live-card]")]) {
      expect(card.textContent ?? "").toContain("最后已知");
    }
    // Frozen: the last-known timer/frame texts do not move while the feed is down.
    const frozenBefore = [textOf("[data-lf-stagebar]"), textOf("[data-lf-ops]"), textOf('[data-lf-main-window="runs"]')];
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 1_200));
    });
    const frozenAfter = [textOf("[data-lf-stagebar]"), textOf("[data-lf-ops]"), textOf('[data-lf-main-window="runs"]')];
    expect(frozenAfter).toEqual(frozenBefore);
    // The follow switch is frozen, not actionable.
    expect(attrOf("[data-lf-follow]", "aria-disabled")).toBe("true");
    expect(attrOf("[data-lf-follow]", "aria-checked")).toBe("true");
    assertNoHumanControls();
    assertNoOperatorWrites(server);

    // Reconnect: the feed recovers and the four running tasks are live again.
    act(() => {
      eventsSource()!.emit("snapshot", { lines: [], running: [] });
    });
    await waitFor(() => expect(textOf("[data-lf-live-chip]")).toContain("4 个任务运行中"), { timeout: 6_000 });
    await waitFor(() => expect(document.querySelector('[data-lf-disconnect="true"]')).toBeNull(), { timeout: 4_000 });
    expect(textOf("[data-lf-live-chip]")).not.toContain("实时连接中断");
    expect(textOf("[data-lf-live-strip]")).toContain("运行中");
    assertNoOperatorWrites(server);
  });

  it("windows: task windows switch from the stage tabs and Dock, close/minimize, and 窗口总览 lists them", async () => {
    const { server } = await mount("windows");
    await waitFor(() => expect(attrOf("[data-lf-ops]", "data-lf-ops-task")).toBe("task-demo"), { timeout: 4_000 });
    await waitFor(() => expect(document.querySelector('[data-lf-window-tab="browser"]')).toBeTruthy(), { timeout: 4_000 });
    expect([...document.querySelectorAll("[data-lf-window-tab]")].map((el) => el.getAttribute("data-lf-window-tab"))).toEqual(["runs", "browser", "terminal"]);
    expect([...document.querySelectorAll("[data-lf-dock-btn]")].map((el) => el.getAttribute("data-lf-dock-btn"))).toEqual(["run", "browser", "terminal", "mission"]);

    // Stage tabs switch the main window; only the view changes.
    fireEvent.click(document.querySelector('[data-lf-window-tab="browser"]')!);
    await waitFor(() => expect(attrOf("[data-lf-main-window]", "data-lf-main-window")).toBe("browser"), { timeout: 4_000 });
    expect(textOf("[data-lf-window-title]")).toContain("浏览器会话");
    fireEvent.click(document.querySelector('[data-lf-window-tab="terminal"]')!);
    await waitFor(() => expect(attrOf("[data-lf-main-window]", "data-lf-main-window")).toBe("terminal"), { timeout: 4_000 });
    expect(textOf("[data-lf-window-title]")).toContain("终端会话");

    // Closing hides the window (view-only); the Dock reopens it.
    fireEvent.click(document.querySelector("[data-lf-window-close]")!);
    await waitFor(() => expect(document.querySelector('[data-lf-window-hidden="true"]')).toBeTruthy(), { timeout: 4_000 });
    expect(attrOf("[data-lf-main-window]", "data-lf-main-window")).toBe("terminal");
    fireEvent.click(document.querySelector('[data-lf-dock-btn="terminal"]')!);
    await waitFor(() => expect(document.querySelector('[data-lf-main-window="terminal"][data-lf-window-visible="true"]')).toBeTruthy(), { timeout: 4_000 });

    // Minimizing hides it too; Dock reopens.
    fireEvent.click(document.querySelector("[data-lf-window-min]")!);
    await waitFor(() => expect(document.querySelector('[data-lf-window-hidden="true"]')).toBeTruthy(), { timeout: 4_000 });
    fireEvent.click(document.querySelector('[data-lf-dock-btn="terminal"]')!);
    await waitFor(() => expect(document.querySelector('[data-lf-main-window="terminal"][data-lf-window-visible="true"]')).toBeTruthy(), { timeout: 4_000 });

    // 窗口总览 lists the task windows; clicking one switches the main window and closes the overlay.
    fireEvent.click(document.querySelector('[data-lf-dock-btn="mission"]')!);
    await waitFor(() => expect(document.querySelector("[data-lf-overview]")).toBeTruthy(), { timeout: 4_000 });
    expect([...document.querySelectorAll("[data-lf-overview-card]")].map((el) => el.getAttribute("data-lf-overview-card"))).toEqual(["runs", "browser", "terminal"]);
    fireEvent.click(document.querySelector('[data-lf-overview-card="runs"]')!);
    await waitFor(() => expect(attrOf("[data-lf-main-window]", "data-lf-main-window")).toBe("runs"), { timeout: 4_000 });
    expect(document.querySelector("[data-lf-overview]")).toBeNull();

    // Esc closes 窗口总览 first and leaves follow on; it never pauses, takes over or changes the task.
    fireEvent.click(document.querySelector('[data-lf-dock-btn="mission"]')!);
    await waitFor(() => expect(document.querySelector("[data-lf-overview]")).toBeTruthy(), { timeout: 4_000 });
    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() => expect(document.querySelector("[data-lf-overview]")).toBeNull(), { timeout: 4_000 });
    expect(attrOf("[data-lf-follow]", "aria-checked")).toBe("true");
    expect(attrOf("[data-lf-ops]", "data-lf-ops-task")).toBe("task-demo");

    assertNoHumanControls();
    assertNoOperatorWrites(server);
  });

  it("defaults to English and switches 中/EN both ways, persisting the choice (idle)", async () => {
    resetLocaleForTest("en");
    await mount("empty");
    await waitFor(() => expect(textOf('[data-lf-idle="true"]')).toContain("Waiting for AI operations"), { timeout: 4_000 });
    expect(textOf("[data-lf-ops]")).toContain("No AI task");
    expect(attrOf('[data-lf-locale="en"]', "aria-pressed")).toBe("true");
    expect(document.body.textContent ?? "").toContain("Operation display");
    fireEvent.click(document.querySelector('[data-lf-locale="zh"]')!);
    await waitFor(() => expect(textOf('[data-lf-idle="true"]')).toContain("等待 AI 操作"), { timeout: 4_000 });
    expect(textOf("[data-lf-ops]")).toContain("当前没有 AI 任务");
    expect(window.localStorage.getItem(LOCALE_STORAGE_KEY)).toBe("zh");
    fireEvent.click(document.querySelector('[data-lf-locale="en"]')!);
    await waitFor(() => expect(textOf('[data-lf-idle="true"]')).toContain("Waiting for AI operations"), { timeout: 4_000 });
    expect(window.localStorage.getItem(LOCALE_STORAGE_KEY)).toBe("en");
  });

  it("renders the active desktop in English and re-renders in Chinese after the switch", async () => {
    resetLocaleForTest("en");
    await mount("multi");
    await waitFor(() => expect(document.querySelectorAll("[data-lf-live-card]").length).toBe(3), { timeout: 4_000 });
    await waitFor(() => expect(textOf("[data-lf-live-chip]")).toContain("4 tasks running"), { timeout: 4_000 });
    expect(attrOf('[data-lf-locale="en"]', "aria-pressed")).toBe("true");
    const enOps = textOf("[data-lf-ops]");
    for (const needle of ["AI Ops", "Automatic", "Current task", "Recent calls", "AI runs automatically · Operator observes only · No action needed"]) {
      expect(enOps, `EN ops ${needle}`).toContain(needle);
    }
    const enStage = textOf("[data-lf-stage]");
    for (const needle of ["Operation display", "Multi-task · main stage shows the active task", "Follow AI", "On", "Live strip", "3 other tasks", "Waiting for latest output"]) {
      expect(enStage, `EN stage ${needle}`).toContain(needle);
    }
    expect(textOf("[data-lf-topbar]").replace(/中文|修复 checkout 布局/g, "")).not.toMatch(/[\u4e00-\u9fff]/);

    fireEvent.click(document.querySelector('[data-lf-locale="zh"]')!);
    await waitFor(() => expect(textOf("[data-lf-live-chip]")).toContain("4 个任务运行中"), { timeout: 4_000 });
    expect(textOf("[data-lf-ops]")).toContain("AI 操作");
    expect(textOf("[data-lf-stagebar]")).toContain("操作显示");
    expect(textOf("[data-lf-stagebar]")).toContain("跟随 AI");
    assertNoHumanControls();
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
