import { Fragment, useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import { api, type Created, type Device, type LiveTool, type TokenMeta } from "./api";
import { groupByCapability } from "./capabilities";
import { copyText } from "./copy";
import { clockTime, exactMoment, isoDate, lastHeardMs, message, seenAgo, shortId } from "./format";
import { Modal } from "./Modal";
import { Sheet } from "./Sheet";
import { SegmentedTabs } from "./SegmentedTabs";
import { toolsReadState } from "./toolsRead";
import { useFieldError } from "./useFieldError";
import { useLiveTools } from "./useLiveTools";
import { useToolCatalogue, type CatalogueTool } from "./useToolCatalogue";
import { mergeTokenRows, scopeLabel, tokenScope, type TokenScope } from "./tokenScopes";
import { ErrorLine } from "./ui/ErrorLine";

export type ConnectSection = "endpoint" | "clients" | "tokens";

/**
 * The sheet's tab bar has two tabs (C1): the endpoint, and the credentials a client needs. The
 * credential tab is one name for the client configuration and the token list, so the area is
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

const CLIENT_IDS = ["dsh", "claude", "codex", "cursor"] as const;
type ClientId = (typeof CLIENT_IDS)[number];
const CLIENT_LABELS: Record<ClientId, string> = {
  dsh: "DSH",
  claude: "Claude",
  codex: "Codex",
  cursor: "Cursor"
};

/** The client blocks: one endpoint and one `<token>` placeholder per client. */
function clientConfig(client: ClientId, url: string): string {
  if (client === "dsh") {
    return [
      "- id: mcp-summrise",
      "  name: '@deepseek-ai/dsh-mcp-client'",
      "  config:",
      "    serverName: summrise",
      "    transport: streamable-http",
      `    url: ${url}`,
      "    headers:",
      "      Authorization: Bearer <token>"
    ].join("\n");
  }
  if (client === "claude") {
    return `claude mcp add --transport http summrise ${url} \\
  --header "Authorization: Bearer <token>"`;
  }
  if (client === "codex") {
    return [
      `# set SUMMRISE_TOKEN = <token>`,
      "[mcp_servers.summrise]",
      `url = "${url}"`,
      'bearer_token_env_var = "SUMMRISE_TOKEN"'
    ].join("\n");
  }
  return JSON.stringify(
    {
      mcpServers: {
        summrise: { url, headers: { Authorization: "Bearer <token>" } }
      }
    },
    null,
    2
  );
}

/**
 * One absolute moment on the sheet: the ISO day a person reads, with the exact time in its title.
 *
 * The token sheet's only absolute dates share this element. `toLocaleDateString()` put the browser's
 * order in the cell — `11/4/2026` in en-US, another order in every other locale — which is not a
 * date an operator can read without knowing the browser's locale first.
 */
function Moment({ ts }: { ts: number }) {
  return (
    <time dateTime={new Date(ts).toISOString()} title={exactMoment(ts)}>
      {isoDate(ts)}
    </time>
  );
}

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
 * Connect: hand the AI a door and a credential. Three sections in one sheet — the endpoint, the
 * client configuration for DSH/Claude/Codex/Cursor, and the token list plus its create form. The
 * sheet is one thing under one name (`Connect a client`) whichever section it opens on; the token
 * value is shown once and closing the sheet forgets it.
 */
export function ConnectSheet({
  device,
  devices,
  initialSection = "endpoint",
  focusTokenId = null,
  presentation = "sheet",
  onTokensChanged,
  onClose
}: {
  device: Device | null;
  devices: Device[];
  /** The same security-sensitive body can be the Access page or a quick-action sheet. */
  presentation?: "sheet" | "page";
  initialSection?: ConnectSection;
  /**
   * The token a record named: open the Tokens list scrolled to that row. The account menu and the
   * endpoint entry point pass none, and the list opens as it always did.
   */
  focusTokenId?: string | null;
  /**
   * Called after this sheet changes the token registry (mint, rotate, revoke). The page keeps its
   * own token list for the activity's token names, and the write is the event that invalidates it:
   * without this it would wait for the slow fleet fallback to notice its own change.
   */
  onTokensChanged?: () => void;
  onClose: () => void;
}) {
  const Heading = presentation === "page" ? "h2" : "h3";
  const tabsId = useId();
  const [section, setSection] = useState<ConnectSection>(initialSection);
  const tab: ConnectTab = section === "endpoint" ? "endpoint" : "credentials";
  const tokensBlock = useRef<HTMLDivElement>(null);
  const [copied, setCopied] = useState<string | null>(null);
  const [copiedClient, setCopiedClient] = useState<ClientId | null>(null);
  const [client, setClient] = useState<ClientId>("dsh");
  const [notice, setNotice] = useState<string | null>(null);
  const live = useLiveTools(device?.id ?? null);
  const registry = useToolCatalogue();
  const endpoint = device ? `${location.origin}/mcp/${device.id}` : `${location.origin}/mcp/all`;
  // The token kind this sheet's URL takes. **THE BOX IS THE ONE PLACE THE ADDRESS IS WRITTEN**
  // (audit-43 F11): the paragraph used to repeat the full URL — twice over on a phone — so the
  // reader had to compare two 90-character strings to learn they were one address. The sentence
  // names the other door by its path, and says which credential belongs here.
  const doorSentence = device
    ? `This endpoint takes a machine token created for ${device.name || shortId(device.id)}. ` +
      "A fleet token is accepted only at /mcp/all."
    : "This endpoint takes a fleet token. A machine token is accepted only at its own machine's " +
      "URL, whose path is /mcp/<machine id>.";
  const title = "Connect a client";
  const offline = device?.online === false;

  // An entry point that asked for the tokens (`initialSection` or a record's token) lands on the
  // token half of the one credential tab, not at the top of the client configuration.
  useEffect(() => {
    if (initialSection === "tokens" || focusTokenId !== null) {
      tokensBlock.current?.scrollIntoView?.({ block: "start" });
    }
  }, [initialSection, focusTokenId]);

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
            <Heading>MCP endpoint</Heading>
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
                The token is created in Tokens and shown once; paste it where <code>&lt;token&gt;</code>{" "}
                is.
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
                <button type="button" onClick={() => tokensBlock.current?.scrollIntoView?.({ block: "start" })}>
                  Create a token
                </button>
              </div>
            </div>
            <div id={`${tabsId}-tokens`} ref={tokensBlock}>
            <TokensSection
              device={device}
              devices={devices}
              liveTools={live.tools}
              registryTools={registry}
              liveError={live.error}
              liveOffline={live.offline}
              liveLoading={live.loading}
              liveRetrying={live.retrying}
              onRetryLive={live.retry}
              endpoint={endpoint}
              offline={offline}
              headingLevel={presentation === "page" ? 2 : 3}
              focusTokenId={focusTokenId}
              onTokensChanged={onTokensChanged}
            />
            </div>
          </div>
        )}
      </div>
  );
  return presentation === "page"
    ? <section className="access-workspace" aria-label="Access" data-slot="secondary">{body}</section>
    : <Sheet title={title} onClose={onClose}>{body}</Sheet>;
}

function TokensSection({
  device,
  devices,
  liveTools,
  registryTools,
  liveError,
  liveOffline,
  liveLoading,
  liveRetrying,
  onRetryLive,
  endpoint,
  offline,
  headingLevel = 3,
  focusTokenId,
  onTokensChanged
}: {
  device: Device | null;
  devices: Device[];
  liveTools: LiveTool[];
  registryTools: CatalogueTool[];
  liveError: string | null;
  liveOffline: boolean;
  liveLoading: boolean;
  liveRetrying: boolean;
  onRetryLive: () => void;
  endpoint: string;
  offline: boolean;
  headingLevel?: 2 | 3;
  focusTokenId: string | null;
  /** Called after a mint, rotate or revoke: the page's own token copy is now stale. */
  onTokensChanged?: () => void;
}) {
  const panelId = useId();
  const createHeadingId = `${panelId}-create-token`;
  const nameId = `${panelId}-token-name`;
  const expiryId = `${panelId}-token-expiry`;
  const Heading = headingLevel === 2 ? "h2" : "h3";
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
  // **THE LIST ANSWERS "WHICH DO I KEEP", SO IT DRAWS FIRST (backlog item 3).** The mint form
  // stays in the same markup, one press behind `New token`; `null` means the operator has not
  // chosen and the read decides — an empty registry has nothing to list, so its form is open.
  const [composing, setComposing] = useState<boolean | null>(null);
  const [copied, setCopied] = useState(false);
  const [copiedConfig, setCopiedConfig] = useState(false);
  const [tokens, setTokens] = useState<TokenMeta[] | null>(null);
  const [tokensError, setTokensError] = useState<string | null>(null);
  const [copiedId, setCopiedId] = useState<string | null>(null);
  // **THE LIST ANSWERS "WHICH DO I KEEP", SO A ROW IS ONE LINE AND ITS DETAILS ARE BEHIND ITS
  // OWN DISCLOSURE (the twenty-sixth list, item 3).** Measured before this: seven rows of
  // 156-164 px each repeating `39 tools`, `destructive allowed` and `Expires never`, while the
  // facts that differ between them — how many machines, when it was last used — were the last
  // thing in the name cell. One record is open at a time, because a row's detail is a record.
  const [openTokenId, setOpenTokenId] = useState<string | null>(null);
  const [rotating, setRotating] = useState<TokenMeta | null>(null);
  const [rotateBusy, setRotateBusy] = useState(false);
  const [rotateError, setRotateError] = useState<string | null>(null);
  const [revoking, setRevoking] = useState<TokenMeta | null>(null);
  const [revokeBusy, setRevokeBusy] = useState(false);
  const [revokeError, setRevokeError] = useState<string | null>(null);
  // The row a record's Manage asked for. A ref rather than an effect over the whole table: the
  // list is drawn from a fetch this component owns, so the row exists only after `tokens` answers.
  const focusedRow = useRef<HTMLTableRowElement | null>(null);

  // The catalogue the form counts: the selected machine's live list when it is in hand, otherwise
  // the registry `/tools` serves. The fleet form has no selected machine, so the registry is its
  // only catalogue — and its entries carry the same destructive flags the live list does.
  const catalogue = useMemo(
    () =>
      liveTools.length > 0
        ? liveTools
        : registryTools.map((tool) => ({
            name: tool.name,
            description: "",
            inputSchema: {},
            source: "builtin",
            capability: tool.name.split(".")[0],
            destructive: tool.destructive === true
          })),
    [liveTools, registryTools]
  );
  // The embedded fallback has names but no flags. Printing `0 can change the machine` over it was
  // a claim the page had not read: the count is stated only when every flag came from the live list
  // or the registry, and otherwise the sentence says where the count is read.
  const destructiveKnown =
    liveTools.length > 0 ||
    (registryTools.length > 0 && registryTools.every((tool) => tool.destructive !== null));
  // WHICH CATALOGUE THE COUNT IS. The machine's live list is the count when one is in hand — after
  // a failed read that is the last tool list the console read — and the console registry is the
  // count otherwise. An offline machine or one whose list could not be read must not have the
  // registry's count written as the machine's: the label names the catalogue, and the sentence
  // above the presets says why it is the fallback. The fleet form has no machine to attribute and
  // keeps its one-list-for-every-machine suffix.
  const usingLiveList = liveTools.length > 0;
  const machineOffline = offline || liveOffline;
  const listUnreadable = liveError !== null;
  // THE READ'S THREE STATES, ON THE FORM'S OWN COUNT. A machine-selected form must not wear the
  // registry's count as the machine's while the machine's list is still on the wire; the label says
  // which catalogue it is and why, and one notice with one Retry is the failed state (audit-42 F5).
  const read =
    device === null ? "ready" : toolsReadState({ tools: liveTools, loading: liveLoading, error: liveError });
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

  /**
   * Read the whole registry, newest first.
   *
   * `GET /tokens` is the whole registry and the only list the console serves (there is no
   * `/tokens/<device>` route; asking for one made every Tokens open log a 405). Every record is
   * shown, whatever machine it was minted for: a row scoped elsewhere is a real token that exists,
   * and hiding it made the list look empty when it was not. The Scope column, not a filter, says
   * which machine each row reaches. A failed read keeps the list already on screen and says why.
   */
  const refresh = useCallback(async (justCreated?: TokenMeta) => {
    try {
      const whole = await api.tokens();
      setTokens(mergeTokenRows(whole, justCreated ? [justCreated] : []));
      setTokensError(null);
    } catch (cause) {
      setTokensError(message(cause));
      if (justCreated) setTokens((previous) => mergeTokenRows(previous ?? [], [justCreated]));
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  // Bring the token a record named into view once the list has answered. `scrollIntoView` is absent
  // in jsdom and in a runtime that cannot scroll; the row's mark still says which record this is.
  useEffect(() => {
    if (!focusTokenId) return;
    // The refusal sent the operator here to read THIS credential; its record is what says what it
    // can reach, so the record opens with it rather than making the reader press twice.
    setOpenTokenId(focusTokenId);
    focusedRow.current?.scrollIntoView?.({ block: "center", behavior: "smooth" });
  }, [focusTokenId, tokens]);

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

  const create = async () => {
    if (scope === "device" && !device) return;
    setCreating(true);
    setCreateError(null);
    setCopied(false);
    setCopiedConfig(false);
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
      await refresh(answer);
      onTokensChanged?.();
    } catch (cause) {
      // The console's additive sentence is the recovery copy; its code is the fallback.
      setCreateError(message(cause));
    } finally {
      setCreating(false);
    }
  };

  const rotate = async () => {
    if (!rotating) return;
    setRotateBusy(true);
    setRotateError(null);
    try {
      setCreated(await api.rotateToken(rotating.id));
      setRotating(null);
      setCopied(false);
      setCopiedConfig(false);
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

  const reset = () => {
    setCreated(null);
    setCreateError(null);
    setName("");
    setCopied(false);
    setCopiedConfig(false);
  };

  const createdFleet = created ? tokenScope(created) === "fleet" : false;
  const createdUrl = created
    ? createdFleet
      ? `${location.origin}/mcp/all`
      : `${location.origin}/mcp/${created.device_id}`
    : "";
  const createdConfig = created ? clientConfig("dsh", createdUrl).replace("<token>", created.token) : "";
  const openForm = composing ?? (tokens !== null && tokens.length === 0);
  const canCreate =
    name.trim() !== "" &&
    selectedTools.length > 0 &&
    (scope === "device" ? device !== null : devices.length > 0);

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

      <section className="token-list" aria-label="Existing tokens">
        <div className="token-list-head">
          <Heading>Existing tokens</Heading>
          {!created && !openForm && (
            <button type="button" className="primary" onClick={() => setComposing(true)}>
              New token
            </button>
          )}
        </div>
        {tokens === null && !tokensError && <p className="hint">Loading…</p>}
        {tokens !== null && tokens.length === 0 && (
          <p className="hint">
            A token is the credential a client keeps in its configuration, and none has been created
            yet; create one above.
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
            The token list could not be read. Close this sheet and open it again.
          </p>
        )}
      </section>

      {created ? (
        <div className="created-token">
          <p className="token-warning">Copy this token now. It is not shown again.</p>
          <div className="endpoint-row">
            <code className="endpoint mono">{created.token}</code>
            <button
              type="button"
              onClick={() =>
                void copyText(created.token).then((ok) => {
                  if (ok) setCopied(true);
                })
              }
            >
              {copied ? "Copied" : "Copy token"}
            </button>
          </div>
          {/* THE RESULT NAMES THE EXPIRY IT WAS GIVEN. The rotate dialog states the policy; this is
              the moment the server answered with. The list's date-only cell hides a change inside
              the same day, so the result states the day and the local clock, with the exact instant
              in the title and the UTC in `dateTime`. */}
          <p className="hint">
            {created.expires_at_ms == null ? (
              "This token never expires."
            ) : (
              <>
                This token expires{" "}
                <time
                  dateTime={new Date(created.expires_at_ms).toISOString()}
                  title={exactMoment(created.expires_at_ms)}
                >
                  {isoDate(created.expires_at_ms)} {clockTime(created.expires_at_ms)}
                </time>
                .
              </>
            )}
          </p>
          {createdFleet && (
            <>
              <pre className="config">{createdConfig}</pre>
              <div className="connect-actions">
                <button
                  type="button"
                  onClick={() =>
                    void copyText(createdConfig).then((ok) => {
                      if (ok) setCopiedConfig(true);
                    })
                  }
                >
                  {copiedConfig ? "Copied" : "Copy client config"}
                </button>
              </div>
            </>
          )}
          <div className="connect-actions">
            <button type="button" onClick={reset}>
              Create another
            </button>
          </div>
        </div>
      ) : openForm ? (
        <section className="token-create" aria-labelledby={createHeadingId}>
          <div className="token-create-head">
            <Heading id={createHeadingId}>Create a token</Heading>
            {!created && (
              <button type="button" className="mini" onClick={() => setComposing(false)}>
                Close
              </button>
            )}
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
              <button type="button" disabled={liveRetrying} onClick={onRetryLive}>
                {liveRetrying ? "Retrying…" : "Retry"}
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
      ) : null}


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
    </div>
  );
}
