/**
 * The admin invite sheet: mint a one-time member invite, show its code, link and bootstrap hints
 * once, list and revoke live invites, and warn when an admin change cleared outstanding codes.
 *
 * The code and link live in this component's memory only — never in web storage, never in a log.
 * The list is re-read from the device; nothing here claims an invite was redeemed until the
 * device's answer says so.
 */
import { useCallback, useEffect, useRef, useState } from "react";
import type { FetchLike } from "../localApi";
import { createInvite, inviteFromAction, readHostlessInvites, revokeInvite } from "../localApi";
import type { GroupView, HostlessInvite, HostlessInviteCreated, HostlessInvites, HostlessStatus, InviteHints } from "./localGroupModel";
import { shortDeviceName } from "./localGroupModel";
import {
  CopyButton,
  GroupError,
  Notice,
  Warning,
  describeFailure,
  expirySentence,
  formatMoment,
  useActionRunner
} from "./LocalGroupShared";

export type LocalInvitesProps = {
  status: HostlessStatus;
  groupView: GroupView;
  fetchFn: FetchLike;
  onChanged: () => void | Promise<void>;
  onBack: () => void;
  onOpenProposals: () => void;
};

function inviteStateLabel(state: string): string {
  switch (state) {
    case "live":
      return "Live";
    case "redeemed":
      return "Redeemed";
    case "expired":
      return "Expired";
    case "revoked":
      return "Revoked";
    case "cleared":
      return "Cleared";
    default:
      return state;
  }
}

function HintsBlock({ hints }: { hints: InviteHints }) {
  return (
    <div className="lf-hints" data-lf-invite-hints="true">
      <h4>Bootstrap hints</h4>
      <p className="lf-muted">
        Peers that help the new machine find the group. They are bootstrap data, not authority: the
        group id and the signed group state are the truth.
      </p>
      {hints.peers.length > 0 && (
        <ul className="lf-hint-list">
          {hints.peers.map((peer) => (
            <li key={peer.id}>
              <span className="lf-member-name">{peer.name}</span>
              <code>{shortDeviceName(peer.id)}</code>
              {peer.addresses.length > 0 ? (
                <span className="lf-muted">{peer.addresses.join(", ")}</span>
              ) : (
                <span className="lf-muted">no direct address listed</span>
              )}
            </li>
          ))}
        </ul>
      )}
      {hints.broker !== null && (
        <p className="lf-muted">
          Broker: <code>{hints.broker.url}</code>
          {hints.broker.pin !== null ? (
            <>
              {" "}
              · pin <code>{hints.broker.pin}</code>
            </>
          ) : null}
        </p>
      )}
      {hints.peers.length <= 1 && (
        <p className="lf-muted">
          Only {hints.peers.length === 1 ? "this machine is" : "no peer is"} in the hints. Add
          another bootstrap hint from a member if this machine sleeps.
        </p>
      )}
    </div>
  );
}

export function LocalInvites({ status, groupView, fetchFn, onChanged, onBack, onOpenProposals }: LocalInvitesProps) {
  const isAdmin = groupView.isAdmin;
  const runner = useActionRunner();
  const [created, setCreated] = useState<HostlessInviteCreated | null>(null);
  const [list, setList] = useState<HostlessInvites | null>(null);
  const [listState, setListState] = useState<"idle" | "loading" | "ready" | "failed">("idle");
  const [listFailure, setListFailure] = useState<{ message: string; retryable: boolean } | null>(null);
  const [reloadKey, setReloadKey] = useState(0);
  const [revokingId, setRevokingId] = useState<string | null>(null);
  const alive = useRef(true);
  useEffect(
    () => () => {
      alive.current = false;
    },
    []
  );

  const loadList = useCallback(async () => {
    if (!isAdmin) return;
    setListState("loading");
    setListFailure(null);
    const result = await readHostlessInvites(fetchFn);
    if (!alive.current) return;
    if (result.kind === "ok") {
      setList(result.value);
      setListState("ready");
      return;
    }
    const failure = describeFailure(result);
    setListState("failed");
    setListFailure({ message: failure.message, retryable: failure.retryable });
  }, [fetchFn, isAdmin]);

  useEffect(() => {
    void loadList();
  }, [loadList, reloadKey, status.updatedAtMs, status.invites.live, status.invites.clearedAtMs]);

  const reload = useCallback(async () => {
    setReloadKey((key) => key + 1);
    await onChanged();
  }, [onChanged]);

  const pendingAdminChanges =
    status.sync.pendingProposals > 0 || status.pendingAcceptance.length > 0 || status.recovery.pending !== null;
  const reissueRequired =
    groupView.inviteReissueRequired ||
    status.inviteReissueRequired ||
    list?.reissueRequired === true ||
    list?.cleared !== null && list?.cleared !== undefined ||
    (status.invites.clearedAtMs !== null && status.invites.live === 0);
  const clearedAtMs = status.invites.clearedAtMs ?? list?.cleared?.atMs ?? null;
  const clearedFence = status.invites.clearedByFenceId ?? list?.cleared?.atFenceId ?? null;
  const liveFromList = list?.invites.filter((invite) => invite.state === "live") ?? [];
  const closedFromList = list?.invites.filter((invite) => invite.state !== "live") ?? [];
  const liveCount = list?.live ?? status.invites.live;
  const cap = list?.cap ?? status.invites.cap;
  const atCap = cap !== null && liveCount >= cap;

  const submitCreate = () => {
    void runner.run(async () => {
      const result = await createInvite({ expiresInS: 600 }, fetchFn);
      if (result.kind !== "ok") {
        const failure = describeFailure(result, "Could not create an invite.");
        runner.setError({
          message: failure.message,
          code: failure.code,
          retry: failure.retryable ? () => submitCreate() : undefined
        });
        return;
      }
      const parsed = inviteFromAction(result.value);
      if (parsed === null) {
        runner.setError({
          message:
            "The invite was created, but the answer did not carry a code or link. Check the live invites list and revoke or reissue it.",
          code: "invalid_invite_response"
        });
        await reload();
        return;
      }
      setCreated(parsed);
      runner.setNotice(
        "Invite created. The code and link are shown once — copy them now; if lost, revoke and create a new one."
      );
      await reload();
    });
  };

  const submitRevoke = (invite: HostlessInvite) => {
    if (revokingId !== null) return;
    setRevokingId(invite.id);
    void runner.run(async () => {
      const result = await revokeInvite(invite.id, fetchFn);
      setRevokingId(null);
      if (result.kind !== "ok") {
        const failure = describeFailure(result, "Could not revoke the invite.");
        runner.setError({
          message: failure.message,
          code: failure.code,
          retry: failure.retryable ? () => submitRevoke(invite) : undefined
        });
        return;
      }
      if (created?.inviteId === invite.id) setCreated(null);
      runner.setNotice(`Invite ${shortDeviceName(invite.id)} revoked. Any code from it stops working.`);
      await reload();
    });
  };

  return (
    <div className="lf-invites" data-lf-invites="true">
      <button type="button" className="lf-back" onClick={onBack}>
        ← Group panel
      </button>
      <h3>Invite a machine</h3>
      {!isAdmin ? (
        <p className="lf-gated-note">Only a group admin can create or revoke invites. An admin can do this.</p>
      ) : (
        <>
          <p className="lf-muted">
            Create a one-time invite for a new machine. Share the link or code once — it works for
            one join and expires; any admin change clears outstanding invites.
          </p>
          {reissueRequired && (
            <Warning testId="invite-reissue">
              <strong>An admin change cleared the outstanding invite codes. Reissue them.</strong>
              {clearedAtMs !== null && (
                <span>
                  {" "}
                  Cleared at {formatMoment(clearedAtMs)}
                  {clearedFence !== null ? ` by fence ${shortDeviceName(clearedFence)}` : ""}.
                </span>
              )}
            </Warning>
          )}
          {pendingAdminChanges && (
            <Warning testId="invite-pending-admin">
              Finish one admin change before starting another; a new admin change clears invites and
              may drop in-flight token/invite ops.{" "}
              <button type="button" className="lf-link lf-link-button" onClick={onOpenProposals}>
                Review pending admin changes
              </button>
            </Warning>
          )}
          {atCap && (
            <p className="lf-muted" data-lf-invite-cap="true">
              Live invite cap reached ({liveCount} of {cap}). Revoke an unused invite or wait for one
              to expire before creating another.
            </p>
          )}
          <div className="lf-actions-row">
            <button
              type="button"
              className="lf-btn lf-btn-primary"
              data-lf-invite-create="true"
              disabled={runner.busy || atCap}
              onClick={submitCreate}
            >
              {runner.busy && created === null ? "Creating invite…" : "Create invite"}
            </button>
            {!runner.busy && created !== null && (
              <button
                type="button"
                className="lf-btn"
                onClick={() => {
                  setCreated(null);
                  runner.clear();
                }}
              >
                Create another invite
              </button>
            )}
          </div>
          {runner.error !== null && (
            <GroupError message={runner.error.message} onRetry={runner.error.retry} testId="invite-error" />
          )}
          {runner.notice !== null && <Notice testId="invite-notice">{runner.notice}</Notice>}

          {created !== null && (
            <section className="lf-code-result lf-invite-created" aria-labelledby="lf-invite-created-title" data-lf-invite-created="true">
              <h4 id="lf-invite-created-title">Invite created</h4>
              <p className="lf-muted">
                Share this link or code once — it works for one join and expires; any admin change
                clears it. Shown once — if lost, revoke and create a new one.
              </p>
              <dl className="lf-facts lf-facts-single">
                {created.inviteUri !== "" && (
                  <div>
                    <dt>Invite link</dt>
                    <dd>
                      <code data-lf-invite-uri="true">{created.inviteUri}</code>{" "}
                      <CopyButton text={created.inviteUri} label="Copy link" hook="invite-uri" />
                    </dd>
                  </div>
                )}
                {created.code !== "" && (
                  <div>
                    <dt>One-time code</dt>
                    <dd>
                      <code data-lf-invite-code="true">{created.code}</code>{" "}
                      <CopyButton text={created.code} label="Copy code" hook="invite-code" />
                    </dd>
                  </div>
                )}
                {created.expectedDeviceId !== null && (
                  <div>
                    <dt>Bound device</dt>
                    <dd>
                      <code>{created.expectedDeviceId}</code>
                    </dd>
                  </div>
                )}
                <div>
                  <dt>Expiry</dt>
                  <dd>{expirySentence(created.expiresAtMs)}</dd>
                </div>
              </dl>
              {created.hints !== null && <HintsBlock hints={created.hints} />}
              {created.hints === null && (
                <p className="lf-muted">
                  No bootstrap hints came with this invite. The new machine may need a member&rsquo;s
                  address to find the group.
                </p>
              )}
              <p className="lf-muted" data-lf-invite-waiting="true">
                Waiting for the new machine to join. The invite disappears from the live list when it
                is used, expired, revoked or cleared by an admin change.
              </p>
            </section>
          )}

          <section className="lf-panel-section" aria-labelledby="lf-live-invites-title">
            <h4 id="lf-live-invites-title">
              Live invites{cap !== null ? ` (${liveCount} of ${cap})` : ""}
            </h4>
            {listState === "loading" && list === null && <p className="lf-muted" role="status">Reading invites…</p>}
            {listFailure !== null && (
              <GroupError
                message={listFailure.message}
                onRetry={listFailure.retryable ? () => void loadList() : undefined}
                testId="invites-read-error"
              />
            )}
            {listState === "ready" && liveFromList.length === 0 && (
              <p className="lf-muted" data-lf-invite-empty="true">
                No live invites. Create one to add a machine.
              </p>
            )}
            {liveFromList.length > 0 && (
              <ul className="lf-invite-list" data-lf-invite-list="true">
                {liveFromList.map((invite) => (
                  <li key={invite.id} data-lf-invite-row={invite.id}>
                    <span className="lf-member-name">
                      <code>{invite.id}</code>
                    </span>
                    <span className="lf-pill lf-pill-ok">{inviteStateLabel(invite.state)}</span>
                    <span className="lf-muted">
                      {invite.expiresMs !== null ? `expires ${formatMoment(invite.expiresMs)}` : "single use"}
                    </span>
                    <span className="lf-muted">
                      {invite.expectedDeviceId !== null ? `bound to ${shortDeviceName(invite.expectedDeviceId)}` : "not bound to a machine"}
                    </span>
                    <button
                      type="button"
                      className="lf-btn lf-btn-small lf-btn-danger"
                      data-lf-invite-revoke={invite.id}
                      disabled={runner.busy || revokingId !== null}
                      onClick={() => submitRevoke(invite)}
                    >
                      {revokingId === invite.id ? "Revoking…" : "Revoke"}
                    </button>
                  </li>
                ))}
              </ul>
            )}
            {closedFromList.length > 0 && (
              <details className="lf-invite-closed">
                <summary>Earlier invites ({closedFromList.length})</summary>
                <ul className="lf-invite-list" data-lf-invite-closed="true">
                  {closedFromList.map((invite) => (
                    <li key={invite.id}>
                      <code>{invite.id}</code>
                      <span className="lf-pill lf-pill-neutral">{inviteStateLabel(invite.state)}</span>
                      <span className="lf-muted">
                        {invite.closedMs !== null
                          ? `closed ${formatMoment(invite.closedMs)}`
                          : invite.expiresMs !== null
                            ? `expired ${formatMoment(invite.expiresMs)}`
                            : ""}
                      </span>
                      {invite.reason !== null && <span className="lf-muted">{invite.reason}</span>}
                    </li>
                  ))}
                </ul>
              </details>
            )}
          </section>
        </>
      )}
    </div>
  );
}
