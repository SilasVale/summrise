import { describe, expect, it } from "vitest";
import {
  actorLabel,
  compareRecords,
  emptyRecordForm,
  expectText,
  filterRecords,
  findRunningLoop,
  formatBytes,
  formatDuration,
  formatRelative,
  lastLoopDetailLabel,
  lastLoopLabel,
  lastLoopStateLabel,
  loopFailedActions,
  loopFailedIteration,
  loopFromActiveLoop,
  loopIterationText,
  loopProgress,
  loopRunningLine,
  loopsForRecord,
  mergeLoopDetails,
  mergeLoopSummary,
  normalizeRelatedRecordChips,
  parseTagInput,
  prefillRecordForm,
  recordContentWire,
  recordMarkdown,
  recordToForm,
  relatedChipLabel,
  relatedChipsFromSummaries,
  relatedGroupLabel,
  relevanceScore,
  sourceLabel,
  summaryLoopLabel,
  tagOptions,
  usageDisplay,
  validateRecordForm,
  visibleRecords,
  type LoopSummary,
  type OperationRecord,
  type RecordSummary,
  type RecordsUsage,
  type Repro
} from "./dRecordsModel";

const trZh = (zh: string) => zh;
const trEn = (_zh: string, en: string) => en;
const NOW = 1_767_078_200_000;
const DAY = 24 * 60 * 60 * 1000;

function summary(patch: Partial<RecordSummary> = {}): RecordSummary {
  return {
    id: "rec-1",
    title: "发布前检查本机页面",
    scenarioPreview: "准备发新版页面，需要确认门禁全过并推送时使用。",
    tags: ["runbook", "release", "page"],
    revision: 1,
    source: "ai",
    author: { kind: "ai", name: "local-ai" },
    useCount: 4,
    lastUsedAtMs: null,
    updatedAtMs: NOW - 2 * DAY,
    taskId: "task-1",
    machineId: "dev-1",
    deleted: false,
    redacted: false,
    hasRepro: true,
    lastLoopState: null,
    lastLoopAtMs: null,
    ...patch
  };
}

function record(patch: Partial<OperationRecord> = {}): OperationRecord {
  return {
    id: "rec-1",
    revision: 3,
    title: "发布前检查本机页面",
    scenario: "准备发新版页面，需要确认门禁全过并推送时使用。",
    steps: ["运行 scripts/check.sh --fast 并看退出码", "运行 scripts/build-web.sh --check"],
    verification: "check.sh 输出 every command passed。",
    notes: "CI 有 concurrency：上一轮未完成前不要推新提交。",
    tags: ["runbook", "release", "page"],
    createdAtMs: NOW - 3 * DAY,
    updatedAtMs: NOW - DAY,
    machineId: "dev-1",
    taskId: "task-1",
    client: { name: "local-ai", version: "0.1.0" },
    runIds: ["run-1", "run-2"],
    source: "ai",
    author: { kind: "ai", name: "local-ai" },
    updatedBy: { kind: "ai", name: "local-ai" },
    useCount: 4,
    lastUsedAtMs: NOW - 3600_000,
    redacted: false,
    deleted: false,
    repro: null,
    hasRepro: false,
    lastLoop: null,
    activeLoop: null,
    ...patch
  };
}

function usage(patch: Partial<RecordsUsage> = {}): RecordsUsage {
  return {
    activeCount: 1_204,
    activeBytes: Math.round(18.2 * 1024 * 1024),
    deletedCount: 3,
    deletedBytes: 1024,
    maxActiveCount: 5_000,
    maxActiveBytes: 64 * 1024 * 1024,
    maxDeletedCount: 200,
    maxDeletedBytes: 8 * 1024 * 1024,
    skippedLines: 0,
    compactionFailures: null,
    loadError: null,
    ...patch
  };
}

function loop(patch: Partial<LoopSummary> = {}): LoopSummary {
  return {
    loopId: "loop-1",
    state: "ok",
    recordId: "rec-1",
    recordTitle: "发布前检查本机页面",
    recordRevision: 3,
    iterations: 3,
    iteration: 3,
    completedIterations: 3,
    failures: 0,
    failedIteration: null,
    lastError: null,
    startedAtMs: NOW - 60_000,
    endedAtMs: NOW - 30_000,
    stopReason: null,
    stopOnFailure: true,
    startedBy: "local-ai",
    taskId: "task-1",
    reports: [],
    lastIteration: null,
    ...patch
  };
}

describe("dRecordsModel filters", () => {
  const ok = summary({ id: "rec-ok", lastLoopState: "ok", updatedAtMs: NOW - DAY });
  const failed = summary({
    id: "rec-failed",
    title: "修复登录失败",
    scenarioPreview: "登录页 500 时使用",
    tags: ["auth"],
    useCount: 9,
    lastLoopState: "failed",
    updatedAtMs: NOW - 2 * DAY
  });
  const deleted = summary({ id: "rec-deleted", title: "旧档案", tags: ["release"], deleted: true, updatedAtMs: NOW - 3 * DAY });
  const all = [ok, failed, deleted];

  it("keeps active records for all/failed and only the recycle bin for deleted", () => {
    expect(filterRecords(all, { query: "", status: "all", tags: [] }).map((item) => item.id)).toEqual(["rec-ok", "rec-failed"]);
    expect(filterRecords(all, { query: "", status: "failed", tags: [] }).map((item) => item.id)).toEqual(["rec-failed"]);
    expect(filterRecords(all, { query: "", status: "deleted", tags: [] }).map((item) => item.id)).toEqual(["rec-deleted"]);
  });

  it("matches the query across title, scenario preview and tags (case-insensitive)", () => {
    expect(filterRecords(all, { query: "发布前", status: "all", tags: [] }).map((item) => item.id)).toEqual(["rec-ok"]);
    expect(filterRecords(all, { query: "登录页", status: "all", tags: [] }).map((item) => item.id)).toEqual(["rec-failed"]);
    expect(filterRecords(all, { query: "AUTH", status: "all", tags: [] }).map((item) => item.id)).toEqual(["rec-failed"]);
    expect(filterRecords(all, { query: "不存在的词", status: "all", tags: [] })).toEqual([]);
  });

  it("requires every selected tag to match, case-insensitively", () => {
    expect(filterRecords(all, { query: "", status: "all", tags: ["RELEASE"] }).map((item) => item.id)).toEqual(["rec-ok"]);
    expect(filterRecords(all, { query: "", status: "all", tags: ["release", "page"] }).map((item) => item.id)).toEqual(["rec-ok"]);
    expect(filterRecords(all, { query: "", status: "all", tags: ["release", "auth"] })).toEqual([]);
  });

  it("weights relevance by field and orders ties by repro evidence, use count and recency", () => {
    const high = summary({ id: "high", title: "发布检查", tags: [], useCount: 10, lastLoopState: "failed", updatedAtMs: NOW - DAY });
    const okNew = summary({ id: "ok-new", title: "发布检查", tags: [], useCount: 2, lastLoopState: "ok", updatedAtMs: NOW - 1000 });
    const okOld = summary({ id: "ok-old", title: "发布检查", tags: [], useCount: 5, lastLoopState: "ok", updatedAtMs: NOW - 2 * DAY });
    const tagOnly = summary({ id: "tag-only", title: "别的", tags: ["发布检查"], useCount: 99, lastLoopState: "ok", updatedAtMs: NOW - 3 * DAY });
    expect(relevanceScore(okNew, "发布检查")).toBe(8);
    expect(relevanceScore(tagOnly, "发布检查")).toBe(4);
    const ordered = visibleRecords([high, okNew, okOld, tagOnly], { query: "发布检查", status: "all", tags: [] }, "recent");
    // relevance first (high/okNew/okOld at 8, tagOnly at 4); among 8: ok evidence, then use count.
    expect(ordered.map((item) => item.id)).toEqual(["ok-old", "ok-new", "high", "tag-only"]);
  });

  it("switches between recent and most-used only when there is no query", () => {
    const recentFirst = summary({ id: "recent", useCount: 1, updatedAtMs: NOW - DAY });
    const usedFirst = summary({ id: "used", useCount: 9, updatedAtMs: NOW - 3 * DAY });
    expect(visibleRecords([recentFirst, usedFirst], { query: "", status: "all", tags: [] }, "recent").map((item) => item.id)).toEqual(["recent", "used"]);
    expect(visibleRecords([recentFirst, usedFirst], { query: "", status: "all", tags: [] }, "most_used").map((item) => item.id)).toEqual(["used", "recent"]);
    // A query outranks the sort toggle: only the older, less-used record matches "Alpha".
    const alpha = summary({ id: "alpha", title: "Alpha 发布", useCount: 1, updatedAtMs: NOW - DAY });
    const beta = summary({ id: "beta", title: "Beta 发布", useCount: 9, updatedAtMs: NOW - 3 * DAY });
    expect(compareRecords(alpha, beta, "Alpha", "most_used")).toBeLessThan(0);
  });

  it("builds tag options by count and keeps selected tags that are not in the loaded bucket", () => {
    const rows = [summary({ id: "a", tags: ["release", "page"] }), summary({ id: "b", tags: ["release", "auth"] })];
    expect(tagOptions(rows, [])).toEqual([
      { tag: "release", count: 2 },
      { tag: "auth", count: 1 },
      { tag: "page", count: 1 }
    ]);
    expect(tagOptions(rows, ["Rare"])).toContainEqual({ tag: "Rare", count: 0 });
  });
});

describe("dRecordsModel usage and labels", () => {
  it("formats the usage line, the recycle bin count and the full/near-full states", () => {
    const normal = usageDisplay(usage(), trZh);
    expect(normal.active).toBe("1,204 / 5,000 条");
    expect(normal.bytes).toBe("18.2 / 64 MiB");
    expect(normal.deleted).toBe("回收站 3 / 200 条");
    expect(normal.full).toBe(false);
    expect(normal.nearFull).toBe(false);
    expect(usageDisplay(usage({ deletedCount: 0 }), trZh).deleted).toBeNull();

    const countFull = usageDisplay(usage({ activeCount: 5_000 }), trZh);
    expect(countFull.full).toBe(true);
    expect(countFull.fullReason).toBe("count");
    const bytesFull = usageDisplay(usage({ activeBytes: 64 * 1024 * 1024 }), trZh);
    expect(bytesFull.full).toBe(true);
    expect(bytesFull.fullReason).toBe("bytes");
    expect(usageDisplay(usage({ activeCount: 4_500 }), trZh).nearFull).toBe(true);
    expect(usageDisplay(usage({ activeCount: null, activeBytes: null }), trZh).active).toBe("— 条");
  });

  it("formats bytes, counts, durations and relative times", () => {
    expect(formatBytes(0)).toBe("0 MiB");
    expect(formatBytes(Math.round(18.2 * 1024 * 1024))).toBe("18.2 MiB");
    expect(formatBytes(64 * 1024 * 1024)).toBe("64 MiB");
    expect(formatBytes(512 * 1024)).toBe("0.5 MiB");
    expect(formatBytes(50 * 1024)).toBe("50 KiB");
    expect(formatDuration(35_000)).toBe("00:35");
    expect(formatDuration(3_661_000)).toBe("1:01:01");
    expect(formatRelative(NOW - 30_000, NOW, trZh, "zh")).toBe("刚刚");
    expect(formatRelative(NOW - 5 * 60_000, NOW, trEn, "en")).toBe("5 min ago");
    expect(formatRelative(NOW - 3 * 3600_000, NOW, trEn, "en")).toBe("3 h ago");
    expect(formatRelative(NOW - 2 * DAY, NOW, trZh, "zh")).toBe("2 天前");
    expect(formatRelative(NOW - 2 * DAY, NOW, trEn, "en")).toBe("2 d ago");
    expect(formatRelative(null, NOW, trZh, "zh")).toBe("—");
  });

  it("renders last-loop labels with the failed iteration when known", () => {
    expect(lastLoopStateLabel("ok", trZh)).toBe("已复现");
    expect(lastLoopStateLabel("failed", trZh)).toBe("上次循环失败");
    expect(lastLoopStateLabel("stopped", trZh)).toBe("上次循环已停止");
    expect(lastLoopStateLabel("interrupted", trZh)).toBe("上次循环已中断");
    expect(lastLoopStateLabel(null, trZh)).toBe("未复现");
    expect(lastLoopLabel("failed", 3, trZh)).toBe("上次循环失败 · 第 3 次");
    expect(lastLoopLabel("failed", 3, trEn)).toBe("Last loop failed · iteration 3");
    expect(lastLoopLabel("failed", null, trZh)).toBe("上次循环失败");
    const failedSummary = summary({ id: "rec-1", lastLoopState: "failed" });
    expect(summaryLoopLabel(failedSummary, [loop({ loopId: "l", state: "failed", failedIteration: 3 })], trZh)).toBe("上次循环失败 · 第 3 次");
    expect(summaryLoopLabel(failedSummary, [], trZh)).toBe("上次循环失败");
    expect(summaryLoopLabel(summary({ lastLoopState: "ok" }), [], trZh)).toBe("已复现");
    expect(lastLoopDetailLabel({ loopId: "l", state: "ok", failedIteration: null, atMs: NOW, recordRevision: 3 }, null, trZh)).toBe("已复现");
    expect(lastLoopDetailLabel(null, "failed", trZh)).toBe("上次循环失败");
  });

  it("labels actors, sources and repro expectations", () => {
    expect(actorLabel({ kind: "operator", name: "operator" }, trZh)).toBe("操作者");
    expect(actorLabel({ kind: "ai", name: "local-ai" }, trZh)).toBe("AI · local-ai");
    expect(actorLabel(null, trEn)).toBe("Unknown");
    expect(sourceLabel("ai", trZh)).toBe("AI 记录");
    expect(sourceLabel("operator", trEn)).toBe("Operator-created");
    expect(expectText(null, trZh)).toContain("退出码 0");
    expect(expectText({ exit_code: 0, ok: true, output_matches: "passed" }, trEn)).toBe("exit_code = 0; ok = true; output matches /passed/");
    expect(expectText({ output_not_matches: "error" }, trZh)).toContain("输出不匹配");
  });
});

describe("dRecordsModel form validation", () => {
  const validForm = () => ({
    ...emptyRecordForm(),
    title: "发布前检查本机页面",
    scenario: "准备发新版页面时使用。",
    stepsText: "运行 check.sh\n运行 build-web.sh --check",
    verification: "全部通过",
    notes: "注意 CI 并发",
    tagsText: "runbook, release，runbook"
  });

  it("names each empty required field without echoing values", () => {
    const result = validateRecordForm(emptyRecordForm(), trZh);
    expect(result.ok).toBe(false);
    expect(result.fields).toBeNull();
    expect(result.errors.title).toContain("标题必填");
    expect(result.errors.scenario).toContain("场景必填");
    expect(result.errors.steps).toContain("至少写 1 条步骤");
    expect(result.errors.tags).toBeUndefined();
  });

  it("normalizes steps and tags into record content", () => {
    const result = validateRecordForm(validForm(), trZh);
    expect(result.ok).toBe(true);
    expect(result.fields).toEqual({
      title: "发布前检查本机页面",
      scenario: "准备发新版页面时使用。",
      steps: ["运行 check.sh", "运行 build-web.sh --check"],
      verification: "全部通过",
      notes: "注意 CI 并发",
      tags: ["runbook", "release"],
      repro: null
    });
    expect(parseTagInput("  a , A，b\n b ")).toEqual(["a", "b"]);
  });

  it("enforces lengths, step/tag counts and single-line title with the measured value", () => {
    const longTitle = validateRecordForm({ ...validForm(), title: "x".repeat(121) }, trZh);
    expect(longTitle.errors.title).toContain("121");
    expect(longTitle.errors.title).toContain("120");
    const multiline = validateRecordForm({ ...validForm(), title: "a\nb" }, trZh);
    expect(multiline.errors.title).toContain("一行");
    const manySteps = validateRecordForm({ ...validForm(), stepsText: Array.from({ length: 21 }, (_, i) => `step ${i + 1}`).join("\n") }, trZh);
    expect(manySteps.errors.steps).toContain("21");
    const longStep = validateRecordForm({ ...validForm(), stepsText: "first\n" + "y".repeat(501) }, trZh);
    expect(longStep.errors.steps).toContain("第 2 条");
    expect(longStep.errors.steps).toContain("501");
    const manyTags = validateRecordForm({ ...validForm(), tagsText: Array.from({ length: 17 }, (_, i) => `tag${i}`).join(",") }, trZh);
    expect(manyTags.errors.tags).toContain("17");
    const longTag = validateRecordForm({ ...validForm(), tagsText: "z".repeat(65) }, trZh);
    expect(longTag.errors.tags).toContain("64");
    const longNotes = validateRecordForm({ ...validForm(), notes: "n".repeat(1001) }, trZh);
    expect(longNotes.errors.notes).toContain("1000");
  });

  it("validates the optional repro JSON block", () => {
    const validRepro: Repro = {
      workspaceRoot: "C:\\work\\project",
      actions: [{ tool: "runs.exec", arguments: { command: "npm test" }, expect: { exit_code: 0 } }]
    };
    const ok = validateRecordForm(
      { ...validForm(), reproWorkspaceRoot: "C:\\work\\project", reproActionsText: JSON.stringify([{ tool: "runs.exec", arguments: { command: "npm test" }, expect: { exit_code: 0 } }]) },
      trZh
    );
    expect(ok.ok).toBe(true);
    expect(ok.fields?.repro).toEqual(validRepro);

    const rootOnly = validateRecordForm({ ...validForm(), reproWorkspaceRoot: "C:\\work\\project" }, trZh);
    expect(rootOnly.errors.repro).toContain("复现动作");
    const actionsOnly = validateRecordForm({ ...validForm(), reproActionsText: "[]" }, trZh);
    expect(actionsOnly.errors.repro).toContain("工作目录");
    const badJson = validateRecordForm({ ...validForm(), reproWorkspaceRoot: "C:\\w", reproActionsText: "[{" }, trZh);
    expect(badJson.errors.repro).toContain("JSON");
    const notArray = validateRecordForm({ ...validForm(), reproWorkspaceRoot: "C:\\w", reproActionsText: "{}" }, trZh);
    expect(notArray.errors.repro).toContain("数组");
    const tooMany = validateRecordForm(
      { ...validForm(), reproWorkspaceRoot: "C:\\w", reproActionsText: JSON.stringify(Array.from({ length: 21 }, () => ({ tool: "files.read", arguments: { path: "a" } }))) },
      trZh
    );
    expect(tooMany.errors.repro).toContain("21");
    const noTool = validateRecordForm({ ...validForm(), reproWorkspaceRoot: "C:\\w", reproActionsText: JSON.stringify([{ arguments: {} }]) }, trZh);
    expect(noTool.errors.repro).toContain("tool");
    const badExpect = validateRecordForm(
      { ...validForm(), reproWorkspaceRoot: "C:\\w", reproActionsText: JSON.stringify([{ tool: "runs.exec", arguments: {}, expect: { unknown: 1 } }]) },
      trZh
    );
    expect(badExpect.errors.repro).toContain("expect");
    const badOk = validateRecordForm(
      { ...validForm(), reproWorkspaceRoot: "C:\\w", reproActionsText: JSON.stringify([{ tool: "runs.exec", arguments: {}, expect: { ok: false } }]) },
      trZh
    );
    expect(badOk.errors.repro).toContain("ok");
    const pasted = validateRecordForm(
      { ...validForm(), reproWorkspaceRoot: "C:\\w", reproActionsText: JSON.stringify({ workspace_root: "C:\\w", actions: [{ tool: "files.read", arguments: { path: "a" } }] }) },
      trZh
    );
    expect(pasted.ok).toBe(true);
    expect(pasted.fields?.repro?.actions).toHaveLength(1);
  });

  it("rejects a record over 16 KiB with measured size and reports the form field", () => {
    const huge = {
      ...validForm(),
      scenario: "场".repeat(1_000),
      verification: "验".repeat(1_000),
      notes: "注".repeat(1_000),
      stepsText: Array.from({ length: 20 }, () => "步".repeat(500)).join("\n")
    };
    const result = validateRecordForm(huge, trZh);
    expect(result.ok).toBe(false);
    expect(result.fields).toBeNull();
    expect(result.errors.form).toContain("16 KiB");
  });

  it("converts validated fields to wire content (repro null clears on update)", () => {
    const fields = {
      title: "t",
      scenario: "s",
      steps: ["a"],
      verification: "",
      notes: "",
      tags: [],
      repro: { workspaceRoot: "C:\\w", actions: [{ tool: "files.read", arguments: { path: "a.txt" }, expect: null }] }
    };
    const wire = recordContentWire(fields);
    expect(wire).toMatchObject({
      title: "t",
      scenario: "s",
      steps: ["a"],
      verification: "",
      notes: "",
      tags: [],
      repro: { workspace_root: "C:\\w", actions: [{ tool: "files.read", arguments: { path: "a.txt" } }] }
    });
    expect(recordContentWire({ ...fields, repro: null }).repro).toBeNull();
  });

  it("round-trips a record into form values and prefills from a task", () => {
    const repro: Repro = { workspaceRoot: "C:\\w", actions: [{ tool: "files.read", arguments: { path: "a" }, expect: null }] };
    const values = recordToForm(record({ repro, hasRepro: true }));
    expect(values.title).toBe("发布前检查本机页面");
    expect(values.stepsText.split("\n")).toHaveLength(2);
    expect(values.tagsText).toBe("runbook, release, page");
    expect(values.reproWorkspaceRoot).toBe("C:\\w");
    expect(JSON.parse(values.reproActionsText)).toEqual([{ tool: "files.read", arguments: { path: "a" } }]);
    const prefill = prefillRecordForm({ title: "任务标题", steps: ["第一步", "第二步"] });
    expect(prefill.title).toBe("任务标题");
    expect(prefill.stepsText).toBe("第一步\n第二步");
    expect(prefill.tagsText).toBe("");
  });
});

describe("dRecordsModel Markdown copy", () => {
  const repro: Repro = {
    workspaceRoot: "C:\\work\\project",
    actions: [{ tool: "runs.exec", arguments: { command: "npm test" }, expect: { exit_code: 0 } }]
  };
  const full = record({
    repro,
    hasRepro: true,
    taskId: "task-1",
    runIds: ["run-1", "run-2"],
    tags: ["runbook", "release"],
    useCount: 4
  });

  it("writes title, scenario, steps, verification, notes, tags, repro and provenance", () => {
    const markdown = recordMarkdown(full, trZh, "zh");
    expect(markdown).toContain("# 发布前检查本机页面");
    expect(markdown).toContain("准备发新版页面");
    expect(markdown).toContain("## 步骤");
    expect(markdown).toContain("1. 运行 scripts/check.sh --fast 并看退出码");
    expect(markdown).toContain("2. 运行 scripts/build-web.sh --check");
    expect(markdown).toContain("## 验证");
    expect(markdown).toContain("## 注意");
    expect(markdown).toContain("## 标签");
    expect(markdown).toContain("`runbook` `release`");
    expect(markdown).toContain("## 复现动作");
    expect(markdown).toContain("C:\\work\\project");
    expect(markdown).toContain("runs.exec");
    expect(markdown).toContain("exit_code = 0");
    expect(markdown).toContain("## 来源");
    expect(markdown).toContain("task-1");
    expect(markdown).toContain("run-1");
    expect(markdown).toContain("AI · local-ai");
    expect(markdown).toContain("- 创建方式: AI 记录");
    expect(markdown).toContain("- 使用次数: 4");
    for (const forbidden of ["\u5f85\u6821\u5bf9", "\u5df2\u6821\u5bf9", "\u6279\u51c6", "\u4eba\u5de5\u786e\u8ba4", "\u542f\u7528\u6302\u673a"]) {
      expect(markdown).not.toContain(forbidden);
    }
  });

  it("writes English headings on request and omits absent sections", () => {
    const markdown = recordMarkdown(record({ verification: "", notes: "", tags: [], repro: null, runIds: [], taskId: null, machineId: null }), trEn, "en");
    expect(markdown).toContain("## Steps");
    expect(markdown).toContain("## Source");
    expect(markdown).not.toContain("## Verification");
    expect(markdown).not.toContain("## Notes");
    expect(markdown).not.toContain("## Tags");
    expect(markdown).not.toContain("## Repro actions");
  });
});

describe("dRecordsModel loop helpers", () => {
  it("derives running progress, elapsed time and failure counts", () => {
    const running = loop({
      state: "running",
      iterations: 500,
      iteration: 12,
      completedIterations: 11,
      failures: 0,
      startedAtMs: NOW - 35_000,
      endedAtMs: null
    });
    expect(loopProgress(running, NOW)).toEqual({ current: 12, total: 500, elapsedMs: 35_000, failures: 0 });
    expect(loopRunningLine(running, NOW, trZh)).toBe("第 12 / 500 次 · 已运行 00:35 · 失败 0");
    expect(loopRunningLine(running, NOW, trEn)).toBe("iteration 12 / 500 · running 00:35 · failures 0");
    expect(findRunningLoop([loop(), running])?.loopId).toBe("loop-1");
    expect(findRunningLoop([loop()])).toBeNull();
    expect(loopIterationText(loop({ iterations: 5, completedIterations: 2 }), trZh)).toBe("第 2 / 5 次");
    expect(loopIterationText(loop({ iterations: 5, completedIterations: null, iteration: 2 }), trZh)).toBe("第 2 / 5 次");
    expect(loopIterationText(loop({ iterations: null, completedIterations: 2 }), trZh)).toBe("已完成 2 次");
  });

  it("finds the failed iteration and its failing actions even when a later iteration passed", () => {
    const failedAction = { tool: "runs.exec", outcome: "failed", exitCode: 1, runId: "run-9", error: "exit status 1" };
    const okAction = { tool: "files.read", outcome: "ok", exitCode: null, runId: null, error: null };
    const continued = loop({
      state: "stopped",
      iterations: 5,
      completedIterations: 2,
      failures: 1,
      failedIteration: 1,
      reports: [
        { iteration: 1, startedAtMs: NOW - 5000, durationMs: 1200, ok: false, actions: [failedAction, okAction], failurePreview: "AssertionError: expected 1 to be 0" },
        { iteration: 2, startedAtMs: NOW - 3000, durationMs: 900, ok: true, actions: [okAction], failurePreview: null }
      ],
      lastIteration: { iteration: 2, startedAtMs: NOW - 3000, durationMs: 900, ok: true, actions: [okAction], failurePreview: null }
    });
    const failedIteration = loopFailedIteration(continued);
    expect(failedIteration?.iteration).toBe(1);
    expect(loopFailedActions(continued)).toEqual([{ iteration: 1, ...failedAction }]);
    expect(loopFailedActions(continued)).toHaveLength(1);
  });

  it("reads failure previews from the failed iteration", () => {
    const failed = loop({
      state: "failed",
      iterations: 3,
      completedIterations: 3,
      failures: 1,
      failedIteration: 3,
      reports: [{ iteration: 3, startedAtMs: NOW - 1000, durationMs: 700, ok: false, actions: [], failurePreview: "npm ERR! test failed" }],
      lastIteration: { iteration: 3, startedAtMs: NOW - 1000, durationMs: 700, ok: false, actions: [], failurePreview: "npm ERR! test failed" }
    });
    expect(loopFailedIteration(failed)?.iteration).toBe(3);
    expect(loopFailedIteration(failed)?.failurePreview).toBe("npm ERR! test failed");
  });

  it("filters and sorts loops per record, and merges status details over list summaries", () => {
    const first = loop({ loopId: "loop-a", startedAtMs: NOW - 10_000 });
    const second = loop({ loopId: "loop-b", startedAtMs: NOW - 5_000, recordId: "rec-2" });
    expect(loopsForRecord([first, second], "rec-1").map((item) => item.loopId)).toEqual(["loop-a"]);
    const merged = mergeLoopSummary(first, loop({ loopId: "loop-a", state: "failed", failedIteration: 2, failures: 1, iteration: 2, completedIterations: 2, reports: [{ iteration: 2, startedAtMs: NOW - 2000, durationMs: 500, ok: false, actions: [], failurePreview: "boom" }] }));
    expect(merged.state).toBe("failed");
    expect(merged.failedIteration).toBe(2);
    expect(merged.recordTitle).toBe("发布前检查本机页面");
    expect(mergeLoopDetails([first], { "loop-a": loop({ loopId: "loop-a", state: "running", iteration: 1, completedIterations: 0, endedAtMs: null }) })[0]?.state).toBe("running");
  });

  it("builds a loop summary from a record active_loop", () => {
    const built = loopFromActiveLoop(
      { loopId: "loop-active", iteration: 2, iterations: 5, failures: 1, startedAtMs: NOW - 10_000, state: "running" },
      { id: "rec-1", title: "发布前检查本机页面", revision: 3 }
    );
    expect(built).toMatchObject({
      loopId: "loop-active",
      state: "running",
      recordId: "rec-1",
      recordTitle: "发布前检查本机页面",
      iterations: 5,
      iteration: 2,
      completedIterations: 1,
      failures: 1
    });
  });
});

describe("dRecordsModel workbench chips", () => {
  it("normalizes task.begin related_records and drops entries without id/title", () => {
    const chips = normalizeRelatedRecordChips([
      { id: "rec-1", title: "发布前检查本机页面", tags: ["runbook"], use_count: 4, last_loop_state: "ok", updated_at_ms: NOW },
      { id: "", title: "无 id" },
      null,
      { id: "rec-2", title: "修复登录" }
    ]);
    expect(chips).toEqual([
      { id: "rec-1", title: "发布前检查本机页面", tags: ["runbook"], useCount: 4, lastLoopState: "ok", updatedAtMs: NOW },
      { id: "rec-2", title: "修复登录", tags: [], useCount: 0, lastLoopState: null, updatedAtMs: null }
    ]);
    expect(relatedGroupLabel(2, trZh)).toBe("操作档案 2 条");
    expect(relatedGroupLabel(2, trEn)).toBe("Operation records: 2");
    expect(relatedChipLabel(chips[0]!, trZh)).toBe("发布前检查本机页面 · 已复现");
  });

  it("maps loaded record summaries to the task.begin chip shape", () => {
    const rows = [
      {
        id: "rec-1",
        title: "发布前检查本机页面",
        scenarioPreview: "s",
        tags: ["runbook"],
        revision: 3,
        source: "operator",
        author: null,
        useCount: 4,
        lastUsedAtMs: NOW,
        updatedAtMs: NOW,
        taskId: "task-1",
        machineId: null,
        deleted: false,
        redacted: false,
        hasRepro: true,
        lastLoopState: "ok",
        lastLoopAtMs: NOW
      },
      {
        id: "rec-2",
        title: "修复登录",
        scenarioPreview: "",
        tags: [],
        revision: 1,
        source: "operator",
        author: null,
        useCount: 0,
        lastUsedAtMs: null,
        updatedAtMs: null,
        taskId: null,
        machineId: null,
        deleted: false,
        redacted: false,
        hasRepro: false,
        lastLoopState: null,
        lastLoopAtMs: null
      }
    ];
    const chips = relatedChipsFromSummaries(rows);
    expect(chips).toEqual([
      { id: "rec-1", title: "发布前检查本机页面", tags: ["runbook"], useCount: 4, lastLoopState: "ok", updatedAtMs: NOW },
      { id: "rec-2", title: "修复登录", tags: [], useCount: 0, lastLoopState: null, updatedAtMs: null }
    ]);
    expect(relatedChipsFromSummaries([{ ...rows[0]!, id: "" }, { ...rows[0]!, title: "" }])).toEqual([]);
    expect(chips[0]!.tags).not.toBe(rows[0]!.tags);
  });
});
