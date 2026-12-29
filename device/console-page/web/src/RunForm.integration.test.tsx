import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi, type Mock } from "vitest";
import { resetLocaleForTest } from "./local/locale";

// The shared test setup pins the legacy suite to Chinese; these English assertions pin English.
beforeEach(() => {
  resetLocaleForTest("en");
});

afterEach(() => {
  resetLocaleForTest("en");
});

import { RunForm } from "./RunForm";
import { RUN_LIMIT_DETAILS, runLimitDetail } from "./runHonesty";
import type { Grant } from "./terminal";
import { resetPageTxnForTest } from "./terminalTxn";

// Mock only the wire: the MCP decoder, ToolError and form stay production code.
const GRANT: Grant = { deviceId: "run-machine", envelope: null };
const SUCCESS = {
  id: "run-success", exit_code: 0, timed_out: false, duration_ms: 12,
  stdout: "old successful output", stderr: "", truncated: false, history_recorded: true
};
const FAILED = {
  id: "run-failed", exit_code: 7, timed_out: false, duration_ms: 19,
  stdout: "current partial output", stderr: "current failure details", truncated: false, history_recorded: true
};

function response(result: unknown, status = 200): Response {
  return new Response(JSON.stringify({ jsonrpc: "2.0", id: 1, result }), {
    status, headers: { "content-type": "application/json" }
  });
}
function completed(data: typeof SUCCESS) {
  return response({ content: [{ type: "text", text: JSON.stringify(data) }], isError: false });
}
function failed(data?: unknown, text = "runs.exec: run run-failed exited 7") {
  return response({ content: [{ type: "text", text }], isError: true,
    ...(data === undefined ? {} : { structuredContent: data }) });
}
function submit(command = "run-test") {
  fireEvent.change(screen.getByLabelText("Command"), { target: { value: command } });
  fireEvent.click(screen.getByRole("button", { name: "Run" }));
}
function resultSection() {
  return within(screen.getByText("Result").closest("section")!);
}
type FetchLike = (input: RequestInfo | URL, init?: RequestInit) => Promise<Response>;
let wire: Mock<FetchLike>;
let requestLog: unknown[];

/**
 * The action wire is `wire`; the page's hidden work-session handshake is answered beside it.
 *
 * The umbrella's `terminal.create`/`txn.begin`/`terminal.close` calls are not run actions, so
 * they never consume a case's `wire.mockResolvedValueOnce` queue or count in `wire.mock.calls`:
 * every assertion below still counts and indexes the runs.exec/runs.status calls it was written
 * for, and the handshake itself is asserted once as an umbrella reused across both runs.
 */
function handshake(_input: RequestInfo | URL, init?: RequestInit): Response | null {
  const body = JSON.parse(String(init?.body)) as { request?: { params?: { name?: string } } };
  const name = body?.request?.params?.name;
  if (name === "host.facts") {
    return response({ content: [{ type: "text", text: JSON.stringify({ os: { name: "Linux" }, terminal_shell: null }) }], isError: false });
  }
  if (name === "terminal.create") {
    return response({ content: [{ type: "text", text: JSON.stringify({ id: "page-work-session" }) }], isError: false });
  }
  if (name === "txn.begin") {
    return response({ content: [{ type: "text", text: JSON.stringify({ txn: "page-work-txn", started_at_ms: 1, goal_at_start: null }) }], isError: false });
  }
  if (name === "terminal.close") {
    return response({ content: [{ type: "text", text: "{}" }], isError: false });
  }
  return null;
}

function toolNameOf(call: unknown): string | undefined {
  const init = (call as [string, RequestInit])[1];
  const body = JSON.parse(String(init.body));
  return body?.request?.params?.name as string | undefined;
}

function txnOf(call: unknown): string | undefined {
  const init = (call as [string, RequestInit])[1];
  const body = JSON.parse(String(init.body));
  return body?.request?.params?.arguments?.txn as string | undefined;
}

function umbrellaCalls(): string[] {
  return requestLog.map((call) => toolNameOf(call)).filter((name): name is string => name !== undefined);
}

beforeEach(() => {
  resetPageTxnForTest();
  wire = vi.fn<FetchLike>();
  requestLog = [];
  // Record every request (handshake included) on requestLog without double-counting action calls:
  // the wrapper below is the fetch the page sees; `wire` remains the action-only wire.
  vi.stubGlobal("fetch", async (input: RequestInfo | URL, init?: RequestInit) => {
    requestLog.push([input, init]);
    const reply = handshake(input, init);
    return reply ?? wire(input, init);
  });
});
afterEach(() => {
  resetPageTxnForTest();
  vi.unstubAllGlobals();
});

describe("a real MCP response reaches the run form", () => {
  it("replaces the prior success with this completed failed run and both output streams", async () => {
    wire.mockResolvedValueOnce(completed(SUCCESS)).mockResolvedValueOnce(failed(FAILED));
    render(<RunForm grant={GRANT} />);
    submit();
    expect(await screen.findByText("run-success")).toBeInTheDocument();
    await waitFor(() => expect(screen.getByRole("button", { name: "Run" })).toBeEnabled());
    expect(screen.getByLabelText("Command")).not.toHaveAttribute("aria-invalid");
    submit("fail-test");
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("run-failed exited 7");
    // D8: the refusal is tied to the command field, not only announced once.
    expect(screen.getByLabelText("Command")).toHaveAttribute("aria-invalid", "true");
    expect(screen.getByLabelText("Command")).toHaveAttribute("aria-describedby", alert.id);
    expect(resultSection().getByText("run-failed")).toBeInTheDocument();
    expect(resultSection().getByText("exit 7")).toBeInTheDocument();
    expect(resultSection().getByText("current partial output")).toBeInTheDocument();
    expect(resultSection().getByText("current failure details")).toBeInTheDocument();
    expect(screen.queryByText("old successful output")).not.toBeInTheDocument();
    expect(screen.queryByText(/this attempt did not replace it/)).not.toBeInTheDocument();
    expect(wire).toHaveBeenCalledTimes(2);
    // The page's hidden work session was created once and reused across both runs; each run
    // carried its transaction id in the /mcp body's tool arguments.
    expect(umbrellaCalls()).toEqual(["host.facts", "terminal.create", "txn.begin", "runs.exec", "runs.exec"]);
    expect(wire.mock.calls.map((call) => txnOf(call))).toEqual(["page-work-txn", "page-work-txn"]);
  });

  it("shows the completed timeout's empty streams and exit facts", async () => {
    wire.mockResolvedValue(failed({ ...FAILED, id: "run-timeout", exit_code: null, timed_out: true, stdout: "", stderr: "" },
      "runs.exec: run run-timeout timed out after 19 ms"));
    render(<RunForm grant={GRANT} />);
    submit();
    expect(await screen.findByRole("alert")).toHaveTextContent("run-timeout timed out");
    expect(resultSection().getByText("run-timeout")).toBeInTheDocument();
    expect(resultSection().getByText("timed out")).toBeInTheDocument();
    expect(resultSection().getByText("(no stdout)")).toBeInTheDocument();
    expect(resultSection().getByText("(no stderr)")).toBeInTheDocument();
  });

  it.each([
    ["admission refusal", undefined],
    ["partial fields", { id: "pretend-run", exit_code: 7, stdout: "untrusted partial output" }],
    ["wrong field types", { ...FAILED, id: "pretend-run", timed_out: "false", stdout: "untrusted partial output" }],
    ["array payload", [FAILED]]
  ])("keeps the explicitly dated prior result after %s rather than inventing a completed run", async (_, data) => {
    wire.mockResolvedValueOnce(completed(SUCCESS)).mockResolvedValueOnce(failed(data, "runs.exec: request refused"));
    render(<RunForm grant={GRANT} />);
    submit();
    expect(await screen.findByText("run-success")).toBeInTheDocument();
    await waitFor(() => expect(screen.getByRole("button", { name: "Run" })).toBeEnabled());
    submit();
    expect(await screen.findByRole("alert")).toHaveTextContent("request refused");
    expect(resultSection().getByText("run-success")).toBeInTheDocument();
    expect(screen.getByText(/this attempt did not replace it/)).toBeInTheDocument();
    expect(screen.queryByText("pretend-run")).not.toBeInTheDocument();
    expect(screen.queryByText("untrusted partial output")).not.toBeInTheDocument();
  });

  it("drops a failed response after the same machine's authority was renewed", async () => {
    let finish!: (answer: Response) => void;
    wire.mockReturnValue(new Promise<Response>((resolve) => { finish = resolve; }));
    const view = render(<RunForm grant={GRANT} />);
    submit();
    view.rerender(<RunForm grant={{ ...GRANT, envelope: { renewed: true } }} />);
    await act(async () => { finish(failed(FAILED)); });
    expect(screen.queryByText("Result")).not.toBeInTheDocument();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Run" })).toBeEnabled();
  });
});

// A 503 whose body is a JSON-RPC error reaches callTool as an outcome-unknown ToolError: the console
// heard the refusal, but not whether the device started the command. This is the send a retry must
// carry the SAME key on.
function uncertainSend(): Response {
  return new Response(JSON.stringify({ error: { code: -32000, message: "device did not answer" } }), {
    status: 503, headers: { "content-type": "application/json" }
  });
}

/** The key is an argument of the tools/call the browser sent, inside the mocked fetch body. */
function sentKey(call: unknown): string | undefined {
  const init = (call as [string, RequestInit])[1];
  const body = JSON.parse(String(init.body));
  return body?.request?.params?.arguments?.idempotency_key as string | undefined;
}

function stubUuid() {
  let minted = 0;
  const randomUUID = vi.fn(() => `key-${++minted}`);
  vi.stubGlobal("crypto", {
    getRandomValues: globalThis.crypto.getRandomValues.bind(globalThis.crypto),
    randomUUID
  });
  return () => minted;
}

describe("one idempotency key per run attempt", () => {
  it("a second submit reuses the same key within one attempt", async () => {
    const minted = stubUuid();
    wire.mockResolvedValueOnce(uncertainSend()).mockResolvedValueOnce(completed(SUCCESS));
    render(<RunForm grant={GRANT} />);

    submit();
    await waitFor(() => expect(wire).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(screen.getByRole("button", { name: "Run" })).toBeEnabled());
    const firstKey = sentKey(wire.mock.calls[0]);
    expect(firstKey).toBe("key-1");
    expect(minted()).toBe(1);

    // The first send's outcome is unknown, so the operator presses Run again: no new key.
    submit();
    await waitFor(() => expect(wire).toHaveBeenCalledTimes(2));
    const secondKey = sentKey(wire.mock.calls[1]);
    expect(secondKey).toBe(firstKey);
    expect(secondKey).toBe("key-1");
    expect(minted()).toBe(1);
  });

  it("a new request gets a new key", async () => {
    const minted = stubUuid();
    wire.mockResolvedValueOnce(completed(SUCCESS))
      .mockResolvedValueOnce(completed({ ...SUCCESS, id: "run-second" }));
    render(<RunForm grant={GRANT} />);

    submit();
    expect(await screen.findByText("run-success")).toBeInTheDocument();
    await waitFor(() => expect(screen.getByRole("button", { name: "Run" })).toBeEnabled());
    const firstKey = sentKey(wire.mock.calls[0]);
    expect(firstKey).toBe("key-1");

    // The first attempt finished; changing the command is a fresh request, so it gets a fresh key.
    submit("second-test");
    await waitFor(() => expect(wire).toHaveBeenCalledTimes(2));
    const secondKey = sentKey(wire.mock.calls[1]);
    expect(secondKey).toBe("key-2");
    expect(secondKey).not.toBe(firstKey);
    expect(minted()).toBe(2);
  });
});

/**
 * A 502 can arrive after the device already answered: the MCP error body still carries the device's
 * own run id, but the console cannot tell whether the command started. That is an uncertain answer,
 * not a refusal — the honest next action is a bounded status read on that id, never a blind retry.
 */
function uncertainAnswer(id: string): Response {
  return new Response(JSON.stringify({
    error: { code: -32000, message: JSON.stringify({ id, state: "accepted", accepted: true }) }
  }), { status: 502, headers: { "content-type": "application/json" } });
}
function statusAnswer(read: unknown): Response {
  return response({ content: [{ type: "text", text: JSON.stringify(read) }], isError: false });
}
const SUCCEEDED_READ = {
  id: "run-uncertain", state: "succeeded", exit_code: 0, output: "Bearer srm_secret",
  cursor: 0, next_cursor: null, truncated: true, pruned: false, history_recorded: true
};
const UNKNOWN_READ = {
  id: "run-uncertain", state: "unknown", exit_code: null, output: "",
  cursor: 0, next_cursor: null, truncated: false, pruned: false, history_recorded: false
};

describe("Check status after an uncertain answer", () => {
  it("an outcome_unknown answer offers a status check, not a retry", async () => {
    wire.mockResolvedValueOnce(uncertainAnswer("run-uncertain"));
    render(<RunForm grant={GRANT} />);

    submit();
    expect(await screen.findByRole("button", { name: "Check status" })).toBeInTheDocument();
    expect(await screen.findByRole("alert")).toHaveTextContent("may have run");
    // No completed result was observed, so no result panel claims a run we cannot confirm.
    expect(screen.queryByText("Result")).not.toBeInTheDocument();
    expect(wire).toHaveBeenCalledTimes(1);
  });

  it("a succeeded status read shows the observed exit once", async () => {
    wire.mockResolvedValueOnce(uncertainAnswer("run-uncertain"))
      .mockResolvedValueOnce(statusAnswer(SUCCEEDED_READ));
    render(<RunForm grant={GRANT} />);

    submit();
    fireEvent.click(await screen.findByRole("button", { name: "Check status" }));
    expect(await screen.findByText("The run completed with exit 0")).toBeInTheDocument();
    // The exit is named once, in the observed-state sentence — not again as a RunResult fact.
    expect(screen.getAllByText(/exit 0/)).toHaveLength(1);
    expect(screen.queryByText(/srm_secret/)).not.toBeInTheDocument();
    expect(screen.queryByText("Duration")).not.toBeInTheDocument();
    expect(screen.queryByText("Output")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Check status" })).not.toBeInTheDocument();
  });

  it("an unknown status read never says succeeded, failed or complete", async () => {
    wire.mockResolvedValueOnce(uncertainAnswer("run-uncertain"))
      .mockResolvedValueOnce(statusAnswer(UNKNOWN_READ));
    render(<RunForm grant={GRANT} />);

    submit();
    fireEvent.click(await screen.findByRole("button", { name: "Check status" }));
    expect(await screen.findByText("The result is not confirmed")).toBeInTheDocument();
    for (const word of ["succeeded", "failed", "complete", "exit 0", "Duration", "Output", "stdout"]) {
      expect(screen.queryByText(new RegExp(word, "i"))).not.toBeInTheDocument();
    }
    // The error sentence honestly uses the word "result"; only the Result *panel* is forbidden.
    expect(screen.queryByText("Result", { exact: true })).not.toBeInTheDocument();
    // An unconfirmed state is not terminal: the operator may check again, but never re-run to find out.
    expect(screen.getByRole("button", { name: "Check status" })).toBeInTheDocument();
    expect(wire).toHaveBeenCalledTimes(2);
  });

  it("an accepted status read says not recorded without a result", async () => {
    wire.mockResolvedValueOnce(uncertainAnswer("run-uncertain"))
      .mockResolvedValueOnce(statusAnswer({ id: "run-uncertain", state: "accepted", accepted: true }));
    render(<RunForm grant={GRANT} />);

    submit();
    fireEvent.click(await screen.findByRole("button", { name: "Check status" }));
    expect(await screen.findByText("The machine accepted this run; the result is not recorded yet"))
      .toBeInTheDocument();
    // The fixed caveat honestly says "not exit-durable"/"no exit code"; what is forbidden is an
    // observed exit box or a result panel, not the denial of an exit.
    for (const word of ["Duration", "Output", "stdout", "succeeded", "failed"]) {
      expect(screen.queryByText(new RegExp(word, "i"))).not.toBeInTheDocument();
    }
    expect(screen.queryByText(/Observed exit/i)).not.toBeInTheDocument();
    expect(screen.queryByText("Result", { exact: true })).not.toBeInTheDocument();
    // `accepted` is not terminal: the operator may check again, but never re-run to find out.
    expect(screen.getByRole("button", { name: "Check status" })).toBeInTheDocument();
  });

  it("only one status read is in flight for two clicks", async () => {
    let finish!: (answer: Response) => void;
    wire.mockResolvedValueOnce(uncertainAnswer("run-uncertain"))
      .mockImplementationOnce(() => new Promise<Response>((resolve) => { finish = resolve; }));
    render(<RunForm grant={GRANT} />);

    submit();
    fireEvent.click(await screen.findByRole("button", { name: "Check status" }));
    await waitFor(() => expect(wire).toHaveBeenCalledTimes(2));
    const checking = screen.getByRole("button", { name: "Checking…" });
    expect(checking).toBeDisabled();
    fireEvent.click(checking);
    expect(wire).toHaveBeenCalledTimes(2);
    await act(async () => { finish(statusAnswer(UNKNOWN_READ)); });
    expect(await screen.findByText("The result is not confirmed")).toBeInTheDocument();
  });

  it("a status answer that lands after the device changed is discarded", async () => {
    let finish!: (answer: Response) => void;
    wire.mockResolvedValueOnce(uncertainAnswer("run-uncertain"))
      .mockImplementationOnce(() => new Promise<Response>((resolve) => { finish = resolve; }));
    const view = render(<RunForm grant={GRANT} />);

    submit();
    fireEvent.click(await screen.findByRole("button", { name: "Check status" }));
    await waitFor(() => expect(wire).toHaveBeenCalledTimes(2));
    view.rerender(<RunForm grant={{ ...GRANT, envelope: { renewed: true } }} />);
    await act(async () => { finish(statusAnswer(SUCCEEDED_READ)); });
    expect(screen.queryByText("The run completed with exit 0")).not.toBeInTheDocument();
    expect(screen.queryByText(/srm_secret/)).not.toBeInTheDocument();
  });

  /** Count only bounded status reads, not the earlier uncertain `runs.exec` send. */
  function statusCalls() {
    return wire.mock.calls.filter((call) => {
      const body = JSON.parse(String((call as [string, RequestInit])[1].body));
      return body?.request?.params?.name === "runs.status";
    });
  }

  it("an_accepted_status_in_the_run_form_shows_the_full_limitation", async () => {
    wire.mockResolvedValueOnce(uncertainAnswer("run-uncertain"))
      .mockResolvedValueOnce(statusAnswer({ id: "run-uncertain", state: "accepted", accepted: true }));
    render(<RunForm grant={GRANT} />);

    submit();
    fireEvent.click(await screen.findByRole("button", { name: "Check status" }));
    const card = (await screen.findByText("Status")).closest("section.runs-status") as HTMLElement;
    const detail = card.querySelector('[data-run-limit="form"]');
    expect(detail).not.toBeNull();
    expect(detail?.textContent).toBe(runLimitDetail("accepted"));
    expect(detail?.textContent).toContain(RUN_LIMIT_DETAILS.accepted);
    expect(detail?.textContent).toContain(RUN_LIMIT_DETAILS.dedupe);
    expect(detail?.textContent).toContain(RUN_LIMIT_DETAILS.exit);
    expect(detail?.textContent).toContain(RUN_LIMIT_DETAILS.worker);
    expect(detail?.textContent).not.toContain(RUN_LIMIT_DETAILS.replayed);
    // No result panel: no observed exit, duration or output box borrowed from an earlier run.
    expect(screen.queryByText(/Observed exit/i)).not.toBeInTheDocument();
    expect(card.textContent).not.toMatch(/Duration|Output|stdout/i);
    expect(screen.queryByText("Result", { exact: true })).not.toBeInTheDocument();
    expect(statusCalls()).toHaveLength(1);
  });

  it("a_terminal_status_in_the_run_form_shows_no_detail", async () => {
    wire.mockResolvedValueOnce(uncertainAnswer("run-uncertain"))
      .mockResolvedValueOnce(statusAnswer(SUCCEEDED_READ));
    render(<RunForm grant={GRANT} />);

    submit();
    fireEvent.click(await screen.findByRole("button", { name: "Check status" }));
    expect(await screen.findByText("The run completed with exit 0")).toBeInTheDocument();
    // An observed result needs no caveat; neither the card nor the page may add one.
    expect(document.querySelector('[data-run-limit="form"]')).toBeNull();
    expect(statusCalls()).toHaveLength(1);
  });
});
