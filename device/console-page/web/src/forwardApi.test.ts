import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  forwardFailure,
  forwardRows,
  healthChip,
  listForwards,
  observedSentence,
  parseForwardEvents,
  readForwardEvents,
  type ForwardEvent,
  type ForwardHealthRead,
  type ForwardRow
} from "./forwardApi";
import { callTool, ToolError, type Grant } from "./terminal";

vi.mock("./terminal", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./terminal")>();
  return { ...actual, callTool: vi.fn() };
});

const mocked = vi.mocked(callTool);
const GRANT: Grant = { deviceId: "device-1", envelope: { token: "envelope" } };

beforeEach(() => {
  mocked.mockReset();
});

const json = (value: unknown) => JSON.stringify(value);

const ROW = {
  name: "office",
  listen: "127.0.0.1:19001",
  target: "10.0.0.5:22",
  via: "zss@10.0.0.5:22",
  listening: true,
  since_ms: 1_700_000_000_000,
  attempts: 2,
  connections: 5,
  last_error: null
};

const forwardRow = (overrides: Partial<ForwardRow> = {}): ForwardRow => ({ ...ROW, ...overrides });

const event = (overrides: Partial<ForwardEvent> = {}): ForwardEvent => ({
  event: "forward.healthy",
  tsMs: 1_700_000_000_000,
  rule: "office",
  listen: "127.0.0.1:19001",
  health: "healthy",
  restarts: 0,
  reasonKind: "none",
  ...overrides
});

const events = (...list: ForwardEvent[]): ForwardHealthRead => ({ status: "events", events: list });

/// One row as the device writes it on `state.get`'s `forwardEvents` tail
/// (`capabilities/forward_events.rs::ForwardEvent::to_value`): eight keys, snake_case.
const wireEvent = (overrides: Record<string, unknown> = {}) => ({
  event: "forward.healthy",
  ts_ms: 1_700_000_000_000,
  rule: "office",
  listen: "127.0.0.1:19001",
  health: "healthy",
  restarts: 0,
  reason_kind: "none",
  ...overrides
});

const tail = (value: unknown) => json({ forwardEvents: value });

describe("forwardRows — the two wire shapes", () => {
  it("reads the canonical bare array of flat rows", () => {
    expect(forwardRows(json([ROW]))).toEqual([ROW]);
  });

  it("tolerates an older build's {rules:[…]} wrapper", () => {
    expect(forwardRows(json({ rules: [ROW] }))).toEqual([ROW]);
  });

  it("keeps an empty list distinct from an unreadable answer", () => {
    expect(forwardRows("[]")).toEqual([]);
    expect(forwardRows('{"rules":[]}')).toEqual([]);
  });

  it.each([
    ["an empty object", "{}"],
    ["JSON null", "null"],
    ["a string", '"rules"'],
    ["a number", "42"],
    ["rules that are not an array", '{"rules":"none"}'],
    ["rules as an object", '{"rules":{}}'],
    ["text that is not JSON", "not json"]
  ])("returns null for %s", (_case, text) => {
    expect(forwardRows(text)).toBeNull();
  });

  it("drops rows without a name or without an object shape", () => {
    expect(forwardRows(json([null, 3, "x", {}, { name: "" }, { name: 7 }, ROW]))).toEqual([ROW]);
  });
});

describe("forwardRows — state read from the right level", () => {
  it("prefers the nested state's fields when the machine sends them", () => {
    const [parsed] = forwardRows(json([{
      name: "r",
      listen: "l:1",
      target: "t:2",
      via: "v:3",
      listening: false,
      since_ms: 1,
      attempts: 1,
      connections: 1,
      last_error: "flat",
      state: { listening: true, since_ms: 1234, attempts: 7, connections: 9, last_error: "nested" }
    }]))!;

    expect(parsed).toEqual({
      name: "r",
      listen: "l:1",
      target: "t:2",
      via: "v:3",
      listening: true,
      since_ms: 1234,
      attempts: 7,
      connections: 9,
      last_error: "nested"
    });
  });

  it("falls back to the flat field for a key the nested state does not carry", () => {
    const [parsed] = forwardRows(json([{
      name: "r",
      attempts: 4,
      connections: 6,
      state: { listening: true }
    }]))!;

    expect(parsed.attempts).toBe(4);
    expect(parsed.connections).toBe(6);
    expect(parsed.listening).toBe(true);
  });

  it("reads a flat row with no state at all", () => {
    const [parsed] = forwardRows(json([{ name: "r", listening: true, since_ms: 55, attempts: 1 }]))!;
    expect(parsed.listening).toBe(true);
    expect(parsed.since_ms).toBe(55);
    expect(parsed.attempts).toBe(1);
  });
});

describe("forwardRows — every field is read defensively", () => {
  const one = (raw: Record<string, unknown>): ForwardRow => forwardRows(json([raw]))![0];

  it("defaults a row's strings and numbers when the fields are absent", () => {
    expect(one({ name: "r" })).toEqual({
      name: "r",
      listen: "",
      target: "",
      via: "",
      listening: false,
      since_ms: null,
      attempts: 0,
      connections: 0,
      last_error: null
    });
  });

  it("stringifies address fields and turns null into an empty string", () => {
    const parsed = one({ name: "r", listen: null, target: 22, via: false });
    expect(parsed.listen).toBe("");
    expect(parsed.target).toBe("22");
    expect(parsed.via).toBe("false");
  });

  it.each([
    ["a positive stamp", 1_700_000_000_000, 1_700_000_000_000],
    ["a fractional stamp kept as sent", 1.5, 1.5],
    ["zero, meaning never listened", 0, null],
    ["a negative stamp", -5, null],
    ["a numeric string", "123", null],
    ["null", null, null]
  ])("reads since_ms as %s", (_case, since_ms, expected) => {
    expect(one({ name: "r", since_ms }).since_ms).toBe(expected);
  });

  it("counts only a finite number, coercing numeric strings", () => {
    expect(one({ name: "r", attempts: "3", connections: 4 })).toMatchObject({ attempts: 3, connections: 4 });
    expect(one({ name: "r", attempts: null, connections: "many" })).toMatchObject({ attempts: 0, connections: 0 });
  });

  it("treats listening as true only for the boolean true", () => {
    expect(one({ name: "r", listening: true }).listening).toBe(true);
    expect(one({ name: "r", listening: "true" }).listening).toBe(false);
    expect(one({ name: "r", listening: 1 }).listening).toBe(false);
  });

  it("keeps a last_error string and encodes any other non-null value", () => {
    expect(one({ name: "r", last_error: "refused" }).last_error).toBe("refused");
    expect(one({ name: "r", last_error: null }).last_error).toBeNull();
    expect(one({ name: "r", last_error: 42 }).last_error).toBe("42");
  });
});

describe("listForwards", () => {
  it("calls forward.list and dates the read after the answer", async () => {
    let clock = 100;
    vi.spyOn(Date, "now").mockImplementation(() => clock);
    mocked.mockImplementation(async () => {
      clock = 250;
      return json([ROW]);
    });

    const read = await listForwards(GRANT);

    expect(mocked.mock.calls).toEqual([[GRANT, "forward.list", {}]]);
    expect(read.rows).toEqual([ROW]);
    // 250, not 100: the timestamp is taken AFTER the device answered, not before the call.
    expect(read.readAtMs).toBe(250);
  });

  it("refuses an answer it cannot read instead of reporting no rules", async () => {
    mocked.mockResolvedValue("{}");

    await expect(listForwards(GRANT)).rejects.toThrow("the machine answered forward.list without a list");
  });

  it("propagates a transport failure", async () => {
    const failure = new ToolError("device offline", 503);
    mocked.mockRejectedValue(failure);

    await expect(listForwards(GRANT)).rejects.toBe(failure);
  });
});

describe("forwardFailure", () => {
  it.each([
    ["no answer at all", new ToolError("connection closed", 0), "The console could not reach the machine."],
    ["502", new ToolError("bad gateway", 502), "The console could not reach the machine (502)."],
    ["503", new ToolError("unavailable", 503), "The console could not reach the machine (503)."],
    ["504", new ToolError("timeout", 504), "The console could not reach the machine (504)."]
  ])("names the transport for %s", (_case, cause, sentence) => {
    expect(forwardFailure(cause)).toBe(sentence);
  });

  it("keeps the machine's own refusal sentence", () => {
    expect(forwardFailure(new ToolError("a rule named office already exists", 200, -32001, true))).toBe(
      "a rule named office already exists"
    );
    expect(forwardFailure(new ToolError("listen address is in use", 500))).toBe("listen address is in use");
  });

  it.each([
    ["an Error", new Error("boom"), "boom"],
    ["a string", "boom", "boom"],
    ["a number", 42, "42"]
  ])("passes %s through", (_case, cause, sentence) => {
    expect(forwardFailure(cause)).toBe(sentence);
  });
});

describe("parseForwardEvents — three answers, not two", () => {
  it("reads the eight promised keys of a known row", () => {
    const parsed = parseForwardEvents(tail([wireEvent()]));

    expect(parsed).toEqual({
      status: "events",
      events: [{
        event: "forward.healthy",
        tsMs: 1_700_000_000_000,
        rule: "office",
        listen: "127.0.0.1:19001",
        health: "healthy",
        restarts: 0,
        reasonKind: "none"
      }]
    });
  });

  it("keeps the tail's order", () => {
    const parsed = parseForwardEvents(tail([
      wireEvent({ ts_ms: 1 }),
      wireEvent({ ts_ms: 2, event: "forward.degraded", health: "degraded", reason_kind: "probe_tcp" })
    ]));
    expect(parsed.status).toBe("events");
    if (parsed.status !== "events") return;
    expect(parsed.events.map((row) => row.tsMs)).toEqual([1, 2]);
  });

  it.each([
    ["an answer with no forwardEvents field", "{}"],
    ["an answer for another field", '{"state":{}}'],
    ["text that is not JSON", "not json"],
    ["a JSON array", "[]"],
    ["JSON null", "null"],
    ["a JSON string", '"forwardEvents"'],
    ["a JSON number", "42"]
  ])("reports %s as unreported", (_case, text) => {
    expect(parseForwardEvents(text)).toEqual({ status: "unreported" });
  });

  it.each([
    ["null (the log could not be read)", null],
    ["an object", {}],
    ["a string", "events"],
    ["false", false]
  ])("reports forwardEvents: %s as unreadable", (_case, value) => {
    expect(parseForwardEvents(tail(value))).toEqual({ status: "unreadable" });
  });

  it("drops rows outside the machine's closed sets instead of guessing", () => {
    const parsed = parseForwardEvents(tail([
      wireEvent(),
      wireEvent({ event: "forward.future" }),
      wireEvent({ health: "unknown" }),
      wireEvent({ reason_kind: "guess" }),
      wireEvent({ rule: "" }),
      wireEvent({ rule: 7 }),
      null,
      "row"
    ]));

    expect(parsed.status).toBe("events");
    if (parsed.status !== "events") return;
    expect(parsed.events).toHaveLength(1);
  });

  it.each([
    ["a positive stamp", 1_700_000_000_000, 1_700_000_000_000],
    ["zero", 0, null],
    ["a negative stamp", -1, null],
    ["a numeric string", "1700000000000", null]
  ])("reads ts_ms as %s", (_case, ts_ms, expected) => {
    const parsed = parseForwardEvents(tail([wireEvent({ ts_ms })]));
    if (parsed.status !== "events") throw new Error("expected events");
    expect(parsed.events[0].tsMs).toBe(expected);
  });

  it.each([
    ["a count", 2, 2],
    ["zero", 0, 0],
    ["a negative count", -1, 0],
    ["a numeric string", "2", 0]
  ])("reads restarts as %s", (_case, restarts, expected) => {
    const parsed = parseForwardEvents(tail([wireEvent({ restarts })]));
    if (parsed.status !== "events") throw new Error("expected events");
    expect(parsed.events[0].restarts).toBe(expected);
  });

  it("refuses a non-finite stamp or count (a JSON number that overflowed)", () => {
    // Written as raw text on purpose: JSON.stringify(Infinity) is `null`, so a table row could not
    // tell an overflowed number from a missing one.
    const parsed = parseForwardEvents(
      '{"forwardEvents":[{"event":"forward.healthy","ts_ms":1e400,"rule":"office","listen":"l:1",' +
        '"health":"healthy","restarts":1e400,"reason_kind":"none"}]}'
    );
    if (parsed.status !== "events") throw new Error("expected events");
    expect(parsed.events[0].tsMs).toBeNull();
    expect(parsed.events[0].restarts).toBe(0);
  });

  it("defaults a non-string listen to an empty string", () => {
    const parsed = parseForwardEvents(tail([wireEvent({ listen: 19001 })]));
    if (parsed.status !== "events") throw new Error("expected events");
    expect(parsed.events[0].listen).toBe("");
  });
});

describe("readForwardEvents", () => {
  it("reads the tail beside the list with one state.get", async () => {
    mocked.mockResolvedValue(tail([wireEvent()]));

    const read = await readForwardEvents(GRANT);

    expect(mocked.mock.calls).toEqual([[GRANT, "state.get", {}]]);
    expect(read.status).toBe("events");
  });

  it("turns a refused second read into unreported, never an error", async () => {
    mocked.mockRejectedValue(new ToolError("device offline", 503));

    await expect(readForwardEvents(GRANT)).resolves.toEqual({ status: "unreported" });
  });

  it("turns an unreadable answer into unreported", async () => {
    mocked.mockResolvedValue("not json");

    await expect(readForwardEvents(GRANT)).resolves.toEqual({ status: "unreported" });
  });
});

describe("healthChip — one rule's latest observation, as a word", () => {
  it("says the health is unreadable when the log could not be read", () => {
    expect(healthChip(forwardRow(), { status: "unreadable" })).toEqual({
      label: "Health unreadable",
      className: "chip",
      detail: "The machine could not read its forward event log.",
      restarts: null,
      observedAtMs: null
    });
  });

  it("says the health is not reported when the build has no field", () => {
    expect(healthChip(forwardRow(), { status: "unreported" })).toEqual({
      label: "Health not reported",
      className: "chip",
      detail: "This build does not report forward health.",
      restarts: null,
      observedAtMs: null
    });
  });

  it("calls a rule with no lifecycle row Not enabled, never a guessed failure", () => {
    expect(healthChip(forwardRow(), events(event({ rule: "other" })))).toEqual({
      label: "Not enabled",
      className: "chip",
      detail: "No health supervision is recorded for this rule.",
      restarts: null,
      observedAtMs: null
    });
  });

  it("reads the LATEST row for the rule", () => {
    const chip = healthChip(forwardRow(), events(
      event({ health: "healthy", event: "forward.healthy" }),
      event({ health: "degraded", event: "forward.degraded", reasonKind: "probe_http", tsMs: 9 })
    ));
    expect(chip.label).toBe("Degraded");
    expect(chip.observedAtMs).toBe(9);
  });

  it("draws a healthy rule with no detail", () => {
    expect(healthChip(forwardRow(), events(event()))).toEqual({
      label: "Healthy",
      className: "chip chip-ok",
      detail: null,
      restarts: 0,
      observedAtMs: 1_700_000_000_000
    });
  });

  it("names the observed reason on a degraded rule", () => {
    const chip = healthChip(forwardRow(), events(
      event({ health: "degraded", event: "forward.degraded", reasonKind: "probe_tcp" })
    ));
    expect(chip).toMatchObject({ label: "Degraded", className: "chip chip-warn", detail: "reason: probe tcp" });
  });

  it.each([
    ["timeout", "Probe timed out", "reason: timeout"],
    ["policy", "Permission refused", "reason: policy"],
    ["auth", "Permission refused", "reason: auth"],
    ["host_key", "Permission refused", "reason: host key"],
    ["probe_tcp", "Target validation failed", "reason: probe tcp"],
    ["probe_http", "Target validation failed", "reason: probe http"],
    ["bind", "Failed", "reason: bind"],
    ["none", "Failed", "reason: none"]
  ])("names a failed rule's %s reason", (reasonKind, label, detail) => {
    const chip = healthChip(forwardRow(), events(
      event({ health: "failed", event: "forward.failed", reasonKind: reasonKind as ForwardEvent["reasonKind"] })
    ));
    expect(chip).toMatchObject({ label, className: "chip chip-bad", detail });
  });

  it("reads a restart before the health it carried", () => {
    const chip = healthChip(forwardRow(), events(
      event({ event: "forward.restarted", health: "starting", restarts: 3, reasonKind: "bind" })
    ));
    expect(chip).toMatchObject({
      label: "Restarting",
      className: "chip chip-warn",
      detail: "reason: bind · 3 restarts"
    });
  });

  it("calls a starting rule with restarts Restarting, and one without Starting", () => {
    expect(healthChip(forwardRow(), events(
      event({ health: "starting", event: "forward.started", restarts: 2, reasonKind: "none" })
    )).label).toBe("Restarting");
    expect(healthChip(forwardRow(), events(
      event({ health: "starting", event: "forward.started", restarts: 0, reasonKind: "none" })
    ))).toMatchObject({ label: "Starting", detail: null });
    expect(healthChip(forwardRow(), events(
      event({ health: "starting", event: "forward.started", restarts: 0, reasonKind: "timeout" })
    )).detail).toBe("reason: timeout");
  });

  it("writes one restart in the singular", () => {
    const chip = healthChip(forwardRow(), events(
      event({ event: "forward.restarted", health: "starting", restarts: 1 })
    ));
    expect(chip.detail).toBe("reason: none · 1 restart");
  });

  it("matches a rule by its name", () => {
    expect(healthChip(forwardRow({ name: "office" }), events(event({ rule: "office" }))).label).toBe("Healthy");
    expect(healthChip(forwardRow({ name: "office" }), events(event({ rule: "Office" }))).label).toBe("Not enabled");
  });
});

describe("observedSentence", () => {
  const chipAt = (tsMs: number | null) => healthChip(
    forwardRow(),
    tsMs === null ? { status: "unreported" } : events(event({ tsMs }))
  );

  it("measures the age against the same read as the rows", () => {
    expect(observedSentence(chipAt(1_000_000), 1_090_000)).toBe("health observed 1m 30s ago");
  });

  it("has no sentence when the observation time is unknown", () => {
    expect(observedSentence(chipAt(null), 1_090_000)).toBeNull();
  });

  it("has no sentence without a read time", () => {
    expect(observedSentence(chipAt(1_000_000), 0)).toBeNull();
  });

  it("does not print a negative age when this machine's clock is ahead", () => {
    expect(observedSentence(chipAt(2_000_000), 1_000_000)).toBe(
      "health observed (this machine's clock is ahead of the console's)"
    );
  });
});
