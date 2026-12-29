/**
 * The console's activity as one open connection.
 *
 * The page used to draw "Recent calls" from a fetch, so a call that happened after the last refresh
 * was invisible until the next one — there was no sense of an AI working *now*. The console serves
 * the same audit as server-sent events: a `snapshot` of the newest lines, then one `activity` event
 * per line as it is written. Every line carries a `sentence` the console wrote, so two pages cannot
 * describe one call differently.
 *
 * Reconnecting is safe here, unlike the terminal stream: each connection opens with a fresh snapshot,
 * which replaces whatever the page had. That is why `EventSource`'s own retry is left in charge — a
 * cursor would be needed only if the stream could not re-describe its history.
 *
 * A page can be slower than the console's broadcast buffer without dropping the connection. The
 * console then sends one `lagged` frame carrying the number of lines the buffer discarded, and the
 * page has a hole it cannot recover from the stream itself: the caller must read `/audit` again.
 * This module keeps that number; filling the hole is the caller's job.
 *
 * The frame decisions are Rust (`live_activity_*` in `device/console-logic`, reached through
 * `./logic`): parsing a line, a started call, a relayed device event or a reset, the dropped-line
 * count, the finished id, the device-line derivation and the running-call cut. What stays here is
 * the subscription itself — `EventSource` wiring, `JSON.parse` of each frame's text, and
 * `Date.parse`/`Date.now` where a device line's clock falls back to this page's.
 */
import {
  liveActivityAsDeviceEvent,
  liveActivityAsLine,
  liveActivityAsReset,
  liveActivityAsStarted,
  liveActivityCallSentence,
  liveActivityDeviceLine,
  liveActivityDroppedCount,
  liveActivityFinishedId,
  liveActivityRunningNotOutlived
} from "./logic";

/**
 * A door as a row names it: the holder that opened a session or declared a goal.
 *
 * It is attribution, not identity, and never proof of a person or a model. The shape is the
 * device's own (`{kind, token_id}`); the page prints a label for it and never treats it as an
 * instruction.
 */
export type HolderRef = {
  kind?: string;
  token_id?: string | null;
};

/** A goal sentence and who claimed it; the device's `goal` shape when a row carries one. */
export type GoalClaim = {
  text: string;
  by?: HolderRef;
  at_ms?: number;
};

/**
 * The device's receipt for one transaction, as its own answer carries it.
 *
 * The counts are the device's observation, never the page's count of the rows it can see: a page
 * that shows them says so, and one without them says the receipt was not retained.
 */
export type TxnReceipt = {
  txn?: string;
  session?: string | null;
  purpose?: string;
  by?: HolderRef;
  state?: string;
  reason?: string | null;
  started_at_ms?: number;
  ended_at_ms?: number | null;
  observed?: {
    calls?: number;
    failures?: number;
    refusals?: number;
    duration_ms?: number;
  };
  goal_at_start?: GoalClaim | null;
  goal_at_end?: GoalClaim | null;
};

/** One activity line, as `/events` sends it. */
export type LiveLine = {
  /** The console's clock for the action, in Unix milliseconds. */
  ts_ms: number;
  /** `mcp`, `grant`, `token`, `register`, `enroll`, `denied`. */
  kind: string;
  /** The machine the action names, when it names one. */
  device_id?: string;
  /**
   * The terminal session this row belongs to, when the row is the machine's own session event. A
   * call joins a session through its `evidence.session` instead; a row with neither names no session
   * and the rail withholds it rather than attributing it to the active one.
   */
  session?: string;
  /** The HTTP status the caller saw. */
  status: number;
  /** Who made the call: the console's own read, or an AI client's. Absent on an older line. */
  caller?: "console" | "client";
  /**
   * The permanent token record that authenticated a client's call, by id. The audit line already
   * carries it; the live event carries it too, because the newest rows win the merge and a line that
   * dropped it would read "—" where the record names the token.
   */
  token_id?: string;
  /** The tool a `tools/call` named. */
  tool?: string;
  /** Why, for a refusal. */
  detail?: string;
  /** Whether the device's answer was a success. This stays the transport fact, never the verdict. */
  ok?: boolean;
  /**
   * The device's verdict on a `runs.exec`, when the console published one. Additive: an older event,
   * another tool or an observed exit 0 carries no key at all. The closed verdict names are
   * `unknown_result` (result not confirmed), `executed_failure` and the audit's `run_failed`; the
   * page decides which of these, rather than the transport's `ok`, draws the row.
   */
  error_kind?: string;
  /** A bounded phrase from the observed exit alone (`not confirmed`, `exit 7`), never answer text. */
  outcome?: string;
  /**
   * Whether this line was watched live. A line in a `snapshot` was read back from the audit file and
   * does not carry it; only an event published as it happened does.
   */
  live?: boolean;
  /** How long the device took, when the console measured it. */
  ms?: number;
  /** The human sentence the console wrote for this event. */
  sentence: string;
  /**
   * The `trace.call` this row belongs to: the id the console's own audit line for the same proxied
   * call also carries, so one call that both records wrote can be joined rather than guessed from
   * its timestamp. Absent on rows written before the trace existed, and on every row that is not a
   * call's outcome.
   */
  trace?: string;
  /**
   * The machine journal's `seq` for a proxied call's outcome half (round 9). The console writes it on
   * the audit line and the live event, so a row opened before a reload can read the machine's own
   * copy back by its position.
   */
  machine_seq?: number;
  /** What the row shows when it is opened: the call's own arguments, bounded. */
  evidence?: Record<string, unknown>;
  /**
   * The record's own class of this row (`txn.started`, `goal.set`, `call.denied`, …), when the
   * console or the device publishes one. A renderer groups by these values and never parses a
   * call's arguments for meaning; an unrecognised value is shown neutrally and counted.
   */
  row_kind?: string;
  /** The transaction this row belongs to, from the row itself. */
  txn?: string;
  /** A transaction's declared purpose, on its begin or end row. */
  purpose?: string;
  /** A goal this row records: a set sentence, or `null` when it cleared the goal. */
  goal?: GoalClaim | null;
  /** The device's receipt, on a transaction's end row. */
  receipt?: TxnReceipt;
};

/**
 * One call the console has announced and not yet cleared: a `started` frame.
 *
 * It is deliberately not a [`LiveLine`]: it has no sentence, no status and no place in the record.
 * The proxy publishes it before the wait and clears it when the wait ends, so a page can say a call
 * is running while the audit still has nothing about it.
 */
export type StartedCall = {
  /** The proxy's id for this call; a `finished` frame clears exactly this one. */
  id: string;
  /** The tool the call named. */
  tool: string;
  /** The console's clock when the call began. */
  at_ms: number;
  /** The machine the call names, when it names one. */
  device_id?: string;
  /** Who made the call, so the band can count the AI and not the console's own reads. */
  caller?: "console" | "client";
  /**
   * The call's own arguments, bounded by the console, as the proxy already builds them for the
   * finished row. They are what lets a running call be scoped to a session: `evidence.session`.
   */
  evidence?: Record<string, unknown>;
  /**
   * The permanent token record that authenticated a client's call, by id. Carried on the
   * announcement for the same reason as the finished row: a running call's actor is a fact, and
   * the rail names the token rather than guessing an audience.
   */
  token_id?: string;
  /** The transaction the call names, when its bounded evidence carries one. */
  txn?: string;
};

/**
 * The facts a device event's payload can carry that the page reads.
 *
 * The payload is the event kind's own: a session names the session it opened, and a call names the
 * tool it ran and how it ended. Only the fields a row is drawn from are typed here, so this stays
 * what the page can vouch for rather than one invented shape for every kind.
 */
export type DevicePayload = {
  /** The session's id, on `session.opened` and `session.closed`. */
  id?: string;
  /** How the session reaches its machine: `pty`, `ssh` or `serial`. */
  kind?: string;
  /** The tool a `call.*` event named. */
  tool?: string;
  /** Whether the call's outcome was a success, on `call.finished` and `call.denied`. */
  ok?: boolean;
  /** The device verdict on a run's journal outcome, when that line carries one. Additive. */
  error_kind?: string;
  /** A bounded phrase from the observed exit, when that journal line carries one. Additive. */
  outcome?: string;
  /** Why a call was refused, as a machine-readable code (`denied`, `approval_required`, …). */
  reason?: string;
  /** The closed set's answer for this row (`txn.started`, `call`, `goal.cleared`, …). */
  row_kind?: string;
  /** The transaction the row belongs to, when it names one. */
  txn?: string;
  /** The transaction's declared purpose, on a begin row. */
  purpose?: string;
  /** A goal sentence the row records, when the device publishes one. */
  goal?: GoalClaim | null;
  /** The device's receipt, on a transaction's end row. */
  receipt?: TxnReceipt;
  /** The door the call arrived through, as the device spells it. */
  door?: string;
};

/**
 * The sentence one call's outcome earns: what ran, and how it ended.
 *
 * A call the machine made on its own reaches the page as a device event, and `call.denied on
 * <machine>` would make it read as a journal kind rather than as a call. The reason is the device's
 * own code, shown as it wrote it rather than translated into a claim the page cannot keep; without
 * one the parenthetical is left off instead of promising a fact the device did not supply.
 *
 * **ONE SPELLING FOR TWO RECORDS (round 8).** A call the console proxied is drawn from the audit, and
 * a call only the machine's journal holds is drawn from `journal.read`; a reader must not be able to
 * tell the two apart by the wording. Both paths call this function, so the sentence is the same
 * function's, not a second copy's.
 */
export function callSentence(
  device: string,
  type: "call.finished" | "call.denied",
  tool: string,
  reason: string | undefined
): string {
  return liveActivityCallSentence(device, type, tool, reason);
}

/**
 * One event from a device's own journal, as the console relays it on the stream.
 *
 * The console does not rewrite the device's envelope: `v`, `plane`, `seq`, `ts` and `type` are the
 * journal's own fields, `subject` is whatever the event names as its subject, and `payload` is the
 * kind's facts. A frame that does not carry these fields is not an event the page can report.
 */
export type DeviceEvent = {
  /** The envelope's schema version; additive changes stay at 1. */
  v: number;
  /** Which plane the event belongs to; the console's own events are `control`. */
  plane: "control" | "data";
  /** The device journal's monotonic sequence for this event. */
  seq: number;
  /** When the device recorded it, as an RFC 3339 string. */
  ts: string;
  /** `session.opened`, `session.closed`, `device.started`, … */
  type: string;
  /** What the event is about, when it names a subject. */
  subject?: unknown;
  /**
   * What this event traces back to. A call's two journal halves share one `trace.call`, and a call
   * the console proxied carries the same value on its audit line, which is the only join the two
   * records have. Absent on events that belong to no call.
   */
  trace?: { call?: string };
  /** The facts the event kind carries. */
  payload: DevicePayload;
};

/**
 * One reset of a device's journal: the rows this page still needs are no longer retained.
 *
 * The console sends it when the journal has moved past the point this page's record resumes from.
 * `snapshot_seq` is where the journal now stands, and `lost` is the inclusive range of sequence
 * numbers the page can no longer read. The stream cannot refill them, so the caller has to reread the
 * record — the same answer a `lagged` frame needs.
 */
export type DeviceReset = {
  /** The device whose journal reset. */
  device: string;
  /** The journal's sequence the snapshot resumed at. */
  snapshot_seq: number;
  /** The inclusive range of sequence numbers the journal no longer retains. */
  lost: { from: number; to: number };
};

/**
 * One device event as a row, or `null` when the event is a half that earns none.
 *
 * A session fact is not a call: the envelope has no HTTP status, and the device's `ts` is its own
 * clock — a body whose time cannot be read falls back to this page's, which is newer than the
 * event, never older. The clock reads (`Date.parse`, the `Date.now()` fallback) are the platform
 * part and stay here; the row derivation is Rust's.
 *
 * A call's journal pair is one call, so only its outcome half is a row. `call.started` is the half
 * the paired `call.finished`/`call.denied` describes, and drawing both would show one call twice —
 * once with no outcome, once with. A started event whose outcome never comes is not worth a row
 * either: the page must not invent a timer to guess when a call died, and an unfinished half with
 * no answer is not a fact it can report.
 *
 * **A SESSION EVENT CARRIES ITS SESSION STRUCTURALLY.** The rail filters by the active device and
 * session, so `session.opened`/`session.closed` name the terminal in `session`, from the payload's
 * own `id`, rather than making the reader parse the sentence. A device call names no session — its
 * journal pair carries a tool and an outcome, not arguments — so the field is absent and the rail
 * withholds the row instead of guessing.
 */
export function deviceLine(device: string, event: DeviceEvent): LiveLine | null {
  const parsed = Date.parse(event.ts);
  const tsMs = Number.isFinite(parsed) ? parsed : Date.now();
  return liveActivityDeviceLine(device, event, tsMs);
}

/**
 * The started calls that have not outlived the proxy's cut at `now`.
 *
 * The proxy stops waiting at ninety seconds for a run and sooner for everything else; a page that
 * never hears the clear must not keep "running" forever, so it applies the same bound itself. The
 * bound lives in Rust (`live_activity_running_not_outlived`), not as a second constant here.
 */
export function runningAt(calls: readonly StartedCall[], now: number): StartedCall[] {
  return calls.filter((call) => liveActivityRunningNotOutlived(call.at_ms, now));
}

export type LiveHandlers = {
  /**
   * The newest lines, oldest first, replacing whatever the page had, and the calls still running.
   * A reconnect's snapshot is the registry's whole list, so it also replaces the running list.
   */
  snapshot: (lines: LiveLine[], running?: StartedCall[]) => void;
  /** One line, written after the connection opened. */
  activity: (line: LiveLine) => void;
  /** The page fell behind: how many lines the console's buffer dropped before this event. */
  lagged: (dropped: number) => void;
  /** One call began: the proxy announced it before the device answered. */
  started?: (call: StartedCall) => void;
  /** One call's reply arrived (or its proxy stopped waiting); clear the line by id. */
  finished?: (id: string) => void;
  /**
   * One event from a device's own journal. It is not an audit line and not a call: the event has a
   * `seq` of its own and no HTTP status, so the page reads the envelope rather than the record.
   */
  device?: (device: string, event: DeviceEvent) => void;
  /**
   * Additive: the same raw journal event, before the wasm/`deviceLine` projection. The AI-ops
   * model reads task/call/approval/operator frames itself (the projection only knows session and
   * call rows), so a caller can reduce them without a second stream. Existing callers omit it.
   *
   * `replay` is true when the row came from the bounded tail a first `/events` open starts with:
   * recent history for the activity list, not a current task/call fact. The AI model ignores
   * those rows so a cleared task's old `task.started` cannot come back as a row on the page.
   */
  rawDevice?: (device: string, event: DeviceEvent, replay?: boolean) => void;
  /**
   * Additive: the parsed `/events` `snapshot` frame body whenever one arrives, before projection.
   * A frame that carries no AI fields is a no-op for the AI model; existing callers omit it.
   */
  aiSnapshot?: (frame: Record<string, unknown>) => void;
  /**
   * A device's journal no longer retains rows this page needs. The inclusive `lost` range is a hole
   * the stream cannot refill, so the caller must reread the record as it would after `lagged`.
   */
  reset?: (reset: DeviceReset) => void;
  /** The connection dropped. `EventSource` retries on its own. */
  error: () => void;
  /**
   * A snapshot arrived after the connection had dropped: the stream is re-describing its history,
   * and whatever was written while it was down is not in the old list. Optional because a test or a
   * runtime may not care; the snapshot itself is still delivered.
   */
  recovered?: () => void;
};

export type LiveFeed = {
  close: () => void;
};

/** The slice of `EventSource` this module uses, so a test can drive it without a browser. */
export type EventSourceLike = {
  addEventListener: (type: string, listener: (event: MessageEvent) => void) => void;
  close: () => void;
  onerror: ((event: Event) => void) | null;
};

export type EventSourceFactory = (url: string) => EventSourceLike;

/**
 * The route the console serves.
 *
 * The page has no approval card, so it declares that on its one `/events` connection:
 * `approval_ui=0`. The backend treats an absent flag as approval-capable for legacy pages and
 * API-driven tests; this page's explicit `0` makes an ask-policy call fail fast with
 * `approval_unavailable` instead of parking a pending approval nobody here can decide.
 */
export function liveActivityPath(): string {
  return "/events?approval_ui=0";
}

/** `EventSource` where the page has one; jsdom has none, which is why the caller can fall back. */
export function defaultEventSourceFactory(): EventSourceFactory | null {
  const global = globalThis as { EventSource?: new (url: string) => EventSourceLike };
  if (typeof global.EventSource !== "function") return null;
  return (url) => new global.EventSource!(url);
}

/**
 * Open the activity stream.
 *
 * Returns `null` when the runtime has no `EventSource`, so a caller keeps the fetch it already had
 * instead of showing an empty stream as if nothing were happening.
 */
export function openLiveActivity(
  handlers: LiveHandlers,
  factory: EventSourceFactory | null = defaultEventSourceFactory()
): LiveFeed | null {
  if (!factory) return null;
  const source = factory(liveActivityPath());
  let closed = false;
  // The connection failed since the last snapshot. A snapshot that follows is a reconnect, not a
  // routine refresh: the page is told once so it can reread what the down time hid.
  let dropped = false;

  const close = () => {
    if (closed) return;
    closed = true;
    source.close();
  };

  const onSnapshot = (event: MessageEvent) => {
    const frame = parse(event.data);
    const lines = frame && Array.isArray(frame.lines) ? frame.lines : [];
    const running =
      frame && Array.isArray(frame.running)
        ? frame.running
            .map((entry) => liveActivityAsStarted(entry, undefined))
            .filter((call): call is StartedCall => call !== null)
        : [];
    if (frame) handlers.aiSnapshot?.(frame);
    handlers.snapshot(
      lines.map((value) => liveActivityAsLine(value)).filter((line): line is LiveLine => line !== null),
      running
    );
    if (dropped) {
      dropped = false;
      handlers.recovered?.();
    }
  };
  const onActivity = (event: MessageEvent) => {
    const line = liveActivityAsLine(parse(event.data));
    if (line) handlers.activity(line);
  };
  const onLagged = (event: MessageEvent) => {
    // A lagged frame is always a hole, even if its body cannot be counted. Saying one rather than
    // zero keeps a malformed body from reading as "nothing was lost".
    handlers.lagged(liveActivityDroppedCount(parse(event.data)));
  };
  const onStarted = (event: MessageEvent) => {
    const frame = parse(event.data);
    const call = frame ? liveActivityAsStarted(frame.started, frame.caller) : null;
    if (call) handlers.started?.(call);
  };
  const onFinished = (event: MessageEvent) => {
    const id = liveActivityFinishedId(parse(event.data));
    if (id !== null) handlers.finished?.(id);
  };
  const onDevice = (event: MessageEvent) => {
    const frame = parse(event.data);
    // The raw journal frame reaches the AI-ops reducer before the wasm projection, which keeps
    // only the fields the rail draws and would drop task/approval/operator payloads (and reject a
    // call half that carries no rail `tool`). `rawDevice` sees the relayed envelope as written.
    const raw = rawDeviceEventOf(frame);
    if (raw !== null) handlers.rawDevice?.(raw.device, raw.event, raw.replay);
    const parsed = liveActivityAsDeviceEvent(frame);
    if (parsed) handlers.device?.(parsed.device, parsed.event);
  };
  const onReset = (event: MessageEvent) => {
    const reset = liveActivityAsReset(parse(event.data));
    if (reset) handlers.reset?.(reset);
  };
  source.addEventListener("snapshot", onSnapshot);
  source.addEventListener("activity", onActivity);
  source.addEventListener("lagged", onLagged);
  source.addEventListener("started", onStarted);
  source.addEventListener("finished", onFinished);
  source.addEventListener("device", onDevice);
  source.addEventListener("reset", onReset);
  source.onerror = () => {
    if (closed) return;
    dropped = true;
    handlers.error();
  };

  return { close };
}

/**
 * The relayed device envelope as the console wrote it: `{device_event: {device, event}}`, with
 * `"replay": true` on the bounded tail a first open replays. `rawDevice` observers receive the
 * unprojected event; the rail still reads the wasm projection.
 */
function rawDeviceEventOf(
  frame: Record<string, unknown> | null
): { device: string; event: DeviceEvent; replay: boolean } | null {
  if (frame === null) return null;
  const wrapper = frame.device_event;
  if (typeof wrapper !== "object" || wrapper === null || Array.isArray(wrapper)) return null;
  const record = wrapper as Record<string, unknown>;
  const device = record.device;
  const rawEvent = record.event;
  if (typeof device !== "string" || device === "") return null;
  if (typeof rawEvent !== "object" || rawEvent === null || Array.isArray(rawEvent)) return null;
  return { device, event: rawEvent as DeviceEvent, replay: frame.replay === true };
}

function parse(text: unknown): Record<string, unknown> | null {
  if (typeof text !== "string" || text === "") return null;
  try {
    const value = JSON.parse(text);
    return value && typeof value === "object" ? (value as Record<string, unknown>) : null;
  } catch {
    return null;
  }
}
