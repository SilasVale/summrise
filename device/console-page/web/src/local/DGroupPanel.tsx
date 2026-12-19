/**
 * Group panel in the Option D Chinese voice: group facts, invites, pending admin changes,
 * recovery, promote/remove/rename/leave and the create/join flows. Hostless semantics are the
 * same as `LocalGroupPanel` (legacy retained); this component only changes the surface — white D
 * sheet, ink functional actions, orange reserved for warnings/confirmation, Inter + Noto SC,
 * coherent Chinese copy. Every read is bounded on open and every write names what it changes;
 * nothing polls.
 */
import { useEffect, useRef, useState } from "react";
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

const TITLES: Record<PanelView, string> = {
  group: "群组面板",
  create: "创建群组",
  join: "加入群组",
  mcp: "接入与策略",
  add: "邀请机器",
  promote: "提升成员",
  pair: "配对管理员",
  rename: "重命名群组",
  remove: "移除机器",
  proposals: "待处理变更",
  recovery: "恢复",
  leave: "离开群组"
};

function roleOf(role: string): string {
  return D_ROLE[role] ?? role;
}

function inviteStateWord(state: string): string {
  switch (state) {
    case "live":
    case "active":
    case "open":
      return "有效";
    case "used":
    case "redeemed":
      return "已使用";
    case "expired":
      return "已过期";
    case "revoked":
    case "closed":
      return "已撤销";
    default:
      return state !== "" ? state : "—";
  }
}

function proposalStateWord(proposal: HostlessProposal): string {
  if (proposal.state === "applied" || proposal.state === "published") return "已生效";
  if (proposal.state === "pending") return "等待签署";
  if (proposal.state === "accepted") return "已接受";
  if (proposal.state === "rejected" || proposal.state === "declined") return "已拒绝";
  return proposal.state !== "" ? proposal.state : "—";
}

function recoveryReasonWord(reason: string | null): string {
  switch (reason) {
    case "admin_conflict":
      return "两位管理员的有效变更发生冲突";
    case "anchor_reset":
    case "recovery":
      return "管理员使用锚点发起的恢复";
    case "lost_admin":
      return "管理员机器丢失，需要恢复管理员集合";
    case "rejoin":
      return "重新加入群组";
    case null:
    case "":
      return "未说明原因";
    default:
      return "群组要求恢复（" + reason + "）";
  }
}

export function DGroupPanel(props: DGroupPanelProps) {
  const { status, fetchFn, groupView } = props;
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
  const [copied, setCopied] = useState<string | null>(null);
  const alive = useRef(true);
  const closeRef = useRef<HTMLButtonElement | null>(null);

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
      if (alive.current) setError("操作未完成；请重新读取状态后重试。");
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
        setError("请填写群组名称。");
        return;
      }
      if (!isAnchorPubkey(trimmedAnchor)) {
        setError("恢复锚点公钥必须是 64 位十六进制字符串（离线生成，只填公钥）。");
        return;
      }
      const result = await createGroup({ name: trimmedName, anchorPubkey: trimmedAnchor }, fetchFn);
      if (!alive.current) return;
      if (result.kind !== "ok") {
        setError(dFailureText(result) || "创建群组失败，未更改任何状态。");
        return;
      }
      setAnchorKey("");
      setNotice(`群组“${trimmedName}”已创建，这台机器是第一位管理员。`);
      const ok = await refresh();
      if (!ok) {
        setError("群组已创建，但未能重新读取群组状态；请重试。");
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
            ? "请粘贴管理员发来的邀请链接或邀请码。"
            : "这不是有效的邀请链接或邀请码；请粘贴管理员发来的完整邀请。"
        );
        return;
      }
      const result = await joinGroup(parsed, fetchFn);
      if (!alive.current) return;
      if (result.kind !== "ok") {
        setError(dFailureText(result) || "加入群组失败，未更改任何状态。");
        return;
      }
      const body = result.value !== null && typeof result.value === "object" ? (result.value as { joined?: unknown; state?: unknown }) : {};
      const pending = body.joined === false || body.state === "pending" || body.state === "pending_acceptance" || body.state === "awaiting_acceptance" || body.state === "joining";
      const ok = await refresh();
      if (!ok) {
        setError("加入请求已发送，但未能重新读取群组状态；请重试。");
        return;
      }
      if (pending) {
        setJoinPending(true);
        setNotice("加入请求已发送：等待群组接受这台机器；确认后页面会显示群组。");
        return;
      }
      setJoinPending(false);
      setInviteInput("");
      setNotice(`已加入群组${groupName !== null ? `“${groupName}”` : ""}。`);
      props.onJoined?.();
    });

  const submitSync = () =>
    void run("sync", async () => {
      const result = await syncGroup(1500, fetchFn);
      if (!alive.current) return;
      if (result.kind !== "ok") {
        setError(dFailureText(result) || "同步失败，未更改状态。");
        return;
      }
      const value = result.value;
      const reachable = value.sync.reachablePeers ?? value.peers.filter((peer) => peer.reachable).length;
      const total = value.sync.totalPeers ?? value.peers.length;
      const failed = value.peers.filter((peer) => !peer.reachable);
      setNotice(`同步完成：${total} 台机器中 ${reachable} 台可达${failed.length > 0 ? `；不可达：${failed.map((peer) => peer.name || peer.id.slice(0, 10)).join("、")}` : ""}。`);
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
        setError(dFailureText(result) || "无法发起管理员提升，未更改状态。");
        return;
      }
      const value = result.value !== null && typeof result.value === "object" ? (result.value as Record<string, unknown>) : {};
      const code = typeof value.pairing_code === "string" ? value.pairing_code : null;
      const applied = value.applied === true || value.state === "applied" || value.state === "published";
      setNotice(
        applied
          ? `已提升 ${target.name} 为管理员；群组状态会在合并后更新。`
          : `已为 ${target.name} 发起管理员提升：目标机器需接受，其他管理员需共同签署后才生效${code !== null ? `；配对码 ${code} 只用于找到请求，不等于管理员权限` : ""}。`
      );
      await refresh();
    });
  };

  const submitPair = () =>
    void run("pair", async () => {
      const code = pairCode.trim();
      if (code === "") {
        setError("请输入管理员给出的一次性配对码。");
        return;
      }
      const result = await redeemPairingCode(code, fetchFn);
      if (!alive.current) return;
      if (result.kind !== "ok") {
        setError(dFailureText(result) || "配对码未被接受，未更改状态。");
        return;
      }
      const value = result.value !== null && typeof result.value === "object" ? (result.value as Record<string, unknown>) : {};
      const applied = value.applied === true || value.state === "applied" || value.state === "published";
      setPairCode("");
      setPairResult(
        applied
          ? "配对码已被接受，设备已应用提升；群组状态会在合并后更新。"
          : "配对码已被接受：本机的接受已记录；在其他管理员签署并发布之前，本机还不是管理员。配对码本身不授予管理员权限。"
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
        setError(dFailureText(result) || "无法移除该机器，未更改状态。");
        return;
      }
      const value = result.value !== null && typeof result.value === "object" ? (result.value as Record<string, unknown>) : {};
      const kind = typeof value.kind === "string" ? value.kind : target.role === "admin" ? "admin" : "member";
      const applied = value.applied === true || value.state === "applied" || value.state === "published";
      setSelectedRemove("");
      setNotice(
        kind === "admin" && !applied
          ? `已发起移除管理员 ${target.name}：等待其他管理员共同签署；生效时令牌世代会推进，现有舰队令牌需重新签发。`
          : `已移除 ${target.name}：本机数据保留，重新加入需要管理员的新邀请${kind === "admin" ? "；令牌世代将推进，现有舰队令牌需重新签发" : ""}。`
      );
      await refresh();
    });
  };

  const submitRename = () =>
    void run("rename", async () => {
      const nextName = renameTo.trim();
      if (nextName === "") {
        setError("请填写新的群组名称。");
        return;
      }
      const result = await renameGroup(nextName, fetchFn);
      if (!alive.current) return;
      if (result.kind !== "ok") {
        setError(dFailureText(result) || "重命名失败，未更改状态。");
        return;
      }
      setNotice(`群组已重命名为“${nextName}”。`);
      await refresh();
    });

  const submitLeave = () =>
    void run("leave", async () => {
      const result = await leaveGroupAction(fetchFn);
      if (!alive.current) return;
      if (result.kind !== "ok") {
        setError(dFailureText(result) || "离开群组失败，未更改状态。");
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
        setNotice(`已离开群组${groupName !== null ? `“${groupName}”` : ""}；本机数据保留。`);
        const ok = await refresh();
        if (!ok) {
          setError("离开已生效，但未能重新读取群组状态；请重试。");
          return;
        }
        props.onLeft?.();
        return;
      }
      setLeftPending(true);
      setNotice("管理员离开需要其他管理员共同签署；在变更生效前，这台机器仍留在群组中。");
      await refresh();
    });

  // ── Invites ────────────────────────────────────────────────────────────────────────────────
  const submitInvite = () =>
    void run("invite", async () => {
      const expiresInS = Number(inviteExpiry);
      const result = await createInvite({ expiresInS: Number.isFinite(expiresInS) && expiresInS > 0 ? expiresInS : 600 }, fetchFn);
      if (!alive.current) return;
      if (result.kind !== "ok") {
        setError(dFailureText(result) || "无法创建邀请，未更改状态。");
        return;
      }
      const created = inviteFromAction(result.value);
      setCreatedInvite(created);
      setNotice(created !== null ? "邀请已创建；把邀请链接或邀请码交给要加入的机器。" : "邀请已创建。");
      setInvitesTick((value) => value + 1);
      void props.onChanged?.();
    });

  const doRevokeInvite = (inviteId: string) =>
    void run("revoke-invite", async () => {
      const revoked = await revokeInvite(inviteId, fetchFn);
      if (!alive.current) return;
      if (revoked.kind !== "ok") {
        setError(dFailureText(revoked) || "撤销邀请失败，未更改状态。");
        return;
      }
      setNotice("邀请已撤销；该邀请码不能再用。");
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
        setError(dFailureText(result) || "变更操作未完成，未更改状态。");
        return;
      }
      setNotice(
        action === "accept"
          ? "已接受该变更；等待其余管理员签署后生效。"
          : action === "decline"
            ? "已拒绝该变更。"
            : action === "sign"
              ? "已签署该变更；达到所需签署数后生效。"
              : "已撤回该变更。"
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
        setError(dFailureText(result) || "无法导出恢复头，未更改状态。");
        return;
      }
      setRecoveryExport(result.value);
      setNotice("恢复头已导出：把它交给离线锚点机签名，再把签名后的内容导入。");
    });

  const doImport = () =>
    void run("recovery-import", async () => {
      if (recoveryInput.trim() === "") {
        setError("请粘贴已签名的恢复内容（anchor-sign 输出的 JSON 或 base64url blob）。");
        return;
      }
      const result = await importRecovery(recoveryInput, fetchFn);
      if (!alive.current) return;
      if (result.kind !== "ok") {
        setError(dFailureText(result) || "恢复内容未被接受，未更改状态。");
        return;
      }
      const value = result.value;
      const waiting = value.needsAcceptanceFrom.map((entry) => entry.name || entry.id.slice(0, 10)).join("、");
      setNotice(
        value.applied
          ? `恢复已生效${value.fenceId !== null ? `（fence ${value.fenceId.slice(0, 12)}）` : ""}。`
          : `恢复已导入：${waiting !== "" ? `等待 ${waiting} 接受` : "等待其他机器接受"}后生效。`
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
        setError(dFailureText(result) || "接受恢复失败，未更改状态。");
        return;
      }
      setNotice(result.value.applied ? "已接受恢复，变更已生效。" : "已接受恢复；等待其他机器接受后生效。");
      setRecoveryTick((value) => value + 1);
      await refresh();
    });

  // ── Render helpers ─────────────────────────────────────────────────────────────────────────
  const localStateView = () => (
    <>
      {removed && (
        <>
          <h3>这台机器已被移出群组{groupName !== null ? ` “${groupName}”` : ""}</h3>
          <p className="d-muted">本机数据保留，机器标签页仍可正常使用；重新加入需要管理员的新邀请。</p>
        </>
      )}
      {left && (
        <>
          <h3>已离开群组{groupName !== null ? ` “${groupName}”` : ""}</h3>
          <p className="d-muted">本机数据保留。可以重新创建群组，或用新邀请重新加入。</p>
        </>
      )}
      {legacyPending && (
        <>
          <h3>本机仍有旧版 host 群组</h3>
          <p className="d-muted">这台机器曾在 2.2.0 host 群组中。旧 host 权威已退役或正在迁移；迁移完成后请用新邀请加入 hostless 群组。</p>
        </>
      )}
      {!removed && !left && !legacyPending && (
        <>
          <h3>这台机器还没有加入群组</h3>
          <p className="d-muted">仅使用本机时，Terminal、Files、Runs 与本机 /mcp 都可正常使用。创建群组可让多台机器共享只读观察与群组审计；加入群组需要管理员发来的邀请。</p>
        </>
      )}
      <div className="d-access-row">
        <button type="button" className="d-btn primary" data-lf-panel-join="true" onClick={() => go("join")}>
          加入群组
        </button>
        <button type="button" className="d-btn" data-lf-panel-create="true" onClick={() => go("create")}>
          创建群组
        </button>
        {(removed || left) && (
          <button type="button" className="d-mini" data-lf-panel-recovery="true" onClick={() => go("recovery")}>
            恢复
          </button>
        )}
      </div>
    </>
  );

  const groupFactsView = () => {
    if (status === null) {
      return props.readFailed ? (
        <>
          <div className="d-access-error" role="alert" data-lf-status-error="true">
            无法读取本机群组状态：{props.readReason ?? "无应答"}。本机机器标签页仍可使用。
            <button type="button" className="d-mini" onClick={props.onRetryStatus}>
              重试
            </button>
          </div>
        </>
      ) : (
        <p className="d-muted" role="status">正在读取群组状态…</p>
      );
    }
    if (!joined) return localStateView();
    return (
      <>
        {adminConflict !== null && (
          <div className="d-fleet-warn" role="alert" data-lf-panel-conflict="true">
            <b>管理员变更冲突：</b>两项有效变更冲突，群组保持上一状态；只有锚点签名的恢复可以解除。
            <button type="button" className="d-mini" onClick={() => go("recovery")}>
              打开恢复
            </button>
          </div>
        )}
        {recoveryNeeded && adminConflict === null && (
          <div className="d-fleet-warn" role="alert" data-lf-panel-recovery-needed="true">
            <b>群组需要恢复：</b>请使用离线锚点密钥签署恢复。
            <button type="button" className="d-mini" onClick={() => go("recovery")}>
              打开恢复
            </button>
          </div>
        )}
        {pendingProposals + pendingAcceptance.length > 0 && (
          <div className="d-fleet-note" role="status" data-lf-panel-pending="true">
            <b>待处理变更：</b>
            {pendingProposals} 项提案等待共同签署，{pendingAcceptance.length} 项等待这台机器接受。
            <button type="button" className="d-mini" onClick={() => go("proposals")}>
              查看待处理变更
            </button>
          </div>
        )}
        <div className="d-group-facts" data-lf-group-facts="true">
          <div>
            <span>群组名称</span>
            <b data-lf-group-name="true">{groupName ?? "group"}</b>
          </div>
          <div>
            <span>群组 ID</span>
            <code data-lf-group-id="true">{status.group?.id ?? "—"}</code>
          </div>
          <div>
            <span>本机角色</span>
            <b>{roleOf(status.role)}</b>
          </div>
          <div>
            <span>管理员</span>
            <span>{status.admins.length} 位 · {status.members.length} 台成员</span>
          </div>
          <div>
            <span>同步</span>
            <span data-lf-panel-sync="true">{dSyncLine(status)}</span>
          </div>
          <div>
            <span>令牌世代</span>
            <code>{status.tokenEpoch ?? "—"}</code>
          </div>
          <div>
            <span>恢复锚点</span>
            <span data-lf-anchor-state="true">{dAnchorLine(status)}</span>
          </div>
          <div>
            <span>状态</span>
            <span>{dGroupPhaseLabel(groupView ?? null)}</span>
          </div>
        </div>
        <div className="d-group-members" data-lf-group-members="true">
          <div className="d-history-title">成员</div>
          {members.map((member) => (
            <div key={member.id} className="d-group-member-row" data-lf-group-member={member.id}>
              <b>{member.name || member.id.slice(0, 12)}</b>
              {member.isSelf && <span className="d-tag ink">本机</span>}
              <span className="d-tag">{roleOf(member.role)}</span>
              <code className="d-muted">{member.id.slice(0, 16)}</code>
            </div>
          ))}
        </div>
        <div className="d-group-endpoints" data-lf-group-endpoints="true">
          <div className="d-history-title">MCP 端点</div>
          <div className="d-kv">
            <span>本机 /mcp</span>
            <code data-lf-mcp-local="true">{props.localEndpoint ?? status.mcp.local ?? "—"}</code>
            <button type="button" className="d-mini" onClick={() => void copy("local", props.localEndpoint ?? status.mcp.local ?? "")}>
              {copied === "local" ? "已复制" : "复制"}
            </button>
          </div>
          <div className="d-kv">
            <span>群组 /mcp/all</span>
            <code data-lf-mcp-group="true">{props.groupEndpoint ?? status.mcp.group ?? "—"}</code>
            <button type="button" className="d-mini" onClick={() => void copy("group", props.groupEndpoint ?? status.mcp.group ?? "")}>
              {copied === "group" ? "已复制" : "复制"}
            </button>
          </div>
          <p className="d-muted">远程机器的页面调用由本机通过 <code>POST /api/group/mcp</code> 一跳直达目标，不使用舰队令牌；舰队令牌只给 AI 客户端。</p>
        </div>
        <div className="d-group-actions" data-lf-admin-actions={isAdmin ? "true" : "false"}>
          {isAdmin ? (
            <>
              <button type="button" className="d-btn primary" data-lf-group-add="true" onClick={() => go("add")}>
                邀请机器
              </button>
              <button type="button" className="d-btn" data-lf-group-promote="true" onClick={() => go("promote")}>
                提升成员
              </button>
              <button type="button" className="d-btn" data-lf-group-remove="true" onClick={() => go("remove")}>
                移除机器
              </button>
              <button type="button" className="d-btn" data-lf-group-rename="true" onClick={() => go("rename")}>
                重命名
              </button>
              <button type="button" className="d-btn" data-lf-group-leave="true" onClick={() => go("leave")}>
                离开群组
              </button>
              <button type="button" className="d-btn" data-lf-group-sync="true" disabled={busy !== null} onClick={() => void submitSync()}>
                {busy === "sync" ? "同步中…" : "立即同步"}
              </button>
              <button type="button" className="d-mini" data-lf-group-proposals="true" onClick={() => go("proposals")}>
                待处理变更
              </button>
              <button type="button" className="d-mini" data-lf-group-recovery="true" onClick={() => go("recovery")}>
                恢复
              </button>
              <button type="button" className="d-mini" data-lf-group-pair="true" onClick={() => go("pair")}>
                配对管理员
              </button>
            </>
          ) : (
            <>
              <div className="d-access-gate" data-lf-gated-note="true">
                邀请、提升、移除与重命名仅管理员可用；成员可以离开群组、输入配对码，以及查看待处理变更与恢复状态。
              </div>
              <button type="button" className="d-btn" data-lf-group-leave="true" onClick={() => go("leave")}>
                离开群组
              </button>
              <button type="button" className="d-btn" data-lf-group-pair="true" onClick={() => go("pair")}>
                配对管理员
              </button>
              <button type="button" className="d-btn" disabled={busy !== null} onClick={() => void submitSync()}>
                {busy === "sync" ? "同步中…" : "立即同步"}
              </button>
              <button type="button" className="d-mini" data-lf-group-proposals="true" onClick={() => go("proposals")}>
                待处理变更
              </button>
              <button type="button" className="d-mini" data-lf-group-recovery="true" onClick={() => go("recovery")}>
                恢复
              </button>
            </>
          )}
        </div>
      </>
    );
  };

  const createView = () => (
    <>
      <p className="d-muted">
        创建群组后，这台机器成为第一位管理员。请先在本机离线生成恢复锚点密钥对（私钥只留在离线目录，页面只填写公钥）；管理员变更与恢复用这把离线密钥签署。
      </p>
      <form
        className="d-group-form"
        onSubmit={(event) => {
          event.preventDefault();
          submitCreate();
        }}
      >
        <label>
          <span>群组名称</span>
          <input data-lf-create-name="true" value={name} maxLength={64} placeholder="例如 home" onChange={(event) => setName(event.target.value)} disabled={busy !== null} />
        </label>
        <label>
          <span>恢复锚点公钥（64 位十六进制）</span>
          <textarea
            data-lf-create-anchor="true"
            value={anchorKey}
            rows={3}
            spellCheck={false}
            placeholder="64-hex anchor public key"
            onChange={(event) => setAnchorKey(event.target.value)}
            disabled={busy !== null}
          />
        </label>
        <p className="d-muted d-group-hint">
          离线生成：<code>summrise-device hostless-genesis anchor-keygen --out &lt;offline-dir&gt;</code>；公钥形如 <code>{"a".repeat(8)}…</code>。页面不会接触私钥。
        </p>
        <div className="d-access-row">
          <button type="submit" className="d-btn primary" data-lf-create-submit="true" disabled={busy !== null}>
            {busy === "create" ? "正在创建…" : "创建群组"}
          </button>
          <button type="button" className="d-btn" onClick={() => go(status !== null && joined ? "group" : "join")}>
            返回
          </button>
        </div>
      </form>
    </>
  );

  const joinView = () => (
    <>
      <p className="d-muted">
        粘贴管理员发来的邀请链接或一次性邀请码。加入后本机仍保留自己的数据；群组中的 AI 任务在远程机器上只读观察，确认与接管只在任务所在机器的本机页面操作。
      </p>
      <form
        className="d-group-form"
        onSubmit={(event) => {
          event.preventDefault();
          submitJoin();
        }}
      >
        <label>
          <span>邀请链接或邀请码</span>
          <textarea
            data-lf-join-input="true"
            value={inviteInput}
            rows={3}
            spellCheck={false}
            placeholder="粘贴邀请链接或邀请码"
            onChange={(event) => setInviteInput(event.target.value)}
            disabled={busy !== null}
          />
        </label>
        <div className="d-access-row">
          <button type="submit" className="d-btn primary" data-lf-join-submit="true" disabled={busy !== null}>
            {busy === "join" ? "正在加入…" : "加入群组"}
          </button>
          <button type="button" className="d-btn" onClick={() => go(status !== null && joined ? "group" : "create")}>
            改为创建群组
          </button>
        </div>
        {joinPending && (
          <div className="d-access-warn" role="status" data-lf-join-pending="true">
            加入请求已发送：等待群组接受这台机器。确认后页面会显示群组；期间本机标签页仍可使用。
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
            只有管理员可以创建或撤销邀请；如需加入新机器，请联系管理员。
          </div>
          <div className="d-access-row">
            <button type="button" className="d-btn" onClick={() => go("group")}>
              返回群组面板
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
          邀请另一台机器加入群组。邀请是一次性的，并有过期时间；撤销后不能再使用。也可以让目标机器输入配对码来接受管理员提升。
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
              <span>有效期</span>
              <select data-lf-invite-expiry="true" value={inviteExpiry} onChange={(event) => setInviteExpiry(event.target.value)} disabled={busy !== null}>
                <option value="600">10 分钟</option>
                <option value="3600">1 小时</option>
                <option value="86400">24 小时</option>
              </select>
            </label>
            <button type="submit" className="d-btn primary" data-lf-invite-create="true" disabled={busy !== null}>
              {busy === "invite" ? "正在创建…" : "创建邀请"}
            </button>
          </div>
        </form>
        {createdInvite !== null && (
          <div className="d-invite-created" data-lf-invite-created="true">
            <div className="d-history-title">新邀请（只显示这一次）</div>
            <div className="d-kv">
              <span>邀请链接</span>
              <code data-lf-invite-uri="true">{createdInvite.inviteUri}</code>
              <button type="button" className="d-mini" data-lf-invite-copy="true" onClick={() => void copy("invite", createdInvite.inviteUri)}>
                {copied === "invite" ? "已复制" : "复制链接"}
              </button>
            </div>
            <div className="d-kv">
              <span>一次性邀请码</span>
              <code data-lf-invite-code="true">{createdInvite.code}</code>
              <button type="button" className="d-mini" data-lf-invite-copy-code="true" onClick={() => void copy("invite-code", createdInvite.code)}>
                {copied === "invite-code" ? "已复制" : "复制邀请码"}
              </button>
            </div>
            {createdInvite.expiresAtMs !== null && (
              <p className="d-muted">过期时间：{formatMoment(createdInvite.expiresAtMs)}；交给要加入的机器，过期后需重新签发。</p>
            )}
          </div>
        )}
        <div className="d-invite-list" data-lf-invite-list="true">
          <div className="d-history-title">邀请 {invites !== null && invites.kind === "ok" ? `· ${liveInvites.length} 个` : ""}</div>
          {invites !== null && invites.kind === "ok" && liveInvites.length === 0 && (
            <p className="d-muted" data-lf-invite-empty="true">当前没有邀请。创建邀请后把链接或邀请码交给对方。</p>
          )}
          {inviteError !== null && (
            <div className="d-fleet-error" role="alert" data-lf-invites-error="true">
              <b>邀请列表读取失败：</b>
              {inviteError}
              <button type="button" className="d-mini" onClick={() => setInvitesTick((value) => value + 1)}>
                重试
              </button>
            </div>
          )}
          {liveInvites.map((invite) => (
            <div key={invite.id} className="d-invite-row" data-lf-invite-row={invite.id}>
              <span className="d-tag">{inviteStateWord(invite.state)}</span>
              <code className="d-muted">{invite.id.slice(0, 12)}</code>
              <span className="d-muted">
                {invite.expiresMs !== null ? `过期 ${formatMoment(invite.expiresMs)}` : "无过期时间"}
                {invite.bound ? " · 已绑定目标" : ""}
              </span>
              <button
                type="button"
                className="d-mini"
                data-lf-invite-revoke={invite.id}
                disabled={busy !== null || !(invite.state === "live" || invite.state === "active" || invite.state === "open")}
                onClick={() => void doRevokeInvite(invite.id)}
              >
                撤销
              </button>
            </div>
          ))}
        </div>
        <div className="d-access-row">
          <button type="button" className="d-btn" onClick={() => go("group")}>
            返回群组面板
          </button>
          <button type="button" className="d-mini" onClick={() => go("proposals")}>
            查看待处理变更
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
          管理员变更（提升、移除、离开、恢复）需要其他管理员共同签署后才会生效；有些还需要目标机器接受。这里列出所有待处理与最近的变更。
        </p>
        {err !== null && (
          <div className="d-fleet-error" role="alert" data-lf-proposals-error="true">
            <b>待处理变更读取失败：</b>
            {err}
            <button type="button" className="d-mini" onClick={() => setProposalsTick((value) => value + 1)}>
              重试
            </button>
          </div>
        )}
        {read === null && <p className="d-muted" role="status">正在读取待处理变更…</p>}
        {view !== null && rows.length === 0 && (
          <p className="d-muted" data-lf-proposals-empty="true">当前没有待处理变更。需要共同签署的管理员操作会出现在这里。</p>
        )}
        {rows.map((proposal) => {
          const target = proposal.targetName ?? (proposal.targetDeviceId !== null ? dDeviceName(status, proposal.targetDeviceId) : null);
          const mine = proposal.proposedBy !== null && proposal.proposedBy === thisId;
          return (
            <div key={proposal.proposalId} className="d-proposal-row" data-lf-proposal-row={proposal.proposalId} data-lf-proposal-kind={proposal.kind}>
              <div className="d-proposal-main">
                <div className="d-proposal-title">
                  <b>{proposal.kind}</b>
                  <span className="d-tag">{proposalStateWord(proposal)}</span>
                  {target !== null && <span className="d-muted">目标 {target}</span>}
                  {mine && <span className="d-tag ink">本机发起</span>}
                </div>
                <div className="d-proposal-meta">
                  <span>已签署 {proposal.collectedSigners.length}/{proposal.requiredSigners.length}</span>
                  {proposal.missingSigners.length > 0 && <span>缺少：{proposal.missingSigners.map((id) => dDeviceName(status, id)).join("、")}</span>}
                  {proposal.targetAccepted ? <span>目标已接受</span> : proposal.kind !== "rename" ? <span>目标尚未接受</span> : null}
                  {proposal.expiresMs !== null && <span>过期 {formatMoment(proposal.expiresMs)}</span>}
                  {proposal.blockedReason !== null && <span>受阻：{proposal.blockedReason}</span>}
                </div>
              </div>
              <div className="d-token-actions">
                {proposal.needsMyAcceptance && (
                  <button type="button" className="d-btn primary" data-lf-proposal-accept={proposal.proposalId} disabled={busy !== null} onClick={() => proposalAction("accept", proposal)}>
                    接受
                  </button>
                )}
                {proposal.needsMySignature && proposal.signable && (
                  <button type="button" className="d-btn primary" data-lf-proposal-sign={proposal.proposalId} disabled={busy !== null} onClick={() => proposalAction("sign", proposal)}>
                    共同签署
                  </button>
                )}
                {proposal.needsMyAcceptance && (
                  <button type="button" className="d-btn" data-lf-proposal-decline={proposal.proposalId} disabled={busy !== null} onClick={() => proposalAction("decline", proposal)}>
                    拒绝
                  </button>
                )}
                {mine && (
                  <button type="button" className="d-mini" data-lf-proposal-withdraw={proposal.proposalId} disabled={busy !== null} onClick={() => proposalAction("withdraw", proposal)}>
                    撤回
                  </button>
                )}
              </div>
            </div>
          );
        })}
        <div className="d-access-row">
          <button type="button" className="d-btn" onClick={() => go("group")}>
            返回群组面板
          </button>
          <button type="button" className="d-mini" onClick={() => setProposalsTick((value) => value + 1)}>
            重新读取
          </button>
          <button type="button" className="d-mini" data-lf-proposals-open-recovery="true" onClick={() => go("recovery")}>
            恢复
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
          恢复用于管理员冲突、管理员机器丢失等无法用常规共同签署解决的情况：导出恢复头，在离线锚点机签名，再导入已签名的恢复内容；需要时由各机器接受。锚点私钥从不进入页面。
        </p>
        {err !== null && (
          <div className="d-fleet-error" role="alert" data-lf-recovery-error="true">
            <b>恢复状态读取失败：</b>
            {err}
            <button type="button" className="d-mini" onClick={() => setRecoveryTick((value) => value + 1)}>
              重试
            </button>
          </div>
        )}
        {read === null && <p className="d-muted" role="status">正在读取恢复状态…</p>}
        {view !== null && (
          <div className="d-recovery-facts" data-lf-recovery-facts="true">
            <div className="d-kv">
              <span>是否需要恢复</span>
              <b data-lf-recovery-needed={view.needed ? "true" : "false"}>{view.needed ? `需要 · ${recoveryReasonWord(view.reason)}` : "不需要"}</b>
            </div>
            <div className="d-kv">
              <span>恢复锚点</span>
              <code>{view.anchor.configured ? view.anchor.fingerprint ?? "已配置" : "未配置"}</code>
            </div>
            <div className="d-kv">
              <span>当前恢复头</span>
              <code>{view.head !== null ? `${view.head.fenceId?.slice(0, 12) ?? "—"} · 世代 ${view.head.generation ?? "—"} · 令牌世代 ${view.head.epoch ?? "—"}` : "—"}</code>
            </div>
            {pending !== null && (
              <div className="d-kv">
                <span>待接受恢复</span>
                <code>{pending.fenceId.slice(0, 12)}</code>
                <span className="d-muted">
                  {pendingNeedsMe ? "等待这台机器接受" : `等待：${pending.missingAcceptance.map((entry) => entry.name || entry.id.slice(0, 10)).join("、") || "其他机器"}`}
                </span>
                {pendingNeedsMe && (
                  <button type="button" className="d-btn primary" data-lf-recovery-accept="true" disabled={busy !== null} onClick={() => void doAcceptRecovery(pending.fenceId)}>
                    {busy === "recovery-accept" ? "正在接受…" : "接受恢复"}
                  </button>
                )}
              </div>
            )}
            {view.lastRecovery !== null && (
              <div className="d-kv">
                <span>上次恢复</span>
                <span className="d-muted">
                  {view.lastRecovery.finalizedMs !== null ? formatMoment(view.lastRecovery.finalizedMs) : "—"}
                  {view.lastRecovery.epoch !== null ? ` · 令牌世代 ${view.lastRecovery.epoch}` : ""}
                </span>
              </div>
            )}
          </div>
        )}
        <div className="d-recovery-blocks">
          <div className="d-policy-block">
            <div className="d-policy-block-head">
              <b>1 · 导出恢复头</b>
              <span className="d-muted">交给离线锚点机</span>
            </div>
            <button type="button" className="d-btn" data-lf-recovery-export="true" disabled={busy !== null} onClick={() => void doExport()}>
              {busy === "recovery-export" ? "正在导出…" : "导出恢复头"}
            </button>
            {recoveryExport !== null && (
              <div className="d-recovery-blob" data-lf-recovery-blob="true">
                <code>{recoveryExport.blob}</code>
                <button type="button" className="d-mini" data-lf-recovery-copy="true" onClick={() => void copy("recovery", recoveryExport.blob)}>
                  {copied === "recovery" ? "已复制" : "复制恢复头"}
                </button>
              </div>
            )}
            <p className="d-muted d-group-hint">
              在离线锚点机：<code>summrise-device hostless-genesis anchor-head</code> → <code>anchor-sign</code> → <code>anchor-verify --import-out</code>；签名后把输出内容粘贴到下方。
            </p>
          </div>
          <div className="d-policy-block">
            <div className="d-policy-block-head">
              <b>2 · 导入已签名的恢复内容</b>
              <span className="d-muted">只接受锚点签名的恢复</span>
            </div>
            <textarea
              className="d-recovery-input"
              data-lf-recovery-input="true"
              value={recoveryInput}
              rows={4}
              spellCheck={false}
              placeholder="粘贴 anchor-sign / anchor-verify 输出的 JSON 或 base64url blob"
              onChange={(event) => setRecoveryInput(event.target.value)}
              disabled={busy !== null}
            />
            <div className="d-access-row">
              <button type="button" className="d-btn primary" data-lf-recovery-import-submit="true" disabled={busy !== null} onClick={() => void doImport()}>
                {busy === "recovery-import" ? "正在导入…" : "导入恢复"}
              </button>
              <button type="button" className="d-mini" onClick={() => setRecoveryTick((value) => value + 1)}>
                重新读取
              </button>
            </div>
            {recoveryResult !== null && <p className="d-access-note">{recoveryResult}</p>}
          </div>
        </div>
        <div className="d-access-row">
          <button type="button" className="d-btn" onClick={() => go("group")}>
            返回群组面板
          </button>
          <span className="d-muted">恢复会推进令牌世代时，现有舰队令牌需要重新签发。</span>
        </div>
      </>
    );
  };

  const promoteView = () => {
    const promotable = members.filter((member) => member.role !== "admin" && member.id !== thisId);
    return (
      <>
        <p className="d-muted">把一位成员提升为管理员。提升需要目标机器接受并由其他管理员共同签署后生效；生效前角色不变。</p>
        {!isAdmin && (
          <div className="d-access-gate" data-lf-gated-note="true">
            只有管理员可以提升成员。若要让这台机器成为管理员，请让管理员发起提升，然后到“配对管理员”输入一次性配对码。
          </div>
        )}
        {isAdmin && (
          <>
            {promotable.length === 0 && <p className="d-muted">当前没有可提升的成员。</p>}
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
                {busy === "promote" ? "提交中…" : "发起管理员提升"}
              </button>
              <button type="button" className="d-btn" data-lf-promote-pair="true" disabled={busy !== null || selectedPromote === ""} onClick={() => submitPromote(true)}>
                同时生成配对码
              </button>
              <button type="button" className="d-btn" onClick={() => go("group")}>
                返回
              </button>
            </div>
          </>
        )}
        {!isAdmin && (
          <div className="d-access-row">
            <button type="button" className="d-btn" onClick={() => go("pair")}>
              配对管理员
            </button>
            <button type="button" className="d-btn" onClick={() => go("group")}>
              返回
            </button>
          </div>
        )}
      </>
    );
  };

  const pairView = () => (
    <>
      <p className="d-muted">
        输入管理员给出的一次性配对码。配对码只用于找到提升请求，本身不授予管理员权限；这台机器还需接受提升，并在其他管理员签署发布后才会成为管理员。
      </p>
      {isAdmin && <p className="d-muted" data-lf-pair-already-admin="true">这台机器已经是群组管理员。</p>}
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
          <span>配对码</span>
          <input data-lf-pair-code-input="true" value={pairCode} autoComplete="off" spellCheck={false} placeholder="管理员给出的一次性配对码" onChange={(event) => setPairCode(event.target.value)} disabled={busy !== null} />
        </label>
        <div className="d-access-row">
          <button type="submit" className="d-btn primary" data-lf-pair-redeem="true" disabled={busy !== null || pairCode.trim() === ""}>
            {busy === "pair" ? "正在接受…" : "接受配对码"}
          </button>
          <button type="button" className="d-btn" onClick={() => go("group")}>
            返回群组面板
          </button>
          <button type="button" className="d-mini" onClick={() => go("proposals")}>
            查看待处理变更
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
          把一台机器移出群组。移除成员会吊销其范围内令牌；移除管理员属于管理员变更，需要其他管理员共同签署，并在生效时推进令牌世代、使现有舰队令牌失效。被移除机器保留本机数据，重新加入需要新邀请。
        </p>
        {!isAdmin && (
          <div className="d-access-gate" data-lf-gated-note="true">
            只有管理员可以移除机器。成员可以离开群组；如需移除自己，请使用“离开群组”。
          </div>
        )}
        {isAdmin && (
          <>
            {removable.length === 0 && <p className="d-muted">当前没有其他机器可移除。</p>}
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
                {busy === "remove" ? "正在移除…" : "移除所选机器"}
              </button>
              <button type="button" className="d-btn" onClick={() => go("group")}>
                返回
              </button>
            </div>
          </>
        )}
        {!isAdmin && (
          <div className="d-access-row">
            <button type="button" className="d-btn" onClick={() => go("leave")}>
              离开群组
            </button>
            <button type="button" className="d-btn" onClick={() => go("group")}>
              返回
            </button>
          </div>
        )}
      </>
    );
  };

  const renameView = () => (
    <>
      <p className="d-muted">重命名只改变显示名称，不改变群组 ID、成员、令牌或锚点。群组名称对所有成员可见。</p>
      <form
        className="d-group-form"
        onSubmit={(event) => {
          event.preventDefault();
          submitRename();
        }}
      >
        <label>
          <span>新的群组名称</span>
          <input data-lf-rename-input="true" value={renameTo} maxLength={64} onChange={(event) => setRenameTo(event.target.value)} disabled={busy !== null} />
        </label>
        <div className="d-access-row">
          <button type="submit" className="d-btn primary" data-lf-rename-submit="true" disabled={busy !== null || renameTo.trim() === ""}>
            {busy === "rename" ? "正在保存…" : "保存名称"}
          </button>
          <button type="button" className="d-btn" onClick={() => go("group")}>
            返回群组面板
          </button>
        </div>
      </form>
    </>
  );

  const leaveView = () => {
    const soleAdmin = isAdmin && status?.admins.length === 1;
    return (
      <>
        <h3>离开群组{groupName !== null ? ` “${groupName}”` : ""}？</h3>
        {isAdmin ? (
          <>
            <p className="d-muted">
              管理员离开属于管理员变更，需要其他管理员共同签署。在变更生效前，这台机器仍留在群组中；生效后本机回到仅本机状态，本机数据保留，令牌世代推进，现有舰队令牌需要重新签发。
            </p>
            {soleAdmin && (
              <div className="d-access-warn" role="alert" data-lf-sole-admin-warning="true">
                <b>这台机器是唯一管理员。</b> 请先提升另一位管理员，或使用离线锚点恢复群组，否则设备会以 <code>sole_admin_anchor_required</code> 拒绝。
              </div>
            )}
          </>
        ) : (
          <p className="d-muted">
            离开后这台机器回到仅本机状态：本机数据、会话与文件保留；Fleet 页面消失，群组 AI 令牌不再能访问它。
          </p>
        )}
        {leftPending && (
          <div className="d-access-warn" role="status" data-lf-leave-pending="true">
            离开正在等待共同签署：在变更生效前，这台机器仍留在群组中，成员继续看到当前状态。
          </div>
        )}
        <div className="d-access-row">
          <button type="button" className="d-btn danger" data-lf-leave-confirm="true" disabled={busy !== null} onClick={() => void submitLeave()}>
            {busy === "leave" ? "正在离开…" : "确认离开群组"}
          </button>
          <button type="button" className="d-btn" onClick={() => go("group")}>
            取消
          </button>
          {leftPending && (
            <button type="button" className="d-mini" onClick={() => go("proposals")}>
              查看待处理变更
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
      <div className="d-sheet d-group-sheet" role="dialog" aria-modal="true" aria-label={groupName !== null && sub === "group" ? `群组 “${groupName}”` : TITLES[sub]}>
        <div className="d-sheet-head">
          <div className="d-sheet-title">
            <span>{groupName !== null && sub === "group" ? `群组 · ${groupName}` : TITLES[sub]}</span>
            {joined && <span className="tag">{roleOf(status?.role ?? "member")}</span>}
          </div>
          <button type="button" className="d-sheet-close" data-lf-group-close="true" aria-label="关闭群组面板" onClick={props.onClose}>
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
                正在处理…
              </p>
            )}
            {content()}
          </div>
        </div>
        <div className="d-sheet-foot">
          <button type="button" className="d-btn" ref={closeRef} data-lf-group-foot-close="true" onClick={props.onClose}>
            关闭
          </button>
        </div>
      </div>
    </div>
  );
}

export default DGroupPanel;
