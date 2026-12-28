/**
 * Small shared pieces of the hostless group panel: error sentences, the action runner, copy
 * helpers and anchor facts. Kept out of `LocalGroup.tsx` so `LocalInvites`, `LocalProposals` and
 * `LocalRecovery` can use them without importing the panel that renders them.
 *
 * Every action here draws one of three honest outcomes: the device's own answer, a named refusal
 * with the next step, or a local refusal that sends nothing. Nothing optimistically paints a state
 * the device has not confirmed.
 */
import { useCallback, useRef, useState, type ReactNode } from "react";
import type { HostlessActionResult, HostlessFailure, HostlessRead } from "../localApi";
import { groupErrorOf } from "../localApi";
import type { AdminConflict, HostlessAnchor, HostlessPolicy, HostlessStatus, PendingAcceptance } from "./localGroupModel";
import { shortDeviceName } from "./localGroupModel";

/** Where the operator reads the offline anchor tooling and runbook (slice 5). */
export const ANCHOR_TOOLING_URL = "https://github.com/SilasVale/summrise/blob/main/docs/QUICKSTART.md";
/** The offline command the create sheet names so the operator can generate the anchor without a link. */
export const ANCHOR_KEYGEN_COMMAND = "summrise-device hostless-genesis anchor-keygen --out <offline-dir>";
/** Canonical head export from an honest member's synced data (alternative to the page's plain head JSON). */
export const ANCHOR_HEAD_COMMAND =
  "summrise-device hostless-genesis anchor-head --data <synced-member-data> --out canonical-head.json --proof-out canonical-head-proof.json";
/** Builds the unsigned recovery proposal from the chain proof and the member/admin/anchor spec. */
export const ANCHOR_PREPARE_COMMAND =
  "summrise-device hostless-genesis anchor-prepare --prev-fence canonical-head-proof.json --out recovery-proposal.json";
export const ANCHOR_SIGN_COMMAND =
  "summrise-device hostless-genesis anchor-sign --fence recovery-proposal.json --prev-fence canonical-head-proof.json --seed-file anchor.seed --out signed-recovery-fence.json";
export const ANCHOR_VERIFY_COMMAND =
  "summrise-device hostless-genesis anchor-verify --fence signed-recovery-fence.json --prev-fence canonical-head-proof.json --import-out recovery-import-wrapper.json --blob-out recovery-import.blob";

export type PanelError = { message: string; code?: string | null; retry?: () => void };

export type FailureDescription = {
  code: string | null;
  status: number;
  retryAfterMs: number | null;
  message: string;
  /** True when trying the same action again can succeed (rate limit, unreachable, timeout, storage). */
  retryable: boolean;
  /** True when the next step is the Recovery panel (conflict, anchor, lost admin). */
  recovery: boolean;
  /** True when the next step is the pending admin changes list. */
  proposals: boolean;
  /** True when the next step is Leave (cannot remove self / last admin / sole admin). */
  leave: boolean;
  /** True when the next step is Join (invite cleared/expired/already used/binding mismatch). */
  rejoin: boolean;
};

/**
 * The page's one sentence for each hostless error code (§2.5). A code names the condition and the
 * next step; the server's own sentence is only used when the code is one this build does not know.
 */
const CODE_SENTENCES: Record<string, string> = {
  invalid_request: "The request was not valid. Nothing was changed.",
  invalid_name: "Enter a group name (1–64 characters). Nothing was changed.",
  invalid_code: "That pairing code is not valid or has expired.",
  invalid_anchor:
    "A 64-hex recovery anchor public key is required. Generate one with the offline anchor tool; this page only takes the public key.",
  invalid_invite: "That does not look like an invite link or code. Paste the link an admin sent you.",
  invalid_blob: "That is not a valid signed reply blob. Nothing was imported.",
  invalid_recovery_blob: "That is not a valid signed recovery change. Nothing was applied.",
  invalid_limit: "The request limit was not valid. Nothing was changed.",
  device_in_wrapper: "This build does not accept that request. Nothing was changed.",
  unsupported_authority: "That authority is retired for hostless groups. Nothing was changed.",
  host_address_retired:
    "That is not an invite. Paste the invite link or code an admin sent you; this machine joins through the invite, not an address.",
  explicit_scope_required: "Choose at least one machine — the all-machines scope is retired.",
  stale_epoch: "This machine's group key epoch is stale. Sync the group state and try again.",
  unknown_token: "The group credential was refused. Sync the group state and try again.",
  invalid_token: "The group credential was refused. Sync the group state and try again.",
  unsupported_credential: "The group credential is not one this build accepts. Sync and try again.",
  admin_required: "Only a group admin can do that on this group.",
  not_a_member: "This machine is not a member of that group any more. Sync the group state or check the group.",
  not_eligible: "This machine is not an eligible signer for that admin change.",
  not_in_recovery: "This machine is not named in the pending recovery change.",
  not_target: "That change targets a different machine, so this machine cannot accept it.",
  legacy_grant_refused: "An older grant from the 2.2.0 group was refused. Sync the group state and try again.",
  unknown_device: "No current member matches that machine. Refresh the group state and try again.",
  no_such_token: "That token no longer exists. Refresh the list.",
  no_such_invite: "That invite no longer exists. Refresh the list.",
  no_such_proposal: "That admin change no longer exists. Refresh the list.",
  no_such_fence: "That recovery change no longer exists. Refresh the recovery state.",
  invite_not_found: "This invite was not found on the machine you reached. Check the link or ask an admin for a fresh invite.",
  invite_not_synced: "The machine you reached has not merged this invite yet — try the other peer or Retry.",
  join_unreachable:
    "No bootstrap peer from the invite could be reached from this machine. Check the private network or ask an admin for a fresh invite with new hints.",
  group_service_unavailable: "The group service is not available on this build yet. Nothing was changed.",
  target_unreachable: "That machine is unreachable from this machine right now. Local tabs and other machines are unaffected.",
  no_peer_route: "No route to that machine is known from here right now. Retry when the peer is reachable.",
  not_joined: "This machine is not in a group.",
  already_in_group: "This machine already belongs to a group. Leave that group before creating or joining another.",
  already_member: "This machine is already a member of that group.",
  already_admin: "That machine is already an admin.",
  group_exists: "This machine already holds a group state. Nothing was changed.",
  invite_expired: "This invite has expired. Ask an admin to create a new one.",
  invite_already_used: "This invite was already used. Ask an admin to create a new one.",
  invite_cleared: "An admin change cleared the outstanding invite codes. Ask an admin to reissue the invite.",
  invite_binding_mismatch: "This invite is bound to a different machine. Ask an admin for an invite for this machine.",
  group_mismatch: "This invite belongs to a different group than the one this machine knows.",
  verification_failed: "The group's genesis or fence signatures did not verify. Nothing was joined.",
  admin_change_in_progress: "Another admin change is pending. Finish one admin change before starting another.",
  admin_conflict:
    "Admin changes are paused: two valid admin changes at the same generation conflict. Only an anchor-signed recovery change resolves it.",
  recovery_required: "Admin changes are paused until an anchor-signed recovery change is imported.",
  anchor_recovery_required:
    "Removing an admin in a group with one or two admins needs the offline recovery anchor. Export the chain-proof recovery head under Recovery (or run anchor-head --proof-out), prepare and sign a recovery proposal offline with the anchor tools, and import the signed change.",
  sole_admin_anchor_required: "You are the only admin. Promote another admin first, or use anchor recovery to leave.",
  last_admin: "The group must keep at least one admin; promote another admin first.",
  cannot_remove_self: "Use Leave group to remove this machine.",
  state_cap_reached: "The group is at its cap for that item. Remove or revoke one first.",
  not_synced: "This machine has not merged the latest group state yet. Sync and try again.",
  fence_advanced: "The group changed since this admin change was created. Re-read the group state and propose it again.",
  snapshot_mismatch: "This change's group state does not match this machine's canonical state. Nothing was applied.",
  stale_prev_fence:
    "This recovery change is based on an older group state, not the current canonical head. Export a fresh chain proof from an honest member (anchor-head --proof-out) and prepare and sign it again.",
  recovery_import_json_invalid:
    "That looks like JSON but is not valid JSON. Paste the signed recovery fence JSON from anchor-sign, the anchor-verify wrapper JSON, or a base64url recovery blob. Nothing was imported.",
  recovery_import_not_fence:
    "That JSON is not a signed recovery fence or a proof wrapper. Paste the signed fence JSON from anchor-sign, the anchor-verify wrapper JSON, or a base64url blob. Nothing was imported.",
  recovery_import_not_blob:
    "That is neither a signed recovery fence JSON, a proof wrapper, nor a base64url recovery blob. Paste the JSON file anchor-sign or anchor-verify wrote, or the blob. Nothing was imported.",
  anchor_signature_invalid: "The recovery change's anchor signature did not verify. Nothing was applied.",
  wrong_anchor: "This recovery change was signed by a key that is not this group's recovery anchor. Nothing was applied.",
  wrong_group: "This change belongs to a different group. Nothing was applied.",
  already_applied: "This change was already applied.",
  already_signed: "This machine already signed that admin change.",
  already_published: "This admin change was already published; it cannot be withdrawn.",
  already_used: "That invite was already used; it cannot be revoked.",
  already_accepted: "This machine already accepted that change.",
  recovery_already_pending: "A different recovery change is already pending. Finish or resolve it first.",
  expired: "This change has expired. Propose it again if it is still needed.",
  withdrawn: "This change was withdrawn. No change was applied.",
  declined: "The target declined this change.",
  not_signed: "That blob does not carry enough signatures yet. Send it back to an admin to sign.",
  payload_too_large: "The request is too large; reduce the payload and try again.",
  rate_limited: "Too many attempts. Wait a moment and try again.",
  storage_error: "The group state could not be saved or read on this machine. Nothing was changed; Retry, and check the device's data directory if it keeps failing.",
  internal_error: "The group request failed on this machine. Nothing was changed; Retry.",
  timeout: "The group request timed out. Nothing was changed; Retry.",
  group_admin_cap: "The group's admin cap is reached; remove an admin before promoting another."
};

const RECOVERY_CODES = new Set([
  "admin_conflict",
  "recovery_required",
  "anchor_recovery_required",
  "sole_admin_anchor_required",
  "last_admin"
]);
const PROPOSAL_CODES = new Set(["admin_change_in_progress"]);
const REJOIN_CODES = new Set([
  "invite_expired",
  "invite_already_used",
  "invite_cleared",
  "invite_binding_mismatch",
  "group_mismatch",
  "invite_not_found",
  "invalid_invite"
]);
const RETRYABLE_CODES = new Set([
  "invite_not_synced",
  "join_unreachable",
  "target_unreachable",
  "no_peer_route",
  "not_synced",
  "rate_limited",
  "storage_error",
  "internal_error",
  "timeout",
  "group_service_unavailable"
]);

/** Tolerant readers for an action's JSON value (the contract is the source; these never throw). */
export function asRecord(value: unknown): Record<string, unknown> {
  return value !== null && typeof value === "object" ? (value as Record<string, unknown>) : {};
}

export function strField(value: unknown, key: string): string | null {
  const raw = asRecord(value)[key];
  return typeof raw === "string" && raw.trim() !== "" ? raw.trim() : null;
}

export function boolField(value: unknown, key: string): boolean | null {
  const raw = asRecord(value)[key];
  return typeof raw === "boolean" ? raw : null;
}

export function numField(value: unknown, key: string): number | null {
  const raw = asRecord(value)[key];
  return typeof raw === "number" && Number.isFinite(raw) ? raw : null;
}

export function stringList(value: unknown, key: string): string[] {
  const raw = asRecord(value)[key];
  return Array.isArray(raw) ? raw.filter((entry): entry is string => typeof entry === "string" && entry !== "") : [];
}

/** Whether a code's next step is the Recovery panel. */
export function isRecoveryCode(code: string | null | undefined): boolean {
  return code !== null && code !== undefined && RECOVERY_CODES.has(code);
}

/** Whether a code's next step is the Join sheet (fresh invite / reissue). */
export function isRejoinCode(code: string | null | undefined): boolean {
  return code !== null && code !== undefined && REJOIN_CODES.has(code);
}

function withRetryAfter(sentence: string, retryAfterMs: number | null): string {
  if (retryAfterMs === null || retryAfterMs <= 0) return sentence;
  const seconds = Math.max(1, Math.round(retryAfterMs / 1000));
  return `${sentence} Retry in about ${seconds} second${seconds === 1 ? "" : "s"}.`;
}

/**
 * One failure → the sentence, the next step and whether Retry makes sense. `groupErrorOf` is the
 * single extraction point so a read, an action and a legacy-shaped result map the same way.
 */
export function describeFailure(
  result: HostlessFailure | HostlessRead<unknown> | HostlessActionResult,
  fallbackReason = ""
): FailureDescription {
  const info = groupErrorOf(result);
  if (info === null) {
    return { code: null, status: 0, retryAfterMs: null, message: "Nothing was changed.", retryable: false, recovery: false, proposals: false, leave: false, rejoin: false };
  }
  const code = info.code;
  // A fresh device has no ledger to verify the signed fence's previous head; a raw signed fence
  // alone cannot be imported there, and the node says so in its detail. Say what to paste instead.
  if (code === "invalid_recovery_blob" && /chain proof|no group state/i.test(info.reason)) {
    return {
      code,
      status: info.status,
      retryAfterMs: null,
      message:
        "This machine has no group state yet, so a raw signed fence alone cannot be verified here. Paste the proof wrapper or base64url blob that anchor-verify --import-out/--blob-out wrote, or join with a fresh invite. Nothing was applied.",
      retryable: false,
      recovery: false,
      proposals: false,
      leave: false,
      rejoin: false
    };
  }
  if (code !== null && CODE_SENTENCES[code] !== undefined) {
    return {
      code,
      status: info.status,
      retryAfterMs: info.retryAfterMs,
      message: withRetryAfter(CODE_SENTENCES[code], info.retryAfterMs),
      retryable: RETRYABLE_CODES.has(code),
      recovery: RECOVERY_CODES.has(code),
      proposals: PROPOSAL_CODES.has(code),
      leave: code === "cannot_remove_self" || code === "last_admin",
      rejoin: REJOIN_CODES.has(code)
    };
  }
  if (result.kind === "unavailable") {
    return {
      code: "unavailable",
      status: info.status,
      retryAfterMs: null,
      message: "The group service is not available on this build yet. Nothing was changed.",
      retryable: false,
      recovery: false,
      proposals: false,
      leave: false,
      rejoin: false
    };
  }
  const serverSentence = info.reason.trim();
  const saysSomething = serverSentence !== "" && !/^HTTP \d+/i.test(serverSentence);
  const sentence = saysSomething ? serverSentence : fallbackReason;
  const base = sentence !== "" ? `${sentence.replace(/\.?$/, ".")} Nothing was changed.` : `The group request failed (HTTP ${info.status}). Nothing was changed.`;
  return {
    code,
    status: info.status,
    retryAfterMs: info.retryAfterMs,
    message: withRetryAfter(base, info.retryAfterMs),
    retryable: info.status === 0 || info.status === 429 || info.status >= 500,
    recovery: info.status === 409 && (code === null || code === "admin_conflict" || code === "recovery_required"),
    proposals: code === "admin_change_in_progress",
    leave: false,
    rejoin: false
  };
}

/** One failure result as the panel's error entry: named sentence, next step, optional Retry. */
export function panelErrorOf(
  result: HostlessFailure | HostlessRead<unknown> | HostlessActionResult,
  fallback = "",
  retry?: () => void
): PanelError {
  const failure = describeFailure(result, fallback);
  return {
    message: failure.message,
    code: failure.code,
    retry: failure.retryable ? retry : undefined
  };
}

/** One action's busy/error/notice state with a hard guard against a second submit while in flight. */
export type ActionRunner = {
  busy: boolean;
  error: PanelError | null;
  notice: string | null;
  setError: (error: PanelError | null) => void;
  setNotice: (notice: string | null) => void;
  clear: () => void;
  run: (work: () => Promise<void>) => Promise<boolean>;
};

export function useActionRunner(): ActionRunner {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<PanelError | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const busyRef = useRef(false);
  const run = useCallback(async (work: () => Promise<void>): Promise<boolean> => {
    if (busyRef.current) return false;
    busyRef.current = true;
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      await work();
      return true;
    } finally {
      busyRef.current = false;
      setBusy(false);
    }
  }, []);
  const clear = useCallback(() => {
    setError(null);
    setNotice(null);
  }, []);
  return { busy, error, notice, setError, setNotice, clear, run };
}

/** The panel's one error block: the sentence, an optional Retry, an optional next-step button. */
export function GroupError({
  message,
  onRetry,
  retryLabel = "Retry",
  action,
  testId = "true"
}: {
  message: string;
  onRetry?: () => void;
  retryLabel?: string;
  action?: ReactNode;
  testId?: string;
}) {
  return (
    <div className="lf-error lf-group-error" role="alert" data-lf-group-error={testId}>
      <p>{message}</p>
      {(onRetry !== undefined || action !== undefined) && (
        <span className="lf-actions-row lf-error-actions">
          {action}
          {onRetry !== undefined && (
            <button type="button" className="lf-btn lf-btn-small" data-lf-error-retry="true" onClick={onRetry}>
              {retryLabel}
            </button>
          )}
        </span>
      )}
    </div>
  );
}

export function Notice({ children, testId = "true" }: { children: ReactNode; testId?: string }) {
  return (
    <p className="lf-notice" role="status" data-lf-notice={testId}>
      {children}
    </p>
  );
}

export function Warning({ children, testId = "true" }: { children: ReactNode; testId?: string }) {
  return (
    <div className="lf-warning" role="note" data-lf-warning={testId}>
      {children}
    </div>
  );
}

/** Copy `text` and say honestly whether the browser let us. Never throws, never logs the text. */
export async function copyText(text: string): Promise<boolean> {
  try {
    const clipboard = typeof navigator !== "undefined" ? navigator.clipboard : undefined;
    if (clipboard !== undefined && typeof clipboard.writeText === "function") {
      await clipboard.writeText(text);
      return true;
    }
  } catch {
    /* the fallback below is the honest answer */
  }
  return false;
}

/** A button that copies one secret-free string (invite code/link, anchor key, blob) and reports it. */
export function CopyButton({ text, label, hook }: { text: string; label: string; hook?: string }) {
  const [state, setState] = useState<"idle" | "copied" | "manual">("idle");
  const onCopy = async () => {
    const ok = await copyText(text);
    setState(ok ? "copied" : "manual");
  };
  return (
    <span className="lf-copy">
      <button
        type="button"
        className="lf-btn lf-btn-small"
        data-lf-copy={hook}
        onClick={() => {
          void onCopy();
        }}
      >
        {state === "copied" ? "Copied" : label}
      </button>
      {state === "manual" && (
        <span className="lf-muted" role="status">
          Copy is not available in this browser — select the text and copy it.
        </span>
      )}
    </span>
  );
}

/** `2026-12-18 19:30` in the operator's local zone: one spelling for a moment in notices and expiry notes. */
export function formatMoment(ms: number | null): string {
  if (ms === null) return "an unknown time";
  const date = new Date(ms);
  const pad = (value: number): string => String(value).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

/** How long an invite or proposal has left, in the panel's one vocabulary. */
export function expirySentence(expiresAtMs: number | null, nowMs: number = Date.now()): string {
  if (expiresAtMs === null) return "Single use; it expires shortly.";
  const left = expiresAtMs - nowMs;
  if (left <= 0) return `Expired at ${formatMoment(expiresAtMs)}.`;
  const minutes = Math.max(1, Math.round(left / 60_000));
  return `Expires in about ${minutes} minute${minutes === 1 ? "" : "s"} (${formatMoment(expiresAtMs)}).`;
}

/** The device id of this machine, or null when the status does not carry it. */
export function thisDeviceIdOf(status: HostlessStatus | null): string | null {
  if (status === null) return null;
  const self = status.members.find((member) => member.isSelf);
  return status.thisDeviceId ?? self?.id ?? null;
}

/** A member's display name from the canonical list; short id when the list does not name it. */
export function deviceNameOf(status: HostlessStatus | null, deviceId: string | null): string {
  if (deviceId === null || deviceId === "") return "an unknown machine";
  const member = status?.members.find((row) => row.id === deviceId);
  if (member !== undefined && member.name !== "") return member.name;
  return shortDeviceName(deviceId);
}

/** The name of this machine from the canonical list, falling back to the raw id. */
export function thisDeviceName(status: HostlessStatus | null): string {
  const id = thisDeviceIdOf(status);
  if (id === null) return "this machine";
  const self = status?.members.find((member) => member.id === id);
  return self?.name ?? shortDeviceName(id);
}

/** Names joined for a sentence: "A, B and C". */
export function joinNames(names: readonly string[]): string {
  if (names.length === 0) return "";
  if (names.length === 1) return names[0];
  if (names.length === 2) return `${names[0]} and ${names[1]}`;
  return `${names.slice(0, -1).join(", ")} and ${names[names.length - 1]}`;
}

/** Why recovery is needed, in the one sentence the panel and Recovery both use. */
export function recoveryReasonText(reason: string | null | undefined): string {
  switch (reason) {
    case "admin_conflict":
      return "Two valid admin changes at the same generation conflict, so admin changes are paused at the previous group state. Only an anchor-signed recovery change resolves it.";
    case "anchor_required":
      return "This admin change needs the offline recovery anchor. Export the chain-proof recovery head under Recovery (or run anchor-head --proof-out), prepare and sign a recovery proposal offline with the anchor tools, and import the signed change.";
    case "lost_admin":
      return "The admins needed for this change are lost or offline. Export the chain-proof recovery head under Recovery (or run anchor-head --proof-out), prepare and sign a recovery proposal offline with the anchor tools, and import the signed change.";
    default:
      return "The group needs an anchor-signed recovery change before admin changes can continue.";
  }
}

/** The admin-set tradeoff in one sentence, by current admin count (§1.2 row 8). */
export function adminSetWarning(adminCount: number): string {
  if (adminCount <= 1) {
    return "You are the only admin. Normal admin changes work, but removing or leaving this admin needs the offline recovery anchor. Promote a second and third admin before inviting many machines.";
  }
  if (adminCount === 2) {
    return "Two admins: every admin change needs both signatures, and neither admin can remove the other without the offline recovery anchor. Promote a third admin for one-loss tolerance.";
  }
  if (adminCount === 3) {
    return "Three admins: removing one needs the other two signatures, so one lost or compromised admin can be removed without the anchor.";
  }
  return `${adminCount} admins: removing one needs signatures from a majority of the other admins.`;
}

/** Policy facts as short rows; every value is the canonical policy or "not set". */
export function policyRows(policy: HostlessPolicy | null): { label: string; value: string }[] {
  if (policy === null) return [{ label: "Policy", value: "Not reported by this build" }];
  const rows: { label: string; value: string }[] = [];
  if (policy.memberPageDestructive !== null) {
    rows.push({
      label: "Member destructive tools",
      value: policy.memberPageDestructive ? "Allowed on the page" : "Not allowed on the page"
    });
  }
  if (policy.inviteTtlS !== null) rows.push({ label: "Invite lifetime", value: `${Math.round(policy.inviteTtlS / 60)} min` });
  if (policy.pageGrantTtlS !== null) {
    rows.push({ label: "Page grant lifetime", value: `${Math.round(policy.pageGrantTtlS / 60)} min` });
  }
  if (policy.maxMembers !== null) rows.push({ label: "Member cap", value: String(policy.maxMembers) });
  if (policy.maxInvites !== null) rows.push({ label: "Live invite cap", value: String(policy.maxInvites) });
  if (policy.maxTokens !== null) rows.push({ label: "Fleet token cap", value: String(policy.maxTokens) });
  return rows.length === 0 ? [{ label: "Policy", value: "Not reported by this build" }] : rows;
}

/**
 * The anchor facts every anchor surface shows: configured state, fingerprint and the public key.
 * The public key and fingerprint are not secrets; the private key never appears on this page.
 */
export function AnchorFacts({ anchor, status: statusProp }: { anchor: HostlessAnchor; status?: HostlessStatus | null }) {
  return (
    <dl className="lf-facts lf-anchor-facts" data-lf-anchor-facts="true">
      <div>
        <dt>Recovery anchor</dt>
        <dd data-lf-anchor-state={anchor.configured ? "configured" : "missing"}>
          {anchor.configured ? (
            <>
              <span className="lf-pill lf-pill-ok">Configured</span>
              {anchor.fingerprint !== null && (
                <>
                  {" "}
                  <code data-lf-anchor-fingerprint="true">{anchor.fingerprint}</code>
                </>
              )}
            </>
          ) : (
            <span className="lf-pill lf-pill-warn">Not configured</span>
          )}
        </dd>
      </div>
      {anchor.configured && anchor.pubkey !== null && (
        <div>
          <dt>Anchor public key</dt>
          <dd>
            <code data-lf-anchor-pubkey="true">{anchor.pubkey}</code>
          </dd>
        </div>
      )}
      {statusProp?.group?.id !== undefined && statusProp.group.id !== null && (
        <div>
          <dt>Group ID</dt>
          <dd>
            <code data-lf-group-id="true">{statusProp.group.id}</code>
          </dd>
        </div>
      )}
    </dl>
  );
}

/** The offline-anchor instructions and link the create sheet and Recovery panel both show. */
export function AnchorToolingNote({ compact = false }: { compact?: boolean }) {
  return (
    <div className="lf-anchor-note" data-lf-anchor-help="true">
      <p className="lf-muted">
        <strong>Recovery anchor:</strong> an offline Ed25519 key pair held by you, not by any
        machine. Generate it on the offline medium with the offline anchor tool:{" "}
        <code>{ANCHOR_KEYGEN_COMMAND}</code>. Keep <code>anchor.seed</code> offline and paste only
        the public key here; the group stores only that public key.
      </p>
      {!compact && (
        <p className="lf-muted">
          Losing the anchor removes break-glass recovery (normal admin changes continue by
          quorum); anchor compromise is root compromise. The page never generates, shows or stores
          the anchor private key — there is no in-page keygen and no create-without-anchor.
        </p>
      )}
      <p className="lf-muted" data-lf-anchor-flow="true">
        Break-glass recovery runs <code>anchor-head --proof-out</code> (or the page&rsquo;s exported
        chain-proof <code>recovery_head</code> blob) → <code>anchor-prepare</code> →{" "}
        <code>anchor-sign</code> → <code>anchor-verify</code>; a bare{" "}
        <code>canonical-head.json</code> is display-only, not a chain proof. Paste the raw signed
        fence JSON (member with the ledger) or the <code>anchor-verify</code> wrapper/blob (fresh or
        removed machine) into Recovery. <code>anchor-sign</code> only signs the prepared proposal;
        it never builds the fence on its own.
      </p>
      <p className="lf-muted">
        <a className="lf-link" href={ANCHOR_TOOLING_URL} target="_blank" rel="noreferrer">
          Offline anchor tool and runbook
        </a>{" "}
        (slice-5 tooling; <code>docs/QUICKSTART.md</code>).
      </p>
    </div>
  );
}

/** The deadlock facts both the admin-changes panel and Recovery show, candidate by candidate. */
export function AdminConflictBlock({
  conflict,
  anchorConfigured,
  onOpenRecovery,
  actionsDisabled = false,
  status = null
}: {
  conflict: AdminConflict;
  anchorConfigured: boolean;
  onOpenRecovery?: () => void;
  actionsDisabled?: boolean;
  /** When given, candidate targets and eligible signers are named from the canonical member list. */
  status?: HostlessStatus | null;
}) {
  return (
    <section className="lf-panel-section lf-conflict" aria-labelledby="lf-conflict-title" data-lf-admin-conflict="true">
      <h3 id="lf-conflict-title">Admin changes are paused: two valid admin changes conflict</h3>
      <p className="lf-muted">
        Two valid admin changes at the same generation have different eligible signer sets. The
        group stays at the previous state; admin changes are paused until an anchor-signed recovery
        change resolves the conflict. Changes and invites carried by the retracted admin change
        were dropped and must be reissued.
      </p>
      <dl className="lf-facts">
        {conflict.generation !== null && (
          <div>
            <dt>Generation</dt>
            <dd>{conflict.generation}</dd>
          </div>
        )}
        {conflict.baseFenceId !== null && (
          <div>
            <dt>Base fence</dt>
            <dd>
              <code>{conflict.baseFenceId}</code>
            </dd>
          </div>
        )}
        <div>
          <dt>Resolution</dt>
          <dd>{conflict.resolution === "anchor_recovery" ? "Anchor-signed recovery change only" : conflict.resolution}</dd>
        </div>
      </dl>
      {conflict.candidates.length > 0 && (
        <ul className="lf-candidate-list" data-lf-conflict-candidates="true">
          {conflict.candidates.map((candidate) => (
            <li key={candidate.recordId}>
              <code>{candidate.recordId}</code>
              <span className="lf-tag">{candidate.reason}</span>
              {candidate.targetDeviceId !== null && (
                <span className="lf-muted">target {deviceNameOf(status, candidate.targetDeviceId)}</span>
              )}
              {candidate.eligibleSigners.length > 0 && (
                <span className="lf-muted">
                  eligible signers: {candidate.eligibleSigners.map((id) => deviceNameOf(status, id)).join(", ")}
                </span>
              )}
            </li>
          ))}
        </ul>
      )}
      {!anchorConfigured ? (
        <Warning testId="no-anchor-conflict">
          No recovery anchor is on record. This conflict cannot be resolved by the anchor — restore
          from backup or create a new group.
        </Warning>
      ) : (
        <div className="lf-actions-row">
          {onOpenRecovery !== undefined && (
            <button type="button" className="lf-btn lf-btn-primary" data-lf-open-recovery="true" onClick={onOpenRecovery}>
              Open Recovery
            </button>
          )}
          {actionsDisabled && (
            <span className="lf-muted">Admin actions stay disabled until the recovery change is applied.</span>
          )}
        </div>
      )}
    </section>
  );
}

/** The pending-acceptance entries the page must not drop when the proposals read fails. */
export function adminAcceptanceEntries(
  status: HostlessStatus,
  incomingFromProposals: readonly PendingAcceptanceLike[]
): PendingAcceptanceLike[] {
  const out: PendingAcceptanceLike[] = [];
  const seen = new Set<string>();
  for (const row of incomingFromProposals) {
    if (row.kind === "recovery") continue;
    const key = row.proposalId ?? row.fenceId ?? row.summary;
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(row);
  }
  for (const entry of status.pendingAcceptance) {
    if (entry.kind === "recovery") continue;
    const key = entry.proposalId ?? entry.fenceId ?? entry.summary;
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(entry);
  }
  return out;
}

export type PendingAcceptanceLike = {
  kind: string;
  proposalId: string | null;
  fenceId: string | null;
  fromName: string | null;
  summary: string;
  expiresAtMs: number | null;
};

/** The summary of the recovery acceptance this machine owes, from status or the recovery view. */
export function recoveryAcceptanceOf(
  status: HostlessStatus,
  pending?: { fenceId: string; needsMyAcceptance: boolean; missingAcceptance: { id: string; name: string }[] } | null
): { fenceId: string | null; missing: { id: string; name: string }[]; summary: string } | null {
  const fromStatus = status.recovery.pending;
  const fromPending = status.pendingAcceptance.find((entry) => entry.kind === "recovery") ?? null;
  const fenceId = pending?.fenceId ?? fromStatus?.fenceId ?? fromPending?.fenceId ?? null;
  const needs = pending?.needsMyAcceptance === true || fromStatus?.needsMyAcceptance === true || fromPending !== null;
  if (!needs || fenceId === null) return null;
  return {
    fenceId,
    missing: pending?.missingAcceptance ?? fromStatus?.missingAcceptance ?? [],
    summary: fromPending?.summary ?? "An anchor recovery change includes this machine"
  };
}

/** Map a `PendingAcceptance` row into the prompt shape the proposals panel renders. */
export function pendingAcceptanceOf(entry: PendingAcceptance): PendingAcceptanceLike {
  return {
    kind: entry.kind,
    proposalId: entry.proposalId,
    fenceId: entry.fenceId,
    fromName: entry.fromName,
    summary: entry.summary,
    expiresAtMs: entry.expiresAtMs
  };
}
