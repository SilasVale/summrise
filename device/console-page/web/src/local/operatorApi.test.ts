import { describe, expect, it, vi } from "vitest";
import {
  AI_ACTION_TIMEOUT_MS,
  AI_READ_TIMEOUT_MS,
  cancelCall,
  clearTestTasks,
  decideApproval,
  endTask,
  getApprovalPolicy,
  getTask,
  handback,
  listApprovals,
  listTasks,
  operatorSnapshot,
  pause,
  setApprovalPolicy,
  takeover
} from "./operatorApi";

type Reply = { status?: number; body?: unknown; headers?: Record<string, string>; hang?: boolean };

function server(reply: Reply) {
  const calls: { url: string; init: RequestInit }[] = [];
  const fetchFn = vi.fn(async (url: string, init: RequestInit = {}) => {
    calls.push({ url, init });
    if (reply.hang) {
      return await new Promise<Response>((_, reject) => {
        init.signal?.addEventListener("abort", () => reject(Object.assign(new Error("aborted"), { name: "AbortError" })));
      });
    }
    const status = reply.status ?? 200;
    const body = reply.body === undefined ? null : reply.body;
    const headers = new Map(Object.entries(reply.headers ?? {}).map(([key, value]) => [key.toLowerCase(), value]));
    return {
      ok: status >= 200 && status < 300,
      status,
      statusText: "",
      headers: { get: (name: string) => headers.get(name.toLowerCase()) ?? null },
      text: async () => (typeof body === "string" ? body : JSON.stringify(body)),
      json: async () => body
    } as unknown as Response;
  });
  return { fetchFn, calls };
}

describe("operatorApi: task reads (7 s bound, exact same-origin URLs)", () => {
  it("lists tasks from GET /api/local/tasks and sorts newest first", async () => {
    const { fetchFn, calls } = server({ body: { tasks: [{ task_id: "task-1", title: "older", updated_at_ms: 10 }, { task_id: "task-2", title: "newer", updated_at_ms: 20, plan: [{ title: "step" }] }] } });
    const result = await listTasks(fetchFn);
    expect(calls[0]!.url).toBe("/api/local/tasks?limit=64");
    expect(calls[0]!.init.method).toBe("GET");
    expect(calls[0]!.init.body).toBeUndefined();
    expect(result.kind).toBe("ok");
    if (result.kind === "ok") expect(result.value.map((task) => task.id)).toEqual(["task-2", "task-1"]);
  });

  it("reads one task document by encoded id and rejects a malformed 200", async () => {
    const ok = server({ body: { task: { task_id: "task/a b", title: "T" }, calls: [{ trace: "tr-1", tool: "browser.open", state: "running" }] } });
    const result = await getTask("task/a b", ok.fetchFn);
    expect(ok.calls[0]!.url).toBe("/api/local/tasks/task%2Fa%20b");
    expect(result.kind).toBe("ok");
    if (result.kind === "ok") expect(result.value.calls.map((call) => call.trace)).toEqual(["tr-1"]);

    const malformed = server({ body: { nope: true } });
    const failed = await getTask("task-1", malformed.fetchFn);
    expect(failed).toMatchObject({ kind: "failed", code: "http_error", status: 200 });
  });

  it("surfaces a 404 as not_available and never throws", async () => {
    const { fetchFn } = server({ status: 404, body: { error: "not_found", message: "no route" } });
    const result = await listTasks(fetchFn);
    expect(result).toMatchObject({ kind: "failed", code: "not_available", status: 404, serverCode: "not_found" });
  });

  it("turns a hanging read into a timeout failure bounded by the read budget", async () => {
    vi.useFakeTimers();
    try {
      const { fetchFn } = server({ hang: true });
      const pending = listTasks(fetchFn);
      await vi.advanceTimersByTimeAsync(AI_READ_TIMEOUT_MS + 10);
      const result = await pending;
      expect(result).toMatchObject({ kind: "failed", code: "timeout", status: 0 });
    } finally {
      vi.useRealTimers();
    }
  });

  it("maps a rejected fetch to a network failure", async () => {
    const fetchFn = vi.fn(async () => {
      throw new TypeError("Failed to fetch");
    });
    const result = await listTasks(fetchFn as never);
    expect(result).toMatchObject({ kind: "failed", code: "network", status: 0, retryAfterMs: null });
  });
});

describe("operatorApi: approvals and policy", () => {
  it("lists approvals with an optional encoded task_id and parses pending/recent/limits", async () => {
    const { fetchFn, calls } = server({
      body: {
        pending: [{ approval_id: "apr_1", task_id: "task 1", tool: "runs.exec", args_summary: "cmd=ls", state: "pending", expires_at_ms: 1_000 }],
        recent: [{ approval_id: "apr_0", state: "denied", decision: "deny" }],
        limits: { max_pending: 32, max_pending_per_holder: 4, max_pending_per_task: 4, ttl_max_ms: 60_000 },
        revision: 5
      }
    });
    const result = await listApprovals("task 1", fetchFn);
    expect(calls[0]!.url).toBe("/api/local/approvals?task_id=task%201");
    expect(result.kind).toBe("ok");
    if (result.kind === "ok") {
      expect(result.value.pending[0]).toMatchObject({ approvalId: "apr_1", tool: "runs.exec", argsSummary: "cmd=ls" });
      expect(result.value.recent[0]!.state).toBe("denied");
      expect(result.value.limits.maxPending).toBe(32);
    }
    const plain = server({ body: { pending: [], recent: [] } });
    await listApprovals(undefined, plain.fetchFn);
    expect(plain.calls[0]!.url).toBe("/api/local/approvals");
  });

  it("decides an approval once with the exact body and no credential header", async () => {
    const { fetchFn, calls } = server({ body: { approval_id: "apr_1", state: "allowed_once", decided_at_ms: 1_234, call: "tr-1", tool: "runs.exec", task_id: "task-1", session_id: null } });
    const result = await decideApproval("apr_1", "allow_once", fetchFn);
    expect(calls).toHaveLength(1);
    expect(calls[0]!.url).toBe("/api/local/approvals/apr_1/decision");
    expect(calls[0]!.init.method).toBe("POST");
    expect(JSON.parse(String(calls[0]!.init.body))).toEqual({ decision: "allow_once" });
    const headers = calls[0]!.init.headers as Record<string, string>;
    expect(Object.keys(headers).sort()).toEqual(["accept", "content-type"]);
    expect(JSON.stringify(headers)).not.toMatch(/authorization|cookie|token/i);
    expect(result).toMatchObject({ kind: "ok", value: { approvalId: "apr_1", state: "allowed_once", decidedAtMs: 1_234, call: "tr-1", tool: "runs.exec", taskId: "task-1" } });
  });

  it("maps 409 approval_not_pending (with state), 404 approval_unknown, 429 rate_limited and 503 audit_unavailable", async () => {
    const conflict = server({ status: 409, body: { error: { code: "approval_not_pending", message: "already decided" }, state: "denied" } });
    const first = await decideApproval("apr_1", "allow_once", conflict.fetchFn);
    expect(first).toMatchObject({ kind: "failed", code: "approval_not_pending", status: 409, state: "denied", reason: "already decided" });
    expect(conflict.calls).toHaveLength(1);

    const missing = server({ status: 404, body: { error: "approval_unknown", message: "gone" } });
    expect(await decideApproval("apr_x", "deny", missing.fetchFn)).toMatchObject({ kind: "failed", code: "approval_unknown", status: 404 });

    const limited = server({ status: 429, body: { error: "rate_limited" }, headers: { "Retry-After": "3" } });
    expect(await decideApproval("apr_1", "allow_once", limited.fetchFn)).toMatchObject({ kind: "failed", code: "rate_limited", retryAfterMs: 3_000 });

    const audit = server({ status: 503, body: { error: "audit_unavailable", message: "audit write failed" } });
    expect(await decideApproval("apr_1", "allow_once", audit.fetchFn)).toMatchObject({ kind: "failed", code: "audit_unavailable", status: 503 });
  });

  it("never auto-resends a decision on timeout or transport error", async () => {
    vi.useFakeTimers();
    try {
      const hanging = server({ hang: true });
      const pending = decideApproval("apr_1", "allow_once", hanging.fetchFn);
      await vi.advanceTimersByTimeAsync(AI_ACTION_TIMEOUT_MS + 10);
      expect(await pending).toMatchObject({ kind: "failed", code: "timeout" });
      expect(hanging.calls).toHaveLength(1);
      await vi.advanceTimersByTimeAsync(30_000);
      expect(hanging.calls).toHaveLength(1);
    } finally {
      vi.useRealTimers();
    }
    const failed = vi.fn(async () => {
      throw new Error("offline");
    });
    expect(await decideApproval("apr_1", "deny", failed as never)).toMatchObject({ kind: "failed", code: "network" });
    expect(failed).toHaveBeenCalledTimes(1);
  });

  it("reads and saves the policy with revision CAS and only the provided fields", async () => {
    const policy = { v: 1, revision: 3, updated_at_ms: 10, default: { ask_tools: ["runs.exec"], browser_actions: "allow" }, clients: { install: { label: "本机 AI" } }, limits: { max_pending: 32 } };
    const read = server({ body: policy });
    const got = await getApprovalPolicy(read.fetchFn);
    expect(read.calls[0]!.url).toBe("/api/local/approvals/policy");
    expect(got).toMatchObject({ kind: "ok", value: { revision: 3, default: { askTools: ["runs.exec"], browserActions: "allow" } } });

    const saved = server({ body: { ...policy, revision: 4 } });
    const result = await setApprovalPolicy({ ask_tools: ["terminal.write"], expected_revision: 3 }, saved.fetchFn);
    expect(saved.calls[0]!.init.method).toBe("POST");
    expect(JSON.parse(String(saved.calls[0]!.init.body))).toEqual({ ask_tools: ["terminal.write"], expected_revision: 3 });
    expect(result).toMatchObject({ kind: "ok", value: { revision: 4 } });

    const conflict = server({ status: 409, body: { error: { code: "policy_conflict", message: "stale revision" } } });
    expect(await setApprovalPolicy({ browser_actions: "ask", expected_revision: 3 }, conflict.fetchFn)).toMatchObject({ kind: "failed", code: "policy_conflict", status: 409 });
    const invalid = server({ status: 400, body: { error: { code: "invalid_policy", message: "read-only tool cannot ask" } } });
    expect(await setApprovalPolicy({ ask_tools: ["files.read"] }, invalid.fetchFn)).toMatchObject({ kind: "failed", code: "invalid_policy", status: 400 });
  });
});

describe("operatorApi: operator read and actions", () => {
  it("reads the operator snapshot", async () => {
    const { fetchFn, calls } = server({ body: { revision: 2, operator_paused: true, paused_tasks: [{ task_id: "task-1", paused_at_ms: 5 }], pending_approvals: 1, tasks: [{ task_id: "task-1", state: "running", held_by: "ai", paused: true }] } });
    const result = await operatorSnapshot(fetchFn);
    expect(calls[0]!.url).toBe("/api/local/operator");
    expect(result).toMatchObject({ kind: "ok", value: { revision: 2, operatorPaused: true, pendingApprovals: 1 } });
  });

  it("pauses all or one task with the exact bodies", async () => {
    const all = server({ body: { operator_paused: true, changed: true, revision: 4 } });
    expect(await pause("all", null, true, all.fetchFn)).toMatchObject({ kind: "ok", value: { operatorPaused: true, changed: true, revision: 4 } });
    expect(all.calls[0]!.url).toBe("/api/local/operator/pause");
    expect(JSON.parse(String(all.calls[0]!.init.body))).toEqual({ scope: "all", paused: true });

    const one = server({ body: { task_id: "task-1", paused: false, revision: 5 } });
    expect(await pause("task", "task-1", false, one.fetchFn)).toMatchObject({ kind: "ok", value: { taskId: "task-1", paused: false, revision: 5 } });
    expect(JSON.parse(String(one.calls[0]!.init.body))).toEqual({ scope: "task", task_id: "task-1", paused: false });
  });

  it("cancels one call by trace", async () => {
    const { fetchFn, calls } = server({ body: { trace: "tr-1", cancelled: true, state: "cancelled" } });
    const result = await cancelCall("tr-1", fetchFn);
    expect(calls[0]!.url).toBe("/api/local/operator/calls/tr-1/cancel");
    expect(JSON.parse(String(calls[0]!.init.body))).toEqual({});
    expect(result).toMatchObject({ kind: "ok", value: { trace: "tr-1", cancelled: true, state: "cancelled" } });
  });

  it("surfaces 409 calls_in_flight with the in-flight calls, then parses a successful takeover", async () => {
    const busy = server({ status: 409, body: { error: { code: "calls_in_flight", message: "calls still running" }, calls: [{ trace: "tr-7", tool: "runs.exec", session_id: "run-1", elapsed_ms: 240 }] } });
    const conflict = await takeover("task-1", undefined, busy.fetchFn);
    expect(busy.calls[0]!.url).toBe("/api/local/operator/tasks/task-1/takeover");
    expect(JSON.parse(String(busy.calls[0]!.init.body))).toEqual({});
    expect(conflict).toMatchObject({ kind: "failed", code: "calls_in_flight", status: 409 });
    if (conflict.kind === "failed") expect(conflict.calls).toEqual([{ trace: "tr-7", tool: "runs.exec", sessionId: "run-1", elapsedMs: 240 }]);

    const ok = server({ body: { task_id: "task-1", state: "handed_over", handover_id: "hnd_1", handed_over_at_ms: 9_000, sessions: [{ session_id: "term-1", kind: "terminal" }, { session_id: "browser:1", kind: "browser" }] } });
    const taken = await takeover("task-1", ["terminal:term-1"], ok.fetchFn);
    expect(JSON.parse(String(ok.calls[0]!.init.body))).toEqual({ sessions: ["terminal:term-1"] });
    expect(taken).toEqual({ kind: "ok", value: { taskId: "task-1", state: "handed_over", handoverId: "hnd_1", handedOverAtMs: 9_000, sessions: [{ sessionId: "term-1", kind: "terminal" }, { sessionId: "browser:1", kind: "browser" }] } });

    for (const code of ["handover_busy", "no_handover_sessions", "task_unknown", "task_ended"] as const) {
      const { fetchFn } = server({ status: 409, body: { error: { code, message: "no" } } });
      expect(await takeover("task-1", undefined, fetchFn)).toMatchObject({ kind: "failed", code });
    }
  });

  it("hands back and ends a task with the exact bodies and parses the outcome", async () => {
    const back = server({ body: { task_id: "task-1", state: "running", sessions: [{ session_id: "term-1", kind: "terminal" }] } });
    expect(await handback("task-1", undefined, back.fetchFn)).toEqual({ kind: "ok", value: { taskId: "task-1", state: "running", sessions: [{ sessionId: "term-1", kind: "terminal" }] } });
    expect(JSON.parse(String(back.calls[0]!.init.body))).toEqual({});
    const notBack = server({ status: 409, body: { error: { code: "task_not_handed_over" } } });
    expect(await handback("task-1", undefined, notBack.fetchFn)).toMatchObject({ kind: "failed", code: "task_not_handed_over" });

    const ended = server({ body: { task_id: "task-1", state: "completed", ended_at_ms: 12_000, reason: "done" } });
    const result = await endTask("task-1", "completed", "  done  ", ended.fetchFn);
    expect(ended.calls[0]!.url).toBe("/api/local/operator/tasks/task-1/end");
    expect(JSON.parse(String(ended.calls[0]!.init.body))).toEqual({ outcome: "completed", reason: "done" });
    expect(result).toEqual({ kind: "ok", value: { taskId: "task-1", state: "completed", endedAtMs: 12_000, reason: "done" } });

    const aborted = server({ body: {} });
    expect(await endTask("task-1", "aborted", undefined, aborted.fetchFn)).toMatchObject({ kind: "ok", value: { state: "aborted", reason: null } });
    expect(JSON.parse(String(aborted.calls[0]!.init.body))).toEqual({ outcome: "aborted" });
  });

  it("maps unknown server codes and bare statuses to closed codes", async () => {
    const unknownCode = server({ status: 500, body: { error: { code: "brand_new_code", message: "boom" } } });
    expect(await operatorSnapshot(unknownCode.fetchFn)).toMatchObject({ kind: "failed", code: "http_error", status: 500, serverCode: "brand_new_code", reason: "boom" });
    const bare429 = server({ status: 429, body: {} });
    expect(await operatorSnapshot(bare429.fetchFn)).toMatchObject({ kind: "failed", code: "rate_limited", status: 429 });
    const bare504 = server({ status: 504, body: null });
    expect(await operatorSnapshot(bare504.fetchFn)).toMatchObject({ kind: "failed", code: "timeout", status: 504 });
  });

  it("clears ended test tasks with the exact POST body, path, headers and parsed response", async () => {
    const { fetchFn, calls } = server({
      body: { v: 1, ok: true, cleared: 2, task_ids: ["task-release-probe", "task-r3-probe"], kept_running: 1, at_ms: 1_234 }
    });
    const result = await clearTestTasks(fetchFn);
    expect(calls).toHaveLength(1);
    expect(calls[0]!.url).toBe("/api/local/operator/tasks/clear-tests");
    expect(calls[0]!.init.method).toBe("POST");
    expect(JSON.parse(String(calls[0]!.init.body))).toEqual({});
    const headers = calls[0]!.init.headers as Record<string, string>;
    expect(Object.keys(headers).sort()).toEqual(["accept", "content-type"]);
    expect(JSON.stringify(headers)).not.toMatch(/authorization|cookie|token/i);
    expect(result).toEqual({
      kind: "ok",
      value: { cleared: 2, taskIds: ["task-release-probe", "task-r3-probe"], keptRunning: 1, atMs: 1_234 }
    });

    const none = server({ body: { v: 1, ok: true, cleared: 0, task_ids: [], kept_running: 0, at_ms: 9 } });
    expect(await clearTestTasks(none.fetchFn)).toEqual({
      kind: "ok",
      value: { cleared: 0, taskIds: [], keptRunning: 0, atMs: 9 }
    });

    // A 200 that does not confirm `ok: true` with removed ids is malformed, not "cleared".
    const malformed = server({ body: { v: 1, ok: false, cleared: 1, task_ids: ["x"] } });
    expect(await clearTestTasks(malformed.fetchFn)).toMatchObject({ kind: "failed", code: "http_error", status: 200 });
    const missingIds = server({ body: { ok: true, cleared: 1 } });
    expect(await clearTestTasks(missingIds.fetchFn)).toMatchObject({ kind: "failed", code: "http_error", status: 200 });

    // Transport and HTTP failures map through the closed set and never throw.
    const refused = server({ status: 503, body: { error: "audit_unavailable", message: "audit write failed" } });
    expect(await clearTestTasks(refused.fetchFn)).toMatchObject({ kind: "failed", code: "audit_unavailable", status: 503 });
    const offline = vi.fn(async () => {
      throw new TypeError("Failed to fetch");
    });
    expect(await clearTestTasks(offline as never)).toMatchObject({ kind: "failed", code: "network", status: 0 });
  });
});
