// Copy expectation updated per ux-copy-audit.md #5, #9.
import { fireEvent, render, screen, within } from "@testing-library/react";
import { describe, expect, it, vi, beforeEach, afterEach } from "vitest";
import { resetLocaleForTest } from "./local/locale";

// The shared test setup pins the legacy suite to Chinese; these English assertions pin English.
beforeEach(() => {
  resetLocaleForTest("en");
});

afterEach(() => {
  resetLocaleForTest("en");
});
import type { Device } from "./api";
import { DevicePageShell, deviceJournal } from "./DevicePageShell";
import { clockTime } from "./format";
import type { LiveLine } from "./liveActivity";
import { DEVICE_TABS, DEVICE_TAB_LABELS, type DeviceTab } from "./Rail";

const BOOT_AT = Date.now() - 25 * 3_600_000;

const MACHINE: Device = {
  id: "d1",
  name: "workshop",
  online: false,
  version: "0.3.42",
  // The channel opened three hours ago; the last FRAME was seven minutes ago. The notice must say
  // the frame's moment, not the socket's.
  last_seen_ms: Date.now() - 3 * 3600_000,
  last_frame_ms: Date.now() - 7 * 60_000,
  host: {
    // The newest boot is when the running process started. It is the only moment that can prove
    // an updater's answer belongs to this process.
    restarts: [{ at_ms: BOOT_AT, version: "0.3.42", pid: 42 }]
  }
};

function renderShell(
  tab: DeviceTab,
  device: Device = MACHINE,
  onConnect = () => undefined,
  journalLines: readonly LiveLine[] = []
) {
  return render(
    <DevicePageShell
      tab={tab}
      onTab={() => undefined}
      devices={[device]}
      chosen={device}
      onChoose={() => undefined}
      onConnect={onConnect}
      journalLines={journalLines}
    >
      {() => <p>page contents</p>}
    </DevicePageShell>
  );
}

/** One synthetic session row, shaped exactly as `useLiveActivity` publishes one. */
function journalLine(ts_ms: number, sentence: string, overrides: Partial<LiveLine> = {}): LiveLine {
  return {
    ts_ms,
    kind: "session",
    status: 200,
    ok: true,
    device_id: MACHINE.id,
    live: true,
    sentence,
    ...overrides
  };
}

describe("DevicePageShell's Events strip", () => {
  it("draws this machine's newest journal rows first, with HH:MM and the kind it has to name", () => {
    const earlier = journalLine(
      new Date(2026, 10, 12, 9, 5).getTime(),
      "terminal 2 opened on workshop"
    );
    const newest = journalLine(
      new Date(2026, 10, 12, 9, 8).getTime(),
      "session.idle on workshop"
    );
    const middle = journalLine(
      new Date(2026, 10, 12, 9, 6).getTime(),
      "workshop started"
    );
    // A snapshot row was read back, not watched live, so it is not this strip's event.
    const snapshot = journalLine(
      new Date(2026, 10, 12, 9, 9).getTime(),
      "terminal 4 opened on workshop",
      { live: false }
    );
    const otherMachine = journalLine(
      new Date(2026, 10, 12, 9, 10).getTime(),
      "terminal 9 opened on attic",
      { device_id: "d2" }
    );

    renderShell("terminal", MACHINE, () => undefined, [
      earlier,
      newest,
      middle,
      snapshot,
      otherMachine
    ]);

    expect(screen.getByText("Events")).toBeInTheDocument();
    fireEvent.click(screen.getByText("Events"));
    expect(screen.getByRole("region", { name: "Events" })).toBeInTheDocument();
    expect(screen.getByText("Live")).toBeInTheDocument();
    const rows = within(screen.getByRole("list")).getAllByRole("listitem");
    expect(rows).toHaveLength(3);
    expect(rows.map((row) => row.textContent)).toEqual([
      expect.stringContaining(newest.sentence),
      expect.stringContaining(middle.sentence),
      expect.stringContaining(earlier.sentence)
    ]);
    expect(rows[0].querySelector("time")).toHaveTextContent(clockTime(newest.ts_ms));
    // `session.idle on workshop` already names its kind; the two human sentences do not.
    expect(rows[0].querySelector(".device-event-kind")).toBeNull();
    expect(rows[2].querySelector(".device-event-kind")).toHaveTextContent("session");
    expect(screen.queryByText(otherMachine.sentence)).toBeNull();
    expect(screen.queryByText(snapshot.sentence)).toBeNull();
  });

  it("says the journal is empty before the machine has opened a session or run a plugin", () => {
    renderShell("terminal");

    expect(screen.getByText("No sessions or plugin events yet on this machine.")).toBeInTheDocument();
    expect(screen.queryByRole("list")).toBeNull();
    expect(screen.queryByText("Live")).toBeNull();
    // Nothing to disclose, so there is no disclosure control: the sentence is drawn plainly.
    expect(screen.getByText("Events").closest("summary")).toBeNull();
  });

  it("still offers the empty sentence when the feed holds only call rows", () => {
    // Calls are Activity's rows, and this strip lists sessions and plugin events. A feed of calls
    // alone is an empty strip, and its sentence must not claim the machine has done nothing: it
    // names the two things this strip watches, which is what the reader is being told there are none of.
    const calls: LiveLine[] = [
      {
        ts_ms: 9_005,
        kind: "mcp",
        status: 200,
        ok: true,
        device_id: MACHINE.id,
        tool: "files.read",
        trace: "call-7",
        live: true,
        sentence: "files.read ran on workshop"
      },
      {
        ts_ms: 9_006,
        kind: "mcp",
        status: 424,
        ok: false,
        device_id: MACHINE.id,
        tool: "runs.exec",
        live: true,
        sentence: "runs.exec was refused on workshop (denied)"
      }
    ];

    renderShell("terminal", MACHINE, () => undefined, calls);

    expect(screen.getByText("No sessions or plugin events yet on this machine.")).toBeInTheDocument();
    expect(screen.queryByText("files.read ran on workshop")).toBeNull();
    expect(screen.queryByText("Live")).toBeNull();
  });
});

describe("deviceJournal", () => {
  it("keeps only this machine's watched session rows, newest first, at twenty", () => {
    const rows = Array.from({ length: 25 }, (_, index) =>
      journalLine(1_000 + index, `terminal ${index} opened on workshop`)
    );
    const feed = [
      ...rows,
      journalLine(9_000, "terminal 9 opened on attic", { device_id: "d2" }),
      journalLine(9_001, "Read a file", { kind: "mcp" }),
      journalLine(9_002, "terminal 9 opened on workshop", { live: false })
    ];

    const journal = deviceJournal(feed, MACHINE.id);

    expect(journal).toHaveLength(20);
    expect(journal.map((line) => line.ts_ms)).toEqual(
      Array.from({ length: 20 }, (_, index) => 1_024 - index)
    );
    expect(journal.every((line) => line.device_id === MACHINE.id && line.kind === "session")).toBe(
      true
    );
    expect(deviceJournal(feed, null)).toEqual([]);
  });

  it("drops a call's row: the strip lists sessions and plugin events, not calls", () => {
    // A call the machine's own journal reports is Activity's row, and `useLiveActivity` draws it as
    // an `mcp` line. This strip's sentence promises sessions and plugin events, so a call must not
    // appear under it — that would read as a session that never opened.
    const call: LiveLine = {
      ts_ms: 9_003,
      kind: "mcp",
      status: 200,
      ok: true,
      device_id: MACHINE.id,
      tool: "files.read",
      trace: "call-7",
      live: true,
      sentence: "files.read ran on workshop"
    };
    const refused: LiveLine = {
      ...call,
      ts_ms: 9_004,
      status: 424,
      ok: false,
      tool: "runs.exec",
      sentence: "runs.exec was refused on workshop (denied)"
    };
    const session = journalLine(9_005, "terminal 2 opened on workshop");

    expect(deviceJournal([call, refused, session], MACHINE.id).map((line) => line.sentence)).toEqual(
      ["terminal 2 opened on workshop"]
    );
  });
});

describe("DevicePageShell's Connect door", () => {
  it("names the Machine's Connect door for the sheet it opens and calls it", () => {
    const onConnect = vi.fn();
    renderShell("machine", MACHINE, onConnect);

    fireEvent.click(screen.getByRole("button", { name: "Connect a client" }));

    expect(onConnect).toHaveBeenCalledTimes(1);
  });
});

describe("DevicePageShell machine reachability", () => {
  it("draws an offline machine with the shared verdict, in words and not colour alone", () => {
    const { container } = renderShell("files", { ...MACHINE, online: false });
    const chip = container.querySelector(".connection-state.is-compact");
    expect(chip).toHaveAttribute("data-connection-level", "bad");
    expect(chip).toHaveTextContent("Offline");
  });

  it("draws an online machine as reachable, not as a warning", () => {
    const { container } = renderShell("files", { ...MACHINE, online: true });
    const chip = container.querySelector(".connection-state.is-compact");
    expect(chip).toHaveAttribute("data-connection-level", "ok");
    expect(chip).toHaveTextContent("Online");
  });
});

describe("DevicePageShell offline notice", () => {
  it("says the machine is down on the tabs that ask it for something", () => {
    renderShell("files");
    expect(screen.getByRole("status")).toHaveTextContent("This machine is offline.");
    expect(screen.getByRole("status")).toHaveTextContent(/nothing on this page can reach it/i);
  });

  it("says when the machine was last heard, from its last frame", () => {
    renderShell("files");
    expect(screen.getByRole("status")).toHaveTextContent(/last seen 7m ago/i);
  });

  it("ages the notice from the close when the console has no frame to read", () => {
    // The console restarted mid-outage: no frame, but the audit's newest `device.left` is the moment
    // the silence started. The registry's older connect time must not be the age the notice shows.
    renderShell("files", {
      ...MACHINE,
      last_frame_ms: null,
      last_left_ms: Date.now() - (1 * 60 + 49) * 60_000
    });

    expect(screen.getByRole("status")).toHaveTextContent(/last seen 1h 49m ago/i);
  });

  it("carries the one notice on Tools too, above both of its sections", () => {
    renderShell("tools");
    expect(screen.getAllByRole("status")).toHaveLength(1);
    expect(screen.getByRole("status")).toHaveTextContent("This machine is offline.");
  });

  it("leaves the Terminal tab alone, because that page carries its own notice", () => {
    // The terminal workspace is mounted outside this shell and stays mounted across destinations;
    // a second copy here would stack the same sentence twice on one screen.
    renderShell("terminal");
    expect(screen.queryByRole("status")).not.toBeInTheDocument();
  });

  it("says nothing on a machine that is online", () => {
    renderShell("files", { ...MACHINE, online: true });
    expect(screen.queryByRole("status")).not.toBeInTheDocument();
  });

  it("leaves the machine's start story to the page that answers it", () => {
    // **THE START BELONGS TO THE MACHINE HEAD, NOT TO EVERY TAB (audit-44 F1).** The shell used to
    // print `started … ago` under the h1 on all seven tabs, so Files, Terminal and Tools opened
    // with an age before their own answer, and Overview put it above the machine's name. Each page
    // now owns the sentence where it is the answer; the shell draws no part of it.
    const withStart = {
      ...MACHINE,
      update: {
        current: "0.3.42",
        verdict: { outcome: "ok", detail: "started 0.3.42" },
        last_update: { to: "0.3.42", outcome: "applied", at_ms: Date.now() - 12 * 60_000 }
      }
    };
    for (const tab of [
      "machine",
      "terminal",
      "screen",
      "files",
      "runs",
      "tools"
    ] as const) {
      const { unmount } = renderShell(tab, withStart);
      expect(document.querySelector(".started-line")).toBeNull();
      unmount();
    }
  });
});

describe("DevicePageShell without a machine", () => {
  it("is the picker: its title is the question, and no tab strip or Connect is drawn", () => {
    // audit-40 F7: the page was headed `Terminal` with the full tab strip above `Choose a machine`,
    // inviting five surfaces that cannot run until a machine is chosen. The picker is the page now.
    const onTab = vi.fn();
    const onChoose = vi.fn();
    render(
      <DevicePageShell
        tab="terminal"
        onTab={onTab}
        devices={[MACHINE]}
        chosen={null}
        onChoose={onChoose}
        onConnect={() => undefined}
      >
        {() => <p>page contents</p>}
      </DevicePageShell>
    );

    expect(
      screen.getByRole("heading", { name: "Choose a machine", level: 1 })
    ).toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Terminal" })).toBeNull();
    expect(screen.queryByRole("navigation", { name: "Machine sections" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Connect a client" })).toBeNull();
    // The picker itself is still the page's action.
    fireEvent.click(screen.getByRole("button", { name: "Open workshop" }));
    expect(onChoose).toHaveBeenCalledWith(MACHINE.id);
    expect(screen.queryByText("page contents")).toBeNull();
  });

  it("hands the picker the fleet read's state, not only the list it holds", () => {
    // audit-43 F4: with `/fleet` pending or failed the destination said `No devices are enrolled
    // yet.` because the picker only knew `devices`. The shell is the one place that knows the read.
    const onRetryFleet = vi.fn();
    render(
      <DevicePageShell
        tab="terminal"
        onTab={() => undefined}
        devices={[]}
        chosen={null}
        onChoose={() => undefined}
        onConnect={() => undefined}
        fleetRead={{ state: "failed", reason: "Failed to fetch" }}
        onRetryFleet={onRetryFleet}
      >
        {() => <p>page contents</p>}
      </DevicePageShell>
    );

    expect(screen.getByRole("status")).toHaveTextContent("The machine list could not be read.");
    expect(screen.queryByText(/No machines are enrolled yet/)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    expect(onRetryFleet).toHaveBeenCalledTimes(1);
  });
});

describe("DevicePageShell's one Connect door", () => {
  it("draws the same named door on every Machine tab", () => {
    // **ONE LABEL, ONE HOME.** The tabs used to say `Connect` in the shell header while
    // Overview said `Connect a client` in its content; the shell's head is the one place on every
    // tab now, and its visible label is the sheet's own name.
    for (const tab of ["machine", "terminal", "screen", "files", "runs", "tools"] as const) {
      const { unmount } = renderShell(tab, MACHINE);
      const door = screen.getByRole("button", { name: "Connect a client" });
      expect(door).toHaveTextContent("Connect a client");
      unmount();
    }
  });

});

describe("DevicePageShell's tab strip", () => {
  it("draws every Device destination, with no hidden-tab affordance", () => {
    renderShell("machine");
    const strip = screen.getByRole("navigation", { name: "Machine sections" });
    expect(within(strip).getAllByRole("button").map((button) => button.textContent)).toEqual(
      DEVICE_TABS.map((tab) => DEVICE_TAB_LABELS[tab])
    );
    // The strip wraps across the phone band (app.css), so every tab is on screen: there is no
    // chevron to discover a hidden one, and no scroll position to bring into view.
    expect(screen.queryByRole("button", { name: /Show (earlier|later) machine views/ })).toBeNull();
  });
});

describe("DevicePageShell's tab strip keyboard", () => {
  it("moves focus with the arrow keys, Home and End without choosing a section", () => {
    const onTab = vi.fn();
    render(
      <DevicePageShell
        tab="terminal"
        onTab={onTab}
        devices={[MACHINE]}
        chosen={MACHINE}
        onChoose={() => undefined}
        onConnect={() => undefined}
      >
        {() => <p>page contents</p>}
      </DevicePageShell>
    );
    const strip = screen.getByRole("navigation", { name: "Machine sections" });
    const tab = (name: string) => within(strip).getByRole("button", { name });

    tab("Terminal").focus();
    fireEvent.keyDown(tab("Terminal"), { key: "ArrowRight" });
    expect(tab("Screen")).toHaveFocus();
    // The strip is a column at wide widths and a row at 390: both axes move along it.
    fireEvent.keyDown(tab("Screen"), { key: "ArrowDown" });
    expect(tab("Files")).toHaveFocus();
    fireEvent.keyDown(tab("Files"), { key: "End" });
    expect(tab("Machine")).toHaveFocus();
    fireEvent.keyDown(tab("Machine"), { key: "ArrowUp" });
    expect(tab("Tools")).toHaveFocus();
    fireEvent.keyDown(tab("Tools"), { key: "Home" });
    expect(tab("Terminal")).toHaveFocus();
    fireEvent.keyDown(tab("Terminal"), { key: "ArrowLeft" });
    expect(tab("Machine")).toHaveFocus();

    // Moving is not choosing: no section changed, so no page's reads were fired.
    expect(onTab).not.toHaveBeenCalled();
  });
});
