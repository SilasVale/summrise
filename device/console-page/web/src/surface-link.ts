import { DEVICE_TABS, type DeviceTab, type Page } from "./Rail";
import { parseRangeQuery, rangeQuery, type AuditRange } from "./auditTime";
import { apiEncodeComponent, surfaceHashDecision, surfaceParseHashDecision } from "./logic";

/**
 * Device tab names that are no longer drawn but are still addresses.
 *
 * A bookmark is a place somebody meant, so a fragment that named a retired tab resolves to
 * the destination that now answers its question instead of becoming a dead link. These names
 * are read-only: the strip draws `DEVICE_TABS`, and [`surfaceHash`] never writes one back, so
 * the address bar settles on the real destination after one navigation.
 */
const RETIRED_DEVICE_TABS: Record<string, { tab: DeviceTab }> = {
  overview: { tab: "machine" },
  memory: { tab: "tools" }
};

/**
 * The tab names the wasm grammar must accept: the drawn tabs plus the retired addresses.
 * Handing the grammar the drawn list alone would make every old bookmark unparseable.
 */
const ROUTABLE_DEVICE_TABS: readonly string[] = [...DEVICE_TABS, ...Object.keys(RETIRED_DEVICE_TABS)];

/**
 * What the fragment names: a destination, the Device tab inside it, or the tool whose sheet is open
 * on the Tools tab. A run link (`#run/...`) is not a surface and is read by run-link.ts.
 */
export type Surface = {
  page: Page;
  tab?: DeviceTab;
  /** The tool whose sheet is open, on the device workspace's Tools tab. */
  tool?: string;
  /** Screen's second view. A fragment only names it when it is Browser; Desktop is the default. */
  view?: "desktop" | "browser";
  /**
   * The Table's time window, `#activity?from=&to=`. Only Activity can carry it: the range is the
   * Activity Table's request, and a link to one is a link to that view of the record.
   */
  range?: AuditRange;
  /**
   * A one-shot request from the desktop shell's tray: open the Connect dialog with this kind. It is
   * read from the fragment and consumed into page state; [`surfaceHash`] never writes it back, so
   * the address stays the destination and a second click is a new fragment.
   */
  newSession?: { kind: "local" | "ssh" | "serial" };
  /**
   * A one-shot request from the tray: prefill the Browser address with this URL. View only — the
   * page opens nothing; the operator still presses Open new tab. Never written back, like
   * [`Surface.newSession`].
   */
  openBrowser?: { url: string };
  /**
   * A one-shot request to bring an anchored block into view: the shell tray's `#updates` names the
   * Machine tab's update card. Read from the fragment and consumed into page state; [`surfaceHash`]
   * never writes it back, so the address stays the destination. Decided by the wasm grammar with
   * the other legacy aliases (`surface_legacy` in device/console-logic).
   */
  anchor?: "updates";
};

/** The fragment for a surface: `#home`, `#activity[?from=&to=]`, `#device/<tab>[/<tool>]`. */
export function surfaceHash(surface: Surface): string {
  // The encodings other wasm families own are pre-spelled here, under exactly the conditions
  // the writer would have used them: the tool's `encodeURIComponent` only on the Tools tab,
  // the range's query text only on Activity. The grammar itself is Rust's.
  const encodedTool =
    surface.page === "device" &&
    (surface.tab ?? "terminal") === "tools" &&
    surface.tool
      ? apiEncodeComponent(surface.tool)
      : null;
  const rangeQueryText =
    surface.page === "activity" && surface.range ? rangeQuery(surface.range) : null;
  return surfaceHashDecision(surface, encodedTool, rangeQueryText);
}

/**
 * Read a surface fragment; anything that is not a destination, tab or tool is not a link.
 *
 * Two forms also name a one-shot request for a page that already exists: the tray's
 * `#device/terminal/new=local|ssh|serial` and `#device/browser/open=<percent-encoded url>`. They are
 * view only — the caller turns them into dialog/address state and performs no device call for the
 * link itself — and [`surfaceHash`] never emits them.
 *
 * The retired `#capabilities` and `#plugins` destinations land on the machine's Tools tab when
 * `machineSelected` says there is a machine to put it under; without one they land on Home, where
 * the fleet (and the machine picker) is.
 *
 * The grammar is Rust's (`surface_parse_hash` in device/console-logic); this shell keeps the
 * `#activity?…` dispatch, read by the auditTime range parser before the grammar runs, because
 * the range query is not a path segment. The tab list handed to the decision is the rail's own
 * (`DEVICE_TABS`) plus the retired names above: one list, one route table — a tab added to the
 * rail is routable here, and a removed one still answers its bookmarks.
 */
export function parseSurfaceHash(
  hash: string,
  { machineSelected = false }: { machineSelected?: boolean } = {}
): Surface | null {
  if (hash.startsWith("#activity?")) {
    const range = parseRangeQuery(hash.slice("#activity?".length));
    return range ? { page: "activity", range } : null;
  }
  const parsed = surfaceParseHashDecision(hash, machineSelected, ROUTABLE_DEVICE_TABS) as Surface | null;
  if (parsed?.page === "device" && parsed.tab) {
    const retired = RETIRED_DEVICE_TABS[parsed.tab];
    if (retired) return { ...parsed, tab: retired.tab };
  }
  return parsed;
}
