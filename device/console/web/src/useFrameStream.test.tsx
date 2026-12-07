// The hook is the only place the picker's wire messages can be sent: requestTargets must put
// `{"list_targets":true}` on the socket and switchTarget must put `{"target":...}`. A view that
// silently keeps its old target would look the same in the DOM, so this asserts the wire.
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render } from "@testing-library/react";
import { useFrameStream } from "./useFrameStream";

class FakeSocket {
  static instances: FakeSocket[] = [];
  url: string;
  protocols: string | string[];
  onopen: (() => void) | null = null;
  onmessage: ((event: { data: string }) => void) | null = null;
  onerror: (() => void) | null = null;
  onclose: (() => void) | null = null;
  sent: string[] = [];

  constructor(url: string, protocols?: string | string[]) {
    this.url = url;
    this.protocols = protocols as string | string[];
    FakeSocket.instances.push(this);
  }
  send(data: string): void { this.sent.push(data); }
  close(): void { /* the stream's own close */ }
  emit(value: unknown): void { this.onmessage?.({ data: JSON.stringify(value) }); }
}

function Harness({ target = "cdp-1" }: { target?: string }) {
  const stream = useFrameStream(target, true);
  return (
    <div>
      <span data-testid="state">{stream.state}</span>
      <span data-testid="targets">{stream.targets.map((item) => item.id).join(",")}</span>
      <span data-testid="current">{stream.currentTarget ?? ""}</span>
      <span data-testid="error">{stream.error?.code ?? ""}</span>
      <button type="button" onClick={() => stream.requestTargets()}>list</button>
      <button type="button" onClick={() => stream.switchTarget("cdp-2")}>switch</button>
    </div>
  );
}

afterEach(() => {
  vi.unstubAllGlobals();
  FakeSocket.instances = [];
});

describe("useFrameStream: the picker's wire messages and view fields", () => {
  it("requestTargets sends list_targets; switchTarget sends {target}", () => {
    vi.stubGlobal("WebSocket", FakeSocket);
    render(<Harness />);
    expect(FakeSocket.instances).toHaveLength(1);
    const socket = FakeSocket.instances[0];
    act(() => socket.onopen?.());
    fireEvent.click(document.querySelector("button:nth-of-type(1)") as HTMLButtonElement);
    fireEvent.click(document.querySelector("button:nth-of-type(2)") as HTMLButtonElement);
    expect(socket.sent.map((raw) => JSON.parse(raw))).toEqual([
      { list_targets: true }, // sent once on open
      { list_targets: true }, // the explicit refresh
      { target: "cdp-2" }
    ]);
  });

  it("carries the target list, the bound target and the refusal reason into the view", () => {
    vi.stubGlobal("WebSocket", FakeSocket);
    render(<Harness />);
    const socket = FakeSocket.instances[0];
    act(() => socket.emit({
      targets: {
        available: [{ id: "cdp-1", title: "One" }, { id: "cdp-2", title: "Two" }],
        current: "cdp-1"
      }
    }));
    expect(document.querySelector('[data-testid="targets"]')?.textContent).toBe("cdp-1,cdp-2");
    expect(document.querySelector('[data-testid="current"]')?.textContent).toBe("cdp-1");

    act(() => socket.emit({ control: "target", applied: true, target: "cdp-2", gen: 9 }));
    expect(document.querySelector('[data-testid="current"]')?.textContent).toBe("cdp-2");

    act(() => socket.emit({ error: "target_not_allowed" }));
    expect(document.querySelector('[data-testid="error"]')?.textContent).toBe("target_not_allowed");
    expect(document.querySelector('[data-testid="state"]')?.textContent).toBe("failed");
  });
});
