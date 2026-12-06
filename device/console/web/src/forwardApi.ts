import { callTool, ToolError, type Grant } from "./terminal";
import { spanText } from "./age";

/**
 * **THE MOMENT A ROW WAS READ, IN THE CONSOLE'S CLOCK.** `since_ms` comes from the DEVICE; every
 * "how long ago" on this page would otherwise subtract it from the BROWSER's `Date.now()`, and those
 * are two machines' clocks. A device or a console a minute out is a minute added to (or taken off)
 * every rule's age — silently, because "bound 1 m" and "bound 2 m" both look plausible. The value is
 * taken once, when the list is read, so every row on one read is dated by the same moment.
 */
export type ForwardRead = { rows: ForwardRow[]; readAtMs: number };

/**
 * One rule's live state, as `forward.list` describes it.
 *
 * **THE LIST CANNOT CARRY A CREDENTIAL, AND THAT IS WHY IT CAN BE DRAWN.** The device stores
 * `auth` inside the row (D5: a rule outlives the caller, so its executor must reach `via` at boot
 * with nobody present), and `forward.list` reports the row WITHOUT those fields. A page that showed
 * what the device holds would be a second copy of the secret, in a browser, for as long as a
 * screenshot lives. Every field here is read defensively: the page must survive a device running an
 * older or partial shape.
 */
export type ForwardRow = {
  /** The rule's name: how an edit replaces the rule with that name. */
  name: string;
  /** The `host:port` bound on the machine. */
  listen: string;
  /** The `host:port` the connection dials. */
  target: string;
  /** The `user@host:port` of the SSH connection that carries it. */
  via: string;
  /** Whether bind() has returned RIGHT NOW — not whether the rule exists. */
  listening: boolean;
  /** When the current run of `listening` began, in Unix milliseconds. */
  since_ms: number | null;
  /** How many bind attempts the ladder has made. A bound rule still reports its ladder's history. */
  attempts: number;
  /** How many connections the executor CARRIED — both directions ended without an error. */
  connections: number;
  /** The last failure's sentence, cleared by the next success. */
  last_error: string | null;
};

const row = (value: unknown): ForwardRow | null => {
  if (value === null || typeof value !== "object") return null;
  const raw = value as Record<string, unknown>;
  const name = typeof raw.name === "string" ? raw.name : "";
  // A row without a name cannot be identified in a refusal, so it is not a row this page can show:
  // dropping it is the only answer that does not invent one.
  if (name === "") return null;
  // **THE DEVICE'S WIRE IS A FLAT ARRAY OF FLAT ROWS.** `forward::forward_row` writes name, listen,
  // target, via and the executor's fields in ONE object. An older/mock build wrapped them as
  // `{rules:[{…, state:{…}}]}`; this reader tolerates that shape without inventing a field, but the
  // canonical shape is the flat one and that is what the device actually sends. Taking the state
  // from the wrong level was why a bound rule drew as "Not listening".
  const nested =
    raw.state !== null && typeof raw.state === "object"
      ? (raw.state as Record<string, unknown>)
      : null;
  const pick = (key: string) => (nested && nested[key] !== undefined ? nested[key] : raw[key]);
  // `since_ms` is null when the executor has NEVER listened: a 1970 timestamp is not a fact about
  // this machine, and "bound 56 years" is not a sentence anyone can act on.
  const sinceValue = pick("since_ms");
  const since = typeof sinceValue === "number" && sinceValue > 0 ? sinceValue : null;
  const count = (value: unknown) => (Number.isFinite(Number(value)) ? Number(value) : 0);
  const error = pick("last_error");
  return {
    name,
    listen: String(raw.listen ?? ""),
    target: String(raw.target ?? ""),
    via: String(raw.via ?? ""),
    listening: pick("listening") === true,
    since_ms: since,
    attempts: count(pick("attempts")),
    connections: count(pick("connections")),
    last_error: error == null ? null : String(error)
  };
};

/**
 * Parse the answer to `forward.list`.
 *
 * `[]` and `null` are different answers and must stay different: an empty array is "this machine
 * carries no rules", and `null` is "the device said something this page cannot read". Rendering the
 * second as the first would tell an operator their machine has no rule while it has one.
 */
export function forwardRows(text: string): ForwardRow[] | null {
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    return null;
  }
  // Canonical device shape: a bare JSON ARRAY of flat rows (`forward.list` in `forward.rs`). An
  // older/mock build's `{rules:[...]}` is still tolerated so a stale console does not draw "no rules".
  // Anything else is `null` — "this page cannot read it" — which is a different fact from "the
  // machine carries no rules".
  const listed = Array.isArray(parsed)
    ? parsed
    : parsed !== null && typeof parsed === "object" && !Array.isArray(parsed)
      ? (parsed as Record<string, unknown>).rules
      : undefined;
  if (!Array.isArray(listed)) return null;
  return listed.map(row).filter((entry): entry is ForwardRow => entry !== null);
}

export async function listForwards(grant: Grant): Promise<ForwardRead> {
  const text = await callTool(grant, "forward.list", {});
  const rows = forwardRows(text);
  if (rows === null) throw new Error("the machine answered forward.list without a list");
  // **READ AFTER THE ANSWER, NOT BEFORE THE CALL.** `Date.now()` before the call would date the
  // rows by a moment that is already older than the answer; after it, the age of a bound listener is
  // measured from the moment the page learned it was bound.
  return { rows, readAtMs: Date.now() };
}

/**
 * The sentence a person reads for a refusal.
 *
 * The device refuses a rule with a code of its own (`-32001`/`-32002`) or with a plain tool error;
 * either way the thing worth showing is its own message, because every refusal the device writes is
 * a sentence about THIS rule. A transport failure is the console's, and says so.
 */
export function forwardFailure(cause: unknown): string {
  if (cause instanceof ToolError) {
    if (cause.status === 0) return "The console could not reach the machine.";
    if ([502, 503, 504].includes(cause.status)) {
      return `The console could not reach the machine (${cause.status}).`;
    }
    return cause.message;
  }
  return cause instanceof Error ? cause.message : String(cause);
}

/*
 * ---- B1's health tail -------------------------------------------------------
 *
 * `forward.list` is deliberately the NINE-key row: it carries the bind facts and the last error,
 * and NOT health, restarts or a reason (lane C owns those wire fields). The health the device DID
 * already write in B1 is its closed-set eight-key lifecycle row, readable beside `updateEvents` in
 * `state.get` as `forwardEvents` (`capabilities/forward_events.rs::ForwardEvent::to_value`). Reading
 * that tail is a second, additive read: it never changes what `forward.list` said, and a failure to
 * read it must never turn a list the device answered into an error page.
 */

/** The six lifecycle events the device writes, spelled as it writes them. */
const EVENT_KINDS = [
  "forward.started",
  "forward.healthy",
  "forward.restarted",
  "forward.degraded",
  "forward.failed",
  "forward.stopped"
] as const;
/** The four health values of `ForwardHealth` / `forward_events::Health`. */
const HEALTHS = ["starting", "healthy", "degraded", "failed"] as const;
/** The twelve observed reasons. `unspecified` is the reader's fallback, never a guess. */
const REASONS = [
  "none",
  "bind",
  "probe_tcp",
  "probe_http",
  "transport",
  "auth",
  "host_key",
  "timeout",
  "exhausted",
  "cancelled",
  "policy",
  "unspecified"
] as const;

type OneOf<T extends readonly string[]> = T[number];

export type ForwardEvent = {
  event: OneOf<typeof EVENT_KINDS>;
  tsMs: number | null;
  rule: string;
  listen: string;
  health: OneOf<typeof HEALTHS>;
  restarts: number;
  reasonKind: OneOf<typeof REASONS>;
};

/**
 * Three answers, not two. The device's own contract says `forwardEvents: null` means the log could
 * not be read — that is NOT "no events were recorded". An older build has no field at all, which is
 * a third fact again. Collapsing any of these into an empty array would tell an operator their
 * tunnels have no health while the machine could not tell them anything.
 */
export type ForwardHealthRead =
  | { status: "events"; events: ForwardEvent[] }
  | { status: "unreadable" }
  | { status: "unreported" };

const inSet = <T extends readonly string[]>(set: T, value: unknown): value is OneOf<T> =>
  typeof value === "string" && (set as readonly string[]).includes(value);

/** Parse the `forwardEvents` tail, reading ONLY the eight keys the device promises. */
export function parseForwardEvents(text: string): ForwardHealthRead {
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    return { status: "unreported" };
  }
  if (parsed === null || typeof parsed !== "object" || Array.isArray(parsed)) {
    return { status: "unreported" };
  }
  const answer = parsed as Record<string, unknown>;
  if (!Object.prototype.hasOwnProperty.call(answer, "forwardEvents")) {
    return { status: "unreported" };
  }
  const tail = answer.forwardEvents;
  if (tail === null || !Array.isArray(tail)) return { status: "unreadable" };
  return {
    status: "events",
    events: tail.flatMap((value): ForwardEvent[] => {
      if (value === null || typeof value !== "object") return [];
      const row = value as Record<string, unknown>;
      const rule = typeof row.rule === "string" ? row.rule : "";
      // A row whose closed-set values are unknown belongs to a future build. Dropping it is the only
      // answer that does not invent a health or a reason the device never observed.
      if (rule === "" || !inSet(EVENT_KINDS, row.event) || !inSet(HEALTHS, row.health)
        || !inSet(REASONS, row.reason_kind)) return [];
      const ts = typeof row.ts_ms === "number" && Number.isFinite(row.ts_ms) && row.ts_ms > 0
        ? row.ts_ms
        : null;
      const restarts = typeof row.restarts === "number" && Number.isFinite(row.restarts) && row.restarts >= 0
        ? row.restarts
        : 0;
      return [{
        event: row.event,
        tsMs: ts,
        rule,
        listen: typeof row.listen === "string" ? row.listen : "",
        health: row.health,
        restarts,
        reasonKind: row.reason_kind
      }];
    })
  };
}

/** The health tail, beside the row read. A refused second read is "unreported", never an error. */
export async function readForwardEvents(grant: Grant): Promise<ForwardHealthRead> {
  try {
    return parseForwardEvents(await callTool(grant, "state.get", {}));
  } catch {
    return { status: "unreported" };
  }
}

export type ForwardHealthChip = {
  /** A WORD, never a colour alone. */
  label: string;
  className: string;
  /** The observed reason and restart count, when the device reported them. */
  detail: string | null;
  restarts: number | null;
  observedAtMs: number | null;
};

const reasonWord = (reason: OneOf<typeof REASONS>): string => reason.replace(/_/g, " ");
const restartWord = (count: number): string => `${count} ${count === 1 ? "restart" : "restarts"}`;

/**
 * One rule's health chip, from its LATEST lifecycle event. The tail is chronological, so the last
 * row naming this rule is the newest observation. No row at all is a legacy/unsupervised rule —
 * B1 writes no lifecycle row for one — and is shown as "Not enabled", never as a guessed failure.
 */
export function healthChip(rule: ForwardRow, read: ForwardHealthRead): ForwardHealthChip {
  if (read.status === "unreadable") {
    return {
      label: "Health unreadable",
      className: "chip",
      detail: "The machine could not read its forward event log.",
      restarts: null,
      observedAtMs: null
    };
  }
  if (read.status === "unreported") {
    return {
      label: "Health not reported",
      className: "chip",
      detail: "This build does not report forward health.",
      restarts: null,
      observedAtMs: null
    };
  }
  let latest: ForwardEvent | null = null;
  for (const event of read.events) {
    if (event.rule === rule.name) latest = event;
  }
  if (latest === null) {
    return {
      label: "Not enabled",
      className: "chip",
      detail: "No health supervision is recorded for this rule.",
      restarts: null,
      observedAtMs: null
    };
  }
  const observedAtMs = latest.tsMs;
  const restarts = latest.restarts;
  const reason = reasonWord(latest.reasonKind);
  const base = { restarts, observedAtMs };
  // The four health words are the device's own. A restart is its own observed change, so it is read
  // BEFORE the health it carried: "Restarting" is the honest sentence for that row.
  if (latest.event === "forward.restarted" || (latest.health === "starting" && restarts > 0)) {
    return {
      ...base,
      label: "Restarting",
      className: "chip chip-warn",
      detail: `reason: ${reason} · ${restartWord(restarts)}`
    };
  }
  if (latest.health === "healthy") {
    return { ...base, label: "Healthy", className: "chip chip-ok", detail: null };
  }
  if (latest.health === "degraded") {
    return { ...base, label: "Degraded", className: "chip chip-warn", detail: `reason: ${reason}` };
  }
  if (latest.health === "failed") {
    // A failure is NAMED by the observed reason, never guessed from the free-text last_error. The
    // four names below are the ones an operator can act on; every other closed-set reason stays the
    // device's plain "Failed" with its reason word beside it.
    switch (latest.reasonKind) {
      case "timeout":
        return { ...base, label: "Probe timed out", className: "chip chip-bad", detail: "reason: timeout" };
      case "policy":
      case "auth":
      case "host_key":
        return { ...base, label: "Permission refused", className: "chip chip-bad", detail: `reason: ${reason}` };
      case "probe_tcp":
      case "probe_http":
        return { ...base, label: "Target validation failed", className: "chip chip-bad", detail: `reason: ${reason}` };
      default:
        return { ...base, label: "Failed", className: "chip chip-bad", detail: `reason: ${reason}` };
    }
  }
  return {
    ...base,
    label: "Starting",
    className: "chip chip-warn",
    detail: latest.reasonKind === "none" ? null : `reason: ${reason}`
  };
}

/**
 * When the last health observation happened, measured AGAINST THE SAME READ as every other age on
 * this page. `ts_ms` is the device's clock; a device ahead of the console is not an age.
 */
export function observedSentence(chip: ForwardHealthChip, readAtMs: number): string | null {
  if (chip.observedAtMs === null || readAtMs <= 0) return null;
  const span = readAtMs - chip.observedAtMs;
  if (span < 0) return "health observed (this machine's clock is ahead of the console's)";
  return `health observed ${spanText(span)} ago`;
}
