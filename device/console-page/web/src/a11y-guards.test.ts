// Static guards for the audit's cross-file findings: every dynamic error paragraph must be an
// assertive live region, every header cell in the three unscoped tables must name its axis, and
// the S3 attribute findings stay fixed (frame toggles pressed, no name on an element that cannot
// carry one, the files action note announced).
// Behavioural coverage for the tab, announcement and navigation fixes lives in the component tests.
import { readFileSync, readdirSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const here = path.dirname(fileURLToPath(import.meta.url));
const source = (name: string) => readFileSync(path.join(here, name), "utf8");

/** The source with whole-line `//` comments removed: a comment that names an attribute the code
 *  must not use can neither satisfy nor trip a guard. */
function codeOf(name: string): string {
  return source(name)
    .split("\n")
    .filter((line) => !line.trimStart().startsWith("//"))
    .join("\n");
}

/** Every non-test source file a JSX attribute guard must cover. */
const jsxSources = readdirSync(here)
  .filter((name) => name.endsWith(".tsx") && !name.includes(".test."))
  .sort();

/** Lines around each hit, so a multi-line JSX opening tag is still one window. */
function windows(name: string, needle: RegExp): { line: number; text: string }[] {
  const lines = source(name).split("\n");
  return lines.flatMap((line, index) =>
    needle.test(line)
      ? [{ line: index + 1, text: lines.slice(index, index + 4).join("\n") }]
      : []
  );
}

/** The opening tag around `index`: from the `<` before it to the next unquoted `>`. */
function tagAt(text: string, index: number): string {
  const start = text.lastIndexOf("<", index);
  if (start < 0) return "";
  let quote: string | null = null;
  for (let i = start; i < text.length; i++) {
    const char = text[i];
    if (quote !== null) {
      if (char === quote) quote = null;
    } else if (char === '"' || char === "'") {
      quote = char;
    } else if (char === ">" && i > index) {
      return text.slice(start, i + 1);
    }
  }
  return text.slice(start);
}

/** Every opening tag of an intrinsic element matching `names`, with the line it starts on. */
function openingTags(name: string, names: RegExp): { line: number; text: string }[] {
  const text = source(name);
  return [...text.matchAll(names)].map((match) => {
    const index = match.index ?? 0;
    return { line: text.slice(0, index).split("\n").length, text: tagAt(text, index) };
  });
}

const errorFiles = [
  "App.tsx", "ConnectSheet.tsx", "FilesPage.tsx", "ForwardRules.tsx", "PluginList.tsx",
  "RunsPage.tsx", "SystemPage.tsx", "TerminalWorkspace.tsx", "WorkspaceAdmin.tsx"
];

describe("console a11y audit guards", () => {
  it("announces each dynamic error paragraph as an alert", () => {
    for (const file of errorFiles) {
      for (const hit of windows(file, /className="error"/)) {
        expect(hit.text, `${file}:${hit.line} must carry role="alert"`).toMatch(/role="alert"/);
      }
    }
  });

  it("announces the status sentences that are not className=\"error\" paragraphs", () => {
    const cases: [string, RegExp, RegExp][] = [
      ["ActivityTimeline.tsx", /timeline-machine-error/, /role="alert"/],
      ["PluginList.tsx", /plugin-error/, /role="status"/],
      ["TypedCard.tsx", /ops-card-error/, /role="status"/]
    ];
    for (const [file, needle, role] of cases) {
      const hits = windows(file, needle);
      expect(hits.length, `${file} draws ${needle}`).toBeGreaterThan(0);
      for (const hit of hits) {
        expect(hit.text, `${file}:${hit.line} must announce its state`).toMatch(role);
      }
    }
  });

  it("enables xterm's screen reader layer without nesting a second live region", () => {
    const code = codeOf("TerminalWorkspace.tsx");
    expect(code).toMatch(/screenReaderMode:\s*true/);
    const index = code.indexOf('className="term-host"');
    expect(index, "TerminalWorkspace.tsx draws the xterm mount").toBeGreaterThan(-1);
    const host = tagAt(code, index);
    expect(host, "the mount tag is found").not.toBe("");
    // xterm inserts the role=list row tree and the assertive live region itself; a log role or
    // aria-live on the mount would announce every line twice.
    expect(host).toMatch(/role="group"/);
    expect(host).not.toMatch(/role="log"|aria-live/);
  });

  it("keeps the terminal tablist to tabs: one panel id, close out of the tab order", () => {
    const code = codeOf("TerminalWorkspace.tsx");
    // Only the selected tab names a panel: the stage renders exactly that panel.
    expect(code).toMatch(/aria-controls=\{tab\.key === active \? `terminal-panel-\$\{index\}` : undefined\}/);
    const index = code.indexOf('className="tab-close"');
    expect(index, "the tab close button is drawn").toBeGreaterThan(-1);
    expect(tagAt(code, index)).toMatch(/tabIndex=\{-1\}/);
    // Delete is the keyboard path that the removed Tab stop used to provide.
    expect(code).toMatch(/event\.key === "Delete"/);
    expect(code).toMatch(/aria-keyshortcuts="Delete"/);
  });

  it("keeps the Ops rail navigation: current, never a pressed filter", () => {
    const buttons = openingTags("OpsRail.tsx", /<button\b/g);
    expect(buttons.length).toBeGreaterThan(0);
    const current = buttons.filter((tag) => /aria-current=/.test(tag.text));
    expect(current.length, "the two rail destinations carry the current-page marker").toBe(2);
    for (const tag of buttons) {
      expect(tag.text, `OpsRail.tsx:${tag.line} must not claim a pressed toggle`).not.toMatch(/aria-pressed/);
    }
  });

  it("rings every focusable scroll region with the design system ring", () => {
    const css = source("app.css");
    const rule = css.match(/\.runs-history:focus-visible,[^{]*\{[^}]*\}/);
    expect(rule, "the scroll regions share one focus rule").toBeTruthy();
    for (const selector of [".runs-history", ".ops-timeline-scroll", ".activity-inspector-body",
      ".files-diff-text", ".terminal-screens"]) {
      expect(rule![0], `${selector} is a tab stop`).toContain(`${selector}:focus-visible`);
    }
    expect(rule![0]).toMatch(/outline:\s*2px solid var\(--focus-ring\)/);
  });

  it("captions the tables that had no name", () => {
    expect(source("AuditTable.tsx")).toContain('<caption className="sr-only">Audit lines</caption>');
    expect(source("SystemPage.tsx")).toContain('<caption className="sr-only">Processes on this machine</caption>');
    expect(source("ConnectSheet.tsx")).toContain('<caption className="sr-only">Token list</caption>');
  });

  it("scopes every column header in the audit, process and run tables", () => {
    for (const file of ["AuditTable.tsx", "SystemPage.tsx", "RunsPage.tsx"]) {
      const headers = windows(file, /<th\b/);
      expect(headers.length, `${file} has table headers`).toBeGreaterThan(0);
      for (const hit of headers) {
        expect(hit.text, `${file}:${hit.line} must carry scope`).toMatch(/scope="(col|colgroup|row)"/);
      }
    }
  });

  it("keeps pressed semantics for frame toggles, never selected", () => {
    for (const file of ["FrameAnchor.tsx", "TypedCard.tsx"]) {
      expect(source(file), `${file} marks the active frame with aria-pressed`).toMatch(/aria-pressed/);
      expect(source(file), `${file} must not put aria-selected on a plain button`).not.toMatch(/aria-selected/);
    }
  });

  it("names only elements that can carry a name", () => {
    for (const file of jsxSources) {
      for (const tag of openingTags(file, /<(div|p|span|li)\b/g)) {
        if (!tag.text.includes("aria-label")) continue;
        expect(tag.text, `${file}:${tag.line} puts aria-label on a generic element with no role`)
          .toMatch(/\brole=(?:"(?!presentation|none")|\{[^}]*")/);
      }
    }
  });

  it("announces the files action note", () => {
    expect(source("FilesPage.tsx")).toMatch(/\{actionNote && <p[^>]*\brole="status"/);
  });

  // The browser audit's remaining structural rows: a tab panel and a scrollable list are not
  // controls, so they are not tab stops of their own - the controls they contain are.
  it("leaves the tab panel out of the tab order: its contents are the stops", () => {
    const panels = openingTags("App.tsx", /<section\b/g).filter((tag) =>
      tag.text.includes('role="tabpanel"')
    );
    expect(panels.length, "App.tsx draws the activity tab panel").toBeGreaterThan(0);
    for (const tag of panels) {
      expect(tag.text, `App.tsx:${tag.line} must not put the tabpanel itself in the tab order`)
        .not.toMatch(/\btabIndex=/);
    }
  });

  it("keeps the files list out of the tab order: its rows are the stops", () => {
    const lists = openingTags("FilesPage.tsx", /<ul\b/g).filter((tag) =>
      tag.text.includes("files-list")
    );
    expect(lists.length, "FilesPage.tsx draws the folder list").toBeGreaterThan(0);
    for (const tag of lists) {
      expect(tag.text, `FilesPage.tsx:${tag.line} must not put the list itself in the tab order`)
        .not.toMatch(/\btabIndex=/);
    }
  });

  // The filter bar is a grid: the search field occupies row 1 across both columns and the two
  // chip groups share row 2. Its DOM order must be the order it reads, or a keyboard user meets
  // the chips before the field drawn above them.
  it("orders the filter bar as it reads: search first, then the chip groups", () => {
    const text = source("ActivityTimeline.tsx");
    const search = text.indexOf('className="audit-field timeline-search"');
    const machines = text.indexOf('className="filter-block"');
    const callers = text.indexOf('className="filter-block filter-block-callers"');
    expect(search, "the filter bar draws the search field").toBeGreaterThan(-1);
    expect(machines, "the filter bar draws the machine chips").toBeGreaterThan(-1);
    expect(callers, "the filter bar draws the caller chips").toBeGreaterThan(-1);
    expect(search, "the search field reads above the chip groups").toBeLessThan(machines);
    expect(machines, "the machine chips read before the caller chips").toBeLessThan(callers);
  });

  // The record wrapper is a flat box on the page canvas, not an elevated card: a second opaque
  // fill behind it is both redundant and unmeasurable (the audit read 1.000:1). FB-1 ruling
  // (Lead, 2026-12-10, option (a)): the filter bar gets the same transparent treatment, and
  // browser-gate.mjs expects rgba(0,0,0,0) there while keeping its border expectation.
  it("does not paint a card fill behind the activity record wrapper or filter bar", () => {
    const css = readFileSync(path.join(here, "styles", "activity.css"), "utf8");
    for (const selector of ["\\.activity-panel", "\\.activity-filterbar"]) {
      expect(css, `${selector} must not paint a second surface`).toMatch(
        new RegExp(`${selector}[^{}]*\\{[^}]*background:\\s*transparent`, "s")
      );
    }
  });
});
