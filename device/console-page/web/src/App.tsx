import { useCallback, useEffect, useMemo, useRef, useState, type RefObject } from "react";
import logoUrl from "./logo.svg";
import {
  api,
  HttpError,
  NoAnswer,
  type AuditDay,
  type AuditLine,
  type AuditSource,
  type ConsoleHealth,
  type Device,
  type Session,
  type TokenMeta
} from "./api";
import { copyText } from "./copy";
import { lastHeardMs, shortId } from "./format";
import { retrySentence } from "./logic";
import {
  doorRefusal,
  isServiceUri,
  parseServiceUri,
  serviceNameOf,
  serviceUriSentence,
  type ServiceUriError
} from "./service-uri";
import { recordVitals, type VitalsSample } from "./vitals";
import { AUDIT_WINDOW, AuditTable, type AuditScope } from "./AuditTable";
import { type AuditRange, type RangeFacts } from "./auditTime";
import { auditFailed, type AuditFilter } from "./auditFilter";
import { mergeActivityWindow, type WindowCounts } from "./activityMerge";
import { sameJson } from "./sameJson";
import { activityDaySentence } from "./activitySummary";
import { ActivityTimeline } from "./ActivityTimeline";
import { SegmentedTabs } from "./SegmentedTabs";
import { useJoinMarks } from "./useJoinMarks";
import { machineCounts, mergeMachineRows } from "./machineRows";
import { useFleetRecord } from "./useFleetRecord";
import {
  fleetDay,
  fleetDayNote,
  fleetJournal,
  fleetMachineRows,
  fleetSentence,
  mergeFleetRows
} from "./fleetRecord";
import { useMachineDay } from "./useMachineDay";
import { useMachineRows } from "./useMachineRows";
import { DEVICE_TAB_LABELS, MobileTabBar, PAGE_LABELS, Rail, type DeviceTab, type Page } from "./Rail";
import { PageHeading } from "./PageHeading";
import { Modal } from "./Modal";
import { ConnectSheet, type ConnectSection } from "./ConnectSheet";
import { AccessPage } from "./AccessPage";
import { TerminalWorkspace } from "./TerminalWorkspace";
import type { Grant } from "./terminal";
import { FilesPage } from "./FilesPage";
import { RunsPage } from "./RunsPage";
import { parseRunLink, runLink } from "./run-link";
import { machineFromHash, parseSurfaceHash, surfaceHash } from "./surface-link";
import { navigate, noteAddressChange, useAddressEpoch } from "./navigation";
import { pageVersion } from "./consoleVersion";
import { ScreenPage } from "./ScreenPage";
import { SystemPage } from "./SystemPage";
import { HomePage, type FleetRead } from "./HomePage";
import { useLiveActivity } from "./useLiveActivity";
import { ToolsTab } from "./ToolsTab";
import { DevicePageShell, deviceJournal } from "./DevicePageShell";
import { AccountMenu } from "./AccountMenu";
import { MachineMenu } from "./MachineMenu";
import { MonitorChip } from "./MonitorChip";
import { useMediaQuery } from "./useMediaQuery";
import { getSequentialFocusable, useDialogIsolation } from "./Modal";
import { useTopDialog } from "./dialogStack";
import { LocalApp } from "./local/LocalApp";
import { noteLocalScope } from "./deviceLocal";
import { leaveLocalDoor } from "./localDoor";

/// The selected machine survives a reload. It also rides the address (`?machine=`) when the
/// destination is scoped to one machine (the Device workspace, Activity's window), so a shared
/// link reproduces the same machine; this key is the fallback for a link that does not carry
/// one, and the memory of the machine menu.
const SELECTED_KEY = "summrise.selected.device";

/// The sign-in panel's address. The panel used to be reachable only through Account → Sign out, so a
/// reader told "the sign-in page" had no URL to try; `#signin` draws it (and the sign-out gesture
/// leaves this address behind, audit-39 F6).
const SIGN_IN_HASH = "#signin";

/**
 * How often the fleet list and the token names are read when nothing else asks for them.
 *
 * Exported so the page's tests can drive the fallback instead of guessing its interval. It is a
 * fallback, not the freshness story: see the effect that owns it for what does ask sooner.
 */
export const FLEET_FALLBACK_MS = 60_000;

function readSelectedDevice(): string | null {
  try {
    return localStorage.getItem(SELECTED_KEY);
  } catch {
    return null;
  }
}

function storeSelectedDevice(id: string | null) {
  try {
    if (id === null) localStorage.removeItem(SELECTED_KEY);
    else localStorage.setItem(SELECTED_KEY, id);
  } catch {
    /* a browser that refuses storage still gets a working session, minus the remembered machine */
  }
}

/**
 * One named failure on the shell's banner.
 *
 * `key` is the action, not the sentence: a repeated press during one refusal is the same fact.
 * Replacing the entry by key is the dedupe (audit-38 F2 measured the old banner reading `The console
 * could not read Failed to fetch; Failed to fetch`).
 *
 * `detail` is evidence, never the sentence: the browser's own `Failed to fetch`, or the console's
 * status and code. It is the entry's title, where a curious operator can read it and a sentence
 * cannot present it as the console's words.
 *
 * **THE PAGE OWNS A FAILED READ.** Home, Activity and the Device picker each hold the one statement
 * and the one Retry for the read they draw; a banner for the same read was a second statement of
 * one failure (audit-44 F3). What is left here is an action's refusal — a rename, a remove, an
 * enrollment code, a refused sign-in — which has no page surface below it. The banner has no Retry:
 * the action is the page's own control, and a second button for the same read was audit-40 F4.
 */
type BannerFailure = {
  key: string;
  sentence: string;
  detail?: string;
};

/**
 * What Activity knows about the audit window it is meant to draw.
 *
 * `reading` is before the first answer for this scope, `failed` is a read that did not arrive with
 * the console's reason, and `ready` is a window in hand. The page's sentence and its notice are
 * derived from this, not from `audit.length`: an empty array is both "nothing happened" and
 * "nothing read", and audit-38 F6 measured the page claiming to follow the record it had not read.
 */
type AuditRead =
  | { state: "reading" }
  | { state: "failed"; reason: string }
  | { state: "ready" };

/** The block the day sentence counts: the console's cut plus 24 hours, or the page's own midnights. */
function machineDayBlock(cut: number | null): { from: number; to: number } {
  if (cut !== null) return { from: cut, to: cut + 24 * 60 * 60_000 };
  const start = new Date();
  start.setHours(0, 0, 0, 0);
  const end = new Date(start);
  end.setDate(end.getDate() + 1);
  end.setHours(0, 0, 0, 0);
  return { from: start.getTime(), to: end.getTime() };
}

export function App({ initialSession = null }: { initialSession?: Session | null } = {}) {
  const [session, setSession] = useState<Session | null>(initialSession);
  // Records and pending replies belong to one accepted authentication lifetime, not just a boolean.
  const activitySession = useRef(0);
  const [liveSession, setLiveSession] = useState(0);
  const [devices, setDevices] = useState<Device[]>([]);
  /**
   * The latest `/fleet` read: still reading, failed with its reason, or the list it brought.
   *
   * `devices` alone cannot say which: an empty array is both "no machines" and "nothing read yet",
   * and the fleet page must not turn the second into the first (audit-38 F1). A failed read keeps
   * the last list on screen but marks it stale; only a successful answer sets `ready`.
   */
  const [fleetRead, setFleetRead] = useState<FleetRead>({ state: "reading" });
  // The browser-local history sampled from the fleet reads, one entry per device id.
  // It lives in localStorage; this state is the copy the pages draw.
  const [vitals, setVitals] = useState<Record<string, VitalsSample[]>>({});
  const [audit, setAudit] = useState<AuditLine[]>([]);
  /**
   * The machine whose window is in `audit`; `null` is the fleet's. The page reads a machine's own
   * window when its scope names one: filtering the fleet's newest window in the page lets another
   * machine's newer lines push this machine's older ones out of it.
   */
  const [auditDevice, setAuditDevice] = useState<string | null>(null);
  /** The device the newest read asked for; it differs from `auditDevice` until that read answers. */
  const [auditReadDevice, setAuditReadDevice] = useState<string | null>(null);
  /**
   * The local day's counts, from `/audit/day`, and the scope they answer for.
   *
   * The header counts the day, not the window: the fetched rows are capped at 1,000 and slide, so a
   * count derived from them shrank during the day (the measured 269 against the file's 649). This is
   * the same read the fleet serves as each machine's `today`.
   */
  const [daySummary, setDaySummary] = useState<{
    device: string | null;
    day: AuditDay;
  } | null>(null);
  /**
   * The file the window is read from, from `/audit/source`. It is the same file whatever the scope,
   * so a scope change does not refetch it for a different answer; a failed read leaves `null` and
   * the cap sentence's neighbour draws nothing rather than a guess.
   */
  const [auditSource, setAuditSource] = useState<AuditSource | null>(null);
  /**
   * The audit read's own state, so Activity can say it is reading, that it failed with a reason, or
   * that it is following the record. It is a separate fact from `audit` and `devices`: a slow audit
   * must not hold the fleet back, and a failed one must not leave the page claiming the record.
   */
  const [auditRead, setAuditRead] = useState<AuditRead>({ state: "reading" });
  /**
   * The scope whose window the latest successful read put in hand; `undefined` before any answer.
   * A failed read never moves it, which is how the page tells "no window at all" from "the last
   * window, plus a failed reread".
   */
  const auditAnsweredDevice = useRef<string | null | undefined>(undefined);
  /**
   * Read the audit window again into the page.
   *
   * One function for every reader: the stream's catch-up after a dropped frame or a reconnect, and
   * the scope change. They ask for the same `AUDIT_WINDOW` and the same device scope, so a line the
   * page reads back is the line the stream would have carried; neither can quietly narrow the
   * window while the other widens it.
   *
   * Both reads can overlap. The file only gains lines and both ask for its newest window, so a
   * response from a read that started later is the fresher answer; a response from an older read
   * that lands after it is dropped rather than allowed to reopen a hole the newer read just filled.
   * A failed read never counts as an answer, so it cannot hide an older read that did answer.
   */
  const auditReadStarted = useRef(0);
  const auditReadApplied = useRef(0);
  // The day and the source are read beside the window, but they are not the window: a stream event
  // can refresh them without paying for a thousand rows. Both readers share these generations, so a
  // slower window read cannot land its older day answer over a newer one.
  const dayReadStarted = useRef(0);
  const dayReadApplied = useRef(0);
  // The scope's device as of the latest render; the readers use the ref so none of them can fetch a
  // window the page is not showing.
  const auditWindowDevice = useRef<string | null>(null);
  const rereadAudit = useCallback(async () => {
    const owner = activitySession.current;
    const device = auditWindowDevice.current;
    const generation = ++auditReadStarted.current;
    const dayGeneration = ++dayReadStarted.current;
    setAuditReadDevice(device);
    // A scope with no answer yet is being read, and the page says so. A catch-up over a window
    // already in hand keeps saying it is following: a healthy reread must not blank the sentence.
    if (auditAnsweredDevice.current !== device) setAuditRead({ state: "reading" });
    // One snapshot, three reads: the rows the page draws from the window, the day those rows
    // belong to, and the file both were read from. Asking together keeps the header, the list and
    // the source line on the same clock; the window may be smaller than the day, and that is
    // exactly what the two numbers are allowed to say.
    try {
      const [lines, day, source] = await Promise.all([
        device === null ? api.audit(AUDIT_WINDOW) : api.audit(AUDIT_WINDOW, device),
        // **THE DAY IS A COMPANION FACT TOO (the hundred-and-thirty-first list).** It was read inside
        // the same `Promise.all` without a catch, so an answer the client refuses — a 200 that carries
        // no counts — took the WINDOW with it: a thousand readable rows vanished and the page said
        // `this timeline shows only calls that arrive live`. Rows without a day's count are what the
        // page already draws while a scope is being replaced; no rows because a copy failed is not.
        api.auditDay(device ?? undefined).catch(() => null),
        // The source line is a companion fact, not the window: a failed read here must not fail the
        // rows, and the page then says nothing about the file rather than guessing.
        api.auditSource().catch(() => null)
      ]);
      if (owner === activitySession.current && generation > auditReadApplied.current) {
        auditReadApplied.current = generation;
        auditAnsweredDevice.current = device;
        // A reread answers with fresh objects even when the file has not moved; keeping
        // the old array keeps every memo downstream warm. `sameJson` exits at the first difference,
        // so a changed window is as cheap as it was and an unchanged one costs one scan.
        setAudit((current) => (sameJson(current, lines) ? current : lines));
        setAuditDevice(device);
        // The companions land only when this read is also the newest ask for them: a burst's day
        // read may answer first, and the window's slower answer must not reopen it.
        if (dayGeneration > dayReadApplied.current) {
          dayReadApplied.current = dayGeneration;
          setDaySummary(day === null ? null : { device, day });
          setAuditSource(source);
        }
        setAuditRead({ state: "ready" });
      }
    } catch (cause) {
      // A failed read never counts as an answer, so it cannot hide an older read that did answer.
      // The reason is the page's, and the window already in hand stays where it is.
      if (owner === activitySession.current && generation > auditReadApplied.current) {
        setAuditRead({ state: "failed", reason: describe(cause) });
      }
      throw cause;
    }
  }, []);
  /**
   * The audit's companion facts alone: the day's counts and the file the window is read from.
   *
   * The stream is their clock now, not a timer: every activity event can move the day's count, so
   * the newest event is an invalidation and this is the one read that follows a burst (debounced by
   * its caller). It never touches the thousand-line window - that is `rereadAudit`, for a hole or a
   * reconnect - and it keeps the last good answer when one companion read fails, rather than
   * blanking a count the page already had.
   */
  const rereadDay = useCallback(async () => {
    const owner = activitySession.current;
    const device = auditWindowDevice.current;
    const generation = ++dayReadStarted.current;
    const [day, source] = await Promise.all([
      api.auditDay(device ?? undefined).catch(() => null),
      api.auditSource().catch(() => null)
    ]);
    if (owner !== activitySession.current || generation <= dayReadApplied.current) return;
    dayReadApplied.current = generation;
    if (day !== null) setDaySummary({ device, day });
    if (source !== null) setAuditSource(source);
  }, []);
  // The same index, streamed: what the AI is doing now, not what it did before the last read.
  // `rereadAudit` is how the hook fills the hole a `lagged` frame says the stream left.
  // The local-first page owns its own `/events` feed (LocalApp); the hub page's feed, audit rereads
  // and day reads never run for local scope, so the hub page issues no `/audit` or `/fleet` read.
  const live = useLiveActivity(Boolean(session?.authenticated) && session?.scope !== "local", rereadAudit, liveSession);
  // A reconnect's snapshot replaces the live list, but the lines written while the stream was down
  // are not in it. `recoveries` counts those snapshots, and each one owes exactly one catch-up read
  // of the audit window - the day and the source are its companions.
  const seenRecovery = useRef(0);
  useEffect(() => {
    if (session?.scope === "local") return;
    if (live.recoveries === seenRecovery.current) return;
    seenRecovery.current = live.recoveries;
    void rereadAudit().catch(() => {});
  }, [live.recoveries, rereadAudit, session?.scope]);
  // The day's count moves with every activity event, so the stream is its clock instead of a
  // timer: one debounced companion read follows a burst, and a quiet page reads nothing. The
  // window itself is not reread here - a thousand rows per event would be the poll again, faster.
  useEffect(() => {
    if (!session?.authenticated || session?.scope === "local" || live.lines.length === 0) return;
    const timer = window.setTimeout(() => {
      void rereadDay();
    }, 750);
    return () => window.clearTimeout(timer);
  }, [live.lines, session?.authenticated, session?.scope, rereadDay]);
  // A linked range is read before the sign-in: the fragment is the page's address, and only the
  // Table can show a range, so such a link opens the Table rather than the live timeline.
  const linkedRange = parseSurfaceHash(window.location.hash)?.range ?? null;
  // Activity follows the stream unless the operator paused it: a paused table is a snapshot of the
  // list at that moment, and the lines that arrived since are counted rather than lost.
  const [activityPaused, setActivityPaused] = useState(false);
  const [activityView, setActivityView] = useState<"stream" | "table">(
    linkedRange ? "table" : "stream"
  );
  // The "Clients only" control belongs to the page, not only to the timeline: the choice survives a
  // switch to the table and back. The header stays the day's sentence; the control counts its own
  // fetched window and says so, so the page never makes a second `client calls` claim.
  const [activityClientsOnly, setActivityClientsOnly] = useState(false);
  // The filters live above both views: the timeline's search is the table's tool field and its
  // machine chip is the table's device filter, so switching views cannot drop either of them.
  const [activityFilter, setActivityFilter] = useState<AuditFilter>({
    device: "",
    token: "",
    tool: "",
    status: "all"
  });
  const [activityRange, setActivityRange] = useState<AuditRange | null>(linkedRange);
  // The range's answer, and whether its read failed. A range is its own request: the stream's
  // newest window still feeds the timeline and the day header.
  const [rangeAnswer, setRangeAnswer] = useState<{
    range: AuditRange;
    device: string | null;
    lines: AuditLine[];
    facts: RangeFacts;
  } | null>(null);
  const [rangeError, setRangeError] = useState(false);
  const rangeReadStarted = useRef(0);
  const rangeReadApplied = useRef(0);
  // `null` follows the header's machine, which is the scope the table opens on; after the operator
  // picks a scope or a chip, the choice stays explicit for this page's lifetime.
  const [activityScope, setActivityScope] = useState<AuditScope | null>(null);
  const [frozenActivity, setFrozenActivity] = useState<AuditLine[] | null>(null);
  // Whether the frozen list itself was cut at the cap. The sentence above the rows must describe
  // what is on screen, not what the merge would be if the page were following again.
  const [frozenCapped, setFrozenCapped] = useState(false);
  // Whether the window frozen behind the pause filled the server's limit. A paused page keeps
  // saying what its window is, not what the live window has since become.
  const [frozenAtLimit, setFrozenAtLimit] = useState(false);
  // The window's counts at the freeze, so a paused page keeps the numbers the sentence had, not the
  // numbers the sliding window would give the same list. `null` while following.
  const [frozenCounts, setFrozenCounts] = useState<WindowCounts | null>(null);
  // The day at the pause, so a paused header keeps the numbers the frozen list had. `null` while
  // following; a pause with no day answer yet keeps the header absent rather than inventing one.
  const [frozenDay, setFrozenDay] = useState<{
    device: string | null;
    day: AuditDay;
  } | null>(null);
  // The frozen list's window. The cap sentence and the loading decision describe what is on screen,
  // and a pause keeps the rows it froze even if a scope change fetches another window behind it.
  const [frozenDevice, setFrozenDevice] = useState<string | null>(null);
  // The moment the freeze was taken, so the count is "lines newer than this" rather than a length
  // difference: the fetched window slides, and a difference under-reports once it does.
  const [pausedAt, setPausedAt] = useState<number | null>(null);
  // The merge crosses the wasm JSON boundary with the whole window, so it runs only when one of its
  // two inputs is a different list. It reads nothing else: the limit is the module default.
  const activityWindow = useMemo(
    () => mergeActivityWindow(audit, live.lines),
    [audit, live.lines]
  );
  const activityLines = activityWindow.lines;
  const shownActivity = activityPaused && frozenActivity ? frozenActivity : activityLines;
  const shownCapped =
    activityPaused && frozenActivity ? frozenCapped : activityWindow.capped;
  // The window's limit is the fetch's fact, so a paused page keeps the one it froze with.
  const shownAtLimit =
    activityPaused && frozenActivity ? frozenAtLimit : activityWindow.atLimit;
  // **THE SENTENCE COUNTS WHAT THE LIST DID.** The timeline drops channel boundaries; the table is
  // the audit and draws them. Both withheld repeated keys. The counts come from the same merge the
  // rows do, so the fetched figure cannot disagree with the drawn one.
  const activityCounts: WindowCounts = {
    fetched: activityWindow.fetched,
    drawn: activityWindow.lines.length - activityWindow.boundaries,
    boundaries: activityWindow.boundaries,
    repeats: activityWindow.repeats
  };
  const tableCounts: WindowCounts = {
    fetched: activityWindow.fetched,
    drawn: activityWindow.lines.length,
    boundaries: 0,
    repeats: activityWindow.repeats
  };
  const shownCounts = activityPaused && frozenCounts ? frozenCounts : activityCounts;
  const shownTableCounts =
    activityPaused && frozenCounts && frozenActivity
      ? { ...frozenCounts, drawn: frozenActivity.length, boundaries: 0 }
      : tableCounts;
  const freshActivity =
    activityPaused && pausedAt !== null
      ? activityLines.filter((line) => line.ts_ms > pausedAt).length
      : 0;
  /**
   * **WHERE THE FAILURES CONCENTRATE (the hundred-and-eighty-sixth list).** The header says how many failed; nothing said WHERE. A
   * person reading `51 failed` needs the three tools doing most of it before they can act, and the window already holds them — this
   * groups the failed client exchanges by tool name, newest window, and draws the top three. Each is a button that sets the tool
   * filter AND the failures filter, so the number is one click from its rows (the same two filter fields the controls own).
   */
  const failureTools = (() => {
    const counts = new Map<string, number>();
    for (const line of shownActivity) {
      if (!auditFailed(line)) continue;
      const name = line.tool ?? "";
      if (name === "") continue;
      counts.set(name, (counts.get(name) ?? 0) + 1);
    }
    return [...counts.entries()].sort((a, b) => b[1] - a[1]).slice(0, 3);
  })();
  const pauseActivity = () => {
    if (activityPaused) {
      setActivityPaused(false);
      setFrozenActivity(null);
      setFrozenCapped(false);
      setFrozenAtLimit(false);
      setFrozenCounts(null);
      setFrozenDay(null);
      setFrozenDevice(null);
      setPausedAt(null);
    } else {
      setPausedAt(Date.now());
      setFrozenActivity(activityLines);
      setFrozenCapped(activityWindow.capped);
      setFrozenAtLimit(activityWindow.atLimit);
      setFrozenCounts(activityCounts);
      setFrozenDay(daySummary);
      setFrozenDevice(auditDevice);
      setActivityPaused(true);
    }
  };
  // The operator's permanent tokens, fetched so the audit can name the token behind a call and
  // Connect can list what exists. Empty when the console would not answer: the table falls back to
  // record ids.
  const [tokens, setTokens] = useState<TokenMeta[]>([]);
  // The rail names a client by the operator's token name, and falls back to the record's short id
  // when the list is absent or does not know it.
  const tokenNames = useMemo(
    () => new Map(tokens.map((entry) => [entry.id, entry.name])),
    [tokens]
  );
  // A run link in the fragment survives a reload (and the sign-in a reload needs). It names the
  // machine as well as the run, because a run id is only unique on its device.
  const [initialRun] = useState(() => parseRunLink(window.location.hash));
  // The machine is read once, before the fragment: the two retired rail destinations only become the
  // machine's Tools tab when there is a machine to put them under.
  // The address wins over the remembered machine: a link that names one must open it, or a
  // shared device surface would silently land on the receiver's last selection.
  const [initialSelected] = useState<string | null>(
    () => initialRun?.deviceId ?? machineFromHash(window.location.hash) ?? readSelectedDevice()
  );
  // **A TRAY REQUEST IS CONSUMED, NOT REMEMBERED.** Each one-shot fragment the page reads gets a new
  // nonce, and the child effect that handles it is keyed by that nonce: the same fragment arriving
  // again is a new object even when the kind or the URL is unchanged.
  const requestNonce = useRef(0);
  const [initialSurface] = useState(() =>
    parseSurfaceHash(window.location.hash, { machineSelected: initialSelected !== null })
  );
  const [page, setPage] = useState<Page>(() =>
    initialRun ? "device" : (initialSurface?.page ?? "home")
  );
  const [tab, setTab] = useState<DeviceTab>(() =>
    initialRun ? "runs" : (initialSurface?.page === "device" ? initialSurface.tab ?? "terminal" : "terminal")
  );
  // Screen's second view is addressable: `#device/screen/browser` (and `#device/browser`) opens it,
  // and the Screen header's switch writes it back. It is not a sixth Device tab.
  const [screenView, setScreenView] = useState<"desktop" | "browser">(() =>
    initialSurface?.page === "device" && initialSurface.tab === "screen"
      ? initialSurface.view ?? "desktop"
      : "desktop"
  );
  const [openTool, setOpenTool] = useState<string | null>(
    initialSurface?.page === "device" && initialSurface.tab === "tools"
      ? initialSurface.tool ?? null
      : null
  );
  /**
   * The tray's one-shot terminal request: the Connect dialog's kind. It is consumed by the
   * workspace's effect (which clears it through `onNewSessionHandled`), never written to the
   * address, and replaced by every fragment that names another request.
   */
  const [newSession, setNewSession] = useState<{
    kind: "local" | "ssh" | "serial";
    nonce: number;
  } | null>(() =>
    initialSurface?.newSession
      ? { ...initialSurface.newSession, nonce: ++requestNonce.current }
      : null
  );
  /** The tray's one-shot browser request: the address to prefill. View only, consumed like above. */
  const [openBrowser, setOpenBrowser] = useState<{ url: string; nonce: number } | null>(() =>
    initialSurface?.openBrowser
      ? { ...initialSurface.openBrowser, nonce: ++requestNonce.current }
      : null
  );
  /**
   * The tray's one-shot anchor request: bring the Machine tab's update card into view. The page
   * that owns the anchor consumes it (`onAnchorRevealed`), and a manual navigation away from the
   * tab drops it, so re-entering the tab by hand never scrolls a second time.
   */
  const [revealAnchor, setRevealAnchor] = useState<{ anchor: "updates"; nonce: number } | null>(
    () =>
      initialSurface?.anchor
        ? { anchor: initialSurface.anchor, nonce: ++requestNonce.current }
        : null
  );
  const [selected, setSelected] = useState<string | null>(initialSelected);
  const mainRef = useRef<HTMLElement>(null);
  const navigationRef = useRef<HTMLElement>(null);
  const navigationLayerRef = useRef<HTMLDivElement>(null);
  const navigationTrigger = useRef<HTMLButtonElement>(null);
  const [navigationOpen, setNavigationOpen] = useState(false);
  const navigationReturnFocus = useRef<HTMLElement | null>(null);
  const closeNavigation = useCallback(() => {
    navigationReturnFocus.current = navigationTrigger.current;
    setNavigationOpen(false);
  }, []);
  // Unmounted drawer effects remove inert before this update effect returns focus to the header.
  useEffect(() => {
    if (navigationOpen) return;
    const target = navigationReturnFocus.current;
    navigationReturnFocus.current = null;
    if (target?.isConnected) target.focus();
  }, [navigationOpen]);
  const mounted = useRef(false);
  // A run id handed from Activity to Runs; RunsPage consumes it once and clears it.
  const [runsFocus, setRunsFocus] = useState<string | null>(initialRun?.runId ?? null);
  /**
   * Whether the address names the sign-in panel. A successful sign-in returns to the workspace.
   */
  const [signInRoute, setSignInRoute] = useState(
    () => window.location.hash === SIGN_IN_HASH
  );
  /**
   * The shell's named failures, one entry per read and replaced by that read's next failure.
   *
   * THE OLD STATE WAS ONE STRING OF RAW CAUSES: `The console could not read Failed to fetch`, and
   * two failed reads joined with `; ` (audit-38 F2). A failure now carries its subject, the
   * browser's text only as the entry's title; the page's notice owns the one Retry.
   */
  const [failures, setFailures] = useState<BannerFailure[]>([]);
  const [busy, setBusy] = useState(false);
  const [enrolling, setEnrolling] = useState(false);
  const [tokenInput, setTokenInput] = useState("");
  const [renaming, setRenaming] = useState<Device | null>(null);
  const [removing, setRemoving] = useState<Device | null>(null);
  const [connect, setConnect] = useState<{
    section: ConnectSection;
    device: Device | null;
  } | null>(null);
  /** The token a record named, handed to Access for one open of its row. */
  const [accessFocusTokenId, setAccessFocusTokenId] = useState<string | null>(null);
  /** Bumped when the Connect sheet closes: a mint there changes the registry Access owns. */
  const [accessRevision, setAccessRevision] = useState(0);
  // The token focus is one visit's context: leaving Access forgets it, so a later visit does not
  // keep a row marked as the one a record sent the operator to.
  useEffect(() => {
    if (page !== "access") setAccessFocusTokenId(null);
  }, [page]);
  const [draftName, setDraftName] = useState("");
  const [notice, setNotice] = useState<string | null>(null);
  const [code, setCode] = useState<{ code: string; expires_at_ms: number } | null>(null);
  const [grantGeneration, setGrantGeneration] = useState(0);
  /** True when the console refused a call on the session in force, so the recovery panel is offered above the live tabs. */
  const [grantStale, setGrantStale] = useState(false);
  const [consoleVersion, setConsoleVersion] = useState<string | null>(null);
  /**
   * The console's own answer at `/health`, kept for the facts the page draws beyond the version
   * label: the presence window, the epoch credential's life and the control-delivery counts.
   * Null until the first read lands; every member of an older answer is absent, never a zero.
   */
  const [consoleHealth, setConsoleHealth] = useState<ConsoleHealth | null>(null);
  /**
   * Whether this console advertises the service-URI capability (`/health`'s
   * `features.service_uri`). Until it answers, the page takes the older path: a service
   * selection is handed up as the bare name, which every console has always accepted.
   */
  const [serviceUriCapability, setServiceUriCapability] = useState(false);
  /**
   * **A TAB FROM BEFORE THE DEPLOY IS TOLD SO (the hundred-and-ninety-ninth list).** Measured: three console-originated refusals in one
   * audit window (`monitor.add`, `memory.list`, `monitor.status`), all from a page whose build had already been fixed. The page's own
   * stamped version against `/health`'s answer is enough — no second read, no new poll.
   */
  const ownBuild = pageVersion();
  const newerBuild = ownBuild !== null && consoleVersion !== null && consoleVersion !== ownBuild ? consoleVersion : null;
  // **THE COMPARISON HAS TO KEEP HAPPENING.** `/health` is read on a session probe, which a tab that stays open does not repeat: the
  // banner would only ever appear on a page loaded after the deploy, which is the page that does not need it. One cheap read a
  // minute keeps the label right and lets an old tab notice it is old.
  useEffect(() => {
    if (session?.scope === "local" || ownBuild === null) return;
    let current = true;
    const check = async () => {
      try {
        const health = await api.health();
        if (current) {
          setConsoleVersion(health.version);
          setConsoleHealth(health);
        }
      } catch {
        /* the label keeps its last answer; a failed read is not news about the build */
      }
    };
    const timer = window.setInterval(() => void check(), 60_000);
    return () => {
      current = false;
      window.clearInterval(timer);
    };
  }, [ownBuild, session?.scope]);
  /** When this console process began, from `/health`'s uptime; null until the answer lands. */
  const [consoleStartedAt, setConsoleStartedAt] = useState<number | null>(null);
  const phone = useMediaQuery("(max-width: 639px)");
  /**
   * The selection as the page reads it: a machine id or bare service name, or a v1 namespace
   * address (`mcp://<service>`), read by the shared parser.
   *
   * A `://` value is an address attempt, never a bare name (ADR `arch-a3-namespace-design.md`
   * D9): an unknown scheme, a reserved part or the wrong door is a refusal the page states, and
   * the authority is not looked up as a machine. A value without the marker is the legacy
   * argument, byte for byte (D11).
   */
  const selectionRead = selected === null ? null : parseServiceUri(selected);
  const selectionUri = selectionRead !== null && isServiceUri(selectionRead) ? selectionRead : null;
  const selectionError: ServiceUriError | null =
    selectionRead === null
      ? null
      : isServiceUri(selectionRead)
        ? doorRefusal(selectionRead, "device")
        : selectionRead;
  const selectionRefused = selectionError !== null;
  /** The service name (or bare argument) the selection resolves; null when the page refuses it. */
  const selectionName =
    selectionRead === null ? selected : selectionUri !== null && !selectionRefused ? selectionUri.name : null;
  /**
   * The selection is a device argument: a machine id, a service name, or their v1 address.
   *
   * A service name resolves only when ONE machine in the fleet offers it. Two holders are the
   * console's `AmbiguousService` refusal, so the page keeps no chosen machine rather than guessing
   * one; the picker states the refusal and the Activity notice names it. A name no machine offers
   * falls through to the stale-selection fallback below. An address's authority is a service,
   * never a machine id, even when it is spelled like one (ADR D4).
   */
  const chosenById =
    selectionRead === null && selectionName !== null
      ? devices.find((device) => device.id === selectionName) ?? null
      : null;
  const serviceHolders =
    selectionName === null
      ? []
      : devices.filter((device) => device.services?.includes(selectionName));
  const chosen = chosenById ?? (serviceHolders.length === 1 ? serviceHolders[0] : null);
  // The grant keys on this id, not on `chosen`: /fleet answers with new objects each poll, and the
  // grant must keep its identity across them (only a machine change or Reconnect renews it).
  const chosenId = chosen?.id ?? null;
  const selectionAmbiguous =
    selectionName !== null && chosenById === null && serviceHolders.length > 1;
  /**
   * A selected id the fleet answered without is not a machine: it is a stale bookmark, or one the
   * fleet row's Remove ended. Home and Device already fall back (the fleet page, the picker) by
   * drawing `chosen === null`; Activity kept the id as its scope and drew it as `unknown machine ·
   * <hex>` (audit-38 F8). The fallback is the same everywhere; only the sentence is Activity's,
   * because that is the page whose filter used to stand for a machine.
   *
   * It waits for a successful `/fleet`: while that read is pending or failed the list in hand is
   * not proof the id is gone, and the wrong fallback would be worse than the stale filter. A
   * service name is not gone while a machine still registers it (ambiguity is its own state).
   */
  const selectedGone =
    selectionName !== null &&
    !selectionRefused &&
    fleetRead.state === "ready" &&
    chosenById === null &&
    serviceHolders.length === 0;
  // The selection Activity may act on: a machine id, never a service name (a service resolves to
  // its one holder, and an ambiguous name is no selection). A gone id is no selection either.
  const activeDevice =
    selectedGone || selectionAmbiguous || selectionRefused
      ? null
      : chosenId ?? (selectionRead === null ? selected : null);
  // Selection and authority reach every workspace in the same render. Fleet reads keep the
  // same grant object; only a machine change or an explicit Reconnect renews its identity.
  // A service selection reaches `/mcp` as its one holder's id: the operator route resolves machine
  // ids only, so the page resolves the service itself rather than sending a name the route would
  // answer as an unknown device. An ambiguous name has no grant at all.
  // A URI is not a device id: without a resolved holder there is no grant, where a bare argument
  // keeps its old fallback (the id itself, which the grant's own guard then checks).
  const grantDevice = chosenId ?? (selectionRead === null ? selected : null);
  const grant = useMemo<Grant | null>(
    () =>
      selected === null || selectionAmbiguous || selectionRefused || grantDevice === null
        ? null
        : { deviceId: grantDevice, envelope: null },
    [selected, grantDevice, selectionAmbiguous, selectionRefused, grantGeneration]
  );
  // The scope defaults to the chosen machine and follows it while it stays implicit; the timeline
  // shows the same device the table is applying, so neither view can silently disagree. No machine
  // is "All machines", even if an earlier scope choice named one: a fallback cannot keep a control
  // pressed for a machine that is not there.
  const activityScopeNow: AuditScope =
    activeDevice === null ? "all" : (activityScope ?? "machine");
  const activityMachine =
    activityScopeNow === "machine" && activeDevice ? activeDevice : activityFilter.device;
  // THE SCOPE IS THE WINDOW. The rows are narrowed to this machine, and when there is one the read
  // asks the console for that machine's newest lines rather than filtering the fleet's window: with
  // `limit` 3, a machine's six older lines can sit entirely behind another machine's eight newer ones.
  const auditScopeDevice = activityMachine === "" ? null : activityMachine;
  auditWindowDevice.current = auditScopeDevice;
  // The answer in hand is the current range's, for the current machine's scope. Until it lands the
  // table reads rather than drawing the previous range's rows under the new range's sentence.
  const rangeInHand =
    activityRange !== null &&
    rangeAnswer !== null &&
    rangeAnswer.range.from === activityRange.from &&
    rangeAnswer.range.to === activityRange.to &&
    rangeAnswer.device === auditScopeDevice;
  // The range is a read of its own: it is the Table's window, not the live window the stream keeps
  // fresh. A change of range or of machine scope is a new request; the same one is not repeated on
  // every read, because its two moments are fixed and the file behind it only grows at the end.
  const readRange = useCallback(async (range: AuditRange) => {
    const owner = activitySession.current;
    const device = auditWindowDevice.current;
    const generation = ++rangeReadStarted.current;
    try {
      const answer = await api.auditRange(range, device ?? undefined, AUDIT_WINDOW);
      if (owner === activitySession.current && generation > rangeReadApplied.current) {
        rangeReadApplied.current = generation;
        setRangeAnswer({
          range,
          device,
          lines: answer.lines,
          facts: {
            since_ms: answer.since_ms,
            bounded: answer.bounded,
            scan_limit: answer.scan_limit,
            at_limit: answer.at_limit
          }
        });
        setRangeError(false);
      }
    } catch {
      if (owner === activitySession.current && generation > rangeReadApplied.current) {
        rangeReadApplied.current = generation;
        setRangeAnswer(null);
        setRangeError(true);
      }
    }
  }, []);
  useEffect(() => {
    if (!session?.authenticated || session?.scope === "local" || activityRange === null) {
      setRangeAnswer(null);
      setRangeError(false);
      return;
    }
    setRangeError(false);
    void readRange(activityRange);
  }, [session?.authenticated, session?.scope, activityRange, auditScopeDevice, readRange]);
  const deviceName = (id: string) =>
    devices.find((device) => device.id === id)?.name ?? shortId(id);
  const auditReadingName = auditScopeDevice === null ? null : deviceName(auditScopeDevice);
  // The rows in hand belong to a machine the scope no longer names. The views say what is happening
  // in one line instead of drawing another window's rows under the new scope. A fleet window is not
  // another machine's: it contains every machine's newest lines, so narrowing it locally is still
  // an answer from a window that includes the scope.
  const auditReadingOther =
    !activityPaused && auditDevice !== null && auditDevice !== auditScopeDevice;
  // The scope's own read failed: the old window still cannot be drawn under the new scope, but the
  // list must not keep saying it is reading it. The page's notice states the failure.
  const auditScopeReadFailed = auditReadingOther && auditRead.state === "failed";
  // A paused list keeps its own window, so its cap sentence names the machine it was frozen from.
  const shownWindowDevice = activityPaused && frozenActivity ? frozenDevice : auditDevice;
  const shownWindowName = shownWindowDevice === null ? null : deviceName(shownWindowDevice);
  // **THE HEADER COUNTS THE DAY, NOT THE WINDOW IT IS SHOWING.** The rows are a 1,000-line slice
  // that slides; the day is `/audit/day`'s read, the same one the fleet serves as `today`. A paused
  // page counts the day it froze. A scope being replaced is not described: the old scope's day is
  // not the new one's, so the sentence is absent until the new answer arrives. The chip's subset
  // gets the hub's sentence: the day's client calls and failures, with nothing the chip has hidden.
  const shownDay = activityPaused
    ? frozenDay
    : daySummary !== null && daySummary.device === auditScopeDevice
      ? daySummary
      : null;
  // **THE LABELS CUT WHERE THE COUNT CUT (the forty-fourth list).** The timeline used to group its
  // rows at the BROWSER's midnight, so a reader whose zone differed from the console host's saw a
  // `Today` label over an interval the day line had not counted. The answer names its midnight; the
  // page hands it to the labels. No answer (a failed read) falls back to the browser's own day.
  const shownDayStartMs = shownDay !== null ? shownDay.day.day_start_ms ?? null : null;
  /**
   * **THE MACHINE'S OWN DAY (round 12).** A client may call the machine directly, and the console's
   * day sentence counts only its audit. A page of rows is not a day, so the machine is asked for the
   * day's counts, and its `loopback` calls are added to the sentence with a clause that names them.
   * The block is the one the labels index: the console's cut plus 24 hours, or the page's own
   * midnights when the answer names no cut.
   */
  // Recomputed on every render (two `Date`s): the fallback block must move at midnight, and a memo
  // keyed on the cut alone would pin the mount day until a new day answer arrived.
  const machineDayRange = machineDayBlock(shownDayStartMs);
  /**
   * **THE FLEET'S RECORD (round 13).** A fleet window spans machines, so no single journal answers
   * for it: it drew only the console's rows and counted only the console's audit. The page now asks
   * the online machines the fleet names — bounded, one newest page and one day each, per 30 s — and
   * the merge adds the calls only their journals hold. The header describes the fleet only while no
   * machine is in it; a paused page keeps describing the window it froze, and the fan-out waits for
   * a day answer so the block it asks is the block the labels count.
   */
  // **THE FAN-OUT COSTS SOMETHING, SO IT RUNS WHERE THE RECORD IS DRAWN (round 13's review).** The
  // fleet's records are Activity's rows; Home's fleet table and the Device picker never draw them,
  // and a page that asked from there would write journal events for a record nobody is looking at.
  const fleetWindow = page === "activity" && shownWindowDevice === null && shownDay !== null;
  const fleet = useFleetRecord(
    fleetWindow ? devices : [],
    fleetWindow ? machineDayRange.from : null,
    fleetWindow ? machineDayRange.to : null
  );
  // **A PAUSED HEADER COUNTS THE DAY IT FROZE.** The machine's day is asked for the device the header
  // describes, not the scope a paused page has since been pointed at; its cached answer keeps the
  // frozen sentence whole.
  const machineDayDevice = activityPaused && frozenActivity ? frozenDevice : auditScopeDevice;
  const machineDay = useMachineDay(
    machineDayDevice,
    machineDayDevice === null ? null : machineDayRange.from,
    machineDayDevice === null ? null : machineDayRange.to
  );
  // The header describes the window it froze; a new scope's day must not be merged into it.
  const machineDayForHeader =
    shownWindowDevice === machineDayDevice ? machineDay : { state: "idle" as const, answer: null, error: null };
  const machineDirectDay = useMemo(() => {
    const answer = machineDayForHeader.answer;
    if (machineDayForHeader.state !== "read" || answer === null) return null;
    if (answer.unknown || !answer.journal) return null;
    return {
      calls: answer.calls.loopback.calls,
      failed: answer.calls.loopback.failed,
      more: answer.more
    };
  }, [machineDayForHeader]);
  /**
   * **THE FLEET'S DAY IS THE SUM OF THE MACHINES THAT ANSWERED (round 13).** Its `loopback` calls
   * are client calls the console's audit never held, and the machines that could not be asked make
   * the number a floor — `unread` is why the clause says "at least" even when no scan was cut.
   */
  const fleetDirectDay = useMemo(() => {
    if (!fleetWindow) return null;
    const day = fleetDay(fleet.reads, fleet.plan);
    if (day === null) return null;
    return {
      calls: day.calls,
      failed: day.failed,
      more: day.more,
      scope: "fleet" as const,
      unread: day.unread
    };
  }, [fleetWindow, fleet.reads, fleet.plan]);
  const directDay = fleetWindow ? fleetDirectDay : machineDirectDay;
  /**
   * **A DAY THE MACHINE COULD NOT COUNT IS NOT A ZERO.** If the machine answered `unknown` or the
   * read failed, the sentence keeps the console's numbers and the page says the direct calls were
   * not counted, with the console's reason. A machine with no journal says nothing: its day is
   * complete in the console's audit.
   */
  const machineDayUnread =
    !fleetWindow &&
    directDay === null &&
    machineDayDevice !== null &&
    // The sentence describes the window the header is showing; a paused header's device is the frozen
    // one, so its own failed day read still annotates its own sentence.
    shownWindowDevice === machineDayDevice &&
    (machineDayForHeader.state === "failed" ||
      (machineDayForHeader.state === "read" && machineDayForHeader.answer?.unknown === true));
  const machineDayNote =
    machineDayUnread
      ? `The machine's direct calls were not counted: ${
          machineDayForHeader.error ?? "this machine did not answer for its journal"
        }.`
      : null;
  /**
   * **A FLEET DAY IS A FLOOR WHEN A MACHINE WAS NOT COUNTED.** The note counts the machines whose
   * direct calls the number does not hold (a failed or `unknown` day, an offline machine, one past
   * the cap) and is silent while a read is in flight: the footer names them, once.
   */
  const fleetDayMissing = fleetWindow ? fleetDayNote(fleet.reads, fleet.plan) : null;
  const dayNote = fleetWindow ? fleetDayMissing : machineDayNote;
  const activityCount =
    shownDay !== null && !auditReadingOther
      ? activityDaySentence(shownDay.day, directDay)
      : null;

  /**
   * Whether a successful window for the current scope is in hand. The day's counts are optional
   * companion facts: their failure cannot turn rows already read into an unread window. A failed
   * reread keeps the last successful window and the scope it answered for.
   */
  const auditHaveWindow =
    auditAnsweredDevice.current === auditScopeDevice && auditDevice === auditScopeDevice;
  /**
   * The page's one statement of a failed audit read, with the one Retry beside it. It names the
   * failure in the console's words and then what the page can still show; the cause is the title.
   * The shell banner no longer says the same failure again (audit-44 F3).
   */
  const auditFailedNotice =
    auditRead.state === "failed"
      ? auditHaveWindow
        ? "The console could not read the audit; the rows below are the last read, and calls that arrive live are added to them."
        : "The console could not read the audit; this timeline shows only calls that arrive live."
      : null;
  /** No window is in hand: the page's subtitle says so, and the list may not claim emptiness. */
  const auditUnread = auditRead.state !== "ready" && !auditHaveWindow;
  // A scope change already has the timeline's own "Reading <machine>'s window…" line; the page's
  // first read is the one that has no other loading surface.
  const auditReadingFirst =
    auditRead.state === "reading" && auditUnread && !auditReadingOther;

  /**
   * **THE JOIN IS ASKED, NOT GUESSED (the ledger's third item).** Each proxied call is written twice —
   * this console's audit line and the machine's own `call.started`/`call.finished|denied` pair — and
   * one `trace.call` names both. The page asks the machine about the traces this window is drawing; a
   * row whose other half the journal no longer holds is marked, and a row the console could not check
   * is marked with nothing at all.
   *
   * The scope decides what can be asked. A fleet window spans machines, so no single journal answers
   * for it and the hook asks nothing: every row is then `unknown`, which is the truth. The paused list
   * is the window it was frozen with, so it keeps asking about that one.
   */
  const join = useJoinMarks(auditScopeDevice, shownActivity);
  /**
   * **THE MACHINE'S OWN WINDOW (round 8).** The console's audit is what came through the proxy. A call
   * the machine ran on its own — the panel's, a mesh peer's, a direct loopback client's — is written
   * only in its journal, and after a reload the page drew nothing of it. The hook reads that window,
   * and the merge adds what the console does not already hold: the richer console row always wins the
   * same call, so one call is still one row. `loadOlder` pages deeper into the same journal (round
   * 10): the newest 200 rows are minutes on a busy machine, and the footer offers the rest.
   */
  const machineRead = useMachineRows(auditScopeDevice, auditReadingName);
  const fleetRows = useMemo(() => fleetMachineRows(fleet.reads), [fleet.reads]);
  const machineLines = useMemo(
    () =>
      fleetWindow
        ? mergeFleetRows(shownActivity, fleetRows)
        : mergeMachineRows(shownActivity, machineRead.rows),
    [fleetWindow, shownActivity, fleetRows, machineRead.rows]
  );
  // The difference is exactly the machines' contribution: the merge keeps every console row and only
  // ever drops a machine row as the duplicate of one.
  const machine = machineCounts(machineRead, machineLines.length - shownActivity.length);
  const fleetLine = fleetWindow
    ? fleetSentence(fleet.reads, fleet.plan, machineLines.length - shownActivity.length)
    : null;
  /**
   * The header's line, or none. A failed read has no state sentence of its own: the banner names
   * the failure and the notice says what the page can still show, so `The audit could not be read.`
   * was the banner's sentence in another voice (audit-40 F4). A pause or a dropped-lines warning is
   * still the page's own fact and keeps its line.
   */
  const activityStatus: string | null =
    live.lagged > 0
      ? `${live.lagged} records were dropped while this tab was behind; rereading`
      : activityPaused
        ? "View paused — the stream is still running; Resume shows what arrived."
        : auditRead.state === "failed"
          ? null
          : auditReadingFirst
            ? // **THE HEADER SAYS WHAT IS HAPPENING; THE BODY RESERVES THE SHAPE (the eightieth list).**
              // This sentence used to be the page's only loading state, drawn a second time as a paragraph
              // where the record goes. The skeleton's live label carries the read now, so the header says
              // the same thing in one word rather than the page saying it twice.
              "Reading the audit…"
            : live.state === "live"
              ? "Following the console's audit as it is written."
              : live.state === "offline"
                ? "The live stream is down; this is the last read."
                : "Opening the live stream.";

  /**
   * Record a failure by its read. A repeat replaces the read's entry in place, so an outage's many
   * polls show one banner and a new cause does not stack a second one.
   */
  const reportFailure = useCallback((failure: BannerFailure) => {
    setFailures((current) => {
      const index = current.findIndex((entry) => entry.key === failure.key);
      if (index === -1) return [...current, failure];
      const next = current.slice();
      next[index] = failure;
      return next;
    });
  }, []);

  /** The read answered: its banner has nothing left to say. Other reads' entries are untouched. */
  const clearFailure = useCallback((key: string) => {
    setFailures((current) =>
      current.some((entry) => entry.key === key)
        ? current.filter((entry) => entry.key !== key)
        : current
    );
  }, []);

  /**
   * /session is this page's first read: its failure is a subject like any other, and the login
   * card's `Try again` is its retry.
   */
  const reportProbeFailure = useCallback(
    (cause: unknown) => {
      reportFailure({
        key: "console",
        sentence: "The console could not read its own state.",
        detail: describe(cause)
      });
    },
    [reportFailure]
  );

  // The operator's session is the credential. Selecting a machine starts a session-scoped grant
  // (no envelope); `/mcp` treats an absent grant as full operator authority on that device, so every
  // workspace tab opens without a consent form. The legacy signed-grant path stays on the server for
  // existing clients; the page mints a grant only for an AI client, in Connect, where consent is the
  // point.
  useEffect(() => {
    setGrantStale(false);
  }, [selected]);

  // Retire records synchronously before another identity can start reads. The success watermarks
  // remain request-order guards within a session; they are not authentication lifetimes.
  const retireActivitySession = useCallback(() => {
    activitySession.current += 1;
    setLiveSession(activitySession.current);
    setAudit([]);
    setAuditRead({ state: "reading" });
    auditAnsweredDevice.current = undefined;
    setAuditDevice(null);
    setAuditReadDevice(null);
    setDaySummary(null);
    setAuditSource(null);
    setActivityPaused(false);
    setFrozenActivity(null);
    setFrozenCapped(false);
    setFrozenAtLimit(false);
    setFrozenCounts(null);
    setFrozenDay(null);
    setFrozenDevice(null);
    setPausedAt(null);
    setActivityRange(null);
    setRangeAnswer(null);
    setRangeError(false);
    setTokens([]);
  }, []);

  // Ask who we are first, then ask for data. Fetching the device list before knowing whether there is
  // a session earns two 401s on every cold load — visible in the browser console as failures that are
  // not failures, and exactly the noise that hides a real one later.
  /**
   * The fleet list and the token names, each answering for itself.
   *
   * This is what a sampler may still ask for, and only these two: neither has a stream event yet
   * (see the fleet/token effect below), while `/audit` is owned by `/events` and is deliberately
   * absent - a timer over it was the duplicate read this page removed.
   */
  const readFleet = useCallback(async () => {
    const owner = activitySession.current;
    // EACH STREAM ANSWERS FOR ITSELF, AND LANDS WHEN IT ANSWERS. A failed /audit must not turn the
    // fleet into "0 devices" or Activity into "no calls": the last known values stay, and each failed
    // read keeps its own named banner. Nor may a SLOW /audit hold /fleet back: audit-38 F6 measured
    // known machines drawn as "unknown machine · <hex>" and the selected header missing because the
    // page waited for every read before drawing any of them.
    const fleetAnswer = api.devices().then(
      (list) => {
        if (owner !== activitySession.current) return;
        // Same reason as the audit window: `/fleet` is a fresh list each poll, and an unchanged
        // fleet should not invalidate the pages that memoise on it.
        setDevices((current) => (sameJson(current, list) ? current : list));
        setFleetRead({ state: "ready", at: Date.now() });
        // The poll is the only sampler; the stored last timestamp enforces the 30 s cadence.
        // Sampling after a successful fleet fetch is what keeps an offline device from adding a
        // stale point.
        setVitals(recordVitals(list, Date.now()));
      },
      (reason) => {
        if (owner !== activitySession.current) return;
        // The last list stays on screen: it is still the console's knowledge. The read state is what
        // keeps it from being drawn as an empty fleet, and the reason is what the page can say.
        // THE PAGE SAYS IT: Home and the Device picker own the one statement and the one Retry
        // (audit-44 F3); the banner does not repeat a read's failure.
        setFleetRead({ state: "failed", reason: describe(reason) });
      }
    );
    await fleetAnswer;
  }, []);
  const readTokens = useCallback(async () => {
    const owner = activitySession.current;
    const tokensAnswer = tokensOrEmpty().then((list) => {
      if (owner === activitySession.current) setTokens(list);
    });
    await tokensAnswer;
  }, []);
  const refreshFleetAndTokens = useCallback(async () => {
    await Promise.all([readFleet(), readTokens()]);
  }, [readFleet, readTokens]);

  // A boot, the notice's Retry and a write's follow-up read: every read the page owns, once.
  // `rereadAudit` owns the audit read state; Activity derives its one statement and Retry from it.
  // Its rejection is already the page's fact, so this copy is answered and dropped.
  const refreshData = useCallback(async () => {
    await Promise.all([refreshFleetAndTokens(), rereadAudit().catch(() => {})]);
  }, [refreshFleetAndTokens, rereadAudit]);

  /**
   * A scope change is a new window, so it is a new read — through the same reader the lag catch-up
   * uses, with the scope's device. `auditReadDevice` is the read already in
   * hand or in flight; when it already names this scope there is nothing to fetch.
   *
   * It is declared after `refreshData` because the notice's Retry is that reader: a retry answers
   * both reads and clears each banner its answer settles.
   */
  useEffect(() => {
    if (!session?.authenticated || session.scope === "local") return;
    if (auditReadDevice === auditScopeDevice) return;
    // The page's notice derives from `auditRead`; a rejected promise still needs its handler.
    rereadAudit().catch(() => {});
  }, [session?.authenticated, session?.scope, auditScopeDevice, auditReadDevice, rereadAudit]);

  const probe = useCallback(async () => {
    const owner = activitySession.current;
    // /session decides the page; /health only labels the console's build. Waiting for both meant a
    // console whose /health failed could never render, even with a valid session.
    const state = await api.session();
    if (owner !== activitySession.current) return;
    setSession(state);
    // The scope signal the reused device-local components read (deviceLocal.ts): the local-first
    // entry has no panel bootstrap, so `/session` `scope: "local"` is what marks the local origin.
    noteLocalScope(state.scope === "local" ? "local" : "hub");
    if (state.scope !== "local") leaveLocalDoor();
    // A fresh answer to /session starts a clean page: the previous session's failures do not stand
    // over this one. The read failures `refreshData` reports below are this session's, and stay.
    setFailures([]);
    if (!state.authenticated) return;
    // A fresh session starts a fresh read: the previous session's failure must not stand over it.
    // Those reads are hub-only (`/fleet`, `/tokens`, `/audit`): a local-scope entry serves this
    // device only and mounts none of them, so it does not ask. The local page lane owns the
    // device-local reads; Access consumes the same scope signal and hides itself.
    // Start `/health` with those reads, not after them: it advertises `features.assertion`, and a
    // child's first `/mcp` (e.g. the monitor chip's `monitor.list`) can fire while `/fleet`,
    // `/tokens` or `/audit` are still in flight. Starting the probe here keeps `principalFetch`
    // waiting on its in-flight capability decision and pre-minting, instead of sending a
    // credential-less `/mcp` first. A failed probe still only leaves the build label unset.
    // A local entry's page has no hub `/health` surface; its version comes from `/session` and the
    // loopback snapshot (`/api/panel`). Skipping the read keeps the local page free of hub routes.
    const healthRequest =
      state.scope === "local"
        ? Promise.resolve({ ok: false as const })
        : api.health().then(
            (health) => ({ ok: true as const, health }),
            () => ({ ok: false as const })
          );
    if (state.scope !== "local") {
      setFleetRead({ state: "reading" });
      await refreshData();
      if (owner !== activitySession.current) return;
    }
    const healthAnswer = await healthRequest;
    if (owner !== activitySession.current) return;
    if (!healthAnswer.ok) return;
    const health = healthAnswer.health;
    try {
      setConsoleVersion(health.version);
      setConsoleHealth(health);
      setServiceUriCapability(health.features?.service_uri === 1);
      // THE HOLDER IS THE PAGE'S SECOND AUTHORITY, AND IT NEVER BLOCKS THE FIRST. The console
      // advertises (a versioned number, like every other capability) that it mints principal
      // assertions; only then does the page make its holder key and ask for one. A refusal is one
      // bounded banner - the session cookie keeps working underneath it - and a console that does
      // not advertise the capability is never asked, so the bare path is exactly what it was.
      if (state.scope !== "local" && health.features?.assertion === 1) {
        void api.principal
          .prepare()
          .then((state) => {
            if (owner !== activitySession.current) return;
            if ("kind" in state && state.kind === "refused") {
              reportFailure({
                key: "principal",
                sentence: `The page could not start its principal holder (${state.code}).`,
                detail: state.reason
              });
            }
          })
          .catch(() => {
            /* starting the holder is optional: a failure leaves today's cookie path */
          });
      }
      if (typeof health.uptime_s === "number" && Number.isFinite(health.uptime_s)) {
        setConsoleStartedAt(Date.now() - health.uptime_s * 1000);
      }
    } catch {
      /* the version label stays "…" — the page is not blocked on a cosmetic fact */
    }
  }, [refreshData, reportFailure]);

  const load = useCallback(async () => {
    if (!session?.authenticated) {
      await probe();
      return;
    }
    if (session.scope === "local") return;
    await refreshData();
  }, [probe, refreshData, session?.authenticated, session?.scope]);

  // A session handed in by the boot (the local-first `/session` probe) is already this page's
  // first read: do not ask `/session` a second time on mount. Later loads still probe.
  const skipBootProbe = useRef(initialSession !== null);
  useEffect(() => {
    if (skipBootProbe.current) {
      skipBootProbe.current = false;
      return;
    }
    probe().catch((cause) => {
      if (cause instanceof NoAnswer || cause instanceof TypeError) {
        // The edge or a proxy answered with its own page instead of the console's JSON. There is
        // no silent edge sign-in to re-enter, so this is a read failure the panel reports.
        reportProbeFailure(cause);
        return;
      }
      if (cause instanceof HttpError && cause.status === 401) {
        setSession({ authenticated: false });
        return;
      }
      reportProbeFailure(cause);
    });
  }, [probe, reportProbeFailure]);

  // A signed-in session samples the fleet and the token names; a signed-out one does not. The audit
  // window is not sampled: the stream owns it, with one catch-up read per reconnect (above).
  //
  // **THE FLEET AND THE TOKEN NAMES HAVE NO STREAM EVENT YET.** `/events` carries activity lines,
  // running calls, device-journal events and resets; nothing says "the machine list changed" or
  // "a token was minted". So this is the one fallback left, and it is deliberately slow: a minute
  // is twelve times rarer than the poll it replaces, and the two effects around it cover the
  // moments a person is actually looking (a channel boundary, the tab coming back). The plan is
  // the audit's `fleet`/`tokens` invalidation events on `/events` - `{"changed":true}` published
  // where `device.joined`/`device.left` are written and after the fleet/token writes - after
  // which this timer is deleted rather than shortened.
  useEffect(() => {
    if (!session?.authenticated || session.scope === "local") return;
    const timer = window.setInterval(() => {
      refreshFleetAndTokens().catch(() => {
        /* a poll that fails is retried by the next one; the sign-in state decides the rest */
      });
    }, FLEET_FALLBACK_MS);
    return () => window.clearInterval(timer);
  }, [session?.authenticated, session?.scope, refreshFleetAndTokens]);
  // The tab coming back is the operator's own signal that the slow fallback is overdue: one read
  // on focus, and one when it becomes visible again (a hidden tab's timer may have been throttled).
  useEffect(() => {
    if (!session?.authenticated || session.scope === "local") return;
    const readNow = () => {
      if (document.visibilityState === "hidden") return;
      refreshFleetAndTokens().catch(() => {});
    };
    document.addEventListener("visibilitychange", readNow);
    window.addEventListener("focus", readNow);
    return () => {
      document.removeEventListener("visibilitychange", readNow);
      window.removeEventListener("focus", readNow);
    };
  }, [session?.authenticated, session?.scope, refreshFleetAndTokens]);
  // **THE ONE FLEET SIGNAL THE STREAM ALREADY CARRIES.** A machine joining or leaving its channel
  // writes `device.joined`/`device.left`, and those lines reach this page as activity. The newest
  // line is checked rather than every line: one boundary is enough to owe a reread, and a burst
  // that buries one under another line is covered by the fallback above. Until the console
  // publishes a `fleet` event, this is the difference between "online" being a minute old and
  // being wrong.
  const newestLiveTool = live.lines[0]?.tool;
  useEffect(() => {
    if (session?.scope === "local") return;
    if (newestLiveTool !== "device.joined" && newestLiveTool !== "device.left") return;
    readFleet().catch(() => {});
  }, [newestLiveTool, readFleet, session?.scope]);

  const signOut = () => {
    // Best effort, and deliberately not awaited: the request goes out with the session still in
    // hand, and the page clears whether it answers, fails or never arrives. A slow console must not
    // leave a live session in this tab. The server ends the session and clears the cookie; no edge
    // logout URL exists to follow.
    api.logout().catch(() => {});
    noteLocalScope("hub");
    leaveLocalDoor();
    setSession({ authenticated: false });
    setFailures([]);
    setDevices([]);
    setFleetRead({ state: "reading" });
    setVitals({});
    retireActivitySession();
    setSelected(null);
    storeSelectedDevice(null);
    setRunsFocus(null);
    setGrantGeneration(0);
    setGrantStale(false);
    setPage("home");
    setTab("terminal");
    setOpenTool(null);
    setConnect(null);
    setCode(null);
    // THE WAY OUT LEAVES THE PANEL'S ADDRESS. The signed-out card is a page with a URL, not a state
    // a reader can only reach by pressing this button (audit-39 F6).
    setSignInRoute(true);
    navigate("form", SIGN_IN_HASH);
  };

  /**
   * Pick a machine (or All machines) and remember the choice, staying on the current destination.
   *
   * A service address is remembered as the address only when this console advertises the
   * capability; an older console is handed the bare name it has always accepted (ADR N3).
   *
   * A machine change is a SCOPE change, not a position: the destination stays and the writer
   * below replaces the address's `?machine=`. The page keeps its tab and Screen keeps its view:
   * the machine is the scope, and the pane re-reads for the new one (the entry names it).
   */
  const choose = (id: string | null) => {
    const next = id !== null && !serviceUriCapability ? (serviceNameOf(id) ?? id) : id;
    setSelected(next);
    storeSelectedDevice(next);
    return next;
  };

  /**
   * Whether a destination's address carries the selected machine (`?machine=`).
   *
   * **THE CRITERION: THE MACHINE IS PART OF THE POSITION.** It is written when the destination
   * is scoped to one machine - the workspace it draws or the window it reads is that machine's -
   * so a reload or a shared link without it would show a different page, not the same page about
   * a different machine. It is not written when the destination is the fleet's or the
   * workspace's: there the selection only marks a row, fills the picker, or is one card or sheet
   * inside a page that is the same page whichever machine is selected.
   *
   * - Activity: YES. Its window is `auditScopeDevice` (the selected machine by default), and the
   *   day header, the rows and a range read are that machine's.
   * - Device: YES, every tab in `DEVICE_TABS` (overview, terminal, screen, files, runs, tools,
   *   memory, machine). The workspace IS the machine: each tab reads or drives it.
   * - Home: NO. It is the fleet's dashboard; the "Selected machine" card follows the selection
   *   the same way the topbar picker does, while the fleet, the attention rows and the day are
   *   the fleet's. Pinning one machine would make a fleet link open as one machine's page.
   * - Machines: NO. The inventory is every machine; the selection is a row highlight.
   * - Access: NO. It is the workspace's credential policy (and the Connect sheet, whose machine
   *   is the current selection, not the page's subject); `#access` without a selection is the
   *   fleet endpoint, which is what the destination is.
   */
  function machineInAddress(page: Page): boolean {
    return page === "activity" || page === "device";
  }

  const go = (next: Page) => {
    navigationReturnFocus.current = next === page ? navigationTrigger.current : null;
    setNavigationOpen(false);
    setPage(next);
    // The Device tab is the operator's last one, not a reset to Terminal: leaving the workspace
    // and coming back shows what they were looking at. The first entry is Terminal because that
    // is the tab state's initial value (and the writer's for a bare `#device`).
    setOpenTool(null);
  };

  /**
   * A door into a machine's workspace: one pushed entry, then the state that draws it.
   *
   * The address is written first and whole (destination, tab and machine), so Back returns to
   * the page the door was on. Persistent switchers do not call this: they change state and the
   * writer below replaces the current entry.
   */
  const enterDevice = (machine: string | null, nextTab: DeviceTab) => {
    navigate("enter", surfaceHash({ page: "device", tab: nextTab, machine: machine ?? undefined }));
    setPage("device");
    setTab(nextTab);
  };

  /**
   * A door into Activity; the caller sets the filter that gives the slice its context.
   *
   * The address is written whole, with the machine its window will show, so the pushed entry is
   * the position from the start; the writer below only canonicalises it afterwards.
   */
  const enterActivity = () => {
    navigate("enter", surfaceHash({ page: "activity", machine: selected ?? undefined }));
    setPage("activity");
  };

  const openRun = (deviceId: string, runId: string) => {
    // A run is a position: it names a machine AND a record, so it is the first entry Back can
    // return from. The writer leaves this address alone while the page is the run's own surface.
    navigate("enter", runLink(deviceId, runId));
    setSelected(deviceId);
    storeSelectedDevice(deviceId);
    setRunsFocus(runId);
    setPage("device");
    setTab("runs");
  };

  // The fragment is the page's address: a reload keeps the destination and the Device tab, and a run
  // link keeps both the machine and the run. Leaving Runs replaces the run link with the new surface
  // instead of leaving a stale run in the URL.
  //
  // **THE ONE-SHOT REQUESTS ARE REWRITTEN AWAY TOO.** The destination usually changes when a tray
  // link arrives, which is what runs this effect; but a second link for the surface already showing
  // (`#device/terminal` → `#device/terminal/new=ssh`) changes no destination, and without the two
  // request states here the bar would keep the one-shot and a repeated click would set the hash it
  // already has. The writer runs on every request, so the address is canonical before the next click.
  //
  // **WHICH DESTINATIONS CARRY THE MACHINE.** `machineInAddress` above is the decision and its
  // reasons; the writer only applies it. A machine change on a fleet or workspace page is a scope
  // change with no address to record: `#machines` stays `#machines` when a row is highlighted.
  useEffect(() => {
    // The local-first page owns its address entirely (LocalApp / localRoutes.ts); running the hub's
    // surface writer over it would replace every deep link and remembered route with `#home`.
    if (session?.scope === "local") return;
    if (!session?.authenticated) return;
    // `#signin` is a view the address asks for, not a surface this effect may overwrite with #home.
    if (signInRoute) return;
    const run = parseRunLink(window.location.hash);
    // **THE RUN LINK OUTLIVES THE FOCUS IT CARRIED.** The guard used to require `runsFocus`, which
    // RunsPage clears the moment it has opened the record (`onFocusConsumed`). Whichever settled
    // second decided the address: if the consume won, this effect saw no focus and rewrote
    // `#run/<device>/<run>` to `#device/runs`, so a run link did not survive a reload — it survived
    // it only when the effect happened to run first. Measured as the round's one flaky test, it is
    // the same defect the flake was pointing at: the address a run link names is the run, not the
    // tab. While the page IS the run link's own surface, this effect leaves the address alone.
    if (run && page === "device" && tab === "runs" && run.deviceId === selected) return;
    const wanted = surfaceHash({
      page,
      tab: page === "device" ? tab : undefined,
      tool: page === "device" && tab === "tools" ? openTool ?? undefined : undefined,
      view: page === "device" && tab === "screen" ? screenView : undefined,
      // The Table's range is the page's address while it is chosen, so the same link reopens the
      // same request. Clearing it puts `#activity` back.
      range: page === "activity" ? activityRange ?? undefined : undefined,
      // The machine rides every destination scoped to it (the Device workspace and Activity),
      // so a reload or a shared link reproduces the same machine instead of the reader's last
      // selection. Fleet and workspace pages stay machine-free: their content is the fleet's.
      machine: machineInAddress(page) ? selected ?? undefined : undefined
    });
    if (window.location.hash !== wanted) navigate("form", wanted);
  }, [
    page,
    tab,
    selected,
    screenView,
    openTool,
    runsFocus,
    session?.authenticated,
    activityRange,
    signInRoute,
    newSession,
    openBrowser,
    session?.scope
  ]);

  // A page or a machine change replaces the control the operator pressed: a rail click left focus on
  // the rail, and a fleet row's door unmounted its own button. The new page's <main> takes the focus,
  // so the heading and its first control are one Tab away instead of a traversal from the top. The
  // first render is exempt: sign-in keeps the focus the browser gave its own form.
  useEffect(() => {
    if (!mounted.current) {
      mounted.current = true;
      return;
    }
    mainRef.current?.focus();
  }, [page, selected]);

  // **THE ADDRESS BAR IS PART OF THE SURFACE, NOT ONLY A RECORD OF IT.** Every navigation wrote the
  // fragment and nothing read it back: Back and Forward moved the URL and left the view where it was,
  // and a link pasted into a running tab did nothing until a reload. The same parsers the first render
  // uses apply every fragment change, so a hash the app cannot read leaves the screen alone.
  //
  // A traversal is the one writer that must not write again: `popstate` fires for Back/Forward,
  // `hashchange` for a traversal too AND for a native anchor (and the tray's fragment assignment).
  // The two events arrive together for one traversal, so the popstate's hash is remembered and
  // its hashchange is dropped. A Back onto an entry with the same hash fires only popstate, and
  // that still applies (at least the machine and the overlay close).
  useEffect(() => {
    // LocalApp runs its own hash/popstate reader; the hub reader must stay out of the local
    // address space (it would parse local hashes as hub surfaces and move the page).
    if (session?.scope === "local") return;
    const apply = () => {
      // A fragment that names no request clears the one carried by the fragment before it: the
      // one-shots are requests from the shell, not state the page keeps until something handles it.
      const noRequests = () => {
        setNewSession(null);
        setOpenBrowser(null);
        setRevealAnchor(null);
      };
      // THE SIGN-IN PANEL IS AN ADDRESS, NOT A GESTURE'S SIDE EFFECT. Reachable signed in or out,
      // and never rewritten to #home by the surface effect while the hash names it.
      if (window.location.hash === SIGN_IN_HASH) {
        noRequests();
        setSignInRoute(true);
        return;
      }
      setSignInRoute(false);
      const run = parseRunLink(window.location.hash);
      if (run) {
        noRequests();
        setSelected(run.deviceId);
        storeSelectedDevice(run.deviceId);
        setRunsFocus(run.runId);
        setPage("device");
        setTab("runs");
        setOpenTool(null);
        setScreenView("desktop");
        return;
      }
      const surface = parseSurfaceHash(window.location.hash, {
        // A link that names a machine counts as one even before the selection is restored: the
        // retired destinations decide between Home and the machine's Tools tab on this flag.
        machineSelected: selected !== null || machineFromHash(window.location.hash) !== null
      });
      if (!surface) {
        noRequests();
        return;
      }
      // The request is given a nonce here, at the one place every arriving fragment passes through:
      // the same kind on the same surface is still a new request, because the tray click is new.
      setNewSession(
        surface.newSession
          ? { ...surface.newSession, nonce: ++requestNonce.current }
          : null
      );
      setOpenBrowser(
        surface.openBrowser
          ? { ...surface.openBrowser, nonce: ++requestNonce.current }
          : null
      );
      // The same nonce discipline as the two requests above: clicking the tray's "View updates"
      // again while the address still names it is a new request only once the fragment changed,
      // which the writer effect guarantees by canonicalising to `#device/machine`.
      setRevealAnchor(
        surface.anchor ? { anchor: surface.anchor, nonce: ++requestNonce.current } : null
      );
      // **A RESTORE IS FULL, NOT A PATCH.** Every fragment names the whole position, so the
      // state it does not name is put back to its default. A partial apply left the previous
      // tab's `screenView` behind, and the writer then replaced the entry Back had just landed
      // on with the state it had left behind (the entry no longer meant what it said).
      setRunsFocus(null);
      setPage(surface.page);
      // The machine is part of the address now; a fragment without one keeps the remembered
      // machine (a legacy link, or the first open of a shared surface).
      if (surface.machine) {
        setSelected(surface.machine);
        storeSelectedDevice(surface.machine);
      }
      // A fragment that names a range restores that request; one that does not puts the newest
      // window back. A range link can only be shown by the Table.
      setActivityRange(surface.range ?? null);
      if (surface.range) setActivityView("table");
      if (surface.page === "device") {
        setTab(surface.tab ?? "terminal");
        setScreenView(surface.tab === "screen" ? surface.view ?? "desktop" : "desktop");
        setOpenTool(surface.tab === "tools" ? surface.tool ?? null : null);
      } else {
        setOpenTool(null);
        setScreenView("desktop");
      }
    };
    let traversedHash: string | null = null;
    const onPopState = () => {
      traversedHash = window.location.hash;
      noteAddressChange();
      apply();
    };
    const onHashChange = () => {
      if (traversedHash === window.location.hash) {
        traversedHash = null;
        return;
      }
      noteAddressChange();
      apply();
    };
    window.addEventListener("popstate", onPopState);
    window.addEventListener("hashchange", onHashChange);
    return () => {
      window.removeEventListener("popstate", onPopState);
      window.removeEventListener("hashchange", onHashChange);
    };
  }, [selected, session?.scope]);

  // An overlay never owns a history entry, and it does not outlive the address under it: a pushed
  // door or a Back closes the shell's overlays. A form write (opening the sheet itself) does not
  // bump the epoch, so a sheet is never closed by its own opening.
  const addressEpoch = useAddressEpoch();
  const lastAddressEpoch = useRef(addressEpoch);
  useEffect(() => {
    if (lastAddressEpoch.current === addressEpoch) return;
    lastAddressEpoch.current = addressEpoch;
    setConnect(null);
    setRenaming(null);
    setRemoving(null);
    setNavigationOpen(false);
  }, [addressEpoch]);

  // A reveal request belongs to the tab it named. Pressing another tab (or leaving Device) is the
  // operator superseding the deep link: drop it, so coming back to Machine later does not pull the
  // view again. The anchor card itself may still be absent here (the hint branch) and that is not an
  // error: it is simply never scrolled to, and the request is spent by the next navigation.
  useEffect(() => {
    if (page !== "device" || tab !== "machine") setRevealAnchor(null);
  }, [page, tab]);

  // The tab is part of the surface: a window full of consoles should say which one this is, and
  // the signed-out tab should not claim a machine page it is not showing.
  useEffect(() => {
    // LocalApp writes the tab title from its own route table; the hub title names hub surfaces.
    if (session?.scope === "local") return;
    // **ONE PAGE, ONE NAME (audit-45 F4).** Home's h1 said `Machines` while the rail that opened it
    // said `Home` and the tab title repeated the h1: the same destination under three names. The
    // page is the fleet's verdict and next action, not a table, so its name is the rail's, and the
    // title reads it from the same map. Device without a machine is the picker, and the tab title
    // says that rather than a tab that is not drawn (audit-40 F7).
    const current =
      page === "device"
        ? chosen === null
          ? "Choose a machine"
          : DEVICE_TAB_LABELS[tab]
        : PAGE_LABELS[page];
    // **THE TITLE FOLLOWS THE PANEL.** `#signin` while the tab is signed in draws `You are signed
    // in`, and the title said `Sign in · Summrise console`: a tab in a row of tabs named the
    // opposite of its page. The signed-in panel gets its own title; every other state keeps the
    // one the destination names, and a signed-out panel keeps `Sign in`.
    document.title = !session?.authenticated
      ? "Sign in · Summrise console"
      : signInRoute
        ? "Signed in · Summrise console"
        : `${current} · Summrise console`;
  }, [page, tab, chosen, session?.authenticated, session?.scope, signInRoute]);

  const signIn = async () => {
    setBusy(true);
    try {
      // The console answers with Set-Cookie; the page keeps nothing. `load` re-probes `/session`,
      // which now carries the cookie, so the fleet appears without a token in this tab.
      await api.signIn({ token: tokenInput.trim() });
      // Only an accepted replacement retires the old authenticated record. A refused token leaves
      // that session, its pause and its live connection intact; initial linked routes stay intact too.
      if (session?.authenticated) retireActivitySession();
      setTokenInput("");
      // A successful sign-in leaves the panel: `#signin` is its address, not a place to stay after
      // the credential is accepted.
      setSignInRoute(false);
      if (session?.authenticated) await probe();
      else await load();
    } catch (cause) {
      // THE REFUSAL'S OWN SENTENCE IS THE ACTION. The Rust `/auth` 401 names the value to type and
      // the flag whose file holds it; the generic apology is only for a refusal that said nothing.
      // `HttpError.message` falls back to the machine code, so a bare `unauthorized` is not a
      // sentence: only a message distinct from the code is the console's own words. The console
      // writes a fragment; on the page it is a sentence, so it starts with a capital (audit-39 F6).
      const refusal =
        cause instanceof HttpError && cause.message && cause.message !== cause.code
          ? asSentence(cause.message)
          : null;
      reportFailure({
        key: "sign-in",
        sentence: refusal ?? "The console could not sign you in. Check the token and try again.",
        detail: describe(cause)
      });
    } finally {
      setBusy(false);
    }
  };

  const applyRename = async () => {
    if (!renaming) return;
    clearFailure("rename");
    const name = draftName.trim();
    try {
      await api.rename(renaming.id, name === "" ? null : name);
      setRenaming(null);
      setNotice(name === "" ? "Name cleared; the machine's own hostname applies." : `Renamed to ${name}.`);
      await load();
    } catch (cause) {
      reportFailure({
        key: "rename",
        sentence: "The console could not rename the machine.",
        detail: describe(cause)
      });
    }
  };

  const applyRemove = async () => {
    if (!removing) return;
    clearFailure("remove");
    try {
      await api.remove(removing.id);
      setNotice(`${removing.name ?? shortId(removing.id)} was removed; its channel closed.`);
      setRemoving(null);
      if (selected === removing.id) choose(null);
      await load();
    } catch (cause) {
      reportFailure({
        key: "remove",
        sentence: "The console could not remove the machine.",
        detail: describe(cause)
      });
    }
  };

  // Remote troubleshooting has the same problem as the panel's: a screenshot is not a bug report. The
  // console can assemble the same facts it can see, and say which of them it can see.
  const copyDiagnostics = async (device: Device | null) => {
    if (!device) return;
    // The row's age and this line read the same evidence: a diagnostic that says "never" while the
    // fleet row says "last seen 1h 49m ago" is the same bug at a different surface.
    const heard = lastHeardMs(device);
    const lines = [
      "Summrise device diagnostics (from the console)",
      `machine: ${device.name ?? "(unnamed)"} (${device.id})`,
      `online: ${device.online ? "yes" : "no"}  version: ${device.version ?? "unknown"}  last heard: ${heard !== null ? new Date(heard).toISOString() : "never"}`,
      device.last_attempt && device.last_attempt.attempts > 0
        ? `console link: ${retrySentence(device.last_attempt.attempts, device.last_attempt.reason)}`
        : "console link: no failure reported since it last connected",
      "recent audit for this machine:"
    ];
    // THE PAGE'S WINDOW MAY BE ONE MACHINE'S. Diagnostics describe the machine they name, not
    // whatever window Activity is showing; another machine gets its own short read instead of a
    // "none" claim about a window that never contained it.
    let recent: AuditLine[] | null = auditDevice === device.id ? audit : null;
    if (recent === null) {
      recent = await api.audit(8, device.id).catch(() => null);
    }
    if (recent === null) {
      lines.push("  (the console could not read this machine's audit)");
    } else {
      const mine = recent.filter((line) => line.device_id === device.id).slice(0, 8);
      if (mine.length === 0) lines.push(`  (none in the newest ${recent.length} lines)`);
      for (const line of mine) {
        lines.push(
          `  ${new Date(line.ts_ms).toISOString()}  ${line.kind} ${line.tool ?? line.detail ?? ""} ${line.status}`.trimEnd()
        );
      }
    }
    const text = lines.join("\n");
    if (!(await copyText(text))) {
      setNotice(
        "Could not copy the diagnostics: the browser blocked the clipboard. Allow clipboard access, then try again."
      );
      return;
    }
    setNotice("Diagnostics copied for " + (device.name ?? shortId(device.id)) + ".");
  };

  // One answer at a time: a second press before the first answers would mint a second, unseen
  // one-time code. `enrolling` draws the button's state; this ref is the guard the state cannot be
  // until React redraws.
  const mintInFlight = useRef(false);
  const mintCode = async () => {
    if (mintInFlight.current) return;
    mintInFlight.current = true;
    clearFailure("enroll");
    setEnrolling(true);
    try {
      setCode(await api.enroll());
    } catch (cause) {
      reportFailure({
        key: "enroll",
        sentence: "The console could not create an enrollment code.",
        detail: describe(cause)
      });
    } finally {
      mintInFlight.current = false;
      setEnrolling(false);
    }
  };

  /// Add a machine is one verb: Home owns the fleet, the code panel is part of it.
  ///
  /// **THE CODE IS THE DESTINATION.** The selected machine's hub stays on screen otherwise, and a
  /// press whose whole purpose is to produce a command looks like a dead one while the minted code
  /// waits on a page nobody was sent to. Clearing the choice is also the address: All machines is
  /// where the fleet panel lives. A live code already in hand is shown again rather than silently
  /// minting a second one-time code; Dismiss forgets it, and the next press mints a fresh one.
  const addMachine = () => {
    // From another destination this is a door (the code panel is on Home); on Home it is the
    // same position and writes nothing.
    if (page !== "home") navigate("enter", "#home");
    setPage("home");
    choose(null);
    clearFailure("enroll");
    const live = code !== null && code.expires_at_ms > Date.now();
    if (!live) void mintCode();
  };

  if (session === null) {
    return (
      <div className="login-wrap" data-ui-surface="signin" data-ui-density="overview">
        <section className="panel login">
          <img src={logoUrl} alt="" width={40} height={40} />
          <h1>Connecting to the console</h1>
          {failures.length > 0 ? (
            <>
              <p className="error" role="alert" title={failures[0].detail}>
                {failures[0].sentence}
              </p>
              <button
                type="button"
                className="primary"
                onClick={() => void probe().catch(reportProbeFailure)}
              >
                Try again
              </button>
            </>
          ) : (
            <p className="hint">Reading the console's own state…</p>
          )}
        </section>
      </div>
    );
  }

  // THE PANEL HAS AN ADDRESS. `#signin` draws it whether or not this tab holds a session, so a
  // person told "the sign-in page" has somewhere to go without first signing out (audit-39 F6).
  if (!session.authenticated || signInRoute) {
    const alreadySignedIn = session.authenticated;
    /**
     * The token form, wherever the panel offers it: the signed-out card's way in and — while
     * signed in — the disclosed way to replace the session.
     */
    const tokenForm = (
      <>
        <div className="field">
          <label htmlFor="token">Operator token</label>
          <input
            id="token"
            type="password"
            autoComplete="off"
            spellCheck={false}
            value={tokenInput}
            onChange={(event) => setTokenInput(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter" && tokenInput.trim()) void signIn();
            }}
            placeholder="64 hex characters"
          />
        </div>
        <div className="login-actions">
          <button className="primary" type="button" disabled={busy || tokenInput.trim().length === 0} onClick={() => void signIn()}>
            {busy ? "Checking…" : "Sign in"}
          </button>
        </div>
      </>
    );
    return (
      <div className="login-wrap" data-ui-surface="signin" data-ui-density="overview">
        <section className="panel login">
          <img src={logoUrl} alt="" width={40} height={40} />
          {alreadySignedIn ? (
            <>
              {/* **THE TITLE AGREES WITH THE SENTENCE, AND THE SAFE ACTION IS FIRST.** The panel used
                  to be headed `Sign in to the console` while its sentence said this tab was signed
                  in, with the credential-replacing form as the primary. Now the page names the
                  state, Back leads, and the form is one disclosure away (audit-40 F8). */}
              <h1>You are signed in</h1>
              <p className="lede">
                This tab is already signed in. Back returns to the console without changing that;
                a different token replaces the sign-in only when the console accepts it.
              </p>
              <div className="login-actions">
                <button
                  type="button"
                  className="primary"
                  onClick={() => setSignInRoute(false)}
                >
                  Back to the console
                </button>
              </div>
              <details className="token-disclosure">
                <summary>Use a different token</summary>
                {tokenForm}
              </details>
            </>
          ) : (
            <>
              <h1>Sign in to the console</h1>
              <p className="lede">
                The operator token is the 64-character secret in the file the console's{" "}
                <code>--operator-token-file</code> names, on the console host.
              </p>
            </>
          )}
          {!alreadySignedIn && tokenForm}
          {failures.length > 0 && (
            // A REFUSED SIGN-IN IS AN ALERT. The shell's banner already announces other failures;
            // the panel's sentence is the console's answer to the press and is announced the same
            // way (audit-39 F6), with the browser's cause in the title.
            <p
              className="error"
              role="alert"
              title={
                failures
                  .map((failure) => failure.detail)
                  .filter(Boolean)
                  .join(" · ") || undefined
              }
            >
              {failures.map((failure) => failure.sentence).join(" ")}
            </p>
          )}
        </section>
      </div>
    );
  }

  // The one scope signal: a local entry's `/session` says `scope: "local"`. Access is the hub's
  // credential surface, so the local page hides the destination and a direct `#access` draws the
  // hub-only empty state. Absent scope is the hub (older fixtures keep the five surfaces).
  const localScope = session.scope === "local";
  // The local-first page is the whole operator UI on this machine's own origin (design 2026-12-17
  // §3): no sign-in, no operator token or cookie, one rail with Machine and Fleet-when-joined. The
  // hub-entry page below stays for the hub origin and the existing hub suite.
  if (localScope) return <LocalApp session={session} />;
  const hubAccess = localScope ? hubAccessUrl(session.hub_origin) : null;

  // THE COMMAND THE CONSOLE PRINTS IS THE ONE THE MANUAL PROVES. Without --data the code is spent
  // into a store beside the exe, and the installed SummriseLaunch service never sees it; without
  // .exe an elevated Command Prompt looks for a file name Windows does not resolve.
  const enrollCommand = code
    ? `summrise-device.exe --enroll ${location.origin} ${code.code} --data C:\\ProgramData\\Summrise`
    : "";

  const account = (
    <AccountMenu
      session={session}
      consoleVersion={consoleVersion}
      onSignOut={signOut}
      onConnect={() => setConnect({ section: "clients", device: chosen })}
      onTokens={() => {
        setAccessFocusTokenId(null);
        go("access");
      }}
      onNotice={setNotice}
    />
  );

  return (
    <div className="shell workspace-frame" data-nav-open={navigationOpen ? "true" : "false"}>
      {/* A skip link is not a position: it moves focus into the content, and the address stays
          the surface it names. Letting the browser follow `#main` pushed an entry nothing could
          return to (and a reload lost the surface with it). */}
      <a
        className="skip-link"
        href="#main"
        onClick={(event) => {
          event.preventDefault();
          mainRef.current?.focus();
        }}
      >
        Skip to content
      </a>
      <div className="workspace-nav-layer" ref={navigationLayerRef}>
      <aside className="workspace-sidebar" id="workspace-navigation" ref={navigationRef} hidden={phone && !navigationOpen}
        aria-label="Workspace navigation" role={phone && navigationOpen ? "dialog" : undefined}
        aria-modal={phone && navigationOpen ? true : undefined}>
        {phone && navigationOpen && <NavigationDrawer panel={navigationRef} layer={navigationLayerRef} onClose={closeNavigation} />}
        {phone && <button type="button" className="workspace-nav-close" aria-label="Close navigation" onClick={closeNavigation}>Close</button>}
        <Rail page={page} onPage={go} machineName={chosen ? chosen.name ?? shortId(chosen.id) : undefined} local={localScope} />
      </aside>
      <button type="button" className="workspace-nav-backdrop" hidden={!phone || !navigationOpen} aria-label="Close navigation" tabIndex={-1}
        onClick={closeNavigation} />
      </div>
      <header className="topbar workspace-topbar">
        <div className="topbar-inner">
          {phone && <button type="button" className="workspace-nav-toggle" ref={navigationTrigger} aria-controls="workspace-navigation"
            aria-expanded={navigationOpen} aria-label="Navigation" onClick={() => setNavigationOpen((open) => !open)}>
            <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true"><path d="M4 6h16M4 12h16M4 18h16" /></svg>
          </button>}
          <div className="workspace-breadcrumb" role="navigation" aria-label="Current location">
            <span>Workspace</span><span aria-hidden="true"> / </span>
            <strong>{page === "device" ? chosen ? chosen.name ?? shortId(chosen.id) : "Choose a machine" : PAGE_LABELS[page]}</strong>
          </div>
          <MachineMenu devices={devices} chosen={chosen} onChoose={choose} onAddMachine={addMachine} />
          <div className="topbar-actions">
            {/* **THE GLOBAL MONITOR CHIP (L3043).** The chosen machine's watches, from the same
                `monitor.list` the Machine page reads, beside the account — on every page, so a
                service going down is visible without opening the machine. It polls only while a
                machine is chosen and online; without one it says so in one word. */}
            <MonitorChip
              grant={chosen !== null && grant !== null && grant.deviceId === chosen.id ? grant : null}
              online={chosen?.online}
              runningCount={
                chosenId !== null
                  ? live.running.filter((call) => call.device_id === chosenId).length
                  : undefined
              }
              onOpen={
                chosen !== null
                  ? () => enterDevice(selected ?? chosen.id, "machine")
                  : undefined
              }
            />
            {account}
          </div>
        </div>
      </header>

      {/* **THE STALE TAB'S NOTICE STANDS ON ITS OWN (the hundred-and-ninety-ninth list).** It was written inside the failure stack,
          which is drawn only when an action has failed — so the one page that most needed telling (a quiet tab from before a deploy)
          could never see it. Measured: a page stamped `-ux200` against a console serving `-ux253` sat for eighty seconds with nothing. */}
      {newerBuild !== null && (
        <div className="alert-stack">
          <div className="alert-banner alert-stale" role="status">
            <span>
              A newer console is deployed ({newerBuild}); this page is {ownBuild}. Reload to use it.
            </span>
            <button type="button" onClick={() => window.location.reload()}>
              Reload
            </button>
          </div>
        </div>
      )}

      {(failures.length > 0 || selectionError !== null) && (
        // **BELOW THE TOPBAR, IN THE SHELL'S OWN ROW (audit-44 F3).** The stack used to float at
        // the window's top and covered the machine switcher exactly when the console was reporting
        // a failure. It now occupies the `alerts` grid row between the header and the page, so the
        // cost of an action's refusal is a strip of height, not the machine's name.
        //
        // POST-SIGN-IN FAILURES HAD NO SURFACE: every handler wrote an error string, and only the
        // signed-out card ever drew it. The banner keeps each action's failure its own and keeps
        // the technical cause in the title (audit-38 F2). A repeat of the same action replaces its
        // entry instead of stacking another banner.
        <div className="alert-stack">
          {selectionError !== null && (
            // A `://` selection the page refuses: an unknown scheme, a malformed address, or a
            // scheme at the wrong door. It is stated once and bounded, and its only action is to
            // clear the selection - the address is never looked up as a machine (ADR D9/D7).
            <div className="alert-banner" role="alert">
              <span>{serviceUriSentence(selectionError, "device")}</span>
              <button type="button" onClick={() => choose(null)}>
                Clear the selection
              </button>
            </div>
          )}
          {failures.map((failure) => (
            <div className="alert-banner" role="alert" key={failure.key}>
              <span title={failure.detail}>{failure.sentence}</span>
              <button type="button" onClick={() => clearFailure(failure.key)}>
                Dismiss
              </button>
            </div>
          ))}
        </div>
      )}

      <main
        id="main"
        ref={mainRef}
        tabIndex={-1}
        data-ui-surface={page === "device" ? tab : page}
        data-ui-density={
          page === "activity" || (page === "device" && ["terminal", "screen", "files", "runs"].includes(tab))
            ? "workspace"
            : "overview"
        }
        className={"workspace-content" + (page === "device" && tab === "terminal" ? " terminal-main" : "")}
      >
        {(page === "home" || page === "machines") && (
          <HomePage
            view={page === "machines" ? "machines" : "overview"}
            devices={devices}
            fleetRead={fleetRead}
            onRetryFleet={() => void load().catch(() => {})}
            selectedId={selected}
            code={code}
            enrollCommand={enrollCommand}
            busy={enrolling}
            // **THE DOOR OPENS THE MACHINE.** A fleet row's visible name button used to call
            // `choose` and leave the page on `#home`, so the operator who pressed `Open
            // DESKTOP-…` stayed where they were (audit-43 F1). It now selects and opens Device →
            // Overview; the attention row opens Device → Machine, where an absent machine's last
            // facts live. The topbar menu and the picker stay choosers.
            onOpen={(id) => enterDevice(choose(id), "terminal")}
            onOpenMachine={(id) => enterDevice(choose(id), "machine")}
            onOpenTab={(id, tab) => enterDevice(choose(id), tab)}
            liveLines={live.lines}
            liveState={live.state}
            liveRunning={live.running}
            onFailedMachine={(deviceId) => {
              // The row's count and the page's filter are the same two facts: this machine, the
              // day's client failures. The count is `/audit/day`'s client bucket for that machine,
              // so the filter is the failed client calls of the day - not every failed row of the
              // window, every caller, with an old tool filter still narrowing it.
              setActivityFilter({ device: deviceId, token: "", tool: "", status: "failed" });
              setActivityClientsOnly(true);
              setActivityRange(null);
              setActivityView("stream");
              enterActivity();
            }}
            onFailedToday={() => {
              // **THE DAY'S FAILURES, ONE CLICK (the two-hundredth list).** Activity's own filters,
              // set the way the number was counted: the hub's number is the FLEET's `/audit/day`
              // client bucket, so the page opens on every machine (no device/token/tool left from
              // an earlier look), on the client callers only, on the day's failure filter. The day
              // window itself is the one `/audit/day` answered and the filters cut at (half-open
              // `[day_start_ms, now)`), so the door shows exactly the rows it counted.
              setActivityFilter({ device: "", token: "", tool: "", status: "failed" });
              setActivityClientsOnly(true);
              setActivityRange(null);
              setActivityScope("all");
              setActivityView("stream");
              enterActivity();
            }}
            onNow={(call) => {
              // **A FINISHED RUN'S LINE OPENS THE RUN (the hundred-and-ninety-sixth list).** `runs.exec` names its run in the detail, and
              // the run's own result is what a person wants next — the Device page's Runs tab already focuses a run by id.
              const finished = call.tool === "runs.exec" ? /^run (\S+) /.exec(call.detail ?? "") : null;
              if (finished !== null && call.deviceId !== null) {
                openRun(call.deviceId, finished[1]);
                return;
              }
              // Otherwise Activity opens scoped to the call: its tool and its machine, both of which the page's filter already carries.
              setActivityFilter((current) => ({ ...current, tool: call.tool, device: call.deviceId ?? "" }));
              enterActivity();
            }}
            onRename={(device) => {
              setRenaming(device);
              setDraftName(device.name ?? "");
            }}
            onRemove={setRemoving}
            onDiagnostics={(device) => void copyDiagnostics(device)}
            onAddMachine={addMachine}
            onTokens={() => {
              setAccessFocusTokenId(null);
              go("access");
            }}
            onDismissCode={() => setCode(null)}
            onNotice={setNotice}
            // Home's door is about a client and its credential: it opens the Clients and tokens
            // half, so creating a token is one click away instead of two. The endpoint half is
            // the sheet's first tab whenever the operator asks for it from there. Managing the
            // tokens that exist is Access's; the sheet mints one and hands over.
            onConnect={() => setConnect({ section: "clients", device: chosen })}
          />
        )}

        {page === "access" && (
          localScope ? (
            <div className="page access-hub-only">
              <PageHeading
                title="Access is on the hub"
                kicker="Workspace"
                description="Tokens, workspace trust and grants are managed at the hub's Access page; this local entry serves only this device."
              />
              <section className="panel empty">
                <p className="hint">
                  This device is in local scope. Tokens, workspace policy and device grants are
                  managed at the hub origin.
                </p>
                {hubAccess !== null && (
                  <a className="btn primary" href={hubAccess}>
                    Open Access on the hub
                  </a>
                )}
              </section>
            </div>
          ) : (
            <AccessPage
              device={chosen}
              devices={devices}
              focusTokenId={accessFocusTokenId}
              onConnect={() => setConnect({ section: "clients", device: chosen })}
              revision={accessRevision}
              onTokensChanged={() => void readTokens()}
              onNotice={setNotice}
            />
          )
        )}

        {page === "activity" && (
          <div className="page activity-page">
            <header className="page-head" data-slot="header">
              <div>
                <p className="page-kicker">Workspace</p>
                <h1 className="page-title">Activity</h1>
                <p className="page-description">
                  Every call this workspace made, in the order it happened, with its outcome.
                </p>
                {/* The day at a glance, from the same rows the timeline draws. It is not a live
                    region: it moves with the whole window, and re-announcing every line would make
                    the stream a conversation. */}
                {/* **THE HEADER'S DAY IS NOT A RANGE'S COUNT.** `/audit/day` counts today from
                    the window's own read; while the Table shows a chosen range, that sentence is
                    about another interval, and the table's own sentence is the one that names the
                    rows on screen. */}
                {/* **THE DAY AND THE WINDOW ARE TWO INTERVALS, AND THE PAGE SAYS SO ONCE (the
                    forty-third list).** Measured live at 19:48: this line read `Today: 206 client
                    calls, 21 failed` and the bar under it read `629 client calls in this window ·
                    spanning 12 h 15 m`. Both true, and nothing said that the window STARTS AT 07:33
                    — so a reader comparing them can only conclude one is wrong. The day's own
                    sentence says its interval (it always did: `Today`), the window's says its start,
                    and this one clause says how they relate. It is drawn only when both numbers are
                    on the page, because a sentence describing a comparison nobody can see is noise. */}
                {/* **THE INTERVAL IS DATA, NOT AN ADJECTIVE (the forty-fifth list).** `Today` is a
                    word; a gate can only match it with a regular expression, and three lists in a row
                    ended in a comparison between two intervals because of exactly that. The element
                    now carries the interval it counts — `data-interval-kind` and the two moments, in
                    Unix milliseconds — so a gate compares NUMBERS with the interval the window's
                    count carries, instead of comparing two English sentences. */}
                {/* **ONE STATUS SLOT, NOT TWO (A2/A4).** The day's count and the stream's
                    sentence were two `[data-slot=status]` elements in the same header, so the
                    skeleton's one status slot was drawn twice. They are one line now: the count
                    keeps its own span (and the interval data a gate compares), and the state
                    sentence follows it. */}
                {(activityStatus !== null || (activityCount !== null && activityRange === null)) && (
                  <p className="page-sub activity-status" data-slot="status">
                    {activityCount !== null && activityRange === null && (
                      <span
                        /* **THE COUNT IS DATA, NOT THE SUBTITLE (the hundred-and-seventh list).**
                           It wore `.page-sub` -- the atom's ONE subtitle slot -- so
                           `head.maxHeadsPerPage: 1` could not see that this page put TWO lines in
                           one slot: the day's count and the stream's status. */
                        className="activity-today"
                        data-interval-kind="day"
                        data-interval-from={shownDayStartMs ?? undefined}
                        data-interval-to={activityPaused && pausedAt !== null ? pausedAt : undefined}
                      >
                        {activityCount}
                      </span>
                    )}
                    {activityCount !== null && activityRange === null && activityStatus !== null
                      ? " · "
                      : null}
                    {activityStatus !== null && (
                      <span className="activity-status-line">{activityStatus}</span>
                    )}
                  </p>
                )}
                {activityCount !== null && dayNote !== null && (
                  <p className="activity-direct">{dayNote}</p>
                )}
                {/* **THE FAILED READ HAS ONE SENTENCE, AND IT IS THE BANNER'S.** This line is
                    the page's state (following, reading, paused, lagging) and is absent when the
                    only thing to say would be the failure again (audit-40 F4). */}
                {failureTools.length > 0 && (
                  // **THE NUMBER GETS A PLACE (the hundred-and-eighty-sixth list).** Each chip narrows to that tool AND to the
                  // failures, so the sentence stops being a fact with no door.
                  <p className="activity-failures">
                    <span>Failures by tool:</span>
                    {failureTools.map(([tool, count]) => (
                      <button
                        key={tool}
                        type="button"
                        className="link"
                        onClick={() => {
                          setActivityFilter((current) => ({ ...current, tool, status: "failed" }));
                        }}
                      >
                        {tool} · {count}
                      </button>
                    ))}
                  </p>
                )}
              </div>
              {/* The page's one action area; in the empty record the primary is the empty
                  state's own Connect button (S5 draws it once, in the content), so this slot
                  can hold only the view/stream controls there. */}
              <div className="page-actions" data-slot="primary">
                  {auditFailedNotice === null && activityFilter.status === "failed" && (
                    <button
                      type="button"
                      className="primary"
                      onClick={() => setActivityFilter((current) => ({ ...current, status: "all" }))}
                    >
                      Show every call
                    </button>
                  )}
                  {auditFailedNotice === null &&
                    activityFilter.status !== "failed" &&
                    failureTools.length > 0 && (
                      <button
                        type="button"
                        className="primary"
                        onClick={() =>
                          setActivityFilter((current) => ({ ...current, status: "failed" }))
                        }
                      >
                        Review failures
                      </button>
                    )}
                  <SegmentedTabs
                    label="Activity view"
                    className="stream-views"
                    value={activityView}
                    onChange={setActivityView}
                    segments={[
                      { value: "stream", label: "Timeline", id: "activity-section-stream", controls: "activity-panel-stream" },
                      { value: "table", label: "Table", id: "activity-section-table", controls: "activity-panel-table" }
                    ]}
                  />
                {/* Live/Pause joins the same control, not a third visual shape: the live state stays a
                    semantic chip inside its segment, the other segment is the Pause/Resume action. */}
                <SegmentedTabs
                  label="Activity stream"
                  variant="filter"
                  className="live-control"
                  value={activityPaused ? "pause" : "live"}
                  // Pause and Resume share the "pause" value: the segment is the action, so either
                  // click on it toggles. Choosing the live side only acts when a pause is in force.
                  onChange={(next) => { if (next === "pause" || activityPaused) pauseActivity(); }}
                  segments={[
                    {
                      value: "live",
                      label: (
                        <span className={"live-state" + (live.state === "live" && !activityPaused ? " is-active" : "")}>
                          <span className="live-dot" aria-hidden="true" />
                          {activityPaused ? "Paused" : live.state === "live" ? "Live" : live.state === "offline" ? "Offline" : "Connecting"}
                        </span>
                      )
                    },
                    {
                      value: "pause",
                      // The one action that changes the page while reading is the primary -- but
                      // only when no more urgent action or state claims the slot (a failure to
                      // review, a chosen failure filter, a failed read whose Retry is the action).
                      className:
                        machineLines.length > 0 &&
                        failureTools.length === 0 &&
                        activityFilter.status !== "failed" &&
                        auditFailedNotice === null
                          ? "primary"
                          : undefined,
                      label: activityPaused ? (freshActivity > 0 ? `Resume (${freshActivity} new)` : "Resume") : "Pause"
                    }
                  ]}
                />
              </div>
            </header>
            {auditFailedNotice !== null && (
              // THE PAGE'S ONE STATEMENT AND ONE RETRY. The failure is named here, in the console's
              // words with the technical cause in the title; the shell banner used to say it again
              // over the topbar (audit-44 F3).
              <div className="notice" role="status" data-slot="error">
                <span title={auditRead.state === "failed" ? auditRead.reason : undefined}>
                  {auditFailedNotice}
                </span>
                <button
                  type="button"
                  // The failed read's action is the state's primary -- unless the empty record
                  // beside it already draws its own primary (S5's Connect), because one state
                  // draws one primary.
                  className={machineLines.length > 0 || auditUnread ? "primary" : undefined}
                  onClick={() => {
                    setAuditRead({ state: "reading" });
                    void refreshData().catch(() => {});
                  }}
                >
                  Retry
                </button>
              </div>
            )}
            {selectedGone && selected !== null && (
              // HOME AND DEVICE FALL BACK; ACTIVITY MUST NOT KEEP FILTERING. The id is not a
              // machine (a stale bookmark, or one the fleet row's Remove ended), so the page draws
              // every machine and says the selection is gone instead of naming it in hex.
              <div className="notice" role="status" data-slot="error">
                <span>
                  {shortId(selected)} is not in this console's fleet. The timeline shows every
                  machine; its past activity is still searchable.
                </span>
                <button type="button" onClick={() => choose(null)}>
                  Clear the selection
                </button>
              </div>
            )}
            <section
              className={activityView === "stream" ? "panel activity-panel is-record" : "panel activity-panel"}
              data-slot="content"
              role="tabpanel"
              id={`activity-panel-${activityView}`}
              aria-labelledby={`activity-section-${activityView}`}
            >
              {/* **THE VIEW SWITCH LIVES IN THE HEAD, NOT ON A ROW OF ITS OWN (the hundred-and-sixtieth list).** Measured at
                  1440: the segmented control stood alone in a 40 px bar above the filters, so the record began at y=369 —
                  the page's own switch is a page-level control and belongs beside Live/Pause, where the head already keeps
                  the page's actions. The bar survives only for the table view's sentence. */}
              {activityView === "table" && (
                <div className="stream-bar">
                  <p className="hint stream-note">
                    The audit as rows, with filters and CSV or JSON Lines export.
                  </p>
                </div>
              )}
              {activityView === "stream" ? (
                <ActivityTimeline
                  lines={machineLines}
                  dayStartMs={shownDayStartMs}
                  devices={devices}
                  tokens={tokens}
                  capped={shownCapped}
                  atLimit={shownAtLimit}
                  cappedMachine={shownWindowName}
                  windowCounts={shownCounts}
                  // **THE FIRST READ IS A READ TOO (the eightieth list).** `auditReadingOther` is the scope's
                  // SECOND read — a changed chip asking for another machine's window — and the FIRST read
                  // was left to a sentence in the header alone, which is why the page drew no shape at all
                  // while the fleet's window was on its way. `auditReadingFirst` is that state, and the
                  // skeleton's label names which window is being read.
                  loading={auditReadingOther || auditReadingFirst}
                  loadingFailed={auditScopeReadFailed}
                  loadingMachine={auditReadingName}
                  unread={auditUnread}
                  source={auditSource}
                  join={join}
                  // A fleet window has no one journal to page and no one machine's counts; its
                  // fan-out states itself in the same footer slot with its own sentence.
                  machine={fleetWindow ? undefined : machine}
                  fleet={
                    fleetWindow
                      ? { line: fleetLine, journal: fleetJournal(fleet.reads) }
                      : undefined
                  }
                  onMachineOlder={fleetWindow ? undefined : machineRead.loadOlder}
                  query={activityFilter.tool}
                  onQuery={(tool) => setActivityFilter((current) => ({ ...current, tool }))}
                  clientsOnly={activityClientsOnly}
                  onClientsOnly={setActivityClientsOnly}
                  status={activityFilter.status}
                  onStatus={(status) => setActivityFilter((current) => ({ ...current, status }))}
                  onFilterTool={(tool) => setActivityFilter((current) => ({ ...current, tool }))}
                  device={activityMachine}
                  // THE FALLBACK'S ID IS NOT A SCOPE. Its rows are still in the window (the page
                  // says the past activity stays searchable), but the timeline must not turn the
                  // id into an `unknown machine · <hex>` chip above them (audit-38 F8).
                  goneId={selectedGone ? selected : null}
                  onDevice={(deviceId) => {
                    setActivityFilter((current) => ({ ...current, device: deviceId }));
                    // A chip is the scope: the header's machine is what the table calls "This
                    // machine"; another machine is the table's device filter, and either way the
                    // read above takes its window from this same device.
                    setActivityScope(
                      deviceId !== "" && deviceId === activeDevice ? "machine" : "all"
                    );
                  }}
                  nowMs={activityPaused && pausedAt !== null ? pausedAt : undefined}
                  onWatch={(deviceId) => enterDevice(choose(deviceId), "terminal")}
                  onManageToken={(tokenId) => {
                    setAccessFocusTokenId(tokenId);
                    go("access");
                  }}
                  onConnect={() => setConnect({ section: "clients", device: chosen })}
                />
              ) : (
                <AuditTable
                  // A range's rows are the range's answer; the newest window (and the live lines
                  // merged into it) is what the page draws until a range is chosen.
                  lines={activityRange === null ? shownActivity : rangeInHand ? rangeAnswer.lines : []}
                  capped={activityRange === null && shownCapped}
                  atLimit={activityRange === null && shownAtLimit}
                  cappedMachine={shownWindowName}
                  windowCounts={shownTableCounts}
                  loading={
                    activityRange === null ? auditReadingOther : !rangeInHand && !rangeError
                  }
                  loadingFailed={activityRange === null && auditScopeReadFailed}
                  loadingMachine={auditReadingName}
                  unread={auditUnread}
                  source={auditSource}
                  join={auditScopeDevice === null ? null : join}
                  devices={devices}
                  tokens={tokens}
                  selectedDeviceId={activeDevice}
                  onOpenRun={openRun}
                  onManageToken={(tokenId) => {
                    setAccessFocusTokenId(tokenId);
                    go("access");
                  }}
                  onConnect={() => setConnect({ section: "clients", device: chosen })}
                  filter={activityFilter}
                  onFilter={setActivityFilter}
                  range={activityRange}
                  onRange={setActivityRange}
                  rangeFacts={rangeInHand ? rangeAnswer.facts : null}
                  rangeError={activityRange !== null && rangeError}
                  dayStartMs={shownDayStartMs}
                  scope={activityScopeNow}
                  onScope={setActivityScope}
                />
              )}
            </section>
          </div>
        )}

        {(page === "device" || chosen !== null) && (
          <DevicePageShell
            hidden={page !== "device"}
            tab={tab}
            onTab={(next) => {
              setOpenTool(null);
              setTab(next);
            }}
            devices={devices}
            chosen={chosen}
            onChoose={(id) => choose(id)}
            onConnect={() => setConnect({ section: "clients", device: chosen })}
            onAddMachine={addMachine}
            fleetRead={fleetRead}
            onRetryFleet={() => void load().catch(() => {})}
            journalLines={deviceJournal(live.lines, chosen?.id)}
          >
            {() => (
              <>
                {page === "device" && grantStale && chosen && (
                  <section className="panel empty">
                    <h2>This sign-in is no longer accepted</h2>
                    <p className="hint">
                      The console no longer accepts this sign-in's calls. Reconnect to sign in
                      again; the open tabs keep their place.
                    </p>
                    <button
                      type="button"
                      onClick={() => {
                        setGrantGeneration((current) => current + 1);
                        setGrantStale(false);
                      }}
                    >
                      Reconnect
                    </button>
                  </section>
                )}
                {page === "device" && tab === "screen" && grant ? (
                  <section className="panel">
                    <ScreenPage
                      grant={grant}
                      deviceId={chosen?.id ?? null}
                      view={screenView}
                      onViewChange={setScreenView}
                      deviceOnline={chosen?.online}
                      helperRunning={chosen?.host?.helper?.registered}
                      helperSession={chosen?.host?.helper?.session}
                      sessions={chosen?.host?.sessions}
                      openBrowser={openBrowser ?? undefined}
                      onOpenBrowserHandled={() => setOpenBrowser(null)}
                    />
                  </section>
                ) : null}
                {page === "device" && tab === "files" && grant ? (
                  <section className="panel">
                    <FilesPage grant={grant} deviceOnline={chosen?.online} />
                  </section>
                ) : null}
                {page === "device" && tab === "runs" && grant ? (
                  <section className="panel">
                    <RunsPage
                      grant={grant}
                      focusRunId={runsFocus}
                      onFocusConsumed={() => setRunsFocus(null)}
                      deviceOnline={chosen?.online}
                    />
                  </section>
                ) : null}
                {page === "device" && tab === "tools" && grant && chosen ? (
                  <ToolsTab
                    device={chosen}
                    deviceOnline={chosen.online}
                    grant={grant}
                    tool={openTool}
                    onTool={setOpenTool}
                    onMachine={() => {
                      setOpenTool(null);
                      setTab("machine");
                    }}
                    onBrowser={() => {
                      setOpenTool(null);
                      setTab("screen");
                      setScreenView("browser");
                    }}
                  />
                ) : null}
                {page === "device" && tab === "machine" && grant ? (
                  <section className="tab-body">
                    <SystemPage
                      grant={grant}
                      device={chosen}
                      deviceOnline={chosen?.online}
                      consoleStartedAt={consoleStartedAt}
                      consoleHealth={consoleHealth}
                      /* **ONE MACHINE HAS ONE CURRENCY (the thirty-fourth list).** The machine's
                         page computes its target with the same helper Home's attention block calls,
                         from the same fleet and the same installer read, so a machine Home calls
                         behind cannot call itself current on its own Machine tab. */
                      fleet={devices}
                      vitals={chosen ? vitals[chosen.id] ?? [] : []}
                      revealAnchor={revealAnchor ?? undefined}
                      onAnchorRevealed={() => setRevealAnchor(null)}
                    />
                  </section>
                ) : null}
                {/* The persistent shell retains this host across global routes; visibility alone controls its feeds. */}
                {chosen && grant && grant.deviceId === chosen.id && (
                  <div
                    className="page terminal-page"
                    hidden={!(page === "device" && tab === "terminal")}
                  >
                    <section className="panel terminal-panel">
                      <TerminalWorkspace
                        key={grant.deviceId}
                        grant={grant}
                        visible={page === "device" && tab === "terminal"}
                        deviceOnline={chosen.online}
                        lastSeenMs={lastHeardMs(chosen)}
                        deviceName={chosen.name ?? shortId(chosen.id)}
                        liveLines={live.lines}
                        liveRunning={live.running}
                        liveState={live.state}
                        liveLagged={live.lagged}
                        tokenNames={tokenNames}
                        onGrantRefused={() => setGrantStale(true)}
                        newSession={newSession ?? undefined}
                        onNewSessionHandled={() => setNewSession(null)}
                      />
                    </section>
                  </div>
                )}
              </>
            )}
          </DevicePageShell>
        )}
      </main>
      {phone && <MobileTabBar page={page} onPage={go} navigationOpen={navigationOpen} local={localScope} />}

      {connect && (
        <ConnectSheet
          key={connect.device?.id ?? "fleet"}
          device={connect.device}
          devices={devices}
          initialSection={connect.section}
          onTokensChanged={() => void readTokens()}
          onClose={() => {
            setConnect(null);
            setAccessRevision((current) => current + 1);
          }}
          onManageTokens={() => {
            setConnect(null);
            setAccessFocusTokenId(null);
            setAccessRevision((current) => current + 1);
            go("access");
          }}
        />
      )}

      {notice && (
        <div className="toast" role="status">
          {notice}
          <button type="button" onClick={() => setNotice(null)}>Dismiss</button>
        </div>
      )}

      {renaming && (
        <Modal title={`Rename ${renaming.name ?? shortId(renaming.id)}`} onClose={() => setRenaming(null)}>
          <label htmlFor="rename">Name</label>
          <input
            id="rename"
            value={draftName}
            onChange={(event) => setDraftName(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter") void applyRename();
            }}
            placeholder="leave empty to use the machine's own hostname"
          />
          <div className="modal-actions">
            <button type="button" onClick={() => setRenaming(null)}>Cancel</button>
            <button type="button" className="primary" onClick={() => void applyRename()}>Save</button>
          </div>
        </Modal>
      )}

      {removing && (
        <Modal title={`Remove ${removing.name ?? shortId(removing.id)}?`} onClose={() => setRemoving(null)}>
          <p className="hint">
            
            Its channel closes now and it cannot reconnect. The app keeps running and can be enrolled
            again with a new code.
          </p>
          <div className="modal-actions">
            <button type="button" onClick={() => setRemoving(null)}>Cancel</button>
            <button type="button" className="danger" onClick={() => void applyRemove()}>Remove</button>
          </div>
        </Modal>
      )}
    </div>
  );
}

/** Mounted only for an open phone drawer, so desktop navigation never locks the document. */
function NavigationDrawer({ panel, layer, onClose }: {
  panel: RefObject<HTMLElement | null>;
  layer: RefObject<HTMLElement | null>;
  onClose: () => void;
}) {
  const id = useRef({});
  const top = useTopDialog(id.current);
  const close = useRef(onClose);
  close.current = onClose;
  useDialogIsolation(layer, top);
  useEffect(() => {
    const element = panel.current;
    if (!element) return;
    // **A DEVICE PAGE HAS NO CURRENT MARKER IN THE RAIL.** Rail.tsx gives the one `aria-current`
    // to the machine's own tab in the main content, so on `#device/...` the drawer found nothing
    // and focus stayed on the trigger behind the dialog. Fall back to the machine workspace's
    // group button (the closest thing to "where am I"), and then to the drawer's first stop.
    const target =
      element.querySelector<HTMLElement>('[aria-current="page"]') ??
      element.querySelector<HTMLElement>(".rail-context .rail-btn") ??
      getSequentialFocusable(element)[0];
    target?.focus();
  }, [panel]);
  useEffect(() => {
    if (!top) return;
    const key = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        close.current();
      } else if (event.key === "Tab") {
        const focusable = getSequentialFocusable(panel.current);
        const first = focusable[0];
        const last = focusable[focusable.length - 1];
        if (event.shiftKey && (document.activeElement === first || !panel.current?.contains(document.activeElement))) {
          event.preventDefault(); last?.focus();
        } else if (!event.shiftKey && (document.activeElement === last || !panel.current?.contains(document.activeElement))) {
          event.preventDefault(); first?.focus();
        }
      }
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [panel, top]);
  return null;
}

/**
 * The operator's token list, asked for beside the devices and the audit.
 *
 * The audit resolves each line's `token_id` through it, so it is fetched with the data the page draws —
 * but it is a convenience, not the load. A console that refuses it (an older build without the route,
 * a session that may not read it, a poll that catches a restart) answers with an empty list: the table
 * keeps the ids, which are the fact, and the page keeps working.
 */
function tokensOrEmpty(): Promise<TokenMeta[]> {
  return api.tokens().catch(() => []);
}

function describe(cause: unknown): string {
  if (cause instanceof HttpError) return `${cause.status} ${cause.code}`;
  return cause instanceof Error ? cause.message : String(cause);
}

/**
 * The console's sentence on the page begins with a capital.
 *
 * `/auth`'s refusal is written lowercase because it is also a JSON field ("that token was not
 * accepted; …"); drawn in the panel it is the console speaking to the operator, so it opens like
 * the page's other sentences. Only the first character moves: the flag name and the number are
 * the server's words (audit-39 F6).
 */
function asSentence(text: string): string {
  return text.length === 0 ? text : text[0].toUpperCase() + text.slice(1);
}

/// The hub's Access destination when a local entry recorded a usable hub origin. Only an absolute
/// http(s) URL is a signpost; a missing or malformed value leaves no link rather than a dead one.
/// The local entry never calls the hub: this is an address for the operator to open.
function hubAccessUrl(origin?: string): string | null {
  if (!origin) return null;
  try {
    const url = new URL(origin);
    if (url.protocol !== "http:" && url.protocol !== "https:") return null;
    url.hash = "access";
    return url.toString();
  } catch {
    return null;
  }
}
