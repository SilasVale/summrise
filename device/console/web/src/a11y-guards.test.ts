// Static guards for the audit's cross-file findings: every dynamic error paragraph must be an
// assertive live region, and every header cell in the three unscoped tables must name its axis.
// Behavioural coverage for the tab, announcement and navigation fixes lives in the component tests.
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const here = path.dirname(fileURLToPath(import.meta.url));
const source = (name: string) => readFileSync(path.join(here, name), "utf8");

/** Lines around each hit, so a multi-line JSX opening tag is still one window. */
function windows(name: string, needle: RegExp): { line: number; text: string }[] {
  const lines = source(name).split("\n");
  return lines.flatMap((line, index) =>
    needle.test(line)
      ? [{ line: index + 1, text: lines.slice(index, index + 4).join("\n") }]
      : []
  );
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
});
