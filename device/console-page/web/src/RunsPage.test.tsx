import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { RunsPage } from "./RunsPage";
import { copyText } from "./copy";
import { age } from "./age";
import { clockTime, clockTimeSeconds, exactMoment, isoDate } from "./format";
import { commandLine, runStateSentence, shortCommand } from "./runFormat";
import { RUN_LIMITATIONS, RUN_LIMIT_DETAILS, runLimitDetail, runLimitation } from "./runHonesty";
import { readRunStatus, type StatusRead } from "./runStatus";
import { callTool, ToolError, type Grant } from "./terminal";
import { resetLocaleForTest } from "./local/locale";

// The shared test setup pins the legacy suite to Chinese; these English assertions pin English.
beforeEach(() => {
  resetLocaleForTest("en");
});

afterEach(() => {
  resetLocaleForTest("en");
});


vi.mock("./copy", () => ({ copyText: vi.fn().mockResolvedValue(true) }));
// The page's status control talks to one bounded reader; the reader's own parsing is tested in
// runStatus.test.ts. The page is tested here against the shape it is allowed to render.
vi.mock("./runStatus", () => ({ readRunStatus: vi.fn() }));

// The page's whole device surface is `callTool`; the module's other exports are kept as they are.
vi.mock("./terminal", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./terminal")>();
  return { ...actual, callTool: vi.fn() };
});

const mocked = vi.mocked(callTool);
const statusRead = vi.mocked(readRunStatus);

const GRANT: Grant = { deviceId: "device-1", envelope: { token: "envelope" } };

const ACCEPTED_STATUS: StatusRead = {
  state: "accepted",
  id: "run-2",
  exit_code: null,
  truncated: false,
  pruned: false,
  history_recorded: false,
  next_action: null
};

// The page's `RunRecord` is private; this is its wire shape, not a second definition.
type RunRecord = {
  id: string;
  command: string;
  args: string[];
  cwd: string;
  exit_code: number | null;
  timed_out: boolean;
  duration_ms: number;
  started_at_ms: number;
  stdout_bytes: number;
  stderr_bytes: number;
};

const HELLO: RunRecord = {
  id: "run-2",
  command: "echo",
  args: ["hello"],
  cwd: ".",
  exit_code: 0,
  timed_out: false,
  duration_ms: 42,
  started_at_ms: Date.now() - 5 * 60_000,
  stdout_bytes: 6,
  stderr_bytes: 0
};

const CARGO: RunRecord = {
  id: "run-1",
  command: "cargo",
  args: ["test"],
  cwd: ".",
  exit_code: 1,
  timed_out: false,
  duration_ms: 61_000,
  started_at_ms: Date.now() - 3 * 60 * 60_000,
  stdout_bytes: 2048,
  stderr_bytes: 12
};

const EMPTY_NOTE =
  "No runs yet on this machine. Runs shows run history only; to run a command, use Terminal. This page asks for the newest " +
  "20 runs, and the machine keeps more history than that.";

// The record a status check is opened against carries a real multiline command and a host path:
// neither may migrate into the status panel, which renders StatusRead fields only.
const MULTILINE_COMMAND = "echo first\n/tmp/status-check\nsecond";
const STATUS_RECORD: RunRecord = {
  ...HELLO,
  id: "run-status",
  command: MULTILINE_COMMAND,
  args: [],
  cwd: "/tmp/status-check",
  started_at_ms: Date.now() - 60_000
};

// THE AUDIT'S SHAPE: the measured record's `powershell.exe -NoProfile -EncodedCommand …` line is
// 4,590 characters. `commandLine` joins the three words and the payload to exactly that length.
const LONG_PAYLOAD = "JABF" + "A".repeat(4_544);
const LONG_RUN: RunRecord = {
  ...HELLO,
  id: "run-long",
  command: "powershell.exe",
  args: ["-NoProfile", "-EncodedCommand", LONG_PAYLOAD],
  cwd: "C:\\Users\\operator",
  exit_code: 1,
  duration_ms: 61_000,
  started_at_ms: Date.now() - 3 * 60 * 60_000,
  stdout_bytes: 2048,
  stderr_bytes: 12
};

/// The calls made to one tool, as `[grant, name, args]` triples, in the order the page made them.
const called = (name: string) => mocked.mock.calls.filter((call) => call[1] === name);

/// Open HELLO's record, press Check status once, and hand back the panel for copy assertions.
async function openStatus(read: StatusRead) {
  statusRead.mockResolvedValueOnce(read);
  mocked.mockImplementation(async (_grant, name) => {
    if (name === "runs.list") return JSON.stringify([HELLO]);
    if (name === "runs.get") return JSON.stringify(HELLO);
    throw new Error(`the test did not expect ${name}`);
  });
  const view = render(<RunsPage grant={GRANT} />);
  fireEvent.click(await screen.findByRole("button", { name: "echo hello" }));
  const detail = await screen.findByRole("region", { name: "Run record" });
  fireEvent.click(within(detail).getByRole("button", { name: "Check status" }));
  const panel = await within(detail).findByRole("region", { name: "Run status" });
  return { panel, view };
}

describe("RunsPage", () => {
  beforeEach(() => {
    mocked.mockReset();
    statusRead.mockReset();
  });

  it("does not ask a machine the fleet says is down, and says why", async () => {
    render(<RunsPage grant={GRANT} deviceOnline={false} />);
    // THE READ IS NOT SENT: it cannot reach the machine, and the page would sit on "Reading the
    // device's run history…" until the console's dial timed out.
    await waitFor(() => expect(mocked).not.toHaveBeenCalled());
    // **THE SHELL OWNS THE OFFLINE REASON (audit-44 F5).** The tab says only what is missing.
    expect(screen.getByText("Its run history cannot be read.")).toBeInTheDocument();
    expect(screen.queryByText(/machine is offline/i)).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Refresh history" })).toBeDisabled();
  });

  it("drops a pending history list when the machine goes offline", async () => {
    let resolveList!: (value: string) => void;
    const pending = new Promise<string>((resolve) => { resolveList = resolve; });
    mocked.mockReturnValueOnce(pending);
    const view = render(<RunsPage grant={GRANT} />);
    view.rerender(<RunsPage grant={GRANT} deviceOnline={false} />);
    await act(async () => { resolveList(JSON.stringify([HELLO])); await pending; });
    expect(screen.queryByRole("button", { name: "echo hello" })).not.toBeInTheDocument();
    expect(screen.getByText("Its run history cannot be read.")).toBeInTheDocument();
  });

  it("shows the machine's refusal sentence and next step for the history read", async () => {
    mocked.mockRejectedValueOnce(new ToolError("the machine refused runs.list", 200, null, true));

    render(<RunsPage grant={GRANT} />);

    const refusal = await screen.findByRole("alert");
    expect(refusal).toHaveTextContent(
      "The machine could not read the run history: the machine refused runs.list. Check that this computer's data folder is readable, then try again."
    );
    expect(refusal).not.toHaveTextContent(/check that the machine is online/i);
    expect(refusal).toHaveAttribute("title", "the machine refused runs.list");
  });

  it("keeps the transport wording for a failed connection, not for a machine answer", async () => {
    mocked.mockRejectedValueOnce(new ToolError("connect ECONNREFUSED", 0));

    render(<RunsPage grant={GRANT} />);

    const refusal = await screen.findByRole("alert");
    expect(refusal).toHaveTextContent(
      "The run history could not be read. Refresh the history, or check that the machine is online."
    );
    expect(refusal).not.toHaveTextContent(/The machine could not read/);
  });

  it("treats a valid JSON-RPC error from the machine as an answer, not an outage", async () => {
    mocked.mockRejectedValueOnce(
      new ToolError("the machine refused the arguments: unknown field offset", 200, -32602, false)
    );

    render(<RunsPage grant={GRANT} />);

    const refusal = await screen.findByRole("alert");
    expect(refusal).toHaveTextContent(/arguments did not fit \(-32602\)/i);
    expect(refusal).toHaveTextContent(/page and the machine may be different versions/i);
    expect(refusal).toHaveTextContent("the machine refused the arguments: unknown field offset");
    expect(refusal).not.toHaveTextContent(/check that the machine is online/i);
  });

  it("names the run whose record could not be read, with the machine's sentence visible", async () => {
    mocked.mockImplementation(async (_grant, name) => {
      if (name === "runs.list") return JSON.stringify([HELLO]);
      if (name === "runs.get") throw new ToolError("the machine refused runs.get", 200, null, true);
      throw new Error(`the test did not expect ${name}`);
    });

    render(<RunsPage grant={GRANT} />);
    fireEvent.click(await screen.findByRole("button", { name: "echo hello" }));

    const refusal = await screen.findByRole("alert");
    expect(refusal).toHaveTextContent(
      "The machine could not read run run-2: the machine refused runs.get. Choose it again, or refresh the history."
    );
    expect(refusal).toHaveAttribute("title", "the machine refused runs.get");
  });

  it("waits to consume an offline run link until the machine reconnects", async () => {
    mocked.mockImplementation(async (_grant, name) => {
      if (name === "runs.list") return JSON.stringify([HELLO]);
      if (name === "runs.get") return JSON.stringify(HELLO);
      throw new Error(`unexpected ${name}`);
    });
    const consumed = vi.fn();
    const view = render(<RunsPage grant={GRANT} deviceOnline={false} focusRunId="run-2" onFocusConsumed={consumed} />);
    expect(mocked).not.toHaveBeenCalled();
    expect(consumed).not.toHaveBeenCalled();
    view.rerender(<RunsPage grant={GRANT} deviceOnline focusRunId="run-2" onFocusConsumed={consumed} />);
    await screen.findByRole("heading", { name: "Command" });
    expect(called("runs.get")).toEqual([[GRANT, "runs.get", { id: "run-2" }]]);
    expect(consumed).toHaveBeenCalledTimes(1);
  });

  it("is the history only: no command field, no Run button and no runs.exec", async () => {
    mocked.mockResolvedValue(JSON.stringify([HELLO]));

    render(<RunsPage grant={GRANT} />);

    expect(await screen.findByText("echo hello")).toBeInTheDocument();
    // THE FORM MOVED TO TOOLS. A history page that still carried a second way to run a command
    // would be the place the item deleted; this proves the page has neither the field nor the call.
    expect(screen.queryByLabelText("Command")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Run" })).not.toBeInTheDocument();
    expect(screen.queryByLabelText(/Working directory/)).not.toBeInTheDocument();
    expect(called("runs.exec")).toHaveLength(0);
  });

  it("says there are no runs yet and points at Terminal", async () => {
    mocked.mockResolvedValue(JSON.stringify([]));

    render(<RunsPage grant={GRANT} />);

    expect(await screen.findByText(EMPTY_NOTE)).toBeInTheDocument();
    // The empty state lives in the history pane, not only in the page description, so a compact
    // embedded toolbar that hides the heading copy still leaves the reason on screen.
    expect(
      within(screen.getByRole("region", { name: "Recent runs" })).getByText(EMPTY_NOTE)
    ).toBeInTheDocument();
    expect(EMPTY_NOTE).toContain("use Terminal");
    // The empty state names the page that now makes a run, not a form this page no longer has.
    expect(screen.queryByRole("button", { name: "Run" })).not.toBeInTheDocument();
  });

  it("lists the history with each row's command, exit and bytes, and Refresh history asks again", async () => {
    mocked.mockResolvedValue(JSON.stringify([HELLO, CARGO]));

    render(<RunsPage grant={GRANT} />);

    expect(
      await screen.findByText("2 recent runs, newest first. Choose a command to read its record.")
    ).toBeInTheDocument();
    expect(mocked).toHaveBeenCalledWith(GRANT, "runs.list", { limit: 20 });

    const rows = screen.getAllByRole("row");
    expect(within(rows[1]).getByText("echo hello")).toBeInTheDocument();
    expect(within(rows[1]).getByText("exit 0")).toBeInTheDocument();
    expect(within(rows[1]).getByText("6 B / 0 B")).toBeInTheDocument();
    expect(within(rows[2]).getByText("cargo test")).toBeInTheDocument();
    expect(within(rows[2]).getByText("exit 1")).toBeInTheDocument();
    expect(within(rows[2]).getByText("2.0 KiB / 12 B")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Refresh history" }));

    await waitFor(() => expect(called("runs.list")).toHaveLength(2));
    expect(called("runs.list")[1]).toEqual([GRANT, "runs.list", { limit: 20 }]);
  });

  it("labels every history fact, so the phone card carries the head it hides", async () => {
    mocked.mockResolvedValue(JSON.stringify([HELLO, CARGO]));

    render(<RunsPage grant={GRANT} />);

    await screen.findByText("echo hello");
    const rows = screen.getAllByRole("row").slice(1);
    expect(rows).toHaveLength(2);
    for (const [index, row] of rows.entries()) {
      const cells = within(row).getAllByRole("cell");
      expect(cells).toHaveLength(5);
      // THE COMMAND IS THE CARD'S FIRST LINE and the row's one control. The phone card is a media
      // query, so the same DOM is claimed here: five cells, the command first, then four facts.
      const command = within(cells[0]).getByRole("button");
      expect(command).toHaveClass("runs-open");
      expect(cells[1].querySelector(".runs-fact-label")).toHaveTextContent("Exit");
      expect(cells[1].lastElementChild).toHaveTextContent(index === 0 ? "exit 0" : "exit 1");
      expect(cells[2].querySelector(".runs-fact-label")).toHaveTextContent("Duration");
      expect(cells[3].querySelector(".runs-fact-label")).toHaveTextContent("Started");
      expect(cells[4].querySelector(".runs-fact-label")).toHaveTextContent("stdout / stderr");
      expect(cells[4].lastElementChild).toHaveTextContent(
        index === 0 ? "6 B / 0 B" : "2.0 KiB / 12 B"
      );
      // ONE TAB STOP PER ROW, THE COMMAND: the labels are text, and the card adds no control.
      const focusable = row.querySelectorAll<HTMLElement>(
        'button, a[href], input, select, textarea, [tabindex]:not([tabindex="-1"])'
      );
      expect(Array.from(focusable)).toEqual([command]);
    }
  });

  it("dates a history row's Started with the table's clock, age and exact title", async () => {
    // **THE SAME TIME VOCABULARY AS THE ACTIVITY TABLE.** The history said `31m 11s ago` with no
    // title while the Table, one view away, dated the same class of run `06:59:29 · 7s ago` with
    // the instant in a `<time>`. A run is placed in time on both.
    const startedAt = new Date(2026, 10, 4, 9, 41, 5).getTime();
    const now = new Date(2026, 10, 4, 10, 0, 0).getTime();
    const record: RunRecord = { ...HELLO, started_at_ms: startedAt };
    mocked.mockResolvedValue(JSON.stringify([record]));
    const nowSpy = vi.spyOn(Date, "now").mockReturnValue(now);
    try {
      render(<RunsPage grant={GRANT} />);
      const cell = (await screen.findByText("echo hello")).closest("tr")?.querySelector("td.runs-fact:nth-of-type(4)") as HTMLElement;
      const time = cell.querySelector("time") as HTMLTimeElement;
      expect(time).not.toBeNull();
      expect(time).toHaveTextContent(clockTimeSeconds(startedAt));
      expect(time).toHaveAttribute("title", exactMoment(startedAt));
      expect(time).toHaveAttribute("dateTime", new Date(startedAt).toISOString());
      expect(cell).toHaveTextContent(`· ${age(now - startedAt)} ago`);
    } finally {
      nowSpy.mockRestore();
    }
  });

  it("keeps the Started clock and age in one value cell, not the label's column", async () => {
    // The phone's fact grid is two columns: label, value. The twenty-second list's fix left the
    // clock and the age as separate children of the `<td>`, so the age auto-placed into the label's
    // column under a leading `·` (audit-43 F8 measured label x=48, time x=160, hint x=48). The
    // wrapper is what the grid sees; this is the structure the media query styles.
    const startedAt = new Date(2026, 10, 4, 9, 41, 5).getTime();
    const now = new Date(2026, 10, 4, 10, 0, 0).getTime();
    const record: RunRecord = { ...HELLO, started_at_ms: startedAt };
    mocked.mockResolvedValue(JSON.stringify([record]));
    const nowSpy = vi.spyOn(Date, "now").mockReturnValue(now);
    try {
      render(<RunsPage grant={GRANT} />);
      const cell = (await screen.findByText("echo hello"))
        .closest("tr")
        ?.querySelectorAll("td.runs-fact")[2] as HTMLElement;
      // Two grid items — the label and ONE value — not the three the broken card had.
      expect(cell.children).toHaveLength(2);
      const label = cell.children[0] as HTMLElement;
      const value = cell.children[1] as HTMLElement;
      expect(label).toHaveClass("runs-fact-label");
      expect(value).toHaveClass("runs-started");
      expect(value.querySelector("time")).not.toBeNull();
      expect(value.textContent).toBe(
        `${clockTimeSeconds(startedAt)} · ${age(now - startedAt)} ago`
      );
      expect(cell.textContent?.match(/ · /g)).toHaveLength(1);
    } finally {
      nowSpy.mockRestore();
    }
  });

  it("shortens a long command in the history and keeps the full line in its title", async () => {
    const long = {
      ...HELLO,
      id: "run-long",
      command: "powershell",
      args: ["-NoProfile", "-Command", "x".repeat(200)]
    };
    mocked.mockResolvedValue(JSON.stringify([long]));

    render(<RunsPage grant={GRANT} />);
    const button = await screen.findByRole("button", { name: /powershell/ });
    expect(button.textContent?.length).toBeLessThan(130);
    expect(button.textContent).toContain("…");
    expect(button.getAttribute("title")).toContain("x".repeat(200));
  });

  it("drops the previous grant's pending run detail after switching machines", async () => {
    const nextGrant: Grant = { deviceId: "device-2", envelope: { token: "next" } };
    let resolveDetail!: (value: string) => void;
    const pending = new Promise<string>((resolve) => { resolveDetail = resolve; });
    mocked.mockImplementation(async (grant, name) => {
      if (name === "runs.list") return JSON.stringify(grant === GRANT ? [HELLO] : [CARGO]);
      if (name === "runs.get") return pending;
      throw new Error(`unexpected ${name}`);
    });
    const view = render(<RunsPage grant={GRANT} />);
    fireEvent.click(await screen.findByRole("button", { name: "echo hello" }));
    view.rerender(<RunsPage grant={nextGrant} />);
    await screen.findByRole("button", { name: "cargo test" });
    await act(async () => { resolveDetail(JSON.stringify(HELLO)); await pending; });
    expect(screen.queryByRole("heading", { name: "Command" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "echo hello" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "cargo test" })).toBeInTheDocument();
  });

  it("admits a new run link while an earlier detail is pending before consuming it", async () => {
    let resolveFirst!: (value: string) => void;
    let resolveSecond!: (value: string) => void;
    const first = new Promise<string>((resolve) => { resolveFirst = resolve; });
    const second = new Promise<string>((resolve) => { resolveSecond = resolve; });
    mocked.mockImplementation(async (_grant, name, args) => {
      if (name === "runs.list") return JSON.stringify([HELLO, CARGO]);
      if (name === "runs.get") return args.id === "run-2" ? first : second;
      throw new Error(`unexpected ${name}`);
    });
    const consumed = vi.fn();
    const view = render(<RunsPage grant={GRANT} onFocusConsumed={consumed} />);
    fireEvent.click(await screen.findByRole("button", { name: "echo hello" }));
    view.rerender(<RunsPage grant={GRANT} focusRunId="run-1" onFocusConsumed={consumed} />);
    expect(called("runs.get")).toEqual([
      [GRANT, "runs.get", { id: "run-2" }],
      [GRANT, "runs.get", { id: "run-1" }]
    ]);
    expect(consumed).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole("button", { name: "cargo test" }));
    expect(called("runs.get")).toHaveLength(2);
    await act(async () => { resolveSecond(JSON.stringify(CARGO)); await second; });
    const detail = screen.getByRole("region", { name: "Run record" });
    expect(within(detail).getByText("cargo test")).toBeInTheDocument();
    await act(async () => { resolveFirst(JSON.stringify(HELLO)); await first; });
    expect(within(detail).getByText("cargo test")).toBeInTheDocument();
    expect(within(detail).queryByText("echo hello")).not.toBeInTheDocument();
    expect(consumed).toHaveBeenCalledTimes(1);
  });

  it("copies a past run's command from its detail", async () => {
    mocked.mockImplementation(async (_grant, name) => {
      if (name === "runs.list") return JSON.stringify([HELLO]);
      if (name === "runs.get") return JSON.stringify(HELLO);
      throw new Error(`the test did not expect ${name}`);
    });

    render(<RunsPage grant={GRANT} />);
    fireEvent.click(await screen.findByRole("button", { name: "echo hello" }));
    await waitFor(() => expect(called("runs.get")).toHaveLength(1));
    await screen.findByRole("heading", { name: "Command" });

    fireEvent.click(screen.getByRole("button", { name: "Copy command" }));

    await waitFor(() => expect(copyText).toHaveBeenCalledWith("echo hello"));
    expect(screen.getByRole("button", { name: "Copied" })).toBeInTheDocument();
  });

  it("opens the run id carried from Activity", async () => {
    mocked.mockImplementation(async (_grant, name) => {
      if (name === "runs.list") return JSON.stringify([]);
      if (name === "runs.get") return JSON.stringify({ ...HELLO, id: "run-9" });
      throw new Error(`the test did not expect ${name}`);
    });
    const consumed = vi.fn();

    render(<RunsPage grant={GRANT} focusRunId="run-9" onFocusConsumed={consumed} />);

    await waitFor(() =>
      expect(called("runs.get")[0]).toEqual([GRANT, "runs.get", { id: "run-9" }])
    );
    expect(await screen.findByText("echo hello")).toBeInTheDocument();
    expect(consumed).toHaveBeenCalled();
  });

  it("opens a run that arrives by hash while the page is already open", async () => {
    mocked.mockImplementation(async (_grant, name, args) => {
      if (name === "runs.list") return JSON.stringify([]);
      if (name === "runs.get") return JSON.stringify({ ...HELLO, id: (args as { id: string }).id });
      throw new Error(`the test did not expect ${name}`);
    });
    const consumed = vi.fn();

    const view = render(<RunsPage grant={GRANT} onFocusConsumed={consumed} />);
    await waitFor(() => expect(called("runs.list")).toHaveLength(1));

    // The hash change happens with the page already mounted: nothing re-reads the history, and the
    // focus used to be consumed only inside that read, so this run was never loaded.
    view.rerender(<RunsPage grant={GRANT} focusRunId="run-late" onFocusConsumed={consumed} />);

    await waitFor(() =>
      expect(called("runs.get")).toEqual([[GRANT, "runs.get", { id: "run-late" }]])
    );
    expect(await screen.findByText("echo hello")).toBeInTheDocument();
    expect(consumed).toHaveBeenCalled();
  });

  it("keeps the opened row's button focusable while runs.get is in flight", async () => {
    // The record's read is slow on purpose: the state the operator sees while it is in flight is the
    // one this test is about. A `disabled` button was grayed out under the operator's own focus and
    // dropped it with no element to hand it to; `aria-disabled` states the same fact without refusing
    // the focus, and the guarded click means a second press cannot start a second read.
    mocked.mockImplementation(async (_grant, name) => {
      if (name === "runs.list") return JSON.stringify([CARGO]);
      if (name === "runs.get") return getRecord.promise;
      throw new Error(`the test did not expect a ${name} call`);
    });
    let resolveRecord!: (record: string) => void;
    const getRecord = { promise: new Promise<string>((resolve) => { resolveRecord = resolve; }) as Promise<string> };

    render(<RunsPage grant={GRANT} />);
    const opener = await screen.findByRole("button", { name: "cargo test" });
    // The operator's focus is on the row's control when they press it. jsdom's `fireEvent.click`
    // does not move focus, so the test puts it there — that is the state the defect was about.
    opener.focus();
    fireEvent.click(opener);

    // The button is still focusable and still the operator's; only the click is guarded.
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "cargo test" })).toHaveAttribute(
        "aria-disabled",
        "true"
      )
    );
    const button = screen.getByRole("button", { name: "cargo test" });
    expect(button).not.toBeDisabled();
    expect(button).toHaveFocus();
    // The reading line states the wait as a status, so a screen reader hears it. (It is not the
    // record card's own `status`: the detail is not drawn yet.)
    expect(screen.getByText(/^Reading run run-1…$/)).toHaveAttribute("role", "status");
    // A second press while the read is in flight does not ask again.
    fireEvent.click(button);
    expect(called("runs.get")).toHaveLength(1);

    resolveRecord(JSON.stringify(CARGO));
  });

  it("brings the record it opens into view, so a phone's read starts at the record", async () => {
    mocked.mockImplementation(async (_grant, name) => {
      if (name === "runs.list") return JSON.stringify([HELLO]);
      if (name === "runs.get") return JSON.stringify(HELLO);
      throw new Error(`the test did not expect a ${name} call`);
    });
    const scrollIntoView = vi.fn();
    const original = HTMLElement.prototype.scrollIntoView;
    HTMLElement.prototype.scrollIntoView = scrollIntoView;

    try {
      render(<RunsPage grant={GRANT} />);
      fireEvent.click(await screen.findByRole("button", { name: "echo hello" }));

      // The record is drawn above the history; once the phone's history is the page, the record it
      // asked for must be the thing on screen. jsdom has no layout, so the call is the assertion.
      await waitFor(() => expect(scrollIntoView).toHaveBeenCalled());
      const section = document.querySelector(".runs-detail");
      expect(section).not.toBeNull();
      expect(scrollIntoView.mock.contexts[0]).toBe(section);
      expect(scrollIntoView).toHaveBeenCalledWith({ block: "nearest", behavior: "smooth" });
    } finally {
      if (original) HTMLElement.prototype.scrollIntoView = original;
      else delete (HTMLElement.prototype as { scrollIntoView?: unknown }).scrollIntoView;
    }
  });

  it("opens a record without animated scrolling when reduced motion is requested", async () => {
    mocked.mockImplementation(async (_grant, name) => {
      if (name === "runs.list") return JSON.stringify([HELLO]);
      if (name === "runs.get") return JSON.stringify(HELLO);
      throw new Error(`the test did not expect ${name}`);
    });
    const originalMedia = Object.getOwnPropertyDescriptor(window, "matchMedia");
    const originalScroll = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "scrollIntoView");
    const scrollIntoView = vi.fn();
    Object.defineProperty(window, "matchMedia", {
      configurable: true,
      value: (query: string) => ({
        media: query,
        matches: query === "(prefers-reduced-motion: reduce)",
        onchange: null,
        addListener() {}, removeListener() {},
        addEventListener() {}, removeEventListener() {},
        dispatchEvent: () => true
      })
    });
    Object.defineProperty(HTMLElement.prototype, "scrollIntoView", { configurable: true, value: scrollIntoView });
    try {
      render(<RunsPage grant={GRANT} />);
      fireEvent.click(await screen.findByRole("button", { name: "echo hello" }));
      await screen.findByRole("heading", { name: "Command" });
      await waitFor(() => {
        expect(scrollIntoView).toHaveBeenCalledWith({ block: "nearest", behavior: "auto" });
        expect(document.querySelector(".runs-detail")).toHaveFocus();
      });
    } finally {
      if (originalMedia) Object.defineProperty(window, "matchMedia", originalMedia);
      else delete (window as { matchMedia?: unknown }).matchMedia;
      if (originalScroll) Object.defineProperty(HTMLElement.prototype, "scrollIntoView", originalScroll);
      else delete (HTMLElement.prototype as { scrollIntoView?: unknown }).scrollIntoView;
    }
  });

  it("opens a history row with runs.get and Close returns to the table", async () => {
    const record: RunRecord = {
      ...HELLO,
      cwd: "docs",
      duration_ms: 1500,
      started_at_ms: Date.now() - 10_000
    };
    mocked.mockImplementation(async (_grant, name) => {
      if (name === "runs.list") return JSON.stringify([HELLO]);
      if (name === "runs.get") return JSON.stringify(record);
      throw new Error(`the test did not expect a ${name} call`);
    });

    render(<RunsPage grant={GRANT} />);
    const opener = await screen.findByRole("button", { name: "echo hello" });
    // The command is the row's control, and it says whether its record is open.
    expect(opener.tagName).toBe("BUTTON");
    expect(opener).toHaveAttribute("type", "button");
    expect(opener).toHaveAttribute("aria-expanded", "false");

    fireEvent.click(opener);

    await waitFor(() => expect(called("runs.get")).toHaveLength(1));
    expect(called("runs.get")[0]).toEqual([GRANT, "runs.get", { id: "run-2" }]);
    expect(opener).toHaveAttribute("aria-expanded", "true");

    const heading = await screen.findByRole("heading", { name: "Command" });
    const detail = heading.closest("section");
    expect(detail).not.toBeNull();
    await waitFor(() => expect(detail).toHaveFocus());
    expect(within(detail as HTMLElement).getByText("run-2")).toBeInTheDocument();
    expect(within(detail as HTMLElement).getByText("echo hello")).toBeInTheDocument();
    expect(within(detail as HTMLElement).getByText("exit 0")).toBeInTheDocument();
    expect(within(detail as HTMLElement).getByText("1.5 s")).toBeInTheDocument();
    expect(within(detail as HTMLElement).getByText("docs")).toBeInTheDocument();
    const retained = within(detail as HTMLElement).getByText(/^This is the record the history kept\./);
    expect(retained).toBeInTheDocument();
    // Runs keeps metadata only; the live task Run window owns observed output, so the history
    // must not claim that only a just-finished Tools run can show output.
    expect(retained).toHaveTextContent("Runs keeps metadata only");
    expect(retained).not.toHaveTextContent(/only for a run that has just finished/);

    fireEvent.click(within(detail as HTMLElement).getByRole("button", { name: "Close" }));

    expect(screen.queryByRole("heading", { name: "Command" })).not.toBeInTheDocument();
    expect(screen.queryByText("run-2")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "echo hello" })).toBeInTheDocument();
    expect(called("runs.get")).toHaveLength(1);
  });

  it("returns focus to the selected history command when Escape closes its inspector", async () => {
    mocked.mockImplementation(async (_grant, name) => {
      if (name === "runs.list") return JSON.stringify([HELLO]);
      if (name === "runs.get") return JSON.stringify(HELLO);
      throw new Error(`unexpected ${name}`);
    });
    render(<RunsPage grant={GRANT} />);
    const opener = await screen.findByRole("button", { name: "echo hello" });
    fireEvent.click(opener);
    const detail = await screen.findByRole("region", { name: "Run record" });
    // The record takes focus in a passive effect, which React flushes on a scheduler task after
    // the commit; `findByRole` resolves as soon as the element is in the DOM. Wait for the focus
    // instead of racing that task - a real focus regression still fails here on timeout.
    await waitFor(() => expect(detail).toHaveFocus());
    fireEvent.keyDown(detail, { key: "Escape" });
    expect(screen.queryByRole("region", { name: "Run record" })).not.toBeInTheDocument();
    expect(opener).toHaveFocus();
    expect(opener).toHaveAttribute("aria-expanded", "false");
    expect(called("runs.get")).toHaveLength(1);
  });

  it("keeps the inspector closed when its pending replacement record arrives", async () => {
    let resolveNext!: (value: string) => void;
    const pending = new Promise<string>((resolve) => { resolveNext = resolve; });
    mocked.mockImplementation(async (_grant, name, args) => {
      if (name === "runs.list") return JSON.stringify([HELLO, CARGO]);
      if (name === "runs.get") return args.id === "run-2" ? JSON.stringify(HELLO) : pending;
      throw new Error(`unexpected ${name}`);
    });
    render(<RunsPage grant={GRANT} />);
    fireEvent.click(await screen.findByRole("button", { name: "echo hello" }));
    const detail = await screen.findByRole("region", { name: "Run record" });
    const nextOpener = screen.getByRole("button", { name: "cargo test" });
    fireEvent.click(nextOpener);
    fireEvent.click(within(detail).getByRole("button", { name: "Close" }));
    expect(nextOpener).toHaveFocus();
    await act(async () => { resolveNext(JSON.stringify(CARGO)); await pending; });
    expect(screen.queryByRole("region", { name: "Run record" })).not.toBeInTheDocument();
    expect(nextOpener).toHaveAttribute("aria-disabled", "false");
  });

  it("hands off to Terminal without sending a run from history, and has no link to a retired page", async () => {
    mocked.mockResolvedValue(JSON.stringify([]));
    const onOpenTerminal = vi.fn();
    render(<RunsPage grant={GRANT} onOpenTerminal={onOpenTerminal} />);
    await screen.findByText(EMPTY_NOTE);
    expect(screen.queryByRole("link", { name: /Run a command/ })).not.toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "Open Terminal" })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Open Terminal" }));
    expect(onOpenTerminal).toHaveBeenCalledTimes(1);
    expect(called("runs.exec")).toHaveLength(0);
  });

  it("dates a record's Started with the local instant and the exact moment in its title", async () => {
    // Local instants, so the assertions do not depend on the machine's timezone: `format.ts` is the
    // expected clock, the same helpers the page paints with.
    const startedAt = new Date(2026, 10, 4, 9, 41, 5).getTime();
    const now = new Date(2026, 10, 4, 10, 0, 0).getTime();
    const record: RunRecord = { ...HELLO, started_at_ms: startedAt };
    mocked.mockImplementation(async (_grant, name) => {
      if (name === "runs.list") return JSON.stringify([record]);
      if (name === "runs.get") return JSON.stringify(record);
      throw new Error(`the test did not expect ${name}`);
    });
    const nowSpy = vi.spyOn(Date, "now").mockReturnValue(now);

    try {
      const view = render(<RunsPage grant={GRANT} />);
      fireEvent.click(await screen.findByRole("button", { name: "echo hello" }));

      const heading = await screen.findByRole("heading", { name: "Command" });
      const detail = heading.closest("section") as HTMLElement;
      const facts = detail.querySelector("dl.facts") as HTMLElement;
      const started = within(facts).getByText("Started").nextElementSibling as HTMLElement;
      const time = started.querySelector("time") as HTMLTimeElement;

      // THE INSTANT AND ITS EXACT MOMENT. The visible text is the console's local day and clock;
      // `title` is `exactMoment` (local to the second plus the UTC ISO instant) and `dateTime` is
      // the UTC instant itself — the audit's "no title/datetime" is the bug this asserts gone.
      expect(time).not.toBeNull();
      expect(time).toHaveTextContent(`${isoDate(startedAt)} ${clockTime(startedAt)}`);
      expect(time).toHaveAttribute("title", exactMoment(startedAt));
      expect(time).toHaveAttribute("dateTime", new Date(startedAt).toISOString());
      expect(started).toHaveTextContent(
        `${isoDate(startedAt)} ${clockTime(startedAt)} · ${age(now - startedAt)} ago`
      );

      // SIX SECONDS LATER THE INSTANT IS THE SAME. The audit measured `21m 04s ago` become
      // `21m 11s ago` six seconds later; the age may move with the clock, the start may not.
      nowSpy.mockReturnValue(now + 6_000);
      view.rerender(<RunsPage grant={GRANT} />);
      expect(started.querySelector("time")).toHaveTextContent(
        `${isoDate(startedAt)} ${clockTime(startedAt)}`
      );
      expect(started.querySelector("time")).toHaveAttribute("title", exactMoment(startedAt));
      expect(started).toHaveTextContent(`${age(now + 6_000 - startedAt)} ago`);
    } finally {
      nowSpy.mockRestore();
    }
  });

  it("opens a long run on its short command, with the facts above the full line behind a toggle", async () => {
    mocked.mockImplementation(async (_grant, name) => {
      if (name === "runs.list") return JSON.stringify([LONG_RUN]);
      if (name === "runs.get") return JSON.stringify(LONG_RUN);
      throw new Error(`the test did not expect ${name}`);
    });

    render(<RunsPage grant={GRANT} onOpenTerminal={() => undefined} />);
    fireEvent.click(await screen.findByRole("button", { name: /^powershell\.exe/ }));

    const heading = await screen.findByRole("heading", { name: "Command" });
    const detail = heading.closest("section") as HTMLElement;
    expect(detail).not.toBeNull();
    const facts = detail.querySelector("dl.facts") as HTMLElement;
    const command = detail.querySelector("#runs-detail-command-text") as HTMLElement;
    const line = commandLine(LONG_RUN);
    const short = shortCommand(line);

    // THE RECORD IS 1,190 PX OF BASE64 NO LONGER: it paints the short form and states the count.
    expect(line).toHaveLength(4_590);
    expect(short).toHaveLength(110);
    expect(short.endsWith("…")).toBe(true);
    expect(within(detail).getByText(short)).toBeInTheDocument();
    expect(within(detail).queryByText(line)).not.toBeInTheDocument();
    expect(within(detail).getByText("4,481 of 4,590 characters hidden.")).toBeInTheDocument();

    // THE FACTS ARE ABOVE THE COMMAND, and the command is above its own full line: exit/duration/
    // started cannot be pushed off the screen by the 4,590 characters below them.
    expect(facts).not.toBeNull();
    expect(command).not.toBeNull();
    expect(facts.compareDocumentPosition(heading) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(
      facts.compareDocumentPosition(command) & Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy();
    expect(within(facts).getByText("exit 1")).toBeInTheDocument();
    expect(within(facts).getByText("1m 01s")).toBeInTheDocument();
    expect(within(facts).getByText("Started")).toBeInTheDocument();

    const toggle = within(detail).getByRole("button", { name: "Show full command" });
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    fireEvent.click(toggle);

    // THE FULL LINE IS REACHABLE ON REQUEST, unchanged, and still after the facts.
    const full = await within(detail).findByText(line);
    expect(full.tagName).toBe("P");
    expect(within(detail).getByRole("button", { name: "Hide full command" })).toHaveAttribute(
      "aria-expanded",
      "true"
    );
    expect(facts.compareDocumentPosition(full) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("keeps a short command whole: no toggle and no hidden count", async () => {
    mocked.mockImplementation(async (_grant, name) => {
      if (name === "runs.list") return JSON.stringify([HELLO]);
      if (name === "runs.get") return JSON.stringify(HELLO);
      throw new Error(`the test did not expect ${name}`);
    });

    render(<RunsPage grant={GRANT} />);
    fireEvent.click(await screen.findByRole("button", { name: "echo hello" }));

    const heading = await screen.findByRole("heading", { name: "Command" });
    const detail = heading.closest("section") as HTMLElement;
    expect(detail.querySelector("#runs-detail-command-text")).toHaveTextContent("echo hello");
    expect(
      within(detail).queryByRole("button", { name: "Show full command" })
    ).not.toBeInTheDocument();
    expect(within(detail).queryByText(/characters hidden/)).not.toBeInTheDocument();
  });

  it("checking a status shows accepted without a result", async () => {
    // An accept is boot-scoped: the panel states the observed fact and the mapped limitation, never
    // an exit, a finished verdict or a button that would run the command again.
    statusRead.mockResolvedValue(ACCEPTED_STATUS);
    mocked.mockImplementation(async (_grant, name) => {
      if (name === "runs.list") return JSON.stringify([HELLO]);
      if (name === "runs.get") return JSON.stringify(HELLO);
      throw new Error(`the test did not expect ${name}`);
    });

    render(<RunsPage grant={GRANT} />);
    fireEvent.click(await screen.findByRole("button", { name: "echo hello" }));
    const detail = await screen.findByRole("region", { name: "Run record" });

    fireEvent.click(within(detail).getByRole("button", { name: "Check status" }));

    const panel = await within(detail).findByRole("region", { name: "Run status" });
    expect(panel).toHaveTextContent(runStateSentence("accepted"));
    expect(panel).toHaveTextContent(runLimitation("accepted"));
    expect(statusRead).toHaveBeenCalledTimes(1);
    expect(statusRead).toHaveBeenCalledWith(GRANT, "run-2");
    // The record itself has an exit; the status of an accepted run must not borrow it.
    expect(panel.textContent).not.toMatch(/exit\s*-?\d/i);
    expect(within(panel).queryByRole("button", { name: /retry|check again|run again/i })).not.toBeInTheDocument();
  });

  it("a status row has no command no output and no path", async () => {
    statusRead.mockResolvedValue({ ...ACCEPTED_STATUS, id: "run-status" });
    mocked.mockImplementation(async (_grant, name) => {
      if (name === "runs.list") return JSON.stringify([STATUS_RECORD]);
      if (name === "runs.get") return JSON.stringify(STATUS_RECORD);
      throw new Error(`the test did not expect ${name}`);
    });

    render(<RunsPage grant={GRANT} />);
    fireEvent.click(await screen.findByRole("button", { name: /echo first/ }));
    const detail = await screen.findByRole("region", { name: "Run record" });
    // Sanity: the command and the path really are in the record — only the status panel drops them.
    expect(detail.textContent).toContain(MULTILINE_COMMAND);
    expect(detail.textContent).toContain("/tmp/status-check");

    fireEvent.click(within(detail).getByRole("button", { name: "Check status" }));

    const panel = await within(detail).findByRole("region", { name: "Run status" });
    expect(panel.textContent).not.toContain(MULTILINE_COMMAND);
    expect(panel.textContent).not.toContain("echo first");
    // The third command line must not leak as its own node. The fixed caveat legitimately says
    // "a second process", so a bare substring check here would forbid honest contract copy.
    expect([...panel.querySelectorAll("p")].some((p) => p.textContent?.trim() === "second")).toBe(false);
    expect(panel.textContent).not.toContain("/tmp");
    expect(panel.textContent).not.toMatch(/stdout|stderr|output/i);
    expect(panel.querySelector("pre, textarea, input")).toBeNull();
    expect(within(panel).queryByRole("textbox")).not.toBeInTheDocument();
    expect(panel.textContent).not.toMatch(/exit\s*-?\d/i);
  });

  it("no background status polling is started", async () => {
    statusRead.mockResolvedValue(ACCEPTED_STATUS);
    mocked.mockImplementation(async (_grant, name) => {
      if (name === "runs.list") return JSON.stringify([HELLO]);
      if (name === "runs.get") return JSON.stringify(HELLO);
      throw new Error(`the test did not expect ${name}`);
    });

    render(<RunsPage grant={GRANT} />);
    fireEvent.click(await screen.findByRole("button", { name: "echo hello" }));
    const detail = await screen.findByRole("region", { name: "Run record" });

    vi.useFakeTimers();
    try {
      await act(async () => {
        fireEvent.click(within(detail).getByRole("button", { name: "Check status" }));
      });
      // Three minutes of clock: a poller would have asked again. One press, one bounded read.
      await act(async () => { await vi.advanceTimersByTimeAsync(180_000); });
      expect(statusRead).toHaveBeenCalledTimes(1);
      expect(statusRead).toHaveBeenCalledWith(GRANT, "run-2");
      expect(within(detail).getByRole("region", { name: "Run status" })).toBeInTheDocument();
      expect(
        within(detail).queryByRole("button", { name: /retry|check again/i })
      ).not.toBeInTheDocument();
    } finally {
      vi.useRealTimers();
    }
  });

  it("discards a status answer whose record is no longer open", async () => {
    let resolveStatus!: (read: StatusRead) => void;
    const pending = new Promise<StatusRead>((resolve) => { resolveStatus = resolve; });
    statusRead.mockReturnValueOnce(pending);
    mocked.mockImplementation(async (_grant, name, args) => {
      if (name === "runs.list") return JSON.stringify([HELLO, CARGO]);
      if (name === "runs.get") {
        return JSON.stringify((args as { id: string }).id === "run-2" ? HELLO : CARGO);
      }
      throw new Error(`the test did not expect ${name}`);
    });

    render(<RunsPage grant={GRANT} />);
    fireEvent.click(await screen.findByRole("button", { name: "echo hello" }));
    const detail = await screen.findByRole("region", { name: "Run record" });
    fireEvent.click(within(detail).getByRole("button", { name: "Check status" }));
    await waitFor(() => expect(statusRead).toHaveBeenCalledTimes(1));

    // A different record supersedes the first; its late status must not land on this panel.
    fireEvent.click(screen.getByRole("button", { name: "cargo test" }));
    const next = await screen.findByRole("region", { name: "Run record" });
    await waitFor(() => expect(within(next).getByText("cargo test")).toBeInTheDocument());
    await act(async () => { resolveStatus(ACCEPTED_STATUS); await pending; });

    expect(within(next).queryByRole("region", { name: "Run status" })).not.toBeInTheDocument();
    expect(statusRead).toHaveBeenCalledTimes(1);
  });

  it("a stale record cannot leak a status answer into the record replacing it", async () => {
    // The old card stays on screen while runs.get(new) is pending. A press there used to start a
    // status ticket NEWER than the clear at admission, so its answer was not stale by gate and
    // survived into the new record's panel. The control must not be available in that window.
    const runA: RunRecord = { ...HELLO, id: "run-a", command: "echo a", args: [] };
    const runB: RunRecord = { ...CARGO, id: "run-b", command: "echo b", args: [] };
    let resolveB!: (value: string) => void;
    const pendingB = new Promise<string>((resolve) => { resolveB = resolve; });
    mocked.mockImplementation(async (_grant, name, args) => {
      if (name === "runs.list") return JSON.stringify([runA, runB]);
      if (name === "runs.get") {
        return (args as { id: string }).id === "run-a" ? JSON.stringify(runA) : pendingB;
      }
      throw new Error(`the test did not expect ${name}`);
    });
    statusRead.mockResolvedValue({
      state: "no_such_run",
      id: "run-a",
      exit_code: null,
      truncated: false,
      pruned: false,
      history_recorded: false,
      next_action: "LEAKED_NEXT_ACTION"
    });

    render(<RunsPage grant={GRANT} />);
    fireEvent.click(await screen.findByRole("button", { name: "echo a" }));
    const oldCard = await screen.findByRole("region", { name: "Run record" });
    await waitFor(() => expect(within(oldCard).getByText("run-a")).toBeInTheDocument());

    fireEvent.click(screen.getByRole("button", { name: "echo b" }));
    const check = within(oldCard).getByRole("button", { name: "Check status" });
    expect(check).toBeDisabled();
    fireEvent.click(check);
    expect(statusRead).not.toHaveBeenCalled();

    await act(async () => { resolveB(JSON.stringify(runB)); await pendingB; });
    const newCard = await screen.findByRole("region", { name: "Run record" });
    await waitFor(() => expect(within(newCard).getByText("echo b")).toBeInTheDocument());
    expect(screen.queryByText("LEAKED_NEXT_ACTION")).not.toBeInTheDocument();
    expect(within(newCard).queryByRole("region", { name: "Run status" })).not.toBeInTheDocument();
  });

  it("shows the verbatim status limitation copy, never a reworded sentence", async () => {
    // RUN_LIMITATIONS is the only source. The replayed sentence is the fourth constant; it belongs
    // to a replay wire answer and is asserted absent on a real terminal result in the next test.
    const cases: Array<{ read: StatusRead; copy: string }> = [
      { read: ACCEPTED_STATUS, copy: RUN_LIMITATIONS.accepted },
      { read: { ...ACCEPTED_STATUS, state: "unknown" }, copy: RUN_LIMITATIONS.unknown },
      {
        read: {
          ...ACCEPTED_STATUS,
          state: "no_such_run",
          next_action: "Check the run history for another id"
        },
        copy: RUN_LIMITATIONS.finalRecord
      }
    ];
    for (const { read, copy } of cases) {
      const { panel, view } = await openStatus(read);
      // Byte-exact: the DOM text contains the imported constant itself, not an abbreviation.
      expect(panel.textContent).toContain(copy);
      expect(panel.textContent?.includes(copy)).toBe(true);
      view.unmount();
    }
    expect(RUN_LIMITATIONS.unknown).toContain("The result is not confirmed:");
    expect(RUN_LIMITATIONS.finalRecord).toContain("runs.get");
    expect(runLimitation("running")).toBe("");
  });

  it("a terminal status answer shows its next action and only an observed exit", async () => {
    const noSuch: StatusRead = {
      ...ACCEPTED_STATUS,
      state: "no_such_run",
      exit_code: null,
      next_action: "Check the run history for another id"
    };
    {
      const { panel, view } = await openStatus(noSuch);
      expect(panel.textContent).toContain(runStateSentence("no_such_run"));
      expect(panel.textContent).toContain(noSuch.next_action as string);
      expect(panel.textContent).toContain(RUN_LIMITATIONS.finalRecord);
      expect(panel.textContent).not.toMatch(/exit\s*-?\d/i);
      view.unmount();
    }
    for (const state of ["accepted", "unknown", "running"] as const) {
      const { panel, view } = await openStatus({ ...ACCEPTED_STATUS, state });
      expect(panel.textContent).not.toMatch(/exit\s*-?\d/i);
      if (state === "running") expect(panel.textContent).not.toContain(RUN_LIMITATIONS.replayed);
      view.unmount();
    }
    {
      const { panel, view } = await openStatus({ ...ACCEPTED_STATUS, state: "succeeded", exit_code: 0 });
      expect(panel.textContent).toContain("Observed exit 0");
      // The replay caveat never replaces a durable observed result.
      expect(panel.textContent).not.toContain(RUN_LIMITATIONS.replayed);
      expect(panel.textContent).not.toContain(RUN_LIMITATIONS.unknown);
      view.unmount();
    }
    {
      const { panel, view } = await openStatus({ ...ACCEPTED_STATUS, state: "failed", exit_code: 2 });
      expect(panel.textContent).toContain("Observed exit 2");
      view.unmount();
    }
    {
      // A result state with no confirmed exit cannot print one.
      const { panel, view } = await openStatus({ ...ACCEPTED_STATUS, state: "succeeded", exit_code: null });
      expect(panel.textContent).not.toContain("Observed exit");
      view.unmount();
    }
  });

  it("the_history_status_card_shows_the_same_full_limitation", async () => {
    const { panel, view } = await openStatus(ACCEPTED_STATUS);
    const details = panel.querySelectorAll('[data-run-limit="history"]');
    expect(details).toHaveLength(1);
    const detail = details[0];
    expect(detail.textContent).toBe(runLimitDetail("accepted"));
    // The accepted stable sentence then the three resolved variants, in that fixed order.
    expect(detail.textContent).toBe(
      [
        RUN_LIMIT_DETAILS.accepted,
        RUN_LIMIT_DETAILS.dedupe,
        RUN_LIMIT_DETAILS.exit,
        RUN_LIMIT_DETAILS.worker
      ].join(" ")
    );
    // The short state sentence stays alongside the disclosure, but no exit box is added.
    expect(panel.textContent).toContain(runStateSentence("accepted"));
    expect(panel.textContent).not.toContain("Observed exit");
    view.unmount();
  });

  it("a_terminal_history_row_has_no_detail", async () => {
    for (const read of [
      { ...ACCEPTED_STATUS, state: "succeeded" as const, exit_code: 0 },
      { ...ACCEPTED_STATUS, state: "failed" as const, exit_code: 2 },
      { ...ACCEPTED_STATUS, state: "no_such_run" as const, exit_code: null }
    ]) {
      const { panel, view } = await openStatus(read);
      expect(panel.querySelector('[data-run-limit="history"]')).toBeNull();
      expect(panel.textContent).not.toContain(RUN_LIMIT_DETAILS.dedupe);
      view.unmount();
    }
  });

  it("reports the loaded history count and keeps a hidden page's selection without refetching", async () => {
    mocked.mockImplementation(async (_grant, name) => {
      if (name === "runs.list") return JSON.stringify([HELLO, CARGO]);
      if (name === "runs.get") return JSON.stringify(HELLO);
      throw new Error(`the test did not expect ${name}`);
    });
    const onCountChange = vi.fn();
    const view = render(<RunsPage grant={GRANT} onCountChange={onCountChange} />);
    fireEvent.click(await screen.findByRole("button", { name: "echo hello" }));
    await screen.findByRole("region", { name: "Run record" });
    await waitFor(() => expect(onCountChange).toHaveBeenLastCalledWith(2));

    view.rerender(<RunsPage grant={GRANT} onCountChange={onCountChange} hidden />);
    expect(view.container.querySelector(".runs-page")).toHaveAttribute("hidden");
    expect(view.container.querySelector(".runs-detail")).not.toBeNull();
    expect(called("runs.list")).toHaveLength(1);
    expect(called("runs.get")).toHaveLength(1);

    view.rerender(<RunsPage grant={GRANT} onCountChange={onCountChange} hidden={false} />);
    expect(view.container.querySelector(".runs-page")).not.toHaveAttribute("hidden");
    expect(view.container.querySelector(".runs-detail")).not.toBeNull();
    expect(called("runs.list")).toHaveLength(1);

    // Going offline clears the history and makes the count unknown instead of keeping a stale badge.
    view.rerender(<RunsPage grant={GRANT} deviceOnline={false} onCountChange={onCountChange} />);
    await waitFor(() => expect(onCountChange).toHaveBeenLastCalledWith(null));
  });

  it("reports zero for an empty history and stays unknown until the first read lands", async () => {
    let resolveList!: (value: string) => void;
    const pending = new Promise<string>((resolve) => {
      resolveList = resolve;
    });
    mocked.mockReturnValueOnce(pending);
    const onCountChange = vi.fn();
    render(<RunsPage grant={GRANT} onCountChange={onCountChange} />);
    await waitFor(() => expect(onCountChange).toHaveBeenLastCalledWith(null));
    expect(onCountChange.mock.calls.some(([count]) => typeof count === "number")).toBe(false);

    await act(async () => {
      resolveList("[]");
      await pending;
    });
    await waitFor(() => expect(onCountChange).toHaveBeenLastCalledWith(0));
  });
});

describe("RunsPage Chinese locale", () => {
  afterEach(() => {
    resetLocaleForTest("en");
  });

  it("renders the heading, empty state and actions in Chinese", async () => {
    resetLocaleForTest("zh");
    mocked.mockImplementation(async (_grant, name) => {
      if (name === "runs.list") return JSON.stringify([]);
      throw new Error(`the test did not expect ${name}`);
    });
    render(<RunsPage grant={GRANT} onOpenTerminal={() => undefined} />);
    expect(await screen.findByRole("heading", { name: "运行历史" })).toBeInTheDocument();
    expect(
      await screen.findByText(
        "这台电脑上还没有运行记录。Runs 只读显示运行历史；要运行命令，请使用终端。本页请求最新的 20 条运行，而机器保留的历史比这更多。"
      )
    ).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "最近的运行" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "打开终端" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "刷新历史" })).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "运行记录" })).toBeInTheDocument();
  });
});
