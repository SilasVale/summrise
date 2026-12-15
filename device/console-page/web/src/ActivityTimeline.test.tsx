// ux-interaction-a11y.md F3: exactly one aria-current (page/true) marker per document; selection uses aria-pressed/expanded.
// Copy expectation updated per ux-copy-audit.md #6, #8; ux-audit-console.md P2.
import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AuditLine, AuditSource, Device, TokenMeta } from "./api";
import { ActivityTimeline, timelineRowKey } from "./ActivityTimeline";
import { machineCallRows, machineCounts } from "./machineRows";
import { exactMoment } from "./format";
import { restoreGlobal } from "./test/dom";
import { resetJournalRows } from "./useJournalRow";

// The opened record's read-back is the only request the timeline makes on a click. A test that opens
// a proxied call names its answer; every other test never asks, because no line it draws carries a
// machine sequence.
const apiMocks = vi.hoisted(() => ({ journalRead: vi.fn() }));
vi.mock("./api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./api")>();
  return { ...actual, api: { ...actual.api, journalRead: apiMocks.journalRead } };
});

// The timeline is the proof, not the summary: a row that opens must show the call as it was sent and
// what came back. A row fetched from the audit file has no such body and must say why rather than
// draw an empty panel — the two cases look alike in the list and differ exactly here.

function line(overrides: Partial<AuditLine> = {}): AuditLine {
  return {
    ts_ms: Date.UTC(2026, 10, 5, 9, 0, 0),
    kind: "mcp",
    device_id: null,
    tool: null,
    detail: null,
    status: 200,
    ...overrides
  };
}

const alpha = "device-alpha-0123456789ab";
const beta = "device-beta-0123456789ab";

// A device id is 64 hex characters. The audit's two retired ids are the shape `machineOptions` may
// call an old id (audit-39 F2); a hostname is not.
const retiredHex = "fe209fc2c119e368ee8e36eeb211984e07ab99a4c867d984f71b23562f797d82";
const goneHex = "deadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeef";

const devices: Device[] = [
  { id: alpha, name: "Alpha", online: true, version: "1.0.0", last_seen_ms: 1 },
  { id: beta, name: "Beta", online: false, version: null, last_seen_ms: null }
];

const fromAlpha = line({
  ts_ms: Date.UTC(2026, 10, 5, 9, 0, 0),
  device_id: alpha,
  sentence: "Read notes.txt",
  tool: "files.read",
  detail: "notes.txt"
});

const fromBeta = line({
  ts_ms: Date.UTC(2026, 10, 5, 9, 1, 0),
  device_id: beta,
  sentence: "Ran a command",
  tool: "runs.exec",
  detail: "exit 0"
});

const tokenA = "a".repeat(64);
const tokens: TokenMeta[] = [
  {
    id: tokenA,
    name: "laptop-dsh",
    device_id: alpha,
    tools: ["files.read"],
    allow_destructive: false,
    created_at_ms: 1
  }
];

/** The evidence panel, which exists only while the row that carries it is open. */
function evidencePanel(): HTMLElement {
  const panel = document.querySelector<HTMLElement>(".evidence");
  expect(panel).not.toBeNull();
  return panel as HTMLElement;
}

/** Open the only closed row on the page; the row itself is the control. */
function openRow() {
  // Scoped to the record: the filter disclosure is another aria-expanded control.
  fireEvent.click(within(screen.getByRole("region", { name: "Evidence" })).getByRole("button", { expanded: false }));
}

describe("A3 selected activity evidence", () => {
  const first = { ...fromAlpha, evidence: { path: "inspector-first.txt" } };
  const second = { ...fromBeta, evidence: { path: "inspector-second.txt" } };
  const rowButton = (sentence: string) => screen.getByText(sentence).closest("button") as HTMLButtonElement;

  it("keeps one selected record in a separate inspector and replaces its evidence", () => {
    render(<ActivityTimeline lines={[second, first]} devices={devices} />);
    const firstButton = rowButton("Read notes.txt");
    const secondButton = rowButton("Ran a command");
    fireEvent.click(firstButton);

    const inspector = screen.getByRole("complementary", { name: "Selected activity evidence" });
    const record = screen.getByRole("region", { name: "Evidence" });
    expect(within(inspector).getByText("inspector-first.txt")).toBeInTheDocument();
    expect(within(record).queryByText("inspector-first.txt")).not.toBeInTheDocument();
    expect(firstButton).toHaveAttribute("aria-expanded", "true");

    fireEvent.click(secondButton);
    expect(within(inspector).queryByText("inspector-first.txt")).not.toBeInTheDocument();
    expect(within(inspector).getByText("inspector-second.txt")).toBeInTheDocument();
    expect(firstButton).not.toHaveAttribute("aria-expanded", "true");
    expect(secondButton).toHaveAttribute("aria-expanded", "true");
    // One expanded row in the record; the filter disclosure is the page's other one.
    expect(within(record).getAllByRole("button", { expanded: true })).toHaveLength(1);
  });

  it("closes by its control or Escape and returns focus to the selected row", () => {
    render(<ActivityTimeline lines={[first]} devices={devices} />);
    const opener = rowButton("Read notes.txt");
    fireEvent.click(opener);
    const close = screen.getByRole("button", { name: "Close evidence" });
    expect(close).toHaveFocus();
    fireEvent.click(close);
    expect(opener).toHaveFocus();
    expect(opener).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByText("inspector-first.txt")).not.toBeInTheDocument();

    fireEvent.click(opener);
    fireEvent.keyDown(screen.getByRole("button", { name: "Close evidence" }), { key: "Escape" });
    expect(opener).toHaveFocus();
    expect(screen.queryByRole("button", { name: "Close evidence" })).not.toBeInTheDocument();
  });

  it("contains phone keyboard focus and dismisses the evidence sheet with Escape", () => {
    const descriptor = Object.getOwnPropertyDescriptor(window, "matchMedia");
    Object.defineProperty(window, "matchMedia", {
      configurable: true,
      value: vi.fn((query: string) => ({ matches: query.includes("max-width"), addEventListener: vi.fn(), removeEventListener: vi.fn() }))
    });
    try {
      render(<ActivityTimeline lines={[{ ...first, token_id: tokenA }]} devices={devices} tokens={tokens} onManageToken={vi.fn()} />);
      const opener = rowButton("Read notes.txt");
      fireEvent.click(opener);
      const inspector = screen.getByRole("dialog", { name: "Selected activity evidence" });
      expect(inspector).toHaveAttribute("aria-modal", "true");
      const close = within(inspector).getByRole("button", { name: "Close evidence" });
      const manage = within(inspector).getByRole("button", { name: "Manage" });
      expect(close).toHaveFocus();
      fireEvent.keyDown(close, { key: "Tab", shiftKey: true });
      expect(manage).toHaveFocus();
      fireEvent.keyDown(manage, { key: "Tab" });
      expect(close).toHaveFocus();
      fireEvent.keyDown(close, { key: "Escape" });
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
      expect(opener).toHaveFocus();
    } finally {
      restoreGlobal(window, "matchMedia", descriptor);
    }
  });

  it("drops hidden or unavailable selection without moving focus away from the search", () => {
    const { rerender } = render(<ActivityTimeline lines={[second, first]} devices={devices} />);
    fireEvent.click(rowButton("Read notes.txt"));
    expect(within(screen.getByRole("complementary", { name: "Selected activity evidence" })).getByText("inspector-first.txt")).toBeInTheDocument();
    const search = screen.getByRole("searchbox", { name: "Search activity" });
    search.focus();
    fireEvent.change(search, { target: { value: "runs.exec" } });
    expect(search).toHaveFocus();
    expect(screen.queryByText("inspector-first.txt")).not.toBeInTheDocument();
    fireEvent.change(search, { target: { value: "" } });
    expect(screen.queryByRole("button", { name: "Close evidence" })).not.toBeInTheDocument();

    fireEvent.click(rowButton("Read notes.txt"));
    rerender(<ActivityTimeline lines={[second, first]} devices={devices} loading loadingMachine="Beta" />);
    expect(screen.queryByText("inspector-first.txt")).not.toBeInTheDocument();
    expect(screen.getByRole("status")).toHaveAccessibleName("Reading Beta's window…");
  });
});

describe("ActivityTimeline stretches", () => {
  it("says what the stretch that just ended held", () => {
    // Three calls inside a minute, then a gap of 61 s, then one more: the boundary is derived from the
    // same rule that draws the hairline, and the label reports the rows above it, nothing invented.
    // Newest first, as the page hands them over: one stretch of three calls a minute wide, then a
    // 61 s gap, then a lone call.
    const start = Date.UTC(2026, 10, 5, 9, 0, 0);
    const lines = [
      line({ ts_ms: start + 60_000, device_id: alpha, sentence: "Third", tool: "files.read" }),
      line({ ts_ms: start + 30_000, device_id: alpha, sentence: "Second", tool: "files.read" }),
      line({ ts_ms: start, device_id: alpha, sentence: "First", tool: "files.read" }),
      line({ ts_ms: start - 61_000, device_id: alpha, sentence: "Older", tool: "files.read" })
    ];
    render(<ActivityTimeline lines={lines} devices={devices} />);
    expect(screen.getByText("3 lines · 1m")).toBeInTheDocument();
  });

  it("puts a long stretch's summary above its first row, and keeps no footer for it", () => {
    // The measured stretch was 470 rows and its summary arrived after them, where the only way to
    // use it was to walk the rows it described. Above a threshold the summary is the header of the
    // stretch: the next row the reader meets is the first row it counts.
    const start = Date.UTC(2026, 10, 5, 9, 0, 0);
    const long = Array.from({ length: 12 }, (_, index) =>
      line({
        ts_ms: start - index * 10_000,
        device_id: alpha,
        sentence: `Long ${index + 1}`,
        tool: "files.read"
      })
    );
    const older = line({
      ts_ms: start - 11 * 10_000 - 61_000,
      device_id: alpha,
      sentence: "Older",
      tool: "files.read"
    });
    render(<ActivityTimeline lines={[...long, older]} devices={devices} />);

    const header = document.querySelector<HTMLElement>(".timeline-stretch.is-header");
    expect(header).not.toBeNull();
    expect(header).toHaveTextContent("12 lines · 1m 50s");
    // It belongs to the list, not to the copy: the item after it is the stretch's first row.
    expect(header?.nextElementSibling).toHaveTextContent("Long 1");
    // The summary moved rather than copied: a long stretch is not summarized a second time below.
    expect(document.querySelectorAll(".timeline-stretch")).toHaveLength(1);
  });

  it("keeps a short stretch's summary inline after its rows", () => {
    // Below the threshold the old form stays: the label sits where the stretch ends, so a day of
    // short bursts still reads as boundaries without a header over every two rows.
    const start = Date.UTC(2026, 10, 5, 9, 0, 0);
    const lines = [
      line({ ts_ms: start, device_id: alpha, sentence: "Newest 1", tool: "files.read" }),
      line({ ts_ms: start - 10_000, device_id: alpha, sentence: "Newest 2", tool: "files.read" }),
      line({ ts_ms: start - 71_000, device_id: alpha, sentence: "Older 1", tool: "files.read" }),
      line({ ts_ms: start - 81_000, device_id: alpha, sentence: "Older 2", tool: "files.read" })
    ];
    render(<ActivityTimeline lines={lines} devices={devices} />);

    expect(document.querySelector(".timeline-stretch.is-header")).toBeNull();
    const footer = screen.getByText("2 lines · 10s").closest("li");
    expect(footer).not.toBeNull();
    expect(footer).not.toHaveClass("is-header");
    expect(footer?.previousElementSibling).toHaveTextContent("Newest 2");
  });

  it("draws no summary for a stretch that held one call", () => {
    // "1 call" is the row above it said again. Twenty-eight of the live page's sixty-four labels
    // were exactly that noise, so a one-call stretch is drawn without one.
    const start = Date.UTC(2026, 10, 5, 9, 0, 0);
    const lines = [
      line({ ts_ms: start, device_id: alpha, sentence: "Newest 1", tool: "files.read" }),
      line({ ts_ms: start - 10_000, device_id: alpha, sentence: "Newest 2", tool: "files.read" }),
      line({ ts_ms: start - 71_000, device_id: alpha, sentence: "Single", tool: "files.read" }),
      line({ ts_ms: start - 132_000, device_id: alpha, sentence: "Older 1", tool: "files.read" }),
      line({ ts_ms: start - 137_000, device_id: alpha, sentence: "Older 2", tool: "files.read" })
    ];
    render(<ActivityTimeline lines={lines} devices={devices} />);

    expect(screen.queryByText("1 call")).toBeNull();
    // The stretch above it keeps its summary: only the one-call label is dropped.
    expect(screen.getByText("2 lines · 10s")).toBeInTheDocument();
    expect(screen.getByText("Single")).toBeInTheDocument();
  });
});

describe("ActivityTimeline ids the fleet no longer lists", () => {
  it("dates a 64-hex id the fleet no longer lists as an old id", () => {
    // An id is 64 hex characters. A value of that shape that the fleet does not list is a retired
    // id: the line is real, so it keeps a chip — dated by its newest line, not called a machine.
    const ghost = line({
      ts_ms: Date.UTC(2026, 10, 5, 9, 5, 0),
      device_id: retiredHex,
      sentence: "Listed the plugins",
      tool: "plugins.list"
    });
    render(
      <ActivityTimeline
        lines={[ghost]}
        devices={devices}
        nowMs={Date.UTC(2026, 10, 5, 9, 10, 0)}
      />
    );
    const group = screen.getByRole("group", { name: "Filter by machine" });
    expect(within(group).queryByText(/unknown machine/)).toBeNull();
    const chip = within(group).getByRole("button", {
      name: "old id · fe209fc2c119… · 5m ago"
    });
    expect(chip).toHaveAttribute(
      "title",
      `not in the fleet: ${retiredHex}; newest line 5m ago`
    );
    expect(screen.getByText("Listed the plugins")).toBeInTheDocument();
  });

  it("matches a refusal's device name to the machine that carries it", () => {
    // audit-39 F2: a 403 `device_not_permitted` records the requested machine's *name* in
    // `device_id`. The fleet knows DESKTOP-84T3LIN, so the row is that machine's; a second chip
    // reading `old id · DESKTOP-84T3… · 37m ago` with `not in the fleet: DESKTOP-84T3LIN` called a
    // live machine retired on the page whose job is the record.
    const now = Date.UTC(2026, 10, 5, 9, 10, 0);
    const named: Device[] = [{ ...devices[0], name: "DESKTOP-84T3LIN" }, devices[1]];
    const deny = line({
      ts_ms: now - 37 * 60_000,
      device_id: "DESKTOP-84T3LIN",
      sentence: "Refused a request",
      detail: "device_not_permitted",
      status: 403
    });
    render(<ActivityTimeline lines={[deny, fromBeta]} devices={named} nowMs={now} />);

    const group = screen.getByRole("group", { name: "Filter by machine" });
    // The machine has one chip, under its fleet id; nothing calls it retired or absent.
    expect(within(group).queryByText(/old id/)).toBeNull();
    for (const chip of within(group).getAllByRole("button")) {
      expect(chip.getAttribute("title") ?? "").not.toContain("not in the fleet");
    }
    const chip = within(group).getByRole("button", { name: "DESKTOP-84T3LIN" });
    expect(chip).toHaveAttribute("title", alpha);
    // The row is that machine's, named by the fleet rather than by a truncated denial.
    const row = screen.getByText("Refused a request").closest("li");
    expect(row?.querySelector(".timeline-machine")).toHaveTextContent("DESKTOP-84T3LIN");
    // Pressing the machine's chip scopes to it: its refusal stays, the other machine's row goes.
    fireEvent.click(chip);
    expect(chip).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByText("Refused a request")).toBeInTheDocument();
    expect(screen.queryByText("Ran a command")).not.toBeInTheDocument();
  });

  it("leaves a name the fleet does not carry to the record, not to an old id", () => {
    // The other half of the ruling: a name is matched to a machine the fleet has, or left in the
    // record that wrote it. It is not an id whose retired history a chip could scope.
    const unknownName = "DESKTOP-ZZZZZZZ";
    const deny = line({
      ts_ms: Date.UTC(2026, 10, 5, 9, 5, 0),
      device_id: unknownName,
      sentence: "Refused a request",
      detail: "device_not_permitted",
      status: 403
    });
    render(
      <ActivityTimeline
        lines={[deny]}
        devices={devices}
        nowMs={Date.UTC(2026, 10, 5, 9, 10, 0)}
      />
    );
    const group = screen.getByRole("group", { name: "Filter by machine" });
    expect(within(group).queryByText(/old id/)).toBeNull();
    expect(within(group).queryByRole("button", { name: new RegExp(unknownName) })).toBeNull();
    for (const chip of within(group).getAllByRole("button")) {
      expect(chip.getAttribute("title") ?? "").not.toContain(unknownName);
    }
    // The row is still the record, and it carries the name it was written with.
    const row = screen.getByText("Refused a request").closest("li");
    expect(row?.querySelector(".timeline-machine")).toHaveTextContent("DESKTOP-ZZZZ…");
  });

  it("gives the selected gone id no chip and the ux95 window's old id a dated one", () => {
    // ux95 measured this shape with the selected id deadbeefdead: the chips drew
    // `unknown machine · deadbeefdead` (the fallback's id) and `unknown machine · fe209…`
    // (an old audit line). The fallback sentence is the only place the selected id is named; the
    // line-derived id keeps a scope but says it is old and how old its newest line is.
    const now = Date.UTC(2026, 10, 5, 9, 0, 0);
    const gone = line({
      ts_ms: now - 300_000,
      device_id: goneHex,
      sentence: "Read a removed machine's notes",
      tool: "files.list"
    });
    const old = line({
      ts_ms: now - 120_000,
      device_id: retiredHex,
      sentence: "Refused a request",
      tool: "files.read",
      status: 403
    });
    render(<ActivityTimeline lines={[gone, old]} devices={devices} goneId={goneHex} nowMs={now} />);

    const group = screen.getByRole("group", { name: "Filter by machine" });
    expect(within(group).queryByText(/unknown machine/)).toBeNull();
    expect(within(group).queryByRole("button", { name: /deadbeef/ })).toBeNull();
    const oldChip = within(group).getByRole("button", {
      name: "old id · fe209fc2c119… · 2m ago"
    });
    expect(oldChip).toHaveAttribute(
      "title",
      `not in the fleet: ${retiredHex}; newest line 2m ago`
    );
    // Known machines are unchanged: the fleet's name, not a prefix, and the id in the title.
    expect(within(group).getByRole("button", { name: "Alpha" })).toHaveAttribute("title", alpha);
    // The rows stay, and the old id is still a scope: pressing it narrows to that id's history.
    expect(screen.getByText("Read a removed machine's notes")).toBeInTheDocument();
    fireEvent.click(oldChip);
    expect(screen.queryByText("Read a removed machine's notes")).not.toBeInTheDocument();
    expect(screen.getByText("Refused a request")).toBeInTheDocument();
    expect(oldChip).toHaveAttribute("aria-pressed", "true");
  });

  it("shows a table's old-id filter as an old id, not a missing machine", () => {
    // The table's device select offers an id the fleet does not list, so the shared filter can be
    // one while the timeline's window has no line for it. The chip that keeps that filter visible
    // must not invent an age the window cannot prove.
    render(<ActivityTimeline lines={[fromAlpha]} devices={devices} device={retiredHex} />);
    const group = screen.getByRole("group", { name: "Filter by machine" });
    expect(within(group).queryByText(/unknown machine/)).toBeNull();
    const chip = within(group).getByRole("button", { name: "old id · fe209fc2c119…" });
    expect(chip).toHaveAttribute("aria-pressed", "true");
    expect(chip).toHaveAttribute(
      "title",
      `not in the fleet: ${retiredHex}; no line in the loaded window`
    );
    expect(screen.getByText("No activity on fe209fc2c119….")).toBeInTheDocument();
  });
});

describe("ActivityTimeline channel boundaries", () => {
  it("does not draw the console's device.left and device.joined lines as rows", () => {
    // The audit holds the two moments of a channel so a fleet row can measure an absence. They are
    // console facts, not calls: the timeline is a list of work, so the boundary stays out of it.
    const left = line({
      ts_ms: Date.UTC(2026, 10, 5, 8, 0, 0),
      kind: "device",
      device_id: alpha,
      tool: "device.left",
      caller: "console",
      sentence: "The channel closed"
    });
    const joined = line({
      ts_ms: Date.UTC(2026, 10, 5, 9, 0, 0),
      kind: "device",
      device_id: alpha,
      tool: "device.joined",
      caller: "console",
      sentence: "The channel opened"
    });
    render(<ActivityTimeline lines={[joined, left, fromAlpha]} devices={devices} />);

    expect(screen.queryByText("The channel closed")).not.toBeInTheDocument();
    expect(screen.queryByText("The channel opened")).not.toBeInTheDocument();
    expect(screen.queryByText("device.left")).not.toBeInTheDocument();
    expect(screen.queryByText("device.joined")).not.toBeInTheDocument();
    expect(screen.getByText("Read notes.txt")).toBeInTheDocument();
  });
});

describe("ActivityTimeline", () => {
  it("opens a row's evidence when the row is clicked", () => {
    const run = line({
      tool: "runs.exec",
      sentence: "Ran `cargo test`",
      evidence: { command: "cargo", args: ["test"], output: "PASS 441 tests" }
    });
    render(<ActivityTimeline lines={[run]} devices={[]} />);

    expect(document.querySelector(".evidence")).toBeNull();
    openRow();

    // The command as the caller wrote it, one line, and the tail the device answered with.
    expect(screen.getByText("Command")).toBeInTheDocument();
    expect(screen.getByText("cargo test")).toBeInTheDocument();
    expect(screen.getByText("Output")).toBeInTheDocument();
    expect(screen.getByText(/PASS 441 tests/)).toBeInTheDocument();
    expect(
      within(screen.getByRole("region", { name: "Evidence" })).getByRole("button", { expanded: true })
    ).toBeInTheDocument();
  });

  it("says an audit row has no evidence instead of drawing an empty panel", () => {
    const audited = line({
      tool: "files.read",
      sentence: "Read a file",
      // A row the page fetched from /audit: the file never carried arguments, so there is nothing here.
      evidence: undefined
    });
    render(<ActivityTimeline lines={[audited]} devices={[]} />);

    openRow();

    const panel = evidencePanel();
    expect(within(panel).getByText(/comes from the audit file/)).toBeInTheDocument();
    expect(within(panel).queryByText("Command")).not.toBeInTheDocument();
    expect(within(panel).queryByText("Output")).not.toBeInTheDocument();
  });

  it("shows a failed row's status in the evidence panel", () => {
    const failed = line({
      tool: "files.read",
      sentence: "Read notes.txt",
      status: 503,
      evidence: { path: "notes.txt" }
    });
    render(<ActivityTimeline lines={[failed]} devices={[]} />);

    openRow();

    const panel = evidencePanel();
    const status = within(panel).getByText("503");
    expect(status).toHaveClass("is-bad");
    expect(within(panel).getByText("Path")).toBeInTheDocument();
    const path = within(panel).getByText("notes.txt");
    // A long value is wrapped and keeps its whole text in the tooltip rather than being clipped.
    expect(path).toHaveAttribute("title", "notes.txt");
  });

  it("says a 200 that failed is failed, and keeps the code in the evidence", () => {
    // A device's JSON-RPC error crosses the console as HTTP 200. The row used to stand on "200",
    // which reads as success; the failure's own word is what the row says, and the code is still the
    // evidence panel's fact for anyone who needs it.
    const refused = line({
      tool: "memory.search",
      sentence: "Searched its memory for `deploy`",
      status: 200,
      ok: false,
      detail: "jsonrpc error -32002",
      caller: "client"
    });
    render(<ActivityTimeline lines={[refused]} devices={[]} />);

    const row = document.querySelector<HTMLElement>(".timeline-row");
    expect(row).not.toBeNull();
    expect(within(row as HTMLElement).getByText("failed")).toBeInTheDocument();
    expect(within(row as HTMLElement).queryByText("200")).toBeNull();

    openRow();

    expect(within(evidencePanel()).getByText("200")).toBeInTheDocument();
    expect(within(evidencePanel()).getByText("jsonrpc error -32002")).toBeInTheDocument();
  });

  it("says a tool-level 424 is failed and keeps the reason", () => {
    // A tool that answers isError is a failed call, and the console records it as 424. The row must
    // say "failed" and keep the device's reason in the evidence, because that is the same fact the
    // audit line and the run form name.
    const refused = line({
      tool: "runs.exec",
      sentence: "Could not run the command",
      status: 424,
      ok: false,
      detail: "runs.exec: program not found",
      caller: "client"
    });
    render(<ActivityTimeline lines={[refused]} devices={[]} />);

    const row = document.querySelector<HTMLElement>(".timeline-row");
    expect(row).not.toBeNull();
    expect(within(row as HTMLElement).getByText("failed")).toBeInTheDocument();
    expect(within(row as HTMLElement).queryByText("424")).toBeNull();

    openRow();

    const panel = evidencePanel();
    expect(within(panel).getByText("424")).toBeInTheDocument();
    expect(within(panel).getByText("runs.exec: program not found")).toBeInTheDocument();
  });

  it("keeps a successful row's presentation without an outcome word", () => {
    const succeeded = line({
      tool: "files.read",
      sentence: "Read notes.txt",
      status: 200,
      ok: true,
      caller: "client"
    });
    render(<ActivityTimeline lines={[succeeded]} devices={[]} />);

    expect(document.querySelector(".timeline-outcome")).toBeNull();
    expect(screen.getByText("Read notes.txt")).toBeInTheDocument();
  });

  it("shows a run's exit facts in the evidence panel", () => {
    // A run that failed silently is a failure the output alone cannot show; the exit facts ride in
    // the evidence object the proxy built.
    const run = line({
      tool: "runs.exec",
      sentence: "Ran `false`",
      evidence: { command: "false", exit_code: 1, timed_out: false }
    });
    render(<ActivityTimeline lines={[run]} devices={[]} />);

    openRow();

    const panel = evidencePanel();
    expect(within(panel).getByText("Exit")).toBeInTheDocument();
    expect(within(panel).getByText("1")).toBeInTheDocument();
    expect(within(panel).getByText("Timed out")).toBeInTheDocument();
    expect(within(panel).getByText("no")).toBeInTheDocument();
  });

  it("names the token behind a call in the evidence panel, and offers Manage", () => {
    const onManageToken = vi.fn();
    const attributed = line({
      tool: "files.read",
      sentence: "Read notes.txt",
      caller: "client",
      token_id: tokenA,
      evidence: { path: "notes.txt" }
    });
    render(
      <ActivityTimeline
        lines={[attributed]}
        devices={[]}
        tokens={tokens}
        onManageToken={onManageToken}
      />
    );

    openRow();

    const panel = evidencePanel();
    expect(within(panel).getByText("Token").nextElementSibling).toHaveTextContent("laptop-dsh");
    fireEvent.click(within(panel).getByRole("button", { name: "Manage" }));
    expect(onManageToken).toHaveBeenCalledWith(tokenA);
  });

  it("says signed grant for a client's call with no token record", () => {
    const signed = line({
      tool: "files.read",
      sentence: "Read notes.txt",
      caller: "client",
      evidence: { path: "notes.txt" }
    });
    render(<ActivityTimeline lines={[signed]} devices={[]} tokens={[]} />);

    openRow();

    expect(evidencePanel().textContent).toContain("signed grant");
    expect(evidencePanel().textContent).not.toContain("operator session");
  });

  it("says operator session only for the console's own call", () => {
    const consoleRead = line({
      tool: "terminal.list",
      sentence: "Listed the terminal sessions",
      caller: "console",
      evidence: {}
    });
    render(<ActivityTimeline lines={[consoleRead]} devices={[]} tokens={[]} />);

    openRow();

    expect(evidencePanel().textContent).toContain("operator session");
  });

  it("fails a device refusal that came back as HTTP 200 and shows its detail", () => {    // A device's JSON-RPC error is HTTP 200, so the status alone says nothing. The live event's
    // `ok` and the device's own message are what make the row read as a refusal.
    const refused = line({
      tool: "files.read",
      sentence: "Read notes.txt",
      status: 200,
      ok: false,
      detail: "tool not permitted",
      evidence: { path: "notes.txt" }
    });
    render(<ActivityTimeline lines={[refused]} devices={[]} />);

    const dot = document.querySelector(".timeline-dot");
    expect(dot).toHaveAttribute("data-tone", "bad");

    openRow();

    const panel = evidencePanel();
    const detail = within(panel).getByText("tool not permitted");
    expect(detail).toHaveClass("is-bad");
  });

  it("opens a live row with a real button", () => {
    const run = line({
      tool: "files.read",
      sentence: "Read notes.txt",
      evidence: { path: "notes.txt" }
    });
    render(<ActivityTimeline lines={[run]} devices={[]} />);

    const button = screen.getByRole("button", { expanded: false });
    expect(button.tagName).toBe("BUTTON");
    fireEvent.click(button);
    expect(button).toHaveAttribute("aria-expanded", "true");
  });

  it("does not claim audit provenance for a live tool with no evidence", () => {
    // `host.facts` has no evidence template, so its live event carries none — but it is still a
    // live call, not a row read back from the audit file.
    const live = line({
      live: true,
      tool: "host.facts",
      sentence: "Read the machine's facts"
    });
    render(<ActivityTimeline lines={[live]} devices={[]} />);

    openRow();

    const panel = evidencePanel();
    expect(within(panel).getByText("Status")).toBeInTheDocument();
    expect(within(panel).getByText("host.facts")).toBeInTheDocument();
    expect(within(panel).queryByText(/audit file/)).not.toBeInTheDocument();
    expect(within(panel).getByText(/reports its result only/i)).toBeInTheDocument();
  });

  it("shows a captured frame, when it was taken and that memory forgets it", () => {
    // A screenshot is the one piece of evidence that cannot travel in the event: the row carries a
    // same-origin path, and the panel is where the operator finally sees the picture.
    const capture = line({
      tool: "screen.capture",
      live: true,
      sentence: "Took a screenshot of the screen",
      evidence: {
        shot: "/activity/shot/device-1/image-1",
        captured_at_ms: Date.UTC(2026, 10, 5, 9, 0, 5)
      }
    });
    render(<ActivityTimeline lines={[capture]} devices={[]} />);

    openRow();

    const panel = evidencePanel();
    const image = within(panel).getByRole("img");
    expect(image).toHaveAttribute("src", "/activity/shot/device-1/image-1");
    expect(image).toHaveAttribute("loading", "lazy");
    expect(within(panel).getByText(/^Captured at \d{2}:\d{2}:\d{2}$/)).toBeInTheDocument();
    expect(
      within(panel).getByText(/Kept in the console's memory; a restart forgets it\./)
    ).toBeInTheDocument();
  });

  it("draws no frame when a line carries no shot", () => {
    const read = line({
      tool: "files.read",
      sentence: "Read notes.txt",
      evidence: { path: "notes.txt" }
    });
    render(<ActivityTimeline lines={[read]} devices={[]} />);

    openRow();

    expect(within(evidencePanel()).queryByRole("img")).toBeNull();
  });

  it("says a frame could not be loaded rather than leaving a broken image", () => {
    const capture = line({
      tool: "screen.capture",
      live: true,
      sentence: "Took a screenshot of the screen",
      evidence: { shot: "/activity/shot/device-1/gone", captured_at_ms: Date.UTC(2026, 10, 5, 9, 0, 5) }
    });
    render(<ActivityTimeline lines={[capture]} devices={[]} />);

    openRow();

    const panel = evidencePanel();
    fireEvent.error(within(panel).getByRole("img"));

    expect(within(panel).queryByRole("img")).toBeNull();
    expect(within(panel).getByText(/could not be loaded/i)).toBeInTheDocument();
  });

  it("splits the clock for the phone rules, and keeps the age in its own element", () => {
    // The row's structure, not a `matchMedia` reading: at <=480 px the stylesheet hides the seconds
    // span and narrows the time cell, and hides only the age — the machine stays beside it.
    const ts = Date.UTC(2026, 10, 5, 9, 0, 5);
    render(
      <ActivityTimeline
        lines={[line({ ts_ms: ts, device_id: alpha, sentence: "Read notes.txt" })]}
        devices={devices}
        nowMs={ts + 60_000}
      />
    );

    const time = document.querySelector(".timeline-time");
    expect(time).not.toBeNull();
    const clock = time?.querySelector(".timeline-clock");
    const seconds = time?.querySelector(".timeline-clock-seconds");
    expect(clock).toHaveTextContent(/^\d{2}:\d{2}$/);
    expect(seconds).toHaveTextContent(/^:\d{2}$/);
    // The whole instant is still in the element and in `dateTime`; only its drawing is split.
    expect(time).toHaveTextContent(/^\d{2}:\d{2}:\d{2}$/);
    expect(time).toHaveAttribute("dateTime", new Date(ts).toISOString());

    const facts = document.querySelector(".timeline-facts");
    expect(facts?.querySelector(".timeline-age")).toHaveTextContent(/ago$/);
    expect(facts?.querySelector(".timeline-machine")).toHaveTextContent("Alpha");
  });

  it("keeps the exact moment in the clock's title, so the phone's seconds are a convenience", () => {
    // audit-43 F8: the Timeline's `<time>` had no title, so the instant was nowhere; it also drew
    // only `08:14` at 390. The seconds stay drawn now (the gate measures that), and the title is
    // the record either way.
    const ts = Date.UTC(2026, 10, 5, 9, 0, 5);
    render(
      <ActivityTimeline
        lines={[line({ ts_ms: ts, device_id: alpha, sentence: "Read notes.txt" })]}
        devices={devices}
        nowMs={ts + 8_000}
      />
    );

    const time = document.querySelector(".timeline-time") as HTMLTimeElement;
    expect(time).not.toBeNull();
    expect(time).toHaveAttribute("title", exactMoment(ts));
    expect(time).toHaveTextContent(/^\d{2}:\d{2}:\d{2}$/);
  });

  it("marks the day's head for the scroll container so it can stick", () => {
    // **THE ROW THAT STICKS IS THE DAY'S HEAD, NOT ITS HEADING (the ninety-third list).** The head now carries
    // the day's NAME and its FACTS on one line — `Today  22 calls · 15:30 → 15:34` — and the facts are the
    // heading's SIBLING so a reader who jumps by heading still hears "Today" and not a heading ending in a
    // clock range. What sticks is therefore the head; the heading is its first child.
    render(<ActivityTimeline lines={[fromAlpha]} devices={[]} nowMs={fromAlpha.ts_ms + 1_000} />);

    const label = screen.getByRole("heading", { name: "Today" });
    expect(label).toHaveClass("timeline-day-label");
    const head = label.closest(".timeline-day-head");
    expect(head, "the heading lives in the day's head").not.toBeNull();
    expect(head).toHaveClass("is-sticky");
    expect(document.querySelector(".timeline-day-label.is-sticky")).toBeNull();
  });

  it("says the day's calls are a subset when the window reaches past the cut", () => {
    // **THE ONE FACT THAT RECONCILES TWO COUNTS (the hundred-and-twentieth list).** Measured live on
    // `0.3.273-ux192`: `Today (00:00–now): 543 client calls` over `939 client calls in the loaded window · from 09:40, spanning
    // 19 h 32 m`. A reader has to subtract to learn that 09:40 + 19 h 32 m reaches past midnight; the page can
    // state the conclusion in one clause, and it does — but ONLY when the answer published the cut.
    const cut = Date.UTC(2026, 10, 5, 0, 0, 0);
    const before = line({ ts_ms: cut - 30 * 60_000, device_id: alpha, tool: "runs.exec", token_id: tokenA });
    const inside = line({ ts_ms: cut + 60 * 60_000, device_id: alpha, tool: "runs.exec", token_id: tokenA });
    render(<ActivityTimeline lines={[inside, before]} devices={devices} dayStartMs={cut} />);
    const chip = screen.getByRole("button", { name: "Clients only" });
    expect(chip).toHaveAccessibleDescription(/the day's calls are a subset of these/);
  });

  it("freezes the age column at nowMs so a paused page stops ageing", () => {
    vi.useFakeTimers();
    try {
      const ts = Date.UTC(2026, 10, 5, 9, 0, 0);
      vi.setSystemTime(ts + 5_000);
      const startInterval = vi.spyOn(window, "setInterval");
      render(
        <ActivityTimeline
          lines={[line({ ts_ms: ts, sentence: "Read notes.txt" })]}
          devices={[]}
          nowMs={ts + 5_000}
        />
      );
      expect(screen.getByText("5s ago")).toBeInTheDocument();
      expect(
        startInterval.mock.calls.some(([, delay]) => delay === 1000),
        "a paused page must not keep a 1 s ticker"
      ).toBe(false);

      act(() => {
        vi.advanceTimersByTime(60_000);
      });
      expect(screen.getByText("5s ago")).toBeInTheDocument();
      startInterval.mockRestore();
    } finally {
      vi.useRealTimers();
    }
  });

  it("narrows the rows to a machine chip and restores them with All machines", () => {
    render(<ActivityTimeline lines={[fromAlpha, fromBeta]} devices={devices} />);

    expect(screen.getByText("Read notes.txt")).toBeInTheDocument();
    expect(screen.getByText("Ran a command")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Beta" }));

    expect(screen.queryByText("Read notes.txt")).not.toBeInTheDocument();
    expect(screen.getByText("Ran a command")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Beta" })).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByRole("button", { name: "All machines" })).toHaveAttribute(
      "aria-pressed",
      "false"
    );

    fireEvent.click(screen.getByRole("button", { name: "All machines" }));

    expect(screen.getByText("Read notes.txt")).toBeInTheDocument();
    expect(screen.getByText("Ran a command")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "All machines" })).toHaveAttribute(
      "aria-pressed",
      "true"
    );
  });

  it("keeps a machine-name filter keyboard-reachable on the chip it selects", () => {
    // A shared filter can hold the name a refusal recorded, not the fleet id. The chip set is keyed by
    // id, so the roving tabindex must follow the resolved scope rather than the raw filter value.
    const onDevice = vi.fn();
    render(<ActivityTimeline lines={[fromAlpha, fromBeta]} devices={devices} device="Alpha"
      onDevice={onDevice} nowMs={Date.UTC(2026, 10, 5, 9, 10, 0)} />);
    const chips = screen.getByRole("group", { name: "Filter by machine" });
    const all = within(chips).getByRole("button", { name: "All machines" });
    const alpha = within(chips).getByRole("button", { name: "Alpha" });
    expect(alpha).toHaveAttribute("aria-pressed", "true");
    expect(alpha.tabIndex).toBe(0);
    expect(all.tabIndex).toBe(-1);

    fireEvent.keyDown(alpha, { key: "ArrowLeft" });
    expect(all).toHaveFocus();
    expect(onDevice).toHaveBeenCalledWith("");
  });

  it("announces the filtered and unfiltered empty states", () => {
    const now = Date.UTC(2026, 10, 5, 9, 10, 0);
    const { rerender } = render(<ActivityTimeline lines={[fromAlpha]} devices={devices}
      device={beta} nowMs={now} />);
    expect(screen.getByRole("status")).toHaveTextContent("No activity on Beta.");
    rerender(<ActivityTimeline lines={[]} devices={devices} nowMs={now} />);
    expect(screen.getByRole("status")).toHaveTextContent(/No activity yet/);
  });

  it("keeps a device filter visible as a chip when this window has no line for it", () => {
    // The table can narrow to a machine whose lines are not in the window the page fetched. The
    // timeline must still show that filter, rather than reading as All machines and lying about it.
    render(<ActivityTimeline lines={[fromAlpha]} devices={devices} device={beta} />);

    const chips = screen.getByRole("group", { name: "Filter by machine" });
    expect(within(chips).getByRole("button", { name: "Beta" })).toHaveAttribute(
      "aria-pressed",
      "true"
    );
    expect(within(chips).getByRole("button", { name: "All machines" })).toHaveAttribute(
      "aria-pressed",
      "false"
    );
    expect(screen.getByText(/No activity on Beta/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Clear machine filter" })).toBeInTheDocument();
  });

  it("narrows to the AI's calls with one chip and restores the whole record", () => {
    // The timeline's machine chips cannot separate the AI from the console or from a row with no
    // proof at all. One chip does, using the rule the day's count uses, and says how many rows it
    // will narrow to before it is pressed.
    const client = line({
      ts_ms: Date.UTC(2026, 10, 5, 9, 0, 0),
      device_id: alpha,
      sentence: "Read notes.txt",
      tool: "files.read",
      caller: "client"
    });
    const provenByToken = line({
      ts_ms: Date.UTC(2026, 10, 5, 9, 1, 0),
      device_id: alpha,
      sentence: "Ran a command",
      tool: "runs.exec",
      token_id: tokenA
    });
    const consoleRead = line({
      ts_ms: Date.UTC(2026, 10, 5, 9, 2, 0),
      device_id: alpha,
      sentence: "Listed the terminal sessions",
      tool: "terminal.list",
      caller: "console"
    });
    const unattributed = line({
      ts_ms: Date.UTC(2026, 10, 5, 9, 3, 0),
      device_id: alpha,
      sentence: "Registered a machine",
      kind: "register"
    });
    render(
      <ActivityTimeline
        lines={[unattributed, consoleRead, provenByToken, client]}
        devices={devices}
      />
    );

    const chip = screen.getByRole("button", { name: "Clients only" });
    expect(chip).toHaveAttribute("aria-pressed", "false");
    expect(chip).toHaveAccessibleDescription("2 client calls in the loaded window · from 09:00, spanning 3m");
    // **AND IT SAYS NOTHING ABOUT A CUT IT WAS NOT TOLD ABOUT (the hundred-and-twentieth list).** The clause
    // `— the day's calls are a subset of these` appears only when the answer PUBLISHED a cut the window reaches
    // past; with no `dayStartMs` the page does not invent one. A gate that always fires would be worse than
    // silence, which is why this assertion sits beside the one above.
    expect(chip).not.toHaveAccessibleDescription(/subset of these/i);
    // Unpressed the whole record is drawn: two of these rows are not the AI's calls.
    expect(document.querySelectorAll(".timeline-row")).toHaveLength(4);

    fireEvent.click(chip);

    expect(chip).toHaveAttribute("aria-pressed", "true");
    // Pressed, the subset is the list, so the count's noun is `rows` — the same number and window,
    // named for what is now drawn rather than for the caller filter that selected it.
    expect(chip).toHaveAccessibleDescription("2 rows in the loaded window · from 09:00, spanning 3m");
    expect(document.querySelectorAll(".timeline-row")).toHaveLength(2);
    expect(screen.getByText("Read notes.txt")).toBeInTheDocument();
    expect(screen.getByText("Ran a command")).toBeInTheDocument();
    expect(screen.queryByText("Listed the terminal sessions")).toBeNull();
    expect(screen.queryByText("Registered a machine")).toBeNull();

    fireEvent.click(chip);

    expect(chip).toHaveAttribute("aria-pressed", "false");
    expect(document.querySelectorAll(".timeline-row")).toHaveLength(4);
    expect(screen.getByText("Listed the terminal sessions")).toBeInTheDocument();
    expect(screen.getByText("Registered a machine")).toBeInTheDocument();
  });

  it("searches sentence, tool, machine and detail, and names a query that hides everything", () => {
    render(<ActivityTimeline lines={[fromAlpha, fromBeta]} devices={devices} />);
    const search = screen.getByRole("searchbox", { name: "Search activity" });

    // The sentence, case-insensitively.
    fireEvent.change(search, { target: { value: "COMMAND" } });
    expect(screen.getByText("Ran a command")).toBeInTheDocument();
    expect(screen.queryByText("Read notes.txt")).not.toBeInTheDocument();

    // The tool.
    fireEvent.change(search, { target: { value: "files.read" } });
    expect(screen.getByText("Read notes.txt")).toBeInTheDocument();
    expect(screen.queryByText("Ran a command")).not.toBeInTheDocument();

    // The fleet's name for the machine.
    fireEvent.change(search, { target: { value: "alpha" } });
    expect(screen.getByText("Read notes.txt")).toBeInTheDocument();
    expect(screen.queryByText("Ran a command")).not.toBeInTheDocument();

    // The detail.
    fireEvent.change(search, { target: { value: "exit 0" } });
    expect(screen.getByText("Ran a command")).toBeInTheDocument();
    expect(screen.queryByText("Read notes.txt")).not.toBeInTheDocument();

    // Nothing matches: the page says what was searched and keeps the field, so it can be cleared.
    fireEvent.change(search, { target: { value: "no-such-line" } });
    expect(screen.queryByText("Read notes.txt")).not.toBeInTheDocument();
    expect(screen.queryByText("Ran a command")).not.toBeInTheDocument();
    expect(screen.getByText(/No activity matches/)).toBeInTheDocument();
    expect(screen.getByText(/no-such-line/)).toBeInTheDocument();
    expect(screen.getByRole("searchbox", { name: "Search activity" })).toHaveValue("no-such-line");
    expect(screen.getByRole("group", { name: "Filter by machine" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Clear search" }));

    expect(screen.getByText("Read notes.txt")).toBeInTheDocument();
    expect(screen.getByText("Ran a command")).toBeInTheDocument();
    expect(screen.getByRole("searchbox", { name: "Search activity" })).toHaveValue("");
  });

  it("says what this page is and how its first line gets there when it has none", () => {
    render(<ActivityTimeline lines={[]} devices={[]} />);
    // S5 §6.5: one icon, ONE sentence, one action — not a second explanatory paragraph.
    expect(screen.getByText(/^No activity yet — connect a client to route the first call here\.$/)).toBeInTheDocument();
    expect(document.querySelector(".empty-state.timeline-empty .empty-state-icon")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Connect a client" })).toBeInTheDocument();
    expect(screen.queryByText(/straight to a machine's own endpoint is not/)).not.toBeInTheDocument();
    expect(screen.queryByText("Nothing has happened yet.")).not.toBeInTheDocument();
  });

  it("draws a full 1000-row day behind one door, down to the last row", () => {
    // P2-12 measured this: the page asks for the server's cap. The day is not thrown away, but it is
    // not a 70,000 px wall either: the newest 60 rows are drawn and the other 940 are a door that
    // opens the rest in place (backlog item 2).
    // The fixture is one day, newest first, with a unique timestamp so every row has its own key.
    const newest = Date.UTC(2026, 10, 5, 9, 0, 0);
    const lines = Array.from({ length: 1000 }, (_, index) =>
      line({
        ts_ms: newest - index * 1_000,
        sentence: `Call ${index + 1}`,
        tool: "files.read"
      })
    );
    render(<ActivityTimeline lines={lines} devices={[]} nowMs={newest + 1_000} />);

    // The record is the whole day, but the page is not a wall: the newest 60 are drawn and the
    // other 940 are one door. Pressing it draws the day down to its last row (backlog item 2).
    expect(document.querySelectorAll(".timeline-row")).toHaveLength(60);
    expect(screen.queryByText("Call 1000")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: /^Show the rest of today/ }));
    expect(document.querySelectorAll(".timeline-row")).toHaveLength(1000);
    expect(screen.getByText("Call 1000")).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Today" })).toBeInTheDocument();
  });

  it("marks the console's own reads, and not a client's call", () => {
    // The console polls `terminal.list` and parks `terminal.read` on its own behalf. Those rows stay
    // in the record — they are calls that happened — but a reader must be able to tell them from the
    // AI's work without opening the evidence.
    const consoleLine = line({
      ts_ms: Date.UTC(2026, 10, 5, 9, 2, 0),
      device_id: alpha,
      sentence: "Listed the terminal sessions",
      tool: "terminal.list",
      caller: "console"
    });
    const clientLine = line({
      ts_ms: Date.UTC(2026, 10, 5, 9, 1, 0),
      device_id: alpha,
      sentence: "Read notes.txt",
      tool: "files.read",
      caller: "client"
    });
    render(<ActivityTimeline lines={[consoleLine, clientLine]} devices={devices} />);

    const rows = Array.from(document.querySelectorAll<HTMLElement>(".timeline-row"));
    const consoleRow = rows.find((row) => row.textContent?.includes("Listed the terminal sessions"));
    const clientRow = rows.find((row) => row.textContent?.includes("Read notes.txt"));
    expect(consoleRow?.querySelector(".timeline-caller")).toHaveTextContent("console");
    expect(clientRow?.querySelector(".timeline-caller")).toBeNull();
  });

  it("says the window was capped only when it was", () => {
    const { rerender } = render(<ActivityTimeline lines={[fromAlpha]} devices={[]} />);
    expect(screen.queryByText(/showing the newest 1000/i)).toBeNull();

    rerender(<ActivityTimeline lines={[fromAlpha]} devices={[]} capped />);
    // The list spans days, so the sentence names the window and never "of today": the rows behind
    // the cut can be yesterday's, and that word would then be false.
    expect(
      screen.getByText("Showing the newest 1000 records; older ones are not on this page.")
    ).toBeInTheDocument();
    expect(screen.queryByText(/of today/)).toBeNull();
  });

  it("names the machine whose window was cut", () => {
    render(<ActivityTimeline lines={[fromAlpha]} devices={devices} capped cappedMachine="Alpha" />);
    expect(
      screen.getByText("Showing the newest 1000 records from Alpha; older ones are not on this page.")
    ).toBeInTheDocument();
  });

  it("says the window's limit when the request came back full", () => {
    const { rerender } = render(<ActivityTimeline lines={[fromAlpha]} devices={[]} />);
    expect(screen.queryByText(/the window's limit/)).toBeNull();

    // The window filled the server's limit; nothing was dropped here, so the sentence must not
    // claim older lines exist. The table view reads the same fact.
    rerender(<ActivityTimeline lines={[fromAlpha]} devices={[]} atLimit />);
    expect(
      screen.getByText("Showing the newest 1000 records — the window's limit.")
    ).toBeInTheDocument();
  });

  it("names what was drawn and what the merge withheld from the fetched window", () => {
    // The measured Activity 1440 window: 1000 fetched, 34 channel boundaries, 17 repeated keys.
    // The sentence names the 949 rows a reader gets, not the fetch's 1000.
    const counts = { fetched: 1000, drawn: 949, boundaries: 34, repeats: 17 };
    render(
      <ActivityTimeline lines={[fromAlpha]} devices={[]} atLimit windowCounts={counts} />
    );

    expect(
      screen.getByText(
        "Showing the newest 949 records of 1000 fetched (34 channel events, 17 repeats not drawn)."
      )
    ).toBeInTheDocument();
    expect(screen.queryByText(/the window's limit/)).toBeNull();
  });

  it("says which file the window is read from, and nothing when that fact is absent", () => {
    // The cap sentence says what is drawn; this line says what is read. It carries the server's
    // facts only — a page that never reached `/audit/source` must draw no line at all.
    const source: AuditSource = {
      file: "audit.jsonl",
      bytes: 8_808_038,
      oldest_ts_ms: new Date(2026, 10, 2, 9, 12).getTime(),
      newest_ts_ms: new Date(2026, 10, 5, 17, 0).getTime(),
      max_bytes: 8_388_608,
      rotations: 1,
      rotated: {
        file: "audit.1.jsonl",
        oldest_ts_ms: new Date(2026, 10, 2, 3, 10).getTime()
      }
    };
    // The file's lifetime and the window's span are two facts, and the line states both apart: the
    // measured defect printed the file's 17-day lifetime beside the newest-1000 cap and let it read
    // as this page's range (audit-44 F10). The window's ends come from the drawn lines, not from
    // `/audit/source`'s own oldest/newest.
    const inWindow = { ...fromAlpha, ts_ms: new Date(2026, 10, 5, 9, 0, 0).getTime() };
    const { rerender } = render(
      <ActivityTimeline lines={[inWindow]} devices={[]} atLimit source={source} />
    );
    expect(
      screen.getByText(
        "Reading audit.jsonl — 8.4 MiB, lines since 2026-11-02 09:12; rotated once, older lines start 2026-11-02 03:10. " +
          "This window: 2026-11-05 09:00."
      )
    ).toBeInTheDocument();

    rerender(<ActivityTimeline lines={[fromAlpha]} devices={[]} atLimit />);
    expect(screen.queryByText(/^Reading audit\.jsonl/)).toBeNull();
  });

  it("names the machine and the cut beside the withheld counts", () => {
    render(
      <ActivityTimeline
        lines={[fromAlpha]}
        devices={devices}
        capped
        cappedMachine="Alpha"
        windowCounts={{ fetched: 1000, drawn: 949, boundaries: 34, repeats: 17 }}
      />
    );

    expect(
      screen.getByText(
        "Showing the newest 949 records of 1000 fetched from Alpha (34 channel events, 17 repeats not drawn); older ones are not on this page."
      )
    ).toBeInTheDocument();
  });

  it("reads the new window in one line instead of drawing the old window's rows", () => {
    render(
      <ActivityTimeline
        lines={[fromAlpha]}
        devices={devices}
        device={beta}
        loading
        loadingMachine="Beta"
      />
    );

    // The chip the operator just chose is pressed, and the list says what is happening; the rows in
    // hand belong to another machine's window, so drawing them under this chip would be the wrong
    // answer even before the fetch lands.
    expect(screen.getByRole("button", { name: "Beta" })).toHaveAttribute("aria-pressed", "true");
    // **THE LOADING STATE IS THE ATOM'S SHAPE, NOT A SENTENCE (the eightieth list).** Its label lives on
    // the live region, so the read is announced and the words are the same ones the page used to print.
    expect(screen.getByLabelText("Reading Beta's window…")).toBeInTheDocument();
    expect(screen.getByLabelText("Reading Beta's window…")).toHaveAttribute("role", "status");
    expect(screen.getAllByRole("status").some((el) =>
      el.classList.contains("skeleton-list")).valueOf()).toBe(true);
    expect(screen.queryByText("Read notes.txt")).toBeNull();
    expect(screen.queryByText(/No activity on Beta/)).toBeNull();
  });

  it("names the fleet when the window being read is the fleet's", () => {
    render(<ActivityTimeline lines={[fromAlpha]} devices={devices} loading />);
    expect(screen.getByLabelText("Reading the fleet's window…")).toBeInTheDocument();
  });
});

describe("ActivityTimeline's labelled filter and record footer", () => {
  const clientAlpha = line({
    ts_ms: Date.UTC(2026, 10, 5, 9, 0, 0),
    device_id: alpha,
    sentence: "Read notes.txt",
    tool: "files.read",
    caller: "client"
  });
  const clientBeta = line({
    ts_ms: Date.UTC(2026, 10, 5, 9, 1, 0),
    device_id: beta,
    sentence: "Ran a command",
    tool: "runs.exec",
    caller: "client"
  });

  it("labels the machine chips and the caller control, and counts the filter's own window", () => {
    // The filter's count is the rows it would draw from the fetched window, not the day's
    // `client calls` number. The noun phrase on the page's header stays the only one with a window.
    render(<ActivityTimeline lines={[clientAlpha, clientBeta]} devices={devices} />);

    expect(screen.getByText("Machines")).toBeInTheDocument();
    expect(screen.getByText("Callers")).toBeInTheDocument();
    const machines = screen.getByRole("group", { name: "Filter by machine" });
    expect(within(machines).getByRole("button", { name: "Alpha" })).toBeInTheDocument();
    expect(within(machines).getByRole("button", { name: "All machines" })).toBeInTheDocument();

    const chip = screen.getByRole("button", { name: "Clients only" });
    expect(chip).toHaveTextContent(/^Clients only$/);
    expect(chip).not.toHaveTextContent(/client calls/i);
    expect(chip).toHaveAccessibleDescription("2 client calls in the loaded window · from 09:00, spanning 1m");

    // The count follows the machine filter: it is the subset the control would draw from this
    // machine's window. **AND IT NAMES THAT SET (the thirty-seventh list).** With a scope active the
    // sentence says which machine the count is of, and it withholds the span — the span belongs to
    // the whole read, so stating it beside a narrowed count joined two different measurements.
    fireEvent.click(within(machines).getByRole("button", { name: "Beta" }));
    expect(screen.getByRole("button", { name: "Clients only" })).toHaveAccessibleDescription(
      "1 client call on Beta in the loaded window"
    );
  });

  it("names the set a narrowed count is of, and withholds the span that belongs to the read", () => {
    // **MEASURED AFTER A SEARCH THAT MATCHED NOTHING (the thirty-seventh list).** The page stated
    // `0 client calls in the loaded window · spanning 10 h 50 m`: the `0` was the SEARCH-FILTERED
    // client-call count and the span was the UNFILTERED window's, joined by a `·` that read as "the
    // span of the zero" — under a head that still said `Today (00:00–now): 876 client calls`. Three numbers,
    // three different sets, no sign of which was which.
    // A client call is one whose caller says so or one that carries a token; both are needed for the
    // count to be non-zero before the search narrows it.
    const newest = line({
      ts_ms: Date.UTC(2026, 10, 5, 9, 1, 0),
      tool: "terminal.list",
      device_id: alpha,
      caller: "client"
    });
    const older = line({
      ts_ms: Date.UTC(2026, 10, 5, 9, 0, 0),
      tool: "terminal.list",
      device_id: beta,
      caller: "client"
    });
    render(
      <ActivityTimeline
        lines={[newest, older]}
        devices={devices}
        nowMs={Date.UTC(2026, 10, 5, 10, 0, 0)}
      />
    );

    const chip = screen.getByRole("button", { name: "Clients only" });
    // Unfiltered: the window's own count and its own span, as before.
    expect(chip).toHaveAccessibleDescription("2 client calls in the loaded window · from 09:00, spanning 1m");

    const search = screen.getByRole("searchbox", { name: "Search activity" });
    fireEvent.change(search, { target: { value: "no-such-line" } });
    // Narrowed: the sentence names the set and the span is gone — the span belongs to the read, and
    // the read is not what the reader is looking at.
    expect(screen.getByRole("button", { name: "Clients only" })).toHaveAccessibleDescription(
      "0 client calls matching the search in the loaded window"
    );
    expect(screen.getByRole("button", { name: "Clients only" }).getAttribute("aria-describedby")).toBe(
      "timeline-clients-window"
    );
    // And clearing the search puts both back.
    fireEvent.change(search, { target: { value: "" } });
    expect(screen.getByRole("button", { name: "Clients only" })).toHaveAccessibleDescription(
      "2 client calls in the loaded window · from 09:00, spanning 1m"
    );
  });

  it("groups its days at the midnight the count used, not the browser's (the forty-fourth list)", () => {
    // **ONE INTERVAL NAME OVER TWO INTERVALS.** Measured from a browser set to `America/New_York`
    // (midnight 05:00Z): the page drew the `Today` label over rows from 07:48Z while the day line
    // above it had counted from 00:00Z. The server now publishes `day_start_ms`, and the labels cut
    // there — so a row at 01:00Z is TODAY when the cut is 00:00Z even in a browser whose own day
    // began at 05:00Z. The test sets the cut explicitly, which is what a page does with the answer.
    const cut = Date.UTC(2026, 10, 5, 0, 0, 0);
    const afterCut = line({
      ts_ms: cut + 3_600_000,
      device_id: alpha,
      sentence: "Read notes.txt",
      tool: "files.read",
      caller: "client"
    });
    const beforeCut = line({
      ts_ms: cut - 3_600_000,
      device_id: alpha,
      sentence: "Read notes.txt",
      tool: "files.read",
      caller: "client"
    });
    render(
      <ActivityTimeline
        lines={[afterCut, beforeCut]}
        devices={devices}
        dayStartMs={cut}
        nowMs={cut + 7_200_000}
      />
    );
    // The two rows are in DIFFERENT days, because the cut is the boundary — with the browser's own
    // midnight both would fall in one day on a UTC host and in two on a New York one.
    expect(screen.getByText("Today")).toBeInTheDocument();
    expect(screen.getByText("Yesterday")).toBeInTheDocument();
  });

  it("names the fetched window's span beside the rows it counts", () => {
    // The measured Activity page put `Today (00:00–now): 18 client calls` over `486 rows in the loaded window`; the
    // window was 24 h 37 m and the span was stated nowhere, so the two counts read as a
    // contradiction. The filter's own count now names the window it counted.
    const newest = line({
      ts_ms: Date.UTC(2026, 10, 5, 9, 0, 0),
      device_id: alpha,
      sentence: "Read notes.txt",
      tool: "files.read",
      caller: "client"
    });
    const oldest = line({
      ts_ms: Date.UTC(2026, 10, 4, 8, 23, 0),
      device_id: alpha,
      sentence: "Listed the terminal sessions",
      tool: "terminal.list",
      caller: "console"
    });
    render(<ActivityTimeline lines={[newest, oldest]} devices={devices} />);

    // **AND IT SAYS WHERE THE WINDOW STARTS (the forty-third list).** Measured live: the header read
    // `Today (00:00–now): 206 client calls` over `629 client calls in the loaded window · spanning 12 h 15 m`, and both
    // were true — 629 > 206 because a 12 h 15 m window read at 19:48 starts at 07:33 and never crosses
    // midnight. A span alone cannot say that; the START can, and it is the one fact that reconciles
    // the two numbers a reader is looking at together.
    expect(screen.getByRole("button", { name: "Clients only" })).toHaveAccessibleDescription(
      "1 client call in the loaded window · from 08:23, spanning 24h 37m"
    );
  });

  it("puts the window and source hints after the timeline, not above it", () => {
    // The measured page put two gray technical lines between the filters and the day. The record
    // now ends with them: a reader meets the day first, and consults what was drawn/read after it.
    const source: AuditSource = {
      file: "audit.jsonl",
      bytes: 5_872_026,
      oldest_ts_ms: Date.UTC(2026, 9, 22, 10, 55),
      newest_ts_ms: Date.UTC(2026, 10, 5, 9, 0),
      max_bytes: 8_388_608,
      rotations: 0
    };
    render(<ActivityTimeline lines={[clientAlpha]} devices={devices} atLimit source={source} />);

    const timeline = document.querySelector<HTMLElement>(".timeline");
    const footer = document.querySelector<HTMLElement>(".timeline-footer");
    const capped = document.querySelector<HTMLElement>(".timeline-capped");
    expect(timeline).not.toBeNull();
    expect(footer).not.toBeNull();
    expect(
      (timeline as HTMLElement).compareDocumentPosition(footer as HTMLElement) &
        Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy();
    // The cap sentence qualifies the count at the top of the record, not the footer: it moved above
    // the first day label where the rows it counts begin (backlog item 2).
    expect(timeline?.querySelector(".timeline-capped")).not.toBeNull();
    expect(timeline?.querySelector(".audit-source")).toBeNull();
    expect(capped).toHaveTextContent("Showing the newest 1000 records — the window's limit.");
    expect(footer?.querySelector(".audit-source")).toHaveTextContent(/^Reading audit\.jsonl/);
  });
});

describe("ActivityTimeline's filter disclosure", () => {
  it("folds the filter fields behind one button on a wide screen too, and reopens them", () => {
    render(<ActivityTimeline lines={[fromAlpha]} devices={devices} />);
    const toggle = screen.getByRole("button", { name: /^Filters/ });
    // The desktop opens the row by default; the button is the same disclosure the phone has.
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByRole("searchbox", { name: "Search activity" })).toBeNull();
    fireEvent.click(toggle);
    expect(screen.getByRole("searchbox", { name: "Search activity" })).toBeInTheDocument();
  });
});

/**
 * THE PHONE'S FILTER BLOCK IS THE RECORD'S FOE. At 390 the two dated `old id` chips took two full
 * rows above the first record, which started at y=600 — below the fold of the page's own head and
 * filters (audit-40 F5). They are already options in the Table's Device filter, so the phone keeps
 * the live machines and the ACTIVE scope; the desktop keeps every dated chip.
 */
describe("ActivityTimeline on a phone", () => {
  const matchMediaDescriptor = Object.getOwnPropertyDescriptor(window, "matchMedia");
  /** The filters are behind one button on a phone (the hundred-and-thirty-fourth list). */
  const openFilters = () => fireEvent.click(screen.getByRole("button", { name: /^Filters/ }));

  beforeEach(() => {
    Object.defineProperty(window, "matchMedia", {
      configurable: true,
      value: vi.fn(() => ({
        matches: true,
        addEventListener: vi.fn(),
        removeEventListener: vi.fn()
      }))
    });
  });

  afterEach(() => {
    restoreGlobal(window, "matchMedia", matchMediaDescriptor);
  });

  it("drops the retired ids from the machine chips, keeping the live machines", () => {
    const ghost = line({
      ts_ms: Date.UTC(2026, 10, 5, 9, 5, 0),
      device_id: retiredHex,
      sentence: "Listed the plugins",
      tool: "plugins.list"
    });
    render(
      <ActivityTimeline
        lines={[ghost, fromAlpha]}
        devices={devices}
        nowMs={Date.UTC(2026, 10, 5, 9, 10, 0)}
      />
    );

    openFilters();
    const group = screen.getByRole("group", { name: "Filter by machine" });
    expect(within(group).getByRole("button", { name: "All machines" })).toBeInTheDocument();
    expect(within(group).getByRole("button", { name: "Alpha" })).toBeInTheDocument();
    expect(within(group).getByRole("button", { name: "Beta" })).toBeInTheDocument();
    expect(within(group).queryByText(/old id/)).toBeNull();
    // The row is still the record; only its scope chip is gone (the Table's Device filter has it).
    expect(screen.getByText("Listed the plugins")).toBeInTheDocument();
  });

  it("keeps an active retired scope visible, because a hidden filter is a trap", () => {
    render(
      <ActivityTimeline
        lines={[fromAlpha]}
        devices={devices}
        device={retiredHex}
        nowMs={Date.UTC(2026, 10, 5, 9, 10, 0)}
      />
    );

    openFilters();
    const group = screen.getByRole("group", { name: "Filter by machine" });
    const chip = within(group).getByRole("button", { name: "old id · fe209fc2c119…" });
    expect(chip).toHaveAttribute("aria-pressed", "true");
    expect(within(group).queryByRole("button", { name: "Alpha" })).toBeInTheDocument();
  });

  it("keeps the filters behind one button, and states how many narrowings are on", () => {
    // **MEASURED 2026-11-11 AT 390 x 844:** the three blocks stacked to 320 px and the first record
    // began at y=676 — two rows above the bottom bar. Behind the button it begins at **y=428**, five
    // rows. A hidden control that still filters would be a trap, so the button states the count.
    render(
      <ActivityTimeline lines={[fromAlpha]} devices={devices} nowMs={Date.UTC(2026, 10, 5, 9, 10, 0)} />
    );
    const toggle = screen.getByRole("button", { name: /^Filters/ });
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(toggle).toHaveAttribute("aria-controls", "activity-filters");
    expect(screen.queryByRole("searchbox", { name: "Search activity" })).toBeNull();

    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("searchbox", { name: "Search activity" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Clients only" }));
    expect(screen.getByRole("button", { name: /^Filters/ })).toHaveTextContent("1 active");
  });
});

/**
 * A DAY IS ITS NEWEST ROWS, THEN ONE DOOR (backlog item 2). On the operator's page 692 rows sat
 * under `Today` and `main` was 73,740 px tall at 1440; the day's count and span were at the bottom
 * of the wall. A day is drawn as sixty rows and one muted door that states the rest.
 */
describe("ActivityTimeline's day door", () => {
  /** One day's rows, newest first, each a distinct second so every row has its own key. */
  function dayRows(count: number, dayOffset = 0): AuditLine[] {
    const newest = Date.UTC(2026, 10, 5 - dayOffset, 12, 43, 0);
    return Array.from({ length: count }, (_, index) =>
      line({
        ts_ms: newest - index * 1_000,
        device_id: alpha,
        sentence: `Call ${index + 1}`,
        tool: "files.read",
        caller: "client"
      })
    );
  }

  it("draws 60 rows and one door naming the rest, with the day's count and span", () => {
    render(
      <ActivityTimeline
        lines={dayRows(200)}
        devices={devices}
        nowMs={Date.UTC(2026, 10, 5, 12, 50, 0)}
      />
    );

    expect(document.querySelectorAll(".timeline-row")).toHaveLength(60);
    const doors = document.querySelectorAll(".timeline-more");
    expect(doors).toHaveLength(1);
    // ONE sentence, the day's own label word, the day's own count of what is behind it.
    expect(doors[0]).toHaveTextContent("Show the rest of today (140 more)");
    // And the day it belongs to, in the page's vocabulary: the stretch label's noun and the
    // provenance line's clock, over the whole day rather than only the drawn rows.
    expect(doors[0]).toHaveTextContent("200 lines · 12:39 → 12:43");
    expect(screen.queryByText("Call 140")).toBeNull();
    expect(screen.getByText("Call 60")).toBeInTheDocument();
  });

  it("opens the day in place when the door is pressed, and the door goes", () => {
    render(
      <ActivityTimeline
        lines={dayRows(200)}
        devices={devices}
        nowMs={Date.UTC(2026, 10, 5, 12, 50, 0)}
      />
    );

    fireEvent.click(screen.getByRole("button", { name: /Show the rest of today/ }));

    expect(document.querySelectorAll(".timeline-row")).toHaveLength(200);
    expect(screen.queryByRole("button", { name: /Show the rest of today/ })).toBeNull();
    expect(document.querySelector(".timeline-more")).toBeNull();
    expect(screen.getByText("Call 200")).toBeInTheDocument();
  });

  it("draws no door for a day of five rows", () => {
    render(
      <ActivityTimeline
        lines={dayRows(5)}
        devices={devices}
        nowMs={Date.UTC(2026, 10, 5, 12, 50, 0)}
      />
    );

    expect(document.querySelectorAll(".timeline-row")).toHaveLength(5);
    expect(document.querySelector(".timeline-more")).toBeNull();
    expect(screen.queryByRole("button", { name: /Show the rest/ })).toBeNull();
  });

  it("puts the cap sentence above the first day label, where the count it qualifies is", () => {
    render(
      <ActivityTimeline
        lines={dayRows(80)}
        devices={devices}
        capped
        nowMs={Date.UTC(2026, 10, 5, 12, 50, 0)}
      />
    );

    const capped = document.querySelector<HTMLElement>(".timeline-capped");
    const firstLabel = document.querySelector<HTMLElement>(".timeline-day-label");
    expect(capped).not.toBeNull();
    expect(firstLabel).not.toBeNull();
    expect(
      (capped as HTMLElement).compareDocumentPosition(firstLabel as HTMLElement) &
        Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy();
    // The day label is inside the timeline, so the sentence is above the record and not below it.
    // **AND IT IS ABOVE THE DAY'S HEAD, WHICH IS WHAT THE LABEL NOW LIVES IN** (the ninety-third list): the
    // head carries the day's name and its facts, and the cap sentence still comes before that head.
    const before = document.querySelector<HTMLElement>(".timeline-day-head");
    expect(before).not.toBeNull();
    expect(before?.previousElementSibling).toBe(capped);
  });
  it("narrows to the FAILED rows with one control, and says it is on", () => {
    const lines = [
      line({ ts_ms: Date.UTC(2026, 10, 5, 9, 2, 0), device_id: alpha, sentence: "A call that worked", tool: "files.read" }),
      line({ ts_ms: Date.UTC(2026, 10, 5, 9, 1, 0), device_id: alpha, sentence: "A call that failed", tool: "runs.exec", status: 500 })
    ];
    // The chip is the day's failure filter: name the day these rows belong to, or the browser's
    // own "today" (the runner's) would rightly drop them.
    render(
      <ActivityTimeline lines={lines} devices={devices} dayStartMs={Date.UTC(2026, 10, 5, 0, 0, 0)} />
    );
    const control = screen.getByRole("button", { name: "Failures only" });
    expect(control).toHaveAttribute("aria-pressed", "false");
    fireEvent.click(control);
    expect(control).toHaveAttribute("aria-pressed", "true");
    expect(screen.queryByText("A call that worked")).toBeNull();
    expect(screen.getByText("A call that failed")).toBeInTheDocument();
  });
  it("keeps an empty failure filter distinct from an empty record and restores the rows", () => {
    render(
      <ActivityTimeline
        lines={[line({ sentence: "A call that worked", tool: "files.read", status: 200, ok: true })]}
        devices={[]}
      />
    );
    const control = screen.getByRole("button", { name: "Failures only" });
    fireEvent.click(control);

    expect(screen.queryByText(/No activity yet\./)).not.toBeInTheDocument();
    expect(screen.getByText("No failed activity in the loaded window.")).toBeInTheDocument();
    expect(screen.queryByText("A call that worked")).not.toBeInTheDocument();

    fireEvent.click(control);
    expect(screen.getByText("A call that worked")).toBeInTheDocument();
  });
  it("goes from ONE row to all of its tool, with a button in the evidence", () => {
    const onFilterTool = vi.fn();
    const lines = [line({ ts_ms: Date.UTC(2026, 10, 5, 9, 0, 0), device_id: alpha, sentence: "Ran a command", tool: "runs.exec" })];
    render(<ActivityTimeline lines={lines} devices={devices} onFilterTool={onFilterTool} />);
    fireEvent.click(screen.getByText("Ran a command"));
    fireEvent.click(screen.getByRole("button", { name: "All rows" }));
    expect(onFilterTool).toHaveBeenCalledWith("runs.exec");
  });
});

/**
 * **THE FAILURE FILTER'S DATE SCOPE.** The control's own test proves it turns `aria-pressed` on;
 * this proves WHAT it keeps. The hub's door promises "today's failed calls" and the number beside
 * it is `/audit/day`'s local day, so the rows it opens on must be the day's failures - not every
 * failed row the fetched window happens to hold.
 */
describe("ActivityTimeline's Failures only and the day it promises", () => {
  const midnight = Date.UTC(2026, 10, 5, 0, 0, 0);
  const noon = midnight + 12 * 60 * 60_000;
  // Newest first, as the window arrives: one failed and one succeeded row on each side of the cut.
  const crossDay = [
    line({ ts_ms: noon - 60_000, device_id: alpha, sentence: "TODAY FAILED", tool: "runs.exec", status: 500 }),
    line({ ts_ms: noon - 120_000, device_id: alpha, sentence: "TODAY SUCCEEDED", tool: "files.read", status: 200, ok: true }),
    line({ ts_ms: midnight - 60 * 60_000, device_id: alpha, sentence: "YESTERDAY FAILED", tool: "runs.exec", status: 500 }),
    line({ ts_ms: midnight - 2 * 60 * 60_000, device_id: alpha, sentence: "YESTERDAY SUCCEEDED", tool: "files.read", status: 200, ok: true })
  ];
  // The chip is the day's failure filter, not the status predicate alone. Expected: only the
  // rows `/audit/day` counted.
  it("keeps exactly the day's failed rows, not every failed row in the window", () => {
    render(
      <ActivityTimeline lines={crossDay} devices={devices} nowMs={noon} dayStartMs={midnight} />
    );
    // Before the filter both days are drawn: the day is a label, not a scope.
    expect(screen.getByText("TODAY FAILED")).toBeInTheDocument();
    expect(screen.getByText("YESTERDAY FAILED")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Failures only" }));
    expect(screen.getByText("TODAY FAILED")).toBeInTheDocument();
    expect(screen.queryByText("TODAY SUCCEEDED")).toBeNull();
    // The day count this control is opened from never counted yesterday; the filter must not either.
    expect(screen.queryByText("YESTERDAY FAILED")).toBeNull();
  });
});

/**
 * **THE JOIN, DRAWN ON THE TIMELINE (the ledger's third item).** The record is where a reader looks
 * a call up; a call whose machine-side half has rotated away must be marked here and explained when
 * the row is opened, and an unchecked one must be marked with nothing at all.
 */
describe("ActivityTimeline's join marks", () => {
  const marks = (
    kinds: [string, "one" | "console" | "unknown"][],
    counts = { one: 0, console: 0, unknown: 0, asked: kinds.length }
  ) => ({ kinds: new Map(kinds), counts });

  const only = line({
    ts_ms: Date.UTC(2026, 10, 5, 9, 0, 0),
    device_id: alpha,
    tool: "files.read",
    sentence: "Read notes.txt",
    trace: "console-1",
    evidence: { input: "notes.txt" }
  });
  const both = line({
    ts_ms: Date.UTC(2026, 10, 5, 9, 0, 1),
    device_id: alpha,
    tool: "files.list",
    sentence: "Listed the notes folder",
    trace: "console-2",
    evidence: { input: "." }
  });

  it("marks the row the machine no longer holds, and marks nothing else", () => {
    render(
      <ActivityTimeline
        lines={[only, both]}
        devices={devices}
        join={marks(
          [
            ["console-1", "console"],
            ["console-2", "one"]
          ],
          { one: 1, console: 1, unknown: 0, asked: 2 }
        )}
      />
    );
    const rows = [...document.querySelectorAll(".timeline-row")];
    const onlyRow = rows.find((row) => row.textContent?.includes("Read notes.txt"));
    const bothRow = rows.find((row) => row.textContent?.includes("Listed the notes folder"));
    expect(onlyRow?.querySelector(".chip-warn")).toHaveTextContent("only here");
    expect(bothRow?.querySelector(".chip-warn")).toBeNull();
  });

  it("marks nothing when the console could not check the machine", () => {
    render(
      <ActivityTimeline
        lines={[only]}
        devices={devices}
        join={marks([["console-1", "unknown"]], { one: 0, console: 0, unknown: 1, asked: 1 })}
      />
    );
    expect(document.body.textContent).not.toContain("only here");
  });

  it("explains the mark when the row is opened", () => {
    render(
      <ActivityTimeline
        lines={[only, both]}
        devices={devices}
        join={marks(
          [
            ["console-1", "console"],
            ["console-2", "one"]
          ],
          { one: 1, console: 1, unknown: 0, asked: 2 }
        )}
      />
    );
    for (const [sentence, expected] of [
      ["Read notes.txt", "Only this console's record still holds this call"],
      ["Listed the notes folder", "The machine's journal holds this call too."]
    ] as const) {
      const button = [...document.querySelectorAll("button.timeline-line")].find((node) =>
        node.textContent?.includes(sentence)
      );
      act(() => {
        fireEvent.click(button!);
      });
      const facts = [...document.querySelectorAll(".evidence-facts dd")].map((node) =>
        node.textContent?.trim()
      );
      expect(facts.join(" | ")).toContain(expected);
    }
  });

  it("says under the record what the machine no longer holds", () => {
    render(
      <ActivityTimeline
        lines={[only]}
        devices={devices}
        join={marks([["console-1", "console"]], { one: 0, console: 1, unknown: 0, asked: 1 })}
      />
    );
    expect(document.querySelector(".timeline-footer .audit-join")).toHaveTextContent(
      "This call is in this console's record only — the machine's journal no longer holds it."
    );
  });

  it("says nothing in the footer when every call joined", () => {
    render(
      <ActivityTimeline
        lines={[both]}
        devices={devices}
        join={marks([["console-2", "one"]], { one: 1, console: 0, unknown: 0, asked: 1 })}
      />
    );
    expect(document.querySelector(".audit-join")).toBeNull();
  });
});

// **THE MACHINE'S OWN COPY OF A PROXIED CALL (round 9).** The audit line names the journal sequence
// of the call's outcome half; opening the record reads exactly that row back from the machine.
describe("ActivityTimeline's read-back of a proxied call", () => {
  beforeEach(() => {
    resetJournalRows();
    apiMocks.journalRead.mockReset();
    apiMocks.journalRead.mockResolvedValue({
      device: alpha,
      journal: true,
      oldest_seq: 700,
      last_seq: 900,
      rows: [
        {
          seq: 814,
          ts: "2026-11-13T08:00:00.000Z",
          type: "call.finished",
          trace: "console-1",
          tool: "files.read",
          ok: true,
          door: "console",
          payload_bytes: 41
        }
      ],
      more: false,
      read_at_ms: 1,
      unknown: false
    });
  });

  it("reads the row its line names and draws the machine's own facts", async () => {
    const proxied = line({
      ts_ms: Date.UTC(2026, 10, 5, 9, 0, 0),
      device_id: alpha,
      tool: "files.read",
      sentence: "Read notes.txt",
      machine_seq: 814
    });
    render(<ActivityTimeline lines={[proxied]} devices={devices} />);
    const button = [...document.querySelectorAll("button.timeline-line")].find((node) =>
      node.textContent?.includes("Read notes.txt")
    );
    act(() => {
      fireEvent.click(button!);
    });
    expect(
      await screen.findByText(
        "The machine's own row 814: call.finished at 2026-11-13T08:00:00.000Z, files.read ok, arrived through console, payload 41 B."
      )
    ).toBeInTheDocument();
    expect(apiMocks.journalRead).toHaveBeenCalledWith(alpha, { before: 815, limit: 1 });
  });

  it("does not read back a row the journal itself drew", () => {
    // A device-only row *is* the machine's row: its sequence is already the record, and the console
    // has no copy to compare it with.
    const drawn = line({
      ts_ms: Date.UTC(2026, 10, 5, 9, 0, 0),
      device_id: alpha,
      tool: "screen.capture",
      sentence: "screen.capture ran on Alpha",
      machine_seq: 9,
      door: "panel"
    });
    render(<ActivityTimeline lines={[drawn]} devices={devices} />);
    const button = [...document.querySelectorAll("button.timeline-line")].find((node) =>
      node.textContent?.includes("screen.capture ran on Alpha")
    );
    act(() => {
      fireEvent.click(button!);
    });
    expect(apiMocks.journalRead).not.toHaveBeenCalled();
    expect(document.body.textContent).toContain("Machine sequence");
    expect(document.body.textContent).toContain("only in the machine's own journal");
  });

  it("asks nothing for a row that names no position", () => {
    const legacy = line({
      ts_ms: Date.UTC(2026, 10, 5, 9, 0, 0),
      device_id: alpha,
      tool: "files.read",
      sentence: "Read notes.txt"
    });
    render(<ActivityTimeline lines={[legacy]} devices={devices} />);
    const button = [...document.querySelectorAll("button.timeline-line")].find((node) =>
      node.textContent?.includes("Read notes.txt")
    );
    act(() => {
      fireEvent.click(button!);
    });
    expect(apiMocks.journalRead).not.toHaveBeenCalled();
  });

  it("says a rotated row is gone rather than that the call did not happen", async () => {
    apiMocks.journalRead.mockResolvedValue({
      device: alpha,
      journal: true,
      oldest_seq: 900,
      last_seq: 950,
      rows: [],
      more: false,
      read_at_ms: 1,
      unknown: false
    });
    const proxied = line({
      ts_ms: Date.UTC(2026, 10, 5, 9, 0, 0),
      device_id: alpha,
      tool: "files.read",
      sentence: "Read notes.txt",
      machine_seq: 814
    });
    render(<ActivityTimeline lines={[proxied]} devices={devices} />);
    const button = [...document.querySelectorAll("button.timeline-line")].find((node) =>
      node.textContent?.includes("Read notes.txt")
    );
    act(() => {
      fireEvent.click(button!);
    });
    expect(
      await screen.findByText(
        "The machine no longer holds this call at row 814; its journal has rotated past it or been reset."
      )
    ).toBeInTheDocument();
  });
});

// **PAGING THE MACHINE'S WINDOW (round 10).** The newest 200 rows are minutes on a busy machine; the
// footer offers the rest, says why an older page failed, and says when the record ends.
describe("ActivityTimeline's machine window paging", () => {
  const machine = (over: Partial<Parameters<typeof machineCounts>[0]> = {}) => ({
    contributed: 1,
    state: "read" as const,
    unknown: false,
    journal: true,
    error: null,
    more: true,
    paged: false,
    readingOlder: false,
    olderError: null,
    answer: {
      device: "d".repeat(64),
      journal: true,
      oldest_seq: 1,
      last_seq: 10,
      rows: [],
      more: false,
      read_at_ms: 1,
      unknown: false
    },
    ...over
  });
  const counts = (over: Partial<Parameters<typeof machineCounts>[0]> = {}) =>
    machineCounts(machine(over), 1);

  it("offers the next older page while the machine holds one", () => {
    const older = vi.fn();
    render(<ActivityTimeline lines={[]} devices={devices} machine={counts()} onMachineOlder={older} />);
    const button = screen.getByRole("button", { name: "Read older rows from the machine" });
    fireEvent.click(button);
    expect(older).toHaveBeenCalledTimes(1);
  });

  it("says an older page is being read, and does not ask twice", () => {
    const older = vi.fn();
    render(
      <ActivityTimeline
        lines={[]}
        devices={devices}
        machine={counts({ readingOlder: true })}
        onMachineOlder={older}
      />
    );
    const button = screen.getByRole("button", { name: "Reading older rows…" });
    expect(button).toBeDisabled();
    fireEvent.click(button);
    expect(older).not.toHaveBeenCalled();
  });

  it("says why an older page failed, beside the retry", () => {
    render(
      <ActivityTimeline
        lines={[]}
        devices={devices}
        machine={counts({ olderError: "the machine is not connected" })}
        onMachineOlder={vi.fn()}
      />
    );
    expect(document.querySelector(".timeline-machine-error")).toHaveTextContent(
      "The older rows could not be read: the machine is not connected."
    );
    expect(document.querySelector(".timeline-machine-more")).toHaveTextContent(
      "Read older rows from the machine"
    );
  });

  it("says the record has ended once the operator pages to it", () => {
    render(
      <ActivityTimeline
        lines={[]}
        devices={devices}
        machine={counts({ more: false, paged: true })}
        onMachineOlder={vi.fn()}
      />
    );
    expect(document.querySelector(".timeline-machine-more")).toBeNull();
    expect(document.querySelector(".timeline-machine-end")).toHaveTextContent(
      "The machine's journal has no rows older than this."
    );
  });

  it("offers nothing when the page has no way to ask", () => {
    render(<ActivityTimeline lines={[]} devices={devices} machine={counts()} />);
    expect(document.querySelector(".timeline-machine-more")).toBeNull();
  });

  it("does not end a record on a machine that keeps no journal", () => {
    render(
      <ActivityTimeline
        lines={[]}
        devices={devices}
        machine={machineCounts(
          {
            state: "read",
            error: null,
            answer: {
              device: "d".repeat(64),
              journal: false,
              oldest_seq: 0,
              last_seq: 0,
              rows: [],
              more: false,
              read_at_ms: 1,
              unknown: false
            },
            more: false,
            paged: true
          },
          0
        )}
        onMachineOlder={vi.fn()}
      />
    );
    expect(document.querySelector(".timeline-machine-end")).toBeNull();
  });

  it("keeps the count, not 'not read', after a refresh the machine could not answer", () => {
    // The hook keeps the window it read when a later refresh answers `unknown`; the footer must keep
    // stating what was drawn instead of claiming the journal was never read.
    render(
      <ActivityTimeline
        lines={[]}
        devices={devices}
        machine={machineCounts(machine({ more: false, paged: true }), 2)}
        onMachineOlder={vi.fn()}
      />
    );
    expect(document.querySelector(".timeline-machine-read")).toHaveTextContent(
      "2 of these calls are on the machine's record, not this console's."
    );
    expect(document.body.textContent).not.toContain("was not read");
  });

  it("still offers the next page on a paused window", () => {
    render(
      <ActivityTimeline
        lines={[]}
        devices={devices}
        machine={counts()}
        onMachineOlder={vi.fn()}
        nowMs={Date.UTC(2026, 10, 5, 9, 0, 0)}
      />
    );
    expect(document.querySelector(".timeline-machine-more")).toHaveTextContent(
      "Read older rows from the machine"
    );
  });

  it("neither offers nor ends a record that was never paged", () => {
    render(
      <ActivityTimeline
        lines={[]}
        devices={devices}
        machine={counts({ more: false, paged: false })}
        onMachineOlder={vi.fn()}
      />
    );
    expect(document.querySelector(".timeline-machine-more")).toBeNull();
    expect(document.querySelector(".timeline-machine-end")).toBeNull();
  });
});

// **THE MACHINE'S OWN RECORD (round 8).** A call the console never proxied is drawn from
// `journal.read` alone; the page must show it exactly as the console would draw the same call, say
// where the record came from, and never let a failed read look like an empty journal.
describe("ActivityTimeline's Clients only over machine rows (round 13)", () => {
  it("keeps a loopback door and drops a panel door", () => {
    const machineLines = [
      ...machineCallRows(
        {
          device: alpha,
          journal: true,
          oldest_seq: 1,
          last_seq: 2,
          more: false,
          read_at_ms: 1,
          unknown: false,
          rows: [
            {
              seq: 1,
              ts: new Date(Date.UTC(2026, 10, 5, 9, 0, 0)).toISOString(),
              type: "call.finished",
              trace: "direct-1",
              tool: "host.facts",
              ok: true,
              door: "loopback"
            },
            {
              seq: 2,
              ts: new Date(Date.UTC(2026, 10, 5, 9, 1, 0)).toISOString(),
              type: "call.finished",
              trace: "panel-1",
              tool: "screen.capture",
              ok: true,
              door: "panel"
            }
          ]
        },
        alpha,
        "Alpha"
      )
    ];
    render(<ActivityTimeline lines={machineLines} devices={devices} />);
    expect(screen.getByText("host.facts ran on Alpha")).toBeInTheDocument();
    expect(screen.getByText("screen.capture ran on Alpha")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Clients only" }));
    expect(screen.getByText("host.facts ran on Alpha")).toBeInTheDocument();
    expect(screen.queryByText("screen.capture ran on Alpha")).toBeNull();
  });
});

describe("ActivityTimeline's row key (round 13)", () => {
  it("tells two machines' identical rows apart, and two calls on one machine apart", () => {
    const base = {
      ts_ms: Date.UTC(2026, 10, 5, 9, 0, 0),
      kind: "mcp" as const,
      status: 200,
      tool: "files.read"
    };
    expect(timelineRowKey({ ...base, device_id: alpha, machine_seq: 1 })).not.toBe(
      timelineRowKey({ ...base, device_id: beta, machine_seq: 1 })
    );
    expect(timelineRowKey({ ...base, device_id: alpha, machine_seq: 1 })).not.toBe(
      timelineRowKey({ ...base, device_id: alpha, machine_seq: 2 })
    );
    expect(timelineRowKey({ ...base, device_id: alpha, trace: "t-1" })).not.toBe(
      timelineRowKey({ ...base, device_id: alpha, trace: "t-2" })
    );
    // The same row answers the same key: React must be able to reconcile it with itself.
    expect(timelineRowKey({ ...base, device_id: alpha, machine_seq: 3 })).toBe(
      timelineRowKey({ ...base, device_id: alpha, machine_seq: 3 })
    );
  });
});

describe("ActivityTimeline's fleet record (round 13)", () => {
  it("draws the fan-out's sentence in the footer, and no paging control beside it", () => {
    render(
      <ActivityTimeline
        lines={[]}
        devices={devices}
        fleet={{
          line:
            "2 of these calls are on the machines' records, not this console's. The journal of 1 " +
            "machine was not read: Beta (offline).",
          journal: true
        }}
      />
    );
    expect(document.querySelector(".timeline-machine-read")).toHaveTextContent(
      "2 of these calls are on the machines' records, not this console's. The journal of 1 machine " +
        "was not read: Beta (offline)."
    );
    expect(screen.queryByRole("button", { name: "Read older rows from the machine" })).toBeNull();
  });

  it("names the machine journal in one sentence when the fleet's record was read", () => {
    render(<ActivityTimeline lines={[]} devices={devices} fleet={{ line: null, journal: true }} />);
    expect(screen.getByText(/direct calls live in each machine's own journal/)).toBeInTheDocument();
  });

  it("offers the connect action when no machine's record was read", () => {
    render(<ActivityTimeline lines={[]} devices={devices} fleet={{ line: null, journal: false }} />);
    expect(screen.getByText(/route the first call here/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Connect a client" })).toBeInTheDocument();
  });
});

describe("ActivityTimeline's machine rows", () => {
  const panelCall = line({
    ts_ms: Date.UTC(2026, 10, 5, 9, 0, 0),
    device_id: alpha,
    tool: "screen.capture",
    status: 200,
    ok: true,
    trace: "machine-7",
    machine_seq: 7,
    door: "panel",
    sentence: "screen.capture ran on Alpha"
  });
  const consoleCall = line({
    ts_ms: Date.UTC(2026, 10, 5, 9, 0, 5),
    device_id: alpha,
    tool: "files.read",
    status: 200,
    ok: true,
    trace: "console-7",
    sentence: "files.read ran on Alpha"
  });

  it("draws a call only the machine holds, with the door it arrived by", () => {
    render(
      <ActivityTimeline
        lines={[consoleCall, panelCall]}
        devices={devices}
        machine={{ contributed: 1, state: "read", unknown: false, journal: true, error: null, more: false, paged: false, readingOlder: false, olderError: null }}
      />
    );
    const row = [...document.querySelectorAll(".timeline-row")].find((entry) =>
      entry.textContent?.includes("screen.capture ran on Alpha")
    );
    expect(row).toBeTruthy();
    expect(row?.querySelector(".timeline-door")).toHaveTextContent("arrived through the machine's panel");
    // The console's own row keeps its word: a door is not a second caller column.
    const consoleRow = [...document.querySelectorAll(".timeline-row")].find((entry) =>
      entry.textContent?.includes("files.read ran on Alpha")
    );
    expect(consoleRow?.querySelector(".timeline-door")).toBeNull();
  });

  it("names the machine's position when the record is opened", () => {
    render(<ActivityTimeline lines={[panelCall]} devices={devices} />);
    const button = [...document.querySelectorAll("button.timeline-line")].find((node) =>
      node.textContent?.includes("screen.capture ran on Alpha")
    );
    act(() => {
      fireEvent.click(button!);
    });
    const facts = [...document.querySelectorAll(".evidence-facts dt")].map((node) =>
      node.textContent?.trim()
    );
    expect(facts).toContain("Machine sequence");
    const values = [...document.querySelectorAll(".evidence-facts dd")].map((node) =>
      node.textContent?.trim()
    );
    expect(values).toContain("7");
    expect(values.join(" | ")).toContain("only in the machine's own journal");
  });

  it("counts what the machine's record added, under the timeline", () => {
    render(
      <ActivityTimeline
        lines={[consoleCall, panelCall]}
        devices={devices}
        machine={{ contributed: 1, state: "read", unknown: false, journal: true, error: null, more: false, paged: false, readingOlder: false, olderError: null }}
      />
    );
    expect(document.querySelector(".timeline-machine-read")).toHaveTextContent(
      "1 of these calls is on the machine's record, not this console's."
    );
  });

  it("says why a read failed instead of drawing an empty journal", () => {
    render(
      <ActivityTimeline
        lines={[consoleCall]}
        devices={devices}
        machine={{
          contributed: 0,
          state: "failed",
          journal: false,
          unknown: false,
          error: "the machine is not connected",
          more: false,
          paged: false,
          readingOlder: false,
          olderError: null
        }}
      />
    );
    expect(document.querySelector(".timeline-machine-read")).toHaveTextContent(
      "The machine's own journal was not read: the machine is not connected."
    );
  });

  it("says a machine does not offer its journal rather than saying nothing", () => {
    render(
      <ActivityTimeline
        lines={[consoleCall]}
        devices={devices}
        machine={{ contributed: 0, state: "read", unknown: true, journal: false, error: null, more: false, paged: false, readingOlder: false, olderError: null }}
      />
    );
    expect(document.querySelector(".timeline-machine-read")).toHaveTextContent(
      "The machine's own journal was not read: this machine does not offer it."
    );
  });

  it("says nothing when the machine's record added nothing", () => {
    render(
      <ActivityTimeline
        lines={[consoleCall]}
        devices={devices}
        machine={{ contributed: 0, state: "read", unknown: false, journal: true, error: null, more: false, paged: false, readingOlder: false, olderError: null }}
      />
    );
    expect(document.querySelector(".timeline-machine-read")).toBeNull();
  });

  it("says a machine window reads the calls made straight to that machine", () => {
    render(
      <ActivityTimeline
        lines={[]}
        devices={devices}
        machine={{ contributed: 0, state: "read", unknown: false, journal: true, error: null, more: false, paged: false, readingOlder: false, olderError: null }}
      />
    );
    expect(document.body.textContent).toContain("direct calls live in each machine's own journal");
  });

  it("does not claim the journal was read when the machine does not offer it", () => {
    render(
      <ActivityTimeline
        lines={[]}
        devices={devices}
        machine={{ contributed: 0, state: "read", unknown: true, journal: false, error: null, more: false, paged: false, readingOlder: false, olderError: null }}
      />
    );
    expect(document.body.textContent).not.toContain("is read from that machine's journal");
    expect(document.querySelector(".timeline-machine-read")).toHaveTextContent(
      "this machine does not offer it"
    );
  });

  it("does not claim a journal on a machine that keeps none", () => {
    render(
      <ActivityTimeline
        lines={[]}
        devices={devices}
        machine={{ contributed: 0, state: "read", unknown: false, journal: false, error: null, more: false, paged: false, readingOlder: false, olderError: null }}
      />
    );
    expect(document.body.textContent).not.toContain("is read from that machine's journal");
  });

  it("keeps the days in order when a machine row is older than the console's", () => {
    const yesterday = line({
      ts_ms: Date.UTC(2026, 10, 4, 22, 0, 0),
      device_id: alpha,
      tool: "terminal.read",
      status: 200,
      trace: "machine-3",
      machine_seq: 3,
      door: "mesh",
      sentence: "terminal.read ran on Alpha"
    });
    render(
      <ActivityTimeline
        lines={[consoleCall, yesterday]}
        devices={devices}
        machine={{ contributed: 1, state: "read", unknown: false, journal: true, error: null, more: false, paged: false, readingOlder: false, olderError: null }}
      />
    );
    const days = [...document.querySelectorAll(".timeline-day")];
    expect(days).toHaveLength(2);
    expect(days[0].textContent).toContain("files.read ran on Alpha");
    expect(days[1].textContent).toContain("terminal.read ran on Alpha");
  });
});
