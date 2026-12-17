/**
 * The Fleet pages (design 2026-12-17 §3.5): Overview, Machines, Activity and Access.
 *
 * They render only while this machine is joined; LocalApp mounts one at a time under
 * `#fleet/<page>`. Each page draws exactly what the group proxy answered, and every read has a
 * bounded loading state that becomes a named error with one Retry — never an open-ended skeleton.
 * Mutating actions are gated: a member sees the admin-only controls disabled with the reason,
 * not hidden, so the role is visible without a second role pill in the topbar.
 */
import { useEffect, useMemo, useRef, useState } from "react";
import { age } from "../age";
import { lineTimeLabel } from "../auditTime";
import { clientConfig, CLIENT_IDS, CLIENT_LABELS, type ClientId } from "../clientConfig";
import { copyText } from "../copy";
import { clockTime, exactMoment, shortId as formatShortId } from "../format";
import type {
  FetchLike,
  GroupAuditLine,
  GroupInfo,
  GroupMachine,
  GroupToken
} from "../localApi";
import {
  groupAction,
  readGroupEpoch,
  readGroupTokens
} from "../localApi";

/** One bounded read's page state: loading until an answer names ready, failed or unavailable. */
export type GroupListState<T> = {
  state: "loading" | "ready" | "failed" | "unavailable";
  items: T[];
  reason: string | null;
};

export const emptyGroupList = <T,>(): GroupListState<T> => ({
  state: "loading",
  items: [],
  reason: null
});

/** The sentence one unavailable/failed read draws; the Retry sits beside it. */
export function groupReadSentence(kind: "fleet" | "audit" | "tokens" | "epoch", state: { state: string; reason?: string | null }): string | null {
  if (state.state === "unavailable") {
    return "The group service is not available on this machine yet (HTTP 404). Nothing is shown rather than an empty group.";
  }
  if (state.state === "failed") {
    return `The group service could not read this ${kind}: ${state.reason ?? "no answer"}.`;
  }
  return null;
}

/** One error notice with the page's Retry: the failure's one statement and one action. */
export function GroupError({
  message,
  onRetry,
  slot = "fleet"
}: {
  message: string;
  onRetry?: () => void;
  slot?: "fleet" | "group" | "access";
}) {
  return (
    <div className="lf-error" role="alert" data-lf-fleet-error={slot === "fleet" ? "true" : undefined} data-lf-group-error={slot === "group" ? "true" : undefined}>
      <span>{message}</span>
      {onRetry && (
        <button type="button" className="lf-btn lf-btn-small" onClick={onRetry}>
          Retry
        </button>
      )}
    </div>
  );
}

/** Role for display: `admin` / `member` / anything else the host names, capitalised in one place. */
export function roleLabel(role: string | null | undefined): string {
  const value = (role ?? "").trim().toLowerCase();
  if (value === "admin" || value === "owner" || value === "host") return "Admin";
  if (value === "member" || value === "") return "Member";
  return value.charAt(0).toUpperCase() + value.slice(1);
}

/** The one summary line the group panel and rail footer share: `N machines · X online · Y offline`. */
export function membersSentence(members: readonly { online: boolean }[]): string {
  const total = members.length;
  const online = members.filter((member) => member.online).length;
  const offline = total - online;
  return `${total} machine${total === 1 ? "" : "s"} · ${online} online · ${offline} offline`;
}

function machineStatus(machine: { online: boolean }): string {
  return machine.online ? "Online" : "Offline";
}

function lastSeenText(ms: number | null): string {
  if (ms === null) return "never";
  // `last_seen_ms` / `last_used_ms` are epoch milliseconds; `age()` spells a clamped duration.
  const elapsed = Math.max(0, Date.now() - ms);
  return `${age(elapsed)} ago · ${clockTime(ms)}`;
}

function groupFactsList(
  group: GroupInfo,
  thisId: string,
  thisName: string
): { label: string; value: string; slot?: string }[] {
  const facts: { label: string; value: string; slot?: string }[] = [
    { label: "Group", value: group.name },
    { label: "Group ID", value: group.id, slot: "id" },
    { label: "Group address", value: group.host, slot: "address" },
    { label: "Your role", value: roleLabel(group.role), slot: "role" },
    { label: "Members", value: membersSentence(group.members), slot: "members" },
    { label: "This machine", value: `${thisName} · ${roleLabel(group.role)}` }
  ];
  // A member list without this machine's id still names the local machine; when the host marks it
  // the panel says which row is this one.
  void thisId;
  return facts;
}

/** Group facts as a definition list, with the hooks the group panel and Overview share. */
export function GroupFacts({ group, thisId, thisName }: { group: GroupInfo; thisId: string; thisName: string }) {
  return (
    <dl className="lf-facts">
      {groupFactsList(group, thisId, thisName).map((fact) => (
        <div key={fact.label}>
          <dt>{fact.label}</dt>
          <dd
            data-lf-group-id={fact.slot === "id" ? "true" : undefined}
            data-lf-group-address={fact.slot === "address" ? "true" : undefined}
            data-lf-group-role={fact.slot === "role" ? "true" : undefined}
            data-lf-group-members={fact.slot === "members" ? "true" : undefined}
          >
            {fact.value}
          </dd>
        </div>
      ))}
    </dl>
  );
}

// ── MCP client card ───────────────────────────────────────────────────────────────────────────

function ClientConfigBlock({
  url,
  tokenHint,
  label
}: {
  url: string;
  tokenHint: string;
  label: string;
}) {
  const [client, setClient] = useState<ClientId>("dsh");
  const [copied, setCopied] = useState(false);
  const config = clientConfig(client, url);
  const copy = async () => {
    const ok = await copyText(config);
    setCopied(ok);
  };
  return (
    <div className="lf-client-config">
      <div className="lf-client-tabs" role="group" aria-label={`${label} client`}>
        {CLIENT_IDS.map((id) => (
          <button
            key={id}
            type="button"
            className={"lf-seg" + (id === client ? " is-on" : "")}
            aria-pressed={id === client}
            onClick={() => {
              setClient(id);
              setCopied(false);
            }}
          >
            {CLIENT_LABELS[id]}
          </button>
        ))}
      </div>
      <pre className="lf-code" aria-label={`${label} configuration for ${CLIENT_LABELS[client]}`}>{config}</pre>
      <div className="lf-copy-row">
        <span className="lf-muted">{tokenHint}</span>
        <button type="button" className="lf-btn lf-btn-small" onClick={() => void copy()}>
          {copied ? "Copied" : "Copy config"}
        </button>
      </div>
    </div>
  );
}

/**
 * The Access/MCP client card: this machine's `/mcp` door with the local install token, and when
 * joined the group's `/mcp/all` door with a fleet token. Tokens here are AI-client credentials,
 * never an operator sign-in: the page has no sign-in of its own and never stores a secret.
 */
export function McpClientsCard({
  localEndpoint,
  tokenFile,
  tokenCommand,
  group,
  groupEndpoint,
  slot
}: {
  localEndpoint: string;
  tokenFile: string | null;
  tokenCommand: string | null;
  group: GroupInfo | null;
  groupEndpoint: string;
  slot?: "access" | "panel";
}) {
  return (
    <section className="lf-mcp-card" aria-labelledby={`lf-mcp-title-${slot ?? "x"}`} data-lf-mcp-section={slot}>
      <header>
        <h3 id={`lf-mcp-title-${slot ?? "x"}`}>MCP clients</h3>
        <p className="lf-muted">
          AI clients connect to these localhost endpoints with a token. They are not a sign-in:
          this page needs no token and stores none.
        </p>
      </header>
      <div className="lf-mcp-row">
        <div className="lf-mcp-facts">
          <span className="lf-label">This machine</span>
          <code className="lf-endpoint" data-lf-mcp-local={slot === "panel" ? "true" : undefined}>
            {localEndpoint}
          </code>
          <span className="lf-muted">
            Reaches this machine only · device install token
            {tokenFile !== null ? (
              <>
                {" "}from <code>{tokenFile}</code>
                {tokenCommand !== null ? <> ({tokenCommand})</> : null}
              </>
            ) : (
              " from this machine's install-token file (reading the file path failed)"
            )}
            .
          </span>
        </div>
        <ClientConfigBlock
          url={localEndpoint}
          label="This machine"
          tokenHint="Replace <token> with the contents of the token file."
        />
      </div>
      <div className="lf-mcp-row lf-mcp-row-group">
        <div className="lf-mcp-facts">
          <span className="lf-label">Whole group{group !== null ? ` · ${group.name}` : ""}</span>
          {group !== null ? (
            <>
              <code className="lf-endpoint" data-lf-mcp-group={slot === "panel" ? "true" : undefined}>
                {groupEndpoint}
              </code>
              <span className="lf-muted">
                Any machine in group &ldquo;{group.name}&rdquo; · fleet token minted below (or in the
                group panel) · requires the <code>device</code> argument.
              </span>
            </>
          ) : (
            <span className="lf-muted">
              Not in a group. After this machine joins a group, <code>{groupEndpoint}</code> appears
              here with a fleet token for any machine in the group.
            </span>
          )}
        </div>
        {group !== null && (
          <ClientConfigBlock
            url={groupEndpoint}
            label="Whole group"
            tokenHint="Replace <token> with a fleet token; its scope limits which machines it reaches."
          />
        )}
      </div>
    </section>
  );
}

// ── Overview ──────────────────────────────────────────────────────────────────────────────────

export function LocalOverview({
  group,
  thisId,
  thisName,
  machines,
  fleet,
  fleetReason,
  audit,
  auditReason,
  onRetryFleet,
  onRetryAudit,
  onOpenMachine,
  onAddMachine
}: {
  group: GroupInfo;
  thisId: string;
  thisName: string;
  machines: GroupMachine[];
  fleet: GroupListState<GroupMachine>;
  fleetReason: string | null;
  audit: GroupListState<GroupAuditLine>;
  auditReason: string | null;
  onRetryFleet: () => void;
  onRetryAudit: () => void;
  onOpenMachine: (id: string) => void;
  onAddMachine: () => void;
}) {
  const online = machines.filter((machine) => machine.online).length;
  const verdict =
    fleet.state === "loading"
      ? "Reading the group's machines…"
      : fleet.state === "failed" || fleet.state === "unavailable"
        ? "The group's machine list could not be read; Retry above."
        : machines.length === 0
          ? "No machines in this group yet. Add one with the group address and a one-time code."
          : `Group "${group.name}" is online · ${online} of ${machines.length} machine${machines.length === 1 ? "" : "s"} online`;
  return (
    <div className="lf-stack" data-lf-fleet-page="overview">
      <section className="lf-card" aria-labelledby="lf-overview-group">
        <header className="lf-card-head">
          <h2 id="lf-overview-group">Group facts</h2>
          <span className="lf-pill lf-pill-ok"><span className="lf-dot lf-dot-ok" aria-hidden="true" />Online</span>
        </header>
        <p className="lf-verdict" role="status" data-lf-fleet-verdict>{verdict}</p>
        <GroupFacts group={group} thisId={thisId} thisName={thisName} />
        <div className="lf-actions-row">
          <button type="button" className="lf-btn" onClick={onAddMachine}>Add machine</button>
        </div>
      </section>

      <section className="lf-card" aria-labelledby="lf-overview-machines">
        <header className="lf-card-head">
          <h2 id="lf-overview-machines">Machines</h2>
          <button type="button" className="lf-btn lf-btn-small" onClick={onRetryFleet}>Refresh</button>
        </header>
        <GroupReadNotice kind="fleet" state={fleet} reason={fleetReason} onRetry={onRetryFleet} />
        {fleet.state === "ready" && machines.length === 0 ? (
          <p className="lf-muted">No machines in this group yet.</p>
        ) : machines.length > 0 ? (
          <table className="lf-table">
            <caption className="sr-only">Group machines</caption>
            <thead>
              <tr><th scope="col">Machine</th><th scope="col">State</th><th scope="col">Version</th><th scope="col">Role</th><th scope="col">Last seen</th><th scope="col">Open</th></tr>
            </thead>
            <tbody>
              {machines.map((machine) => (
                <tr key={machine.id}>
                  <th scope="row">
                    <span className="lf-machine-name">{machine.name}</span>
                    {machine.id === thisId && <span className="lf-tag">this machine</span>}
                  </th>
                  <td><span className={"lf-pill " + (machine.online ? "lf-pill-ok" : "lf-pill-off")}><span className={"lf-dot " + (machine.online ? "lf-dot-ok" : "lf-dot-off")} aria-hidden="true" />{machineStatus(machine)}</span></td>
                  <td>{machine.version ?? "unknown"}</td>
                  <td>{roleLabel(machine.role)}</td>
                  <td>{lastSeenText(machine.lastSeenMs)}</td>
                  <td><button type="button" className="lf-btn lf-btn-small" onClick={() => onOpenMachine(machine.id)}>Open</button></td>
                </tr>
              ))}
            </tbody>
          </table>
        ) : null}
      </section>

      <section className="lf-card" aria-labelledby="lf-overview-activity">
        <header className="lf-card-head">
          <h2 id="lf-overview-activity">Recent group activity</h2>
          <button type="button" className="lf-btn lf-btn-small" onClick={onRetryAudit}>Refresh</button>
        </header>
        <GroupReadNotice kind="audit" state={audit} reason={auditReason} onRetry={onRetryAudit} />
        {audit.state === "ready" && audit.items.length === 0 ? (
          <p className="lf-muted">No group activity in the window yet.</p>
        ) : audit.items.length > 0 ? (
          <ul className="lf-activity-list">
            {audit.items.slice(0, 8).map((line, index) => (
              <li key={`${line.tsMs}-${index}`}>
                <time dateTime={new Date(line.tsMs).toISOString()} title={exactMoment(line.tsMs)}>{clockTime(line.tsMs)}</time>
                <span className="lf-activity-tool">{line.tool || line.kind}</span>
                <span className="lf-activity-machine">{machineNameOf(line.deviceId, machines)}</span>
                <span className={"lf-activity-status" + (line.status !== null && line.status >= 400 ? " is-failed" : "")}>{line.status ?? "—"}</span>
                <span className="lf-activity-sentence">{line.sentence}</span>
              </li>
            ))}
          </ul>
        ) : null}
      </section>
    </div>
  );
}

function machineNameOf(deviceId: string, machines: readonly GroupMachine[]): string {
  const found = machines.find((machine) => machine.id === deviceId);
  return found ? found.name : deviceId === "" ? "group" : formatShortId(deviceId);
}

function GroupReadNotice({
  kind,
  state,
  reason,
  onRetry
}: {
  kind: "fleet" | "audit";
  state: { state: string; reason?: string | null };
  reason: string | null;
  onRetry: () => void;
}) {
  if (state.state === "loading") return <p className="lf-muted" role="status">Reading the group's {kind === "fleet" ? "machines" : "activity"}…</p>;
  const sentence = groupReadSentence(kind, { state: state.state, reason });
  if (sentence === null) return null;
  return <GroupError message={sentence} onRetry={onRetry} />;
}

// ── Machines ──────────────────────────────────────────────────────────────────────────────────

export function LocalMachines({
  group,
  thisId,
  machines,
  fleet,
  fleetReason,
  onRetryFleet,
  onOpenMachine,
  onAddMachine,
  onChanged,
  fetchFn
}: {
  group: GroupInfo;
  thisId: string;
  machines: GroupMachine[];
  fleet: GroupListState<GroupMachine>;
  fleetReason: string | null;
  onRetryFleet: () => void;
  onOpenMachine: (id: string) => void;
  onAddMachine: () => void;
  onChanged: () => void;
  fetchFn: FetchLike;
}) {
  const admin = roleLabel(group.role) === "Admin";
  const [removing, setRemoving] = useState<string | null>(null);
  const [confirming, setConfirming] = useState<string | null>(null);
  const [removeError, setRemoveError] = useState<{ message: string; retry: () => void } | null>(null);
  const remove = async (id: string) => {
    setRemoving(id);
    setRemoveError(null);
    const result = await groupAction(`/api/group/machines/${encodeURIComponent(id)}/remove`, {}, fetchFn);
    setRemoving(null);
    setConfirming(null);
    if (result.kind === "ok") {
      onChanged();
      return;
    }
    const message =
      result.kind === "unavailable"
        ? "The group service is not available on this machine yet (HTTP 404). Nothing was removed."
        : `The group refused to remove this machine: ${result.reason}.`;
    setRemoveError({ message, retry: () => void remove(id) });
  };
  return (
    <div className="lf-stack" data-lf-fleet-page="machines">
      <section className="lf-card" aria-labelledby="lf-machines-list">
        <header className="lf-card-head">
          <h2 id="lf-machines-list">Machines in group &ldquo;{group.name}&rdquo;</h2>
          <div className="lf-actions-row">
            <button type="button" className="lf-btn lf-btn-small" onClick={onRetryFleet}>Refresh</button>
            <button type="button" className="lf-btn lf-btn-primary lf-btn-small" onClick={onAddMachine}>Add machine</button>
          </div>
        </header>
        <GroupReadNotice kind="fleet" state={fleet} reason={fleetReason} onRetry={onRetryFleet} />
        {removeError !== null && <GroupError message={removeError.message} onRetry={removeError.retry} />}
        {fleet.state === "ready" && machines.length === 0 ? (
          <p className="lf-muted">No machines in this group yet. Use Add machine to get the group address and a one-time code.</p>
        ) : machines.length > 0 ? (
          <table className="lf-table">
            <caption className="sr-only">Machines in this group</caption>
            <thead>
              <tr><th scope="col">Machine</th><th scope="col">State</th><th scope="col">Version</th><th scope="col">Role</th><th scope="col">Last seen</th><th scope="col">Actions</th></tr>
            </thead>
            <tbody>
              {machines.map((machine) => {
                const isThis = machine.id === thisId;
                const confirmingThis = confirming === machine.id;
                return (
                  <tr key={machine.id}>
                    <th scope="row">
                      <span className="lf-machine-name">{machine.name}</span>
                      {isThis && <span className="lf-tag">this machine</span>}
                      <span className="lf-muted lf-id">{formatShortId(machine.id)}</span>
                    </th>
                    <td><span className={"lf-pill " + (machine.online ? "lf-pill-ok" : "lf-pill-off")}><span className={"lf-dot " + (machine.online ? "lf-dot-ok" : "lf-dot-off")} aria-hidden="true" />{machineStatus(machine)}</span></td>
                    <td>{machine.version ?? "unknown"}</td>
                    <td>{roleLabel(machine.role)}</td>
                    <td>{lastSeenText(machine.lastSeenMs)}</td>
                    <td>
                      <div className="lf-row-actions">
                        <button type="button" className="lf-btn lf-btn-small" onClick={() => onOpenMachine(machine.id)}>Open</button>
                        {isThis ? (
                          <span className="lf-muted lf-gated" title="Leave the group from the group panel on this machine.">Remove in group panel</span>
                        ) : confirmingThis ? (
                          <>
                            <button
                              type="button"
                              className="lf-btn lf-btn-danger lf-btn-small"
                              disabled={removing === machine.id}
                              onClick={() => void remove(machine.id)}
                            >
                              {removing === machine.id ? "Removing…" : "Confirm remove"}
                            </button>
                            <button type="button" className="lf-btn lf-btn-small" onClick={() => setConfirming(null)}>Cancel</button>
                          </>
                        ) : (
                          <button
                            type="button"
                            className="lf-btn lf-btn-small"
                            disabled={!admin}
                            title={admin ? undefined : "Only a group admin can remove a machine."}
                            onClick={() => setConfirming(machine.id)}
                          >
                            Remove
                          </button>
                        )}
                      </div>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        ) : null}
        {!admin && (
          <p className="lf-gated-note">Only a group admin can add or remove machines and mint tokens. An admin can issue a pairing code; redeem it from the group panel to make this machine an admin.</p>
        )}
      </section>
    </div>
  );
}

// ── Activity ──────────────────────────────────────────────────────────────────────────────────

export function LocalActivity({
  group,
  machines,
  audit,
  auditReason,
  onRetryAudit
}: {
  group: GroupInfo;
  machines: readonly GroupMachine[];
  audit: GroupListState<GroupAuditLine>;
  auditReason: string | null;
  onRetryAudit: () => void;
}) {
  const [status, setStatus] = useState<"all" | "failed">("all");
  const [device, setDevice] = useState("all");
  const now = Date.now();
  const lines = useMemo(() => {
    return audit.items.filter((line) => {
      if (status === "failed" && !(line.status !== null && line.status >= 400)) return false;
      if (device !== "all" && line.deviceId !== device) return false;
      return true;
    });
  }, [audit.items, status, device]);
  return (
    <div className="lf-stack" data-lf-fleet-page="activity">
      <section className="lf-card" aria-labelledby="lf-activity-list">
        <header className="lf-card-head">
          <h2 id="lf-activity-list">Group activity</h2>
          <div className="lf-actions-row">
            <label className="lf-field-inline">
              <span>Status</span>
              <select value={status} onChange={(event) => setStatus(event.target.value as "all" | "failed")}>
                <option value="all">All calls</option>
                <option value="failed">Failed only</option>
              </select>
            </label>
            <label className="lf-field-inline">
              <span>Machine</span>
              <select value={device} onChange={(event) => setDevice(event.target.value)}>
                <option value="all">All machines</option>
                {machines.map((machine) => (
                  <option key={machine.id} value={machine.id}>{machine.name}</option>
                ))}
              </select>
            </label>
            <button type="button" className="lf-btn lf-btn-small" onClick={onRetryAudit}>Refresh</button>
          </div>
        </header>
        <p className="lf-muted">
          The window the group host answered for group &ldquo;{group.name}&rdquo;. Local-only history stays on this machine.
        </p>
        {audit.state === "loading" ? (
          <p className="lf-muted" role="status">Reading the group audit…</p>
        ) : groupReadSentence("audit", { state: audit.state, reason: auditReason }) !== null ? (
          <GroupError message={groupReadSentence("audit", { state: audit.state, reason: auditReason })!} onRetry={onRetryAudit} />
        ) : lines.length === 0 ? (
          <p className="lf-muted">{audit.items.length === 0 ? "No group activity in the window yet." : "No calls match these filters."}</p>
        ) : (
          <table className="lf-table">
            <caption className="sr-only">Group audit lines</caption>
            <thead>
              <tr><th scope="col">Time</th><th scope="col">Machine</th><th scope="col">Tool</th><th scope="col">Caller</th><th scope="col">Status</th><th scope="col">Result</th></tr>
            </thead>
            <tbody>
              {lines.slice(0, 60).map((line, index) => (
                <tr key={`${line.tsMs}-${index}`}>
                  <td><time dateTime={new Date(line.tsMs).toISOString()} title={exactMoment(line.tsMs)}>{lineTimeLabel(line.tsMs, now)}</time></td>
                  <td>{machineNameOf(line.deviceId, machines)}</td>
                  <td><code className="lf-tool">{line.tool || line.kind}</code></td>
                  <td>{line.caller}{line.tokenId !== "" ? ` · ${formatShortId(line.tokenId)}` : ""}</td>
                  <td><span className={"lf-status-code" + (line.status !== null && line.status >= 400 ? " is-failed" : "")}>{line.status ?? "—"}</span></td>
                  <td className="lf-result-cell">{line.sentence}</td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </section>
    </div>
  );
}

// ── Access ────────────────────────────────────────────────────────────────────────────────────

export function LocalAccess({
  group,
  localEndpoint,
  tokenFile,
  tokenCommand,
  groupEndpoint,
  fetchFn,
  onChanged,
  onOpenGroupPanel
}: {
  group: GroupInfo;
  localEndpoint: string;
  tokenFile: string | null;
  tokenCommand: string | null;
  groupEndpoint: string;
  fetchFn: FetchLike;
  onChanged: () => void;
  onOpenGroupPanel: () => void;
}) {
  const admin = roleLabel(group.role) === "Admin";
  const [tokens, setTokens] = useState<GroupListState<GroupToken>>(emptyGroupList());
  const [epoch, setEpoch] = useState<{ state: "loading" | "ready" | "failed" | "unavailable"; fields: { label: string; value: string }[]; reason: string | null }>({
    state: "loading",
    fields: [],
    reason: null
  });
  const [reload, setReload] = useState(0);
  const [name, setName] = useState("");
  const [allowDestructive, setAllowDestructive] = useState(false);
  const [minting, setMinting] = useState(false);
  const [created, setCreated] = useState<{ token: string; name: string } | null>(null);
  const [actionError, setActionError] = useState<{ message: string; retry?: () => void } | null>(null);
  const [busyId, setBusyId] = useState<string | null>(null);
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  useEffect(() => {
    let live = true;
    setTokens((current) => ({ ...current, state: "loading" }));
    void readGroupTokens(fetchFn).then((result) => {
      if (!live) return;
      if (result.kind === "ok") setTokens({ state: "ready", items: result.tokens, reason: null });
      else if (result.kind === "unavailable") setTokens({ state: "unavailable", items: [], reason: null });
      else setTokens({ state: "failed", items: [], reason: result.status === 403 ? "only a group admin can list AI tokens" : result.reason });
    });
    void readGroupEpoch(fetchFn).then((result) => {
      if (!live) return;
      if (result.kind === "ok") setEpoch({ state: "ready", fields: result.fields, reason: null });
      else if (result.kind === "unavailable") setEpoch({ state: "unavailable", fields: [], reason: null });
      else setEpoch({ state: "failed", fields: [], reason: result.reason });
    });
    return () => {
      live = false;
    };
  }, [fetchFn, reload]);

  const mint = async () => {
    const trimmedName = name.trim();
    if (trimmedName === "" || minting) return;
    setMinting(true);
    setActionError(null);
    setCreated(null);
    const result = await groupAction("/api/group/tokens", { name: trimmedName, allow_destructive: allowDestructive }, fetchFn);
    setMinting(false);
    if (result.kind === "ok") {
      const body = result.value as { token?: unknown; name?: unknown } | null;
      const token = body && typeof body.token === "string" ? body.token : "";
      setCreated({ token, name: typeof body?.name === "string" ? body.name : trimmedName });
      setName("");
      setAllowDestructive(false);
      setReload((value) => value + 1);
      onChanged();
      return;
    }
    const message =
      result.kind === "unavailable"
        ? "The group service is not available on this machine yet (HTTP 404). No token was minted."
        : result.status === 403
          ? "Only a group admin can mint AI tokens."
          : `The group refused to mint a token: ${result.reason}.`;
    setActionError({ message, retry: () => void mint() });
  };

  const revoke = async (id: string) => {
    setBusyId(id);
    setActionError(null);
    const result = await groupAction(`/api/group/tokens/${encodeURIComponent(id)}`, {}, fetchFn, "DELETE");
    setBusyId(null);
    if (result.kind === "ok") {
      setReload((value) => value + 1);
      onChanged();
      return;
    }
    const message =
      result.kind === "unavailable"
        ? "The group service is not available on this machine yet (HTTP 404). Nothing was revoked."
        : result.status === 403
          ? "Only a group admin can revoke AI tokens."
          : `The group refused to revoke this token: ${result.reason}.`;
    setActionError({ message, retry: () => void revoke(id) });
  };

  return (
    <div className="lf-stack" data-lf-fleet-page="access">
      <McpClientsCard
        localEndpoint={localEndpoint}
        tokenFile={tokenFile}
        tokenCommand={tokenCommand}
        group={group}
        groupEndpoint={groupEndpoint}
        slot="access"
      />

      <section className="lf-card" aria-labelledby="lf-access-tokens">
        <header className="lf-card-head">
          <h2 id="lf-access-tokens">AI tokens</h2>
          <button type="button" className="lf-btn lf-btn-small" onClick={() => setReload((value) => value + 1)}>Refresh</button>
        </header>
        <p className="lf-muted">
          Fleet tokens authorize an AI client against group &ldquo;{group.name}&rdquo; through{" "}
          <code>{groupEndpoint}</code>. They are not an operator sign-in and cannot open this page.
        </p>
        {!admin && (
          <p className="lf-gated-note">You are a member of this group. Only a group admin can mint or revoke AI tokens; existing tokens are shown read-only.</p>
        )}
        {created !== null && (
          <div className="lf-created" role="status" data-lf-created-token>
            <p><strong>{created.name}</strong> was created. This token is shown once; copy it now.</p>
            <code className="lf-token-value">{created.token === "" ? "The group did not return the token value." : created.token}</code>
            <div className="lf-copy-row">
              <span className="lf-muted">Paste it into the client configuration as the bearer token.</span>
              {created.token !== "" && (
                <button type="button" className="lf-btn lf-btn-small" onClick={() => void copyText(created.token)}>Copy token</button>
              )}
            </div>
          </div>
        )}
        {actionError !== null && <GroupError message={actionError.message} onRetry={actionError.retry} slot="access" />}
        {admin && (
          <form
            className="lf-mint-form"
            onSubmit={(event) => {
              event.preventDefault();
              void mint();
            }}
          >
            <label>
              <span>Token name</span>
              <input
                value={name}
                onChange={(event) => setName(event.target.value)}
                placeholder="e.g. workstation agent"
                aria-label="Token name"
              />
            </label>
            <label className="lf-check">
              <input
                type="checkbox"
                checked={allowDestructive}
                onChange={(event) => setAllowDestructive(event.target.checked)}
                aria-label="Allow tools that can change machines"
              />
              <span>Allow tools that can change machines</span>
            </label>
            <button type="submit" className="lf-btn lf-btn-primary" disabled={minting || name.trim() === ""}>
              {minting ? "Minting…" : "Mint token"}
            </button>
          </form>
        )}
        {tokens.state === "loading" ? (
          <p className="lf-muted" role="status">Reading AI tokens…</p>
        ) : groupReadSentence("tokens", { state: tokens.state, reason: tokens.reason }) !== null ? (
          <GroupError
            message={groupReadSentence("tokens", { state: tokens.state, reason: tokens.reason })!}
            onRetry={() => setReload((value) => value + 1)}
            slot="access"
          />
        ) : tokens.items.length === 0 ? (
          <p className="lf-muted">{admin ? "No AI tokens minted yet." : "No AI tokens are visible. A group admin can list and mint them."}</p>
        ) : (
          <table className="lf-table">
            <caption className="sr-only">AI tokens</caption>
            <thead>
              <tr><th scope="col">Name</th><th scope="col">Scope</th><th scope="col">Changes</th><th scope="col">Last used</th><th scope="col">Action</th></tr>
            </thead>
            <tbody>
              {tokens.items.map((token) => (
                <tr key={token.id}>
                  <th scope="row">{token.name}<span className="lf-muted lf-id"> {formatShortId(token.id)}</span></th>
                  <td>{token.deviceIds.length === 0 ? "all group machines" : `${token.deviceIds.length} machine${token.deviceIds.length === 1 ? "" : "s"}`}</td>
                  <td>{token.allowDestructive === true ? "allowed" : token.allowDestructive === false ? "read-only" : "unknown"}</td>
                  <td>{token.lastUsedMs !== null ? lastSeenText(token.lastUsedMs) : "never"}</td>
                  <td>
                    <button
                      type="button"
                      className="lf-btn lf-btn-small"
                      disabled={!admin || busyId === token.id}
                      title={admin ? undefined : "Only a group admin can revoke AI tokens."}
                      onClick={() => void revoke(token.id)}
                    >
                      {busyId === token.id ? "Revoking…" : "Revoke"}
                    </button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </section>

      <section className="lf-card" aria-labelledby="lf-access-epoch">
        <header className="lf-card-head">
          <h2 id="lf-access-epoch">Epoch &amp; custody</h2>
        </header>
        {epoch.state === "loading" ? (
          <p className="lf-muted" role="status">Reading epoch facts…</p>
        ) : epoch.state === "ready" && epoch.fields.length > 0 ? (
          <dl className="lf-facts">
            {epoch.fields.map((field) => (
              <div key={field.label}><dt>{field.label}</dt><dd>{field.value}</dd></div>
            ))}
          </dl>
        ) : epoch.state === "ready" ? (
          <p className="lf-muted">The group host answered without epoch facts.</p>
        ) : (
          <GroupError
            message={
              epoch.state === "unavailable"
                ? "The group service does not expose epoch and custody facts on this build yet."
                : `The group could not read epoch facts: ${epoch.reason ?? "no answer"}.`
            }
            onRetry={() => setReload((value) => value + 1)}
            slot="access"
          />
        )}
        <div className="lf-actions-row">
          <button type="button" className="lf-btn lf-btn-small" onClick={onOpenGroupPanel}>Open group panel</button>
          <span className="lf-muted">Admin pairing codes are issued (admin) and redeemed (member) in the group panel; custody ceremonies stay on the group host.</span>
        </div>
      </section>
    </div>
  );
}

/** Fleet page shell: one h1, one-line purpose and the page body. */
export function FleetPage({
  page,
  group,
  children,
  actions
}: {
  page: "overview" | "machines" | "activity" | "access";
  group: GroupInfo;
  children: React.ReactNode;
  actions?: React.ReactNode;
}) {
  const copy = {
    overview: {
      title: "Overview",
      description: `Group facts, machines and recent activity for group "${group.name}".`
    },
    machines: {
      title: "Machines",
      description: `Every machine in group "${group.name}", its presence, version and role.`
    },
    activity: {
      title: "Activity",
      description: `What AI clients and machines called in group "${group.name}".`
    },
    access: {
      title: "Access",
      description: `MCP endpoints and AI-client tokens for this machine and group "${group.name}".`
    }
  }[page];
  return (
    <div className="lf-page" data-lf-fleet="true">
      <header className="lf-page-head">
        <div>
          <h1 className="lf-title" data-lf-page-title>{copy.title}</h1>
          <p className="lf-sub">{copy.description}</p>
        </div>
        {actions && <div className="lf-page-actions">{actions}</div>}
      </header>
      {children}
    </div>
  );
}
