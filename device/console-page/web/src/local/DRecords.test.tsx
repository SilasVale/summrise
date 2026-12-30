import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { ToolError, type Grant } from "../terminal";
import { DRecords, type DRecordsProps } from "./DRecords";
import { resetLocaleForTest, setLocale } from "./locale";
import type { RecordsToolInvoker } from "./recordsApi";

const NOW = 1_767_078_200_000;
const DAY = 24 * 60 * 60 * 1000;
const GRANT: Grant = { deviceId: "dev-1", envelope: null };

type Wire = Record<string, unknown>;

const clone = <T,>(value: T): T => JSON.parse(JSON.stringify(value)) as T;

function blankRecord(patch: Wire = {}): Wire {
  return {
    schema_version: 1,
    id: "rec-new",
    revision: 1,
    title: "",
    scenario: "",
    steps: [],
    verification: "",
    notes: "",
    tags: [],
    repro: null,
    created_at_ms: NOW,
    updated_at_ms: NOW,
    machine_id: "dev-1",
    task_id: null,
    client: null,
    run_ids: [],
    source: "operator",
    author: { kind: "operator", name: "operator" },
    updated_by: { kind: "operator", name: "operator" },
    use_count: 0,
    last_used_at_ms: null,
    redacted: false,
    deleted: false,
    last_loop: null,
    active_loop: null,
    ...patch
  };
}

function recordWire(patch: Wire = {}): Wire {
  return blankRecord({
    id: "rec-1",
    revision: 3,
    title: "发布前检查本机页面",
    scenario: "准备发新版页面，需要确认门禁全过并推送时使用。",
    steps: ["运行 scripts/check.sh --fast 并看退出码", "运行 scripts/build-web.sh --check"],
    verification: "check.sh 输出 every command passed。",
    notes: "CI 有 concurrency：上一轮未完成前不要推新提交。",
    tags: ["runbook", "release", "page"],
    repro: {
      workspace_root: "C:\\work\\project",
      actions: [{ tool: "runs.exec", arguments: { command: "npm test", cwd: "C:\\work\\project\\app" }, expect: { exit_code: 0 } }]
    },
    created_at_ms: NOW - 3 * DAY,
    updated_at_ms: NOW - 2 * DAY,
    task_id: "task-1",
    client: { name: "local-ai", version: "0.1.0" },
    run_ids: ["run-1", "run-2"],
    source: "ai",
    author: { kind: "ai", name: "local-ai" },
    updated_by: { kind: "ai", name: "local-ai" },
    use_count: 4,
    last_used_at_ms: NOW - 3600_000,
    last_loop: { loop_id: "loop-1", state: "ok", at_ms: NOW - 3600_000, record_revision: 3 },
    ...patch
  });
}

function failedLoopWire(patch: Wire = {}): Wire {
  const failedIteration = {
    iteration: 3,
    started_at_ms: NOW - 120_000,
    duration_ms: 1_400,
    ok: false,
    actions: [
      { tool: "runs.exec", outcome: "failed", exit_code: 1, run_id: "run-9", error: "exit status 1" },
      { tool: "files.read", outcome: "ok" }
    ],
    failure_preview: "AssertionError: expected 1 to be 0"
  };
  return {
    loop_id: "loop-1",
    state: "failed",
    record_id: "rec-1",
    record_title: "发布前检查本机页面",
    record_revision: 2,
    iterations: 3,
    iteration: 3,
    completed_iterations: 3,
    failures: 1,
    failed_iteration: 3,
    last_error: "npm test failed",
    started_at_ms: NOW - 150_000,
    ended_at_ms: NOW - 118_000,
    stop_reason: "failed",
    stop_on_failure: true,
    started_by: "local-ai",
    task_id: "task-2",
    actions_count: 2,
    iterations_log: [failedIteration],
    last_iteration: failedIteration,
    failed_iteration_log: failedIteration,
    ...patch
  };
}

function runningLoopWire(patch: Wire = {}): Wire {
  return {
    loop_id: "loop-1",
    state: "running",
    record_id: "rec-1",
    record_title: "发布前检查本机页面",
    record_revision: 3,
    iterations: 5,
    iteration: 2,
    completed_iterations: 1,
    failures: 1,
    failed_iteration: 1,
    last_error: null,
    started_at_ms: NOW - 35_000,
    ended_at_ms: null,
    stop_reason: null,
    stop_on_failure: true,
    started_by: "local-ai",
    task_id: "task-1",
    actions_count: 1,
    iterations_log: [
      {
        iteration: 1,
        started_at_ms: NOW - 35_000,
        duration_ms: 1_000,
        ok: false,
        actions: [{ tool: "runs.exec", outcome: "failed", exit_code: 1, error: "exit status 1" }],
        failure_preview: "first iteration failed"
      }
    ],
    ...patch
  };
}

function toolFailure(code: string, data: Wire = {}): ToolError {
  return new ToolError(`records: ${code}: refused; next: ${String(data.next ?? "")}`, 200, null, true, "answered", { code, ...data });
}

type WorldOptions = {
  records?: Wire[];
  deleted?: Wire[];
  loops?: Wire[];
  usage?: Wire;
  overrides?: Record<string, (args: Record<string, unknown>, fallback: () => Promise<unknown>) => unknown | Promise<unknown>>;
};

type World = {
  records: Wire[];
  deleted: Wire[];
  loops: Wire[];
  usageOverride: Wire;
  calls: { name: string; args: Record<string, unknown> }[];
  call: RecordsToolInvoker;
  overrides: WorldOptions["overrides"];
};

function summarize(record: Wire): Wire {
  const loop = record.last_loop as Wire | null | undefined;
  return {
    id: record.id,
    title: record.title,
    scenario_preview: String(record.scenario ?? "").slice(0, 160),
    tags: record.tags ?? [],
    revision: record.revision,
    source: record.source,
    author: record.author,
    use_count: record.use_count ?? 0,
    last_used_at_ms: record.last_used_at_ms ?? null,
    updated_at_ms: record.updated_at_ms,
    task_id: record.task_id ?? null,
    machine_id: record.machine_id ?? null,
    deleted: record.deleted === true,
    redacted: record.redacted === true,
    has_repro: record.repro != null,
    last_loop_state: loop?.state ?? null,
    last_loop_at_ms: loop?.at_ms ?? null
  };
}

function makeWorld(options: WorldOptions = {}): World {
  const world: World = {
    records: (options.records ?? []).map(clone),
    deleted: (options.deleted ?? []).map(clone),
    loops: (options.loops ?? []).map(clone),
    usageOverride: options.usage ?? {},
    calls: [],
    overrides: options.overrides ?? {},
    call: async () => ""
  };

  const usageOf = (): Wire => ({
    active: world.records.length,
    active_max: 5_000,
    active_bytes: 1024 * 1024,
    active_max_bytes: 64 * 1024 * 1024,
    deleted: world.deleted.length,
    deleted_max: 200,
    deleted_bytes: 0,
    deleted_max_bytes: 8 * 1024 * 1024,
    skipped_lines: 0,
    compaction_failures: 0,
    compaction_pending: false,
    ...world.usageOverride
  });

  const findAny = (id: string): { record: Wire; bucket: "records" | "deleted"; index: number } | null => {
    for (const bucket of ["records", "deleted"] as const) {
      const index = world[bucket].findIndex((record) => record.id === id);
      if (index >= 0) return { record: world[bucket][index]!, bucket, index };
    }
    return null;
  };

  const conflict = (id: string, action: string, record: Wire) =>
    toolFailure("record_conflict", {
      id,
      action,
      current_revision: record.revision,
      deleted: record.deleted === true,
      next: "call records.get to read the current revision, then retry with it"
    });

  const defaultHandler = async (name: string, args: Record<string, unknown>): Promise<unknown> => {
    switch (name) {
      case "records.list": {
        const deleted = args.deleted === true;
        const rows = (deleted ? world.deleted : world.records).map(summarize);
        return { records: rows, count: rows.length, total: rows.length, limit: 50, deleted, usage: usageOf() };
      }
      case "records.search": {
        const deleted = args.deleted === true;
        const query = typeof args.query === "string" ? args.query.trim().toLowerCase() : "";
        const tags = Array.isArray(args.tags) ? args.tags.map(String) : [];
        let rows = (deleted ? world.deleted : world.records).slice();
        if (query !== "") {
          rows = rows.filter((record) =>
            [String(record.title), String(record.scenario), (record.tags as string[]).join(" "), (record.steps as string[]).join(" ")]
              .join(" ")
              .toLowerCase()
              .includes(query)
          );
        }
        if (tags.length > 0) {
          rows = rows.filter((record) => tags.every((tag) => (record.tags as string[]).some((own) => own.toLowerCase() === tag.toLowerCase())));
        }
        const summaries = rows.map(summarize);
        return { records: summaries, count: summaries.length, total: summaries.length, limit: 50, deleted, usage: usageOf() };
      }
      case "records.get": {
        const id = String(args.id ?? "");
        const found = findAny(id);
        if (!found) throw toolFailure("record_not_found", { id, well_formed: true, next: "use records.search or records.list to find the id" });
        return clone(found.record);
      }
      case "records.save": {
        const id = `rec-new-${world.records.length + world.deleted.length + 1}`;
        const created = blankRecord({
          id,
          title: args.title,
          scenario: args.scenario,
          steps: args.steps,
          verification: args.verification ?? "",
          notes: args.notes ?? "",
          tags: args.tags ?? [],
          repro: args.repro ?? null,
          created_at_ms: NOW,
          updated_at_ms: NOW,
          author: { kind: "operator", name: "operator" },
          updated_by: { kind: "operator", name: "operator" }
        });
        world.records.unshift(created);
        return { saved: true, id, revision: 1, title: created.title, redacted: false, created_at_ms: NOW, updated_at_ms: NOW };
      }
      case "records.update": {
        const id = String(args.id ?? "");
        const found = findAny(id);
        if (!found) throw toolFailure("record_not_found", { id, well_formed: true, next: "use records.search or records.list to find the id" });
        if (found.record.revision !== args.revision) throw conflict(id, "update", found.record);
        for (const key of ["title", "scenario", "steps", "verification", "notes", "tags"]) {
          if (args[key] !== undefined) found.record[key] = clone(args[key]);
        }
        if ("repro" in args) found.record.repro = args.repro === null ? null : clone(args.repro);
        found.record.revision = Number(found.record.revision) + 1;
        found.record.updated_at_ms = NOW;
        found.record.updated_by = { kind: "operator", name: "operator" };
        return { updated: true, id, revision: found.record.revision, redacted: false, updated_at_ms: NOW };
      }
      case "records.delete": {
        const id = String(args.id ?? "");
        const found = findAny(id);
        if (!found) throw toolFailure("record_not_found", { id, well_formed: true, next: "use records.search or records.list to find the id" });
        if (found.record.revision !== args.revision) throw conflict(id, "delete", found.record);
        if (found.bucket === "deleted") return { deleted: true, id, revision: found.record.revision };
        found.record.revision = Number(found.record.revision) + 1;
        found.record.deleted = true;
        found.record.updated_at_ms = NOW;
        world.records.splice(found.index, 1);
        world.deleted.unshift(found.record);
        return { deleted: true, id, revision: found.record.revision };
      }
      case "records.restore": {
        const id = String(args.id ?? "");
        const found = findAny(id);
        if (!found) throw toolFailure("record_not_found", { id, well_formed: true, next: "use records.search or records.list to find the id" });
        if (found.record.revision !== args.revision) throw conflict(id, "restore", found.record);
        if (found.bucket === "records") return { restored: true, id, revision: found.record.revision, deleted: false };
        found.record.revision = Number(found.record.revision) + 1;
        found.record.deleted = false;
        found.record.updated_at_ms = NOW;
        world.deleted.splice(found.index, 1);
        world.records.unshift(found.record);
        return { restored: true, id, revision: found.record.revision, deleted: false, updated_at_ms: NOW };
      }
      case "records.manage": {
        const id = String(args.id ?? "");
        const found = findAny(id);
        if (!found) throw toolFailure("record_not_found", { id, well_formed: true, next: "use records.search or records.list to find the id" });
        if (found.bucket === "records") {
          throw toolFailure("record_state", { id, action: "purge", current_revision: found.record.revision, deleted: false, next: "use records.delete first to move the record to the recycle bin, then purge it" });
        }
        world.deleted.splice(found.index, 1);
        return { purged: true, id, title: found.record.title };
      }
      case "loops.list": {
        return { loops: clone(world.loops), count: world.loops.length, limit: 50 };
      }
      case "loops.status": {
        const loop = world.loops.find((item) => item.loop_id === args.loop_id);
        if (!loop) throw toolFailure("loop_not_found", { loop_id: args.loop_id, next: "use loops.list to see the retained loops" });
        return clone(loop);
      }
      case "loops.stop": {
        const loop = world.loops.find((item) => item.loop_id === args.loop_id);
        if (!loop) throw toolFailure("loop_not_found", { loop_id: args.loop_id, next: "use loops.list to see the retained loops" });
        loop.state = "stopped";
        loop.ended_at_ms = NOW;
        loop.stop_reason = "stop_requested";
        return {
          loop_id: loop.loop_id,
          state: "stopped",
          stop_requested: true,
          already_terminal: false,
          completed_iterations: loop.completed_iterations ?? 0,
          failures: loop.failures ?? 0
        };
      }
      default:
        throw new Error(`unexpected tool ${name}`);
    }
  };

  world.call = async (_grant, name, args) => {
    world.calls.push({ name, args: clone(args) });
    const override = world.overrides?.[name];
    const value = override ? await override(args, () => defaultHandler(name, args)) : await defaultHandler(name, args);
    return typeof value === "string" ? value : JSON.stringify(value);
  };

  return world;
}

function renderRecords(world: World, extra: Partial<DRecordsProps> = {}) {
  return render(<DRecords grant={GRANT} callTool={world.call} nowMs={NOW} {...extra} />);
}

async function waitRow(container: HTMLElement, id: string): Promise<HTMLButtonElement> {
  let found: HTMLButtonElement | null = null;
  await waitFor(() => {
    found = container.querySelector<HTMLButtonElement>(`[data-lf-records-row="${id}"]`);
    expect(found).not.toBeNull();
  });
  return found!;
}

async function waitDetail(title: string): Promise<HTMLElement> {
  return await screen.findByRole("heading", { level: 2, name: title });
}

function queryRows(container: HTMLElement): string[] {
  return Array.from(container.querySelectorAll<HTMLElement>("[data-lf-records-row]")).map((element) => element.getAttribute("data-lf-records-row") ?? "");
}

// Built from escapes so a source-wide residue scan never matches the assertion list itself.
const FORBIDDEN = ["\u5f85\u6821\u5bf9", "\u5df2\u6821\u5bf9", "\u6279\u51c6", "\u542f\u7528\u6302\u673a", "\u4eba\u5de5\u786e\u8ba4"];
const FORBIDDEN_PATTERN = new RegExp(FORBIDDEN.join("|"));

describe("DRecords list, detail and filters", () => {
  it("loads the list, selects the first record once and draws the full detail with provenance and repro", async () => {
    const world = makeWorld({ records: [recordWire()] });
    const { container } = renderRecords(world);
    const row = await waitRow(container, "rec-1");
    await waitDetail("发布前检查本机页面");

    expect(row.textContent).toContain("已复现");
    expect(row.textContent).toContain("使用 4 次");
    expect(row.textContent).toContain("2 天前");
    expect(row.textContent).toContain("runbook");
    expect(row.textContent).toContain("准备发新版页面");
    expect(row.textContent).toContain("有复现动作");

    expect(world.calls.map((call) => call.name)).toContain("records.list");
    expect(world.calls.some((call) => call.name === "loops.list")).toBe(true);
    expect(world.calls.some((call) => call.name === "records.get" && call.args.id === "rec-1")).toBe(true);

    const detail = container.querySelector<HTMLElement>("[data-lf-records-detail-body]")!;
    expect(within(detail).getByText("准备发新版页面，需要确认门禁全过并推送时使用。")).toBeInTheDocument();
    expect(within(detail).getByText("运行 scripts/check.sh --fast 并看退出码")).toBeInTheDocument();
    expect(within(detail).getByText("运行 scripts/build-web.sh --check")).toBeInTheDocument();
    expect(within(detail).getByText("check.sh 输出 every command passed。")).toBeInTheDocument();
    expect(within(detail).getByText(/CI 有 concurrency/)).toBeInTheDocument();
    expect(within(detail).getByText("上次循环：已复现", { exact: false })).toBeInTheDocument();

    const provenance = container.querySelector<HTMLElement>("[data-lf-records-provenance]")!;
    expect(provenance.textContent).toContain("AI · local-ai");
    expect(provenance.textContent).toContain("AI 记录");
    expect(provenance.textContent).toContain("task-1");
    expect(provenance.textContent).toContain("run-1");
    expect(provenance.textContent).toContain("local-ai 0.1.0");
    expect(provenance.textContent).toContain("4 次");
    expect(container.querySelector("[data-lf-records-detail-body]")?.textContent).toContain("revision 3");

    const repro = container.querySelector<HTMLElement>("[data-lf-records-repro]")!;
    expect(repro.textContent).toContain("C:\\work\\project");
    expect(repro.textContent).toContain("runs.exec");
    expect(repro.textContent).toContain("exit_code = 0");
    expect(repro.textContent).toContain("npm test");
    // No control that starts a loop from the page.
    expect(within(repro).queryByRole("button")).toBeNull();
    expect(screen.getByRole("button", { name: "编辑" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "复制 Markdown" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "删除" })).toBeInTheDocument();
  });

  it("searches through records.search (full text on the machine), filters immediately and clears back to the list", async () => {
    const world = makeWorld({
      records: [recordWire(), recordWire({ id: "rec-2", title: "修复登录失败", scenario: "登录页 500 时使用", tags: ["auth"], updated_at_ms: NOW - DAY })]
    });
    const { container } = renderRecords(world);
    await waitRow(container, "rec-1");
    await waitRow(container, "rec-2");

    const search = screen.getByLabelText("搜索操作档案") as HTMLInputElement;
    fireEvent.change(search, { target: { value: "登录" } });
    // Immediate local filter over the loaded summaries, before the debounced search answers.
    expect(queryRows(container)).toEqual(["rec-2"]);
    await waitFor(() => expect(world.calls.some((call) => call.name === "records.search" && call.args.query === "登录")).toBe(true));
    expect(world.calls.find((call) => call.name === "records.search" && call.args.query === "登录")?.args).toMatchObject({ limit: 50 });

    fireEvent.change(search, { target: { value: "根本不存在的词" } });
    await waitFor(() => expect(container.querySelector('[data-lf-records-empty="filter"]')).not.toBeNull());
    expect(container.querySelector('[data-lf-records-empty="filter"]')?.textContent).toContain("没有匹配的档案");
    await waitFor(() => expect(world.calls.some((call) => call.name === "records.search" && call.args.query === "根本不存在的词")).toBe(true));

    fireEvent.click(screen.getAllByRole("button", { name: "清除搜索和标签" })[0]!);
    await waitRow(container, "rec-1");
    await waitRow(container, "rec-2");
    expect((screen.getByLabelText("搜索操作档案") as HTMLInputElement).value).toBe("");
  });

  it("filters by status (last loop failed), by tags (all must match) and switches between recent and most-used order", async () => {
    const world = makeWorld({
      records: [
        recordWire({ id: "rec-1", use_count: 4, updated_at_ms: NOW - 2 * DAY, tags: ["release", "page"] }),
        recordWire({
          id: "rec-2",
          title: "修复登录失败",
          scenario: "登录页 500 时使用",
          tags: ["release", "auth"],
          use_count: 9,
          updated_at_ms: NOW - 3 * DAY,
          last_loop: { loop_id: "loop-2", state: "failed", failed_iteration: 2, at_ms: NOW - 60_000, record_revision: 2 }
        }),
        recordWire({ id: "rec-3", title: "清理临时文件", scenario: "磁盘满时使用", tags: ["page"], use_count: 1, updated_at_ms: NOW - DAY })
      ],
      loops: [failedLoopWire({ loop_id: "loop-2", record_id: "rec-2", failed_iteration: 2, record_revision: 2, record_title: "修复登录失败" })]
    });
    const { container } = renderRecords(world);
    await waitRow(container, "rec-1");
    await waitRow(container, "rec-2");
    await waitRow(container, "rec-3");

    // Recent order first.
    expect(queryRows(container)).toEqual(["rec-3", "rec-1", "rec-2"]);

    fireEvent.click(screen.getByRole("button", { name: "最常使用" }));
    expect(queryRows(container)).toEqual(["rec-2", "rec-1", "rec-3"]);
    expect(screen.getByRole("button", { name: "最常使用" })).toHaveAttribute("aria-pressed", "true");
    fireEvent.click(screen.getByRole("button", { name: "最近更新" }));
    expect(queryRows(container)).toEqual(["rec-3", "rec-1", "rec-2"]);

    fireEvent.change(screen.getByLabelText("按状态筛选"), { target: { value: "failed" } });
    await waitFor(() => expect(queryRows(container)).toEqual(["rec-2"]));
    expect(container.querySelector('[data-lf-records-row="rec-2"]')?.textContent).toContain("上次循环失败 · 第 2 次");

    fireEvent.change(screen.getByLabelText("按状态筛选"), { target: { value: "all" } });
    await waitRow(container, "rec-1");

    const tag = (name: string) => container.querySelector<HTMLButtonElement>(`[data-lf-records-tag="${name}"]`)!;
    fireEvent.click(tag("release"));
    await waitFor(() => expect(queryRows(container)).toEqual(["rec-1", "rec-2"]));
    fireEvent.click(tag("auth"));
    await waitFor(() => expect(queryRows(container)).toEqual(["rec-2"]));
    expect(tag("release")).toHaveAttribute("aria-pressed", "true");
    expect(tag("auth")).toHaveAttribute("aria-pressed", "true");
    fireEvent.click(tag("release"));
    await waitFor(() => expect(queryRows(container)).toEqual(["rec-2"]));
    fireEvent.click(tag("auth"));
    await waitFor(() => expect(queryRows(container)).toEqual(["rec-3", "rec-1", "rec-2"]));
  });

  it("distinguishes an empty store, an empty recycle bin and no failed records", async () => {
    const empty = makeWorld();
    const first = renderRecords(empty);
    await waitFor(() => expect(first.container.querySelector('[data-lf-records-empty="all"]')).not.toBeNull());
    expect(first.container.querySelector('[data-lf-records-empty="all"]')?.textContent).toContain("还没有操作档案");
    expect(first.container.querySelector('[data-lf-records-empty="all"]')?.textContent).toContain("点「新建」");
    expect(first.container.querySelectorAll("[data-lf-records-row]")).toHaveLength(0);
    expect(empty.calls.some((call) => call.name === "records.get")).toBe(false);
    first.unmount();

    const world = makeWorld({ records: [recordWire()] });
    const second = renderRecords(world);
    await waitRow(second.container, "rec-1");
    fireEvent.change(screen.getByLabelText("按状态筛选"), { target: { value: "deleted" } });
    await waitFor(() => expect(second.container.querySelector('[data-lf-records-empty="deleted"]')).not.toBeNull());
    expect(second.container.querySelector('[data-lf-records-empty="deleted"]')?.textContent).toContain("回收站是空的");
    expect(second.container.querySelector("[data-lf-records-trash-note]")?.textContent).toContain("200 条或 8 MiB");

    fireEvent.change(screen.getByLabelText("按状态筛选"), { target: { value: "failed" } });
    await waitFor(() => expect(second.container.querySelector('[data-lf-records-empty="failed"]')).not.toBeNull());
    expect(second.container.querySelector('[data-lf-records-empty="failed"]')?.textContent).toContain("没有上次循环失败的档案");
  });

  it("shows the loading skeleton until the list answers", async () => {
    let release: (() => void) | null = null;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    const world = makeWorld({
      records: [recordWire()],
      overrides: {
        "records.list": async (args, fallback) => {
          if (args.deleted !== true) await gate;
          return await fallback();
        }
      }
    });
    const { container } = renderRecords(world);
    expect(container.querySelector('[data-lf-records-state="loading"]')).not.toBeNull();
    expect(container.querySelector('[data-lf-records-state="loading"]')?.textContent).toContain("正在读取操作档案");
    expect(container.querySelectorAll("[data-lf-records-row]")).toHaveLength(0);

    await act(async () => {
      release!();
    });
    await waitRow(container, "rec-1");
    expect(container.querySelector('[data-lf-records-state="loading"]')).toBeNull();
  });

  it("shows a list error with cause, next step, raw answer and a working retry", async () => {
    let failOnce = true;
    const world = makeWorld({
      records: [recordWire()],
      overrides: {
        "records.list": async (args, fallback) => {
          if (args.deleted !== true && failOnce) {
            failOnce = false;
            throw toolFailure("records_unwritable", {
              message: "the records journal is not writable: disk full",
              next: "check the data directory permissions and free disk space, then retry"
            });
          }
          return await fallback();
        }
      }
    });
    const { container } = renderRecords(world);
    await waitFor(() => expect(container.querySelector('[data-lf-records-state="error"]')).not.toBeNull());
    const errorState = container.querySelector<HTMLElement>('[data-lf-records-state="error"]')!;
    expect(errorState.querySelector('[data-lf-records-error="records_unwritable"]')).not.toBeNull();
    expect(errorState.textContent).toContain("档案文件写入失败");
    expect(errorState.textContent).toContain("下一步：");
    expect(errorState.textContent).toContain("数据目录");
    expect(errorState.textContent).toContain("机器的原始应答");
    expect(errorState.textContent).toContain("disk full");

    fireEvent.click(within(errorState).getByRole("button", { name: "重试" }));
    await waitRow(container, "rec-1");
    expect(container.querySelector('[data-lf-records-state="error"]')).toBeNull();
  });

  it("warns when active records are full and when corrupt journal lines were skipped", async () => {
    const world = makeWorld({ records: [recordWire()], usage: { active: 5_000, active_max: 5_000, skipped_lines: 3 } });
    const { container } = renderRecords(world);
    await waitRow(container, "rec-1");
    expect(container.querySelector('[data-lf-records-usage]')?.textContent).toContain("5,000 / 5,000 条");
    const full = container.querySelector<HTMLElement>('[data-lf-records-full="true"]')!;
    expect(full).not.toBeNull();
    expect(full.textContent).toContain("活跃档案已满");
    expect(full.textContent).toContain("删除旧的或低价值档案");

    const corrupt = container.querySelector<HTMLDetailsElement>('[data-lf-records-corrupt="3"]')!;
    expect(corrupt).not.toBeNull();
    expect(corrupt.querySelector("summary")?.textContent).toContain("有 3 行损坏/截断的日志被跳过");
    fireEvent.click(corrupt.querySelector("summary")!);
    expect(corrupt.textContent).toContain("启动回放时跳过了 3 行");
  });
});

describe("DRecords create and edit", () => {
  it("validates the create form field by field, then saves the new record with repro and selects it", async () => {
    const world = makeWorld();
    const { container } = renderRecords(world);
    await waitFor(() => expect(container.querySelector('[data-lf-records-empty="all"]')).not.toBeNull());

    fireEvent.click(container.querySelector<HTMLButtonElement>("[data-lf-records-new]")!);
    const dialog = await screen.findByRole("dialog", { name: "新建操作档案" });

    fireEvent.click(within(dialog).getByRole("button", { name: "保存档案" }));
    expect(within(dialog).getByText(/标题必填/)).toBeInTheDocument();
    expect(within(dialog).getByText(/场景必填/)).toBeInTheDocument();
    expect(within(dialog).getByText(/至少写 1 条步骤/)).toBeInTheDocument();
    expect(within(dialog).getByLabelText("标题")).toHaveAttribute("aria-invalid", "true");
    expect(world.calls.some((call) => call.name === "records.save")).toBe(false);

    // Typing clears the field error.
    fireEvent.change(within(dialog).getByLabelText("标题"), { target: { value: "新档案标题" } });
    expect(within(dialog).queryByText(/标题必填/)).toBeNull();

    fireEvent.change(within(dialog).getByLabelText("场景"), { target: { value: "部署新版本之前使用。" } });
    fireEvent.change(within(dialog).getByLabelText("步骤（每行一条）"), { target: { value: "运行 check.sh\n运行 build-web.sh --check" } });
    fireEvent.change(within(dialog).getByLabelText("验证（可选）"), { target: { value: "全部通过" } });
    fireEvent.change(within(dialog).getByLabelText("注意（可选）"), { target: { value: "先看 CI" } });
    fireEvent.change(within(dialog).getByLabelText("标签（逗号分隔，可选）"), { target: { value: "release, page, Release" } });
    fireEvent.change(within(dialog).getByLabelText("工作目录（workspace_root）"), { target: { value: "C:\\work\\new" } });
    fireEvent.change(within(dialog).getByLabelText("动作数组（JSON，1–20 个）"), {
      target: { value: '[{"tool":"runs.exec","arguments":{"command":"npm test"},"expect":{"exit_code":0}}]' }
    });

    fireEvent.click(within(dialog).getByRole("button", { name: "保存档案" }));
    await waitFor(() => expect(world.calls.some((call) => call.name === "records.save")).toBe(true));
    const save = world.calls.find((call) => call.name === "records.save")!;
    expect(save.args).toEqual({
      title: "新档案标题",
      scenario: "部署新版本之前使用。",
      steps: ["运行 check.sh", "运行 build-web.sh --check"],
      verification: "全部通过",
      notes: "先看 CI",
      tags: ["release", "page"],
      repro: { workspace_root: "C:\\work\\new", actions: [{ tool: "runs.exec", arguments: { command: "npm test" }, expect: { exit_code: 0 } }] }
    });

    await waitDetail("新档案标题");
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "新建操作档案" })).toBeNull());
    expect(container.querySelector('[data-lf-records-flash="ok"]')?.textContent).toContain("已保存新档案");
    expect(await waitRow(container, "rec-new-1")).toBeTruthy();
    expect(world.calls.some((call) => call.name === "records.get" && call.args.id === "rec-new-1")).toBe(true);
  });

  it("rejects an invalid repro block in the edit form before calling the machine", async () => {
    const world = makeWorld({ records: [recordWire()] });
    const { container } = renderRecords(world);
    await waitRow(container, "rec-1");
    await waitDetail("发布前检查本机页面");

    fireEvent.click(screen.getByRole("button", { name: "编辑" }));
    const dialog = await screen.findByRole("dialog", { name: "编辑操作档案" });
    fireEvent.change(within(dialog).getByLabelText("动作数组（JSON，1–20 个）"), { target: { value: '[{"tool":"runs.exec","arguments":{},' } });
    fireEvent.click(within(dialog).getByRole("button", { name: "保存修改" }));
    await waitFor(() => expect(within(dialog).getByText(/不是合法 JSON/)).toBeInTheDocument());
    expect(world.calls.some((call) => call.name === "records.update")).toBe(false);
  });

  it("edits a record with its current revision and keeps the repro content on update", async () => {
    const world = makeWorld({ records: [recordWire()] });
    const { container } = renderRecords(world);
    await waitRow(container, "rec-1");
    await waitDetail("发布前检查本机页面");

    fireEvent.click(screen.getByRole("button", { name: "编辑" }));
    const dialog = await screen.findByRole("dialog", { name: "编辑操作档案" });
    expect(within(dialog).getByText(/当前 revision：/)).toHaveTextContent("当前 revision：3");
    fireEvent.change(within(dialog).getByLabelText("标题"), { target: { value: "更新后的标题" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "保存修改" }));

    await waitFor(() => expect(world.calls.some((call) => call.name === "records.update")).toBe(true));
    const update = world.calls.find((call) => call.name === "records.update")!;
    expect(update.args).toMatchObject({
      id: "rec-1",
      revision: 3,
      title: "更新后的标题",
      scenario: "准备发新版页面，需要确认门禁全过并推送时使用。",
      steps: ["运行 scripts/check.sh --fast 并看退出码", "运行 scripts/build-web.sh --check"],
      tags: ["runbook", "release", "page"],
      repro: { workspace_root: "C:\\work\\project", actions: [{ tool: "runs.exec", arguments: { command: "npm test", cwd: "C:\\work\\project\\app" }, expect: { exit_code: 0 } }] }
    });
    await waitDetail("更新后的标题");
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "编辑操作档案" })).toBeNull());
    expect(container.querySelector('[data-lf-records-flash="ok"]')?.textContent).toContain("已保存修改");
    expect(world.calls.some((call) => call.name === "records.get" && call.args.id === "rec-1")).toBe(true);
  });

  it("on a stale revision shows the conflict and latest revision, reloads explicitly, then saves with the new revision", async () => {
    const world = makeWorld({ records: [recordWire()] });
    const { container } = renderRecords(world);
    await waitRow(container, "rec-1");
    await waitDetail("发布前检查本机页面");

    fireEvent.click(screen.getByRole("button", { name: "编辑" }));
    const dialog = await screen.findByRole("dialog", { name: "编辑操作档案" });

    // Another writer changes the record while the form is open.
    world.records[0]!.revision = 5;
    world.records[0]!.title = "别人改的标题";
    fireEvent.change(within(dialog).getByLabelText("标题"), { target: { value: "我的修改" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "保存修改" }));

    await waitFor(() => expect(within(dialog).getByText(/最新 revision 为 5/)).toBeInTheDocument());
    expect(within(dialog).getByText(/下一步：/).textContent).toContain("载入最新版本");
    expect(within(dialog).getByRole("button", { name: "重新载入最新版本" })).toBeInTheDocument();
    // The stale save was rejected and the draft is not silently replaced.
    expect(world.calls.filter((call) => call.name === "records.update")).toHaveLength(1);
    expect((within(dialog).getByLabelText("标题") as HTMLInputElement).value).toBe("我的修改");

    fireEvent.click(within(dialog).getByRole("button", { name: "重新载入最新版本" }));
    await waitFor(() => expect((within(dialog).getByLabelText("标题") as HTMLInputElement).value).toBe("别人改的标题"));
    expect(within(dialog).getByText(/已载入最新版本（revision 5）/)).toBeInTheDocument();
    expect(within(dialog).getByText(/当前 revision：/)).toHaveTextContent("当前 revision：5");

    fireEvent.change(within(dialog).getByLabelText("标题"), { target: { value: "最终标题" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "保存修改" }));
    await waitFor(() => expect(world.calls.filter((call) => call.name === "records.update")).toHaveLength(2));
    const updates = world.calls.filter((call) => call.name === "records.update");
    expect(updates[0]!.args).toMatchObject({ revision: 3, title: "我的修改" });
    expect(updates[1]!.args).toMatchObject({ revision: 5, title: "最终标题" });
    await waitDetail("最终标题");
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "编辑操作档案" })).toBeNull());
    expect(world.records[0]!.revision).toBe(6);
  });
});

describe("DRecords delete, restore and permanent delete", () => {
  it("asks before deleting, focuses Cancel by default, closes on Escape, and moves the record to the recycle bin on confirm", async () => {
    const world = makeWorld({ records: [recordWire(), recordWire({ id: "rec-2", title: "另一条档案", updated_at_ms: NOW - DAY })] });
    const { container } = renderRecords(world);
    await waitRow(container, "rec-1");
    await waitRow(container, "rec-2");
    await waitDetail("发布前检查本机页面");

    fireEvent.click(screen.getByRole("button", { name: "删除" }));
    let dialog = await screen.findByRole("dialog", { name: "移到回收站？" });
    expect(within(dialog).getByText(/发布前检查本机页面/)).toBeInTheDocument();
    expect(within(dialog).getByText(/不会立即消失/)).toBeInTheDocument();
    await waitFor(() => expect(within(dialog).getByRole("button", { name: "取消" })).toHaveFocus());

    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "移到回收站？" })).toBeNull());
    expect(world.calls.some((call) => call.name === "records.delete")).toBe(false);

    fireEvent.click(screen.getByRole("button", { name: "删除" }));
    dialog = await screen.findByRole("dialog", { name: "移到回收站？" });
    fireEvent.click(within(dialog).getByRole("button", { name: "移到回收站" }));
    await waitFor(() => expect(world.calls.some((call) => call.name === "records.delete")).toBe(true));
    expect(world.calls.find((call) => call.name === "records.delete")!.args).toEqual({ id: "rec-1", revision: 3 });
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "移到回收站？" })).toBeNull());
    expect(container.querySelector('[data-lf-records-flash="ok"]')?.textContent).toContain("移到回收站");
    await waitFor(() => expect(container.querySelector('[data-lf-records-row="rec-1"]')).toBeNull());
    await waitRow(container, "rec-2");
  });

  it("in the recycle bin: permanent delete asks first with Cancel focused, and only then purges", async () => {
    const world = makeWorld({ deleted: [recordWire({ id: "rec-del", title: "回收站档案", revision: 4, deleted: true, updated_at_ms: NOW - DAY })] });
    const { container } = renderRecords(world);
    // Nothing active yet: switch to the recycle bin, then pick the deleted record.
    await waitFor(() => expect(container.querySelector('[data-lf-records-empty="all"]')).not.toBeNull());
    fireEvent.change(screen.getByLabelText("按状态筛选"), { target: { value: "deleted" } });
    const row = await waitRow(container, "rec-del");
    expect(row.textContent).toContain("已删除");
    fireEvent.click(row);
    await waitDetail("回收站档案");

    expect(screen.getByRole("button", { name: "恢复" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "编辑" })).toBeNull();
    expect(screen.queryByRole("button", { name: "复制 Markdown" })).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "永久删除" }));
    let dialog = await screen.findByRole("dialog", { name: "永久删除这条档案？" });
    await waitFor(() => expect(within(dialog).getByRole("button", { name: "取消" })).toHaveFocus());
    fireEvent.click(within(dialog).getByRole("button", { name: "取消" }));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "永久删除这条档案？" })).toBeNull());
    expect(world.calls.some((call) => call.name === "records.manage")).toBe(false);

    fireEvent.click(screen.getByRole("button", { name: "永久删除" }));
    dialog = await screen.findByRole("dialog", { name: "永久删除这条档案？" });
    expect(within(dialog).getByText(/无法恢复/)).toBeInTheDocument();
    fireEvent.click(within(dialog).getByRole("button", { name: "永久删除" }));
    await waitFor(() => expect(world.calls.some((call) => call.name === "records.manage")).toBe(true));
    expect(world.calls.find((call) => call.name === "records.manage")!.args).toEqual({ id: "rec-del", op: "purge" });
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "永久删除这条档案？" })).toBeNull());
    expect(container.querySelector('[data-lf-records-flash="ok"]')?.textContent).toContain("已永久删除");
    await waitFor(() => expect(container.querySelector('[data-lf-records-empty="deleted"]')).not.toBeNull());
  });

  it("restores a recycle-bin record to the active list", async () => {
    const world = makeWorld({ deleted: [recordWire({ id: "rec-del", title: "回收站档案", revision: 4, deleted: true })] });
    const { container } = renderRecords(world);
    await waitFor(() => expect(container.querySelector('[data-lf-records-empty="all"]')).not.toBeNull());
    fireEvent.change(screen.getByLabelText("按状态筛选"), { target: { value: "deleted" } });
    const row = await waitRow(container, "rec-del");
    fireEvent.click(row);
    await waitDetail("回收站档案");

    fireEvent.click(screen.getByRole("button", { name: "恢复" }));
    await waitFor(() => expect(world.calls.some((call) => call.name === "records.restore")).toBe(true));
    expect(world.calls.find((call) => call.name === "records.restore")!.args).toEqual({ id: "rec-del", revision: 4 });
    await waitRow(container, "rec-del");
    await waitDetail("回收站档案");
    await waitFor(() => expect(screen.getByRole("button", { name: "编辑" })).toBeInTheDocument());
    expect(container.querySelector('[data-lf-records-flash="ok"]')?.textContent).toContain("恢复到活跃档案");
  });
});

describe("DRecords loops", () => {
  it("shows the last loop, the failed iteration's actions and preview, and filters failed records", async () => {
    const world = makeWorld({
      records: [
        recordWire({
          id: "rec-1",
          last_loop: { loop_id: "loop-1", state: "failed", failed_iteration: 3, at_ms: NOW - 118_000, record_revision: 2 }
        }),
        recordWire({ id: "rec-2", title: "修复登录失败", scenario: "登录页 500 时使用", tags: ["auth"], last_loop: null, updated_at_ms: NOW - 3 * DAY })
      ],
      loops: [failedLoopWire()]
    });
    const { container } = renderRecords(world);
    await waitRow(container, "rec-1");
    await waitDetail("发布前检查本机页面");

    const lastLoop = container.querySelector<HTMLElement>("[data-lf-records-last-loop]")!;
    expect(lastLoop.textContent).toContain("上次循环：上次循环失败 · 第 3 次");
    expect(lastLoop.textContent).toContain("第 3 次失败");

    const history = container.querySelector<HTMLElement>("[data-lf-records-loop-history]")!;
    expect(history.textContent).toContain("loop-1");
    expect(history.textContent).toContain("失败");
    expect(history.textContent).toContain("第 3 / 3 次");
    expect(history.textContent).toContain("失败 1 次");
    expect(history.textContent).toContain("runs.exec");
    expect(history.textContent).toContain("exit 1");
    expect(history.textContent).toContain("run-9");
    expect(history.textContent).toContain("exit status 1");
    expect(history.textContent).toContain("AssertionError: expected 1 to be 0");
    expect(history.querySelector('[data-lf-records-loop-state="failed"]')).not.toBeNull();
    expect(history.querySelector('[data-lf-records-failure-preview="true"]')).not.toBeNull();

    // The list row shows the failed iteration when the loop list knows it.
    expect(container.querySelector('[data-lf-records-row="rec-1"]')?.textContent).toContain("上次循环失败 · 第 3 次");
    fireEvent.change(screen.getByLabelText("按状态筛选"), { target: { value: "failed" } });
    await waitFor(() => expect(queryRows(container)).toEqual(["rec-1"]));
  });

  it("shows a running loop card with progress and elapsed time, and stops it", async () => {
    const onRunningLoopsChange = vi.fn();
    const world = makeWorld({ records: [recordWire()], loops: [runningLoopWire()] });
    const { container } = renderRecords(world, { onRunningLoopsChange });
    await waitRow(container, "rec-1");

    const card = await waitFor(() => {
      const element = container.querySelector<HTMLElement>('[data-lf-records-loop="running"]');
      expect(element).not.toBeNull();
      return element!;
    });
    expect(card.textContent).toContain("循环中");
    expect(card.textContent).toContain("发布前检查本机页面");
    expect(card.textContent).toContain("第 2 / 5 次");
    expect(card.textContent).toContain("已运行 00:35");
    expect(card.textContent).toContain("失败 1");
    expect(world.calls.some((call) => call.name === "loops.status" && call.args.loop_id === "loop-1" && call.args.wait_ms === 0)).toBe(true);
    const latest = card.querySelector<HTMLDetailsElement>("[data-lf-records-loop-latest]");
    expect(latest).not.toBeNull();
    expect(latest!.textContent).toContain("最近一次结果（第 1 次）");
    expect(latest!.textContent).toContain("first iteration failed");
    await waitFor(() => expect(onRunningLoopsChange).toHaveBeenCalledWith(true));

    const stop = within(card).getByRole("button", { name: "停止" });
    fireEvent.click(stop);
    await waitFor(() => expect(world.calls.some((call) => call.name === "loops.stop")).toBe(true));
    expect(world.calls.find((call) => call.name === "loops.stop")!.args).toEqual({ loop_id: "loop-1" });

    await waitFor(() => expect(container.querySelector('[data-lf-records-loop="running"]')).toBeNull());
    expect(container.querySelector('[data-lf-records-flash="ok"]')?.textContent).toContain("循环已停止");
    await waitFor(() => expect(onRunningLoopsChange).toHaveBeenCalledWith(false));
    // The stopped loop stays visible in the record's history.
    const history = container.querySelector<HTMLElement>("[data-lf-records-loop-history]")!;
    expect(history.textContent).toContain("已停止");
  });

  it("shows a loop failure as a visible error with next step when stopping is refused", async () => {
    const world = makeWorld({
      records: [recordWire()],
      loops: [runningLoopWire()],
      overrides: {
        "loops.stop": async () => {
          throw toolFailure("loop_not_found", { loop_id: "loop-1", next: "use loops.list to see the retained loops" });
        }
      }
    });
    const { container } = renderRecords(world);
    await waitRow(container, "rec-1");
    const card = await waitFor(() => {
      const element = container.querySelector<HTMLElement>('[data-lf-records-loop="running"]');
      expect(element).not.toBeNull();
      return element!;
    });
    fireEvent.click(within(card).getByRole("button", { name: "停止" }));
    await waitFor(() => expect(container.querySelector('[data-lf-records-loop-action-error="true"]')).not.toBeNull());
    const error = container.querySelector<HTMLElement>('[data-lf-records-loop-action-error="true"]')!;
    expect(error.querySelector('[data-lf-records-error="loop_not_found"]')).not.toBeNull();
    expect(error.textContent).toContain("找不到这次循环记录");
    expect(error.textContent).toContain("刷新循环列表");
    expect(container.querySelector('[data-lf-records-loop="running"]')).not.toBeNull();
  });
});

describe("DRecords copy, locale, remote and route state", () => {
  it("copies Markdown to the clipboard and reports a refused clipboard with a next step", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    const world = makeWorld({ records: [recordWire()] });
    const { container } = renderRecords(world);
    await waitRow(container, "rec-1");
    await waitDetail("发布前检查本机页面");

    fireEvent.click(screen.getByRole("button", { name: "复制 Markdown" }));
    await waitFor(() => expect(writeText).toHaveBeenCalledTimes(1));
    const copied = writeText.mock.calls[0]![0] as string;
    expect(copied).toContain("# 发布前检查本机页面");
    expect(copied).toContain("## 步骤");
    expect(copied).toContain("1. 运行 scripts/check.sh --fast 并看退出码");
    expect(copied).toContain("## 复现动作");
    expect(copied).toContain("runs.exec");
    expect(copied).toContain("task-1");
    expect(copied).toContain("run-1");
    await waitFor(() => expect(container.querySelector('[data-lf-records-flash="ok"]')?.textContent).toContain("已复制 Markdown"));
    for (const word of FORBIDDEN) expect(copied).not.toContain(word);

    writeText.mockRejectedValueOnce(new Error("denied"));
    fireEvent.click(screen.getByRole("button", { name: "复制 Markdown" }));
    await waitFor(() => expect(container.querySelector('[data-lf-records-flash="error"]')?.textContent).toContain("复制失败"));
    expect(container.querySelector('[data-lf-records-flash="error"]')?.textContent).toContain("剪贴板权限");
    delete (navigator as unknown as { clipboard?: unknown }).clipboard;
  });

  it("speaks English and Chinese, and renders no review/approval controls or wording", async () => {
    resetLocaleForTest("en");
    const world = makeWorld({ records: [recordWire()] });
    const { container } = renderRecords(world);
    await waitRow(container, "rec-1");
    await screen.findByRole("heading", { level: 1, name: "Records" });
    expect(screen.getByRole("button", { name: "+ New" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Refresh" })).toBeInTheDocument();
    expect(screen.getByLabelText("Search operation records")).toBeInTheDocument();
    expect(screen.getByLabelText("Filter by status")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Recently updated" })).toBeInTheDocument();
    expect(await screen.findByRole("button", { name: "Copy Markdown" })).toBeInTheDocument();
    expect(await screen.findByRole("button", { name: "Edit" })).toBeInTheDocument();
    expect(await screen.findByRole("button", { name: "Delete" })).toBeInTheDocument();
    expect(screen.getByText(/Last loop: Reproduced/)).toBeInTheDocument();
    expect(screen.queryByText("操作档案")).toBeNull();

    act(() => setLocale("zh"));
    await screen.findByRole("heading", { level: 1, name: "操作档案" });
    expect(screen.getByRole("button", { name: "+ 新建" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "复制 Markdown" })).toBeInTheDocument();

    // No manual review/approval wording or controls anywhere on the page.
    for (const word of FORBIDDEN) expect(document.body.textContent).not.toContain(word);
    expect(screen.queryAllByRole("checkbox")).toHaveLength(0);
    expect(screen.queryAllByRole("switch")).toHaveLength(0);
    expect(container.querySelectorAll("button").length).toBeGreaterThan(0);
    expect(screen.queryByRole("button", { name: FORBIDDEN_PATTERN })).toBeNull();
  });

  it("on a remote machine explains the local-only scope and makes no tool calls", async () => {
    const world = makeWorld({ records: [recordWire()] });
    const { container } = render(
      <DRecords grant={GRANT} callTool={world.call} remote nowMs={NOW} />
    );
    expect(await screen.findByRole("heading", { level: 1, name: "操作档案" })).toBeInTheDocument();
    expect(container.querySelector('[data-lf-records-remote="true"]')).not.toBeNull();
    expect(container.textContent).toContain("各台机器本机");
    expect(container.textContent).toContain("远程机器");
    expect(container.textContent).toContain("在那台机器上打开本机页面");
    expect(screen.queryByRole("button", { name: /新建/ })).toBeNull();
    await act(async () => {
      await Promise.resolve();
    });
    expect(world.calls).toHaveLength(0);
  });

  it("shows an honest not-found error for a routed id while keeping the list, and returns to the list", async () => {
    const onSelectRecord = vi.fn();
    const world = makeWorld({ records: [recordWire()] });
    const { container } = renderRecords(world, { recordId: "rec-missing", onSelectRecord });
    await waitRow(container, "rec-1");
    await waitFor(() => expect(container.querySelector("[data-lf-records-detail-error]")).not.toBeNull());
    const error = container.querySelector<HTMLElement>("[data-lf-records-detail-error]")!;
    expect(error.querySelector('[data-lf-records-error="record_not_found"]')).not.toBeNull();
    expect(error.textContent).toContain("未找到这条操作档案");
    expect(error.textContent).toContain("刷新列表");
    expect(error.textContent).toContain("机器的原始应答");
    expect(container.querySelector('[data-lf-records-row="rec-1"]')).not.toBeNull();

    fireEvent.click(within(error).getByRole("button", { name: "回到列表" }));
    expect(onSelectRecord).toHaveBeenCalledWith(null);
  });

  it("loads the controlled record id (route #records/<id>) instead of auto-selecting the first row", async () => {
    const world = makeWorld({ records: [recordWire(), recordWire({ id: "rec-2", title: "修复登录失败", scenario: "登录页 500 时使用", tags: ["auth"] })] });
    renderRecords(world, { recordId: "rec-2" });
    await waitDetail("修复登录失败");
    expect(world.calls.some((call) => call.name === "records.get" && call.args.id === "rec-2")).toBe(true);
    expect(world.calls.some((call) => call.name === "records.get" && call.args.id === "rec-1")).toBe(false);
  });

  it("shows the redacted notice, the operator source and an absent repro honestly", async () => {
    const world = makeWorld({
      records: [
        recordWire({
          redacted: true,
          source: "operator",
          author: { kind: "operator", name: "operator" },
          updated_by: { kind: "operator", name: "operator" },
          repro: null,
          last_loop: null
        })
      ]
    });
    const { container } = renderRecords(world);
    const row = await waitRow(container, "rec-1");
    await waitDetail("发布前检查本机页面");
    expect(row.textContent).toContain("已脱敏");
    expect(container.textContent).toContain("已脱敏，请核对步骤是否仍可读。");
    expect(container.querySelector("[data-lf-records-provenance]")?.textContent).toContain("操作者");
    expect(container.querySelector("[data-lf-records-provenance]")?.textContent).toContain("操作者创建");
    expect(container.querySelector("[data-lf-records-repro]")?.textContent).toContain("没有 repro.actions");
    expect(container.querySelector('[data-lf-records-detail-body]')?.textContent).toContain("上次循环：未复现");
  });
});
