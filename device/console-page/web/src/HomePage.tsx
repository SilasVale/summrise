import { readMonitors, type MonitorTarget } from "./monitorApi";
import type { LiveLine, StartedCall } from "./liveActivity";
import { useCallback, useEffect, useRef, useState } from "react";
import { api, type Device, type Installer } from "./api";
import { DeviceCard } from "./DeviceCard";
import { fleetFacts } from "./fleetFacts";
import { SegmentedTabs } from "./SegmentedTabs";
import { copyText } from "./copy";
import { presenceText, seenAgo, shortId } from "./format";
import { PageHeading } from "./PageHeading";
import { bytes } from "./runFormat";
import { useInstaller } from "./useInstaller";
import { useLiveTools } from "./useLiveTools";
import { fleetNewestVersion, releaseTarget, versionBelow, type Release } from "./versions";
import "./styles/fleet-overview.css";

/** A one-time enrollment code and the command that redeems it. */
export type Enrollment = { code: string; expires_at_ms: number } | null;

/**
 * What the console knows about the machine list, which is not the same as the list it holds.
 *
 * `reading` is before the first answer, `failed` is an answer that did not arrive — with the reason
 * the console gave — and `ready` is a successful read. Only `ready` can make an empty list mean
 * "no machines yet": the other two are why the page must not say it.
 */
export type FleetRead =
  | { state: "reading" }
  | { state: "failed"; reason: string }
  | {
      state: "ready";
      /**
       * When the answer landed. Home states the fleet read's age beside "Nothing needs
       * attention."; absent is a page that was given the list without a clock (tests, older
       * callers), and then it says "just now" rather than inventing a moment.
       */
      at?: number;
    };

type FleetProps = {
  devices: Device[];
  /**
   * What the latest `/fleet` read answered. Absent is a confirmed answer for the machines in hand,
   * which is what a page that was not given a read state has.
   */
  fleetRead?: FleetRead;
  /** Read the machine list again after a failed read: the page's Retry, not the shell's poll. */
  onRetryFleet?: () => void;
  selectedId: string | null;
  code: Enrollment;
  enrollCommand: string;
  busy: boolean;
  /** The fleet row's visible door: open that machine's own page, Device → Overview. */
  onOpen: (id: string) => void;
  /**
   * The attention row's visible door: open that machine where its last facts are, Device → Machine.
   * It is a separate verb from the fleet row's because the two blocks ask different questions —
   * "what is wrong with this machine?" and "which machine do I want?" — and the audit's measured
   * `Open machine` promised a destination it did not open (audit-43 F1).
   */
  onOpenMachine: (id: string) => void;
  onRename: (device: Device) => void;
  onRemove: (device: Device) => void;
  onDiagnostics: (device: Device) => void;
  onAddMachine: () => void;
  /**
   * The fleet's credential door: open the existing Connect sheet on its Tokens section. The header
   * and the Add-a-machine panel both use it, so a person adding a machine meets the token there.
   */
  onTokens: () => void;
  onDismissCode: () => void;
  onNotice: (sentence: string) => void;
};

/**
 * Where to get the device runtime: a compact strip under the fleet, not the page's first card.
 *
 * Every value is the `/installer` answer: the filename and version are the console's staged file,
 * the size and short hash are over the bytes the link serves. An unavailable installer is one
 * sentence and no link — the page offers no download it cannot honour. The block sits after the
 * fleet because the fleet is the page's subject; the installer is the next step once a machine is
 * missing, and it keeps its sha256 line so the file can be checked after it lands.
 */
function InstallerBlock(props: {
  installer: Installer;
  /** The fleet the strip is drawn beside: its newest build can already be past this file. */
  devices: readonly Device[];
  onNotice: (sentence: string) => void;
  /**
   * **BARE, AND WHY IT EXISTS (the fortieth list).** On a fleet of zero this block is the page's
   * NEXT STEP and not a footnote, so the first-run card hosts it. Hosting it framed would be a card
   * inside a card — the exact shape the thirty-eighth list removed from Settings — so the same
   * component draws its contents without its own box, and there is still only ONE place that knows
   * what the installer's three states look like.
   */
  bare?: boolean;
}) {
  if (!props.installer.available) {
    return (
      <p className="hint installer-missing">
        No installer is published for this console yet. Install it from the release, then add the
        machine for its enrollment command.
      </p>
    );
  }
  const installer = props.installer;
  // **AN INVITATION THE PAGE'S OWN NEXT LINE MAKES POINTLESS IS NOT AN INVITATION (the thirty-sixth
  // list).** Measured at 1440 on `0.3.273-ux137`: an accent-filled `Download Windows installer` sat
  // directly above `The fleet is already past this file: the newest build any machine reports is
  // 0.3.292.` — the page's loudest control inviting a press whose answer it had already given, and
  // the file could fix nothing on that fleet. The strip has TWO states now, and it says which one it
  // is in: a file the fleet is behind is an invitation (install it and the fleet catches up); a file
  // the fleet has outrun is a SPARE — what a machine that leaves and comes back, or a new one,
  // installs — and its download is a quiet secondary control rather than the page's call to action.
  // **A FLEET OF ZERO IS NEVER "STALE" (the fortieth list).** Measured on an empty fleet: the strip
  // said `Installer for a new or returning machine` and its note described a fleet already past the
  // file — about a fleet that does not exist. There is nothing to be behind.
  const stale = fleetBehindInstaller(props.devices, installer.version);
  const newest = fleetNewestVersion(props.devices);
  if (props.bare) {
    // The contents only: the first-run card owns the box, the heading and the sentence that names
    // the order. This is the same THREE-STATE body the strip draws everywhere else.
    return (
      <div className="first-run-door">
        <a className="btn primary" href="/installer/download" download>
          Download Windows installer
        </a>
        <p className="hint">
          {installer.filename} · {bytes(installer.size_bytes)} ·{" "}
          <span className="mono" title={installer.sha256}>
            sha256 {installer.sha256.slice(0, 8)}…
          </span>
        </p>
        <button
          type="button"
          className="mini installer-digest"
          onClick={() =>
            void copyText(installer.sha256).then((ok) =>
              props.onNotice(ok ? "Digest copied." : "Could not copy the digest.")
            )
          }
        >
          Copy digest
        </button>
      </div>
    );
  }
  return (
    <section
      className="installer installer-strip"
      aria-label="Install the device runtime"
    >
      <h2>{stale ? "Installer for a new or returning machine" : "Install the device runtime"}</h2>
      <a
        className={stale ? "btn installer-spare" : "btn primary"}
        href="/installer/download"
        download
      >
        Download Windows installer
      </a>
      {/* **A STALE DOWNLOAD IS NOT THE TARGET (the thirty-third list).** The fleet ran 0.3.292
          while this staged installer was 0.3.291, and the attention block used to call that number
          "the release" — so the page's one downloadable file passed as the build everything should
          be measured against. When the machines are already past this file, its own line says so,
          AND what the file is still good for. */}
      {stale && (
        <p className="hint installer-stale">
          The fleet is already past this file: the newest build any machine reports is {newest}. It
          installs a machine that is not in the fleet yet, or one that comes back after being
          removed; a machine already running {newest} needs nothing from it.
        </p>
      )}
      <p className="hint">
        {installer.filename} · {bytes(installer.size_bytes)} ·{" "}
        {/* **THE DISPLAYED HASH IS A PREFIX; THE CHECK IS THE FULL DIGEST.** The strip showed
            `sha256 0adcbd7c…` with no title and no copy, so the one executable the console hands
            out could not be verified from the page. The full 64 hex is the title and one press
            away; `/installer` is no longer knowledge the operator has to have. */}
        <span className="mono" title={installer.sha256}>
          sha256 {installer.sha256.slice(0, 8)}…
        </span>
      </p>
      <button
        type="button"
        className="mini installer-digest"
        onClick={() =>
          void copyText(installer.sha256).then((ok) =>
            props.onNotice(ok ? "Digest copied." : "Could not copy the digest.")
          )
        }
      >
        Copy digest
      </button>
    </section>
  );
}

/** One thing on the fleet that wants a person: a machine that is away, or one behind the file. */
type AttentionProblem = {
  /** Stable key: one machine can have two problems, and both are listed under its one row. */
  key: string;
  device: Device;
  tone: "offline" | "behind" | "service";
  /**
   * The problem without its machine's name: the row's heading is the name, so repeating it in every
   * line would make one machine's two problems read as two machines (audit-40 F6).
   */
  clause: string;
};

/** One machine's problems, as the block draws them: a heading, its lines, one door. */
type AttentionMachine = {
  device: Device;
  /** The row's dot: away outranks behind when a machine has both. */
  tone: "offline" | "behind" | "service";
  problems: AttentionProblem[];
};

/**
 * What needs attention, from the fleet read and the staged installer only.
 *
 * The clauses are the brief's own: a machine that is away is dated by the newest evidence the
 * console has (the row's rule), and a machine behind the staged installer says so without naming
 * a version — the block states the release once, and the table's Version column holds the build.
 * A machine can produce two problems — away and behind at once — and both are listed under that
 * machine's one row. Nothing here is invented: no evidence means the clause stops before "last
 * seen", and no staged installer means no comparison at all.
 */
function attentionProblems(
  devices: readonly Device[],
  /** The build the behind rows are measured against, and where it came from. */
  release: Release | null,
  /** Watches the machine's own probes report DOWN, by device id — measured, never inferred. */
  downByDevice: ReadonlyMap<string, string[]> = new Map()
): AttentionProblem[] {
  const target = release?.version ?? null;
  const problems: AttentionProblem[] = [];
  for (const device of devices) {
    if (!device.online) {
      problems.push({
        key: `${device.id}:offline`,
        device,
        tone: "offline",
        // THE FLEET ROW'S OWN PHRASE, NOT A SECOND SPELLING. `offline · last seen 2d 16h ago` is
        // `presenceText`'s one casing; the old `Offline — last seen … .` made the same silence read
        // as a different fact in the block above the row that states it (audit-43 F2).
        clause: presenceText(device)
      });
    }
    // **A WATCHED SERVICE THAT IS DOWN IS A PROBLEM THIS PAGE CAN PROVE (the hundred-and-eighty-second list).** The machine's own
    // probe says so (`up_now: false`), and Home is where a person looks first — a down service that only the Machine page knows
    // about is a fact the verdict hid.
    for (const target of downByDevice.get(device.id) ?? []) {
      problems.push({
        key: `${device.id}:service:${target}`,
        device,
        tone: "service",
        clause: `A watched service is down: ${target}.`
      });
    }
    if (target !== null && versionBelow(device.version, target)) {
      problems.push({
        key: `${device.id}:behind`,
        device,
        tone: "behind",
        // **THE ROW SAYS HOW FAR BEHIND, ONCE.** The block names the target release; this row names
        // the machine's own build, so a reader can see the gap without hunting the table 445 px
        // below (the twenty-eighth list, item 4). The number is the device's, not invented: it is
        // the `version` the fleet read returned, and it is absent (a plain `Behind the release.`)
        // when the machine did not report one.
        clause:
          device.version && target
            ? `On v${device.version} · behind ${target}.`
            : "Behind the release."
      });
    }
  }
  return problems;
}

/** Whether any machine reports a build newer than the installer on this page. */
function fleetBehindInstaller(devices: readonly Device[], installerVersion: string): boolean {
  return devices.some((device) => versionBelow(installerVersion, device.version));
}

/** The problems folded under the machine they belong to, in the fleet's own order. */
function attentionMachines(problems: readonly AttentionProblem[]): AttentionMachine[] {
  const groups = new Map<string, AttentionMachine>();
  for (const problem of problems) {
    let group = groups.get(problem.device.id);
    if (!group) {
      group = { device: problem.device, tone: problem.tone, problems: [] };
      groups.set(problem.device.id, group);
    }
    // A machine that is away and behind gets the away dot: the silence is the stronger fact.
    if (problem.tone === "offline") group.tone = "offline";
    group.problems.push(problem);
  }
  return [...groups.values()];
}

/** The fleet read's age, as the calm attention block states it. */
function fleetReadAge(fleet: FleetRead): string {
  return fleet.state === "ready" && fleet.at !== undefined
    ? `Fleet read ${seenAgo(fleet.at)}.`
    : "Fleet read just now.";
}

/**
 * Home's first answer: does anything need me?
 *
 * Non-empty, the block is one row per MACHINE: its name, every problem it has as a line under it,
 * and one door to open it. The verdict counts machines, so the rows must too — four rows and four
 * identical buttons over two machines made the count and the block disagree (audit-40 F6). Empty,
 * it says so once and dates the read that proved it, so "nothing to do" is evidence rather than a
 * blank. It is a named region either way, so a reader who navigates by landmark meets the page's
 * subject before the table.
 */
function AttentionBlock(props: {
  problems: readonly AttentionProblem[];
  fleet: FleetRead;
  /** The build the behind rows are measured against, and where that number came from. */
  release: Release | null;
  onOpen: (id: string) => void;
}) {
  if (props.problems.length === 0) {
    return (
      <section className="card attention attention-clear" aria-label="Needs attention">
        <p className="attention-clear-line">
          <span className="dot dot-ok" aria-hidden="true" />
          Nothing needs attention.
          <span className="hint"> {fleetReadAge(props.fleet)}</span>
        </p>
      </section>
    );
  }
  // **ONE RELEASE SENTENCE, ONE VERSION POSITION.** The release is the installer's version, and
  // every behind row is measured against the same number; stating it in each row made one number
  // read as several facts. The rows name the machine and the problem; the block names the target.
  //
  // **BUT THE ROW MUST CARRY THE DISTANCE (the twenty-eighth list, item 4).** Measured on the live
  // page: the block read `The release is 0.3.291.` / `DESKTOP-14RJCR8` / `offline · last seen 4d 2h
  // ago` / `Behind the release.` / `Open`, and the machine's own version — `v0.3.275` — appeared
  // NOWHERE in the block: it was 445 px lower, in the table's Version column. A reader was told a
  // machine is behind and not how far, on the page whose whole job is the verdict and the next
  // action. The clause now names the two numbers that are already on the page, so the sentence is
  // the fact rather than a pointer to it.
  const behind = props.release !== null && props.problems.some((problem) => problem.tone === "behind");
  return (
    <section className="card attention" aria-label="Needs attention">
      {/* **AN EYEBROW IS NOT AN `h2` (the hundred-and-fifth list).** Measured 2026-11-11: this card drew an `h2` at
          **10 / 600, uppercase** — exactly the `section.eyebrow` atom's numbers — while the atom says `h2` is
          **17 / 600**. **The tag and the size disagreed, and the tag is what a screen reader hears**: the document
          outline announced a section heading, the page drew a small label. The card keeps its label and its
          `aria-label` (which is the accessible name the section already had); the outline stops inventing a level
          that is not drawn. */}
      <div className="section-heading"><h2>Needs attention</h2></div>
      {behind && props.release && (
        // **THE SENTENCE SAYS WHICH NUMBER IT NAMES.** A fleet that has outrun the staged installer
        // and a fleet that is behind it are different claims, and `The release is 0.3.291` was
        // ambiguous enough to describe three machines that were on or past it (the thirty-third
        // list, measured on ux129).
        <p className="attention-release hint">
          {props.release.from === "installer"
            ? `The release is ${props.release.version}; the machines below are not on it.`
            : `The newest build in the fleet is ${props.release.version}; the machines below are behind it.`}
        </p>
      )}
      <ul className="attention-list">
        {attentionMachines(props.problems).map((machine) => {
          const label = machine.device.name ?? shortId(machine.device.id);
          return (
            <li className="attention-row" key={machine.device.id}>
              <span
                className={"dot " + (machine.tone === "offline" ? "dot-off" : "dot-warn")}
                aria-hidden="true"
              />
              <div className="attention-body">
                <h3 className="attention-machine">{label}</h3>
                <ul className="attention-problems">
                  {machine.problems.map((problem) => (
                    <li key={problem.key}>{problem.clause}</li>
                  ))}
                </ul>
              </div>
              <button
                type="button"
                className="attention-open"
                aria-label={`Open machine for ${label}`}
                onClick={() => props.onOpen(machine.device.id)}
              >
                {/* **ONE VERB (audit-44 F9).** The attention row, the summary and the picker all
                    said `Open …`/`Use`; the visible verb is `Open` everywhere. The accessible name
                    still says which subject this door opens, because it opens Device → Machine
                    rather than the Overview the row/picker doors open. */}
                Open
              </button>
            </li>
          );
        })}
      </ul>
    </section>
  );
}

/**
 * Home's one section about the machine in context.
 *
 * **THE SELECTED MACHINE IS HIGHLIGHTED, NOT REPEATED.** The fleet row already states the name, the
 * reachability word, its age and the build, and the topbar's picker states the name and build for
 * the machine in force. The summary used to state the name, `Running`/`Offline` and a second age —
 * the same machine four times on one screen in three casings (audit-43 F2). It keeps only what the
 * row does not: what the machine can do (the live catalogue counts, or why they are absent) and
 * the two doors, Device → Overview and Connect a client. The row's `is-current` highlight is what
 * says which machine these facts belong to.
 */
function SelectedMachine(props: {
  device: Device;
  onTools: () => void;
  onOpenDevice: () => void;
  onConnect: () => void;
}) {
  const device = props.device;
  const label = device.name ?? shortId(device.id);
  // The live catalogue is a machine fact, not activity: it answers what this machine can do. The
  // hook is shared with the Overview tab, so the read is cached for both.
  const live = useLiveTools(device.id);
  const offline = !device.online || live.offline;
  const capabilities = new Set(live.tools.map((tool) => tool.capability)).size;
  const countsKnown = !offline && !(live.error && live.tools.length === 0);
  // **THE CARD NAMES WHAT IT IS ABOUT (audit-45 F1, revising audit-43 F2).** With 9VH selected the
  // card's whole text was `46 tools · 11 capabilities` and two doors: the machine's name and state
  // lived only in the topbar and in the highlighted row BELOW this card, so the card asked the
  // reader to remember the click. F2 read the row and the topbar as enough; the operator's own
  // brief (一目了然) is that a section headed "Selected machine" must say which one at a glance.
  // The line keeps F2's intent — the AGE stays the row's, and the version appears only when the
  // frame carried one — while stating the subject: name, the fleet's own presence word, version.
  // An offline machine keeps the full phrase with its last-seen age, because that age is what the
  // card's next sentence (counts unavailable) is about.
  // **THE HEADING IS THE SUBJECT; AN ONLINE MACHINE IS NOT ANNOUNCED TWICE (the thirty-fifth list).**
  // Measured on the live page with one machine selected: Home grew 908 → 952 px and a 154 px card
  // read `Selected machine · DESKTOP-9VH92BJ · online · 0.3.292 · 46 tools · 11 capabilities · Open ·
  // Connect a client` — while the topbar picker stated the name and build and the highlighted row
  // below stated the name, `online · seen Ns ago` and `v0.3.292`. Three of the card's four facts were
  // the page's own. The card now led by its label and then said the machine; it leads by the MACHINE
  // (the same one statement, in the place a section names its subject), and the identity line is gone
  // for an online machine. An OFFLINE machine keeps one line, because its last-seen age is the reason
  // the counts below are absent — that age is the only fact the row's `seen … ago` cannot give.
  return (
    <section className="card machine-summary" aria-label="Selected machine">
      <header>
        <div className="machine-summary-identity">
          <p className="hint">Selected machine</p>
          <h2 className="machine-summary-name">{label}</h2>
        </div>
      </header>
      {!device.online && (
        <p className="machine-summary-who">
          <span className="machine-summary-presence">{presenceText(device)}</span>
        </p>
      )}
      {offline ? (
        <p className="hint machine-summary-counts">
          Tool counts are unavailable while the machine is offline.
        </p>
      ) : !countsKnown ? (
        <p className="hint machine-summary-counts">
          Tool counts are unavailable until the console can read the machine's list.
        </p>
      ) : live.loading && live.tools.length === 0 ? (
        <p className="hint machine-summary-counts">Reading this machine's tool list…</p>
      ) : (
        <button
          type="button"
          className="counts-line machine-summary-counts"
          onClick={props.onTools}
        >
          {plural(live.tools.length, "tool")} ·{" "}
          {plural(capabilities, "capability", "capabilities")}
        </button>
      )}
      <div className="machine-summary-actions">
        <button
          type="button"
          className="primary"
          aria-label={`Open ${label}`}
          onClick={props.onOpenDevice}
        >
          Open
        </button>
        <button type="button" onClick={props.onConnect}>
          Connect a client
        </button>
      </div>
    </section>
  );
}

/** `1 tool` / `6 tools`, in the one place Home states a count. */
function plural(count: number, noun: string, many = `${noun}s`): string {
  return `${count} ${count === 1 ? noun : many}`;
}

/** The dashboard opens work; the inventory below owns management and filtering. */
function MachineWorkCard({ device, selected, onOpen, onFacts }: {
  device: Device;
  selected: boolean;
  onOpen: () => void;
  onFacts: () => void;
}) {
  const label = device.name ?? shortId(device.id);
  return (
    <article className={"card machine-work-card" + (selected ? " is-current" : "")} aria-label={label}>
      <header>
        <span className="machine-work-icon" aria-hidden="true">
          <svg width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.5">
            <rect x="3" y="4" width="18" height="13" rx="2" />
            <path d="M8 21h8M12 17v4" />
          </svg>
        </span>
        <h3>{label}</h3>
        <span className={"chip " + (device.online ? "chip-ok" : "chip-warn")}>{device.online ? "Online" : "Offline"}</span>
      </header>
      <p className="machine-work-presence">{presenceText(device)}</p>
      <dl className="facts machine-work-facts">
        <div><dt>Runtime</dt><dd>{device.version ? `v${device.version}` : "Not reported"}</dd></div>
        <div><dt>Workspace</dt><dd>{selected ? "Selected machine" : "Ready to open"}</dd></div>
      </dl>
      <footer>
        <button type="button" className="primary" aria-label={`Open ${label}`} aria-pressed={selected} onClick={onOpen}>
          Open workspace <span aria-hidden="true">→</span>
        </button>
        <button type="button" className="link" onClick={onFacts}>Machine details</button>
      </footer>
    </article>
  );
}

/** Filters only the last list in hand. A failed read never manufactures an attention verdict. */
function FleetInventory({ props, problems, ready }: {
  props: HomePageProps;
  problems: readonly AttentionProblem[];
  ready: boolean;
}) {
  const [query, setQuery] = useState("");
  const [status, setStatus] = useState<"All" | "Online" | "Offline" | "Needs attention">("All");
  // Attention is a current verdict; without it retain the readable inventory and query.
  const effectiveStatus = !ready && status === "Needs attention" ? "All" : status;
  const attention = new Set(problems.map((problem) => problem.device.id));
  const needle = query.trim().toLocaleLowerCase();
  const filtered = props.devices.filter((device) => {
    const matches = `${device.name ?? ""} ${device.id}`.toLocaleLowerCase().includes(needle);
    return matches && (effectiveStatus === "All" || (effectiveStatus === "Online" && device.online) ||
      (effectiveStatus === "Offline" && !device.online) || (effectiveStatus === "Needs attention" && attention.has(device.id)));
  });
  return (
    <section className="card fleet-inventory" aria-label="Machine inventory">
      <div className="fleet-toolbar">
        <label className="fleet-search">
          <span className="field-label">Search machines</span>
          <input type="search" value={query} onChange={(event) => setQuery(event.target.value)} placeholder="Name or machine ID" />
        </label>
        <SegmentedTabs
          label="Machine status"
          variant="filter"
          className="fleet-status-filters"
          value={effectiveStatus}
          onChange={setStatus}
          segments={(["All", "Online", "Offline", "Needs attention"] as const).map((filter) => ({
            value: filter,
            label: filter,
            disabled: filter === "Needs attention" && !ready
          }))}
        />
      </div>
      <p className="hint fleet-results">
        {!ready && props.devices.length === 0
          ? props.fleetRead?.state === "reading" ? "Reading the machine list…" : "The machine count is unavailable."
          : `${filtered.length} of ${props.devices.length} machines${!ready ? " · last known list" : ""}`}
      </p>
      <div className="fleet-table-wrap">
        <table className="fleet-table" aria-label="The fleet">
          <thead><tr>
            <th scope="col">Machine</th><th scope="col">Status</th><th scope="col">Version</th><th scope="col">Started</th>
            <th scope="col"><span className="sr-only">Actions</span></th>
          </tr></thead>
          <tbody>
            {filtered.map((device) => (
              <DeviceCard key={device.id} device={device} selected={props.selectedId === device.id}
                onSelect={() => props.onOpen(device.id)} onRename={() => props.onRename(device)}
                onRemove={() => props.onRemove(device)} onDiagnostics={() => props.onDiagnostics(device)}
                onOpenTab={(tab) => props.onOpenTab?.(device.id, tab)} onFailed={props.onFailedMachine} />
            ))}
          </tbody>
        </table>
      </div>
      {/* The no-match sentence stays a real heading; its live region is the independent wrapper.
          A role=status span inside the h2 swallowed the heading's accessible name. */}
      {filtered.length === 0 && props.devices.length > 0 && (
        <div className="empty-state in-card" role="status">
          <h2>No machines match these filters.</h2>
          <button type="button" onClick={() => { setQuery(""); setStatus("All"); }}>Clear filters</button>
        </div>
      )}
    </section>
  );
}

/** Workspace dashboard and searchable inventory share authoritative reads and action callbacks. */
function FleetHome(props: HomePageProps) {
  const installerRead = useInstaller();
  // `null` for "no answer yet" is what `releaseTarget` already means by it, so the two non-answers
  // (still reading, failed) both pass `null` there — neither is a claim about the account.
  const installer =
    installerRead.state === "read" ? installerRead.installer : null;
  const fleet = props.fleetRead ?? { state: "ready" as const };
  // **THE PANEL MUST COME TO THE OPERATOR (audit-44 F7).** At 390 with a populated fleet the
  // enrollment panel opened at y=1045 with `scrollTop` still 0, so the press looked dead while the
  // code waited below the fold. The panel is scrolled into the viewport and its heading focused,
  // which is both the visual answer and where a keyboard reader resumes.
  const enrollTitle = useRef<HTMLHeadingElement>(null);
  useEffect(() => {
    if (!props.code) return;
    const title = enrollTitle.current;
    if (!title) return;
    if (typeof title.scrollIntoView === "function") title.scrollIntoView({ block: "start" });
    title.focus({ preventScroll: true });
  }, [props.code]);
  // **A ZERO NEEDS A READ BEHIND IT.** The empty fleet is a fact only when `/fleet` answered with
  // no machines; a page that is still reading, or whose read failed, holds an empty list too, and
  // telling that reader "No machines yet" invites enrollment for a fleet the console cannot see.
  const empty = fleet.state === "ready" && props.devices.length === 0;
  // The verdict and the attention rows are claims about the fleet now, so they wait for a
  // successful read. A failed read keeps the last list on screen and states the failure instead.
  // **THE FLEET'S WATCHES, IN ONE LINE (the hundred-and-eightieth list).** The console can now start a watch on any machine, and
  // Home — the page that gives the fleet's verdict — said nothing about them. This reads each ONLINE machine's list once per
  // membership change (not per poll): four machines are four cheap calls, and a page that re-read them every few seconds would
  // spend more on this line than on the fleet itself.
  const [watches, setWatches] = useState<{ total: number; down: { deviceId: string; label: string }[]; machines: number } | null>(null);
  const watchKey = props.devices.map((d) => `${d.id}:${d.online ? 1 : 0}`).join(",");
  const watchKeyRef = useRef("");
  useEffect(() => {
    const online = props.devices.filter((d) => d.online);
    if (online.length === 0) {
      setWatches(null);
      return;
    }
    if (watchKeyRef.current === watchKey) return;
    watchKeyRef.current = watchKey;
    let live = true;
    void Promise.all(
      online.map((d) =>
        readMonitors({ deviceId: d.id, envelope: null })
          .then((read) => ({ id: d.id, name: d.name ?? d.id, targets: read.targets }))
          .catch(() => null)
      )
    ).then((rows) => {
      if (!live) return;
      type Watched = { id: string; name: string; targets: MonitorTarget[] };
      const known = rows.filter((row): row is Watched => row !== null);
      const total = known.reduce((n, row) => n + row.targets.length, 0);
      const down = known.flatMap((row) =>
        row.targets
          .filter((t) => t.summary.upNow === false)
          .map((t) => ({ deviceId: row.id, label: `${row.name}: ${t.id}` }))
      );
      setWatches({ total, down, machines: known.length });
    });
    return () => {
      live = false;
    };
  }, [watchKey, props.devices]);

  const ready = fleet.state === "ready";
  const release = ready ? releaseTarget(props.devices, installer) : null;
  // The down services join the attention model: a machine whose own probe says a service is down is a machine that needs a person,
  // and Home is where a person looks first (the hundred-and-eighty-second list).
  const downByDevice = new Map<string, string[]>();
  for (const row of watches?.down ?? []) {
    const list = downByDevice.get(row.deviceId) ?? [];
    list.push(row.label.split(": ").slice(1).join(": "));
    downByDevice.set(row.deviceId, list);
  }
  const problems = ready ? attentionProblems(props.devices, release, downByDevice) : [];
  // **THE BANNER NAMES THE FAILURE; THIS LINE ONLY SAYS WHAT IS MISSING.** When the read failed
  // there is no verdict to give, so the header draws none and the notice below states what the page
  // can show. A second failure sentence here made the page say one failure three times (audit-40
  // F4); the banner's title still carries the browser's cause.
  /**
   * **THE NEWEST CALL, OR NOTHING.** A channel boundary (`device.left`) is not work, and a console read is not the AI's: the line
   * names a CLIENT call when one happened, and falls back to whatever the newest row is only when nothing else is recent. The age
   * tick comes from `tick` (the page's own clock) so the sentence ages without a re-render storm.
   */
  /**
   * **THE DAY'S FAILURES, ONE READ (the two-hundredth list).** No device id: this is the fleet's day, the same answer Activity's
   * default scope shows. A failed read draws nothing rather than a zero — the page does not claim "no failures" from a silence.
   */
  const [todayFailed, setTodayFailed] = useState<number | null>(null);
  const [todayTotal, setTodayTotal] = useState<number | null>(null);
  const todayReadAt = useRef(0);
  const todayTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const alive = useRef(true);
  const readToday = useCallback(async () => {
    todayReadAt.current = Date.now();
    try {
      const day = await api.auditDay();
      if (!alive.current) return;
      setTodayFailed(day.failed);
      setTodayTotal(day.client_calls);
    } catch {
      /* a silence is not a zero */
    }
  }, []);
  useEffect(() => {
    alive.current = true;
    void readToday();
    return () => {
      alive.current = false;
      if (todayTimer.current !== null) clearTimeout(todayTimer.current);
    };
  }, [readToday]);
  /**
   * **THE DAY MOVES WHILE THE PAGE IS OPEN.** The count was read once on mount, so it kept the
   * morning's number past the next call and past the next midnight. A live line is a new fact for
   * the day, so the count re-reads on it - coalesced to at most one read per five seconds, the pace
   * Activity's own poll already uses, so a busy fleet cannot turn the hub into a request storm.
   */
  useEffect(() => {
    if (props.liveLines === undefined || todayTimer.current !== null) return;
    const wait = Math.max(0, 5_000 - (Date.now() - todayReadAt.current));
    todayTimer.current = setTimeout(() => {
      todayTimer.current = null;
      void readToday();
    }, wait);
  }, [props.liveLines, readToday]);
  const inFlight = (() => {
    if (props.liveState !== "live") return null;
    const rows = (props.liveRunning ?? []).filter((call) => call.tool !== "");
    if (rows.length === 0) return null;
    // The newest start is the one a person is waiting on; a call the console itself started is not the AI's work to watch.
    const newest = [...rows].sort((a, b) => b.at_ms - a.at_ms)[0];
    const ageMs = Date.now() - newest.at_ms;
    if (ageMs > 120_000) return null;
    return { call: newest, ageMs };
  })();
  const newestLive = (() => {
    if (props.liveState !== "live") return null;
    const rows = (props.liveLines ?? []).filter((line) => line.kind !== "left" && line.kind !== "joined");
    if (rows.length === 0) return null;
    const newest = [...rows].sort((a, b) => b.ts_ms - a.ts_ms)[0];
    const ageMs = Date.now() - newest.ts_ms;
    // A call older than two minutes is history, and history belongs to Activity.
    if (ageMs > 120_000 || ageMs < -60_000) return null;
    return { line: newest, ageMs };
  })();
  // **ONE SOURCE FOR THE FLEET'S NUMBERS.** The summary cards below are the only place that
  // states the totals. A second sentence under "Your machines" used to say "N of M online · K
  // need attention", and the attention block made a third claim about the same fleet; a reader
  // could not tell which was current. The counts now come from one helper and one surface owns
  // them; the side drawer keeps the DETAIL (which machines, which fault), not the totals again.
  const facts = fleetFacts(props.devices, problems.map((problem) => problem.device.id));
  const machinesView = props.view === "machines";
  const metrics = [
    { label: "Online", value: facts.online, note: "Available to work" },
    { label: "Offline", value: facts.offline, note: "Last known presence" },
    { label: "Needs attention", value: facts.needing, note: "Machines to check" },
    { label: "Machines", value: facts.total, note: "Enrolled in this workspace" }
  ];
  const setup = (
    <section className="card home-setup" aria-label="Access">
      <div className="section-heading"><h2>Access</h2></div>
      <p className="hint">Connect an AI client or bring another machine into the workspace.</p>
      <a className="btn" href="#access">Open access settings <span aria-hidden="true">→</span></a>
      {installerRead.state === "read" ? (
        <InstallerBlock
          installer={installerRead.installer}
          devices={props.devices}
          onNotice={props.onNotice}
        />
      ) : installerRead.state === "failed" ? (
        <section className="installer installer-strip" aria-label="Install the device runtime">
          <h2>Install the device runtime</h2>
          <p className="hint installer-stale">
            The installer could not be read, so this page cannot offer the download or say which
            build it carries.
          </p>
          <button type="button" className="mini" onClick={installerRead.retry}>
            Try the installer again
          </button>
        </section>
      ) : null}
    </section>
  );
  return (
    <div className={"page home-page " + (machinesView ? "machines-page" : "home-dashboard")}>
      <PageHeading title={machinesView ? "Machines" : "Overview"}
        kicker="Workspace"
        description={machinesView ? "Find a machine and open its workspace, or manage its enrollment." : "Your machines, current work and the next thing to do."}
        actions={<>
          <button type="button" onClick={props.onTokens}>Tokens</button>
          <button type="button" className="primary" disabled={props.busy} onClick={props.onAddMachine}>Add a machine</button>
        </>} />

      {!machinesView && (
        <section aria-label="Fleet summary">
          <dl className="metric-grid">
            {metrics.map((metric) => (
              <div className="metric-card" key={metric.label}>
                <dt className="metric-label">{metric.label}</dt>
                <dd className="metric-value">{ready ? metric.value : "—"}</dd>
                <dd className="metric-note">{ready ? metric.note : fleet.state === "reading" ? "Reading the fleet…" : "Fleet read unavailable"}</dd>
              </div>
            ))}
          </dl>
        </section>
      )}
      {fleet.state === "failed" && (
        <div className="notice" role="status">
          <span title={fleet.reason}>{props.devices.length > 0
            ? "The console could not read the machine list; the machines below are the last list it read."
            : "The console could not read the machine list."}</span>
          <button type="button" onClick={() => props.onRetryFleet?.()}>Retry</button>
        </div>
      )}
      {machinesView ? (
        <>
          <FleetInventory props={props} problems={problems} ready={ready} />
          {empty && <section
              className="card first-run"
              aria-labelledby="first-run-title"
              data-testid="first-run"
            >
              {/* **THE HEADING NAMES THE THING THE READER CAN DO.** `Install the device runtime` is true
                  only when the account HAS a file; when the release carries none, claiming "install"
                  would be a heading for a door that is not there. */}
              <h2 id="first-run-title">
                {installerRead.state === "read" && installerRead.installer.available
                  ? "Install the device runtime"
                  : "Add your first machine"}
              </h2>
              <p className="hint">
                No machine has enrolled yet. Install this file on the machine you want to run, then
                press Add a machine for its enrollment command.
              </p>
              {installerRead.state === "read" ? (
                <InstallerBlock
                  installer={installerRead.installer}
                  devices={props.devices}
                  onNotice={props.onNotice}
                  bare
                />
              ) : installerRead.state === "failed" ? (
                <p className="hint installer-stale">
                  The installer could not be read, so this page cannot offer the download or say which
                  build it carries.{" "}
                  <button type="button" className="mini" onClick={installerRead.retry}>
                    Try the installer again
                  </button>
                </p>
              ) : null}
            </section>}
          {!empty && setup}
        </>
      ) : (
        <div className="dashboard-grid">
          <div className="dashboard-main">
            <section className="home-machines" aria-labelledby="home-machines-heading">
              <div className="section-heading home-section-heading">
                <div>
                  <h2 id="home-machines-heading">Your machines</h2>
                </div>
                <a className="btn" href="#machines">View all machines <span aria-hidden="true">→</span></a>
              </div>
              {/* **THE SKELETON LIVES WHERE ITS REPLACEMENT WILL LIVE.** It used to sit above
                  `.dashboard-grid`, so the `/fleet` answer removed 200 px above the grid and pushed
                  the whole dashboard up in one frame (CLS 0.1716 at 390). Both states now occupy the
                  same slot inside `.home-machines`: the grid's start position never moves, and the
                  slot's reserved height keeps its box stable when the cards arrive. */}
              <div className="machine-work-slot">
                {fleet.state === "reading" && props.devices.length === 0 && (
                  <div className="skeleton-list machine-work-skeleton" aria-label="Reading the machine list" role="status">
                    {[0, 1, 2].map((row) => <div className="skeleton-row" key={row}><span className="skeleton skeleton-name" /><span className="skeleton skeleton-line" /></div>)}
                  </div>
                )}
                {props.devices.length > 0 && (
                  <div className="machine-work-grid" role="group" aria-label="Machine workspaces">
                    {props.devices.map((device) => <MachineWorkCard key={device.id} device={device}
                      selected={props.selectedId === device.id} onOpen={() => props.onOpen(device.id)} onFacts={() => props.onOpenMachine(device.id)} />)}
                  </div>
                )}
              </div>
              {empty && <section
              className="card first-run"
              aria-labelledby="first-run-title"
              data-testid="first-run"
            >
              {/* **THE HEADING NAMES THE THING THE READER CAN DO.** `Install the device runtime` is true
                  only when the account HAS a file; when the release carries none, claiming "install"
                  would be a heading for a door that is not there. */}
              <h2 id="first-run-title">
                {installerRead.state === "read" && installerRead.installer.available
                  ? "Install the device runtime"
                  : "Add your first machine"}
              </h2>
              <p className="hint">
                No machine has enrolled yet. Install this file on the machine you want to run, then
                press Add a machine for its enrollment command.
              </p>
              {installerRead.state === "read" ? (
                <InstallerBlock
                  installer={installerRead.installer}
                  devices={props.devices}
                  onNotice={props.onNotice}
                  bare
                />
              ) : installerRead.state === "failed" ? (
                <p className="hint installer-stale">
                  The installer could not be read, so this page cannot offer the download or say which
                  build it carries.{" "}
                  <button type="button" className="mini" onClick={installerRead.retry}>
                    Try the installer again
                  </button>
                </p>
              ) : null}
            </section>}
            </section>
            {props.device !== null && <SelectedMachine device={props.device} onTools={props.onTools} onOpenDevice={props.onDevice} onConnect={props.onConnect} />}
            <section className="card home-recent-context" aria-label="Recent fleet activity">
              <div className="section-heading home-section-heading">
                <h2>Recent activity</h2><a className="btn" href="#activity">View activity <span aria-hidden="true">→</span></a>
              </div>
      <div className="home-pulse">
        {inFlight !== null && (
          // **A CALL IN FLIGHT OUTRANKS ONE THAT ALREADY ANSWERED.** It is the only sentence on the page that is unfinished, and the
          // age is how long the wait has been — drawn from the page's own clock, so it keeps counting without a new frame.
          <p className="page-sub home-now home-now-running">
            <span className="dot dot-busy" aria-hidden="true" />
            <span>
              Running: <span className="mono">{inFlight.call.tool}</span>
              {inFlight.call.device_id
                ? ` on ${props.devices.find((d) => d.id === inFlight.call.device_id)?.name ?? inFlight.call.device_id.slice(0, 8)}`
                : ""}
              {` · ${Math.max(1, Math.round(inFlight.ageMs / 1000))} s in`}
            </span>
          </p>
        )}
        {newestLive !== null && inFlight === null && props.onNow !== undefined && (
          <button
            type="button"
            className="page-sub home-now home-now-door"
            title="Open this call's record in Activity"
            onClick={() =>
              props.onNow?.({
                tool: newestLive.line.tool ?? "",
                deviceId: newestLive.line.device_id ?? null,
                // **A RUN'S LINE CAN OPEN THE RUN ITSELF (the hundred-and-ninety-sixth list).** `runs.exec` writes `run <id> exited …`
                // into its detail, and the console already turns that into a run link elsewhere; the page passes the sentence and lets
                // the app decide, so one regex serves one meaning.
                detail: newestLive.line.detail ?? null
              })
            }
          >
            <span className="dot dot-ok" aria-hidden="true" />
            <span>
              Now: <span className="mono">{newestLive.line.tool ?? newestLive.line.kind}</span>
              {newestLive.line.device_id
                ? ` on ${props.devices.find((d) => d.id === newestLive.line.device_id)?.name ?? newestLive.line.device_id.slice(0, 8)}`
                : ""}
              {newestLive.line.status >= 400 ? " · failed" : ""}
              {` · ${Math.max(1, Math.round(newestLive.ageMs / 1000))} s ago`}
              <span aria-hidden="true"> ›</span>
            </span>
          </button>
        )}
        {newestLive !== null && inFlight === null && props.onNow === undefined && (
          <p className="page-sub home-now">
            <span className="dot dot-ok" aria-hidden="true" />
            <span>
              Now: <span className="mono">{newestLive.line.tool ?? newestLive.line.kind}</span>
              {newestLive.line.device_id
                ? ` on ${props.devices.find((d) => d.id === newestLive.line.device_id)?.name ?? newestLive.line.device_id.slice(0, 8)}`
                : ""}
              {newestLive.line.status >= 400 ? " · failed" : ""}
              {` · ${Math.max(1, Math.round(newestLive.ageMs / 1000))} s ago`}
            </span>
          </p>
        )}
        {todayFailed !== null && todayFailed > 0 && props.onFailedToday !== undefined && (
          // **A COUNT IS A DOOR.** The verdict names the day's failures; the button opens Activity with the failures filter already on.
          <button
            type="button"
            className="page-sub home-today-failed"
            title="Open today's failed calls in Activity"
            onClick={() => props.onFailedToday?.()}
          >
            <span className="dot dot-bad" aria-hidden="true" />
            <span>
              Today {todayFailed} of {todayTotal ?? 0} calls failed
              <span aria-hidden="true"> ›</span>
            </span>
          </button>
        )}
        {watches !== null && watches.total > 0 && (
          <p className="hint home-services">
            {/* **THE MACHINE COUNT IS NOT SAID, BECAUSE IT WOULD BE A DIFFERENT FACT.** The read answers for every ONLINE machine,
                so "across 2 machines" counted the machines that answered, not the machines that watch something — measured live:
                one watch, two online machines, and the sentence read as if the service spanned both. */}
            {watches.down.length === 0
              ? `Watching ${watches.total} ${watches.total === 1 ? "service" : "services"} · all up`
              : `${watches.down.length} ${watches.down.length === 1 ? "service is" : "services are"} down: ${watches.down.map((row) => row.label).join(", ")}`}
          </p>
        )}
      </div>
              {inFlight === null && newestLive === null && <p className="hint">{props.liveState === "live" ? "No recent call in the live window." : "Live activity is not connected. Open Activity for the recorded work."}</p>}
            </section>
          </div>
          <aside className="dashboard-aside">
            {/* Setup is present from the first paint; the attention block arrives with the fleet read.
                Keeping the stable card above the late insert stops the aside from shifting (CLS). */}
            {!empty && setup}
            {ready && props.devices.length > 0 && <AttentionBlock problems={problems} fleet={fleet} release={release} onOpen={props.onOpenMachine} />}
          </aside>
        </div>
      )}
      {props.code && (
        <section className="card enroll" aria-labelledby="enroll-title">
          <header className="enroll-head">
            <h2 id="enroll-title" ref={enrollTitle} tabIndex={-1}>
              Enrollment command
            </h2>
            <p className="hint">Expires at {new Date(props.code.expires_at_ms).toLocaleTimeString()}.</p>
          </header>
          <p className="hint">This code works once, for 15 minutes.</p>
          <pre className="code">{props.enrollCommand}</pre>
          <div className="actions enroll-actions">
            <button
              type="button"
              className="primary"
              onClick={() =>
                void copyText(props.enrollCommand).then((ok) =>
                  props.onNotice(ok ? "Enrollment command copied." : "Could not copy the command.")
                )
              }
            >
              Copy command
            </button>
            <button type="button" onClick={props.onTokens}>
              Tokens
            </button>
            <button type="button" onClick={props.onDismissCode}>
              Dismiss
            </button>
          </div>
          <p className="hint enroll-instructions">
            On the Windows machine, open an elevated Command Prompt in the folder you chose on the
            installer's directory page (the default is <code>C:\Program Files\Summrise</code>), run
            this command, then restart the <code>SummriseLaunch</code> service.
          </p>
        </section>
      )}
    </div>
  );
}

export type HomePageProps = FleetProps & {
  /** Global dashboard or the dedicated, searchable machine inventory. */
  view?: "overview" | "machines";
  /// The machine in context. Null draws the fleet alone; a chosen machine adds its summary.
  device: Device | null;
  /** Open the selected machine's own page: Device → Overview. */
  onDevice: () => void;
  /** Open one machine's tab from the fleet table's row menu (`machine` or `memory`). */
  onOpenTab?: (deviceId: string, tab: "machine" | "memory") => void;
  /**
   * **THE FLEET'S PULSE, WHILE IT IS BEATING (the hundred-and-ninety-fourth list).** Home answers "what needs me" and "what is
   * there"; it did not answer "is anything happening right now" — that question lived on Activity, a whole page away. The live
   * stream the console already follows is enough for ONE line: the newest call, its machine, and how long ago. It is drawn only
   * while the stream is live and the newest call is recent; a quiet fleet shows nothing rather than a stale sentence.
   */
  liveLines?: readonly LiveLine[];
  liveState?: string;
  /**
   * **A CALL THAT HAS NOT ANSWERED IS THE MOST "NOW" THING THERE IS (the hundred-and-ninety-seventh list).** The console's live stream
   * also knows what is IN FLIGHT — a `started` frame without its `finished`, dropped by the proxy's own cut when a device goes silent.
   * Home drew only what had already happened, so a long `runs.exec` looked like an idle fleet until it answered.
   */
  liveRunning?: readonly StartedCall[];
  /**
   * **FROM THE PULSE TO ITS RECORD (the hundred-and-ninety-fifth list).** The Now line named a call; the next question is always "and
   * what happened". This opens Activity scoped to that machine and that tool — the two filters the page already owns — so the line is
   * a door rather than a caption.
   */
  onNow?: (call: { tool: string; deviceId: string | null; detail: string | null }) => void;
  /**
   * **THE FLEET'S DAY IS PART OF ITS VERDICT (the two-hundredth list).** Home said what needs a person and what is there; the day's
   * failures — the number the operator acts on — lived only on Activity. One read of `/audit/day` for the whole fleet puts the count
   * on the verdict line, with a door that opens Activity already narrowed to the failures.
   */
  onFailedToday?: () => void;
  /**
   * **THE MACHINE'S OWN FAILURES, ONE CLICK (the two-hundred-and-first list).** The fleet row names how many of today's calls from that
   * machine failed; the door opens Activity scoped to the machine and to the failures.
   */
  onFailedMachine?: (deviceId: string) => void;
  onConnect: () => void;
  onTools: () => void;
};

export function HomePage(props: HomePageProps) {
  // The two global views share fleet knowledge; a machine's own work stays in Device.
  return <FleetHome {...props} />;
}
