import { describe, expect, it } from "vitest";
import { ToolError, type Grant } from "../terminal";
import {
  createRecordsApi,
  failureCopy,
  normalizeLoopsList,
  normalizeOperationRecord,
  normalizeRecordSummary,
  normalizeUsage,
  recordsFailureFrom,
  RecordsToolFailure,
  saveContentArguments,
  updateContentArguments,
  type RecordsToolInvoker
} from "./recordsApi";
import { loopFailedActions, type RecordFields } from "./dRecordsModel";

const GRANT: Grant = { deviceId: "dev-1", envelope: null };
const trZh = (zh: string) => zh;
const trEn = (_zh: string, en: string) => en;

const summaryWire = (patch: Record<string, unknown> = {}) => ({
  id: "rec-1",
  title: "发布前检查本机页面",
  scenario_preview: "准备发新版页面，需要确认门禁全过并推送时使用。",
  tags: ["runbook", "release"],
  revision: 3,
  source: "ai",
  author: { kind: "ai", name: "local-ai" },
  use_count: 4,
  last_used_at_ms: null,
  updated_at_ms: 1_767_078_100_000,
  task_id: "task-1",
  machine_id: "dev-1",
  deleted: false,
  redacted: false,
  has_repro: true,
  last_loop_state: "ok",
  last_loop_at_ms: 1_767_078_000_000,
  ...patch
});

const recordWire = (patch: Record<string, unknown> = {}) => ({
  schema_version: 1,
  id: "rec-1",
  revision: 3,
  title: "发布前检查本机页面",
  scenario: "准备发新版页面时使用。",
  steps: ["运行 check.sh", "运行 build-web.sh --check"],
  verification: "全部通过",
  notes: "CI 有并发限制",
  tags: ["runbook", "release"],
  repro: {
    workspace_root: "C:\\work\\project",
    actions: [{ tool: "runs.exec", arguments: { command: "npm test" }, expect: { exit_code: 0 } }]
  },
  created_at_ms: 1_767_070_000_000,
  updated_at_ms: 1_767_078_100_000,
  machine_id: "dev-1",
  task_id: "task-1",
  client: { name: "local-ai", version: "0.1.0" },
  run_ids: ["run-1"],
  source: "ai",
  author: { kind: "ai", name: "local-ai" },
  updated_by: { kind: "operator", name: "operator" },
  use_count: 4,
  last_used_at_ms: 1_767_078_000_000,
  redacted: false,
  deleted: false,
  last_loop: { loop_id: "loop-1", state: "ok", at_ms: 1_767_078_000_000, record_revision: 3 },
  active_loop: null,
  ...patch
});

const usageWire = (patch: Record<string, unknown> = {}) => ({
  active: 1_204,
  active_max: 5_000,
  active_bytes: 19_084_083,
  active_max_bytes: 67_108_864,
  deleted: 3,
  deleted_max: 200,
  deleted_bytes: 1024,
  deleted_max_bytes: 8_388_608,
  skipped_lines: 2,
  compaction_failures: 0,
  compaction_pending: false,
  ...patch
});

const pageWire = (records: unknown[], usage: Record<string, unknown> = usageWire(), extra: Record<string, unknown> = {}) => ({
  records,
  count: records.length,
  total: records.length,
  limit: 50,
  deleted: false,
  usage,
  ...extra
});

type Handler = (name: string, args: Record<string, unknown>) => unknown | Promise<unknown>;

function caller(handler: Handler): { call: RecordsToolInvoker; calls: { name: string; args: Record<string, unknown> }[] } {
  const calls: { name: string; args: Record<string, unknown> }[] = [];
  const call: RecordsToolInvoker = async (grant, name, args) => {
    expect(grant).toEqual(GRANT);
    calls.push({ name, args });
    const value = await handler(name, args);
    return typeof value === "string" ? value : JSON.stringify(value);
  };
  return { call, calls };
}

const FIELDS: RecordFields = {
  title: "新档案",
  scenario: "场景",
  steps: ["step 1"],
  verification: "",
  notes: "",
  tags: ["a"],
  repro: null
};

describe("recordsApi normalizers", () => {
  it("reads the backend's records.list summary shape", () => {
    const row = normalizeRecordSummary(summaryWire());
    expect(row).toMatchObject({
      id: "rec-1",
      title: "发布前检查本机页面",
      scenarioPreview: "准备发新版页面，需要确认门禁全过并推送时使用。",
      tags: ["runbook", "release"],
      revision: 3,
      source: "ai",
      author: { kind: "ai", name: "local-ai" },
      useCount: 4,
      updatedAtMs: 1_767_078_100_000,
      taskId: "task-1",
      machineId: "dev-1",
      deleted: false,
      redacted: false,
      hasRepro: true,
      lastLoopState: "ok",
      lastLoopAtMs: 1_767_078_000_000
    });
    expect(normalizeRecordSummary({ id: "" })).toBeNull();
    expect(normalizeRecordSummary({ title: "no id" })).toBeNull();
  });

  it("reads records.get: all fields, repro, provenance and derived loops", () => {
    const got = normalizeOperationRecord(recordWire());
    expect(got).not.toBeNull();
    expect(got).toMatchObject({
      id: "rec-1",
      revision: 3,
      title: "发布前检查本机页面",
      steps: ["运行 check.sh", "运行 build-web.sh --check"],
      verification: "全部通过",
      notes: "CI 有并发限制",
      machineId: "dev-1",
      taskId: "task-1",
      client: { name: "local-ai", version: "0.1.0" },
      runIds: ["run-1"],
      source: "ai",
      author: { kind: "ai", name: "local-ai" },
      updatedBy: { kind: "operator", name: "operator" },
      useCount: 4,
      deleted: false,
      hasRepro: true,
      repro: {
        workspaceRoot: "C:\\work\\project",
        actions: [{ tool: "runs.exec", arguments: { command: "npm test" }, expect: { exit_code: 0 } }]
      },
      lastLoop: { loopId: "loop-1", state: "ok", failedIteration: null, atMs: 1_767_078_000_000, recordRevision: 3 },
      activeLoop: null
    });
  });

  it("reads wrappers and active_loop, and degrades absent optional fields", () => {
    const wrapped = normalizeOperationRecord(
      { record: recordWire({ repro: undefined, last_loop: undefined, active_loop: undefined, task_id: undefined, client: undefined }), active_loop: { loop_id: "loop-2", state: "running", iteration: 2, completed_iterations: 1, failures: 1, started_at_ms: 1_767_078_000_000, record_revision: 3 } },
      {}
    );
    expect(wrapped?.repro).toBeNull();
    expect(wrapped?.hasRepro).toBe(false);
    expect(wrapped?.taskId).toBeNull();
    expect(wrapped?.client).toBeNull();
    expect(wrapped?.lastLoop).toBeNull();
    expect(wrapped?.activeLoop).toEqual({ loopId: "loop-2", iteration: 2, iterations: null, failures: 1, startedAtMs: 1_767_078_000_000, state: "running" });
    expect(normalizeOperationRecord({})).toBeNull();
  });

  it("reads the usage block and falls back to the design caps", () => {
    expect(normalizeUsage(usageWire())).toEqual({
      activeCount: 1_204,
      activeBytes: 19_084_083,
      deletedCount: 3,
      deletedBytes: 1024,
      maxActiveCount: 5_000,
      maxActiveBytes: 67_108_864,
      maxDeletedCount: 200,
      maxDeletedBytes: 8_388_608,
      skippedLines: 2,
      compactionFailures: 0,
      loadError: null
    });
    expect(normalizeUsage(undefined, { activeCount: 2, deletedCount: 1 })).toMatchObject({
      activeCount: 2,
      deletedCount: 1,
      maxActiveCount: 5_000,
      maxActiveBytes: 64 * 1024 * 1024,
      maxDeletedCount: 200,
      maxDeletedBytes: 8 * 1024 * 1024,
      skippedLines: 0
    });
  });

  it("normalizes loops.list summaries (failed_iteration_log) and loops.status (iterations_log)", () => {
    const failedIteration = {
      iteration: 2,
      started_at_ms: 1_767_078_000_000,
      duration_ms: 1200,
      ok: false,
      actions: [{ tool: "runs.exec", outcome: "failed", exit_code: 1, run_id: "run-9", error: "exit status 1" }],
      failure_preview: "AssertionError: expected 1 to be 0"
    };
    const summary = {
      loop_id: "loop-1",
      state: "failed",
      iteration: 2,
      iterations: 5,
      completed_iterations: 2,
      failures: 1,
      failed_iteration: 2,
      last_error: "iteration 2 failed",
      started_at_ms: 1_767_077_900_000,
      ended_at_ms: 1_767_078_001_200,
      stop_reason: "failed",
      record_id: "rec-1",
      record_title: "发布前检查本机页面",
      record_revision: 3,
      started_by: "local-ai",
      task_id: "task-1",
      last_iteration: failedIteration,
      failed_iteration_log: failedIteration
    };
    const list = normalizeLoopsList({ loops: [summary], count: 1, limit: 50 });
    expect(list.running).toBeNull();
    const loop = list.loops[0]!;
    expect(loop).toMatchObject({
      loopId: "loop-1",
      state: "failed",
      recordId: "rec-1",
      recordTitle: "发布前检查本机页面",
      iterations: 5,
      iteration: 2,
      completedIterations: 2,
      failures: 1,
      failedIteration: 2,
      lastError: "iteration 2 failed",
      stopReason: "failed",
      startedBy: "local-ai",
      taskId: "task-1"
    });
    expect(loop.reports).toHaveLength(1);
    expect(loopFailedActions(loop)).toEqual([
      { iteration: 2, tool: "runs.exec", outcome: "failed", exitCode: 1, runId: "run-9", error: "exit status 1" }
    ]);

    const status = normalizeLoopsList({
      loops: [
        {
          loop_id: "loop-2",
          state: "ok",
          iteration: 3,
          iterations: 3,
          completed_iterations: 3,
          failures: 0,
          failed_iteration: null,
          last_error: null,
          started_at_ms: 1_767_078_000_000,
          ended_at_ms: 1_767_078_030_000,
          record_id: "rec-1",
          record_revision: 4,
          iterations_log: [
            { iteration: 1, started_at_ms: 1, duration_ms: 10, ok: true, actions: [{ tool: "files.read", outcome: "ok" }] },
            { iteration: 2, started_at_ms: 2, duration_ms: 10, ok: true, actions: [] },
            { iteration: 3, started_at_ms: 3, duration_ms: 10, ok: true, actions: [] }
          ]
        }
      ]
    });
    expect(status.loops[0]?.reports).toHaveLength(3);
    expect(status.loops[0]?.lastIteration).toBeNull();
    expect(status.loops[0]?.failedIteration).toBeNull();
  });

  it("reads the reduced loops.stop shape and keeps unknown loop states raw", () => {
    const stopped = normalizeLoopsList({ loops: [{ loop_id: "loop-1", state: "running", stop_requested: true }] });
    expect(stopped.loops[0]).toMatchObject({ loopId: "loop-1", state: "running", iteration: null, iterations: null, failures: null });
    expect(stopped.running?.loopId).toBe("loop-1");
  });
});

describe("recordsApi tool calls", () => {
  it("lists and searches with the tool's wire arguments", async () => {
    const { call, calls } = caller((name) => {
      if (name === "records.list") return pageWire([summaryWire()]);
      if (name === "records.search") return pageWire([summaryWire({ id: "rec-2" })]);
      throw new Error(`unexpected ${name}`);
    });
    const api = createRecordsApi(GRANT, call);
    const listed = await api.list({ limit: 50, deleted: true, tag: "release" });
    expect(listed.records).toHaveLength(1);
    expect(listed.usage.activeCount).toBe(1_204);
    expect(listed.usage.skippedLines).toBe(2);
    const searched = await api.search({ query: " 发布 ", tags: ["release"], deleted: false, taskId: "task-1", limit: 20 });
    expect(searched.records[0]?.id).toBe("rec-2");
    expect(calls).toEqual([
      { name: "records.list", args: { limit: 50, deleted: true, tag: "release" } },
      { name: "records.search", args: { limit: 20, query: "发布", tags: ["release"], task_id: "task-1" } }
    ]);
  });

  it("falls back to the loaded row count when the usage block is absent", async () => {
    const { call } = caller(() => ({ records: [summaryWire(), summaryWire({ id: "rec-2" })] }));
    const api = createRecordsApi(GRANT, call);
    const page = await api.list();
    expect(page.usage.activeCount).toBe(2);
    expect(page.usage.activeBytes).toBeNull();
    expect(page.usage.deletedCount).toBeNull();
  });

  it("gets one record and throws a protocol failure when the body has no record", async () => {
    const ok = createRecordsApi(GRANT, caller(() => recordWire()).call);
    const record = await ok.get("rec-1");
    expect(record.id).toBe("rec-1");
    const bad = createRecordsApi(GRANT, caller(() => ({ nonsense: true })).call);
    await expect(bad.get("rec-1")).rejects.toMatchObject({ failure: { kind: "protocol", code: null } });
  });

  it("saves, updates, deletes, restores and purges with the design arguments", async () => {
    const fields: RecordFields = { ...FIELDS, repro: { workspaceRoot: "C:\\w", actions: [{ tool: "files.read", arguments: { path: "a" }, expect: null }] } };
    const { call, calls } = caller((name) => {
      switch (name) {
        case "records.save":
          return { saved: true, id: "rec-new", revision: 1, redacted: false };
        case "records.update":
          return { updated: true, id: "rec-1", revision: 4 };
        case "records.delete":
          return { deleted: true, id: "rec-1", revision: 5 };
        case "records.restore":
          return { restored: true, id: "rec-1", revision: 6, deleted: false };
        case "records.manage":
          return { purged: true, id: "rec-1", title: "x" };
        default:
          throw new Error(`unexpected ${name}`);
      }
    });
    const api = createRecordsApi(GRANT, call);
    await expect(api.save(fields, "key-1")).resolves.toEqual({ id: "rec-new", revision: 1, saved: true });
    await expect(api.update("rec-1", 3, { ...fields, repro: null })).resolves.toEqual({ id: "rec-1", revision: 4 });
    await expect(api.remove("rec-1", 3)).resolves.toEqual({ id: "rec-1", revision: 5 });
    await expect(api.restore("rec-1", 5)).resolves.toEqual({ id: "rec-1", revision: 6 });
    await expect(api.purge("rec-1")).resolves.toEqual({ id: "rec-1" });
    expect(calls[0]).toEqual({
      name: "records.save",
      args: { ...saveContentArguments(fields), key: "key-1" }
    });
    expect(calls[1]!.args).toMatchObject({ id: "rec-1", revision: 3, repro: null, title: "新档案", steps: ["step 1"] });
    expect(calls[2]).toEqual({ name: "records.delete", args: { id: "rec-1", revision: 3 } });
    expect(calls[3]).toEqual({ name: "records.restore", args: { id: "rec-1", revision: 5 } });
    expect(calls[4]).toEqual({ name: "records.manage", args: { id: "rec-1", op: "purge" } });
  });

  it("sends task_id on save only when a task id is given", async () => {
    const { call, calls } = caller((name) => {
      if (name !== "records.save") throw new Error(`unexpected ${name}`);
      return { saved: true, id: "rec-new", revision: 1, redacted: false };
    });
    const api = createRecordsApi(GRANT, call);
    await api.save(FIELDS, "key-1", "task-7");
    await api.save(FIELDS, "key-2", "");
    await api.save(FIELDS, undefined, "task-8");
    await api.save(FIELDS);
    expect(calls[0]).toEqual({ name: "records.save", args: { ...saveContentArguments(FIELDS), key: "key-1", task_id: "task-7" } });
    expect(calls[1]!.args).not.toHaveProperty("task_id");
    expect(calls[2]!.args).toEqual({ ...saveContentArguments(FIELDS), task_id: "task-8" });
    expect(calls[2]!.args).not.toHaveProperty("key");
    expect(calls[3]!.args).not.toHaveProperty("task_id");
  });

  it("omits a null repro on save and always sends it on update", () => {
    expect(saveContentArguments(FIELDS)).not.toHaveProperty("repro");
    expect(updateContentArguments(FIELDS)).toHaveProperty("repro", null);
    const withRepro = { ...FIELDS, repro: { workspaceRoot: "C:\\w", actions: [{ tool: "files.read", arguments: { path: "a" }, expect: null }] } };
    expect(saveContentArguments(withRepro)).toMatchObject({ repro: { workspace_root: "C:\\w", actions: [{ tool: "files.read", arguments: { path: "a" } }] } });
  });

  it("calls loops.start/status/stop/list with the design arguments", async () => {
    const status = {
      loop_id: "loop-1",
      state: "running",
      iteration: 2,
      iterations: 5,
      completed_iterations: 1,
      failures: 1,
      started_at_ms: 1_767_077_900_000,
      record_id: "rec-1",
      record_title: "发布前检查本机页面",
      record_revision: 3
    };
    const { call, calls } = caller((name) => {
      switch (name) {
        case "loops.start":
          return { loop_id: "loop-1", state: "running", iterations: 5, record_id: "rec-1" };
        case "loops.status":
          return status;
        case "loops.stop":
          return { loop_id: "loop-1", state: "stopped", stop_requested: true, already_terminal: false, completed_iterations: 2, failures: 1 };
        case "loops.list":
          return { loops: [status], count: 1, limit: 50 };
        default:
          throw new Error(`unexpected ${name}`);
      }
    });
    const api = createRecordsApi(GRANT, call);
    const started = await api.loops.start({ recordId: "rec-1", iterations: 5, intervalMs: 100, stopOnFailure: false, maxDurationMs: 60_000, dryRun: false, key: "k" });
    expect(started).toMatchObject({ loopId: "loop-1", state: "running", iterations: 5, recordId: "rec-1" });
    const read = await api.loops.status("loop-1", 0);
    expect(read).toMatchObject({ loopId: "loop-1", state: "running", iteration: 2, iterations: 5, completedIterations: 1, failures: 1 });
    const stopped = await api.loops.stop("loop-1");
    expect(stopped).toMatchObject({ loopId: "loop-1", state: "stopped", completedIterations: 2, failures: 1 });
    const listed = await api.loops.list(50);
    expect(listed.running?.loopId).toBe("loop-1");
    expect(calls).toEqual([
      { name: "loops.start", args: { record_id: "rec-1", iterations: 5, interval_ms: 100, stop_on_failure: false, max_duration_ms: 60_000, dry_run: false, key: "k" } },
      { name: "loops.status", args: { loop_id: "loop-1", wait_ms: 0 } },
      { name: "loops.stop", args: { loop_id: "loop-1" } },
      { name: "loops.list", args: { limit: 50 } }
    ]);
  });

  it("unwraps double-encoded JSON and refuses isError / ok:false bodies", async () => {
    const doubleEncoded: RecordsToolInvoker = async () => JSON.stringify(JSON.stringify({ records: [], usage: usageWire() }));
    expect((await createRecordsApi(GRANT, doubleEncoded).list()).records).toEqual([]);

    const isErrorBody: RecordsToolInvoker = async () =>
      JSON.stringify({
        isError: true,
        content: [{ type: "text", text: "records.save: record_invalid: title: required; next: fix the named field and retry" }],
        structuredContent: { code: "record_invalid", field: "title", message: "title is required", next: "fix the named field and retry" }
      });
    await expect(createRecordsApi(GRANT, isErrorBody).save(FIELDS)).rejects.toMatchObject({
      failure: { kind: "refused", code: "record_invalid", field: "title", message: "title is required", detail: { code: "record_invalid", field: "title" } }
    });

    const okFalse: RecordsToolInvoker = async () =>
      JSON.stringify({ ok: false, error: { code: "records_full", message: "active full", next: "delete old records", bucket: "active", count: 5000, count_max: 5000 } });
    await expect(createRecordsApi(GRANT, okFalse).list()).rejects.toMatchObject({
      failure: { kind: "refused", code: "records_full", message: "active full", next: "delete old records" }
    });

    const plainIsError: RecordsToolInvoker = async () => JSON.stringify({ isError: true, content: [{ type: "text", text: "boom" }] });
    await expect(createRecordsApi(GRANT, plainIsError).list()).rejects.toMatchObject({ failure: { kind: "refused", message: "boom" } });
  });

  it("reads ToolError resultData (structuredContent) as the refusal facts", async () => {
    const call: RecordsToolInvoker = async () => {
      throw new ToolError(
        "records.update: record_conflict: cannot update record rec-1: it is at revision 5 and deleted=false; next: call records.get to read the current revision, then retry with it",
        200,
        null,
        true,
        "answered",
        { code: "record_conflict", id: "rec-1", action: "update", current_revision: 5, deleted: false, next: "call records.get to read the current revision, then retry with it" }
      );
    };
    let failure: ReturnType<typeof recordsFailureFrom> | null = null;
    try {
      await createRecordsApi(GRANT, call).update("rec-1", 3, FIELDS);
    } catch (cause) {
      expect(cause).toBeInstanceOf(RecordsToolFailure);
      failure = recordsFailureFrom(cause);
    }
    expect(failure).toMatchObject({ kind: "refused", code: "record_conflict", detail: { current_revision: 5 } });
    const copy = failureCopy(failure!, trZh);
    expect(copy.text).toContain("最新 revision 为 5");
    expect(copy.next).toContain("载入最新版本");
    expect(copy.latestRevision).toBe(5);
    expect(copy.raw).toContain("records.update: record_conflict");
  });

  it("parses a JSON error message and keeps unknown refusals in the machine's words", async () => {
    const jsonMessage: RecordsToolInvoker = async () => {
      throw new Error(JSON.stringify({ code: "record_key_conflict", message: "key already used", next: "use a new key" }));
    };
    await expect(createRecordsApi(GRANT, jsonMessage).save(FIELDS)).rejects.toMatchObject({
      failure: { kind: "refused", code: "record_key_conflict", message: "key already used", next: "use a new key" }
    });

    const unknown: RecordsToolInvoker = async () => {
      throw new ToolError("something odd happened on the machine", 200, null, true, "answered", { code: "mystery_code", next: "ask the machine" });
    };
    let failure: ReturnType<typeof recordsFailureFrom> | null = null;
    try {
      await createRecordsApi(GRANT, unknown).list();
    } catch (cause) {
      failure = recordsFailureFrom(cause);
    }
    expect(failure).toMatchObject({ code: "mystery_code", message: "something odd happened on the machine", next: "ask the machine" });
    const copy = failureCopy(failure!, trEn);
    expect(copy.text).toBe("something odd happened on the machine");
    expect(copy.next).toBe("ask the machine");
    expect(copy.raw).toBeNull();
  });

  it("turns non-JSON answers and transport failures into protocol/transport failures", async () => {
    const nonJson = createRecordsApi(GRANT, async () => "the machine answered with prose");
    await expect(nonJson.list()).rejects.toMatchObject({ failure: { kind: "protocol", message: "the machine answered with text, not JSON" } });
    const protocolCause = await nonJson.list().then(
      () => null,
      (cause: unknown) => recordsFailureFrom(cause)
    );
    expect(protocolCause).not.toBeNull();
    const protocolCopy = failureCopy(protocolCause!, trZh);
    expect(protocolCopy.text).toContain("无法识别");
    expect(protocolCopy.next).toContain("重试");
    expect(protocolCopy.raw).toContain("prose");

    const transport = createRecordsApi(GRANT, async () => {
      throw new Error("Failed to fetch");
    });
    const transportFailure = await transport.list().then(
      () => null,
      (cause: unknown) => recordsFailureFrom(cause)
    );
    expect(transportFailure).toMatchObject({ kind: "transport", code: null, message: "Failed to fetch" });
    const transportCopy = failureCopy(transportFailure!, trZh);
    expect(transportCopy.text).toBe("Failed to fetch");
    expect(transportCopy.next).toContain("本机服务");
  });
});

describe("recordsApi error mapping: every closed code has a real cause and a next step", () => {
  const cases: { code: string; detail?: Record<string, unknown>; cause: string; next: string }[] = [
    { code: "record_invalid", detail: { field: "steps", message: "steps must not be empty", next: "fix the named field and retry" }, cause: "未通过校验", next: "步骤" },
    { code: "record_not_found", detail: { id: "rec-9" }, cause: "未找到", next: "刷新列表" },
    { code: "record_conflict", detail: { current_revision: 7 }, cause: "最新 revision 为 7", next: "载入最新版本" },
    { code: "record_key_conflict", detail: { key: "k" }, cause: "幂等 key", next: "换一个新的 key" },
    { code: "records_full", detail: { bucket: "active" }, cause: "活跃档案已满", next: "删除旧的" },
    { code: "records_full", detail: { bucket: "recycle bin" }, cause: "回收站已满", next: "恢复或永久删除" },
    { code: "records_unwritable", detail: { message: "disk full" }, cause: "写入失败", next: "权限与磁盘空间" },
    { code: "record_state", detail: {}, cause: "状态不允许", next: "先删除" },
    { code: "task_required", detail: {}, cause: "运行中的 AI 任务", next: "task.begin" },
    { code: "loop_not_ready", detail: { record_id: "rec-1", reason: "no_repro" }, cause: "没有可运行的复现动作", next: "repro 动作" },
    { code: "loop_tool_denied", detail: { tool: "host.restart" }, cause: "不允许使用", next: "工具权限" },
    { code: "loop_limit", detail: { field: "iterations" }, cause: "超出限制", next: "上限" },
    { code: "loop_not_found", detail: { loop_id: "loop-9" }, cause: "找不到这次循环记录", next: "刷新循环列表" }
  ];

  it.each(cases)("maps $code to visible cause and next step", async ({ code, detail, cause, next }) => {
    const call: RecordsToolInvoker = async () => {
      throw new ToolError(`${code}: machine sentence`, 200, null, true, "answered", { code, ...(detail ?? {}) });
    };
    let failure: ReturnType<typeof recordsFailureFrom> | null = null;
    try {
      await createRecordsApi(GRANT, call).list();
    } catch (thrown) {
      failure = recordsFailureFrom(thrown);
    }
    expect(failure?.code).toBe(code);
    const copy = failureCopy(failure!, trZh);
    expect(copy.text).toContain(cause);
    expect(copy.next).toContain(next);
  });

  it("maps an argument-level -32602 error carrying structured facts", async () => {
    const call: RecordsToolInvoker = async () => {
      throw new ToolError("the argument `title` is not what this tool takes", 200, -32602, true, "answered", { code: "record_invalid", field: "title", message: "title must be 1..=120 characters" });
    };
    let failure: ReturnType<typeof recordsFailureFrom> | null = null;
    try {
      await createRecordsApi(GRANT, call).save(FIELDS);
    } catch (thrown) {
      failure = recordsFailureFrom(thrown);
    }
    expect(failure).toMatchObject({ code: "record_invalid", field: "title" });
    const copy = failureCopy(failure!, trEn);
    expect(copy.text).toContain("field: title");
    expect(copy.next).toContain("16 KiB");
  });
});
