// O1-L3 RED: the live surface mounts on `local`, stays absent on the off class, and shows no frame
// until a real stream delivers one.
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { TEN_CARDS } from "./opsFixture";
import { clearOpsStream, setOpsStream } from "./opsFlag";
import { OpsWorkspace } from "./OpsWorkspace";
import type { OpsTakeoverRequest } from "./opsTypes";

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
}

const answer = {
  receipt: {
    kind: "ops_takeover", trace: "ops-takeover-live", ts_ms: 2_000, status: 200,
    device_id: "dev-a", audited: true,
    recorded: { kind: "ops_takeover", trace: "ops-takeover-live" }
  },
  viewer: "op", lease_ms: 30_000, ownership: "requested", device_ack: "pending"
};

afterEach(() => {
  clearOpsStream();
  vi.unstubAllGlobals();
  FakeSocket.instances = [];
});

describe("flag-gated live ops workspace", () => {
  it("mounts the viewport and the confirm takeover on local", () => {
    setOpsStream("local");
    const api = vi.fn().mockResolvedValue(answer);
    const { container } = render(<OpsWorkspace machine="m" deviceId="dev-a" wired takeoverApi={api} />);
    expect(container.querySelector("[data-viewport-state]")).not.toBeNull();
    expect(screen.getByRole("button", { name: "Take over browser" })).toBeTruthy();
    expect(container.querySelector("img")).toBeNull();
  });

  it.each([undefined, "", "off", "OFF", "shadow", "relay", "bogus"])(
    "mounts no ops UI for flag %s", (value) => {
      if (value === undefined) clearOpsStream(); else setOpsStream(value);
      const api = vi.fn();
      const { container } = render(<OpsWorkspace machine="m" wired takeoverApi={api} />);
      expect(container.querySelector("[data-viewport-state]")).toBeNull();
      expect(container.querySelector(".ops-takeover-confirm")).toBeNull();
      expect(screen.queryByRole("button", { name: "Take over browser" })).toBeNull();
      expect(api).not.toHaveBeenCalled();
    }
  );

  it("never paints a frame before a real stream supplies one", () => {
    setOpsStream("local");
    const { container } = render(<OpsWorkspace machine="m" wired />);
    const viewport = container.querySelector("[data-viewport-state]") as HTMLElement;
    expect(viewport.getAttribute("data-viewport-state")).not.toBe("live");
    expect(container.querySelector("img")).toBeNull();
    expect(viewport.textContent).toContain("No live view in this build");
  });

  it("opens the configured frame target and paints only a real jpeg frame", () => {
    setOpsStream("local");
    vi.stubGlobal("WebSocket", FakeSocket);
    vi.stubGlobal("URL", {
      ...URL,
      createObjectURL: vi.fn(() => "blob:real-jpeg"),
      revokeObjectURL: vi.fn()
    });
    const { container } = render(<OpsWorkspace machine="m" wired frameTarget="cdp-1" />);

    expect(FakeSocket.instances).toHaveLength(1);
    expect(FakeSocket.instances[0].url).toContain("target=cdp-1&mode=live&codec=jpeg");
    const viewport = container.querySelector("[data-viewport-state]") as HTMLElement;
    expect(viewport.getAttribute("data-viewport-state")).toBe("connecting");
    expect(container.querySelector("img")).toBeNull();

    act(() => FakeSocket.instances[0].emit({
      frame: {
        frame_id: "dev:1:9", ts: 1_700_000_000_000, seq: 9, gen: 9,
        w: 640, h: 360, codec: "jpeg", bytes: 3, data: "YWJj"
      },
      transport: "ws-jpeg"
    }));

    const painted = container.querySelector("img") as HTMLImageElement;
    expect(viewport.getAttribute("data-viewport-state")).toBe("live");
    expect(painted.getAttribute("src")).toBe("blob:real-jpeg");
  });

  it("a selected session never becomes the frame target", () => {
    setOpsStream("local");
    vi.stubGlobal("WebSocket", FakeSocket);
    const { container } = render(<OpsWorkspace machine="m" wired frameTarget="cdp-1" events={TEN_CARDS} />);
    expect(FakeSocket.instances).toHaveLength(1);
    expect(FakeSocket.instances[0].url).toContain("target=cdp-1");
    expect(FakeSocket.instances[0].url).not.toContain("session-7f3a");

    fireEvent.click(container.querySelector('[data-ui-card="browser"] .ops-card-toggle') as HTMLElement);
    // Selecting an event names a log stream; it must not retarget the frame stream.
    expect(FakeSocket.instances).toHaveLength(1);
    expect(FakeSocket.instances.every((socket) => !socket.url.includes("session-7f3a"))).toBe(true);
  });

  it("picker lists targets and choosing one switches in band on the same socket", () => {
    setOpsStream("local");
    vi.stubGlobal("WebSocket", FakeSocket);
    const { container } = render(<OpsWorkspace machine="m" deviceId="dev-a" wired frameTarget="cdp-1" />);
    const socket = FakeSocket.instances[0];
    act(() => socket.onopen?.());
    act(() => socket.emit({
      targets: {
        available: [{ id: "cdp-1", title: "One" }, { id: "cdp-2", title: "Two" }],
        current: "cdp-1"
      }
    }));
    const picker = container.querySelector("[data-target-picker]") as HTMLElement;
    expect(picker).not.toBeNull();
    expect(picker.getAttribute("data-device-id")).toBe("dev-a");
    const select = picker.querySelector("select") as HTMLSelectElement;
    expect(Array.from(select.options).map((option) => option.value)).toEqual(["cdp-1", "cdp-2"]);

    fireEvent.change(select, { target: { value: "cdp-2" } });
    // One socket: the switch rides the open connection instead of reopening with a new target,
    // so the server's takeover gate and 1/s switch limit still apply.
    expect(FakeSocket.instances).toHaveLength(1);
    expect(socket.closed).toBe(false);
    expect(socket.sent.map((raw) => JSON.parse(raw))).toContainEqual({ target: "cdp-2" });
  });

  it("no target and no picker -> honest not-wired", () => {
    setOpsStream("local");
    vi.stubGlobal("WebSocket", FakeSocket);
    const { container } = render(<OpsWorkspace machine="m" wired />);
    expect(FakeSocket.instances).toHaveLength(0);
    expect(container.querySelector("[data-viewport-state]")?.getAttribute("data-viewport-state"))
      .toBe("not-wired");
    expect(container.querySelector("[data-target-picker]")).toBeNull();
  });

  it("shows only a real receipt from the injected API after two deliberate steps", async () => {
    setOpsStream("local");
    const api = vi.fn().mockResolvedValue(answer);
    const { container } = render(<OpsWorkspace machine="m" deviceId="dev-a" wired takeoverApi={api} />);
    fireEvent.click(screen.getByRole("button", { name: "Take over browser" }));
    expect(api).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("checkbox", { name: /confirm/i }));
    fireEvent.click(screen.getByRole("button", { name: "Confirm takeover" }));
    expect(api).toHaveBeenCalledWith(expect.objectContaining({ target: "dev-a", lease_ms: 30_000 } as Partial<OpsTakeoverRequest>));
    await waitFor(() => expect(screen.getByText(/ops-takeover-live/)).toBeTruthy());
    expect(container.querySelector('[data-controlled="true"]')).toBeNull();
  });
});
