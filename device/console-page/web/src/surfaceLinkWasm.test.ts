// THE ORACLE FOR THE SURFACE LINK MIGRATION.
//
// `surface-link.ts`'s fragment grammar now comes from wasm (`surface_*` in
// device/console-logic). This file keeps the pre-migration TypeScript verbatim as the oracle
// and asserts the migrated functions answer exactly the same over a matrix. What stays at
// the seam on both sides is only what other families already own: the `#activity?…` range
// dispatch through `parseRangeQuery`, the range text through `rangeQuery`, and the tool's
// `encodeURIComponent` — the oracle uses those same platform helpers inline.
import { describe, expect, it } from "vitest";
import { DEVICE_TABS, type DeviceTab, type Page } from "./Rail";
import { parseRangeQuery, rangeQuery } from "./auditTime";
import { parseSurfaceHash, surfaceHash, type Surface } from "./surface-link";

// ── The pre-migration TypeScript, as the oracle ──────────────────────────────────────────────

const ORACLE_PAGES: readonly Page[] = ["home", "machines", "activity", "access", "device"];
const ORACLE_TABS: readonly DeviceTab[] = DEVICE_TABS;

const ORACLE_LEGACY: Record<string, Surface> = {
  devices: { page: "home" },
  terminal: { page: "device", tab: "terminal" },
  screen: { page: "device", tab: "screen" },
  browser: { page: "device", tab: "screen", view: "browser" },
  files: { page: "device", tab: "files" },
  runs: { page: "device", tab: "runs" },
  system: { page: "device", tab: "machine" },
  audit: { page: "activity" }
};

function oracleSurfaceHash(surface: Surface): string {
  if (surface.page === "activity" && surface.range) {
    return "#activity?" + rangeQuery(surface.range);
  }
  if (surface.page === "device") {
    const tab = surface.tab ?? "terminal";
    if (tab === "tools" && surface.tool) {
      return "#device/tools/" + encodeURIComponent(surface.tool);
    }
    if (tab === "screen" && surface.view === "browser") return "#device/screen/browser";
    return "#device/" + tab;
  }
  return "#" + surface.page;
}

function oracleParseSurfaceHash(
  hash: string,
  { machineSelected = false }: { machineSelected?: boolean } = {}
): Surface | null {
  if (hash.startsWith("#activity?")) {
    const range = parseRangeQuery(hash.slice("#activity?".length));
    return range ? { page: "activity", range } : null;
  }
  const match = /^#([a-z]+)(?:\/(.+))?$/.exec(hash);
  if (!match) return null;
  const name = match[1];
  const rest = match[2];

  if (name === "capabilities" || name === "plugins") {
    if (!machineSelected) return { page: "home" };
    if (name === "plugins") {
      if (rest !== undefined) return null;
      return { page: "device", tab: "tools" };
    }
    if (rest === undefined) return { page: "device", tab: "tools" };
    try {
      const tool = decodeURIComponent(rest);
      return tool ? { page: "device", tab: "tools", tool } : null;
    } catch {
      return null;
    }
  }

  if (rest !== undefined) {
    if (name === "device") {
      const session = /^terminal\/new=(local|ssh|serial)$/.exec(rest);
      if (session) {
        return {
          page: "device",
          tab: "terminal",
          newSession: { kind: session[1] as "local" | "ssh" | "serial" }
        };
      }
      const browser = /^browser\/open=(.+)$/.exec(rest);
      if (browser) {
        let url: string;
        try {
          url = decodeURIComponent(browser[1]);
        } catch {
          return null;
        }
        if (url === "about:blank" || /^https?:\/\//i.test(url)) {
          return { page: "device", tab: "screen", view: "browser", openBrowser: { url } };
        }
        return null;
      }
      if (rest === "browser") return { page: "device", tab: "screen", view: "browser" };
      if (rest === "screen/browser") return { page: "device", tab: "screen", view: "browser" };
      if (rest === "tools") return { page: "device", tab: "tools" };
      if (rest.startsWith("tools/")) {
        try {
          const tool = decodeURIComponent(rest.slice("tools/".length));
          return tool ? { page: "device", tab: "tools", tool } : null;
        } catch {
          return null;
        }
      }
      if ((ORACLE_TABS as readonly string[]).includes(rest)) {
        return { page: "device", tab: rest as DeviceTab };
      }
    }
    return null;
  }

  if ((ORACLE_PAGES as readonly string[]).includes(name)) return { page: name as Page };
  return ORACLE_LEGACY[name] ?? null;
}

// ── The matrix ───────────────────────────────────────────────────────────────────────────────

const RANGE = { from: 1_793_000_000_000, to: 1_793_003_600_000 };

const surfaces: Surface[] = [
  { page: "home" },
  { page: "machines" },
  { page: "activity" },
  { page: "access" },
  { page: "device" },
  ...DEVICE_TABS.map((tab): Surface => ({ page: "device", tab })),
  { page: "device", tab: "tools", tool: "terminal.create" },
  { page: "device", tab: "tools", tool: "hello greet" },
  { page: "device", tab: "tools", tool: "tööls.😀" },
  { page: "device", tab: "tools", tool: "a/b" },
  { page: "device", tab: "tools", tool: "100%" },
  { page: "device", tab: "files", tool: "ignored.tool" },
  { page: "device", tab: "screen", view: "desktop" },
  { page: "device", tab: "screen", view: "browser" },
  { page: "activity", range: RANGE },
  { page: "device", tab: "files", range: RANGE },
  { page: "device", tab: "terminal", newSession: { kind: "local" } },
  { page: "device", tab: "screen", view: "browser", openBrowser: { url: "https://example.test/a" } },
  { page: "home", newSession: { kind: "ssh" } }
];

const hashes: string[] = [
  "",
  "#",
  "home",
  "##home",
  "#home",
  "#HOME",
  "#machines",
  "#access",
  "#activity",
  "#device",
  // `#device/overview` is a retired address now: the grammar receives `DEVICE_TABS` plus the
  // retired names from the seam, so it is no longer an oracle input. surface-link.test.ts
  // covers the alias itself.
  // `#device/memory` is retired too: Memory is a section of Tools, and the seam maps the old
  // name to it. surface-link.test.ts covers the alias.
  "#device/camera",
  "#device/",
  "#device123",
  "#device/browser",
  "#device/screen/browser",
  "#device/screen",
  "#device/tools",
  "#device/tools/files.read",
  "#device/tools/hello%20greet",
  "#device/tools/%41%42",
  "#device/tools/%E0%A4%A",
  "#device/tools/%ZZ",
  "#device/tools/%2",
  "#device/tools/%C0%80",
  "#device/tools/",
  "#device/tools/a\nb",
  "#device/tools/a b",
  "#device//tools",
  "#run",
  "#run/a/b",
  "#memory",
  "#files/",
  "#files?x",
  "#home/",
  "#home/x",
  "#machines/extra",
  "#devices",
  "#terminal",
  "#screen",
  "#browser",
  "#files",
  "#runs",
  "#system",
  "#audit",
  "#capabilities",
  "#plugins",
  "#capabilities/files.read",
  "#capabilities/%E2%9C%93",
  "#capabilities/%E0%A4%A",
  "#capabilities/%ZZ",
  "#capabilities/",
  "#plugins/extra",
  "#device/terminal/new=local",
  "#device/terminal/new=ssh",
  "#device/terminal/new=serial",
  "#device/terminal/new=pty",
  "#device/terminal/new=LOCAL",
  "#device/terminal/new=",
  "#device/terminal/new=local/extra",
  "#device/browser/open=https%3A%2F%2Fexample.test%2Fa%3Fb%3D1%26c%3D2",
  "#device/browser/open=about%3Ablank",
  "#device/browser/open=about%3Ablankx",
  "#device/browser/open=HTTPS%3A%2F%2FEXAMPLE.TEST",
  "#device/browser/open=https://example.test/raw",
  "#device/browser/open=https%3A%2F%2Fexample.test%2Fa%23frag",
  "#device/browser/open=javascript%3Aalert(1)",
  "#device/browser/open=file%3A%2F%2Fx",
  "#device/browser/open=%E0%A4%A",
  "#device/browser/open=https%253A%252F%252Fexample.test",
  "#device/browser/open=",
  "#device/files?from=1&to=2",
  "#activity?from=1793000000000&to=1793003600000",
  "#activity?from=2&to=1",
  "#activity?from=abc&to=2",
  "#activity?from=1",
  "#activity?to=1",
  "#activity?"
];

describe("the wasm surface links match the pre-migration TypeScript", () => {
  it.each(surfaces.map((surface, index) => [index, surface] as const))("surfaceHash case %s", (_index, surface) => {
    expect(surfaceHash(surface)).toBe(oracleSurfaceHash(surface));
  });

  it.each(
    hashes.flatMap((hash, hashIndex) =>
      [false, true].map((machineSelected) => [hashIndex, machineSelected, hash] as const)
    )
  )("parseSurfaceHash case %s selected %s", (_index, machineSelected, hash) => {
    expect(parseSurfaceHash(hash, { machineSelected })).toEqual(
      oracleParseSurfaceHash(hash, { machineSelected })
    );
  });

  it.each(surfaces.map((surface, index) => [index, surface] as const))("round-trip case %s", (_index, surface) => {
    expect(parseSurfaceHash(surfaceHash(surface), { machineSelected: true })).toEqual(
      oracleParseSurfaceHash(oracleSurfaceHash(surface), { machineSelected: true })
    );
  });
});
