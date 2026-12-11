#!/usr/bin/env node
// Shared Chromium resolver: the single source for the browser binary the
// local gates launch. The revision is never written as a literal here; it
// is derived from the locked Playwright install (tools/playwright) so a
// Playwright bump cannot strand a stale path the way a hardcoded revision
// did before.
//
// Resolution order (each step is adopted only when existsSync hits, and a
// miss falls through to the next step; every step is failure-safe):
//   1. PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH
//   2. CHROME
//   3. PERF_GATE_CHROME
//   4. chromium.executablePath() from the locked tools/playwright install
//      (createRequire on tools/playwright/package.json). That API returns a
//      dead-path string instead of throwing when the browser is missing, so
//      the result is taken only if existsSync confirms it.
//   5. PLAYWRIGHT_BROWSERS_PATH (or ~/.cache/ms-playwright), newest
//      chromium-<rev> directory first by numeric revision, taking the first
//      existing chrome-linux64/chrome (Linux layout only; executablePath()
//      above already carries the platform layout on other systems).
//
// All steps failing yields undefined -- never a throw at module load -- so
// importers keep their own skip/error semantics on a clone without the
// Playwright browser installed.
import { createRequire } from "node:module";
import { existsSync, readdirSync } from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

const requireTools = createRequire(new URL("../tools/playwright/package.json", import.meta.url));

function fromEnv() {
  const candidates = [
    process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH,
    process.env.CHROME,
    process.env.PERF_GATE_CHROME,
  ];
  return candidates.find((candidate) => candidate && existsSync(candidate));
}

function fromLockedPlaywright() {
  try {
    const { chromium } = requireTools("playwright");
    const executablePath = chromium.executablePath();
    return executablePath && existsSync(executablePath) ? executablePath : undefined;
  } catch {
    return undefined;
  }
}

function fromCacheGlob() {
  const cache = process.env.PLAYWRIGHT_BROWSERS_PATH || join(homedir(), ".cache", "ms-playwright");
  let revisions;
  try {
    revisions = readdirSync(cache)
      .filter((entry) => /^chromium-\d+$/.test(entry))
      .sort((a, b) => Number(b.slice("chromium-".length)) - Number(a.slice("chromium-".length)));
  } catch {
    return undefined;
  }
  for (const revision of revisions) {
    const candidate = join(cache, revision, "chrome-linux64", "chrome");
    if (existsSync(candidate)) return candidate;
  }
  return undefined;
}

export function resolveChrome() {
  return fromEnv() || fromLockedPlaywright() || fromCacheGlob();
}

// Import-time snapshot, for callers that expose a DEFAULT_CHROME-style
// constant. Callers that need a fresh answer per launch should call
// resolveChrome() themselves.
export const DEFAULT_CHROME = resolveChrome();

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  console.log(resolveChrome() ?? "");
}
