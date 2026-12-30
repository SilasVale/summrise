// Copy expectation updated per ux-copy-audit.md #5.
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterAll, afterEach, beforeEach, describe, expect, it, vi, type Mock } from "vitest";
import { readFileSync } from "node:fs";
import path from "node:path";
import { shouldPollSessions, TerminalWorkspace } from "./TerminalWorkspace";
import { api } from "./api";
import type { LiveLine, StartedCall } from "./liveActivity";
import { callTool, ToolError, type Grant } from "./terminal";
import { fetchBootstrapPanelToken, resetDeviceLocalBootstrapForTest } from "./deviceLocal";
import { DEFAULT_FONT_SIZE, FONT_SIZE_KEY, MAX_FONT_SIZE, MIN_FONT_SIZE } from "./terminalFont";
import { restoreGlobal } from "./test/dom";
import { PAGE_TXN_SESSION_GOAL } from "./terminalTxn";
import { resetLocaleForTest } from "./local/locale";

// The shared test setup pins the legacy suite to Chinese; these English assertions pin English.
beforeEach(() => {
  resetLocaleForTest("en");
});

afterEach(() => {
  resetLocaleForTest("en");
});


/// The xterms the component created, in creation order: a font change is asserted on the instance,
/// because that is what the operator's screen shows, and the loaded addons are how a tab proves the
/// search addon belongs to its own terminal.
const mockedXterm = vi.hoisted(() => ({
  instances: [] as {
    options: Record<string, unknown>;
    loadAddon: Mock;
    onData: Mock;
    write: Mock;
    rows: number;
    cols: number;
    selectionHandler: (() => void) | null;
    keyHandler: ((event: KeyboardEvent) => boolean) | null;
    getSelection: Mock;
    paste: Mock;
  }[]
}));

/// The fit addons, in creation order: a font change refits each xterm into the host it already has.
const mockedFit = vi.hoisted(() => ({
  instances: [] as { fit: Mock }[]
}));

/// The search addons, in creation order: one per tab, so a search is asserted on the tab's own addon.
/// `nextResult`/`previousResult` stand in for "the scrollback has a match", which jsdom cannot have.
const mockedSearch = vi.hoisted(() => ({
  instances: [] as { findNext: Mock; findPrevious: Mock; clearDecorations: Mock }[],
  nextResult: true,
  previousResult: true
}));

/**
 * `EventSource`, replaced with one the test drives.
 *
 * jsdom has none, so the workspace falls back to polling; a test about the stream needs a source it
 * can refuse and answer on. Every instance is one connection and knows the `from` it asked for,
 * which is how a reconnect is asserted to use the cursor the device named, not the one it refused.
 */
class TestTerminalSource {
  static instances: TestTerminalSource[] = [];
  listeners = new Map<string, (event: MessageEvent) => void>();
  closed = false;
  onerror: ((event: Event) => void) | null = null;

  constructor(public url: string) {
    TestTerminalSource.instances.push(this);
  }

  addEventListener(type: string, listener: (event: MessageEvent) => void) {
    this.listeners.set(type, listener);
  }

  close() {
    this.closed = true;
  }

  emit(type: string, data: unknown) {
    this.listeners.get(type)?.({ data: JSON.stringify(data) } as MessageEvent);
  }

  /** The cursor this connection asked the device to continue from. */
  from(): number {
    return Number(new URL(this.url, "http://console.test").searchParams.get("from"));
  }
}

/** The device's refusal when a tab's cursor has fallen behind the output it retains. */
function tooOld(cursor: number, earliest: number): string {
  return `terminal.read: the cursor ${cursor} is older than the retained output, which starts at ${earliest}`;
}

vi.mock("@xterm/xterm", () => {
  class Terminal {
    cols = 80;
    rows = 24;
    options: Record<string, unknown>;
    buffer = { active: { length: 0, cursorX: 0, cursorY: 0, viewportY: 0, baseY: 0 } };
    open = vi.fn();
    loadAddon = vi.fn();
    onData = vi.fn(() => ({ dispose: vi.fn() }));
    onResize = vi.fn(() => ({ dispose: vi.fn() }));
    selectionHandler: (() => void) | null = null;
    onSelectionChange = vi.fn((handler: () => void) => {
      this.selectionHandler = handler;
      return { dispose: vi.fn() };
    });
    keyHandler: ((event: KeyboardEvent) => boolean) | null = null;
    attachCustomKeyEventHandler = vi.fn((handler: (event: KeyboardEvent) => boolean) => {
      this.keyHandler = handler;
    });
    getSelection = vi.fn(() => "");
    paste = vi.fn();
    write = vi.fn();
    reset = vi.fn();
    dispose = vi.fn();
    focus = vi.fn();
    clear = vi.fn();

    constructor(options: Record<string, unknown> = {}) {
      this.options = { ...options };
      mockedXterm.instances.push(this);
    }
  }
  return { Terminal };
});

vi.mock("@xterm/addon-fit", () => ({
  FitAddon: class {
    fit = vi.fn();

    constructor() {
      mockedFit.instances.push(this);
    }
  }
}));

vi.mock("@xterm/addon-search", () => ({
  SearchAddon: class {
    findNext = vi.fn(() => mockedSearch.nextResult);
    findPrevious = vi.fn(() => mockedSearch.previousResult);
    clearDecorations = vi.fn();

    constructor() {
      mockedSearch.instances.push(this);
    }
  }
}));

vi.mock("./terminal", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./terminal")>();
  return { ...actual, callTool: vi.fn() };
});

vi.mock("./api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./api")>();
  return { ...actual, api: { ...actual.api, connections: vi.fn(async () => []) } };
});

const callToolMock = vi.mocked(callTool);
const GRANT: Grant = { deviceId: "device-1", envelope: {} };

/// jsdom has no object-URL methods; the export's download needs both, and its revoke is delayed.
const objectUrls = {
  create: Object.getOwnPropertyDescriptor(URL, "createObjectURL"),
  revoke: Object.getOwnPropertyDescriptor(URL, "revokeObjectURL")
};

let created = 0;

beforeEach(() => {
  created = 0;
  mockedXterm.instances.length = 0;
  mockedFit.instances.length = 0;
  mockedSearch.instances.length = 0;
  mockedSearch.nextResult = true;
  mockedSearch.previousResult = true;
  TestTerminalSource.instances = [];
  callToolMock.mockReset();
  callToolMock.mockImplementation(async (_grant, name) => {
    if (name === "host.facts") {
      return JSON.stringify({ os: { name: "Linux" }, terminal_shell: null });
    }
    if (name === "terminal.create") {
      created += 1;
      return JSON.stringify({ id: `t${created}` });
    }
    if (name === "terminal.read") return JSON.stringify({ data: "", cursor: 0 });
    if (name === "terminal.resize") return JSON.stringify({ rows: 24, cols: 80 });
    if (name === "terminal.list") return JSON.stringify([]);
    if (name === "terminal.close") return JSON.stringify({ closed: true });
    if (name === "txn.begin") return JSON.stringify({ txn: "txn-test" });
    throw new Error(`the test did not expect a ${name} call`);
  });
  Object.defineProperty(URL, "createObjectURL", { configurable: true, value: vi.fn(() => "blob:test") });
  Object.defineProperty(URL, "revokeObjectURL", { configurable: true, value: vi.fn() });
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

afterAll(() => {
  restoreGlobal(URL, "createObjectURL", objectUrls.create);
  restoreGlobal(URL, "revokeObjectURL", objectUrls.revoke);
});

/** Open a default pty from the panel head: one press, no confirmation dialog. */
async function startPtyTab() {
  fireEvent.click(screen.getByRole("button", { name: "New terminal" }));
  // The xterm instance is created in an effect after the pty answers; every test that reads
  // `mockedXterm.instances[0]` right after this helper was racing that effect (one run in three).
  await waitFor(() => expect(mockedXterm.instances[0]).toBeDefined());
}

function reads(): number {
  return callToolMock.mock.calls.filter(([, name]) => name === "terminal.read").length;
}

describe("TerminalWorkspace hidden overlay boundary", () => {
  // This is the real component at App's existing hidden-wrapper/visible-prop boundary.
  // App's unit file stubs TerminalWorkspace; Root's browser gate covers actual hash navigation.
  function page(visible: boolean) {
    return <>
      <header><button type="button">Header action</button></header>
      <main>
        <section aria-label="Home" hidden={visible}><button type="button">Home action</button></section>
        <div className="page terminal-page" hidden={!visible}>
          <TerminalWorkspace grant={GRANT} visible={visible} />
        </div>
      </main>
    </>;
  }

  it("releases isolation when hidden and keeps the real session host and New Session draft", async () => {
    const initialOverflow = document.body.style.overflow;
    const { container, rerender } = render(page(true));
    const header = screen.getByRole("button", { name: "Header action" });
    await startPtyTab();
    const workspace = container.querySelector(".terminal-workspace");
    const host = container.querySelector(".term-host");
    const xterm = mockedXterm.instances[0];
    expect(workspace).not.toBeNull();
    expect(host).not.toBeNull();
    // The connect form is the explicit entry now; New terminal opens the default shell.
    fireEvent.click(screen.getByLabelText("Terminal tools"));
    fireEvent.click(screen.getByRole("button", { name: "Connect SSH / serial…" }));
    const dialog = await screen.findByRole("dialog", { name: "New terminal" });
    fireEvent.change(within(dialog).getByLabelText("Kind"), { target: { value: "ssh" } });
    fireEvent.change(within(dialog).getByLabelText("Host"), { target: { value: "db.internal" } });
    fireEvent.change(within(dialog).getByLabelText("User"), { target: { value: "operator" } });
    fireEvent.change(within(dialog).getByLabelText("Password", { selector: 'input[type="password"]' }), { target: { value: "in-memory-draft" } });
    expect(document.body.style.overflow).toBe("hidden");
    expect(header.closest("[inert]")).not.toBeNull();

    rerender(page(false));
    expect(document.body.style.overflow).toBe(initialOverflow);
    expect(header.closest("[inert]")).toBeNull();
    expect(screen.getByRole("button", { name: "Home action" }).closest("[inert]")).toBeNull();
    expect(screen.queryByRole("dialog", { hidden: true })).not.toBeInTheDocument();
    expect(container.querySelector(".terminal-workspace")).toBe(workspace);
    expect(container.querySelector(".term-host")).toBe(host);
    expect(mockedXterm.instances).toHaveLength(1);
    expect(mockedXterm.instances[0]).toBe(xterm);

    rerender(page(true));
    const restored = screen.getByRole("dialog", { name: "New terminal" });
    expect(within(restored).getByLabelText("Kind")).toHaveValue("ssh");
    expect(within(restored).getByLabelText("Host")).toHaveValue("db.internal");
    expect(within(restored).getByLabelText("User")).toHaveValue("operator");
    expect(within(restored).getByLabelText("Password", { selector: 'input[type="password"]' })).toHaveValue("in-memory-draft");
    expect(container.querySelector(".term-host")).toBe(host);
    expect(mockedXterm.instances[0]).toBe(xterm);
    expect(callToolMock.mock.calls.filter(([, name]) => name === "terminal.create")).toHaveLength(1);
    expect(callToolMock.mock.calls.filter(([, name]) => name === "terminal.close")).toHaveLength(0);
    fireEvent.click(within(restored).getByRole("button", { name: "Cancel" }));
    expect(document.body.style.overflow).toBe(initialOverflow);
  });

  it.each([
    { label: "rename", action: "Rename tab", title: "Rename tab", field: "Tab name" },
    { label: "preset", action: "Save a preset", title: "Save a terminal preset", field: "Name" },
    { label: "close confirmation", action: "close", title: /^Close pty · /, field: null },
    { label: "sessions", action: "Terminals", title: "Terminals on this machine", field: null }
  ])("suspends the $label overlay while keeping its parent state", async ({ action, title, field }) => {
    const initialOverflow = document.body.style.overflow;
    const { container, rerender } = render(page(true));
    const header = screen.getByRole("button", { name: "Header action" });
    await startPtyTab();
    const host = container.querySelector(".term-host");
    const xterm = mockedXterm.instances[0];
    if (action === "close") fireEvent.click(screen.getByRole("button", { name: /^Close pty · / }));
    else {
      fireEvent.click(screen.getByLabelText("Terminal tools"));
      fireEvent.click(screen.getByRole("button", { name: action }));
    }
    const dialog = await screen.findByRole("dialog", { name: title });
    if (field) fireEvent.change(within(dialog).getByLabelText(field), { target: { value: "kept draft" } });
    expect(document.body.style.overflow).toBe("hidden");
    rerender(page(false));
    expect(document.body.style.overflow).toBe(initialOverflow);
    expect(header.closest("[inert]")).toBeNull();
    expect(screen.getByRole("button", { name: "Home action" }).closest("[inert]")).toBeNull();
    expect(screen.queryByRole("dialog", { hidden: true })).not.toBeInTheDocument();
    expect(container.querySelector(".term-host")).toBe(host);
    rerender(page(true));
    const restored = screen.getByRole("dialog", { name: title });
    if (field) expect(within(restored).getByLabelText(field)).toHaveValue("kept draft");
    expect(container.querySelector(".term-host")).toBe(host);
    expect(mockedXterm.instances).toHaveLength(1);
    expect(mockedXterm.instances[0]).toBe(xterm);
    expect(callToolMock.mock.calls.filter(([, name]) => name === "terminal.create")).toHaveLength(1);
    expect(callToolMock.mock.calls.filter(([, name]) => name === "terminal.close")).toHaveLength(0);
    fireEvent.keyDown(document, { key: "Escape" });
    expect(document.body.style.overflow).toBe(initialOverflow);
  });
});

describe("TerminalWorkspace hidden fallback replies", () => {
  it.each(["unavailable", "failed stream"] as const)(
    "keeps delayed output and its cursor without continuing hidden reads after %s fallback",
    async (fallback) => {
      let release!: (value: string) => void;
      const pending = new Promise<string>((resolve) => { release = resolve; });
      const readArgs: Record<string, unknown>[] = [];
      callToolMock.mockImplementation(async (_grant, name, args) => {
        if (name === "terminal.list") return JSON.stringify([]);
        if (name === "terminal.create") return JSON.stringify({ id: "t1" });
        if (name === "txn.begin") return JSON.stringify({ txn: "txn-test" });
        if (name === "terminal.resize") return JSON.stringify({ rows: 24, cols: 80 });
        if (name === "terminal.read") {
          readArgs.push(args);
          return readArgs.length === 1
            ? pending
            : JSON.stringify({ data: "next\n", cursor: 10, alive: false, exit_code: 0 });
        }
        throw new Error(`the test did not expect a ${name} call`);
      });
      vi.stubGlobal("EventSource", fallback === "failed stream" ? TestTerminalSource : undefined);
      const page = (visible: boolean) => (
        <div className="page terminal-page" hidden={!visible}>
          <TerminalWorkspace grant={GRANT} visible={visible} />
        </div>
      );
      const { container, rerender } = render(page(true));
      await startPtyTab();
      if (fallback === "unavailable") await waitFor(() => expect(readArgs).toHaveLength(1));
      else await waitFor(() => expect(TestTerminalSource.instances).toHaveLength(1));
      const host = container.querySelector(".term-host");
      const xterm = mockedXterm.instances[0];

      vi.useFakeTimers();
      try {
        if (fallback === "failed stream") {
          act(() => TestTerminalSource.instances[0].onerror?.(new Event("error")));
          await act(async () => { await vi.advanceTimersByTimeAsync(400); });
          expect(TestTerminalSource.instances).toHaveLength(2);
          await act(async () => TestTerminalSource.instances[1].onerror?.(new Event("error")));
        }
        expect(readArgs).toEqual([{ id: "t1", cursor: 0, wait_ms: 15_000 }]);
        rerender(page(false));
        await act(async () => {
          release(JSON.stringify({ data: "late\n", cursor: 5, alive: true }));
          await pending;
          await vi.advanceTimersByTimeAsync(1_000);
        });

        // The call was already sent before hide, so keep its bytes and advance its cursor once.
        // Its non-empty reply must not resurrect the stopped feed's zero-delay read chain.
        expect(readArgs).toHaveLength(1);
        expect(xterm.write.mock.calls).toEqual([["late\n"]]);
        expect(container.querySelector(".term-host")).toBe(host);
        expect(mockedXterm.instances).toHaveLength(1);

        // Continue on the same host from the accepted late cursor. No session or input is replayed.
        if (fallback === "failed stream") vi.stubGlobal("EventSource", undefined);
        await act(async () => { rerender(page(true)); });
        expect(readArgs).toEqual([
          { id: "t1", cursor: 0, wait_ms: 15_000 },
          { id: "t1", cursor: 5, wait_ms: 15_000 }
        ]);
        expect(xterm.write.mock.calls).toEqual([["late\n"], ["next\n"]]);
        expect(container.querySelector(".term-host")).toBe(host);
        expect(mockedXterm.instances[0]).toBe(xterm);
        expect(mockedXterm.instances).toHaveLength(1);
        expect(callToolMock.mock.calls.filter(([, name]) => name === "terminal.create")).toHaveLength(1);
        expect(callToolMock.mock.calls.filter(([, name]) => name === "terminal.write" || name === "terminal.close")).toHaveLength(0);
      } finally {
        vi.useRealTimers();
      }
    }
  );
});

describe("TerminalWorkspace tab names", () => {
  it("shows only the action that creates a session until one is open", () => {
    render(<TerminalWorkspace grant={GRANT} />);
    // The session toolbar belongs to a session; at the empty state the page offers the one action
    // that makes one, and no disabled controls pretending to be a toolbar.
    expect(screen.getByRole("button", { name: "New terminal" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Rename tab" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Attach to a session" })).not.toBeInTheDocument();
  });

  it("opens the default shell from New terminal without confirming its own default", async () => {
    render(<TerminalWorkspace grant={GRANT} />);
    fireEvent.click(screen.getByRole("button", { name: "New terminal" }));
    // The dialog asked for a kind that was already pty and nothing else; it is not part of this path.
    expect(screen.queryByRole("dialog", { name: "New terminal" })).not.toBeInTheDocument();
    await waitFor(() =>
      expect(callToolMock).toHaveBeenCalledWith(GRANT, "terminal.create", { kind: "pty" })
    );
  });

  it("passes the machine's configured terminal shell as the pty's shell", async () => {
    const shell = "C:\\Windows\\System32\\cmd.exe";
    callToolMock.mockImplementation(async (_grant, name) => {
      if (name === "host.facts") {
        return JSON.stringify({ os: { name: "Windows" }, terminal_shell: shell });
      }
      if (name === "terminal.list") return JSON.stringify([]);
      if (name === "terminal.create") return JSON.stringify({ id: "t1" });
      if (name === "txn.begin") return JSON.stringify({ txn: "txn-test" });
      if (name === "terminal.resize") return JSON.stringify({ rows: 24, cols: 80 });
      if (name === "terminal.read") return JSON.stringify({ data: "", cursor: 0 });
      throw new Error(`the test did not expect a ${name} call`);
    });
    render(<TerminalWorkspace grant={GRANT} />);
    fireEvent.click(screen.getByRole("button", { name: "New terminal" }));
    await waitFor(() =>
      expect(callToolMock).toHaveBeenCalledWith(GRANT, "terminal.create", {
        kind: "pty",
        shell
      })
    );
  });

  it("shows the env-var next action when a Windows machine reports no terminal shell", async () => {
    callToolMock.mockImplementation(async (_grant, name) => {
      if (name === "host.facts") {
        return JSON.stringify({ os: { name: "Windows" }, terminal_shell: null });
      }
      if (name === "terminal.list") return JSON.stringify([]);
      throw new Error(`the test did not expect a ${name} call`);
    });
    render(<TerminalWorkspace grant={GRANT} />);
    fireEvent.click(screen.getByRole("button", { name: "New terminal" }));
    const error = await screen.findByText(/no terminal shell is configured on this machine/);
    expect(error).toHaveTextContent(/SUMMRISE_TERMINAL_SHELL/);
    expect(error).toHaveClass("error");
    expect(callToolMock.mock.calls.some(([, name]) => name === "terminal.create")).toBe(false);
  });

  it("says the machine is offline before it says anything about sessions", async () => {
    const seen = Date.now() - 5 * 60_000;
    const { container } = render(
      <TerminalWorkspace grant={GRANT} deviceOnline={false} lastSeenMs={seen} />
    );
    // The empty page had one explanation for two causes: "no session" was printed over a machine
    // that could not answer at all. The machine's state is now the page's first sentence.
    const banner = container.querySelector(".offline-notice");
    expect(banner).not.toBeNull();
    expect(banner).toHaveTextContent("This machine is offline.");
    expect(banner).toHaveTextContent(/last seen/i);
    // And the empty state must not promise the action the page has just disabled.
    expect(await screen.findByText(/A terminal can start again when the machine reconnects/)).toBeInTheDocument();
    expect(screen.queryByText(/New terminal opens a command window/)).not.toBeInTheDocument();
    // A machine the fleet says is down is not asked: the call cannot reach it, and its failure used
    // to print a second sentence under the banner that already said it.
    expect(callToolMock.mock.calls.filter(([, name]) => name === "terminal.list")).toHaveLength(0);
  });

  it("turns off the action an offline machine cannot satisfy, and says why", () => {
    render(<TerminalWorkspace grant={GRANT} deviceOnline={false} />);
    const start = screen.getByRole("button", { name: "New terminal" });
    expect(start).toBeDisabled();
    expect(start.getAttribute("title")).toMatch(/reconnects/);
    // The list cannot be refreshed from a machine that is not there either.
    expect(screen.getByRole("button", { name: "Refresh" })).toBeDisabled();
  });

  it("does not accuse a machine it knows nothing about", () => {
    const { container } = render(<TerminalWorkspace grant={GRANT} />);
    expect(container.querySelector(".offline-notice")).toBeNull();
    expect(screen.getByRole("button", { name: "New terminal" })).toBeEnabled();
  });

  it("does not repeat the destination name the Device tab already carries", () => {
    render(<TerminalWorkspace grant={GRANT} />);
    // The Device shell's tab strip says Terminal and its header names the machine; a second
    // title and kicker inside the page were the same words one line lower.
    expect(document.querySelector(".page-head")).toBeNull();
    expect(screen.queryByRole("heading", { name: "Terminal" })).not.toBeInTheDocument();
    expect(screen.queryByText("Machine workspace")).not.toBeInTheDocument();
    expect(screen.queryByText("Remote workspace")).not.toBeInTheDocument();
  });

  it("maps a failed list read to the next step and calls the machine a machine", async () => {
    callToolMock.mockImplementation(async (_grant, name) => {
      if (name === "terminal.list") throw new ToolError("grant_expired", 403);
      throw new Error(`the test did not expect a ${name} call`);
    });
    render(<TerminalWorkspace grant={GRANT} />);

    const alert = await screen.findByRole("alert");
    // The page names the read that failed; the fault path's own sentence is the line's title.
    expect(alert).toHaveTextContent(
      "Could not read this machine's terminals. Try again, or reload the page if it keeps failing."
    );
    expect(alert).toHaveAttribute(
      "title",
      "The session expired before the call reached the machine. Reload the page."
    );
    expect(alert).not.toHaveTextContent("this device's sessions");
  });

  it("shows a device refusal of the session list as the machine's answer, not a dead link", async () => {
    callToolMock.mockImplementation(async (_grant, name) => {
      if (name === "terminal.list") {
        throw new ToolError("terminal.list: capability disabled", 200, null, true);
      }
      throw new Error(`the test did not expect a ${name} call`);
    });
    render(<TerminalWorkspace grant={GRANT} />);

    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("The machine refused to read this computer's terminals.");
    expect(alert).toHaveAttribute(
      "title",
      "The machine refused this call: terminal.list: capability disabled. Read the machine's answer and try again after fixing it."
    );
    const answer = document.querySelector("[data-lf-error-answer]");
    expect(answer).toHaveTextContent("The machine refused this call: terminal.list: capability disabled");
  });

  it("attaches the device's only live session without an Attach click", async () => {
    callToolMock.mockImplementation(async (_grant, name) => {
      if (name === "terminal.list") return JSON.stringify([{ id: "live-1", kind: "pty" }]);
      if (name === "terminal.resize") return JSON.stringify({ rows: 24, cols: 80 });
      if (name === "terminal.read") return JSON.stringify({ data: "", cursor: 0 });
      throw new Error(`the test did not expect a ${name} call`);
    });
    render(<TerminalWorkspace grant={GRANT} />);

    // The session is on screen, not a row with an Attach button: the console's default page should
    // show a shell that is already running; the panel already does the same.
    // The list did not report a start, so the label says only the kind; an age is not invented.
    expect(await screen.findByRole("tab", { name: /^pty/ })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Attach" })).not.toBeInTheDocument();
    expect(callToolMock).toHaveBeenCalledWith(GRANT, "terminal.list", {}, { poll: true });
  });

  it("filters the page's hidden work session out of auto-attach, the tabs and the Sessions list", async () => {
    callToolMock.mockImplementation(async (_grant, name) => {
      if (name === "terminal.list") {
        return JSON.stringify([
          {
            id: "page-work-hidden",
            kind: "pty",
            started_at_ms: Date.now(),
            goal: { text: PAGE_TXN_SESSION_GOAL, by: { kind: "mesh", token_id: null }, at_ms: Date.now() }
          }
        ]);
      }
      if (name === "terminal.resize") return JSON.stringify({ rows: 24, cols: 80 });
      if (name === "terminal.read") return JSON.stringify({ data: "", cursor: 0 });
      throw new Error(`the test did not expect a ${name} call`);
    });
    render(<TerminalWorkspace grant={GRANT} />);

    // The page's own work session is not an operator shell: it must not take the screen, draw an
    // Attach row, or show its id/goal in the empty-state Sessions list.
    await screen.findByText(/No terminal is open on this machine/);
    expect(screen.queryByRole("tab")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Attach" })).not.toBeInTheDocument();
    expect(screen.queryByText("page-work-hidden")).not.toBeInTheDocument();
    expect(screen.queryByText(PAGE_TXN_SESSION_GOAL)).not.toBeInTheDocument();
    expect(callToolMock.mock.calls.some(([, name]) => name === "terminal.read")).toBe(false);
  });

  it("marks its automatic list read as a poll, and a Refresh as the person's", async () => {
    // The marker is what lets the console leave the poll out of the audit. The empty page reads the
    // list on mount, and Refresh asks the same tool at a click: the two must not travel as one call.
    render(<TerminalWorkspace grant={GRANT} />);
    await waitFor(() =>
      expect(callToolMock).toHaveBeenCalledWith(GRANT, "terminal.list", {}, { poll: true })
    );
    callToolMock.mockClear();
    fireEvent.click(screen.getByRole("button", { name: "Refresh" }));
    await waitFor(() =>
      expect(callToolMock).toHaveBeenCalledWith(GRANT, "terminal.list", {}, { poll: false })
    );
  });

  it("attaches the newest session, not the first one the device lists", async () => {
    callToolMock.mockImplementation(async (_grant, name) => {
      if (name === "terminal.list") {
        // The device answers oldest-first: the shell abandoned an hour ago comes before the one an
        // AI client started a minute ago. The page attaches to the head of its own list.
        return JSON.stringify([
          { id: "old", kind: "pty", started_at_ms: 1_000 },
          { id: "new", kind: "pty", started_at_ms: 2_000 }
        ]);
      }
      if (name === "terminal.resize") return JSON.stringify({ rows: 24, cols: 80 });
      if (name === "terminal.read") return JSON.stringify({ data: "", cursor: 0 });
      throw new Error(`the test did not expect a ${name} call`);
    });
    render(<TerminalWorkspace grant={GRANT} />);

    // **THE TAB'S ARRIVAL IS NOT THE READ'S ARRIVAL (the twenty-eighth list, item 5).** The tab is
    // drawn when the list answers; the attach that follows it is a second call, and under parallel
    // load the assertion ran before it had been recorded — `reads[0]` was `undefined`. That is the
    // test asserting at a moment that has nothing to do with the promise, not a page that attaches
    // to the wrong session. It waits for the read now.
    await screen.findByRole("tab", { name: /pty · / });
    await waitFor(() => {
      const reads = callToolMock.mock.calls.filter(([, name]) => name === "terminal.read");
      expect(reads.length).toBeGreaterThan(0);
      expect(reads[0][2]).toMatchObject({ id: "new" });
    });
  });

  it("shows the device session behind each tab", async () => {
    callToolMock.mockImplementation(async (_grant, name) => {
      if (name === "terminal.list") {
        return JSON.stringify([{ id: "session-7", kind: "pty", started_at_ms: 1_000 }]);
      }
      if (name === "terminal.resize") return JSON.stringify({ rows: 24, cols: 80 });
      if (name === "terminal.read") return JSON.stringify({ data: "", cursor: 0 });
      throw new Error(`the test did not expect a ${name} call`);
    });
    render(<TerminalWorkspace grant={GRANT} />);

    // "pty 1" is this console's name for the tab; #7 is what the device calls the session, and the
    // Sessions list speaks in those. Without it two open shells are two identical-looking tabs.
    const tab = await screen.findByRole("tab", { name: /pty · / });
    expect(tab).toHaveTextContent("#7");
    expect(tab.querySelector(".tab-session")).toHaveAttribute("title", "session-7");
  });

  it("reads the session list again when the tab becomes visible", async () => {
    render(<TerminalWorkspace grant={GRANT} />);
    await screen.findByText(/No terminal is open on this machine/);
    const lists = () =>
      callToolMock.mock.calls.filter(([, name]) => name === "terminal.list").length;
    const before = lists();

    // Coming back to the tab is the moment the answer matters: a shell may have started meanwhile.
    document.dispatchEvent(new Event("visibilitychange"));

    await waitFor(() => expect(lists()).toBeGreaterThan(before));
  });

  it("does not ask for the session list while the page is not the one in front", async () => {
    vi.useFakeTimers();
    try {
      render(<TerminalWorkspace grant={GRANT} visible={false} />);
      await act(async () => {
        await vi.advanceTimersByTimeAsync(30_000);
      });

      // A URL fragment, the Activity page, another machine: the workspace stays mounted with its
      // tabs intact, and a poll from a page nobody is looking at is a console read with no reader.
      expect(
        callToolMock.mock.calls.filter(([, name]) => name === "terminal.list")
      ).toHaveLength(0);
    } finally {
      vi.useRealTimers();
    }
  });

  it("stops the poll while the document is hidden and resumes when it returns", async () => {
    const visibility = Object.getOwnPropertyDescriptor(document, "visibilityState");
    Object.defineProperty(document, "visibilityState", {
      configurable: true,
      get: () => "hidden"
    });
    vi.useFakeTimers();
    try {
      render(<TerminalWorkspace grant={GRANT} />);
      await act(async () => {
        await vi.advanceTimersByTimeAsync(30_000);
      });
      const lists = () =>
        callToolMock.mock.calls.filter(([, name]) => name === "terminal.list").length;
      expect(lists()).toBe(0);

      Object.defineProperty(document, "visibilityState", {
        configurable: true,
        get: () => "visible"
      });
      act(() => {
        document.dispatchEvent(new Event("visibilitychange"));
      });
      // The return is when the answer matters: the read is immediate, and the ten-second cadence
      // resumes behind it.
      await act(async () => {
        await vi.advanceTimersByTimeAsync(10_000);
      });
      expect(lists()).toBeGreaterThan(1);
    } finally {
      vi.useRealTimers();
      restoreGlobal(document, "visibilityState", visibility);
    }
  });

  it("polls only an empty list, on a visible page, in a visible document", () => {
    const idle = { visible: true, documentVisible: true, offline: false, sessions: 0 };
    expect(shouldPollSessions(idle)).toBe(true);
    expect(shouldPollSessions({ ...idle, visible: false })).toBe(false);
    expect(shouldPollSessions({ ...idle, documentVisible: false })).toBe(false);
    expect(shouldPollSessions({ ...idle, offline: true })).toBe(false);
    expect(shouldPollSessions({ ...idle, sessions: 1 })).toBe(false);
  });

  it("finds a session that started while the page was open", async () => {
    vi.useFakeTimers();
    try {
      let listed = JSON.stringify([]);
      callToolMock.mockImplementation(async (_grant, name) => {
        if (name === "terminal.list") return listed;
        if (name === "terminal.resize") return JSON.stringify({ rows: 24, cols: 80 });
        if (name === "terminal.read") return JSON.stringify({ data: "", cursor: 0 });
        throw new Error(`the test did not expect a ${name} call`);
      });
      render(<TerminalWorkspace grant={GRANT} />);
      await act(async () => {
        await vi.advanceTimersByTimeAsync(0);
      });
      expect(screen.getByText(/No terminal is open on this machine/)).toBeInTheDocument();

      listed = JSON.stringify([{ id: "late-1", kind: "pty" }]);
      await act(async () => {
        await vi.advanceTimersByTimeAsync(10_000);
      });

      // A page that keeps saying "no session" while a shell runs is the bug this surface exists to
      // avoid: the list was read once, before the shell existed, and no device event announces it.
      expect(screen.getByRole("tab", { name: /^pty/ })).toBeInTheDocument();
    } finally {
      vi.useRealTimers();
    }
  });

  it("opens a pty session as a tab that says its kind and age", async () => {
    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();

    const tab = await screen.findByRole("tab", { name: /^pty · \d+s/ });
    expect(tab).toHaveTextContent(/^pty · \d+s/);
    expect(tab).not.toHaveTextContent(/^pty \d/);
    expect(callToolMock).toHaveBeenCalledWith(GRANT, "terminal.create", { kind: "pty" });
  });

  it("paints the terminal on the page's canvas, not a black one", async () => {
    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    await screen.findByRole("tab", { name: /pty · / });

    // jsdom loads no sheet, so the seam's fallback is what it sees. s5-visual-gap-audit-round14 R3:
    // the fallback is now the S5 white canvas (#ffffff), not the stale warm #fbf9f4 or #10151c.
    expect(mockedXterm.instances[0].options.theme).toMatchObject({ background: "#ffffff" });
  });

  it("keeps the session's secondary actions in one menu", async () => {
    const { container } = render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    await screen.findByRole("tab", { name: /pty · / });

    const menu = container.querySelector("details.session-menu");
    expect(menu).not.toBeNull();
    expect(menu).not.toHaveAttribute("open");
    expect(screen.getByLabelText("Terminal tools")).toBeInTheDocument();
    // The actions exist inside the popover, not as a second row of toolbar buttons.
    expect(within(menu as HTMLElement).getByRole("button", { name: "Rename tab" })).toBeInTheDocument();
    expect(within(menu as HTMLElement).getByRole("button", { name: "Export log" })).toBeInTheDocument();
  });

  it("closes the menu once an action opens its dialog", async () => {
    const { container } = render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    await screen.findByRole("tab", { name: /pty · / });
    const menu = container.querySelector("details.session-menu") as HTMLDetailsElement;
    menu.open = true;

    fireEvent.click(within(menu).getByRole("button", { name: "Rename tab" }));

    expect(await screen.findByRole("dialog", { name: "Rename tab" })).toBeInTheDocument();
    expect(menu.open).toBe(false);
  });

  it("renames the active tab and the name survives the next poll", async () => {
    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    await screen.findByRole("tab", { name: /pty · / });

    fireEvent.click(screen.getByRole("button", { name: "Rename tab" }));
    const dialog = await screen.findByRole("dialog", { name: "Rename tab" });
    const input = within(dialog).getByLabelText("Tab name");
    // The field opens empty: the generated label is the placeholder, not a value Save would store.
    expect((input as HTMLInputElement).value).toBe("");
    expect((input as HTMLInputElement).placeholder).toMatch(/^pty · \d+s$/);

    fireEvent.change(input, { target: { value: "  prod   db " } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Save" }));

    const renamed = await screen.findByRole("tab", { name: /prod db/ });
    expect(renamed).toHaveTextContent("prod db");
    // A user-named tab keeps exactly that name: the age is not appended to it.
    expect(renamed).not.toHaveTextContent(/pty · /);
    // The tab's new name IS the confirmation; no sentence repeats it in the page chrome.

    const before = reads();
    await waitFor(() => expect(reads()).toBeGreaterThan(before), { timeout: 2_000 });
    expect(screen.getByRole("tab", { name: /prod db/ })).toBeInTheDocument();
    expect(screen.queryByRole("tab", { name: /pty · / })).not.toBeInTheDocument();
  });

  it("saves an empty rename as no custom title, so the label keeps its live age", async () => {
    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    await screen.findByRole("tab", { name: /pty · / });

    fireEvent.click(screen.getByRole("button", { name: "Rename tab" }));
    const dialog = await screen.findByRole("dialog", { name: "Rename tab" });
    const input = within(dialog).getByLabelText("Tab name") as HTMLInputElement;
    expect(input.value).toBe("");
    expect(input.placeholder).toMatch(/^pty · \d+s$/);

    // The generated label is a placeholder, not a stored name. Advancing the clock before Save
    // separates the two: a generated label now says 1m, while the old bug's saved "pty · 0s"
    // would still say 0s.
    const clock = vi.spyOn(Date, "now").mockReturnValue(Date.now() + 65_000);
    try {
      fireEvent.click(within(dialog).getByRole("button", { name: "Save" }));

      expect(screen.queryByRole("dialog", { name: "Rename tab" })).not.toBeInTheDocument();
      const tab = await screen.findByRole("tab", { name: /^pty · 1m/ });
      expect(tab).toHaveTextContent(/^pty · 1m/);

      // Nothing was stored: reopening offers the same empty field, and the placeholder is the
      // generated label the tab is showing right now.
      fireEvent.click(screen.getByRole("button", { name: "Rename tab" }));
      const reopened = await screen.findByRole("dialog", { name: "Rename tab" });
      const again = within(reopened).getByLabelText("Tab name") as HTMLInputElement;
      expect(again.value).toBe("");
      expect(again.placeholder).toMatch(/^pty · 1m$/);
    } finally {
      clock.mockRestore();
    }
  });

  it("labels a second tab by its kind and age too, and the session id keeps them apart", async () => {
    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    await screen.findByRole("tab", { name: /^pty · \d+s/ });
    await startPtyTab();
    await waitFor(() => expect(screen.getAllByRole("tab")).toHaveLength(2));

    const [first, second] = screen.getAllByRole("tab");
    expect(first).toHaveTextContent(/^pty · \d+s/);
    expect(second).toHaveTextContent(/^pty · \d+s/);
    // The name no longer numbers the tabs, so the device session is what tells two pty tabs apart.
    expect(first).toHaveTextContent("#1");
    expect(second).toHaveTextContent("#2");
  });

  it("gives a new default label beside a tab that was renamed", async () => {
    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    await screen.findByRole("tab", { name: /^pty · \d+s/ });

    fireEvent.click(screen.getByRole("button", { name: "Rename tab" }));
    const dialog = await screen.findByRole("dialog", { name: "Rename tab" });
    fireEvent.change(within(dialog).getByLabelText("Tab name"), { target: { value: "prod db" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Save" }));
    await screen.findByRole("tab", { name: /prod db/ });

    await startPtyTab();
    await waitFor(() => expect(screen.getAllByRole("tab")).toHaveLength(2));
    const [named, generated] = screen.getAllByRole("tab");
    expect(named).toHaveTextContent("prod db");
    expect(named).not.toHaveTextContent(/pty · /);
    expect(generated).toHaveTextContent(/^pty · \d+s/);
  });

  it("moves between session tabs with arrow keys and labels the output tabpanel", async () => {
    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    await startPtyTab();
    const tabs = await screen.findAllByRole("tab");
    expect(tabs).toHaveLength(2);
    // Opening a second session takes the screen, so it carries the single Tab stop.
    expect(tabs[1].tabIndex).toBe(0);
    expect(tabs[0].tabIndex).toBe(-1);

    const panel = screen.getByRole("tabpanel", { name: /pty/ });
    expect(panel).toHaveAttribute("id", tabs[1].getAttribute("aria-controls"));
    expect(panel).toHaveAttribute("aria-labelledby", tabs[1].id);

    fireEvent.keyDown(tabs[1], { key: "ArrowRight" });
    expect(tabs[0]).toHaveFocus();
    expect(tabs[0]).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("tabpanel", { name: /pty/ })).toHaveAttribute("aria-labelledby", tabs[0].id);
    fireEvent.keyDown(tabs[0], { key: "End" });
    expect(tabs[1]).toHaveFocus();
  });

  it("shows no tab label when no session is attached", async () => {
    render(<TerminalWorkspace grant={GRANT} />);
    expect(await screen.findByText(/No terminal is open on this machine/)).toBeInTheDocument();

    // There is no session, so there is no kind or age to claim.
    expect(screen.queryByRole("tab")).not.toBeInTheDocument();
    expect(screen.queryByText(/^pty · /)).not.toBeInTheDocument();
  });
});

describe("TerminalWorkspace transcript", () => {
  it("downloads what the device retains without moving the tab's own cursor", async () => {
    const readCursors: number[] = [];
    callToolMock.mockImplementation(async (_grant, name, args) => {
      if (name === "terminal.create") return JSON.stringify({ id: "t1" });
      if (name === "txn.begin") return JSON.stringify({ txn: "txn-test" });
      if (name === "terminal.resize") return JSON.stringify({ rows: 24, cols: 80 });
      if (name === "terminal.list") return JSON.stringify([{ id: "t1", kind: "pty" }]);
      if (name === "terminal.read") {
        readCursors.push(Number(args?.cursor));
        return JSON.stringify({ data: "hello\n", cursor: 6 });
      }
      throw new Error(`the test did not expect a ${name} call`);
    });

    const blobs: Blob[] = [];
    const createObjectURL = vi.fn((blob: Blob) => {
      blobs.push(blob);
      return "blob:transcript";
    });
    Object.defineProperty(URL, "createObjectURL", { configurable: true, value: createObjectURL });
    const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});

    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    await screen.findByRole("tab", { name: /^pty/ });
    // The tab's first poll has already taken its own cursor to 6.
    await waitFor(() => expect(readCursors.length).toBeGreaterThan(0));

    fireEvent.click(screen.getByRole("button", { name: "Export log" }));
    expect(await screen.findByText("Exported 6 bytes.")).toBeInTheDocument();

    expect(createObjectURL).toHaveBeenCalledTimes(1);
    const file = await blobs[0].text();
    expect(file).toContain("Summrise terminal transcript");
    expect(file).toContain("session: t1");
    expect(file).toContain("range: bytes 0..6 of this session's output");
    expect(file).toContain("dropped: none — the whole session is retained");
    expect(file).toContain("---\nhello\n");
    const anchor = click.mock.instances[0] as HTMLAnchorElement;
    expect(anchor.download).toBe("t1.log");

    const afterExport = readCursors.length;
    await waitFor(() => expect(readCursors.length).toBeGreaterThan(afterExport), { timeout: 2_000 });
    expect(readCursors.slice(afterExport).every((cursor) => cursor === 6)).toBe(true);
  });

  it("moves the cursor to the earliest retained byte when the device refuses it as too old", async () => {
    const readCursors: number[] = [];
    callToolMock.mockImplementation(async (_grant, name, args) => {
      if (name === "terminal.create") return JSON.stringify({ id: "t1" });
      if (name === "txn.begin") return JSON.stringify({ txn: "txn-test" });
      if (name === "terminal.resize") return JSON.stringify({ rows: 24, cols: 80 });
      if (name === "terminal.list") return JSON.stringify([{ id: "t1", kind: "pty" }]);
      if (name === "terminal.read") {
        const cursor = Number(args?.cursor);
        readCursors.push(cursor);
        if (cursor < 4096) {
          throw new ToolError(
            "terminal.read: the cursor 0 is older than the retained output, which starts at 4096",
            200,
            null,
            true
          );
        }
        return JSON.stringify({ data: "", cursor: 4096 });
      }
      throw new Error(`the test did not expect a ${name} call`);
    });

    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    await screen.findByRole("tab", { name: /^pty/ });

    await waitFor(() => expect(readCursors).toContain(4096), { timeout: 3_000 });
    expect(readCursors[0]).toBe(0);
    expect(callToolMock).toHaveBeenCalledWith(GRANT, "terminal.list", {}, { poll: true });
  });

  it("leaves the cursor alone after a transient read failure", async () => {
    const readCursors: number[] = [];
    let attempts = 0;
    callToolMock.mockImplementation(async (_grant, name, args) => {
      if (name === "terminal.create") return JSON.stringify({ id: "t1" });
      if (name === "txn.begin") return JSON.stringify({ txn: "txn-test" });
      if (name === "terminal.resize") return JSON.stringify({ rows: 24, cols: 80 });
      if (name === "terminal.list") return JSON.stringify([{ id: "t1", kind: "pty" }]);
      if (name === "terminal.read") {
        const cursor = Number(args?.cursor);
        readCursors.push(cursor);
        attempts += 1;
        if (attempts === 1) return JSON.stringify({ data: "", cursor: 6 });
        if (attempts === 2) throw new ToolError("Failed to fetch", 0);
        return JSON.stringify({ data: "", cursor: 6 });
      }
      throw new Error(`the test did not expect a ${name} call`);
    });

    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    await screen.findByRole("tab", { name: /^pty/ });

    await waitFor(
      () => expect(readCursors.filter((cursor) => cursor === 6).length).toBeGreaterThanOrEqual(2),
      { timeout: 3_000 }
    );
    expect(readCursors.slice(1).every((cursor) => cursor === 6)).toBe(true);
  });

  it("recovers on the next poll when a too-old refusal arrives during a read fault", async () => {
    const readCursors: number[] = [];
    let attempts = 0;
    let releaseTooOld!: () => void;
    const transientFaultSeen = new Promise<void>((resolve) => {
      releaseTooOld = resolve;
    });

    callToolMock.mockImplementation(async (_grant, name, args) => {
      if (name === "terminal.create") return JSON.stringify({ id: "t1" });
      if (name === "txn.begin") return JSON.stringify({ txn: "txn-test" });
      if (name === "terminal.resize") return JSON.stringify({ rows: 24, cols: 80 });
      if (name === "terminal.list") return JSON.stringify([{ id: "t1", kind: "pty" }]);
      if (name === "terminal.read") {
        const cursor = Number(args?.cursor);
        readCursors.push(cursor);
        attempts += 1;
        if (attempts === 1) return JSON.stringify({ data: "", cursor: 6 });
        if (attempts === 2) throw new ToolError("Failed to fetch", 0);
        if (cursor < 4096) {
          // Hold the too-old refusal until the transient fault is on screen: this is the case where
          // `fail` already has a fault to update, not the first-failure path `diagnose` handles.
          await transientFaultSeen;
          throw new ToolError(
            `terminal.read: the cursor ${cursor} is older than the retained output, which starts at 4096`,
            200,
            null,
            true
          );
        }
        return JSON.stringify({ data: "", cursor: 4096 });
      }
      throw new Error(`the test did not expect a ${name} call`);
    });

    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    await screen.findByRole("tab", { name: /^pty/ });

    expect(await screen.findByRole("alert")).toHaveTextContent("Failed to fetch");
    releaseTooOld();

    await waitFor(() => expect(readCursors).toContain(4096), { timeout: 3_000 });
    const recoveredAt = readCursors.indexOf(4096);
    expect(recoveredAt).toBeGreaterThan(0);
    expect(readCursors[recoveredAt - 1]).toBe(6);
    await waitFor(() => expect(screen.queryByRole("alert")).not.toBeInTheDocument());
  });
});

describe("TerminalWorkspace stream recovery", () => {
  /**
   * Open the workspace's one session on a stream the test drives.
   *
   * `read` answers any polling read, so a test that expects the stream never to fall back to the
   * polling loop can assert on the source it keeps instead. The returned source is the live
   * connection the feed actually holds, not an earlier attempt an effect has already closed; the
   * renderer is returned too, so a test can re-render the page under a rebuilt grant.
   */
  async function openStreamTab(
    read: (args: Record<string, unknown>) => string | Promise<string> = () =>
      JSON.stringify({ data: "", cursor: 0 })
  ) {
    callToolMock.mockImplementation(async (_grant, name, args) => {
      if (name === "terminal.list") return JSON.stringify([{ id: "t1", kind: "pty" }]);
      if (name === "terminal.resize") return JSON.stringify({ rows: 24, cols: 80 });
      if (name === "terminal.read") return read((args ?? {}) as Record<string, unknown>);
      throw new Error(`the test did not expect a ${name} call`);
    });
    vi.stubGlobal("EventSource", TestTerminalSource);
    const { rerender } = render(<TerminalWorkspace grant={GRANT} />);
    await screen.findByRole("tab", { name: /^pty/ });
    return { source: await nextLiveSource(), rerender };
  }

  /** Wait for a live connection other than `previous`; the feed opens one per recovery. */
  async function nextLiveSource(previous?: TestTerminalSource): Promise<TestTerminalSource> {
    return waitFor(
      () => {
        const live = TestTerminalSource.instances.filter((entry) => !entry.closed);
        const latest = live[live.length - 1];
        expect(latest).toBeDefined();
        if (previous) expect(latest).not.toBe(previous);
        return latest;
      },
      { timeout: 3_000 }
    );
  }

  it("reopens the stream at the earliest retained cursor, draws its bytes and clears the fault", async () => {
    const { source } = await openStreamTab();
    expect(source.from()).toBe(0);

    act(() => {
      source.emit("fault", { sentence: tooOld(0, 4096), status: 200 });
    });
    // The tab explains the drop while it reconnects, rather than going dark with an empty pane.
    expect(screen.getByRole("alert")).toHaveTextContent(/earliest output the machine retains/);

    const reopened = await nextLiveSource(source);
    expect(reopened.from()).toBe(4096);

    act(() => {
      reopened.emit("output", { data: "retained\n", cursor: 4105 });
    });

    expect(mockedXterm.instances[0].write).toHaveBeenCalledWith("retained\n");
    await waitFor(() => expect(screen.queryByRole("alert")).not.toBeInTheDocument());
  });

  it("moves again when the reconnected stream is refused with a newer earliest", async () => {
    const { source } = await openStreamTab();

    act(() => {
      source.emit("fault", { sentence: tooOld(0, 4096), status: 200 });
    });
    const second = await nextLiveSource(source);
    expect(second.from()).toBe(4096);

    act(() => {
      second.emit("fault", { sentence: tooOld(4096, 8192), status: 200 });
    });
    const third = await nextLiveSource(second);
    expect(third.from()).toBe(8192);

    act(() => {
      third.emit("output", { data: "caught up\n", cursor: 8202 });
    });
    expect(mockedXterm.instances[0].write).toHaveBeenCalledWith("caught up\n");
    await waitFor(() => expect(screen.queryByRole("alert")).not.toBeInTheDocument());
  });

  it("pages the retained ring with limit and opens the stream at the reached cursor", async () => {
    const page1 = "a".repeat(65_536);
    const page2 = "b".repeat(65_536);
    const page3 = "c".repeat(100);
    const start = 1024;
    const second = start + page1.length;
    const third = second + page2.length;
    const reached = third + page3.length;
    const readCursors: number[] = [];
    const { source } = await openStreamTab((args) => {
      const cursor = Number(args.cursor);
      readCursors.push(cursor);
      if (cursor === start) return JSON.stringify({ data: page1, cursor: second });
      if (cursor === second) return JSON.stringify({ data: page2, cursor: third });
      if (cursor === third) return JSON.stringify({ data: page3, cursor: reached });
      throw new Error(`the test did not expect a read at ${cursor}`);
    });

    await act(async () => {
      source.emit("fault", { sentence: tooOld(0, start), status: 200 });
    });

    // The recovery is a sequence of bounded reads, not one subscribe frame carrying the ring.
    expect(readCursors).toEqual([start, second, third]);
    const pages = callToolMock.mock.calls.filter(([, name]) => name === "terminal.read");
    expect(pages[0][2]).toEqual({ id: "t1", cursor: start, limit: 65_536 });
    expect(pages[0][3]).toEqual({ poll: true });

    // A short page is the ring's end, so the stream opens at the byte the last page reached.
    const reopened = await nextLiveSource(source);
    expect(reopened.from()).toBe(reached);

    await waitFor(() =>
      expect(mockedXterm.instances[0].write.mock.calls.length).toBeGreaterThanOrEqual(3)
    );
    const written = mockedXterm.instances[0].write.mock.calls.map(([text]) => text);
    expect(written.slice(0, 3)).toEqual([page1, page2, page3]);
    // The pages answered the too-old sentence; nothing is left to say.
    await waitFor(() => expect(screen.queryByRole("alert")).not.toBeInTheDocument());
  });

  it("disables the limit when an older device refuses it and reconnects at the retained start", async () => {
    const limited: number[] = [];
    const { source } = await openStreamTab((args) => {
      if (args.limit !== undefined) {
        limited.push(Number(args.cursor));
        throw new ToolError(
          "terminal.read: unknown field `limit`, expected one of `id`, `cursor`, `wait_ms`",
          200,
          null,
          true
        );
      }
      return JSON.stringify({ data: "", cursor: Number(args.cursor) });
    });

    act(() => {
      source.emit("fault", { sentence: tooOld(0, 4096), status: 200 });
    });
    const second = await nextLiveSource(source);
    expect(second.from()).toBe(4096);
    expect(limited).toEqual([4096]);

    // The field is not sent again: a second refusal takes the same pre-paging path.
    act(() => {
      second.emit("fault", { sentence: tooOld(4096, 8192), status: 200 });
    });
    const third = await nextLiveSource(second);
    expect(third.from()).toBe(8192);
    expect(limited).toEqual([4096]);
  });

  it("stops chasing a ring that keeps outrunning it and reads the newest tail", async () => {
    const tailCursors: number[] = [];
    const limitedCursors: number[] = [];
    const text = "newest retained\n";
    const start = 4096;
    const jumps = 17; // The page cap: the ring moves faster than the pages catch it.
    const reached = start + jumps * 65_536;
    const end = reached + 50_000;
    const tailFrom = end - 4096;
    const { source } = await openStreamTab((args) => {
      const cursor = Number(args.cursor);
      if (cursor === Number.MAX_SAFE_INTEGER) {
        // `terminal.read` past the end is how the tab learns the current end without guessing.
        throw new ToolError(
          `terminal.read: the cursor ${cursor} is past the session's end (${end})`,
          200,
          null,
          true
        );
      }
      if (args.limit !== undefined) {
        limitedCursors.push(cursor);
        // Every page is refused with a newer retained start: the flood is outrunning the reader.
        throw new ToolError(tooOld(cursor, cursor + 65_536), 200, null, true);
      }
      tailCursors.push(cursor);
      return JSON.stringify({ data: text, cursor: tailFrom + text.length });
    });

    act(() => {
      source.emit("fault", { sentence: tooOld(0, start), status: 200 });
    });

    // The cap is a cut, not an end: the feed reads the newest tail from just below the session's
    // end, names the bytes between where paging stopped and that tail, and reopens the stream
    // from where that read finished. The tab keeps its Try again, not a dead sentence.
    expect(await screen.findByRole("alert")).toHaveTextContent(
      `${tailFrom - reached} bytes were dropped`
    );
    expect(tailCursors).toContain(tailFrom);
    expect(limitedCursors).toHaveLength(jumps);
    expect(mockedXterm.instances[0].write).toHaveBeenCalledWith(text);
    const reopened = await nextLiveSource(source);
    expect(reopened.from()).toBe(tailFrom + text.length);
    expect(screen.getByRole("alert")).toHaveTextContent(/newest retained output/);
    expect(screen.getByRole("button", { name: "Try again" })).toBeInTheDocument();
  });

  it("names the gap when the catch-up guard expires before a page answers", async () => {
    const tailText = "tail after guard\n";
    const end = 600_000;
    const tailFrom = end - 4096;
    const { source } = await openStreamTab((args) => {
      if (args.limit !== undefined) {
        // The page never answers; only the catch-up's 12 s guard ends the wait.
        return new Promise<string>(() => {});
      }
      if (Number(args.cursor) === Number.MAX_SAFE_INTEGER) {
        throw new ToolError(
          `terminal.read: the cursor ${Number(args.cursor)} is past the session's end (${end})`,
          200,
          null,
          true
        );
      }
      return JSON.stringify({ data: tailText, cursor: tailFrom + tailText.length });
    });

    vi.useFakeTimers();
    try {
      act(() => {
        source.emit("fault", { sentence: tooOld(0, 4096), status: 200 });
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(12_000);
      });

      // The page was abandoned, the newest tail was drawn instead, and the gap between where
      // paging stopped and that tail is named. The tab is still the operator's to retry.
      expect(screen.getByRole("alert")).toHaveTextContent(
        `${tailFrom - 4096} bytes were dropped`
      );
      expect(mockedXterm.instances[0].write).toHaveBeenCalledWith(tailText);
      const reopened = TestTerminalSource.instances.filter((entry) => !entry.closed).pop();
      expect(reopened?.from()).toBe(tailFrom + tailText.length);
      expect(screen.getByRole("button", { name: "Try again" })).toBeInTheDocument();
    } finally {
      vi.useRealTimers();
    }
  });

  it("reads the newest tail when a recovery stream stays silent", async () => {
    const readCursors: number[] = [];
    const limited: number[] = [];
    const text = "tail after silence\n";
    const end = 500_000;
    const tailFrom = end - 4096;
    const { source } = await openStreamTab((args) => {
      const cursor = Number(args.cursor);
      if (args.limit !== undefined) {
        limited.push(cursor);
        // An older device refuses the field, so the pre-paging reconnect is the recovery.
        throw new ToolError(
          "terminal.read: the arguments do not match the tool's input schema.",
          400
        );
      }
      if (cursor === Number.MAX_SAFE_INTEGER) {
        throw new ToolError(
          `terminal.read: the cursor ${cursor} is past the session's end (${end})`,
          200,
          null,
          true
        );
      }
      readCursors.push(cursor);
      return JSON.stringify({ data: text, cursor: tailFrom + text.length });
    });

    vi.useFakeTimers();
    try {
      act(() => {
        source.emit("fault", { sentence: tooOld(0, 4096), status: 200 });
      });
      // The older device refused `limit`, so the feed reconnects at the start the refusal named;
      // this connection says nothing.
      await act(async () => {
        await vi.advanceTimersByTimeAsync(400);
      });
      const silent = TestTerminalSource.instances.filter((entry) => !entry.closed).pop();
      expect(silent?.from()).toBe(4096);
      expect(limited).toEqual([4096]);

      // The catch-up guard gives it its bound, then the tab reads the newest tail instead of
      // waiting forever for a megabyte the device is not delivering at the moving start.
      await act(async () => {
        await vi.advanceTimersByTimeAsync(12_000);
      });

      expect(readCursors).toContain(tailFrom);
      expect(mockedXterm.instances[0].write).toHaveBeenCalledWith(text);
      expect(screen.getByRole("alert")).toHaveTextContent(/sent nothing within 12 seconds/);
      expect(screen.getByRole("alert")).toHaveTextContent(`${tailFrom} bytes were dropped`);
      const reopened = TestTerminalSource.instances.filter((entry) => !entry.closed).pop();
      expect(reopened?.from()).toBe(tailFrom + text.length);
    } finally {
      vi.useRealTimers();
    }
  });

  it("asks from the current cursor when Try again follows a too-old refusal", async () => {
    const { source } = await openStreamTab();
    act(() => {
      source.emit("output", { data: "first\n", cursor: 6 });
    });
    act(() => {
      source.emit("fault", { sentence: tooOld(6, 4096), status: 200 });
    });
    expect(screen.getByRole("alert")).toHaveTextContent(/earliest output the machine retains/);

    fireEvent.click(screen.getByRole("button", { name: "Try again" }));

    const reopened = await nextLiveSource(source);
    expect(reopened.from()).toBe(4096);
    // None of the connections opened after the refusal repeats the cursor it refused.
    expect(TestTerminalSource.instances.slice(1).every((entry) => entry.from() === 4096)).toBe(true);
    await waitFor(() => expect(screen.queryByRole("alert")).not.toBeInTheDocument());
  });

  it("keeps its stream across a parent render that rebuilds the grant object", async () => {
    const { source, rerender } = await openStreamTab();
    const connections = TestTerminalSource.instances.length;

    // The Device page rebuilds `{deviceId, envelope: null}` on every five-second fleet poll. That
    // new identity must not tear the feed down: a restart would abandon the recovery it is in and
    // open the stream at the moving start again, which is how the live tab stayed dark.
    rerender(<TerminalWorkspace grant={{ ...GRANT }} />);
    await act(async () => {});

    expect(TestTerminalSource.instances).toHaveLength(connections);
    expect(source.closed).toBe(false);
  });
});

describe("TerminalWorkspace text size", () => {
  afterEach(() => {
    window.localStorage.removeItem(FONT_SIZE_KEY);
  });

  it("opens a tab at the default size", async () => {
    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    await screen.findByRole("tab", { name: /pty · / });

    await waitFor(() => expect(mockedXterm.instances).toHaveLength(1));
    expect(mockedXterm.instances[0].options.fontSize).toBe(DEFAULT_FONT_SIZE);
  });

  it("sizes every open terminal in place and remembers the choice", async () => {
    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    await screen.findByRole("tab", { name: /pty · / });
    await startPtyTab();
    await waitFor(() => expect(mockedXterm.instances).toHaveLength(2));
    await waitFor(() => expect(mockedFit.instances).toHaveLength(2));
    const fitsBefore = mockedFit.instances.map((instance) => instance.fit.mock.calls.length);

    fireEvent.click(screen.getByRole("button", { name: "A+" }));

    // Every open tab is refitted into the host it already has, and none of them is recreated.
    expect(mockedFit.instances.map((instance) => instance.fit.mock.calls.length)).toEqual(
      fitsBefore.map((count) => count + 1)
    );
    expect(mockedXterm.instances.map((instance) => instance.options.fontSize)).toEqual([14, 14]);
    expect(window.localStorage.getItem(FONT_SIZE_KEY)).toBe("14");
    expect(screen.getByRole("button", { name: "A+" })).toHaveAttribute(
      "title",
      "Larger terminal text (now 14)"
    );
  });

  it("creates the next tab at the size already chosen", async () => {
    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    await screen.findByRole("tab", { name: /pty · / });
    fireEvent.click(screen.getByRole("button", { name: "A+" }));

    await startPtyTab();
    await waitFor(() => expect(mockedXterm.instances).toHaveLength(2));
    expect(mockedXterm.instances[1].options.fontSize).toBe(14);
  });

  it("reads the remembered size before the first tab exists", async () => {
    window.localStorage.setItem(FONT_SIZE_KEY, "18");

    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    await screen.findByRole("tab", { name: /pty · / });

    await waitFor(() => expect(mockedXterm.instances).toHaveLength(1));
    expect(mockedXterm.instances[0].options.fontSize).toBe(18);
    expect(screen.getByRole("button", { name: "A+" })).toHaveAttribute(
      "title",
      "Larger terminal text (now 18)"
    );
  });

  it("disables A− at the minimum the layout survives", async () => {
    window.localStorage.setItem(FONT_SIZE_KEY, String(MIN_FONT_SIZE));
    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    await screen.findByRole("tab", { name: /pty · / });

    expect(screen.getByRole("button", { name: "A−" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "A+" })).toBeEnabled();
  });

  it("disables A+ at the maximum", async () => {
    window.localStorage.setItem(FONT_SIZE_KEY, String(MAX_FONT_SIZE));
    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    await screen.findByRole("tab", { name: /pty · / });

    expect(screen.getByRole("button", { name: "A+" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "A−" })).toBeEnabled();
  });

  it("renders and opens a tab when the browser refuses storage access", async () => {
    // A browser with cookies or site data blocked throws on the property itself, not on getItem: the
    // workspace must still render, and the size falls back to the default for this visit.
    const descriptor = Object.getOwnPropertyDescriptor(window, "localStorage");
    Object.defineProperty(window, "localStorage", {
      configurable: true,
      get() {
        throw new Error("The browser blocked storage.");
      }
    });
    try {
      render(<TerminalWorkspace grant={GRANT} />);
      await startPtyTab();
      await screen.findByRole("tab", { name: /pty · / });
      expect(screen.getByRole("button", { name: "A+" })).toBeEnabled();
      await waitFor(() => expect(mockedXterm.instances).toHaveLength(1));
      expect(mockedXterm.instances[0].options.fontSize).toBe(DEFAULT_FONT_SIZE);
    } finally {
      restoreGlobal(window, "localStorage", descriptor);
    }
  });
});

describe("TerminalWorkspace session end", () => {
  /**
   * Answer the workspace's terminal calls, serving `answer` to every read.
   *
   * Returns the read count: a tab that discovered its session ended must stop asking, and the
   * count is how a test sees that.
   */
  function serveRead(answer: Record<string, unknown>): () => number {
    let reads = 0;
    callToolMock.mockImplementation(async (_grant, name) => {
      if (name === "terminal.create") return JSON.stringify({ id: "t1" });
      if (name === "txn.begin") return JSON.stringify({ txn: "txn-test" });
      if (name === "terminal.resize") return JSON.stringify({ rows: 24, cols: 80 });
      if (name === "terminal.list") return JSON.stringify([{ id: "t1", kind: "pty" }]);
      if (name === "terminal.read") {
        reads += 1;
        return JSON.stringify(answer);
      }
      throw new Error(`the test did not expect a ${name} call`);
    });
    return () => reads;
  }

  it("marks the tab ended with the exit code and asks no further", async () => {
    const readCount = serveRead({
      data: "bye\n",
      cursor: 4,
      alive: false,
      exit_code: 7,
      signal: null
    });

    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    const tab = await screen.findByRole("tab", { name: /^pty/ });

    expect(await screen.findByRole("alert")).toHaveTextContent(
      "The session ended with exit code 7. The output above is what it printed."
    );
    // The last bytes still reach the terminal: output is queued for the next frame, so the write
    // lands just after the mark rather than before it — and it is not dropped.
    await waitFor(() => expect(mockedXterm.instances).toHaveLength(1));
    await waitFor(() => expect(mockedXterm.instances[0].write).toHaveBeenCalledWith("bye\n"));
    // One mark: the suffix ends the label, and the old "closed" chip is not drawn beside it.
    expect(tab).toHaveTextContent(/pty.*· ended/);
    expect(within(tab).queryByText("closed")).not.toBeInTheDocument();

    // The read that discovered the end sets `closed`; the next 250 ms tick must send nothing.
    const before = readCount();
    expect(before).toBeGreaterThan(0);
    await new Promise((resolve) => setTimeout(resolve, 600));
    expect(readCount()).toBe(before);
  });

  it("falls back when an older device rejects the wait_ms field", async () => {
    let reads = 0;
    callToolMock.mockImplementation(async (_grant, name, args) => {
      if (name === "terminal.create") return JSON.stringify({ id: "t1" });
      if (name === "txn.begin") return JSON.stringify({ txn: "txn-test" });
      if (name === "terminal.resize") return JSON.stringify({ rows: 24, cols: 80 });
      if (name === "terminal.list") return JSON.stringify([]);
      if (name === "terminal.read") {
        reads += 1;
        if (reads === 1) {
          throw new ToolError("terminal.read: the arguments do not match the tool's input schema.", 400);
        }
        // A device answers from the cursor it was given: the retry starts at 0 and every later read
        // starts at 5, so the one line is handed over once.
        const cursor = (args as { cursor?: number } | undefined)?.cursor ?? 0;
        return cursor === 0
          ? JSON.stringify({ data: "hello", cursor: 5, alive: true })
          : JSON.stringify({ data: "", cursor, alive: true });
      }
      throw new Error(`the test did not expect a ${name} call with ${JSON.stringify(args)}`);
    });

    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();

    await waitFor(() => expect(mockedXterm.instances[0]?.write).toHaveBeenCalledWith("hello"));
    const calls = callToolMock.mock.calls.filter(([, name]) => name === "terminal.read");
    expect(calls[0][2]).toMatchObject({ wait_ms: 15_000 });
    expect(calls[1][2]).toEqual({ id: "t1", cursor: 0 });
    expect(screen.queryByText(/Reading this session failed/)).not.toBeInTheDocument();
  });

  it("does not stack reads while one answer is slow", async () => {
    let reads = 0;
    let release: (value: string) => void = () => {};
    callToolMock.mockImplementation(async (_grant, name) => {
      if (name === "terminal.create") return JSON.stringify({ id: "slow-1" });
      if (name === "txn.begin") return JSON.stringify({ txn: "txn-test" });
      if (name === "terminal.resize") return JSON.stringify({ rows: 24, cols: 80 });
      if (name === "terminal.list") return JSON.stringify([]);
      if (name === "terminal.read") {
        reads += 1;
        return new Promise<string>((resolve) => {
          release = resolve;
        });
      }
      throw new Error(`the test did not expect a ${name} call`);
    });

    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    await waitFor(() => expect(reads).toBe(1), { timeout: 2_000 });

    // Two interval ticks pass while the first read is still unanswered; a second read at the same
    // cursor would duplicate output (or reorder it), which is what "not live" looked like.
    await new Promise((resolve) => setTimeout(resolve, 650));
    expect(reads).toBe(1);

    release(JSON.stringify({ data: "", cursor: 0 }));
  });

  it("leaves a tab alone when the device does not say whether it is alive", async () => {
    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    const tab = await screen.findByRole("tab", { name: /pty · / });

    // The default answer is the older device's `{data, cursor}`; it must not mark the tab.
    await waitFor(() => expect(reads()).toBeGreaterThan(0), { timeout: 2_000 });
    await new Promise((resolve) => setTimeout(resolve, 400));
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(tab).not.toHaveTextContent("ended");
  });

  it("says which signal ended the session", async () => {
    serveRead({ data: "", cursor: 0, alive: false, exit_code: null, signal: "SIGTERM" });

    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();

    expect(await screen.findByRole("alert")).toHaveTextContent(
      "The session ended on signal SIGTERM. The output above is what it printed."
    );
  });

  it("says only that the session ended when the device knows neither fact", async () => {
    serveRead({ data: "", cursor: 0, alive: false, exit_code: null, signal: null });

    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();

    expect(await screen.findByRole("alert")).toHaveTextContent(
      "The session ended. The output above is what it printed."
    );
  });

  it("clears a read fault on a live answer that says alive", async () => {
    let attempts = 0;
    callToolMock.mockImplementation(async (_grant, name) => {
      if (name === "terminal.create") return JSON.stringify({ id: "t1" });
      if (name === "txn.begin") return JSON.stringify({ txn: "txn-test" });
      if (name === "terminal.resize") return JSON.stringify({ rows: 24, cols: 80 });
      if (name === "terminal.list") return JSON.stringify([{ id: "t1", kind: "pty" }]);
      if (name === "terminal.read") {
        attempts += 1;
        if (attempts <= 2) throw new ToolError("Failed to fetch", 0);
        return JSON.stringify({ data: "", cursor: 0, alive: true, exit_code: null, signal: null });
      }
      throw new Error(`the test did not expect a ${name} call`);
    });

    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();

    expect(await screen.findByRole("alert")).toHaveTextContent("Failed to fetch");
    await waitFor(() => expect(screen.queryByRole("alert")).not.toBeInTheDocument(), {
      timeout: 3_000
    });
  });
});

describe("TerminalWorkspace search", () => {
  /** Open the bar from the actions row and hand back its input. */
  function openSearch(): HTMLElement {
    fireEvent.click(screen.getByRole("button", { name: "Find" }));
    return screen.getByPlaceholderText("Find in this terminal");
  }

  it("offers Find only once a session is open", async () => {
    render(<TerminalWorkspace grant={GRANT} />);
    expect(screen.queryByRole("button", { name: "Find" })).not.toBeInTheDocument();
    await startPtyTab();
    await screen.findByRole("tab", { name: /pty · / });
    expect(screen.getByRole("button", { name: "Find" })).toBeEnabled();
  });

  it("finds forward on Enter and backward on Shift+Enter, decorating the matches", async () => {
    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    await screen.findByRole("tab", { name: /pty · / });
    await waitFor(() => expect(mockedSearch.instances).toHaveLength(1));
    const addon = mockedSearch.instances[0];
    // The addon is loaded on this tab's own xterm, so it searches that tab's scrollback and no other.
    expect(mockedXterm.instances[0].loadAddon.mock.calls.map(([loaded]) => loaded)).toContain(addon);

    const input = openSearch();
    expect(input).toHaveFocus();
    // An empty term is not a search: both directions wait for one.
    expect(screen.getByRole("button", { name: "Next" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Previous" })).toBeDisabled();

    fireEvent.change(input, { target: { value: "error" } });
    fireEvent.keyDown(input, { key: "Enter" });

    expect(addon.findNext).toHaveBeenCalledTimes(1);
    expect(addon.findNext.mock.calls[0][0]).toBe("error");
    // Without decorations the addon selects a match but draws nothing, and clearing draws nothing too.
    const next = addon.findNext.mock.calls[0][1];
    expect(next?.decorations).toMatchObject({
      matchBackground: "rgba(11,98,196,.14)",
      activeMatchBackground: "#f2f2f5"
    });
    expect(next?.caseSensitive).toBeUndefined();

    fireEvent.keyDown(input, { key: "Enter", shiftKey: true });
    expect(addon.findPrevious).toHaveBeenCalledTimes(1);
    expect(addon.findPrevious.mock.calls[0][0]).toBe("error");
    expect(addon.findPrevious.mock.calls[0][1]?.decorations).toBeDefined();
    expect(addon.findPrevious.mock.calls[0][1]?.caseSensitive).toBeUndefined();

    fireEvent.click(screen.getByRole("button", { name: "Next" }));
    expect(addon.findNext).toHaveBeenCalledTimes(2);
    fireEvent.click(screen.getByRole("button", { name: "Previous" }));
    expect(addon.findPrevious).toHaveBeenCalledTimes(2);
  });

  it("says No match. on a miss and clears the sentence on the next hit", async () => {
    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    await screen.findByRole("tab", { name: /pty · / });
    const input = openSearch();
    fireEvent.change(input, { target: { value: "error" } });

    mockedSearch.nextResult = false;
    fireEvent.keyDown(input, { key: "Enter" });
    expect(await screen.findByText("No match.")).toBeInTheDocument();

    mockedSearch.nextResult = true;
    fireEvent.keyDown(input, { key: "Enter" });
    await waitFor(() => expect(screen.queryByText("No match.")).not.toBeInTheDocument());
  });

  it("searches while the operator types, without waiting for Enter", async () => {
    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    await screen.findByRole("tab", { name: /pty · / });
    const input = openSearch();
    const addon = mockedSearch.instances[0];

    vi.useFakeTimers();
    try {
      fireEvent.change(input, { target: { value: "line 199" } });
      act(() => {
        vi.advanceTimersByTime(200);
      });
      // A field that waits for Enter reads as broken; the term searches itself after the pause.
      expect(addon.findNext).toHaveBeenCalledWith("line 199", expect.anything());
    } finally {
      vi.useRealTimers();
    }
  });

  it("clears the decorations of the tab it searched when the bar closes", async () => {
    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    await screen.findByRole("tab", { name: /pty · / });
    await waitFor(() => expect(mockedSearch.instances).toHaveLength(1));
    const addon = mockedSearch.instances[0];

    const input = openSearch();
    fireEvent.change(input, { target: { value: "error" } });
    fireEvent.keyDown(input, { key: "Enter" });
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    expect(screen.queryByPlaceholderText("Find in this terminal")).not.toBeInTheDocument();
    expect(addon.clearDecorations).toHaveBeenCalledTimes(1);

    const again = openSearch();
    fireEvent.keyDown(again, { key: "Escape" });
    expect(screen.queryByPlaceholderText("Find in this terminal")).not.toBeInTheDocument();
    expect(addon.clearDecorations).toHaveBeenCalledTimes(2);
  });

  it("closes with Escape from a button in the bar, not only from the field", async () => {
    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    await screen.findByRole("tab", { name: /pty · / });
    await waitFor(() => expect(mockedSearch.instances).toHaveLength(1));
    const addon = mockedSearch.instances[0];

    const input = openSearch();
    fireEvent.change(input, { target: { value: "error" } });
    fireEvent.keyDown(input, { key: "Enter" });

    const close = screen.getByRole("button", { name: "Close" });
    close.focus();
    expect(close).toHaveFocus();
    fireEvent.keyDown(close, { key: "Escape" });

    expect(screen.queryByPlaceholderText("Find in this terminal")).not.toBeInTheDocument();
    expect(addon.clearDecorations).toHaveBeenCalledTimes(1);
  });

  it("toggles the bar back out of the way from Find", async () => {
    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    await screen.findByRole("tab", { name: /pty · / });

    openSearch();
    fireEvent.click(screen.getByRole("button", { name: "Find" }));
    expect(screen.queryByPlaceholderText("Find in this terminal")).not.toBeInTheDocument();
  });

  it("clears the decorations of the tab it leaves and searches the one that is active", async () => {
    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    await screen.findByRole("tab", { name: /pty · / });
    await startPtyTab();
    await waitFor(() => expect(screen.getAllByRole("tab")).toHaveLength(2));
    await waitFor(() => expect(mockedSearch.instances).toHaveLength(2));
    const [first, second] = mockedSearch.instances;

    fireEvent.click(screen.getAllByRole("tab")[0]);
    const input = openSearch();
    fireEvent.change(input, { target: { value: "error" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(first.findNext).toHaveBeenCalledTimes(1);

    // A miss belongs to the tab that was searched, not to the one the operator switches to.
    mockedSearch.nextResult = false;
    fireEvent.keyDown(input, { key: "Enter" });
    expect(await screen.findByText("No match.")).toBeInTheDocument();
    mockedSearch.nextResult = true;

    const clearedBefore = first.clearDecorations.mock.calls.length;
    fireEvent.click(screen.getAllByRole("tab")[1]);
    expect(first.clearDecorations.mock.calls.length).toBe(clearedBefore + 1);
    expect(screen.queryByText("No match.")).not.toBeInTheDocument();
    // The bar stayed open, so the next step is the newly active tab's search.
    fireEvent.keyDown(input, { key: "Enter" });
    expect(second.findNext).toHaveBeenCalledTimes(1);
    expect(second.findNext.mock.calls[0][0]).toBe("error");
    expect(first.findNext).toHaveBeenCalledTimes(2);
  });

  it("never asks the device anything", async () => {
    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    await screen.findByRole("tab", { name: /pty · / });
    const before = callToolMock.mock.calls.length;

    const input = openSearch();
    fireEvent.change(input, { target: { value: "error" } });
    fireEvent.keyDown(input, { key: "Enter" });
    fireEvent.keyDown(input, { key: "Enter", shiftKey: true });
    fireEvent.click(screen.getByRole("button", { name: "Next" }));
    fireEvent.click(screen.getByRole("button", { name: "Close" }));

    // No await between the bar's actions and this assertion, so the tab's poll cannot have run: every
    // call the workspace made was there before the search started.
    expect(callToolMock.mock.calls.length).toBe(before);
  });
});

describe("TerminalWorkspace recovery", () => {
  it("shows a preset's open failure even with no tab open", async () => {
    const connections = vi.mocked(api.connections);
    connections.mockResolvedValueOnce([
      { id: "c1", name: "local shell", kind: "pty" }
    ] as never);
    callToolMock.mockImplementation(async (_grant, name) => {
      if (name === "terminal.list") return JSON.stringify([]);
      if (name === "terminal.create") throw new ToolError("device disconnected", 502);
      throw new Error(`the test did not expect a ${name} call`);
    });

    render(<TerminalWorkspace grant={GRANT} />);
    fireEvent.click(await screen.findByText("Saved connections (SSH / serial) (1)"));
    fireEvent.click(screen.getByRole("button", { name: "Open" }));

    const refusal = await screen.findByText(
      "Could not open the terminal. Check the connection details, then try again."
    );
    expect(refusal).toHaveAttribute("title", "device disconnected");
    expect(screen.queryByRole("tab")).not.toBeInTheDocument();
  });

  it("keeps the tab's close control out of the tab button", async () => {
    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    const close = screen.getByRole("button", { name: /^Close pty · / });
    expect(close.tagName).toBe("BUTTON");
    expect(close.closest("button")).toBe(close);
    expect(screen.getByRole("tab", { name: /pty · / }).contains(close)).toBe(false);
  });

  it("asks before closing a live session, and keeps it when the operator declines", async () => {
    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();

    fireEvent.click(screen.getByRole("button", { name: /^Close pty · / }));
    const dialog = await screen.findByRole("dialog", { name: /^Close pty · / });
    // The old sentence said the process keeps running while the only button ended it. Both facts
    // are now named, and the safe one is the primary action.
    expect(within(dialog).getByText(/leaves the terminal running on this computer/)).toBeInTheDocument();
    expect(within(dialog).getByText(/stops what is running in the terminal/)).toBeInTheDocument();
    expect(callToolMock.mock.calls.some(([, name]) => name === "terminal.close")).toBe(false);

    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(screen.queryByRole("dialog", { name: /^Close pty · / })).not.toBeInTheDocument();
    expect(callToolMock.mock.calls.some(([, name]) => name === "terminal.close")).toBe(false);
    expect(screen.getByRole("tab", { name: /pty · / })).toBeInTheDocument();
  });

  it("detaches without ending the shell, and offers the session again", async () => {
    // The device keeps listing the session after the page detaches: that is what detach means.
    callToolMock.mockImplementation(async (_grant, name) => {
      if (name === "terminal.list") {
        return JSON.stringify([{ id: "t1", kind: "pty", started_at_ms: 1_000 }]);
      }
      if (name === "terminal.create") return JSON.stringify({ id: "t1" });
      if (name === "txn.begin") return JSON.stringify({ txn: "txn-test" });
      if (name === "terminal.resize") return JSON.stringify({ rows: 24, cols: 80 });
      if (name === "terminal.read") return JSON.stringify({ data: "", cursor: 0 });
      throw new Error(`the test did not expect a ${name} call`);
    });
    render(<TerminalWorkspace grant={GRANT} />);
    await screen.findByRole("tab", { name: /pty · / });

    fireEvent.click(screen.getByRole("button", { name: /^Close pty · / }));
    const dialog = await screen.findByRole("dialog", { name: /^Close pty · / });
    fireEvent.click(within(dialog).getByRole("button", { name: "Detach" }));

    // Detach is a view change: the device is never asked to end anything.
    expect(callToolMock.mock.calls.some(([, name]) => name === "terminal.close")).toBe(false);
    expect(screen.queryByRole("tab", { name: /pty · / })).not.toBeInTheDocument();
    // The device still lists it, and the page offers it again instead of hiding it.
    expect(await screen.findByRole("button", { name: "Attach" })).toBeInTheDocument();
  });

  it("does not take another shell's screen after a detach", async () => {
    callToolMock.mockImplementation(async (_grant, name) => {
      if (name === "terminal.list") {
        return JSON.stringify([
          { id: "new", kind: "pty", started_at_ms: 2_000 },
          { id: "older", kind: "pty", started_at_ms: 1_000 }
        ]);
      }
      if (name === "terminal.resize") return JSON.stringify({ rows: 24, cols: 80 });
      if (name === "terminal.read") return JSON.stringify({ data: "", cursor: 0 });
      throw new Error(`the test did not expect a ${name} call`);
    });
    render(<TerminalWorkspace grant={GRANT} />);
    await screen.findByRole("tab", { name: /pty · / });

    fireEvent.click(screen.getByRole("button", { name: /^Close pty · / }));
    fireEvent.click(
      within(await screen.findByRole("dialog", { name: /^Close pty · / })).getByRole("button", {
        name: "Detach"
      })
    );

    // The other shell was already listed; a detach is not a request to show the next one.
    expect(screen.queryByRole("tab")).not.toBeInTheDocument();
    expect(await screen.findByRole("button", { name: "Attach" })).toBeInTheDocument();
  });

  it("attaches another session from the Sessions menu without closing the first", async () => {
    callToolMock.mockImplementation(async (_grant, name) => {
      if (name === "terminal.list") {
        return JSON.stringify([
          { id: "new", kind: "pty", started_at_ms: Date.now() - 60_000 },
          { id: "older", kind: "pty", started_at_ms: Date.now() - 5 * 60_000 }
        ]);
      }
      if (name === "terminal.resize") return JSON.stringify({ rows: 24, cols: 80 });
      if (name === "terminal.read") return JSON.stringify({ data: "", cursor: 0 });
      throw new Error(`the test did not expect a ${name} call`);
    });
    render(<TerminalWorkspace grant={GRANT} />);
    await screen.findByRole("tab", { name: /pty · / });

    // The second tab does not exist yet; the menu names the one the device still has.
    fireEvent.click(screen.getByLabelText("Terminal tools"));
    fireEvent.click(await screen.findByRole("button", { name: "Terminals (1)" }));
    const dialog = await screen.findByRole("dialog", { name: "Terminals on this machine" });
    expect(within(dialog).getByText("older")).toBeInTheDocument();
    // The list is about "which one is recent"; the age is what answers it, not a wall-clock stamp.
    expect(within(dialog).getByText(/opened 5m \d\ds ago/)).toBeInTheDocument();
    fireEvent.click(within(dialog).getByRole("button", { name: "Attach" }));

    await waitFor(() => expect(screen.getAllByRole("tab")).toHaveLength(2));
    const [first, attached] = screen.getAllByRole("tab");
    expect(first).toHaveTextContent(/^pty · /);
    // The attached session carries the device's own start time, so its age is the older 5m.
    expect(attached).toHaveTextContent(/^pty · 5m/);
    expect(callToolMock.mock.calls.some(([, name]) => name === "terminal.close")).toBe(false);
  });

  it("keeps the tab and says so when the device will not close the session", async () => {
    const base = callToolMock.getMockImplementation();
    callToolMock.mockImplementation(async (grant, name, args) => {
      if (name === "terminal.close") throw new ToolError("device disconnected", 502);
      return base!(grant, name, args);
    });

    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    fireEvent.click(screen.getByRole("button", { name: /^Close pty · / }));

    // Ending a session asks first, and says what the destructive button does.
    const dialog = await screen.findByRole("dialog", { name: /^Close pty · / });
    expect(within(dialog).getByText(/stops what is running in the terminal/)).toBeInTheDocument();
    fireEvent.click(within(dialog).getByRole("button", { name: "End terminal" }));

    const refusal = await screen.findByText(
      /Could not close pty · .*\. The terminal may still be open; try again\./
    );
    expect(refusal).toHaveAttribute("title", "device disconnected");
    expect(screen.getByRole("tab", { name: /pty · / })).toBeInTheDocument();
  });
});

describe("TerminalWorkspace session transaction", () => {
  it("begins the session transaction before the page reads, writes or resizes the session", async () => {
    const order: string[] = [];
    const base = callToolMock.getMockImplementation()!;
    callToolMock.mockImplementation(async (grant, name, args) => {
      order.push(name);
      return base(grant, name, args);
    });

    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    await waitFor(() => expect(order).toContain("terminal.read"));
    await waitFor(() => expect(mockedXterm.instances[0].onData).toHaveBeenCalled());
    const onData = mockedXterm.instances[0].onData.mock.calls[0][0] as (data: string) => void;
    await act(async () => {
      onData("x");
    });
    await waitFor(() => expect(order).toContain("terminal.write"));

    const begin = order.indexOf("txn.begin");
    expect(begin).toBeGreaterThan(order.indexOf("terminal.create"));
    expect(callToolMock).toHaveBeenCalledWith(GRANT, "txn.begin", {
      session: "t1",
      purpose: "the operator's terminal session"
    });
    for (const name of ["terminal.read", "terminal.write", "terminal.resize"]) {
      const at = order.indexOf(name);
      if (at !== -1) expect(at, `${name} ran before txn.begin`).toBeGreaterThan(begin);
    }
  });

  it("reports a txn.begin refusal without adding a tab or starting reads, even when close is gated", async () => {
    const refusal = "txn.begin: txn_already_open: the session already has a working transaction";
    callToolMock.mockImplementation(async (_grant, name) => {
      if (name === "terminal.list") return JSON.stringify([]);
      if (name === "terminal.create") return JSON.stringify({ id: "t1" });
      if (name === "txn.begin") throw new ToolError(refusal, 200, null, true);
      if (name === "terminal.close") {
        throw new ToolError("terminal.close: session_required: no working transaction", 200, null, true);
      }
      throw new Error(`the test did not expect a ${name} call`);
    });

    render(<TerminalWorkspace grant={GRANT} />);
    fireEvent.click(screen.getByRole("button", { name: "New terminal" }));

    const shown = await screen.findByText(
      "Could not open the terminal. Check the connection details, then try again."
    );
    expect(shown).toHaveAttribute("title", refusal);
    expect(screen.queryByRole("tab")).not.toBeInTheDocument();
    expect(callToolMock.mock.calls.filter(([, name]) => name === "terminal.read")).toHaveLength(0);
    await waitFor(() =>
      expect(callToolMock).toHaveBeenCalledWith(GRANT, "terminal.close", { id: "t1" })
    );
    expect(screen.queryByRole("tab")).not.toBeInTheDocument();
  });

  it("ends a normally closed session through terminal.close", async () => {
    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    await waitFor(() =>
      expect(callToolMock).toHaveBeenCalledWith(GRANT, "txn.begin", {
        session: "t1",
        purpose: "the operator's terminal session"
      })
    );

    fireEvent.click(screen.getByRole("button", { name: /^Close pty · / }));
    const dialog = await screen.findByRole("dialog", { name: /^Close pty · / });
    fireEvent.click(within(dialog).getByRole("button", { name: "End terminal" }));

    await waitFor(() => expect(screen.queryByRole("tab")).not.toBeInTheDocument());
    expect(callToolMock).toHaveBeenCalledWith(GRANT, "terminal.close", { id: "t1" });
  });
});

describe("TerminalWorkspace display", () => {
  it("builds the overview ruler the search's match colours are drawn on", async () => {
    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    // xterm only instantiates the ruler renderer when a width is configured; without this the
    // matchOverviewRuler colours go nowhere and a long scrollback has no map of its hits.
    expect(mockedXterm.instances[0].options.overviewRuler).toEqual({ width: 14 });
  });

  it("allows the proposed API the search addon's decorations need", async () => {
    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    // findNext() calls registerDecoration, and xterm refuses that without this flag: the search
    // reported a hit and then threw, so nothing scrolled and no sentence said why. Seen in a real
    // browser as "Uncaught Error: You must set the allowProposedApi option to true".
    expect(mockedXterm.instances[0].options.allowProposedApi).toBe(true);
  });

  it("keeps twenty thousand lines of scrollback", async () => {
    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    // xterm's default is 1000 lines: a few minutes of a chatty shell, and no way back to what a
    // build printed. The legacy panel kept 20 000 and this page follows it.
    expect(mockedXterm.instances[0].options.scrollback).toBe(20_000);
  });

  it("copies a selection as soon as it is made", async () => {
    const clipboard = {
      writeText: vi.fn(async () => {}),
      readText: vi.fn(async () => "")
    };
    const descriptor = Object.getOwnPropertyDescriptor(navigator, "clipboard");
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: clipboard });
    try {
      render(<TerminalWorkspace grant={GRANT} />);
      await startPtyTab();
      const term = mockedXterm.instances[0];
      term.getSelection.mockReturnValue("Get-Date");
      term.selectionHandler?.();
      expect(clipboard.writeText).toHaveBeenCalledWith("Get-Date");
    } finally {
      if (descriptor) Object.defineProperty(navigator, "clipboard", descriptor);
      else delete (navigator as { clipboard?: unknown }).clipboard;
    }
  });

  it("pastes on right-click instead of opening the browser menu", async () => {
    const clipboard = {
      writeText: vi.fn(async () => {}),
      readText: vi.fn(async () => "Get-Date\r")
    };
    const descriptor = Object.getOwnPropertyDescriptor(navigator, "clipboard");
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: clipboard });
    try {
      const { container } = render(<TerminalWorkspace grant={GRANT} />);
      await startPtyTab();
      const host = container.querySelector(".term-host");
      expect(host).not.toBeNull();
      fireEvent.contextMenu(host!);
      await waitFor(() => expect(mockedXterm.instances[0].paste).toHaveBeenCalledWith("Get-Date\r"));
    } finally {
      if (descriptor) Object.defineProperty(navigator, "clipboard", descriptor);
      else delete (navigator as { clipboard?: unknown }).clipboard;
    }
  });

  it("the terminal canvas is the page", async () => {
    // One palette: the terminal reads the page's tokens and nothing else, so no OS scheme is asked
    // for and the canvas is the S5 white sheet (s5-visual-gap-audit-round14 R3), not a near-black pane.
    const media = vi.fn(() => ({
      matches: false,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn()
    }));
    const descriptor = Object.getOwnPropertyDescriptor(window, "matchMedia");
    Object.defineProperty(window, "matchMedia", { configurable: true, value: media });
    try {
      render(<TerminalWorkspace grant={GRANT} />);
      await startPtyTab();
      expect(mockedXterm.instances[0].options.theme).toMatchObject({ background: "#ffffff" });
      expect(media).not.toHaveBeenCalled();
    } finally {
      restoreGlobal(window, "matchMedia", descriptor);
    }
  });

  it("refits and tells the device when the window changes", async () => {
    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    await waitFor(() => expect(mockedFit.instances[0]).toBeDefined());

    // A real fit changes the grid; the jsdom one is a stub, so the test moves it.
    mockedFit.instances[0].fit.mockImplementation(() => {
      mockedXterm.instances[0].rows = 40;
      mockedXterm.instances[0].cols = 120;
    });
    window.dispatchEvent(new Event("resize"));

    await waitFor(() =>
      expect(callToolMock).toHaveBeenCalledWith(GRANT, "terminal.resize", {
        id: "t1",
        rows: 40,
        cols: 120
      })
    );
  });
});

describe("TerminalWorkspace shortcuts", () => {
  it("opens the scrollback search on Ctrl+F instead of handing the key to the shell", async () => {
    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();

    const handler = mockedXterm.instances[0].keyHandler;
    expect(handler).not.toBeNull();
    const event = {
      type: "keydown",
      key: "f",
      ctrlKey: true,
      metaKey: false,
      shiftKey: false,
      altKey: false,
      preventDefault: vi.fn()
    } as unknown as KeyboardEvent;

    expect(handler!(event)).toBe(false);
    expect(event.preventDefault).toHaveBeenCalled();
    expect(await screen.findByLabelText("Find in this terminal")).toBeInTheDocument();
  });

  it("leaves every other key to the shell", async () => {
    render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();

    const handler = mockedXterm.instances[0].keyHandler!;
    const event = {
      type: "keydown",
      key: "c",
      ctrlKey: true,
      metaKey: false,
      shiftKey: false,
      altKey: false,
      preventDefault: vi.fn()
    } as unknown as KeyboardEvent;

    expect(handler(event)).toBe(true);
    expect(event.preventDefault).not.toHaveBeenCalled();
  });
});

/** A line as `/events` would send it; the card reads device, session and input from it. */
function liveLine(overrides: Partial<LiveLine> & { ts_ms: number }): LiveLine {
  return { kind: "mcp", status: 200, sentence: "Typed into the shell", ...overrides };
}

describe("TerminalWorkspace session card", () => {
  it("reads the session's screen only when its disclosure asks, not when the card mounts", async () => {
    callToolMock.mockImplementation(async (_grant, name) => {
      if (name === "terminal.list") {
        return JSON.stringify([{ id: "session-7", kind: "pty", started_at_ms: Date.now() - 60_000 }]);
      }
      if (name === "terminal.read") return JSON.stringify({ data: "", cursor: 0 });
      if (name === "terminal.resize") return JSON.stringify({ rows: 24, cols: 80 });
      if (name === "terminal.screen") return JSON.stringify({ lines: ["$ echo hi", "hi"] });
      throw new Error(`the test did not expect a ${name} call`);
    });
    render(<TerminalWorkspace grant={GRANT} />);

    await screen.findByRole("tab", { name: /pty · / });
    const screenReads = () =>
      callToolMock.mock.calls.filter(([, name]) => name === "terminal.screen").length;
    // The card is on screen from the start; the snapshot is a device call nobody asked for yet.
    expect(document.querySelector(".session-card-screen")).not.toBeNull();
    expect(screenReads()).toBe(0);

    const disclosure = document.querySelector(".session-card-screen") as HTMLDetailsElement;
    disclosure.open = true;
    fireEvent(disclosure, new Event("toggle"));

    expect(await screen.findByText(/\$ echo hi/)).toBeInTheDocument();
    expect(screenReads()).toBe(1);
  });

  it("shows the machine's refusal when a session screen read is refused", async () => {
    callToolMock.mockImplementation(async (_grant, name) => {
      if (name === "terminal.list") {
        return JSON.stringify([{ id: "session-9", kind: "pty", started_at_ms: Date.now() - 60_000 }]);
      }
      if (name === "terminal.read") return JSON.stringify({ data: "", cursor: 0 });
      if (name === "terminal.resize") return JSON.stringify({ rows: 24, cols: 80 });
      if (name === "terminal.screen") {
        throw new ToolError("terminal.screen: session_unknown: no such session", 200, null, true);
      }
      throw new Error(`the test did not expect a ${name} call`);
    });
    render(<TerminalWorkspace grant={GRANT} />);

    await screen.findByRole("tab", { name: /pty · / });
    const disclosure = document.querySelector(".session-card-screen") as HTMLDetailsElement;
    disclosure.open = true;
    fireEvent(disclosure, new Event("toggle"));

    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent(
      "The terminal's screen could not be read: the machine refused the read. Read again; if the terminal has ended, close this tab."
    );
    expect(alert).toHaveAttribute("title", "terminal.screen: session_unknown: no such session");
  });

  it("does not present a lost session screen read as a machine refusal", async () => {
    callToolMock.mockImplementation(async (_grant, name) => {
      if (name === "terminal.list") {
        return JSON.stringify([{ id: "session-9", kind: "pty", started_at_ms: Date.now() - 60_000 }]);
      }
      if (name === "terminal.read") return JSON.stringify({ data: "", cursor: 0 });
      if (name === "terminal.resize") return JSON.stringify({ rows: 24, cols: 80 });
      if (name === "terminal.screen") throw new Error("Failed to fetch");
      throw new Error(`the test did not expect a ${name} call`);
    });
    render(<TerminalWorkspace grant={GRANT} />);

    await screen.findByRole("tab", { name: /pty · / });
    const disclosure = document.querySelector(".session-card-screen") as HTMLDetailsElement;
    disclosure.open = true;
    fireEvent(disclosure, new Event("toggle"));

    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent(
      "The terminal's screen could not be read: no answer arrived from the machine. Read again; if the machine is offline, try once it is back."
    );
    expect(alert).not.toHaveAttribute("title");
    expect(document.querySelector("[data-lf-error-answer]")).toBeNull();
  });

  it("shows the attached session's machine, id, kind and age before the terminal", async () => {
    callToolMock.mockImplementation(async (_grant, name) => {
      if (name === "terminal.list") {
        return JSON.stringify([
          { id: "session-7", kind: "pty", started_at_ms: Date.now() - 5 * 60_000 }
        ]);
      }
      if (name === "terminal.read") return JSON.stringify({ data: "", cursor: 0 });
      if (name === "terminal.resize") return JSON.stringify({ rows: 24, cols: 80 });
      throw new Error(`the test did not expect a ${name} call`);
    });

    render(<TerminalWorkspace grant={GRANT} deviceName="workshop" />);

    // The card is on screen before the list answers; wait for the attach, then read the facts.
    await screen.findByRole("tab", { name: /pty · / });
    const card = screen.getByRole("region", { name: "Terminal" });
    expect(within(card).getByText("workshop")).toBeInTheDocument();
    expect(within(card).getByText("session-7")).toBeInTheDocument();
    expect(within(card).getByText("pty")).toBeInTheDocument();
    expect(within(card).getByText(/opened 5m \d\ds ago/)).toBeInTheDocument();
    // No line has recorded a keystroke for this session, and the card must not invent one.
    expect(within(card).getByText(/no keystroke recorded/i)).toBeInTheDocument();
  });

  it("shows the last input recorded for the attached session, not another session's", async () => {
    callToolMock.mockImplementation(async (_grant, name) => {
      if (name === "terminal.list") {
        return JSON.stringify([
          { id: "session-7", kind: "pty", started_at_ms: Date.now() - 60_000 }
        ]);
      }
      if (name === "terminal.read") return JSON.stringify({ data: "", cursor: 0 });
      if (name === "terminal.resize") return JSON.stringify({ rows: 24, cols: 80 });
      throw new Error(`the test did not expect a ${name} call`);
    });
    const lines = [
      liveLine({
        ts_ms: Date.now() - 1_000,
        device_id: GRANT.deviceId,
        evidence: { session: "session-7" }
      }),
      liveLine({
        ts_ms: Date.now() - 4_000,
        device_id: "another-device",
        evidence: { session: "session-7", input: "not this machine" }
      }),
      liveLine({
        ts_ms: Date.now() - 8_000,
        device_id: GRANT.deviceId,
        evidence: { session: "session-8", input: "not this session" }
      }),
      liveLine({
        ts_ms: Date.now() - 15_000,
        device_id: GRANT.deviceId,
        evidence: { session: "session-7", input: "npm test" }
      })
    ];

    render(<TerminalWorkspace grant={GRANT} deviceName="workshop" liveLines={lines} />);

    // The card is on screen before the list answers; wait for the attach, then read the card.
    await screen.findByRole("tab", { name: /pty · / });
    const card = screen.getByRole("region", { name: "Terminal" });
    expect(within(card).getByText("npm test")).toBeInTheDocument();
    expect(within(card).getByText(/1[3-7]s ago/)).toBeInTheDocument();
    expect(within(card).queryByText("not this machine")).not.toBeInTheDocument();
    expect(within(card).queryByText("not this session")).not.toBeInTheDocument();
  });

  /** One console write for the attached session, as `/events` would carry it. */
  function inputLine(input: string, tsMs: number): LiveLine {
    return liveLine({
      ts_ms: tsMs,
      device_id: GRANT.deviceId,
      tool: "terminal.write",
      caller: "console",
      evidence: { session: "session-7", input }
    });
  }

  /** An input-less write: Enter, an arrow or xterm's focus report. It is not a keystroke. */
  function controlLine(tsMs: number): LiveLine {
    return liveLine({
      ts_ms: tsMs,
      device_id: GRANT.deviceId,
      tool: "terminal.write",
      caller: "console",
      evidence: { session: "session-7" }
    });
  }

  /** A client's write for the attached session, proven by its token. */
  function clientLine(input: string, tsMs: number): LiveLine {
    return liveLine({
      ts_ms: tsMs,
      device_id: GRANT.deviceId,
      tool: "terminal.write",
      caller: "client",
      token_id: "token-known",
      evidence: { session: "session-7", input }
    });
  }

  /** Attach one listed pty and return its card, fed the given live lines. */
  async function cardFor(lines: LiveLine[]): Promise<HTMLElement> {
    callToolMock.mockImplementation(async (_grant, name) => {
      if (name === "terminal.list") {
        return JSON.stringify([
          { id: "session-7", kind: "pty", started_at_ms: Date.now() - 60_000 }
        ]);
      }
      if (name === "terminal.read") return JSON.stringify({ data: "", cursor: 0 });
      if (name === "terminal.resize") return JSON.stringify({ rows: 24, cols: 80 });
      throw new Error(`the test did not expect a ${name} call`);
    });
    render(<TerminalWorkspace grant={GRANT} deviceName="workshop" liveLines={lines} />);
    // The card is on screen before the list answers; wait for the attach, then read its facts.
    await screen.findByRole("tab", { name: /pty · / });
    return screen.getByRole("region", { name: "Terminal" });
  }

  it("does not call xterm's focus-in report a keystroke", async () => {
    const card = await cardFor([inputLine("\x1b[I", Date.now() - 2_000)]);
    expect(within(card).getByText(/no keystroke recorded/i)).toBeInTheDocument();
  });

  it("ignores a write made only of escape and control characters", async () => {
    const card = await cardFor([inputLine("\x1b[O\r\x07", Date.now() - 2_000)]);
    expect(within(card).getByText(/no keystroke recorded/i)).toBeInTheDocument();
  });

  it("records a printable keystroke", async () => {
    const card = await cardFor([inputLine("a", Date.now() - 2_000)]);
    expect(within(card).getByText("a")).toBeInTheDocument();
    expect(within(card).queryByText(/no keystroke recorded/i)).not.toBeInTheDocument();
  });

  it("records a keystroke with a space between its characters", async () => {
    const card = await cardFor([inputLine("a b", Date.now() - 2_000)]);
    expect(within(card).getByText("a b")).toBeInTheDocument();
  });

  it("records a space, which is a keystroke too", async () => {
    const card = await cardFor([inputLine(" ", Date.now() - 2_000)]);
    const shown = card.querySelector(".session-card-input");
    expect(shown).not.toBeNull();
    expect(shown!.textContent).toBe(" ");
    expect(within(card).queryByText(/no keystroke recorded/i)).not.toBeInTheDocument();
  });

  it("keeps the last real keystroke when a newer focus report follows it", async () => {
    const now = Date.now();
    const card = await cardFor([
      inputLine("\x1b[I", now - 1_000),
      inputLine("npm test", now - 5_000)
    ]);
    expect(within(card).getByText("npm test")).toBeInTheDocument();
  });

  it("shows the feed's evidence for a session that predates this card, with its time", async () => {
    // A reload's card is newer than the session's command. When the feed carries the write — the
    // evidence is live-only; the audit file has neither the session nor the input — the card reads
    // it, time and all, rather than calling itself empty.
    const typedAt = Date.now() - (9 * 60 + 14) * 1_000;
    const card = await cardFor([inputLine("echo audit37-terminal", typedAt)]);
    const shown = card.querySelector(".session-card-input");
    expect(shown?.textContent).toBe("echo audit37-terminal");
    expect(within(card).getByText(/9m 1[3-5]s ago/)).toBeInTheDocument();
    expect(within(card).queryByText(/no keystroke recorded/i)).not.toBeInTheDocument();
  });

  it("joins the writes that form one line instead of showing the newest batch", async () => {
    // The measured 1440 shape: the first character left in its own write 923 ms before the rest,
    // and the card drew only `cho audit37-terminal`.
    const now = Date.now();
    const card = await cardFor([
      inputLine("cho audit37-terminal", now - 1_000),
      inputLine("e", now - 1_923)
    ]);
    const shown = card.querySelector(".session-card-input");
    expect(shown?.textContent).toBe("echo audit37-terminal");
  });

  it("keeps the space the console's excerpt trimmed to nothing", async () => {
    // Per-keystroke writes flatten a space to `""`; joining must not run the words together.
    const now = Date.now();
    const card = await cardFor([
      inputLine("audit37-terminal", now - 1_000),
      inputLine("", now - 1_100),
      inputLine("echo", now - 1_200)
    ]);
    const shown = card.querySelector(".session-card-input");
    expect(shown?.textContent).toBe("echo audit37-terminal");
  });

  it("does not join the command that came before a pause", async () => {
    const now = Date.now();
    const card = await cardFor([
      inputLine("echo two", now - 1_000),
      inputLine("echo one", now - 5_000)
    ]);
    const shown = card.querySelector(".session-card-input");
    expect(shown?.textContent).toBe("echo two");
  });

  it("does not join two commands typed within the burst across a control-only write", async () => {
    // Enter is an input-less write. Without the boundary the 2 s bound would read the two commands
    // as one split line and draw `echo oneecho two`.
    const now = Date.now();
    const card = await cardFor([
      inputLine("echo two", now - 1_000),
      controlLine(now - 1_500),
      inputLine("echo one", now - 2_000)
    ]);
    const shown = card.querySelector(".session-card-input");
    expect(shown?.textContent).toBe("echo two");
  });

  it("never joins a client's write onto the console's line", async () => {
    const now = Date.now();
    const card = await cardFor([
      clientLine("npm test", now - 1_000),
      inputLine("echo one", now - 1_500)
    ]);
    const shown = card.querySelector(".session-card-input");
    expect(shown?.textContent).toBe("npm test");
    expect(within(card).queryByText(/echo one/)).not.toBeInTheDocument();
  });

  it("keeps the newer actor's line when a focus report trails it", async () => {
    const now = Date.now();
    const card = await cardFor([
      controlLine(now - 500),
      clientLine("npm test", now - 1_000),
      inputLine("echo one", now - 1_500)
    ]);
    const shown = card.querySelector(".session-card-input");
    expect(shown?.textContent).toBe("npm test");
  });

  it("counts a write that arrives twice once", async () => {
    // The `/events` snapshot reads the file after subscribing, so a write published in between is
    // in both the snapshot and the stream. One write is one keystroke, not two.
    const line = inputLine("echo audit37-terminal", Date.now() - 1_000);
    const card = await cardFor([line, line]);
    const shown = card.querySelector(".session-card-input");
    expect(shown?.textContent).toBe("echo audit37-terminal");
  });

  it("says no keystroke since this page opened for a session with no evidence", async () => {
    const card = await cardFor([]);
    expect(
      within(card).getByText("No keystroke recorded since this page opened.")
    ).toBeInTheDocument();
    expect(within(card).queryByText(/for this session yet/i)).not.toBeInTheDocument();
    expect(card.querySelector(".session-card-input")).toBeNull();
  });

  it("says no session once and offers the page's one New terminal action", async () => {
    render(<TerminalWorkspace grant={GRANT} deviceName="workshop" />);

    // The page used to print the empty state twice, 108 px apart: a card at the top and the session
    // list below it. The sentence that names the action is the one next to the list.
    expect(await screen.findByText(/No terminal is open on this machine/)).toBeInTheDocument();
    expect(screen.getAllByText(/No terminal is open/)).toHaveLength(1);
    expect(screen.queryByText("No terminal is open on this machine.")).toBeNull();

    // The one control that makes a session sits with that sentence, not in a second empty card.
    const sessions = screen.getByRole("region", { name: "Terminals on this machine" });
    const start = within(sessions).getAllByRole("button", { name: "New terminal" });
    expect(start).toHaveLength(1);
    expect(screen.getAllByRole("button", { name: "New terminal" })).toHaveLength(1);
  });
});


describe("TerminalWorkspace activity rail", () => {
  /** A finished typed write for the tab `startPtyTab` will open: the mock names it t1. */
  function typedLine(session: string, input: string, tsMs = Date.now() - 1_000): LiveLine {
    return liveLine({
      ts_ms: tsMs,
      device_id: GRANT.deviceId,
      tool: "terminal.write",
      caller: "console",
      evidence: { session, input },
      sentence: "Typed into a terminal"
    });
  }

  it("puts the rail beside the active xterm and leaves another session's rows out", async () => {
    const lines = [
      typedLine("t1", "npm test -- --run"),
      typedLine("session-other", "not this tab", Date.now() - 2_000)
    ];
    const { container } = render(<TerminalWorkspace grant={GRANT} liveLines={lines} />);
    // With no tab there is no session to describe, so the rail does not exist yet.
    expect(screen.queryByRole("complementary", { name: "Terminal activity" })).not.toBeInTheDocument();

    await startPtyTab();
    await screen.findByRole("tab", { name: /pty · / });

    const rail = screen.getByRole("complementary", { name: "Terminal activity" });
    const stage = container.querySelector(".terminal-stage");
    const screens = container.querySelector(".terminal-screens");
    expect(stage).not.toBeNull();
    expect(screens).not.toBeNull();
    // The rail is a sibling of the screen column, not a second terminal and not above the tabs.
    expect(stage!.contains(screens!)).toBe(true);
    expect(stage!.contains(rail)).toBe(true);
    expect(screens!.contains(container.querySelector(".term-host"))).toBe(true);
    expect(within(rail).getByText("You")).toBeInTheDocument();
    expect(within(rail).getByText("npm test -- --run")).toBeInTheDocument();
    expect(within(rail).queryByText("not this tab")).not.toBeInTheDocument();
  });

  it("shows a running call and the dropped-line count the feed reports", async () => {
    const running: StartedCall[] = [
      {
        id: "call-1",
        tool: "terminal.write",
        at_ms: Date.now() - 500,
        device_id: GRANT.deviceId,
        caller: "client",
        token_id: "token-known",
        evidence: { session: "t1", input: "make test" }
      }
    ];
    render(
      <TerminalWorkspace
        grant={GRANT}
        liveLines={[]}
        liveRunning={running}
        liveLagged={4}
        tokenNames={new Map([["token-known", "gate-laptop"]])}
      />
    );
    await startPtyTab();
    await screen.findByRole("tab", { name: /pty · / });

    const rail = screen.getByRole("complementary", { name: "Terminal activity" });
    expect(within(rail).getByText("gate-laptop")).toBeInTheDocument();
    expect(within(rail).getByText("running")).toBeInTheDocument();
    expect(within(rail).getByText("make test")).toBeInTheDocument();
    expect(within(rail).getByText(/dropped 4 live lines/)).toBeInTheDocument();
    // A running call has no output in the record, so the rail offers no jump for it.
    expect(within(rail).queryByRole("button", { name: "Show in terminal" })).not.toBeInTheDocument();
  });

  it("jumps only through the active tab's search addon, and says a miss out loud", async () => {
    render(<TerminalWorkspace grant={GRANT} liveLines={[typedLine("t1", "npm test -- --run")]} />);
    await startPtyTab();
    await screen.findByRole("tab", { name: /pty · / });
    await waitFor(() => expect(mockedSearch.instances).toHaveLength(1));
    const addon = mockedSearch.instances[0];

    const rail = screen.getByRole("complementary", { name: "Terminal activity" });
    fireEvent.click(within(rail).getByRole("button", { name: "Show in terminal" }));

    expect(addon.findNext).toHaveBeenCalledTimes(1);
    expect(addon.findNext.mock.calls[0][0]).toBe("npm test -- --run");
    expect(addon.findNext.mock.calls[0][1]?.decorations).toBeDefined();
    const showing = screen.getByText('Showing "npm test -- --run" in this terminal.');
    expect(showing.tagName).toBe("P");
    expect(showing).toHaveAttribute("role", "status");
    // One live region for the jump's answer: the general preset/export status line is not one.
    expect(screen.getAllByRole("status")).toHaveLength(1);

    mockedSearch.nextResult = false;
    fireEvent.click(within(rail).getByRole("button", { name: "Show in terminal" }));
    const missed = await screen.findByText(
      'This terminal\'s scrollback does not contain "npm test -- --run".'
    );
    expect(missed.tagName).toBe("P");
    expect(missed).toHaveAttribute("role", "status");
    expect(screen.getAllByRole("status")).toHaveLength(1);
  });

  it("changes the rail when the tab changes without remounting either xterm", async () => {
    const lines = [
      typedLine("t1", "first tab command", Date.now() - 2_000),
      typedLine("t2", "second tab command", Date.now() - 1_000)
    ];
    render(<TerminalWorkspace grant={GRANT} liveLines={lines} />);
    await startPtyTab();
    await startPtyTab();
    await waitFor(() => expect(mockedXterm.instances).toHaveLength(2));
    const firstTerm = mockedXterm.instances[0];

    let rail = screen.getByRole("complementary", { name: "Terminal activity" });
    expect(within(rail).getByText("second tab command")).toBeInTheDocument();
    expect(within(rail).queryByText("first tab command")).not.toBeInTheDocument();

    fireEvent.click(screen.getAllByRole("tab")[0]);
    await waitFor(() => {
      rail = screen.getByRole("complementary", { name: "Terminal activity" });
      expect(within(rail).getByText("first tab command")).toBeInTheDocument();
    });
    expect(within(rail).queryByText("second tab command")).not.toBeInTheDocument();
    // The other tab's terminal is still the same instance: the rail is a sibling, not a wrapper.
    expect(mockedXterm.instances[0]).toBe(firstTerm);
    expect(mockedXterm.instances).toHaveLength(2);
  });

  it("says the feed is connecting until the live window answers", async () => {
    const { rerender } = render(<TerminalWorkspace grant={GRANT} />);
    await startPtyTab();
    await screen.findByRole("tab", { name: /pty · / });
    let rail = screen.getByRole("complementary", { name: "Terminal activity" });
    expect(within(rail).getByText(/Connecting to the console's live activity/)).toBeInTheDocument();

    rerender(<TerminalWorkspace grant={GRANT} liveLines={[]} />);
    rail = screen.getByRole("complementary", { name: "Terminal activity" });
    expect(
      within(rail).getByText("No activity recorded for this terminal since this page opened.")
    ).toBeInTheDocument();
  });
});

describe("TerminalWorkspace deep links", () => {
  it("opens the connect dialog for a one-shot request without creating a session", async () => {
    const handled = vi.fn();
    render(
      <TerminalWorkspace
        grant={GRANT}
        newSession={{ kind: "ssh", nonce: 1 }}
        onNewSessionHandled={handled}
      />
    );

    const dialog = await screen.findByRole("dialog", { name: "New terminal" });
    expect(within(dialog).getByLabelText("Kind")).toHaveValue("ssh");
    // **VIEW ONLY.** A tray link opens the dialog; the operator's own press is what creates.
    expect(callToolMock.mock.calls.some(([, name]) => name === "terminal.create")).toBe(false);
    expect(handled).toHaveBeenCalledTimes(1);
  });

  it("maps a local link to the dialog's pty kind only at the dialog", async () => {
    render(<TerminalWorkspace grant={GRANT} newSession={{ kind: "local", nonce: 1 }} />);

    const dialog = await screen.findByRole("dialog", { name: "New terminal" });
    expect(within(dialog).getByLabelText("Kind")).toHaveValue("pty");
    expect(callToolMock.mock.calls.some(([, name]) => name === "terminal.create")).toBe(false);
  });
});

describe("TerminalWorkspace session goal", () => {
  /** A device that lists one live session with whatever row fields the test gives it. */
  function listOne(entry: Record<string, unknown>) {
    callToolMock.mockImplementation(async (_grant, name) => {
      if (name === "terminal.list") return JSON.stringify([entry]);
      if (name === "terminal.resize") return JSON.stringify({ rows: 24, cols: 80 });
      if (name === "terminal.read") return JSON.stringify({ data: "", cursor: 0 });
      throw new Error(`the test did not expect a ${name} call`);
    });
  }

  it("a device that cannot answer a goal shows not recorded", async () => {
    // An older device's list row has no `goal` key at all. That is not "no goal": the page cannot
    // tell an empty goal from an unanswerable one, so it says which it has.
    listOne({ id: "t1", kind: "pty", started_at_ms: 1_000 });
    render(<TerminalWorkspace grant={GRANT} />);

    await screen.findByRole("tab", { name: /^pty/ });
    const card = document.querySelector(".session-card");
    expect(card).not.toBeNull();
    expect(within(card as HTMLElement).getByText("not recorded")).toBeInTheDocument();
  });

  it("shows a goal the device answered as its author's claim, never as an instruction", async () => {
    listOne({
      id: "t1",
      kind: "pty",
      started_at_ms: 1_000,
      holder: { kind: "install", token_id: null },
      goal: {
        text: "ship the spine",
        by: { kind: "token", token_id: "token-7f4a" },
        at_ms: 2_000
      }
    });
    render(
      <TerminalWorkspace
        grant={GRANT}
        tokenNames={new Map([["token-7f4a", "gate-laptop"]])}
      />
    );

    await screen.findByRole("tab", { name: /^pty/ });
    const card = document.querySelector(".session-card") as HTMLElement;
    expect(within(card).getByText("ship the spine")).toBeInTheDocument();
    expect(within(card).getByText("claim")).toBeInTheDocument();
    // A goal written by a client is the client's claim, with the token that wrote it.
    expect(within(card).getByText(/set by gate-laptop/)).toBeInTheDocument();
    expect(card.textContent).not.toMatch(/instruction/i);
    // A goal the device answered is not "not recorded".
    expect(within(card).queryByText("not recorded")).not.toBeInTheDocument();
  });

  // G4 (panel retirement): End record — two presses, device-local only, distinct from the
  // tab menu's End terminal (which stops what runs in the terminal).
  async function seedLocalPanelToken(): Promise<void> {
    const answer = (ok: boolean, body: unknown) =>
      Promise.resolve({ ok, json: async () => body } as Response);
    const fetchFn = vi.fn(async (input: string) =>
      input === "/api/panel/bootstrap"
        ? answer(true, { ticket: "t-1", expires_at_ms: 1, local: true })
        : answer(true, { panel_token: "panel-secret", local: true })
    );
    await fetchBootstrapPanelToken("/console-app", fetchFn);
  }

  function leaveDeviceLocal(): void {
    resetDeviceLocalBootstrapForTest();
    vi.unstubAllGlobals();
    window.history.pushState({}, "", "/");
  }

  it("ends the record on the second press in device-local context, terminal untouched", async () => {
    listOne({ id: "t1", kind: "pty", started_at_ms: 1_000 });
    window.history.pushState({}, "", "/console-app/");
    await seedLocalPanelToken();
    const endFetch = vi.fn(async () => ({ ok: true, status: 200, json: async () => ({}) }) as Response);
    vi.stubGlobal("fetch", endFetch);
    render(<TerminalWorkspace grant={GRANT} />);

    await screen.findByRole("tab", { name: /^pty/ });
    const card = document.querySelector(".session-card") as HTMLElement;
    const button = within(card).getByRole("button", { name: "End record" });
    // First press only arms: no call leaves, and the armed copy separates the two verbs.
    fireEvent.click(button);
    expect(endFetch).not.toHaveBeenCalled();
    expect(within(card).getByText(/Press again to end this record/)).toBeInTheDocument();
    expect(card.textContent).toContain("ending it means the tab menu's End terminal");

    fireEvent.click(within(card).getByRole("button", { name: "Press again to end this record" }));
    expect(await within(card).findByText("The record has ended; the terminal stays live.")).toBeInTheDocument();
    expect(endFetch).toHaveBeenCalledTimes(1);
    const [url, init] = endFetch.mock.calls[0] as unknown as [string, RequestInit];
    expect(url).toBe("/api/panel/session/t1/end");
    expect(init.method).toBe("POST");
    expect((init.headers as Record<string, string>)["x-summrise-panel"]).toBe("panel-secret");
    // The tab's own End terminal verb is not this action and is not offered by the card.
    expect(within(card).queryByRole("button", { name: "End terminal" })).toBeNull();
    leaveDeviceLocal();
  });

  it("states the refusal and disarms when the device has no working record", async () => {
    listOne({ id: "t1", kind: "pty", started_at_ms: 1_000 });
    window.history.pushState({}, "", "/console-app/");
    await seedLocalPanelToken();
    vi.stubGlobal(
      "fetch",
      vi.fn(async () =>
        ({ ok: false, status: 409, json: async () => ({ error: "no_working_session" }) }) as Response)
    );
    render(<TerminalWorkspace grant={GRANT} />);

    await screen.findByRole("tab", { name: /^pty/ });
    const card = document.querySelector(".session-card") as HTMLElement;
    fireEvent.click(within(card).getByRole("button", { name: "End record" }));
    fireEvent.click(within(card).getByRole("button", { name: "Press again to end this record" }));
    const alert = await within(card).findByRole("alert");
    expect(alert).toHaveTextContent("This terminal has no working record to end.");
    // Disarmed after a refusal: the next press is a fresh first press, not a commit.
    expect(within(card).getByRole("button", { name: "End record" })).not.toBeDisabled();
    leaveDeviceLocal();
  });

  it("names a local-only refusal when the record can only be ended on this computer", async () => {
    listOne({ id: "t1", kind: "pty", started_at_ms: 1_000 });
    window.history.pushState({}, "", "/console-app/");
    await seedLocalPanelToken();
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => ({ ok: false, status: 403, json: async () => ({ error: "loopback_only" }) }) as Response)
    );
    render(<TerminalWorkspace grant={GRANT} />);

    await screen.findByRole("tab", { name: /^pty/ });
    const card = document.querySelector(".session-card") as HTMLElement;
    fireEvent.click(within(card).getByRole("button", { name: "End record" }));
    fireEvent.click(within(card).getByRole("button", { name: "Press again to end this record" }));
    expect(await within(card).findByRole("alert")).toHaveTextContent(
      "A record can only be ended from this machine's local page; open the local page on this computer and try again."
    );
    leaveDeviceLocal();
  });

  it("keeps an unknown record-end refusal code and its detail", async () => {
    listOne({ id: "t1", kind: "pty", started_at_ms: 1_000 });
    window.history.pushState({}, "", "/console-app/");
    await seedLocalPanelToken();
    vi.stubGlobal(
      "fetch",
      vi.fn(async () =>
        ({
          ok: false,
          status: 500,
          json: async () => ({ error: "audit_busy", detail: "another writer" })
        }) as Response
      )
    );
    render(<TerminalWorkspace grant={GRANT} />);

    await screen.findByRole("tab", { name: /^pty/ });
    const card = document.querySelector(".session-card") as HTMLElement;
    fireEvent.click(within(card).getByRole("button", { name: "End record" }));
    fireEvent.click(within(card).getByRole("button", { name: "Press again to end this record" }));
    expect(await within(card).findByRole("alert")).toHaveTextContent(
      "The record did not end (HTTP 500, audit_busy: another writer)."
    );
    leaveDeviceLocal();
  });

  it("says no goal is set when the device answers an explicit null", async () => {
    listOne({
      id: "t1",
      kind: "pty",
      started_at_ms: 1_000,
      holder: { kind: "install", token_id: null },
      goal: null
    });
    render(<TerminalWorkspace grant={GRANT} />);

    await screen.findByRole("tab", { name: /^pty/ });
    const card = document.querySelector(".session-card") as HTMLElement;
    expect(within(card).getByText("No goal is set.")).toBeInTheDocument();
    expect(within(card).queryByText("not recorded")).not.toBeInTheDocument();
  });

  it("the_goal_bar_names_the_goal_in_the_document_face", async () => {
    listOne({
      id: "t1",
      kind: "pty",
      started_at_ms: 1_000,
      holder: { kind: "install", token_id: null },
      goal: {
        text: "ship the spine",
        by: { kind: "token", token_id: "token-7f4a" },
        at_ms: 2_000
      }
    });
    render(<TerminalWorkspace grant={GRANT} />);

    await screen.findByRole("tab", { name: /^pty/ });
    const text = document.querySelector(".session-card-goal-text");
    expect(text, "the goal sentence is drawn").not.toBeNull();
    expect(text!.textContent).toBe("ship the spine");
    // The document face is the sheet's decision, not a computed style jsdom cannot answer: the
    // named rule must declare the serif token.
    const sheet = readFileSync(path.join(process.cwd(), "src", "app.css"), "utf8");
    const rule = /\.session-card-goal-text\s*\{[^}]*\}/.exec(sheet);
    expect(rule, "the goal sentence has a rule of its own").not.toBeNull();
    expect(rule![0]).toMatch(/font-family:\s*var\(--font-serif\)/);
  });

  it("a_long_client_goal_wraps_in_the_card", async () => {
    // The device caps a goal at 200 characters; a client can use all of them.
    const longGoal = "make the installer's config readable by the host "
      .repeat(5)
      .slice(0, 200);
    listOne({
      id: "t1",
      kind: "pty",
      started_at_ms: 1_000,
      holder: { kind: "install", token_id: null },
      goal: {
        text: longGoal,
        by: { kind: "token", token_id: "token-7f4a" },
        at_ms: 2_000
      }
    });
    render(<TerminalWorkspace grant={GRANT} />);

    await screen.findByRole("tab", { name: /^pty/ });
    const bars = document.querySelectorAll(".session-card-goal");
    expect(bars, "the goal is one row").toHaveLength(1);
    expect(bars[0].textContent).toContain(longGoal);
    // A 200-character claim must wrap inside the card; the old dark mockup clipped it with nowrap.
    const sheet = readFileSync(path.join(process.cwd(), "src", "app.css"), "utf8");
    const rule = /\.session-card-goal-text\s*\{[^}]*\}/.exec(sheet);
    expect(rule, "the goal sentence is styled where it is drawn").not.toBeNull();
    expect(rule![0]).not.toMatch(/white-space:\s*nowrap/);
    expect(rule![0]).toMatch(/overflow-wrap:\s*anywhere/);
  });
});

describe("TerminalWorkspace client-held sessions (O9)", () => {
  const TICKS_MS = 800;

  function callCount(name: string): number {
    return callToolMock.mock.calls.filter(([, called]) => called === name).length;
  }

  async function ticks(ms = TICKS_MS): Promise<void> {
    await new Promise((resolve) => setTimeout(resolve, ms));
  }

  function tabSession(tab: HTMLElement): string | null {
    return tab.querySelector(".tab-session")?.getAttribute("title") ?? null;
  }

  /** Answer the terminal calls for one listed session whose reads behave as `read` says. */
  function serveSession(
    listed: Record<string, unknown>[],
    read: (args: Record<string, unknown> | undefined) => string | Promise<string>
  ): void {
    callToolMock.mockImplementation(async (_grant, name, args) => {
      if (name === "terminal.list") return JSON.stringify(listed);
      if (name === "terminal.resize") return JSON.stringify({ rows: 24, cols: 80 });
      if (name === "terminal.read") return read(args as Record<string, unknown> | undefined);
      throw new Error(`the test did not expect a ${name} call`);
    });
  }

  it("attaches the older install-owned session and never reads the newer client-held one", async () => {
    const readIds: string[] = [];
    serveSession(
      [
        { id: "mesh-new", kind: "pty", started_at_ms: 2_000, holder: { kind: "mesh" } },
        { id: "install-old", kind: "pty", started_at_ms: 1_000, holder: { kind: "install" } }
      ],
      (args) => {
        readIds.push(String(args?.id));
        return JSON.stringify({ data: "", cursor: 0 });
      }
    );
    render(<TerminalWorkspace grant={GRANT} />);

    const tab = await screen.findByRole("tab", { name: /pty · / });
    expect(tabSession(tab)).toBe("install-old");
    await waitFor(() => expect(readIds.length).toBeGreaterThan(0));
    expect(readIds.every((id) => id === "install-old")).toBe(true);

    // Several feed ticks later the client-held session is still untouched.
    await ticks();
    expect(readIds.every((id) => id === "install-old")).toBe(true);
    expect(readIds).not.toContain("mesh-new");
    expect(screen.getAllByRole("tab")).toHaveLength(1);

    // It stays visible in the Sessions list with its holder in words, for a manual attach.
    fireEvent.click(screen.getByLabelText("Terminal tools"));
    fireEvent.click(await screen.findByRole("button", { name: "Terminals (1)" }));
    const dialog = await screen.findByRole("dialog", { name: "Terminals on this machine" });
    expect(within(dialog).getByText("mesh-new")).toBeInTheDocument();
    expect(
      within(dialog).getByText("owned by a paired machine; only its owner can use it")
    ).toBeInTheDocument();
    expect(within(dialog).getByRole("button", { name: "Attach" })).toBeEnabled();
  });

  it("never auto-attaches or reads a client-held session, and names its holder in the picker", async () => {
    const onGrantRefused = vi.fn();
    serveSession(
      [{ id: "ai-shell", kind: "pty", started_at_ms: 2_000, holder: { kind: "mesh" } }],
      () => JSON.stringify({ data: "", cursor: 0 })
    );
    render(<TerminalWorkspace grant={GRANT} onGrantRefused={onGrantRefused} />);

    // The empty state offers the session with its holder in words, not a tab that would poll it.
    expect(
      await screen.findByText("owned by a paired machine; only its owner can use it")
    ).toBeInTheDocument();
    expect(screen.getByText("ai-shell")).toBeInTheDocument();
    expect(screen.queryByRole("tab")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Attach" })).toBeEnabled();

    await ticks(650);
    expect(callCount("terminal.read")).toBe(0);
    expect(reads()).toBe(0);
    expect(callCount("terminal.list")).toBe(1);
    expect(callCount("terminal.write")).toBe(0);
    expect(onGrantRefused).not.toHaveBeenCalled();
  });

  it("stops with the named txn_required state on a manual attach, without probing or retrying", async () => {
    const onGrantRefused = vi.fn();
    let readCalls = 0;
    serveSession(
      [{ id: "foreign-1", kind: "pty", started_at_ms: 2_000, holder: { kind: "mesh" } }],
      () => {
        readCalls += 1;
        throw new ToolError(
          "terminal.read: txn_required: this machine call needs a working transaction",
          200,
          null,
          true
        );
      }
    );
    render(<TerminalWorkspace grant={GRANT} onGrantRefused={onGrantRefused} />);

    fireEvent.click(await screen.findByRole("button", { name: "Attach" }));
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent(
      /This session has no working transaction the page can use \(txn_required\)\. Another client may own it, or its transaction ended\. The page stopped using it\. Open a new session, or try again\./
    );
    expect(screen.getByRole("tab", { name: /stopped/ })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Try again" })).toBeInTheDocument();
    expect(onGrantRefused).not.toHaveBeenCalled();

    // A keystroke is not sent from a stopped tab either.
    await waitFor(() => expect(mockedXterm.instances[0]?.onData).toHaveBeenCalled());
    const onData = mockedXterm.instances[0].onData.mock.calls[0][0] as (data: string) => void;
    act(() => onData("x"));
    await ticks(100);
    expect(callCount("terminal.write")).toBe(0);

    // No refusal loop, no list probe and no grant refresh: three 250 ms ticks later the count holds.
    expect(readCalls).toBe(1);
    const lists = callCount("terminal.list");
    await ticks();
    expect(readCalls).toBe(1);
    expect(callCount("terminal.list")).toBe(lists);
    expect(onGrantRefused).not.toHaveBeenCalled();
  });

  it("stops with the named session_not_owned state when another client owns the session", async () => {
    const onGrantRefused = vi.fn();
    let readCalls = 0;
    serveSession(
      [{ id: "foreign-1", kind: "pty", started_at_ms: 2_000, holder: { kind: "mesh" } }],
      () => {
        readCalls += 1;
        throw new ToolError(
          "terminal.read: session_not_owned: session foreign-1 belongs to another holder",
          200,
          null,
          true
        );
      }
    );
    render(<TerminalWorkspace grant={GRANT} onGrantRefused={onGrantRefused} />);

    fireEvent.click(await screen.findByRole("button", { name: "Attach" }));
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent(
      /Only the client that opened this session can read or change it \(session_not_owned\)\. The page stopped using it\. Open a new session, or detach this tab\./
    );
    expect(screen.getByRole("tab", { name: /stopped/ })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Try again" })).toBeInTheDocument();
    expect(onGrantRefused).not.toHaveBeenCalled();

    expect(readCalls).toBe(1);
    const lists = callCount("terminal.list");
    await ticks();
    expect(readCalls).toBe(1);
    expect(callCount("terminal.list")).toBe(lists);
    expect(onGrantRefused).not.toHaveBeenCalled();
  });

  it("resumes when the operator presses Try again and the read then works", async () => {
    let attempts = 0;
    serveSession(
      [{ id: "foreign-1", kind: "pty", started_at_ms: 2_000, holder: { kind: "mesh" } }],
      () => {
        attempts += 1;
        if (attempts === 1) {
          throw new ToolError(
            "terminal.read: txn_required: this machine call needs a working transaction",
            200,
            null,
            true
          );
        }
        return JSON.stringify({ data: "", cursor: 0, alive: true });
      }
    );
    render(<TerminalWorkspace grant={GRANT} />);

    fireEvent.click(await screen.findByRole("button", { name: "Attach" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(/txn_required/);
    expect(attempts).toBe(1);

    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(screen.queryByRole("alert")).not.toBeInTheDocument());
    await waitFor(() => expect(attempts).toBeGreaterThanOrEqual(2));
    // The first read after Try again is the person's own call, not a poll; the feed then resumes.
    const readOptions = callToolMock.mock.calls
      .filter(([, name]) => name === "terminal.read")
      .map(([, , , options]) => options);
    expect(readOptions[attempts - 1]).toMatchObject({ poll: false });
    await waitFor(() => expect(attempts).toBeGreaterThan(2), { timeout: 1_500 });
  });

  it("clears an access refusal raised by a write when the read already in flight answers", async () => {
    let releaseRead!: (value: string) => void;
    let readCalls = 0;
    callToolMock.mockImplementation(async (_grant, name) => {
      if (name === "terminal.list") {
        return JSON.stringify([
          { id: "foreign-1", kind: "pty", started_at_ms: 2_000, holder: { kind: "mesh" } }
        ]);
      }
      if (name === "terminal.resize") return JSON.stringify({ rows: 24, cols: 80 });
      if (name === "terminal.read") {
        readCalls += 1;
        if (readCalls === 1) {
          return new Promise<string>((resolve) => {
            releaseRead = resolve;
          });
        }
        return JSON.stringify({ data: "", cursor: 0, alive: true });
      }
      if (name === "terminal.write") {
        throw new ToolError(
          "terminal.write: txn_required: this machine call needs a working transaction",
          200,
          null,
          true
        );
      }
      throw new Error(`the test did not expect a ${name} call`);
    });
    render(<TerminalWorkspace grant={GRANT} />);

    fireEvent.click(await screen.findByRole("button", { name: "Attach" }));
    await waitFor(() => expect(readCalls).toBe(1));
    await waitFor(() => expect(mockedXterm.instances[0]?.onData).toHaveBeenCalled());
    const onData = mockedXterm.instances[0].onData.mock.calls[0][0] as (data: string) => void;
    act(() => onData("x"));

    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent(/no working transaction the page can use \(txn_required\)/);
    expect(alert).toHaveTextContent(/Your keystrokes were not sent\./);
    expect(screen.getByRole("tab", { name: /stopped/ })).toBeInTheDocument();

    // The read that was already in flight succeeds: a working read answers the access question and
    // the feed resumes on the next tick.
    await act(async () => {
      releaseRead(JSON.stringify({ data: "", cursor: 0, alive: true }));
    });
    await waitFor(() => expect(screen.queryByRole("alert")).not.toBeInTheDocument());
    await waitFor(() => expect(readCalls).toBeGreaterThan(1), { timeout: 1_500 });
  });

  it("stops the page's own session too when the device reports its transaction gone", async () => {
    const onGrantRefused = vi.fn();
    let readCalls = 0;
    callToolMock.mockImplementation(async (_grant, name) => {
      if (name === "terminal.list") return JSON.stringify([]);
      if (name === "terminal.create") return JSON.stringify({ id: "own-1" });
      if (name === "txn.begin") return JSON.stringify({ txn: "txn-1" });
      if (name === "terminal.resize") return JSON.stringify({ rows: 24, cols: 80 });
      if (name === "terminal.read") {
        readCalls += 1;
        throw new ToolError(
          "terminal.read: txn_required: this machine call needs a working transaction",
          200,
          null,
          true
        );
      }
      if (name === "terminal.close") return JSON.stringify({ closed: true });
      throw new Error(`the test did not expect a ${name} call`);
    });
    render(<TerminalWorkspace grant={GRANT} onGrantRefused={onGrantRefused} />);

    fireEvent.click(await screen.findByRole("button", { name: "New terminal" }));
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent(/no working transaction the page can use \(txn_required\)/);
    expect(alert).toHaveTextContent(/Another client may own it, or its transaction ended/);
    expect(screen.getByRole("tab", { name: /stopped/ })).toBeInTheDocument();
    expect(onGrantRefused).not.toHaveBeenCalled();

    expect(readCalls).toBe(1);
    const lists = callCount("terminal.list");
    await ticks();
    expect(readCalls).toBe(1);
    expect(callCount("terminal.list")).toBe(lists);
    expect(onGrantRefused).not.toHaveBeenCalled();
  });

  it("stops a manual attach's stream on an access refusal without falling back to polling", async () => {
    const onGrantRefused = vi.fn();
    serveSession(
      [{ id: "foreign-stream", kind: "pty", started_at_ms: 2_000, holder: { kind: "mesh" } }],
      () => JSON.stringify({ data: "", cursor: 0 })
    );
    vi.stubGlobal("EventSource", TestTerminalSource);
    render(<TerminalWorkspace grant={GRANT} onGrantRefused={onGrantRefused} />);

    fireEvent.click(await screen.findByRole("button", { name: "Attach" }));
    await waitFor(() => expect(TestTerminalSource.instances).toHaveLength(1));
    const source = TestTerminalSource.instances[0];
    const lists = callCount("terminal.list");

    act(() => {
      source.emit("fault", {
        sentence:
          "terminal.read: session_not_owned: session foreign-stream belongs to another holder",
        status: 200
      });
    });
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent(/session_not_owned/);
    expect(source.closed).toBe(true);
    expect(screen.getByRole("tab", { name: /stopped/ })).toBeInTheDocument();

    // No poll fallback, no reconnect, no list probe and no grant refresh.
    await ticks(700);
    expect(callCount("terminal.read")).toBe(0);
    expect(TestTerminalSource.instances).toHaveLength(1);
    expect(callCount("terminal.list")).toBe(lists);
    expect(onGrantRefused).not.toHaveBeenCalled();
  });
});

describe("rev-delta session list", () => {
  const first = [
    { id: "a", kind: "pty", started_at_ms: 100 },
    { id: "b", kind: "pty", started_at_ms: 200 }
  ];
  const changed = { id: "b", kind: "pty", started_at_ms: 900 };
  const added = { id: "c", kind: "pty", started_at_ms: 300 };

  function listCalls() {
    return callToolMock.mock.calls.filter(([, name]) => name === "terminal.list");
  }

  /** Coming back to the page is the other read cue besides the empty-page Refresh button. */
  function relist(view: ReturnType<typeof render>) {
    view.rerender(<TerminalWorkspace grant={GRANT} visible={false} />);
    view.rerender(<TerminalWorkspace grant={GRANT} visible />);
  }

  async function sessionsDialog() {
    fireEvent.click(screen.getByLabelText("Terminal tools"));
    fireEvent.click(await screen.findByRole("button", { name: /^Terminals/ }));
    return await screen.findByRole("dialog", { name: "Terminals on this machine" });
  }

  it("sends sinceRev only after a rev is cached, then merges the delta into the list", async () => {
    const base = callToolMock.getMockImplementation()!;
    let n = 0;
    callToolMock.mockImplementation(async (grant, name, args, options) => {
      if (name !== "terminal.list") return base(grant, name, args, options);
      n += 1;
      if (n === 1) return JSON.stringify({ items: first, rev: 10 });
      return JSON.stringify({ rev: 11, items: [changed, added], removed: ["a"] });
    });
    const view = render(<TerminalWorkspace grant={GRANT} visible />);
    await waitFor(() => expect(screen.getByRole("tab", { name: /^pty/ })).toBeInTheDocument());
    expect(listCalls()[0][2]).toEqual({});

    relist(view);
    await waitFor(() => expect(listCalls()).toHaveLength(2));
    expect(listCalls()[1][2]).toEqual({ sinceRev: 10 });
    const dialog = await sessionsDialog();
    expect(within(dialog).getByText("c")).toBeInTheDocument();
    expect(within(dialog).queryByText("a")).toBeNull();
  });

  it("refetches the full list when the server does not know the cached rev", async () => {
    const base = callToolMock.getMockImplementation()!;
    let n = 0;
    callToolMock.mockImplementation(async (grant, name, args, options) => {
      if (name !== "terminal.list") return base(grant, name, args, options);
      n += 1;
      if (n === 1) return JSON.stringify({ items: first, rev: 10 });
      if (n === 2) return JSON.stringify({ stale: true, rev: "10" });
      return JSON.stringify({ items: [changed, added], rev: 11 });
    });
    const view = render(<TerminalWorkspace grant={GRANT} visible />);
    await waitFor(() => expect(screen.getByRole("tab", { name: /^pty/ })).toBeInTheDocument());
    relist(view);
    await waitFor(() => expect(listCalls()).toHaveLength(3));
    expect(listCalls()[2][2]).toEqual({});
    const dialog = await sessionsDialog();
    expect(within(dialog).getByText("c")).toBeInTheDocument();
  });

  it("renders the same list after a delta as after the equivalent full list", async () => {
    async function pickerAfter(second: string): Promise<string> {
      const base = callToolMock.getMockImplementation()!;
      let n = 0;
      callToolMock.mockImplementation(async (grant, name, args, options) => {
        if (name !== "terminal.list") return base(grant, name, args, options);
        n += 1;
        if (n === 1) return JSON.stringify({ items: first, rev: 10 });
        if (n === 2) return second;
        return JSON.stringify([]);
      });
      const before = listCalls().length;
      const view = render(<TerminalWorkspace grant={GRANT} visible />);
      await waitFor(() => expect(screen.getByRole("tab", { name: /^pty/ })).toBeInTheDocument());
      relist(view);
      await waitFor(() => expect(listCalls().length).toBeGreaterThanOrEqual(before + 2));
      const dialog = await sessionsDialog();
      const html = dialog.querySelector(".picker")!.innerHTML;
      view.unmount();
      return html;
    }
    const full = await pickerAfter(JSON.stringify({ items: [changed, added], rev: 11 }));
    const delta = await pickerAfter(JSON.stringify({ rev: 11, items: [changed, added], removed: ["a"] }));
    expect(delta).toBe(full);
  });
});

describe("TerminalWorkspace Chinese locale", () => {
  afterEach(() => {
    resetLocaleForTest("en");
  });

  it("renders the empty sessions panel and its actions in Chinese", async () => {
    resetLocaleForTest("zh");
    render(<TerminalWorkspace grant={GRANT} />);
    expect(
      await screen.findByRole("heading", { name: "这台电脑上的终端" })
    ).toBeInTheDocument();
    expect(await screen.findByText(/这台电脑上没有打开的终端/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "新建终端" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "连接 SSH / 串口…" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "刷新" })).toBeInTheDocument();
    expect(screen.getByText("保存的连接（SSH / 串口）")).toBeInTheDocument();
    expect(screen.getByText("还没有保存的连接。")).toBeInTheDocument();
    expect(screen.getByText("保存连接")).toBeInTheDocument();
  });

  it("renders the Chinese connect dialog", async () => {
    resetLocaleForTest("zh");
    render(<TerminalWorkspace grant={GRANT} />);
    fireEvent.click(await screen.findByRole("button", { name: "连接 SSH / 串口…" }));
    const dialog = await screen.findByRole("dialog", { name: "新建终端" });
    expect(within(dialog).getByLabelText("类型")).toBeInTheDocument();
    expect(within(dialog).getByRole("button", { name: "打开" })).toBeInTheDocument();
    expect(within(dialog).getByRole("button", { name: "取消" })).toBeInTheDocument();
  });

  it("names terminals, tools and the close dialog in Chinese without session or shell jargon", async () => {
    resetLocaleForTest("zh");
    render(<TerminalWorkspace grant={GRANT} />);
    fireEvent.click(await screen.findByRole("button", { name: "新建终端" }));
    await waitFor(() => expect(mockedXterm.instances[0]).toBeDefined());

    expect(screen.getByRole("complementary", { name: "终端导航" })).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "终端" })).toBeInTheDocument();
    expect(screen.getByLabelText("终端工具")).toBeInTheDocument();
    fireEvent.click(screen.getByLabelText("终端工具"));
    fireEvent.click(await screen.findByRole("button", { name: "终端" }));
    const sessions = await screen.findByRole("dialog", { name: "这台电脑上的终端" });
    expect(sessions.textContent).toContain("这台电脑上没有其他正在运行的终端。");
    fireEvent.click(within(sessions).getByRole("button", { name: "关闭" }));

    fireEvent.click(screen.getByRole("button", { name: /^关闭 pty/ }));
    const closing = await screen.findByRole("dialog", { name: /^关闭 pty/ });
    expect(closing.textContent).toContain("标签页只是终端的一个视图，不是终端本身。");
    expect(closing.textContent).toContain("结束终端");
    expect(closing.textContent).toContain("会停止终端里正在运行的程序。");
    expect(closing.textContent).not.toContain("会话");
    expect(closing.textContent).not.toContain("shell");
  });
});
