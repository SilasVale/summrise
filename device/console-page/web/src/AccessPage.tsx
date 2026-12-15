import { Fragment, useCallback, useEffect, useId, useRef, useState } from "react";
import { api, type Created, type Device, type TokenMeta } from "./api";
import { copyText } from "./copy";
import { CreatedToken } from "./CreatedToken";
import { exactMoment, isoDate, message, shortId } from "./format";
import { Modal } from "./Modal";
import { PageHeading } from "./PageHeading";
import { mergeTokenRows, scopeLabel, tokenScope } from "./tokenScopes";
import { WorkspaceAdmin } from "./WorkspaceAdmin";
import { AccessSetupCard } from "./AccessSetup";

/**
 * One absolute moment in the token list: the ISO day a person reads, with the exact time in its
 * title.
 *
 * `toLocaleDateString()` put the browser's order in the cell — `11/4/2026` in en-US, another order
 * in every other locale — which is not a date an operator can read without knowing the browser's
 * locale first.
 */
function Moment({ ts }: { ts: number }) {
  return (
    <time dateTime={new Date(ts).toISOString()} title={exactMoment(ts)}>
      {isoDate(ts)}
    </time>
  );
}

/**
 * Access: what can reach this workspace and which credentials exist.
 *
 * The destination answers the noun question (who may arrive, which tokens exist, which can be
 * revoked); connecting a client is the verb, and it is the one button in the page heading that
 * opens the Connect sheet. The token list and its rotate/revoke confirmations live here and only
 * here, so a sheet is never stacked with a modal.
 */
export function AccessPage({
  device,
  devices,
  focusTokenId = null,
  onConnect,
  revision = 0,
  onTokensChanged,
  onNotice
}: {
  device: Device | null;
  devices: Device[];
  /** The token a record named: open its row once the list has answered. */
  focusTokenId?: string | null;
  onConnect: () => void;
  /** Bumped when the Connect sheet closes: a mint there changes this registry, which owns the read. */
  revision?: number;
  /**
   * Called after a rotate or revoke here. The page keeps its own token list for the
   * activity's token names, and the write is the event that invalidates it.
   */
  onTokensChanged?: () => void;
  /** The installer card's notices: the page toast is their one surface. */
  onNotice?: (notice: string | null) => void;
}) {
  /**
   * The page's status slot: the workspace policy in force, reported by the workspace read inside
   * WorkspaceAdmin (the page draws the chip; the section owns the answer). Null while the read is
   * in flight or after it failed, so the page never shows a policy it was not told.
   */
  const [accessPolicy, setAccessPolicy] = useState<"open" | "strict" | null>(null);
  /** Bumped by Access's one primary action; WorkspaceAdmin opens its grant form on a new ask. */
  const [grantAsk, setGrantAsk] = useState(0);
  return (
    <div className="page access-page">
      <PageHeading
        title="Access"
        description="Connect your clients and manage the credentials they use."
        kicker="Workspace"
        status={
          accessPolicy !== null ? (
            <p className="page-status" data-slot="status">
              <span className={accessPolicy === "open" ? "chip" : "chip chip-warn"}>
                {accessPolicy === "open" ? "Open" : "Strict"}
              </span>
            </p>
          ) : undefined
        }
        actions={
          <>
            <button
              type="button"
              className="primary"
              disabled={accessPolicy === null}
              onClick={() => setGrantAsk((ask) => ask + 1)}
            >
              Allow a machine
            </button>
            {/* The verb is the door to the Connect sheet; the sheet is a sheet only and mints,
                so the Access page keeps the registry and the Connect opener beside its primary. */}
            <button type="button" onClick={onConnect}>
              Connect a client
            </button>
          </>
        }
      />
      <WorkspaceAdmin devices={devices} onPolicy={setAccessPolicy} grantAsk={grantAsk} />
      <TokenManager
        device={device}
        devices={devices}
        focusTokenId={focusTokenId}
        revision={revision}
        onTokensChanged={onTokensChanged}
      />
      {/* The installer moved here from Home's first screen: this destination already owns
          connecting clients and bringing machines into the workspace. It is a disclosure,
          so the common Access screen is still its panels plus this card. */}
      {onNotice && <AccessSetupCard devices={devices} onNotice={onNotice} />}
    </div>
  );
}

/**
 * The credential registry: every token, its reach, and the two actions that change one.
 *
 * `GET /tokens` is the whole registry and the only list the console serves (there is no
 * `/tokens/<device>` route; asking for one made every Tokens open log a 405). Every record is
 * shown, whatever machine it was minted for: a row scoped elsewhere is a real token that exists,
 * and hiding it made the list look empty when it was not. The Scope column, not a filter, says
 * which machine each row reaches. A failed read keeps the list already on screen and says why.
 */
function TokenManager({
  device,
  devices,
  focusTokenId,
  revision,
  onTokensChanged
}: {
  device: Device | null;
  devices: Device[];
  focusTokenId: string | null;
  revision: number;
  /** Called after a rotate or revoke: the page's own token copy is now stale. */
  onTokensChanged?: () => void;
}) {
  const panelId = useId();
  const [tokens, setTokens] = useState<TokenMeta[] | null>(null);
  const [tokensError, setTokensError] = useState<string | null>(null);
  const [copiedId, setCopiedId] = useState<string | null>(null);
  // **THE LIST ANSWERS "WHICH DO I KEEP", SO A ROW IS ONE LINE AND ITS DETAILS ARE BEHIND ITS
  // OWN DISCLOSURE (the twenty-sixth list, item 3).** One record is open at a time, because a
  // row's detail is a record.
  const [openTokenId, setOpenTokenId] = useState<string | null>(null);
  const [rotating, setRotating] = useState<TokenMeta | null>(null);
  const [rotateBusy, setRotateBusy] = useState(false);
  const [rotateError, setRotateError] = useState<string | null>(null);
  const [revoking, setRevoking] = useState<TokenMeta | null>(null);
  const [revokeBusy, setRevokeBusy] = useState(false);
  const [revokeError, setRevokeError] = useState<string | null>(null);
  // The rotate answer keeps its one-time token value on this page until dismissed.
  const [rotated, setRotated] = useState<Created | null>(null);
  // The row a record's Manage asked for. A ref rather than an effect over the whole table: the
  // list is drawn from a fetch this component owns, so the row exists only after `tokens` answers.
  const focusedRow = useRef<HTMLTableRowElement | null>(null);

  const refresh = useCallback(async () => {
    try {
      const whole = await api.tokens();
      setTokens(mergeTokenRows(whole));
      setTokensError(null);
    } catch (cause) {
      setTokensError(message(cause));
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh, revision]);

  // Bring the token a record named into view once the list has answered. `scrollIntoView` is
  // absent in jsdom and in a runtime that cannot scroll; the row's mark still says which record
  // this is.
  useEffect(() => {
    if (!focusTokenId) return;
    // The refusal sent the operator here to read THIS credential; its record is what says what it
    // can reach, so the record opens with it rather than making the reader press twice.
    setOpenTokenId(focusTokenId);
    if (tokens === null) return;
    focusedRow.current?.scrollIntoView?.({ block: "center", behavior: "smooth" });
  }, [focusTokenId, tokens]);

  const rotate = async () => {
    if (!rotating) return;
    setRotateBusy(true);
    setRotateError(null);
    try {
      setRotated(await api.rotateToken(rotating.id));
      setRotating(null);
      await refresh();
      onTokensChanged?.();
    } catch (cause) {
      setRotateError(message(cause));
    } finally {
      setRotateBusy(false);
    }
  };

  const revoke = async () => {
    if (!revoking) return;
    setRevokeBusy(true);
    setRevokeError(null);
    try {
      // Both scopes are records in one registry, and the console revokes either by id at
      // `DELETE /tokens/<id>`. What the row's scope decides is which list it leaves and which
      // source it was read from; there is no second revoke route to choose between.
      await api.revokeToken(revoking.id);
      setRevoking(null);
      await refresh();
      onTokensChanged?.();
    } catch (cause) {
      setRevokeError(message(cause));
    } finally {
      setRevokeBusy(false);
    }
  };

  const copyId = async (id: string) => {
    if (await copyText(id)) {
      setCopiedId(id);
      window.setTimeout(() => setCopiedId((current) => (current === id ? null : current)), 2000);
    }
  };

  return (
    <>
      <section className="token-list" aria-label="Clients and tokens">
        <div className="token-list-head">
          <h2>Clients and tokens</h2>
        </div>
        {rotated && (
          <CreatedToken created={rotated} onDismiss={() => setRotated(null)} dismissLabel="Done" />
        )}
        {tokens === null && !tokensError && <p className="hint">Loading…</p>}
        {tokens !== null && tokens.length === 0 && (
          <p className="hint">
            A token is the credential a client keeps in its configuration, and none has been created
            yet; use Connect a client to create one.
          </p>
        )}
        {tokens !== null && tokens.length > 0 && (
          <div
            className="table-scroll token-table-scroll"
            role="region"
            aria-label="Token list"
            tabIndex={0}
          >
            <table className="token-table">
              <caption className="sr-only">Token list</caption>
              <thead>
                <tr>
                  <th scope="col">Name</th>
                  <th scope="col">Scope</th>
                  <th scope="col">
                    <span className="sr-only">Actions</span>
                  </th>
                </tr>
              </thead>
              <tbody>
                {tokens.map((entry) => {
                  const label = entry.name || shortId(entry.id);
                  const scope = scopeLabel(entry, devices, device?.id ?? null);
                  const focused = entry.id === focusTokenId;
                  const open = openTokenId === entry.id;
                  // **THE FACTS THAT DIFFER, IN THE ROW'S OWN VOICE.** A fleet token's reach is a
                  // count of the machines recorded on it; a device token's reach is the machine's
                  // name, which `scopeLabel` already words. The use is the `<Moment>` the row always
                  // carried, moved beside the count instead of under the id.
                  const reach =
                    tokenScope(entry) === "fleet"
                      ? `${(entry.device_ids ?? []).length} machine${
                          (entry.device_ids ?? []).length === 1 ? "" : "s"
                        }`
                      : scope.label;
                  const recordId = `${panelId}-token-record-${entry.id}`;
                  return (
                    <Fragment key={entry.id}>
                      <tr
                        className={`token-row${focused ? " is-managed" : ""}${
                          open ? " is-open" : ""
                        }`}
                        ref={focused ? focusedRow : undefined}
                      >
                        <td>
                          <div className="token-name">
                            <button
                              type="button"
                              className="token-disclosure"
                              aria-expanded={open}
                              aria-controls={recordId}
                              onClick={() =>
                                setOpenTokenId((current) => (current === entry.id ? null : entry.id))
                              }
                            >
                              <span className="token-chevron" aria-hidden="true">
                                ⌄
                              </span>
                              <strong>{label}</strong>
                            </button>
                            <span className="token-facts">
                              {reach} ·{" "}
                              {entry.last_used_ms == null ? (
                                "never used"
                              ) : (
                                <>used <Moment ts={entry.last_used_ms} /></>
                              )}
                            </span>
                          </div>
                        </td>
                        <td>
                          <span className="chip" title={scope.title}>
                            {scope.door}
                          </span>
                        </td>
                        <td className="token-actions">
                          <button
                            type="button"
                            className="mini"
                            onClick={() => {
                              setRotateError(null);
                              setRotating(entry);
                            }}
                          >
                            Rotate
                          </button>
                          <button
                            type="button"
                            className="mini"
                            onClick={() => {
                              setRevokeError(null);
                              setRevoking(entry);
                            }}
                          >
                            Revoke
                          </button>
                        </td>
                      </tr>
                      {open && (
                        <tr className="token-record-row" id={recordId}>
                          <td colSpan={3}>
                            <dl className="token-record">
                              <dt>Endpoint</dt>
                              <dd title={scope.title}>
                                <code className="mono">{scope.door}</code>
                                {" — "}
                                {tokenScope(entry) === "fleet"
                                  ? (entry.device_ids ?? []).length === 0
                                    ? "no machines recorded"
                                    : (entry.device_ids ?? [])
                                        .map(
                                          (id) =>
                                            devices.find((machine) => machine.id === id)?.name ||
                                            shortId(id)
                                        )
                                        .join(", ")
                                  : scope.label}
                              </dd>
                              <dt>Tools</dt>
                              <dd>
                                {entry.tools.length} tool{entry.tools.length === 1 ? "" : "s"} ·{" "}
                                {entry.allow_destructive ? "destructive allowed" : "read-only"}
                              </dd>
                              <dt>ID</dt>
                              <dd>
                                <code className="mono" title={entry.id}>
                                  {shortId(entry.id)}
                                </code>
                                <button
                                  type="button"
                                  className="mini"
                                  aria-label={`Copy id of ${label}`}
                                  onClick={() => void copyId(entry.id)}
                                >
                                  {copiedId === entry.id ? "Copied" : "Copy"}
                                </button>
                              </dd>
                              <dt>Created</dt>
                              <dd>
                                <Moment ts={entry.created_at_ms} />
                              </dd>
                              <dt>Expires</dt>
                              <dd>
                                {entry.expires_at_ms == null ? (
                                  "never"
                                ) : (
                                  <Moment ts={entry.expires_at_ms} />
                                )}
                              </dd>
                              <dt>Last used</dt>
                              <dd>
                                {entry.last_used_ms == null ? (
                                  "never"
                                ) : (
                                  <Moment ts={entry.last_used_ms} />
                                )}
                              </dd>
                            </dl>
                          </td>
                        </tr>
                      )}
                    </Fragment>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
        {tokensError && (
          <p className="error" role="alert" title={tokensError}>
            The token list could not be read. Leave Access and open it again.
          </p>
        )}
      </section>

      {rotating && (
        <Modal
          title={`Rotate "${rotating.name}"?`}
          onClose={() => {
            if (!rotateBusy) setRotating(null);
          }}
        >
          <p className="hint">
            The old token stops working immediately: every client still using it is refused on its
            next request. The new one keeps this token's name, machine scope, tools and destructive
            consent, and its value is shown once, right after — the console keeps only its hash.
          </p>
          <p className="hint">
            The new token's expiry is a fresh period of the same length, counted from this rotation
            — or never, if this token never expires.
          </p>
          {rotateError && (
            <p className="error" role="alert" title={rotateError}>
              The token could not be rotated. The old token still works; try again.
            </p>
          )}
          <div className="modal-actions">
            <button type="button" disabled={rotateBusy} onClick={() => setRotating(null)}>
              Cancel
            </button>
            <button type="button" className="primary" disabled={rotateBusy} onClick={() => void rotate()}>
              {rotateBusy ? "Rotating…" : "Rotate token"}
            </button>
          </div>
        </Modal>
      )}

      {revoking && (
        <Modal
          title={`Revoke "${revoking.name}"?`}
          onClose={() => {
            if (!revokeBusy) setRevoking(null);
          }}
        >
          <p className="hint">
            {tokenScope(revoking) === "fleet" ? "This token is accepted on /mcp/all. " : ""}
            Any client using this token stops on its next request, and the token cannot be
            recovered. To keep the client working, create a new token and update its configuration.
          </p>
          {revokeError && (
            <p className="error" role="alert" title={revokeError}>
              The token could not be revoked. It still works; try again.
            </p>
          )}
          <div className="modal-actions">
            <button type="button" disabled={revokeBusy} onClick={() => setRevoking(null)}>
              Cancel
            </button>
            <button type="button" className="primary" disabled={revokeBusy} onClick={() => void revoke()}>
              {revokeBusy ? "Revoking…" : "Revoke token"}
            </button>
          </div>
        </Modal>
      )}
    </>
  );
}
