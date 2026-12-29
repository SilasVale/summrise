import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi, beforeEach, afterEach } from "vitest";
import { resetLocaleForTest } from "./local/locale";

// The shared test setup pins the legacy suite to Chinese; these English assertions pin English.
beforeEach(() => {
  resetLocaleForTest("en");
});

afterEach(() => {
  resetLocaleForTest("en");
});
import { PANEL_TOKEN_HEADER, TxnAbort } from "./TxnAbort";

function fakeFetch(responses: Array<{ ok: boolean; status: number }>) {
  const calls: Array<{ url: string; init?: RequestInit }> = [];
  const fetchFn = vi.fn(async (url: string, init?: RequestInit) => {
    calls.push({ url, init });
    const next = responses[calls.length - 1] ?? { ok: true, status: 200 };
    return next as Response;
  });
  return { calls, fetchFn };
}

const token = () => "panel-test-token";

describe("TxnAbort two-press confirm (G3)", () => {
  it("renders nothing outside device-local context", () => {
    const { fetchFn, calls } = fakeFetch([]);
    render(<TxnAbort txnId="txn-1" enabled={false} fetchFn={fetchFn} getToken={token} />);
    expect(screen.queryByRole("button", { name: "Abort transaction" })).toBeNull();
    expect(calls).toHaveLength(0);
  });

  it("never sends confirm=yes on the first press, and ends only on the second", async () => {
    const { fetchFn, calls } = fakeFetch([
      { ok: true, status: 200 },
      { ok: true, status: 200 },
    ]);
    render(<TxnAbort txnId="txn-1" enabled fetchFn={fetchFn} getToken={token} />);

    fireEvent.click(screen.getByRole("button", { name: "Abort transaction" }));
    expect(await screen.findByText(/The machine asks to confirm/)).toBeInTheDocument();
    expect(screen.queryByText(/Transaction aborted/)).toBeNull();
    expect(calls).toHaveLength(1);
    expect(calls[0].url).toBe("/api/panel/txns/txn-1/abort");
    expect(calls[0].init?.method).toBe("POST");
    expect(new Headers(calls[0].init?.headers).get(PANEL_TOKEN_HEADER)).toBe("panel-test-token");
    expect(String(calls[0].init?.body)).not.toContain("confirm=yes");

    fireEvent.click(screen.getByRole("button", { name: "Abort transaction" }));
    expect(await screen.findByText(/Transaction aborted/)).toBeInTheDocument();
    expect(calls).toHaveLength(2);
    expect(String(calls[1].init?.body)).toContain("confirm=yes");
    expect(new Headers(calls[1].init?.headers).get(PANEL_TOKEN_HEADER)).toBe("panel-test-token");
  });

  it("a refused first press shows the refusal and never arms the confirm", async () => {
    const { fetchFn, calls } = fakeFetch([{ ok: false, status: 403 }]);
    render(<TxnAbort txnId="txn-1" enabled fetchFn={fetchFn} getToken={token} />);

    fireEvent.click(screen.getByRole("button", { name: "Abort transaction" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(/refused the abort \(HTTP 403\)/);
    expect(screen.queryByText(/The machine asks to confirm/)).toBeNull();
    expect(calls).toHaveLength(1);
  });

  it("keeping it running cancels back to idle without a second POST", async () => {
    const { fetchFn, calls } = fakeFetch([{ ok: true, status: 200 }]);
    render(<TxnAbort txnId="txn-1" enabled fetchFn={fetchFn} getToken={token} />);

    fireEvent.click(screen.getByRole("button", { name: "Abort transaction" }));
    expect(await screen.findByText(/The machine asks to confirm/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Keep it running" }));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(screen.getByRole("button", { name: "Abort transaction" })).toBeInTheDocument();
    expect(screen.queryByText(/The machine asks to confirm/)).toBeNull();
  });
});
