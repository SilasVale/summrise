/**
 * The standard page skeleton, asserted on the five destinations.
 *
 * The skeleton is the one contract every destination shares (page-anatomy.md §2):
 *
 *   header → status → primary → error → content → secondary
 *
 * A1 header: exactly one h1, and it names the destination.
 * A2 header: a purpose sentence follows the h1.
 * A3 primary: exactly one `.primary`.
 * A4 order: the [data-slot] sequence is a subsequence of the skeleton order.
 * A5 empty: an empty state that appears offers an executable action.
 * A6 error: an error notice that appears offers a next step.
 * A7 budget: first-screen interactives ≤ 12 and major blocks ≤ 4.
 *
 * A test that fails on the current code is wrapped in `it.fails` with the target behaviour in a
 * comment: the suite stays green and the gap stays visible. When the code closes a gap, the
 * `it.fails` starts passing and fails loudly, which is the prompt to promote it to `it`.
 *
 * Rendering goes through the real App shell against the mocked HTTP surface (the same harness
 * App.test.tsx uses), so the measured DOM is the page the operator gets, not one component.
 *
 * Current anatomy after the page-slots lane (baseline 2.0.50, 718fe1a2 plus the skeleton markers;
 * measured through this file's harness, Device on `#device/terminal` with a machine selected, the
 * landing tab this harness renders):
 *
 * | destination | h1       | purpose sentence  | .primary | interactives | blocks | A1 | A2 | A3 | A4 | A5 | A6 | A7 |
 * | home        | Overview | yes               | 3        | 9            | 10     | ok | ok | gap| ok | ok | ok | gap|
 * | machines    | Machines | yes               | 1        | 12           | 3      | ok | ok | ok | ok | ok | ok | ok |
 * | activity    | Activity | yes               | 1        | 11           | 4      | ok | ok | ok | ok | ok | ok | ok |
 * | access      | Access   | yes               | 1        | 6            | 3      | ok | ok | ok | ok | ok | ok | ok |
 * | device      | Machine  | yes               | 0        | 7            | 2      | ok | ok | gap| ok | ok | ok | ok |
 *
 * "gap" rows are the `it.fails` tests below; A6 is measured with each destination's error fixture,
 * A5 with its empty fixture (Access: the granted-devices region; Device: no machine, empty fleet).
 * Home's three `.primary` and its first-screen block count are another lane's scope. Device is measured on
 * its landing tab, Terminal (fix/device-shell), where the budget holds.
 * Access's row was re-measured after transplant/connect-single-path merged over the
 * access-anatomy skeleton (stage4 17/18): the page-presentation ConnectSheet is gone, so the
 * slots are header/status/primary/content (no secondary), the one `.primary` is the header's
 * Allow a machine, and the header's Connect a client door plus the Access token registry's
 * empty state land at 6 interactives / 3 blocks. The grant form is a conditional disclosure,
 * so the nothing-granted screen measured here draws no second primary; its Allow submit is
 * plain so the open form keeps the heading as the one primary.
 */
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "./App";
import { auditFailed } from "./auditFilter";
import type { AuditLine } from "./api";
import { resetLiveToolsCache } from "./useLiveTools";
import { resetJoinMarks } from "./useJoinMarks";
import { resetMachineDays } from "./useMachineDay";
import { resetMachineRows } from "./useMachineRows";
import { resetFleetRecord } from "./useFleetRecord";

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
  liveTools: vi.fn(),
  auditJoin: vi.fn(),
  journalRead: vi.fn(),
  journalDay: vi.fn(),
  grant: vi.fn(),
  tokens: vi.fn(),
  createToken: vi.fn(),
  revokeToken: vi.fn(),
  workspace: vi.fn(),
  setWorkspacePolicy: vi.fn(),
  grantWorkspaceDevice: vi.fn(),
  meshReadiness: vi.fn(),
  principalPrepare: vi.fn()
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
    liveTools: mocks.liveTools,
    auditJoin: mocks.auditJoin,
    journalRead: mocks.journalRead,
    journalDay: mocks.journalDay,
    grant: mocks.grant,
    tokens: mocks.tokens,
    createToken: mocks.createToken,
    revokeToken: mocks.revokeToken,
    workspace: mocks.workspace,
    setWorkspacePolicy: mocks.setWorkspacePolicy,
    grantWorkspaceDevice: mocks.grantWorkspaceDevice,
    principal: { prepare: mocks.principalPrepare }
  },
  meshReadiness: mocks.meshReadiness,
  HttpError: class HttpError extends Error {
    constructor(
      readonly status: number,
      readonly code: string,
      message?: string
    ) {
      super(message ?? code);
    }
  },
  NoAnswer: class NoAnswer extends Error {}
}));

// The terminal owns xterm; this contract is about the page around it.
vi.mock("./TerminalWorkspace", () => ({
  TerminalWorkspace: ({ visible }: { visible: boolean }) => (
    <div data-testid="workspace" data-visible={visible ? "yes" : "no"} />
  )
}));

const pluginMocks = vi.hoisted(() => ({ list: vi.fn() }));
vi.mock("./pluginApi", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./pluginApi")>();
  return { ...actual, listPlugins: pluginMocks.list };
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

/** The local midnight the pages cut "today" at. */
function todayStart(now = Date.now()): number {
  const date = new Date(now);
  date.setHours(0, 0, 0, 0);
  return date.getTime();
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

beforeEach(() => {
  localStorage.clear();
  resetLiveToolsCache();
  TestEventSource.instances = [];
  vi.stubGlobal("EventSource", TestEventSource);
  window.history.replaceState(null, "", window.location.pathname);
  signedIn = false;
  mocks.session.mockImplementation(async () =>
    signedIn
      ? { authenticated: true, via: "token" }
      : { authenticated: false, access: { configured: false, header: false } }
  );
  mocks.health.mockResolvedValue({ version: "0.3.42", devices: 2 });
  mocks.principalPrepare.mockReset();
  mocks.principalPrepare.mockResolvedValue({
    holder: { kind: "absent" },
    assertion: { present: false, expiresAtMs: null }
  });
  mocks.devices.mockResolvedValue([workshop, attic]);
  mocks.workspace.mockResolvedValue({
    id: "ws-1",
    name: "Workspace",
    policy: "open",
    principals: 1,
    granted: []
  });
  mocks.setWorkspacePolicy.mockReset();
  mocks.grantWorkspaceDevice.mockReset();
  mocks.audit.mockResolvedValue([]);
  mocks.auditRange.mockResolvedValue({ lines: [] });
  mocks.auditDay.mockReset();
  mocks.auditDay.mockImplementation(async () => {
    const results = mocks.audit.mock.results;
    const answer = results.length > 0 ? results[results.length - 1].value : undefined;
    const lines: AuditLine[] = (await answer) ?? [];
    return dayFromLines(lines);
  });
  mocks.auditSource.mockResolvedValue({});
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
  mocks.tools.mockRejectedValue(new TypeError("Failed to fetch"));
  mocks.liveTools.mockResolvedValue({ tools: [] });
  pluginMocks.list.mockReset();
  pluginMocks.list.mockResolvedValue([]);
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

type Dest = "home" | "machines" | "activity" | "access" | "device";

const DESTINATIONS: readonly Dest[] = ["home", "machines", "activity", "access", "device"];

const HASH: Record<Dest, string> = {
  home: "#home",
  machines: "#machines",
  activity: "#activity",
  access: "#access",
  device: "#device/terminal"
};

/** The destination's own name (Rail's PAGE_LABELS), which S1 says the h1 must carry. */
const DEST_NAME: Record<Dest, string> = {
  home: "Overview",
  machines: "Machines",
  activity: "Activity",
  access: "Access",
  device: "Machine"
};

/** The `data-ui-surface` the shell sets on <main> for each destination's landing state. */
const SURFACE: Record<Dest, string> = {
  home: "home",
  machines: "machines",
  activity: "activity",
  access: "access",
  device: "terminal"
};

type Fixture = {
  devices?: "default" | "empty" | "error";
  audit?: "default" | "empty" | "error" | "rows" | "failures";
  workspace?: "default" | "error";
  installer?: "available";
  selectMachine?: boolean;
};

/** One audit row the mocked `/audit` answers with, in the shape the console writes. */
function auditLine(overrides: Partial<AuditLine> = {}): AuditLine {
  return {
    ts_ms: todayStart() + 60_000,
    kind: "mcp",
    device_id: workshop.id,
    token_id: null,
    tool: "files.read",
    detail: "notes.txt",
    status: 200,
    ok: true,
    caller: "client",
    sentence: "Read notes.txt",
    ...overrides
  };
}

/** Render one destination through the real App shell and wait for its reads to settle. */
async function openDestination(dest: Dest, fixture: Fixture = {}): Promise<void> {
  signedIn = true;
  if (fixture.devices === "empty") mocks.devices.mockResolvedValue([]);
  if (fixture.devices === "error") mocks.devices.mockRejectedValue(new Error("the fleet read failed"));
  if (fixture.audit === "error") {
    mocks.audit.mockRejectedValue(new Error("the audit read failed"));
    mocks.auditDay.mockRejectedValue(new Error("the audit read failed"));
  }
  if (fixture.audit === "rows") {
    mocks.audit.mockResolvedValue([
      auditLine(),
      auditLine({
        ts_ms: todayStart() + 120_000,
        tool: "plugins.list",
        sentence: "Listed the plugins"
      })
    ]);
  }
  if (fixture.audit === "failures") {
    mocks.audit.mockResolvedValue([
      auditLine({ status: 500, ok: false }),
      auditLine({
        ts_ms: todayStart() + 120_000,
        tool: "plugins.list",
        sentence: "Listed the plugins"
      })
    ]);
  }
  if (fixture.workspace === "error") mocks.workspace.mockRejectedValue(new Error("the workspace read failed"));
  if (fixture.installer === "available") {
    mocks.installer.mockResolvedValue({
      available: true,
      filename: "summrise-device.exe",
      version: "0.3.42",
      size_bytes: 1024,
      sha256: "a".repeat(64)
    });
  }
  if (dest === "device" && fixture.selectMachine !== false) {
    // The selected machine is remembered, not in the URL (App.tsx SELECTED_KEY).
    localStorage.setItem("summrise.selected.device", workshop.id);
  }
  window.history.replaceState(null, "", HASH[dest]);
  render(<App />);
  await waitFor(() =>
    expect(document.querySelector(`main[data-ui-surface="${SURFACE[dest]}"]`)).not.toBeNull()
  );
  await waitFor(() => expect(mocks.devices).toHaveBeenCalled());
  // Flush the promise chains the reads started; every fixture resolves or rejects immediately.
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 0));
  });
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 0));
  });
}

function textOf(el: Element): string {
  return (el.textContent ?? "").replace(/\s+/g, " ").trim();
}

/**
 * What "visible" can mean without layout: jsdom applies no stylesheet (the page's CSS is imported by
 * main.tsx, not by the components), so this checks the DOM's own hiding rules -- `hidden`, inert
 * ancestors and a closed `details` -- plus any inline display/visibility. Geometry is a browser
 * gate's job, not this file's.
 */
function isVisible(el: Element): boolean {
  if (!el.isConnected) return false;
  for (let node: Element | null = el; node; node = node.parentElement) {
    if (node.hasAttribute("hidden")) return false;
    if ((node as HTMLElement).inert) return false;
    const style = getComputedStyle(node);
    if (style.display === "none" || style.visibility === "hidden") return false;
  }
  const closed = el.closest("details:not([open])");
  if (closed) {
    const summary = closed.querySelector("summary");
    if (!summary || !summary.contains(el)) return false;
  }
  return true;
}

const INTERACTIVE = [
  "button",
  "a[href]",
  "input:not([type=hidden])",
  "select",
  "textarea",
  "summary",
  "[role=button]",
  "[role=link]",
  "[role=tab]"
].join(",");

function isEnabled(el: Element): boolean {
  return (
    !el.hasAttribute("disabled") &&
    el.getAttribute("aria-disabled") !== "true" &&
    !(el as HTMLInputElement).disabled
  );
}

function interactivesIn(root: Element): Element[] {
  return Array.from(root.querySelectorAll(INTERACTIVE)).filter(
    (el) => isVisible(el) && isEnabled(el)
  );
}

function actionCount(root: Element): number {
  return interactivesIn(root).filter((el) =>
    el.matches("button, a[href], [role=button], input[type=submit], input[type=button]")
  ).length;
}

/**
 * Major blocks without layout: the innermost visible block atoms, so a panel counts once and a row
 * of cards counts each card. Geometry is what makes a block "on the first screen", and jsdom has no
 * viewport, so this counts the whole page -- an upper bound: "≤ 4 here" proves "≤ 4 on screen",
 * while a larger number alone does not prove the first screen overflows.
 */
function blocksIn(main: Element): Element[] {
  const all = Array.from(main.querySelectorAll(BLOCK)).filter(isVisible);
  return all.filter((el) => !all.some((inner) => inner !== el && el.contains(inner)));
}

/** The block atoms the page draws: a header, a named section, a card/panel, a metric, a table, an empty or error box. */
const BLOCK = "header.page-head, section[aria-label], .card, .panel, .empty-state, .notice, .metric-card, table, .first-run";

type Anatomy = {
  dest: Dest;
  h1: string[];
  subtitle: string | null;
  primaries: string[];
  slots: string[];
  empties: { kind: string; text: string; actions: number }[];
  notices: { text: string; actions: number }[];
  interactives: number;
  blocks: number;
  blockDetail: string[];
};

function measure(dest: Dest): Anatomy {
  const main = screen.getByRole("main");
  const h1s = Array.from(main.querySelectorAll("h1")).filter(isVisible);
  const h1 = h1s[0] ?? null;
  // The header's own copy column, not the whole page: a tab body may describe itself too, and that
  // is S4's sentence, not the destination's.
  const header = h1?.closest("header, .page-head") ?? null;
  const descriptions = header
    ? Array.from(header.querySelectorAll(".page-description")).filter(isVisible)
    : [];
  // A purpose sentence, not the status line: S2's status belongs in the status slot and carries a
  // chip, so a `.page-description` that is a chip row is the status, not the destination's purpose.
  const subtitle =
    h1 === null
      ? null
      : (descriptions.find(
          (el) =>
            !el.querySelector(".chip") &&
            (h1.compareDocumentPosition(el) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0
        ) ?? null);
  const primaries = Array.from(main.querySelectorAll(".primary")).filter(isVisible);
  const slots = Array.from(main.querySelectorAll("[data-slot]")).map(
    (el) => el.getAttribute("data-slot") ?? ""
  );
  const empties = Array.from(main.querySelectorAll(".empty-state, .picker-empty, .first-run"))
    .filter(isVisible)
    .map((el) => ({
      kind: el.classList.contains("picker-empty")
        ? "picker-empty"
        : el.classList.contains("first-run")
          ? "first-run"
          : "empty-state",
      text: textOf(el).slice(0, 100),
      actions: actionCount(el)
    }));
  const notices = Array.from(main.querySelectorAll(".notice"))
    .filter(isVisible)
    .map((el) => ({ text: textOf(el).slice(0, 100), actions: actionCount(el) }));
  const blocks = blocksIn(main);
  return {
    dest,
    h1: h1s.map((el) => textOf(el)),
    subtitle: subtitle === null ? null : textOf(subtitle),
    primaries: primaries.map((el) => textOf(el).slice(0, 40)),
    slots,
    empties,
    notices,
    interactives: interactivesIn(main).length,
    blocks: blocks.length,
    blockDetail: blocks.map((el) => `${el.tagName.toLowerCase()}.${Array.from(el.classList).join(".")}`)
  };
}

const SLOTS = ["header", "status", "primary", "error", "content", "secondary"];

/**
 * A contract test whose current outcome is known: `pass` is a normal `it`, `gap` is an `it.fails`
 * carrying the target behaviour. A gap that gets fixed turns the suite red on purpose, which is the
 * prompt to promote it to `pass`.
 */
function anatomyTest(expected: "pass" | "gap", title: string, body: () => Promise<void>): void {
  if (expected === "gap") it.fails(title, body);
  else it(title, body);
}

describe("A1 -- exactly one h1, and it names the destination", () => {
  for (const dest of DESTINATIONS) {
    // TARGET: the h1 is the destination's name (Overview/Machines/Activity/Access/Machine).
    // CLOSED: Device's h1 is `Machine`; the opened machine is the status line under it. The
    // no-machine picker keeps `Choose a machine` as its title (audit-40 F7).
    anatomyTest("pass", `${dest}: h1 is the destination's name`, async () => {
      await openDestination(dest);
      const anatomy = measure(dest);
      expect(anatomy.h1).toHaveLength(1);
      expect(anatomy.h1[0]).toBe(DEST_NAME[dest]);
    });
  }
});

describe("A2 -- a purpose sentence follows the h1", () => {
  for (const dest of DESTINATIONS) {
    // TARGET: one sentence saying what the destination is for, in the header, after the h1.
    // CLOSED: Activity and Device now carry a purpose sentence; Device's status chip and id moved
    // to the status slot.
    anatomyTest("pass", `${dest}: the header carries a purpose sentence`, async () => {
      await openDestination(dest);
      const anatomy = measure(dest);
      expect(anatomy.subtitle).not.toBeNull();
      expect((anatomy.subtitle ?? "").length).toBeGreaterThan(10);
    });
  }
});

describe("A3 -- exactly one primary action", () => {
  for (const dest of DESTINATIONS) {
    // TARGET: one `.primary` per state (read: disabled is allowed; empty: its action is the primary).
    // OPEN: Home draws 3 (Add a machine + two Open workspace) and Device 0 on its landing tab,
    // Terminal (the empty-picker state does carry one: the picker's Add a machine); Activity's
    // empty timeline now offers its one primary.
    anatomyTest(dest === "machines" || dest === "access" || dest === "activity" || dest === "home" ? "pass" : "gap", `${dest}: exactly one .primary`, async () => {
      await openDestination(dest);
      expect(measure(dest).primaries).toHaveLength(1);
    });
  }
});

describe("A4 -- the skeleton's slots appear in skeleton order", () => {
  for (const dest of DESTINATIONS) {
    // TARGET: [data-slot=header|status|primary|error|content|secondary], in that order; optional
    // slots are skipped when absent. CLOSED: each destination marks its header and content, and
    // the slots that exist are in skeleton order.
    anatomyTest("pass", `${dest}: header and content slots, in skeleton order`, async () => {
      await openDestination(dest);
      const anatomy = measure(dest);
      expect(anatomy.slots).toContain("header");
      expect(anatomy.slots).toContain("content");
      expect(anatomy.slots.every((slot) => SLOTS.includes(slot))).toBe(true);
      const positions = anatomy.slots.map((slot) => SLOTS.indexOf(slot));
      expect(positions).toEqual([...positions].sort((a, b) => a - b));
    });
  }
});

describe("A5 -- an empty state offers an executable action", () => {
  anatomyTest("pass", "home: the first-run empty state offers the installer", async () => {
    await openDestination("home", { devices: "empty", installer: "available" });
    const anatomy = measure("home");
    expect(anatomy.empties.length).toBeGreaterThan(0);
    for (const empty of anatomy.empties) expect(empty.actions).toBeGreaterThan(0);
  });

  anatomyTest("pass", "machines: the no-match empty state offers Clear filters", async () => {
    await openDestination("machines");
    fireEvent.change(screen.getByRole("searchbox"), { target: { value: "no-such-machine" } });
    const anatomy = measure("machines");
    expect(anatomy.empties.length).toBeGreaterThan(0);
    for (const empty of anatomy.empties) expect(empty.actions).toBeGreaterThan(0);
  });

  anatomyTest("pass", "activity: the empty timeline offers Connect a client", async () => {
    await openDestination("activity");
    const anatomy = measure("activity");
    expect(anatomy.empties.length).toBeGreaterThan(0);
    for (const empty of anatomy.empties) expect(empty.actions).toBeGreaterThan(0);
  });

  // TARGET: an empty region says what is missing AND what to do (C10).
  // CLOSED: the empty granted region offers `Allow a machine`, which opens the grant form
  // (the accessor's conditional disclosure; the header primary asks for the same form).
  anatomyTest("pass", "access: the empty granted-devices region offers a next step", async () => {
    await openDestination("access");
    const granted = screen.getByRole("main").querySelector("section.workspace-granted");
    expect(granted).not.toBeNull();
    expect(textOf(granted!)).toContain("No machines allowed yet");
    expect(interactivesIn(granted!).length).toBeGreaterThan(0);
  });

  // TARGET: the picker's empty state offers Add a machine / Refresh.
  // CLOSED: the confirmed-empty branch draws Add a machine (Home's enrollment verb) and, when the
  // page offers it, Refresh the list. Both are real callbacks, not labels.
  anatomyTest("pass", "device: the empty picker offers an action", async () => {
    await openDestination("device", { selectMachine: false, devices: "empty" });
    const anatomy = measure("device");
    expect(anatomy.empties.length).toBeGreaterThan(0);
    for (const empty of anatomy.empties) expect(empty.actions).toBeGreaterThan(0);
  });
});

const ERROR_FIXTURE: Record<Dest, Fixture> = {
  home: { devices: "error" },
  machines: { devices: "error" },
  activity: { audit: "error" },
  access: { workspace: "error" },
  device: { devices: "error", selectMachine: false }
};

describe("A6 -- an error notice offers a next step", () => {
  for (const dest of DESTINATIONS) {
    anatomyTest("pass", `${dest}: the error notice carries Retry/Reconnect/Open`, async () => {
      await openDestination(dest, ERROR_FIXTURE[dest]);
      const anatomy = measure(dest);
      expect(anatomy.notices.length).toBeGreaterThan(0);
      for (const notice of anatomy.notices) expect(notice.actions).toBeGreaterThan(0);
    });
  }
});

describe("A7 -- first-screen budget: ≤ 12 interactives, ≤ 4 major blocks", () => {
  for (const dest of DESTINATIONS) {
    // The first screen is geometry and jsdom has none. What is measured is the whole page, an
    // upper bound: passing proves the first screen fits, failing only proves it is not provable
    // from the DOM. The browser gate owns the real 1280x800 measurement.
    // CLOSED for Device: an empty Events strip draws its sentence without a summary, so Device
    // measures 7 interactives / 2 blocks on Terminal.
    anatomyTest(dest === "machines" || dest === "activity" || dest === "access" || dest === "device" ? "pass" : "gap", `${dest}: the page fits the budget`, async () => {
      await openDestination(dest);
      const anatomy = measure(dest);
      expect(anatomy.interactives).toBeLessThanOrEqual(12);
      expect(anatomy.blocks).toBeLessThanOrEqual(4);
    });
  }
});

/**
 * ACTIVITY'S OWN ANATOMY. The A-items above are the shared contract; these pin the Activity lane's
 * closings: the header draws ONE status slot, the page draws one primary per state (the empty
 * record's Connect is the primary in that state, not a second one beside a header action), the
 * primary slot sits in the skeleton order, and there is one main landmark with one current item
 * per landmark.
 */
describe("Activity -- one status, one primary per state, one current per landmark", () => {
  it("draws exactly one [data-slot=status], after the h1 and above the content", async () => {
    await openDestination("activity");
    const main = screen.getByRole("main");
    const statuses = Array.from(main.querySelectorAll('[data-slot="status"]'));
    expect(statuses).toHaveLength(1);
    const h1 = main.querySelector("h1");
    const content = main.querySelector('[data-slot="content"]');
    expect(h1).not.toBeNull();
    expect(content).not.toBeNull();
    expect(
      h1!.compareDocumentPosition(statuses[0]) & Node.DOCUMENT_POSITION_FOLLOWING
    ).not.toBe(0);
    expect(
      statuses[0].compareDocumentPosition(content!) & Node.DOCUMENT_POSITION_FOLLOWING
    ).not.toBe(0);
  });

  it("keeps one main landmark and at most one aria-current in each landmark", async () => {
    await openDestination("activity");
    expect(document.querySelectorAll("main")).toHaveLength(1);
    const main = screen.getByRole("main");
    const landmarks = [
      main,
      ...Array.from(
        main.querySelectorAll("nav, aside, section, [role=region], [role=tabpanel], [role=complementary]")
      )
    ];
    for (const landmark of landmarks) {
      expect(landmark.querySelectorAll("[aria-current]").length).toBeLessThanOrEqual(1);
    }
  });

  it("a populated record draws one primary: the header's pause", async () => {
    await openDestination("activity", { audit: "rows" });
    const anatomy = measure("activity");
    expect(anatomy.primaries).toEqual(["Pause"]);
    expect(anatomy.slots.indexOf("primary")).toBeGreaterThan(anatomy.slots.indexOf("status"));
    expect(anatomy.slots.indexOf("primary")).toBeLessThan(anatomy.slots.indexOf("content"));
  });

  it("a failure in the record makes Review failures the one primary, and it applies the filter", async () => {
    await openDestination("activity", { audit: "failures" });
    expect(measure("activity").primaries).toEqual(["Review failures"]);
    fireEvent.click(screen.getByRole("button", { name: "Review failures" }));
    expect(screen.getByRole("button", { name: "Show every call" })).toBeInTheDocument();
    expect(screen.getByText("Read notes.txt")).toBeInTheDocument();
    expect(screen.queryByText("Listed the plugins")).toBeNull();
  });

  it("a failed read makes Retry the one primary when no empty record offers its own", async () => {
    await openDestination("activity", { audit: "error" });
    const anatomy = measure("activity");
    expect(anatomy.primaries).toEqual(["Retry"]);
    expect(anatomy.slots).toContain("error");
  });

  it("a filtered-empty record keeps a way back: Clear search restores the rows", async () => {
    await openDestination("activity", { audit: "rows" });
    fireEvent.change(screen.getByRole("searchbox", { name: "Search activity" }), {
      target: { value: "zzzz-no-such-call" }
    });
    const clear = await screen.findByRole("button", { name: "Clear search" });
    fireEvent.click(clear);
    expect(screen.getByText("Read notes.txt")).toBeInTheDocument();
  });

  it("the empty record's Connect a client is its one primary, and it opens Connect", async () => {
    await openDestination("activity");
    expect(measure("activity").primaries).toEqual(["Connect a client"]);
    fireEvent.click(
      within(screen.getByRole("main")).getByRole("button", { name: "Connect a client" })
    );
    await waitFor(() =>
      expect(screen.getByRole("dialog", { name: "Connect a client" })).toBeInTheDocument()
    );
  });
});
