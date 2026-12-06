// O1-L4 live-path contract: the mounted live workspace must send the takeover POST the backend can
// actually accept. The other takeover tests inject a mock API and therefore never see the wire body;
// this one stubs `fetch` and asserts what leaves the page: target = the chosen device, confirm true,
// and the lease the UI already shows ("Lease 30_000 ms"). L2's `ops/takeover.rs` answers 403
// `invalid_takeover` when lease_ms is missing, so a body without it is a takeover that always fails.
import { afterEach, describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { clearOpsStream, setOpsStream } from "./opsFlag";
import { OpsWorkspaceLive } from "./OpsWorkspaceLive";

const query = {
  events: [], frames: [], next: null, more: false, counts: {},
  source_states: { device: "up", relay: "down" }, gaps: [],
  rejected_cursor: false, redacted: [], viewer: "operator@test"
};
const answer = {
  receipt: {
    kind: "ops_takeover", trace: "ops-takeover-live", ts_ms: 2_000, status: 200,
    device_id: "dev-a", audited: true, recorded: { kind: "ops_takeover", status: "audited" }
  },
  viewer: "operator@test", lease_ms: 30_000, ownership: "requested", device_ack: "pending"
};

afterEach(() => {
  clearOpsStream();
  vi.unstubAllGlobals();
});

function stubFetch() {
  const fetchMock = vi.fn(async (input: RequestInfo | URL, _init?: RequestInit) => {
    const url = String(input);
    if (url.startsWith("/ops/query")) return new Response(JSON.stringify(query), { status: 200 });
    if (url === "/ops/takeover") return new Response(JSON.stringify(answer), { status: 200 });
    return new Response(JSON.stringify({ error: "not_found" }), { status: 404 });
  });
  vi.stubGlobal("fetch", fetchMock);
  return fetchMock;
}

describe("live ops workspace takeover path", () => {
  it("sends the lease_ms and the confirmation the backend requires", async () => {
    setOpsStream("local");
    const fetchMock = stubFetch();
    render(<OpsWorkspaceLive machine="m" deviceId="dev-a" />);

    fireEvent.click(await screen.findByRole("button", { name: "Take over browser" }));
    fireEvent.click(screen.getByRole("checkbox", { name: /confirm/i }));
    fireEvent.click(screen.getByRole("button", { name: "Confirm takeover" }));

    await waitFor(() => {
      const post = fetchMock.mock.calls.find(([input]) => String(input) === "/ops/takeover");
      expect(post, "no POST /ops/takeover left the page").toBeTruthy();
      const body = JSON.parse(String((post as [RequestInfo | URL, RequestInit?])[1]?.body));
      expect(body).toMatchObject({ target: "dev-a", confirm: true, lease_ms: 30_000 });
    });
  });
});
