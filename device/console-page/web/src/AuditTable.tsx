import {
  capSentence,
  windowLoadingSentence,
  type WindowCounts
} from "./activityMerge";
import { Fragment, useEffect, useId, useMemo, useRef, useState } from "react";
import { api, HttpError, type AuditLine, type AuditSource, type Device, type TokenMeta } from "./api";
import { auditFailed, filterAudit, type AuditFilter } from "./auditFilter";
import { Skeleton } from "./ui/Skeleton";
import {
  dayCut,
  dayIndex,
  dayLabel,
  dateTimeInputValue,
  parseDateTimeInput,
  presetRange,
  rangeSentence,
  rangeText,
  RANGE_PRESETS,
  todayWindow,
  type AuditPreset,
  type AuditRange,
  type RangeFacts
} from "./auditTime";
import { auditCsv, auditCsvName, auditJsonl, auditJsonlName } from "./audit-export";
import { downloadFile } from "./download";
import { ExportCancelled, ExportInterrupted, type ExportProgress } from "./exportStream";
import { bytes as spellBytes } from "./runFormat";
import { Moment } from "./Clock";
import { age, shortDeviceName, shortId } from "./format";
import { auditWindowSpan } from "./auditSource";
import { AuditSourceLine } from "./AuditSourceLine";
import { ConsoleCaller } from "./CallerMark";
import { JoinLine, JoinMark, joinRecordSentence } from "./JoinMark";
import { markOf, type JoinMarks } from "./joinMarks";
import { EvidenceInspector } from "./EvidenceInspector";
import "./styles/activity.css";

/**
 * The counts of a window nothing was asked about.
 *
 * A fleet window, a range's answer and a console without a join read all draw this: it asks about
 * nothing, so it says nothing. Naming it once is what keeps `JoinLine` from being called with a
 * fresh object per render.
 */
const EMPTY_JOIN = { one: 0, console: 0, unknown: 0, asked: 0 };
import { tokenFact, tokenLabel } from "./tokenFact";
import { useMediaQuery } from "./useMediaQuery";

/**
 * How many lines the page asks the console for. `/audit?limit=` accepts up to 1000 (`MAX_LOG_LIMIT`
 * in `device/console/src/http.rs`); the page asks for the cap so a full day is on screen and the
 * timeline's "Today" is the day, not the newest slice. P2-12 measured what 1000 rows cost.
 */
export const AUDIT_WINDOW = 1000;

const EMPTY: AuditFilter = { device: "", token: "", tool: "", status: "all" };

/**
 * How much new data redraws the export progress row.
 *
 * The transport hands over a page at a time and a page is far smaller than a render of this table
 * is costly: redrawing for every page of a 15 MiB answer would spend more time than reading it.
 * The row is a count, not a byte meter, so a step only has to be small enough to look live.
 */
const PROGRESS_LINES_STEP = 250;
const PROGRESS_BYTES_STEP = 256 * 1024;

/** The Time control's mode: the newest window, one preset, or the custom pair. */
type TimeMode = "window" | AuditPreset | "custom";

/** The table's scope: the machine in the header, or the whole fleet. */
export type AuditScope = "machine" | "all";

/** "a", "a and b", "a, b and c" — the one spelling the filter sentence uses. */
function joinAnd(parts: string[]): string {
  if (parts.length <= 1) return parts[0] ?? "";
  return parts.slice(0, -1).join(", ") + " and " + parts[parts.length - 1];
}

/**
 * The sentence for a filter that hides every line: names what is narrowing the table, so the clear
 * next to it has an object. The caller's `emptyFiltered` replaces it whole.
 */
function filterSentence(args: {
  filter: AuditFilter;
  range: AuditRange | null;
  scope: AuditScope;
  selectedDeviceId: string | null;
  deviceNames: ReadonlyMap<string, string>;
  tokenNames: ReadonlyMap<string, string>;
}): string {
  const { filter, range, scope, selectedDeviceId, deviceNames, tokenNames } = args;
  const parts: string[] = [];
  if (scope === "machine" && selectedDeviceId !== null) {
    parts.push(`the machine ${deviceNames.get(selectedDeviceId) ?? shortId(selectedDeviceId)}`);
  } else if (filter.device !== "") {
    parts.push(`the machine ${deviceNames.get(filter.device) ?? shortId(filter.device)}`);
  }
  if (filter.token !== "") parts.push(`the token ${tokenLabel(filter.token, tokenNames)}`);
  if (filter.tool.trim() !== "") parts.push(`the search “${filter.tool.trim()}”`);
  if (filter.status !== "all") {
    parts.push(filter.status === "ok" ? "succeeded calls" : "failed calls");
  }
  if (range !== null) parts.push(`the range ${rangeText(range)}`);
  if (parts.length === 1 && range !== null) return `No calls in ${parts[0]}.`;
  return `No calls match ${joinAnd(parts)}.`;
}

/**
 * One key per line, stable across filtering and polling.
 *
 * The key is the line's content plus its ordinal among identical lines in the FULL list, not its
 * index in the filtered one: a filter that keeps an open row must keep it open, and the five-second
 * poll returns new objects for the same lines. A content-only key would collapse two identical lines
 * into one; the ordinal is what keeps them apart. The token id is part of the content: two lines that
 * differ only in which token made the call are different facts, so a reordered poll must not move the
 * open row from one token to the other.
 */
function lineKeys(lines: AuditLine[]): Map<AuditLine, string> {
  const seen = new Map<string, number>();
  const keys = new Map<AuditLine, string>();
  for (const line of lines) {
    const base = [
      line.ts_ms,
      line.kind,
      line.device_id ?? "",
      line.token_id ?? "",
      line.tool ?? "",
      line.detail ?? "",
      line.status
    ].join("|");
    const ordinal = seen.get(base) ?? 0;
    seen.set(base, ordinal + 1);
    keys.set(line, `${base}|${ordinal}`);
  }
  return keys;
}

/// The run id `run_detail` wrote into the audit line: `run <id> exited 0 in 42 ms`.
function runIdFromDetail(detail: string | null | undefined): string | null {
  const match = /^run (\S+) /.exec(detail ?? "");
  return match ? match[1] : null;
}

type Day = { key: string; label: string; lines: AuditLine[] };

/**
 * **THE TABLE OPENS ON THE SAME AMOUNT OF RECORD AS THE TIMELINE (the thirty-first list).** Measured
 * at 1440 on `0.3.273-ux128`: switching to `Table` built **17,074 elements** and a **41,467 px**
 * page in 478 ms — 1,001 rows at once, with no cap sentence and no door — while the Timeline beside
 * it drew **60** and offered `Show the rest of today (865 more)`. The two views are the same data;
 * they must open on the same amount of it. The number is imported from the Timeline rather than
 * written twice, so the two cannot drift.
 */
const TABLE_DAY_VISIBLE = 60;

/** The rows grouped by day, newest day first, on the one cut the page counts at. */
function byDay(lines: AuditLine[], now: number, cutMs: number): Day[] {
  const days: Day[] = [];
  for (const line of lines) {
    const key = String(dayIndex(line.ts_ms, cutMs));
    const current = days[days.length - 1];
    if (current && current.key === key) current.lines.push(line);
    else days.push({ key, label: dayLabel(line.ts_ms, now, cutMs), lines: [line] });
  }
  return days;
}

/**
 * The record: what was called, by which token, with what result.
 *
 * The row is the target — one chevron, no per-row Details button — and the record opens in place.
 * There is no nested scroller: an open record belongs to the page, and the page scrolls. The device
 * column shows the machine's name (the id stays in its title), the exact time is in the title of the
 * relative one, and the record is a two-column grid rather than a fact list stretched across 900 px.
 */
export function AuditTable({
  lines,
  devices,
  tokens,
  selectedDeviceId = null,
  onOpenRun,
  onManageToken,
  onConnect,
  empty = "No calls yet. Calls routed through this console are written here; a call made " +
    "straight to a machine's own endpoint is not.",
  emptyFiltered,
  filter: sharedFilter,
  onFilter,
  range: sharedRange,
  onRange,
  rangeFacts = null,
  rangeError = false,
  dayStartMs = null,
  scope: sharedScope,
  onScope,
  capped = false,
  cappedMachine = null,
  atLimit = false,
  windowCounts = null,
  loading = false,
  loadingFailed = false,
  loadingMachine = null,
  unread = false,
  source = null,
  join = null
}: {
  lines: AuditLine[];
  capped?: boolean;
  /** The machine whose window was cut, or `null` for the fleet's; the notice names it. */
  cappedMachine?: string | null;
  /**
   * True when the fetched window came back with exactly the requested limit. The page dropped
   * nothing, so this is not `capped`; the sentence names the window's limit and claims nothing
   * about the lines behind it, which the server cannot prove exist.
   */
  atLimit?: boolean;
  /**
   * What this table withheld from the fetched window. Unlike the timeline, the table is the audit
   * and draws the channel boundaries too, so the page hands it `boundaries: 0` and the merged list's
   * length as the drawn count; only repeated keys are withheld here.
   */
  windowCounts?: WindowCounts | null;
  /** True while a changed scope's window is being read; the table says so instead of the old rows. */
  loading?: boolean;
  /** True when that read failed: hide the old rows, but do not keep saying the table is reading. */
  loadingFailed?: boolean;
  /** The machine whose window is being read, or `null` for the fleet's. */
  loadingMachine?: string | null;
  /**
   * True when the page holds no audit window because its read is still out, or failed. The table's
   * empty sentence is a claim about the record, and an unread table cannot make it; the page states
   * the read instead. Rows in hand (live, or a range's answer) are still drawn.
   */
  unread?: boolean;
  /**
   * The file the window is read from, as `/audit/source` served it. The line sits beside the cap
   * sentence; absent or unreadable facts draw nothing rather than a guess.
   */
  source?: AuditSource | null;
  /**
   * **THE MACHINE'S HALF OF EACH CALL (the ledger's third item).** The audit line and the machine's
   * journal both carry one `trace.call`; this is what the machine answered when the page asked which
   * of those traces it still holds. Absent for a fleet window (no one journal answers for it), and
   * then every row is `unknown` and nothing is marked.
   */
  join?: JoinMarks | null;
  devices: Device[];
  tokens: TokenMeta[];
  /** The machine the operator is on; the default scope follows it when it exists. */
  selectedDeviceId?: string | null;
  /** Open a run's record on the device; only the Activity page can navigate to Runs. */
  onOpenRun?: (deviceId: string, runId: string) => void;
  /**
   * Open the Connect sheet on the token a record names, so revoking the credential behind a call is
   * one action from the row rather than a trip through the account menu.
   */
  onManageToken?: (tokenId: string) => void;
  /** Open the Connect sheet on the endpoint tab: the action an empty record offers. */
  onConnect?: () => void;
  /** The sentence for no lines at all. */
  empty?: string;
  /**
   * The sentence for a filter that matches nothing. The default names the active filters, so a
   * caller that supplies one takes over that explanation as well.
   */
  emptyFiltered?: string;
  /**
   * The six filters are the page's when it wants them shared with the timeline (its search is the
   * table's tool field, its chip the table's device). Omitted, the table owns the same state, which
   * is how it is tested and how it stood alone.
   */
  filter?: AuditFilter;
  onFilter?: (filter: AuditFilter) => void;
  /**
   * The Table's chosen time range, in `[from, to)`. Omitted or `null` is the newest window the
   * page already holds; a range is a different read, so the page hands the table that answer.
   */
  range?: AuditRange | null;
  onRange?: (range: AuditRange | null) => void;
  /** What the range's answer proved about its bounds: where coverage starts, where the scan cut. */
  rangeFacts?: RangeFacts | null;
  /** The range's read failed; the table says so instead of drawing another window's rows. */
  rangeError?: boolean;
  /**
   * The console host's midnight, from `/audit/day`: the cut the day labels and the Today preset
   * use. Absent (an older console, or a failed read) keeps the browser's own day.
   */
  dayStartMs?: number | null;
  scope?: AuditScope;
  onScope?: (scope: AuditScope) => void;
}) {
  const [ownFilter, setOwnFilter] = useState<AuditFilter>(EMPTY);
  const filter = sharedFilter ?? ownFilter;
  const setFilter = onFilter ?? setOwnFilter;
  // The range is the page's when the page can issue the request; standalone, the table owns it.
  const [ownRange, setOwnRange] = useState<AuditRange | null>(null);
  // `undefined` is "the caller did not take the control", `null` is "the newest window": a parent
  // that passes a range without a callback still owns what the table draws.
  const range = sharedRange !== undefined ? sharedRange : ownRange;
  const setRange = onRange ?? setOwnRange;
  // The control's mode. A link carries a range's moments but not the preset that chose them, so a
  // restored range opens as Custom with its two fields filled; choosing a preset sets its own mode.
  const [timeMode, setTimeMode] = useState<TimeMode>(sharedRange ? "custom" : "window");
  const [customFrom, setCustomFrom] = useState(() =>
    dateTimeInputValue((sharedRange ?? presetRange("hour")).from)
  );
  const [customTo, setCustomTo] = useState(() =>
    dateTimeInputValue((sharedRange ?? presetRange("hour")).to)
  );
  const rangeKey = range === null ? "" : `${range.from}:${range.to}`;
  const lastRangeKey = useRef(rangeKey);
  useEffect(() => {
    if (rangeKey === lastRangeKey.current) return;
    lastRangeKey.current = rangeKey;
    // A refusal answered for the range the operator left; the page no longer draws those rows.
    setExportNotice(null);
    if (range === null) {
      setTimeMode("window");
      return;
    }
    setTimeMode("custom");
    setCustomFrom(dateTimeInputValue(range.from));
    setCustomTo(dateTimeInputValue(range.to));
  }, [rangeKey]);
  const [ownScope, setOwnScope] = useState<AuditScope>(selectedDeviceId ? "machine" : "all");
  const scope = sharedScope ?? ownScope;
  const setScope = onScope ?? setOwnScope;
  const [openKey, setOpenKey] = useState<string | null>(null);
  const inspectorId = useId();
  const opener = useRef<HTMLButtonElement>(null);
  const record = useRef<HTMLElement>(null);
  const closeInspector = () => {
    setOpenKey(null);
    if (opener.current?.isConnected) opener.current.focus({ preventScroll: true });
    else record.current?.focus({ preventScroll: true });
  };
  // **WHICH DAYS THE OPERATOR HAS OPENED PAST THE FOLD.** Same idea as the Timeline's `openDays`: a
  // day opens on its newest rows and one door states the rest; pressing it draws the whole day.
  const [openDays, setOpenDays] = useState<Record<string, boolean>>({});
  // THE SCOPE IS THE SELECTION. Activity follows the machine in the header unless the operator asks
  // for the fleet's record.
  const applied = useMemo(
    () =>
      scope === "machine" && selectedDeviceId
        ? { ...filter, device: selectedDeviceId }
        : filter,
    [scope, selectedDeviceId, filter]
  );
  const nowMs = Date.now();
  const cutMs = dayCut(dayStartMs, nowMs);
  // The Status filter is the day's outcome filter unless a range - the explicit date scope -
  // is drawn; then the range's own answer is the date bound and the day is not applied twice.
  const shown = useMemo(
    () => filterAudit(lines, applied, range === null ? todayWindow(dayStartMs, nowMs) : null),
    [lines, applied, range, dayStartMs, nowMs]
  );
  const keys = useMemo(() => lineKeys(lines), [lines]);
  const selected = loading || loadingFailed || (range !== null && rangeError)
    ? null
    : shown.find((line) => (keys.get(line) ?? String(line.ts_ms)) === openKey) ?? null;
  useEffect(() => {
    if (openKey !== null && selected === null) setOpenKey(null);
  }, [openKey, selected]);
  // THE WINDOW'S SPAN, NOT THE FILE'S LIFETIME (audit-44 F10). `lines` is the window the page holds
  // — the fetched list plus live lines — before this table's filters narrow the rows. A chosen range
  // is a different read with its own sentence, so it draws the file's facts without this window's.
  const windowSpan = useMemo(() => auditWindowSpan(lines), [lines]);
  const tokenNames = useMemo(() => new Map(tokens.map((entry) => [entry.id, entry.name])), [tokens]);
  const days = useMemo(() => byDay(shown, nowMs, cutMs), [shown, nowMs, cutMs]);

  // Only the tokens that appear in the window the page holds: the control stays short, and an option
  // always matches at least one line. Sorted by the label the operator reads rather than by id, so a
  // poll that reorders the lines cannot reorder the options under their caret.
  const tokenOptions = useMemo(() => {
    const ids = new Set(
      lines
        .map((line) => line.token_id)
        .filter((id): id is string => id != null && id !== "")
    );
    return Array.from(ids)
      .map((id) => ({ id, label: tokenLabel(id, tokenNames) }))
      .sort((left, right) => left.label.localeCompare(right.label) || left.id.localeCompare(right.id));
  }, [lines, tokenNames]);

  const fleet = new Set(devices.map((device) => device.id));
  const deviceNames = useMemo(
    () => new Map(devices.map((device) => [device.id, device.name ?? shortId(device.id)])),
    [devices]
  );
  // The fleet's names are what say which prefix they share; a retired id is not in it and keeps
  // its whole short id.
  const fleetNames = useMemo(() => Array.from(deviceNames.values()), [deviceNames]);
  const [copied, setCopied] = useState<string | null>(null);
  // The export route's refusal (a range the scan bound cannot prove) is a sentence, not a file.
  // It remembers the range it answered for: a refusal arriving after the operator chose another
  // range belongs to rows the page no longer shows.
  const [exportNotice, setExportNotice] = useState<{
    text: string;
    /// The route's own answer, kept as the alert's title: the page sentence is the operator's,
    /// the status, code and device words are evidence.
    detail: string | null;
    rangeKey: string;
  } | null>(null);
  // How far the running export has read, and the handle that stops it. `null` is no export
  // running; the signal is the page's, so cancelling is one abort and not a navigation.
  const [exportProgress, setExportProgress] = useState<ExportProgress | null>(null);
  const exportAbort = useRef<AbortController | null>(null);
  // The progress the row was last drawn with: the throttle compares against what the operator
  // has seen, not against a state value the render may not have taken yet.
  const exportReported = useRef<ExportProgress | null>(null);
  useEffect(() => () => exportAbort.current?.abort(), []);
  // THE OPENER IS IN THE ROW, NOT AT ITS FAR END. A phone cannot see a sixth column, and the old
  // 44 rem table made opening one record cost a sideways swipe; below 640 px the disclosure is the
  // When cell and the chevron column is not rendered at all. The desktop table is unchanged.
  const wide = useMediaQuery("(min-width: 640px)");
  // The phone folds the filters behind one disclosure (audit-41 F4): the measured form spent 296 px
  // of the first screen on eight controls and put the first record at y=746, under the rail. `narrow`
  // is its own query, not `!wide`: an environment without `matchMedia` answers false here and keeps
  // the desktop placement, exactly as `useMediaQuery` documents.
  const narrow = useMediaQuery("(max-width: 639px)");
  // The one Export control is a menu; a menu is a layer, not a section, so a press elsewhere closes it.
  const exportRef = useRef<HTMLDetailsElement>(null);
  useEffect(() => {
    const onDown = (event: MouseEvent) => {
      if (exportRef.current && !exportRef.current.contains(event.target as Node)) {
        exportRef.current.removeAttribute("open");
      }
    };
    document.addEventListener("mousedown", onDown);
    return () => document.removeEventListener("mousedown", onDown);
  }, []);
  const retired = Array.from(
    new Set(
      lines
        .map((line) => line.device_id)
        .filter((id): id is string => id != null && id !== "" && !fleet.has(id))
    )
  ).sort();

  // How many of the table's own filters are narrowing it: the disclosure at 390 says the count,
  // because a filter the operator cannot see must not be a filter they forget. The scope is not in
  // it (on a machine page it is the default, not a choice) and neither is a hidden Device control.
  const filterCount =
    (filter.device !== "" ? 1 : 0) +
    (filter.token !== "" ? 1 : 0) +
    (filter.tool.trim() !== "" ? 1 : 0) +
    (filter.status !== "all" ? 1 : 0) +
    (range !== null ? 1 : 0);
  const hasFilter = filterCount > 0;

  const clear = () => {
    setFilter(EMPTY);
    // The range is a filter too: clearing must put the newest window back, which is a prop change
    // the page answers by drawing the window it already holds.
    lastRangeKey.current = "";
    setExportNotice(null);
    setTimeMode("window");
    setRange(null);
    setOpenKey(null);
  };

  // The empty state's clear also widens the machine scope, which the toolbar's Clear leaves alone:
  // an empty state the operator cannot leave is a dead end, and the scope is how Activity follows
  // the header's machine by default.
  const clearAll = () => {
    clear();
    setScope("all");
  };

  /** Apply one range (or the newest window) and remember how the control should name it. */
  const applyRange = (next: AuditRange | null, mode: TimeMode) => {
    lastRangeKey.current = next === null ? "" : `${next.from}:${next.to}`;
    // The control moved: any refusal still on screen answered for the range it just left.
    setExportNotice(null);
    setTimeMode(mode);
    setRange(next);
  };

  /** The custom pair as a range, or `null` while either field is not one. */
  const customRange = (): AuditRange | null => {
    const from = parseDateTimeInput(customFrom);
    const to = parseDateTimeInput(customTo);
    if (from === null || to === null || from >= to) return null;
    return { from, to };
  };

  const chooseTime = (value: string) => {
    if (value === "window") {
      applyRange(null, "window");
      return;
    }
    if (value === "custom") {
      const base = range ?? presetRange("hour");
      setCustomFrom(dateTimeInputValue(base.from));
      setCustomTo(dateTimeInputValue(base.to));
      setTimeMode("custom");
      return;
    }
    const preset = value as AuditPreset;
    applyRange(presetRange(preset, Date.now(), dayStartMs), preset);
  };

  /** Put the one Export menu away: it is a layer, not a section of the form. */
  const closeExport = () => exportRef.current?.removeAttribute("open");

  const exportCsv = () => {
    if (shown.length === 0) return;
    downloadFile(
      auditCsvName(new Date()),
      auditCsv(
        shown,
        (id) => (id ? (deviceNames.get(id) ?? shortId(id)) : ""),
        (id) => (id ? tokenLabel(id, tokenNames) : "")
      ),
      "text/csv;charset=utf-8"
    );
  };

  /**
   * Save what the Time control drew. A chosen range is the console's file — its filename, its
   * bounds headers, its refusal when the scan bound cannot prove it. The newest window has no
   * bounds to ask for, so the lines in hand are written here, in the same chronological JSON Lines.
   *
   * The range's answer is read as it arrives: the progress row counts what is in hand, Cancel
   * aborts the one request, and a transfer that dies says how many lines it had read before it
   * did. Nothing partial is ever saved under the range's filename.
   */
  const exportFile = async () => {
    if (range === null) {
      if (lines.length === 0) return;
      downloadFile(auditJsonlName(lines), auditJsonl(lines), "application/x-ndjson");
      setExportNotice(null);
      return;
    }
    if (exportAbort.current !== null) return;
    // The refusal names the range it answered for, even if it lands after the operator left it.
    const askedRange = rangeKey;
    const controller = new AbortController();
    exportAbort.current = controller;
    exportReported.current = null;
    setExportNotice(null);
    setExportProgress({ lines: 0, bytes: 0 });
    try {
      const answer = await api.auditExport(
        range,
        applied.device === "" ? undefined : applied.device,
        {
          signal: controller.signal,
          onProgress: (progress) => {
            const shown = exportReported.current;
            if (
              shown !== null &&
              progress.lines - shown.lines < PROGRESS_LINES_STEP &&
              progress.bytes - shown.bytes < PROGRESS_BYTES_STEP
            ) {
              return;
            }
            exportReported.current = progress;
            setExportProgress(progress);
          }
        }
      );
      downloadFile(answer.filename, answer.body, "application/x-ndjson");
      // A later answer that succeeds supersedes the refusal the operator retried.
      setExportNotice(null);
    } catch (error) {
      // The failure's own words are the alert's title whichever branch announces it: the page
      // sentence is the operator's, the status, code and message are evidence. An interrupted
      // read's evidence is its stopping sentence; a cancellation computes it and drops it.
      const detail =
        error instanceof HttpError
          ? `${error.status} ${error.code}${error.message !== error.code ? `: ${error.message}` : ""}`
          : error instanceof Error
            ? error.message
            : String(error);
      if (error instanceof ExportCancelled) {
        // Cancelling is the operator's choice, not a failure: no alert, no file, no apology.
      } else if (error instanceof ExportInterrupted) {
        setExportNotice({
          text: `The console could not finish the export after ${error.linesRead} ${
            error.linesRead === 1 ? "line" : "lines"
          }. No partial file was saved.`,
          detail,
          rangeKey: askedRange
        });
      } else {
        setExportNotice({
          text:
            error instanceof HttpError
              ? "The console refused this export. Narrow the range and try again."
              : "The console could not answer the export. Try again.",
          detail,
          rangeKey: askedRange
        });
      }
    } finally {
      exportAbort.current = null;
      setExportProgress(null);
    }
  };

  const copyDevice = async (id: string, key: string) => {
    try {
      await navigator.clipboard.writeText(id);
      setCopied(key);
    } catch {
      // The id is selectable text; a refused clipboard is not an error the table should shout about.
    }
  };

  const toggle = (key: string, button: HTMLButtonElement) => {
    if (openKey === key) {
      closeInspector();
      return;
    }
    opener.current = button;
    setOpenKey(key);
  };

  const narrowed =
    (scope === "machine" && selectedDeviceId !== null) ||
    filter.device !== "" ||
    filter.token !== "" ||
    filter.tool.trim() !== "" ||
    filter.status !== "all" ||
    range !== null;
  // **THE SCOPE IS THE REQUEST, NOT A FILTER.** A machine scope is what the window was fetched
  // for, so its count already describes it; these are the controls that narrow the rows in hand.
  const filterActive =
    filter.token !== "" ||
    filter.tool.trim() !== "" ||
    filter.status !== "all" ||
    (filter.device !== "" && (scope !== "machine" || selectedDeviceId === null));
  const match = filterActive ? { matched: shown.length, drawn: lines.length } : null;
  const emptySentence = narrowed
    ? (emptyFiltered ??
      filterSentence({
        filter,
        range,
        scope,
        selectedDeviceId,
        deviceNames,
        tokenNames
      }))
    : empty;

  const disclosure = (key: string, isOpen: boolean, line: AuditLine) => (
    <button
      type="button"
      className="audit-disclosure"
      aria-expanded={isOpen}
      aria-label={`${isOpen ? "Hide" : "Show"} the record for ${line.tool ?? line.kind}`}
      aria-controls={isOpen ? inspectorId : undefined}
      onClick={(event) => toggle(key, event.currentTarget)}
    >
      <span className="audit-chevron" aria-hidden="true">
        {isOpen ? "▾" : "›"}
      </span>
    </button>
  );

  return (
    <div className="audit-view">
      <div className="panel audit-toolbar activity-filterbar">
        {/* **ONE ROW, ONE EXPORT (audit-41 F4).** The measured form was eight controls in two rows,
            `Export JSONL` in the first and `Export CSV` in the second, and its own sentence named one
            format. Above the phone the fields share one band and the export is the one control at its
            end; at 390 the fields fold behind a counted `Filters` summary so the first record is on
            the first screen. The count is the filters the table is actually applying, not the
            controls it happens to draw: a hidden Device field is not a filter. */}
        <details className="audit-filter-fold" open={!narrow}>
          <summary className="audit-filter-summary">
            Filters{filterCount > 0 && ` (${filterCount})`}
          </summary>
          <div className="audit-filter-fields">
            {/* **ONE VOCABULARY: THE FILTER NAMES THE COLUMN IT NARROWS (the hundred-and-thirty-sixth
                list).** Measured 2026-11-11 at 1440: the toolbar named its fields TIME and TOOL OR DETAIL
                while the header row of the very table beneath them said When and What happened — two
                words for one column, on one screen. The labels are the headers now, and the scope pair,
                which had only an accessible name, carries a visible one in the same row of labels. */}
            <div className="audit-field">
              <span id="audit-scope-label">Scope</span>
              <div className="seg" role="group" aria-labelledby="audit-scope-label">
                <button
                  type="button"
                  aria-pressed={scope === "machine"}
                  disabled={!selectedDeviceId}
                  onClick={() => setScope("machine")}
                >
                  This machine
                </button>
                <button type="button" aria-pressed={scope === "all"} onClick={() => setScope("all")}>
                  All machines
                </button>
              </div>
            </div>
            <label className="audit-field">
              <span>When</span>
              <select value={timeMode} onChange={(event) => chooseTime(event.target.value)}>
                {/* **THE WINDOW SAYS WHAT IT IS.** "All time" named the newest 1,000 lines as the
                    whole record; the page has always drawn the newest window, and now the words do. */}
                <option value="window">Newest window</option>
                {RANGE_PRESETS.map((preset) => (
                  <option key={preset.value} value={preset.value}>
                    {preset.label}
                  </option>
                ))}
                <option value="custom">Custom…</option>
              </select>
            </label>
            {timeMode === "custom" && (
              <>
                <label className="audit-field">
                  <span>From</span>
                  <input
                    type="datetime-local"
                    value={customFrom}
                    onChange={(event) => setCustomFrom(event.target.value)}
                  />
                </label>
                <label className="audit-field">
                  <span>To</span>
                  <input
                    type="datetime-local"
                    value={customTo}
                    onChange={(event) => setCustomTo(event.target.value)}
                  />
                </label>
                <button
                  type="button"
                  disabled={customRange() === null}
                  onClick={() => {
                    const chosen = customRange();
                    if (chosen !== null) applyRange(chosen, "custom");
                  }}
                >
                  Apply
                </button>
              </>
            )}
            {scope === "all" && (
              <label className="audit-field">
                <span>Machine</span>
                <select
                  value={filter.device}
                  onChange={(event) => setFilter({ ...filter, device: event.target.value })}
                >
                  <option value="">All machines</option>
                  {devices.map((device) => (
                    <option key={device.id} value={device.id}>
                      {device.name ?? shortId(device.id)}
                    </option>
                  ))}
                  {retired.map((id) => (
                    <option key={id} value={id}>
                      {shortId(id)}
                    </option>
                  ))}
                </select>
              </label>
            )}
            {tokenOptions.length > 0 && (
              <label className="audit-field">
                <span>Token</span>
                <select
                  value={filter.token}
                  onChange={(event) => setFilter({ ...filter, token: event.target.value })}
                >
                  <option value="">All tokens</option>
                  {tokenOptions.map((option) => (
                    <option key={option.id} value={option.id}>
                      {option.label}
                    </option>
                  ))}
                </select>
              </label>
            )}
            <label className="audit-field tool">
              <span>What happened</span>
              <input
                type="search"
                value={filter.tool}
                placeholder="filter by tool or detail"
                onChange={(event) => setFilter({ ...filter, tool: event.target.value })}
              />
            </label>
            <label className="audit-field">
              <span>Status</span>
              <select
                value={filter.status}
                onChange={(event) =>
                  setFilter({ ...filter, status: event.target.value as AuditFilter["status"] })
                }
              >
                <option value="all">All</option>
                <option value="ok">Succeeded</option>
                <option value="failed">Failed</option>
              </select>
            </label>
            {hasFilter && (
              <button type="button" onClick={clear}>
                Clear
              </button>
            )}
          </div>
        </details>
        {/* **ONE EXPORT CONTROL, BOTH FORMATS.** The measured card put `Export JSONL` beside Time
            and `Export CSV` at the row's far end, with the formats in two places (audit-41 F4). The
            summary is the one control; the menu holds the two files and their own names say what
            each one is: the CSV is the rows on screen, the JSON Lines is the window in hand (or the
            drawn range), oldest first, and the table's other filters do not apply to it. */}
        <details className="audit-export-menu" ref={exportRef}>
          <summary
            className="audit-export-summary"
            title="Download the rows on screen as CSV, or the window in hand (or the drawn range) as JSON Lines"
          >
            Export
          </summary>
          <div className="audit-export-formats">
            {/* **THE RANGE THE OPERATOR CHOSE IS THE RANGE THAT LEAVES.** A chosen time range is the
                console's own file — its filename, its bounds headers, its refusal when the scan
                bound cannot prove it. The newest window has no bounds to ask for, so the lines in
                hand are written here. A range that drew nothing leaves nothing: disabled when the
                range's own answer held no lines, because the route would answer with a zero-byte
                file and no sentence. The count is the range's answer, not the filters' rows. */}
            <button
              type="button"
              className="audit-export"
              disabled={loading || rangeError || lines.length === 0 || exportProgress !== null}
              onClick={() => {
                closeExport();
                void exportFile();
              }}
              title={
                range === null
                  ? `Export JSONL: the newest window in hand — ${lines.length} ${
                      lines.length === 1 ? "line" : "lines"
                    }, oldest first; the table's other filters do not apply`
                  : `Export JSONL: the drawn range ${rangeText(range)}, oldest first; the table's other filters do not apply`
              }
              aria-label={
                range === null
                  ? `Export JSONL: the newest window in hand — ${lines.length} ${
                      lines.length === 1 ? "line" : "lines"
                    }, oldest first; the table's other filters do not apply`
                  : `Export JSONL: the drawn range ${rangeText(range)}, oldest first; the table's other filters do not apply`
              }
            >
              Export JSONL
            </button>
            {/* **A MENU WITH ONE ITEM HIDES THE FEATURE.** "Export CSV" was behind an unlabelled
                "⋯" whose only content it was: a discovery problem for the one action here that
                leaves the page with data. It is a labelled item in the one Export menu. */}
            <button
              type="button"
              className="audit-export"
              disabled={shown.length === 0}
              onClick={() => {
                closeExport();
                exportCsv();
              }}
              title="Download the rows on screen as CSV"
            >
              Export CSV
            </button>
          </div>
        </details>
      </div>

      {exportProgress !== null && (
        // **A LONG READ SAYS HOW FAR IT IS AND CAN BE STOPPED.** The count is the page's own
        // measurement of the answer in hand, not a guess at the range's size; Cancel aborts the
        // one request and is not a failure.
        <div className="audit-export-progress" role="status" aria-live="polite">
          <span>
            Reading the export… {exportProgress.lines}{" "}
            {exportProgress.lines === 1 ? "line" : "lines"} (
            {spellBytes(exportProgress.bytes)})
          </span>
          <button type="button" onClick={() => exportAbort.current?.abort()}>
            Cancel
          </button>
        </div>
      )}

      {exportNotice !== null && exportNotice.rangeKey === rangeKey && (
        // **A REFUSAL IS AN ALERT, NOT A HINT.** It says the operator's request failed, so it wears
        // the console's error surface and offers Dismiss, inline above the table it explains.
        <div className="alert-inline" role="alert">
          <span title={exportNotice.detail ?? undefined}>{exportNotice.text}</span>
          <button type="button" onClick={() => setExportNotice(null)}>
            Dismiss
          </button>
        </div>
      )}

      <div className="activity-layout">
        <section ref={record} className="panel activity-record" role="region" aria-label="Evidence" tabIndex={-1}>
          <header className="activity-record-head">
            <h2>Record</h2>
            <span className="hint">Select a row to inspect its evidence</span>
          </header>
      {/* **A RANGE'S SENTENCE IS THE FETCH'S, NOT THE FILTERS'.** It stays above the empty state
          and the table alike: a range that drew nothing still has to say which range it asked for
          and where the file's coverage starts, and a range that drew 342 lines says so before the
          operator's token/tool filters narrow the rows further. */}
      {range !== null && !loading && (
        <p className="hint audit-cap">
          {rangeError
            ? "The console could not read this range."
            : rangeSentence(range, lines.length, rangeFacts, match)}
        </p>
      )}
      {range !== null && rangeError ? null : loading ? (
        loadingFailed ? null : (
          <Skeleton className="audit-loading" label={windowLoadingSentence(loadingMachine)}>
            {[0, 1, 2].map((row) => (
              <Skeleton.Row key={row} />
            ))}
          </Skeleton>
        )
      ) : shown.length === 0 ? (
        unread && range === null ? null : (
          <div className="audit-empty">
            <p className="hint">{emptySentence}</p>
            {onConnect && !narrowed && (
              <button type="button" onClick={onConnect}>
                Connect a client
              </button>
            )}
            {narrowed && (
              <button type="button" onClick={clearAll}>
                Clear filters
              </button>
            )}
          </div>
        )
      ) : (
        <div className="audit-record-window">
          <div className="audit-window-context">
          {range === null && (capped || atLimit) && (
            // One sentence, two facts: rows were cut, or the request filled the window. Only the
            // second is true when a duplicate drop left fewer than 1000 rows on screen.
            <p className="hint audit-cap">
              {capSentence(
                AUDIT_WINDOW,
                cappedMachine,
                capped ? "capped" : "at-limit",
                windowCounts ?? null,
                match
              )}
            </p>
          )}
          <AuditSourceLine source={source} window={range === null ? windowSpan : null} />
          {range === null && (
            <JoinLine counts={join?.counts ?? EMPTY_JOIN} error={join?.error ?? null} />
          )}
          </div>
          <div className="table-scroll" tabIndex={0} role="region" aria-label="Audit lines">
          <table className="audit-table">
            <caption className="sr-only">Audit lines</caption>
            <thead>
              <tr>
                <th scope="col">When</th>
                <th scope="col">Machine</th>
                <th scope="col">Token</th>
                <th scope="col">What happened</th>
                <th scope="col">Status</th>

              </tr>
            </thead>
            {days.map((day) => (
              <tbody key={day.key}>
                <tr className="audit-day">
                  <th scope="colgroup" colSpan={5}>{day.label}</th>
                </tr>
                {(() => {
                  const expanded = openDays[day.key] === true;
                  const shownLines = expanded
                    ? day.lines
                    : day.lines.slice(0, TABLE_DAY_VISIBLE);
                  return shownLines.map((line) => {
                  const key = keys.get(line) ?? String(line.ts_ms);
                  const isOpen = openKey === key;
                  const failed = auditFailed(line);
                  const deviceError = failed && line.status < 400;
                  const deviceName = line.device_id
                    ? deviceNames.get(line.device_id) ?? shortId(line.device_id)
                    : "—";
                  const lineJoin = markOf(join, line);
                  return (
                    <Fragment key={key}>
                      <tr className={"audit-row" + (isOpen ? " is-selected" : "")}>
                        <td className="audit-when" title={new Date(line.ts_ms).toISOString()}>
                          {disclosure(key, isOpen, line)}
                          {/* **ONE CLOCK, WITH ONE SPACE BEFORE THE AGE (audit-43 F8).** The cell
                              said `08:46:18· 8s ago` — no space, because the gap was a 4 px margin
                              rather than a character. The shared `Moment` draws the clock and the
                              age with the one literal separator, and the time's `title` carries the
                              exact instant the cell never offered. */}
                          <Moment
                            ts={line.ts_ms}
                            age={age(line.ts_ms)}
                            ageClassName="audit-age"
                          />
                        </td>
                        <td title={line.device_id ? `${deviceName} (${line.device_id})` : deviceName}>
                          {wide ? (
                            deviceName
                          ) : (
                            <>
                              {/* THE PHONE COLUMN IS 67 px. The measured cell held
                                  "DESKTOP-9VH92BJ" in three lines and grew the row to 91 px; the
                                  part after the fleet's shared prefix fits on one line. The full
                                  name stays the cell's accessible name, and its title carries the
                                  name and the id a hover cannot show on a phone. */}
                              <span className="sr-only">{deviceName}</span>
                              <span className="audit-device-short" aria-hidden="true">
                                {line.device_id
                                  ? shortDeviceName(deviceName, fleetNames)
                                  : deviceName}
                              </span>
                            </>
                          )}
                          {line.caller === "console" && (
                            <>
                              {" "}
                              <ConsoleCaller className="audit-caller" />
                            </>
                          )}
                        </td>
                        <td className={line.token_id ? "audit-token" : "audit-token is-empty"}>
                          {line.token_id ? (
                            <span title={line.token_id}>{tokenLabel(line.token_id, tokenNames)}</span>
                          ) : (
                            "—"
                          )}
                        </td>
                        <td title={line.tool ?? undefined}>
                          {line.sentence ? (
                            <span>{line.sentence}</span>
                          ) : (
                            <span className="mono">{line.tool ?? line.detail ?? ""}</span>
                          )}
                          {deviceError && (
                            <>
                              {" "}
                              <span className="chip chip-warn" title={line.detail ?? undefined}>
                                error
                              </span>
                            </>
                          )}
                          {/* The row's own join, quiet: only a call whose other half has rotated out
                              of the machine's journal earns a word, and the record explains it. */}
                          {lineJoin === "console" && (
                            <>
                              {" "}
                              <JoinMark kind="console" />
                            </>
                          )}
                        </td>
                        <td>
                          <span
                            className={
                              "chip " +
                              (line.status >= 400 ? "chip-bad" : deviceError ? "chip-warn" : "chip-ok")
                            }
                            title={
                              deviceError
                                ? "HTTP 200: the machine answered with a JSON-RPC error, shown in the record"
                                : undefined
                            }
                          >
                            {line.status}
                          </span>
                        </td>

                      </tr>

                    </Fragment>
                  );
                  });
                })()}
                {openDays[day.key] !== true && day.lines.length > TABLE_DAY_VISIBLE && (
                  // **ONE DOOR, THE DAY'S OWN REST ON IT.** It is drawn outside the row map, after
                  // the rows it reveals, and its label states how many are behind it so a reader
                  // knows what the press costs before making it.
                  <tr className="audit-more-row">
                    <td colSpan={5}>
                      <button
                        type="button"
                        className="audit-more"
                        onClick={() =>
                          setOpenDays((current) => ({ ...current, [day.key]: true }))
                        }
                      >
                        Show the rest of {day.label} ({day.lines.length - TABLE_DAY_VISIBLE} more)
                      </button>
                    </td>
                  </tr>
                )}
              </tbody>
            ))}
          </table>
          </div>
        </div>
      )}
        </section>
        <EvidenceInspector
          id={inspectorId}
          selectedKey={selected === null ? null : openKey}
          summary={selected === null ? undefined : `${selected.tool ?? selected.kind} · ${selected.device_id ? deviceNames.get(selected.device_id) ?? shortId(selected.device_id) : "Console record"} · ${new Date(selected.ts_ms).toLocaleString()}`}
          onClose={closeInspector}
        >
          {selected !== null && (() => {
            const line = selected;
            const key = keys.get(line) ?? String(line.ts_ms);
            const runId = line.tool === "runs.exec" ? runIdFromDetail(line.detail) : null;
            const deviceName = line.device_id ? deviceNames.get(line.device_id) ?? shortId(line.device_id) : "—";
            const lineJoin = markOf(join ?? null, line);
            return (
              <div className="audit-record">
                <section className="audit-record-section">
                  <p className="evidence-label">Outcome</p>
                  <dl className="audit-record-facts">
                    <dt>Status</dt>
                    <dd>{line.status}</dd>
                    <dt>Detail</dt>
                    <dd className="mono">{line.detail ?? "—"}</dd>
                  </dl>
                </section>
                <section className="audit-record-section">
                  <p className="evidence-label">Call context</p>
                  <dl className="audit-record-facts">
                    <dt>Time</dt>
                    <dd title={new Date(line.ts_ms).toISOString()}>
                      {new Date(line.ts_ms).toLocaleString()} · {age(line.ts_ms)}
                    </dd>
                    <dt>Machine</dt>
                    <dd>
                      {deviceName}
                      {line.device_id && (
                        <button
                          type="button"
                          className="mini audit-copy"
                          onClick={() => void copyDevice(line.device_id!, key)}
                        >
                          {copied === key ? "Copied" : "Copy id"}
                        </button>
                      )}
                    </dd>
                    <dt>Token</dt>
                    <dd>
                      {tokenFact(line, tokenNames)}
                      {line.token_id && onManageToken && (
                        <button
                          type="button"
                          className="mini"
                          onClick={() => onManageToken(line.token_id as string)}
                        >
                          Manage
                        </button>
                      )}
                    </dd>
                    <dt>Tool</dt>
                    <dd className="mono">{line.tool ?? "—"}</dd>
                    {runId && line.device_id && onOpenRun && (
                      <>
                        <dt>Run</dt>
                        <dd>
                          <button
                            type="button"
                            className="mini"
                            onClick={() => onOpenRun(line.device_id!, runId)}
                          >
                            Open in Runs
                          </button>
                        </dd>
                      </>
                    )}
                  </dl>
                </section>
                {joinRecordSentence(lineJoin) !== null && (
                  <section className="audit-record-section audit-record-retention">
                    <p className="evidence-label">Retention</p>
                    <dl className="audit-record-facts">
                      <dt>Journal</dt>
                      <dd className="audit-join-fact">{joinRecordSentence(lineJoin)}</dd>
                    </dl>
                  </section>
                )}
              </div>
            );
          })()}
        </EvidenceInspector>
      </div>
    </div>
  );
}
