// ux-interaction-a11y.md F3: exactly one aria-current (page/true) marker per document; selection uses aria-pressed/expanded.
// Copy expectation updated per ux-copy-audit.md #3, #9, #18; ux-audit-console.md P2.
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { resetLocaleForTest } from "./local/locale";

// The shared test setup pins the legacy suite to Chinese; these English assertions pin English.
beforeEach(() => {
  resetLocaleForTest("en");
});

afterEach(() => {
  resetLocaleForTest("en");
});

import { App, FLEET_FALLBACK_MS } from "./App";
import { HttpError } from "./api";
import { auditFailed } from "./auditFilter";
import { rangeText } from "./auditTime";
import type { AuditLine } from "./api";
import { VITALS_KEY_PREFIX, type VitalsSample } from "./vitals";
import { resetToolCatalogueCache } from "./useToolCatalogue";
import { resetJoinMarks } from "./useJoinMarks";
import { resetMachineDays } from "./useMachineDay";
import { resetMachineRows } from "./useMachineRows";
import { resetFleetRecord } from "./useFleetRecord";
import { runLink } from "./run-link";

// The shell is driven against a mocked HTTP surface: no request leaves jsdom, and the sign-in state is a
// flag here rather than a server. `api.signIn` flips it, so the following `api.session` reports the
// session the real console would have created.
// The rail's device destination reads `Device` while the device tab still reads `Machine`, so a query that wants
// the rail names the rail's own navigation rather than the first button with that name.
const railDevice = () =>
  within(screen.getByRole("navigation", { name: "Destinations" })).getByRole("button", {
    name: "Device"
  });

const mocks = vi.hoisted(() => ({
  session: vi.fn(),
  health: vi.fn(),
  devices: vi.fn(),
  audit: vi.fn(),
  auditRange: vi.fn(),
  auditDay: vi.fn(),
  auditSource: vi.fn(),
  installer: vi.fn(),
  denials: vi.fn(),
  connections: vi.fn(),
  signIn: vi.fn(),
  logout: vi.fn(),
  enroll: vi.fn(),
  rename: vi.fn(),
  remove: vi.fn(),
  tools: vi.fn(),
  auditJoin: vi.fn(),
  journalRead: vi.fn(),
  journalDay: vi.fn(),
  grant: vi.fn(),
  tokens: vi.fn(),
  createToken: vi.fn(),
  rotateToken: vi.fn(),
  revokeToken: vi.fn(),
  workspace: vi.fn(),
  setWorkspacePolicy: vi.fn(),
  grantWorkspaceDevice: vi.fn(),
  revokeWorkspaceDevice: vi.fn(),
  meshReadiness: vi.fn(),
  principalPrepare: vi.fn(),
}));

vi.mock("./api", () => ({
  api: {
    session: mocks.session,
    health: mocks.health,
    devices: mocks.devices,
    audit: mocks.audit,
    auditRange: mocks.auditRange,
    auditDay: mocks.auditDay,
    auditSource: mocks.auditSource,
    installer: mocks.installer,
    denials: mocks.denials,
    connections: mocks.connections,
    signIn: mocks.signIn,
    logout: mocks.logout,
    enroll: mocks.enroll,
    rename: mocks.rename,
    remove: mocks.remove,
    tools: mocks.tools,
    auditJoin: mocks.auditJoin,
    journalRead: mocks.journalRead,
    journalDay: mocks.journalDay,
    grant: mocks.grant,
    tokens: mocks.tokens,
    createToken: mocks.createToken,
    rotateToken: mocks.rotateToken,
    revokeToken: mocks.revokeToken,
    workspace: mocks.workspace,
    setWorkspacePolicy: mocks.setWorkspacePolicy,
    grantWorkspaceDevice: mocks.grantWorkspaceDevice,
    revokeWorkspaceDevice: mocks.revokeWorkspaceDevice,
    principal: { prepare: mocks.principalPrepare }
  },
  meshReadiness: mocks.meshReadiness,
  HttpError: class HttpError extends Error {
    constructor(
      readonly status: number,
      readonly code: string,
      message?: string
    ) {
      // Mirrors the real class: the body's `message` when the console wrote one, else the code.
      super(message ?? code);
    }
  },
  NoAnswer: class NoAnswer extends Error {}
}));

// The workspace owns xterm and the tabs, and this file is about the shell around it. The stub is a
// marker, so "a page change did not remount it" is a node-identity assertion rather than a guess;
// `visible` is the prop App uses to hide it on every tab that is not the terminal. The `#connect-kind`
// select is the connect dialog's own control: the stub draws the kind the shell handed the workspace,
// so the App test proves the one-shot request reached it (the local→pty mapping is the real
// workspace's, and TerminalWorkspace.test.tsx owns that assertion).
vi.mock("./TerminalWorkspace", () => ({
  TerminalWorkspace: ({
    visible,
    newSession
  }: {
    visible: boolean;
    newSession?: { kind: "local" | "ssh" | "serial"; nonce: number };
  }) => (
    <div data-testid="workspace" data-visible={visible ? "yes" : "no"}>
      {newSession && (
        <select
          id="connect-kind"
          value={newSession.kind === "local" ? "pty" : newSession.kind}
          onChange={() => undefined}
        >
          <option value="pty">pty</option>
          <option value="ssh">ssh</option>
          <option value="serial">serial</option>
        </select>
      )}
    </div>
  )
}));

// The Tools tab reads the plugin list through the device's own `plugins.list`; that transport is
// not this file's subject. The list it answers with is.
const pluginMocks = vi.hoisted(() => ({ list: vi.fn() }));
vi.mock("./pluginApi", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./pluginApi")>();
  return { ...actual, listPlugins: pluginMocks.list };
});

// The wasm merge is counted, not replaced: one test needs to know how often a root render crosses
// the boundary, and every other test keeps the real merge and its real answer.
const mergeMocks = vi.hoisted(() => ({ calls: 0 }));
vi.mock("./activityMerge", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./activityMerge")>();
  return {
    ...actual,
    mergeActivityWindow: (...args: Parameters<typeof actual.mergeActivityWindow>) => {
      mergeMocks.calls += 1;
      return actual.mergeActivityWindow(...args);
    }
  };
});

let signedIn = false;

const workshop = {
  id: "dev-workshop-0001",
  name: "workshop",
  online: true,
  version: "0.3.42",
  last_seen_ms: Date.now() - 15_000
};
const attic = {
  id: "dev-attic-0002",
  name: "attic",
  online: true,
  version: "0.3.42",
  last_seen_ms: Date.now() - 30_000
};

// One permanent token as `GET /tokens` lists it (no value), and the audit line that names its id.
const tokenId = "a".repeat(64);
const shortTokenId = "a".repeat(12) + "…";
const laptop = {
  id: tokenId,
  name: "laptop-dsh",
  device_id: workshop.id,
  tools: ["tools/list"],
  allow_destructive: false,
  created_at_ms: 1
};
const tokenCall = {
  ts_ms: 1,
  kind: "mcp",
  device_id: workshop.id,
  tool: "tools/list",
  detail: null,
  status: 200,
  token_id: tokenId
};

/**
 * The measured Activity window: 1000 fetched lines, 34 channel boundaries and 17 repeated keys.
 * The merge drops the 17 repeats, so the table draws 983; the timeline also drops the 34 channel
 * facts, so it draws 949. Those are the numbers item 6 measured and the sentence must name.
 */
function measuredActivityWindow(): AuditLine[] {
  const base = Date.now();
  const lines: AuditLine[] = [];
  for (let index = 0; index < 34; index++) {
    lines.push({
      ...tokenCall,
      ts_ms: base - index * 1000,
      tool: "device.left",
      caller: "console",
      token_id: null
    });
  }
  for (let index = 0; index < 949; index++) {
    lines.push({
      ...tokenCall,
      ts_ms: base - (34 + index) * 1000,
      tool: `window.${index}`,
      caller: "client",
      sentence: `Call ${index}`
    });
  }
  // The same line written twice: same instant, tool and status, so the merge draws it once.
  for (let index = 0; index < 17; index++) lines.push({ ...lines[34 + index] });
  return lines;
}

/** The local midnight the pages cut "today" at. */
function todayStart(now = Date.now()): number {
  const date = new Date(now);
  date.setHours(0, 0, 0, 0);
  return date.getTime();
}

/**
 * A fixed local noon for the day-summary tests below. Their only client row is written at
 * `now - 60_000`; with the real clock, a run in the first minute after local midnight puts that
 * row on the previous day, so the page (which cuts "today" at local midnight) drops it. Freezing
 * `Date` alone keeps Testing Library's `waitFor` on real timers, and local-noon fields make the
 * fixture stay inside "today" in every runner timezone.
 */
const PINNED_NOON = new Date(2026, 5, 15, 12, 0, 0, 0).getTime();
function pinDayClock(): void {
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(PINNED_NOON);
}

/** The day summary the mocked `/audit/day` answers when a test does not name one. */
function dayFromLines(lines: readonly AuditLine[]) {
  const start = todayStart();
  const day = {
    client_calls: 0,
    failed: 0,
    console: 0,
    console_failed: 0,
    poll: 0,
    poll_failed: 0,
    unattributed: 0,
    unattributed_failed: 0
  };
  for (const line of lines) {
    if (line.ts_ms < start) continue;
    const failed = auditFailed(line);
    if (line.kind === "poll") {
      day.poll += 1;
      if (failed) day.poll_failed += 1;
    } else if (line.caller === "client" || (line.caller == null && line.token_id != null)) {
      day.client_calls += 1;
      if (failed) day.failed += 1;
    } else if (line.caller === "console") {
      day.console += 1;
      if (failed) day.console_failed += 1;
    } else {
      day.unattributed += 1;
      if (failed) day.unattributed_failed += 1;
    }
  }
  return day;
}

/** One built-in and one plugin-management tool, in the static `/tools` registry's shape. */
const filesTool = {
  name: "files.read",
  description: "read a file",
  destructive: false
};
const pluginTool = {
  name: "plugins.list",
  description: "list the plugins",
  destructive: false
};
const helloPlugin = {
  id: "com.example.hello",
  namespace: "hello",
  name: "Hello",
  version: "0.1.0",
  description: "Two friendly tools",
  state: "running",
  tools: 2,
  path: "C:\\dev\\plugins\\hello",
  last_error: null
};

/**
 * The browser's own `EventSource`, replaced with one the test drives.
 *
 * The live stream is a real connection in production and an `EventSource` the page never sees in
 * jsdom; without a stand-in `useLiveActivity` reports "offline" and a test cannot deliver a line.
 */
class TestEventSource {
  static instances: TestEventSource[] = [];
  listeners = new Map<string, (event: MessageEvent) => void>();
  closed = false;
  onerror: ((event: Event) => void) | null = null;
  constructor(public url: string) {
    TestEventSource.instances.push(this);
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
}

beforeEach(() => {
  localStorage.clear();
  // The catalogue cache is module-level and survives a test; a test that sets the fixture must not
  // read the previous one's registry answer.
  resetToolCatalogueCache();
  TestEventSource.instances = [];
  vi.stubGlobal("EventSource", TestEventSource);
  // The fragment is the page's address; a test that leaves Device open must not decide where the
  // next one boots.
  window.history.replaceState(null, "", window.location.pathname);
  signedIn = false;
  mocks.session.mockImplementation(async () =>
    signedIn
      ? { authenticated: true, via: "token" }
      : { authenticated: false }
  );
  mocks.health.mockResolvedValue({ version: "0.3.42", devices: 2 });
  // The holder start is the page's optional second authority: a console that does not advertise
  // it never calls this, and a test that advertises it names its own answer.
  mocks.principalPrepare.mockReset();
  mocks.principalPrepare.mockResolvedValue({
    holder: { kind: "absent" },
    assertion: { present: false, expiresAtMs: null }
  });
  mocks.devices.mockResolvedValue([workshop, attic]);
  // The Access page's workspace profile read: a default that shows the page without claiming a
  // grant. A test that cares about the profile sets its own answer.
  mocks.workspace.mockResolvedValue({
    id: "ws-1",
    name: "Workspace",
    policy: "open",
    principals: 1,
    granted: []
  });
  mocks.setWorkspacePolicy.mockReset();
  mocks.grantWorkspaceDevice.mockReset();
  mocks.revokeWorkspaceDevice.mockReset();
  mocks.audit.mockResolvedValue([]);
  mocks.auditRange.mockResolvedValue({ lines: [] });
  // The day read is its own route now. Tests that care about the difference set it; everyone else
  // gets the same day the mocked window holds, so a fixture written for one rule keeps its numbers.
  mocks.auditDay.mockReset();
  mocks.auditDay.mockImplementation(async () => {
    const results = mocks.audit.mock.results;
    const answer = results.length > 0 ? results[results.length - 1].value : undefined;
    const lines: AuditLine[] = (await answer) ?? [];
    return dayFromLines(lines);
  });
  // A route the fixture does not describe answers with no facts, so the page draws no source
  // line unless a test names one.
  mocks.auditSource.mockResolvedValue({});
  // The machine's half of the join. A window with no call carrying a trace never asks, so the
  // default is an answer the tests that do not care never reach; a test that marks a row sets its own.
  resetJoinMarks();
  mocks.auditJoin.mockReset();
  mocks.auditJoin.mockImplementation(async (device: string, traces: string[]) => ({
    device,
    asked: traces.length,
    joined: traces,
    missing: [],
    unknown: false,
    journal: true,
    bounded: false,
    oldest_seq: 1,
    last_seq: 1,
    read_at_ms: Date.now()
  }));
  // The machine's own day. A machine with nothing journaled still answers for the day, with zeros:
  // "this machine counted nothing" is an answer, and the page's clause is absent when it is zero.
  resetMachineDays();
  mocks.journalDay.mockReset();
  mocks.journalDay.mockImplementation(async (device: string, from: number, to: number) => ({
    device,
    journal: true,
    day_start_ms: from,
    day_end_ms: to,
    oldest_seq: 0,
    last_seq: 0,
    scanned: 0,
    more: false,
    calls: {
      console: { calls: 0, failed: 0 },
      panel: { calls: 0, failed: 0 },
      mesh: { calls: 0, failed: 0 },
      loopback: { calls: 0, failed: 0 },
      unknown: { calls: 0, failed: 0 }
    },
    read_at_ms: Date.now(),
    unknown: false
  }));
  // The machine's own window. A machine with nothing journaled answers with no rows, and a test that
  // draws a call only the journal holds names its own answer.
  resetMachineRows();
  resetFleetRecord();
  mocks.journalRead.mockReset();
  mocks.journalRead.mockImplementation(async (device: string) => ({
    device,
    journal: true,
    oldest_seq: 0,
    last_seq: 0,
    rows: [],
    more: false,
    read_at_ms: Date.now(),
    unknown: false
  }));
  // A console with no staged installer: the fleet says so and draws no download. The installer
  // tests name their own answer.
  mocks.installer.mockResolvedValue({ available: false });
  mocks.denials.mockResolvedValue([]);
  mocks.connections.mockResolvedValue([]);
  mocks.signIn.mockImplementation(async () => {
    signedIn = true;
    return { token: "fresh-token", expires_at_ms: Date.now() + 3_600_000 };
  });
  mocks.logout.mockResolvedValue(undefined);
  mocks.enroll.mockResolvedValue({ code: "code", expires_at_ms: Date.now() + 60_000 });
  mocks.rename.mockResolvedValue({ id: workshop.id, name: workshop.name });
  mocks.remove.mockResolvedValue(undefined);
  mocks.grant.mockResolvedValue({ grant: {}, signature: "signature" });
  mocks.tokens.mockResolvedValue([]);
  mocks.createToken.mockResolvedValue({ id: "tok-1", token: "srm_" + "a".repeat(64) });
  mocks.revokeToken.mockResolvedValue(undefined);
  // The catalogue is the console's static `/tools` registry; that request is not this test's
  // subject, so the default answer fails and the page keeps its embedded fallback list.
  mocks.tools.mockRejectedValue(new TypeError("Failed to fetch"));
  pluginMocks.list.mockReset();
  pluginMocks.list.mockResolvedValue([]);
});

afterEach(() => {
  vi.unstubAllGlobals();
  // A day-boundary test may have pinned `Date`; never leak that clock into the next one.
  vi.useRealTimers();
});

/** Render the page and wait for the signed-out boot to settle on the login form. */
async function boot() {
  const view = render(<App />);
  await screen.findByRole("heading", { name: "Sign in to the console" });
  return view;
}

/** Boot signed out, sign in with the operator token, and wait for the fleet on Home. */
/** The fleet's totals have one home now: the verdict line. */
async function fleetCounts(online: number, total: number, needing: number): Promise<void> {
  const summary = await screen.findByRole("region", { name: "Fleet summary" });
  await waitFor(() => {
    expect(summary.querySelector(".home-verdict-online")).toHaveTextContent(`${online} online`);
    expect(summary.querySelector(".home-verdict-offline")).toHaveTextContent(`${total - online} offline`);
    expect(summary.querySelector(".home-verdict-attention")).toHaveTextContent(`${needing} needing attention`);
    expect(summary.querySelector(".home-verdict-total")).toHaveTextContent(`${total} machines`);
  });
}

/** Wait for the machine in context to be highlighted in its work card (there is no summary card). */
async function currentMachine(name: string): Promise<void> {
  await waitFor(() => {
    const card = document.querySelector(".machine-work-card.is-current");
    expect(card).not.toBeNull();
    expect(card?.querySelector("h3")).toHaveTextContent(name);
  });
}

async function bootAndSignIn() {
  const view = await boot();
  fireEvent.change(screen.getByLabelText("Operator token"), { target: { value: "operator-token" } });
  fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
  await screen.findByRole("heading", { name: "Overview", level: 1 });
  await waitFor(() => expect(document.querySelector(".machine-pop")).toHaveTextContent("workshop"));
  return view;
}

/**
 * Sign in and stop at the fleet's first render, before `/fleet` has answered. The heading is drawn
 * from the session alone; the machine list below it is the read these tests are about.
 */
async function signInWithoutFleet() {
  const view = await boot();
  fireEvent.change(screen.getByLabelText("Operator token"), { target: { value: "operator-token" } });
  fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
  await screen.findByRole("heading", { name: "Overview", level: 1 });
  return view;
}

/** A promise whose settlement the test decides, for asserting the state in between. */
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

/**
 * Select a machine from the topbar's menu; Home stays the fleet page and highlights its row.
 *
 * The fleet row's name is a door now (Device → Terminal), so a test that wants the selected Home
 * selects through the menu, which remains a chooser (audit-43 F1).
 */
function machineMenu(): HTMLElement {
  const summary = screen.getByLabelText(/^(All machines|Machine: )/);
  const picker = summary.closest("details");
  if (!picker) throw new Error("the machine switcher has no details control");
  return within(picker).getByLabelText("Machines");
}

function selectDevice(name: string) {
  fireEvent.click(screen.getByLabelText(/^(All machines|Machine: )/));
  const menu = machineMenu();
  fireEvent.click(within(menu).getByRole("button", { name: new RegExp(`^${name}`) }));
}

/** Open the account menu, where version, console URL, docs and sign out live now. */
function openAccount() {
  fireEvent.click(screen.getByLabelText("Account menu"));
}

/** The mocked workspace's connect dialog kind, or null when the dialog is not drawn. */
function connectKind(): string | null {
  const select = document.querySelector<HTMLSelectElement>("#connect-kind");
  return select?.value ?? null;
}

describe("A3 global navigation", () => {
  async function openWorkspace() {
    const view = await boot();
    fireEvent.change(screen.getByLabelText("Operator token"), { target: { value: "operator-token" } });
    fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
    await waitFor(() => expect(document.querySelector(".machine-pop")).toHaveTextContent("workshop"));
    return view;
  }

  it("keeps the terminal mounted across the dedicated global destinations", async () => {
    await openWorkspace();
    selectDevice("workshop");
    fireEvent.click(railDevice());
    const workspace = await screen.findByTestId("workspace");
    const global = screen.getByRole("navigation", { name: "Destinations" });
    for (const [label, hash] of [["Machines", "#machines"], ["Access", "#access"], ["Overview", "#home"]]) {
      fireEvent.click(within(global).getByRole("button", { name: label }));
      expect(window.location.hash).toBe(hash);
      expect(screen.getByTestId("workspace")).toBe(workspace);
      expect(workspace).toHaveAttribute("data-visible", "no");
      expect(workspace.closest(".terminal-page")).toHaveAttribute("hidden");
    }
    fireEvent.click(within(global).getByRole("button", { name: "Device" }));
    expect(screen.getByTestId("workspace")).toBe(workspace);
    expect(workspace).toHaveAttribute("data-visible", "yes");
    expect(screen.getByRole("heading", { name: "Device", level: 1 })).toBeInTheDocument();
  });

  it("forgets the Access rotated-token reveal when global navigation leaves the page", async () => {
    mocks.tokens.mockResolvedValue([laptop]);
    mocks.rotateToken.mockResolvedValue({ ...laptop, id: "access-once", name: "access-laptop", token: "srm_access_shown_once" });
    await openWorkspace();
    selectDevice("workshop");
    const global = screen.getByRole("navigation", { name: "Destinations" });
    fireEvent.click(within(global).getByRole("button", { name: "Access" }));
    fireEvent.click(await screen.findByRole("button", { name: "Rotate" }));
    const dialog = await screen.findByRole("dialog", { name: 'Rotate "laptop-dsh"?' });
    fireEvent.click(within(dialog).getByRole("button", { name: "Rotate token" }));
    await waitFor(() => expect(mocks.rotateToken).toHaveBeenCalledWith(tokenId));
    expect(await screen.findByText("srm_access_shown_once")).toBeInTheDocument();
    fireEvent.click(within(global).getByRole("button", { name: "Machines" }));
    expect(screen.queryByText("srm_access_shown_once")).not.toBeInTheDocument();
    fireEvent.click(within(global).getByRole("button", { name: "Access" }));
    expect(screen.queryByText("srm_access_shown_once")).not.toBeInTheDocument();
    expect(mocks.rotateToken).toHaveBeenCalledTimes(1);
  });

  it.each(["Escape", "Close", "backdrop", "current destination"])("returns phone focus after inert cleanup for %s", async (action) => {
    vi.stubGlobal("matchMedia", (query: string) => ({ matches: query === "(max-width: 639px)", media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() }));
    await openWorkspace();
    const trigger = screen.getByRole("button", { name: "Navigation" });
    // jsdom does not implement native inert focus refusal. Model that browser rule without
    // changing the component's event, state, isolation, or effect ordering.
    const nativeFocus = HTMLElement.prototype.focus;
    const refused: HTMLElement[] = [];
    const focus = vi.spyOn(HTMLElement.prototype, "focus").mockImplementation(function (this: HTMLElement, options?: FocusOptions) {
      if (this.closest("[inert]")) { refused.push(this); return; }
      nativeFocus.call(this, options);
    });
    try {
      fireEvent.click(trigger);
      const dialog = screen.getByRole("dialog", { name: "Workspace navigation" });
      if (action === "Escape") fireEvent.keyDown(document.activeElement!, { key: "Escape" });
      else if (action === "Close") fireEvent.click(within(dialog).getByRole("button", { name: "Close navigation" }));
      else if (action === "backdrop") fireEvent.click(document.querySelector<HTMLButtonElement>(".workspace-nav-backdrop")!);
      else fireEvent.click(within(dialog).getByRole("button", { name: "Overview" }));
      expect(screen.queryByRole("dialog", { name: "Workspace navigation" })).not.toBeInTheDocument();
      expect(trigger.closest("[inert]")).toBeNull();
      expect(refused).not.toContain(trigger);
      expect(trigger).toHaveFocus();
    } finally { focus.mockRestore(); }
  });

  it("keeps the Access record door and the account Tokens door on the same registry", async () => {
    mocks.tokens.mockResolvedValue([laptop]);
    await openWorkspace();
    selectDevice("workshop");
    fireEvent.click(within(screen.getByRole("navigation", { name: "Destinations" })).getByRole("button", { name: "Access" }));
    const page = screen.getByRole("main");
    const pageRecordDoor = await within(page).findByRole("button", { name: /laptop-dsh/ });
    fireEvent.click(pageRecordDoor);
    expect(pageRecordDoor).toHaveAttribute("aria-expanded", "true");
    expect(page.contains(document.getElementById(pageRecordDoor.getAttribute("aria-controls")!))).toBe(true);
    const ids = Array.from(document.querySelectorAll<HTMLElement>("[id]"), (node) => node.id);
    expect(new Set(ids).size).toBe(ids.length);
    // The account menu's Tokens door is the same destination, not a second sheet with its own copy.
    openAccount();
    fireEvent.click(within(screen.getByLabelText("Account menu").closest("details")!).getByRole("button", { name: "Manage tokens" }));
    expect(screen.queryByRole("dialog", { name: "Connect a client" })).not.toBeInTheDocument();
    expect(await screen.findByRole("heading", { name: "Access", level: 1 })).toBeInTheDocument();
    expect(await screen.findByRole("row", { name: /laptop-dsh/ })).toBeInTheDocument();
  });

  it("contains phone drawer focus while keeping its dismissal backdrop interactive", async () => {
    vi.stubGlobal("matchMedia", (query: string) => ({ matches: query === "(max-width: 639px)", media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() }));
    const previousOverflow = document.body.style.overflow;
    await openWorkspace();
    const trigger = screen.getByRole("button", { name: "Navigation" });
    fireEvent.click(trigger);
    const dialog = screen.getByRole("dialog", { name: "Workspace navigation" });
    const last = within(dialog).getByRole("button", { name: "Device" });
    const first = within(dialog).getByRole("button", { name: "Close navigation" });
    expect(screen.getByRole("main", { hidden: true })).toHaveAttribute("inert");
    expect(document.body.style.overflow).toBe("hidden");
    last.focus();
    fireEvent.keyDown(last, { key: "Tab" });
    expect(first).toHaveFocus();
    fireEvent.keyDown(first, { key: "Tab", shiftKey: true });
    expect(last).toHaveFocus();
    const backdrop = document.querySelector<HTMLButtonElement>(".workspace-nav-backdrop")!;
    expect(backdrop.closest("[inert]")).toBeNull();
    fireEvent.click(backdrop);
    expect(trigger).toHaveFocus();
    expect(screen.getByRole("main")).not.toHaveAttribute("inert");
    expect(document.body.style.overflow).toBe(previousOverflow);
  });

  it.each(["machines", "access"])("opens #%s directly and follows later hash navigation", async (page) => {
    signedIn = true;
    window.history.replaceState(null, "", "#" + page);
    render(<App />);
    expect(await screen.findByRole("heading", { name: page === "machines" ? "Machines" : "Access", level: 1 })).toBeInTheDocument();
    expect(window.location.hash).toBe("#" + page);
    act(() => {
      window.history.replaceState(null, "", page === "machines" ? "#access" : "#machines");
      window.dispatchEvent(new HashChangeEvent("hashchange"));
    });
    expect(await screen.findByRole("heading", { name: page === "machines" ? "Access" : "Machines", level: 1 })).toBeInTheDocument();
    if (page === "machines") {
      expect(
        within(document.querySelector(".access-page") as HTMLElement).getByRole("button", {
          name: "Connect a client"
        })
      ).toBeInTheDocument();
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    }
  });

  it("draws Access's policy as its status and opens the grant form from the page's primary action", async () => {
    signedIn = true;
    window.history.replaceState(null, "", "#access");
    render(<App />);
    const main = await screen.findByRole("main");
    const header = main.querySelector<HTMLElement>("header.page-head")!;
    // The status slot is the workspace read's answer, drawn by the page header: one chip, no copy.
    const status = await waitFor(() => {
      const slot = header.querySelector<HTMLElement>('[data-slot="status"]');
      expect(slot).not.toBeNull();
      return slot!;
    });
    expect(within(status).getByText("Open")).toBeInTheDocument();
    // The header's one primary action opens the grant form; the empty granted region below has
    // its own call to action, so the query is scoped to the header.
    fireEvent.click(within(header).getByRole("button", { name: "Allow a machine" }));
    expect(await within(main).findByLabelText("Allow a machine")).toBeInTheDocument();
  });

  it("puts drawer focus on the machine workspace of a device page, where no rail button is current", async () => {
    vi.stubGlobal("matchMedia", (query: string) => ({ matches: query === "(max-width: 639px)", media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() }));
    await openWorkspace();
    selectDevice("workshop");
    const trigger = screen.getByRole("button", { name: "Navigation" });
    fireEvent.click(trigger);
    fireEvent.click(railDevice());
    expect(screen.getByRole("heading", { name: "Device", level: 1 })).toBeInTheDocument();
    // The device page's one aria-current marker is its machine tab in the main content, so the
    // drawer has none; opening it must still move focus into the dialog.
    fireEvent.click(trigger);
    const dialog = screen.getByRole("dialog", { name: "Workspace navigation" });
    expect(within(dialog).getByRole("button", { name: "Device" })).toHaveFocus();
    expect(dialog.contains(document.activeElement)).toBe(true);
  });

  it("opens the phone navigation drawer and returns focus on Escape", async () => {
    vi.stubGlobal("matchMedia", (query: string) => ({ matches: query === "(max-width: 639px)", media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() }));
    await openWorkspace();
    const trigger = screen.getByRole("button", { name: "Navigation" });
    expect(trigger).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByRole("navigation", { name: "Destinations" })).not.toBeInTheDocument();
    fireEvent.click(trigger);
    const nav = screen.getByRole("navigation", { name: "Destinations" });
    expect(trigger).toHaveAttribute("aria-expanded", "true");
    expect(within(nav).getByRole("button", { name: "Overview" })).toHaveFocus();
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(trigger).toHaveAttribute("aria-expanded", "false");
    expect(trigger).toHaveFocus();
    fireEvent.click(trigger);
    fireEvent.click(within(screen.getByRole("navigation", { name: "Destinations" })).getByRole("button", { name: "Access" }));
    expect(window.location.hash).toBe("#access");
    expect(trigger).toHaveAttribute("aria-expanded", "false");
  });
});

describe("App", () => {
  it("boots signed out, signs in with the operator token, and renders the fleet on Home", async () => {
    const { container } = await boot();

    // The title is an effect's write, not part of the render the boot waited for: wait for it.
    await waitFor(() => expect(document.title).toBe("Sign in · Summrise console"));
    const token = screen.getByLabelText("Operator token");
    expect(token).toHaveAttribute("type", "password");
    expect(screen.getByRole("button", { name: "Sign in" })).toBeDisabled();

    fireEvent.change(token, { target: { value: "operator-token" } });
    fireEvent.click(screen.getByRole("button", { name: "Sign in" }));

    await waitFor(() => expect(mocks.signIn).toHaveBeenCalledWith({ token: "operator-token" }));
    // The session is the console's cookie, set by the answer; the page keeps nothing and learns it
    // is signed in by re-reading /session.

    expect((await screen.findAllByText("workshop")).length).toBeGreaterThan(0);
    expect(screen.getAllByText("attic").length).toBeGreaterThan(0);
    expect(screen.getByRole("link", { name: "Skip to content" })).toHaveAttribute("href", "#main");
    expect(screen.getByRole("main")).toHaveAttribute("id", "main");
    // THE STATUS STRIP IS DELETED. The fleet count is Home's job now, and there is no bar below the
    // canvas repeating facts that already have a home.
    expect(container.querySelector(".statusbar")).toBeNull();
    await fleetCounts(2, 2, 0);
    // The tab title and the address bar are both effects over the route the page has just drawn.
    await waitFor(() => expect(document.title).toBe("Overview · Summrise console"));
    await waitFor(() => expect(window.location.hash).toBe("#home"));
  });

  it("starts the holder once when the console advertises principal assertions", async () => {
    signedIn = true;
    mocks.health.mockResolvedValue({
      version: "0.3.42",
      devices: 2,
      features: { service_uri: 1, assertion: 1 }
    });
    const view = render(<App />);
    await screen.findByRole("heading", { name: "Overview", level: 1 });
    // One page start, one holder: the console advertised the capability, so the page asks once.
    await waitFor(() => expect(mocks.principalPrepare).toHaveBeenCalledTimes(1));
    view.unmount();
  });

  it("does not start the holder when the console advertises no assertions", async () => {
    signedIn = true;
    // The default /health answer has no `features` at all - the older-console shape. Nothing starts,
    // and the page is exactly the cookie path it was.
    render(<App />);
    await screen.findByRole("heading", { name: "Overview", level: 1 });
    expect(mocks.principalPrepare).not.toHaveBeenCalled();
  });

  it("draws a holder refusal as one bounded banner and keeps the page working", async () => {
    signedIn = true;
    mocks.health.mockResolvedValue({
      version: "0.3.42",
      devices: 2,
      features: { assertion: 1 }
    });
    mocks.principalPrepare.mockResolvedValue({
      kind: "refused",
      code: "mint_refused",
      reason: "404 not_found"
    });
    render(<App />);
    await screen.findByRole("heading", { name: "Overview", level: 1 });

    const banner = await screen.findByRole("alert");
    // The bounded sentence is the page's own words plus the closed code; the console's reason is
    // the title, never a second sentence in the banner.
    expect(banner).toHaveTextContent("The page could not start its principal holder (mint_refused).");
    expect(banner).not.toHaveTextContent("404 not_found");
    expect(within(banner).getByTitle("404 not_found")).toBeInTheDocument();

    // Never blocking: the rest of the console still answers and navigates.
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    expect(await screen.findByRole("heading", { name: "Activity", level: 1 })).toBeInTheDocument();
  });

  it("opens the attention row's machine on Device → Machine", async () => {
    // The measured `Open machine` selected the machine and left the page on #home, so the one door
    // the attention block exists for did nothing where the operator was looking (audit-43 F1).
    mocks.devices.mockResolvedValue([
      workshop,
      { ...attic, online: false, last_frame_ms: Date.now() - 3 * 3_600_000 }
    ]);
    await bootAndSignIn();
    await fleetCounts(1, 2, 1);

    fireEvent.click(screen.getByRole("button", { name: "Open machine for attic" }));

    await waitFor(() =>
      expect(window.location.hash).toBe("#device/machine?machine=dev-attic-0002")
    );
    expect(
      await screen.findByRole("heading", { name: "Machine operations", level: 2 })
    ).toBeInTheDocument();
    expect(screen.getByLabelText("Machine: attic")).toBeInTheDocument();
    expect(localStorage.getItem("summrise.selected.device")).toBe(attic.id);
  });

  it("opens the fleet row's machine on Device → Terminal", async () => {
    // The row's name button and its chevron promised a destination; the press now opens the
    // machine's own page instead of only selecting it (audit-43 F1). Terminal is the Device's
    // landing tab, so the door lands where the rail does.
    await bootAndSignIn();

    fireEvent.click(screen.getByRole("button", { name: "Open workshop" }));

    await waitFor(() => expect(window.location.hash).toBe("#device/terminal?machine=dev-workshop-0001"));
    expect(screen.getByTestId("workspace")).toHaveAttribute("data-visible", "yes");
    expect(screen.getByLabelText("Machine: workshop")).toBeInTheDocument();
  });

  it("pushes one entry for a machine door, and replaces for a tab or a machine switch", async () => {
    await bootAndSignIn();
    const push = vi.spyOn(window.history, "pushState");
    try {
      fireEvent.click(screen.getByRole("button", { name: "Open workshop" }));
      await waitFor(() =>
        expect(window.location.hash).toBe("#device/terminal?machine=dev-workshop-0001")
      );
      // A door enters a position: exactly one entry, so Back returns to Home.
      expect(push).toHaveBeenCalledTimes(1);

      const sections = screen.getByRole("navigation", { name: "Machine sections" });
      fireEvent.click(within(sections).getByRole("button", { name: "Files" }));
      await waitFor(() =>
        expect(window.location.hash).toBe("#device/files?machine=dev-workshop-0001")
      );
      // A tab is a form inside the position: the entry is replaced, not stacked.
      expect(push).toHaveBeenCalledTimes(1);

      selectDevice("attic");
      await waitFor(() =>
        expect(window.location.hash).toBe("#device/files?machine=dev-attic-0002")
      );
      // The machine switcher is a scope change, not a new position: same entry.
      expect(push).toHaveBeenCalledTimes(1);
    } finally {
      push.mockRestore();
    }
  });

  it("a rail switch replaces the entry instead of stacking one per click", async () => {
    await bootAndSignIn();
    const push = vi.spyOn(window.history, "pushState");
    try {
      const rail = screen.getByRole("navigation", { name: "Destinations" });
      fireEvent.click(within(rail).getByRole("button", { name: "Activity" }));
      await waitFor(() => expect(window.location.hash).toBe("#activity"));
      fireEvent.click(within(rail).getByRole("button", { name: "Access" }));
      await waitFor(() => expect(window.location.hash).toBe("#access"));
      // The rail is on screen the whole time: one click returns, so it never stacks entries.
      expect(push).not.toHaveBeenCalled();
    } finally {
      push.mockRestore();
    }
  });

  it("restores the entry Back names in full, and never writes it again", async () => {
    await bootAndSignIn();
    fireEvent.click(screen.getByRole("button", { name: "Open workshop" }));
    await waitFor(() =>
      expect(window.location.hash).toBe("#device/terminal?machine=dev-workshop-0001")
    );
    const tab = (name: string) =>
      within(screen.getByRole("navigation", { name: "Machine sections" })).getByRole("button", { name });
    fireEvent.click(tab("Files"));
    await waitFor(() =>
      expect(window.location.hash).toBe("#device/files?machine=dev-workshop-0001")
    );

    const push = vi.spyOn(window.history, "pushState");
    // Back to the entry before the tab: the tab switch replaced, it did not stack, so this is
    // the Terminal the door pushed.
    act(() => {
      window.history.replaceState(null, "", "#device/terminal?machine=dev-workshop-0001");
      window.dispatchEvent(new PopStateEvent("popstate"));
      window.dispatchEvent(new HashChangeEvent("hashchange"));
    });
    await waitFor(() => expect(tab("Terminal")).toHaveAttribute("aria-current", "page"));
    // **THE ENTRY BACK LANDED ON IS NOT REWRITTEN.** A partial apply kept the Files tab and the
    // writer then replaced this entry with `#device/files`.
    expect(window.location.hash).toBe("#device/terminal?machine=dev-workshop-0001");
    expect(push).not.toHaveBeenCalled();

    // A fragment that names no tab restores the default rather than keeping the one it left.
    fireEvent.click(tab("Files"));
    await waitFor(() =>
      expect(window.location.hash).toBe("#device/files?machine=dev-workshop-0001")
    );
    act(() => {
      window.history.replaceState(null, "", "#device?machine=dev-workshop-0001");
      window.dispatchEvent(new PopStateEvent("popstate"));
      window.dispatchEvent(new HashChangeEvent("hashchange"));
    });
    await waitFor(() => expect(tab("Terminal")).toHaveAttribute("aria-current", "page"));
    expect(window.location.hash).toBe("#device/terminal?machine=dev-workshop-0001");

    // The same for Screen's view: `#device/screen` means Desktop, not the Browser left behind.
    fireEvent.click(tab("Screen"));
    await waitFor(() =>
      expect(window.location.hash).toBe("#device/screen?machine=dev-workshop-0001")
    );
    fireEvent.click(screen.getByRole("button", { name: "Browser" }));
    await waitFor(() =>
      expect(window.location.hash).toBe("#device/screen/browser?machine=dev-workshop-0001")
    );
    act(() => {
      window.history.replaceState(null, "", "#device/screen?machine=dev-workshop-0001");
      window.dispatchEvent(new PopStateEvent("popstate"));
      window.dispatchEvent(new HashChangeEvent("hashchange"));
    });
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "Machine screen" })).toHaveAttribute(
        "aria-pressed",
        "true"
      )
    );
    expect(window.location.hash).toBe("#device/screen?machine=dev-workshop-0001");
    push.mockRestore();
  });

  it("opens a device deep link on the machine it names, not the remembered one", async () => {
    localStorage.setItem("summrise.selected.device", workshop.id);
    signedIn = true;
    window.history.replaceState(null, "", "#device/files?machine=dev-attic-0002");
    render(<App />);
    expect(await screen.findByLabelText("Machine: attic")).toBeInTheDocument();
    expect(await screen.findByRole("main")).toHaveAttribute("data-ui-surface", "files");
    await waitFor(() => expect(window.location.hash).toBe("#device/files?machine=dev-attic-0002"));
  });

  // The four address tests below drive a full boot and several applies; on a slow disk the default
  // 5 s test budget is the host's latency, not the page's work, so they name their own.
  it("carries the selected machine on Activity, and leaves the fleet pages machine-free", async () => {
    await bootAndSignIn();
    await waitFor(() => expect(window.location.hash).toBe("#home"));
    const rail = screen.getByRole("navigation", { name: "Destinations" });

    // Home is the fleet's dashboard: selecting a machine highlights a row and fills its card,
    // but the destination is still the fleet, so its address does not pin one machine.
    selectDevice("workshop");
    await waitFor(() => expect(screen.getByLabelText("Machine: workshop")).toBeInTheDocument());
    expect(window.location.hash).toBe("#home");

    // Activity's window IS the machine (its scope defaults to the selection): the address names it.
    fireEvent.click(within(rail).getByRole("button", { name: "Activity" }));
    await screen.findByRole("heading", { name: "Activity", level: 1 });
    await waitFor(() =>
      expect(window.location.hash).toBe("#activity?machine=dev-workshop-0001")
    );

    // A machine switch is a scope change, not a new position: the same entry names the new one.
    selectDevice("attic");
    await waitFor(() => expect(window.location.hash).toBe("#activity?machine=dev-attic-0002"));

    // Machines is the inventory and Access is the workspace's policy: neither is one machine's,
    // so a selected machine must not be pinned into their addresses.
    fireEvent.click(within(rail).getByRole("button", { name: "Machines" }));
    await waitFor(() => expect(window.location.hash).toBe("#machines"));
    fireEvent.click(within(rail).getByRole("button", { name: "Access" }));
    await waitFor(() => expect(window.location.hash).toBe("#access"));
  }, 20_000);

  it("restores Activity's machine from the address on a refresh, ahead of the remembered one", async () => {
    localStorage.setItem("summrise.selected.device", workshop.id);
    signedIn = true;
    window.history.replaceState(null, "", "#activity?machine=dev-attic-0002");
    const view = render(<App />);
    expect(await screen.findByLabelText("Machine: attic")).toBeInTheDocument();
    await waitFor(() => expect(window.location.hash).toBe("#activity?machine=dev-attic-0002"));

    // A refresh is the same address applied again: even with another machine remembered, the
    // address's machine is the one restored.
    view.unmount();
    localStorage.setItem("summrise.selected.device", workshop.id);
    render(<App />);
    expect(await screen.findByLabelText("Machine: attic")).toBeInTheDocument();
    await waitFor(() => expect(window.location.hash).toBe("#activity?machine=dev-attic-0002"));
  }, 20_000);

  it("a legacy Activity address with no machine keeps the remembered one", async () => {
    localStorage.setItem("summrise.selected.device", workshop.id);
    signedIn = true;
    window.history.replaceState(null, "", "#activity");
    render(<App />);
    expect(await screen.findByLabelText("Machine: workshop")).toBeInTheDocument();
    // The writer canonicalises the legacy entry to name the machine it restored.
    await waitFor(() => expect(window.location.hash).toBe("#activity?machine=dev-workshop-0001"));
  }, 20_000);

  it("keeps Activity's range and machine together in one address", async () => {
    const to = Date.now();
    const from = to - 3_600_000;
    localStorage.setItem("summrise.selected.device", workshop.id);
    signedIn = true;
    window.history.replaceState(null, "", `#activity?from=${from}&to=${to}&machine=dev-attic-0002`);
    render(<App />);
    await screen.findByRole("heading", { name: "Activity", level: 1 });
    await waitFor(() => expect(screen.getByLabelText("Machine: attic")).toBeInTheDocument());
    // The range is read for the machine the address names, and both stay in the fragment.
    await waitFor(() =>
      expect(mocks.auditRange).toHaveBeenCalledWith({ from, to }, attic.id, 1000)
    );
    expect(window.location.hash).toBe(`#activity?from=${from}&to=${to}&machine=dev-attic-0002`);
  }, 20_000);

  it("shows the console's own 401 sentence in the sign-in panel", async () => {
    // The Rust `/auth` refusal names the actionable thing — the 64 hex characters and the flag
    // whose file holds them — and the panel must draw that sentence, not a generic apology. The
    // server writes it lowercase as a JSON field; on the page it is a sentence (audit-39 F6).
    const refusal =
      "that token was not accepted; the operator token is the 64 hex characters in the file " +
      "named by --operator-token-file";
    const shown =
      "That token was not accepted; the operator token is the 64 hex characters in the file " +
      "named by --operator-token-file";
    mocks.signIn.mockRejectedValueOnce(new HttpError(401, "unauthorized", refusal));
    await boot();
    fireEvent.change(screen.getByLabelText("Operator token"), { target: { value: "wrong-token" } });
    fireEvent.click(screen.getByRole("button", { name: "Sign in" }));

    // A refused sign-in is announced: the panel's sentence wears the shell banner's role.
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent(shown);
    expect(screen.queryByText(/^that token was not accepted/)).toBeNull();
    expect(screen.queryByText(/The console could not sign you in/)).toBeNull();
    // The cause stays in the title, where the banner's own rule puts evidence.
    expect(screen.getByTitle("401 unauthorized")).toBeInTheDocument();
  });

  it("falls back to the generic sentence when the 401 says nothing", async () => {
    // `message` falls back to the machine code, so a body with only `error` must not put
    // "unauthorized" in front of the operator as if the console had said it.
    mocks.signIn.mockRejectedValueOnce(new HttpError(401, "unauthorized"));
    await boot();
    fireEvent.change(screen.getByLabelText("Operator token"), { target: { value: "wrong-token" } });
    fireEvent.click(screen.getByRole("button", { name: "Sign in" }));

    expect(await screen.findByRole("alert")).toHaveTextContent(
      "The console could not sign you in. Check the token and try again."
    );
    expect(screen.queryByText("unauthorized")).toBeNull();
  });

  it("serves the sign-in panel at #signin on a cold load", async () => {
    // The address is part of the surface: a reader told "the sign-in page" can paste it, and the
    // panel's own address is not rewritten to #home (audit-39 F6).
    window.history.replaceState(null, "", "#signin");
    await boot();

    expect(window.location.hash).toBe("#signin");
    expect(document.title).toBe("Sign in · Summrise console");

    fireEvent.change(screen.getByLabelText("Operator token"), { target: { value: "operator-token" } });
    fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
    expect(await screen.findByRole("heading", { name: "Overview", level: 1 })).toBeInTheDocument();
    // A successful sign-in leaves the panel; the console's own surface takes the address back.
    await waitFor(() => expect(window.location.hash).toBe("#home"));
  });

  it("serves the sign-in panel at #signin without signing out first", async () => {
    await bootAndSignIn();

    // The panel is not behind the sign-out gesture: the address alone draws it, and Back returns
    // to the console with the session still in force.
    act(() => {
      window.history.replaceState(null, "", "#signin");
      window.dispatchEvent(new Event("hashchange"));
    });
    // **THE TITLE AGREES WITH THE SENTENCE (audit-40 F8).** The signed-in panel names the state; it
    // is not a second "Sign in to the console" under a paragraph saying you already are.
    expect(
      await screen.findByRole("heading", { name: "You are signed in" })
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("heading", { name: "Sign in to the console" })
    ).not.toBeInTheDocument();
    expect(window.location.hash).toBe("#signin");
    // **THE TAB TITLE AGREES WITH THE PANEL TOO.** The h1 says `You are signed in`; the title said
    // `Sign in · Summrise console`, so a tab in a row of tabs named the opposite of its page.
    expect(document.title).toBe("Signed in · Summrise console");
    expect(screen.getByText(/already signed in/)).toBeInTheDocument();
    // Back leads and is the primary action; the credential form is behind one disclosure, not the
    // first thing the page asks a signed-in operator to do.
    const back = screen.getByRole("button", { name: "Back to the console" });
    expect(back).toHaveClass("primary");
    const disclosure = screen.getByText("Use a different token").closest("details");
    expect(disclosure).not.toBeNull();
    expect(disclosure).not.toHaveAttribute("open");
    expect(back.compareDocumentPosition(disclosure as Node) & Node.DOCUMENT_POSITION_FOLLOWING)
      .toBeTruthy();
    const token = screen.getByLabelText("Operator token");
    expect(token.closest("details")).toBe(disclosure);

    fireEvent.click(back);
    expect(await screen.findByRole("heading", { name: "Overview", level: 1 })).toBeInTheDocument();
    await waitFor(() => expect(window.location.hash).toBe("#home"));
    // No logout was made by looking at the panel.
    expect(mocks.logout).not.toHaveBeenCalled();
  });

  it("opens the Device surface named in the URL after sign-in, through the legacy alias", async () => {
    window.history.replaceState(null, "", "#files");
    await boot();
    fireEvent.change(screen.getByLabelText("Operator token"), { target: { value: "operator-token" } });
    fireEvent.click(screen.getByRole("button", { name: "Sign in" }));

    // Three seconds, not the default one: the suite runs 42 files across workers, and this test waits
    // for a whole sign-in — session, fleet, audit and tokens — before the surface named in the URL
    // can render. It flaked once in a full run and never alone; a load-induced timeout is the shape.
    // The tab is honoured and remembered, but the page's first question is the machine: no machine
    // is selected, so the picker is the page and the Files surface waits for one (audit-40 F7).
    expect(
      await screen.findByRole("heading", { name: "Choose a machine", level: 1 }, {
        timeout: 3000
      })
    ).toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Files", level: 2 })).toBeNull();
    // The address bar is rewritten by an effect after the route renders; a synchronous read raced it.
    await waitFor(() => expect(window.location.hash).toBe("#device/files"));
    window.history.replaceState(null, "", window.location.pathname);
  });

  it("opens Runs on boot when the URL names a run", async () => {
    // **THIS TEST WAS THE ROUND'S ONE FLAKE, AND THE CAUSE WAS ITS OWN ASYNCHRONY (the twenty-eighth
    // list, item 5).** It read
    //
    //     await findByRole('heading', { name: 'Runs' })   // the tab's heading
    //     await waitFor(() => hash === link)               // the ADDRESS
    //
    // and those two are written by different things at different moments: the heading is rendered
    // by the Device shell as soon as the run link selects the machine, while the address is written
    // by the surface effect AFTER the sign-in settles (`if (!session?.authenticated) return`). Under
    // parallel load the assertion ran between them and read `#device/runs` — the surface effect's
    // own intermediate address, not a broken link. Measured over five full runs: four passed, one
    // failed, always with the same pair. The test now waits for the CONDITION the feature promises
    // (the address the link names, restored after the frame that settles), so the ordering it
    // depends on is stated instead of assumed.
    const link = runLink(workshop.id, "r-1");
    window.history.replaceState(null, "", link);
    await boot();
    fireEvent.change(screen.getByLabelText("Operator token"), { target: { value: "operator-token" } });
    fireEvent.click(screen.getByRole("button", { name: "Sign in" }));

    expect(
      await screen.findByRole("heading", { name: "Run history", level: 2 }, { timeout: 3000 })
    ).toBeInTheDocument();
    // The run link survives the sign-in: the machine is selected AND the address still names the
    // run. A `#device/runs` here is the surface effect racing the address, so it is waited out
    // rather than asserted at a moment that has nothing to do with the promise.
    await waitFor(
      () => {
        expect(window.location.hash).toBe(link);
      },
      { timeout: 4000, interval: 50 }
    );
    window.history.replaceState(null, "", window.location.pathname);
  });

  it("keeps a run's address after the record has been read, not only while it is being read", async () => {
    // **THE REGRESSION THE FLAKE WAS POINTING AT (the twenty-eighth list, item 5).** `RunsPage`
    // reports that it has opened the record (`onFocusConsumed`), which clears `runsFocus`; the
    // surface effect's guard required that focus, so the address was rewritten to `#device/runs` as
    // soon as the read finished — a run link survived a reload only if the effect happened to run
    // before the read. The guard is the run now: while the page is the run link's surface, the
    // address stays where it is.
    const link = runLink(workshop.id, "r-1");
    window.history.replaceState(null, "", link);
    await boot();
    fireEvent.change(screen.getByLabelText("Operator token"), { target: { value: "operator-token" } });
    fireEvent.click(screen.getByRole("button", { name: "Sign in" }));

    await screen.findByRole("heading", { name: "Run history", level: 2 }, { timeout: 3000 });
    // The run page has asked for its history (that is the read that consumes the focus the guard
    // used to depend on); whether this fixture answers a record is not the subject.
    await waitFor(() => expect(window.location.hash).toBe(link), { timeout: 4000 });
    // And it holds after the frame that would have rewritten it.
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 50));
    });
    expect(window.location.hash).toBe(link);
    window.history.replaceState(null, "", window.location.pathname);
  });

  it("asks the audit for the console's cap, so a full day is the day", async () => {
    await bootAndSignIn();
    // MAX_LOG_LIMIT in device/console/src/http.rs. A shorter window made "Today" mean "the newest
    // slice"; P2-12 raised the fetch to the cap before measuring what 1000 rows cost.
    expect(mocks.audit).toHaveBeenCalledWith(1000);
  });

  it("keeps the window's rows when the day's own read is refused, and claims no count", async () => {
    // **THE DAY IS A COMPANION FACT (the hundred-and-thirty-first list).** It was read inside the
    // same `Promise.all` without a catch, so a day answer the client refuses (a 200 with no counts)
    // took the WINDOW with it: a thousand readable rows vanished and the page said `this timeline
    // shows only calls that arrive live`. Rows without a count are what the header already draws
    // while a scope is being replaced; no rows because a copy failed is not.
    const midnight = new Date();
    midnight.setHours(0, 0, 0, 0);
    mocks.audit.mockResolvedValue([
      {
        ts_ms: midnight.getTime() + 120_000,
        kind: "mcp",
        device_id: workshop.id,
        token_id: null,
        tool: "files.read",
        detail: null,
        status: 200,
        caller: "client",
        sentence: "Read a file"
      }
    ]);
    mocks.auditDay.mockRejectedValue(new Error("no answer"));
    await bootAndSignIn();
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    // The row the window carried is still the record.
    expect(await screen.findByText("Read a file")).toBeInTheDocument();
    // And the header invents nothing in the day's place.
    expect(screen.queryByText(/^Today \(00:00–now\):/)).toBeNull();
  });

  it("keeps a successfully read window after a failed reread when the day never answered", async () => {
    mocks.audit.mockResolvedValue([
      { ...tokenCall, ts_ms: Date.now(), caller: "client", sentence: "Read the preserved window" }
    ]);
    mocks.auditDay.mockRejectedValue(new Error("the day did not answer"));
    await bootAndSignIn();
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    expect(await screen.findByText("Read the preserved window")).toBeInTheDocument();
    expect(screen.queryByText(/^Today \(00:00–now\):/)).toBeNull();

    // The same scope already has rows. Losing its next read cannot turn that successful window
    // into a live-only record merely because its optional day count has never been available.
    const source = TestEventSource.instances[TestEventSource.instances.length - 1];
    mocks.audit.mockRejectedValue(new Error("the window reread did not answer"));
    act(() => {
      source.emit("snapshot", { lines: [] });
      source.emit("lagged", { dropped: 3 });
    });
    const failure = await screen.findByTitle("the window reread did not answer");
    expect(failure.closest(".notice")).toHaveTextContent("the rows below are the last read");
    expect(screen.queryByText(/this timeline shows only calls that arrive live/)).toBeNull();
    expect(screen.getByText("Read the preserved window")).toBeInTheDocument();
    expect(screen.queryByText(/^Today \(00:00–now\):/)).toBeNull();
    expect(screen.getByText("3 records were dropped while this tab was behind; rereading")).toBeInTheDocument();
  });

  it("moves the day from a stream event without rereading the thousand-line window", async () => {
    // The window holds one row and the day counts it.
    mocks.audit.mockResolvedValue([
      { ...tokenCall, ts_ms: Date.now(), caller: "client", sentence: "The window's row" }
    ]);
    mocks.auditDay.mockResolvedValue({
      day_start_ms: todayStart(), client_calls: 1, failed: 0, console: 0, console_failed: 0,
      poll: 0, poll_failed: 0, unattributed: 0, unattributed_failed: 0
    });
    await bootAndSignIn();
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    expect(await screen.findByText("The window's row")).toBeInTheDocument();
    expect(document.querySelector(".activity-today")).toHaveTextContent("1 client call.");
    const windowReads = mocks.audit.mock.calls.length;
    const dayReads = mocks.auditDay.mock.calls.length;

    // One pushed line: the day's count moves, and the stream - not a timer - is what asked for it.
    mocks.auditDay.mockResolvedValue({
      day_start_ms: todayStart(), client_calls: 2, failed: 0, console: 0, console_failed: 0,
      poll: 0, poll_failed: 0, unattributed: 0, unattributed_failed: 0
    });
    const source = TestEventSource.instances[TestEventSource.instances.length - 1];
    act(() => source.emit("activity", {
      ...tokenCall, ts_ms: Date.now(), caller: "client", sentence: "Pushed live"
    }));
    expect(await screen.findByText("Pushed live")).toBeInTheDocument();
    await waitFor(() => expect(mocks.auditDay.mock.calls.length).toBe(dayReads + 1), { timeout: 3000 });
    // The window was not read again: a poll disguised as an event would show up here.
    expect(mocks.audit.mock.calls.length).toBe(windowReads);
    await waitFor(() =>
      expect(document.querySelector(".activity-today")).toHaveTextContent("2 client calls.")
    );
  });

  it("catches up once after a reconnect, and a later snapshot is not a recovery", async () => {
    mocks.audit.mockResolvedValue([
      { ...tokenCall, ts_ms: Date.now(), caller: "client", sentence: "Before the drop" }
    ]);
    await bootAndSignIn();
    const source = TestEventSource.instances[TestEventSource.instances.length - 1];
    const windowReads = mocks.audit.mock.calls.length;

    // The connection drops; the next snapshot is a re-description of history, so the lines
    // written while it was down are a hole the page rereads once.
    act(() => {
      source.onerror?.(new Event("error"));
      source.emit("snapshot", { lines: [] });
    });
    await waitFor(() => expect(mocks.audit.mock.calls.length).toBe(windowReads + 1));

    // An ordinary snapshot on the open stream is not a recovery and asks for nothing.
    act(() => source.emit("snapshot", { lines: [] }));
    await act(async () => {});
    expect(mocks.audit.mock.calls.length).toBe(windowReads + 1);
  });

  it("forgets the paused window and day when another session signs in to the same App", async () => {
    mocks.audit.mockResolvedValue([
      { ...tokenCall, ts_ms: Date.now(), caller: "client", sentence: "Read the previous session's notes" }
    ]);
    mocks.auditDay.mockResolvedValue({
      day_start_ms: todayStart(), client_calls: 2, failed: 0, console: 0, console_failed: 0,
      poll: 0, poll_failed: 0, unattributed: 0, unattributed_failed: 0
    });
    await bootAndSignIn();
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    expect(await screen.findByText("Read the previous session's notes")).toBeInTheDocument();
    expect(document.querySelector(".activity-today")).toHaveTextContent("Today (00:00–now): 2 client calls.");
    fireEvent.click(screen.getByRole("button", { name: "Pause" }));
    expect(screen.getByRole("button", { name: /^Resume/ })).toBeInTheDocument();

    openAccount();
    fireEvent.click(screen.getByRole("button", { name: "Sign out" }));
    await screen.findByRole("heading", { name: "Sign in to the console" });
    mocks.audit.mockResolvedValue([
      { ...tokenCall, ts_ms: Date.now() + 1, caller: "client", sentence: "Read the current session's notes" }
    ]);
    mocks.auditDay.mockResolvedValue({
      day_start_ms: todayStart(), client_calls: 7, failed: 0, console: 0, console_failed: 0,
      poll: 0, poll_failed: 0, unattributed: 0, unattributed_failed: 0
    });
    fireEvent.change(screen.getByLabelText("Operator token"), { target: { value: "next-operator-token" } });
    fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
    await screen.findByRole("heading", { name: "Overview", level: 1 });
    const source = TestEventSource.instances[TestEventSource.instances.length - 1];
    act(() => source.emit("snapshot", { lines: [] }));
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    await screen.findByRole("heading", { name: "Activity", level: 1 });

    // Reauthenticate the existing component: a new session follows its own record without an
    // operator having to Resume a snapshot retained from the session they explicitly signed out.
    expect(screen.queryByRole("button", { name: /^Resume/ })).toBeNull();
    expect(screen.getByRole("button", { name: "Pause" })).toBeInTheDocument();
    expect(await screen.findByText("Read the current session's notes")).toBeInTheDocument();
    expect(screen.queryByText("Read the previous session's notes")).toBeNull();
    expect(document.querySelector(".activity-today")).toHaveTextContent("Today (00:00–now): 7 client calls.");
    expect(screen.queryByText(/View paused — the stream is still running/)).toBeNull();
  });

  describe("authenticated Activity ownership", () => {
    async function loginAgain() {
      fireEvent.change(screen.getByLabelText("Operator token"), { target: { value: "next-operator-token" } });
      fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
      await screen.findByRole("heading", { name: "Overview", level: 1 });
      fireEvent.click(screen.getByRole("button", { name: "Activity" }));
      await screen.findByRole("heading", { name: "Activity", level: 1 });
    }

    async function replacementForm() {
      act(() => {
        window.history.replaceState(null, "", "#signin");
        window.dispatchEvent(new Event("hashchange"));
      });
      await screen.findByRole("heading", { name: "You are signed in" });
      fireEvent.click(screen.getByText("Use a different token"));
      fireEvent.change(screen.getByLabelText("Operator token"), { target: { value: "replacement-token" } });
    }

    it.each(["while signed out", "after the next session's failed read"])(
      "retires an old audit success that lands %s", async (arrival) => {
        await bootAndSignIn();
        fireEvent.click(screen.getByRole("button", { name: "Activity" }));
        const oldRows = deferred<AuditLine[]>();
        const oldDay = deferred<unknown>();
        const oldSource = deferred<unknown>();
        mocks.audit.mockReturnValueOnce(oldRows.promise);
        mocks.auditDay.mockReturnValueOnce(oldDay.promise);
        mocks.auditSource.mockReturnValueOnce(oldSource.promise);
        const source = TestEventSource.instances[TestEventSource.instances.length - 1];
        act(() => source.emit("lagged", { dropped: 1 }));
        openAccount();
        fireEvent.click(screen.getByRole("button", { name: "Sign out" }));
        await screen.findByRole("heading", { name: "Sign in to the console" });
        const completeOld = async () => {
          await act(async () => {
            oldRows.resolve([{ ...tokenCall, ts_ms: Date.now(), caller: "client", sentence: "Retired session audit row" }]);
            oldDay.resolve({ client_calls: 83, failed: 0, console: 0, console_failed: 0,
              poll: 0, poll_failed: 0, unattributed: 0, unattributed_failed: 0 });
            oldSource.resolve({ file: "retired-session-audit.jsonl", bytes: 512 });
          });
        };
        if (arrival === "while signed out") await completeOld();
        mocks.audit.mockRejectedValue(new Error("current session audit unavailable"));
        mocks.auditDay.mockRejectedValue(new Error("current session day unavailable"));
        mocks.auditSource.mockRejectedValue(new Error("current session source unavailable"));
        await loginAgain();
        await screen.findByTitle("current session audit unavailable");
        if (arrival !== "while signed out") await completeOld();
        expect(screen.queryByText("Retired session audit row")).toBeNull();
        expect(screen.queryByText(/83 client calls/)).toBeNull();
        expect(screen.queryByText(/retired-session-audit\.jsonl/)).toBeNull();
        expect(document.querySelector('[data-interval-kind="day"]')).toBeNull();
        expect(screen.getByText(/this timeline shows only calls that arrive live/)).toBeInTheDocument();
      }
    );

    it("does not let an old audit failure replace the next session's pending read", async () => {
      await bootAndSignIn();
      fireEvent.click(screen.getByRole("button", { name: "Activity" }));
      const oldRows = deferred<AuditLine[]>();
      mocks.audit.mockReturnValueOnce(oldRows.promise);
      const source = TestEventSource.instances[TestEventSource.instances.length - 1];
      act(() => source.emit("lagged", { dropped: 1 }));
      openAccount();
      fireEvent.click(screen.getByRole("button", { name: "Sign out" }));
      const currentRows = deferred<AuditLine[]>();
      mocks.audit.mockReturnValue(currentRows.promise);
      await loginAgain();
      expect(screen.queryByTitle("retired audit failure")).toBeNull();
      await act(async () => oldRows.reject(new Error("retired audit failure")));
      expect(screen.queryByTitle("retired audit failure")).toBeNull();
      await act(async () => currentRows.resolve([]));
      expect(screen.queryByTitle("retired audit failure")).toBeNull();
    });

    it.each(["success", "failure"])("retires an old range %s while the next session reads the same range", async (outcome) => {
      const range = { from: Date.now() - 3_600_000, to: Date.now() };
      const hash = `#activity?from=${range.from}&to=${range.to}`;
      const oldRange = deferred<unknown>();
      mocks.auditRange.mockReturnValueOnce(oldRange.promise);
      await bootAndSignIn();
      act(() => { window.history.replaceState(null, "", hash); window.dispatchEvent(new Event("hashchange")); });
      await waitFor(() => expect(mocks.auditRange).toHaveBeenCalledWith(range, undefined, 1000));
      openAccount();
      fireEvent.click(screen.getByRole("button", { name: "Sign out" }));
      const currentRange = deferred<unknown>();
      mocks.auditRange.mockReturnValue(currentRange.promise);
      await loginAgain();
      act(() => { window.history.replaceState(null, "", hash); window.dispatchEvent(new Event("hashchange")); });
      await waitFor(() => expect(document.querySelector(".audit-loading")).toBeInTheDocument());
      await act(async () => {
        if (outcome === "success") oldRange.resolve({
          lines: [{ ...tokenCall, ts_ms: range.to - 1000, sentence: "Retired range row" }],
          since_ms: range.from, bounded: false, scan_limit: 50_000, at_limit: false
        });
        else oldRange.reject(new Error("retired range failure"));
      });
      expect(screen.queryByText("Retired range row")).toBeNull();
      expect(screen.queryByText("The console could not read this range.")).toBeNull();
      expect(document.querySelector(".audit-loading")).toBeInTheDocument();
      await act(async () => currentRange.resolve({ lines: [], bounded: false, at_limit: false }));
      expect(screen.queryByText("The console could not read this range.")).toBeNull();
    });

    it("drops prior-session live rows before the next session receives any SSE snapshot", async () => {
      await bootAndSignIn();
      fireEvent.click(screen.getByRole("button", { name: "Activity" }));
      const source = TestEventSource.instances[TestEventSource.instances.length - 1];
      act(() => {
        source.emit("snapshot", { lines: [] });
        source.emit("activity", { ...tokenCall, ts_ms: Date.now(), caller: "client", sentence: "Only the retired live feed knew this" });
        source.emit("started", { started: { id: "old-running", tool: "runs.exec", at_ms: Date.now(), device_id: workshop.id }, caller: "client" });
      });
      expect(await screen.findByText("Only the retired live feed knew this")).toBeInTheDocument();
      openAccount();
      fireEvent.click(screen.getByRole("button", { name: "Sign out" }));
      mocks.audit.mockResolvedValue([]);
      await loginAgain();
      // There is deliberately NO snapshot from the replacement connection: B has only its empty audit.
      expect(screen.queryByText("Only the retired live feed knew this")).toBeNull();
      expect(screen.getByText("Opening the live stream.")).toBeInTheDocument();
      expect(source.closed).toBe(true);
    });

    it("retires paused data after an accepted authenticated replacement without logout", async () => {
      mocks.audit.mockResolvedValue([{ ...tokenCall, ts_ms: Date.now(), caller: "client", sentence: "Previous credential frozen row" }]);
      mocks.auditDay.mockResolvedValue({ client_calls: 83, failed: 0, console: 0, console_failed: 0,
        poll: 0, poll_failed: 0, unattributed: 0, unattributed_failed: 0 });
      await bootAndSignIn();
      fireEvent.click(screen.getByRole("button", { name: "Activity" }));
      expect(await screen.findByText("Previous credential frozen row")).toBeInTheDocument();
      fireEvent.click(screen.getByRole("button", { name: "Pause" }));
      const oldSource = TestEventSource.instances[TestEventSource.instances.length - 1];
      await replacementForm();
      mocks.audit.mockResolvedValue([{ ...tokenCall, ts_ms: Date.now() + 1, caller: "client", sentence: "Accepted replacement row" }]);
      mocks.auditDay.mockResolvedValue({ client_calls: 7, failed: 0, console: 0, console_failed: 0,
        poll: 0, poll_failed: 0, unattributed: 0, unattributed_failed: 0 });
      fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
      await screen.findByRole("heading", { name: "Activity", level: 1 });
      expect(screen.queryByRole("button", { name: /^Resume/ })).toBeNull();
      expect(await screen.findByText("Accepted replacement row")).toBeInTheDocument();
      expect(screen.queryByText("Previous credential frozen row")).toBeNull();
      expect(document.querySelector(".activity-today")).toHaveTextContent("Today (00:00–now): 7 client calls.");
      expect(oldSource.closed).toBe(true);
      expect(TestEventSource.instances).toHaveLength(2);
    });

    it("keeps an earlier same-session success after a later read fails", async () => {
      mocks.audit.mockImplementation(async (_limit: number, device?: string) => device === workshop.id
        ? [{ ...tokenCall, ts_ms: Date.now(), sentence: "Initial machine window" }] : []);
      await bootAndSignIn();
      selectDevice("workshop");
      fireEvent.click(screen.getByRole("button", { name: "Activity" }));
      expect(await screen.findByText("Initial machine window")).toBeInTheDocument();
      fireEvent.click(screen.getByRole("tab", { name: "Table" }));
      const older = deferred<AuditLine[]>();
      const later = deferred<AuditLine[]>();
      const reads = mocks.audit.mock.calls.length;
      mocks.audit.mockReturnValueOnce(older.promise).mockReturnValueOnce(later.promise);
      fireEvent.click(within(screen.getByRole("group", { name: "Scope" })).getByRole("button", { name: "All machines" }));
      await waitFor(() => expect(mocks.audit).toHaveBeenCalledTimes(reads + 1));
      const source = TestEventSource.instances[TestEventSource.instances.length - 1];
      act(() => source.emit("lagged", { dropped: 1 }));
      await waitFor(() => expect(mocks.audit).toHaveBeenCalledTimes(reads + 2));
      await act(async () => later.reject(new Error("later same-session failure")));
      await screen.findByTitle("later same-session failure");
      await act(async () => older.resolve([{ ...tokenCall, ts_ms: Date.now(), sentence: "Earlier valid same-session answer" }]));
      expect(await screen.findByText("Earlier valid same-session answer")).toBeInTheDocument();
      expect(screen.queryByTitle("later same-session failure")).toBeNull();
    });

    it("keeps a pause and the live connection through an ordinary authenticated poll", async () => {
      const intervals = vi.spyOn(window, "setInterval");
      mocks.audit.mockResolvedValue([{ ...tokenCall, ts_ms: Date.now(), caller: "client", sentence: "Same-session frozen row" }]);
      await bootAndSignIn();
      fireEvent.click(screen.getByRole("button", { name: "Activity" }));
      expect(await screen.findByText("Same-session frozen row")).toBeInTheDocument();
      fireEvent.click(screen.getByRole("button", { name: "Pause" }));
      const source = TestEventSource.instances[TestEventSource.instances.length - 1];
      const poll = intervals.mock.calls.find(([, delay]) => delay === FLEET_FALLBACK_MS)?.[0];
      expect(typeof poll).toBe("function");
      await act(async () => (poll as () => void)());
      expect(screen.getByRole("button", { name: /^Resume/ })).toBeInTheDocument();
      expect(screen.getByText("Same-session frozen row")).toBeInTheDocument();
      expect(source.closed).toBe(false);
      expect(TestEventSource.instances).toHaveLength(1);
    });

    it("keeps the current pause and live connection when replacement credentials are refused", async () => {
      mocks.audit.mockResolvedValue([{ ...tokenCall, ts_ms: Date.now(), caller: "client", sentence: "Still current frozen row" }]);
      await bootAndSignIn();
      fireEvent.click(screen.getByRole("button", { name: "Activity" }));
      expect(await screen.findByText("Still current frozen row")).toBeInTheDocument();
      fireEvent.click(screen.getByRole("button", { name: "Pause" }));
      const source = TestEventSource.instances[TestEventSource.instances.length - 1];
      await replacementForm();
      mocks.signIn.mockRejectedValueOnce(new HttpError(401, "unauthorized", "that token was refused"));
      fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
      await screen.findByRole("alert");
      fireEvent.click(screen.getByRole("button", { name: "Back to the console" }));
      expect(await screen.findByRole("button", { name: /^Resume/ })).toBeInTheDocument();
      expect(screen.getByText("Still current frozen row")).toBeInTheDocument();
      expect(source.closed).toBe(false);
      expect(TestEventSource.instances).toHaveLength(1);
    });
  });

  it("carries both counts' intervals as data, so a gate can compare numbers", async () => {
    // **THE INTERVALS ARE DATA, NOT ADJECTIVES (the forty-fifth list).** `Today` is a word; the only
    // check a gate can make of it is a regular expression over prose, and three lists in a row ended
    // in a comparison between two intervals because of exactly that. The day's line carries the cut
    // its count began at; the window's count carries the span it counted. Both are Unix milliseconds,
    // and this test reads them the way the browser gate does.
    const midnight = new Date();
    midnight.setHours(0, 0, 0, 0);
    const at = (seconds: number) => midnight.getTime() + seconds * 1_000;
    mocks.audit.mockResolvedValue([
      {
        ts_ms: at(120),
        kind: "mcp",
        device_id: workshop.id,
        token_id: null,
        tool: "files.read",
        detail: null,
        status: 200,
        caller: "client",
        sentence: "Read a file"
      },
      {
        ts_ms: at(180),
        kind: "mcp",
        device_id: workshop.id,
        token_id: null,
        tool: "files.write",
        detail: null,
        status: 200,
        caller: "client",
        sentence: "Wrote a file"
      }
    ]);
    mocks.auditDay.mockResolvedValue({
      day_start_ms: midnight.getTime(),
      client_calls: 2,
      failed: 0,
      console: 0,
      console_failed: 0,
      poll: 0,
      poll_failed: 0,
      unattributed: 0,
      unattributed_failed: 0
    });
    await bootAndSignIn();
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));

    const dayLine = await screen.findByText("Today (00:00–now): 2 client calls.");
    const day = dayLine.closest(".activity-today");
    expect(day?.getAttribute("data-interval-kind")).toBe("day");
    expect(Number(day?.getAttribute("data-interval-from"))).toBe(midnight.getTime());

    const windowCount = document.getElementById("timeline-clients-window");
    expect(windowCount?.getAttribute("data-interval-kind")).toBe("window");
    const from = Number(windowCount?.getAttribute("data-interval-from"));
    const to = Number(windowCount?.getAttribute("data-interval-to"));
    // **THE WINDOW IS A SPAN, AND IT BEGINS AT OR AFTER THE DAY'S CUT** — a fetched window cannot
    // start before the day it is drawn inside, and after this attribute exists that is checkable as
    // arithmetic instead of as a sentence.
    expect(from).toBeGreaterThanOrEqual(midnight.getTime());
    expect(to).toBeGreaterThan(from);
  });

  it("states the day's count in the Activity header, and says whose failures it counted", async () => {
    // Six rows: two client-proven (one by its caller, one only by its token), one console read and
    // one unattributed row, each with a failure beside it. The header leads with the AI's failure;
    // the console's is named apart, because "failed" beside "client calls" must be the client's —
    // the measured header counted all 55 and read as a failure rate for the AI that was 18 rows
    // wrong.
    const midnight = new Date();
    midnight.setHours(0, 0, 0, 0);
    const at = (seconds: number) => midnight.getTime() + seconds * 1_000;
    mocks.audit.mockResolvedValue([
      {
        ts_ms: at(60),
        kind: "mcp",
        device_id: workshop.id,
        token_id: null,
        tool: "files.read",
        detail: null,
        status: 200,
        caller: "client",
        sentence: "Read a file"
      },
      {
        ts_ms: at(50),
        kind: "mcp",
        device_id: workshop.id,
        token_id: tokenId,
        tool: "runs.exec",
        detail: "run r-1 exited 1 in 42 ms",
        status: 424,
        sentence: "Ran a command"
      },
      {
        ts_ms: at(40),
        kind: "mcp",
        device_id: workshop.id,
        token_id: null,
        tool: "terminal.list",
        detail: null,
        status: 200,
        caller: "console",
        sentence: "Listed the terminal sessions"
      },
      {
        ts_ms: at(30),
        kind: "mcp",
        device_id: workshop.id,
        token_id: null,
        tool: "terminal.read",
        detail: "terminal disconnected",
        status: 424,
        caller: "console",
        sentence: "Read the terminal"
      },
      {
        ts_ms: at(20),
        kind: "mcp",
        device_id: workshop.id,
        token_id: null,
        tool: "files.write",
        detail: null,
        status: 200,
        sentence: "Wrote a file"
      },
      {
        ts_ms: at(10),
        kind: "mcp",
        device_id: workshop.id,
        token_id: null,
        tool: "files.move",
        detail: "jsonrpc error -32002",
        status: 200,
        sentence: "Moved a file"
      }
    ]);
    await bootAndSignIn();
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));

    const sentence =
      "Today (00:00–now): 2 client calls, 1 failed — 1 console failure; 2 callers not recorded (1 failed).";
    expect(await screen.findByText(sentence)).toBeInTheDocument();

    // Activity is the audit: every caller is drawn by default, and the hub's console-reads fold is
    // not offered here — its Clients only control is the way to narrow, and only when chosen.
    await waitFor(() => expect(document.querySelectorAll(".timeline-row")).toHaveLength(6));
    expect(screen.queryByRole("button", { name: /^Show console reads ·/ })).toBeNull();
    expect(screen.getByRole("button", { name: "Clients only" })).toHaveAttribute(
      "aria-pressed",
      "false"
    );
    // **THE WINDOW NAMES ITS START AS WELL AS ITS LENGTH (the forty-third list).** The fixtures run
    // from `midnight + 10 s` to `midnight + 60 s`, so the sentence says where the read begins — the
    // fact that reconciles a window's count with the day's when the two disagree.
    expect(
      screen.getByText(/2 client calls in the loaded window · from .+, spanning 50s/)
    ).toBeInTheDocument();

    // The control draws the client subset; the header stays the day's sentence. Its own count says
    // which window it counts, so the page never states a second `client calls` number for the same
    // noun (nineteenth item 5).
    fireEvent.click(screen.getByRole("button", { name: "Clients only" }));
    expect(screen.getByText(sentence)).toBeInTheDocument();
    await waitFor(() => expect(document.querySelectorAll(".timeline-row")).toHaveLength(2));
    expect(screen.getByText("Read a file")).toBeInTheDocument();
    expect(screen.getByText("Ran a command")).toBeInTheDocument();
    expect(screen.queryByText("Listed the terminal sessions")).toBeNull();
    expect(screen.queryByText("Moved a file")).toBeNull();
  });

  it("draws no installer and no verdict block on Activity", async () => {
    // Home owns the installer and the fleet verdict. Activity is the record: a page that grew
    // either would be a second Home, which is the shape the operator asked us to separate.
    await bootAndSignIn();
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    await screen.findByRole("heading", { name: "Activity", level: 1 });
    expect(document.querySelector(".installer")).toBeNull();
    expect(document.querySelector(".home-verdict")).toBeNull();
    expect(document.querySelector(".attention")).toBeNull();
    expect(screen.queryByText(/Download Windows installer/)).toBeNull();
  });

  it("counts the day from the file, not the newest window on the page", async () => {
    // The measured defect: Activity said `Today 269 client calls · 39 failed` while the same local
    // day held 649 calls and 74 failures. The window on the page is 1,000 lines; the day is not.
    const midnight = todayStart();
    const at = (seconds: number) => midnight + seconds * 1_000;
    mocks.audit.mockResolvedValue(
      [1, 2, 3].map((second) => ({
        ts_ms: at(second),
        kind: "mcp",
        device_id: workshop.id,
        token_id: null,
        tool: "files.read",
        detail: null,
        status: 200,
        caller: "client",
        sentence: "Read a file"
      }))
    );
    mocks.auditDay.mockResolvedValue({
      client_calls: 10,
      failed: 1,
      console: 0,
      console_failed: 0,
      poll: 0,
      poll_failed: 0,
      unattributed: 0,
      unattributed_failed: 0
    });
    await bootAndSignIn();
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));

    expect(await screen.findByText("Today (00:00–now): 10 client calls, 1 failed.")).toBeInTheDocument();
    // The window still holds three rows; the header's ten is the day, and the cap sentence (absent
    // here because the window is not cut) remains the only place a window count is named.
    await waitFor(() => expect(document.querySelectorAll(".timeline-row")).toHaveLength(3));
  });

  it("keeps the window's own sentence while the header counts the day", async () => {
    // One page, two scopes: the day at the top, the fetched window below. A window count may stay
    // where the page says it is a window; it may not become the day.
    mocks.audit.mockResolvedValue(measuredActivityWindow());
    mocks.auditDay.mockResolvedValue({
      client_calls: 649,
      failed: 74,
      console: 15,
      console_failed: 2,
      poll: 0,
      poll_failed: 0,
      unattributed: 0,
      unattributed_failed: 0
    });
    await bootAndSignIn();
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));

    expect(
      await screen.findByText("Today (00:00–now): 649 client calls, 74 failed — 2 console failures.")
    ).toBeInTheDocument();
    expect(
      screen.getByText(
        "Showing the newest 949 records of 1000 fetched (34 channel events, 17 repeats not drawn)."
      )
    ).toBeInTheDocument();
  });

  it("says since when the day's file starts after midnight", async () => {
    const midnight = todayStart();
    const since = midnight + (3 * 60 + 12) * 60_000;
    mocks.audit.mockResolvedValue([tokenCall]);
    mocks.auditDay.mockResolvedValue({
      client_calls: 10,
      failed: 1,
      console: 0,
      console_failed: 0,
      poll: 0,
      poll_failed: 0,
      unattributed: 0,
      unattributed_failed: 0,
      since_ms: since
    });
    await bootAndSignIn();
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));

    expect(
      await screen.findByText("Today (00:00–now): 10 client calls, 1 failed · since 03:12.")
    ).toBeInTheDocument();
  });

  it("names the day's poll failures apart, and draws them in the Table", async () => {
    // The measured shape this work started from: three client failures, two console failures and
    // 41 reconnect-window poll failures. The last group is a sleeping machine's retries, not the
    // AI's refusals, so the header names it separately and the Table still draws every row.
    const midnight = new Date();
    midnight.setHours(0, 0, 0, 0);
    const at = (seconds: number) => midnight.getTime() + seconds * 1_000;
    const pollLine = (index: number) => ({
      ts_ms: at(100 + index),
      kind: "poll",
      device_id: workshop.id,
      token_id: null,
      tool: "terminal.read",
      detail: "device reconnecting",
      status: 503,
      caller: "console",
      sentence: "The console's `terminal.read` poll failed"
    });
    mocks.audit.mockResolvedValue([
      ...[1, 2, 3].map((seconds) => ({
        ts_ms: at(seconds),
        kind: "mcp",
        device_id: workshop.id,
        token_id: null,
        tool: "files.read",
        detail: "terminal disconnected",
        status: 424,
        caller: "client",
        sentence: "Read a file"
      })),
      ...[4, 5].map((seconds) => ({
        ts_ms: at(seconds),
        kind: "mcp",
        device_id: workshop.id,
        token_id: null,
        tool: "terminal.list",
        detail: "device reconnecting",
        status: 503,
        caller: "console",
        sentence: "Listed the terminal sessions"
      })),
      ...Array.from({ length: 41 }, (_, index) => pollLine(index))
    ]);
    await bootAndSignIn();
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));

    expect(
      await screen.findByText(
        "Today (00:00–now): 3 client calls, 3 failed — 2 console failures; 41 poll failures."
      )
    ).toBeInTheDocument();

    // The rows are all still there — the poll failures are not erased, only kept out of the count.
    await waitFor(() => expect(document.querySelectorAll(".timeline-row")).toHaveLength(46));

    // The Table opens one poll row's record: its status and its reason are the operator's.
    fireEvent.click(screen.getByRole("tab", { name: "Table" }));
    const pollRows = await screen.findAllByRole("button", {
      name: "Show the record for terminal.read"
    });
    expect(pollRows.length).toBe(41);
    fireEvent.click(pollRows[0]);
    expect(screen.getByText("device reconnecting")).toBeInTheDocument();
    expect(screen.getAllByText("503").length).toBeGreaterThan(0);
  });

  it("follows the fragment when the address bar changes, not only at first render", async () => {
    await bootAndSignIn();
    expect(screen.getByRole("heading", { name: "Overview", level: 1 })).toBeInTheDocument();
    // A Device tab draws its surface only with a machine; the fragment test is about the address,
    // so choose one first and let the link move the tab (audit-40 F7).
    selectDevice("workshop");

    // A hash change is what Back, Forward and a pasted link produce. Nothing fired a click here.
    window.history.replaceState(null, "", "#device/files");
    window.dispatchEvent(new Event("hashchange"));
    expect(await screen.findByRole("heading", { name: "Files", level: 2 })).toBeInTheDocument();

    window.history.replaceState(null, "", "#activity");
    window.dispatchEvent(new Event("hashchange"));
    expect(await screen.findByRole("heading", { name: "Activity", level: 1 })).toBeInTheDocument();

    // A fragment the app cannot read leaves the view alone rather than guessing at it.
    window.history.replaceState(null, "", "#not-a-page");
    window.dispatchEvent(new Event("hashchange"));
    expect(screen.getByRole("heading", { name: "Activity", level: 1 })).toBeInTheDocument();
  });

  it("brings the #updates deep link into view once and never again after a manual tab switch", async () => {
    // The shell tray's "View updates" link names `#updates`: Device → Machine, then the update
    // card in view. The card is drawn from the fleet read, so the scroll has to wait for it; and
    // the request is one-shot, so leaving the tab by hand and coming back must not pull the view
    // again (the operator's own navigation wins over the link they followed earlier).
    mocks.devices.mockResolvedValue([
      { ...workshop, update: { current: workshop.version } },
      attic
    ]);
    const scrollIntoView = vi.fn();
    const original = HTMLElement.prototype.scrollIntoView;
    HTMLElement.prototype.scrollIntoView = scrollIntoView;
    try {
      await bootAndSignIn();
      selectDevice("workshop");

      window.history.replaceState(null, "", "#updates");
      window.dispatchEvent(new Event("hashchange"));
      expect(
        await screen.findByRole("heading", { name: "Machine operations", level: 2 })
      ).toBeInTheDocument();
      await waitFor(() => expect(scrollIntoView).toHaveBeenCalledTimes(1));
      expect(scrollIntoView.mock.contexts[0]).toHaveAttribute("id", "updates");
      // The anchor is a request, not an address: the bar keeps the destination.
      await waitFor(() =>
        expect(window.location.hash).toBe("#device/machine?machine=dev-workshop-0001")
      );

      // Leave the tab by hand, then come back: the deep link was spent, so nothing scrolls again.
      const section = (name: string) =>
        within(screen.getByRole("navigation", { name: "Machine sections" })).getByRole(
          "button",
          { name }
        );
      fireEvent.click(section("Files"));
      expect(await screen.findByRole("heading", { name: "Files", level: 2 })).toBeInTheDocument();
      fireEvent.click(section("Machine"));
      expect(
        await screen.findByRole("heading", { name: "Machine operations", level: 2 })
      ).toBeInTheDocument();
      expect(scrollIntoView).toHaveBeenCalledTimes(1);
    } finally {
      HTMLElement.prototype.scrollIntoView = original;
      window.history.replaceState(null, "", window.location.pathname);
    }
  });

  it("names the current destination in the tab title", async () => {
    await bootAndSignIn();
    // **ONE PAGE, ONE NAME.** The rail said Home while the h1 and the tab title said Machines: three
    // names for one destination, and the operator's page is the fleet's verdict, not a table
    // (audit-45 F4). The title's page part is the h1's own word, and that word is the rail's.
    const heading = screen.getByRole("heading", { level: 1 });
    const railHome = within(screen.getByRole("navigation", { name: "Destinations" })).getByRole(
      "button",
      { name: "Overview" }
    );
    expect(railHome).toHaveAttribute("aria-current", "page");
    // ux-interaction-a11y.md F3: exactly one current-page marker in the rendered shell.
    expect(document.querySelectorAll('[aria-current="page"],[aria-current="true"]')).toHaveLength(1);
    expect(heading.textContent).toBe("Overview");
    await waitFor(() => expect(document.title).toBe("Overview · Summrise console"));
    expect(document.title).toBe(`${heading.textContent} · Summrise console`);

    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    await screen.findByRole("heading", { name: "Activity", level: 1 });
    await waitFor(() => expect(document.title).toBe("Activity · Summrise console"));

    // Device without a machine is the picker, and the tab names it rather than a tab that is not
    // drawn (audit-40 F7).
    fireEvent.click(railDevice());
    await waitFor(() => expect(document.title).toBe("Choose a machine · Summrise console"));

    fireEvent.click(screen.getByRole("button", { name: "Open workshop" }));
    await waitFor(() => expect(document.title).toBe("Terminal · Summrise console"));

    fireEvent.click(screen.getByRole("button", { name: "Tools" }));
    await waitFor(() => expect(document.title).toBe("Tools · Summrise console"));
  });

  it("renders four global destinations and the machine workspace with one h1", async () => {
    const { container } = await bootAndSignIn();

    const rail = screen.getByRole("navigation", { name: "Destinations" });
    const sections = Array.from(container.querySelectorAll<HTMLButtonElement>(".rail-btn"));
    expect(sections.map((section) => section.textContent)).toEqual([
      "Overview",
      "Machines",
      "Activity",
      "Access",
      "Device"
    ]);
    // The two retired destinations are a tab inside Device now, not rail seats of their own.
    expect(within(rail).queryByRole("button", { name: "Capabilities" })).toBeNull();
    expect(within(rail).queryByRole("button", { name: "Plugins" })).toBeNull();
    expect(within(rail).getByRole("button", { name: "Overview" })).toHaveAttribute(
      "aria-current",
      "page"
    );
    expect(screen.getAllByRole("heading", { level: 1 })).toHaveLength(1);
    expect(screen.getByRole("heading", { name: "Overview", level: 1 })).toBeInTheDocument();
    expect(screen.getByLabelText("All machines")).toBeInTheDocument();

    openAccount();
    expect(screen.getByText("0.3.42")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Sign out" })).toBeInTheDocument();
    // No standalone Devices or Connect destination survives the fold: the nav's own items are the
    // three, and Connect is a verb in the account menu, not a rail seat.
    const items = container.querySelectorAll<HTMLButtonElement>(".rail-items .rail-btn");
    expect(Array.from(items).map((item) => item.textContent)).not.toContain("Devices");
    expect(Array.from(items).map((item) => item.textContent)).not.toContain("Connect");
  });

  it("lists the machines and Add a machine in the one header control", async () => {
    await bootAndSignIn();

    fireEvent.click(screen.getByLabelText("All machines"));
    const menu = machineMenu();
    expect(within(menu).getByRole("button", { name: "All machines" })).toBeInTheDocument();
    expect(within(menu).getByRole("button", { name: /workshop/ })).toBeInTheDocument();
    expect(within(menu).getByRole("button", { name: /attic/ })).toBeInTheDocument();
    fireEvent.click(within(menu).getByRole("button", { name: "Add a machine" }));
    await waitFor(() => expect(mocks.enroll).toHaveBeenCalledTimes(1));
  });

  it("keeps the fleet's own Add a machine showing the code it mints", async () => {
    const minted = "c".repeat(64);
    mocks.enroll.mockResolvedValue({
      code: minted,
      expires_at_ms: Date.now() + 15 * 60_000
    });
    await bootAndSignIn();

    // The page's accent button, not the header menu: the fleet's flow is the one the menu reuses.
    fireEvent.click(
      within(screen.getByRole("main")).getByRole("button", { name: "Add a machine" })
    );

    const panel = await screen.findByRole("region", { name: "Enrollment command" });
    expect(panel).toHaveTextContent(minted);
    expect(mocks.enroll).toHaveBeenCalledTimes(1);
  });

  it("lands on the code Add a machine mints when a machine was selected", async () => {
    const minted = "b".repeat(64);
    mocks.enroll.mockResolvedValue({
      code: minted,
      expires_at_ms: Date.now() + 15 * 60_000
    });
    await bootAndSignIn();
    selectDevice("workshop");
    await currentMachine("workshop");

    // The header's own menu, opened on the selected machine.
    fireEvent.click(screen.getByLabelText("Machine: workshop"));
    fireEvent.click(
      within(machineMenu()).getByRole("button", { name: "Add a machine" })
    );

    // The fleet is the destination now, and the code the console answered is on it: the panel
    // that was previously reachable only by choosing All machines afterwards.
    await screen.findByRole("heading", { name: "Overview", level: 1 });
    expect(screen.getByLabelText("All machines")).toBeInTheDocument();
    const panel = screen.getByRole("region", { name: "Enrollment command" });
    expect(panel).toHaveTextContent(minted);
    expect(within(panel).getByRole("button", { name: "Copy command" })).toBeInTheDocument();
    expect(mocks.enroll).toHaveBeenCalledTimes(1);

    // The same action again shows the code already in hand; it does not spend a second one-time
    // code behind the operator's back. Dismiss is the way to ask for a fresh one.
    fireEvent.click(screen.getByLabelText("All machines"));
    fireEvent.click(
      within(machineMenu()).getByRole("button", { name: "Add a machine" })
    );
    await act(async () => {});
    expect(mocks.enroll).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("region", { name: "Enrollment command" })).toHaveTextContent(minted);
  });

  it("opens a tool's sheet from a capabilities deep link, inside the Tools tab", async () => {
    window.history.replaceState(null, "", "#capabilities/files.read");
    // A device-specific catalogue needs a machine; the selection survives a reload.
    localStorage.setItem("summrise.selected.device", workshop.id);
    mocks.tools.mockResolvedValue([filesTool]);
    await boot();
    fireEvent.change(screen.getByLabelText("Operator token"), { target: { value: "operator-token" } });
    fireEvent.click(screen.getByRole("button", { name: "Sign in" }));

    expect(await screen.findByRole("heading", { name: "Tools", level: 2 })).toBeInTheDocument();
    expect(await screen.findByRole("dialog", { name: "files.read" })).toBeInTheDocument();
    // The old fragment keeps working, and the address bar is rewritten as the tab's own link.
    await waitFor(() =>
      expect(window.location.hash).toBe("#device/tools/files.read?machine=dev-workshop-0001")
    );
    window.history.replaceState(null, "", window.location.pathname);
  });

  it("opens a tool's sheet when the fragment changes after sign-in", async () => {
    mocks.tools.mockResolvedValue([filesTool]);
    await bootAndSignIn();
    // A catalogue belongs to a machine, so pick one the way a person does.
    fireEvent.click(screen.getAllByRole("button", { name: /workshop/ })[0]);
    await currentMachine("workshop");

    // The late path: no reload, no click — the fragment changes on a page that is already mounted.
    window.history.replaceState(null, "", "#capabilities/files.read");
    window.dispatchEvent(new Event("hashchange"));

    expect(await screen.findByRole("heading", { name: "Tools", level: 2 })).toBeInTheDocument();
    expect(await screen.findByRole("dialog", { name: "files.read" })).toBeInTheDocument();
    await waitFor(() =>
      expect(window.location.hash).toBe("#device/tools/files.read?machine=dev-workshop-0001")
    );
    window.history.replaceState(null, "", window.location.pathname);
  });

  it("opens the connect dialog from a terminal deep link and applies a later one-shot", async () => {
    window.history.replaceState(null, "", "#device/terminal/new=ssh");
    // A terminal surface needs a machine; the selection survives a reload.
    localStorage.setItem("summrise.selected.device", workshop.id);
    await boot();
    fireEvent.change(screen.getByLabelText("Operator token"), { target: { value: "operator-token" } });
    fireEvent.click(screen.getByRole("button", { name: "Sign in" }));

    expect(await screen.findByRole("heading", { name: "Device", level: 1 })).toBeInTheDocument();
    await waitFor(() => expect(connectKind()).toBe("ssh"));

    // **THE REQUEST IS STATE, NOT THE ADDRESS.** The writer canonicalises the one-shot, so the next
    // click is a NEW fragment rather than the one already in the bar; only then can a repeated tray
    // click reach the dialog again.
    await waitFor(() =>
      expect(window.location.hash).toBe("#device/terminal?machine=dev-workshop-0001")
    );
    window.history.replaceState(null, "", "#device/terminal/new=local");
    window.dispatchEvent(new Event("hashchange"));
    await waitFor(() => expect(connectKind()).toBe("pty"));
    window.history.replaceState(null, "", window.location.pathname);
  });

  it("says so when the URL names a tool the machine does not have", async () => {
    window.history.replaceState(null, "", "#capabilities/not-a-tool");
    localStorage.setItem("summrise.selected.device", workshop.id);
    mocks.tools.mockResolvedValue([filesTool]);
    await boot();
    fireEvent.change(screen.getByLabelText("Operator token"), { target: { value: "operator-token" } });
    fireEvent.click(screen.getByRole("button", { name: "Sign in" }));

    expect(await screen.findByRole("heading", { name: "Tools", level: 2 })).toBeInTheDocument();
    // The link is stale: the machine has no such tool. Silence would read as "the console ignored
    // me", so the page says which fact it is.
    expect(await screen.findByText("That tool is not on this machine.")).toBeInTheDocument();
    await waitFor(() =>
      expect(window.location.hash).toBe("#device/tools/not-a-tool?machine=dev-workshop-0001")
    );
    window.history.replaceState(null, "", window.location.pathname);
  });

  it("scopes Activity to the chosen machine", async () => {
    mocks.audit.mockResolvedValue([
      {
        ts_ms: Date.now(),
        kind: "tool",
        device_id: workshop.id,
        token_id: null,
        tool: "terminal.create",
        detail: null,
        status: 200
      }
    ]);
    await bootAndSignIn();
    selectDevice("workshop");
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    // Activity opens on the timeline; the machine scope is the table's, one tab away.
    fireEvent.click(screen.getByRole("tab", { name: "Table" }));

    const machine = await screen.findByRole("button", { name: "This machine" });
    expect(machine).toBeEnabled();
    expect(machine).toHaveAttribute("aria-pressed", "true");
    // The header's machine menu also carries an All machines item; the Activity scope is the one
    // with a pressed state.
    const all = screen
      .getAllByRole("button", { name: "All machines" })
      .find((button) => button.hasAttribute("aria-pressed"));
    expect(all).toHaveAttribute("aria-pressed", "false");

    // The timeline cannot draw the table's scope toggle; the chip for the chosen machine is what
    // carries the same filter back to it.
    fireEvent.click(screen.getByRole("tab", { name: "Timeline" }));
    const chips = screen.getByRole("group", { name: "Filter by machine" });
    expect(within(chips).getByRole("button", { name: "workshop" })).toHaveAttribute(
      "aria-pressed",
      "true"
    );
  });

  it("links each Activity view tab to the panel it switches", async () => {
    await bootAndSignIn();
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    const timeline = await screen.findByRole("tab", { name: "Timeline" });
    const table = screen.getByRole("tab", { name: "Table" });
    expect(timeline).toHaveAttribute("aria-controls", "activity-panel-stream");
    expect(table).toHaveAttribute("aria-controls", "activity-panel-table");

    const panel = screen.getByRole("tabpanel", { name: "Timeline" });
    expect(panel).toHaveAttribute("id", "activity-panel-stream");
    expect(panel).toHaveAttribute("aria-labelledby", timeline.id);

    fireEvent.click(table);
    const tablePanel = screen.getByRole("tabpanel", { name: "Table" });
    expect(tablePanel).toHaveAttribute("id", "activity-panel-table");
    expect(tablePanel).toHaveAttribute("aria-labelledby", table.id);
  });

  it("draws a call only the machine's journal holds, in the Timeline and not the Table", async () => {
    // The console proxied nothing: the call was made straight to the machine's own endpoint, so its
    // only record is the machine's journal. Before this round the page drew it from the live relay
    // while the tab was open, and after a reload it existed nowhere the page could reach.
    const journaled =
      Date.now() - 60_000 > 0 ? new Date(Date.now() - 60_000).toISOString() : new Date().toISOString();
    mocks.audit.mockResolvedValue([]);
    mocks.journalRead.mockResolvedValue({
      device: workshop.id,
      journal: true,
      oldest_seq: 5,
      last_seq: 5,
      rows: [
        {
          seq: 5,
          ts: journaled,
          type: "call.finished",
          trace: "machine-only-1",
          tool: "screen.capture",
          ok: true,
          door: "panel",
          payload_bytes: 12
        }
      ],
      more: false,
      read_at_ms: Date.now(),
      unknown: false
    });

    await bootAndSignIn();
    selectDevice("workshop");
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    await screen.findByRole("heading", { name: "Activity", level: 1 });
    // The Timeline is Activity's default view, and the call is drawn with its door.
    expect(await screen.findByText("screen.capture ran on workshop")).toBeInTheDocument();
    expect(await screen.findByText("arrived through the machine's panel")).toBeInTheDocument();
    expect(document.querySelector(".timeline-machine-read")).toHaveTextContent(
      "1 of these calls is on the machine's record, not this console's."
    );

    // The table is this console's audit: it exports rows the file holds, and this call is not one.
    fireEvent.click(screen.getByRole("tab", { name: "Table" }));
    await waitFor(() => expect(screen.queryByText("screen.capture ran on workshop")).toBeNull());
  });

  it("pages the machine's window from the footer, and draws the older call", async () => {
    const now = Date.now();
    mocks.audit.mockResolvedValue([]);
    mocks.journalRead.mockImplementation(async (_device: string, options: { before?: number } = {}) =>
      options.before === undefined
        ? {
            device: workshop.id,
            journal: true,
            oldest_seq: 200,
            last_seq: 200,
            rows: [
              {
                seq: 200,
                ts: new Date(now - 60_000).toISOString(),
                type: "call.finished",
                trace: "newest",
                tool: "files.read",
                ok: true,
                door: "panel",
                payload_bytes: 1
              }
            ],
            more: true,
            read_at_ms: now,
            unknown: false
          }
        : {
            device: workshop.id,
            journal: true,
            oldest_seq: 199,
            last_seq: 199,
            rows: [
              {
                seq: 199,
                ts: new Date(now - 120_000).toISOString(),
                type: "call.finished",
                trace: "older",
                tool: "terminal.read",
                ok: true,
                door: "mesh",
                payload_bytes: 2
              }
            ],
            more: false,
            read_at_ms: now,
            unknown: false
          }
    );

    await bootAndSignIn();
    selectDevice("workshop");
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    await screen.findByRole("heading", { name: "Activity", level: 1 });
    expect(await screen.findByText("files.read ran on workshop")).toBeInTheDocument();

    fireEvent.click(
      await screen.findByRole("button", { name: "Read older rows from the machine" })
    );
    expect(await screen.findByText("terminal.read ran on workshop")).toBeInTheDocument();
    expect(mocks.journalRead).toHaveBeenLastCalledWith(workshop.id, { before: 200, limit: 200 });
    expect(document.querySelector(".timeline-machine-end")).toHaveTextContent(
      "The machine's journal has no rows older than this."
    );
  });

  it("draws every online machine's own record in the fleet window, and says what it read", async () => {
    const now = Date.now();
    mocks.audit.mockResolvedValue([]);
    mocks.journalRead.mockImplementation(async (device: string) => ({
      device,
      journal: true,
      oldest_seq: 5,
      last_seq: 5,
      rows: [
        {
          seq: 5,
          ts: new Date(now - 60_000).toISOString(),
          type: "call.finished",
          trace: `machine-${device}`,
          tool: device === workshop.id ? "screen.capture" : "memory.write",
          ok: true,
          door: "loopback",
          payload_bytes: 3
        }
      ],
      more: false,
      read_at_ms: now,
      unknown: false
    }));
    mocks.journalDay.mockImplementation(async (device: string, from: number, to: number) => ({
      device,
      journal: true,
      day_start_ms: from,
      day_end_ms: to,
      oldest_seq: 5,
      last_seq: 5,
      scanned: 2,
      more: false,
      calls: {
        console: { calls: 0, failed: 0 },
        panel: { calls: 0, failed: 0 },
        mesh: { calls: 0, failed: 0 },
        loopback: { calls: device === workshop.id ? 2 : 1, failed: 0 },
        unknown: { calls: 0, failed: 0 }
      },
      read_at_ms: now,
      unknown: false
    }));

    await bootAndSignIn();
    // Home's fleet table never draws the fleet's record, so the fan-out has not asked yet: the reads
    // are Activity's, not the console's at large.
    expect(mocks.journalRead).not.toHaveBeenCalled();
    // No machine chosen: Activity is the fleet's window, and the page fans out to both machines.
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    await screen.findByRole("heading", { name: "Activity", level: 1 });

    expect(await screen.findByText("screen.capture ran on workshop")).toBeInTheDocument();
    expect(await screen.findByText("memory.write ran on attic")).toBeInTheDocument();
    expect(mocks.journalRead).toHaveBeenCalledWith(workshop.id, { limit: 200 });
    expect(mocks.journalRead).toHaveBeenCalledWith(attic.id, { limit: 200 });
    await waitFor(() =>
      expect(document.querySelector(".timeline-machine-read")).toHaveTextContent(
        "2 of these calls are on the machines' records, not this console's."
      )
    );
    // The day sentence adds both machines' direct calls and keeps the plural.
    await waitFor(() =>
      expect(document.querySelector(".activity-today")).toHaveTextContent(
        "Today (00:00–now): 3 client calls — 3 straight to the machines."
      )
    );
  });

  it("counts a machine's loopback call as a client's under Clients only, and its panel call is not", async () => {
    const now = Date.now();
    mocks.audit.mockResolvedValue([]);
    mocks.journalRead.mockImplementation(async (device: string) => ({
      device,
      journal: true,
      oldest_seq: 9,
      last_seq: 9,
      rows: [
        {
          seq: 9,
          ts: new Date(now - 60_000).toISOString(),
          type: "call.finished",
          trace: "direct-1",
          tool: "host.facts",
          ok: true,
          door: "loopback",
          payload_bytes: 1
        },
        {
          seq: 10,
          ts: new Date(now - 30_000).toISOString(),
          type: "call.finished",
          trace: "panel-1",
          tool: "screen.capture",
          ok: true,
          door: "panel",
          payload_bytes: 1
        }
      ],
      more: false,
      read_at_ms: now,
      unknown: false
    }));

    await bootAndSignIn();
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    await screen.findByRole("heading", { name: "Activity", level: 1 });
    // Both machines answer the same rows, at the same instants, so this is also the case where a
    // row key without the machine would draw one row twice.
    expect(await screen.findByText("screen.capture ran on workshop")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Clients only" }));
    // A loopback door is a token-authenticated call that never reached this console; the panel is
    // the machine's own desktop, not the AI's client.
    await waitFor(() =>
      expect(screen.queryAllByText("screen.capture ran on workshop")).toEqual([])
    );
    expect(screen.getAllByText("host.facts ran on workshop").length).toBeGreaterThan(0);
    expect(screen.getAllByText("host.facts ran on attic").length).toBeGreaterThan(0);
  });

  it("names a machine whose record the fleet could not read, and does not count it as zero", async () => {
    const now = Date.now();
    mocks.audit.mockResolvedValue([]);
    mocks.journalDay.mockImplementation(async (device: string, from: number, to: number) => {
      if (device === attic.id) throw new HttpError(503, "device_offline");
      return {
        device,
        journal: true,
        day_start_ms: from,
        day_end_ms: to,
        oldest_seq: 5,
        last_seq: 5,
        scanned: 2,
        more: false,
        calls: {
          console: { calls: 0, failed: 0 },
          panel: { calls: 0, failed: 0 },
          mesh: { calls: 0, failed: 0 },
          loopback: { calls: 2, failed: 1 },
          unknown: { calls: 0, failed: 0 }
        },
        read_at_ms: now,
        unknown: false
      };
    });
    mocks.journalRead.mockImplementation(async (device: string) => {
      if (device === attic.id) throw new HttpError(503, "device_offline");
      return {
        device,
        journal: true,
        oldest_seq: 1,
        last_seq: 1,
        rows: [],
        more: false,
        read_at_ms: now,
        unknown: false
      };
    });

    await bootAndSignIn();
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    await screen.findByRole("heading", { name: "Activity", level: 1 });

    // One machine answered two direct calls; the other could not be asked, so the number is a floor
    // and the footer says whose record is missing and why.
    await waitFor(() =>
      expect(document.querySelector(".activity-today")).toHaveTextContent(
        "Today (00:00–now): 2 client calls, 1 failed — at least 2 straight to the machines (1 failed)."
      )
    );
    await waitFor(() =>
      expect(document.querySelector(".activity-direct")).toHaveTextContent(
        "The direct calls of 1 machine were not counted: attic (did not answer)."
      )
    );
    await waitFor(() =>
      expect(document.querySelector(".timeline-machine-read")).toHaveTextContent(
        "The journal of 1 machine was not read: attic (did not answer)."
      )
    );
  });

  it("counts the machine's own day into the day sentence, and names its share", async () => {
    pinDayClock();
    const now = Date.now();
    mocks.audit.mockResolvedValue([
      {
        ...tokenCall,
        ts_ms: now - 60_000,
        tool: "files.read",
        caller: "client",
        sentence: "files.read ran on workshop"
      }
    ]);
    mocks.journalDay.mockResolvedValue({
      device: workshop.id,
      journal: true,
      day_start_ms: now - 3_600_000,
      day_end_ms: now + 3_600_000,
      oldest_seq: 30,
      oldest_ts: new Date(now - 3_600_000).toISOString(),
      last_seq: 30,
      scanned: 4,
      more: false,
      calls: {
        console: { calls: 0, failed: 0 },
        panel: { calls: 1, failed: 0 },
        mesh: { calls: 0, failed: 0 },
        loopback: { calls: 2, failed: 1 },
        unknown: { calls: 0, failed: 0 }
      },
      read_at_ms: now,
      unknown: false
    });

    await bootAndSignIn();
    selectDevice("workshop");
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    await screen.findByRole("heading", { name: "Activity", level: 1 });

    // The console's one call, the machine's two direct ones (one failed), and the console's zero
    // failures: the sentence is the machine's day, the clause says which share it never proxied.
    await waitFor(() =>
      expect(document.querySelector(".activity-today")).toHaveTextContent(
        "Today (00:00–now): 3 client calls, 1 failed — 2 straight to this machine (1 failed)."
      )
    );
    // The day's own number and the machine's day are one sentence, not two numbers.
    expect(document.querySelector(".activity-direct")).toBeNull();
  });

  it("says the machine's day was not counted instead of counting it as zero", async () => {
    pinDayClock();
    mocks.audit.mockResolvedValue([
      { ...tokenCall, ts_ms: Date.now() - 60_000, caller: "client", tool: "files.read", sentence: "files.read ran on workshop" }
    ]);
    mocks.journalDay.mockRejectedValue(new HttpError(503, "device_offline"));

    await bootAndSignIn();
    selectDevice("workshop");
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    await screen.findByRole("heading", { name: "Activity", level: 1 });

    await waitFor(() =>
      expect(document.querySelector(".activity-today")).toHaveTextContent("Today (00:00–now): 1 client call.")
    );
    await waitFor(() =>
      expect(document.querySelector(".activity-direct")).toHaveTextContent(
        "The machine's direct calls were not counted: the machine is not connected."
      )
    );

    // The header still counts today when the rows show a range: the sentence is the day's, so its
    // warning about the machine's share is not tied to the rows' window.
    fireEvent.click(screen.getByRole("tab", { name: "Table" }));
    fireEvent.change(screen.getByLabelText("When"), { target: { value: "hour" } });
    await waitFor(() =>
      expect(document.querySelector(".activity-direct")).toHaveTextContent(
        "The machine's direct calls were not counted: the machine is not connected."
      )
    );
  });

  it("does not count a paused page's new scope into the frozen day", async () => {
    pinDayClock();
    const now = Date.now();
    mocks.audit.mockResolvedValue([
      { ...tokenCall, ts_ms: now - 60_000, caller: "client", tool: "files.read", sentence: "files.read ran on workshop" }
    ]);
    mocks.journalDay.mockImplementation(async (device: string, from: number, to: number) => ({
      device,
      journal: true,
      day_start_ms: from,
      day_end_ms: to,
      oldest_seq: 5,
      oldest_ts: new Date(now - 3_600_000).toISOString(),
      last_seq: 5,
      scanned: 2,
      more: false,
      calls: {
        console: { calls: 0, failed: 0 },
        panel: { calls: 0, failed: 0 },
        mesh: { calls: 0, failed: 0 },
        loopback: { calls: device === workshop.id ? 1 : 9, failed: 0 },
        unknown: { calls: 0, failed: 0 }
      },
      read_at_ms: now,
      unknown: false
    }));

    await bootAndSignIn();
    selectDevice("workshop");
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    await screen.findByRole("heading", { name: "Activity", level: 1 });
    await waitFor(() =>
      expect(document.querySelector(".activity-today")).toHaveTextContent(
        "Today (00:00–now): 2 client calls — 1 straight to this machine."
      )
    );

    fireEvent.click(screen.getByRole("button", { name: "Pause" }));
    // The header describes the frozen workshop day; attic's nine direct calls are not merged in.
    selectDevice("attic");
    await waitFor(() =>
      expect(document.querySelector(".activity-today")).toHaveTextContent(
        "Today (00:00–now): 2 client calls — 1 straight to this machine."
      )
    );
    expect(screen.queryByText(/9 straight to this machine/)).toBeNull();
  });

  it("reads the scope's machine window and widens to the fleet in one request", async () => {
    await bootAndSignIn();
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    await screen.findByRole("heading", { name: "Activity", level: 1 });

    // Select the header's machine from Activity itself. The hub is not mounted here, so the read
    // that names it can only be the Activity page's own window.
    fireEvent.click(screen.getByLabelText("All machines"));
    const menu = machineMenu();
    fireEvent.click(within(menu).getByRole("button", { name: /workshop/ }));
    await waitFor(() => expect(mocks.audit).toHaveBeenLastCalledWith(1000, workshop.id));

    fireEvent.click(screen.getByRole("tab", { name: "Table" }));
    const scope = screen.getByRole("group", { name: "Scope" });
    const readsBefore = mocks.audit.mock.calls.length;
    fireEvent.click(within(scope).getByRole("button", { name: "All machines" }));
    await waitFor(() => expect(mocks.audit).toHaveBeenCalledTimes(readsBefore + 1));
    // One request for the switch: the fleet read, not the machine read plus a fleet read.
    expect(mocks.audit).toHaveBeenLastCalledWith(1000);
  });

  it("names the machine whose window was cut, and the fleet when the window is the fleet's", async () => {
    // More than the page's 1000-line cap, so the shown window is cut and must say so.
    const window = Array.from({ length: 1001 }, (_, index) => ({
      ...tokenCall,
      ts_ms: Date.now() - index * 1000,
      tool: `tool.${index}`,
      sentence: `Call ${index}`
    }));
    mocks.audit.mockResolvedValue(window);
    await bootAndSignIn();
    selectDevice("workshop");
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));

    expect(
      await screen.findByText(
        "Showing the newest 1000 records from workshop; older ones are not on this page."
      )
    ).toBeInTheDocument();

    // The table reads the same fact: its notice names the same window.
    fireEvent.click(screen.getByRole("tab", { name: "Table" }));
    expect(
      screen.getByText(
        "Showing the newest 1000 records from workshop; older ones are not on this page."
      )
    ).toBeInTheDocument();

    const scope = screen.getByRole("group", { name: "Scope" });
    fireEvent.click(within(scope).getByRole("button", { name: "All machines" }));
    expect(
      await screen.findByText(
        "Showing the newest 1000 records; older ones are not on this page."
      )
    ).toBeInTheDocument();
    expect(screen.queryByText(/from workshop/)).toBeNull();
  }, 20_000);

  it("says the window's limit at exactly 1000 lines, and not at 999", async () => {
    // The live read returned exactly the requested window. `capped` is false because the page
    // dropped nothing; the sentence still has to name the limit, in both views.
    const full = Array.from({ length: 1000 }, (_, index) => ({
      ...tokenCall,
      ts_ms: Date.now() - index * 1000,
      tool: `tool.${index}`,
      sentence: `Call ${index}`
    }));
    mocks.audit.mockResolvedValue(full);
    await bootAndSignIn();
    selectDevice("workshop");
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));



    expect(
      await screen.findByText("Showing the newest 1000 records — the window's limit.")
    ).toBeInTheDocument();
    fireEvent.click(screen.getByRole("tab", { name: "Table" }));
    expect(
      screen.getByText("Showing the newest 1000 records — the window's limit.")
    ).toBeInTheDocument();

    // One line fewer is not the limit: the same page must not keep claiming it. The scope change
    // is the page's next read — there is no manual control repeating the poll (C10).
    mocks.audit.mockResolvedValue(full.slice(0, 999));
    fireEvent.click(
      within(screen.getByRole("group", { name: "Scope" })).getByRole("button", {
        name: "All machines"
      })
    );
    await waitFor(() =>
      expect(
        screen.queryByText("Showing the newest 1000 records — the window's limit.")
      ).toBeNull()
    );
  }, 20_000);

  it("names what Activity drew from the fetched window, and what each view withheld", async () => {
    // 1000 fetched: 34 channel boundaries and 17 repeated keys. The timeline drops both and draws
    // 949; the table is the audit and draws the boundaries too, so it holds 983.
    mocks.audit.mockResolvedValue(measuredActivityWindow());
    await bootAndSignIn();
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));

    expect(
      await screen.findByText(
        "Showing the newest 949 records of 1000 fetched (34 channel events, 17 repeats not drawn)."
      )
    ).toBeInTheDocument();

    fireEvent.click(screen.getByRole("tab", { name: "Table" }));
    expect(
      screen.getByText(
        "Showing the newest 983 records of 1000 fetched (17 repeats not drawn)."
      )
    ).toBeInTheDocument();
  }, 20_000);

  it("keeps a paused page's window numbers frozen until it resumes", async () => {
    mocks.audit.mockResolvedValue(measuredActivityWindow());
    await bootAndSignIn();
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    expect(
      await screen.findByText(
        "Showing the newest 949 records of 1000 fetched (34 channel events, 17 repeats not drawn)."
      )
    ).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Pause" }));
    const source = TestEventSource.instances[TestEventSource.instances.length - 1];
    expect(source).toBeDefined();
    act(() => {
      source.emit("activity", {
        ts_ms: Date.now() + 5_000,
        kind: "mcp",
        status: 200,
        ok: true,
        sentence: "Read `notes.txt` after the pause",
        tool: "files.read",
        device_id: workshop.id,
        caller: "client"
      });
    });
    await screen.findByRole("button", { name: /^Resume/ });

    // The frozen list is still the window it froze: four numbers, not the live one's five.
    expect(
      screen.getByText(
        "Showing the newest 949 records of 1000 fetched (34 channel events, 17 repeats not drawn)."
      )
    ).toBeInTheDocument();
    expect(screen.queryByText(/950 records of 1001 fetched/)).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: /^Resume/ }));
    // The live line joins the merge: 1001 fetched, 34 boundaries, 17 repeats, 950 drawn.
    expect(
      await screen.findByText(
        "Showing the newest 950 records of 1001 fetched (34 channel events, 17 repeats not drawn)."
      )
    ).toBeInTheDocument();
    // Two full windows (949 rows, then 950) in jsdom: the default five seconds cannot hold both,
    // and the full parallel suite has put this pair over 20 s while sibling builds share the box.
  }, 40_000);

  it("reads a chip's own window instead of filtering another machine's, and says it is reading", async () => {
    const atticLine = {
      ...tokenCall,
      ts_ms: Date.now() - 2_000,
      device_id: attic.id,
      token_id: null,
      tool: "files.list",
      sentence: "Listed the attic"
    };
    const workshopLine = {
      ...tokenCall,
      ts_ms: Date.now(),
      tool: "files.read",
      sentence: "Read the workshop's notes"
    };
    // The fleet window names only the attic; the chosen machine's window holds its own line. The
    // workshop row's appearance therefore proves the machine read landed. The attic still has a
    // chip: a chip is a scope, not only a filter over the lines in hand.
    mocks.audit.mockImplementation(async (_limit: number, device?: string) =>
      device === workshop.id ? [workshopLine] : [atticLine]
    );
    await bootAndSignIn();
    selectDevice("workshop");
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    expect(await screen.findByText("Read the workshop's notes")).toBeInTheDocument();

    const answer = deferred<unknown[]>();
    mocks.audit.mockReturnValueOnce(answer.promise);
    const chips = screen.getByRole("group", { name: "Filter by machine" });
    const readsBefore = mocks.audit.mock.calls.length;
    fireEvent.click(within(chips).getByRole("button", { name: "attic" }));

    // The chip is a scope: it asks the console for the attic's window rather than filtering the
    // workshop's window in the page.
    await waitFor(() => expect(mocks.audit).toHaveBeenCalledTimes(readsBefore + 1));
    expect(mocks.audit).toHaveBeenLastCalledWith(1000, attic.id);
    // Meanwhile the rows in hand belong to the workshop; drawing them under the attic chip would be
    // an answer from the wrong window.
    expect(screen.getByLabelText("Reading attic's window…")).toBeInTheDocument();
    expect(screen.queryByText("Read the workshop's notes")).toBeNull();

    await act(async () => {
      answer.resolve([{ ...atticLine, ts_ms: Date.now() }]);
    });
    expect(await screen.findByText("Listed the attic")).toBeInTheDocument();
    expect(screen.queryByLabelText("Reading attic's window…")).toBeNull();
  }, 20_000);

  it("reads the machine's window for the page and after a dropped frame", async () => {
    mocks.audit.mockResolvedValue([
      { ...tokenCall, ts_ms: Date.now(), sentence: "A call on the chosen machine" }
    ]);
    await bootAndSignIn();
    selectDevice("workshop");
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    await screen.findByRole("heading", { name: "Activity", level: 1 });

    // Selecting the machine is the page's own read: the same reader the five-second poll and the
    // stream's catch-up use, with the scope's device. No control reissues it (C10).
    await waitFor(() => expect(mocks.audit).toHaveBeenLastCalledWith(1000, workshop.id));

    const source = TestEventSource.instances[TestEventSource.instances.length - 1];
    act(() => {
      source.emit("snapshot", { lines: [] });
    });

    // The lag reread goes through the same decision: the hole is in this machine's window.
    const beforeLag = mocks.audit.mock.calls.length;
    act(() => {
      source.emit("lagged", { dropped: 2 });
    });
    await waitFor(() => expect(mocks.audit).toHaveBeenCalledTimes(beforeLag + 1));
    expect(mocks.audit).toHaveBeenLastCalledWith(1000, workshop.id);
  });

  it("gives the timeline chips and a search, and keeps the six filters on the table", async () => {
    mocks.tokens.mockResolvedValue([laptop]);
    mocks.audit.mockResolvedValue([
      { ...tokenCall, ts_ms: Date.now(), sentence: "Read the workshop's notes" },
      {
        ...tokenCall,
        ts_ms: Date.now() - 1_000,
        device_id: attic.id,
        token_id: null,
        tool: "files.list",
        sentence: "Listed the attic"
      }
    ]);
    await bootAndSignIn();
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    await screen.findByRole("heading", { name: "Activity", level: 1 });

    // The timeline: one search and one chip per machine in the lines, All machines included.
    expect(screen.getByRole("searchbox", { name: "Search activity" })).toBeInTheDocument();
    const chips = screen.getByRole("group", { name: "Filter by machine" });
    expect(within(chips).getByRole("button", { name: "workshop" })).toBeInTheDocument();
    expect(within(chips).getByRole("button", { name: "attic" })).toBeInTheDocument();
    expect(within(chips).getByRole("button", { name: "All machines" })).toBeInTheDocument();

    // The table's own controls are not on this view.
    expect(screen.queryByRole("group", { name: "Scope" })).toBeNull();
    expect(screen.queryByLabelText("When")).toBeNull();
    expect(screen.queryByLabelText("Machine")).toBeNull();
    expect(screen.queryByLabelText("Token")).toBeNull();
    expect(screen.queryByLabelText("Status")).toBeNull();

    // The table still has all six.
    fireEvent.click(screen.getByRole("tab", { name: "Table" }));
    expect(screen.getByRole("group", { name: "Scope" })).toBeInTheDocument();
    expect(screen.getByLabelText("When")).toBeInTheDocument();
    expect(screen.getByLabelText("Machine")).toBeInTheDocument();
    expect(screen.getByLabelText("Token")).toBeInTheDocument();
    expect(screen.getByLabelText("What happened")).toBeInTheDocument();
    expect(screen.getByLabelText("Status")).toBeInTheDocument();
  });

  it("asks the console for a preset range and names the range it drew", async () => {
    mocks.audit.mockResolvedValue([{ ...tokenCall, ts_ms: Date.now() }]);
    mocks.auditRange.mockResolvedValue({
      lines: [{ ...tokenCall, ts_ms: Date.now() - 1_000, tool: "files.read" }],
      lines_read: 2
    });
    await bootAndSignIn();
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    await screen.findByRole("heading", { name: "Activity", level: 1 });
    fireEvent.click(screen.getByRole("tab", { name: "Table" }));

    fireEvent.change(screen.getByLabelText("When"), { target: { value: "hour" } });

    // The preset is a request, not a local filter: one `/audit?from=&to=` with the page's window.
    await waitFor(() => expect(mocks.auditRange).toHaveBeenCalledTimes(1));
    const [range, device, limit] = mocks.auditRange.mock.calls[0] as [
      { from: number; to: number },
      string | undefined,
      number
    ];
    expect(range.to - range.from).toBe(60 * 60_000);
    expect(device).toBeUndefined();
    expect(limit).toBe(1000);
    // The sentence names the range the page asked for, in the range's own words: at 00:30 that is
    // "23:30–00:30" across two local days, and the page must not pretend the hour stayed on one.
    await screen.findByText(`Showing ${rangeText(range)}, 1 record`);
    await waitFor(() =>
      expect(window.location.hash).toBe(`#activity?from=${range.from}&to=${range.to}`)
    );
  });

  it("restores a linked activity range and asks for exactly it", async () => {
    const to = Date.now();
    const from = to - 3_600_000;
    window.history.replaceState(null, "", `#activity?from=${from}&to=${to}`);
    mocks.auditRange.mockResolvedValue({
      lines: [{ ...tokenCall, ts_ms: to - 1_000 }],
      lines_read: 1
    });
    await boot();
    fireEvent.change(screen.getByLabelText("Operator token"), {
      target: { value: "operator-token" }
    });
    fireEvent.click(screen.getByRole("button", { name: "Sign in" }));

    // The link is the address of the table's window: it opens Activity on the Table, with the
    // range's sentence, and the request is the fragment's own two moments.
    await screen.findByRole("heading", { name: "Activity", level: 1 });
    await screen.findByRole("tab", { name: "Table" });
    expect(await screen.findByText(/^Showing .*, 1 record$/)).toBeInTheDocument();
    expect(mocks.auditRange).toHaveBeenCalledWith({ from, to }, undefined, 1000);
    expect(window.location.hash).toBe(`#activity?from=${from}&to=${to}`);
  });

  it("carries the timeline's search to the table and back", async () => {
    mocks.audit.mockResolvedValue([{ ...tokenCall, ts_ms: Date.now() }]);
    await bootAndSignIn();
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    await screen.findByRole("heading", { name: "Activity", level: 1 });

    fireEvent.change(screen.getByRole("searchbox", { name: "Search activity" }), {
      target: { value: "tools/list" }
    });
    expect(screen.getByText("tools/list")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("tab", { name: "Table" }));
    expect(screen.getByLabelText("What happened")).toHaveValue("tools/list");

    fireEvent.change(screen.getByLabelText("What happened"), {
      target: { value: "files.read" }
    });
    fireEvent.click(screen.getByRole("tab", { name: "Timeline" }));
    expect(screen.getByRole("searchbox", { name: "Search activity" })).toHaveValue("files.read");
  });

  it("reflects the table's device filter in the timeline's machine chip", async () => {
    mocks.audit.mockResolvedValue([
      { ...tokenCall, ts_ms: Date.now(), sentence: "Read the workshop's notes" },
      {
        ...tokenCall,
        ts_ms: Date.now() - 1_000,
        device_id: attic.id,
        token_id: null,
        tool: "files.list",
        sentence: "Listed the attic"
      }
    ]);
    await bootAndSignIn();
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    await screen.findByRole("heading", { name: "Activity", level: 1 });

    fireEvent.click(screen.getByRole("tab", { name: "Table" }));
    fireEvent.change(screen.getByLabelText("Machine"), { target: { value: attic.id } });
    fireEvent.click(screen.getByRole("tab", { name: "Timeline" }));

    const chips = screen.getByRole("group", { name: "Filter by machine" });
    expect(within(chips).getByRole("button", { name: "attic" })).toHaveAttribute(
      "aria-pressed",
      "true"
    );
    // **THE FIRST READ OF A NEW SCOPE NOW DRAWS THE SHAPE (the eightieth list).** Until it answered, the
    // page drew rows from the window that was already in hand — an answer from another scope — and this
    // assertion could read them synchronously. It waits for the answer now, which is what a reader does.
    expect(await screen.findByText("Listed the attic")).toBeInTheDocument();
    expect(screen.queryByText("Read the workshop's notes")).not.toBeInTheDocument();

    // And the other way: a chip is the table's device filter when the views change back.
    fireEvent.click(within(chips).getByRole("button", { name: "workshop" }));
    fireEvent.click(screen.getByRole("tab", { name: "Table" }));
    expect(screen.getByLabelText("Machine")).toHaveValue(workshop.id);
  });

  it("navigates the rail to Activity and to the Device picker", async () => {
    await bootAndSignIn();

    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    expect(screen.getByRole("heading", { name: "Activity", level: 1 })).toBeInTheDocument();
    // A rail click replaces the button it came from, so the destination itself takes the focus:
    // the next Tab is the page's first control, not the next rail destination.
    expect(screen.getByRole("main")).toHaveFocus();
    // The empty sentence below is the table's; Activity opens on the timeline, so open the table.
    fireEvent.click(screen.getByRole("tab", { name: "Table" }));
    expect(screen.getByText(/No calls yet\./)).toBeInTheDocument();
    expect(
      screen.getByText(/straight to a machine's own endpoint is not/)
    ).toBeInTheDocument();

    fireEvent.click(railDevice());
    // **THERE IS NO TERMINAL WITHOUT A MACHINE (audit-40 F7).** The picker is the page: its title
    // is the question, the tab strip is not drawn, and Connect waits with it.
    expect(
      screen.getByRole("heading", { name: "Choose a machine", level: 1 })
    ).toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Terminal", level: 1 })).toBeNull();
    expect(screen.queryByRole("navigation", { name: "Machine sections" })).toBeNull();
    expect(
      within(screen.getByRole("main")).queryByRole("button", { name: "Connect a client" })
    ).toBeNull();
    expect(screen.queryByRole("button", { name: "Screen" })).toBeNull();

    // Choosing a machine opens the tabs on the stored tab (Terminal from the rail's entry).
    fireEvent.click(screen.getByRole("button", { name: "Open workshop" }));
    expect(
      screen.getByRole("heading", { name: "Device", level: 1 })
    ).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Screen" }));
    expect(screen.getByRole("heading", { name: "Screen", level: 2 })).toBeInTheDocument();
    expect(screen.queryByText("No calls yet.")).not.toBeInTheDocument();
  });

  it("opens Access from the account menu's Tokens door, without a second sheet", async () => {
    await bootAndSignIn();

    openAccount();
    // The fleet header carries its own Tokens door now, so the account menu's is named by its menu.
    const accountMenu = screen.getByLabelText("Account menu").closest("details") as HTMLElement;
    fireEvent.click(within(accountMenu).getByRole("button", { name: "Manage tokens" }));

    // Tokens is the registry's destination: the Access page, not a sheet with a token list in it.
    expect(await screen.findByRole("heading", { name: "Access", level: 1 })).toBeInTheDocument();
    expect(screen.getByRole("region", { name: "Clients and tokens" })).toBeInTheDocument();
    expect(screen.queryByRole("dialog", { name: "Connect a client" })).not.toBeInTheDocument();
  });

  it("opens Access on the token a record names", async () => {
    mocks.audit.mockResolvedValue([tokenCall]);
    mocks.tokens.mockResolvedValue([laptop]);
    await bootAndSignIn();

    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    await screen.findByRole("heading", { name: "Activity", level: 1 });
    fireEvent.click(screen.getByRole("tab", { name: "Table" }));

    const row = (await screen.findByText("tools/list")).closest("tr");
    expect(row).not.toBeNull();
    fireEvent.click(within(row as HTMLElement).getByRole("button", { name: /Show the record for/ }));
    fireEvent.click(screen.getByRole("button", { name: "Manage" }));

    expect(await screen.findByRole("heading", { name: "Access", level: 1 })).toBeInTheDocument();
    const managedRow = await screen.findByRole("row", { name: /laptop-dsh/ });
    expect(managedRow).toHaveClass("is-managed");
    expect(within(managedRow).getByRole("button", { name: /laptop-dsh/ })).toHaveAttribute(
      "aria-expanded",
      "true"
    );
  });

  it("selects a machine without leaving Home, then opens its terminal from Device", async () => {
    await bootAndSignIn();

    selectDevice("workshop");

    // Selecting stores the machine and stays on Home: the fleet keeps its verdict and its cards.
    // The machine's own page is Device.
    expect(screen.getByRole("heading", { name: "Overview", level: 1 })).toBeInTheDocument();
    await currentMachine("workshop");
    const card = screen.getByRole("article", { name: "workshop" });
    expect(card).toHaveClass("is-current");
    expect(within(card).getByRole("button", { name: "Open workshop" })).toHaveAttribute("aria-pressed", "true");
    // One rail item, one title: the selection does not rename the destination.
    await waitFor(() => expect(document.title).toBe("Overview · Summrise console"));
    expect(screen.getByLabelText("Machine: workshop")).toBeInTheDocument();
    expect(localStorage.getItem("summrise.selected.device")).toBe(workshop.id);
    await waitFor(() => expect(window.location.hash).toBe("#home"));

    fireEvent.click(railDevice());
    const workspace = await screen.findByTestId("workspace");
    expect(workspace).toHaveAttribute("data-visible", "yes");
    expect(screen.getByRole("heading", { name: "Device", level: 1 })).toBeInTheDocument();
    expect(screen.queryByText(/Grant what the console may do/)).not.toBeInTheDocument();
    expect(screen.queryByLabelText("Lifetime (seconds)")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Terminal" })).toHaveAttribute(
      "aria-current",
      "page"
    );
  });

  it("opens Home's Connect a client on the Clients and tokens half", async () => {
    mocks.tokens.mockResolvedValue([laptop]);
    await bootAndSignIn();
    selectDevice("workshop");
    // The selected-machine summary is gone (home-first-screen); Home's Connect door is the
    // dashboard's primary action, and it is still the one that opens the credential half.
    const door = screen.getAllByRole("button", { name: "Connect a client" })
      .find((button) => button.classList.contains("primary"));
    if (!door) throw new Error("Home drew no primary Connect a client");
    fireEvent.click(door);

    const dialog = await screen.findByRole("dialog", { name: "Connect a client" });
    // The door is about a client and its credential: the token half is already open, so the
    // operator does not spend a click re-choosing the tab Home meant.
    expect(within(dialog).getByRole("tab", { name: "Clients and tokens" })).toHaveAttribute(
      "aria-selected",
      "true"
    );
    expect(within(dialog).getByRole("tab", { name: "Endpoint" })).toHaveAttribute(
      "aria-selected",
      "false"
    );
  });

  it("keeps the selected machine visible on every Device tab", async () => {
    await bootAndSignIn();
    selectDevice("workshop");
    fireEvent.click(railDevice());

    expect(screen.getByLabelText("Machine: workshop")).toBeInTheDocument();
    for (const tab of ["Files", "Screen", "Runs", "Tools", "Machine", "Terminal"]) {
      const section = within(screen.getByRole("navigation", { name: "Machine sections" })).getByRole("button", { name: tab });
      fireEvent.click(section);
      expect(section).toHaveAttribute("aria-current", "page");
      expect(screen.getByLabelText("Machine: workshop")).toBeInTheDocument();
      expect(screen.getByRole("heading", { name: "Device", level: 1 })).toBeInTheDocument();
    }
  });

  it("returns to the Device tab you left, and lands on Terminal the first time", async () => {
    // I4a: leaving Device for a global destination and coming back used to force Terminal,
    // throwing away the tab the operator was in the middle of. The tab's own state is the
    // memory; the first entry is Terminal because that is its initial value.
    await bootAndSignIn();
    selectDevice("workshop");
    fireEvent.click(railDevice());
    const sections = () => within(screen.getByRole("navigation", { name: "Machine sections" }));
    expect(sections().getByRole("button", { name: "Terminal" })).toHaveAttribute("aria-current", "page");
    fireEvent.click(sections().getByRole("button", { name: "Files" }));
    expect(sections().getByRole("button", { name: "Files" })).toHaveAttribute("aria-current", "page");
    const rail = () => within(screen.getByRole("navigation", { name: "Destinations" }));
    fireEvent.click(rail().getByRole("button", { name: "Overview" }));
    fireEvent.click(railDevice());
    expect(sections().getByRole("button", { name: "Files" })).toHaveAttribute("aria-current", "page");
  });

  it("shows the machine's version once per surface: the header chip, and not the page again", async () => {
    await bootAndSignIn();
    selectDevice("workshop");
    fireEvent.click(railDevice());
    await screen.findByRole("heading", { name: "Device", level: 1 });

    // The header is the one copy. The shell and the Machine tab draw no second one.
    const header = screen.getByLabelText("Machine: workshop");
    expect(header.textContent?.match(/0\.3\.42/g)).toHaveLength(1);
    const sections = () =>
      within(screen.getByRole("navigation", { name: "Machine sections" }));
    for (const tab of ["Files", "Screen", "Runs", "Tools", "Machine"]) {
      fireEvent.click(sections().getByRole("button", { name: tab }));
      expect(screen.getByLabelText("Machine: workshop").textContent?.match(/0\.3\.42/g)).toHaveLength(1);
      expect(within(screen.getByRole("main")).queryByText(/0\.3\.42/)).toBeNull();
    }
  });

  it("answers what the machine can do on one Tools tab: the run form, the catalogue, the plugins", async () => {
    mocks.tools.mockResolvedValue([filesTool, pluginTool]);
    pluginMocks.list.mockResolvedValue([helloPlugin]);
    await bootAndSignIn();
    selectDevice("workshop");

    fireEvent.click(railDevice());
    fireEvent.click(screen.getByRole("button", { name: "Tools" }));

    expect(await screen.findByRole("heading", { name: "Tools", level: 2 })).toBeInTheDocument();
    // ONE ANSWER IN THREE SECTIONS: the exec form that used to lead the Runs page comes first, then
    // the catalogue and the plugins it makes possible.
    const command = screen.getByRole("region", { name: "Run a command on this machine" });
    const catalogue = screen.getByRole("region", { name: "Tools on this machine" });
    const plugins = screen.getByRole("region", { name: "Plugins" });
    expect(command.compareDocumentPosition(catalogue) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(catalogue.compareDocumentPosition(plugins) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(await screen.findByRole("button", { name: /files\.read/ })).toBeInTheDocument();
    expect(await screen.findByText("Hello")).toBeInTheDocument();
    expect(screen.getByLabelText("Command")).toBeInTheDocument();
    await waitFor(() =>
      expect(window.location.hash).toBe("#device/tools?machine=dev-workshop-0001")
    );
  });


  // Each retired link is its own test: the two used to share one loop, and the second boot racing
  // the first unmount made the pair flake about once in ten runs.
  async function retiredLinkWithMachine(hash: string) {
    signedIn = false;
    window.history.replaceState(null, "", hash);
    localStorage.setItem("summrise.selected.device", workshop.id);
    mocks.tools.mockResolvedValue([filesTool, pluginTool]);
    pluginMocks.list.mockResolvedValue([helloPlugin]);
    const view = await boot();
    fireEvent.change(screen.getByLabelText("Operator token"), {
      target: { value: "operator-token" }
    });
    fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
    return view;
  }

  it("lands the retired #capabilities link on Tools when a machine is selected", async () => {
    const view = await retiredLinkWithMachine("#capabilities");
    expect(
      await screen.findByRole("heading", { name: "Tools", level: 2 }, { timeout: 3000 })
    ).toBeInTheDocument();
    await waitFor(() =>
      expect(window.location.hash).toBe("#device/tools?machine=dev-workshop-0001")
    );
    view.unmount();
  });

  it("lands the retired #plugins link on Tools when a machine is selected", async () => {
    const view = await retiredLinkWithMachine("#plugins");
    expect(
      await screen.findByRole("heading", { name: "Tools", level: 2 }, { timeout: 3000 })
    ).toBeInTheDocument();
    await waitFor(() =>
      expect(window.location.hash).toBe("#device/tools?machine=dev-workshop-0001")
    );
    view.unmount();
  });

  async function retiredLinkWithoutMachine(hash: string) {
    signedIn = false;
    window.history.replaceState(null, "", hash);
    const view = await boot();
    fireEvent.change(screen.getByLabelText("Operator token"), {
      target: { value: "operator-token" }
    });
    fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
    return view;
  }

  it("lands the retired #capabilities link on Home when no machine is selected", async () => {
    const view = await retiredLinkWithoutMachine("#capabilities");
    expect(
      await screen.findByRole("heading", { name: "Overview", level: 1 }, { timeout: 3000 })
    ).toBeInTheDocument();
    await waitFor(() => expect(window.location.hash).toBe("#home"));
    view.unmount();
  });

  it("lands the retired #plugins link on Home when no machine is selected", async () => {
    const view = await retiredLinkWithoutMachine("#plugins");
    expect(
      await screen.findByRole("heading", { name: "Overview", level: 1 }, { timeout: 3000 })
    ).toBeInTheDocument();
    await waitFor(() => expect(window.location.hash).toBe("#home"));
    view.unmount();
  });

  it("says an offline machine is offline once on the Tools tab", async () => {
    mocks.devices.mockResolvedValue([{ ...workshop, online: false }, attic]);
    // D1/O21: the catalogue is the console's static registry, so an offline machine still lists
    // those tools; only its own `plugins.list` read waits for it to reconnect.
    mocks.tools.mockResolvedValue([filesTool, pluginTool]);
    await boot();
    fireEvent.change(screen.getByLabelText("Operator token"), { target: { value: "operator-token" } });
    fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
    // A whole sign-in is session, fleet, audit and tokens; the default one second has flaked in a
    // full run before (see the legacy-alias test above).
    await fleetCounts(1, 2, 1);
    selectDevice("workshop");

    fireEvent.click(railDevice());
    fireEvent.click(screen.getByRole("button", { name: "Tools" }));
    expect(await screen.findByRole("heading", { name: "Tools", level: 2 })).toBeInTheDocument();

    // The static catalogue is served regardless of reachability; no Retry an offline machine could
    // not use.
    expect(await screen.findByRole("button", { name: /files\.read/ })).toBeInTheDocument();
    // The shell's one notice; neither section repeats the machine's state.
    expect(screen.getAllByText(/This machine is offline/)).toHaveLength(1);
    expect(screen.queryByText(/not connected/)).toBeNull();
    expect(screen.getByText("The console has no plugin list from this machine yet.")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Retry" })).toBeNull();
  });

  it("keeps the workspace mounted, hidden, across a destination change", async () => {
    await bootAndSignIn();
    selectDevice("workshop");
    fireEvent.click(railDevice());

    const workspace = await screen.findByTestId("workspace");
    expect(mocks.grant).not.toHaveBeenCalled();
    expect(workspace).toHaveAttribute("data-visible", "yes");
    // The fleet door's own button unmounts when the workspace replaces Home; the page takes the
    // focus it would otherwise have left on <body>.
    expect(screen.getByRole("main")).toHaveFocus();

    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    // The empty sentence below is the table's; Activity opens on the timeline, so open the table.
    fireEvent.click(screen.getByRole("tab", { name: "Table" }));
    expect(screen.getByText("No calls match the machine workshop.")).toBeInTheDocument();
    // Hidden, not unmounted: the tabs, their cursors and their names live in this subtree.
    expect(screen.getByTestId("workspace")).toBe(workspace);
    expect(workspace).toHaveAttribute("data-visible", "no");
    expect(workspace.closest(".terminal-page")).toHaveAttribute("hidden");

    fireEvent.click(railDevice());
    expect(screen.getByTestId("workspace")).toBe(workspace);
    expect(workspace).toHaveAttribute("data-visible", "yes");
    expect(workspace.closest(".terminal-page")).not.toHaveAttribute("hidden");
  });

  it("clears its poll when the page unmounts", async () => {
    const startPoll = vi.spyOn(window, "setInterval");
    const clearInterval = vi.spyOn(window, "clearInterval");
    const { unmount } = await bootAndSignIn();

    // Testing Library's `waitFor` polls on a short interval too; only the page's own fallback
    // sampler is the timer this test is about.
    const poll = startPoll.mock.calls.findIndex(([, delay]) => delay === FLEET_FALLBACK_MS);
    expect(poll).toBeGreaterThanOrEqual(0);
    const timer = startPoll.mock.results[poll].value;

    unmount();

    expect(clearInterval).toHaveBeenCalledWith(timer);
  });

  it("signs out on the server and clears the fleet", async () => {
    await bootAndSignIn();
    expect(screen.getAllByText("workshop").length).toBeGreaterThan(0);

    openAccount();
    fireEvent.click(screen.getByRole("button", { name: "Sign out" }));

    expect(mocks.logout).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("heading", { name: "Sign in to the console" })).toBeInTheDocument();
    // The gesture leaves the panel's address behind, so the page a person is looking at can be
    // linked to (audit-39 F6).
    expect(window.location.hash).toBe("#signin");
    expect(document.title).toBe("Sign in · Summrise console");
    expect(screen.queryByText("workshop")).not.toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "Fleet summary" })).not.toBeInTheDocument();
  });

  it("clears the page even when the logout request is rejected", async () => {
    mocks.logout.mockRejectedValue(new Error("offline"));
    await bootAndSignIn();
    selectDevice("workshop");

    openAccount();
    fireEvent.click(screen.getByRole("button", { name: "Sign out" }));

    // The page forgets the session it was showing; a server that is slow, down or refusing must not
    // keep the operator on a screen they signed out of. The grant, the selected device and the page
    // go with it — the cookie is the server's to end, and the page does not wait for that.
    expect(mocks.logout).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("heading", { name: "Sign in to the console" })).toBeInTheDocument();
    expect(screen.queryByText("workshop")).not.toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "Fleet summary" })).not.toBeInTheDocument();
    expect(
      screen.queryByRole("heading", { name: "Grant what the console may do on workshop" })
    ).not.toBeInTheDocument();
    expect(document.body.textContent).not.toMatch(/srm_|fresh-token/);
  });

  it("names the token behind an audited call from the list it fetched beside the fleet", async () => {
    mocks.tokens.mockResolvedValue([laptop]);
    mocks.audit.mockResolvedValue([tokenCall]);
    await bootAndSignIn();

    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    // Activity opens on the timeline; the token column is the table's.
    fireEvent.click(screen.getByRole("tab", { name: "Table" }));
    expect(within(await screen.findByRole("table")).getByText("laptop-dsh")).toBeInTheDocument();
    expect(screen.queryByText(shortTokenId)).not.toBeInTheDocument();
    expect(mocks.tokens).toHaveBeenCalled();
  });

  it("survives a rejected token fetch: the fleet and audit render, on ids and All tokens", async () => {
    mocks.tokens.mockRejectedValue(new Error("tokens_unavailable"));
    mocks.audit.mockResolvedValue([tokenCall]);
    await bootAndSignIn();

    // The list is a convenience: losing it leaves the page working and the table on record ids.
    expect(screen.getAllByRole("button", { name: /^Open / })).toHaveLength(2);
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    // Activity opens on the timeline; the token column is the table's.
    fireEvent.click(screen.getByRole("tab", { name: "Table" }));
    expect(within(await screen.findByRole("table")).getByText(shortTokenId)).toBeInTheDocument();
    expect(screen.queryByText("tokens_unavailable")).not.toBeInTheDocument();

    const select = screen.getByLabelText("Token");
    // The filter still works and still matches the cell, on the short id, because that is all the page
    // knows once the list is gone. Nothing is named, and nothing is blank.
    expect(within(select).getAllByRole("option").map((option) => option.textContent)).toEqual([
      "All tokens",
      shortTokenId
    ]);
    expect(within(screen.getByRole("table")).getByText(shortTokenId)).toBeInTheDocument();
  });

  it("samples host facts into the browser-local history, per device", async () => {    const gib = 1024 ** 3;
    mocks.devices.mockResolvedValue([
      {
        ...workshop,
        host: {
          memory: { total_bytes: 8 * gib, available_bytes: 4 * gib },
          disks: [{ name: "/", total_bytes: 100 * gib, free_bytes: 25 * gib }]
        }
      },
      attic
    ]);
    const prior: VitalsSample[] = [
      {
        ts_ms: Date.now() - 60_000,
        memory_available_bytes: 4 * gib,
        memory_total_bytes: 8 * gib,
        disk_name: "/",
        disk_free_bytes: 25 * gib,
        disk_total_bytes: 100 * gib
      }
    ];
    localStorage.setItem(VITALS_KEY_PREFIX + workshop.id, JSON.stringify(prior));

    await bootAndSignIn();

    // One sample was already in this browser; the refresh appended this poll's, so the history has
    // the two points the Machine page draws. The device without host facts has no key at all.
    const stored = JSON.parse(
      localStorage.getItem(VITALS_KEY_PREFIX + workshop.id) ?? "[]"
    ) as VitalsSample[];
    expect(stored).toHaveLength(2);
    expect(stored[1].ts_ms).toBeGreaterThan(prior[0].ts_ms);
    expect(localStorage.getItem(VITALS_KEY_PREFIX + attic.id)).toBeNull();

    // A second fleet read inside the 30 s window moves the fleet, not the history: the stored
    // timestamp is the only cadence. The stream's channel boundary asks for the read now (the
    // fallback sampler is a minute away), so it arrives without waiting on a clock.
    const source = TestEventSource.instances[TestEventSource.instances.length - 1];
    act(() => source.emit("activity", {
      ...tokenCall, ts_ms: Date.now(), caller: "console", tool: "device.left",
      sentence: "A machine left its channel"
    }));
    await waitFor(() => expect(mocks.devices).toHaveBeenCalledTimes(2), { timeout: 6_000 });
    expect(JSON.parse(localStorage.getItem(VITALS_KEY_PREFIX + workshop.id) ?? "[]")).toHaveLength(2);
  }, 10_000);

  it("rereads the audit after a dropped frame, and says so until the answer lands", async () => {
    await bootAndSignIn();
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    await screen.findByRole("heading", { name: "Activity", level: 1 });

    const source = TestEventSource.instances[TestEventSource.instances.length - 1];
    act(() => {
      source.emit("snapshot", { lines: [] });
    });
    expect(
      await screen.findByText("Following the console's audit as it is written.")
    ).toBeInTheDocument();

    // The reread is the audit window, not a new kind of read: same limit the page already asks for.
    const answer = deferred<unknown[]>();
    const readsBefore = mocks.audit.mock.calls.length;
    mocks.audit.mockReturnValueOnce(answer.promise);

    act(() => {
      source.emit("lagged", { dropped: 3 });
    });

    // The number and the reread are one fact: the page may not say it is following a record with a
    // known hole in it.
    expect(
      await screen.findByText("3 records were dropped while this tab was behind; rereading")
    ).toBeInTheDocument();
    await waitFor(() => expect(mocks.audit).toHaveBeenCalledTimes(readsBefore + 1));
    expect(mocks.audit).toHaveBeenLastCalledWith(1000);
    expect(screen.queryByText(/Following the console's audit/)).toBeNull();

    // A line arriving after the hole is the stream resuming; it is not the missing lines.
    act(() => {
      source.emit("activity", {
        ts_ms: Date.now(),
        kind: "mcp",
        status: 200,
        ok: true,
        sentence: "Read `notes.txt`",
        tool: "files.read"
      });
    });
    expect(
      screen.getByText("3 records were dropped while this tab was behind; rereading")
    ).toBeInTheDocument();
    expect(mocks.audit).toHaveBeenCalledTimes(readsBefore + 1);

    // The answer lands, the hole is read back, and only now is the page following again.
    await act(async () => {
      answer.resolve([]);
    });
    expect(
      await screen.findByText("Following the console's audit as it is written.")
    ).toBeInTheDocument();
    expect(screen.queryByText(/were dropped while this tab was behind/)).toBeNull();
  });

  it("keeps the newest audit read when a scope read and a lag reread overlap", async () => {
    await bootAndSignIn();
    selectDevice("workshop");
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    await screen.findByRole("heading", { name: "Activity", level: 1 });
    // The table owns the machine scope control; a change of scope is a read.
    fireEvent.click(screen.getByRole("tab", { name: "Table" }));
    const source = TestEventSource.instances[TestEventSource.instances.length - 1];
    act(() => {
      source.emit("snapshot", { lines: [] });
    });

    // Two reads of the same growing file can be in flight: the scope change's read and the reread a
    // drop started. The file only gains lines, so the read that STARTED later is the fresher answer.
    const scoped = deferred<unknown[]>();
    const reread = deferred<unknown[]>();
    const readsBefore = mocks.audit.mock.calls.length;
    mocks.audit.mockReturnValueOnce(scoped.promise).mockReturnValueOnce(reread.promise);

    fireEvent.click(
      within(screen.getByRole("group", { name: "Scope" })).getByRole("button", {
        name: "All machines"
      })
    );
    await waitFor(() => expect(mocks.audit).toHaveBeenCalledTimes(readsBefore + 1));
    act(() => {
      source.emit("lagged", { dropped: 1 });
    });
    await waitFor(() => expect(mocks.audit).toHaveBeenCalledTimes(readsBefore + 2));

    await act(async () => {
      reread.resolve([{ ...tokenCall, ts_ms: 2, sentence: "The reread's line" }]);
    });
    expect(await screen.findByText("The reread's line")).toBeInTheDocument();

    // The scope read's older answer lands after it; it must not reopen the hole the reread filled.
    await act(async () => {
      scoped.resolve([{ ...tokenCall, ts_ms: 1, sentence: "The scope's older line" }]);
    });
    await waitFor(() => expect(screen.queryByText("The scope's older line")).toBeNull());
    expect(screen.getByText("The reread's line")).toBeInTheDocument();
  });

  it("counts the lines that arrived while Activity was paused", async () => {
    await bootAndSignIn();
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    await screen.findByRole("heading", { name: "Activity", level: 1 });

    const source = TestEventSource.instances[TestEventSource.instances.length - 1];
    expect(source).toBeDefined();

    fireEvent.click(screen.getByRole("button", { name: "Pause" }));
    // The subheading says the page is paused, not that it is still following the stream.
    expect(screen.getByText(/View paused — the stream is still running/)).toBeInTheDocument();

    // One call arrives after the freeze. Its console clock is the fact the count reads, and it is
    // strictly after the moment of pausing (the two events can land in the same millisecond).
    act(() => {
      source.emit("activity", {
        ts_ms: Date.now() + 5_000,
        kind: "mcp",
        status: 200,
        ok: true,
        sentence: "Read `notes.txt`",
        tool: "files.read"
      });
    });

    const resume = await screen.findByRole("button", { name: "Resume (1 new)" });
    expect(resume).toBeInTheDocument();

    fireEvent.click(resume);
    // Resuming shows the line the frozen list held back.
    expect(await screen.findByText("Read `notes.txt`")).toBeInTheDocument();
  });

  it("offers no manual read on Activity: the poll fetches, and Resume shows what arrived", async () => {
    mocks.audit.mockResolvedValue([{ ...tokenCall, ts_ms: Date.now() }]);
    await bootAndSignIn();
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    await screen.findByRole("heading", { name: "Activity", level: 1 });

    // C10: the measured button reissued `/fleet`, `/audit?limit=1000&device=…` and `/tokens`, and a
    // paused page's click left its frozen list unchanged. The poll and Resume own both jobs.
    expect(screen.queryByRole("button", { name: /refresh/i })).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Pause" }));
    const reads = mocks.audit.mock.calls.length;
    fireEvent.click(screen.getByRole("button", { name: /^Resume/ }));
    // Resume reveals the window the poll already fetched; it is not another reader.
    expect(mocks.audit).toHaveBeenCalledTimes(reads);
  });

  it("counts a paused page's new lines by their time, not by the list's length", async () => {
    // A paused page counts what arrived after the pause from the stream, not by comparing list
    // lengths: an older line can arrive late (a reconnect's snapshot, a device catching up) and is
    // not "new", while a newer one is counted even though the list's length barely moves.
    mocks.audit.mockResolvedValue([{ ...tokenCall, ts_ms: 1 }]);
    await bootAndSignIn();
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    await screen.findByRole("heading", { name: "Activity", level: 1 });

    fireEvent.click(screen.getByRole("button", { name: "Pause" }));
    const source = TestEventSource.instances[TestEventSource.instances.length - 1];
    act(() => source.emit("activity", {
      ...tokenCall, ts_ms: 1, tool: "files.read", detail: null, status: 200,
      sentence: "An older line arrives late"
    }));
    await act(async () => {});
    expect(screen.getByRole("button", { name: "Resume" })).toBeInTheDocument();

    act(() => source.emit("activity", {
      ...tokenCall, ts_ms: Date.now() + 5_000, tool: "files.read", detail: null, status: 200,
      sentence: "A newer line"
    }));
    expect(await screen.findByRole("button", { name: "Resume (1 new)" })).toBeInTheDocument();
  });

  it("says the audit read failed, with its reason and a retry, instead of following it", async () => {
    // audit-38 F6: the audit was unread, but Activity still said it was following the record; the
    // counts and the source line were gone with no sentence saying why, so a live-only list read as
    // the whole day's work. audit-44 F3: the page itself holds the one statement and the one Retry;
    // the shell banner no longer says the same failure over the topbar.
    mocks.audit.mockRejectedValue(new TypeError("Failed to fetch"));
    const view = await bootAndSignIn();
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    await screen.findByRole("heading", { name: "Activity", level: 1 });

    // The stream is healthy; that is exactly the state the audit's failure must not hide behind.
    const source = TestEventSource.instances[TestEventSource.instances.length - 1];
    act(() => {
      source.emit("snapshot", { lines: [] });
    });

    expect(screen.queryByText(/Following the console's audit/)).toBeNull();
    expect(screen.queryByRole("alert")).toBeNull();
    // The page says what is missing, not the failure again, and has no status line to carry a
    // second copy of it.
    expect(document.querySelector(".activity-status")).toBeNull();
    const notice = screen
      .getByText(
        "The console could not read the audit; this timeline shows only calls that arrive live."
      )
      .closest(".notice");
    expect(notice).not.toBeNull();
    // One statement and its cause: the title holds the browser's words, the sentence does not.
    expect(notice).not.toHaveTextContent("Failed to fetch");
    expect(within(notice as HTMLElement).getByTitle("Failed to fetch")).toBeInTheDocument();
    expect(
      within(notice as HTMLElement).getByRole("button", { name: "Retry" })
    ).toBeInTheDocument();
    expect(
      screen.getAllByText(
        "The console could not read the audit; this timeline shows only calls that arrive live."
      )
    ).toHaveLength(1);
    expect(document.body.textContent).not.toContain("Failed to fetch");
    expect(screen.getAllByTitle("Failed to fetch")).toHaveLength(1);
    expect(screen.getAllByRole("button", { name: "Retry" })).toHaveLength(1);
    // A record that was not read is not "nothing happened".
    expect(screen.queryByText(/No activity yet/)).toBeNull();

    // Retry is the read again; its answer is what lets the page say it is following the record.
    mocks.audit.mockResolvedValue([
      { ...tokenCall, ts_ms: Date.now(), sentence: "Read the fleet's notes" }
    ]);
    fireEvent.click(within(notice as HTMLElement).getByRole("button", { name: "Retry" }));

    expect(
      await screen.findByText("Following the console's audit as it is written.")
    ).toBeInTheDocument();
    expect(await screen.findByText("Read the fleet's notes")).toBeInTheDocument();
    expect(screen.queryByText(/could not read the fleet's audit/)).toBeNull();
    view.unmount();
  });

  it("keeps the fleet's names and the selected header while the audit read is slow", async () => {
    // audit-38 F6: with `/audit` delayed, the page waited for it before drawing `/fleet`, so known
    // machines read "unknown machine · <hex>" and the selected machine's header was gone. Each read
    // now lands on its own; the slow one cannot relabel the fleet.
    localStorage.setItem("summrise.selected.device", workshop.id);
    const answer = deferred<unknown[]>();
    mocks.audit.mockReturnValueOnce(answer.promise);
    const view = await boot();
    fireEvent.change(screen.getByLabelText("Operator token"), { target: { value: "operator-token" } });
    fireEvent.click(screen.getByRole("button", { name: "Sign in" }));

    // `/fleet` answered; the selected machine is in the header while its audit window is still out.
    // On the measured page the two arrived together, so this header waited for the slow `/audit`.
    expect(await screen.findByLabelText("Machine: workshop")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    await screen.findByRole("heading", { name: "Activity", level: 1 });
    const stream = TestEventSource.instances[TestEventSource.instances.length - 1];
    act(() => {
      stream.emit("snapshot", { lines: [] });
    });

    expect(screen.getByText("Reading the audit…")).toBeInTheDocument();
    expect(screen.queryByText(/Following the console's audit/)).toBeNull();
    const chips = screen.getByRole("group", { name: "Filter by machine" });
    expect(within(chips).getByRole("button", { name: "workshop" })).toBeInTheDocument();
    expect(within(chips).getByRole("button", { name: "attic" })).toBeInTheDocument();
    expect(within(chips).queryByText(/unknown machine/)).toBeNull();
    expect(screen.queryByText(/No activity yet/)).toBeNull();

    await act(async () => {
      answer.resolve([
        { ...tokenCall, ts_ms: Date.now(), sentence: "Read the workshop's notes" }
      ]);
    });
    expect(
      await screen.findByText("Following the console's audit as it is written.")
    ).toBeInTheDocument();
    expect(await screen.findByText("Read the workshop's notes")).toBeInTheDocument();
    view.unmount();
  });

  it("says a changed scope's read failed instead of reading it forever", async () => {
    // A chip is a new window. When that read fails, the old machine's rows may not stand under the
    // new chip, but the list must not keep saying it is reading: the page states the failure.
    mocks.audit.mockImplementation(async (_limit: number, device?: string) =>
      device === workshop.id
        ? [{ ...tokenCall, ts_ms: Date.now(), sentence: "Read the workshop's notes" }]
        : [{ ...tokenCall, ts_ms: Date.now() - 1_000, sentence: "Listed the attic" }]
    );
    await bootAndSignIn();
    selectDevice("workshop");
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    expect(await screen.findByText("Read the workshop's notes")).toBeInTheDocument();

    const answer = deferred<unknown[]>();
    mocks.audit.mockReturnValueOnce(answer.promise);
    const readsBefore = mocks.audit.mock.calls.length;
    const chips = screen.getByRole("group", { name: "Filter by machine" });
    fireEvent.click(within(chips).getByRole("button", { name: "attic" }));
    await waitFor(() => expect(mocks.audit).toHaveBeenCalledTimes(readsBefore + 1));
    expect(mocks.audit).toHaveBeenLastCalledWith(1000, attic.id);
    expect(screen.getByLabelText("Reading attic's window…")).toBeInTheDocument();

    await act(async () => {
      answer.reject(new TypeError("Failed to fetch"));
    });
    // The page owns the failure: one statement and one Retry, no shell banner over the topbar.
    expect(screen.queryByRole("alert")).toBeNull();
    expect(document.querySelector(".activity-status")).toBeNull();
    expect(
      await screen.findByText(
        "The console could not read the audit; this timeline shows only calls that arrive live."
      )
    ).toBeInTheDocument();
    expect(screen.getAllByRole("button", { name: "Retry" })).toHaveLength(1);
    expect(document.body.textContent).not.toContain("Failed to fetch");
    expect(screen.queryByLabelText("Reading attic's window…")).toBeNull();
    expect(screen.queryByText("Read the workshop's notes")).toBeNull();
  });

  it("falls back from a selected id the fleet no longer lists, and says so", async () => {
    // audit-38 F8: Home and Device fall back when the selected id is not in `/fleet`; Activity kept
    // the dead id and drew an empty "machine" whose only name was its hex prefix. The live follow-up
    // found the second face: the id's old rows are still in the fleet's window, so the timeline's
    // line-derived chips drew `unknown machine · deadbeefdead` under the fallback sentence.
    // audit-39 F2: only a 64-hex id is an old id; the retired line below is the real shape.
    const retiredId = "fe209fc2c119e368ee8e36eeb211984e07ab99a4c867d984f71b23562f797d82";
    localStorage.setItem("summrise.selected.device", "deadbeefdead");
    mocks.audit.mockResolvedValue([
      {
        ...tokenCall,
        ts_ms: Date.now() - 60_000,
        device_id: "deadbeefdead",
        token_id: null,
        tool: "files.list",
        sentence: "Read a removed machine's notes"
      },
      {
        ...tokenCall,
        ts_ms: Date.now() - 120_000,
        device_id: retiredId,
        token_id: null,
        tool: "files.read",
        status: 403,
        sentence: "Refused a request from an old identity"
      }
    ]);
    const view = await bootAndSignIn();
    expect(screen.getByRole("heading", { name: "Overview", level: 1 })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    await screen.findByRole("heading", { name: "Activity", level: 1 });

    const allMachines = screen.getByRole("group", { name: "Filter by machine" });
    expect(within(allMachines).queryByText(/unknown machine · deadbeefdead/)).toBeNull();
    expect(within(allMachines).queryByText(/unknown machine/)).toBeNull();
    expect(within(allMachines).queryByRole("button", { name: /deadbeef/ })).toBeNull();
    // The old line keeps a scope, dated by its newest line; the fleet's names are unchanged.
    const oldId = within(allMachines).getByRole("button", {
      name: /^old id · fe209fc2c119… · 2m ago$/
    });
    expect(oldId).toHaveAttribute(
      "title",
      `not in the fleet: ${retiredId}; newest line 2m ago`
    );
    expect(within(allMachines).getByRole("button", { name: "workshop" })).toHaveAttribute(
      "title",
      workshop.id
    );
    expect(within(allMachines).getByRole("button", { name: "attic" })).toHaveAttribute(
      "title",
      attic.id
    );
    // The record itself is still drawn: the sentence promises the past activity stays searchable,
    // so the fix takes away the chip, not the rows.
    expect(screen.getByText("Read a removed machine's notes")).toBeInTheDocument();
    expect(screen.getByText("Refused a request from an old identity")).toBeInTheDocument();
    expect(screen.queryByText(/No activity on deadbeefdead/)).toBeNull();
    const notice = screen
      .getByText(
        "deadbeefdead is not in this console's fleet. The timeline shows every machine; its past activity is still searchable."
      )
      .closest(".notice");
    expect(notice).not.toBeNull();
    expect(within(allMachines).getByRole("button", { name: "All machines" })).toHaveAttribute(
      "aria-pressed",
      "true"
    );

    // The dead id is cleared from the stored selection, so the fallback is not repeated forever.
    fireEvent.click(within(notice as HTMLElement).getByRole("button", { name: "Clear the selection" }));
    expect(screen.queryByText(/is not in this console's fleet/)).toBeNull();
    expect(localStorage.getItem("summrise.selected.device")).toBeNull();
    view.unmount();
  });

  it("resolves a stored service name to the one machine that offers it", async () => {
    // A service name is a device argument the picker hands up, not a machine: `/fleet` carries
    // each live channel's services, and the page resolves a unique holder so `/mcp` (which takes
    // machine ids) is called with that machine's id, never with the service name.
    localStorage.setItem("summrise.selected.device", "files");
    mocks.devices.mockResolvedValue([
      { ...workshop, services: ["files", "terminal"] },
      { ...attic, services: ["browser"] }
    ]);
    const view = await boot();
    fireEvent.change(screen.getByLabelText("Operator token"), { target: { value: "operator-token" } });
    fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
    await screen.findByRole("heading", { name: "Overview", level: 1 });

    await waitFor(() =>
      expect(document.querySelector(".machine-menu-label")).toHaveTextContent("workshop")
    );
    // The stored argument stays the service name: the selection is what the operator made, and
    // resolution is the fleet's answer, not a rewrite of the choice.
    expect(localStorage.getItem("summrise.selected.device")).toBe("files");
    view.unmount();
  });

  it("keeps no machine when a stored service name is offered by two, and never guesses", async () => {
    // The console refuses an ambiguous service (`AmbiguousService`, 403) instead of choosing a
    // holder; the page must not guess the first row either.
    localStorage.setItem("summrise.selected.device", "files");
    mocks.devices.mockResolvedValue([
      { ...workshop, services: ["files"] },
      { ...attic, services: ["files"] }
    ]);
    const view = await bootAndSignIn();

    await waitFor(() =>
      expect(document.querySelector(".machine-menu-label")).toHaveTextContent("All machines")
    );
    // The argument is kept as the operator left it: resolution is the fleet's answer, not a
    // rewrite of the choice, and neither holder is silently promoted.
    expect(localStorage.getItem("summrise.selected.device")).toBe("files");
    view.unmount();
  });

  it("resolves a stored service URI to the one machine that offers it", async () => {
    // The picker now hands up `mcp://<service>` (ADR `arch-a3-namespace-design.md` N3). The page
    // parses the address with the shared parser and resolves its authority exactly as it resolved
    // a bare service name: `/mcp` takes a machine id, so a unique holder's id is what reaches it.
    localStorage.setItem("summrise.selected.device", "mcp://files");
    mocks.health.mockResolvedValue({ version: "0.3.42", devices: 2, features: { service_uri: 1 } });
    mocks.devices.mockResolvedValue([
      { ...workshop, services: ["files", "terminal"] },
      { ...attic, services: ["browser"] }
    ]);
    const view = await boot();
    fireEvent.change(screen.getByLabelText("Operator token"), { target: { value: "operator-token" } });
    fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
    await screen.findByRole("heading", { name: "Overview", level: 1 });

    await waitFor(() =>
      expect(document.querySelector(".machine-menu-label")).toHaveTextContent("workshop")
    );
    // The stored address stays what the operator chose; resolution is the fleet's answer.
    expect(localStorage.getItem("summrise.selected.device")).toBe("mcp://files");
    view.unmount();
  });

  it("keeps no machine when a stored service URI is offered by two, and never guesses", async () => {
    localStorage.setItem("summrise.selected.device", "mcp://files");
    mocks.devices.mockResolvedValue([
      { ...workshop, services: ["files"] },
      { ...attic, services: ["files"] }
    ]);
    const view = await bootAndSignIn();

    await waitFor(() =>
      expect(document.querySelector(".machine-menu-label")).toHaveTextContent("All machines")
    );
    expect(localStorage.getItem("summrise.selected.device")).toBe("mcp://files");
    view.unmount();
  });

  it("sends the bare service name when the console does not advertise the URI capability", async () => {
    // An older console does not understand `mcp://` at its aggregate door: the page keeps the
    // URI in the picker's display but hands the console the bare name it has always taken.
    mocks.devices.mockResolvedValue([{ ...workshop, services: ["files"] }, attic]);
    const view = await bootAndSignIn();
    fireEvent.click(railDevice());
    fireEvent.click(await screen.findByRole("button", { name: "Choose service files on workshop" }));

    expect(localStorage.getItem("summrise.selected.device")).toBe("files");
    view.unmount();
  });

  it("keeps the service URI as the selection when the console advertises it", async () => {
    mocks.health.mockResolvedValue({ version: "0.3.42", devices: 2, features: { service_uri: 1 } });
    mocks.devices.mockResolvedValue([{ ...workshop, services: ["files"] }, attic]);
    const view = await bootAndSignIn();
    await waitFor(() => expect(mocks.health).toHaveBeenCalled());
    fireEvent.click(railDevice());
    fireEvent.click(await screen.findByRole("button", { name: "Choose service files on workshop" }));

    expect(localStorage.getItem("summrise.selected.device")).toBe("mcp://files");
    view.unmount();
  });

  it("refuses a panel URI at the machine picker with the door that serves it", async () => {
    // `panel://` names the device panel, never a machine. The authority here IS a machine id in
    // this fleet, so resolving it would prove the scheme was ignored; the page must refuse the
    // scheme before any lookup and say which door serves it.
    localStorage.setItem("summrise.selected.device", `panel://${attic.id}`);
    const view = await bootAndSignIn();

    expect(
      screen.getByText("panel:// addresses the device panel; pass mcp:// or a device id/name")
    ).toBeInTheDocument();
    expect(document.querySelector(".machine-menu-label")).toHaveTextContent("All machines");
    fireEvent.click(screen.getByRole("button", { name: "Clear the selection" }));
    expect(localStorage.getItem("summrise.selected.device")).toBeNull();
    expect(screen.queryByText(/panel:\/\//)).toBeNull();
    view.unmount();
  });

  it("refuses an unknown scheme instead of looking it up as a machine", async () => {
    // ADR D1/D9: an unknown scheme is a refusal, never re-read as a bare name.
    localStorage.setItem("summrise.selected.device", "http://workshop");
    const view = await bootAndSignIn();

    expect(screen.getByText(/^http:\/\/ is not a service address/)).toBeInTheDocument();
    expect(document.querySelector(".machine-menu-label")).toHaveTextContent("All machines");
    view.unmount();
  });

  it("says the machine list is being read instead of drawing an empty fleet", async () => {
    const answer = deferred<Array<typeof workshop>>();
    mocks.devices.mockReturnValue(answer.promise);
    const view = await signInWithoutFleet();

    // The fleet has not answered: the page says so. `0 machines · 0 online` and `No machines yet`
    // were the lie audit-38 measured on a slow link.
    // **AND IT SAYS SO IN THE SHAPE EVERY OTHER PAGE USES (the ninety-seventh list).** The sentence used to be
    // `p.hint` on the Device page alone; it is the contract's `loading` atom now, and the sentence is the
    // `aria-label` the atom carries — so both readings of "the read has not answered" are true at once.
    expect(screen.getAllByLabelText("Reading the machine list").length).toBeGreaterThan(0);
    expect(screen.queryByText(/No machine has enrolled yet/)).toBeNull();
    expect(screen.queryByText("0 machines · 0 online")).toBeNull();
    // The reading sentence is the fleet's state; the setup door is the account's and does not wait
    // for it (task 72). Neither it nor the installer reads `/fleet`.
    expect(
      within(screen.getByRole("main")).getByRole("button", { name: "Add a machine" })
    ).toBeInTheDocument();

    await act(async () => {
      answer.resolve([workshop, attic]);
    });
    await fleetCounts(2, 2, 0);
    expect(screen.queryByText(/No machine has enrolled yet/)).toBeNull();
    view.unmount();
  });

  it("carries the fleet read's state to the Device picker, not just an empty list", async () => {
    // audit-43 F4: `/fleet` can take 15 s, and the Device destination said `No devices are enrolled
    // yet.` for all of it. The shell knows the read; the picker must be told.
    const answer = deferred<Array<typeof workshop>>();
    mocks.devices.mockReturnValue(answer.promise);
    const view = await signInWithoutFleet();

    fireEvent.click(railDevice());
    // **THE DEVICE PICKER'S READING STATE IS THE ATOM, NOT THE SENTENCE (the ninety-seventh list).** The
    // sentence is still there — as the atom's `aria-label` — so both the machine and a person still read it, and
    // the page now reserves the shape of the three rows that are about to arrive instead of drawing one line.
    expect(screen.getByLabelText("Reading the machine list")).toBeInTheDocument();
    expect(screen.queryByText(/No machines are enrolled yet/)).toBeNull();

    await act(async () => {
      answer.resolve([workshop]);
    });
    expect(await screen.findByRole("button", { name: "Open workshop" })).toBeInTheDocument();
    view.unmount();
  });

  it("keeps a failed machine-list read's one statement and Retry through a repeated failed poll", async () => {
    const startPoll = vi.spyOn(window, "setInterval");
    mocks.devices.mockRejectedValue(new TypeError("Failed to fetch"));
    const view = await signInWithoutFleet();

    // ONE FAILURE, ONE STATEMENT, ONE RETRY (audit-44 F3): Home owns the sentence in the console's
    // words with the browser's text in its title, and its notice owns the one Retry. No shell banner
    // says the same failure again.
    const notice = (
      await screen.findByText("The console could not read the machine list.")
    ).closest(".notice");
    expect(notice).not.toBeNull();
    expect(screen.queryByRole("alert")).toBeNull();
    expect(notice).not.toHaveTextContent("Failed to fetch");
    expect(within(notice as HTMLElement).getByTitle("Failed to fetch")).toBeInTheDocument();
    expect(within(notice as HTMLElement).getByRole("button", { name: "Retry" })).toBeInTheDocument();
    expect(screen.getAllByText("The console could not read the machine list.")).toHaveLength(1);
    expect(screen.getAllByRole("button", { name: "Retry" })).toHaveLength(1);
    expect(document.body.textContent).not.toContain("Failed to fetch");
    expect(screen.queryByText(/No machine has enrolled yet/)).toBeNull();
    // The failed read is stated; the next step is still reachable.
    expect(
      within(screen.getByRole("main")).getByRole("button", { name: "Add a machine" })
    ).toBeInTheDocument();

    // A failed poll repeats the read's failure. The page keeps one statement, not a second copy.
    const poll = startPoll.mock.calls.findIndex(([, delay]) => delay === FLEET_FALLBACK_MS);
    expect(poll).toBeGreaterThanOrEqual(0);
    window.clearInterval(startPoll.mock.results[poll].value as number);
    await act(async () => {
      (startPoll.mock.calls[poll][0] as () => void)();
    });
    expect(await screen.findByText("The console could not read the machine list.")).toBeInTheDocument();
    expect(screen.getAllByText("The console could not read the machine list.")).toHaveLength(1);
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getAllByRole("button", { name: "Retry" })).toHaveLength(1);
    expect(screen.queryByText(/No machine has enrolled yet/)).toBeNull();

    // Retry is the page's own read, and its answer puts the fleet back.
    mocks.devices.mockResolvedValue([workshop, attic]);
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    await fleetCounts(2, 2, 0);
    expect(screen.queryByText(/could not read the machine list/)).toBeNull();
    expect(
      within(screen.getByRole("main")).getByRole("button", { name: "Add a machine" })
    ).toBeInTheDocument();
    view.unmount();
  });

  it("mints a machine's code from a failed machine list", async () => {
    mocks.devices.mockRejectedValue(new TypeError("Failed to fetch"));
    const minted = "d".repeat(64);
    mocks.enroll.mockResolvedValue({
      code: minted,
      expires_at_ms: Date.now() + 15 * 60_000
    });
    const view = await signInWithoutFleet();

    // The read's failure is on the page; the enrollment door is the next step and still works.
    await screen.findByText("The console could not read the machine list.");
    fireEvent.click(
      within(screen.getByRole("main")).getByRole("button", { name: "Add a machine" })
    );

    const panel = await screen.findByRole("region", { name: "Enrollment command" });
    expect(panel).toHaveTextContent(minted);
    expect(mocks.enroll).toHaveBeenCalledTimes(1);
    // Minting did not paper over the read's failure.
    expect(screen.getByText("The console could not read the machine list.")).toBeInTheDocument();
    view.unmount();
  });

  it("names a failed read without the browser's words, and its one Retry reads it again", async () => {
    mocks.devices.mockRejectedValue(new TypeError("Failed to fetch"));
    const view = await signInWithoutFleet();

    // audit-38 F2: the banner said `The console could not read Failed to fetch`. The read is the
    // sentence's subject; the browser's own text is evidence, and evidence sits in the title.
    const notice = (
      await screen.findByText("The console could not read the machine list.")
    ).closest(".notice");
    expect(notice).not.toBeNull();
    expect(screen.queryByRole("alert")).toBeNull();
    expect(notice).not.toHaveTextContent("Failed to fetch");
    expect(within(notice as HTMLElement).getByTitle("Failed to fetch")).toBeInTheDocument();

    // The page's one Retry is the read again: the answer puts the fleet back and the statement away.
    mocks.devices.mockResolvedValue([workshop, attic]);
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    await waitFor(() => expect(screen.queryByText(/could not read the machine list/)).toBeNull());
    await fleetCounts(2, 2, 0);
    view.unmount();
  });

  it("keeps one statement when the same read fails again", async () => {
    const startPoll = vi.spyOn(window, "setInterval");
    mocks.devices.mockRejectedValue(new TypeError("Failed to fetch"));
    const view = await signInWithoutFleet();
    expect(
      await screen.findByText("The console could not read the machine list.")
    ).toBeInTheDocument();

    // Two more failed polls of the same read: a repeat is the same failure, not a second statement.
    const poll = startPoll.mock.calls.findIndex(([, delay]) => delay === FLEET_FALLBACK_MS);
    expect(poll).toBeGreaterThanOrEqual(0);
    window.clearInterval(startPoll.mock.results[poll].value as number);
    await act(async () => {
      (startPoll.mock.calls[poll][0] as () => void)();
    });
    await act(async () => {
      (startPoll.mock.calls[poll][0] as () => void)();
    });

    expect(screen.getAllByText("The console could not read the machine list.")).toHaveLength(1);
    expect(screen.getAllByRole("button", { name: "Retry" })).toHaveLength(1);
    expect(screen.queryByRole("alert")).toBeNull();
    view.unmount();
  });

  it("states each failed read on the page that owns it, not joined in one banner", async () => {
    mocks.devices.mockRejectedValue(new TypeError("Failed to fetch"));
    mocks.audit.mockRejectedValue(new TypeError("Failed to fetch"));
    const view = await signInWithoutFleet();

    // Home owns the fleet's failure: one statement and one Retry, no banner, and no copy of the
    // other read's failure (the old banner joined both raw causes into one sentence).
    expect(
      await screen.findByText("The console could not read the machine list.")
    ).toBeInTheDocument();
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.queryByText(/could not read the audit/)).toBeNull();
    expect(screen.getAllByText("The console could not read the machine list.")).toHaveLength(1);
    expect(screen.getAllByRole("button", { name: "Retry" })).toHaveLength(1);

    // Activity owns the audit's, once the page that states it is open.
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    await screen.findByRole("heading", { name: "Activity", level: 1 });
    expect(
      await screen.findByText(
        "The console could not read the audit; this timeline shows only calls that arrive live."
      )
    ).toBeInTheDocument();
    expect(screen.queryByRole("alert")).toBeNull();
    expect(document.body.textContent).not.toContain("Failed to fetch");
    expect(screen.getAllByRole("button", { name: "Retry" })).toHaveLength(1);
    view.unmount();
  });

  it("draws an action's failure in the shell below the topbar, not over it", async () => {
    await bootAndSignIn();
    mocks.enroll.mockRejectedValueOnce(new HttpError(500, "internal"));

    fireEvent.click(
      within(screen.getByRole("main")).getByRole("button", { name: "Add a machine" })
    );

    // **BELOW THE TOPBAR (audit-44 F3).** The banner is the shell's `alerts` row between the header
    // and the page, not a fixed layer at the window's top over the machine switcher. jsdom cannot
    // measure the row, so the browser gate measures the boxes; this test pins the structure.
    const banner = await screen.findByRole("alert");
    expect(banner).toHaveClass("alert-banner");
    const stack = banner.closest(".alert-stack");
    expect(stack).not.toBeNull();
    const topbar = document.querySelector(".topbar");
    expect(topbar).not.toBeNull();
    expect(
      (topbar as Element).compareDocumentPosition(stack as Node) &
        Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy();
    expect((stack as Element).previousElementSibling).toBe(topbar);
    expect((stack as Element).closest("main")).toBeNull();
    expect((stack as Element).parentElement).toHaveClass("shell");
    // One statement, its cause in the title, and the one Dismiss control.
    expect(banner).toHaveTextContent("The console could not create an enrollment code.");
    expect(within(banner).getByTitle("500 internal")).toBeInTheDocument();
    expect(within(banner).getByRole("button", { name: "Dismiss" })).toBeInTheDocument();
    expect(banner).not.toHaveTextContent("500 internal");
    expect(screen.getAllByText("The console could not create an enrollment code.")).toHaveLength(1);
    expect(screen.getAllByRole("alert")).toHaveLength(1);

    // Dismiss ends the action's statement; the page below is untouched.
    fireEvent.click(within(banner).getByRole("button", { name: "Dismiss" }));
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("draws the empty fleet and its enrollment CTA only when the read answered zero", async () => {
    mocks.devices.mockResolvedValue([]);
    const view = await signInWithoutFleet();

    expect(await screen.findByText(/No machine has enrolled yet/)).toBeInTheDocument();
    expect(screen.queryByText("0 machines · 0 online")).toBeNull();
    expect(screen.getByRole("heading", { name: "Add your first machine" })).toBeInTheDocument();
    expect(
      within(screen.getByRole("main")).getByRole("button", { name: "Add a machine" })
    ).toBeInTheDocument();
    // A confirmed empty read is still a read: it is not the pending sentence.
    expect(screen.queryByLabelText("Reading the machine list")).toBeNull();
    view.unmount();
  });


  it("marks the calls the machine's journal no longer holds, on the machine's own window", async () => {
    // The join is one read per machine window: the page asks the machine about the traces its rows
    // carry, and marks only the ones whose other half has rotated away.
    const trace = "console-6c1d2b3a-1";
    const rotated = "console-6c1d2b3a-2";
    mocks.audit.mockResolvedValue([
      {
        ts_ms: Date.now(),
        kind: "mcp",
        device_id: workshop.id,
        token_id: null,
        tool: "files.read",
        detail: null,
        status: 200,
        trace,
        sentence: "Read notes.txt"
      },
      {
        ts_ms: Date.now() - 1000,
        kind: "mcp",
        device_id: workshop.id,
        token_id: null,
        tool: "files.list",
        detail: null,
        status: 200,
        trace: rotated,
        sentence: "Listed the notes folder"
      }
    ]);
    mocks.auditJoin.mockImplementation(async (device: string, traces: string[]) => ({
      device,
      asked: traces.length,
      joined: traces.filter((asked) => asked === trace),
      missing: traces.filter((asked) => asked === rotated),
      unknown: false,
      journal: true,
      bounded: false,
      oldest_seq: 4,
      last_seq: 9,
      read_at_ms: Date.now()
    }));
    await bootAndSignIn();
    selectDevice("workshop");
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));

    // The mark arrives after the burst settles; nothing about the machine is claimed before then.
    const chip = await screen.findByText("only here", undefined, { timeout: 4000 });
    const row = chip.closest(".timeline-row");
    expect(row?.textContent).toContain("Listed the notes folder");
    // One read, naming both traces the window drew.
    expect(mocks.auditJoin).toHaveBeenCalledTimes(1);
    expect(mocks.auditJoin.mock.calls[0][0]).toBe(workshop.id);
    expect([...mocks.auditJoin.mock.calls[0][1]].sort()).toEqual([trace, rotated].sort());

    // The row the machine still holds wears nothing.
    const joined = [...document.querySelectorAll(".timeline-row")].find((candidate) =>
      candidate.textContent?.includes("Read notes.txt")
    );
    expect(joined?.querySelector(".chip-warn")).toBeNull();
  });

  it("asks each machine's join about the fleet window's calls", async () => {
    // A fleet window spans machines, so each row's trace is asked of the machine that wrote it —
    // one route per drawn machine, the same cache and debounce a single machine's window uses.
    const trace = "console-6c1d2b3a-1";
    mocks.audit.mockResolvedValue([
      {
        ts_ms: Date.now(),
        kind: "mcp",
        device_id: workshop.id,
        token_id: null,
        tool: "files.read",
        detail: null,
        status: 200,
        trace,
        sentence: "Read notes.txt"
      }
    ]);
    await bootAndSignIn();
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    expect(await screen.findByText("Read notes.txt")).toBeInTheDocument();
    await waitFor(() => expect(mocks.auditJoin).toHaveBeenCalled());
    expect(mocks.auditJoin.mock.calls[0][0]).toBe(workshop.id);
    expect(mocks.auditJoin.mock.calls[0][1]).toContain(trace);
    // The machine answered that it still holds the call: agreement draws no mark.
    expect(document.body.textContent).not.toContain("only here");
  });

  it("an unchanged reread does not cross the wasm merge again, and a changed one does", async () => {
    // Stage4 prep adaptation (was 5ddd101f's five-second poll): on integration/stage1 the audit
    // window is owned by the /events stream, so there is no poll interval to advance. The same
    // reread of the same window is now driven by a lagged frame's catch-up, which calls the same
    // `rereadAudit` reader the poll used to call.
    const window = Array.from({ length: 30 }, (_, index) => ({
      ...tokenCall,
      ts_ms: Date.now() - index * 1_000,
      tool: `poll.${index}`,
      sentence: `Polled call ${index}`
    }));
    // A real HTTP answer is a fresh array with the same content; that is the case the memo must
    // hit. Flipping `changed` makes the next answer differ in one tool, so the same driving
    // proves the memo is keyed on content rather than frozen. A flag, not an answer count: how
    // many reads boot and the scope effect made before this test drives its own is not pinned.
    let changed = false;
    // The unchanged reread is gated: its answer is held until this test releases it, so the
    // assertions below run after that reread has landed (every state update flushed), not while
    // it is still on the wire - early, even an unmemoised merge would not have run yet.
    let holdNext = false;
    let releaseHeld: (() => void) | null = null;
    mocks.audit.mockImplementation(async () => {
      const answer = window.map((line, index) =>
        changed && index === 0 ? { ...line, tool: "poll.changed", sentence: "Changed call" } : { ...line }
      );
      if (holdNext) {
        holdNext = false;
        return new Promise<typeof answer>((resolve) => {
          releaseHeld = () => resolve(answer);
        });
      }
      return answer;
    });
    await bootAndSignIn();
    fireEvent.click(screen.getByRole("button", { name: "Activity" }));
    await screen.findByRole("heading", { name: "Activity", level: 1 });
    await waitFor(() => expect(document.querySelectorAll(".timeline-row")).toHaveLength(30));
    await waitFor(() => expect(mocks.audit).toHaveBeenCalled());
    expect(mergeMocks.calls).toBeGreaterThan(0);

    // One reread, unchanged content: a lagged frame asks the stream's catch-up for the window,
    // the audit answers with equal JSON, and the merge must not run again.
    const source = TestEventSource.instances[TestEventSource.instances.length - 1];
    const beforeUnchanged = mergeMocks.calls;
    const readsBefore = mocks.audit.mock.calls.length;
    holdNext = true;
    await act(async () => {
      source.emit("lagged", { dropped: 1 });
    });
    await waitFor(() => expect(mocks.audit.mock.calls.length).toBeGreaterThan(readsBefore));
    await waitFor(() => expect(releaseHeld).not.toBeNull());
    await act(async () => {
      releaseHeld?.();
    });
    releaseHeld = null;
    expect(mergeMocks.calls).toBe(beforeUnchanged);

    // One more reread, changed content: the merge runs again, so the assertion above is not merely
    // observing a page that stopped rereading.
    changed = true;
    const beforeChanged = mergeMocks.calls;
    const readsBeforeChanged = mocks.audit.mock.calls.length;
    await act(async () => {
      source.emit("lagged", { dropped: 1 });
    });
    await waitFor(() => expect(mocks.audit.mock.calls.length).toBeGreaterThan(readsBeforeChanged));
    await waitFor(() => expect(screen.getByText("Changed call")).toBeInTheDocument());
    expect(mergeMocks.calls).toBeGreaterThan(beforeChanged);
  }, 30_000);

});

/**
 * **THE DAY'S FAILURES, ONE CLICK (the two-hundredth list).** The hub's button says `Today N of M
 * calls failed` and opens Activity with the failures filter on. The count is `/audit/day`'s client
 * bucket of the local day; the rows behind the click must be that same set - not the whole fetched
 * window's failures, which span more than a day and count console reads the day count leaves out.
 */
describe("the hub's day-failure door", () => {
  // The door sets the day's failure filter: the day's range, the client caller scope the
  // count used, and no leftover device/token/tool. Expected: exactly the rows the count counted.
  it("opens Activity on exactly the rows the day count counted", async () => {
    pinDayClock();
    const start = todayStart();
    // Newest first. Two client calls today (one failed), one failed console read today, and two
    // rows from yesterday (one failed) that the sliding window also holds.
    mocks.audit.mockResolvedValue([
      { ...tokenCall, ts_ms: start + 3 * 3_600_000, tool: "system.process_list", status: 500, caller: "console", sentence: "TODAY CONSOLE FAILED" },
      { ...tokenCall, ts_ms: start + 2 * 3_600_000, tool: "runs.exec", status: 500, caller: "client", sentence: "TODAY FAILED" },
      { ...tokenCall, ts_ms: start + 3_600_000, tool: "files.read", status: 200, caller: "client", sentence: "TODAY SUCCEEDED" },
      { ...tokenCall, ts_ms: start - 3_600_000, tool: "runs.exec", status: 500, caller: "client", sentence: "YESTERDAY FAILED" },
      { ...tokenCall, ts_ms: start - 2 * 3_600_000, tool: "files.read", status: 200, caller: "client", sentence: "YESTERDAY SUCCEEDED" }
    ]);
    await bootAndSignIn();
    // The count is the client bucket of the day: the console's failed read is not in it.
    const door = await screen.findByRole("button", { name: /Today 1 of 2 calls failed/ });
    fireEvent.click(door);
    await screen.findByRole("heading", { name: "Activity", level: 1 });
    expect(await screen.findByText("TODAY FAILED")).toBeInTheDocument();
    expect(screen.queryByText("TODAY SUCCEEDED")).toBeNull();
    expect(screen.queryByText("YESTERDAY SUCCEEDED")).toBeNull();
    // Both fail today: the filter is status-only (the window's other failures survive it) and it
    // counts every caller (the console's failed read, which the day count left out, is drawn).
    expect.soft(screen.queryByText("YESTERDAY FAILED")).toBeNull();
    expect.soft(screen.queryByText("TODAY CONSOLE FAILED")).toBeNull();
  });
});

/**
 * C5c-4: the Access destination is the hub's, and the silent Access/trusted-proxy operator is
 * retired. The page reads the scope signal from `/session`: local scope hides Access and draws a
 * hub-only empty state for a direct `#access`; hub scope (absent or explicit) keeps all five.
 */
describe("Access is hub-only", () => {
  const localSession = (extra: Record<string, unknown> = {}) => ({
    authenticated: true,
    via: "local",
    scope: "local",
    ...extra
  });

  /** Stub the local-first page's own loopback reads (the hub API module is mocked above). */
  function stubLocalFetch() {
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input: string | URL | Request, init?: RequestInit) => {
        const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
        const answer = (status: number, body: unknown) => ({
          ok: status >= 200 && status < 300,
          status,
          statusText: "",
          text: async () => JSON.stringify(body),
          json: async () => body
        });
        if (url === "/api/group/status") return answer(404, { message: "no group service" });
        if (url.startsWith("/api/local/tasks")) return answer(200, { tasks: [] });
        if (url === "/api/local/operator") return answer(200, { paused: false, revision: 1 });
        if (url === "/api/local/clients") {
          return answer(200, {
            v: 1,
            profiles: { core: { tools: [] }, full: { tools: [] } },
            clients: []
          });
        }
        if (url === "/api/panel") {
          return answer(200, {
            version: "2.2.0",
            mcp_endpoint: "http://127.0.0.1:7777/mcp",
            token_file: "/home/op/.summrise/install-token",
            token_command: "cat /home/op/.summrise/install-token"
          });
        }
        if (url === "/api/local/mcp") {
          const rpc = JSON.parse(String(init?.body ?? "{}")) as {
            id?: number;
            method?: string;
            params?: { name?: string };
          };
          if (rpc.method === "tools/list") return answer(200, { jsonrpc: "2.0", id: rpc.id ?? 1, result: { tools: [] } });
          const text = rpc.params?.name === "terminal.list" ? "[]" : "{}";
          return answer(200, {
            jsonrpc: "2.0",
            id: rpc.id ?? 1,
            result: { content: [{ type: "text", text }] }
          });
        }
        return answer(404, { message: `no mock route for ${url}` });
      })
    );
  }

  it("renders the local-first page with no sign-in, no Access and no hub reads on a local-scope session", async () => {
    // This local-first case asserts the Chinese chrome; this file's default pin is English.
    resetLocaleForTest("zh");
    stubLocalFetch();
    mocks.session.mockResolvedValue(localSession());
    render(<App />);

    // First run: the three-choice onboarding card, no sign-in and no operator token.
    expect(await screen.findByRole("heading", { name: "这台机器已就绪", level: 1 })).toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Sign in to the console" })).toBeNull();
    expect(screen.queryByLabelText("Operator token")).toBeNull();
    expect(screen.queryByRole("heading", { name: /Access is on the hub/ })).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: /仅使用本机/ }));
    await waitFor(() => expect(document.querySelector("[data-lf-shell]")?.getAttribute("data-onboarding")).toBe("false"));

    // One-task/one-thread shell: a three-destination rail (工作台 / 操作档案 / 设置) with a single
    // aria-current, no Access entry and no Fleet group while local; the home page shows the
    // empty/connect CTA and the 2.2.14 live workbench stays hidden until 展开实时画面 is asked for.
    const rail = screen.getByRole("navigation", { name: "主导航" });
    expect(within(rail).getAllByRole("button").map((button) => button.getAttribute("data-lf-rail-btn"))).toEqual(["home", "records", "settings"]);
    expect(screen.queryByRole("navigation", { name: "Fleet" })).toBeNull();
    expect(screen.queryByRole("navigation", { name: "Machine workspace" })).toBeNull();
    const currentIn = (root: HTMLElement) =>
      within(root)
        .getAllByRole("button")
        .filter((button) => button.getAttribute("aria-current") === "page");
    expect(currentIn(rail)).toHaveLength(1);
    expect(currentIn(rail)[0]).toHaveAttribute("data-lf-rail-btn", "home");
    expect(document.querySelectorAll('[aria-current="page"]')).toHaveLength(1);
    expect(window.location.hash).toBe("#home");
    expect(document.querySelector("[data-lf-home-empty]")?.textContent ?? "").toContain("让 AI 可以操作这台电脑");
    expect(document.querySelector("[data-lf-home-connect]")).toBeTruthy();
    expect(document.querySelector("[data-lf-overlay]")).toBeNull();
    expect(document.querySelector("[data-lf-desktop]")).toBeNull();
    expect(document.querySelector("[data-lf-ops]")).toBeNull();

    // None of the hub's reads ran: no fleet, tokens, audit, tools, health or workspace calls.
    for (const read of [
      mocks.devices,
      mocks.tokens,
      mocks.audit,
      mocks.auditDay,
      mocks.tools,
      mocks.workspace,
      mocks.installer,
      mocks.health,
      mocks.grantWorkspaceDevice,
      mocks.setWorkspacePolicy
    ]) {
      expect(read).not.toHaveBeenCalled();
    }
  });

  it("opens a direct #access bookmark as the local Access page and never mounts the hub Access page", async () => {
    window.history.replaceState(null, "", "#access");
    localStorage.setItem("summrise.local.onboarded", "1");
    stubLocalFetch();
    mocks.session.mockResolvedValue(localSession({ hub_origin: "https://hub.example" }));
    render(<App />);

    await waitFor(() => expect(document.querySelector("[data-lf-shell]")?.getAttribute("data-onboarding")).toBe("false"));
    // 2026-12-27: #access redirects to the AI 接入 settings tab, which mounts the page access
    // panel (DInviteAccess) instead of the old Access page or sheet.
    await waitFor(() => expect(document.querySelector('[data-lf-settings="true"]')).toBeTruthy());
    await waitFor(() => expect(window.location.hash).toBe("#settings/access"));
    expect(document.querySelector('[data-lf-settings-tab="access"]')?.getAttribute("aria-selected")).toBe("true");
    expect(document.querySelector("[data-lf-invite-access]")).toBeTruthy();
    expect(document.querySelector("[data-lf-access-page]")).toBeNull();
    expect(document.querySelector("[data-lf-stage]")).toBeNull();
    expect(document.querySelector("[data-lf-fleet-sheet]")).toBeNull();
    expect(screen.queryByRole("heading", { name: "Access is on the hub", level: 1 })).toBeNull();
    expect(screen.queryByRole("heading", { name: /接入与策略|Access & policy/, level: 1 })).toBeNull();
    expect(document.querySelector(".access-page")).toBeNull();
    expect(document.querySelector("[data-lf-rail] [aria-current='page']")?.getAttribute("data-lf-rail-btn")).toBe("settings");
    expect(screen.queryByRole("link", { name: "Open Access on the hub" })).toBeNull();
    for (const read of [mocks.workspace, mocks.tokens, mocks.installer, mocks.devices, mocks.audit]) {
      expect(read).not.toHaveBeenCalled();
    }
  });

  it("keeps the five surfaces and the Access page when scope is explicitly hub", async () => {
    window.history.replaceState(null, "", "#access");
    mocks.session.mockResolvedValue({
      authenticated: true,
      via: "token",
      scope: "hub"
    });
    render(<App />);

    expect(await screen.findByRole("heading", { name: "Access", level: 1 })).toBeInTheDocument();
    const rail = screen.getByRole("navigation", { name: "Destinations" });
    for (const name of ["Overview", "Machines", "Activity", "Access", "Device"]) {
      expect(within(rail).getByRole("button", { name })).toBeInTheDocument();
    }
    expect(document.querySelector(".access-page")).not.toBeNull();
    expect(screen.queryByRole("heading", { name: "Access is on the hub" })).toBeNull();
  });

  it("keeps explicit operator-token sign-in with no Access copy even for legacy Access fields", async () => {
    mocks.session.mockResolvedValue({
      authenticated: false,
      access: { configured: true, header: true, error: "bad access token" }
    });
    render(<App />);

    expect(
      await screen.findByRole("heading", { name: "Sign in to the console", level: 1 })
    ).toBeInTheDocument();
    expect(screen.getByLabelText("Operator token")).toBeInTheDocument();
    expect(document.body.textContent).not.toMatch(/Cloudflare|Access/i);
  });

  it("signs out on the server without following any edge logout URL", async () => {
    mocks.logout.mockResolvedValue({ ignored: "edge url the page must not follow" });
    await bootAndSignIn();
    openAccount();
    fireEvent.click(screen.getByRole("button", { name: "Sign out" }));
    expect(
      await screen.findByRole("heading", { name: "Sign in to the console", level: 1 })
    ).toBeInTheDocument();
    expect(mocks.logout).toHaveBeenCalledTimes(1);
    // The page stays on its own address: an ignored edge URL never replaced it.
    expect(window.location.hash).toBe("#signin");
  });
});
