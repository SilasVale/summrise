/**
 * The Recovery panel: anchor facts, the canonical head, the offline signing steps, signed-change
 * import and acceptance. Also the deadlock explanation and the "not in the recovered set" state.
 *
 * The page only ever carries public data: the anchor public key/fingerprint, the chain-proof
 * `recovery_head` blob for the offline anchor medium (plus the display-only plain head fence
 * JSON), and the signed recovery change to import (raw signed fence JSON, the `anchor-verify`
 * proof wrapper, or a base64url blob). The anchor private key never enters this page, this
 * device's storage or any request; preparing, signing and verifying happen on the offline medium
 * with the slice-5 offline anchor tooling (`anchor-head --proof-out` → `anchor-prepare` →
 * `anchor-sign` → `anchor-verify`).
 */
import { useCallback, useEffect, useRef, useState } from "react";
import type { FetchLike } from "../localApi";
import { acceptRecovery, exportRecovery, importRecovery, readHostlessRecovery, recoveryHeadJsonFromBlob } from "../localApi";
import type {
  GroupView,
  HostlessRecoveryView,
  HostlessStatus,
  RecoveryAcceptResult,
  RecoveryExport,
  RecoveryImportResult
} from "./localGroupModel";
import { shortDeviceName } from "./localGroupModel";
import {
  ANCHOR_HEAD_COMMAND,
  ANCHOR_PREPARE_COMMAND,
  ANCHOR_SIGN_COMMAND,
  ANCHOR_TOOLING_URL,
  ANCHOR_VERIFY_COMMAND,
  AdminConflictBlock,
  AnchorFacts,
  AnchorToolingNote,
  CopyButton,
  GroupError,
  Notice,
  Warning,
  describeFailure,
  formatMoment,
  joinNames,
  panelErrorOf,
  recoveryAcceptanceOf,
  recoveryReasonText,
  useActionRunner
} from "./LocalGroupShared";

export type LocalRecoveryProps = {
  status: HostlessStatus;
  groupView: GroupView;
  fetchFn: FetchLike;
  onChanged: () => void | Promise<void>;
  onRetryStatus?: () => void;
  onBack: () => void;
};

function headFactRows(
  head: HostlessRecoveryView["head"],
  status: HostlessStatus,
  joined: boolean
): { fenceId: string | null; generation: number | null; epoch: number | null; groupId: string | null; groupName: string | null; verified: boolean } {
  if (head !== null) {
    return {
      fenceId: head.fenceId,
      generation: head.generation,
      epoch: head.epoch,
      groupId: head.groupId,
      groupName: head.groupName,
      verified: head.verified
    };
  }
  return {
    fenceId: status.fenceId,
    generation: status.generation,
    epoch: status.tokenEpoch,
    groupId: status.group?.id ?? null,
    groupName: status.group?.name ?? null,
    verified: joined
  };
}

function headJsonDataUrl(json: string): string {
  return `data:application/json;charset=utf-8,${encodeURIComponent(json)}`;
}

export function LocalRecovery({ status, groupView, fetchFn, onChanged, onBack }: LocalRecoveryProps) {
  const runner = useActionRunner();
  const [view, setView] = useState<HostlessRecoveryView | null>(null);
  const [loadState, setLoadState] = useState<"loading" | "ready" | "failed">("loading");
  const [loadFailure, setLoadFailure] = useState<{ message: string; code: string | null; retryable: boolean } | null>(null);
  const [reloadKey, setReloadKey] = useState(0);
  const [busyAction, setBusyAction] = useState<string | null>(null);
  const [exported, setExported] = useState<RecoveryExport | null>(null);
  const [exportedHead, setExportedHead] = useState<{ json: string; error: string | null } | null>(null);
  const [importBlob, setImportBlob] = useState("");
  const [imported, setImported] = useState<RecoveryImportResult | null>(null);
  const [accepted, setAccepted] = useState<RecoveryAcceptResult | null>(null);
  const alive = useRef(true);
  useEffect(
    () => () => {
      alive.current = false;
    },
    []
  );

  const load = useCallback(async () => {
    setLoadState("loading");
    const result = await readHostlessRecovery(fetchFn);
    if (!alive.current) return;
    if (result.kind === "ok") {
      setView(result.value);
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
  }, [load, reloadKey, status.updatedAtMs, status.recovery.needed, status.recovery.pending?.fenceId]);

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
    result: Parameters<typeof panelErrorOf>[0],
    fallback: string,
    retry?: () => void
  ) => {
    runner.setError(panelErrorOf(result, fallback, retry));
  };

  const joined = groupView.joined;
  const conflict = view?.conflict ?? status.sync.adminConflict;
  const anchor = view?.anchor ?? status.anchor;
  const pending = view?.pending ?? status.recovery.pending;
  const needed = view?.needed ?? status.recovery.needed;
  const reason = view?.reason ?? status.recovery.reason;
  const lastRecovery = view?.lastRecovery ?? status.recovery.lastRecovery;
  const recoveryAcceptance = recoveryAcceptanceOf(status, pending);
  const head = headFactRows(view?.head ?? null, status, joined);
  const canExport = joined || status.removed;
  const migration = status.migration;
  const readUnavailable = loadFailure?.code === "not_joined";

  const submitExport = () => {
    withBusy("export", async () => {
      const result = await exportRecovery(fetchFn);
      if (result.kind !== "ok") {
        fail(result, "Could not export the recovery head.", () => submitExport());
        return;
      }
      setExported(result.value);
      const decoded = recoveryHeadJsonFromBlob(result.value.blob);
      setExportedHead(decoded.ok ? { json: decoded.json, error: null } : { json: "", error: decoded.message });
      runner.setNotice(
        "Recovery head exported. Move the chain-proof blob to the offline anchor medium as recovery-head.blob for anchor-prepare/anchor-sign/anchor-verify --prev-fence (or use anchor-head --proof-out); sign it there, then import the signed change below."
      );
    });
  };

  const submitImport = () => {
    const input = importBlob.trim();
    if (input === "") return;
    withBusy("import", async () => {
      const result = await importRecovery(input, fetchFn);
      if (result.kind !== "ok") {
        fail(result, "Could not import the signed recovery change.", () => submitImport());
        return;
      }
      const value = result.value;
      setImported(value);
      setAccepted(null);
      if (value.applied && value.state !== "not_included") {
        setImportBlob("");
        runner.setNotice(
          value.joined === false && value.removed === true
            ? "Recovery change applied; this machine is not in the recovered member set and stays removed."
            : "Recovery change applied. The group state here updates after it is merged."
        );
      } else if (value.state === "not_included") {
        setImportBlob("");
        runner.setNotice("Recovery change applied; this machine is not in the recovered member set and stays removed.");
      } else {
        runner.setNotice("Recovery change imported. Acceptance is still required before it applies.");
      }
      await refresh();
    });
  };

  const submitAccept = () => {
    if (recoveryAcceptance === null || recoveryAcceptance.fenceId === null) return;
    const fenceId = recoveryAcceptance.fenceId;
    withBusy("accept", async () => {
      const result = await acceptRecovery({ fenceId }, fetchFn);
      if (result.kind !== "ok") {
        fail(result, "Could not accept the recovery change.", () => submitAccept());
        return;
      }
      const value = result.value;
      setAccepted(value);
      if (value.applied || value.state === "applied") {
        runner.setNotice(
          value.joined === true
            ? "Recovery change accepted and applied. This machine is back in the group."
            : "Recovery change accepted and applied. The group state here updates after it is merged."
        );
      } else {
        runner.setNotice("Acceptance recorded. The recovery change applies once every named machine has accepted.");
      }
      await refresh();
    });
  };

  const importState = imported?.state || (imported?.applied === true ? "applied" : "awaiting_acceptance");
  const notIncluded =
    imported !== null && (importState === "not_included" || (imported.applied && imported.removed === true && imported.joined === false));

  return (
    <div className="lf-recovery" data-lf-recovery="true">
      <button type="button" className="lf-back" onClick={onBack}>
        ← Group panel
      </button>
      <h3>Recovery</h3>
      {needed ? (
        <p className="lf-muted" data-lf-recovery-needed="true">
          <strong>Recovery needed.</strong> {recoveryReasonText(reason)}
        </p>
      ) : (
        <p className="lf-muted" data-lf-recovery-needed="false">
          No recovery change is needed right now. Anchor recovery is the break-glass path when an
          admin change conflicts or the admins are lost; it is always available while the anchor
          public key is on record.
        </p>
      )}

      {loadState === "failed" && loadFailure !== null && !readUnavailable && (
        <GroupError
          message={loadFailure.message}
          onRetry={loadFailure.retryable ? () => void load() : undefined}
          testId="recovery-read-error"
        />
      )}
      {loadState === "loading" && view === null && <p className="lf-muted" role="status">Reading recovery state…</p>}

      {runner.error !== null && (
        <GroupError message={runner.error.message} onRetry={runner.error.retry} testId="recovery-error" />
      )}
      {runner.notice !== null && <Notice testId="recovery-notice">{runner.notice}</Notice>}

      {conflict !== null && (
        <AdminConflictBlock conflict={conflict} anchorConfigured={anchor.configured} actionsDisabled status={status} />
      )}

      {!anchor.configured && (
        <Warning testId="recovery-no-anchor">
          <strong>No recovery anchor is on record.</strong> Break-glass recovery is unavailable —
          restore from backup or create a new group.
          {conflict !== null ? " This conflict cannot be resolved by the anchor — restore from backup or create a new group." : ""}
          {status.removed || status.left || !joined
            ? " Without an anchor on record, a removed machine cannot be re-admitted by recovery."
            : ""}
        </Warning>
      )}

      <section className="lf-panel-section" aria-labelledby="lf-recovery-anchor-title" data-lf-recovery-anchor="true">
        <h4 id="lf-recovery-anchor-title">Recovery anchor</h4>
        <AnchorFacts anchor={anchor} />
        <AnchorToolingNote compact />
        <p className="lf-muted">
          The page never holds the anchor private key. Only an anchor-signed recovery change can
          resolve a deadlock or reset members and admins; admin quorum cannot rotate the anchor.
        </p>
      </section>

      <section className="lf-panel-section" aria-labelledby="lf-recovery-head-title">
        <h4 id="lf-recovery-head-title">Canonical head</h4>
        <dl className="lf-facts" data-lf-recovery-head="true">
          <div>
            <dt>Fence ID</dt>
            <dd>
              <code>{head.fenceId ?? "—"}</code>
            </dd>
          </div>
          <div>
            <dt>Generation</dt>
            <dd>{head.generation !== null ? head.generation : "—"}</dd>
          </div>
          <div>
            <dt>Epoch</dt>
            <dd>{head.epoch !== null ? head.epoch : "—"}</dd>
          </div>
          <div>
            <dt>Group</dt>
            <dd>{head.groupName !== null ? `${head.groupName} (${shortDeviceName(head.groupId ?? "")})` : "—"}</dd>
          </div>
          <div>
            <dt>Head state</dt>
            <dd data-lf-recovery-head-state={head.verified ? "verified" : "unverified"}>
              {head.verified ? "Verified from the local chain" : "Not verified — this machine may be removed or offline"}
            </dd>
          </div>
        </dl>
        {!head.verified && (
          <Warning testId="recovery-stale-head">
            Recovered from a removed or offline device: import the canonical head and its chain
            proof from an honest member first — a stale <code>prev_fence</code> is invalid. Exporting
            here is allowed, but sign only a head an honest member confirmed.
          </Warning>
        )}
        {!joined && (
          <p className="lf-muted" data-lf-recovery-not-joined="true">
            {status.removed
              ? "This machine was removed from the group. Local data is kept. A signed recovery change can re-admit it; if it is not in the recovered member set, it stays removed. A removed machine that kept its ledger imports the raw signed fence directly; if its last head is not the recovery's previous head, import the anchor-verify wrapper/blob instead. Re-joining with a fresh invite from an admin also works."
              : status.left
                ? "This machine left the group. A signed recovery change can re-admit it, or an admin can send a fresh invite."
                : "This machine is not in a group. Import a signed recovery change to join or re-admit it — a machine with no ledger needs the anchor-verify proof wrapper or blob — or create/join a group from the Group panel."}
          </p>
        )}
        {migration !== null && (
          <p className="lf-muted" data-lf-recovery-migration="true">
            Migrated from {migration.from ?? "a 2.2.0 host group"}
            {migration.epoch !== null ? ` · epoch ${migration.epoch}` : ""}
            {migration.bundleHash !== null ? ` · bundle ${shortDeviceName(migration.bundleHash)}` : ""}
            {migration.pilot ? " · pilot group" : ""}. Existing fleet tokens were carried over;
            device tokens were retired and must be re-minted as fleet tokens or replaced by local{" "}
            <code>/mcp</code>.
          </p>
        )}
      </section>

      <section className="lf-panel-section lf-steps" aria-labelledby="lf-recovery-steps-title">
        <h4 id="lf-recovery-steps-title">Steps</h4>
        <ol className="lf-step-list">
          <li>
            <div className="lf-step-head">
              <strong>Export the canonical head</strong>
              <button
                type="button"
                className="lf-btn lf-btn-primary lf-btn-small"
                data-lf-recovery-export="true"
                disabled={runner.busy || !canExport || !anchor.configured}
                onClick={submitExport}
              >
                {busyAction === "export" ? "Exporting…" : "Export recovery head"}
              </button>
            </div>
            <p className="lf-muted">
              Exports the canonical head and its chain proof (genesis, fences and stored
              operations) as a base64url{" "}
              <code>recovery_head</code> blob for <code>anchor-prepare</code> /{" "}
              <code>anchor-sign</code> / <code>anchor-verify --prev-fence</code> (or pass{" "}
              <code>--data &lt;synced-member-data&gt;</code>), plus the plain head fence JSON for
              display only. It carries no secret.
            </p>
            {!canExport && (
              <p className="lf-muted">
                Only a machine in the group (or a removed machine with its last head) can export. Ask
                an honest member to export the head and chain proof, or import the signed change
                below.
              </p>
            )}
            {exported !== null && (
              <div className="lf-code-result" data-lf-recovery-exported="true">
                <p className="lf-muted">
                  Exported {formatMoment(exported.createdMs)} — head {shortDeviceName(exported.head?.fenceId ?? head.fenceId ?? "")}
                  {exported.head?.verified === false ? " (unverified)" : ""}. Move this blob to the
                  offline anchor medium as <code>recovery-head.blob</code>.
                </p>
                {exportedHead !== null && exportedHead.error !== null && (
                  <p className="lf-muted" data-lf-recovery-head-json-error="true">
                    {exportedHead.error}
                  </p>
                )}
                {exportedHead !== null && exportedHead.error === null && (
                  <>
                    <p className="lf-muted">
                      Plain head fence JSON — display only (the same file{" "}
                      <code>anchor-head --out</code> writes). It is not a chain proof;{" "}
                      <code>anchor-prepare</code> / <code>anchor-sign</code> /{" "}
                      <code>anchor-verify</code> refuse a bare non-genesis head as{" "}
                      <code>--prev-fence</code>:
                    </p>
                    <textarea
                      className="lf-blob"
                      readOnly
                      aria-label="Canonical head JSON"
                      data-lf-recovery-head-json="true"
                      rows={7}
                      value={exportedHead.json}
                    />
                    <div className="lf-actions-row">
                      <CopyButton text={exportedHead.json} label="Copy head JSON" hook="recovery-head-json" />
                      <a
                        className="lf-btn lf-btn-small"
                        data-lf-recovery-head-download="true"
                        download="canonical-head.json"
                        href={headJsonDataUrl(exportedHead.json)}
                      >
                        Download canonical-head.json
                      </a>
                    </div>
                  </>
                )}
                <p className="lf-muted">
                  Chain-proof <code>recovery_head</code> blob — save it as{" "}
                  <code>recovery-head.blob</code> and pass it as <code>--prev-fence</code> to{" "}
                  <code>anchor-prepare</code> / <code>anchor-sign</code> /{" "}
                  <code>anchor-verify</code> (or pass <code>--data</code>). It is not itself a signed
                  recovery change:
                </p>
                <textarea
                  className="lf-blob"
                  readOnly
                  aria-label="Recovery head blob"
                  data-lf-recovery-blob="true"
                  rows={3}
                  value={exported.blob}
                />
                <CopyButton text={exported.blob} label="Copy head blob" hook="recovery-head" />
                <p className="lf-muted" data-lf-recovery-proof-note="true">
                  The page blob carries the chain proof and stored operations (for example a
                  committed token revocation), so it works as <code>--prev-fence</code> after
                  operation-carrying heads. <code>anchor-verify --import-out</code> /{" "}
                  <code>--blob-out</code> writes the <code>{"{fence, genesis, fences[, ops]}"}</code>{" "}
                  wrapper/blob that carries them for a fresh or removed machine. If an older blob,
                  or a proof exported without <code>--data</code>, still lacks operations, re-export
                  the head on an honest synced member with{" "}
                  <code>anchor-head --data &lt;synced-member-data&gt; --proof-out canonical-head-proof.json</code>{" "}
                  (or pass <code>--data</code>).
                </p>
              </div>
            )}
          </li>
          <li>
            <div className="lf-step-head">
              <strong>Prepare, sign and verify it offline with the anchor private key</strong>
            </div>
            <p className="lf-muted">
              On the offline anchor medium, pass the chain-proof blob above (or a proof from an
              honest synced member, or <code>--data</code>) as <code>--prev-fence</code>. To export
              the proof from a member&rsquo;s synced ledger: <code>{ANCHOR_HEAD_COMMAND}</code> —{" "}
              <code>--out</code> is the display head; <code>--proof-out</code> is the chain proof
              the anchor tools accept. Build the unsigned recovery proposal with{" "}
              <code>anchor-prepare</code>, sign it, then verify it:
            </p>
            <p className="lf-muted" data-lf-recovery-prepare-hint="true">
              <code>anchor-prepare --help</code> lists the spec fields (<code>--members</code>,{" "}
              <code>--admins</code>, <code>--epoch</code>, <code>--anchor-pubkey</code>). For a
              recovery that adds or re-admits machines, add <code>--allow-pending-acceptances</code>{" "}
              to <code>anchor-sign</code> and <code>anchor-verify</code>; each named machine then
              accepts on its Recovery page.
            </p>
            <ol className="lf-step-list" data-lf-recovery-commands="true">
              <li>
                <code>{ANCHOR_PREPARE_COMMAND}</code>
              </li>
              <li>
                <code>{ANCHOR_SIGN_COMMAND}</code>
              </li>
              <li>
                <code>{ANCHOR_VERIFY_COMMAND}</code>
              </li>
            </ol>
            <p className="lf-muted" data-lf-recovery-flow="true">
              <code>anchor-prepare</code> builds the unsigned recovery fence from the chain proof;{" "}
              <code>anchor-sign</code> only signs that prepared proposal; <code>anchor-verify</code>{" "}
              checks the signed fence against the same chain proof and writes the import wrapper/blob
              (<code>--import-out</code>/<code>--blob-out</code>). A bare non-genesis{" "}
              <code>canonical-head.json</code> is display-only and is refused as{" "}
              <code>--prev-fence</code>. The private key stays on the offline medium; this page never
              sees it.{" "}
              <a className="lf-link" href={ANCHOR_TOOLING_URL} target="_blank" rel="noreferrer">Offline anchor tool and runbook</a>.
            </p>
          </li>
          <li>
            <div className="lf-step-head">
              <strong>Import the signed recovery change</strong>
            </div>
            <p className="lf-muted" data-lf-recovery-import-hint="true">
              Existing-ledger member (or removed machine whose chain contains the recovery&rsquo;s
              previous head): paste the plain signed fence JSON that <code>anchor-sign</code> wrote —
              the page wraps it as <code>{"{blob}"}</code> before importing. Fresh machine, or a last
              head that is not the recovery&rsquo;s previous head: paste the proof wrapper JSON from{" "}
              <code>anchor-verify --import-out</code> (chain proof and any operations), or the
              base64url blob from <code>--blob-out</code> / <code>anchor-blob</code>.
            </p>
            <form
              className="lf-form"
              onSubmit={(event) => {
                event.preventDefault();
                submitImport();
              }}
            >
              <label>
                <span>Signed recovery change</span>
                <textarea
                  className="lf-blob"
                  aria-label="Signed recovery change"
                  data-lf-recovery-import-input="true"
                  rows={3}
                  value={importBlob}
                  placeholder="Paste the signed recovery fence JSON, the anchor-verify wrapper JSON, or a base64url blob"
                  spellCheck={false}
                  disabled={runner.busy}
                  onChange={(event) => setImportBlob(event.target.value)}
                />
              </label>
              <button
                type="submit"
                className="lf-btn lf-btn-primary"
                data-lf-recovery-import="true"
                disabled={runner.busy || importBlob.trim() === ""}
              >
                {busyAction === "import" ? "Importing…" : "Import signed recovery change"}
              </button>
            </form>
            {imported !== null && (
              <div
                className="lf-result-block"
                data-lf-recovery-result="true"
                data-lf-recovery-import-state={importState}
              >
                {notIncluded ? (
                  <p className="lf-verdict" data-lf-recovery-not-included="true">
                    This machine is not in the recovered member set. It stays removed; local data is
                    kept. Ask an admin to include this machine in a later recovery change, or re-join
                    with a fresh invite.
                  </p>
                ) : imported.applied ? (
                  <p className="lf-verdict" data-lf-recovery-applied="true">
                    Recovery change applied. This machine is back in the group; the group state here
                    updates after it is merged.
                  </p>
                ) : (
                  <p className="lf-verdict" data-lf-recovery-awaiting="true">
                    Recovery change imported; waiting for acceptance from:{" "}
                    {imported.needsAcceptanceFrom.length > 0
                      ? joinNames(imported.needsAcceptanceFrom.map((entry) => entry.name))
                      : "the remaining named machines"}
                    .
                  </p>
                )}
                {imported.message !== null && <p className="lf-muted">{imported.message}</p>}
                <p className="lf-muted">
                  State: {importState}
                  {imported.fenceId !== null ? ` · fence ${shortDeviceName(imported.fenceId)}` : ""}
                  {imported.generation !== null ? ` · generation ${imported.generation}` : ""}
                  {imported.epoch !== null ? ` · epoch ${imported.epoch}` : ""}
                </p>
              </div>
            )}
          </li>
          <li>
            <div className="lf-step-head">
              <strong>Acceptance</strong>
            </div>
            {recoveryAcceptance !== null ? (
              <div className="lf-result-block lf-recovery-pending" data-lf-recovery-acceptance="true">
                <p className="lf-verdict">A recovery change includes this machine — review and accept</p>
                <p className="lf-muted">{recoveryAcceptance.summary}</p>
                <p className="lf-muted">
                  Accepting signs this machine&rsquo;s acceptance. The recovery change applies once
                  every newly added or re-admitted machine has accepted; if this machine is not in the
                  recovered set, it stays removed.
                </p>
                {recoveryAcceptance.missing.length > 0 && (
                  <p className="lf-muted" data-lf-recovery-missing-acceptance="true">
                    Still missing acceptance from: {joinNames(recoveryAcceptance.missing.map((entry) => entry.name))}.
                  </p>
                )}
                <div className="lf-actions-row">
                  <button
                    type="button"
                    className="lf-btn lf-btn-primary"
                    data-lf-recovery-accept="true"
                    disabled={runner.busy || recoveryAcceptance.fenceId === null}
                    onClick={submitAccept}
                  >
                    {busyAction === "accept" ? "Accepting…" : "Accept recovery"}
                  </button>
                </div>
                <p className="lf-muted">
                  Declining a recovery change is not an action on this machine: ask an admin to issue
                  a recovery change that does not include it.
                </p>
                {accepted !== null && (
                  <p className="lf-muted" data-lf-recovery-accepted="true">
                    {accepted.applied || accepted.state === "applied"
                      ? "Acceptance recorded; the change is applied."
                      : `Acceptance recorded; waiting for ${accepted.missingAcceptance.length > 0 ? joinNames(accepted.missingAcceptance.map((entry) => entry.name)) : "the remaining named machines"}.`}
                    {accepted.already ? " (This machine had already accepted.)" : ""}
                  </p>
                )}
              </div>
            ) : (
              <p className="lf-muted" data-lf-recovery-no-acceptance="true">
                This machine does not need to accept a recovery change right now. Newly added or
                re-admitted machines accept on their own page before a recovery change applies.
              </p>
            )}
          </li>
        </ol>
      </section>

      {lastRecovery !== null && (
        <section className="lf-panel-section" aria-labelledby="lf-recovery-last-title" data-lf-recovery-last="true">
          <h4 id="lf-recovery-last-title">Last recovery change</h4>
          <dl className="lf-facts">
            <div>
              <dt>Fence</dt>
              <dd>
                <code>{shortDeviceName(lastRecovery.fenceId)}</code>
              </dd>
            </div>
            <div>
              <dt>Finalized</dt>
              <dd>{formatMoment(lastRecovery.finalizedMs)}</dd>
            </div>
            <div>
              <dt>Epoch</dt>
              <dd>{lastRecovery.epoch !== null ? lastRecovery.epoch : "—"}</dd>
            </div>
          </dl>
        </section>
      )}
    </div>
  );
}
