/**
 * Pure logic behind the Group · Overview / Machines / Activity pages.
 *
 * These cases pin the data rules the pages rely on: real member/online rows, pending changes
 * (deduped, newest first, never invented), activity categories/day grouping/filters, the canonical
 * invite link built only from real fields, and the bounded `/api/group/invites` read.
 */
import { describe, expect, it } from "vitest";
import type { FetchLike, HostlessRead } from "../localApi";
import {
  ANCHOR_FP,
  DEV_A,
  DEV_B,
  DEV_C,
  EXPIRES_MS,
  GROUP_ID,
  INVITE_CODE,
  INVITE_HINTS,
  INVITE_ID,
  INVITE_URI,
  NOW_MS,
  failReply,
  makeFetch,
  parsedStatus,
  reply
} from "./LocalGroupTestKit";
import {
  parseHostlessAudit,
  parseHostlessFleet,
  parseHostlessProposals,
  parseHostlessRecoveryView,
  type HostlessAuditRow
} from "./localGroupModel";
import {
  GROUP_ACTIVITY_AUDIT_LIMIT,
  GROUP_AUDIT_LIMIT,
  GROUP_RECENT_ACTIVITY_COUNT,
  activityCategory,
  activityCategoryLabel,
  activityCounts,
  activityErrorDetail,
  activityMachineRows,
  activityOfflineNames,
  activityOutcome,
  activityReachableCount,
  activityWindowHasMore,
  activityWindowTruncated,
  formatActivityDuration,
  shortRunId,
  base64UrlEncodeUtf8,
  buildActivityRows,
  buildInviteUri,
  filterActivityRows,
  formatLocalFull,
  groupActivityRows,
  groupFleetCounts,
  groupMemberRows,
  groupPendingCount,
  isHostlessFailure,
  isPendingProposalState,
  parseGroupInvitesPage,
  pendingChangeInitiator,
  pendingChangeItems,
  pendingChangeTitle,
  readGroupInvitesPage,
  relativeDuration,
  relativeTime,
  shortId,
  type ActivityAuditState,
  type GroupInvitesPage,
  type Tr
} from "./groupPageData";

const tr: Tr = (zh) => zh;

const LIMITS = {
  all: GROUP_AUDIT_LIMIT,
  activity: GROUP_ACTIVITY_AUDIT_LIMIT,
  recent: GROUP_RECENT_ACTIVITY_COUNT
};

function fleetFixture() {
  return parseHostlessFleet({
    this_device_id: DEV_A,
    machines: [
      { id: DEV_A, name: "workshop", role: "admin", is_self: true, presence: "online", version: "2.2.7", last_seen_ms: NOW_MS - 5_000 },
      { id: DEV_B, name: "attic", role: "member", presence: "offline", version: "2.2.6", last_seen_ms: NOW_MS - 120_000 },
      { id: DEV_C, name: "loft", role: "member", presence: "unknown", observed_ms: NOW_MS - 1_000 }
    ],
    online: 1,
    total: 3,
    observed_ms: NOW_MS
  });
}

function auditRow(over: Partial<HostlessAuditRow> = {}): HostlessAuditRow {
  return {
    tsMs: NOW_MS,
    kind: "call",
    outcome: "ok",
    status: 200,
    tool: "runs.exec",
    deviceId: DEV_B,
    caller: "group:client",
    callerDeviceId: DEV_A,
    targetDeviceId: DEV_B,
    credentialKind: "fleet_token",
    credentialId: "tok-1",
    credentialName: null,
    tokenId: "tok-1",
    sessionId: null,
    txnId: null,
    trace: null,
    durationMs: 12,
    refusalKind: null,
    errorKind: null,
    runId: null,
    exitCode: null,
    sentence: "ran a task",
    scope: "group",
    ...over
  };
}

// ── Members and online counts ────────────────────────────────────────────────────────────────

describe("groupMemberRows / groupFleetCounts", () => {
  it("maps canonical members, overlays fleet observation and never fills presence", () => {
    const status = parsedStatus();
    const rows = groupMemberRows(status, fleetFixture(), DEV_A);
    expect(rows.map((row) => row.id)).toEqual([DEV_A, DEV_B, DEV_C]);
    expect(rows[0]).toMatchObject({ name: "workshop", role: "admin", isSelf: true, presence: "online", version: "2.2.7" });
    expect(rows[1]).toMatchObject({ name: "attic", isSelf: false, presence: "offline", version: "2.2.6", lastSeenMs: NOW_MS - 120_000 });
    expect(rows[2]).toMatchObject({ name: "loft", presence: "unknown", lastSeenMs: null });
    expect(groupFleetCounts(rows)).toEqual({ total: 3, online: 1, offline: 1, unknown: 1 });
  });

  it("without a fleet read every row is explicitly unknown; self falls back to the canonical version", () => {
    const status = parsedStatus();
    const rows = groupMemberRows(status, null, DEV_A);
    expect(rows.every((row) => row.presence === "unknown")).toBe(true);
    expect(rows[0].version).toBe(status.version);
    expect(rows[1].version).toBeNull();
    expect(groupFleetCounts(rows)).toEqual({ total: 3, online: 0, offline: 0, unknown: 3 });
  });

  it("appends fleet machines that are not in the canonical member list and marks self by thisId", () => {
    const status = parsedStatus({
      deviceId: DEV_C,
      members: [{ id: DEV_A, name: "workshop", role: "admin", isSelf: false }]
    });
    const fleet = parseHostlessFleet({
      this_device_id: DEV_B,
      machines: [
        { id: DEV_A, name: "workshop", role: "admin", presence: "online", version: "2.2.7" },
        { id: DEV_B, name: "attic", role: "member", presence: "online", version: "2.2.7" }
      ]
    });
    const rows = groupMemberRows(status, fleet, DEV_B);
    expect(rows.map((row) => row.id)).toEqual([DEV_A, DEV_B]);
    expect(rows[0].isSelf).toBe(false);
    expect(rows[1].isSelf).toBe(true);
    expect(rows[1].name).toBe("attic");
  });
});

// ── Pending changes ──────────────────────────────────────────────────────────────────────────

function proposalRaw(over: Record<string, unknown> = {}) {
  return {
    proposal_id: "prop-1",
    kind: "admin_add",
    target_device_id: DEV_B,
    target_name: "attic",
    required_signers: [DEV_A, DEV_B],
    collected_signers: [DEV_A],
    missing_signers: [DEV_B],
    state: "pending_signatures",
    generation: 5,
    proposed_by: DEV_A,
    created_ms: NOW_MS - 60_000,
    expires_ms: EXPIRES_MS,
    ...over
  };
}

describe("pending changes", () => {
  const status = parsedStatus({ sync: { pendingProposals: 2 } });
  const proposals = parseHostlessProposals({
    proposals: [proposalRaw(), proposalRaw({ proposal_id: "prop-2", kind: "policy", target_name: null, created_ms: NOW_MS - 10_000, required_signers: [DEV_A], collected_signers: [], missing_signers: [DEV_A] })],
    incoming: []
  });

  it("counts pending proposals from status and status pendingAcceptance", () => {
    expect(groupPendingCount(status)).toBe(2);
    expect(
      groupPendingCount(
        parsedStatus({
          sync: { pendingProposals: 1 },
          pendingAcceptance: [{ kind: "admin_add", proposal_id: "p", fence_id: null, from_device_id: DEV_B, from_name: "attic", target_device_id: DEV_A, expires_at_ms: EXPIRES_MS, summary: "make this machine admin" }]
        })
      )
    ).toBe(2);
  });

  it("builds items newest first, keeps progress from real signers and never invents one", () => {
    const items = pendingChangeItems(status, proposals, "workshop");
    expect(items.map((item) => item.key)).toEqual(["prop-2", "prop-1"]);
    const policy = items[0];
    expect(policy).toMatchObject({ kind: "policy", required: 1, collected: 0, missing: 1, missingNames: ["workshop"] });
    const add = items[1];
    expect(add).toMatchObject({
      proposalId: "prop-1",
      kind: "admin_add",
      generation: 5,
      targetName: "attic",
      required: 2,
      collected: 1,
      missing: 1,
      missingNames: ["attic"],
      fromAcceptance: false
    });
    expect(pendingChangeTitle(add, tr)).toBe("将 attic 提升为管理员");
    expect(pendingChangeInitiator(add, status, tr)).toBe("workshop");
  });

  it("falls back to status pendingAcceptance, dedupes proposals it already carries and labels unknown kinds", () => {
    const withAcceptance = parsedStatus({
      sync: { pendingProposals: 1 },
      pendingAcceptance: [
        { kind: "admin_add", proposal_id: "prop-1", fence_id: null, from_device_id: DEV_B, from_name: "attic", target_device_id: DEV_A, expires_at_ms: EXPIRES_MS, summary: "duplicate" },
        { kind: "recovery", proposal_id: "prop-rec", fence_id: null, from_device_id: DEV_C, from_name: "loft", target_device_id: null, expires_at_ms: EXPIRES_MS, summary: "recovery needs this machine" }
      ]
    });
    const items = pendingChangeItems(withAcceptance, proposals, "workshop");
    expect(items.map((item) => item.key)).toEqual(["prop-2", "prop-1", "prop-rec"]);
    const recovery = items[2];
    expect(recovery).toMatchObject({ kind: "recovery", fromAcceptance: true, required: 0, needsMyAcceptance: true });
    expect(pendingChangeTitle(recovery, tr)).toBe("锚点恢复");
    expect(pendingChangeInitiator(recovery, withAcceptance, tr)).toBe("loft");
  });

  it("works from the status alone when the proposal read failed", () => {
    const acceptanceOnly = parsedStatus({
      pendingAcceptance: [{ kind: "admin_add", proposal_id: null, fence_id: "f", from_device_id: null, from_name: null, target_device_id: DEV_A, expires_at_ms: EXPIRES_MS, summary: "raw server summary" }]
    });
    const items = pendingChangeItems(acceptanceOnly, null, "workshop");
    expect(items).toHaveLength(1);
    expect(items[0]).toMatchObject({
      key: "acceptance:admin_add:0",
      targetName: "workshop",
      fromAcceptance: true,
      proposalId: null
    });
    expect(pendingChangeTitle(items[0], tr)).toBe("将 workshop 提升为管理员");
    expect(pendingChangeInitiator(items[0], acceptanceOnly, tr)).toBe("未知发起人");
  });

  it("treats final proposal states as not pending, and states pending ones as pending", () => {
    for (const state of ["applied", "expired", "declined", "withdrawn", "rejected", "failed", "cancelled", "canceled"]) {
      expect(isPendingProposalState(state)).toBe(false);
    }
    expect(isPendingProposalState("pending_signatures")).toBe(true);
    expect(isPendingProposalState("pending_acceptance")).toBe(true);
    const finalOnly = parseHostlessProposals({ proposals: [proposalRaw({ state: "declined" })] });
    expect(pendingChangeItems(status, finalOnly, "workshop").map((item) => item.key)).toEqual([]);
  });

  it("falls back to the raw summary for an unknown change kind, then to the raw kind", () => {
    expect(pendingChangeTitle({ kind: "mystery", targetName: null, summary: "Custom server summary", fromName: null }, tr)).toBe("Custom server summary");
    expect(pendingChangeTitle({ kind: "mystery", targetName: null, summary: "", fromName: null }, tr)).toBe("mystery");
    expect(pendingChangeTitle({ kind: "admin_remove", targetName: "attic", summary: "", fromName: null }, tr)).toBe("移除管理员 attic");
    expect(pendingChangeTitle({ kind: "policy", targetName: null, summary: "", fromName: null }, tr)).toBe("更改群组策略");
  });
});

// ── Activity classification and view rows ────────────────────────────────────────────────────

describe("activityCategory", () => {
  const row = (over: Partial<HostlessAuditRow>) => auditRow(over);
  it("maps group and access kinds and namespaces, refusals and tool-less events; everything else is a task", () => {
    expect(activityCategory(row({ kind: "member", tool: "" }))).toBe("group");
    expect(activityCategory(row({ kind: "call", tool: "invite.create" }))).toBe("group");
    expect(activityCategory(row({ kind: "token_issue", tool: "" }))).toBe("access");
    expect(activityCategory(row({ kind: "call", tool: "token.list" }))).toBe("access");
    expect(activityCategory(row({ kind: "call", tool: "", outcome: "refused" }))).toBe("access");
    expect(activityCategory(row({ kind: "call", tool: "runs.exec", outcome: "denied" }))).toBe("access");
    expect(activityCategory(row({ kind: "call", tool: "", refusalKind: "scope" }))).toBe("access");
    expect(activityCategory(row({ kind: "call", tool: "runs.exec" }))).toBe("task");
    expect(activityCategory(row({ kind: "mystery", tool: "runs.exec" }))).toBe("task");
    expect(activityCategory(row({ kind: "mystery", tool: "" }))).toBe("access");
    expect(activityCategory(row({ kind: "mystery", tool: "runs.exec", outcome: "refused" }))).toBe("access");
  });

  it("labels every filter in both languages", () => {
    expect(activityCategoryLabel("all", tr)).toBe("全部");
    expect(activityCategoryLabel("task", tr)).toBe("调用");
    expect(activityCategoryLabel("group", tr)).toBe("群组");
    expect(activityCategoryLabel("access", tr)).toBe("接入");
    expect(activityCategoryLabel("all", (_zh, en) => en)).toBe("All");
    expect(activityCategoryLabel("access", (_zh, en) => en)).toBe("Access");
  });

  it("maps outcomes honestly, including refusal kinds and unknown values", () => {
    expect(activityOutcome(row({ outcome: "ok" }), tr)).toEqual({ text: "成功", tone: "ok" });
    expect(activityOutcome(row({ outcome: "refused" }), tr)).toEqual({ text: "已拒绝", tone: "warn" });
    expect(activityOutcome(row({ outcome: "error" }), tr)).toEqual({ text: "失败", tone: "danger" });
    // Known refusal kinds map to plain words; an unknown code never leaks into the sentence.
    expect(activityOutcome(row({ outcome: "refused", refusalKind: "approval_denied" }), tr)).toEqual({
      text: "已拒绝 · 没有确认",
      tone: "warn"
    });
    expect(activityOutcome(row({ outcome: "refused", refusalKind: "scope" }), tr)).toEqual({ text: "已拒绝", tone: "warn" });
    expect(activityOutcome(row({ outcome: "weird-outcome" }), tr)).toEqual({ text: "weird-outcome", tone: "neutral" });
  });
});

describe("activity diagnostics and refusal fields", () => {
  it("parses the hostless refusal field plus new diagnostics and window cursor", () => {
    const audit = parseHostlessAudit({
      lines: [
        {
          ts_ms: NOW_MS,
          tool: "runs.exec",
          outcome: "error",
          refusal: null,
          credential_name: "work-dsh-mcp",
          error_kind: "executed_failure",
          run_id: "run-abc123",
          exit_code: 1,
          duration_ms: 3_400,
          sentence: "runs.exec returned an error"
        },
        {
          ts_ms: NOW_MS - 1_000,
          tool: "task.end",
          outcome: "refused",
          refusal: "tool_not_permitted",
          duration_ms: 28
        }
      ],
      window: { limit: 200, returned: 200, before_ms: null, oldest_ms: NOW_MS - 1_000, has_more: true }
    });
    expect(audit.lines[0]).toMatchObject({
      credentialName: "work-dsh-mcp",
      errorKind: "executed_failure",
      runId: "run-abc123",
      exitCode: 1,
      refusalKind: null
    });
    expect(audit.lines[1].refusalKind).toBe("tool_not_permitted");
    expect(audit.window).toMatchObject({ beforeMs: null, oldestMs: NOW_MS - 1_000, hasMore: true });
    expect(activityWindowHasMore(audit)).toBe(true);
  });

  it("keeps a refusal reason, an executed exit code, a timeout and a sent-unacked cause visible", () => {
    expect(activityOutcome(auditRow({ outcome: "refused", refusalKind: "tool_not_permitted" }), tr)).toEqual({
      text: "已拒绝 · 当前权限不允许",
      tone: "warn"
    });
    expect(activityOutcome(auditRow({ outcome: "refused", refusalKind: "token_revoked" }), tr)).toEqual({
      text: "已拒绝 · 连接凭证已失效",
      tone: "warn"
    });
    // An unrecognized code is never printed; the row still says it was refused.
    expect(activityOutcome(auditRow({ outcome: "refused", refusalKind: "some_internal_code" }), tr)).toEqual({
      text: "已拒绝",
      tone: "warn"
    });
    expect(activityOutcome(auditRow({ outcome: "error", errorKind: "executed_failure", exitCode: 1 }), tr)).toEqual({
      text: "失败 · 退出码 1",
      tone: "danger"
    });
    expect(activityOutcome(auditRow({ outcome: "error", errorKind: "run_timeout" }), tr)).toEqual({
      text: "失败 · 超时",
      tone: "danger"
    });
    expect(activityOutcome(auditRow({ outcome: "error" }), tr)).toEqual({ text: "失败", tone: "danger" });
    expect(activityOutcome(auditRow({ outcome: "sent_unacked", refusalKind: "timeout" }), tr)).toEqual({
      text: "已发送，未确认 · 超时",
      tone: "warn"
    });
    const unacked = auditRow({ outcome: "sent_unacked", tool: "state.get", refusalKind: "target_unreachable" });
    expect(activityCategory(unacked)).toBe("task");
  });

  it("formats a duration, shows a token name and adds a short run id only on failures", () => {
    const ok = buildActivityRows(
      [
        auditRow({
          tsMs: NOW_MS,
          tool: "runs.exec",
          outcome: "ok",
          callerDeviceId: DEV_B,
          credentialName: "work-dsh-mcp",
          runId: "run-ok-0123456789abcdef",
          durationMs: 155_193
        })
      ],
      null,
      tr,
      NOW_MS
    )[0];
    expect(ok.meta).toEqual(["AI 客户端", "群组令牌 work-dsh-mcp", "耗时 2m 35s"]);
    expect(ok.runText).toBeNull();
    expect(ok.outcome).toBe("成功");
    const failed = buildActivityRows(
      [
        auditRow({
          tsMs: NOW_MS,
          tool: "runs.exec",
          outcome: "error",
          callerDeviceId: DEV_B,
          credentialName: "work-dsh-mcp",
          errorKind: "executed_failure",
          runId: "run-0123456789abcdef",
          exitCode: 7,
          durationMs: 3_400
        })
      ],
      null,
      tr,
      NOW_MS
    )[0];
    expect(failed.meta).toEqual(["AI 客户端", "群组令牌 work-dsh-mcp", "耗时 3.4 s", "运行 …456789abcdef"]);
    expect(failed.outcome).toBe("失败 · 退出码 7");
    expect(failed.runText).toBe("…456789abcdef");
    expect(formatActivityDuration(950)).toBe("950 ms");
    expect(formatActivityDuration(3_400)).toBe("3.4 s");
    expect(formatActivityDuration(31_097)).toBe("31.1 s");
    expect(formatActivityDuration(null)).toBeNull();
    expect(shortRunId("run-short")).toBe("run-short");
    expect(activityErrorDetail(auditRow({ errorKind: "too_many_sessions" }), tr)).toBe("会话上限");
  });
});

describe("activity rows, day groups, counts and filters", () => {
  const status = parsedStatus();
  const today = new Date();
  const todayNoon = new Date(today.getFullYear(), today.getMonth(), today.getDate(), 12, 0, 0).getTime();
  const yesterdayNoon = new Date(today.getFullYear(), today.getMonth(), today.getDate() - 1, 12, 0, 0).getTime();
  const rows: HostlessAuditRow[] = [
    auditRow({ tsMs: todayNoon, tool: "runs.exec", kind: "call", outcome: "ok" }),
    auditRow({ tsMs: todayNoon - 1_000, tool: "", kind: "member", outcome: "ok", refusalKind: null }),
    auditRow({ tsMs: todayNoon - 2_000, tool: "token.list", kind: "call", outcome: "refused", refusalKind: "scope", sentence: "token list denied" }),
    auditRow({ tsMs: yesterdayNoon, tool: "files.read", kind: "call", outcome: "ok", sentence: "read a file" }),
    auditRow({ tsMs: null, tool: "", kind: "mystery", outcome: "ok", sentence: "no timestamp row" })
  ];

  it("orders newest first, drops rows without a timestamp to the end and groups by local day", () => {
    const views = buildActivityRows(rows, status, tr, Date.now());
    expect(views.map((view) => view.title)).toEqual([
      "调用 runs.exec · attic",
      "member · attic",
      "调用 token.list · attic",
      "调用 files.read · attic",
      "mystery · attic"
    ]);
    const groups = groupActivityRows(views);
    expect(groups).toHaveLength(3);
    expect(groups[0].label.startsWith("今天")).toBe(true);
    expect(groups[0].rows).toHaveLength(3);
    expect(groups[1].label.startsWith("昨天")).toBe(true);
    expect(groups[1].rows).toHaveLength(1);
    expect(groups[2]).toMatchObject({ key: "unknown", label: "时间未知" });
    expect(groups[2].rows[0].category).toBe("access");
  });

  it("counts categories and filters by category and free-text search", () => {
    const views = buildActivityRows(rows, status, tr, Date.now());
    expect(activityCounts(views)).toEqual({ all: 5, task: 2, group: 1, access: 2 });
    expect(filterActivityRows(views, "task", "").map((view) => view.row.tool)).toEqual(["runs.exec", "files.read"]);
    expect(filterActivityRows(views, "group", "").map((view) => view.row.kind)).toEqual(["member"]);
    expect(filterActivityRows(views, "all", "denied")).toHaveLength(1);
    expect(filterActivityRows(views, "all", "FILES.READ")).toHaveLength(1);
    expect(filterActivityRows(views, "all", "no such activity")).toEqual([]);
    expect(filterActivityRows(views, "access", "runs.exec")).toEqual([]);
  });

  it("keeps the raw kind/tool text in the title so an unknown row is never disguised", () => {
    const views = buildActivityRows([auditRow({ kind: "odd_event", tool: "custom.act", sentence: "it happened" })], status, tr, Date.now());
    expect(views[0].title).toBe("调用 custom.act · attic");
    expect(views[0].category).toBe("task");
    const noTool = buildActivityRows([auditRow({ kind: "odd_event", tool: "" })], status, tr, Date.now());
    expect(noTool[0].title).toBe("odd_event · attic");
    expect(noTool[0].category).toBe("access");
  });

  it("formats relative time and durations from real timestamps", () => {
    const now = 1_000_000_000_000;
    expect(relativeTime(now - 20_000, now, tr)).toBe("刚刚");
    expect(relativeTime(now - 5 * 60_000, now, tr)).toBe("5 分钟前");
    expect(relativeTime(now - 3 * 3_600_000, now, tr)).toBe("3 小时前");
    expect(relativeTime(now - 3 * 86_400_000, now, tr)).toMatch(/^\d{2}-\d{2} \d{2}:\d{2}$/);
    expect(relativeTime(null, now, tr)).toBe("—");
    expect(relativeDuration(now - 30_000, now, tr)).toBe("不到 1 分钟");
    expect(relativeDuration(now - 12 * 60_000, now, tr)).toBe("12 分钟");
    expect(relativeDuration(now - 5 * 3_600_000, now, tr)).toBe("5 小时");
    expect(relativeDuration(now - 2 * 86_400_000, now, tr)).toBe("2 天");
    expect(formatLocalFull(NOW_MS)).toMatch(/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}$/);
    expect(shortId(DEV_A)).toBe("aaaaaaaaaaaa…");
    expect(shortId("short")).toBe("short");
  });

  it("uses the requested window limit and tells when the audit window was truncated", () => {
    expect(GROUP_AUDIT_LIMIT).toBe(20);
    expect(LIMITS.activity).toBe(200);
    expect(LIMITS.recent).toBe(4);
    const full = parseHostlessAudit({ lines: [auditRow()], window: { limit: 200, returned: 1 } });
    expect(activityWindowTruncated(full)).toBe(false);
    const truncated = parseHostlessAudit({ lines: [auditRow()], window: { limit: 1, returned: 1 }, partial: true });
    expect(activityWindowTruncated(truncated)).toBe(true);
    expect(activityWindowTruncated(null)).toBe(false);
  });
});

describe("activityMachineRows", () => {
  const status = parsedStatus();

  it("uses audit fanout reachability when the read succeeded, falling back to fleet presence for unlisted members", () => {
    const audit = parseHostlessAudit({
      lines: [],
      members: [
        { id: DEV_A, name: "workshop", reachable: true, rows: 3 },
        { id: DEV_B, name: "attic", reachable: false, error: "timeout" }
      ]
    });
    const machines = activityMachineRows(status, fleetFixture(), audit, "ok", DEV_A);
    expect(machines.map((machine) => [machine.name, machine.online, machine.activityComplete])).toEqual([
      ["workshop", true, true],
      ["attic", false, false],
      ["loft", null, null]
    ]);
    expect(activityReachableCount(machines)).toBe(1);
    expect(activityOfflineNames(machines)).toEqual(["attic"]);
  });

  it("falls back to fleet presence and reports activity as not observable when the audit read failed", () => {
    const machines = activityMachineRows(status, fleetFixture(), null, "failed", DEV_A);
    expect(machines.map((machine) => [machine.name, machine.online, machine.activityComplete])).toEqual([
      ["workshop", true, null],
      ["attic", false, null],
      ["loft", null, null]
    ]);
    expect(activityReachableCount(machines)).toBe(1);
    expect(activityOfflineNames(machines)).toEqual(["attic"]);
  });

  it("is honestly unknown when neither the audit nor the fleet read answered", () => {
    for (const state of ["failed", "unknown", "loading"] as ActivityAuditState[]) {
      const machines = activityMachineRows(status, null, null, state, DEV_A);
      expect(machines.map((machine) => [machine.name, machine.online, machine.activityComplete])).toEqual([
        ["workshop", null, null],
        ["attic", null, null],
        ["loft", null, null]
      ]);
      expect(activityReachableCount(machines)).toBe(0);
      expect(activityOfflineNames(machines)).toEqual([]);
    }
  });
});

// ── Invite links and the bounded invites read ────────────────────────────────────────────────

describe("invite links", () => {
  it("builds the canonical invite URI only from a real group id, invite id, code and hints object", () => {
    expect(buildInviteUri(GROUP_ID, INVITE_ID, INVITE_CODE, {})).toBe(INVITE_URI);
    const uri = buildInviteUri(GROUP_ID, INVITE_ID, INVITE_CODE, INVITE_HINTS);
    expect(uri).not.toBeNull();
    const parsed = new URL(uri as string);
    expect(parsed.protocol).toBe("summrise:");
    expect(parsed.searchParams.get("g")).toBe(GROUP_ID);
    expect(parsed.searchParams.get("i")).toBe(INVITE_ID);
    expect(parsed.searchParams.get("c")).toBe(INVITE_CODE);
    const encoded = parsed.searchParams.get("h");
    expect(encoded).toBe(base64UrlEncodeUtf8(JSON.stringify(INVITE_HINTS)));
    const compact = encoded as string;
    const padded = compact.replace(/-/g, "+").replace(/_/g, "/") + "=".repeat((4 - (compact.length % 4)) % 4);
    const decoded = new TextDecoder().decode(Uint8Array.from(atob(padded), (ch) => ch.charCodeAt(0)));
    expect(JSON.parse(decoded)).toEqual(INVITE_HINTS);
  });

  it("returns null instead of inventing any missing field", () => {
    expect(buildInviteUri("", INVITE_ID, INVITE_CODE, INVITE_HINTS)).toBeNull();
    expect(buildInviteUri(GROUP_ID, " ", INVITE_CODE, INVITE_HINTS)).toBeNull();
    expect(buildInviteUri(GROUP_ID, INVITE_ID, "", INVITE_HINTS)).toBeNull();
    expect(buildInviteUri(GROUP_ID, INVITE_ID, INVITE_CODE, null)).toBeNull();
    expect(buildInviteUri(GROUP_ID, INVITE_ID, INVITE_CODE, "hints")).toBeNull();
  });

  const liveRaw = (over: Record<string, unknown> = {}) => ({
    invites: [{ id: INVITE_ID, state: "live", expires_ms: EXPIRES_MS, created_ms: NOW_MS - 1_000, code: INVITE_CODE, bound: false, ...over }],
    live: 1,
    invite_hints: INVITE_HINTS
  });

  it("parses a live invite with its real code and hints into a copyable link", () => {
    const page = parseGroupInvitesPage(liveRaw(), GROUP_ID);
    expect(page.liveCount).toBe(1);
    expect(page.live).toHaveLength(1);
    expect(page.link).not.toBeNull();
    expect(page.link?.invite.id).toBe(INVITE_ID);
    expect(page.link?.invite.expiresMs).toBe(EXPIRES_MS);
    expect(page.link?.code).toBe(INVITE_CODE);
    expect(page.link?.uri).toBe(buildInviteUri(GROUP_ID, INVITE_ID, INVITE_CODE, INVITE_HINTS));
  });

  it("keeps the code alone when hints are absent, and states no-link when the code is absent", () => {
    const noHints = parseGroupInvitesPage({ invites: [{ id: INVITE_ID, state: "live", code: INVITE_CODE }], live: 1 }, GROUP_ID);
    expect(noHints.link).toMatchObject({ code: INVITE_CODE, uri: null });
    const noCode = parseGroupInvitesPage({ invites: [{ id: INVITE_ID, state: "live" }], live: 1, invite_hints: INVITE_HINTS }, GROUP_ID);
    expect(noCode.link).toMatchObject({ code: null, uri: null });
    expect(noCode.liveCount).toBe(1);
    const noGroup = parseGroupInvitesPage({ invites: [{ id: INVITE_ID, state: "live", code: INVITE_CODE }], live: 1, invite_hints: INVITE_HINTS }, null);
    expect(noGroup.link).toMatchObject({ code: INVITE_CODE, uri: null });
  });

  it("picks the first live invite that carries a code, reports no live invites without faking one, and trusts body group_id only as a fallback", () => {
    const two = parseGroupInvitesPage(
      {
        invites: [
          { id: "inv-no-code", state: "live" },
          { id: "inv-with-code", state: "live", code: INVITE_CODE },
          { id: "inv-ended", state: "revoked", code: "dead" }
        ],
        live: 2,
        invite_hints: INVITE_HINTS,
        group_id: GROUP_ID
      },
      null
    );
    expect(two.liveCount).toBe(2);
    expect(two.live.map((invite) => invite.id)).toEqual(["inv-no-code", "inv-with-code"]);
    expect(two.link?.invite.id).toBe("inv-with-code");
    expect(two.link?.uri).toBe(buildInviteUri(GROUP_ID, "inv-with-code", INVITE_CODE, INVITE_HINTS));
    const none = parseGroupInvitesPage({ invites: [], live: 0 }, GROUP_ID);
    expect(none.link).toBeNull();
    expect(none.liveCount).toBe(0);
    const cleared = parseGroupInvitesPage({ invites: [], live: 0, cleared: { at_ms: NOW_MS, at_fence_id: "f", reason: "admin-change" } }, GROUP_ID);
    expect(cleared.list.cleared).toMatchObject({ atMs: NOW_MS, reason: "admin-change" });
  });
});

describe("readGroupInvitesPage", () => {
  const okBody = {
    invites: [{ id: INVITE_ID, state: "live", expires_ms: EXPIRES_MS, code: INVITE_CODE }],
    live: 1,
    invite_hints: INVITE_HINTS
  };

  it("reads one bounded GET and parses the real link", async () => {
    const { fetchFn, calls } = makeFetch({ "GET /api/group/invites": () => reply(200, okBody) });
    const read = await readGroupInvitesPage(GROUP_ID, fetchFn);
    expect(read.kind).toBe("ok");
    if (read.kind === "ok") {
      const page: GroupInvitesPage = read.value;
      expect(page.link?.uri).toBe(buildInviteUri(GROUP_ID, INVITE_ID, INVITE_CODE, INVITE_HINTS));
    }
    expect(calls).toHaveLength(1);
    expect(calls[0]).toMatchObject({ method: "GET", url: "/api/group/invites", body: null });
  });

  it("maps 404/405/501 to unavailable", async () => {
    for (const status of [404, 405, 501]) {
      const { fetchFn } = makeFetch({ "GET /api/group/invites": () => reply(status, {}) });
      const read = await readGroupInvitesPage(GROUP_ID, fetchFn);
      expect(read).toEqual({ kind: "unavailable", status, code: null });
    }
  });

  it("names a refusal with its code and Retry-After, and names a transport failure", async () => {
    const refusedFetch: FetchLike = async () => failReply(503, "busy", "group busy", 1500);
    const refused = await readGroupInvitesPage(GROUP_ID, refusedFetch);
    expect(refused).toEqual({ kind: "failed", status: 503, reason: "group busy", code: "busy", retryAfterMs: 1500 });
    expect(isHostlessFailure(refused)).toBe(true);

    const brokenFetch: FetchLike = async () => {
      throw new Error("socket closed");
    };
    const broken = await readGroupInvitesPage(GROUP_ID, brokenFetch);
    expect(broken).toMatchObject({ kind: "failed", status: 0, reason: "socket closed" });
    expect(isHostlessFailure(broken)).toBe(true);
  });

  it("does not confuse a valid empty list with a failure", async () => {
    const { fetchFn } = makeFetch({ "GET /api/group/invites": () => reply(200, { invites: [], live: 0 }) });
    const read: HostlessRead<GroupInvitesPage> = await readGroupInvitesPage(GROUP_ID, fetchFn);
    expect(read.kind).toBe("ok");
    if (read.kind === "ok") {
      expect(read.value.liveCount).toBe(0);
      expect(read.value.link).toBeNull();
    }
  });
});

describe("recovery view fixture (used by the machines page cases)", () => {
  it("parses the anchor and recovery-needed reason the page renders", () => {
    const view = parseHostlessRecoveryView({
      needed: true,
      reason: "anchor_required",
      anchor: { configured: true, pubkey: "d".repeat(64), fingerprint: ANCHOR_FP },
      pending: null,
      conflict: null
    });
    expect(view.needed).toBe(true);
    expect(view.reason).toBe("anchor_required");
    expect(view.anchor.fingerprint).toBe(ANCHOR_FP);
  });
});
