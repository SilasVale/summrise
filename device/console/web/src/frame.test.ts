import { afterEach, describe, expect, it, vi } from "vitest";
import type { ViewportFrame, ViewportState } from "./BrowserViewport";
import { acceptFrameMessage, objectUrlFromFrameData, openFrameStream } from "./frame";

class FakeSocket {
  static instances: FakeSocket[] = [];
  url: string;
  protocols: string | string[];
  onmessage: ((event: { data: string }) => void) | null = null;
  onerror: (() => void) | null = null;
  onclose: (() => void) | null = null;
  closed = false;

  constructor(url: string, protocols?: string | string[]) {
    this.url = url;
    this.protocols = protocols as string | string[];
    FakeSocket.instances.push(this);
  }
  close(): void { this.closed = true; }
  emit(value: unknown): void { this.onmessage?.({ data: JSON.stringify(value) }); }
}

afterEach(() => {
  vi.unstubAllGlobals();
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
    const close = openFrameStream("session/7f3a", {
      onFrame: (frame) => frames.push(frame),
      onState: (state) => states.push(state),
      onEmptyState: (empty) => empties.push(empty)
    }, "https://console.example");

    expect(FakeSocket.instances).toHaveLength(1);
    const socket = FakeSocket.instances[0];
    expect(socket.url).toBe("wss://console.example/ops/frames?target=session%2F7f3a&mode=live&codec=h264");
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
    close();
    expect(socket.closed).toBe(true);
  });

  it("is honest when there is no target at all: no socket and a not-wired state", () => {
    vi.stubGlobal("WebSocket", FakeSocket);
    const states: ViewportState[] = [];
    openFrameStream("", {
      onFrame: () => undefined,
      onState: (state) => states.push(state),
      onEmptyState: () => undefined
    }, "https://console.example");
    expect(FakeSocket.instances).toHaveLength(0);
    expect(states).toEqual(["not-wired"]);
  });
});
