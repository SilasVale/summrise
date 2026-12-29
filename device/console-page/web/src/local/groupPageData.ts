/**
 * Pure data helpers for the navigation-redesign group pages (总览 / 机器 / 活动).
 *
 * The three pages render only the page body; every fact here comes from the existing
 * `/api/group/*` readers and `HostlessStatus` / `HostlessFleet`. Nothing in this file invents a
 * member, an online state, a pending change or an activity row: unknown fields stay null and the
 * components draw an honest loading / unavailable / error state instead of a filled-in zero.
 *
 * One reader lives here because the shared invite list parser drops the two fields the invite
 * card needs to show a copyable invite: `GET /api/group/invites` also returns `code` (for invites
 * issued on this machine) and `invite_hints` (the unsigned bootstrap hints used to build the
 * canonical `summrise://join?...` URI). `readGroupInvitesPage` performs one bounded GET of that
 * same route and runs the canonical `parseHostlessInvites` on the answer, so list semantics stay
 * identical to the group panel.
 */
import type { HostlessFailure, HostlessRead } from "../localApi";
import { GROUP_READ_REQUEST_MS, parseHostlessInvites } from "../localApi";
import { dDeviceName } from "./dGroupCopy";
import type {
  HostlessAudit,
  HostlessAuditRow,
  HostlessFleet,
  HostlessFleetMachine,
  HostlessInvite,
  HostlessInvites,
  HostlessProposals,
  HostlessProposal,
  HostlessStatus,
  Presence
} from "./localGroupModel";

/** The page's one bilingual pair picker (`useTr`), passed into pure helpers so they stay testable. */
export type Tr = (zh: string, en: string) => string;

/** Bounded audit window the overview's recent-activity card reads (newest 4 are mapped). */
export const GROUP_AUDIT_LIMIT = 20;
/** Bounded audit window the activity page reads for its timeline (newest first, capped). */
export const GROUP_ACTIVITY_AUDIT_LIMIT = 200;
/** How many newest rows the overview's recent-activity card maps. */
export const GROUP_RECENT_ACTIVITY_COUNT = 4;

const pad2 = (value: number): string => String(value).padStart(2, "0");
const EN_MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"] as const;

export function shortId(value: string): string {
  const trimmed = value.trim();
  return trimmed.length > 12 ? `${trimmed.slice(0, 12)}…` : trimmed;
}

// ── Members and fleet ─────────────────────────────────────────────────────────────────────────

export type GroupMemberRow = {
  id: string;
  name: string;
  role: string;
  isSelf: boolean;
  presence: Presence;
  version: string | null;
  lastSeenMs: number | null;
  observedMs: number | null;
  error: string | null;
  reachable: boolean;
};

/** Members of the group as this machine can observe them (status first, fleet observation over it). */
export function groupMemberRows(
  status: HostlessStatus | null,
  fleet: HostlessFleet | null,
  thisId: string | null
): GroupMemberRow[] {
  if (status === null) return [];
  const observed = new Map<string, HostlessFleetMachine>();
  for (const machine of fleet?.machines ?? []) observed.set(machine.id, machine);
  const rows: GroupMemberRow[] = [];
  const seen = new Set<string>();
  for (const member of status.members) {
    seen.add(member.id);
    const view = observed.get(member.id);
    const self =
      member.isSelf ||
      member.id === status.thisDeviceId ||
      (thisId !== null && thisId !== "" && member.id === thisId);
    rows.push({
      id: member.id,
      name: member.name || member.id.slice(0, 12),
      role: member.role,
      isSelf: self,
      presence: view?.presence ?? "unknown",
      version: view?.version ?? (self ? status.version : null),
      lastSeenMs: view?.lastSeenMs ?? null,
      observedMs: view?.observedMs ?? null,
      error: view?.error ?? null,
      reachable: view !== undefined ? view.presence === "online" : self
    });
  }
  for (const machine of fleet?.machines ?? []) {
    if (seen.has(machine.id)) continue;
    rows.push({
      id: machine.id,
      name: machine.name || machine.id.slice(0, 12),
      role: machine.role,
      isSelf: machine.isSelf || machine.id === status.thisDeviceId || (thisId !== null && machine.id === thisId),
      presence: machine.presence,
      version: machine.version,
      lastSeenMs: machine.lastSeenMs,
      observedMs: machine.observedMs,
      error: machine.error,
      reachable: machine.presence === "online"
    });
  }
  return rows;
}

export type GroupFleetCounts = { total: number; online: number; offline: number; unknown: number };

export function groupFleetCounts(rows: readonly GroupMemberRow[]): GroupFleetCounts {
  let online = 0;
  let offline = 0;
  let unknown = 0;
  for (const row of rows) {
    if (row.presence === "online") online += 1;
    else if (row.presence === "offline") offline += 1;
    else unknown += 1;
  }
  return { total: rows.length, online, offline, unknown };
}

/** The status summary's pending count (proposals awaiting co-signing + changes awaiting this machine). */
export function groupPendingCount(status: HostlessStatus): number {
  return Math.max(0, status.sync.pendingProposals) + status.pendingAcceptance.length;
}

// ── Pending changes ──────────────────────────────────────────────────────────────────────────

const FINAL_PROPOSAL_STATES = new Set([
  "applied",
  "expired",
  "declined",
  "withdrawn",
  "rejected",
  "failed",
  "cancelled",
  "canceled"
]);

export function isPendingProposalState(state: string): boolean {
  return !FINAL_PROPOSAL_STATES.has(state.trim().toLowerCase());
}

export type PendingChangeItem = {
  /** Stable render key: proposal id when present, else a synthetic acceptance key. */
  key: string;
  proposalId: string | null;
  kind: string;
  state: string;
  /** The server's own summary; only shown when the kind has no local label. */
  summary: string;
  generation: number | null;
  targetId: string | null;
  targetName: string | null;
  proposedBy: string | null;
  fromName: string | null;
  createdMs: number | null;
  expiresMs: number | null;
  required: number;
  collected: number;
  missing: number;
  missingNames: string[];
  targetAccepted: boolean;
  needsMySignature: boolean;
  needsMyAcceptance: boolean;
  /** True for an item that exists only in `status.pendingAcceptance` (no proposal row read). */
  fromAcceptance: boolean;
};

const SELF_TARGET_KINDS = new Set(["admin_add", "admin_remove", "admin_leave"]);

/**
 * Real pending changes from `/api/group/proposals` plus the status's `pendingAcceptance`, deduped
 * by proposal id. A proposal read failure still shows the acceptance summaries the status carries;
 * nothing is synthesised beyond the data those two sources return.
 */
export function pendingChangeItems(
  status: HostlessStatus | null,
  proposals: HostlessProposals | null,
  thisName: string
): PendingChangeItem[] {
  if (status === null) return [];
  const items: PendingChangeItem[] = [];
  const covered = new Set<string>();
  if (proposals !== null) {
    const seen = new Set<string>();
    for (const proposal of [...proposals.proposals, ...proposals.incoming]) {
      if (seen.has(proposal.proposalId)) continue;
      seen.add(proposal.proposalId);
      covered.add(proposal.proposalId);
      if (!isPendingProposalState(proposal.state)) continue;
      items.push(fromProposal(status, proposal));
    }
  }
  status.pendingAcceptance.forEach((entry, index) => {
    if (entry.proposalId !== null && covered.has(entry.proposalId)) return;
    const targetId = entry.targetDeviceId;
    const targetName =
      targetId !== null && targetId !== ""
        ? dDeviceName(status, targetId)
        : SELF_TARGET_KINDS.has(entry.kind)
          ? thisName
          : null;
    const fromName = entry.fromName ?? (entry.fromDeviceId !== null ? dDeviceName(status, entry.fromDeviceId) : null);
    items.push({
      key: entry.proposalId ?? `acceptance:${entry.kind}:${index}`,
      proposalId: entry.proposalId,
      kind: entry.kind,
      state: "pending_acceptance",
      summary: entry.summary,
      generation: null,
      targetId,
      targetName,
      proposedBy: entry.fromDeviceId,
      fromName,
      createdMs: null,
      expiresMs: entry.expiresAtMs,
      required: 0,
      collected: 0,
      missing: 0,
      missingNames: [],
      targetAccepted: false,
      needsMySignature: false,
      needsMyAcceptance: true,
      fromAcceptance: true
    });
  });
  // Newest first; items without a creation time keep their source order after timed ones.
  return items
    .map((item, index) => ({ item, index }))
    .sort((left, right) => {
      const a = left.item.createdMs;
      const b = right.item.createdMs;
      if (a === null && b === null) return left.index - right.index;
      if (a === null) return 1;
      if (b === null) return -1;
      if (a !== b) return b - a;
      return left.index - right.index;
    })
    .map((entry) => entry.item);
}

function fromProposal(status: HostlessStatus, proposal: HostlessProposal): PendingChangeItem {
  const targetId = proposal.targetDeviceId;
  const targetName =
    proposal.targetName ?? (targetId !== null && targetId !== "" ? dDeviceName(status, targetId) : null);
  const required = Math.max(
    proposal.requiredSigners.length,
    proposal.collectedSigners.length + proposal.missingSigners.length
  );
  return {
    key: proposal.proposalId,
    proposalId: proposal.proposalId,
    kind: proposal.kind,
    state: proposal.state,
    summary: proposal.summary,
    generation: proposal.generation,
    targetId,
    targetName,
    proposedBy: proposal.proposedBy,
    fromName: null,
    createdMs: proposal.createdMs,
    expiresMs: proposal.expiresMs,
    required,
    collected: proposal.collectedSigners.length,
    missing: proposal.missingSigners.length,
    missingNames: proposal.missingSigners.map((id) => dDeviceName(status, id)),
    targetAccepted: proposal.targetAccepted,
    needsMySignature: proposal.needsMySignature,
    needsMyAcceptance: proposal.needsMyAcceptance,
    fromAcceptance: false
  };
}

/** Human title for a pending change from its real kind; unknown kinds fall back to the server summary. */
export function pendingChangeTitle(
  item: Pick<PendingChangeItem, "kind" | "targetName" | "summary" | "fromName">,
  tr: Tr
): string {
  const kind = item.kind.trim().toLowerCase();
  const target = (item.targetName ?? "").trim();
  switch (kind) {
    case "admin_add":
      return target !== "" ? tr(`将 ${target} 提升为管理员`, `Promote ${target} to admin`) : tr("添加管理员", "Add an admin");
    case "admin_remove":
      return target !== "" ? tr(`移除管理员 ${target}`, `Remove ${target} from the admins`) : tr("移除管理员", "Remove an admin");
    case "admin_leave":
      return target !== "" ? tr(`${target} 离开管理员角色`, `${target} leaves the admin role`) : tr("离开管理员角色", "Leave the admin role");
    case "policy":
      return tr("更改群组策略", "Change the group policy");
    case "epoch_bump":
      return tr("推进令牌世代", "Advance the token epoch");
    case "compact":
      return tr("清理过期令牌", "Compact expired tokens");
    case "recovery":
      return tr("锚点恢复", "Anchor recovery");
    case "genesis":
      return tr("创建群组", "Create the group");
    case "rename":
      return target !== "" ? tr(`将群组重命名为 ${target}`, `Rename the group to ${target}`) : tr("重命名群组", "Rename the group");
    default: {
      const summary = item.summary.trim();
      return summary !== "" ? summary : item.kind.trim() !== "" ? item.kind : tr("待确认变更", "Pending change");
    }
  }
}

/** The initiator's display name from real fields; "unknown" is stated, never filled in. */
export function pendingChangeInitiator(
  item: Pick<PendingChangeItem, "proposedBy" | "fromName">,
  status: HostlessStatus | null,
  tr: Tr
): string {
  if (item.proposedBy !== null && item.proposedBy !== "") return dDeviceName(status, item.proposedBy);
  if (item.fromName !== null && item.fromName.trim() !== "") return item.fromName.trim();
  return tr("未知发起人", "unknown initiator");
}

// ── Activity: categories, rows, grouping and filters ─────────────────────────────────────────

export type ActivityCategory = "task" | "group" | "access";
export type ActivityFilter = "all" | ActivityCategory;
export type OutcomeTone = "ok" | "warn" | "danger" | "neutral";

const GROUP_KINDS = new Set([
  "group",
  "admin",
  "proposal",
  "invite",
  "member",
  "recovery",
  "anchor",
  "fence",
  "epoch",
  "sync",
  "join",
  "leave",
  "rename",
  "membership",
  "role"
]);
const ACCESS_KINDS = new Set([
  "access",
  "token",
  "auth",
  "credential",
  "policy",
  "client",
  "connect",
  "connection",
  "door",
  "refusal"
]);
const GROUP_TOOL_PREFIXES = [
  "group.",
  "admin.",
  "member.",
  "proposal.",
  "invite.",
  "recovery.",
  "anchor.",
  "fence.",
  "epoch.",
  "sync."
];
const ACCESS_TOOL_PREFIXES = ["token.", "tokens.", "access.", "auth.", "credential.", "policy.", "client.", "clients."];

const REFUSED_OUTCOMES = new Set(["refused", "denied", "deny", "rejected"]);

/**
 * Map one real audit row to a filter category using only fields the row carries:
 * - group: group/admin/proposal/invite/recovery/epoch kinds, or those tool namespaces;
 * - access: token/access/policy/connection kinds or namespaces, refusals, and tool-less rows
 *   (connection/auth-level events);
 * - task: everything else recorded by the group audit, i.e. a tool call made on behalf of AI work.
 * Unknown kinds with a tool are task rows; unknown kinds without a tool are access rows. The raw
 * kind is always still shown in the row title, so nothing is disguised.
 */
export function activityCategory(row: HostlessAuditRow): ActivityCategory {
  const kind = row.kind.trim().toLowerCase();
  const tool = row.tool.trim().toLowerCase();
  if (GROUP_KINDS.has(kind) || GROUP_TOOL_PREFIXES.some((prefix) => tool.startsWith(prefix))) return "group";
  if (ACCESS_KINDS.has(kind) || ACCESS_TOOL_PREFIXES.some((prefix) => tool.startsWith(prefix))) return "access";
  // A tool call that was refused belongs to Access; a call that was sent but unacknowledged is
  // still a task call. `refusal` also names the transport cause on sent_unacked rows, so the
  // outcome (not the presence of a refusal word) decides the bucket.
  if (REFUSED_OUTCOMES.has(row.outcome.trim().toLowerCase())) return "access";
  if (tool === "") return "access";
  return "task";
}

export function activityCategoryLabel(category: ActivityFilter, tr: Tr): string {
  switch (category) {
    case "task":
      return tr("调用", "Calls");
    case "group":
      return tr("群组", "Group");
    case "access":
      return tr("接入", "Access");
    default:
      return tr("全部", "All");
  }
}

/** A human duration for one Activity row (`950 ms`, `3.4 s`, `2m 35s`); null when unknown. */
export function formatActivityDuration(ms: number | null): string | null {
  if (ms === null || !Number.isFinite(ms) || ms < 0) return null;
  if (ms < 1_000) return `${Math.round(ms)} ms`;
  if (ms < 60_000) return `${(ms / 1_000).toFixed(1)} s`;
  const totalSeconds = Math.round(ms / 1_000);
  return `${Math.floor(totalSeconds / 60)}m ${pad2(totalSeconds % 60)}s`;
}

/** A short display form of a run id, used only on failed rows to point at `runs.get`. */
export function shortRunId(runId: string): string {
  const trimmed = runId.trim();
  return trimmed.length <= 18 ? trimmed : `…${trimmed.slice(-12)}`;
}

/**
 * The closed reason word for a failed call, when the audit row carries one. `runs.exec` reports
 * an exit code or a killed timeout in structuredContent; older rows (before 2.2.12) only have a
 * generic error and return null. Never invents a reason the row did not carry.
 */
export function activityErrorDetail(row: HostlessAuditRow, tr: Tr): string | null {
  const kind = (row.errorKind ?? "").trim();
  const exitCode = row.exitCode;
  if (kind === "executed_failure" || (exitCode !== null && exitCode !== 0)) {
    return exitCode !== null
      ? tr(`退出码 ${exitCode}`, `exit code ${exitCode}`)
      : tr("执行失败", "execution failed");
  }
  switch (kind) {
    case "run_timeout":
    case "timeout":
      return tr("超时", "timed out");
    case "cancelled":
      return tr("已取消", "cancelled");
    case "too_many_sessions":
      return tr("会话上限", "session limit");
    case "rate_limited":
      return tr("限流", "rate limited");
    case "answer_too_large":
      return tr("响应过大", "answer too large");
    case "invalid_params":
      return tr("参数无效", "invalid params");
    case "tool_error":
      return tr("工具错误", "tool error");
    case "unsupported_method":
      return tr("不支持的方法", "unsupported method");
    case "internal_error":
      return tr("内部错误", "internal error");
    case "":
      return null;
    default:
      // The raw error kind stays on the row's data attribute; the operator sees "失败".
      return null;
  }
}

function activityRefusalDetail(row: HostlessAuditRow, tr: Tr): string | null {
  const refusal = (row.refusalKind ?? "").trim();
  if (refusal === "") return null;
  switch (refusal) {
    case "timeout":
    case "target_timeout":
      return tr("超时", "timed out");
    case "target_unreachable":
    case "no_peer_route":
      return tr("目标不可达", "target unreachable");
    case "approval_denied":
      return tr("没有确认", "not confirmed");
    case "approval_unavailable":
      return tr("在这里无法确认", "cannot be confirmed here");
    case "approval_expired":
      return tr("确认已过期", "confirmation expired");
    case "approval_cancelled":
      return tr("确认已取消", "confirmation cancelled");
    case "operator_paused":
    case "task_paused":
      return tr("AI 已暂停", "AI paused");
    case "task_ended":
      return tr("任务已结束", "task ended");
    case "session_not_owned":
      return tr("会话不属于这个任务", "session not owned by this task");
    case "not_permitted":
    case "tool_not_permitted":
    case "destructive_not_permitted":
    case "device_not_permitted":
    case "not_a_member":
    case "not_member":
    case "workspace_policy_denied":
    case "policy_denied":
    case "role_denied":
      return tr("当前权限不允许", "not permitted by the current access");
    case "token_revoked":
    case "token_expired":
    case "invalid_token":
    case "token_stale":
      return tr("连接凭证已失效", "the connection credential is no longer valid");
    case "not_joined":
    case "group_unavailable":
      return tr("群组当前不可用", "the group is unavailable");
    case "not_connected":
      return tr("机器不在线", "the machine is offline");
    case "rate_limited":
      return tr("操作太频繁", "too many requests");
    default:
      // Never surface an internal refusal code to the operator; the code stays on the row's
      // data attribute for diagnostics, and the tag reads "已拒绝".
      return null;
  }
}

export function activityOutcome(row: HostlessAuditRow, tr: Tr): { text: string; tone: OutcomeTone } {
  const outcome = row.outcome.trim().toLowerCase();
  const refusal = (row.refusalKind ?? "").trim();
  switch (outcome) {
    case "ok":
    case "allowed":
    case "allow":
    case "succeeded":
    case "success":
      return { text: tr("成功", "Succeeded"), tone: "ok" };
    case "refused":
    case "denied":
    case "deny":
    case "rejected": {
      const detail = activityRefusalDetail(row, tr);
      return {
        text: detail !== null ? tr(`已拒绝 · ${detail}`, `Denied · ${detail}`) : tr("已拒绝", "Denied"),
        tone: "warn"
      };
    }
    case "ask":
    case "pending":
    case "awaiting":
    case "awaiting_approval":
      return { text: tr("等待确认", "Awaiting approval"), tone: "warn" };
    case "error":
    case "failed":
    case "failure": {
      const detail = activityErrorDetail(row, tr);
      return {
        text: detail !== null ? tr(`失败 · ${detail}`, `Failed · ${detail}`) : tr("失败", "Failed"),
        tone: "danger"
      };
    }
    case "cancelled":
    case "canceled":
      return { text: tr("已取消", "Cancelled"), tone: "neutral" };
    case "timeout":
    case "timed_out":
      return { text: tr("超时", "Timed out"), tone: "danger" };
    case "sent_unacked": {
      const detail = refusal !== "" ? activityRefusalDetail(row, tr) : null;
      return {
        text: detail !== null ? tr(`已发送，未确认 · ${detail}`, `Sent, unacknowledged · ${detail}`) : tr("已发送，未确认", "Sent, unacknowledged"),
        tone: "warn"
      };
    }
    case "":
      return { text: "—", tone: "neutral" };
    default:
      return { text: row.outcome.trim(), tone: "neutral" };
  }
}

/** Factual actor / credential / "from" words for a row's meta line. */
export function activityActor(
  row: HostlessAuditRow,
  status: HostlessStatus | null,
  tr: Tr
): { actor: string; credential: string | null; from: string | null } {
  const credentialKind = (row.credentialKind ?? "").trim();
  const credentialId = (row.tokenId || row.credentialId).trim();
  const machineId = (row.deviceId || row.targetDeviceId || "").trim();
  const callerId = (row.callerDeviceId ?? "").trim();
  const from =
    callerId !== "" && callerId !== machineId
      ? tr(`来自 ${dDeviceName(status, callerId)}`, `from ${dDeviceName(status, callerId)}`)
      : null;
  if (credentialKind === "fleet_token") {
    const name = (row.credentialName ?? "").trim();
    return {
      actor: tr("AI 客户端", "AI client"),
      credential:
        name !== ""
          ? tr(`群组令牌 ${name}`, `group token ${name}`)
          : credentialId !== ""
            ? tr(`群组令牌 ${shortId(credentialId)}`, `group token ${shortId(credentialId)}`)
            : tr("群组令牌", "group token"),
      from
    };
  }
  if (credentialKind === "install_token") {
    return { actor: tr("AI 客户端", "AI client"), credential: tr("本机安装令牌", "local install token"), from };
  }
  if (credentialKind === "page_grant") {
    return {
      actor: tr("页面会话", "Page session"),
      credential: credentialId !== "" ? tr(`页面授权 ${shortId(credentialId)}`, `page grant ${shortId(credentialId)}`) : tr("页面授权", "page grant"),
      from
    };
  }
  if (credentialKind !== "") {
    return { actor: tr("群组调用", "Group call"), credential: credentialId !== "" ? `${credentialKind} ${shortId(credentialId)}` : credentialKind, from };
  }
  const caller = row.caller.trim();
  if (caller.startsWith("group:")) {
    const id = callerId !== "" ? callerId : caller.slice("group:".length);
    const name = id !== "" ? dDeviceName(status, id) : "";
    return { actor: name !== "" ? tr(`群组 ${name}`, `group ${name}`) : tr("群组", "Group"), credential: null, from };
  }
  if (caller !== "") return { actor: caller, credential: null, from };
  return { actor: tr("未注明来源", "Unspecified source"), credential: null, from };
}

const KNOWN_ACTION_KINDS: Record<string, { zh: string; en: string }> = {
  call: { zh: "群组调用", en: "Group call" },
  mcp: { zh: "群组调用", en: "Group call" },
  token_issue: { zh: "签发群组令牌", en: "Issued group token" },
  "token.issue": { zh: "签发群组令牌", en: "Issued group token" },
  token_revoke: { zh: "撤销群组令牌", en: "Revoked group token" },
  "token.revoke": { zh: "撤销群组令牌", en: "Revoked group token" },
  policy_change: { zh: "更新确认策略", en: "Updated confirmation policy" },
  "policy.change": { zh: "更新确认策略", en: "Updated confirmation policy" }
};

export type ActivityRowView = {
  key: string;
  row: HostlessAuditRow;
  category: ActivityCategory;
  title: string;
  meta: string[];
  outcome: string;
  outcomeTone: OutcomeTone;
  durationText: string | null;
  runText: string | null;
  errorDetail: string | null;
  machineId: string;
  machineName: string;
  clock: string;
  fullTime: string;
  iso: string | null;
  tsMs: number | null;
  dayKey: string;
  dayLabel: string;
  searchText: string;
};

export function localDateKey(ms: number): string {
  const date = new Date(ms);
  if (Number.isNaN(date.getTime())) return "unknown";
  return `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())}`;
}

export function formatLocalClock(ms: number | null): string {
  if (ms === null) return "—";
  const date = new Date(ms);
  if (Number.isNaN(date.getTime())) return "—";
  return `${pad2(date.getHours())}:${pad2(date.getMinutes())}`;
}

export function formatLocalFull(ms: number | null): string {
  if (ms === null) return "—";
  const date = new Date(ms);
  if (Number.isNaN(date.getTime())) return "—";
  return `${localDateKey(ms)} ${pad2(date.getHours())}:${pad2(date.getMinutes())}:${pad2(date.getSeconds())}`;
}

export function formatLocalShort(ms: number): string {
  const date = new Date(ms);
  if (Number.isNaN(date.getTime())) return "—";
  return `${pad2(date.getMonth() + 1)}-${pad2(date.getDate())} ${pad2(date.getHours())}:${pad2(date.getMinutes())}`;
}

function startOfLocalDay(date: Date): number {
  return new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime();
}

/** "今天 · 12 月 21 日" / "Today · Dec 21" style local-date label (yesterday and older dates too). */
export function activityDayLabel(ms: number | null, nowMs: number, tr: Tr): string {
  if (ms === null) return tr("时间未知", "Unknown time");
  const date = new Date(ms);
  if (Number.isNaN(date.getTime())) return tr("时间未知", "Unknown time");
  const now = new Date(nowMs);
  const dayDiff = Math.round((startOfLocalDay(now) - startOfLocalDay(date)) / 86_400_000);
  const month = date.getMonth() + 1;
  const day = date.getDate();
  const enDate = `${EN_MONTHS[date.getMonth()] ?? ""} ${day}`;
  if (dayDiff === 0) return tr(`今天 · ${month} 月 ${day} 日`, `Today · ${enDate}`);
  if (dayDiff === 1) return tr(`昨天 · ${month} 月 ${day} 日`, `Yesterday · ${enDate}`);
  if (date.getFullYear() === now.getFullYear()) return tr(`${month} 月 ${day} 日`, enDate);
  return tr(`${date.getFullYear()} 年 ${month} 月 ${day} 日`, `${enDate}, ${date.getFullYear()}`);
}

/** Relative "10 分钟前" wording; older than a day falls back to a local date-time. */
export function relativeTime(ms: number | null, nowMs: number, tr: Tr): string {
  if (ms === null) return "—";
  const diff = nowMs - ms;
  if (diff < -60_000) return formatLocalShort(ms);
  if (diff < 60_000) return tr("刚刚", "just now");
  const minutes = Math.floor(diff / 60_000);
  if (minutes < 60) return tr(`${minutes} 分钟前`, `${minutes} min ago`);
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return tr(`${hours} 小时前`, `${hours} h ago`);
  return formatLocalShort(ms);
}

/** Elapsed duration ("12 分钟") for "离线 12 分钟" style labels. */
export function relativeDuration(ms: number, nowMs: number, tr: Tr): string {
  const diff = Math.max(0, nowMs - ms);
  const minutes = Math.floor(diff / 60_000);
  if (minutes < 1) return tr("不到 1 分钟", "<1 min");
  if (minutes < 60) return tr(`${minutes} 分钟`, `${minutes} min`);
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return tr(`${hours} 小时`, `${hours} h`);
  const days = Math.floor(hours / 24);
  return tr(`${days} 天`, `${days} d`);
}

/** One factual row view from a real `HostlessAuditRow`. Unknown actions keep their raw kind. */
export function activityRowView(
  row: HostlessAuditRow,
  index: number,
  status: HostlessStatus | null,
  tr: Tr,
  nowMs: number
): ActivityRowView {
  const category = activityCategory(row);
  const outcome = activityOutcome(row, tr);
  const actor = activityActor(row, status, tr);
  const machineId = (row.deviceId || row.targetDeviceId || "").trim();
  const machineName = machineId !== "" ? dDeviceName(status, machineId) : "";
  const tool = row.tool.trim();
  const kind = row.kind.trim();
  let action: string;
  if (tool !== "") action = tr(`调用 ${tool}`, `Called ${tool}`);
  else if (kind !== "" && KNOWN_ACTION_KINDS[kind.toLowerCase()] !== undefined) {
    const known = KNOWN_ACTION_KINDS[kind.toLowerCase()];
    action = tr(known.zh, known.en);
  } else if (kind !== "") action = kind;
  else action = tr("活动", "Activity");
  const title = machineName !== "" ? `${action} · ${machineName}` : action;
  const durationText = formatActivityDuration(row.durationMs);
  const errorDetail = activityErrorDetail(row, tr);
  const runText =
    row.outcome.trim().toLowerCase() !== "ok" && (row.runId ?? "").trim() !== ""
      ? shortRunId(row.runId ?? "")
      : null;
  const meta = [
    actor.actor,
    actor.credential,
    actor.from,
    durationText !== null ? tr(`耗时 ${durationText}`, durationText) : null,
    runText !== null ? tr(`运行 ${runText}`, `run ${runText}`) : null
  ].filter((part): part is string => part !== null && part !== "");
  const dayKey = row.tsMs !== null ? localDateKey(row.tsMs) : "unknown";
  const dayLabel = activityDayLabel(row.tsMs, nowMs, tr);
  const fullTime = row.tsMs !== null ? formatLocalFull(row.tsMs) : tr("时间未知", "Unknown time");
  const date = row.tsMs !== null ? new Date(row.tsMs) : null;
  const iso = date !== null && !Number.isNaN(date.getTime()) ? date.toISOString() : null;
  const searchText = [
    title,
    action,
    tool,
    kind,
    row.sentence,
    ...meta,
    outcome.text,
    row.outcome,
    row.scope,
    row.caller,
    row.callerDeviceId ?? "",
    row.targetDeviceId ?? "",
    row.credentialKind ?? "",
    row.credentialId,
    row.tokenId,
    row.refusalKind ?? "",
    row.errorKind ?? "",
    row.runId ?? "",
    row.credentialName ?? "",
    machineId,
    machineName,
    // Both category words so a search in either UI language can find a row.
    "调用 calls 任务 tasks 群组 group 接入 access"
  ]
    .join(" ")
    .toLowerCase();
  return {
    key: `${row.tsMs ?? "na"}|${row.trace ?? ""}|${row.tool}|${machineId}|${index}`,
    row,
    category,
    title,
    meta,
    outcome: outcome.text,
    outcomeTone: outcome.tone,
    durationText,
    runText,
    errorDetail,
    machineId,
    machineName,
    clock: formatLocalClock(row.tsMs),
    fullTime,
    iso,
    tsMs: row.tsMs,
    dayKey,
    dayLabel,
    searchText
  };
}

/** Newest first, rows without a timestamp last. */
export function buildActivityRows(
  rows: readonly HostlessAuditRow[],
  status: HostlessStatus | null,
  tr: Tr,
  nowMs: number = Date.now()
): ActivityRowView[] {
  const indexed = rows.map((row, index) => ({ row, index }));
  indexed.sort((left, right) => {
    const a = left.row.tsMs;
    const b = right.row.tsMs;
    if (a === null && b === null) return left.index - right.index;
    if (a === null) return 1;
    if (b === null) return -1;
    if (a !== b) return b - a;
    return left.index - right.index;
  });
  return indexed.map((entry, index) => activityRowView(entry.row, index, status, tr, nowMs));
}

export type ActivityDayGroup = { key: string; label: string; rows: ActivityRowView[] };

/** Consecutive rows sharing a local calendar date become one timeline day group. */
export function groupActivityRows(views: readonly ActivityRowView[]): ActivityDayGroup[] {
  const groups: ActivityDayGroup[] = [];
  for (const view of views) {
    const last = groups[groups.length - 1];
    if (last !== undefined && last.key === view.dayKey) last.rows.push(view);
    else groups.push({ key: view.dayKey, label: view.dayLabel, rows: [view] });
  }
  return groups;
}

export type ActivityCounts = { all: number; task: number; group: number; access: number };

export function activityCounts(views: readonly ActivityRowView[]): ActivityCounts {
  const counts: ActivityCounts = { all: views.length, task: 0, group: 0, access: 0 };
  for (const view of views) counts[view.category] += 1;
  return counts;
}

/** Category and free-text search combine (AND); empty query matches everything. */
export function filterActivityRows(
  views: readonly ActivityRowView[],
  category: ActivityFilter,
  query: string
): ActivityRowView[] {
  const needle = query.trim().toLowerCase();
  if (category === "all" && needle === "") return [...views];
  return views.filter((view) => {
    if (category !== "all" && view.category !== category) return false;
    return needle === "" || view.searchText.includes(needle);
  });
}

/** True when the audit window hit its requested limit, so older rows may exist beyond it. */
export function activityWindowTruncated(audit: HostlessAudit | null): boolean {
  if (audit === null) return false;
  const limit = audit.window.limit;
  if (limit === null) return false;
  return audit.window.returned >= limit || audit.lines.length >= limit;
}

/** Whether an Activity read says older pages exist. A server `has_more` wins; an older backend
 * falls back to the limit/returned comparison. */
export function activityWindowHasMore(audit: HostlessAudit | null): boolean {
  if (audit === null) return false;
  if (audit.window.hasMore) return true;
  return activityWindowTruncated(audit);
}

// ── Activity machines (the right-column "machine online" panel) ──────────────────────────────

export type ActivityAuditState = "ok" | "loading" | "failed" | "unknown";

export type ActivityMachineRow = GroupMemberRow & {
  /** Online for activity purposes: audit fanout reachability when known, fleet presence otherwise. */
  online: boolean | null;
  /** Whether this machine's activity is complete in the loaded read; null when not yet observable. */
  activityComplete: boolean | null;
  auditRows: number | null;
};

/**
 * Per-member online / activity-completeness rows. The audit fanout's own `members[].reachable`
 * answers "did this machine's activity arrive?", which is what activity completeness means; when
 * the audit read has not succeeded we fall back to the fleet observation, and when that is absent
 * too the row is honestly "not observed" rather than offline.
 */
export function activityMachineRows(
  status: HostlessStatus | null,
  fleet: HostlessFleet | null,
  audit: HostlessAudit | null,
  auditState: ActivityAuditState,
  thisId: string | null
): ActivityMachineRow[] {
  const members = groupMemberRows(status, fleet, thisId);
  return members.map((member) => {
    const presenceOnline = member.presence === "online" ? true : member.presence === "offline" ? false : null;
    if (auditState === "ok" && audit !== null) {
      const answered = audit.members.find((entry) => entry.id === member.id);
      if (answered !== undefined) {
        return {
          ...member,
          online: answered.reachable,
          activityComplete: answered.reachable,
          auditRows: answered.rows
        };
      }
      if (audit.unreachable.some((entry) => entry.id === member.id)) {
        return { ...member, online: false, activityComplete: false, auditRows: null };
      }
      return { ...member, online: presenceOnline, activityComplete: presenceOnline, auditRows: null };
    }
    return { ...member, online: presenceOnline, activityComplete: null, auditRows: null };
  });
}

export function activityReachableCount(machines: readonly ActivityMachineRow[]): number {
  return machines.filter((machine) => machine.online === true).length;
}

export function activityOfflineNames(machines: readonly ActivityMachineRow[]): string[] {
  return machines.filter((machine) => machine.online === false).map((machine) => machine.name);
}

// ── Invites: read, parse and build the canonical invite URI from real fields ─────────────────

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function isLiveInvite(invite: HostlessInvite): boolean {
  const state = invite.state.trim().toLowerCase();
  return state === "live" || state === "active" || state === "open";
}

/** URL-safe base64 without padding over UTF-8 bytes (the backend's URL_SAFE_NO_PAD). */
export function base64UrlEncodeUtf8(text: string): string {
  const bytes = new TextEncoder().encode(text);
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/g, "");
}

/**
 * The canonical invite link `summrise://join?g=<group>&i=<invite>&c=<code>&h=<base64url(hints)>`,
 * built only from fields the `/api/group/invites` answer actually carries: the group id from
 * canonical status, the invite id, its locally-issued `code`, and the `invite_hints` object.
 * Returns null (and the card shows the code alone) when any of those is missing.
 */
export function buildInviteUri(groupId: string, inviteId: string, code: string, hints: unknown): string | null {
  if (groupId.trim() === "" || inviteId.trim() === "" || code.trim() === "") return null;
  if (!isRecord(hints)) return null;
  try {
    const encoded = base64UrlEncodeUtf8(JSON.stringify(hints));
    return `summrise://join?g=${encodeURIComponent(groupId.trim())}&i=${encodeURIComponent(inviteId.trim())}&c=${encodeURIComponent(code.trim())}&h=${encoded}`;
  } catch {
    return null;
  }
}

export type InviteLinkInfo = {
  invite: HostlessInvite;
  code: string | null;
  uri: string | null;
};

export type GroupInvitesPage = {
  list: HostlessInvites;
  live: HostlessInvite[];
  liveCount: number;
  /** The live invite the card shows; code/uri are null when this machine may not read them. */
  link: InviteLinkInfo | null;
};

/**
 * Parse one `GET /api/group/invites` answer. `parseHostlessInvites` owns the list shape; the raw
 * `code` and `invite_hints` fields (present on the same answer) are read alongside it for the
 * copy link. Nothing is inferred: a missing code or hints yields a null field, not a made-up link.
 */
export function parseGroupInvitesPage(raw: unknown, groupId: string | null): GroupInvitesPage {
  const body = isRecord(raw) ? raw : {};
  const list = parseHostlessInvites(raw);
  const rawRows = Array.isArray(body.invites) ? body.invites : [];
  const rawById = new Map<string, Record<string, unknown>>();
  for (const row of rawRows) {
    if (!isRecord(row)) continue;
    const id = typeof row.id === "string" ? row.id.trim() : "";
    if (id !== "") rawById.set(id, row);
  }
  const rawHints = isRecord(body.invite_hints) ? body.invite_hints : isRecord(body.hints) ? body.hints : null;
  const rawGroupId = typeof body.group_id === "string" ? body.group_id.trim() : "";
  const resolvedGroupId = groupId !== null && groupId.trim() !== "" ? groupId.trim() : rawGroupId !== "" ? rawGroupId : null;
  const live = list.invites.filter(isLiveInvite);
  const liveCount = Math.max(list.live, live.length);
  let link: InviteLinkInfo | null = null;
  for (const invite of live) {
    const rawRow = rawById.get(invite.id);
    const rawCode =
      rawRow !== undefined && typeof rawRow.code === "string" && rawRow.code.trim() !== ""
        ? rawRow.code.trim()
        : null;
    if (rawCode !== null) {
      const uri =
        resolvedGroupId !== null && rawHints !== null
          ? buildInviteUri(resolvedGroupId, invite.id, rawCode, rawHints)
          : null;
      link = { invite, code: rawCode, uri };
      break;
    }
  }
  const firstLive = live[0];
  if (link === null && firstLive !== undefined) link = { invite: firstLive, code: null, uri: null };
  return { list, live, liveCount, link };
}

function describeFailure(cause: unknown): string {
  if (cause instanceof Error && cause.message) return cause.message;
  return String(cause);
}

function failureFromBody(body: unknown): string | null {
  if (!isRecord(body)) return null;
  if (typeof body.error === "string" && body.error.trim() !== "") return body.error.trim();
  if (isRecord(body.error) && typeof body.error.code === "string" && body.error.code.trim() !== "") {
    return body.error.code.trim();
  }
  return null;
}

function retryAfterFrom(body: unknown, response: Response): number | null {
  if (isRecord(body) && typeof body.retry_after_ms === "number" && Number.isFinite(body.retry_after_ms)) {
    return body.retry_after_ms;
  }
  const header = typeof response.headers?.get === "function" ? response.headers.get("retry-after") : null;
  if (header === null || header === undefined || header.trim() === "") return null;
  const seconds = Number(header.trim());
  return Number.isFinite(seconds) && seconds >= 0 ? Math.round(seconds * 1000) : null;
}

/**
 * One bounded GET of `/api/group/invites`. Mirrors the shared hostless read semantics (`404/405/501`
 * is "unavailable", other refusals are named failures) while keeping the raw `code` and
 * `invite_hints` the shared parser does not expose. No write, no retry loop.
 */
export async function readGroupInvitesPage(
  groupId: string | null,
  fetchFn: (input: string, init?: RequestInit) => Promise<Response>
): Promise<HostlessRead<GroupInvitesPage>> {
  const controller = new AbortController();
  const timer = setTimeout(() => {
    controller.abort(Object.assign(new Error("the request did not answer in time"), { name: "TimeoutError" }));
  }, GROUP_READ_REQUEST_MS);
  let response: Response;
  try {
    response = await fetchFn("/api/group/invites", {
      method: "GET",
      headers: { accept: "application/json" },
      signal: controller.signal
    });
  } catch (cause) {
    return { kind: "failed", status: 0, reason: describeFailure(cause), code: null, retryAfterMs: null };
  } finally {
    clearTimeout(timer);
  }
  let raw = "";
  try {
    raw = await response.text();
  } catch {
    raw = "";
  }
  let body: unknown = null;
  try {
    body = raw === "" ? null : (JSON.parse(raw) as unknown);
  } catch {
    body = null;
  }
  const code = failureFromBody(body);
  if (response.status === 404 || response.status === 405 || response.status === 501) {
    return { kind: "unavailable", status: response.status, code };
  }
  if (!response.ok) {
    const reason =
      isRecord(body) && typeof body.message === "string" && body.message.trim() !== ""
        ? body.message.trim()
        : `HTTP ${response.status}`;
    return {
      kind: "failed",
      status: response.status,
      reason,
      code,
      retryAfterMs: retryAfterFrom(body, response)
    };
  }
  return { kind: "ok", value: parseGroupInvitesPage(body, groupId) };
}

/** Type guard for the shared failure shape (used by tests and callers that narrow reads). */
export function isHostlessFailure(read: HostlessRead<unknown>): read is HostlessFailure {
  return read.kind !== "ok";
}
