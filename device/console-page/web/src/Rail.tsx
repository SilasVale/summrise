import type { ReactNode } from "react";
import logoUrl from "./logo.svg";

export type Page = "home" | "machines" | "activity" | "access" | "device";

/** The fragment names the machine's section: `#device/terminal`. */
export type DeviceTab = "terminal" | "screen" | "files" | "runs" | "tools" | "machine";

export const PAGE_LABELS: Record<Page, string> = {
  home: "Overview",
  machines: "Machines",
  activity: "Activity",
  access: "Access",
  device: "Device"
};

export const DEVICE_TAB_LABELS: Record<DeviceTab, string> = {
  terminal: "Terminal", screen: "Screen", files: "Files",
  runs: "Runs", tools: "Tools", machine: "Machine"
};

export const DEVICE_TABS: readonly DeviceTab[] = ["terminal", "screen", "files", "runs", "tools", "machine"];

/**
 * The one question each Device destination answers.
 *
 * A tab that cannot state its question in a sentence is a section of another tab, not a
 * destination (design rule 12, `docs/PRODUCT.md`). Two tabs with the same question are one tab
 * under two names. The guard test in `layoutContract.test.ts` makes every destination declare a
 * question and forbids a repeat; whether the sentence is the right one stays a review judgement.
 */
export const DEVICE_TAB_QUESTIONS: Record<DeviceTab, string> = {
  terminal: "What is this machine executing right now, and how do I take over?",
  screen: "What is this machine displaying right now?",
  files: "What is on its disk, and how do I change it?",
  runs: "What has it executed, and how did each run end?",
  tools: "What can it do, how do I call it, and what have its capabilities remembered?",
  machine: "How is it running, and what needs fixing?"
};

/** The hub's workspace destinations every navigation group shares (the contract's `nav.rail` pages). */
export const GLOBAL_PAGES: readonly Page[] = ["home", "machines", "activity", "access"];
/**
 * The local entry's workspace destinations: Access is the hub's credential surface, so a local
 * entry omits it from the rail and phone bar (the hub keeps {@link GLOBAL_PAGES} unchanged).
 */
export const LOCAL_GLOBAL_PAGES: readonly Page[] = ["home", "machines", "activity"];
/**
 * The phone bar's five: the four workspace destinations plus the machine door. Device was the
 * drawer's job; putting it here makes the machine one step away at 390 instead of two or three.
 * The drawer stays for the machine picker until the deletion lane removes its global group.
 */
export const PRIMARY_PAGES: readonly Page[] = [...GLOBAL_PAGES, "device"];
/** The local entry's phone bar: no Access, because Access is hub-only. */
export const LOCAL_PRIMARY_PAGES: readonly Page[] = [...LOCAL_GLOBAL_PAGES, "device"];
const ICONS: Record<Page, string> = {
  home: "M4 10.5 12 4l8 6.5V20H4v-9.5ZM9.5 20v-5.5h5V20",
  machines: "M3 4.5h13v10H3zM7 19h5M9.5 14.5V19M19 8h2v12h-6v-2",
  activity: "M3 12h4l2.5-6 4 12 2.5-6h5",
  access: "M9 10V7a3 3 0 0 1 6 0v3M6 10h12v10H6zM12 14v2",
  device: "M3 4.5h18v12H3zM9 20.5h6M12 16.5v4"
};

/**
 * S5 §7 phone navigation: the five primary destinations as a bottom tab bar. The sidebar/drawer
 * stays the machine picker; this bar carries the primary IA.
 * It is rendered only under 640px and is named separately from the rail so tests and the browser
 * gate can still address the drawer's `Destinations` navigation unambiguously.
 */
export function MobileTabBar({ page, onPage, navigationOpen = false, local = false }: {
  page: Page;
  onPage: (page: Page) => void;
  /** The drawer is open over this bar: the drawer's rail is the visible navigation set. */
  navigationOpen?: boolean;
  /** A local-scope entry has no Access destination: the hub owns it. */
  local?: boolean;
}) {
  const pages = local ? LOCAL_PRIMARY_PAGES : PRIMARY_PAGES;
  return (
    <nav className="mobile-tabbar" aria-label="Primary tabs">
      {pages.map((entry) => (
        <button key={entry} type="button" className="mobile-tab" data-destination={entry}
          // `aria-current` is per navigation landmark, not per document: this bar marks the
          // destination it is showing, and the rail marks its own (at most one marker in each).
          // While the drawer covers this bar, the drawer's rail is the visible set, so this
          // bar carries no marker at all.
          aria-current={!navigationOpen && entry === page ? "page" : undefined}
          onClick={() => onPage(entry)}>
          <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
            <path d={ICONS[entry]} />
          </svg>
          <span>{PAGE_LABELS[entry]}</span>
        </button>
      ))}
    </nav>
  );
}

/** Global destinations and the current machine are separate navigation groups. */
export function Rail({ page, onPage, machineName, footer, local = false }: {
  page: Page;
  onPage: (page: Page) => void;
  machineName?: string;
  footer?: ReactNode;
  /** A local-scope entry has no Access destination: the hub owns it. */
  local?: boolean;
}) {
  const pages = local ? LOCAL_GLOBAL_PAGES : GLOBAL_PAGES;
  const destination = (entry: Page) => (
    // Each landmark marks its own current item: the rail marks the destination, the Device tab
    // strip marks the tab. The picker (`#device`, no machine) still has a current destination.
    <button key={entry} type="button" className="rail-btn" data-destination={entry} aria-current={entry === page ? "page" : undefined}
      title={entry === "device" && machineName ? machineName : PAGE_LABELS[entry]} onClick={() => onPage(entry)}>
      <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
        <path d={ICONS[entry]} />
      </svg>
      <span className="rail-label">{PAGE_LABELS[entry]}</span>
    </button>
  );
  return (
    <nav className="rail" aria-label="Destinations">
      <button type="button" className="brand workspace-brand" aria-label="Summrise home" onClick={() => onPage("home")}>
        <img src={logoUrl} alt="" width={28} height={28} />
        <span className="brand-name">Summrise</span>
      </button>
      <div className="rail-items">
        <p className="rail-group-label">Workspace</p>
        {pages.map(destination)}
      </div>
      <div className="rail-context">
        <p className="rail-group-label">{machineName ? "Selected machine" : "Machine workspace"}</p>
        {destination("device")}
        {machineName && <p className="rail-machine-name" title={machineName}>{machineName}</p>}
      </div>
      {footer && <div className="rail-foot">{footer}</div>}
    </nav>
  );
}
