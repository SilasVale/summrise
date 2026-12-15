import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { LocalOps, PANEL_TOKEN_HEADER } from "./LocalOps";

function fakeFetch(responses: Array<{ ok: boolean; status: number; body?: unknown }>) {
  const calls: Array<{ url: string; init?: RequestInit }> = [];
  const fetchFn = vi.fn(async (url: string, init?: RequestInit) => {
    calls.push({ url, init });
    const next = responses[calls.length - 1] ?? { ok: true, status: 200, body: { operations: [] } };
    return {
      ok: next.ok,
      status: next.status,
      json: async () => next.body ?? {},
    } as Response;
  });
  return { calls, fetchFn };
}

const token = () => "panel-test-token";

const view = {
  schema_version: 1,
  session: null,
  machine_work: true,
  missing_session: false,
  truncated: true,
  operations: [
    {
      id: 3,
      at_ms: 3000,
      time: "14:05:02",
      tool: "runs.exec",
      group: "g1",
      summary: "`cargo test` finished",
      status: "ok",
      session: "s1",
      txn: "t1",
      outcome: "done",
      key: "k3",
    },
  ],
};

describe("LocalOps device-local projection (G6)", () => {
  afterEach(() => {
    window.history.pushState({}, "", "/");
  });

  it("renders nothing in remote context and never fetches", async () => {
    const { fetchFn, calls } = fakeFetch([]);
    render(<LocalOps enabled={false} fetchFn={fetchFn} getToken={token} />);
    expect(screen.queryByText("Operations on this machine")).toBeNull();
    await waitFor(() => expect(calls).toHaveLength(0));
  });

  it("defaults to the path check: nothing at the console root", () => {
    const { fetchFn, calls } = fakeFetch([]);
    render(<LocalOps fetchFn={fetchFn} getToken={token} />);
    expect(screen.queryByText("Operations on this machine")).toBeNull();
    expect(calls).toHaveLength(0);
  });

  it("on the device-local mount it fetches the retained endpoint with the panel token", async () => {
    window.history.pushState({}, "", "/console-app/");
    const { fetchFn, calls } = fakeFetch([{ ok: true, status: 200, body: view }]);
    render(<LocalOps fetchFn={fetchFn} getToken={token} />);
    expect(await screen.findByText("`cargo test` finished")).toBeInTheDocument();
    expect(calls).toHaveLength(1);
    expect(calls[0].url).toBe("/api/panel/ops?limit=50");
    expect(new Headers(calls[0].init?.headers).get(PANEL_TOKEN_HEADER)).toBe("panel-test-token");
    expect(screen.getByText(/Older operations may exist beyond this bounded window/)).toBeInTheDocument();
  });

  it("states a missing session as missing, inventing no rows", async () => {
    const { fetchFn } = fakeFetch([
      { ok: true, status: 200, body: { ...view, missing_session: true, operations: [], truncated: false } },
    ]);
    render(<LocalOps enabled fetchFn={fetchFn} getToken={token} />);
    expect(await screen.findByText("No such Session on this machine.")).toBeInTheDocument();
  });

  it("a refusal shows the refusal and no rows", async () => {
    const { fetchFn } = fakeFetch([{ ok: false, status: 403 }]);
    render(<LocalOps enabled fetchFn={fetchFn} getToken={token} />);
    expect(await screen.findByRole("alert")).toHaveTextContent(/refused the operations read \(HTTP 403\)/);
    expect(screen.queryByText("`cargo test` finished")).toBeNull();
  });

  it("a mistyped row is a readable error, and no row is rendered", async () => {
    const { fetchFn } = fakeFetch([
      { ok: true, status: 200, body: { ...view, operations: [{ ...view.operations[0], status: 42 }] } },
    ]);
    render(<LocalOps enabled fetchFn={fetchFn} getToken={token} />);
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent(/operations answer was not understood/);
    expect(alert).toHaveTextContent(/\$\.operations\[0\]\.status: expected a string/);
    expect(screen.queryByText("`cargo test` finished")).toBeNull();
  });

  it("an answer missing a required field names the field", async () => {
    const { fetchFn } = fakeFetch([
      {
        ok: true,
        status: 200,
        body: { session: null, machine_work: true, missing_session: false, operations: [], truncated: false },
      },
    ]);
    render(<LocalOps enabled fetchFn={fetchFn} getToken={token} />);
    expect(await screen.findByRole("alert")).toHaveTextContent(
      /\$\.schema_version: expected the field to be present/
    );
  });

  it("an unreadable JSON body is a readable error, not a crash", async () => {
    const fetchFn = vi.fn(
      async (): Promise<Response> =>
        ({
          ok: true,
          status: 200,
          json: async () => {
            throw new SyntaxError("bad json");
          },
        }) as unknown as Response
    );
    render(<LocalOps enabled fetchFn={fetchFn} getToken={token} />);
    expect(await screen.findByRole("alert")).toHaveTextContent(/not valid JSON/);
  });

  it("the session filter re-reads with the session named once, encoded", async () => {
    const { fetchFn, calls } = fakeFetch([
      { ok: true, status: 200, body: view },
      { ok: true, status: 200, body: { ...view, session: "s 1", operations: [] } },
    ]);
    render(<LocalOps enabled fetchFn={fetchFn} getToken={token} />);
    expect(await screen.findByText("`cargo test` finished")).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("Session filter"), { target: { value: "s 1" } });
    fireEvent.click(screen.getByRole("button", { name: "Apply" }));
    expect(await screen.findByText("No operations for this Session in this window.")).toBeInTheDocument();
    expect(calls).toHaveLength(2);
    expect(calls[1].url).toBe("/api/panel/ops?session=s%201&limit=50");
  });
});
