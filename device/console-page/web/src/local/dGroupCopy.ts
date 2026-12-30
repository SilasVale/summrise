/**
 * Shared copy and small view helpers for the D Fleet pages, group panel, onboarding and shell
 * banners. English is the page default and Chinese comes from the locale store; technical nouns
 * (Local, Group, Fleet, MCP, Anchor, epoch) stay names.
 */
import { groupErrorOf, type HostlessActionResult, type HostlessFailure, type HostlessRead } from "../localApi";
import { getLocale, tr, type Locale } from "./locale";
import type { GroupView, HostlessFleet, HostlessFleetMachine, HostlessStatus } from "./localGroupModel";

const ROLE_ZH: Record<string, string> = { admin: "管理员", member: "成员" };
const ROLE_EN: Record<string, string> = { admin: "Admin", member: "Member" };

const SYNC_ZH: Record<string, string> = {
  fresh: "已同步",
  syncing: "同步中",
  stale: "待同步",
  waiting_for_peers: "等待其他机器"
};
const SYNC_EN: Record<string, string> = {
  fresh: "In sync",
  syncing: "Syncing",
  stale: "Pending sync",
  waiting_for_peers: "Waiting for peers"
};

const PRESENCE_ZH: Record<string, string> = { online: "在线", offline: "离线", unknown: "尚未观测" };
const PRESENCE_EN: Record<string, string> = { online: "Online", offline: "Offline", unknown: "Not observed yet" };

/** A label map whose lookups follow the active UI language at access time. */
function localeMap(zh: Record<string, string>, en: Record<string, string>): Record<string, string> {
  return new Proxy(zh, {
    get(_target, property) {
      if (typeof property !== "string") return undefined;
      return (getLocale() === "zh" ? zh : en)[property];
    }
  });
}

export const D_ROLE: Record<string, string> = localeMap(ROLE_ZH, ROLE_EN);
export const D_SYNC: Record<string, string> = localeMap(SYNC_ZH, SYNC_EN);
export const D_PRESENCE: Record<string, string> = localeMap(PRESENCE_ZH, PRESENCE_EN);

/** Presence word for a component that already subscribed to the locale store through `useLocale`. */
export function dPresenceLabel(presence: string, locale: Locale = getLocale()): string {
  return (locale === "zh" ? PRESENCE_ZH : PRESENCE_EN)[presence] ?? presence;
}

const D_CODE_TEXT_ZH: Record<string, string> = {
  admin_required: "此操作仅群组管理员可执行。",
  not_joined: "这台机器当前不在群组中。",
  not_a_member: "这台机器已不是群组成员。",
  removed: "这台机器已被移出群组，需要管理员的新邀请才能重新加入。",
  stale_epoch: "群组世代已变化，请先同步群组状态再试。",
  wrong_group: "邀请或恢复内容属于另一个群组。",
  admin_conflict: "存在两个冲突的管理员变更，需要锚点签名的恢复才能继续。",
  admin_change_in_progress: "已有一项管理员变更等待共同签署；请到“待处理变更”处理。",
  recovery_required: "此操作需要锚点签名的恢复。",
  cannot_remove_self: "不能移除自己；如要离开群组，请使用“离开群组”。",
  sole_admin_anchor_required: "这台机器是唯一管理员：请先提升另一位管理员，或用锚点恢复。",
  last_admin: "不能移除最后一位管理员。",
  invalid_invite: "邀请链接或邀请码无效，请检查后重试。",
  invite_expired: "邀请已过期，请让管理员重新签发。",
  invite_revoked: "邀请已被撤销，请让管理员重新签发。",
  invalid_recovery_blob: "恢复内容无法验证；请粘贴 anchor-verify 生成的证明包装或 base64url blob。",
  invalid_policy: "策略内容无效。",
  rate_limited: "操作过于频繁，请稍后再试。",
  audit_unavailable: "审计日志当前不可写，操作未执行；请检查数据目录后重试。",
  unavailable: "群组服务当前不可用。",
  network: "本机后端没有应答，请确认设备仍在运行后重试。",
  timeout: "请求超时，未确认更改；请重新读取状态后再试。",
  no_such_token: "令牌已不在群组状态中，列表将刷新。",
  invalid_request: "请求内容不完整或格式不正确。"
};

const D_CODE_TEXT_EN: Record<string, string> = {
  admin_required: "Only a group admin can do this.",
  not_joined: "This machine is not in a group.",
  not_a_member: "This machine is no longer a member of the group.",
  removed: "This machine was removed from the group; rejoining needs a fresh invite from an admin.",
  stale_epoch: "The group epoch has changed; sync the group state and try again.",
  wrong_group: "That invite or recovery content belongs to another group.",
  admin_conflict: "Two admin changes conflict; only anchor-signed recovery can continue.",
  admin_change_in_progress: "An admin change is already waiting for co-signing; handle it under Pending changes.",
  recovery_required: "This action requires anchor-signed recovery.",
  cannot_remove_self: "You cannot remove this machine; use Leave group to leave the group.",
  sole_admin_anchor_required: "This machine is the only admin: promote another admin first, or use anchor recovery.",
  last_admin: "Cannot remove the last admin.",
  invalid_invite: "The invite link or code is invalid; check it and try again.",
  invite_expired: "The invite has expired; ask an admin to issue a new one.",
  invite_revoked: "The invite was revoked; ask an admin to issue a new one.",
  invalid_recovery_blob: "Recovery content could not be verified; paste the proof wrapper or base64url blob from anchor-verify.",
  invalid_policy: "The policy is invalid.",
  rate_limited: "Too many requests; try again later.",
  audit_unavailable: "The audit log cannot be written right now, so the action was not run; check the data directory and try again.",
  unavailable: "The group service is unavailable.",
  network: "The local backend did not answer; check that the device is still running and try again.",
  timeout: "The request timed out; no change was confirmed. Reload the state and try again.",
  no_such_token: "The token is no longer in the group state; the list will refresh.",
  invalid_request: "The request is incomplete or malformed."
};

/** One failure sentence for a group action / read; never echoes raw English server prose. */
export function dFailureText(result: HostlessFailure | HostlessRead<unknown> | HostlessActionResult): string {
  const info = groupErrorOf(result);
  if (info === null) return "";
  const code = info.code;
  const codeText = getLocale() === "zh" ? D_CODE_TEXT_ZH : D_CODE_TEXT_EN;
  if (code !== null && codeText[code] !== undefined) return codeText[code];
  if (code === "cannot_remove_self") return codeText.cannot_remove_self;
  if (info.status === 0) return codeText.network;
  if (info.status === 429) return codeText.rate_limited;
  if (info.status === 403) return tr("当前凭据或角色无权执行此操作。", "This credential or role is not allowed to do this.");
  if (info.status === 404) return tr("目标不存在或尚未同步到此机器。", "The target does not exist or has not synced to this machine yet.");
  if (info.status >= 500) return tr("群组服务暂时不可用，未确认更改；请稍后重试。", "The group service is temporarily unavailable; no change was confirmed. Try again later.");
  if (code !== null) return tr(`操作未完成（${code}）。未更改任何状态。`, `Action did not complete (${code}). Nothing was changed.`);
  return tr(`操作未完成（HTTP ${info.status}）。未更改任何状态。`, `Action did not complete (HTTP ${info.status}). Nothing was changed.`);
}

export type DMachineRow = {
  id: string;
  name: string;
  role: string;
  presence: string;
  isSelf: boolean;
  version: string | null;
  reachable: boolean;
};

/** Members of the group as this machine can observe them (fleet read first, status fallback). */
export function dMachineRows(status: HostlessStatus | null, fleet: HostlessFleet | null): DMachineRow[] {
  if (status === null) return [];
  const observed = new Map<string, HostlessFleetMachine>();
  for (const machine of fleet?.machines ?? []) observed.set(machine.id, machine);
  const rows: DMachineRow[] = [];
  const seen = new Set<string>();
  for (const member of status.members) {
    seen.add(member.id);
    const view = observed.get(member.id);
    rows.push({
      id: member.id,
      name: member.name || member.id.slice(0, 12),
      role: member.role,
      presence: view?.presence ?? "unknown",
      isSelf: member.isSelf || member.id === status.thisDeviceId,
      version: view?.version ?? null,
      reachable: view !== undefined ? view.presence === "online" : member.isSelf
    });
  }
  for (const machine of fleet?.machines ?? []) {
    if (seen.has(machine.id)) continue;
    rows.push({
      id: machine.id,
      name: machine.name || machine.id.slice(0, 12),
      role: machine.role,
      presence: machine.presence,
      isSelf: machine.isSelf || machine.id === status.thisDeviceId,
      version: machine.version,
      reachable: machine.presence === "online"
    });
  }
  return rows;
}

export function dDeviceName(status: HostlessStatus | null, id: string): string {
  if (status !== null) {
    const member = status.members.find((entry) => entry.id === id);
    if (member !== undefined && member.name !== "") return member.name;
  }
  return id.length > 12 ? `${id.slice(0, 12)}…` : id;
}

/** Local wall-clock `YYYY-MM-DD HH:mm`; the page never labels sync times as UTC. */
function localMinute(ms: number): string {
  const date = new Date(ms);
  if (Number.isNaN(date.getTime())) return "—";
  const p2 = (value: number) => String(value).padStart(2, "0");
  return `${date.getFullYear()}-${p2(date.getMonth() + 1)}-${p2(date.getDate())} ${p2(date.getHours())}:${p2(date.getMinutes())}`;
}

export function dSyncLine(status: HostlessStatus | null): string {
  if (status === null) return "—";
  const label = D_SYNC[status.sync.state] ?? status.sync.state;
  const merged = status.sync.lastSyncedMs !== null
    ? tr(
        ` · 最近合并 ${localMinute(status.sync.lastSyncedMs)}`,
        ` · last merged ${localMinute(status.sync.lastSyncedMs)}`
      )
    : "";
  return `${label}${merged}`;
}

export function dAnchorLine(status: HostlessStatus | null): string {
  if (status === null || !status.anchor.configured) return tr("未配置", "Not configured");
  return status.anchor.fingerprint !== null
    ? tr(`已配置 · ${status.anchor.fingerprint}`, `Configured · ${status.anchor.fingerprint}`)
    : tr("已配置", "Configured");
}

/** Banner copy for the shell's group-state banners (the model keeps its English copy). */
export function dBannerText(bannerId: string, status: HostlessStatus | null, groupName: string | null, readReason: string | null): { title: string; body: string } | null {
  const name = groupName ?? status?.group?.name ?? "group";
  switch (bannerId) {
    case "read-failed":
      return {
        title: tr("无法读取群组状态", "Could not read group state"),
        body: tr(
          `群组读取失败（${readReason ?? "无应答"}）。本机机器标签页仍可正常使用。`,
          `Failed to read the group (${readReason ?? "no response"}). The local machine tabs are still usable.`
        )
      };
    case "removed":
      return {
        title: tr("已被移出群组", "Removed from the group"),
        body: tr(
          `这台机器已被移出群组 ${name}。本机数据保留；重新加入需要管理员的新邀请。`,
          `This machine was removed from group ${name}. Local data is kept; rejoining needs a fresh invite from an admin.`
        )
      };
    case "left":
      return {
        title: tr("已离开群组", "Left the group"),
        body: tr(
          `这台机器已离开群组 ${name}。本机数据保留。`,
          `This machine left group ${name}. Local data is kept.`
        )
      };
    case "legacy-pending":
      return {
        title: tr("本机仍有旧版 host 群组", "This machine still has a legacy host group"),
        body: tr(
          "这台机器曾在 2.2.0 host 群组中。旧 host 权威已退役或正在迁移；迁移完成后请用新邀请加入 hostless 群组。",
          "This machine was in a 2.2.0 host group. The old host authority is retired or migrating; once migration completes, join the hostless group with a fresh invite."
        )
      };
    case "admin-conflict":
      return {
        title: tr("管理员变更暂停：两项有效变更冲突", "Admin changes paused: two valid changes conflict"),
        body: tr(
          "同一世代出现两项冲突的管理员变更。群组保持上一状态；只有锚点签名的恢复才能解除。被撤回的变更及其邀请已丢弃，需要重新签发。",
          "Two conflicting admin changes appeared at the same generation. The group stays at its previous state; only an anchor-signed recovery can resolve this. The retracted change and its invites were discarded and must be reissued."
        )
      };
    case "recovery-needed":
      return {
        title: tr("群组需要恢复", "Recovery needed"),
        body: tr(
          "管理员冲突或恢复状态要求使用离线锚点密钥签署恢复。请打开恢复流程，导出恢复头并用锚点签名后导入。",
          "The admin conflict or recovery state requires signing a recovery with the offline anchor key. Open Recovery, export the recovery head, sign it with the anchor and import it."
        )
      };
    case "out-of-sync":
      return {
        title: tr("群组状态待同步", "Group state pending sync"),
        body: tr(
          "本机看到的群组状态可能落后于其他机器；本机标签页仍可用。同步后状态会更新。",
          "This machine's view of the group may lag behind other machines; local tabs are still usable. The state updates after sync."
        )
      };
    case "waiting-for-peers":
      return {
        title: tr("等待其他机器", "Waiting for other machines"),
        body: tr(
          "当前没有可达的其他机器；本机仍可继续本机操作，其他机器上线后会同步。",
          "No other machines are reachable right now; you can keep working on this machine, and state will sync when other machines come online."
        )
      };
    case "pending-acceptance":
      return {
        title: tr("有待接受的变更", "Changes awaiting acceptance"),
        body: tr(
          "有一项管理员变更等待这台机器接受；请在群组面板的待处理变更中查看。",
          "An admin change is waiting for this machine to accept; view it under Pending changes in the group panel."
        )
      };
    case "invite-reissue":
      return {
        title: tr("邀请需要重新签发", "Invites need to be reissued"),
        body: tr(
          "群组令牌世代或管理员变更后，旧邀请已失效；请管理员重新签发邀请。",
          "After a group token epoch or admin change, old invites are no longer valid; ask an admin to reissue them."
        )
      };
    case "migration":
      return {
        title: tr("群组已从 2.2.0 迁移", "Group migrated from 2.2.0"),
        body: tr(
          "这台机器已从旧版 host 群组迁入 hostless 群组；旧 host 门不再使用。",
          "This machine moved from the legacy host group to the hostless group; the old host door is no longer used."
        )
      };
    default:
      return null;
  }
}

export function dGroupPhaseLabel(view: GroupView | null): string {
  if (view === null) return tr("检查中", "Checking");
  switch (view.phase) {
    case "joined":
      return tr("已加入群组", "Joined");
    case "local-only":
      return tr("仅本机", "This machine only");
    case "removed":
      return tr("已被移出", "Removed");
    case "left":
      return tr("已离开群组", "Left");
    case "legacy-pending":
      return tr("旧版群组待迁移", "Legacy group pending migration");
    case "failed":
      return tr("群组不可用", "Group unavailable");
    default:
      return tr("检查中", "Checking");
  }
}
