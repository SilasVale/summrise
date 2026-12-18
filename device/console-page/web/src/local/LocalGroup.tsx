/**
 * Onboarding and the group panel for the hostless group (slice 4, design §7/§9/§10).
 *
 * Onboarding is the first-run card with three choices: use this machine only, create a group on
 * this machine, or join a group with an invite link or code from an admin. The group panel is the
 * overlay the topbar group chip opens, not a destination: it carries the group facts (group id,
 * name, role, admins, members, sync, anchor, epoch, policy), the MCP endpoints, the admin-gated
 * actions (invite, promote, remove, rename, admin changes, recovery) and the leave flow, and when
 * not joined it is where create, join, recovery import and the removed/left/legacy notices live.
 *
 * Create requires a pasted 64-hex recovery-anchor public key: the page never generates a key pair,
 * never asks for a private key or seed, and never calls an anchor-setup route. Join takes an invite
 * link or code only; there is no address field and no peer id to type. Every action draws the
 * device's own answer: a named refusal with the next step, or the confirmed state, never an
 * optimistic claim.
 */
import { useEffect, useRef, useState, type ReactNode } from "react";
import logoUrl from "../logo.svg";
import { Modal } from "../Modal";
import {
  createGroup,
  joinGroup,
  leaveGroupAction,
  promoteMember,
  proposalFromAction,
  redeemPairingCode,
  removeMachine,
  renameGroup,
  syncGroup,
  type FetchLike
} from "../localApi";
import {
  adminWord,
  deriveGroupView,
  isAnchorPubkey,
  memberWord,
  parseInviteInput,
  roleWord,
  shortDeviceName,
  syncStateLabel,
  type GroupView,
  type HostlessProposal,
  type HostlessStatus
} from "./localGroupModel";
import { LocalInvites } from "./LocalInvites";
import { LocalProposals } from "./LocalProposals";
import { LocalRecovery } from "./LocalRecovery";
import {
  AnchorToolingNote,
  CopyButton,
  GroupError,
  Notice,
  Warning,
  adminSetWarning,
  asRecord,
  boolField,
  deviceNameOf,
  expirySentence,
  formatMoment,
  isRecoveryCode,
  isRejoinCode,
  joinNames,
  numField,
  panelErrorOf,
  policyRows,
  recoveryReasonText,
  strField,
  stringList,
  thisDeviceIdOf,
  thisDeviceName,
  useActionRunner,
  type PanelError
} from "./LocalGroupShared";
import "./hostless.css";

/** The views the panel can be opened on; internal navigation uses the same names. */
export type PanelView =
  | "group"
  | "create"
  | "join"
  | "mcp"
  | "add"
  | "promote"
  | "pair"
  | "rename"
  | "leave"
  | "proposals"
  | "recovery"
  | "remove";

export type LocalGroupPanelProps = {
  view: PanelView;
  status: HostlessStatus | null;
  /** The shell's derived view; the panel derives its own from `status` when omitted. */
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

/** The first-run / not-joined onboarding card: one focused card, three choices. */
export function LocalOnboarding({
  onUseAlone,
  onCreate,
  onJoin
}: {
  onUseAlone: () => void;
  onCreate: () => void;
  onJoin: () => void;
}) {
  return (
    <div className="lf-onboarding" data-lf-onboarding="true">
      <section className="lf-onboarding-card" aria-labelledby="lf-onboarding-title">
        <div className="lf-onboarding-brand">
          <img src={logoUrl} alt="" width={36} height={36} />
          <span>Summrise</span>
        </div>
        <p className="lf-eyebrow">First run</p>
        <h1 id="lf-onboarding-title" className="lf-title">
          This machine is ready
        </h1>
        <p className="lf-sub">
          Use it on its own with no group and no sign-in, or connect it to a private group of your
          own machines — admins approve changes together. No account, no console URL, no operator
          token.
        </p>
        <div className="lf-onboarding-actions">
          <button type="button" className="lf-btn lf-btn-primary" onClick={onUseAlone}>
            Use this machine only
          </button>
          <button type="button" className="lf-btn" onClick={onCreate}>
            Create a group
          </button>
          <button type="button" className="lf-btn" onClick={onJoin}>
            Join a group
          </button>
        </div>
        <p className="lf-muted lf-onboarding-foot">
          Joining a group takes an invite link or code from an admin. You can create or join a group
          later from the group chip in the topbar; everything on this machine works locally either
          way.
        </p>
      </section>
    </div>
  );
}

type PromoteResult = {
  targetName: string;
  proposal: HostlessProposal | null;
  pairingCode: string | null;
  pairingExpiresMs: number | null;
  applied: boolean;
};

type RemoveResult = {
  name: string;
  kind: string;
  applied: boolean;
  revocations: number;
  pendingSync: boolean;
  missing: string[];
};

/** Whether a join answer says the device is still waiting (not joined yet). */
function joinIsPending(value: unknown): boolean {
  const record = asRecord(value);
  if (record.joined === false) return true;
  const state = strField(value, "state") ?? "";
  return state === "pending" || state === "pending_acceptance" || state === "awaiting_acceptance" || state === "joining";
}

/**
 * The join field's local refusal sentence. The parser decides whether the paste is an invite at
 * all; this page states the refusal in its own hostless words so a retired address wording from a
 * parser never reaches the DOM (the copy ban-list gate asserts the rendered strings too).
 */
function joinValidationMessage(raw: string, parserReason: string): string {
  const value = raw.trim();
  if (value === "") return "Paste the invite link or code an admin sent you.";
  if (/^[0-9a-f]{64}$/i.test(value)) {
    return "That looks like an older peer id, not an invite. Paste the invite link or code an admin sent you.";
  }
  if (/^[^\s:]+:\d+$/.test(value)) {
    return "That is an address, not an invite. Paste the invite link or code an admin sent you; an invite carries the group id and hints.";
  }
  return parserReason !== "" ? parserReason : "That does not look like an invite link or code. Paste the link an admin sent you.";
}

/** The panel's title: its accessible name in the dialog. */
function panelTitle(sub: PanelView, joined: boolean, groupName: string | null): string {
  if (sub === "mcp") return "MCP access";
  if (joined && groupName !== null) return `Group "${groupName}"`;
  return "Create or join a group";
}

export function LocalGroupPanel({
  view,
  status,
  groupView,
  localEndpoint,
  groupEndpoint,
  fetchFn,
  onClose,
  onRetryStatus,
  onChanged,
  onJoined,
  onLeft,
  readFailed = false,
  readReason = null
}: LocalGroupPanelProps) {
  const runner = useActionRunner();
  const [sub, setSub] = useState<PanelView>(view);
  const [busyAction, setBusyAction] = useState<string | null>(null);
  const [name, setName] = useState("");
  const [anchorPubkey, setAnchorPubkey] = useState("");
  const [inviteInput, setInviteInput] = useState("");
  const [joinPending, setJoinPending] = useState<string | null>(null);
  const [createdGroup, setCreatedGroup] = useState(false);
  const [selectedPromote, setSelectedPromote] = useState("");
  const [selectedRemove, setSelectedRemove] = useState("");
  const [promoteResult, setPromoteResult] = useState<PromoteResult | null>(null);
  const [pairCode, setPairCode] = useState("");
  const [pairRedeemed, setPairRedeemed] = useState<{ applied: boolean; state: string | null } | null>(null);
  const [removeResult, setRemoveResult] = useState<RemoveResult | null>(null);
  const [renameTo, setRenameTo] = useState("");
  const [leftPending, setLeftPending] = useState(false);
  const closeRef = useRef<HTMLButtonElement | null>(null);

  const joined = status !== null && status.joined && !status.removed && !status.left;
  const removed = status?.removed === true;
  const left = status?.left === true;
  const legacyPending = !joined && !removed && !left && status?.legacy?.hostConfigPresent === true;
  const groupName = status?.group?.name ?? null;
  const groupId = status?.group?.id ?? null;
  const thisId = thisDeviceIdOf(status);
  const admins = status?.admins ?? [];
  const members = status?.members ?? [];
  const memberCount = members.length;
  const isAdmin = joined && status?.role === "admin";
  const derived = groupView ?? (status !== null ? deriveGroupView(status, { readFailed, readReason }) : null);
  const adminConflict = (joined ? (derived?.adminConflict ?? status?.sync.adminConflict ?? null) : null) ?? null;
  const recoveryNeeded = joined && (derived?.recoveryNeeded ?? status?.recovery.needed ?? false);
  const waitingForPeers = joined && (derived?.waitingForPeers ?? false);
  const pendingAdminEntries = joined ? (status?.pendingAcceptance ?? []) : [];
  const pendingProposalCount = joined ? (status?.sync.pendingProposals ?? 0) : 0;
  const pendingBadge = pendingProposalCount + pendingAdminEntries.length;
  const inviteReissueRequired =
    joined && ((derived?.inviteReissueRequired ?? false) || status?.inviteReissueRequired === true || (status?.invites.clearedAtMs !== null && status?.invites.live === 0));
  const migration = status?.migration ?? null;

  // A fresh entry point starts from the panel's own page; a new group name prefills Rename.
  useEffect(() => {
    setSub(view);
    runner.clear();
    setJoinPending(null);
    setPromoteResult(null);
    setPairRedeemed(null);
    setRemoveResult(null);
    setLeftPending(false);
  }, [view]);
  useEffect(() => {
    if (joined && groupName !== null) setRenameTo(groupName);
  }, [groupName, joined]);
  // After a successful create the panel's next step is the invite sheet, once the shell confirms
  // the joined state. Real wiring closes the panel on onJoined; this keeps the panel honest if it
  // stays open.
  useEffect(() => {
    if (createdGroup && joined && sub === "create") setSub("add");
  }, [createdGroup, joined, sub]);

  const go = (next: PanelView) => {
    runner.clear();
    setSub(next);
  };

  const refresh = async (): Promise<boolean> => {
    const target = onChanged ?? onRetryStatus;
    if (target === undefined) return true;
    try {
      await target();
      return true;
    } catch {
      return false;
    }
  };
  const OUTER_REFRESH: () => void | Promise<void> = onChanged ?? onRetryStatus ?? (() => undefined);

  const withBusy = (key: string, work: () => Promise<void>) => {
    if (runner.busy) return;
    setBusyAction(key);
    void runner
      .run(work)
      .catch(() => {
        runner.setError({ message: "The group request failed unexpectedly. Nothing was confirmed; Retry." });
      })
      .finally(() => setBusyAction(null));
  };

  const errorAction = (error: PanelError | null): ReactNode => {
    if (error === null) return undefined;
    if (isRecoveryCode(error.code)) {
      return (
        <button type="button" className="lf-btn lf-btn-small" data-lf-error-open-recovery="true" onClick={() => go("recovery")}>
          Open Recovery
        </button>
      );
    }
    if (error.code === "admin_change_in_progress") {
      return (
        <button type="button" className="lf-btn lf-btn-small" data-lf-error-open-proposals="true" onClick={() => go("proposals")}>
          Review pending admin changes
        </button>
      );
    }
    if (error.code === "cannot_remove_self") {
      return (
        <button type="button" className="lf-btn lf-btn-small" onClick={() => go("leave")}>
          Leave group
        </button>
      );
    }
    if (isRejoinCode(error.code)) {
      return (
        <button type="button" className="lf-btn lf-btn-small" onClick={() => go("join")}>
          Use a fresh invite
        </button>
      );
    }
    if (error.code === "already_in_group") {
      return (
        <button type="button" className="lf-btn lf-btn-small" onClick={() => go("group")}>
          Open Group panel
        </button>
      );
    }
    return undefined;
  };

  // ── Actions ────────────────────────────────────────────────────────────────────────────────

  const submitCreate = () => {
    const trimmedName = name.trim();
    const trimmedAnchor = anchorPubkey.trim();
    if (trimmedName === "" || !isAnchorPubkey(trimmedAnchor)) return;
    withBusy("create", async () => {
      const result = await createGroup({ name: trimmedName, anchorPubkey: trimmedAnchor }, fetchFn);
      if (result.kind !== "ok") {
        runner.setError(panelErrorOf(result, "Could not create the group.", () => submitCreate()));
        return;
      }
      setCreatedGroup(true);
      setAnchorPubkey("");
      runner.setNotice(`Group "${trimmedName}" created. This machine is the first admin.`);
      const ok = await refresh();
      if (!ok) {
        runner.setError({
          message: "The group was created, but the group state could not be read back. Retry to check.",
          retry: () => void refresh()
        });
        return;
      }
      onJoined?.();
    });
  };

  const submitJoin = () => {
    const parsed = parseInviteInput(inviteInput);
    if (parsed.kind === "invalid") {
      runner.setError({ message: joinValidationMessage(inviteInput, parsed.reason), code: "invalid_invite" });
      return;
    }
    withBusy("join", async () => {
      const result = await joinGroup(parsed, fetchFn);
      if (result.kind !== "ok") {
        runner.setError(panelErrorOf(result, "Could not join the group.", () => submitJoin()));
        return;
      }
      const pending = joinIsPending(result.value);
      const ok = await refresh();
      if (!ok) {
        runner.setError({
          message: "The join request was sent, but the group state could not be read back. Retry to check.",
          retry: () => submitJoin()
        });
        return;
      }
      if (pending) {
        setJoinPending(
          "Join request sent. Waiting for the group to accept this machine — this page shows the group once the join is confirmed."
        );
        runner.setNotice("Joining…");
        return;
      }
      setJoinPending(null);
      setInviteInput("");
      runner.setNotice(`Joined group${groupName !== null ? ` "${groupName}"` : ""}.`);
      onJoined?.();
    });
  };

  const submitSync = () => {
    withBusy("sync", async () => {
      const result = await syncGroup(1500, fetchFn);
      if (result.kind !== "ok") {
        runner.setError(panelErrorOf(result, "Could not sync the group state.", () => submitSync()));
        return;
      }
      const value = result.value;
      const reachable = value.sync.reachablePeers ?? value.peers.filter((peer) => peer.reachable).length;
      const total = value.sync.totalPeers ?? value.peers.length;
      const failed = value.peers.filter((peer) => !peer.reachable);
      runner.setNotice(
        `Sync finished: ${reachable} of ${total} peers reachable from this machine.${
          failed.length > 0
            ? ` Unreachable: ${failed.map((peer) => `${peer.name}${peer.error !== null ? ` (${peer.error})` : ""}`).join(", ")}.`
            : ""
        }`
      );
      await refresh();
    });
  };

  const submitPromote = (pair: boolean) => {
    const target = members.find((member) => member.id === selectedPromote);
    if (target === undefined) return;
    withBusy(pair ? "pair-promote" : "promote", async () => {
      const result = await promoteMember(target.id, { pair }, fetchFn);
      if (result.kind !== "ok") {
        runner.setError(panelErrorOf(result, "Could not propose this promotion.", () => submitPromote(pair)));
        return;
      }
      const value = result.value;
      const proposal = proposalFromAction(value);
      const pairingCode = strField(value, "pairing_code") ?? proposal?.pairingCode ?? null;
      const pairingExpiresMs = numField(value, "pairing_expires_at_ms") ?? proposal?.expiresMs ?? null;
      const applied = boolField(value, "applied") === true || proposal?.state === "applied" || proposal?.state === "published";
      setPromoteResult({ targetName: target.name, proposal, pairingCode, pairingExpiresMs, applied });
      runner.setNotice(
        applied
          ? `Promotion of ${target.name} was applied by the device. The group state here updates after it is merged.`
          : `Promotion proposed for ${target.name}. The target must accept on their machine and the admins must sign before it applies${
              pairingCode !== null ? "; the pairing code only finds the request and does not grant admin" : ""
            }.`
      );
      await refresh();
    });
  };

  const submitRedeem = () => {
    const code = pairCode.trim();
    if (code === "") return;
    withBusy("redeem", async () => {
      const result = await redeemPairingCode(code, fetchFn);
      if (result.kind !== "ok") {
        runner.setError(panelErrorOf(result, "Could not redeem the pairing code.", () => submitRedeem()));
        return;
      }
      const value = result.value;
      const state = strField(value, "state");
      const applied = boolField(value, "applied") === true || state === "applied" || state === "published";
      setPairRedeemed({ applied, state });
      setPairCode("");
      runner.setNotice(
        applied
          ? "Code accepted and the device applied the promotion. The group state here updates after it is merged."
          : "Code accepted — this machine's acceptance is recorded. Admin role applies only after the admins' fence is published and merged here; the code never grants admin by itself."
      );
      await refresh();
    });
  };

  const submitRemove = () => {
    const target = members.find((member) => member.id === selectedRemove);
    if (target === undefined || target.id === thisId) return;
    withBusy("remove", async () => {
      const result = await removeMachine(target.id, fetchFn);
      if (result.kind !== "ok") {
        runner.setError(panelErrorOf(result, "Could not remove that machine.", () => submitRemove()));
        return;
      }
      const value = result.value;
      const kind = strField(value, "kind") ?? (target.role === "admin" ? "admin" : "member");
      const state = strField(value, "state");
      const applied = boolField(value, "applied") === true || state === "applied" || state === "published";
      const revocations = stringList(value, "token_revocations").length || (numField(value, "token_revocations_count") ?? 0);
      const pendingSync = boolField(value, "pending_sync") === true;
      const proposal = proposalFromAction(value);
      const missing = proposal?.missingSigners ?? stringList(value, "missing_signers");
      setRemoveResult({ name: target.name, kind, applied, revocations, pendingSync, missing });
      if (kind === "admin" && !applied) {
        runner.setNotice(
          `Removal of ${target.name} is a pending admin change${
            missing.length > 0 ? `, waiting for another admin: ${joinNames(missing.map((id) => deviceNameOf(status, id)))}` : ""
          }. This machine stays an admin until the fence applies; the token epoch advances then and existing fleet tokens must be re-minted.`
        );
      } else if (kind === "admin") {
        runner.setNotice(
          `Removed ${target.name} from admins. The token epoch advanced — existing fleet tokens must be re-minted; it keeps its local data and needs a fresh invite to re-join.${
            pendingSync ? " Removal applied here; other machines enforce it as they sync." : ""
          }`
        );
      } else {
        runner.setNotice(
          `Removed ${target.name} from the group. ${revocations} fleet token${revocations === 1 ? "" : "s"} revoked. Its local data is kept; re-joining needs a fresh invite from an admin.${
            pendingSync ? " Removal applied here; other machines enforce it as they sync." : ""
          }`
        );
      }
      await refresh();
    });
  };

  const submitRename = () => {
    const nextName = renameTo.trim();
    if (nextName === "") return;
    withBusy("rename", async () => {
      const result = await renameGroup(nextName, fetchFn);
      if (result.kind !== "ok") {
        runner.setError(panelErrorOf(result, "Could not rename the group.", () => submitRename()));
        return;
      }
      runner.setNotice(`Group renamed to "${nextName}".`);
      await refresh();
    });
  };

  const submitLeave = () => {
    withBusy("leave", async () => {
      const result = await leaveGroupAction(fetchFn);
      if (result.kind !== "ok") {
        runner.setError(panelErrorOf(result, "Could not leave the group.", () => submitLeave()));
        return;
      }
      const value = result.value;
      const leftFlag = boolField(value, "left");
      const kind = strField(value, "kind");
      const state = strField(value, "state");
      const applied = boolField(value, "applied") === true || state === "applied" || leftFlag === true;
      const didLeave = leftFlag === true || (kind === "member" && (state === "applied" || applied));
      if (didLeave) {
        setLeftPending(false);
        runner.setNotice(`Left group${groupName !== null ? ` ${groupName}` : ""}. Local data is kept.`);
        const ok = await refresh();
        if (!ok) {
          runner.setError({
            message: "The leave was applied, but the group state could not be read back. Retry to check.",
            retry: () => void refresh()
          });
          return;
        }
        onLeft?.();
        return;
      }
      // Admin leave (or any not-yet-applied answer): the device stays joined until the fence applies.
      setLeftPending(true);
      const proposal = proposalFromAction(value);
      const missing = proposal?.missingSigners ?? stringList(value, "missing_signers");
      const missingNames = missing.map((id) => deviceNameOf(status, id));
      runner.setNotice(
        `Leave is pending co-signatures; this machine remains in the group until the fence is applied.${
          missingNames.length > 0 ? ` Waiting for another admin: ${joinNames(missingNames)}.` : ""
        }`
      );
      await refresh();
    });
  };

  // ── Local-only / removed / left / legacy views ──────────────────────────────────────────────

  const anchorNonEmpty = anchorPubkey.trim() !== "";
  const anchorValid = isAnchorPubkey(anchorPubkey);
  const nameValid = name.trim().length > 0 && name.trim().length <= 64;

  const createView = () => {
    if (joined && groupName !== null) {
      return (
        <>
          <p className="lf-gated-note">This machine is already in group &ldquo;{groupName}&rdquo;. Leave it before creating another.</p>
          <div className="lf-actions-row">
            <button type="button" className="lf-btn" onClick={() => go("group")}>
              Open Group panel
            </button>
          </div>
        </>
      );
    }
    return (
      <section className="lf-panel-section" aria-labelledby="lf-create-group">
        <h3 id="lf-create-group">Create a group</h3>
        <p className="lf-muted">
          Create a group on this machine. You become the first admin; other machines join with an
          invite link you send them. There is no host to set up.
        </p>
        <Warning testId="create-admin-tradeoff">
          With one admin, normal admin changes work, but removing or leaving that admin needs the
          offline recovery anchor. Promote a second and third admin before inviting many machines.
        </Warning>
        {runner.error !== null && (
          <GroupError message={runner.error.message} onRetry={runner.error.retry} action={errorAction(runner.error)} testId="create-error" />
        )}
        {runner.notice !== null && <Notice testId="create-notice">{runner.notice}</Notice>}
        <form
          className="lf-form"
          data-lf-create-form="true"
          onSubmit={(event) => {
            event.preventDefault();
            submitCreate();
          }}
        >
          <label>
            <span>Group name</span>
            <input
              aria-label="Group name"
              data-lf-create-name="true"
              value={name}
              maxLength={64}
              placeholder="e.g. home"
              autoComplete="off"
              disabled={runner.busy}
              onChange={(event) => setName(event.target.value)}
            />
          </label>
          <label>
            <span>Recovery anchor public key</span>
            <input
              aria-label="Recovery anchor public key"
              data-lf-create-anchor="true"
              value={anchorPubkey}
              placeholder="64 hex characters"
              autoComplete="off"
              spellCheck={false}
              aria-invalid={anchorNonEmpty && !anchorValid ? true : undefined}
              aria-describedby="lf-anchor-help-text"
              disabled={runner.busy}
              onChange={(event) => setAnchorPubkey(event.target.value)}
            />
            <span id="lf-anchor-help-text" className="lf-muted lf-field-help">
              Generate the key pair on the offline medium with the offline anchor tool and keep the
              private key offline. This page only takes the public key — never paste a private key
              or seed here.
            </span>
          </label>
          {anchorNonEmpty && !anchorValid && (
            <p className="lf-field-error" role="alert" data-lf-anchor-invalid="true">
              That is not a 64-hex recovery anchor public key. Paste exactly 64 hex characters; never
              paste a private key or seed here.
            </p>
          )}
          <AnchorToolingNote />
          <div className="lf-actions-row">
            <button
              type="submit"
              className="lf-btn lf-btn-primary"
              data-lf-create-submit="true"
              disabled={runner.busy || !nameValid || !anchorValid}
            >
              {busyAction === "create" ? "Creating group…" : "Create group"}
            </button>
            <button type="button" className="lf-btn" onClick={() => go("group")}>
              Back
            </button>
          </div>
        </form>
      </section>
    );
  };

  const joinView = () => {
    if (joined && groupName !== null) {
      return (
        <>
          <p className="lf-gated-note">This machine is already in group &ldquo;{groupName}&rdquo;. Leave it before joining another.</p>
          <div className="lf-actions-row">
            <button type="button" className="lf-btn" onClick={() => go("group")}>
              Open Group panel
            </button>
          </div>
        </>
      );
    }
    return (
      <section className="lf-panel-section" aria-labelledby="lf-join-group">
        <h3 id="lf-join-group">Join a group</h3>
        <p className="lf-muted">
          Paste the invite link an admin sent you, or enter the one-time code. The invite carries
          the group id, invite id, code and bootstrap hints; the group id and signed group state are
          the truth. There is no address to fill in.
        </p>
        {runner.error !== null && (
          <GroupError message={runner.error.message} onRetry={runner.error.retry} action={errorAction(runner.error)} testId="join-error" />
        )}
        {runner.notice !== null && runner.notice !== "Joining…" && <Notice testId="join-notice">{runner.notice}</Notice>}
        {joinPending !== null && (
          <div className="lf-result-block" data-lf-join-pending="true">
            <p className="lf-verdict" role="status">
              Joining…
            </p>
            <p className="lf-muted">{joinPending}</p>
            <div className="lf-actions-row">
              <button
                type="button"
                className="lf-btn lf-btn-small"
                data-lf-join-retry="true"
                disabled={runner.busy}
                onClick={submitJoin}
              >
                Retry
              </button>
              <button
                type="button"
                className="lf-btn lf-btn-small"
                onClick={() => {
                  setJoinPending(null);
                  runner.clear();
                }}
              >
                Edit invite
              </button>
            </div>
          </div>
        )}
        <form
          className="lf-form"
          data-lf-join-form="true"
          onSubmit={(event) => {
            event.preventDefault();
            submitJoin();
          }}
        >
          <label>
            <span>Invite link or code</span>
            <input
              aria-label="Invite link or code"
              data-lf-join-input="true"
              value={inviteInput}
              placeholder="summrise://join?… or the one-time code"
              autoComplete="off"
              spellCheck={false}
              disabled={runner.busy || joinPending !== null}
              onChange={(event) => setInviteInput(event.target.value)}
            />
            <span className="lf-muted lf-field-help">
              Paste the invite link an admin sent you (or the one-time code). The link is the only
              address the new machine needs; there is no separate address or peer id to type.
            </span>
          </label>
          <div className="lf-actions-row">
            <button
              type="submit"
              className="lf-btn lf-btn-primary"
              data-lf-join-submit="true"
              disabled={runner.busy || inviteInput.trim() === "" || joinPending !== null}
            >
              {busyAction === "join" ? "Joining…" : "Join group"}
            </button>
            <button type="button" className="lf-btn" onClick={() => go("group")}>
              Back
            </button>
          </div>
        </form>
      </section>
    );
  };

  const localGroupView = () => {
    const removedAt = status?.removedAtMs ?? null;
    return (
      <>
        {removed && (
          <div className="lf-result-block" data-lf-removed-notice="true">
            <p className="lf-verdict">Removed from the group</p>
            <p className="lf-muted">
              This machine was removed from group {groupName ?? ""}
              {removedAt !== null ? ` at ${formatMoment(removedAt)}` : ""}. Local data is kept. Re-joining
              needs a fresh invite from an admin.
            </p>
            <p className="lf-muted">
              Local machine tabs still work. This machine&rsquo;s group AI endpoint cannot forward for
              the group; a signed recovery change can re-admit it.
            </p>
          </div>
        )}
        {left && (
          <div className="lf-result-block" data-lf-left-notice="true">
            <p className="lf-verdict">Left the group</p>
            <p className="lf-muted">
              Left group {groupName ?? ""}. Local data is kept. Create or join a group whenever you
              want one again.
            </p>
          </div>
        )}
        {legacyPending && (
          <Warning testId="legacy-migration-pending">
            <strong>Old 2.2.0 host group on this machine.</strong> This machine was in a 2.2.0 host
            group. The old host authority is retired or being migrated; join the hostless group with
            a fresh invite once migration completes. This page makes no connection to the old group.
          </Warning>
        )}
        {runner.error !== null && (
          <GroupError message={runner.error.message} onRetry={runner.error.retry} action={errorAction(runner.error)} testId="group-error" />
        )}
        {runner.notice !== null && <Notice testId="group-notice">{runner.notice}</Notice>}

        <section className="lf-panel-section" aria-labelledby="lf-group-choices-title" data-lf-group-choices="true">
          <h3 id="lf-group-choices-title">This machine is not in a group</h3>
          <p className="lf-muted">
            Use it on its own, create a group on this machine, or join a group with an invite link or
            code from an admin. The page works locally either way.
          </p>
          <div className="lf-actions-row">
            <button type="button" className="lf-btn lf-btn-primary" data-lf-choice="alone" onClick={onClose}>
              Use this machine only
            </button>
            <button type="button" className="lf-btn" data-lf-choice="create" onClick={() => go("create")}>
              Create a group
            </button>
            <button type="button" className="lf-btn" data-lf-choice="join" onClick={() => go("join")}>
              Join a group
            </button>
            <button type="button" className="lf-btn" data-lf-choice="recovery" data-lf-open-recovery="true" onClick={() => go("recovery")}>
              Import signed recovery change
            </button>
          </div>
        </section>

        <section className="lf-panel-section" aria-labelledby="lf-local-anchor-title">
          <h4 id="lf-local-anchor-title">Recovery anchor</h4>
          <p className="lf-muted" data-lf-anchor-note="true">
            A group needs a recovery anchor: an offline Ed25519 key pair whose public key is pasted
            when the group is created and whose private key stays offline. Losing the anchor removes
            break-glass recovery; anchor compromise is root compromise. The page never holds the
            private key.
          </p>
          <AnchorToolingNote compact />
        </section>

        {(removed || left) && (
          <section className="lf-panel-section" aria-labelledby="lf-local-sync-title">
            <h4 id="lf-local-sync-title">Sync</h4>
            <p className="lf-muted">
              A removed or left machine can still run a bounded sync to discover the current group
              state, a removal or a recovery change.
            </p>
            <div className="lf-actions-row">
              <button type="button" className="lf-btn lf-btn-small" data-lf-sync-now="true" disabled={runner.busy} onClick={submitSync}>
                {busyAction === "sync" ? "Syncing…" : "Sync now"}
              </button>
            </div>
          </section>
        )}
      </>
    );
  };

  // ── Joined views ────────────────────────────────────────────────────────────────────────────

  const mcpView = () => {
    const origin = typeof window !== "undefined" && window.location ? window.location.origin : "";
    const local = localEndpoint ?? status?.mcp.local ?? (origin !== "" ? `${origin}/mcp` : "/mcp");
    const groupEp = groupEndpoint ?? status?.mcp.group ?? (origin !== "" ? `${origin}/mcp/all` : "/mcp/all");
    const pageEp = origin !== "" ? `${origin}/api/group/mcp` : "/api/group/mcp";
    return (
      <section className="lf-panel-section" aria-labelledby="lf-mcp-title">
        <h3 id="lf-mcp-title">MCP access</h3>
        <div className="lf-mcp-lines">
          <div>
            <span className="lf-label">MCP (this machine)</span>
            <code data-lf-mcp-local="true">{local}</code>
            <span className="lf-muted"> · install token</span>
          </div>
          <div>
            <span className="lf-label">Group MCP (this page)</span>
            <code data-lf-mcp-page="true">{pageEp}</code>
            <span className="lf-muted"> · remote machine tabs; each call goes directly from this machine to the target</span>
          </div>
          <div>
            <span className="lf-label">Group MCP (AI clients)</span>
            <code data-lf-mcp-group="true">{groupEp}</code>
            <span className="lf-muted"> · fleet token; reaches only the machines the token names</span>
          </div>
        </div>
        <p className="lf-muted">
          Tokens are AI-client credentials: the page itself needs no sign-in, and nothing here signs
          the operator in. A fleet token is minted by an admin under Fleet → Access with an explicit
          machine list; the page never uses it. No machine in the group routes another machine&rsquo;s
          calls.
        </p>
        <p className="lf-muted" data-lf-mcp-pilot="true">
          The group MCP path is a pilot on this candidate: the hostless group is the direction and is
          not deployed until cutover, and remote calls over the operator&rsquo;s private network can be
          slow or unreachable while the canary is being validated. A failed call names the target and
          the reason; the page does not retry it forever.
        </p>
      </section>
    );
  };

  const groupFactsView = () => {
    if (status === null) return null;
    return (
      <>
        <div className="lf-group-head">
          <span className="lf-pill lf-pill-ok" data-lf-joined-pill="true">
            {status.sync.state === "fresh" ? "Joined" : `Joined · ${syncStateLabel(status.sync.state)}`}
          </span>
          <span className="lf-muted">
            {thisDeviceName(status)} · {roleWord(status.role)} · {adminWord(admins.length)} · {memberWord(memberCount)}
          </span>
        </div>

        {runner.error !== null && (
          <GroupError message={runner.error.message} onRetry={runner.error.retry} action={errorAction(runner.error)} testId="group-error" />
        )}
        {runner.notice !== null && <Notice testId="group-notice">{runner.notice}</Notice>}

        {pendingAdminEntries.length > 0 && (
          <Warning testId="pending-acceptance-strip">
            {pendingAdminEntries.some((entry) => entry.kind === "recovery")
              ? "A recovery change includes this machine — review and accept it under Recovery."
              : "An admin change needs this machine's acceptance — review it under Pending admin changes."}{" "}
            <button
              type="button"
              className="lf-link lf-link-button"
              data-lf-review-acceptance="true"
              onClick={() => go(pendingAdminEntries.some((entry) => entry.kind === "recovery") ? "recovery" : "proposals")}
            >
              Review acceptance
            </button>
          </Warning>
        )}

        {adminConflict !== null && (
          <Warning testId="panel-admin-conflict">
            Admin changes are paused: two valid admin changes conflict. Only an anchor-signed recovery
            change resolves it; changes and invites from the retracted change were dropped and must be
            reissued.{" "}
            <button type="button" className="lf-link lf-link-button" data-lf-open-recovery="true" onClick={() => go("recovery")}>
              Open Recovery
            </button>
          </Warning>
        )}
        {adminConflict === null && recoveryNeeded && (
          <Warning testId="panel-recovery-needed">
            <strong>Recovery needed.</strong> {recoveryReasonText(status.recovery.reason)}{" "}
            <button type="button" className="lf-link lf-link-button" data-lf-open-recovery="true" onClick={() => go("recovery")}>
              Open Recovery
            </button>
          </Warning>
        )}
        {adminConflict === null && !recoveryNeeded && waitingForPeers && (
          <Warning testId="panel-waiting-for-peers">
            This machine is still a member of the group; no peer is reachable from here right now.
            Local tabs keep working and the cached group state is shown.
          </Warning>
        )}
        {adminConflict === null && !recoveryNeeded && !waitingForPeers && status.sync.state === "stale" && (
          <Warning testId="panel-out-of-sync">
            This machine has not merged the latest group state. Showing the last state it merged
            {status.sync.lastSyncedMs !== null ? ` (${formatMoment(status.sync.lastSyncedMs)})` : ""};
            pending changes may need to be reissued. Local tabs keep working. The group state is out
            of sync.
          </Warning>
        )}
        {adminConflict === null && !recoveryNeeded && !waitingForPeers && status.sync.state === "fresh" && status.sync.pendingOps > 0 && (
          <Warning testId="panel-out-of-sync">
            {status.sync.pendingOps} pending change{status.sync.pendingOps === 1 ? "" : "s"} may need
            to be reissued. Local tabs keep working. The group state is out of sync.
          </Warning>
        )}
        {status.sync.state === "syncing" && (
          <p className="lf-muted" role="status" data-lf-syncing="true">
            Syncing… this machine is merging the latest group state from its peers. Local tabs keep
            working.
          </p>
        )}

        <div className="lf-actions-row lf-sync-row" data-lf-sync-row="true">
          <button
            type="button"
            className="lf-btn lf-btn-small"
            data-lf-sync-now="true"
            disabled={runner.busy}
            onClick={submitSync}
          >
            {busyAction === "sync" ? "Syncing…" : "Sync now"}
          </button>
          <span className="lf-muted">
            {status.sync.lastSyncedMs !== null
              ? `Last merged ${formatMoment(status.sync.lastSyncedMs)}`
              : "No merge recorded yet"}
            {status.sync.reachablePeers !== null && status.sync.totalPeers !== null
              ? ` · ${status.sync.reachablePeers} of ${status.sync.totalPeers} peers reachable from this machine`
              : ""}
          </span>
        </div>

        <dl className="lf-facts" data-lf-group-facts="true">
          <div>
            <dt>Group ID</dt>
            <dd>
              <code data-lf-group-id="true">{groupId ?? "—"}</code>
            </dd>
          </div>
          <div>
            <dt>Group name</dt>
            <dd data-lf-group-name="true">{groupName ?? "—"}</dd>
          </div>
          <div>
            <dt>Your role</dt>
            <dd>
              <span data-lf-group-role="true">{roleWord(status.role)}</span>
            </dd>
          </div>
          <div>
            <dt>Admins</dt>
            <dd data-lf-group-admins="true">
              {admins.length > 0 ? admins.map((id) => deviceNameOf(status, id)).join(", ") : "—"}
            </dd>
          </div>
          <div>
            <dt>Members</dt>
            <dd data-lf-group-members="true">{memberWord(memberCount)}</dd>
          </div>
          <div>
            <dt>Sync</dt>
            <dd>
              <span data-lf-sync-state={status.sync.state}>{syncStateLabel(status.sync.state)}</span>
              {status.sync.lastSyncedMs !== null ? (
                <>
                  {" "}
                  · last merged {formatMoment(status.sync.lastSyncedMs)}
                </>
              ) : null}
            </dd>
          </div>
          <div>
            <dt>Recovery anchor</dt>
            <dd data-lf-anchor-state={status.anchor.configured ? "configured" : "missing"}>
              {status.anchor.configured ? (
                <>
                  <span className="lf-pill lf-pill-ok">Configured</span>
                  {status.anchor.fingerprint !== null && (
                    <>
                      {" "}
                      <code data-lf-anchor-fingerprint="true">{status.anchor.fingerprint}</code>
                    </>
                  )}
                </>
              ) : (
                <span className="lf-pill lf-pill-warn">Not configured</span>
              )}
            </dd>
          </div>
          <div>
            <dt>Token epoch</dt>
            <dd data-lf-token-epoch="true">{status.tokenEpoch !== null ? status.tokenEpoch : "—"}</dd>
          </div>
        </dl>

        {migration !== null && (
          <Warning testId="panel-migration">
            <strong>
              {migration.pilot ? "Pilot group · " : ""}Migrated from {migration.from ?? "a 2.2.0 host group"}
            </strong>
            {migration.epoch !== null ? ` · epoch ${migration.epoch}` : ""}
            {migration.bundleHash !== null ? ` · bundle ${shortDeviceName(migration.bundleHash)}` : ""}. Existing
            fleet tokens were carried over; device tokens were retired and must be re-minted as fleet
            tokens or replaced by local <code>/mcp</code>. The old host authority is not consulted.
          </Warning>
        )}
        {inviteReissueRequired && (
          <Warning testId="panel-invite-reissue">
            <strong>An admin change cleared the outstanding invite codes. Reissue them.</strong>
            {isAdmin ? (
              <>
                {" "}
                <button type="button" className="lf-link lf-link-button" data-lf-open-invites="true" onClick={() => go("add")}>
                  Open invites
                </button>
              </>
            ) : null}
          </Warning>
        )}
        {pendingProposalCount > 0 && !adminConflict && !recoveryNeeded && (
          <Warning testId="panel-pending-admin">
            Finish one admin change before starting another; a new admin change clears invites and may
            drop in-flight token/invite ops.{" "}
            <button type="button" className="lf-link lf-link-button" data-lf-open-proposals="true" onClick={() => go("proposals")}>
              Review pending admin changes
            </button>
          </Warning>
        )}

        <section className="lf-panel-section" aria-labelledby="lf-admin-policy-title" data-lf-admin-set="true">
          <h4 id="lf-admin-policy-title">Admins and policy</h4>
          <p className="lf-muted" data-lf-admin-warning="true">
            {adminSetWarning(admins.length)}
          </p>
          <dl className="lf-facts" data-lf-policy="true">
            {policyRows(status.policy).map((row) => (
              <div key={row.label}>
                <dt>{row.label}</dt>
                <dd>{row.value}</dd>
              </div>
            ))}
          </dl>
          <p className="lf-muted" data-lf-epoch-warning="true">
            Advancing the token epoch invalidates every existing fleet token and page grant — re-mint
            tokens. Epoch changes run from the group tooling; this page shows the epoch facts. Anchor
            recovery is signed offline with the anchor private key.
          </p>
        </section>

        <section className="lf-panel-section" aria-labelledby="lf-group-members-title">
          <h4 id="lf-group-members-title">Members</h4>
          {members.length === 0 ? (
            <p className="lf-muted">The group state lists no members.</p>
          ) : (
            <ul className="lf-member-list" data-lf-member-list="true">
              {members.map((member) => (
                <li key={member.id} data-lf-member-row={member.id}>
                  <span className="lf-member-name">{member.name}</span>
                  <span className={"lf-pill " + (member.role === "admin" ? "lf-pill-ok" : "lf-pill-neutral")}>
                    {roleWord(member.role)}
                  </span>
                  {(member.isSelf || member.id === thisId) && <span className="lf-tag">this machine</span>}
                  <code className="lf-member-id">{shortDeviceName(member.id)}</code>
                </li>
              ))}
            </ul>
          )}
        </section>

        <section className="lf-panel-section" aria-labelledby="lf-group-mcp-title">
          <h4 id="lf-group-mcp-title">MCP endpoints</h4>
          <div className="lf-mcp-lines">
            <div>
              <span className="lf-label">MCP (this machine)</span>
              <code data-lf-mcp-local="true">
                {localEndpoint ?? status.mcp.local ?? `${typeof window !== "undefined" ? window.location.origin : ""}/mcp`}
              </code>
              <span className="lf-muted"> · install token</span>
            </div>
            <div>
              <span className="lf-label">Group MCP</span>
              <code data-lf-mcp-group="true">
                {groupEndpoint ?? status.mcp.group ?? `${typeof window !== "undefined" ? window.location.origin : ""}/mcp/all`}
              </code>
              <span className="lf-muted"> · AI clients with a fleet token; reaches only the machines the token names</span>
            </div>
          </div>
          <p className="lf-muted" data-lf-mcp-note="true">
            The page&rsquo;s remote machine tabs call <code>/api/group/mcp</code> on this machine, which
            sends each call directly to the target. <code>/mcp/all</code> is for AI clients and carries
            fleet tokens only; the page never uses that token.
          </p>
        </section>

        <div className="lf-panel-actions" data-lf-admin-actions={isAdmin ? "true" : "false"}>
          {isAdmin && (
            <button type="button" className="lf-btn" data-lf-action="invite" onClick={() => go("add")}>
              Invite a machine
            </button>
          )}
          {isAdmin && (
            <button type="button" className="lf-btn" data-lf-action="promote" onClick={() => go("promote")}>
              Promote member
            </button>
          )}
          {isAdmin && (
            <button type="button" className="lf-btn" data-lf-action="remove" onClick={() => go("remove")}>
              Remove machine
            </button>
          )}
          <button type="button" className="lf-btn" data-lf-action="proposals" onClick={() => go("proposals")}>
            Pending admin changes
            {pendingBadge > 0 && <span className="lf-pill lf-pill-warn" data-lf-pending-badge="true">{pendingBadge} pending</span>}
          </button>
          {!isAdmin && (
            <button type="button" className="lf-btn" data-lf-action="pair" onClick={() => go("pair")}>
              Pair this machine as admin
            </button>
          )}
          <button type="button" className="lf-btn" data-lf-action="recovery" onClick={() => go("recovery")}>
            Recovery
          </button>
          {isAdmin && (
            <button type="button" className="lf-btn" data-lf-action="rename" onClick={() => go("rename")}>
              Rename group
            </button>
          )}
          <button type="button" className="lf-btn lf-btn-danger" data-lf-action="leave" onClick={() => go("leave")}>
            Leave group
          </button>
        </div>
        {!isAdmin && (
          <p className="lf-gated-note" data-lf-gated-note="true">
            An admin can do this: invite a machine, promote or remove machines, rename the group and
            sign admin changes. This machine is a member: group info and Fleet are read-only for
            administration. To make this machine an admin, ask an admin for a pairing code and choose
            Pair this machine as admin.
          </p>
        )}
      </>
    );
  };

  const addView = () => {
    if (!isAdmin) {
      return (
        <>
          <p className="lf-gated-note" data-lf-gated-note="true">Only a group admin can create or revoke invites. An admin can do this.</p>
          <div className="lf-actions-row">
            <button type="button" className="lf-btn" onClick={() => go("group")}>
              ← Group panel
            </button>
          </div>
        </>
      );
    }
    if (status === null || derived === null) return null;
    return (
      <LocalInvites
        status={status}
        groupView={derived}
        fetchFn={fetchFn}
        onChanged={OUTER_REFRESH}
        onBack={() => go("group")}
        onOpenProposals={() => go("proposals")}
      />
    );
  };

  const proposalsView = () => {
    if (status === null || derived === null) return null;
    return (
      <LocalProposals
        status={status}
        groupView={derived}
        fetchFn={fetchFn}
        onChanged={OUTER_REFRESH}
        onOpenRecovery={() => go("recovery")}
        onBack={() => go("group")}
      />
    );
  };

  const recoveryView = () => {
    if (status === null) {
      return (
        <>
          {readFailed && (
            <GroupError
              message={`Could not read this machine's group state: ${readReason ?? "no answer"}. Local machine tabs still work.`}
              onRetry={onRetryStatus}
              testId="recovery-status-error"
            />
          )}
          {!readFailed && (
            <p className="lf-muted" role="status">
              Reading this machine&rsquo;s group state…
            </p>
          )}
        </>
      );
    }
    const viewModel = derived ?? deriveGroupView(status, { readFailed, readReason });
    return (
      <LocalRecovery
        status={status}
        groupView={viewModel}
        fetchFn={fetchFn}
        onChanged={OUTER_REFRESH}
        onRetryStatus={onRetryStatus}
        onBack={() => go("group")}
      />
    );
  };

  const promoteView = () => {
    if (status === null) return null;
    const promotable = members.filter((member) => member.role !== "admin" && member.id !== thisId);
    return (
      <>
        <button type="button" className="lf-back" onClick={() => go("group")}>
          ← Group panel
        </button>
        <h3>Promote a member to admin</h3>
        {!isAdmin ? (
          <>
            <p className="lf-gated-note" data-lf-gated-note="true">
              Only a group admin can promote a member. To make this machine an admin, ask an admin for
              a pairing code and redeem it under Pair this machine as admin.
            </p>
            <div className="lf-actions-row">
              <button type="button" className="lf-btn lf-btn-primary" onClick={() => go("pair")}>
                Pair this machine as admin
              </button>
            </div>
          </>
        ) : (
          <>
            <p className="lf-muted">
              Pick a current member; there is no id to type. Promoting a member is an admin change:
              the target must accept on their machine and the admins must meet the quorum before it
              applies. A pairing code only finds the request — it does not grant admin.
            </p>
            {runner.error !== null && (
              <GroupError message={runner.error.message} onRetry={runner.error.retry} action={errorAction(runner.error)} testId="promote-error" />
            )}
            {runner.notice !== null && <Notice testId="promote-notice">{runner.notice}</Notice>}
            {promotable.length === 0 ? (
              <p className="lf-muted" data-lf-promote-empty="true">
                Every current member is already an admin. Invite another machine first.
              </p>
            ) : (
              <form
                className="lf-form"
                data-lf-promote-form="true"
                onSubmit={(event) => {
                  event.preventDefault();
                  submitPromote(false);
                }}
              >
                <label>
                  <span>Member to promote</span>
                  <select
                    aria-label="Member to promote"
                    data-lf-promote-target="true"
                    value={selectedPromote}
                    disabled={runner.busy}
                    onChange={(event) => setSelectedPromote(event.target.value)}
                  >
                    <option value="">Choose a member</option>
                    {promotable.map((member) => (
                      <option key={member.id} value={member.id}>
                        {member.name} ({roleWord(member.role)})
                      </option>
                    ))}
                  </select>
                </label>
                <div className="lf-actions-row">
                  <button
                    type="submit"
                    className="lf-btn lf-btn-primary"
                    data-lf-promote-submit="true"
                    disabled={runner.busy || selectedPromote === "" || adminConflict !== null || recoveryNeeded}
                  >
                    {busyAction === "promote" ? "Proposing…" : "Promote member"}
                  </button>
                  <button
                    type="button"
                    className="lf-btn"
                    data-lf-promote-pair-submit="true"
                    disabled={runner.busy || selectedPromote === "" || adminConflict !== null || recoveryNeeded}
                    onClick={() => submitPromote(true)}
                  >
                    {busyAction === "pair-promote" ? "Issuing code…" : "Promote with pairing code"}
                  </button>
                </div>
              </form>
            )}
            {promoteResult !== null && (
              <div className="lf-result-block" data-lf-promote-result="true" data-lf-promote-applied={promoteResult.applied ? "true" : "false"}>
                <p className="lf-verdict">
                  {promoteResult.applied
                    ? `Promotion of ${promoteResult.targetName} was applied.`
                    : `Promotion proposed for ${promoteResult.targetName}.`}
                </p>
                {!promoteResult.applied && (
                  <p className="lf-muted">
                    {promoteResult.proposal !== null && !promoteResult.proposal.targetAccepted
                      ? `Waiting for ${promoteResult.targetName} to accept on their machine.`
                      : "Waiting for the target's acceptance and the admins' signatures."}
                    {promoteResult.proposal !== null && promoteResult.proposal.missingSigners.length > 0
                      ? ` Missing signatures: ${joinNames(promoteResult.proposal.missingSigners.map((id) => deviceNameOf(status, id)))}.`
                      : ""}
                  </p>
                )}
                {promoteResult.pairingCode !== null && (
                  <div className="lf-code-result" data-lf-pair-code="true">
                    <h4>Pairing code for {promoteResult.targetName}</h4>
                    <p>
                      <code data-lf-pair-code-value="true">{promoteResult.pairingCode}</code>{" "}
                      <CopyButton text={promoteResult.pairingCode} label="Copy code" hook="pair-code" />
                    </p>
                    <p className="lf-muted">{expirySentence(promoteResult.pairingExpiresMs)}</p>
                    <p className="lf-muted">
                      Give this code to the target machine to enter under Pair this machine as admin.
                      The code only finds the request; it does not grant admin — the target still
                      accepts and the admins still sign.
                    </p>
                    <p className="lf-muted" data-lf-pair-waiting="true">
                      Waiting for the target to accept.
                    </p>
                  </div>
                )}
              </div>
            )}
            {pendingAdminEntries.length > 0 && (
              <div className="lf-actions-row">
                <button type="button" className="lf-btn" onClick={() => go("proposals")}>
                  Review pending admin changes
                </button>
              </div>
            )}
          </>
        )}
      </>
    );
  };

  const pairView = () => {
    return (
      <>
        <button type="button" className="lf-back" onClick={() => go("group")}>
          ← Group panel
        </button>
        <h3>Pair this machine as admin</h3>
        <p className="lf-muted">
          Enter the one-time pairing code an admin gives you. The code only finds the request; it
          does not grant admin. This machine still accepts the promotion, and the role applies only
          after the admins&rsquo; fence is published and merged here.
        </p>
        {isAdmin && (
          <p className="lf-muted" data-lf-pair-already-admin="true">
            This machine is already a group admin.
          </p>
        )}
        {runner.error !== null && (
          <GroupError message={runner.error.message} onRetry={runner.error.retry} action={errorAction(runner.error)} testId="pair-error" />
        )}
        {runner.notice !== null && <Notice testId="pair-notice">{runner.notice}</Notice>}
        {pairRedeemed !== null && (
          <div className="lf-result-block" data-lf-pair-redeemed="true" data-lf-pair-applied={pairRedeemed.applied ? "true" : "false"}>
            <p className="lf-verdict">
              {pairRedeemed.applied
                ? "Code accepted and the device applied the promotion."
                : "Code accepted — this machine's acceptance is recorded."}
            </p>
            <p className="lf-muted">
              {pairRedeemed.applied
                ? "The group state here updates after the change is merged."
                : "This machine is not an admin until the remaining admins sign and the fence is applied. The code never grants admin by itself."}
            </p>
            <div className="lf-actions-row">
              <button type="button" className="lf-btn lf-btn-small" onClick={() => go("proposals")}>
                Review pending admin changes
              </button>
            </div>
          </div>
        )}
        <form
          className="lf-form"
          onSubmit={(event) => {
            event.preventDefault();
            submitRedeem();
          }}
        >
          <label>
            <span>Pairing code</span>
            <input
              aria-label="Pairing code"
              data-lf-pair-code-input="true"
              value={pairCode}
              placeholder="Code from an admin"
              autoComplete="off"
              spellCheck={false}
              disabled={runner.busy}
              onChange={(event) => setPairCode(event.target.value)}
            />
          </label>
          <div className="lf-actions-row">
            <button type="submit" className="lf-btn lf-btn-primary" data-lf-pair-redeem="true" disabled={runner.busy || pairCode.trim() === ""}>
              {busyAction === "redeem" ? "Redeeming…" : "Redeem pairing code"}
            </button>
            <button type="button" className="lf-btn" onClick={() => go("proposals")}>
              Review pending admin changes
            </button>
          </div>
        </form>
      </>
    );
  };

  const removeView = () => {
    if (status === null) return null;
    if (!isAdmin) {
      return (
        <>
          <button type="button" className="lf-back" onClick={() => go("group")}>
            ← Group panel
          </button>
          <p className="lf-gated-note" data-lf-gated-note="true">Only a group admin can remove a machine. An admin can do this.</p>
        </>
      );
    }
    const candidates = members.filter((member) => member.id !== thisId);
    const target = candidates.find((member) => member.id === selectedRemove) ?? null;
    return (
      <>
        <button type="button" className="lf-back" onClick={() => go("group")}>
          ← Group panel
        </button>
        <h3>Remove a machine</h3>
        <p className="lf-muted">
          Pick a current member; there is no id to type. Removing this machine is not available here
          — use Leave group for this machine.
        </p>
        {runner.error !== null && (
          <GroupError message={runner.error.message} onRetry={runner.error.retry} action={errorAction(runner.error)} testId="remove-error" />
        )}
        {runner.notice !== null && <Notice testId="remove-notice">{runner.notice}</Notice>}
        {candidates.length === 0 ? (
          <p className="lf-muted" data-lf-remove-empty="true">
            There are no other machines in this group to remove.
          </p>
        ) : (
          <form
            className="lf-form"
            data-lf-remove-form="true"
            onSubmit={(event) => {
              event.preventDefault();
              submitRemove();
            }}
          >
            <label>
              <span>Machine to remove</span>
              <select
                aria-label="Machine to remove"
                data-lf-remove-target="true"
                value={selectedRemove}
                disabled={runner.busy}
                onChange={(event) => setSelectedRemove(event.target.value)}
              >
                <option value="">Choose a machine</option>
                {candidates.map((member) => (
                  <option key={member.id} value={member.id}>
                    {member.name} ({roleWord(member.role)})
                  </option>
                ))}
              </select>
            </label>
            {target !== null && target.role === "admin" && (
              <Warning testId="remove-admin-warning">
                {admins.length <= 2 ? (
                  <>
                    <strong>Removing {target.name} from admins needs the offline recovery anchor.</strong>{" "}
                    With one or two admins, no admin change can remove an admin; the device answers{" "}
                    <code>anchor_recovery_required</code>. Export the chain-proof recovery head under
                    Recovery (or run <code>anchor-head --proof-out</code>), prepare and sign a
                    recovery proposal offline, and import the signed change. When a removal does
                    apply, the token epoch advances: existing fleet tokens stop working and must be
                    re-minted. The target keeps its local data and needs a fresh invite to re-join.
                  </>
                ) : (
                  <>
                    Removing admin {target.name} requires the other admins&rsquo; signatures and
                    advances the token epoch when applied: existing fleet tokens stop working and
                    must be re-minted. The target keeps its local data and needs a fresh invite to
                    re-join.
                  </>
                )}
              </Warning>
            )}
            {target !== null && target.role !== "admin" && (
              <Warning testId="remove-member-warning">
                Removing {target.name} tombstones the fleet tokens scoped to this machine (the count
                is reported after the removal), keeps its local data, and needs a fresh invite from
                an admin to re-join. Other token scopes are unaffected.
              </Warning>
            )}
            <div className="lf-actions-row">
              <button
                type="submit"
                className="lf-btn lf-btn-danger"
                data-lf-remove-submit="true"
                disabled={runner.busy || target === null}
              >
                {busyAction === "remove" ? "Removing…" : "Remove machine"}
              </button>
              <button type="button" className="lf-btn" onClick={() => go("group")}>
                Cancel
              </button>
            </div>
          </form>
        )}
        {removeResult !== null && (
          <div className="lf-result-block" data-lf-remove-result="true" data-lf-remove-kind={removeResult.kind} data-lf-remove-applied={removeResult.applied ? "true" : "false"}>
            <p className="lf-verdict">
              {removeResult.applied || removeResult.kind === "member"
                ? `Removed ${removeResult.name}.`
                : `Removal of ${removeResult.name} is a pending admin change.`}
            </p>
            {removeResult.kind === "admin" && !removeResult.applied ? (
              <p className="lf-muted">
                This machine stays an admin until the fence applies.
                {removeResult.missing.length > 0
                  ? ` Waiting for another admin: ${joinNames(removeResult.missing.map((id) => deviceNameOf(status, id)))}.`
                  : ""}{" "}
                When applied, the token epoch advances and existing fleet tokens must be re-minted.
              </p>
            ) : (
              <p className="lf-muted">
                {removeResult.kind === "admin"
                  ? `The token epoch advanced — existing fleet tokens must be re-minted. ${removeResult.name} keeps its local data and needs a fresh invite to re-join.`
                  : `${removeResult.revocations} fleet token${removeResult.revocations === 1 ? "" : "s"} revoked. ${removeResult.name} keeps its local data and needs a fresh invite to re-join.`}
              </p>
            )}
            {removeResult.pendingSync && (
              <p className="lf-muted" data-lf-remove-pending-sync="true">
                Removal applied here; other machines enforce it as they sync.
              </p>
            )}
            {removeResult.kind === "admin" && !removeResult.applied && (
              <div className="lf-actions-row">
                <button type="button" className="lf-btn lf-btn-small" onClick={() => go("proposals")}>
                  Review pending admin changes
                </button>
              </div>
            )}
          </div>
        )}
      </>
    );
  };

  const renameView = () => {
    if (!isAdmin) {
      return (
        <>
          <button type="button" className="lf-back" onClick={() => go("group")}>
            ← Group panel
          </button>
          <p className="lf-gated-note" data-lf-gated-note="true">Only a group admin can rename the group. An admin can do this.</p>
        </>
      );
    }
    return (
      <>
        <button type="button" className="lf-back" onClick={() => go("group")}>
          ← Group panel
        </button>
        <h3>Rename group</h3>
        <p className="lf-muted">
          The new name updates the topbar chip, the rail footer and every page that names the group.
        </p>
        {runner.error !== null && (
          <GroupError message={runner.error.message} onRetry={runner.error.retry} action={errorAction(runner.error)} testId="rename-error" />
        )}
        {runner.notice !== null && <Notice testId="rename-notice">{runner.notice}</Notice>}
        <form
          className="lf-form"
          onSubmit={(event) => {
            event.preventDefault();
            submitRename();
          }}
        >
          <label>
            <span>Group name</span>
            <input
              aria-label="New group name"
              data-lf-rename-input="true"
              value={renameTo}
              maxLength={64}
              autoComplete="off"
              disabled={runner.busy}
              onChange={(event) => setRenameTo(event.target.value)}
            />
          </label>
          <div className="lf-actions-row">
            <button
              type="submit"
              className="lf-btn lf-btn-primary"
              data-lf-rename-submit="true"
              disabled={runner.busy || renameTo.trim() === "" || renameTo.trim() === (groupName ?? "")}
            >
              {busyAction === "rename" ? "Saving…" : "Save group name"}
            </button>
            <button type="button" className="lf-btn" onClick={() => go("group")}>
              Cancel
            </button>
          </div>
        </form>
      </>
    );
  };

  const leaveView = () => {
    const soleAdmin = isAdmin && admins.length <= 1;
    return (
      <>
        <button type="button" className="lf-back" onClick={() => go("group")}>
          ← Group panel
        </button>
        <h3>Leave group &ldquo;{groupName ?? "group"}&rdquo;?</h3>
        {isAdmin ? (
          <>
            <p className="lf-muted">
              As an admin, leaving is an admin change the other admins must sign. This machine stays
              in the group until the fence is applied; when it applies, this machine returns to Local
              only, local data stays here, and the token epoch advances so existing fleet tokens must
              be re-minted.
            </p>
            {soleAdmin && (
              <Warning testId="sole-admin-warning">
                <strong>You are the only admin.</strong> Promote another admin first, or use anchor
                recovery to recover the group without this machine. The device refuses with{" "}
                <code>sole_admin_anchor_required</code>.
              </Warning>
            )}
          </>
        ) : (
          <p className="lf-muted">
            This machine leaves the group and returns to Local only. Its local data, sessions and
            files stay here; the Fleet pages disappear and group AI tokens stop reaching it.
          </p>
        )}
        {runner.error !== null && (
          <GroupError message={runner.error.message} onRetry={runner.error.retry} action={errorAction(runner.error)} testId="leave-error" />
        )}
        {runner.notice !== null && <Notice testId="leave-notice">{runner.notice}</Notice>}
        {leftPending && (
          <div className="lf-result-block" data-lf-leave-pending="true">
            <p className="lf-verdict">Leave is pending co-signatures</p>
            <p className="lf-muted">
              This machine remains in the group until the fence is applied; members keep reading the
              current state until then.
            </p>
            <div className="lf-actions-row">
              <button type="button" className="lf-btn lf-btn-small" onClick={() => go("proposals")}>
                Review pending admin changes
              </button>
            </div>
          </div>
        )}
        <div className="lf-actions-row">
          <button
            type="button"
            className="lf-btn lf-btn-danger"
            data-lf-leave-confirm="true"
            disabled={runner.busy}
            onClick={submitLeave}
          >
            {busyAction === "leave" ? "Leaving…" : "Confirm leave"}
          </button>
          <button type="button" className="lf-btn" onClick={() => go("group")}>
            Cancel
          </button>
        </div>
      </>
    );
  };

  // ── Render ──────────────────────────────────────────────────────────────────────────────────

  const content = (): ReactNode => {
    if (sub === "mcp") return mcpView();
    if (sub === "create") return createView();
    if (sub === "join") return joinView();
    if (sub === "recovery") return recoveryView();
    if (status === null) {
      return (
        <>
          {readFailed && (
            <GroupError
              message={`Could not read this machine's group state: ${readReason ?? "no answer"}. Local machine tabs still work.`}
              onRetry={onRetryStatus}
              testId="status-error"
            />
          )}
          {!readFailed && (
            <p className="lf-muted" role="status">
              Reading this machine&rsquo;s group state…
            </p>
          )}
        </>
      );
    }
    if (!joined) {
      return localGroupView();
    }
    switch (sub) {
      case "add":
        return addView();
      case "proposals":
        return proposalsView();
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
    <Modal title={panelTitle(sub, joined, groupName)} onClose={onClose} initialFocus={closeRef}>
      <div className="lf-group-panel" data-lf-group-panel="true" data-lf-panel-view={sub}>
        {runner.busy && (
          <p className="sr-only" role="status">
            Working…
          </p>
        )}
        {content()}
        <div className="lf-modal-foot">
          <button type="button" className="lf-btn" ref={closeRef} onClick={onClose}>
            Close
          </button>
        </div>
      </div>
    </Modal>
  );
}
