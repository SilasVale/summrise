import { useId, useMemo, useRef, useState } from "react";
import { api, type Created, type Device } from "./api";
import { groupByCapability } from "./capabilities";
import { CLIENT_IDS, CLIENT_LABELS, clientConfig, type ClientId } from "./clientConfig";
import { copyText } from "./copy";
import { CreatedToken } from "./CreatedToken";
import { lastHeardMs, message, seenAgo, shortId } from "./format";
import { Sheet } from "./Sheet";
import { SegmentedTabs } from "./SegmentedTabs";
import { toolsReadState } from "./toolsRead";
import { useFieldError } from "./useFieldError";
import { useLiveTools } from "./useLiveTools";
import { useToolCatalogue } from "./useToolCatalogue";
import { type TokenScope } from "./tokenScopes";
import { ErrorLine } from "./ui/ErrorLine";

export type ConnectSection = "endpoint" | "clients";

/**
 * The sheet's tab bar has two tabs (C1): the endpoint, and the credentials a client needs. The
 * credential tab is one name for the client configuration and the mint form, so the area is
 * `Access`, the sheet is `Connect a client`, and this tab is `Clients and tokens`; `section` still
 * remembers which half an entry point asked for.
 */
type ConnectTab = "endpoint" | "credentials";

const TAB_LABEL: Record<ConnectTab, string> = {
  endpoint: "Endpoint",
  credentials: "Clients and tokens"
};

const TABS: readonly ConnectTab[] = ["endpoint", "credentials"];

const TOKEN_EXPIRIES = [
  { seconds: 0, label: "Never" },
  { seconds: 30 * 86400, label: "30 days" },
  { seconds: 90 * 86400, label: "90 days" },
  { seconds: 365 * 86400, label: "365 days" }
];

/**
 * One machine and its silence, for a sentence about that machine alone.
 *
 * The moment and the wording are the fleet row's own: `lastHeardMs` picks the newest evidence and
 * `seenAgo` keeps the minutes, so no surface can date a silence differently from the row behind it.
 * A machine the console has never heard has no age to state, and the console's existing wording for
 * it is just "offline" — the sheet does not invent "never seen".
 */
function offlineMachine(device: Device): string {
  const name = device.name || shortId(device.id);
  const heard = lastHeardMs(device);
  return heard === null
    ? `${name} (offline)`
    : `${name} (offline, last seen ${seenAgo(heard)})`;
}

/**
 * One machine in the all-machines coverage sentence, with the presence the fleet read serves.
 *
 * The list names the state of every machine because the token covers every enrolled machine, and
 * the state is a statement about the scope, not a filter of it. The one-machine form above states
 * only the state that is news.
 */
function coverageMachine(device: Device): string {
  return device.online
    ? `${device.name || shortId(device.id)} (online)`
    : offlineMachine(device);
}

/**
 * Connect: hand the AI a door and a credential. Two sections in one sheet — the endpoint, and the
 * client configuration with the mint form. The sheet is one thing under one name
 * (`Connect a client`) whichever section it opens on; the token value is shown once, and the
 * result carries ONE ready-to-paste configuration rather than a token and a placeholder.
 *
 * The token registry (list, rotate, revoke) is Access's: this sheet mints and hands over, the
 * destination manages what exists.
 */
export function ConnectSheet({
  device,
  devices,
  initialSection = "clients",
  onClose,
  onManageTokens,
  onTokensChanged
}: {
  device: Device | null;
  devices: Device[];
  initialSection?: ConnectSection;
  onClose: () => void;
  /** Leave the sheet for the Access destination, where the token registry lives. */
  onManageTokens: () => void;
  /**
   * Called after this sheet mints a token. The page keeps its own token list for the
   * activity's token names, and the mint is the event that invalidates it: without this it
   * would wait for the slow fleet fallback to notice its own change.
   */
  onTokensChanged?: () => void;
}) {
  const tabsId = useId();
  const [section, setSection] = useState<ConnectSection>(initialSection);
  const tab: ConnectTab = section === "endpoint" ? "endpoint" : "credentials";
  const mintBlock = useRef<HTMLDivElement>(null);
  const [copied, setCopied] = useState<string | null>(null);
  const [copiedClient, setCopiedClient] = useState<ClientId | null>(null);
  const [client, setClient] = useState<ClientId>("dsh");
  const [notice, setNotice] = useState<string | null>(null);
  const endpoint = device ? `${location.origin}/mcp/${device.id}` : `${location.origin}/mcp/all`;
  // The token kind this sheet's URL takes. **THE BOX IS THE ONE PLACE THE ADDRESS IS WRITTEN**
  // (audit-43 F11): the paragraph used to repeat the full URL — twice over on a phone — so the
  // reader had to compare two 90-character strings to learn they are one address. The sentence
  // names the other door by its path, and says which credential belongs here.
  const doorSentence = device
    ? `This endpoint takes a machine token created for ${device.name || shortId(device.id)}. ` +
      "A fleet token is accepted only at /mcp/all."
    : "This endpoint takes a fleet token. A machine token is accepted only at its own machine's " +
      "URL, whose path is /mcp/<machine id>.";
  const offline = device?.online === false;

  const copy = async (what: string, text: string) => {
    if (await copyText(text)) {
      setCopied(what);
      setNotice(null);
      window.setTimeout(() => setCopied((current) => (current === what ? null : current)), 2000);
    } else {
      setNotice(
        "Could not copy: the browser blocked the clipboard. Select the text and copy it manually, or allow clipboard access."
      );
    }
  };

  const copyConfig = async (id: ClientId, text: string) => {
    if (await copyText(text)) {
      setCopiedClient(id);
      setNotice(null);
    } else {
      setNotice(
        "Could not copy: the browser blocked the clipboard. Select the text and copy it manually, or allow clipboard access."
      );
    }
  };

  const body = (
    <div className="connect-sheet">
      <SegmentedTabs
        label="Connect sections"
        className="connect-tabs"
        value={tab}
        onChange={(next) => {
          setSection(next === "endpoint" ? "endpoint" : "clients");
          setCopied(null);
          setCopiedClient(null);
          setNotice(null);
        }}
        segments={TABS.map((entry) => ({
          value: entry,
          label: TAB_LABEL[entry],
          id: `${tabsId}-section-${entry}`,
          controls: `${tabsId}-panel-${entry}`
        }))}
      />

      {notice && <ErrorLine>{notice}</ErrorLine>}

      {section === "endpoint" && (
        <div className="connect" role="tabpanel" id={`${tabsId}-panel-endpoint`} aria-labelledby={`${tabsId}-section-endpoint`}>
          <h3>MCP endpoint</h3>
          <p className="lede">
            Point an MCP client at this URL with a token created in Clients and tokens.
          </p>
          <p className="summary connect-door">{doorSentence}</p>
          <div className="endpoint-row">
            <code className={"endpoint mono" + (offline ? " dim" : "")}>{endpoint}</code>
            <button
              type="button"
              disabled={offline}
              title={offline ? "The machine is not connected" : undefined}
              onClick={() => void copy("endpoint", endpoint)}
            >
              {copied === "endpoint" ? "Copied" : "Copy"}
            </button>
          </div>
          <p className="hint">
            A token is the credential the client sends with every request. It names the
            tools it may call, and revoking it stops the next call.
          </p>
          {!device && (
            <p className="hint">
              This endpoint spans the fleet: every tool takes a required <code>device</code>{" "}
              argument — a machine id, or a name unique in the token's scope.
            </p>
          )}
          <details className="connect-config">
            <summary>Local loopback or through the console?</summary>
            <p className="hint">
              The local panel needs no sign-in. The machine's loopback MCP endpoint requires its
              install token, which only the machine's owner should retrieve. A machine endpoint
              accepts a console-issued MCP token; the fleet endpoint requires a fleet token. Both
              connection paths reach the same runtime, tools and record.
            </p>
          </details>
        </div>
      )}

      {tab === "credentials" && (
        <div role="tabpanel" id={`${tabsId}-panel-credentials`} aria-labelledby={`${tabsId}-section-credentials`}>
          <SegmentedTabs
            label="Client"
            className="connect-tabs"
            value={client}
            onChange={(next) => {
              setClient(next);
              setCopiedClient(null);
            }}
            segments={CLIENT_IDS.map((id) => ({
              value: id,
              label: CLIENT_LABELS[id],
              id: `${tabsId}-client-${id}`,
              controls: `${tabsId}-client-panel-${id}`
            }))}
          />
          <div className="connect" role="tabpanel" id={`${tabsId}-client-panel-${client}`} aria-labelledby={`${tabsId}-client-${client}`}>
            <p className="hint">
              This template keeps <code>&lt;token&gt;</code> until a token exists. Mint one below
              and the result carries the real value.
            </p>
            <p className="hint connect-door">{doorSentence}</p>
            {copiedClient === client ? (
              <p className="plugin-valid" role="status">
                Copied. It is not shown again.
              </p>
            ) : (
              <pre className="code scroll">{clientConfig(client, endpoint)}</pre>
            )}
            <div className="connect-actions">
              <button
                type="button"
                onClick={() => void copyConfig(client, clientConfig(client, endpoint))}
              >
                {copiedClient === client ? "Copied" : "Copy configuration"}
              </button>
              <button type="button" onClick={() => mintBlock.current?.scrollIntoView?.({ block: "start" })}>
                Create a token
              </button>
            </div>
          </div>
          <div id={`${tabsId}-tokens`} ref={mintBlock}>
            <CreateTokenSection device={device} devices={devices} endpoint={endpoint} offline={offline} onTokensChanged={onTokensChanged} />
          </div>
          <div className="connect-actions">
            <button type="button" onClick={onManageTokens}>
              Manage tokens in Access
            </button>
          </div>
        </div>
      )}
    </div>
  );
  return <Sheet title="Connect a client" onClose={onClose}>{body}</Sheet>;
}

/**
 * The mint form and its one-time result.
 *
 * The credential registry is Access's, so this section never lists tokens: it asks what to mint,
 * mints it, and shows the value once with the configuration that carries it. Closing the sheet
 * forgets the value, which is why the result stays until dismissed or copied.
 */
function CreateTokenSection({
  device,
  devices,
  endpoint,
  offline,
  onTokensChanged
}: {
  device: Device | null;
  devices: Device[];
  endpoint: string;
  offline: boolean;
  /** Called after a successful mint: the page's own token copy is now stale. */
  onTokensChanged?: () => void;
}) {
  const panelId = useId();
  const createHeadingId = `${panelId}-create-token`;
  const nameId = `${panelId}-token-name`;
  const expiryId = `${panelId}-token-expiry`;
  // The minted token's scope: one machine (the sheet's device) or the fleet. With no current
  // machine, the fleet is the only scope a token can be minted for.
  const [scope, setScope] = useState<TokenScope>(device ? "device" : "fleet");
  const [name, setName] = useState("");
  const [preset, setPreset] = useState<"all" | "readonly" | "choose">("all");
  const [chosen, setChosen] = useState<Set<string>>(new Set());
  const [touched, setTouched] = useState(false);
  const [tokenExpiry, setTokenExpiry] = useState(0);
  // **A TOKEN MINTED HERE STARTS WITH DESTRUCTIVE CONSENT ON (architecture of record §4.7).**
  // The console's default is a working credential; the operator turns this off in one click to
  // withhold destructive consent, and the sentence below the toggle states which consent the button will send.
  const [destructive, setDestructive] = useState(true);
  const [creating, setCreating] = useState(false);
  const [createError, setCreateError] = useState<string | null>(null);
  // D8: a refusal for the mint form is the Name field's error; the field carries the ARIA tie.
  const nameError = useFieldError(createError);
  const [created, setCreated] = useState<Created | null>(null);
  const live = useLiveTools(device?.id ?? null);
  const registry = useToolCatalogue();

  // The catalogue the form counts: the selected machine's live list when it is in hand, otherwise
  // the registry `/tools` serves. The fleet form has no selected machine, so the registry is its
  // only catalogue — and its entries carry the same destructive flags the live list does.
  const catalogue = useMemo(
    () =>
      live.tools.length > 0
        ? live.tools
        : registry.map((tool) => ({
            name: tool.name,
            description: "",
            inputSchema: {},
            source: "builtin",
            capability: tool.name.split(".")[0],
            destructive: tool.destructive === true
          })),
    [live.tools, registry]
  );
  // The embedded fallback has names but no flags. Printing `0 can change the machine` over it was
  // a claim the page had not read: the count is stated only when every flag came from the live list
  // or the registry, and otherwise the sentence says where the count is read.
  const destructiveKnown =
    live.tools.length > 0 ||
    (registry.length > 0 && registry.every((tool) => tool.destructive !== null));
  // WHICH CATALOGUE THE COUNT IS. The machine's live list is the count when one is in hand — after
  // a failed read that is the last tool list the console read — and the console registry is the
  // count otherwise. An offline machine or one whose list could not be read must not have the
  // registry's count written as the machine's: the label names the catalogue, and the sentence
  // above the presets says why it is the fallback. The fleet form has no machine to attribute and
  // keeps its one-list-for-every-machine suffix.
  const usingLiveList = live.tools.length > 0;
  const machineOffline = offline || live.offline;
  const listUnreadable = live.error !== null;
  // THE READ'S THREE STATES, ON THE FORM'S OWN COUNT. A machine-selected form must not wear the
  // registry's count as the machine's while the machine's list is still on the wire; the label says
  // which catalogue it is and why, and one notice with one Retry is the failed state (audit-42 F5).
  const read =
    device === null ? "ready" : toolsReadState({ tools: live.tools, loading: live.loading, error: live.error });
  const readingLive = device !== null && !usingLiveList && read === "reading";
  const countFromRegistry =
    device !== null && !usingLiveList && (machineOffline || listUnreadable || readingLive);
  const countFromLastLive = device !== null && usingLiveList && (machineOffline || listUnreadable);
  const liveFailed = device !== null && (machineOffline || listUnreadable);
  const registryReason = machineOffline
    ? "the machine is offline"
    : readingLive
      ? "reading the machine's live list"
      : "the machine's live list could not be read";
  const lastLiveReason = machineOffline
    ? "the machine is offline"
    : "it could not be refreshed";
  const catalogueLabel = countFromRegistry
    ? ` (console registry; ${registryReason})`
    : countFromLastLive
      ? ` (last tool list the console read; ${lastLiveReason})`
      : "";
  // The token still covers an offline machine, and the one-machine form now says the state the
  // fleet form says for the same machine, with the fleet row's own last-seen evidence.
  const coverDevice = device
    ? devices.find((entry) => entry.id === device.id) ?? device
    : null;
  const coverName =
    device === null
      ? ""
      : machineOffline && coverDevice
        ? offlineMachine(coverDevice)
        : device.name || shortId(device.id);
  // A fleet token applies one tool list to every machine, and v1 refuses a plugin tool there:
  // only the device that advertises it can vouch for it. A device token still offers the whole
  // live catalogue.
  const scopedCatalogue = useMemo(
    () => (scope === "fleet" ? catalogue.filter((tool) => tool.source === "builtin") : catalogue),
    [catalogue, scope]
  );
  const groups = useMemo(() => groupByCapability(scopedCatalogue), [scopedCatalogue]);
  const allNames = useMemo(() => scopedCatalogue.map((tool) => tool.name), [scopedCatalogue]);
  const readonlyNames = useMemo(
    () => scopedCatalogue.filter((tool) => !tool.destructive).map((tool) => tool.name),
    [scopedCatalogue]
  );

  const effectiveChosen = touched ? chosen : new Set(allNames);
  const selectedTools =
    preset === "all"
      ? allNames
      : preset === "readonly"
        ? readonlyNames
        : Array.from(effectiveChosen).filter((tool) => allNames.includes(tool));
  const destructiveCount = catalogue.filter(
    (tool) => tool.destructive && selectedTools.includes(tool.name)
  ).length;

  const toggle = (tool: string) => {
    const next = new Set(effectiveChosen);
    if (next.has(tool)) next.delete(tool);
    else next.add(tool);
    setTouched(true);
    setChosen(next);
  };

  const switchScope = (next: TokenScope) => {
    setScope(next);
    // The two scopes may offer different catalogues (the fleet hides plugin tools); starting a
    // scope fresh keeps a stale selection from carrying a tool the new scope cannot carry.
    setTouched(false);
    setChosen(new Set());
    setCreateError(null);
  };

  const canCreate =
    name.trim() !== "" &&
    selectedTools.length > 0 &&
    (scope === "device" ? device !== null : devices.length > 0);

  const create = async () => {
    if (scope === "device" && !device) return;
    setCreating(true);
    setCreateError(null);
    try {
      const draft = {
        name: name.trim(),
        tools: selectedTools,
        allow_destructive: destructive,
        ...(tokenExpiry > 0 ? { expires_in_s: tokenExpiry } : {})
      };
      const answer =
        scope === "fleet"
          ? await api.createToken({ ...draft, device_ids: devices.map((entry) => entry.id) })
          : await api.createToken({ ...draft, device_id: device!.id });
      setCreated(answer);
      setName("");
      onTokensChanged?.();
    } catch (cause) {
      // The console's additive sentence is the recovery copy; its code is the fallback.
      setCreateError(message(cause));
    } finally {
      setCreating(false);
    }
  };

  const reset = () => {
    setCreated(null);
    setCreateError(null);
    setName("");
  };

  return (
    <div className="tokens-section">
      <p className="hint">
        A token is a credential the client keeps in its configuration. The console stores only its
        hash; the value is shown once, here.
      </p>

      <p className="hint">
        A token's machine scope is fixed when it is created. Rotate keeps it; to cover different
        machines, create a new token.
      </p>

      {!device && (
        <p className="hint">
          The endpoint <code className="mono">{endpoint}</code> spans the fleet. A token created for
          all machines is accepted there; every tool takes a required <code>device</code> argument.
        </p>
      )}
      {device && scope === "fleet" && (
        <p className="hint">
          This token is a fleet token: use it at <code className="mono">{location.origin}/mcp/all</code>.
          It is refused at this machine's URL, <code className="mono">{endpoint}</code>.
        </p>
      )}

      {created ? (
        <CreatedToken created={created} onDismiss={reset} />
      ) : (
        <section className="token-create" aria-labelledby={createHeadingId}>
          <div className="token-create-head">
            <h3 id={createHeadingId}>Create a token</h3>
          </div>
          <div className="field">
            <label htmlFor={nameId}>Name</label>
            <input
              id={nameId}
              {...nameError.props}
              value={name}
              maxLength={80}
              placeholder="laptop-dsh"
              onChange={(event) => setName(event.target.value)}
            />
          </div>

          <div className="seg" role="group" aria-label="Token scope">
            {(["device", "fleet"] as const).map((entry) => (
              <button
                key={entry}
                type="button"
                aria-pressed={scope === entry}
                disabled={entry === "device" ? device === null : devices.length === 0}
                onClick={() => switchScope(entry)}
              >
                {entry === "device" ? "this machine" : "all machines"}
              </button>
            ))}
          </div>
          {scope === "device" && device && (
            <p className="hint">
              This token will cover {coverName}.
            </p>
          )}
          {scope === "fleet" && devices.length > 0 && (
            <p className="hint">
              This token will cover the {devices.length} machine
              {devices.length === 1 ? "" : "s"} enrolled now:{" "}
              {devices.map(coverageMachine).join(", ")}.
            </p>
          )}
          {scope === "fleet" && devices.length === 0 && (
            <p className="hint">Enroll a machine before minting a token that spans the fleet.</p>
          )}

          <div className="seg" role="group" aria-label="Tool scope">
            {(["all", "readonly", "choose"] as const).map((entry) => (
              <button
                key={entry}
                type="button"
                aria-pressed={preset === entry}
                onClick={() => setPreset(entry)}
              >
                {entry === "all" ? "All tools" : entry === "readonly" ? "Non-destructive" : "Choose tools…"}
              </button>
            ))}
          </div>
          {preset === "readonly" && destructiveKnown && (
            <p className="hint">
              Non-destructive selects tools not marked destructive. Some still have effects:
              files.mkdir creates a directory. Tools such as files.read also need a working
              transaction inside an existing terminal session; this preset cannot create that
              session. host.facts can be read without one.
            </p>
          )}

          {liveFailed && (
            <div className="notice" role="status">
              <span>
                {machineOffline
                  ? "The machine is offline."
                  : "The machine's token list could not be read. Retry, or check that the machine is online."}{" "}
                {usingLiveList
                  ? "This form counts the last tool list the console read."
                  : "This form counts the static fallback; the console refuses a plugin tool it " +
                    "cannot verify."}
              </span>
              <button type="button" disabled={live.retrying} onClick={live.retry}>
                {live.retrying ? "Retrying…" : "Retry"}
              </button>
            </div>
          )}

          {preset === "choose" && (
            <div className="scope-groups">
              {groups.map((group) => (
                <fieldset className="scope-group" key={group.name}>
                  <legend>{group.name}</legend>
                  {group.tools.map((entry) => (
                    <label className="check mono" key={entry.name}>
                      <input
                        type="checkbox"
                        checked={effectiveChosen.has(entry.name)}
                        onChange={() => toggle(entry.name)}
                      />
                      {entry.name}
                    </label>
                  ))}
                </fieldset>
              ))}
            </div>
          )}

          <p className="hint">
            {selectedTools.length} tool{selectedTools.length === 1 ? "" : "s"}
            {catalogueLabel} ·{" "}
            {destructiveKnown
              ? `${destructiveCount} can change this machine`
              : "the count of tools that can change a machine is read from a machine"}
            {scope === "fleet" ? " · one list for every machine in the token's scope" : ""}
          </p>

          <div className="grant-row">
            <label htmlFor={expiryId}>Expires</label>
            <select
              id={expiryId}
              value={tokenExpiry}
              onChange={(event) => setTokenExpiry(Number(event.target.value))}
            >
              {TOKEN_EXPIRIES.map((choice) => (
                <option key={choice.seconds} value={choice.seconds}>
                  {choice.label}
                </option>
              ))}
            </select>
          </div>

          <label className="check">
            <input
              type="checkbox"
              checked={destructive}
              onChange={(event) => setDestructive(event.target.checked)}
            />
            Allow destructive tools
          </label>
          {destructive && (
            <p className="hint">This token allows destructive tools.</p>
          )}
          <p className="hint">
            Without this, tools marked destructive are refused. Other tools still need their documented session and transaction prerequisites.
          </p>

          {createError && (
            <p className="error" role="alert" id={nameError.id} title={createError}>
              The token could not be created. Check the tools and scope you chose, then try again.
            </p>
          )}
          <div className="connect-actions">
            <button type="button" className="primary" disabled={creating || !canCreate} onClick={() => void create()}>
              {creating ? "Creating…" : "Create token"}
            </button>
          </div>
        </section>
      )}
    </div>
  );
}
