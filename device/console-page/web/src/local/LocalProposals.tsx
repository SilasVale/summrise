/**
 * Pending admin changes, co-signing and target acceptance, plus the deadlock explanation.
 *
 * One admin change at a time: the list shows every proposal the device reports (pending and
 * recent), who has signed, who is missing, whether the target accepted, and what the device says
 * the state is. Sign, accept, decline, withdraw and import never paint "Applied" on their own —
 * the row says what the device's list says after the action, and the notice is only what the
 * action's own answer confirmed.
 */
import { useCallback, useEffect, useRef, useState } from "react";
import type { FetchLike, HostlessActionResult, HostlessFailure, HostlessRead } from "../localApi";
import {
  acceptProposal,
  declineProposal,
  exportProposalBlob,
  importProposalBlob,
  proposalFromAction,
  readHostlessProposals,
  signProposal,
  withdrawProposal
} from "../localApi";
import type { GroupView, HostlessProposals, HostlessStatus } from "./localGroupModel";
import { shortDeviceName } from "./localGroupModel";
import {
  AdminConflictBlock,
  CopyButton,
  GroupError,
  Notice,
  Warning,
  adminAcceptanceEntries,
  describeFailure,
  deviceNameOf,
  expirySentence,
  isRecoveryCode,
  joinNames,
  panelErrorOf,
  recoveryAcceptanceOf,
  recoveryReasonText,
  thisDeviceIdOf,
  useActionRunner,
  type PendingAcceptanceLike
} from "./LocalGroupShared";

export type LocalProposalsProps = {
  status: HostlessStatus;
  groupView: GroupView;
  fetchFn: FetchLike;
  onChanged: () => void | Promise<void>;
  onOpenRecovery: () => void;
  onBack: () => void;
};

const PENDING_STATES = new Set(["pending_signatures", "pending_acceptance", "ready_to_publish"]);

function isPendingState(state: string): boolean {
  return PENDING_STATES.has(state);
}

function proposalStateLabel(state: string): string {
  switch (state) {
    case "pending_signatures":
      return "Waiting for signatures";
    case "pending_acceptance":
      return "Waiting for target acceptance";
    case "ready_to_publish":
      return "Ready to publish";
    case "published":
    case "applied":
      return "Applied";
    case "expired":
      return "Expired";
    case "withdrawn":
      return "Withdrawn";
    case "superseded":
      return "Superseded";
    case "dropped_by_fence":
      return "Dropped by a later admin change";
    case "declined":
      return "Declined by the target";
    default:
      return state;
  }
}

function proposalStateTone(state: string): string {
  if (state === "published" || state === "applied") return "lf-pill-ok";
  if (isPendingState(state)) return "lf-pill-warn";
  return "lf-pill-neutral";
}

function blockedLabel(reason: string | null): string | null {
  switch (reason) {
    case "admin_conflict":
      return "Blocked: two admin changes conflict; only anchor recovery resolves it.";
    case "recovery_required":
      return "Blocked: recovery is needed before admin changes continue.";
    case "fence_advanced":
      return "Blocked: the group moved past this change; propose it again.";
    case "expired":
      return "Blocked: this change expired.";
    case null:
      return null;
    default:
      return `Blocked: ${reason}`;
  }
}

function asRecord(value: unknown): Record<string, unknown> {
  return value !== null && typeof value === "object" ? (value as Record<string, unknown>) : {};
}

function strField(value: unknown, key: string): string | null {
  const raw = asRecord(value)[key];
  return typeof raw === "string" && raw.trim() !== "" ? raw.trim() : null;
}

function boolField(value: unknown, key: string): boolean | null {
  const raw = asRecord(value)[key];
  return typeof raw === "boolean" ? raw : null;
}

function stringList(value: unknown, key: string): string[] {
  const raw = asRecord(value)[key];
  return Array.isArray(raw) ? raw.filter((entry): entry is string => typeof entry === "string" && entry !== "") : [];
}

/** The target's acceptance sentence for one row. */
function targetAcceptanceSentence(proposal: { targetAccepted: boolean; targetName: string | null; state: string }): string {
  if (proposal.targetAccepted) return "Target accepted";
  if (proposal.state === "expired" || proposal.state === "withdrawn" || proposal.state === "declined" || proposal.state === "dropped_by_fence") {
    return "Target did not accept";
  }
  return `Waiting for ${proposal.targetName ?? "the target"} to accept`;
}

type ExportResult = { proposalId: string; blob: string };

export function LocalProposals({ status, groupView, fetchFn, onChanged, onOpenRecovery, onBack }: LocalProposalsProps) {
  const isAdmin = groupView.isAdmin;
  const runner = useActionRunner();
  const [data, setData] = useState<HostlessProposals | null>(null);
  const [loadState, setLoadState] = useState<"loading" | "ready" | "failed">("loading");
  const [loadFailure, setLoadFailure] = useState<{ message: string; code: string | null; retryable: boolean } | null>(null);
  const [reloadKey, setReloadKey] = useState(0);
  const [busyAction, setBusyAction] = useState<string | null>(null);
  const [exported, setExported] = useState<ExportResult | null>(null);
  const [importBlob, setImportBlob] = useState("");
  const alive = useRef(true);
  useEffect(
    () => () => {
      alive.current = false;
    },
    []
  );

  const load = useCallback(async () => {
    setLoadState("loading");
    const result = await readHostlessProposals(fetchFn);
    if (!alive.current) return;
    if (result.kind === "ok") {
      setData(result.value);
      setLoadState("ready");
      setLoadFailure(null);
      return;
    }
    const failure = describeFailure(result);
    setLoadState("failed");
    setLoadFailure({ message: failure.message, code: failure.code, retryable: failure.retryable });
  }, [fetchFn]);

  useEffect(() => {
    void load();
  }, [load, reloadKey, status.updatedAtMs, status.sync.pendingProposals, status.sync.lastSyncedMs]);

  const refresh = useCallback(async () => {
    setReloadKey((key) => key + 1);
    await onChanged();
  }, [onChanged]);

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

  const fail = (
    result: HostlessFailure | HostlessRead<unknown> | HostlessActionResult,
    fallback: string,
    retry?: () => void
  ) => {
    runner.setError(panelErrorOf(result, fallback, retry));
  };

  const conflict = groupView.adminConflict ?? status.sync.adminConflict;
  const adminPaused = conflict !== null || groupView.recoveryNeeded;
  const thisId = thisDeviceIdOf(status);
  const recoveryPendingMine = recoveryAcceptanceOf(status) !== null;
  const recoveryPendingAny = recoveryPendingMine || status.recovery.pending !== null || status.pendingAcceptance.some((entry) => entry.kind === "recovery");

  const incomingFromProposals: PendingAcceptanceLike[] = (data?.incoming ?? [])
    .filter((proposal) => proposal.needsMyAcceptance && proposal.kind !== "recovery")
    .map((proposal) => ({
      kind: proposal.kind,
      proposalId: proposal.proposalId,
      fenceId: proposal.fenceId,
      fromName: proposal.proposedBy,
      summary: proposal.summary,
      expiresAtMs: proposal.expiresMs
    }));
  const incoming = adminAcceptanceEntries(status, incomingFromProposals);
  const rows = (data?.proposals ?? [])
    .filter((proposal) => proposal.kind !== "recovery")
    .slice()
    .sort((a, b) => Number(isPendingState(b.state)) - Number(isPendingState(a.state)));
  const pendingCount = rows.filter((row) => isPendingState(row.state)).length;

  const doesNotNeedAcceptance = !isAdmin && loadState === "failed" && (loadFailure?.code === "admin_required" || loadFailure?.message.includes("Only a group admin"));

  const accept = (entry: PendingAcceptanceLike) => {
    const proposalId = entry.proposalId;
    if (proposalId === null) {
      runner.setError({
        message: "This pending acceptance did not carry a proposal id. Refresh the group state and try again.",
        code: "invalid_request"
      });
      return;
    }
    withBusy(`accept:${proposalId}`, async () => {
      const result = await acceptProposal(proposalId, fetchFn);
      if (result.kind !== "ok") {
        fail(result, "Could not accept this admin change.", () => accept(entry));
        return;
      }
      const applied = boolField(result.value, "applied") === true;
      const state = strField(result.value, "state");
      const targetAccepted = boolField(result.value, "target_accepted") === true;
      if (applied || state === "applied" || state === "published") {
        runner.setNotice(
          "Acceptance recorded and the device applied the change. The group state here updates after it is merged."
        );
      } else if (state === "pending_signatures" || targetAccepted || state === null) {
        runner.setNotice(
          "Acceptance recorded. This machine is not an admin until the remaining admins sign and the change is applied."
        );
      } else {
        runner.setNotice("Acceptance recorded. The group state has not changed yet; refresh to check.");
      }
      await refresh();
    });
  };

  const decline = (entry: PendingAcceptanceLike) => {
    const proposalId = entry.proposalId;
    if (proposalId === null) {
      runner.setError({ message: "This pending acceptance did not carry a proposal id. Refresh the group state and try again." });
      return;
    }
    withBusy(`decline:${proposalId}`, async () => {
      const result = await declineProposal(proposalId, fetchFn);
      if (result.kind !== "ok") {
        fail(result, "Could not decline this admin change.", () => decline(entry));
        return;
      }
      runner.setNotice("Promotion declined. No role changed; an admin can propose again.");
      await refresh();
    });
  };

  const sign = (proposal: HostlessProposals["proposals"][number]) => {
    withBusy(`sign:${proposal.proposalId}`, async () => {
      const result = await signProposal(proposal.proposalId, fetchFn);
      if (result.kind !== "ok") {
        fail(result, "Could not sign this admin change.", () => sign(proposal));
        return;
      }
      const value = result.value;
      const applied = boolField(value, "applied") === true;
      const state = strField(value, "state");
      const missing = stringList(value, "missing_signers");
      const targetAccepted = boolField(value, "target_accepted") === true || proposal.targetAccepted;
      if (applied || state === "applied" || state === "published") {
        runner.setNotice("Signature recorded and the device applied the change. The group state here updates after it is merged.");
      } else if (state === "pending_acceptance" || (missing.length === 0 && !targetAccepted)) {
        runner.setNotice(`Signature recorded. Waiting for ${proposal.targetName ?? "the target"} to accept.`);
      } else if (missing.length > 0) {
        const names = missing.map((id) => deviceNameOf(status, id));
        runner.setNotice(`Signature recorded. Waiting for another admin: ${joinNames(names)}.`);
      } else if (state === "ready_to_publish") {
        runner.setNotice("Signature recorded. The change is ready to publish; the group state updates after it is applied.");
      } else {
        runner.setNotice("Signature recorded. Waiting for another admin.");
      }
      await refresh();
    });
  };

  const withdraw = (proposal: HostlessProposals["proposals"][number]) => {
    withBusy(`withdraw:${proposal.proposalId}`, async () => {
      const result = await withdrawProposal(proposal.proposalId, fetchFn);
      if (result.kind !== "ok") {
        fail(result, "Could not withdraw this admin change.", () => withdraw(proposal));
        return;
      }
      runner.setNotice("Proposal withdrawn. No change was applied.");
      if (exported?.proposalId === proposal.proposalId) setExported(null);
      await refresh();
    });
  };

  const exportBlob = (proposal: HostlessProposals["proposals"][number]) => {
    withBusy(`export:${proposal.proposalId}`, async () => {
      const result = await exportProposalBlob(proposal.proposalId, fetchFn);
      if (result.kind !== "ok") {
        fail(result, "Could not export this admin change for offline signing.", () => exportBlob(proposal));
        return;
      }
      const blob = typeof result.value === "string" ? result.value : strField(result.value, "blob");
      if (blob === null || blob === "") {
        fail(
          { kind: "failed", status: 0, reason: "the export answered without a blob", code: "invalid_blob", retryAfterMs: null },
          "The export answered without a blob."
        );
        return;
      }
      setExported({ proposalId: proposal.proposalId, blob });
      runner.setNotice("Blob exported. Send it to an offline admin to sign; import their signed reply below.");
    });
  };

  const importReply = () => {
    const blob = importBlob.trim();
    if (blob === "") return;
    withBusy("import", async () => {
      const result = await importProposalBlob(blob, fetchFn);
      if (result.kind !== "ok") {
        fail(result, "Could not import the signed reply.", () => importReply());
        return;
      }
      const value = result.value;
      const applied = boolField(value, "applied") === true;
      const state = strField(value, "state");
      const missing = stringList(value, "missing_signers");
      const parsed = proposalFromAction(value);
      if (applied || state === "applied" || state === "published") {
        runner.setNotice("Signed reply imported and the device applied the change. The group state here updates after it is merged.");
      } else if (state === "pending_acceptance" || (parsed !== null && !parsed.targetAccepted && state !== "pending_signatures")) {
        runner.setNotice("Signed reply imported. Waiting for the target's acceptance.");
      } else if (missing.length > 0) {
        const names = missing.map((id) => deviceNameOf(status, id));
        runner.setNotice(`Signed reply imported. Waiting for another admin: ${joinNames(names)}.`);
      } else {
        runner.setNotice("Signed reply imported; the group state has not changed yet. Refresh to check.");
      }
      setImportBlob("");
      await refresh();
    });
  };

  const errorAction =
    runner.error !== null && isRecoveryCode(runner.error.code) ? (
      <button type="button" className="lf-btn lf-btn-small" onClick={onOpenRecovery}>
        Open Recovery
      </button>
    ) : undefined;

  return (
    <div className="lf-proposals" data-lf-proposals="true">
      <button type="button" className="lf-back" onClick={onBack}>
        ← Group panel
      </button>
      <h3>Pending admin changes</h3>

      {conflict !== null && (
        <AdminConflictBlock
          conflict={conflict}
          anchorConfigured={status.anchor.configured}
          onOpenRecovery={onOpenRecovery}
          actionsDisabled
          status={status}
        />
      )}
      {conflict === null && groupView.recoveryNeeded && (
        <Warning testId="proposals-recovery-needed">
          <strong>Recovery needed.</strong> {recoveryReasonText(status.recovery.reason)}{" "}
          <button type="button" className="lf-link lf-link-button" onClick={onOpenRecovery}>
            Open Recovery
          </button>
        </Warning>
      )}
      {recoveryPendingAny && (
        <Warning testId="proposals-recovery-pending">
          {recoveryPendingMine
            ? "A recovery change includes this machine — review and accept it under Recovery."
            : "A recovery change is pending — review it under Recovery."}{" "}
          <button type="button" className="lf-link lf-link-button" onClick={onOpenRecovery}>
            Open Recovery
          </button>
        </Warning>
      )}
      {isAdmin && !adminPaused && (
        <Warning testId="proposals-one-at-a-time">
          Finish one admin change before starting another; a second conflicting change at the same
          generation requires anchor recovery.
          {pendingCount > 0 ? ` A change is already pending (${pendingCount}); finish it before starting another.` : ""}
        </Warning>
      )}

      {runner.error !== null && (
        <GroupError message={runner.error.message} onRetry={runner.error.retry} action={errorAction} testId="proposals-error" />
      )}
      {runner.notice !== null && <Notice testId="proposals-notice">{runner.notice}</Notice>}

      {/* The device's own pending-acceptance entries survive a failed proposals read. */}
      {incoming.length > 0 && (
        <section className="lf-panel-section lf-acceptance" aria-labelledby="lf-acceptance-title" data-lf-incoming-acceptance="true">
          <h3 id="lf-acceptance-title">An admin change needs this machine&rsquo;s acceptance</h3>
          {incoming.map((entry) => {
            const asker = entry.fromName !== null ? (status.members.find((member) => member.id === entry.fromName)?.name ?? entry.fromName) : "An admin";
            const headline =
              entry.kind === "admin_add"
                ? `${asker} asked to make this machine an admin`
                : entry.summary !== ""
                  ? entry.summary
                  : `${asker} proposed an admin change`;
            const key = entry.proposalId ?? entry.fenceId ?? headline;
            return (
              <div key={key} className="lf-result-block" data-lf-acceptance-row={entry.proposalId ?? "unknown"}>
                <p className="lf-verdict" data-lf-acceptance-headline="true">
                  {headline}
                </p>
                {entry.kind === "admin_add" && entry.summary !== "" && entry.summary !== headline && (
                  <p className="lf-muted">{entry.summary}</p>
                )}
                <p className="lf-muted">
                  Admin powers include inviting and removing machines, renaming the group and signing
                  admin changes. Accepting is a local operator action on this machine; the change
                  applies only after the admins&rsquo; fence is published and merged here. A pairing code
                  only finds the request — it does not grant admin.
                </p>
                {entry.expiresAtMs !== null && <p className="lf-muted">{expirySentence(entry.expiresAtMs)}</p>}
                <div className="lf-actions-row">
                  <button
                    type="button"
                    className="lf-btn lf-btn-primary"
                    data-lf-proposal-accept={entry.proposalId ?? ""}
                    disabled={runner.busy || entry.proposalId === null || adminPaused}
                    onClick={() => accept(entry)}
                  >
                    {busyAction === `accept:${entry.proposalId}` ? "Accepting…" : "Accept"}
                  </button>
                  <button
                    type="button"
                    className="lf-btn"
                    data-lf-proposal-decline={entry.proposalId ?? ""}
                    disabled={runner.busy || entry.proposalId === null || adminPaused}
                    onClick={() => decline(entry)}
                  >
                    {busyAction === `decline:${entry.proposalId}` ? "Declining…" : "Decline"}
                  </button>
                </div>
                {adminPaused && (
                  <p className="lf-muted">
                    Admin changes are paused until recovery is applied, so acceptance cannot be recorded
                    right now.
                  </p>
                )}
              </div>
            );
          })}
        </section>
      )}

      {!isAdmin && incoming.length === 0 && !recoveryPendingMine && (
        <p className="lf-gated-note" data-lf-gated-note="true" data-lf-member-proposals-note="true">
          No admin changes need this machine&rsquo;s acceptance. Only a group admin can sign or
          withdraw admin changes. An admin can do this.
        </p>
      )}

      {isAdmin ? (
        <section className="lf-panel-section" aria-labelledby="lf-proposal-list-title">
          <h3 id="lf-proposal-list-title">Admin changes</h3>
          {loadState === "loading" && data === null && <p className="lf-muted" role="status">Reading admin changes…</p>}
          {loadState === "failed" && loadFailure !== null && (
            <GroupError
              message={loadFailure.message}
              onRetry={loadFailure.retryable ? () => void load() : undefined}
              testId="proposals-read-error"
            />
          )}
          {data !== null && rows.length === 0 && (
            <p className="lf-muted" data-lf-proposal-empty="true">
              No pending admin changes. Finish one admin change before starting another.
            </p>
          )}
          {rows.length > 0 && (
            <ul className="lf-proposal-list" data-lf-proposal-list="true">
              {rows.map((proposal) => {
                const pending = isPendingState(proposal.state);
                const blocked = blockedLabel(proposal.blockedReason);
                const missingNames = proposal.missingSigners.map((id) => deviceNameOf(status, id));
                const requiredNames = proposal.requiredSigners.map((id) => deviceNameOf(status, id));
                const collectedNames = proposal.collectedSigners.map((id) => deviceNameOf(status, id));
                const canSign = isAdmin && proposal.needsMySignature;
                const signDisabled =
                  runner.busy || adminPaused || !pending || proposal.blockedReason !== null || proposal.signable === false && proposal.needsMySignature === false;
                return (
                  <li
                    key={proposal.proposalId}
                    className="lf-proposal"
                    data-lf-proposal-row={proposal.proposalId}
                    data-lf-proposal-kind={proposal.kind}
                    data-lf-proposal-state={proposal.state}
                  >
                    <div className="lf-proposal-head">
                      <span className="lf-member-name">{proposal.summary || proposal.kind}</span>
                      <span className={`lf-pill ${proposalStateTone(proposal.state)}`} data-lf-proposal-state-pill="true">
                        {proposalStateLabel(proposal.state)}
                      </span>
                    </div>
                    <dl className="lf-facts">
                      <div>
                        <dt>Target</dt>
                        <dd>{proposal.targetName ?? "—"}</dd>
                      </div>
                      <div>
                        <dt>Proposed by</dt>
                        <dd>{proposal.proposedBy !== null ? deviceNameOf(status, proposal.proposedBy) : "—"}</dd>
                      </div>
                      <div>
                        <dt>Required signers</dt>
                        <dd data-lf-proposal-required="true">{requiredNames.length > 0 ? requiredNames.join(", ") : "—"}</dd>
                      </div>
                      <div>
                        <dt>Collected</dt>
                        <dd data-lf-proposal-collected="true">{collectedNames.length > 0 ? collectedNames.join(", ") : "none yet"}</dd>
                      </div>
                      <div>
                        <dt>Missing</dt>
                        <dd data-lf-proposal-missing="true">{missingNames.length > 0 ? missingNames.join(", ") : "none"}</dd>
                      </div>
                      <div>
                        <dt>Target acceptance</dt>
                        <dd data-lf-proposal-acceptance="true">{targetAcceptanceSentence(proposal)}</dd>
                      </div>
                      <div>
                        <dt>Expiry</dt>
                        <dd>{expirySentence(proposal.expiresMs)}</dd>
                      </div>
                      {proposal.proposalId !== "" && (
                        <div>
                          <dt>Proposal</dt>
                          <dd>
                            <code>{shortDeviceName(proposal.proposalId)}</code>
                          </dd>
                        </div>
                      )}
                      {proposal.pairingCode !== null && (
                        <div>
                          <dt>Pairing code</dt>
                          <dd>
                            <code data-lf-proposal-pairing-code="true">{proposal.pairingCode}</code>{" "}
                            <span className="lf-muted">finds the request only; it does not grant admin</span>
                          </dd>
                        </div>
                      )}
                    </dl>
                    {pending && proposal.state === "pending_signatures" && missingNames.length > 0 && (
                      <p className="lf-muted" data-lf-waiting-other-admin="true">
                        Waiting for another admin: {joinNames(missingNames)}.
                      </p>
                    )}
                    {pending && proposal.state === "pending_acceptance" && (
                      <p className="lf-muted" data-lf-waiting-target="true">
                        Waiting for {proposal.targetName ?? "the target"} to accept on their machine.
                      </p>
                    )}
                    {blocked !== null && <p className="lf-muted" data-lf-proposal-blocked="true">{blocked}</p>}
                    {(pending || proposal.needsMySignature) && (
                      <div className="lf-proposal-actions">
                        {canSign && (
                          <button
                            type="button"
                            className="lf-btn lf-btn-primary lf-btn-small"
                            data-lf-proposal-sign={proposal.proposalId}
                            disabled={signDisabled || blocked !== null}
                            onClick={() => sign(proposal)}
                          >
                            {busyAction === `sign:${proposal.proposalId}` ? "Signing…" : "Sign"}
                          </button>
                        )}
                        {pending && (
                          <button
                            type="button"
                            className="lf-btn lf-btn-small"
                            data-lf-proposal-withdraw={proposal.proposalId}
                            disabled={runner.busy || adminPaused || blocked !== null}
                            onClick={() => withdraw(proposal)}
                          >
                            {busyAction === `withdraw:${proposal.proposalId}` ? "Withdrawing…" : "Withdraw"}
                          </button>
                        )}
                        {pending && (
                          <button
                            type="button"
                            className="lf-btn lf-btn-small"
                            data-lf-proposal-export={proposal.proposalId}
                            disabled={runner.busy || adminPaused || blocked !== null}
                            onClick={() => exportBlob(proposal)}
                          >
                            {busyAction === `export:${proposal.proposalId}` ? "Exporting…" : "Export for an offline admin"}
                          </button>
                        )}
                      </div>
                    )}
                  </li>
                );
              })}
            </ul>
          )}

          {exported !== null && (
            <div className="lf-code-result" data-lf-proposal-exported={exported.proposalId}>
              <h4>Offline signing blob</h4>
              <p className="lf-muted">
                Send this blob to an offline admin. They sign it on their machine and send back the
                signed reply; import that reply below. The page never inspects the blob&rsquo;s contents.
              </p>
              <textarea
                className="lf-blob"
                readOnly
                aria-label="Offline signing blob"
                data-lf-proposal-blob="true"
                rows={3}
                value={exported.blob}
              />
              <div className="lf-actions-row">
                <CopyButton text={exported.blob} label="Copy blob" hook="proposal-blob" />
                <button type="button" className="lf-btn lf-btn-small" onClick={() => setExported(null)}>
                  Hide blob
                </button>
              </div>
            </div>
          )}
          {isAdmin && (
            <form
              className="lf-form lf-import-form"
              onSubmit={(event) => {
                event.preventDefault();
                importReply();
              }}
            >
              <label>
                <span>Signed reply blob</span>
                <textarea
                  className="lf-blob"
                  aria-label="Signed reply blob"
                  data-lf-proposal-import-input="true"
                  rows={3}
                  value={importBlob}
                  placeholder="Paste the signed reply an offline admin sent back"
                  spellCheck={false}
                  disabled={runner.busy || adminPaused}
                  onChange={(event) => setImportBlob(event.target.value)}
                />
              </label>
              <button
                type="submit"
                className="lf-btn"
                data-lf-proposal-import="true"
                disabled={runner.busy || adminPaused || importBlob.trim() === ""}
              >
                {busyAction === "import" ? "Importing…" : "Import signed reply"}
              </button>
            </form>
          )}
        </section>
      ) : (
        <section className="lf-panel-section" aria-labelledby="lf-target-changes-title">
          <h3 id="lf-target-changes-title">Changes targeting this machine</h3>
          {loadState === "loading" && data === null && <p className="lf-muted" role="status">Reading admin changes…</p>}
          {loadState === "failed" && loadFailure !== null && !doesNotNeedAcceptance && (
            <GroupError
              message={loadFailure.message}
              onRetry={loadFailure.retryable ? () => void load() : undefined}
              testId="proposals-read-error"
            />
          )}
          {data !== null && rows.length === 0 && incoming.length === 0 && (
            <p className="lf-muted">No admin changes target this machine.</p>
          )}
          {rows.length > 0 && (
            <ul className="lf-proposal-list" data-lf-proposal-list="true">
              {rows.map((proposal) => (
                <li key={proposal.proposalId} data-lf-proposal-row={proposal.proposalId} data-lf-proposal-state={proposal.state}>
                  <div className="lf-proposal-head">
                    <span className="lf-member-name">{proposal.summary}</span>
                    <span className={`lf-pill ${proposalStateTone(proposal.state)}`}>{proposalStateLabel(proposal.state)}</span>
                  </div>
                  <p className="lf-muted">
                    Proposed by {proposal.proposedBy !== null ? deviceNameOf(status, proposal.proposedBy) : "an admin"} ·{" "}
                    {targetAcceptanceSentence(proposal)}
                  </p>
                </li>
              ))}
            </ul>
          )}
          {thisId === null && <p className="lf-muted">This machine&rsquo;s device id is not in the group state yet.</p>}
        </section>
      )}
    </div>
  );
}
