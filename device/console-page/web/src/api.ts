// The console's HTTP surface, typed. Every call carries the session once there is one; `/session`
// says whether the page has an operator, and in which scope (hub or local).

import {
  acceptAssertion,
  assertionStale,
  credentialFor,
  ensureHolder,
  forgetPrincipal,
  holderState,
  principalState,
  PRINCIPAL_CREDENTIAL_HEADER,
  rotateHolder,
  type AssertionEnvelope,
  type HolderRefusal,
  type PrincipalState,
  type SubkeyCertificate
} from "./principal";
import {
  apiAuditDayGuard,
  apiAuditExportError,
  apiAuditExportFilename,
  apiCallDecision,
  apiQuery
} from "./logic";
import { fetchWithTimeout, requestKind, type RequestKind } from "./net/timeouts";
import {
  ExportCancelled,
  readExport,
  type ExportRead,
  type ExportReadOptions
} from "./exportStream";

export type Session = {
  authenticated: boolean;
  email?: string;
  via?: string;
  /// Which generator served this page: `"local"` for a device's loopback local entry, absent or
  /// `"hub"` for the hub entry. The hub owns the five-surface workspace; a local entry operates
  /// this device only, so Access is a hub-only destination.
  scope?: "local" | "hub";
  /// The hub's public origin, when a local entry recorded one: a signpost for hub-only surfaces,
  /// never a call the local entry makes. Absent when no origin was recorded.
  hub_origin?: string;
  /// This device's own node id, on a local entry.
  device_id?: string;
  /// This machine's display name (hostname), on the local-first entry.
  name?: string;
  /// This device's release version, on the local-first entry.
  version?: string;
};
/**
 * One baseline generation the launcher wrote: the version, and the channel it came from.
 *
 * The device reads it from `<install>/baseline/<generation>/baseline.json` for display — what the
 * launcher wrote, not a signature check the console makes. A missing or half-written sidecar arrives
 * as `null`, never as a partial object.
 */
export type UpdateGeneration = { version?: string; channel?: string };

/**
 * The launcher's last swap, from `<install>/swap.result.json`.
 *
 * `applied` is a pair that took over, `rolled_back` a pair that failed and returned to `previous`,
 * and `refused` a swap the launcher declined before it touched anything — a refusal is not an
 * update. The device reports `null` for a missing, torn or unrecognised result, and leaves the key
 * out on a device too old to report it.
 */
export type UpdateSwap = {
  outcome: "applied" | "rolled_back" | "refused";
  version?: string;
  at_ms: number;
  reason?: string;
};

/**
 * One restore the launcher recorded in `<install>/repair.log`: the app copy no longer matched the
 * generation it came from, so the launcher rewrote it. `from` is the generation the bytes came from;
 * `sha256` is the launcher's hash of them, kept out of the visible text.
 */
export type UpdateRepair = { at_ms: number; from: "baseline" | "previous"; sha256: string };

/**
 * The device's own update story, as its host frame carries it: the version it actually runs, the
 * verdict of its last start, the updater's last answer, and when it last checked. Every field is
 * the device's; the console does not fill in a missing one, because "unknown" and "none" are
 * different facts.
 *
 * It is a separate section of the frame from [`HostFacts.update`], which is the launcher's files on
 * disk. This one comes from the state document the running app writes.
 */
export type DeviceUpdate = {
  /// The version the process actually runs, from the state document's `install.version`.
  current?: string;
  /// The device's verdict on its last start (or on the updater's last answer): the outcome, and the
  /// sentence the device wrote. `detail` is what the page shows; the console never composes one.
  verdict?: { outcome: string; detail: string } | null;
  /// The updater's last answer, present only after a swap result was folded in. A staged release is
  /// not a result, so this is absent until one exists.
  last_update?: { to?: string; outcome: string; at_ms: number } | null;
  /// When the device last looked for a release, and what asked it to (`start`, `channel`,
  /// `schedule`). The device's own state records this beside its update phase; a device whose state
  /// predates the field omits it, so "not recorded" is not drawn as "never checked".
  last_check?: { at_ms: number; trigger?: string } | null;
  /// The version a rollback returned to, present only when the last answer was `rolled_back`.
  rolled_back_to?: string;
};

/** What the device sent about its machine on the channel: the console shows it without a grant. */
export type HostFacts = {
  os?: { name?: string; release?: string; version?: string; arch?: string };
  machine?: string;
  uptime_s?: number;
  cpu?: { cores?: number };
  memory?: { total_bytes?: number; available_bytes?: number };
  disks?: { name: string; total_bytes: number; free_bytes: number }[];
  sessions?: { id: number; user?: string | null; state: string }[];
  helper?: { registered?: boolean; pid?: number | null; session?: number | null };
  /**
   * The five-minute `SummriseRepair` task, read from the machine's own Task Scheduler: whether the
   * task is registered, its last run and result, and when it runs next. `registered: false` is the
   * task being absent; the whole key is absent on a device too old to report it or when the
   * machine could not answer. The Machine tab draws the absent key for an online machine as
   * `not reported by this build` (naming the running version) rather than reading its silence as a
   * health, and draws no row for an offline machine's dated facts.
   */
  repair_task?: {
    registered: boolean;
    last_run_ms?: number;
    last_result?: number;
    next_run_ms?: number;
  };
  /**
   * The shell configured on the machine for local terminals (`SUMMRISE_TERMINAL_SHELL`), or null
   * when unset. Absent on a device older than this fact. The page passes a non-null value as
   * `terminal.create`'s `shell`; a Windows device that answers null needs that configuration
   * before a pty can open.
   */
  terminal_shell?: string | null;
  /**
   * This app's own boot journal, newest first and bounded by the device (ten). The newest entry is
   * the moment the running process started, which is what an updater's answer must follow to belong
   * to this process. Absent on a device that predates the journal, so a page cannot invent a start.
   */
  restarts?: {
    at_ms: number;
    version?: string;
    sha256?: string;
    channel?: string;
    pid?: number;
  }[];
  /// The launcher's three baseline generations: `current` is the pair it trusts, `pending` is a pair
  /// staged and not yet proven, `previous` is the pair a failed update returns to. Each generation is
  /// `null` when its sidecar is missing or unreadable, so a device with no baselines reports three
  /// nulls; the whole key is absent on a device too old to report it.
  update?: {
    current?: UpdateGeneration | null;
    previous?: UpdateGeneration | null;
    pending?: UpdateGeneration | null;
    /// The launcher's last swap result. `null` when the file is missing, torn or names an outcome
    /// this console does not know — never an inferred restart.
    last_swap?: UpdateSwap | null;
    /// The launcher's newest restores, newest first and at most five; empty when it never repaired
    /// anything (or the log is missing), and absent on a device too old to report it.
    repairs?: UpdateRepair[];
  } | null;
};

/** A saved terminal preset: the shape of a connection, never its credential. */
export type SavedConnection = {
  id: string;
  name: string;
  kind: string;
  host?: string;
  port?: number;
  user?: string;
  port_path?: string;
  baud?: number;
};

/**
 * One tool as the console's static registry serves it at `/tools`: the built-ins a fleet token can
 * grant, with the registry's own destructive flag and description. It is the page's one catalogue
 * (D1/O21): no live device is read for this list, so the machine forms and the fleet form count
 * from the same served registry.
 */
export type ToolInfo = {
  name: string;
  destructive: boolean;
  description?: string;
};

/**
 * The joins and leaves the console's newest audit window holds for one machine.
 *
 * The durable half of the console-link story: the device's own retry note reaches this console as
 * `last_attempt`, but only while the process that received it lives. The audit file outlives a
 * console restart, so the same link's flapping is still countable. `window` is how many newest lines
 * the counts cover — the lines the read actually returned, not the cap it asked for — served with
 * them so a number cannot read as all time; the field is absent when the window holds no boundary
 * for the machine, never a zero. `span_ms` is the distance between the window's newest and oldest
 * `ts_ms`, so the tally can be read as a rate; it is absent when either end carries no moment, and
 * the page then states the lines without a duration.
 */
export type ChannelActivity = {
  joined: number;
  left: number;
  window: number;
  span_ms?: number | null;
};

export type Device = {
  id: string;
  name: string | null;
  online: boolean;
  version: string | null;
  /**
   * The service names this machine's live channel registered, from `/fleet`, sorted. Absent when it
   * registered none (an older device sends no registration) or its channel is offline, so a page
   * draws nothing rather than an empty chip.
   *
   * A service name is a second way to name a machine, not a machine of its own: the console routes
   * it where an aggregate call's `device` argument is accepted, and a name two machines offer is
   * refused as ambiguous. A page that resolves one must therefore resolve only a unique holder.
   */
  services?: string[];
  last_seen_ms: number | null;
  /**
   * When the console last saw a frame from this device, in Unix milliseconds. `online` is this
   * moment inside the presence window, not the existence of a socket. Absent when the console has
   * seen no frame since it started: a page must not read that as "just now" or as zero.
   */
  last_frame_ms?: number | null;
  /**
   * When the current silence started, from the newest `device.left` that no `device.joined` has
   * closed, in Unix milliseconds. Omitted when the audit's newest window has no such close. It is
   * the newest evidence a console that restarted mid-outage has: there is no frame, and the
   * registry's `last_seen_ms` is the previous channel's open, older than the close.
   */
  last_left_ms?: number | null;
  registered_at_ms?: number | null;
  /**
   * What `/fleet` counted for this machine in the local calendar day: the AI's calls and how many
   * failed. Omitted when the day holds no line naming the machine, so a row draws nothing rather
   * than a zero the read cannot prove. The hub's day line reads the same field with the same rule
   * (`isClientCall`), which is why the two surfaces agree.
   *
   * `since_ms` is present when the audit file starts after local midnight (a rotation, or a console
   * that started later): the count covers the day from that moment, not all of it. `bounded` means
   * the day scan hit its line bound; `scan_limit` names it.
   */
  today?:
    | {
        client_calls: number;
        failed: number;
        since_ms?: number | null;
        bounded?: boolean;
        scan_limit?: number | null;
      }
    | null;
  last_attempt?: { attempts: number; reason: string } | null;
  /**
   * The last absence the audit proves: how long the channel was gone, and when it opened again.
   * `source` says which record proved it: `"console"` is the console's own `device.left` /
   * `device.joined` pair, `"device"` is the gap the device measured itself when the console never
   * paired that join. Omitted when neither source has a gap to prove; an older payload has no
   * `source`, which is the console pair's old spelling. A page must not read a missing outage as
   * a zero one.
   */
  last_outage?: { away_ms: number; back_at_ms: number; source?: "console" | "device" | null } | null;
  /**
   * The audit's join/leave tally over the window the absence pair above is read from. Omitted for a
   * machine with no boundary in that window: the page draws no count rather than a zero.
   */
  channel_activity?: ChannelActivity | null;
  host?: HostFacts | null;
  /**
   * The device's own update story from its newest host frame. Absent for a device that never sent
   * one (an older build); the page draws no line for it rather than inventing a start.
   */
  update?: DeviceUpdate | null;
  /**
   * The epoch this machine reported applying, once it reports one (C4-4/C4-6). Omitted when it
   * never said: a device that sent nothing has no epoch, and zero would be an invented one. An
   * older console sends neither this nor the two members below, so each is read by its presence.
   */
  epoch?: number;
  /** When that epoch was confirmed, when the console knows it. Omitted for the same reason. */
  epoch_confirmed_at_ms?: number;
  /**
   * Whether the console still owes this machine an epoch fact: the device advertised control
   * state and has not reported applying the workspace's current epoch. `/health` carries the
   * aggregate counts; this is the per-device answer, and it is always a boolean, never a name.
   */
  control_pending?: boolean;
};
/**
 * The console's own answer at `/health`, as much as this page reads of it.
 *
 * The counts and bounds are aggregate facts about the console, not about one machine: the two
 * windows are the numbers every `online` word and every epoch credential is judged by, and the
 * control counts say how much epoch delivery is outstanding. Each member is optional because an
 * older console answers with fewer (only `version` and `devices` are certain), and a page draws
 * nothing for a member it did not receive rather than reading its absence as a zero.
 */
export type ConsoleHealth = {
  version: string;
  devices: number;
  /** The devices whose channel is open right now. */
  online?: number;
  /** The window every `online` was judged by, in milliseconds. */
  presence_window_ms?: number;
  /** The longest life an epoch-bearing credential may have, in milliseconds. */
  max_epoch_credential_age_ms?: number;
  /** Epoch facts still owed to devices, and those owed past the console's delivery gate. */
  control_pending?: number;
  control_stuck?: number;
  uptime_s?: number;
  max_queued_frames?: number;
  features?: HealthFeatures;
};

/**
 * What the console says the page may rely on, as versioned capability numbers.
 *
 * A page reads the capability it knows and ignores the rest; absence means the console predates
 * it, so the page takes its older path. `presence_view` is the C4-6 pair: a device may be asked
 * for its applied epoch and the console keeps a retried delivery ledger for it, and `control_ack`
 * says that ledger acknowledges applied epochs. Each is a number, not a flag, so a page that knows
 * version 1 still talks to a console that answers 2.
 */
export type HealthFeatures = {
  /** `1` = the aggregate `device` argument accepts `mcp://<service>`. */
  service_uri?: number;
  /** `1` = the aggregate door resolves a service URI through the P4 router. */
  resolve?: number;
  /** The staged data-plane cutover: `0` legacy, `1` shadow, `2` cutover. */
  cutover?: number;
  /** The plane a routable node-to-node call takes now: `0` the console relay, `1` the mesh route. */
  data_plane?: number;
  /** `1` = a device may be asked for its applied epoch and the console keeps a delivery ledger. */
  presence_view?: number;
  /** `1` = the delivery ledger acknowledges applied epochs and retries owed facts. */
  control_ack?: number;
  /** `1` = the console mints principal assertions, so the page may start its holder key. */
  assertion?: number;
};
/**
 * One local calendar day as `/audit/day` serves it: the page's four buckets and their failures.
 *
 * `since_ms` is where coverage starts when the file cannot prove the whole day; `bounded` says the
 * scan hit its line bound, and `scan_limit` names it. A page states both instead of presenting a
 * partial day as the whole day.
 */
export type AuditDay = {
  client_calls: number;
  failed: number;
  console: number;
  console_failed: number;
  poll: number;
  poll_failed: number;
  unattributed: number;
  unattributed_failed: number;
  /**
   * **THE MIDNIGHT THIS ANSWER CUT AT (the forty-fourth list).** The answer used to say nothing about
   * the moment its day began, so the page grouped its rows at the BROWSER's midnight — one interval
   * name over two intervals whenever the reader's zone differed from the console host's.
   */
  day_start_ms?: number;
  since_ms?: number | null;
  bounded?: boolean;
  scan_limit?: number | null;
};

/** A range's download: the JSON Lines body, the filename the console chose, and what was read. */
export type AuditExport = ExportRead & { filename: string };

/**
 * One chosen time range, as `/audit?from=&to=` serves it: `[from, to)`, newest first.
 *
 * The bare array `/audit` has always answered cannot carry the bounds, so a range's answer is this
 * object. `since_ms` is where the current file's coverage starts when it starts after `from`;
 * `bounded` and `scan_limit` name the backwards scan's line bound when it cut the read before the
 * range's start; `at_limit` says the range held more matching lines than the page's window, and
 * `lines` is its newest prefix. Every fact is the server's measurement, never the page's guess.
 */
export type AuditRangeAnswer = {
  lines: AuditLine[];
  lines_read?: number;
  since_ms?: number | null;
  bounded?: boolean;
  scan_limit?: number | null;
  at_limit?: boolean;
};

/**
 * The file the audit window is read from, as `/audit/source` serves it.
 *
 * Every field describes a fact the server could read: the record's name, its retained size and the
 * moments of its first and last rows. `bytes` is the rows' JSON bytes, the quantity `max_bytes`
 * caps; the SQLite file on disk is larger by page overhead. A missing or unreadable record leaves
 * its facts out rather than serving zero, and the page then says nothing at all. `max_bytes` and
 * `rotations` are the writer's configured retention, not a measurement; the record keeps no older
 * generation, so `rotations` is always 0 and `rotated` is never present (an older server may still
 * send both).
 */
export type AuditSource = {
  file?: string;
  bytes?: number;
  oldest_ts_ms?: number;
  newest_ts_ms?: number;
  max_bytes?: number;
  rotations?: number;
  rotated?: { file?: string; oldest_ts_ms?: number };
};

/**
 * What the machine said about the calls a window is drawing, as `GET /audit/join` serves it.
 *
 * The console asks the device's own journal, through `journal.get`, which of these traces it still
 * holds. `unknown` is the console's word for "the machine did not answer this question" — an older
 * device without the tool, a refusal, or an answer that could not be read — and it is deliberately
 * not `missing`: a page must never mark a call as rotated away by a machine it could not ask.
 *
 * `bounded` is the machine's scan stopping at its cap. A trace found by a bounded scan is still
 * present; a trace a bounded scan did not find may simply be past the cap, so that negative proves
 * nothing and the page draws it as `unknown`. `journal: false` is a machine that keeps no journal at
 * all: a fact about the build, not about the call.
 */
export type JoinAnswer = {
  device: string;
  asked: number;
  joined: string[];
  missing: string[];
  unknown: boolean;
  journal: boolean;
  bounded: boolean;
  oldest_seq: number;
  last_seq: number;
  read_at_ms: number;
  /** Why the read is `unknown`, for the console's own diagnosis. The page never draws it. */
  reason?: string;
};

/**
 * One row of a machine's own journal, as `GET /journal/read` relays it: a **summary**, never a payload.
 *
 * The machine wrote this row whether or not the call crossed this console — its own panel, a mesh
 * peer's call and a direct loopback client are in here too — so it is the only record of work the
 * audit never saw. `payload_bytes` says how large the row's payload was; it is the only fact about
 * that payload the console forwards, because a read that relayed payloads would be an export.
 */
export type MachineRow = {
  /** The machine's own sequence: its position in the journal, not the console's clock. */
  seq: number;
  /** The machine's clock for the row, as it wrote it. */
  ts: string;
  /** The journal envelope's type: `call.started`, `call.finished`, `session.opened`, ... */
  type: string;
  /** The `trace.call` this row shares with the console's line for the same proxied call. */
  trace?: string;
  /** The tool a call row names. */
  tool?: string;
  /** Whether the call's outcome was a success, on an outcome row. */
  ok?: boolean;
  /** Why a refused call was refused, on `call.denied`. */
  reason?: string;
  /** How a call reached the machine: `panel`, `mesh`, `loopback` or `console`. */
  door?: string;
  /** The payload's size in bytes: "nothing more to read" and "a summary of more" are different facts. */
  payload_bytes?: number;
};

/**
 * What `GET /journal/read` answers: the window of the machine's own record the page asked for.
 *
 * `unknown: true` means the console could not ask — an older machine that does not offer the tool, a
 * refusal, or an answer this console cannot read. **That is never "the machine recorded nothing"**,
 * so the page must state the read rather than draw an empty journal.
 */
/** One door's count inside a day, as `journal.day` answers it. */
export type DayCallCount = {
  calls: number;
  failed: number;
};

/** The five doors a machine's journal row can name; an unrecognized door is `unknown`. */
export type DayCalls = {
  console: DayCallCount;
  panel: DayCallCount;
  mesh: DayCallCount;
  loopback: DayCallCount;
  unknown: DayCallCount;
};

/**
 * One day of a machine's journal, counted by the machine itself (round 12).
 *
 * `day_start_ms`/`day_end_ms` echo the two instants the page counted, `more` says the machine's scan
 * was cut (the counts are then "at least"), and `unknown` says the machine answered but could not
 * answer this question — never an empty day.
 */
export type MachineDayAnswer = {
  device: string;
  journal: boolean;
  day_start_ms: number;
  day_end_ms: number;
  oldest_seq: number;
  oldest_ts?: string;
  last_seq: number;
  scanned: number;
  more: boolean;
  calls: DayCalls;
  read_at_ms: number;
  unknown: boolean;
  reason?: string;
};

export type MachineReadAnswer = {
  device: string;
  journal: boolean;
  oldest_seq: number;
  last_seq: number;
  rows: MachineRow[];
  /** True when a retained row older than the last returned one exists. */
  more: boolean;
  read_at_ms: number;
  unknown: boolean;
  /** Why the read is `unknown`, for the console's own diagnosis. The page never draws it. */
  reason?: string;
};

/**
 * The Windows installer the console was given, as `GET /installer` reports it.
 *
 * The version is parsed from the filename (`SummriseSetup-<version>.exe`), never read from the
 * bytes; `size_bytes` and `sha256` describe exactly the file `/installer/download` serves.
 * `available: false` is a normal state — a deployment that staged no installer — not an error.
 */
export type Installer =
  | { available: false }
  | {
      available: true;
      filename: string;
      version: string;
      size_bytes: number;
      sha256: string;
    };

/** Which MCP endpoint a token opens: `/mcp/<device_id>`, or the fleet's `/mcp/all`. */
export type TokenKind = "device" | "fleet";

/**
 * One permanent token's metadata, as the console lists it: never the token itself.
 *
 * The plaintext `srm_…` is returned once by `createToken` and exists nowhere else — the console keeps
 * only its hash, and this list is what the page can show afterwards.
 */
export type TokenMeta = {
  id: string;
  name: string;
  /**
   * The door this token opens. The console writes it on every record. It is optional here because
   * a payload from before the field existed has only the scope shape; `tokenScope` reads that fact
   * and says `unknown` when neither is there, never guessing a door.
   */
  kind?: TokenKind;
  /** Empty on an aggregate token; use `device_ids` for its scope. */
  device_id: string;
  /** The devices an aggregate token may reach; absent on a device token. */
  device_ids?: string[];
  tools: string[];
  allow_destructive: boolean;
  created_at_ms: number;
  /**
   * When this token last authenticated an MCP call, as the console recorded it; absent or `null` for
   * a token that has never been used. The console persists it at most once a minute, so a reload can
   * lag a use by under a minute — the fact is still live in memory on the device.
   */
  last_used_ms?: number | null;
  /**
   * When this token stops authenticating, in Unix milliseconds; absent or `null` for a token created
   * without a lifetime — the default, and how every record written before the field existed reads.
   */
  expires_at_ms?: number | null;
};
/**
 * What a create or a rotation answers with: the record's metadata plus the one plaintext the console
 * ever returns. It is the only shape that carries `token` — the list never does, and the console keeps
 * only the hash afterwards, so a caller has exactly one chance to show it.
 */
export type Created = TokenMeta & { token: string };

/**
 * The workspace's trust profile as `GET /workspace` answers it: the profile in force (an explicit
 * choice, or the principal-count default), the count it was computed from, and the explicit device
 * grants.
 *
 * It is one shape for the read and for both writes: every route answers the view after the change,
 * so a page never keeps a policy it merely asked for.
 */
export type WorkspaceView = {
  id: string;
  name: string;
  policy: "open" | "strict";
  principals: number;
  granted: string[];
};

export type AuditLine = {
  ts_ms: number;
  /**
   * `mcp` for a call, `poll` for a failed read the console's own poller made (drawn in the table,
   * excluded from every failure count), `device` for a channel boundary, and the operator actions
   * (`grant`, `token`, `auth`, ...). A successful poll is not a line at all.
   */
  kind: string;
  device_id?: string | null;
  /**
   * The record id (64 lowercase hex) of the permanent token that authenticated this call. Absent or
   * `null` for a grant-authenticated call and for every action that is not a token's MCP call; the
   * console never writes the `srm_` value here.
   */
  token_id?: string | null;
  tool?: string | null;
  detail?: string | null;
  status: number;
  /**
   * The console's human sentence for this line, when it wrote one. The live stream always carries
   * it; a fetched window carries it since the console started describing its own index.
   */
  sentence?: string;
  /** How long the device took, when the console measured it (live lines only). */
  ms?: number;
  /**
   * Whether the device's answer was a success, when the console said so. A device's JSON-RPC error
   * is HTTP 200, so the status alone cannot tell a refusal from a result.
   */
  ok?: boolean;
  /** Whether this line arrived on the live stream rather than being read back from the audit file. */
  live?: boolean;
  /**
   * Who made a call the console proxied: `console` for the operator page's own explicit calls and
   * a failed poll, `client` for an AI client on `/mcp/:id` or `/mcp/all`. Absent on an operator
   * action (a grant, a token, a sign-in) and on every line written before the field — neither is a
   * client's call. A successful poll is not written, so no `console` line is one.
   */
  caller?: "console" | "client";
  /**
   * The `trace.call` this line records, when it records one: the id the console minted for the
   * proxied exchange and sent to the machine, so the machine's own `call.started`/
   * `call.finished|denied` pair carries the same value.
   *
   * It is the join key, and nothing else — the page never parses it. Absent on a line that proxied
   * nothing (a grant, a token, a sign-in, a channel boundary) and on every line written before the
   * field existed; such a row is simply joined with nothing.
   */
  trace?: string;
  /**
   * How a call reached its machine: `panel`, `mesh`, `loopback` or `console`. Set only on a row the
   * page built from the machine's own journal — the audit does not carry it — so it is the field that
   * says whether a call crossed this console at all (round 8).
   */
  door?: string;
  /**
   * The machine journal's sequence for this call's outcome half, when the machine named one
   * (`journal.read` rows and, since round 9, proxied audit lines: the device's answer carries it and
   * the console writes it). The page reads that row back from the machine by this pointer.
   */
  machine_seq?: number;
  /** The evidence for this call, when the live stream carried it. */
  evidence?: Record<string, unknown>;
};

/// The console did not answer with JSON: the edge or a proxy answered instead with its own page.
/// The page reports the failed read instead of pretending the request reached the console.
///
/// **THE MESSAGE IS A SENTENCE, NOT THE ROUTE (the hundred-and-thirty-seventh list).** `new
/// NoAnswer(path)` used to put the request path in `message`, and every `describe(cause)` that drew a
/// reason printed it: a tooltip that had just said "the console could not read the audit" carried
/// `/audit/day` under the pointer, and a page that names its own read (`Could not read this device's
/// sessions: …`) would have said `/mcp`. The path is kept as a field for a caller that wants it; the
/// sentence says who answered.
export class NoAnswer extends Error {
  constructor(
    readonly path: string,
    readonly status: number = 0,
    /** A sentence for a refusal that is not the edge's: the route answered, but with nothing usable. */
    reason?: string
  ) {
    super(
      reason ??
        (status > 0
          ? `the edge answered this read with a web page, not the console (HTTP ${status})`
          : "the edge answered this read with a web page, not the console")
    );
    this.name = "NoAnswer";
  }
}

class HttpError extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
    /// The console's additive recovery sentence beside the stable machine code. Falls back to the
    /// code, so a caller that only reads `message` still gets something true.
    message?: string
  ) {
    super(message ?? code);
    this.name = "HttpError";
  }
}

async function call<T>(path: string, init: RequestInit = {}): Promise<T> {
  return (await callResponse<T>(path, init)).value;
}

/// The page's own MCP door: `callTool` posts every tool call here.
export const MCP_PATH = "/mcp";

/// What the console's `/health` last said about principal assertions: `null` before the page has
/// asked (or when the probe failed), otherwise whether it advertised `features.assertion === 1`.
let assertionCapability: boolean | null = null;
/// The `/health` probe in flight, so a `/mcp` that beats `/health` can wait for its answer.
let healthProbe: Promise<void> | null = null;
/// How long the first `/mcp` waits for an in-flight `/health` probe to decide the capability.
const ASSERTION_PROBE_WAIT_MS = 3_000;

/// Record the assertion capability one `/health` answer advertised (`features.assertion === 1`).
function noteAssertionCapability(assertion: number | undefined): void {
  assertionCapability = assertion === 1;
}

/// Test seam: forget the `/health` capability and probe, so each case starts with it unknown.
export function resetPrincipalCapabilityForTest(): void {
  assertionCapability = null;
  healthProbe = null;
}

/// `/health` as the page calls it: record the assertion capability, and keep the probe visible to
/// `/mcp` until it settles so the first tool call can wait for the decision instead of racing it.
async function healthProbeCall(): Promise<ConsoleHealth> {
  const request = call<ConsoleHealth>("/health");
  const tracked = request.then((health) => {
    noteAssertionCapability(health?.features?.assertion);
    return health;
  });
  const settled = tracked.then(
    () => undefined,
    () => undefined
  );
  healthProbe = settled;
  try {
    return await tracked;
  } finally {
    if (healthProbe === settled) healthProbe = null;
  }
}

/// Whether the page can prove a credential right now: a ready holder and a live assertion.
function principalReady(): boolean {
  return holderState().kind === "ready" && principalState().assertion.present && !assertionStale();
}

/// Whether the console advertised principal assertions, waiting (bounded) for a `/health` probe
/// already in flight. Unknown with no probe underway is `false`: an old caller or a fixture that
/// never asked health keeps today's headerless cookie path.
async function assertionCapabilityReady(): Promise<boolean> {
  if (assertionCapability !== null) return assertionCapability;
  if (healthProbe !== null) {
    let timer: ReturnType<typeof setTimeout> | undefined;
    try {
      await Promise.race([
        healthProbe,
        new Promise<void>((resolve) => {
          timer = setTimeout(resolve, ASSERTION_PROBE_WAIT_MS);
        })
      ]);
    } finally {
      if (timer !== undefined) clearTimeout(timer);
    }
  }
  return assertionCapability === true;
}

/// One request with the page's optional principal credential attached, and its 401 handling.
///
/// This is the single transport every page call goes through, including `callTool`'s `/mcp`
/// proxy (O18): the console's `/mcp` door takes the principal only in the
/// `x-summrise-principal-credential` header, so a tool call without it is a bearer-less 401.
/// No usable principal is today's cookie path; a stale assertion is re-minted first; a ready one is
/// proven for exactly this method, path and body. The mint itself carries no credential: it is
/// asked with the session being upgraded, never with the old assertion.
///
/// A `/mcp` with no live principal is the hub entry's first request: the Session list read can
/// beat App's background `api.principal.prepare`. When `/health` advertised principal assertions
/// (or its probe is still in flight and confirms it), the request prepares the principal first —
/// sharing the App's mint — so the real hub sees the credential on the very first `/mcp`. A
/// console that advertises no assertions, or a caller that never asked health, keeps the
/// headerless cookie path untouched.
///
/// A 401 on a request that presented a credential ends the page's principal with the session: the
/// key and assertion are wiped, not kept for a retry the server already refused. A credential-less
/// `/mcp` 401 is the hub entry's first-load race — the Session list read left before the page's
/// holder or App's background `api.principal.prepare` was ready — so it prepares the principal
/// (sharing the App's in-flight mint), rebuilds the credential for the same request and retries
/// once. A console that cannot mint (an older console without the route, or no WebCrypto) leaves
/// the original 401 as the answer without wiping a ready holder. Every other path keeps the
/// session-expiry wipe.
export async function principalFetch(
  path: string,
  init: RequestInit = {},
  kind: RequestKind = requestKind(init)
): Promise<Response> {
  // NO AUTHORIZATION HEADER. The session is the console's HttpOnly cookie, which the browser
  // attaches on its own; a bearer held in a JavaScript variable was lost on every reload and cost
  // the operator the 64-character token again.
  const headers: Record<string, string> = {};
  if (init.body !== undefined) headers["content-type"] = "application/json";
  const method = init.method ?? "GET";
  const body = requestBody(init.body);
  let presentedCredential = false;
  if (path !== MINT_PATH) {
    if (path === MCP_PATH && !principalReady()) {
      // Real hub: prepare before `/mcp` so the first Session list read carries the credential and
      // the console's door never answers the hub-entry race with a 401. Age/unsupported consoles
      // and callers that never read `/health` stay on today's headerless cookie path.
      if (await assertionCapabilityReady()) {
        await prepareAssertion().catch(() => undefined);
      }
    }
    await refreshIfStale();
    const credential = await credentialFor({ method, path, body });
    if (credential.kind === "credential") {
      headers[PRINCIPAL_CREDENTIAL_HEADER] = JSON.stringify(credential.credential);
      presentedCredential = true;
    }
  }
  const response = await fetchWithTimeout(path, { ...init, headers }, kind);
  if (response.status !== 401) return response;
  if (presentedCredential) {
    // The door refused the credential it was given: drop the key and assertion with the session.
    forgetPrincipal();
    return response;
  }
  if (path !== MCP_PATH) {
    // A credential-less 401 elsewhere is the session itself being refused; the holder goes with it.
    forgetPrincipal();
    return response;
  }
  // The first-load `/mcp` race: the holder, assertion or App's mint was not ready yet. Prepare the
  // principal (deduped with the App's in-flight mint) and retry this exact request once with the
  // freshly built credential. A refusal (e.g. an older console with no mint route) returns the
  // original 401 untouched, keeping a ready holder for the console that can still mint later.
  await prepareAssertion().catch(() => undefined);
  const retry = await credentialFor({ method, path, body });
  if (retry.kind !== "credential") return response;
  const retried = await fetchWithTimeout(
    path,
    {
      ...init,
      headers: {
        ...headers,
        [PRINCIPAL_CREDENTIAL_HEADER]: JSON.stringify(retry.credential)
      }
    },
    kind
  );
  if (retried.status === 401) forgetPrincipal();
  return retried;
}

/// [`call`], with the response headers: the mint's epoch subkey certificate rides one.
async function callResponse<T>(
  path: string,
  init: RequestInit = {}
): Promise<{ value: T; headers: Headers }> {
  const response = await principalFetch(path, init, requestKind(init));
  const text = await response.text();
  // What the answer MEANS is the wasm's decision; the shell keeps the generic body parse below.
  const decision = apiCallDecision(response.status, response.ok, response.statusText, text);
  if (decision.kind === "no_answer") {
    throw new NoAnswer(path, response.status, decision.message);
  }
  if (decision.kind === "http_error") {
    // The decision keeps whatever the body carried, as the old `??` did; the TS types say string.
    throw new HttpError(
      decision.status,
      decision.code as string,
      (decision.message ?? undefined) as string | undefined
    );
  }
  // A fetch double in a test may omit them; a real Response always carries headers.
  const responseHeaders = response.headers ?? new Headers();
  return { value: (text ? (JSON.parse(text) as T) : null) as T, headers: responseHeaders };
}

/// The route the console mints a principal assertion on (mounted only under its flag).
const MINT_PATH = "/principal/assertion";

/// The response header carrying the mint's epoch subkey certificate, when one signed.
const SUBKEY_HEADER = "x-summrise-subkey";

/// The certificate a mint response reported, or null when there is none or it is not the JSON
/// shape: a malformed header is dropped, and the entry then refuses the unverifiable credential
/// rather than the page crashing on it.
function subkeyFromHeader(raw: string | null): SubkeyCertificate | null {
  if (raw === null) return null;
  try {
    const value = JSON.parse(raw) as Partial<SubkeyCertificate>;
    if (
      typeof value.epoch !== "number" ||
      typeof value.public_key !== "string" ||
      typeof value.issued_at_ms !== "number" ||
      typeof value.signature !== "string"
    ) {
      return null;
    }
    return value as SubkeyCertificate;
  } catch {
    return null;
  }
}

/// The body of a request as the canonical-JSON hash sees it: the parsed JSON the server reads,
/// `undefined` for no body, and the raw string when it is not JSON (the server refuses it anyway).
function requestBody(body: BodyInit | null | undefined): unknown {
  if (typeof body !== "string") return undefined;
  try {
    return JSON.parse(body);
  } catch {
    return body;
  }
}

/// One mint in flight: a page that needs a fresh assertion from several requests at once asks once.
let minting: Promise<PrincipalState | HolderRefusal> | null = null;

/// Ask the console for an assertion for this page's holder key.
///
/// Explicit (`api.principal.prepare`) on page load and after a silent session re-mint, and implicit
/// when a held assertion is close to expiry. A mint refusal is a typed state, never a bearer
/// fallback; the console's own refusal sentence is kept in `reason`.
async function prepareAssertion(
  options: { audience?: string; ttlMs?: number } = {}
): Promise<PrincipalState | HolderRefusal> {
  const key = await ensureHolder();
  if (key.kind !== "ready") return key;
  if (minting) return minting;
  if (principalState().assertion.present && !assertionStale()) return principalState();
  const started = (async (): Promise<PrincipalState | HolderRefusal> => {
    try {
      const body: Record<string, unknown> = {
        holder: key.publicHex,
        audience: options.audience ?? "workspace"
      };
      if (options.ttlMs !== undefined) body.ttl_ms = options.ttlMs;
      const { value: envelope, headers } = await callResponse<AssertionEnvelope>(MINT_PATH, {
        method: "POST",
        body: JSON.stringify(body)
      });
      return (
        (await acceptAssertion(envelope, subkeyFromHeader(headers.get(SUBKEY_HEADER)))) ??
        principalState()
      );
    } catch (error) {
      return {
        kind: "refused",
        code: "mint_refused",
        reason: error instanceof Error ? error.message : "the console did not mint an assertion"
      };
    }
  })();
  minting = started;
  try {
    return await started;
  } finally {
    minting = null;
  }
}

/// Re-mint silently when the held assertion is close to expiry; do nothing when no principal runs.
async function refreshIfStale(): Promise<void> {
  if (holderState().kind !== "ready") return;
  if (!principalState().assertion.present) return;
  if (!assertionStale()) return;
  await prepareAssertion().catch(() => undefined);
}

export const api = {
  session: () => call<Session>("/session"),
  signIn: (credential: { token: string } | { code: string }) =>
    call<{ token: string; expires_at_ms: number }>("/auth", {
      method: "POST",
      body: JSON.stringify(credential)
    }),
  // Ends the presented session on the server. Best effort as the page signs out; a failure is not
  // a reason to keep the in-memory session alive in the tab. The server clears the cookie and
  // answers `{}`; no edge session exists for the page to follow.
  logout: async (): Promise<void> => {
    try {
      await call<unknown>("/logout", { method: "POST" });
    } finally {
      forgetPrincipal();
    }
  },
  // The holder-key lifecycle (C1-6): start it on page load, read its state, rotate it, or drop it.
  // It never persists anything and never falls back to a bearer.
  principal: {
    prepare: prepareAssertion,
    state: principalState,
    rotate: async (options: { audience?: string; ttlMs?: number } = {}) => {
      const rotated = await rotateHolder();
      if (rotated.kind !== "ready") return rotated;
      return prepareAssertion(options);
    },
    forget: forgetPrincipal
  },
  // `/fleet`, not `/devices`: the fleet read is served at `/fleet` by the hub control role;
  // `/devices` is the registration and device-channel namespace.
  devices: () => call<Device[]>("/fleet"),
  // `device` narrows the read on the server, during the scan: the newest `limit` lines for that
  // machine, not the fleet's newest `limit` filtered afterwards. Omitting it keeps the fleet window.
  audit: (limit = 20, device?: string) =>
    call<AuditLine[]>(
      `/audit${apiQuery([["limit", String(limit)], ["device", device ?? null]])}`
    ),
  // A chosen range, `[from, to)`, answered by the same backwards scan `/audit/day` uses. The
  // page's Time control is the only caller: no range is the newest window above, and a chosen one
  // is this request. `device` narrows the answer, and `limit` is the page's draw size.
  auditRange: (range: { from: number; to: number }, device?: string, limit = 1000) =>
    call<AuditRangeAnswer>(
      `/audit${apiQuery([
        ["from", range.from],
        ["to", range.to],
        ["limit", String(limit)],
        ["device", device ?? null]
      ])}`
    ),
  // A chosen range as a file: the same lines `/audit?from=&to=` serves, oldest first, with the
  // console's filename in `Content-Disposition`. This is the one read that is not JSON, so it does
  // not go through `call`: the body is read as it arrives (`readExport`), and a 413's JSON sentence
  // names the bound. `options.onProgress` is how the page counts what it has, `options.signal` is
  // how the operator stops it, and a stopped read is `ExportCancelled`, not a failure.
  auditExport: async (
    range: { from: number; to: number },
    device?: string,
    options: ExportReadOptions = {}
  ): Promise<AuditExport> => {
    const path = `/audit/export${apiQuery([
      ["from", range.from],
      ["to", range.to],
      ["device", device ?? null]
    ])}`;
    // A whole range's bytes: a long read, not an ordinary one, so it gets the long deadline.
    // The read carries the page's own cancellation, so Cancel is one abort of one request.
    let response: Response;
    try {
      response = await fetchWithTimeout(
        path,
        options.signal ? { signal: options.signal } : {},
        "long"
      );
    } catch (cause) {
      if (options.signal?.aborted) throw new ExportCancelled({ cause });
      throw cause;
    }
    if (!response.ok) {
      let body: string;
      try {
        body = await response.text();
      } catch (cause) {
        if (options.signal?.aborted) throw new ExportCancelled({ cause });
        throw cause;
      }
      const failure = apiAuditExportError(response.statusText, body);
      throw new HttpError(
        response.status,
        failure.code as string,
        (failure.message ?? undefined) as string | undefined
      );
    }
    const disposition = response.headers.get("content-disposition") ?? "";
    const filename = apiAuditExportFilename(disposition);
    if (response.body == null) {
      // An environment without a streaming body reads the same answer in one piece; the totals
      // are still the file's own, so a caller's progress ends where a streamed read's would.
      const body = new Blob([await response.text()], { type: "application/x-ndjson" });
      const text = await body.text();
      return { body, filename, lines: countLines(text), bytes: body.size };
    }
    return { filename, ...(await readExport(response.body, options)) };
  },
  // The local calendar day, counted from the file rather than from the newest window. `device`
  // narrows it during the scan, like `/audit?device=`. The hub's `today` and this route are one
  // read; Activity's header uses this so a sliding window cannot shrink the day's number.
  //
  // **A 200 THAT CARRIES NO COUNTS IS NOT AN ANSWER (the hundred-and-thirty-first list).** The
  // page's first sentence is built from `client_calls`, and a body without it rendered
  // `Today: undefined client calls.` at the top of the record — a raw JavaScript value where the
  // day's number goes. Measured 2026-11-11 with `/audit/day` answering `[]` (a body the route can
  // produce through a proxy, a version skew or a truncated write): every other sentence on the
  // page said what it could not read, and this one invented a word. The read fails instead, so
  // the header makes no claim and the page's own notice names the failure.
  auditDay: async (device?: string): Promise<AuditDay> => {
    const day = await call<AuditDay>(
      `/audit/day${apiQuery([["device", device ?? null]])}`
    );
    // The guard is the wasm's: a 200 carrying no counts is not an answer.
    const guard = apiAuditDayGuard(JSON.stringify(day));
    if (!guard.ok) {
      throw new NoAnswer("/audit/day", 0, guard.reason ?? undefined);
    }
    return day;
  },
  // **WHAT THE WINDOW READS.** The file's name, size, the moments its lines span and its one older
  // generation. A separate read from `/audit` because it is a fact about the reader, not a line.
  auditSource: () => call<AuditSource>("/audit/source"),
  // **THE MACHINE'S HALF OF A CALL (the ledger's third item).** Every proxied call is written twice —
  // this console's audit line, and the machine's own `call.started`/`call.finished|denied` pair —
  // and both carry one `trace.call`. This read asks the machine which of the traces the window is
  // drawing its journal still holds, so a row whose other half has rotated away can be marked instead
  // of guessed at from a timestamp.
  //
  // The answer is never a claim about a trace the caller did not ask about, and `unknown` is the
  // machine saying it could not check: an older device without `journal.get`, or a read that failed.
  // A device that keeps no journal answers `journal: false`, which is a fact, not a rotation.
  auditJoin: (device: string, traces: readonly string[]) =>
    call<JoinAnswer>(
      `/audit/join${apiQuery([
        ["device", device],
        ["traces", traces]
      ])}`
    ),
  // **THE MACHINE'S OWN RECORD, ASKED FOR ONE WINDOW AT A TIME.** The console's audit holds what came
  // through the proxy; this is what the machine ran, including the calls that never reached the
  // console at all. Newest first, bounded by the device, and the answer's `unknown` says a read that
  // could not be made — never an empty journal.
  // The machine's own count of a day: the aggregate the day sentence cannot compute from its audit.
  journalDay: (device: string, from: number, to: number) =>
    call<MachineDayAnswer>(
      `/journal/day${apiQuery([
        ["device", device],
        ["from", from],
        ["to", to]
      ])}`
    ),
  journalRead: (device: string, options: { before?: number; limit?: number } = {}) =>
    call<MachineReadAnswer>(
      `/journal/read${apiQuery([
        ["device", device],
        ["limit", options.limit === undefined ? null : String(options.limit)],
        ["before", options.before === undefined ? null : String(options.before)]
      ])}`
    ),
  // The release's own installer, when the deployment staged one. The download is a plain
  // same-origin link (`/installer/download`) that sends the session cookie; this read is only the
  // facts that link states, and it is read once rather than polled.
  installer: () => call<Installer>("/installer"),
  // The refusal log is a separate file with the audit line's shape: same route rules, same limit, and
  // no token id because the caller never authenticated.
  // The console's own identity and age. `uptime_s` is the one moment that lets the Machine tab date
  // its missing machine facts by when this process started (the facts live in this process's
  // memory), rather than claiming a device never sent them.
  //
  // `features` is what the page may rely on, as versioned capability numbers: a page reads the
  // capability it knows and ignores the rest, and absence means the console predates it, so the
  // page takes its older path. `service_uri: 1` = the aggregate `device` argument accepts
  // `mcp://<service>` (ADR `arch-a3-namespace-design.md` N3). `assertion: 1` = the console mints
  // principal assertions (`SUMMRISE_C1_ASSERTIONS=1`), so the page may start its holder key.
  // `healthProbeCall` also records that capability for `principalFetch`'s `/mcp` preparation.
  health: healthProbeCall,
  // The static registry, with each tool's destructive flag and description. It is the page's one
  // catalogue: the Tools tab, the Connect sheet and the token scope count from this read.
  tools: () => call<ToolInfo[]>("/tools"),
  rename: (id: string, name: string | null) =>
    call<{ id: string; name: string | null }>(`/fleet/${id}/name`, {
      method: "POST",
      body: JSON.stringify({ name })
    }),
  remove: (id: string) => call<void>(`/fleet/${id}`, { method: "DELETE" }),
  connections: (id: string) => call<SavedConnection[]>(`/fleet/${id}/connections`),
  saveConnection: (id: string, draft: Omit<SavedConnection, "id">) =>
    call<SavedConnection>(`/fleet/${id}/connections`, {
      method: "POST",
      body: JSON.stringify(draft)
    }),
  removeConnection: (id: string, connection: string) =>
    call<void>(`/fleet/${id}/connections/${connection}`, { method: "DELETE" }),
  enroll: () => call<{ code: string; expires_at_ms: number }>("/enroll", { method: "POST" }),
  grant: (
    device_id: string,
    tools: string[],
    expires_in_s: number,
    allow_destructive: boolean
  ) =>
    call<{ grant: unknown; signature: string }>("/grants", {
      method: "POST",
      body: JSON.stringify({ device_id, tools, expires_in_s, allow_destructive })
    }),
  // Permanent tokens: the create answer is the only one that carries the plaintext, so it is the one
  // shape that carries `token`. Every list entry is metadata, and a revoke is a bare DELETE.
  tokens: () => call<TokenMeta[]>("/tokens"),
  // There is no narrower `/tokens/<device>` read: the console serves the whole registry and a bare
  // DELETE by id. The one credential list splits the registry by scope, which is the same answer
  // without a request that 405s.
  createToken: (draft: {
    name: string;
    tools: string[];
    allow_destructive: boolean;
    /**
     * The lifetime the new token gets, in seconds: the server accepts 3600 through 31 536 000. Omit
     * it for the default — a token that never expires; the request body then carries no such key.
     */
    expires_in_s?: number;
  } & (
    | { device_id: string; device_ids?: never }
    | { device_ids: string[]; device_id?: never }
  )) =>
    call<Created>("/tokens", {
      method: "POST",
      body: JSON.stringify(draft)
    }),
  // Rotation replaces the record with one of the same scope: the request names only the id, and the
  // answer is the create shape because the new value is returned once, here and nowhere else.
  rotateToken: (id: string) => call<Created>(`/tokens/${id}/rotate`, { method: "POST" }),
  revokeToken: (id: string) => call<void>(`/tokens/${id}`, { method: "DELETE" }),
  // The workspace's trust profile: one read for any member, two admin-only writes. Every answer is
  // the whole view after the change, so a page that shows it is showing the server's state.
  workspace: () => call<WorkspaceView>("/workspace"),
  setWorkspacePolicy: (policy: WorkspaceView["policy"]) =>
    call<WorkspaceView>("/workspace/policy", {
      method: "POST",
      body: JSON.stringify({ policy })
    }),
  grantWorkspaceDevice: (device_id: string) =>
    call<WorkspaceView>("/workspace/grants", {
      method: "POST",
      body: JSON.stringify({ device_id })
    }),
  revokeWorkspaceDevice: (device_id: string) =>
    call<WorkspaceView>("/workspace/grants/revoke", {
      method: "POST",
      body: JSON.stringify({ device_id })
    })
};

/** How many NDJSON lines `text` holds: a final unterminated line is still a line. */
function countLines(text: string): number {
  if (text === "") return 0;
  const newlines = text.split("\n").length - 1;
  return text.endsWith("\n") ? newlines : newlines + 1;
}

export { HttpError };
