import { afterEach, describe, expect, it, vi } from "vitest";
import type { ViewportFrame, ViewportState } from "./BrowserViewport";
import {
  acceptFrameMessage, objectUrlFromFrameData, openFrameStream, parseTargetsMessage,
  reconnectDelay, type FrameStreamError, type FrameTargetControl, type FrameTargets
} from "./frame";

class FakeSocket {
  static instances: FakeSocket[] = [];
  url: string;
  protocols: string | string[];
  onopen: (() => void) | null = null;
  onmessage: ((event: { data: string }) => void) | null = null;
  onerror: (() => void) | null = null;
  onclose: (() => void) | null = null;
  closed = false;
  sent: string[] = [];

  constructor(url: string, protocols?: string | string[]) {
    this.url = url;
    this.protocols = protocols as string | string[];
    FakeSocket.instances.push(this);
  }
  send(data: string): void { this.sent.push(data); }
  close(): void { this.closed = true; }
  emit(value: unknown): void { this.onmessage?.({ data: JSON.stringify(value) }); }
  drop(): void { this.onclose?.(); }
}

afterEach(() => {
  vi.unstubAllGlobals();
  vi.useRealTimers();
  FakeSocket.instances = [];
});

describe("T1 frames -> T2 adapter, with the generation guard actually called", () => {
  it("accepts a current generation and drops a late frame from an older generation", () => {
    const current = acceptFrameMessage(
      { frame: { frame_id: "dev:1:42", ts: 1_700_000_000_000, gen: 7, w: 1920, h: 1080, codec: "h264", bytes: 8 } },
      7
    );
    expect(current?.frame_id).toBe("dev:1:42");
    const late = acceptFrameMessage(
      { frame: { frame_id: "dev:1:41", ts: 1_699_999_999_000, gen: 6, w: 1920, h: 1080, codec: "h264", bytes: 8 } },
      7
    );
    expect(late).toBeNull();
    expect(acceptFrameMessage({ frame: { frame_id: "x" } }, 7)).toBeNull();
  });

  it("only turns real jpeg wire bytes into an image src", () => {
    vi.stubGlobal("URL", { ...URL, createObjectURL: vi.fn(() => "blob:real-jpeg"), revokeObjectURL: vi.fn() });
    const jpegFrame: ViewportFrame = { frame_id: "j1", ts: 1, w: 4, h: 3, codec: "jpeg" };
    expect(objectUrlFromFrameData(jpegFrame, "YWJj")).toBe("blob:real-jpeg");
    expect(objectUrlFromFrameData({ ...jpegFrame, codec: "h264" }, "YWJj")).toBeUndefined();
    expect(objectUrlFromFrameData(jpegFrame, "")).toBeUndefined();
    expect(objectUrlFromFrameData(jpegFrame, undefined)).toBeUndefined();
  });

  it("drives a real WS seam: one accepted frame, one dropped late frame, honest E6, one close", () => {
    vi.stubGlobal("WebSocket", FakeSocket);
    vi.stubGlobal("URL", { ...URL, createObjectURL: vi.fn(() => "blob:real-jpeg"), revokeObjectURL: vi.fn() });
    const frames: ViewportFrame[] = [];
    const states: ViewportState[] = [];
    const empties: { code?: string }[] = [];
    const stream = openFrameStream("session/7f3a", {
      onFrame: (frame) => frames.push(frame),
      onState: (state) => states.push(state),
      onEmptyState: (empty) => empties.push(empty)
    }, { origin: "https://console.example" });

    expect(FakeSocket.instances).toHaveLength(1);
    const socket = FakeSocket.instances[0];
    expect(socket.url).toBe("wss://console.example/ops/frames?target=session%2F7f3a&mode=live&codec=jpeg");
    expect(socket.protocols).toBe("ops.frames.v1");

    const wire = (frame_id: string, gen: number) => ({
      frame: { frame_id, ts: 1_700_000_000_000, seq: gen, gen, w: 640, h: 360, codec: "jpeg", bytes: 3, data: "YWJj" },
      transport: "ws-jpeg"
    });
    socket.emit({ hello: { route: "/ops/frames", protocol: "ops.frames.v1" } });
    socket.emit(wire("dev:1:7", 7));
    socket.emit(wire("dev:1:6", 6)); // late generation must never paint
    expect(frames.map((frame) => frame.frame_id)).toEqual(["dev:1:7"]);
    expect(frames[0].src).toBe("blob:real-jpeg");
    expect(states).toContain("live");

    socket.emit({ empty_state: { code: "E6-no-managed-chrome", key: "E6", detail: "No managed Chrome pack" } });
    expect(empties[0].code).toBe("E6-no-managed-chrome");
    expect(states).toContain("no-pack");
    stream.close();
    expect(socket.closed).toBe(true);
  });

  it("is honest when there is no target at all: no socket and a not-wired state", () => {
    vi.stubGlobal("WebSocket", FakeSocket);
    const states: ViewportState[] = [];
    openFrameStream("", {
      onFrame: () => undefined,
      onState: (state) => states.push(state),
      onEmptyState: () => undefined
    }, { origin: "https://console.example" });
    expect(FakeSocket.instances).toHaveLength(0);
    expect(states).toEqual(["not-wired"]);
  });
});

describe("target list, refusals and target ack on the frames socket", () => {
  const open = (callbacks: Parameters<typeof openFrameStream>[1]) => {
    vi.stubGlobal("WebSocket", FakeSocket);
    return openFrameStream("cdp-1", callbacks, { origin: "https://console.example", random: () => 0 });
  };

  it("sends list_targets and delivers the parsed target list (ids only when redacted)", () => {
    const lists: FrameTargets[] = [];
    const stream = open({
      onFrame: () => undefined, onState: () => undefined, onEmptyState: () => undefined,
      onTargets: (targets) => lists.push(targets)
    });
    const socket = FakeSocket.instances[0];
    stream.requestTargets(); // not open yet: remembered, sent on open
    expect(socket.sent).toEqual([]);
    socket.onopen?.();
    expect(socket.sent.map((raw) => JSON.parse(raw))).toEqual([{ list_targets: true }]);

    socket.emit({ targets: { available: [{ id: "cdp-1", title: "Example", url: "https://example.test/" }, { id: "cdp-2" }], current: "cdp-1" } });
    expect(lists).toEqual([{ available: [{ id: "cdp-1", title: "Example", url: "https://example.test/" }, { id: "cdp-2" }], current: "cdp-1" }]);
    expect(lists[0].available[1]).toEqual({ id: "cdp-2" });
    expect(parseTargetsMessage({ error: "device_unreachable" })).toEqual({ available: [], error: "device_unreachable" });
  });

  it("demotes an error envelope to stalled with a reason, and a terminal refusal to failed", () => {
    const states: ViewportState[] = [];
    const errors: FrameStreamError[] = [];
    open({
      onFrame: () => undefined, onState: (state) => states.push(state),
      onEmptyState: () => undefined, onError: (error) => errors.push(error)
    });
    const socket = FakeSocket.instances[0];
    socket.emit({ error: "device_unreachable" });
    expect(errors).toEqual([{ code: "device_unreachable" }]);
    expect(states).toContain("stalled");
    expect(states).not.toContain("live");

    socket.emit({ error: "target_not_allowed" });
    expect(errors[errors.length - 1]).toEqual({ code: "target_not_allowed" });
    expect(states[states.length - 1]).toBe("failed");
  });

  it("resets the generation guard on a target ack: the new target's frame paints, a pre-ack one does not", () => {
    const frames: ViewportFrame[] = [];
    const controls: FrameTargetControl[] = [];
    open({
      onFrame: (frame) => frames.push(frame), onState: () => undefined,
      onEmptyState: () => undefined, onControl: (control) => controls.push(control)
    });
    const socket = FakeSocket.instances[0];
    const wire = (frame_id: string, gen: number) => ({
      frame: { frame_id, ts: 1_700_000_000_000, gen, w: 640, h: 360, codec: "h264", bytes: 3 }
    });
    socket.emit(wire("old:7", 7));
    socket.emit(wire("old:6", 6)); // older than the current generation: dropped
    socket.emit({ control: "target", applied: true, target: "cdp-2", gen: 43 });
    socket.emit(wire("new:3", 3)); // would be dropped without the reset (3 !== 7)
    expect(frames.map((frame) => frame.frame_id)).toEqual(["old:7", "new:3"]);
    expect(controls).toEqual([{ applied: true, target: "cdp-2", gen: 43 }]);
  });

  it("reconnects with capped exponential backoff and close cancels the retry", () => {
    vi.useFakeTimers();
    const states: ViewportState[] = [];
    const stream = open({
      onFrame: () => undefined, onState: (state) => states.push(state), onEmptyState: () => undefined
    });
    expect(reconnectDelay(0, () => 0)).toBe(500);
    expect(reconnectDelay(1, () => 0)).toBe(1000);
    expect(reconnectDelay(4, () => 0)).toBe(8000);
    expect(reconnectDelay(9, () => 0)).toBe(8000); // the cap holds

    FakeSocket.instances[0].drop();
    expect(states).toContain("reconnecting");
    expect(FakeSocket.instances).toHaveLength(1);
    vi.advanceTimersByTime(499);
    expect(FakeSocket.instances).toHaveLength(1);
    vi.advanceTimersByTime(1);
    expect(FakeSocket.instances).toHaveLength(2);
    expect(FakeSocket.instances[1].url).toBe(FakeSocket.instances[0].url);

    FakeSocket.instances[1].drop(); // next delay is 1000 ms
    vi.advanceTimersByTime(999);
    expect(FakeSocket.instances).toHaveLength(2);
    vi.advanceTimersByTime(1);
    expect(FakeSocket.instances).toHaveLength(3);

    stream.close();
    FakeSocket.instances[2].drop();
    vi.advanceTimersByTime(60_000);
    expect(FakeSocket.instances).toHaveLength(3); // a deliberate close never reconnects
  });

  it("supports a list-only unbound socket when the caller asks for one", () => {
    vi.stubGlobal("WebSocket", FakeSocket);
    const stream = openFrameStream(undefined, {
      onFrame: () => undefined, onState: () => undefined, onEmptyState: () => undefined
    }, { origin: "https://console.example", allowUnbound: true });
    expect(FakeSocket.instances[0].url).toBe("wss://console.example/ops/frames?mode=live&codec=jpeg");
    stream.requestTargets();
    FakeSocket.instances[0].onopen?.();
    expect(FakeSocket.instances[0].sent.map((raw) => JSON.parse(raw))).toEqual([{ list_targets: true }]);
  });

  it("rebinds the switched target on reconnect instead of reverting to the first", () => {
    vi.useFakeTimers();
    const stream = open({
      onFrame: () => undefined, onState: () => undefined, onEmptyState: () => undefined
    });
    const socket = FakeSocket.instances[0];
    expect(socket.url).toContain("target=cdp-1");
    socket.emit({ control: "target", applied: true, target: "cdp-2", gen: 43 });
    socket.drop();
    vi.advanceTimersByTime(500);
    expect(FakeSocket.instances).toHaveLength(2);
    expect(FakeSocket.instances[1].url).toContain("target=cdp-2");
    stream.close();
  });

  it("does not reset the retry backoff on an error message", () => {
    vi.useFakeTimers();
    const stream = open({
      onFrame: () => undefined, onState: () => undefined, onEmptyState: () => undefined
    });
    FakeSocket.instances[0].drop(); // first retry: 500 ms
    vi.advanceTimersByTime(500);
    expect(FakeSocket.instances).toHaveLength(2);
    const retried = FakeSocket.instances[1];
    retried.emit({ error: "device_unreachable" }); // an error is not proof the link works
    retried.drop();
    vi.advanceTimersByTime(999);
    expect(FakeSocket.instances).toHaveLength(2); // second retry is 1000 ms, not 500
    vi.advanceTimersByTime(1);
    expect(FakeSocket.instances).toHaveLength(3);
    stream.close();
  });
});
