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
      for (const tag of openingTags(file, /<(div|p|span)\b/g)) {
        if (!tag.text.includes("aria-label")) continue;
        expect(tag.text, `${file}:${tag.line} puts aria-label on a generic element with no role`)
          .toMatch(/\brole=(?:"(?!presentation|none")|\{[^}]*")/);
      }
    }
  });

  it("announces the files action note", () => {
    expect(source("FilesPage.tsx")).toMatch(/\{actionNote && <p[^>]*\brole="status"/);
  });
});
