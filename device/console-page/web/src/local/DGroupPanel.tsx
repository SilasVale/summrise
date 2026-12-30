/**
 * Group panel in the Option D voice: group facts, invites, pending admin changes, recovery,
 * promote/remove/rename/leave and the create/join flows. Hostless semantics are the same as
 * `LocalGroupPanel` (legacy retained); this component only changes the surface — white D sheet,
 * ink functional actions, orange reserved for warnings/confirmation, Inter + Noto SC, English by
 * default with Chinese via the page locale store (`useTr`/`tr`). Every read is bounded on open
 * and every write names what it changes; nothing polls.
 */
import { useEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import type { FetchLike, HostlessRead } from "../localApi";
import {
  acceptProposal,
  acceptRecovery,
  createGroup,
  createInvite,
  declineProposal,
  exportRecovery,
  importRecovery,
  inviteFromAction,
  joinGroup,
  leaveGroupAction,
  promoteMember,
  readHostlessInvites,
  readHostlessProposals,
  readHostlessRecovery,
  redeemPairingCode,
  removeMachine,
  renameGroup,
  revokeInvite,
  signProposal,
  syncGroup,
  withdrawProposal
} from "../localApi";
import type {
  GroupView,
  HostlessInviteCreated,
  HostlessInvites,
  HostlessProposal,
  HostlessProposals,
  HostlessRecoveryView,
  HostlessStatus,
  RecoveryExport
} from "./localGroupModel";
import { isAnchorPubkey, parseInviteInput } from "./localGroupModel";
import { copyText, formatMoment } from "./LocalGroupShared";
import type { PanelView } from "./LocalGroup";
import { tr, useTr } from "./locale";
import { trayStopOrResume } from "./trayCopy";
import {
  D_ROLE,
  dAnchorLine,
  dDeviceName,
  dFailureText,
  dGroupPhaseLabel,
  dSyncLine
} from "./dGroupCopy";

export type DGroupPanelProps = {
  view: PanelView;
  status: HostlessStatus | null;
  groupView?: GroupView | null;
  localEndpoint?: string | null;
  groupEndpoint?: string | null;
  fetchFn: FetchLike;
  onClose: () => void;
  onRetryStatus?: () => void;
  onChanged?: () => void | Promise<void>;
  onJoined?: () => void;
  onLeft?: () => void;
  readFailed?: boolean;
  readReason?: string | null;
};

function roleOf(role: string): string {
  return D_ROLE[role] ?? role;
}

function inviteStateWord(state: string): string {
  switch (state) {
    case "live":
    case "active":
    case "open":
      return tr("有效", "Active");
    case "used":
    case "redeemed":
      return tr("已使用", "Used");
    case "expired":
      return tr("已过期", "Expired");
    case "revoked":
    case "closed":
      return tr("已撤销", "Revoked");
    default:
      return state !== "" ? state : "—";
  }
}

function proposalStateWord(proposal: HostlessProposal): string {
  switch (proposal.state) {
    case "applied":
    case "published":
      return tr("已生效", "Applied");
    case "pending":
    case "pending_signatures":
      return tr("等待共同签署", "Waiting for co-signatures");
    case "pending_acceptance":
      return tr("等待目标接受", "Waiting for target acceptance");
    case "ready_to_publish":
      return tr("待生效", "Ready to apply");
    case "accepted":
      return tr("已接受", "Accepted");
    case "rejected":
    case "declined":
      return tr("已拒绝", "Declined");
    case "expired":
      return tr("已过期", "Expired");
    case "revoked":
    case "closed":
      return tr("已撤销", "Revoked");
    default:
      return proposal.state !== "" ? proposal.state : "—";
  }
}

/** Human title for a pending change; unknown kinds fall back to the server summary. */
function proposalKindWord(proposal: HostlessProposal): string {
  const target = proposal.targetName ?? (proposal.targetDeviceId !== null ? proposal.targetDeviceId.slice(0, 12) : "");
  switch (proposal.kind.trim().toLowerCase()) {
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
      return tr("重命名群组", "Rename the group");
    default:
      return proposal.summary !== "" ? proposal.summary : proposal.kind;
  }
}

function recoveryReasonWord(reason: string | null): string {
  switch (reason) {
    case "admin_conflict":
      return tr("两位管理员的有效变更发生冲突", "Two valid admin changes conflict");
    case "anchor_reset":
    case "recovery":
      return tr("管理员使用锚点发起的恢复", "Recovery started by an admin using the Anchor");
    case "lost_admin":
      return tr("管理员机器丢失，需要恢复管理员集合", "An admin machine was lost, so the admin set needs recovery");
    case "rejoin":
      return tr("重新加入群组", "Rejoining the group");
    case null:
    case "":
      return tr("未说明原因", "No reason given");
    default:
      return tr("群组要求恢复（" + reason + "）", "Group recovery requested (" + reason + ")");
  }
}

export function DGroupPanel(props: DGroupPanelProps) {
  const tr = useTr();
  const { status, fetchFn, groupView } = props;
  const titles: Record<PanelView, string> = {
    group: tr("群组面板", "Group panel"),
    create: tr("创建群组", "Create group"),
    join: tr("加入群组", "Join group"),
    mcp: tr("AI 接入", "AI access"),
    add: tr("邀请机器", "Invite a machine"),
    promote: tr("提升成员", "Promote member"),
    pair: tr("配对管理员", "Pair admin"),
    rename: tr("重命名群组", "Rename group"),
    remove: tr("移除机器", "Remove machine"),
    proposals: tr("待处理变更", "Pending changes"),
    recovery: tr("锚点恢复", "Anchor recovery"),
    leave: tr("离开群组", "Leave group")
  };
  const [sub, setSub] = useState<PanelView>(props.view);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  // create / join / rename / pair inputs
  const [name, setName] = useState("");
  const [anchorKey, setAnchorKey] = useState("");
  const [inviteInput, setInviteInput] = useState("");
  const [joinPending, setJoinPending] = useState(false);
  const [renameTo, setRenameTo] = useState("");
  const [pairCode, setPairCode] = useState("");
  const [pairResult, setPairResult] = useState<string | null>(null);
  // member actions
  const [selectedPromote, setSelectedPromote] = useState("");
  const [selectedRemove, setSelectedRemove] = useState("");
  const [leftPending, setLeftPending] = useState(false);
  // invites
  const [invites, setInvites] = useState<HostlessRead<HostlessInvites> | null>(null);
  const [inviteExpiry, setInviteExpiry] = useState("600");
  const [createdInvite, setCreatedInvite] = useState<HostlessInviteCreated | null>(null);
  const [invitesTick, setInvitesTick] = useState(0);
  // proposals
  const [proposalRead, setProposalRead] = useState<HostlessRead<HostlessProposals> | null>(null);
  const [proposalsTick, setProposalsTick] = useState(0);
  // recovery
  const [recoveryRead, setRecoveryRead] = useState<HostlessRead<HostlessRecoveryView> | null>(null);
  const [recoveryTick, setRecoveryTick] = useState(0);
  const [recoveryExport, setRecoveryExport] = useState<RecoveryExport | null>(null);
  const [recoveryInput, setRecoveryInput] = useState("");
  const [recoveryResult, setRecoveryResult] = useState<string | null>(null);
  const [recoveryConfirm, setRecoveryConfirm] = useState(false);
  const [copied, setCopied] = useState<string | null>(null);
  const alive = useRef(true);
  const closeRef = useRef<HTMLButtonElement | null>(null);
  const dialogRef = useRef<HTMLDivElement | null>(null);
  // Modal focus contract: opening moves focus into the panel, Tab stays inside, Escape closes
  // the topmost sheet (never reaching the global shortcut that pauses the AI task), and closing
  // returns focus to the trigger that opened it.
  useEffect(() => {
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    closeRef.current?.focus();
    return () => {
      if (opener !== null && document.contains(opener)) opener.focus();
    };
  }, []);
  const onDialogKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      props.onClose();
      return;
    }
    if (event.key !== "Tab") return;
    const root = dialogRef.current;
    if (root === null) return;
    const focusables = Array.from(
      root.querySelectorAll<HTMLElement>('button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])')
    ).filter((element) => element.getClientRects().length > 0 && element.getAttribute("aria-hidden") !== "true");
    if (focusables.length === 0) {
      event.preventDefault();
      return;
    }
    const first = focusables[0]!;
    const last = focusables[focusables.length - 1]!;
    const active = document.activeElement;
    if (event.shiftKey) {
      if (active === first || !(active instanceof Node) || !root.contains(active)) {
        event.preventDefault();
        last.focus();
      }
    } else if (active === last || !(active instanceof Node) || !root.contains(active)) {
      event.preventDefault();
      first.focus();
    }
  };

  const joined = status !== null && status.joined && !status.removed && !status.left;
  const removed = status?.removed === true;
  const left = status?.left === true;
  const legacyPending = !joined && !removed && !left && status?.legacy?.hostConfigPresent === true;
  const groupName = status?.group?.name ?? null;
  const thisId = status?.thisDeviceId ?? null;
  const members = status?.members ?? [];
  const isAdmin = joined && status?.role === "admin";
  const pendingProposals = joined ? (status?.sync.pendingProposals ?? 0) : 0;
  const pendingAcceptance = joined ? (status?.pendingAcceptance ?? []) : [];
  const recoveryNeeded = joined && (groupView?.recoveryNeeded ?? status?.recovery.needed ?? false);
  const adminConflict = joined ? (groupView?.adminConflict ?? status?.sync.adminConflict ?? null) : null;

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);
  useEffect(() => {
    setSub(props.view);
    setError(null);
    setNotice(null);
    setJoinPending(false);
    setPairResult(null);
    setLeftPending(false);
    setCreatedInvite(null);
    setRecoveryExport(null);
    setRecoveryResult(null);
  }, [props.view]);
  useEffect(() => {
    if (joined && groupName !== null) setRenameTo(groupName);
  }, [joined, groupName]);

  // Invites read once when the invite view opens (and after each invite action / Retry).
  useEffect(() => {
    if (sub !== "add") return;
    let live = true;
    void readHostlessInvites(fetchFn).then((result) => {
      if (live && alive.current) setInvites(result);
    });
    return () => {
      live = false;
    };
  }, [sub, fetchFn, invitesTick]);
  // Proposals read once when the view opens and after each action.
  useEffect(() => {
    if (sub !== "proposals") return;
    let live = true;
    void readHostlessProposals(fetchFn).then((result) => {
      if (live && alive.current) setProposalRead(result);
    });
    return () => {
      live = false;
    };
  }, [sub, fetchFn, proposalsTick]);
  // Recovery read once when the view opens and after each action.
  useEffect(() => {
    if (sub !== "recovery") return;
    let live = true;
    void readHostlessRecovery(fetchFn).then((result) => {
      if (live && alive.current) setRecoveryRead(result);
    });
    return () => {
      live = false;
    };
  }, [sub, fetchFn, recoveryTick]);

  const go = (next: PanelView) => {
    setError(null);
    setNotice(null);
    setRecoveryConfirm(false);
    setSub(next);
  };
  const refresh = async (): Promise<boolean> => {
    if (props.onChanged === undefined) return true;
    try {
      await props.onChanged();
      return true;
    } catch {
      return false;
    }
  };
  const run = async (key: string, work: () => Promise<void>) => {
    if (busy !== null) return;
    setBusy(key);
    setError(null);
    setNotice(null);
    try {
      await work();
    } catch {
      if (alive.current) setError(tr("操作未完成；请重新读取状态后重试。", "Action did not complete; reload the state and try again."));
    } finally {
      if (alive.current) setBusy(null);
    }
  };
  const copy = async (key: string, value: string) => {
    const ok = await copyText(value);
    setCopied(ok ? key : null);
  };

  // ── Create / join ──────────────────────────────────────────────────────────────────────────
  const submitCreate = () =>
    void run("create", async () => {
      const trimmedName = name.trim();
      const trimmedAnchor = anchorKey.trim();
      if (trimmedName === "") {
        setError(tr("请填写群组名称。", "Enter a group name."));
        return;
      }
      if (!isAnchorPubkey(trimmedAnchor)) {
        setError(
          tr(
            "恢复密钥公钥必须是 64 位十六进制字符串（离线生成，只填公钥）。",
            "The recovery key public key must be a 64-character hex string (generated offline; enter only the public key)."
          )
        );
        return;
      }
      const result = await createGroup({ name: trimmedName, anchorPubkey: trimmedAnchor }, fetchFn);
      if (!alive.current) return;
      if (result.kind !== "ok") {
        setError(dFailureText(result) || tr("创建群组失败，未更改任何状态。", "Could not create the group; no changes were made."));
        return;
      }
      setAnchorKey("");
      setNotice(tr(`群组“${trimmedName}”已创建，这台机器是第一位管理员。`, `Group “${trimmedName}” created; this machine is the first admin.`));
      const ok = await refresh();
      if (!ok) {
        setError(tr("群组已创建，但未能重新读取群组状态；请重试。", "Group created, but the group state could not be reloaded; try again."));
        return;
      }
      props.onJoined?.();
    });

  const submitJoin = () =>
    void run("join", async () => {
      const parsed = parseInviteInput(inviteInput);
      if (parsed.kind === "invalid") {
        setError(
          inviteInput.trim() === ""
            ? tr("请粘贴管理员发来的邀请链接或邀请码。", "Paste the invite link or invite code from an admin.")
            : tr("这不是有效的邀请链接或邀请码；请粘贴管理员发来的完整邀请。", "This is not a valid invite link or invite code; paste the full invite from an admin.")
        );
        return;
      }
      const result = await joinGroup(parsed, fetchFn);
      if (!alive.current) return;
      if (result.kind !== "ok") {
        setError(dFailureText(result) || tr("加入群组失败，未更改任何状态。", "Could not join the group; no changes were made."));
        return;
      }
      const body = result.value !== null && typeof result.value === "object" ? (result.value as { joined?: unknown; state?: unknown }) : {};
      const pending = body.joined === false || body.state === "pending" || body.state === "pending_acceptance" || body.state === "awaiting_acceptance" || body.state === "joining";
      const ok = await refresh();
      if (!ok) {
        setError(tr("加入请求已发送，但未能重新读取群组状态；请重试。", "Join request sent, but the group state could not be reloaded; try again."));
        return;
      }
      if (pending) {
        setJoinPending(true);
        setNotice(tr("加入请求已发送：等待群组接受这台机器；确认后页面会显示群组。", "Join request sent: waiting for the group to accept this machine. The group appears on this page once accepted."));
        return;
      }
      setJoinPending(false);
      setInviteInput("");
      setNotice(tr(`已加入群组${groupName !== null ? `“${groupName}”` : ""}。`, `Joined the group${groupName !== null ? ` “${groupName}”` : ""}.`));
      props.onJoined?.();
    });

  const submitSync = () =>
    void run("sync", async () => {
      const result = await syncGroup(1500, fetchFn);
      if (!alive.current) return;
      if (result.kind !== "ok") {
        setError(dFailureText(result) || tr("同步失败，未更改状态。", "Sync failed; no changes were made."));
        return;
      }
      const value = result.value;
      const reachable = value.sync.reachablePeers ?? value.peers.filter((peer) => peer.reachable).length;
      const total = value.sync.totalPeers ?? value.peers.length;
      const failed = value.peers.filter((peer) => !peer.reachable);
      const failedNames = failed.map((peer) => peer.name || peer.id.slice(0, 10));
      setNotice(
        tr(
          `同步完成：${total} 台机器中 ${reachable} 台可达${failed.length > 0 ? `；不可达：${failedNames.join("、")}` : ""}。`,
          `Sync complete: ${reachable} of ${total} ${total === 1 ? "machine" : "machines"} reachable${failed.length > 0 ? `; unreachable: ${failedNames.join(", ")}` : ""}.`
        )
      );
      await refresh();
    });

  // ── Member actions ─────────────────────────────────────────────────────────────────────────
  const submitPromote = (pair: boolean) => {
    const target = members.find((member) => member.id === selectedPromote);
    if (target === undefined) return;
    void run("promote", async () => {
      const result = await promoteMember(target.id, { pair }, fetchFn);
      if (!alive.current) return;
      if (result.kind !== "ok") {
        setError(dFailureText(result) || tr("无法发起管理员提升，未更改状态。", "Could not start the admin promotion; no changes were made."));
        return;
      }
      const value = result.value !== null && typeof result.value === "object" ? (result.value as Record<string, unknown>) : {};
      const code = typeof value.pairing_code === "string" ? value.pairing_code : null;
      const applied = value.applied === true || value.state === "applied" || value.state === "published";
      setNotice(
        applied
          ? tr(`已提升 ${target.name} 为管理员；群组状态会在合并后更新。`, `Promoted ${target.name} to admin; the group state updates after merge.`)
          : tr(
              `已为 ${target.name} 发起管理员提升：目标机器需接受，其他管理员需共同签署后才生效${code !== null ? `；配对码 ${code} 只用于找到请求，不等于管理员权限` : ""}。`,
              `Started admin promotion for ${target.name}: the target machine must accept, and it takes effect after other admins co-sign${code !== null ? `; pairing code ${code} only finds the request and does not grant admin` : ""}.`
            )
      );
      await refresh();
    });
  };

  const submitPair = () =>
    void run("pair", async () => {
      const code = pairCode.trim();
      if (code === "") {
        setError(tr("请输入管理员给出的一次性配对码。", "Enter the one-time pairing code from an admin."));
        return;
      }
      const result = await redeemPairingCode(code, fetchFn);
      if (!alive.current) return;
      if (result.kind !== "ok") {
        setError(dFailureText(result) || tr("配对码未被接受，未更改状态。", "The pairing code was not accepted; no changes were made."));
        return;
      }
      const value = result.value !== null && typeof result.value === "object" ? (result.value as Record<string, unknown>) : {};
      const applied = value.applied === true || value.state === "applied" || value.state === "published";
      setPairCode("");
      setPairResult(
        applied
          ? tr("配对码已被接受，设备已应用提升；群组状态会在合并后更新。", "Pairing code accepted; the device applied the promotion. The group state updates after merge.")
          : tr(
              "配对码已被接受：本机的接受已记录；在其他管理员签署并发布之前，本机还不是管理员。配对码本身不授予管理员权限。",
              "Pairing code accepted: this machine's acceptance is recorded. This machine is not an admin until other admins sign and publish; the pairing code itself does not grant admin."
            )
      );
      await refresh();
    });

  const submitRemove = () => {
    const target = members.find((member) => member.id === selectedRemove);
    if (target === undefined || target.id === thisId) return;
    void run("remove", async () => {
      const result = await removeMachine(target.id, fetchFn);
      if (!alive.current) return;
      if (result.kind !== "ok") {
        setError(dFailureText(result) || tr("无法移除该机器，未更改状态。", "Could not remove that machine; no changes were made."));
        return;
      }
      const value = result.value !== null && typeof result.value === "object" ? (result.value as Record<string, unknown>) : {};
      const kind = typeof value.kind === "string" ? value.kind : target.role === "admin" ? "admin" : "member";
      const applied = value.applied === true || value.state === "applied" || value.state === "published";
      setSelectedRemove("");
      setNotice(
        kind === "admin" && !applied
          ? tr(
              `已发起移除管理员 ${target.name}：等待其他管理员共同签署；生效时令牌世代会推进，现有舰队令牌需重新签发。`,
              `Started removing admin ${target.name}: waiting for other admins to co-sign. When it applies, the token epoch advances and existing fleet tokens must be reissued.`
            )
          : tr(
              `已移除 ${target.name}：本机数据保留，重新加入需要管理员的新邀请${kind === "admin" ? "；令牌世代将推进，现有舰队令牌需重新签发" : ""}。`,
              `Removed ${target.name}: local data is kept; rejoining needs a new invite from an admin${kind === "admin" ? "; the token epoch advances and existing fleet tokens must be reissued" : ""}.`
            )
      );
      await refresh();
    });
  };

  const submitRename = () =>
    void run("rename", async () => {
      const nextName = renameTo.trim();
      if (nextName === "") {
        setError(tr("请填写新的群组名称。", "Enter a new group name."));
        return;
      }
      const result = await renameGroup(nextName, fetchFn);
      if (!alive.current) return;
      if (result.kind !== "ok") {
        setError(dFailureText(result) || tr("重命名失败，未更改状态。", "Rename failed; no changes were made."));
        return;
      }
      setNotice(tr(`群组已重命名为“${nextName}”。`, `Group renamed to “${nextName}”.`));
      await refresh();
    });

  const submitLeave = () =>
    void run("leave", async () => {
      const result = await leaveGroupAction(fetchFn);
      if (!alive.current) return;
      if (result.kind !== "ok") {
        setError(dFailureText(result) || tr("离开群组失败，未更改状态。", "Could not leave the group; no changes were made."));
        return;
      }
      const value = result.value !== null && typeof result.value === "object" ? (result.value as Record<string, unknown>) : {};
      const leftFlag = value.left === true;
      const kind = typeof value.kind === "string" ? value.kind : "";
      const state = typeof value.state === "string" ? value.state : "";
      const applied = value.applied === true || state === "applied" || state === "published";
      const didLeave = leftFlag || (kind === "member" && (state === "applied" || applied));
      if (didLeave) {
        setLeftPending(false);
        setNotice(tr(`已离开群组${groupName !== null ? `“${groupName}”` : ""}；本机数据保留。`, `Left the group${groupName !== null ? ` “${groupName}”` : ""}; local data is kept.`));
        const ok = await refresh();
        if (!ok) {
          setError(tr("离开已生效，但未能重新读取群组状态；请重试。", "Leave applied, but the group state could not be reloaded; try again."));
          return;
        }
        props.onLeft?.();
        return;
      }
      setLeftPending(true);
      setNotice(tr("管理员离开需要其他管理员共同签署；在变更生效前，这台机器仍留在群组中。", "An admin leaving needs other admins to co-sign; this machine stays in the group until the change applies."));
      await refresh();
    });

  // ── Invites ────────────────────────────────────────────────────────────────────────────────
  const submitInvite = () =>
    void run("invite", async () => {
      const expiresInS = Number(inviteExpiry);
      const result = await createInvite({ expiresInS: Number.isFinite(expiresInS) && expiresInS > 0 ? expiresInS : 600 }, fetchFn);
      if (!alive.current) return;
      if (result.kind !== "ok") {
        setError(dFailureText(result) || tr("无法创建邀请，未更改状态。", "Could not create the invite; no changes were made."));
        return;
      }
      const created = inviteFromAction(result.value);
      setCreatedInvite(created);
      setNotice(
        created !== null
          ? tr("邀请已创建；把邀请链接或邀请码交给要加入的机器。", "Invite created; give the invite link or invite code to the machine that should join.")
          : tr("邀请已创建。", "Invite created.")
      );
      setInvitesTick((value) => value + 1);
      void props.onChanged?.();
    });

  const doRevokeInvite = (inviteId: string) =>
    void run("revoke-invite", async () => {
      const revoked = await revokeInvite(inviteId, fetchFn);
      if (!alive.current) return;
      if (revoked.kind !== "ok") {
        setError(dFailureText(revoked) || tr("撤销邀请失败，未更改状态。", "Could not revoke the invite; no changes were made."));
        return;
      }
      setNotice(tr("邀请已撤销；该邀请码不能再用。", "Invite revoked; this code can no longer be used."));
      setInvitesTick((value) => value + 1);
      void props.onChanged?.();
    });

  // ── Proposals ──────────────────────────────────────────────────────────────────────────────
  const proposalAction = (action: "accept" | "decline" | "sign" | "withdraw", proposal: HostlessProposal) =>
    void run(`proposal-${action}`, async () => {
      const call =
        action === "accept"
          ? acceptProposal(proposal.proposalId, fetchFn)
          : action === "decline"
            ? declineProposal(proposal.proposalId, fetchFn)
            : action === "sign"
              ? signProposal(proposal.proposalId, fetchFn)
              : withdrawProposal(proposal.proposalId, fetchFn);
      const result = await call;
      if (!alive.current) return;
      if (result.kind !== "ok") {
        setError(dFailureText(result) || tr("变更操作未完成，未更改状态。", "The change action did not complete; no changes were made."));
        return;
      }
      setNotice(
        action === "accept"
          ? tr("已接受该变更；等待其余管理员签署后生效。", "Change accepted; it applies after the remaining admins sign.")
          : action === "decline"
            ? tr("已拒绝该变更。", "Change declined.")
            : action === "sign"
              ? tr("已签署该变更；达到所需签署数后生效。", "Change co-signed; it applies once the required signatures are collected.")
              : tr("已撤回该变更。", "Change withdrawn.")
      );
      setProposalsTick((value) => value + 1);
      void props.onChanged?.();
    });

  // ── Recovery ───────────────────────────────────────────────────────────────────────────────
  const doExport = () =>
    void run("recovery-export", async () => {
      const result = await exportRecovery(fetchFn);
      if (!alive.current) return;
      if (result.kind !== "ok") {
        setError(dFailureText(result) || tr("无法导出恢复头，未更改状态。", "Could not export the recovery head; no changes were made."));
        return;
      }
      setRecoveryExport(result.value);
      setNotice(tr("恢复头已导出：把它交给离线锚点机签名，再把签名后的内容导入。", "Recovery head exported: give it to the offline Anchor machine to sign, then import the signed content."));
    });

  const doImport = () =>
    void run("recovery-import", async () => {
      if (recoveryInput.trim() === "") {
        setError(tr("请粘贴已签名的恢复内容（anchor-sign 输出的 JSON 或 base64url blob）。", "Paste the signed recovery (JSON or base64url blob output by anchor-sign)."));
        return;
      }
      const result = await importRecovery(recoveryInput, fetchFn);
      if (!alive.current) return;
      if (result.kind !== "ok") {
        setError(dFailureText(result) || tr("恢复内容未被接受，未更改状态。", "The recovery was not accepted; no changes were made."));
        return;
      }
      const value = result.value;
      const waiting = value.needsAcceptanceFrom.map((entry) => entry.name || entry.id.slice(0, 10));
      setNotice(
        value.applied
          ? tr(`恢复已生效${value.fenceId !== null ? `（fence ${value.fenceId.slice(0, 12)}）` : ""}。`, `Recovery applied${value.fenceId !== null ? ` (fence ${value.fenceId.slice(0, 12)})` : ""}.`)
          : tr(
              `恢复已导入：${waiting.length > 0 ? `等待 ${waiting.join("、")} 接受` : "等待其他机器接受"}后生效。`,
              `Recovery imported: it applies after acceptance from ${waiting.length > 0 ? waiting.join(", ") : "other machines"}.`
            )
      );
      setRecoveryInput("");
      setRecoveryTick((value2) => value2 + 1);
      await refresh();
    });

  const doAcceptRecovery = (fenceId: string) =>
    void run("recovery-accept", async () => {
      const result = await acceptRecovery({ fenceId }, fetchFn);
      if (!alive.current) return;
      if (result.kind !== "ok") {
        setError(dFailureText(result) || tr("接受恢复失败，未更改状态。", "Could not accept the recovery; no changes were made."));
        return;
      }
      setNotice(
        result.value.applied
          ? tr("已接受恢复，变更已生效。", "Recovery accepted; the change is applied.")
          : tr("已接受恢复；等待其他机器接受后生效。", "Recovery accepted; it applies after other machines accept.")
      );
      setRecoveryTick((value) => value + 1);
      await refresh();
    });

  // ── Render helpers ─────────────────────────────────────────────────────────────────────────
  const localStateView = () => (
    <>
      {removed && (
        <>
          <h3>{tr(`这台机器已被移出群组${groupName !== null ? ` “${groupName}”` : ""}`, `This machine was removed from the group${groupName !== null ? ` “${groupName}”` : ""}`)}</h3>
          <p className="d-muted">{tr("本机数据保留，机器标签页仍可正常使用；重新加入需要管理员的新邀请。", "Local data is kept and the Machine tabs still work; rejoining needs a new invite from an admin.")}</p>
        </>
      )}
      {left && (
        <>
          <h3>{tr(`已离开群组${groupName !== null ? ` “${groupName}”` : ""}`, `Left the group${groupName !== null ? ` “${groupName}”` : ""}`)}</h3>
          <p className="d-muted">{tr("本机数据保留。可以重新创建群组，或用新邀请重新加入。", "Local data is kept. You can create a new group or rejoin with a new invite.")}</p>
        </>
      )}
      {legacyPending && (
        <>
          <h3>{tr("本机仍有旧版 host 群组", "This machine still has a legacy host group")}</h3>
          <p className="d-muted">{tr("这台机器曾在 2.2.0 host 群组中。旧 host 权威已退役或正在迁移；迁移完成后请用新邀请加入 hostless 群组。", "This machine was in a 2.2.0 host group. The legacy host authority is retired or being migrated; once migration completes, join a hostless group with a new invite.")}</p>
        </>
      )}
      {!removed && !left && !legacyPending && (
        <>
          <h3>{tr("这台机器还没有加入群组", "This machine has not joined a group yet")}</h3>
          <p className="d-muted">{tr("仅使用本机时，Terminal、Files、Runs 与本机 /mcp 都可正常使用。创建群组可让多台机器共享只读观察与群组审计；加入群组需要管理员发来的邀请。", "When using only this machine, Terminal, Files, Runs and local /mcp all work normally. Creating a group lets multiple machines share read-only observation and group audit; joining a group needs an invite from an admin.")}</p>
        </>
      )}
      <div className="d-access-row">
        <button type="button" className="d-btn primary" data-lf-panel-join="true" onClick={() => go("join")}>
          {tr("加入群组", "Join group")}
        </button>
        <button type="button" className="d-btn" data-lf-panel-create="true" onClick={() => go("create")}>
          {tr("创建群组", "Create group")}
        </button>
        {(removed || left) && (
          <button type="button" className="d-mini" data-lf-panel-recovery="true" onClick={() => go("recovery")}>
            {tr("恢复", "Recovery")}
          </button>
        )}
      </div>
    </>
  );

  const groupFactsView = () => {
    if (status === null) {
      const readReason = props.readReason ?? tr("无应答", "no response");
      return props.readFailed ? (
        <>
          <div className="d-access-error" role="alert" data-lf-status-error="true">
            {tr(
              `无法读取本机群组状态：${readReason}。本机机器标签页仍可使用。`,
              `Could not read this machine's group state: ${readReason}. The local Machine tabs still work.`
            )}
            <button type="button" className="d-mini" onClick={props.onRetryStatus}>
              {tr("重试", "Retry")}
            </button>
          </div>
        </>
      ) : (
        <p className="d-muted" role="status">{tr("正在读取群组状态…", "Reading group status…")}</p>
      );
    }
    if (!joined) return localStateView();
    return (
      <>
        {adminConflict !== null && (
          <div className="d-fleet-warn" role="alert" data-lf-panel-conflict="true">
            <b>{tr("管理员变更冲突：", "Admin change conflict:")}</b>
            {tr("两项有效变更冲突，群组保持上一状态；只有锚点签名的恢复可以解除。", " Two valid changes conflict, so the group keeps its previous state; only an Anchor-signed recovery can resolve it.")}
            <button type="button" className="d-mini" onClick={() => go("recovery")}>
              {tr("打开恢复", "Open recovery")}
            </button>
          </div>
        )}
        {recoveryNeeded && adminConflict === null && (
          <div className="d-fleet-warn" role="alert" data-lf-panel-recovery-needed="true">
            <b>{tr("群组需要恢复：", "Recovery needed:")}</b>
            {tr("请使用离线锚点密钥签署恢复。", " Sign a recovery with the offline Anchor key.")}
            <button type="button" className="d-mini" onClick={() => go("recovery")}>
              {tr("打开恢复", "Open recovery")}
            </button>
          </div>
        )}
        {pendingProposals + pendingAcceptance.length > 0 && (
          <div className="d-fleet-note" role="status" data-lf-panel-pending="true">
            <b>{tr("待处理变更：", "Pending changes:")}</b>
            {pendingProposals > 0 && pendingAcceptance.length > 0
              ? tr(
                  `有 ${pendingProposals} 项变更需要其他管理员确认，${pendingAcceptance.length} 项需要这台电脑确认。`,
                  ` ${pendingProposals} ${pendingProposals === 1 ? "change needs" : "changes need"} another admin to confirm, and ${pendingAcceptance.length} ${pendingAcceptance.length === 1 ? "needs" : "need"} this computer to confirm.`
                )
              : pendingProposals > 0
                ? tr(
                    `有 ${pendingProposals} 项变更需要其他管理员确认。`,
                    ` ${pendingProposals} ${pendingProposals === 1 ? "change needs" : "changes need"} another admin to confirm.`
                  )
                : tr(
                    `有 ${pendingAcceptance.length} 项变更需要这台电脑确认。`,
                    ` ${pendingAcceptance.length} ${pendingAcceptance.length === 1 ? "change needs" : "changes need"} this computer to confirm.`
                  )}
            <button type="button" className="d-mini" onClick={() => go("proposals")}>
              {tr("查看这些变更", "Review changes")}
            </button>
          </div>
        )}
        <div className="d-group-facts" data-lf-group-facts="true">
          <div>
            <span>{tr("群组名称", "Group name")}</span>
            <b data-lf-group-name="true">{groupName ?? "group"}</b>
          </div>
          <div>
            <span>{tr("本机角色", "This machine's role")}</span>
            <b>{roleOf(status.role)}</b>
          </div>
          <div>
            <span>{tr("管理员", "Admins")}</span>
            <span>
              {tr(
                `${status.admins.length} 位 · ${status.members.length} 台成员`,
                `${status.admins.length} ${status.admins.length === 1 ? "admin" : "admins"} · ${status.members.length} ${status.members.length === 1 ? "member" : "members"}`
              )}
            </span>
          </div>
        </div>
        <div className="d-group-members" data-lf-group-members="true">
          <div className="d-history-title">{tr("成员", "Members")}</div>
          {members.map((member) => (
            <div key={member.id} className="d-group-member-row" data-lf-group-member={member.id}>
              <b>{member.name || member.id.slice(0, 12)}</b>
              {member.isSelf && <span className="d-tag ink">{tr("本机", "This machine")}</span>}
              <span className="d-tag">{roleOf(member.role)}</span>
            </div>
          ))}
        </div>
        <details className="d-group-more" data-lf-panel-details="true">
          <summary>{tr("技术信息", "Technical details")}</summary>
          <div className="d-group-facts" data-lf-panel-tech="true">
            <div>
              <span>{tr("群组 ID", "Group ID")}</span>
              <code data-lf-group-id="true">{status.group?.id ?? "—"}</code>
            </div>
            <div>
              <span>{tr("同步", "Sync")}</span>
              <span data-lf-panel-sync="true">{dSyncLine(status)}</span>
            </div>
            <div>
              <span>{tr("令牌世代", "Token epoch")}</span>
              <code>{status.tokenEpoch ?? "—"}</code>
            </div>
            <div>
              <span>{tr("恢复锚点", "Recovery Anchor")}</span>
              <span data-lf-anchor-state="true">{dAnchorLine(status)}</span>
            </div>
            <div>
              <span>{tr("状态", "Status")}</span>
              <span>{dGroupPhaseLabel(groupView ?? null)}</span>
            </div>
          </div>
          <div className="d-group-endpoints" data-lf-group-endpoints="true">
            <div className="d-history-title">{tr("MCP 端点", "MCP endpoints")}</div>
            <div className="d-kv">
              <span>{tr("本机 /mcp", "Local /mcp")}</span>
              <code data-lf-mcp-local="true">{props.localEndpoint ?? status.mcp.local ?? "—"}</code>
              <button type="button" className="d-mini" onClick={() => void copy("local", props.localEndpoint ?? status.mcp.local ?? "")}>
                {copied === "local" ? tr("已复制", "Copied") : tr("复制", "Copy")}
              </button>
            </div>
            <div className="d-kv">
              <span>{tr("群组 /mcp/all", "Group /mcp/all")}</span>
              <code data-lf-mcp-group="true">{props.groupEndpoint ?? status.mcp.group ?? "—"}</code>
              <button type="button" className="d-mini" onClick={() => void copy("group", props.groupEndpoint ?? status.mcp.group ?? "")}>
                {copied === "group" ? tr("已复制", "Copied") : tr("复制", "Copy")}
              </button>
            </div>
            <p className="d-muted">
              {tr("AI 客户端用这些地址连接；群组里的其他电脑由本机一跳直达。", "AI clients connect through these addresses; other computers in the group are reached from this machine in one hop.")}
            </p>
          </div>
        </details>
        <div className="d-group-actions" data-lf-admin-actions={isAdmin ? "true" : "false"}>
          {isAdmin ? (
            <>
              <button type="button" className="d-btn primary" data-lf-group-add="true" onClick={() => go("add")}>
                {tr("邀请机器", "Invite a machine")}
              </button>
              <button type="button" className="d-mini" data-lf-group-proposals="true" onClick={() => go("proposals")}>
                {tr("待处理变更", "Pending changes")}
              </button>
              <button type="button" className="d-mini" data-lf-group-recovery="true" onClick={() => go("recovery")}>
                {tr("锚点恢复", "Anchor recovery")}
              </button>
              <details className="d-group-more" data-lf-panel-more-actions="true">
                <summary>{tr("更多管理操作", "More actions")}</summary>
                <div className="d-group-actions">
                  <button type="button" className="d-btn" data-lf-group-promote="true" onClick={() => go("promote")}>
                    {tr("提升成员", "Promote member")}
                  </button>
                  <button type="button" className="d-btn" data-lf-group-remove="true" onClick={() => go("remove")}>
                    {tr("移除机器", "Remove machine")}
                  </button>
                  <button type="button" className="d-btn" data-lf-group-rename="true" onClick={() => go("rename")}>
                    {tr("重命名", "Rename")}
                  </button>
                  <button type="button" className="d-btn" data-lf-group-sync="true" disabled={busy !== null} onClick={() => void submitSync()}>
                    {busy === "sync" ? tr("同步中…", "Syncing…") : tr("立即同步", "Sync now")}
                  </button>
                  <button type="button" className="d-btn" data-lf-group-pair="true" onClick={() => go("pair")}>
                    {tr("配对管理员", "Pair admin")}
                  </button>
                  <button type="button" className="d-btn" data-lf-group-leave="true" onClick={() => go("leave")}>
                    {tr("离开群组", "Leave group")}
                  </button>
                </div>
              </details>
            </>
          ) : (
            <>
              <div className="d-access-gate" data-lf-gated-note="true">
                {tr("邀请、提升、移除与重命名仅管理员可用；成员可以离开群组、输入配对码，以及查看待处理变更与恢复状态。", "Invites, promotion, removal and renaming are admin-only. Members can leave the group, enter a pairing code, and view pending changes and recovery status.")}
              </div>
              <button type="button" className="d-mini" data-lf-group-proposals="true" onClick={() => go("proposals")}>
                {tr("待处理变更", "Pending changes")}
              </button>
              <button type="button" className="d-mini" data-lf-group-recovery="true" onClick={() => go("recovery")}>
                {tr("锚点恢复", "Anchor recovery")}
              </button>
              <details className="d-group-more" data-lf-panel-more-actions="true">
                <summary>{tr("更多操作", "More actions")}</summary>
                <div className="d-group-actions">
                  <button type="button" className="d-btn" data-lf-group-leave="true" onClick={() => go("leave")}>
                    {tr("离开群组", "Leave group")}
                  </button>
                  <button type="button" className="d-btn" data-lf-group-pair="true" onClick={() => go("pair")}>
                    {tr("配对管理员", "Pair admin")}
                  </button>
                  <button type="button" className="d-btn" disabled={busy !== null} onClick={() => void submitSync()}>
                    {busy === "sync" ? tr("同步中…", "Syncing…") : tr("立即同步", "Sync now")}
                  </button>
                </div>
              </details>
            </>
          )}
        </div>
      </>
    );
  };

  const createView = () => {
    // Windows-friendly example: a concrete path with no `<…>` placeholder (PowerShell treats `<`
    // as redirection). Copy copies exactly this line; the hint tells the user what to change.
    const anchorCommand = "summrise-device hostless-genesis anchor-keygen --out D:\\summrise-anchor";
    return (
    <>
      <p className="d-muted">
        {tr(
          "创建群组后，这台电脑就是第一位管理员。开始前需要一把离线恢复密钥：请在另一台离线电脑或离线介质上生成（不要在这台运行 Summrise 的电脑上生成或保存私钥），只把公钥填在下面。只是让 AI 操作这台电脑的话，不需要创建群组。",
          "After you create a group, this computer is the first admin. You need an offline recovery key first: generate it on another offline computer or offline medium (do not generate or keep the private key on this computer running Summrise), and enter only the public key here. If you only want AI to work on this computer, you do not need a group."
        )}
      </p>
      <form
        className="d-group-form"
        onSubmit={(event) => {
          event.preventDefault();
          submitCreate();
        }}
      >
        <label>
          <span>{tr("群组名称", "Group name")}</span>
          <input data-lf-create-name="true" value={name} maxLength={64} placeholder={tr("例如 home", "e.g. home")} onChange={(event) => setName(event.target.value)} disabled={busy !== null} />
        </label>
        <label>
          <span>{tr("恢复密钥公钥（64 位十六进制）", "Recovery key public key (64 hex characters)")}</span>
          <textarea
            data-lf-create-anchor="true"
            value={anchorKey}
            rows={3}
            spellCheck={false}
            placeholder={tr("粘贴 64 位十六进制公钥", "Paste the 64-character hex public key")}
            onChange={(event) => setAnchorKey(event.target.value)}
            disabled={busy !== null}
          />
        </label>
        <p className="d-muted d-group-hint">
          {tr(
            "在离线电脑上运行下面的命令（那台电脑需要有 Summrise 的 summrise-device 可执行文件；示例写入 D:\\summrise-anchor，改成你的离线目录时不要带 < >，PowerShell 会把它当重定向）。运行后会生成 anchor.seed（私钥，留在离线介质）和 anchor.pub（64 位十六进制公钥，粘贴到上面）。",
            "Run the command below on the offline computer (it needs Summrise's summrise-device executable; the example writes to D:\\summrise-anchor — when changing it to your offline directory do not use < >, which PowerShell treats as redirection). It writes anchor.seed (the private key, kept on the offline medium) and anchor.pub (the 64-character hex public key to paste above)."
          )}
        </p>
        <div className="d-group-command">
          <code data-lf-create-anchor-command="true">{anchorCommand}</code>
          <button
            type="button"
            className="d-mini"
            data-lf-create-anchor-command-copy="true"
            onClick={() => void copy("anchor-command", anchorCommand)}
          >
            {copied === "anchor-command" ? tr("已复制", "Copied") : tr("复制命令", "Copy command")}
          </button>
        </div>
        <div className="d-access-row">
          <button type="submit" className="d-btn primary" data-lf-create-submit="true" disabled={busy !== null}>
            {busy === "create" ? tr("正在创建…", "Creating…") : tr("创建群组", "Create group")}
          </button>
          <button
            type="button"
            className="d-btn"
            data-lf-create-back="true"
            onClick={() => (joined ? go("group") : props.onClose())}
          >
            {joined ? tr("返回群组面板", "Back to group panel") : tr("返回选择", "Back to choices")}
          </button>
        </div>
      </form>
    </>
    );
  };

  const joinView = () => (
    <>
      <p className="d-muted">
        {tr(
          `粘贴管理员发来的邀请链接或一次性邀请码。加入后这台电脑仍保留自己的数据；群组里其他电脑上的 AI 任务只能只读查看。要停止或恢复 AI，请在任务所在电脑上${trayStopOrResume(tr)}。`,
          `Paste the invite link or one-time invite code from an admin. After joining, this computer keeps its own data; AI tasks on other computers in the group are read-only here. To stop or resume the AI on the computer running the task, ${trayStopOrResume(tr)}.`
        )}
      </p>
      <form
        className="d-group-form"
        onSubmit={(event) => {
          event.preventDefault();
          submitJoin();
        }}
      >
        <label>
          <span>{tr("邀请链接或邀请码", "Invite link or invite code")}</span>
          <textarea
            data-lf-join-input="true"
            value={inviteInput}
            rows={3}
            spellCheck={false}
            placeholder={tr("粘贴邀请链接或邀请码", "Paste the invite link or invite code")}
            onChange={(event) => setInviteInput(event.target.value)}
            disabled={busy !== null}
          />
        </label>
        <div className="d-access-row">
          <button type="submit" className="d-btn primary" data-lf-join-submit="true" disabled={busy !== null}>
            {busy === "join" ? tr("正在加入…", "Joining…") : tr("加入群组", "Join group")}
          </button>
          <button type="button" className="d-btn" onClick={() => go(status !== null && joined ? "group" : "create")}>
            {tr("改为创建群组", "Create a group instead")}
          </button>
        </div>
        {joinPending && (
          <div className="d-access-warn" role="status" data-lf-join-pending="true">
            {tr("加入请求已发送：等待群组接受这台机器。确认后页面会显示群组；期间本机标签页仍可使用。", "Join request sent: waiting for the group to accept this machine. The group appears on this page once accepted; local tabs still work meanwhile.")}
          </div>
        )}
      </form>
    </>
  );

  const addView = () => {
    if (!isAdmin) {
      return (
        <>
          <div className="d-access-gate" data-lf-gated-note="true">
            {tr("只有管理员可以创建或撤销邀请；如需加入新机器，请联系管理员。", "Only admins can create or revoke invites; contact an admin to add a new machine.")}
          </div>
          <div className="d-access-row">
            <button type="button" className="d-btn" onClick={() => go("group")}>
              {tr("返回群组面板", "Back to group panel")}
            </button>
          </div>
        </>
      );
    }
    const liveInvites = invites !== null && invites.kind === "ok" ? invites.value.invites : [];
    const inviteError = invites !== null && invites.kind !== "ok" ? dFailureText(invites) : null;
    return (
      <>
        <p className="d-muted">
          {tr(
            "邀请另一台机器加入群组。邀请是一次性的，并有过期时间；撤销后不能再使用。也可以让目标机器输入配对码来接受管理员提升。",
            "Invite another machine to join the group. Invites are one-time and expire; once revoked, they cannot be used. You can also have the target machine enter a pairing code to accept an admin promotion."
          )}
        </p>
        <form
          className="d-group-form d-invite-form"
          onSubmit={(event) => {
            event.preventDefault();
            submitInvite();
          }}
        >
          <div className="d-invite-row">
            <label>
              <span>{tr("有效期", "Valid for")}</span>
              <select data-lf-invite-expiry="true" value={inviteExpiry} onChange={(event) => setInviteExpiry(event.target.value)} disabled={busy !== null}>
                <option value="600">{tr("10 分钟", "10 minutes")}</option>
                <option value="3600">{tr("1 小时", "1 hour")}</option>
                <option value="86400">{tr("24 小时", "24 hours")}</option>
              </select>
            </label>
            <button type="submit" className="d-btn primary" data-lf-invite-create="true" disabled={busy !== null}>
              {busy === "invite" ? tr("正在创建…", "Creating…") : tr("创建邀请", "Create invite")}
            </button>
          </div>
        </form>
        {createdInvite !== null && (
          <div className="d-invite-created" data-lf-invite-created="true">
            <div className="d-history-title">{tr("新邀请（只显示这一次）", "New invite (shown only once)")}</div>
            <div className="d-kv">
              <span>{tr("邀请链接", "Invite link")}</span>
              <code data-lf-invite-uri="true">{createdInvite.inviteUri}</code>
              <button type="button" className="d-mini" data-lf-invite-copy="true" onClick={() => void copy("invite", createdInvite.inviteUri)}>
                {copied === "invite" ? tr("已复制", "Copied") : tr("复制链接", "Copy link")}
              </button>
            </div>
            <div className="d-kv">
              <span>{tr("一次性邀请码", "One-time invite code")}</span>
              <code data-lf-invite-code="true">{createdInvite.code}</code>
              <button type="button" className="d-mini" data-lf-invite-copy-code="true" onClick={() => void copy("invite-code", createdInvite.code)}>
                {copied === "invite-code" ? tr("已复制", "Copied") : tr("复制邀请码", "Copy invite code")}
              </button>
            </div>
            {createdInvite.expiresAtMs !== null && (
              <p className="d-muted">
                {tr("过期时间：", "Expires: ")}
                {formatMoment(createdInvite.expiresAtMs)}
                {tr("；交给要加入的机器，过期后需重新签发。", "; give it to the machine that should join; it must be reissued after it expires.")}
              </p>
            )}
          </div>
        )}
        <div className="d-invite-list" data-lf-invite-list="true">
          <div className="d-history-title">
            {tr("邀请 ", "Invites ")}
            {invites !== null && invites.kind === "ok" ? tr(`· ${liveInvites.length} 个`, `· ${liveInvites.length}`) : ""}
          </div>
          {invites !== null && invites.kind === "ok" && liveInvites.length === 0 && (
            <p className="d-muted" data-lf-invite-empty="true">{tr("当前没有邀请。创建邀请后把链接或邀请码交给对方。", "No invites yet. After creating an invite, give the link or code to the other machine.")}</p>
          )}
          {inviteError !== null && (
            <div className="d-fleet-error" role="alert" data-lf-invites-error="true">
              <b>{tr("邀请列表读取失败：", "Could not read invites: ")}</b>
              {inviteError}
              <button type="button" className="d-mini" onClick={() => setInvitesTick((value) => value + 1)}>
                {tr("重试", "Retry")}
              </button>
            </div>
          )}
          {liveInvites.map((invite) => (
            <div key={invite.id} className="d-invite-row" data-lf-invite-row={invite.id}>
              <span className="d-tag">{inviteStateWord(invite.state)}</span>
              <code className="d-muted">{invite.id.slice(0, 12)}</code>
              <span className="d-muted">
                {invite.expiresMs !== null
                  ? tr(`过期 ${formatMoment(invite.expiresMs)}`, `Expires ${formatMoment(invite.expiresMs)}`)
                  : tr("无过期时间", "No expiry")}
                {invite.bound ? tr(" · 已绑定目标", " · bound to target") : ""}
              </span>
              <button
                type="button"
                className="d-mini"
                data-lf-invite-revoke={invite.id}
                disabled={busy !== null || !(invite.state === "live" || invite.state === "active" || invite.state === "open")}
                onClick={() => void doRevokeInvite(invite.id)}
              >
                {tr("撤销", "Revoke")}
              </button>
            </div>
          ))}
        </div>
        <div className="d-access-row">
          <button type="button" className="d-btn" onClick={() => go("group")}>
            {tr("返回群组面板", "Back to group panel")}
          </button>
          <button type="button" className="d-mini" onClick={() => go("proposals")}>
            {tr("查看待处理变更", "View pending changes")}
          </button>
        </div>
      </>
    );
  };

  const proposalsView = () => {
    const read = proposalRead;
    const view = read !== null && read.kind === "ok" ? read.value : null;
    const rows = view !== null ? [...view.proposals, ...view.incoming.filter((entry) => !view.proposals.some((known) => known.proposalId === entry.proposalId))] : [];
    const err = read !== null && read.kind !== "ok" ? dFailureText(read) : null;
    return (
      <>
        <p className="d-muted">
          {tr(
            "管理员变更（提升、移除、离开、恢复）需要其他管理员共同签署后才会生效；有些还需要目标机器接受。这里列出所有待处理与最近的变更。",
            "Admin changes (promote, remove, leave, recovery) take effect after other admins co-sign; some also need the target machine to accept. All pending and recent changes are listed here."
          )}
        </p>
        {err !== null && (
          <div className="d-fleet-error" role="alert" data-lf-proposals-error="true">
            <b>{tr("待处理变更读取失败：", "Could not read pending changes: ")}</b>
            {err}
            <button type="button" className="d-mini" onClick={() => setProposalsTick((value) => value + 1)}>
              {tr("重试", "Retry")}
            </button>
          </div>
        )}
        {read === null && <p className="d-muted" role="status">{tr("正在读取待处理变更…", "Reading pending changes…")}</p>}
        {view !== null && rows.length === 0 && (
          <p className="d-muted" data-lf-proposals-empty="true">{tr("当前没有待处理变更。需要其他管理员确认的操作会出现在这里。", "No pending changes. Admin actions that need another admin to confirm appear here.")}</p>
        )}
        {rows.map((proposal) => {
          const target = proposal.targetName ?? (proposal.targetDeviceId !== null ? dDeviceName(status, proposal.targetDeviceId) : null);
          const mine = proposal.proposedBy !== null && proposal.proposedBy === thisId;
          const missingNames = proposal.missingSigners.map((id) => dDeviceName(status, id));
          return (
            <div key={proposal.proposalId} className="d-proposal-row" data-lf-proposal-row={proposal.proposalId} data-lf-proposal-kind={proposal.kind}>
              <div className="d-proposal-main">
                <div className="d-proposal-title">
                  <b>{proposalKindWord(proposal)}</b>
                  <span className="d-tag">{proposalStateWord(proposal)}</span>
                  {target !== null && <span className="d-muted">{tr(`目标 ${target}`, `Target ${target}`)}</span>}
                  {mine && <span className="d-tag ink">{tr("本机发起", "From this machine")}</span>}
                </div>
                <div className="d-proposal-meta">
                  <span>{tr(`已签署 ${proposal.collectedSigners.length}/${proposal.requiredSigners.length}`, `Signed ${proposal.collectedSigners.length}/${proposal.requiredSigners.length}`)}</span>
                  {proposal.missingSigners.length > 0 && (
                    <span>{tr(`缺少：${missingNames.join("、")}`, `Missing: ${missingNames.join(", ")}`)}</span>
                  )}
                  {proposal.targetAccepted ? (
                    <span>{tr("目标已接受", "Target accepted")}</span>
                  ) : proposal.kind !== "rename" ? (
                    <span>{tr("目标尚未接受", "Target has not accepted yet")}</span>
                  ) : null}
                  {proposal.expiresMs !== null && <span>{tr(`过期 ${formatMoment(proposal.expiresMs)}`, `Expires ${formatMoment(proposal.expiresMs)}`)}</span>}
                  {proposal.blockedReason !== null && <span>{tr(`受阻：${proposal.blockedReason}`, `Blocked: ${proposal.blockedReason}`)}</span>}
                </div>
              </div>
              <div className="d-token-actions">
                {proposal.needsMyAcceptance && (
                  <button type="button" className="d-btn primary" data-lf-proposal-accept={proposal.proposalId} disabled={busy !== null} onClick={() => proposalAction("accept", proposal)}>
                    {tr("接受", "Accept")}
                  </button>
                )}
                {proposal.needsMySignature && proposal.signable && (
                  <button type="button" className="d-btn primary" data-lf-proposal-sign={proposal.proposalId} disabled={busy !== null} onClick={() => proposalAction("sign", proposal)}>
                    {tr("共同签署", "Co-sign")}
                  </button>
                )}
                {proposal.needsMyAcceptance && (
                  <button type="button" className="d-btn" data-lf-proposal-decline={proposal.proposalId} disabled={busy !== null} onClick={() => proposalAction("decline", proposal)}>
                    {tr("拒绝", "Decline")}
                  </button>
                )}
                {mine && (
                  <button type="button" className="d-mini" data-lf-proposal-withdraw={proposal.proposalId} disabled={busy !== null} onClick={() => proposalAction("withdraw", proposal)}>
                    {tr("撤回", "Withdraw")}
                  </button>
                )}
              </div>
            </div>
          );
        })}
        <div className="d-access-row">
          <button type="button" className="d-btn" onClick={() => go("group")}>
            {tr("返回群组面板", "Back to group panel")}
          </button>
          <button type="button" className="d-mini" onClick={() => setProposalsTick((value) => value + 1)}>
            {tr("重新读取", "Reload")}
          </button>
          <button type="button" className="d-mini" data-lf-proposals-open-recovery="true" onClick={() => go("recovery")}>
            {tr("恢复", "Recovery")}
          </button>
        </div>
      </>
    );
  };

  const recoveryView = () => {
    const read = recoveryRead;
    const view = read !== null && read.kind === "ok" ? read.value : null;
    const err = read !== null && read.kind !== "ok" ? dFailureText(read) : null;
    const pending = view?.pending ?? null;
    const pendingNeedsMe = pending !== null && pending.needsMyAcceptance;
    return (
      <>
        <p className="d-muted">
          {tr(
            "锚点恢复用于管理员冲突、管理员机器丢失等无法用常规共同签署解决的情况：导出恢复头，在离线锚点机签名，再导入已签名的恢复内容；需要时由各机器接受。导入并应用恢复会重置群组成员与管理员、重新接纳此前被移除的机器，并轮换恢复锚点；现有群组令牌需要重新签发。锚点私钥从不进入页面。",
            "Anchor recovery is for admin conflicts, lost admin machines and other cases that regular co-signing cannot resolve: export the recovery head, sign it on the offline Anchor machine, then import the signed recovery; machines accept it when needed. Importing and applying recovery resets group members and admins, re-admits previously removed machines, and rotates the recovery anchor; existing fleet tokens must be reissued. The Anchor private key never enters the page."
          )}
        </p>
        {err !== null && (
          <div className="d-fleet-error" role="alert" data-lf-recovery-error="true">
            <b>{tr("恢复状态读取失败：", "Could not read recovery status: ")}</b>
            {err}
            <button type="button" className="d-mini" onClick={() => setRecoveryTick((value) => value + 1)}>
              {tr("重试", "Retry")}
            </button>
          </div>
        )}
        {read === null && <p className="d-muted" role="status">{tr("正在读取恢复状态…", "Reading recovery status…")}</p>}
        {view !== null && (
          <div className="d-recovery-facts" data-lf-recovery-facts="true">
            <div className="d-kv">
              <span>{tr("是否需要恢复", "Recovery needed")}</span>
              <b data-lf-recovery-needed={view.needed ? "true" : "false"}>
                {view.needed
                  ? tr(`需要 · ${recoveryReasonWord(view.reason)}`, `Needed · ${recoveryReasonWord(view.reason)}`)
                  : tr("不需要", "Not needed")}
              </b>
            </div>
            <div className="d-kv">
              <span>{tr("恢复锚点", "Recovery Anchor")}</span>
              <code>{view.anchor.configured ? view.anchor.fingerprint ?? tr("已配置", "Configured") : tr("未配置", "Not configured")}</code>
            </div>
            <div className="d-kv">
              <span>{tr("当前恢复头", "Current recovery head")}</span>
              <code>
                {view.head !== null
                  ? tr(
                      `${view.head.fenceId?.slice(0, 12) ?? "—"} · 世代 ${view.head.generation ?? "—"} · 令牌世代 ${view.head.epoch ?? "—"}`,
                      `${view.head.fenceId?.slice(0, 12) ?? "—"} · generation ${view.head.generation ?? "—"} · token epoch ${view.head.epoch ?? "—"}`
                    )
                  : "—"}
              </code>
            </div>
            {pending !== null && (
              <div className="d-kv">
                <span>{tr("待接受恢复", "Pending recovery acceptance")}</span>
                <code>{pending.fenceId.slice(0, 12)}</code>
                <span className="d-muted">
                  {pendingNeedsMe
                    ? tr("等待这台机器接受", "Waiting for this machine to accept")
                    : tr(
                        `等待：${pending.missingAcceptance.map((entry) => entry.name || entry.id.slice(0, 10)).join("、") || "其他机器"}`,
                        `Waiting for: ${pending.missingAcceptance.map((entry) => entry.name || entry.id.slice(0, 10)).join(", ") || "other machines"}`
                      )}
                </span>
                {pendingNeedsMe && (
                  <button type="button" className="d-btn primary" data-lf-recovery-accept="true" disabled={busy !== null} onClick={() => void doAcceptRecovery(pending.fenceId)}>
                    {busy === "recovery-accept" ? tr("正在接受…", "Accepting…") : tr("接受恢复", "Accept recovery")}
                  </button>
                )}
              </div>
            )}
            {view.lastRecovery !== null && (
              <div className="d-kv">
                <span>{tr("上次恢复", "Last recovery")}</span>
                <span className="d-muted">
                  {view.lastRecovery.finalizedMs !== null ? formatMoment(view.lastRecovery.finalizedMs) : "—"}
                  {view.lastRecovery.epoch !== null ? tr(` · 令牌世代 ${view.lastRecovery.epoch}`, ` · token epoch ${view.lastRecovery.epoch}`) : ""}
                </span>
              </div>
            )}
          </div>
        )}
        <div className="d-recovery-blocks">
          <div className="d-policy-block">
            <div className="d-policy-block-head">
              <b>{tr("1 · 导出恢复头", "1 · Export recovery head")}</b>
              <span className="d-muted">{tr("交给离线锚点机", "Give to the offline Anchor machine")}</span>
            </div>
            <button type="button" className="d-btn" data-lf-recovery-export="true" disabled={busy !== null} onClick={() => void doExport()}>
              {busy === "recovery-export" ? tr("正在导出…", "Exporting…") : tr("导出恢复头", "Export recovery head")}
            </button>
            {recoveryExport !== null && (
              <div className="d-recovery-blob" data-lf-recovery-blob="true">
                <code>{recoveryExport.blob}</code>
                <button type="button" className="d-mini" data-lf-recovery-copy="true" onClick={() => void copy("recovery", recoveryExport.blob)}>
                  {copied === "recovery" ? tr("已复制", "Copied") : tr("复制恢复头", "Copy recovery head")}
                </button>
              </div>
            )}
            <p className="d-muted d-group-hint">
              {tr("在离线锚点机：", "On the offline Anchor machine: ")}
              <code>summrise-device hostless-genesis anchor-head</code>
              {" → "}
              <code>anchor-sign</code>
              {" → "}
              <code>anchor-verify --import-out</code>
              {tr("；签名后把输出内容粘贴到下方。", "; after signing, paste the output below.")}
            </p>
          </div>
          <div className="d-policy-block">
            <div className="d-policy-block-head">
              <b>{tr("2 · 导入已签名的恢复内容", "2 · Import signed recovery")}</b>
              <span className="d-muted">{tr("只接受锚点签名的恢复", "Only Anchor-signed recovery is accepted")}</span>
            </div>
            <textarea
              className="d-recovery-input"
              data-lf-recovery-input="true"
              value={recoveryInput}
              rows={4}
              spellCheck={false}
              placeholder={tr("粘贴 anchor-sign / anchor-verify 输出的 JSON 或 base64url blob", "Paste the JSON or base64url blob output by anchor-sign / anchor-verify")}
              onChange={(event) => {
                setRecoveryInput(event.target.value);
                setRecoveryConfirm(false);
              }}
              disabled={busy !== null}
            />
            <div className="d-access-row">
              <button
                type="button"
                className="d-btn primary"
                data-lf-recovery-import-submit="true"
                disabled={busy !== null || recoveryInput.trim() === ""}
                onClick={() => setRecoveryConfirm(true)}
              >
                {busy === "recovery-import" ? tr("正在导入…", "Importing…") : tr("导入恢复", "Import recovery")}
              </button>
              <button type="button" className="d-mini" onClick={() => setRecoveryTick((value) => value + 1)}>
                {tr("重新读取", "Reload")}
              </button>
            </div>
            {recoveryConfirm && busy === null && (
              <div className="d-machine-confirm" role="status" aria-live="polite" data-lf-recovery-confirm="true">
                <p className="d-machine-warn" data-lf-recovery-confirm-warning="true">
                  {tr(
                    "将导入并应用这份已签名的恢复：重置群组成员与管理员、重新接纳此前被移除的机器，并轮换恢复锚点；现有群组令牌需要重新签发。此操作不能通过常规管理员流程撤回。",
                    "Importing and applying this signed recovery resets group members and admins, re-admits previously removed machines, and rotates the recovery anchor; existing fleet tokens must be reissued. It cannot be undone through normal admin flows."
                  )}
                </p>
                <div className="d-machine-actions">
                  <button
                    type="button"
                    className="d-btn danger"
                    data-lf-recovery-import-confirm="true"
                    onClick={() => {
                      setRecoveryConfirm(false);
                      void doImport();
                    }}
                  >
                    {tr("确认导入并应用恢复", "Import and apply recovery")}
                  </button>
                  <button
                    type="button"
                    className="d-btn"
                    data-lf-recovery-import-cancel="true"
                    autoFocus
                    onClick={() => setRecoveryConfirm(false)}
                  >
                    {tr("取消", "Cancel")}
                  </button>
                </div>
              </div>
            )}
            {recoveryResult !== null && <p className="d-access-note">{recoveryResult}</p>}
          </div>
        </div>
        <div className="d-access-row">
          <button type="button" className="d-btn" onClick={() => go("group")}>
            {tr("返回群组面板", "Back to group panel")}
          </button>
          <span className="d-muted">{tr("恢复会推进令牌世代时，现有舰队令牌需要重新签发。", "When recovery advances the token epoch, existing fleet tokens must be reissued.")}</span>
        </div>
      </>
    );
  };

  const promoteView = () => {
    const promotable = members.filter((member) => member.role !== "admin" && member.id !== thisId);
    return (
      <>
        <p className="d-muted">{tr("把一位成员提升为管理员。提升需要目标机器接受并由其他管理员共同签署后生效；生效前角色不变。", "Promote a member to admin. The promotion needs the target machine to accept and other admins to co-sign before it applies; the role does not change until then.")}</p>
        {!isAdmin && (
          <div className="d-access-gate" data-lf-gated-note="true">
            {tr("只有管理员可以提升成员。若要让这台机器成为管理员，请让管理员发起提升，然后到“配对管理员”输入一次性配对码。", "Only admins can promote members. To make this machine an admin, ask an admin to start the promotion, then enter the one-time pairing code under “Pair admin”.")}
          </div>
        )}
        {isAdmin && (
          <>
            {promotable.length === 0 && <p className="d-muted">{tr("当前没有可提升的成员。", "No members available to promote.")}</p>}
            <div className="d-group-member-choices">
              {promotable.map((member) => (
                <label key={member.id} className={"d-radio" + (selectedPromote === member.id ? " on" : "")} data-lf-promote-target={member.id}>
                  <input type="radio" name="promote-target" checked={selectedPromote === member.id} onChange={() => setSelectedPromote(member.id)} />
                  <span>
                    <b>{member.name || member.id.slice(0, 12)}</b>
                    <em>{roleOf(member.role)} · {member.id.slice(0, 16)}</em>
                  </span>
                </label>
              ))}
            </div>
            <div className="d-access-row">
              <button type="button" className="d-btn primary" data-lf-promote-submit="true" disabled={busy !== null || selectedPromote === ""} onClick={() => submitPromote(false)}>
                {busy === "promote" ? tr("提交中…", "Submitting…") : tr("发起管理员提升", "Start admin promotion")}
              </button>
              <button type="button" className="d-btn" data-lf-promote-pair="true" disabled={busy !== null || selectedPromote === ""} onClick={() => submitPromote(true)}>
                {tr("同时生成配对码", "Also generate pairing code")}
              </button>
              <button type="button" className="d-btn" onClick={() => go("group")}>
                {tr("返回", "Back")}
              </button>
            </div>
          </>
        )}
        {!isAdmin && (
          <div className="d-access-row">
            <button type="button" className="d-btn" onClick={() => go("pair")}>
              {tr("配对管理员", "Pair admin")}
            </button>
            <button type="button" className="d-btn" onClick={() => go("group")}>
              {tr("返回", "Back")}
            </button>
          </div>
        )}
      </>
    );
  };

  const pairView = () => (
    <>
      <p className="d-muted">
        {tr(
          "输入管理员给出的一次性配对码。配对码只用于找到提升请求，本身不授予管理员权限；这台机器还需接受提升，并在其他管理员签署发布后才会成为管理员。",
          "Enter the one-time pairing code from an admin. The code only finds the promotion request and does not grant admin by itself; this machine must also accept the promotion and becomes admin only after other admins sign and publish."
        )}
      </p>
      {isAdmin && <p className="d-muted" data-lf-pair-already-admin="true">{tr("这台机器已经是群组管理员。", "This machine is already a group admin.")}</p>}
      {pairResult !== null && (
        <div className="d-access-note" role="status" data-lf-pair-result="true">
          {pairResult}
        </div>
      )}
      <form
        className="d-group-form"
        onSubmit={(event) => {
          event.preventDefault();
          submitPair();
        }}
      >
        <label>
          <span>{tr("配对码", "Pairing code")}</span>
          <input data-lf-pair-code-input="true" value={pairCode} autoComplete="off" spellCheck={false} placeholder={tr("管理员给出的一次性配对码", "One-time pairing code from an admin")} onChange={(event) => setPairCode(event.target.value)} disabled={busy !== null} />
        </label>
        <div className="d-access-row">
          <button type="submit" className="d-btn primary" data-lf-pair-redeem="true" disabled={busy !== null || pairCode.trim() === ""}>
            {busy === "pair" ? tr("正在接受…", "Accepting…") : tr("接受配对码", "Redeem pairing code")}
          </button>
          <button type="button" className="d-btn" onClick={() => go("group")}>
            {tr("返回群组面板", "Back to group panel")}
          </button>
          <button type="button" className="d-mini" onClick={() => go("proposals")}>
            {tr("查看待处理变更", "View pending changes")}
          </button>
        </div>
      </form>
    </>
  );

  const removeView = () => {
    const removable = members.filter((member) => member.id !== thisId);
    return (
      <>
        <p className="d-muted">
          {tr(
            "把一台机器移出群组。移除成员会吊销其范围内令牌；移除管理员属于管理员变更，需要其他管理员共同签署，并在生效时推进令牌世代、使现有舰队令牌失效。被移除机器保留本机数据，重新加入需要新邀请。",
            "Remove a machine from the group. Removing a member revokes the tokens in its scope; removing an admin is an admin change that needs other admins to co-sign, and when it applies it advances the token epoch and invalidates existing fleet tokens. The removed machine keeps its local data and needs a new invite to rejoin."
          )}
        </p>
        {!isAdmin && (
          <div className="d-access-gate" data-lf-gated-note="true">
            {tr("只有管理员可以移除机器。成员可以离开群组；如需移除自己，请使用“离开群组”。", "Only admins can remove machines. Members can leave the group; to remove this machine, use “Leave group”.")}
          </div>
        )}
        {isAdmin && (
          <>
            {removable.length === 0 && <p className="d-muted">{tr("当前没有其他机器可移除。", "No other machines to remove.")}</p>}
            <div className="d-group-member-choices">
              {removable.map((member) => (
                <label key={member.id} className={"d-radio" + (selectedRemove === member.id ? " on" : "")} data-lf-remove-target={member.id}>
                  <input type="radio" name="remove-target" checked={selectedRemove === member.id} onChange={() => setSelectedRemove(member.id)} />
                  <span>
                    <b>{member.name || member.id.slice(0, 12)}</b>
                    <em>{roleOf(member.role)} · {member.id.slice(0, 16)}</em>
                  </span>
                </label>
              ))}
            </div>
            <div className="d-access-row">
              <button type="button" className="d-btn danger" data-lf-remove-submit="true" disabled={busy !== null || selectedRemove === ""} onClick={() => submitRemove()}>
                {busy === "remove" ? tr("正在移除…", "Removing…") : tr("移除所选机器", "Remove selected machine")}
              </button>
              <button type="button" className="d-btn" onClick={() => go("group")}>
                {tr("返回", "Back")}
              </button>
            </div>
          </>
        )}
        {!isAdmin && (
          <div className="d-access-row">
            <button type="button" className="d-btn" onClick={() => go("leave")}>
              {tr("离开群组", "Leave group")}
            </button>
            <button type="button" className="d-btn" onClick={() => go("group")}>
              {tr("返回", "Back")}
            </button>
          </div>
        )}
      </>
    );
  };

  const renameView = () => (
    <>
      <p className="d-muted">{tr("重命名只改变显示名称，不改变群组 ID、成员、令牌或锚点。群组名称对所有成员可见。", "Renaming changes only the display name; it does not change the group ID, members, tokens or Anchor. The group name is visible to all members.")}</p>
      <form
        className="d-group-form"
        onSubmit={(event) => {
          event.preventDefault();
          submitRename();
        }}
      >
        <label>
          <span>{tr("新的群组名称", "New group name")}</span>
          <input data-lf-rename-input="true" value={renameTo} maxLength={64} onChange={(event) => setRenameTo(event.target.value)} disabled={busy !== null} />
        </label>
        <div className="d-access-row">
          <button type="submit" className="d-btn primary" data-lf-rename-submit="true" disabled={busy !== null || renameTo.trim() === ""}>
            {busy === "rename" ? tr("正在保存…", "Saving…") : tr("保存名称", "Save name")}
          </button>
          <button type="button" className="d-btn" onClick={() => go("group")}>
            {tr("返回群组面板", "Back to group panel")}
          </button>
        </div>
      </form>
    </>
  );

  const leaveView = () => {
    const soleAdmin = isAdmin && status?.admins.length === 1;
    return (
      <>
        <h3>{tr(`离开群组${groupName !== null ? ` “${groupName}”` : ""}？`, `Leave group${groupName !== null ? ` “${groupName}”` : ""}?`)}</h3>
        {isAdmin ? (
          <>
            <p className="d-muted">
              {tr(
                "管理员离开属于管理员变更，需要其他管理员共同签署。在变更生效前，这台机器仍留在群组中；生效后本机回到仅本机状态，本机数据保留，令牌世代推进，现有舰队令牌需要重新签发。",
                "An admin leaving is an admin change that needs other admins to co-sign. This machine stays in the group until the change applies; after that it returns to local-only, local data is kept, the token epoch advances, and existing fleet tokens must be reissued."
              )}
            </p>
            {soleAdmin && (
              <div className="d-access-warn" role="alert" data-lf-sole-admin-warning="true">
                <b>{tr("这台机器是唯一管理员。", "This machine is the only admin.")}</b>
                {tr(" 请先提升另一位管理员，或使用离线锚点恢复群组，否则设备会以 ", " Promote another admin first, or recover the group with the offline Anchor; otherwise the device refuses with ")}
                <code>sole_admin_anchor_required</code>
                {tr(" 拒绝。", ".")}
              </div>
            )}
          </>
        ) : (
          <p className="d-muted">
            {tr("离开后这台机器回到仅本机状态：本机数据、会话与文件保留；Fleet 页面消失，群组 AI 令牌不再能访问它。", "After leaving, this machine returns to local-only: local data, sessions and files are kept; the Fleet pages disappear and group AI tokens can no longer reach it.")}
          </p>
        )}
        {leftPending && (
          <div className="d-access-warn" role="status" data-lf-leave-pending="true">
            {tr("离开正在等待共同签署：在变更生效前，这台机器仍留在群组中，成员继续看到当前状态。", "Leave is awaiting co-signatures: this machine stays in the group until the change applies, and members keep seeing the current state.")}
          </div>
        )}
        <div className="d-access-row">
          <button type="button" className="d-btn danger" data-lf-leave-confirm="true" disabled={busy !== null} onClick={() => void submitLeave()}>
            {busy === "leave" ? tr("正在离开…", "Leaving…") : tr("确认离开群组", "Confirm leave group")}
          </button>
          <button type="button" className="d-btn" onClick={() => go("group")}>
            {tr("取消", "Cancel")}
          </button>
          {leftPending && (
            <button type="button" className="d-mini" onClick={() => go("proposals")}>
              {tr("查看待处理变更", "View pending changes")}
            </button>
          )}
        </div>
      </>
    );
  };

  const content = (): React.ReactNode => {
    switch (sub) {
      case "create":
        return createView();
      case "join":
        return joinView();
      case "add":
        return addView();
      case "proposals":
        return proposalsView();
      case "recovery":
        return recoveryView();
      case "promote":
        return promoteView();
      case "pair":
        return pairView();
      case "remove":
        return removeView();
      case "rename":
        return renameView();
      case "leave":
        return leaveView();
      case "group":
      default:
        return groupFactsView();
    }
  };

  return (
    <div
      className="d-sheet-backdrop"
      data-lf-group-modal="true"
      role="presentation"
      onClick={(event) => {
        if (event.target === event.currentTarget) props.onClose();
      }}
    >
      <div
        ref={dialogRef}
        className="d-sheet d-group-sheet"
        role="dialog"
        aria-modal="true"
        aria-label={groupName !== null && sub === "group" ? tr(`群组 “${groupName}”`, `Group “${groupName}”`) : titles[sub]}
        onKeyDown={onDialogKeyDown}
      >
        <div className="d-sheet-head">
          <div className="d-sheet-title">
            <span>{groupName !== null && sub === "group" ? tr(`群组 · ${groupName}`, `Group · ${groupName}`) : titles[sub]}</span>
            {joined && <span className="tag">{roleOf(status?.role ?? "member")}</span>}
          </div>
          <button type="button" className="d-sheet-close" data-lf-group-close="true" aria-label={tr("关闭群组面板", "Close group panel")} onClick={props.onClose}>
            ×
          </button>
        </div>
        <div className="d-sheet-body">
          <div className="d-group-panel" data-lf-group-panel="true" data-lf-panel-view={sub}>
            {error !== null && (
              <div className="d-access-error" role="alert" data-lf-group-error="true">
                {error}
              </div>
            )}
            {notice !== null && (
              <div className="d-access-note" role="status" data-lf-group-notice="true">
                {notice}
              </div>
            )}
            {busy !== null && (
              <p className="sr-only" role="status">
                {tr("正在处理…", "Working…")}
              </p>
            )}
            {content()}
          </div>
        </div>
        <div className="d-sheet-foot">
          <button type="button" className="d-btn" ref={closeRef} data-lf-group-foot-close="true" onClick={props.onClose}>
            {tr("关闭", "Close")}
          </button>
        </div>
      </div>
    </div>
  );
}

export default DGroupPanel;
