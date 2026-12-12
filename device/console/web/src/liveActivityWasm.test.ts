import { afterEach, describe, expect, it, vi } from "vitest";
import type {
  DeviceEvent,
  DeviceReset,
  EventSourceLike,
  GoalClaim,
  HolderRef,
  LiveLine,
  StartedCall,
  TxnReceipt
} from "./liveActivity";
import {
  callSentence,
  deviceLine,
  openLiveActivity,
  runningAt
} from "./liveActivity";

/**
 * Dual-run equivalence for the live-activity merges: the pre-migration parsers, copied verbatim
 * below as oracles, against the wasm-backed candidate — the candidate through the same public
 * surface (`openLiveActivity` handlers, `deviceLine`, `callSentence`, `runningAt`) the page
 * actually uses, over the same frame tables.
 */

// ── Oracle: the pre-migration liveActivity.ts pure halves, verbatim ─────────────────────────

function callSentenceO(
  device: string,
  type: "call.finished" | "call.denied",
  tool: string,
  reason: string | undefined
): string {
  if (type === "call.finished") return `${tool} ran on ${device}`;
  return reason === undefined
    ? `${tool} was refused on ${device}`
    : `${tool} was refused on ${device} (${reason})`;
}

function deviceSentenceO(device: string, event: DeviceEvent): string {
  if (event.type === "session.opened" || event.type === "session.closed") {
    const id = event.payload.id;
    if (id !== undefined && id !== "") {
      const verb = event.type === "session.opened" ? "opened" : "closed";
      return `terminal ${id} ${verb} on ${device}`;
    }
  }
  if (event.type === "device.started") return `${device} started`;
  return `${event.type} on ${device}`;
}

function deviceLineO(device: string, event: DeviceEvent): LiveLine | null {
  if (event.type === "call.started") return null;
  const parsed = Date.parse(event.ts);
  const ts_ms = Number.isFinite(parsed) ? parsed : Date.now();
  if (event.type === "call.finished" || event.type === "call.denied") {
    const tool = event.payload.tool;
    if (tool === undefined) return null;
    const ok = event.payload.ok === true;
    return {
      ts_ms,
      kind: "mcp",
      status: ok ? 200 : 424,
      ok,
      ...(textOfO(event.payload.error_kind) !== undefined
        ? { error_kind: event.payload.error_kind! }
        : {}),
      ...(textOfO(event.payload.outcome) !== undefined ? { outcome: event.payload.outcome! } : {}),
      device_id: device,
      tool,
      ...(event.trace?.call !== undefined ? { trace: event.trace.call } : {}),
      ...(event.payload.row_kind !== undefined ? { row_kind: event.payload.row_kind } : {}),
      ...(event.payload.txn !== undefined ? { txn: event.payload.txn } : {}),
      ...(event.payload.purpose !== undefined ? { purpose: event.payload.purpose } : {}),
      ...(event.payload.goal !== undefined ? { goal: event.payload.goal } : {}),
      ...(event.payload.receipt !== undefined ? { receipt: event.payload.receipt } : {}),
      live: true,
      sentence: callSentenceO(device, event.type, tool, event.payload.reason)
    };
  }
  const sessionId = event.payload.id;
  return {
    ts_ms,
    kind: "session",
    status: 200,
    ok: true,
    device_id: device,
    ...(sessionId !== undefined && sessionId !== "" ? { session: sessionId } : {}),
    ...(event.payload.row_kind !== undefined ? { row_kind: event.payload.row_kind } : {}),
    live: true,
    sentence: deviceSentenceO(device, event)
  };
}

const RUNNING_CUT_O = 90_000;

function runningAtO(calls: readonly StartedCall[], now: number): StartedCall[] {
  return calls.filter((call) => now - call.at_ms <= RUNNING_CUT_O);
}

function asLineO(value: unknown): LiveLine | null {
  if (!value || typeof value !== "object") return null;
  const frame = value as Record<string, unknown>;
  const ts = typeof frame.ts_ms === "number" ? frame.ts_ms : null;
  const sentence = typeof frame.sentence === "string" ? frame.sentence : null;
  if (ts === null || !sentence) return null;
  const evidence = isRecordO(frame.evidence) ? frame.evidence : undefined;
  const rowKind = textOfO(frame.row_kind) ?? textOfO(evidence?.row_kind);
  const txn = textOfO(frame.txn) ?? textOfO(evidence?.txn);
  const purpose = textOfO(frame.purpose) ?? textOfO(evidence?.purpose);
  const goal =
    "goal" in frame
      ? goalOfO(frame.goal)
      : evidence !== undefined && hasOwnO(evidence, "goal")
        ? goalOfO(evidence.goal)
        : undefined;
  const receipt = receiptOfO(frame.receipt) ?? receiptOfO(evidence?.receipt);
  return {
    ts_ms: ts,
    kind: typeof frame.kind === "string" ? frame.kind : "mcp",
    status: typeof frame.status === "number" ? frame.status : 0,
    sentence,
    ...(typeof frame.device_id === "string" ? { device_id: frame.device_id } : {}),
    ...(typeof frame.session === "string" && frame.session !== ""
      ? { session: frame.session }
      : {}),
    ...(typeof frame.tool === "string" ? { tool: frame.tool } : {}),
    ...(typeof frame.detail === "string" ? { detail: frame.detail } : {}),
    ...(typeof frame.ok === "boolean" ? { ok: frame.ok } : {}),
    ...(textOfO(frame.error_kind) !== undefined ? { error_kind: textOfO(frame.error_kind)! } : {}),
    ...(textOfO(frame.outcome) !== undefined ? { outcome: textOfO(frame.outcome)! } : {}),
    ...(typeof frame.live === "boolean" ? { live: frame.live } : {}),
    ...(frame.caller === "console" || frame.caller === "client"
      ? { caller: frame.caller }
      : {}),
    ...(typeof frame.token_id === "string" && frame.token_id !== ""
      ? { token_id: frame.token_id }
      : {}),
    ...(typeof frame.ms === "number" ? { ms: frame.ms } : {}),
    ...(evidence !== undefined ? { evidence } : {}),
    ...(typeof frame.trace === "string" && frame.trace !== "" ? { trace: frame.trace } : {}),
    ...(typeof frame.machine_seq === "number" ? { machine_seq: frame.machine_seq } : {}),
    ...(rowKind !== undefined ? { row_kind: rowKind } : {}),
    ...(txn !== undefined ? { txn } : {}),
    ...(purpose !== undefined ? { purpose } : {}),
    ...(goal !== undefined ? { goal } : {}),
    ...(receipt !== undefined ? { receipt } : {})
  };
}

function isRecordO(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function hasOwnO(value: Record<string, unknown>, key: string): boolean {
  return Object.prototype.hasOwnProperty.call(value, key);
}

function textOfO(value: unknown): string | undefined {
  return typeof value === "string" && value !== "" ? value : undefined;
}

function goalOfO(value: unknown): GoalClaim | null | undefined {
  if (value === null) return null;
  if (typeof value === "string") return value === "" ? undefined : { text: value };
  if (!isRecordO(value)) return undefined;
  const text = textOfO(value.text);
  if (text === undefined) return undefined;
  return {
    text,
    ...(isRecordO(value.by) ? { by: value.by as HolderRef } : {}),
    ...(typeof value.at_ms === "number" ? { at_ms: value.at_ms } : {})
  };
}

function receiptOfO(value: unknown): TxnReceipt | undefined {
  return isRecordO(value) ? (value as TxnReceipt) : undefined;
}

function asStartedO(value: unknown, caller: unknown): StartedCall | null {
  if (!value || typeof value !== "object") return null;
  const frame = value as Record<string, unknown>;
  const id = typeof frame.id === "string" && frame.id !== "" ? frame.id : null;
  const tool = typeof frame.tool === "string" && frame.tool !== "" ? frame.tool : null;
  const at = typeof frame.at_ms === "number" && Number.isFinite(frame.at_ms) ? frame.at_ms : null;
  if (id === null || tool === null || at === null) return null;
  const audience =
    caller === "console" || caller === "client"
      ? caller
      : frame.caller === "console" || frame.caller === "client"
        ? frame.caller
        : undefined;
  const evidence = isRecordO(frame.evidence) ? frame.evidence : undefined;
  const txn = textOfO(frame.txn) ?? textOfO(evidence?.txn);
  return {
    id,
    tool,
    at_ms: at,
    ...(typeof frame.device_id === "string" ? { device_id: frame.device_id } : {}),
    ...(evidence !== undefined ? { evidence } : {}),
    ...(typeof frame.token_id === "string" && frame.token_id !== ""
      ? { token_id: frame.token_id }
      : {}),
    ...(txn !== undefined ? { txn } : {}),
    ...(audience ? { caller: audience } : {})
  };
}

function asDeviceEventO(
  frame: Record<string, unknown> | null
): { device: string; event: DeviceEvent } | null {
  const wrapper = frame?.device_event;
  if (!wrapper || typeof wrapper !== "object" || Array.isArray(wrapper)) return null;
  const relayed = wrapper as Record<string, unknown>;
  const device =
    typeof relayed.device === "string" && relayed.device !== "" ? relayed.device : null;
  const raw = relayed.event;
  if (device === null || !raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  const event = raw as Record<string, unknown>;
  const v = typeof event.v === "number" && Number.isFinite(event.v) ? event.v : null;
  const plane = event.plane === "control" || event.plane === "data" ? event.plane : null;
  const seq = typeof event.seq === "number" && Number.isFinite(event.seq) ? event.seq : null;
  const ts = typeof event.ts === "string" && event.ts !== "" ? event.ts : null;
  const type = typeof event.type === "string" && event.type !== "" ? event.type : null;
  if (v === null || plane === null || seq === null || ts === null || type === null) return null;
  const payload = asDevicePayloadO(event.payload);
  const outcome = type === "call.finished" || type === "call.denied";
  if (outcome && (payload.tool === undefined || payload.ok === undefined)) return null;
  const trace = asDeviceTraceO(event.trace);
  return {
    device,
    event: {
      v,
      plane,
      seq,
      ts,
      type,
      ...(event.subject !== undefined ? { subject: event.subject } : {}),
      ...(trace ? { trace } : {}),
      payload
    }
  };
}

function asDeviceTraceO(value: unknown): { call?: string } | null {
  if (!value || typeof value !== "object" || Array.isArray(value)) return null;
  const raw = value as Record<string, unknown>;
  return typeof raw.call === "string" && raw.call !== "" ? { call: raw.call } : null;
}

function asDevicePayloadO(value: unknown): DeviceEvent["payload"] {
  if (!isRecordO(value)) return {};
  const goal = hasOwnO(value, "goal") ? goalOfO(value.goal) : undefined;
  const receipt = receiptOfO(value.receipt);
  return {
    ...(typeof value.id === "string" ? { id: value.id } : {}),
    ...(typeof value.kind === "string" ? { kind: value.kind } : {}),
    ...(typeof value.tool === "string" && value.tool !== "" ? { tool: value.tool } : {}),
    ...(typeof value.ok === "boolean" ? { ok: value.ok } : {}),
    ...(textOfO(value.error_kind) !== undefined ? { error_kind: textOfO(value.error_kind)! } : {}),
    ...(textOfO(value.outcome) !== undefined ? { outcome: textOfO(value.outcome)! } : {}),
    ...(typeof value.reason === "string" && value.reason !== ""
      ? { reason: value.reason }
      : {}),
    ...(textOfO(value.row_kind) !== undefined ? { row_kind: textOfO(value.row_kind)! } : {}),
    ...(textOfO(value.txn) !== undefined ? { txn: textOfO(value.txn)! } : {}),
    ...(textOfO(value.purpose) !== undefined ? { purpose: textOfO(value.purpose)! } : {}),
    ...(goal !== undefined ? { goal: goal as never } : {}),
    ...(receipt !== undefined ? { receipt: receipt as never } : {}),
    ...(textOfO(value.door) !== undefined ? { door: textOfO(value.door)! } : {})
  };
}

function asResetO(frame: Record<string, unknown> | null): DeviceReset | null {
  if (!frame) return null;
  const device = typeof frame.device === "string" && frame.device !== "" ? frame.device : null;
  const snapshotSeq =
    typeof frame.snapshot_seq === "number" && Number.isFinite(frame.snapshot_seq)
      ? frame.snapshot_seq
      : null;
  const lost = frame.lost;
  if (
    device === null ||
    snapshotSeq === null ||
    !lost ||
    typeof lost !== "object" ||
    Array.isArray(lost)
  ) {
    return null;
  }
  const range = lost as Record<string, unknown>;
  const from = typeof range.from === "number" && Number.isFinite(range.from) ? range.from : null;
  const to = typeof range.to === "number" && Number.isFinite(range.to) ? range.to : null;
  if (from === null || to === null) return null;
  return { device, snapshot_seq: snapshotSeq, lost: { from, to } };
}

function finishedIdO(frame: Record<string, unknown> | null): string | null {
  const finished = frame?.finished;
  if (!finished || typeof finished !== "object") return null;
  const id = (finished as Record<string, unknown>).id;
  return typeof id === "string" && id !== "" ? id : null;
}

function droppedCountO(frame: Record<string, unknown> | null): number {
  const dropped = frame?.dropped;
  if (typeof dropped === "number" && Number.isFinite(dropped) && dropped > 0) {
    return Math.max(1, Math.floor(dropped));
  }
  return 1;
}

// ── Candidate drivers ────────────────────────────────────────────────────────────────────────

class FakeSource implements EventSourceLike {
  listeners = new Map<string, (event: MessageEvent) => void>();
  closed = false;
  onerror: ((event: Event) => void) | null = null;
  constructor(public url: string) {}
  addEventListener(type: string, listener: (event: MessageEvent) => void) {
    this.listeners.set(type, listener);
  }
  close() {
    this.closed = true;
  }
  emit(type: string, data: unknown) {
    this.listeners.get(type)?.({ data: JSON.stringify(data) } as MessageEvent);
  }
}

function harness() {
  const source = new FakeSource("/events");
  const handlers = {
    snapshot: vi.fn(),
    activity: vi.fn(),
    lagged: vi.fn(),
    error: vi.fn(),
    started: vi.fn(),
    finished: vi.fn(),
    device: vi.fn(),
    reset: vi.fn()
  };
  openLiveActivity(handlers, () => source);
  return { source, handlers };
}

/** The value both parsers see: what crossed the wire (JSON out, JSON in). */
function wire(value: unknown): unknown {
  return JSON.parse(JSON.stringify(value)) as unknown;
}

afterEach(() => {
  vi.restoreAllMocks();
});

describe("liveActivity wasm dual-run: lines", () => {
  const frames: unknown[] = [
    { ts_ms: 1, kind: "mcp", status: 200, ok: true, sentence: "Read a.txt" },
    {
      ts_ms: 5,
      sentence: "Ran it",
      kind: 7,
      status: "x",
      device_id: "",
      session: "",
      tool: "",
      detail: "d",
      ok: "yes",
      error_kind: "unknown_result",
      outcome: "",
      live: true,
      caller: "nobody",
      token_id: "",
      ms: 12,
      trace: "tr-1",
      machine_seq: 9,
      evidence: { session: "s1" }
    },
    {
      ts_ms: 6,
      sentence: "Lifted",
      evidence: {
        row_kind: "call",
        txn: "t-1",
        purpose: "p",
        goal: { text: "g", by: { kind: "you", token_id: "tok" }, at_ms: 3 },
        receipt: { txn: "t-1", state: "committed", observed: { calls: 2 } }
      }
    },
    { ts_ms: 7, sentence: "String goal", goal: "ship it", evidence: { goal: { text: "ignored" } } },
    { ts_ms: 8, sentence: "Cleared", goal: null },
    { ts_ms: 9, sentence: "Bad goal", goal: { text: "" } },
    { ts_ms: 10, sentence: "Bad goal two", evidence: { goal: 42 } },
    { ts_ms: 11, sentence: "Frame receipt wins", receipt: { state: "aborted" }, evidence: { receipt: { state: "committed" } } },
    { ts_ms: 12, sentence: "Verdict", caller: "client", token_id: "abc", session: "sess-1", tool: "runs.exec", error_kind: "unknown_result", outcome: "not confirmed" },
    { sentence: "no clock" },
    { ts_ms: "5", sentence: "clock not a number" },
    { ts_ms: 5 },
    { ts_ms: 5, sentence: "" },
    [1, 2, 3],
    "just a string",
    42,
    null
  ];

  it("activity lines match the oracle frame for frame", () => {
    const { source, handlers } = harness();
    for (const frame of frames) {
      source.emit("activity", frame);
    }
    const got = handlers.activity.mock.calls.map((call) => call[0]);
    const want = frames.map((frame) => asLineO(wire(frame))).filter((line) => line !== null);
    expect(got).toEqual(want);
  });

  it("snapshot lines and running calls match the oracle", () => {
    const { source, handlers } = harness();
    const lines = frames.slice(0, 9);
    const running = [
      { id: "c1", tool: "runs.exec", at_ms: 100, caller: "console", device_id: "abc", evidence: { session: "s1", txn: "t-1" }, token_id: "tok" },
      { id: "", tool: "x", at_ms: 1 },
      { id: "c2", tool: "files.read", at_ms: "soon" },
      { id: "c3", tool: "terminal.write", at_ms: 200, caller: "nobody" },
      "junk"
    ];
    source.emit("snapshot", { lines, running });
    const wantLines = lines.map((frame) => asLineO(wire(frame))).filter((line) => line !== null);
    const wantRunning = running
      .map((entry) => asStartedO(wire(entry), undefined))
      .filter((call) => call !== null);
    expect(handlers.snapshot).toHaveBeenCalledWith(wantLines, wantRunning);
  });

  it("started frames read the caller from the frame, then the entry", () => {
    const { source, handlers } = harness();
    source.emit("started", { started: { id: "c1", tool: "runs.exec", at_ms: 10, caller: "console" }, caller: "client" });
    source.emit("started", { started: { id: "c2", tool: "runs.exec", at_ms: 20, caller: "console" }, caller: "nobody" });
    source.emit("started", { started: { id: "c3", tool: "runs.exec", at_ms: 30 }, caller: "nobody" });
    source.emit("started", { started: { id: "c4", tool: "runs.exec" }, caller: "client" });
    const want = [
      { started: { id: "c1", tool: "runs.exec", at_ms: 10, caller: "console" }, caller: "client" },
      { started: { id: "c2", tool: "runs.exec", at_ms: 20, caller: "console" }, caller: "nobody" },
      { started: { id: "c3", tool: "runs.exec", at_ms: 30 }, caller: "nobody" },
      { started: { id: "c4", tool: "runs.exec" }, caller: "client" }
    ]
      .map((frame) => asStartedO(wire(frame.started), wire(frame.caller)))
      .filter((call) => call !== null);
    expect(handlers.started.mock.calls.map((call) => call[0])).toEqual(want);
  });
});

describe("liveActivity wasm dual-run: device events, resets, finished, lagged", () => {
  const base = { v: 1, plane: "control", seq: 42, ts: "2026-11-13T10:00:00.000Z" };
  const frames: unknown[] = [
    { device_event: { device: "abc", event: { ...base, type: "session.opened", subject: { session: "2" }, payload: { id: "2", kind: "pty" } } } },
    { device_event: { device: "abc", event: { ...base, type: "call.denied", trace: { call: "call-7" }, payload: { tool: "files.read", ok: false, reason: "denied", door: "mcp", row_kind: "call.denied" } } } },
    { device_event: { device: "abc", event: { ...base, type: "call.finished", trace: "call-9", payload: { tool: "runs.exec", ok: true, error_kind: "unknown_result", outcome: "not confirmed", goal: "ship", receipt: { state: "committed" } } } } },
    { device_event: { device: "abc", event: { ...base, type: "call.finished", payload: { tool: 42, ok: "yes" } } } },
    { device_event: { device: "abc", event: { ...base, type: "call.denied", payload: {} } } },
    { device_event: { device: "abc", event: { ...base, type: "session.closed", payload: null } } },
    { device_event: { device: "abc", event: { v: 1, plane: "sideways", seq: 42, ts: base.ts, type: "device.started", payload: {} } } },
    { device_event: { device: "abc", event: { plane: "data", seq: 42, ts: base.ts, type: "device.started", payload: {} } } },
    { device_event: { device: "", event: { ...base, type: "device.started", payload: {} } } },
    { device_event: { device: "abc" } },
    {},
    { device_event: { device: "abc", event: { ...base, type: "txn.committed", subject: null, payload: { txn: "t-1", purpose: "p", goal: null, receipt: { state: "committed" } } } } }
  ];

  it("relayed device events match the oracle envelope for envelope", () => {
    const { source, handlers } = harness();
    for (const frame of frames) {
      source.emit("device", frame);
    }
    const want = frames
      .map((frame) => asDeviceEventO(wire(frame) as Record<string, unknown>))
      .filter((parsed) => parsed !== null)
      .map((parsed) => [parsed.device, parsed.event]);
    expect(handlers.device.mock.calls).toEqual(want);
  });

  it("resets, finished ids and dropped counts match the oracle", () => {
    const { source, handlers } = harness();
    const resets: unknown[] = [
      { device: "abc", snapshot_seq: 1000, lost: { from: 41, to: 999 } },
      { device: "abc", snapshot_seq: 1000 },
      { device: "abc", lost: { from: 41, to: 999 } },
      { device: "abc", snapshot_seq: 1000, lost: { from: "41", to: 999 } },
      { device: "", snapshot_seq: 1, lost: { from: 1, to: 2 } },
      {}
    ];
    for (const frame of resets) source.emit("reset", frame);
    expect(handlers.reset.mock.calls.map((call) => call[0])).toEqual(
      resets.map((frame) => asResetO(wire(frame) as Record<string, unknown>)).filter((reset) => reset !== null)
    );

    const finished: unknown[] = [
      { finished: { id: "call-7" } },
      { finished: { id: "" } },
      { finished: "call-7" },
      {}
    ];
    for (const frame of finished) source.emit("finished", frame);
    expect(handlers.finished.mock.calls.map((call) => call[0])).toEqual(
      finished.map((frame) => finishedIdO(wire(frame) as Record<string, unknown>)).filter((id) => id !== null)
    );

    const lagged: unknown[] = [
      { dropped: 3 },
      { dropped: 2.9 },
      { dropped: 0.5 },
      { dropped: 0 },
      { dropped: -4 },
      { dropped: "3" },
      {}
    ];
    for (const frame of lagged) source.emit("lagged", frame);
    expect(handlers.lagged.mock.calls.map((call) => call[0])).toEqual(
      lagged.map((frame) => droppedCountO(wire(frame) as Record<string, unknown>))
    );
  });
});

describe("liveActivity wasm dual-run: device lines, sentences, running cut", () => {
  const events: DeviceEvent[] = [
    { v: 1, plane: "control", seq: 1, ts: "2026-11-13T10:00:00.000Z", type: "call.started", payload: { tool: "x", ok: true } },
    { v: 1, plane: "control", seq: 2, ts: "2026-11-13T10:00:01.000Z", type: "call.finished", trace: { call: "c-7" }, payload: { tool: "files.read", ok: true, row_kind: "call", txn: "t-1", purpose: "p" } },
    { v: 1, plane: "control", seq: 3, ts: "2026-11-13T10:00:02.000Z", type: "call.denied", payload: { tool: "files.read", ok: false, reason: "denied" } },
    { v: 1, plane: "control", seq: 4, ts: "2026-11-13T10:00:03.000Z", type: "call.denied", payload: { tool: "files.read", ok: false } },
    { v: 1, plane: "control", seq: 5, ts: "2026-11-13T10:00:04.000Z", type: "call.finished", payload: { tool: "runs.exec", ok: true, error_kind: "unknown_result", outcome: "not confirmed", goal: null, receipt: { state: "committed" } } },
    { v: 1, plane: "control", seq: 6, ts: "2026-11-13T10:00:05.000Z", type: "session.opened", payload: { id: "2", kind: "pty" } },
    { v: 1, plane: "control", seq: 7, ts: "2026-11-13T10:00:06.000Z", type: "session.closed", payload: {} },
    { v: 1, plane: "control", seq: 8, ts: "2026-11-13T10:00:07.000Z", type: "device.started", payload: {} },
    { v: 1, plane: "control", seq: 9, ts: "2026-11-13T10:00:08.000Z", type: "txn.committed", payload: { row_kind: "txn.committed" } }
  ];

  it("device lines match the oracle row for row", () => {
    for (const event of events) {
      expect(deviceLine("abc", event)).toEqual(deviceLineO("abc", event));
    }
  });

  it("an unreadable device clock falls back to this page's, once, in both", () => {
    vi.spyOn(Date, "now").mockReturnValue(123_456);
    const event: DeviceEvent = {
      v: 1,
      plane: "control",
      seq: 10,
      ts: "not a timestamp",
      type: "session.opened",
      payload: { id: "2" }
    };
    expect(deviceLine("abc", event)).toEqual(deviceLineO("abc", event));
    expect(deviceLine("abc", event)?.ts_ms).toBe(123_456);
  });

  it("call sentences match, with and without a reason", () => {
    const cases: Array<[string, "call.finished" | "call.denied", string, string | undefined]> = [
      ["abc", "call.finished", "files.read", undefined],
      ["abc", "call.finished", "files.read", "ignored"],
      ["abc", "call.denied", "files.read", undefined],
      ["abc", "call.denied", "files.read", "denied"],
      ["device-9", "call.denied", "runs.exec", ""]
    ];
    for (const [device, type, tool, reason] of cases) {
      expect(callSentence(device, type, tool, reason)).toBe(callSentenceO(device, type, tool, reason));
    }
  });

  it("the running cut is ninety seconds inclusive, NaN included", () => {
    const calls: StartedCall[] = [
      { id: "now", tool: "x", at_ms: 100_000 },
      { id: "edge", tool: "x", at_ms: 10_000 },
      { id: "old", tool: "x", at_ms: 9_999 },
      { id: "nan", tool: "x", at_ms: Number.NaN },
      { id: "future", tool: "x", at_ms: 200_000 }
    ];
    expect(runningAt(calls, 100_000)).toEqual(runningAtO(calls, 100_000));
    expect(runningAt(calls, Number.NaN)).toEqual(runningAtO(calls, Number.NaN));
  });
});
