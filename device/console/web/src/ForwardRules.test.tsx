// Copy expectation updated per ux-copy-audit.md #16.
import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ForwardRules } from "./ForwardRules";
import { forwardRows, parseForwardEvents } from "./forwardApi";
import { callTool, ToolError, type Grant } from "./terminal";

// The section's whole device surface is `callTool`; the real `ToolError` stays so a refusal is the
// class the section actually receives from `./terminal`.
vi.mock("./terminal", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./terminal")>();
  return { ...actual, callTool: vi.fn() };
});

const mocked = vi.mocked(callTool);

const GRANT: Grant = { deviceId: "device-1", envelope: { token: "envelope" } };

/// The tool list this build advertises. `forward.list` present means the machine can carry rules at
/// all — the fact the section gates its first read on.
const liveTools = vi.hoisted(() => ({
  tools: ["forward.list", "forward.probe"] as string[],
  loading: false,
  error: null as string | null
}));

vi.mock("./useLiveTools", () => ({
  useLiveTools: () => ({
    tools: liveTools.tools.map((name) => ({ name })),
    stale: false,
    error: liveTools.error,
    offline: false,
    loading: liveTools.loading,
    retry: () => {}
  })
}));

/**
 * One rule's wire shape, copied from the DEVICE'S OWN ANSWER (the hundred-and-fortieth list).
 *
 * `agent/src/plugins/forward/tools.rs` builds each row as
 * `{"name", "listen", "target", "via", "state": <forward::ForwardState>}`, and the whole answer as
 * `{"rules": [...]}`. The previous fixture here was a bare array of FLAT rows and its doc comment
 * claimed it was "copied from `forward.list`" — it was copied from this page's reader, so the suite
 * was green while the page could not read a device at all.
 *
 * `state` carries no credential: the device stores `auth` inside the rule and `forward.list` reports
 * the row without it, which is why this page can be drawn at all.
 */
type Wire = {
  name: string;
  listen: string;
  target: string;
  via: string;
  state: {
    name: string;
    listen: string;
    target: string;
    via: string;
    listening: boolean;
    /// 0 means the executor has never listened — not 1970.
    since_ms: number;
    attempts: number;
    connections: number;
    last_error: string | null;
  };
};

const LIVE: Wire = {
  name: "console",
  listen: "100.85.163.159:8080",
  target: "10.10.61.83:7738",
  via: "zss@10.10.61.83:22122",
  state: {
    name: "console",
    listen: "100.85.163.159:8080",
    target: "10.10.61.83:7738",
    via: "zss@10.10.61.83:22122",
    listening: true,
    since_ms: 1_000_000,
    attempts: 1,
    connections: 41,
    last_error: null
  }
};

const BROKEN: Wire = {
  name: "office",
  listen: "100.85.163.159:8081",
  target: "10.10.61.83:7736",
  via: "zss@10.10.61.83:22122",
  state: {
    name: "office",
    listen: "100.85.163.159:8081",
    target: "10.10.61.83:7736",
    via: "zss@10.10.61.83:22122",
    listening: false,
    since_ms: 0,
    attempts: 4,
    connections: 0,
    last_error: "connecting to via zss@127.0.0.1:1 failed: Connection refused (os error 111)"
  }
};

/** The device's answer, as its tool builds it. */
const answer = (rows: unknown[]) => JSON.stringify({ rules: rows });

/** Answer the named tools; an unasked-for call fails the test instead of returning a plausible value. */
function device(answers: (name: string, args: Record<string, unknown>) => string) {
  mocked.mockImplementation(
    async (_grant: Grant, name: string, args: Record<string, unknown>) => answers(name, args)
  );
}

const called = (name: string) => mocked.mock.calls.filter((call) => call[1] === name);

/**
 * B1's eight-key forward lifecycle row, as `state.get` carries it beside `updateEvents`. The health
 * and reason are CLOSED SETS the device owns; a fixture with an unknown value is a future build, not
 * a state this page should invent.
 */
const event = (rule: string, overrides: Record<string, unknown> = {}) => ({
  event: "forward.failed",
  ts_ms: Date.now() - 90_000,
  rule,
  listen: "100.85.163.159:8080",
  health: "failed",
  restarts: 0,
  reason_kind: "none",
  run_id: null,
  ...overrides
});

/** The `state.get` answer. `null` means the log could not be read; omitting the field is an older build. */
const stateAnswer = (forwardEvents: unknown, present = true) =>
  JSON.stringify({ health: { status: "ok" }, ...(present ? { forwardEvents } : {}) });

/** Serve the list and its B1 health tail together, the way one device answers the two reads. */
const both = (rows: unknown[], forwardEvents: unknown, present = true) =>
  device((name) => name === "state.get" ? stateAnswer(forwardEvents, present) : answer(rows));

describe("ForwardRules", () => {
  beforeEach(() => {
    mocked.mockReset();
    liveTools.tools = ["forward.list", "forward.probe"];
    liveTools.loading = false;
    liveTools.error = null;
  });

  it("reads the machine's rules and says what each one is doing", async () => {
    device(() => answer([LIVE, BROKEN]));
    render(<ForwardRules grant={GRANT} deviceId="device-1" />);

    expect(await screen.findByText("console")).toBeTruthy();
    expect(screen.getByText("office")).toBeTruthy();

    // The state is a WORD, not a colour: a bound rule and a failing one are told apart by reading.
    expect(screen.getByText("Listening")).toBeTruthy();
    expect(screen.getByText("Not listening")).toBeTruthy();

    // The route reads left to right: bound here → reaches this → carried by that.
    expect(
      screen.getByText("100.85.163.159:8080 → 10.10.61.83:7738 via zss@10.10.61.83:22122")
    ).toBeTruthy();

    // **CARRIED, NOT ARRIVED.** The device's count is both directions ended without an error.
    expect(screen.getByText(/41 connections carried/)).toBeTruthy();
    expect(screen.getByText(/4 bind attempts/)).toBeTruthy();

    // A failing rule's own sentence is on the page; a healthy rule has none.
    expect(screen.getByText(BROKEN.state.last_error as string)).toBeTruthy();
    // **THE DEVICE'S OWN NAME.** Read from a live device on 2026-11-12 (`/fleet/:id/tools`, 0.3.292): every
    // plugin tool is namespaced with a dot — `terminal.read`, `files.read`, `plugins.list` — so the Forward
    // section's name is `forward.list`. The round that renamed this to `forward_list` read the agent's
    // DECLARATION literals instead of the device's catalogue; this is the correction (the hundred-and-forty-first list).
    expect(called("forward.list").length).toBe(1);
  });

  it("says a machine with no rules has none, and where a rule comes from instead of a button", async () => {
    device(() => answer([]));
    render(<ForwardRules grant={GRANT} deviceId="device-1" />);

    expect(await screen.findByText(/No forward rules/)).toBeTruthy();
    // **THE PAGE READS; IT DOES NOT CREATE.** The device registers no `forward_add` (design 0015 D6),
    // so the button that called `forward.add` is gone and the section says where a rule is written.
    expect(screen.queryByRole("button", { name: "Add a rule" })).toBeNull();
    expect(screen.getByText(/forwards\.json/)).toBeTruthy();
    // A catalogue of things is not a state: no Refresh is offered for a list that cannot be read
    // into anything.
    expect(screen.queryByRole("button", { name: "Refresh rules" })).toBeNull();
  });

  it("offers no way to create or remove a rule, because the device has none", async () => {
    device(() => answer([LIVE]));
    render(<ForwardRules grant={GRANT} deviceId="device-1" />);
    await screen.findByText("console");

    const section = within(screen.getByRole("region", { name: "Forward rules" }));
    expect(section.queryByRole("button", { name: "Add a rule" })).toBeNull();
    expect(section.queryByRole("button", { name: /Remove/ })).toBeNull();
    // Only the read is offered, and it is a read.
    expect(section.getByRole("button", { name: "Refresh rules" })).toBeTruthy();
  });

  it("says an OLDER build cannot carry rules, instead of a refusal with a Retry", async () => {
    liveTools.tools = ["monitor.list"];
    try {
      device(() => answer([]));
      render(<ForwardRules grant={GRANT} deviceId="device-old" />);

      expect(await screen.findByText("Older build")).toBeTruthy();
      expect(screen.getByText(/does not advertise the forward tools yet/)).toBeTruthy();
      // The proof that this is a sentence and not a failure: nothing was asked.
      expect(called("forward.list").length).toBe(0);
    } finally {
      liveTools.tools = ["forward.list", "forward.probe"];
    }
  });

  it("measures a rule's age on ONE clock, so a device ahead of the console is not a bogus age", async () => {
    // **A DEVICE WHOSE CLOCK IS AHEAD MAKES EVERY RULE LOOK OLDER THAN IT IS.** `since_ms` is the
    // device's; `Date.now()` is the browser's. A time server two minutes apart is not exotic, and
    // the result would be `bound 2 m` the instant a rule binds — a number that reads as a fact.
    const now = Date.now();
    device(() =>
      answer([
        { ...LIVE, state: { ...LIVE.state, since_ms: now + 120_000, listening: true } }, // 2 min AHEAD
        { ...LIVE, name: "behind", state: { ...LIVE.state, since_ms: now - 90_000, listening: true } }
      ])
    );
    render(<ForwardRules grant={GRANT} deviceId="device-1" />);

    await screen.findByText("console");
    // The ahead case states the disagreement rather than inventing a negative age.
    expect(screen.getByText(/this machine's clock is ahead of the console's/)).toBeTruthy();
    // The behind case is a real age, and it is NOT what a skew would have produced.
    expect(screen.getByText(/bound 1 m 30 s/)).toBeTruthy();
    expect(screen.queryByText(/bound 3 m 30 s/)).toBeNull();
  });

  it("reads a rule's never-bound state as never, not as 1970", async () => {
    // **`since_ms: 0` IS THE DEVICE'S "NEVER LISTENED"** (`forward::ForwardState`: "0 when it never has").
    // Read as a timestamp it is 1970, and the page would say a rule has been bound for 56 years.
    device(() => answer([BROKEN]));
    render(<ForwardRules grant={GRANT} deviceId="device-1" />);
    await screen.findByText("office");

    // The state is the word, and the line is the attempts — never an age computed from a 1970 stamp.
    expect(screen.getByText("Not listening")).toBeTruthy();
    expect(screen.getByText(/4 bind attempts/)).toBeTruthy();
    expect(screen.queryByText(/bound /)).toBeNull();
  });

  it("does not ask a machine the fleet says is down, and says why", async () => {
    device(() => answer([]));
    render(<ForwardRules grant={GRANT} deviceId="device-1" deviceOnline={false} />);

    expect(screen.getByText(/The machine is offline/)).toBeTruthy();
    expect(called("forward.list").length).toBe(0);
  });

  it("shows the device's own sentence when the list is refused, and retries", async () => {
    let attempt = 0;
    device(() => {
      attempt += 1;
      if (attempt === 1) throw new ToolError("the device refused the read", 200, -32001, true);
      return answer([LIVE]);
    });
    render(<ForwardRules grant={GRANT} deviceId="device-1" />);

    expect(await screen.findByText("the device refused the read")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByText("console")).toBeTruthy();
  });

  it("reads the device's canonical flat array as a real rule", async () => {
    // B0: `forward.list` answers a flat array of flat rows. Refusing it would keep the schema drift
    // invisible and tell an operator their machine has no rules while it has one.
    device(() => JSON.stringify([LIVE]));
    render(<ForwardRules grant={GRANT} deviceId="device-1" />);

    expect(await screen.findByText("console")).toBeTruthy();
    expect(screen.queryByText(/answered forward.list without a list/)).toBeNull();
    expect(screen.queryByText(/No forward rules/)).toBeNull();
  });

  it("does not read a device's unreadable answer as a machine with no rules", async () => {
    // An answer with no list at all is still unreadable: that is a different fact from "no rules".
    device(() => JSON.stringify({}));
    render(<ForwardRules grant={GRANT} deviceId="device-1" />);

    expect(await screen.findByText(/answered forward.list without a list/)).toBeTruthy();
    expect(screen.queryByText(/No forward rules/)).toBeNull();
  });

  it("does not replace the current machine's rules with a late previous-machine answer", async () => {
    const nextGrant: Grant = { deviceId: "device-2", envelope: { token: "next-envelope" } };
    let finish!: (value: string) => void;
    const pending = new Promise<string>((resolve) => { finish = resolve; });
    mocked.mockImplementation(async (grant) => grant === GRANT ? pending : answer([BROKEN]));
    const view = render(<ForwardRules grant={GRANT} deviceId="device-1" />);
    view.rerender(<ForwardRules grant={nextGrant} deviceId="device-2" />);
    await screen.findByText("office");

    await act(async () => { finish(answer([LIVE])); });

    expect(screen.getByText("office")).toBeInTheDocument();
    expect(screen.queryByText("console")).not.toBeInTheDocument();
  });

  it("drops a failed previous grant without hiding the new grant's successful read", async () => {
    const renewed: Grant = { deviceId: GRANT.deviceId, envelope: { token: "renewed" } };
    let refuse!: (reason: unknown) => void;
    const pending = new Promise<string>((_resolve, reject) => { refuse = reject; });
    mocked.mockImplementation(async (grant) => grant === GRANT ? pending : answer([LIVE]));
    const view = render(<ForwardRules grant={GRANT} deviceId="device-1" />);
    view.rerender(<ForwardRules grant={renewed} deviceId="device-1" />);
    await screen.findByText("console");

    await act(async () => { refuse(new ToolError("expired previous grant", 403)); });

    expect(screen.getByText("console")).toBeInTheDocument();
    expect(screen.queryByText("expired previous grant")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Retry" })).not.toBeInTheDocument();
  });

  it("invalidates an unfinished read on disconnect instead of surfacing it as a current list", async () => {
    let finish!: (value: string) => void;
    const pending = new Promise<string>((resolve) => { finish = resolve; });
    mocked.mockReturnValue(pending);
    const view = render(<ForwardRules grant={GRANT} deviceId="device-1" deviceOnline />);
    view.rerender(<ForwardRules grant={GRANT} deviceId="device-1" deviceOnline={false} />);
    await act(async () => { finish(answer([LIVE])); });

    expect(screen.getByText(/The machine is offline/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Refresh rules" })).not.toBeInTheDocument();
    expect(called("forward.list")).toHaveLength(1);
  });

  it("disables Refresh for a previously read list while the machine is offline", async () => {
    device(() => answer([LIVE]));
    const view = render(<ForwardRules grant={GRANT} deviceId="device-1" deviceOnline />);
    await screen.findByText("console");
    view.rerender(<ForwardRules grant={GRANT} deviceId="device-1" deviceOnline={false} />);
    const refresh = screen.getByRole("button", { name: "Refresh rules" });
    expect(refresh).toBeDisabled();
    fireEvent.click(refresh);
    expect(called("forward.list")).toHaveLength(1);
  });

  it("never draws a credential the device did not send", async () => {
    // A device that DID leak an `auth` field would still not have it printed: the page renders the
    // nine fields it knows, not the object it was handed.
    device(() => answer([{ ...LIVE, auth: { kind: "password", password: "hunter2" } }]));
    render(<ForwardRules grant={GRANT} deviceId="device-1" />);
    await screen.findByText("console");

    expect(screen.queryByText("hunter2")).toBeNull();
    expect(
      within(screen.getByRole("region", { name: "Forward rules" })).queryByText(/password/i)
    ).toBeNull();
  });

  it("pins the canonical forward.list wire: a flat array, with {rules:[…]} only tolerated", () => {
    const flat = [{ name: "r", listen: "127.0.0.1:19001", target: "h:2", via: "u@h:22",
      listening: true, since_ms: 1_700_000_000_000, attempts: 1, connections: 2, last_error: null }];
    const canonical = forwardRows(JSON.stringify(flat));
    expect(canonical).not.toBeNull();
    expect(canonical![0].listening).toBe(true);
    expect(canonical![0].connections).toBe(2);

    // An older/mock build's wrapped shape still parses without inventing a field.
    const wrapped = forwardRows(JSON.stringify({ rules: [{ name: "r", listen: "127.0.0.1:19001",
      target: "h:2", via: "u@h:22", state: { listening: false, since_ms: null, attempts: 0,
      connections: 0, last_error: "down" } }] }));
    expect(wrapped![0].listening).toBe(false);
    expect(wrapped![0].last_error).toBe("down");

    expect(forwardRows("{}")).toBeNull();
    expect(forwardRows("[]")).toEqual([]);
  });

  it("draws a health chip with the state word, the target and the last failure", async () => {
    both([BROKEN], [event("office", { event: "forward.degraded", health: "degraded", reason_kind: "probe_http" })]);
    render(<ForwardRules grant={GRANT} deviceId="device-1" />);

    // **A WORD, NOT A COLOUR.** The bind chip and the health chip are different facts and both are
    // readable; the failing rule's own sentence is shown once, beside the target it reached.
    expect(await screen.findByText("Not listening")).toBeTruthy();
    expect(screen.getByText("Degraded")).toBeTruthy();
    const section = within(screen.getByRole("region", { name: "Forward rules" }));
    expect(section.getByText(/Target 10.10.61.83:7736/)).toBeTruthy();
    expect(section.getByText(/reason: probe http/)).toBeTruthy();
    expect(section.getByText(/health observed 1 m 30 s ago/)).toBeTruthy();
    expect(section.getByText(BROKEN.state.last_error as string)).toBeTruthy();
  });

  it("says a rule with no supervised lifecycle row is not enabled, not failed", async () => {
    both([LIVE], []);
    render(<ForwardRules grant={GRANT} deviceId="device-1" />);

    expect(await screen.findByText("Not enabled")).toBeTruthy();
    expect(screen.getByText(/No health supervision is recorded for this rule/)).toBeTruthy();
    expect(screen.queryByText("Failed")).toBeNull();
  });

  it("names a failed health-target probe instead of guessing a cause", async () => {
    both([LIVE], [event("console", { health: "failed", reason_kind: "probe_tcp" })]);
    render(<ForwardRules grant={GRANT} deviceId="device-1" />);

    expect(await screen.findByText("Target validation failed")).toBeTruthy();
    expect(screen.getByText(/reason: probe tcp/)).toBeTruthy();
  });

  it("names a probe timeout from the device's closed-set reason", async () => {
    both([LIVE], [event("console", { health: "failed", reason_kind: "timeout" })]);
    render(<ForwardRules grant={GRANT} deviceId="device-1" />);

    expect(await screen.findByText("Probe timed out")).toBeTruthy();
    expect(screen.getByText(/reason: timeout/)).toBeTruthy();
  });

  it("names an allowlist or credential refusal as permission refused", async () => {
    both([LIVE], [event("console", { health: "failed", reason_kind: "policy" })]);
    render(<ForwardRules grant={GRANT} deviceId="device-1" />);

    expect(await screen.findByText("Permission refused")).toBeTruthy();
    expect(screen.getByText(/reason: policy/)).toBeTruthy();
  });

  it("says a rule is restarting, with the observed restart count", async () => {
    both([LIVE], [event("console", {
      event: "forward.restarted", health: "starting", reason_kind: "none", restarts: 1
    })]);
    render(<ForwardRules grant={GRANT} deviceId="device-1" />);

    expect(await screen.findByText("Restarting")).toBeTruthy();
    expect(screen.getByText(/1 restart/)).toBeTruthy();
  });

  it("keeps the device's four health words, including a not-yet-probed Starting", async () => {
    both([LIVE], [
      event("console", { event: "forward.healthy", health: "healthy", reason_kind: "none" })
    ]);
    const healthy = render(<ForwardRules grant={GRANT} deviceId="device-1" />);
    expect(await screen.findByText("Healthy")).toBeTruthy();
    healthy.unmount();

    both([LIVE], [event("console", { event: "forward.started", health: "starting", reason_kind: "none" })]);
    render(<ForwardRules grant={GRANT} deviceId="device-1" />);
    expect(await screen.findByText("Starting")).toBeTruthy();
  });

  it("does not call an unreadable health log 'no health events'", async () => {
    both([LIVE], null);
    render(<ForwardRules grant={GRANT} deviceId="device-1" />);

    expect(await screen.findByText("Health unreadable")).toBeTruthy();
    expect(screen.getByText(/could not read its forward event log/)).toBeTruthy();
    expect(screen.queryByText("Not enabled")).toBeNull();
  });

  it("does not call an older build's missing health field a failure", async () => {
    both([LIVE], undefined, false);
    render(<ForwardRules grant={GRANT} deviceId="device-1" />);

    expect(await screen.findByText("Health not reported")).toBeTruthy();
    expect(screen.getByText(/does not report forward health/)).toBeTruthy();
  });

  it("never draws a credential seeded in either read, including the health tail", async () => {
    both(
      [{ ...LIVE, auth: { kind: "password", password: "hunter2" }, host_key: "SHA256:secret" }],
      [event("console", { event: "forward.healthy", health: "healthy", reason_kind: "none",
        auth: "password:hunter2", key_path: "/home/zss/.ssh/id_ed25519", password: "hunter2" })]
    );
    render(<ForwardRules grant={GRANT} deviceId="device-1" />);

    expect(await screen.findByText("console")).toBeTruthy();
    const html = screen.getByRole("region", { name: "Forward rules" }).innerHTML;
    for (const secret of ["hunter2", "SHA256:secret", "/home/zss/.ssh/id_ed25519"]) {
      expect(html).not.toContain(secret);
    }
  });

  it("reads only B1's closed sets from the health tail", () => {
    const known = event("console", { event: "forward.healthy", health: "healthy", reason_kind: "none" });
    const parsed = parseForwardEvents(stateAnswer([
      known,
      event("future", { event: "forward.future", health: "healthy" }),
      { ...known, rule: "" }
    ]));
    expect(parsed.status).toBe("events");
    if (parsed.status !== "events") return;
    // An unknown event and a row with no rule are dropped, not guessed into a known state.
    expect(parsed.events).toHaveLength(1);
    expect(parsed.events[0].event).toBe("forward.healthy");
    expect(parsed.events[0].reasonKind).toBe("none");

    expect(parseForwardEvents(stateAnswer(null)).status).toBe("unreadable");
    expect(parseForwardEvents(stateAnswer([], false)).status).toBe("unreported");
    expect(parseForwardEvents("not json").status).toBe("unreported");
  });
});
