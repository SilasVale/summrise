import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Grant } from "../terminal";
import type { AiTask } from "./localAiModel";
import type { RecordsToolInvoker } from "./recordsApi";
import { useWorkbenchRecords } from "./useWorkbenchRecords";
import type { RecordFields } from "./dRecordsModel";

const GRANT: Grant = { deviceId: "dev-1", envelope: null };

const TASK = (id: string): AiTask => ({ id }) as AiTask;

const FIELDS: RecordFields = {
  title: "修复 checkout 布局并验证跳转",
  scenario: "结算页栅格错位时使用。",
  steps: ["复现错位", "修复栅格"],
  verification: "",
  notes: "",
  tags: ["checkout"],
  repro: null
};

const summary = (id: string, taskId: string | null, title = id) => ({
  id,
  title,
  tags: [],
  revision: 1,
  use_count: 0,
  updated_at_ms: 1_000,
  task_id: taskId,
  deleted: false,
  redacted: false
});

const page = (records: unknown[]) => ({
  records,
  count: records.length,
  total: records.length,
  limit: 50,
  deleted: false,
  usage: { active: records.length, active_max: 5_000, deleted: 0, deleted_max: 200 }
});

const SAVE_OK = { saved: true, id: "rec-new", revision: 1, redacted: false };

type Handler = (name: string, args: Record<string, unknown>) => unknown | Promise<unknown>;

function caller(handler: Handler): {
  call: RecordsToolInvoker;
  calls: { name: string; args: Record<string, unknown> }[];
} {
  const calls: { name: string; args: Record<string, unknown> }[] = [];
  const call: RecordsToolInvoker = async (grant, name, args) => {
    expect(grant).toEqual(GRANT);
    calls.push({ name, args });
    const value = await handler(name, args);
    return typeof value === "string" ? value : JSON.stringify(value);
  };
  return { call, calls };
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (cause: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

describe("useWorkbenchRecords", () => {
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it("seeds task-row counts from one list read and searches the selected task, without double-counting", async () => {
    const { call, calls } = caller((name) => {
      if (name === "records.list") {
        return page([
          summary("rec-a", "task-1"),
          summary("rec-b", "task-1"),
          summary("rec-c", "task-2"),
          summary("rec-unlinked", null)
        ]);
      }
      if (name === "records.search") return page([summary("rec-a", "task-1"), summary("rec-b", "task-1")]);
      throw new Error(`unexpected ${name}`);
    });
    const { result } = renderHook(() =>
      useWorkbenchRecords({ grant: GRANT, remote: false, task: TASK("task-1"), call })
    );
    await waitFor(() => expect(result.current.state).toBe("ok"));
    expect(calls.map((entry) => entry.name)).toEqual(["records.list", "records.search"]);
    expect(calls[0]?.args).toEqual({ limit: 50 });
    expect(calls[1]?.args).toEqual({ limit: 50, task_id: "task-1" });
    expect(result.current.records.map((chip) => chip.id)).toEqual(["rec-a", "rec-b"]);
    // The selected task's search count replaces the list seed instead of adding to it.
    expect(result.current.counts).toEqual({ "task-1": 2, "task-2": 1 });
    expect(result.current.error).toBeNull();
  });

  it("re-searches when the selected task changes and ignores a stale answer from the previous task", async () => {
    const pending = new Map<string, ReturnType<typeof deferred<unknown>>>();
    const { call, calls } = caller((name, args) => {
      if (name === "records.list") return page([summary("rec-1", "task-1"), summary("rec-2", "task-2")]);
      if (name === "records.search") {
        const taskId = String(args.task_id);
        const wait = deferred<unknown>();
        pending.set(taskId, wait);
        return wait.promise;
      }
      throw new Error(`unexpected ${name}`);
    });
    const props = (taskId: string) => ({ grant: GRANT, remote: false, task: TASK(taskId), call });
    const { result, rerender } = renderHook(({ taskId }: { taskId: string }) => useWorkbenchRecords(props(taskId)), {
      initialProps: { taskId: "task-1" }
    });
    await waitFor(() => expect(pending.has("task-1")).toBe(true));
    expect(calls.filter((entry) => entry.name === "records.list")).toHaveLength(1);
    rerender({ taskId: "task-2" });
    await waitFor(() => expect(pending.has("task-2")).toBe(true));
    expect(calls.filter((entry) => entry.name === "records.list")).toHaveLength(1);
    expect(calls.filter((entry) => entry.name === "records.search").map((entry) => entry.args.task_id)).toEqual(["task-1", "task-2"]);

    await act(async () => {
      pending.get("task-2")!.resolve(page([summary("rec-2", "task-2")]));
    });
    await waitFor(() => expect(result.current.records.map((chip) => chip.id)).toEqual(["rec-2"]));
    expect(result.current.counts).toEqual({ "task-1": 1, "task-2": 1 });
    // The first task's late answer must not overwrite the second task's selection.
    await act(async () => {
      pending.get("task-1")!.resolve(page([summary("rec-1", "task-1")]));
    });
    expect(result.current.records.map((chip) => chip.id)).toEqual(["rec-2"]);
  });

  it("makes no calls and keeps empty state when remote, without a grant, or without a task", async () => {
    const { call, calls } = caller(() => {
      throw new Error("records must not be called");
    });
    type HookProps = { grant: Grant | null; remote: boolean; task: AiTask | null };
    const initial: HookProps = { grant: GRANT, remote: true, task: TASK("task-1") };
    const { result, rerender } = renderHook(
      (props: HookProps) => useWorkbenchRecords({ ...props, call }),
      { initialProps: initial }
    );
    await act(async () => {
      await Promise.resolve();
    });
    expect(result.current.state).toBe("idle");
    expect(result.current.records).toEqual([]);
    expect(result.current.counts).toEqual({});
    rerender({ grant: null, remote: false, task: TASK("task-1") });
    await act(async () => {
      await Promise.resolve();
    });
    rerender({ grant: GRANT, remote: false, task: null });
    await act(async () => {
      await Promise.resolve();
    });
    expect(calls).toEqual([]);
    expect(result.current.state).toBe("idle");
    expect(result.current.counts).toEqual({});
  });

  it("clears loaded records/counts when a remote machine is selected", async () => {
    const { call, calls } = caller((name) => {
      if (name === "records.list") return page([summary("rec-1", "task-1")]);
      if (name === "records.search") return page([summary("rec-1", "task-1")]);
      throw new Error(`unexpected ${name}`);
    });
    const { result, rerender } = renderHook(
      (props: { remote: boolean }) => useWorkbenchRecords({ grant: GRANT, remote: props.remote, task: TASK("task-1"), call }),
      { initialProps: { remote: false } }
    );
    await waitFor(() => expect(result.current.state).toBe("ok"));
    expect(result.current.counts).toEqual({ "task-1": 1 });
    const before = calls.length;
    rerender({ remote: true });
    await waitFor(() => expect(result.current.state).toBe("idle"));
    expect(result.current.records).toEqual([]);
    expect(result.current.counts).toEqual({});
    expect(calls.length).toBe(before);
  });

  it("reports a failed read as a normalized failure and re-reads on retry", async () => {
    let failList = true;
    const { call, calls } = caller((name) => {
      if (name === "records.list") {
        if (failList) throw new Error("local service unavailable");
        return page([summary("rec-1", "task-1")]);
      }
      if (name === "records.search") return page([summary("rec-1", "task-1")]);
      throw new Error(`unexpected ${name}`);
    });
    const { result } = renderHook(() =>
      useWorkbenchRecords({ grant: GRANT, remote: false, task: TASK("task-1"), call })
    );
    await waitFor(() => expect(result.current.state).toBe("failed"));
    expect(result.current.error).toMatchObject({ kind: "transport", message: "local service unavailable" });
    // The search answer still loaded, so the thread keeps its records while the seed read failed;
    // the task's own count comes from the successful search.
    expect(result.current.records.map((chip) => chip.id)).toEqual(["rec-1"]);
    expect(result.current.counts).toEqual({ "task-1": 1 });
    failList = false;
    act(() => result.current.retry());
    await waitFor(() => expect(result.current.state).toBe("ok"));
    expect(result.current.error).toBeNull();
    expect(calls.filter((entry) => entry.name === "records.list")).toHaveLength(2);
    expect(calls.filter((entry) => entry.name === "records.search")).toHaveLength(2);
  });

  it("surfaces a failed search as failed with its code and retries both reads", async () => {
    let failSearch = true;
    const { call, calls } = caller((name) => {
      if (name === "records.list") return page([summary("rec-1", "task-1")]);
      if (name === "records.search") {
        if (failSearch) return { ok: false, error: { code: "records_unwritable", message: "disk unavailable" } };
        return page([summary("rec-1", "task-1")]);
      }
      throw new Error(`unexpected ${name}`);
    });
    const { result } = renderHook(() =>
      useWorkbenchRecords({ grant: GRANT, remote: false, task: TASK("task-1"), call })
    );
    await waitFor(() => expect(result.current.state).toBe("failed"));
    expect(result.current.error).toMatchObject({ kind: "refused", code: "records_unwritable", message: "disk unavailable" });
    expect(result.current.records).toEqual([]);
    failSearch = false;
    act(() => result.current.retry());
    await waitFor(() => expect(result.current.state).toBe("ok"));
    expect(result.current.records.map((chip) => chip.id)).toEqual(["rec-1"]);
    expect(calls.filter((entry) => entry.name === "records.list")).toHaveLength(2);
  });

  it("saves with the opening key and task id, then refreshes the selected task", async () => {
    const stored: unknown[] = [];
    const { call, calls } = caller((name, args) => {
      if (name === "records.list") return page(stored);
      if (name === "records.search") return page(stored.filter((row) => (row as { task_id: string }).task_id === args.task_id));
      if (name === "records.save") {
        stored.push(summary(String((args as { title: string }).title === FIELDS.title ? "rec-new" : "rec-x"), String(args.task_id), FIELDS.title));
        return SAVE_OK;
      }
      throw new Error(`unexpected ${name}`);
    });
    const { result } = renderHook(() =>
      useWorkbenchRecords({ grant: GRANT, remote: false, task: TASK("task-1"), call })
    );
    await waitFor(() => expect(result.current.state).toBe("ok"));
    let saved: unknown;
    await act(async () => {
      saved = await result.current.save(FIELDS, "operator-task:task-1:123-1");
    });
    expect(saved).toEqual({ ok: true, id: "rec-new", title: FIELDS.title });
    const saveCall = calls.find((entry) => entry.name === "records.save");
    expect(saveCall?.args).toMatchObject({
      key: "operator-task:task-1:123-1",
      task_id: "task-1",
      title: FIELDS.title,
      scenario: FIELDS.scenario,
      steps: FIELDS.steps
    });
    expect(saveCall?.args).not.toHaveProperty("repro");
    expect(calls.filter((entry) => entry.name === "records.search").at(-1)?.args).toEqual({ limit: 50, task_id: "task-1" });
    await waitFor(() => expect(result.current.records.map((chip) => chip.id)).toEqual(["rec-new"]));
    expect(result.current.counts).toEqual({ "task-1": 1 });
    expect(result.current.state).toBe("ok");
  });

  it("keeps a successful save visible by inserting the chip when the refresh read fails", async () => {
    let searches = 0;
    const { call } = caller((name) => {
      if (name === "records.list") return page([]);
      if (name === "records.search") {
        searches += 1;
        if (searches > 1) throw new Error("refresh unavailable");
        return page([]);
      }
      if (name === "records.save") return SAVE_OK;
      throw new Error(`unexpected ${name}`);
    });
    const { result } = renderHook(() =>
      useWorkbenchRecords({ grant: GRANT, remote: false, task: TASK("task-1"), call })
    );
    await waitFor(() => expect(result.current.state).toBe("ok"));
    await act(async () => {
      await result.current.save(FIELDS, "operator-task:task-1:123-1");
    });
    expect(result.current.state).toBe("ok");
    expect(result.current.records.map((chip) => chip.id)).toEqual(["rec-new"]);
    expect(result.current.records[0]?.title).toBe(FIELDS.title);
    expect(result.current.counts).toEqual({ "task-1": 1 });
  });

  it("returns the normalized save failure and leaves records/counts untouched", async () => {
    const { call } = caller((name) => {
      if (name === "records.list") return page([summary("rec-1", "task-1")]);
      if (name === "records.search") return page([summary("rec-1", "task-1")]);
      if (name === "records.save") return { ok: false, error: { code: "records_full", message: "active records are full", next: "delete old records" } };
      throw new Error(`unexpected ${name}`);
    });
    const { result } = renderHook(() =>
      useWorkbenchRecords({ grant: GRANT, remote: false, task: TASK("task-1"), call })
    );
    await waitFor(() => expect(result.current.state).toBe("ok"));
    let saved: unknown;
    await act(async () => {
      saved = await result.current.save(FIELDS, "operator-task:task-1:123-1");
    });
    expect(saved).toMatchObject({
      ok: false,
      error: { kind: "refused", code: "records_full", message: "active records are full", next: "delete old records" }
    });
    expect(result.current.records.map((chip) => chip.id)).toEqual(["rec-1"]);
    expect(result.current.counts).toEqual({ "task-1": 1 });
    expect(result.current.state).toBe("ok");
  });
});
