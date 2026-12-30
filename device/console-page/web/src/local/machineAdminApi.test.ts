import { describe, expect, it, vi } from "vitest";
import {
  deriveUpdateStatus,
  effectiveVersion,
  htmlToText,
  panelLogLines,
  panelOperations,
  PANEL_READ_TIMEOUT_MS,
  readPanelSnapshot,
  requestUpdateCheck,
  UPDATE_REQUEST_TIMEOUT_MS,
  UPDATE_SETTLE_MS,
  type PanelSnapshot,
  type UpdateStatusInput
} from "./machineAdminApi";
import type { FetchLike } from "../localApi";

const NOW = 1_800_000_000_000;

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" }
  });
}

function basePanel(overrides: Partial<PanelSnapshot> = {}): PanelSnapshot {
  return {
    version: "2.2.7",
    channel: "stable",
    sha256: null,
    pid: 4760,
    dataDir: "C:\\ProgramData\\Summrise\\data",
    mcpEndpoint: "http://127.0.0.1:7738/mcp",
    tokenFile: "/home/op/.summrise/install-token",
    tokenCommand: "cat /home/op/.summrise/install-token",
    installVersion: "2.2.7",
    service: { state: "running", pid: 4760, startedAtMs: NOW - 3 * 3600_000 - 12 * 60_000 },
    update: {
      phase: "idle",
      to: null,
      outcome: null,
      lastResultAtMs: null,
      lastCheckAtMs: null,
      lastCheckTrigger: null
    },
    lastVerdict: null,
    events: [],
    updateEvents: [],
    forwardEvents: [],
    ...overrides
  };
}

/** A check row as the device's `append_update_event` writes it. */
function checkRow(ts: number, from = "2.2.7", to = "2.2.7") {
  return { event: "update.check", ts_ms: ts, from, to, sha256: null, outcome: "checked", reason_kind: "none", run_id: null };
}

function status(overrides: Partial<UpdateStatusInput> = {}) {
  return deriveUpdateStatus({ panel: basePanel(), currentVersion: "2.2.7", nowMs: NOW, ...overrides });
}

describe("readPanelSnapshot", () => {
  it("parses the real camelCase state document and the event tails", async () => {
    const fetchFn: FetchLike = vi.fn(async () =>
      jsonResponse({
        version: "2.2.7",
        channel: "stable",
        sha256: "ab".repeat(32),
        pid: 4760,
        data_dir: "C:\\ProgramData\\Summrise\\data",
        mcp_endpoint: "http://127.0.0.1:7738/mcp",
        state: {
          install: { dir: "C:\\Program Files\\Summrise", version: "2.2.7", channel: "stable" },
          service: { state: "running", pid: 4760, startedAt: "2026-12-21T12:00:00Z" },
          update: {
            phase: "idle",
            to: "2.2.7",
            outcome: "applied",
            lastResultAtMs: NOW - 60_000,
            lastCheck: { atMs: NOW - 30_000, trigger: "schedule" }
          },
          lastVerdict: { ts: "2026-12-21T12:00:02Z", outcome: "ok", detail: "started 2.2.7" }
        },
        events: [checkRow(NOW - 30_000)],
        updateEvents: [checkRow(NOW - 30_000)],
        forwardEvents: []
      })
    );
    const read = await readPanelSnapshot(fetchFn);
    expect(read.ok).toBe(true);
    if (!read.ok) return;
    expect(read.snapshot.version).toBe("2.2.7");
    expect(read.snapshot.installVersion).toBe("2.2.7");
    expect(read.snapshot.dataDir).toBe("C:\\ProgramData\\Summrise\\data");
    expect(read.snapshot.mcpEndpoint).toBe("http://127.0.0.1:7738/mcp");
    expect(read.snapshot.service.state).toBe("running");
    expect(read.snapshot.service.startedAtMs).toBe(Date.parse("2026-12-21T12:00:00Z"));
    expect(read.snapshot.update.phase).toBe("idle");
    expect(read.snapshot.update.outcome).toBe("applied");
    expect(read.snapshot.update.lastResultAtMs).toBe(NOW - 60_000);
    expect(read.snapshot.update.lastCheckAtMs).toBe(NOW - 30_000);
    expect(read.snapshot.update.lastCheckTrigger).toBe("schedule");
    expect(read.snapshot.updateEvents).toHaveLength(1);
    expect(read.snapshot.lastVerdict?.detail).toBe("started 2.2.7");
    expect(read.latencyMs).toBeGreaterThanOrEqual(0);
  });

  it("accepts snake_case fixture shapes and keeps null / [] distinct", async () => {
    const fetchFn: FetchLike = vi.fn(async () =>
      jsonResponse({
        version: "2.2.7",
        state: {
          service: { state: "running", started_at: "2026-12-21T12:00:00Z" },
          update: { phase: "idle", last_check: { at_ms: NOW - 10_000, trigger: "channel" } }
        },
        events: null,
        updateEvents: []
      })
    );
    const read = await readPanelSnapshot(fetchFn);
    expect(read.ok).toBe(true);
    if (!read.ok) return;
    expect(read.snapshot.service.startedAtMs).toBe(Date.parse("2026-12-21T12:00:00Z"));
    expect(read.snapshot.update.lastCheckAtMs).toBe(NOW - 10_000);
    expect(read.snapshot.update.lastCheckTrigger).toBe("channel");
    expect(read.snapshot.events).toBeNull();
    expect(read.snapshot.updateEvents).toEqual([]);
    expect(read.snapshot.forwardEvents).toBeNull();
  });

  it("bounds a silent panel read, aborts its signal and reports the timeout", async () => {
    vi.useFakeTimers();
    try {
      let seenSignal: AbortSignal | null | undefined;
      const pending = readPanelSnapshot(((url: string, init?: RequestInit) => {
        expect(url).toBe("/api/panel");
        seenSignal = init?.signal;
        return new Promise<Response>(() => undefined);
      }) as unknown as FetchLike);
      await vi.advanceTimersByTimeAsync(PANEL_READ_TIMEOUT_MS);
      const result = await pending;
      expect(result.ok).toBe(false);
      if (!result.ok) expect(result.error).toBe(`timed out after ${PANEL_READ_TIMEOUT_MS} ms`);
      expect(seenSignal?.aborted).toBe(true);
    } finally {
      vi.useRealTimers();
    }
  });

  it("bounds a slow body read under the same deadline", async () => {
    vi.useFakeTimers();
    try {
      let bodySignal: AbortSignal | null | undefined;
      const slowFetch: FetchLike = async (_url, init) => {
        bodySignal = init?.signal;
        return {
          ok: true,
          status: 200,
          json: () => new Promise((_resolve, reject) => {
            init?.signal?.addEventListener("abort", () => reject(new Error("aborted")));
          })
        } as unknown as Response;
      };
      const pending = readPanelSnapshot(slowFetch);
      await vi.advanceTimersByTimeAsync(PANEL_READ_TIMEOUT_MS);
      const result = await pending;
      expect(result.ok).toBe(false);
      if (!result.ok) expect(result.error).toBe(`timed out after ${PANEL_READ_TIMEOUT_MS} ms`);
      expect(bodySignal?.aborted).toBe(true);
    } finally {
      vi.useRealTimers();
    }
  });

  it("returns an honest error (never a fake snapshot) on HTTP or transport failure", async () => {
    const httpFail = await readPanelSnapshot(async () => new Response("no", { status: 503 }));
    expect(httpFail.ok).toBe(false);
    if (!httpFail.ok) expect(httpFail.error).toBe("HTTP 503");
    const dropped = await readPanelSnapshot(async () => {
      throw new Error("connection dropped");
    });
    expect(dropped.ok).toBe(false);
    if (!dropped.ok) expect(dropped.error).toBe("connection dropped");
    const notJson = await readPanelSnapshot(async () => new Response("<html>nope</html>", { status: 200 }));
    expect(notJson.ok).toBe(false);
  });

  it("keeps a JSON refusal body's named reason instead of a bare status", async () => {
    const named = await readPanelSnapshot(
      async () =>
        new Response(JSON.stringify({ error: "loopback_only", detail: "loopback page only" }), {
          status: 403,
          headers: { "content-type": "application/json" }
        })
    );
    expect(named.ok).toBe(false);
    if (!named.ok) expect(named.error).toBe("HTTP 403 loopback_only: loopback page only");

    const noDetail = await readPanelSnapshot(
      async () =>
        new Response(JSON.stringify({ error: "host_not_allowed" }), {
          status: 421,
          headers: { "content-type": "application/json" }
        })
    );
    expect(noDetail.ok).toBe(false);
    if (!noDetail.ok) expect(noDetail.error).toBe("HTTP 421 host_not_allowed");
  });
});

describe("requestUpdateCheck", () => {
  it("POSTs an empty form with redirect manual and treats the redirect as success", async () => {
    const seen: { url: string; init?: RequestInit }[] = [];
    const fetchFn: FetchLike = vi.fn(async (url, init) => {
      seen.push({ url, init });
      return { type: "opaqueredirect", status: 0 } as unknown as Response;
    });
    const result = await requestUpdateCheck(fetchFn);
    expect(result).toEqual({ ok: true, status: null, redirected: true });
    expect(seen[0].url).toBe("/api/panel/update");
    expect(seen[0].init?.method).toBe("POST");
    expect(seen[0].init?.redirect).toBe("manual");
    expect(seen[0].init?.body).toBe("");
    expect(String(seen[0].init?.headers && (seen[0].init.headers as Record<string, string>)["content-type"])).toContain(
      "application/x-www-form-urlencoded"
    );
  });

  it("reports an unconfigured source on 400 with the device's reason", async () => {
    const result = await requestUpdateCheck(async () =>
      new Response("<html><body><h1>No update source is configured on this device.</h1></body></html>", {
        status: 400,
        headers: { "content-type": "text/html" }
      })
    );
    expect(result).toEqual({
      ok: false,
      status: 400,
      unconfigured: true,
      detail: "No update source is configured on this device.",
      error: null
    });
  });

  it("bounds a silent update request and aborts its signal", async () => {
    vi.useFakeTimers();
    try {
      let seenSignal: AbortSignal | null | undefined;
      const pending = requestUpdateCheck(((url: string, init?: RequestInit) => {
        expect(url).toBe("/api/panel/update");
        seenSignal = init?.signal;
        return new Promise<Response>(() => undefined);
      }) as unknown as FetchLike);
      await vi.advanceTimersByTimeAsync(UPDATE_REQUEST_TIMEOUT_MS);
      const result = await pending;
      expect(result.ok).toBe(false);
      if (!result.ok) expect(result.error).toBe(`timed out after ${UPDATE_REQUEST_TIMEOUT_MS} ms`);
      expect(seenSignal?.aborted).toBe(true);
    } finally {
      vi.useRealTimers();
    }
  });

  it("reports a 500 and a transport failure without claiming a check ran", async () => {
    const server = await requestUpdateCheck(async () =>
      new Response("<html><body><p>The update source could not be read: denied.</p></body></html>", { status: 500 })
    );
    expect(server.ok).toBe(false);
    if (!server.ok) {
      expect(server.status).toBe(500);
      expect(server.unconfigured).toBe(false);
      expect(server.detail).toContain("could not be read");
    }
    const offline = await requestUpdateCheck(async () => {
      throw new Error("network down");
    });
    expect(offline.ok).toBe(false);
    if (!offline.ok) expect(offline.error).toBe("network down");
  });
});

describe("deriveUpdateStatus", () => {
  it("locks both buttons while an update is in flight or a check is awaited", () => {
    for (const phase of ["downloading", "staged", "applying"] as const) {
      const panel = basePanel({ update: { ...basePanel().update, phase, to: "2.2.8" } });
      const next = status({ panel });
      expect(next.kind).toBe("updating");
      expect(next.busy).toBe(true);
      expect(next.target).toBe("2.2.8");
    }
    const checking = status({ checking: true });
    expect(checking.kind).toBe("checking");
    expect(checking.busy).toBe(true);
  });

  it("claims 已是最新 only for a settled idle check with no target and no newer result", () => {
    const settled = basePanel({
      update: { ...basePanel().update, lastCheckAtMs: NOW - (UPDATE_SETTLE_MS + 1_000), lastCheckTrigger: "schedule" }
    });
    expect(status({ panel: settled }).kind).toBe("up-to-date");
    // Same check, just recorded: not settled yet -> 已检查, never 已是最新.
    const fresh = basePanel({
      update: { ...basePanel().update, lastCheckAtMs: NOW - 1_000, lastCheckTrigger: "schedule" }
    });
    expect(status({ panel: fresh }).kind).toBe("checked");
    // The check carries `from` and `to` = running version; still current when settled.
    const withEvents = basePanel({
      update: { ...basePanel().update, lastCheckAtMs: NOW - 60_000, lastCheckTrigger: "schedule" },
      events: [checkRow(NOW - 60_000)],
      updateEvents: [checkRow(NOW - 60_000)]
    });
    expect(status({ panel: withEvents }).kind).toBe("up-to-date");
  });

  it("never claims 已是最新 when the state document cannot prove idle or names another target", () => {
    // No state.update at all (a minimal panel): a check row alone is 已检查, not 已是最新.
    const noUpdate = basePanel({
      update: { phase: null, to: null, outcome: null, lastResultAtMs: null, lastCheckAtMs: NOW - 60_000, lastCheckTrigger: null },
      events: [checkRow(NOW - 60_000)],
      updateEvents: [checkRow(NOW - 60_000)]
    });
    expect(status({ panel: noUpdate }).kind).toBe("checked");
    // A target that differs from the running version is a reported target, not "current".
    const target = basePanel({
      update: { ...basePanel().update, to: "2.2.8", lastCheckAtMs: NOW - 60_000 }
    });
    expect(status({ panel: target }).kind).toBe("checked");
  });

  it("reports recorded results ahead of an older check, and 尚未检查 / 未知 honestly", () => {
    const applied = basePanel({
      update: {
        phase: "idle",
        to: "2.2.7",
        outcome: "applied",
        lastResultAtMs: NOW - 120_000,
        lastCheckAtMs: NOW - 60_000,
        lastCheckTrigger: "schedule"
      },
      events: [
        { event: "update.applied", ts_ms: NOW - 120_000, from: "2.2.6", to: "2.2.7", outcome: "applied", reason_kind: "none" },
        checkRow(NOW - 60_000)
      ]
    });
    expect(status({ panel: applied }).kind).toBe("up-to-date");
    // Result newer than the check -> the result is the answer.
    const justApplied = basePanel({
      update: {
        phase: "idle",
        to: "2.2.7",
        outcome: "applied",
        lastResultAtMs: NOW - 10_000,
        lastCheckAtMs: NOW - 60_000,
        lastCheckTrigger: "schedule"
      },
      events: [
        { event: "update.applied", ts_ms: NOW - 10_000, from: "2.2.6", to: "2.2.7", outcome: "applied", reason_kind: "none" },
        checkRow(NOW - 60_000)
      ]
    });
    expect(status({ panel: justApplied }).kind).toBe("applied");
    expect(status({ panel: justApplied }).resultTarget).toBe("2.2.7");

    const rolledBack = basePanel({
      update: {
        phase: "idle",
        to: "2.2.8",
        outcome: "rolled_back",
        lastResultAtMs: NOW - 20_000,
        lastCheckAtMs: null,
        lastCheckTrigger: null
      },
      events: [{ event: "update.refused", ts_ms: NOW - 20_000, from: "2.2.7", to: "2.2.8", outcome: "rolled_back", reason_kind: "unspecified" }]
    });
    expect(status({ panel: rolledBack }).kind).toBe("rolled-back");
    expect(status({ panel: rolledBack }).resultTarget).toBe("2.2.8");

    const refused = basePanel({
      update: { phase: "idle", to: "2.2.8", outcome: "refused", lastResultAtMs: NOW - 20_000, lastCheckAtMs: null, lastCheckTrigger: null },
      events: [{ event: "update.refused", ts_ms: NOW - 20_000, from: "2.2.7", to: "2.2.8", outcome: "refused", reason_kind: "channel" }]
    });
    expect(status({ panel: refused }).kind).toBe("refused");
    expect(status({ panel: refused }).reasonKind).toBe("channel");

    expect(status({ panel: basePanel() }).kind).toBe("never");
    const unknown = basePanel({
      update: { phase: null, to: null, outcome: null, lastResultAtMs: null, lastCheckAtMs: null, lastCheckTrigger: null }
    });
    expect(status({ panel: unknown }).kind).toBe("unknown");
    expect(status({ panel: null }).kind).toBe("unknown");
  });

  it("does not call a check-triggered staged update up-to-date even after the settle window", () => {
    const panel = basePanel({
      update: {
        phase: "staged",
        to: "2.2.8",
        outcome: null,
        lastResultAtMs: null,
        lastCheckAtMs: NOW - 120_000,
        lastCheckTrigger: "schedule"
      },
      events: [checkRow(NOW - 120_000, "2.2.7", "2.2.8")]
    });
    const next = status({ panel });
    expect(next.kind).toBe("updating");
    expect(next.busy).toBe(true);
    expect(next.target).toBe("2.2.8");
  });
});

describe("effectiveVersion / (de)serialization helpers", () => {
  it("prefers the panel's install version over the release and the prop", () => {
    expect(effectiveVersion(basePanel(), "2.2.6")).toBe("2.2.7");
    expect(effectiveVersion(basePanel({ installVersion: null }), "2.2.6")).toBe("2.2.7");
    expect(effectiveVersion(basePanel({ installVersion: null, version: null }), "2.2.6")).toBe("2.2.6");
    expect(effectiveVersion(null, null)).toBeNull();
  });

  it("turns the device's HTML error page into one plain line", () => {
    expect(htmlToText("<html><body><h1>No update source is configured.</h1><p>Run setup.</p></body></html>")).toBe(
      "No update source is configured. Run setup."
    );
    expect(htmlToText("<p>a &amp; b&nbsp;c</p>")).toBe("a & b c");
  });
});

describe("panelOperations", () => {
  const operatorEnd = (id: number, tool: string, extra: Record<string, unknown> = {}) => ({
    id,
    ts_ms: NOW - 5_000,
    event: "end",
    ok: true,
    tool,
    holder_kind: "panel",
    credential_kind: "local_page",
    ...extra
  });
  const operatorBegin = (id: number, tool: string, args?: string) => ({
    id,
    ts_ms: NOW - 6_000,
    event: "begin",
    tool,
    decision: "allow",
    holder_kind: "panel",
    credential_kind: "local_page",
    ...(args !== undefined ? { args } : {})
  });

  it("maps update, operator, approval, handover and task rows to factual operations", () => {
    const panel = basePanel({
      events: [
        { event: "update.check", ts_ms: NOW - 90_000, from: "2.2.7", to: "2.2.7", outcome: "checked", reason_kind: "none" },
        { event: "update.applied", ts_ms: NOW - 80_000, from: "2.2.6", to: "2.2.7", outcome: "applied", reason_kind: "none" },
        { event: "update.refused", ts_ms: NOW - 70_000, from: "2.2.7", to: "2.2.8", outcome: "rolled_back", reason_kind: "unspecified" },
        { event: "update.refused", ts_ms: NOW - 69_000, from: "2.2.7", to: "2.2.8", outcome: "refused", reason_kind: "channel" },
        { event: "operator.paused", ts_ms: NOW - 60_000, scope: "all", by: "operator" },
        { event: "task.paused", ts_ms: NOW - 59_000, scope: "task", task_id: "task-1", by: "operator" },
        { event: "approval.policy.updated", ts_ms: NOW - 58_000 },
        { event: "profile.updated", ts_ms: NOW - 57_000, previous_profile: "core", tools_profile: "full" },
        { event: "approval.requested", ts_ms: NOW - 56_000, tool: "terminal.write" },
        { event: "approval.decided", ts_ms: NOW - 55_000, tool: "terminal.write", decision: "allow_once" }
      ]
    });
    const ops = panelOperations(panel, { limit: 20 });
    expect(ops.map((op) => op.kind)).toEqual([
      "approval-decided",
      "approval-requested",
      "profile-updated",
      "policy-updated",
      "operator-paused",
      "operator-paused",
      "update-refused",
      "update-rolled-back",
      "update-applied",
      "update-check"
    ]);
    expect(ops[0]).toMatchObject({ kind: "approval-decided", tool: "terminal.write", decision: "allow_once" });
    expect(ops[2]).toMatchObject({ kind: "profile-updated", fromProfile: "core", toProfile: "full" });
    expect(ops[4]).toMatchObject({ kind: "operator-paused", scope: "task" });
    expect(ops[5]).toMatchObject({ kind: "operator-paused", scope: "all" });
    expect(ops[6]).toMatchObject({ kind: "update-refused", version: "2.2.8" });
    expect(ops[7]).toMatchObject({ kind: "update-rolled-back", version: "2.2.8" });
    expect(ops[8]).toMatchObject({ kind: "update-applied", version: "2.2.7" });
    expect(ops[9]).toMatchObject({ kind: "update-check", from: "2.2.7" });
  });

  it("keeps one row per handover, pairs runs.exec with its begin args and classifies actors", () => {
    const panel = basePanel({
      events: [
        operatorBegin(7, "runs.exec", "npm run build"),
        operatorEnd(7, "runs.exec", { ok: true, outcome: "exit 0" }),
        operatorEnd(8, "memory.list"),
        { event: "handover", ts_ms: NOW - 4_000, mode: "takeover", task_id: "task-1", holder_kind: "panel" },
        { event: "task.handed_over", ts_ms: NOW - 4_000, task_id: "task-1" },
        { event: "handover", ts_ms: NOW - 3_000, mode: "handback", task_id: "task-1" },
        { event: "task.handback", ts_ms: NOW - 3_000, task_id: "task-1" },
        {
          id: 9,
          ts_ms: NOW - 2_000,
          event: "end",
          ok: false,
          tool: "terminal.write",
          holder_kind: "install",
          credential_kind: "install_token",
          client_name: "DeepSeek Harness",
          client_version: "0.4.0",
          task_id: "task-1"
        },
        { id: 10, ts_ms: NOW - 1_000, event: "begin", tool: "files.write", decision: "refuse", refused: "policy_denied", holder_kind: "token" },
        { id: 11, ts_ms: NOW - 500, event: "begin", tool: "txn.begin", decision: "allow" },
        { id: 12, ts_ms: NOW - 400, event: "end", ok: true, tool: "txn.commit" },
        { event: "observe.started", ts_ms: NOW - 300 }
      ]
    });
    const ops = panelOperations(panel, { limit: 20 });
    expect(ops.map((op) => op.kind)).toEqual(["call-refused", "ai-tool", "handback", "takeover", "operator-tool"]);
    expect(ops[0]).toMatchObject({ kind: "call-refused", tool: "files.write", actor: "ai", reason: "policy_denied" });
    expect(ops[1]).toMatchObject({
      kind: "ai-tool",
      tool: "terminal.write",
      ok: false,
      clientName: "DeepSeek Harness",
      clientVersion: "0.4.0",
      taskId: "task-1"
    });
    expect(ops[2]).toMatchObject({ kind: "handback", taskId: "task-1" });
    expect(ops[3]).toMatchObject({ kind: "takeover", taskId: "task-1" });
    expect(ops[4]).toMatchObject({ kind: "operator-tool", tool: "runs.exec", args: "npm run build", ok: true });
    // Read-only page calls and internal txn rows never reach the recent list.
    expect(ops.some((op) => op.kind === "operator-tool" && op.tool === "memory.list")).toBe(false);
    expect(ops.some((op) => op.kind === "operator-tool" && op.tool.startsWith("txn."))).toBe(false);
  });

  it("reads real audit rows: local audience scope, task pause, decision spellings and actor fallback", () => {
    const panel = basePanel({
      events: [
        { event: "operator.paused", ts_ms: NOW - 20_000, scope: "local", by: "operator", paused: true, operator_paused: true },
        { event: "operator.paused", ts_ms: NOW - 19_000, scope: "local", by: "operator", paused: true, task_id: "task-7" },
        { event: "approval.decided", ts_ms: NOW - 18_000, tool: "terminal.write", decision: "allow_once", state: "allowed_once" },
        { event: "approval.decided", ts_ms: NOW - 17_000, tool: "files.write", decision: "allowed_once" },
        { event: "task.ended_by_operator", ts_ms: NOW - 16_000, task_id: "task-7", outcome: "aborted" },
        // Enriched begin row, bare end row: the same call, so the end is attributed from its begin.
        { id: 21, ts_ms: NOW - 15_000, event: "begin", tool: "host.restart", decision: "allow", holder_kind: "panel", credential_kind: "local_page" },
        { id: 21, ts_ms: NOW - 14_000, event: "end", ok: true, tool: "host.restart" },
        // Neither row names an actor: skipped, never attributed to the operator or to AI.
        { id: 22, ts_ms: NOW - 13_000, event: "begin", tool: "terminal.write", decision: "allow", args: "dir" },
        { id: 22, ts_ms: NOW - 12_000, event: "end", ok: true, tool: "terminal.write" }
      ]
    });
    const ops = panelOperations(panel, { limit: 20 });
    expect(ops.map((op) => op.kind)).toEqual([
      "operator-tool",
      "task-ended",
      "approval-decided",
      "approval-decided",
      "operator-paused",
      "operator-paused"
    ]);
    expect(ops[0]).toMatchObject({ kind: "operator-tool", tool: "host.restart", ok: true });
    expect(ops[1]).toMatchObject({ kind: "task-ended", taskId: "task-7", outcome: "aborted" });
    expect(ops[2]).toMatchObject({ kind: "approval-decided", tool: "files.write", decision: "allowed_once" });
    expect(ops[3]).toMatchObject({ kind: "approval-decided", tool: "terminal.write", decision: "allow_once" });
    expect(ops[4]).toMatchObject({ kind: "operator-paused", scope: "task" });
    expect(ops[5]).toMatchObject({ kind: "operator-paused", scope: "all" });
    expect(ops.some((op) => op.kind === "ai-tool")).toBe(false);
  });

  it("returns nothing for an unreadable or empty tail, and respects the limit", () => {
    expect(panelOperations(basePanel({ events: null, updateEvents: null }))).toEqual([]);
    expect(panelOperations(basePanel())).toEqual([]);
    const rows = Array.from({ length: 8 }, (_, i) => ({
      event: "operator.resumed",
      ts_ms: NOW - i * 1_000,
      scope: "all"
    }));
    expect(panelOperations(basePanel({ events: rows }), { limit: 5 })).toHaveLength(5);
  });
});

describe("panelLogLines", () => {
  it("merges both tails without duplicates, keeps unknown rows raw, drops txn rows, and stays bounded", () => {
    const check = checkRow(NOW - 1_000);
    const panel = basePanel({
      events: [
        check,
        { event: "observe.started", ts_ms: NOW - 2_000, task_id: "t1", session: "s1" },
        { event: "begin", ts_ms: NOW - 3_000, tool: "txn.begin", id: 1, decision: "allow" },
        { event: "begin", ts_ms: NOW - 4_000, tool: "files.read", id: 2, decision: "allow", holder_kind: "panel" },
        { event: "end", ts_ms: NOW - 4_000, tool: "files.read", id: 2, ok: true, holder_kind: "panel" }
      ],
      updateEvents: [check]
    });
    const lines = panelLogLines(panel);
    expect(lines).toHaveLength(4);
    // Newest first; duplicate `update.check` appears once; txn.begin is dropped.
    expect(lines[0]).toMatchObject({ event: "update.check", op: { kind: "update-check" }, raw: null });
    expect(lines[1]).toMatchObject({ event: "observe.started", op: null });
    expect(lines[1].raw).toContain("observe.started");
    expect(lines[2]).toMatchObject({ event: "end", op: { kind: "operator-tool", tool: "files.read" } });
    expect(lines[3]).toMatchObject({ event: "begin", op: null });
    expect(panelLogLines(panel, 2)).toHaveLength(2);
    expect(panelLogLines(null)).toEqual([]);
  });

  it("never leaks a txn key in raw rows", () => {
    const panel = basePanel({
      events: [{ event: "custom.thing", ts_ms: NOW - 1_000, txn: "txn-secret", detail: "x" }]
    });
    const lines = panelLogLines(panel);
    expect(lines[0].raw ?? "").not.toContain("txn");
  });
});
