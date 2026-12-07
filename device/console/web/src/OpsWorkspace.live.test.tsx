// O1-L3 RED: the live surface mounts on `local`, stays absent on the off class, and shows no frame
// until a real stream delivers one.
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { clearOpsStream, setOpsStream } from "./opsFlag";
import { OpsWorkspace } from "./OpsWorkspace";
import type { OpsTakeoverRequest } from "./opsTypes";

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
    expect(viewport.textContent).toContain("not wired");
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
    expect(FakeSocket.instances[0].url).toContain("target=cdp-1&mode=live&codec=h264");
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
