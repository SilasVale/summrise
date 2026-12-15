import { test } from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const { trayMenuRows } = require("../src/tray-menu.js");

test("the tray menu carries the four session rows, the hub and local doors, the two panes, diagnostics and quit", () => {
  const rows = trayMenuRows({ version: "2.0.3", health: "running" });
  const labels = rows.map((row) => row.label).filter(Boolean);
  for (const label of ["New Terminal", "New SSH Connection…", "New Serial Connection…", "New Browser Session…", "Open local page (this machine)", "Open hub", "Browser", "Harness", "Check for updates…", "Copy shell diagnostics", "About Summrise", "Open desktop data folder", "Quit Summrise"]) {
    assert.ok(labels.includes(label), `${label} missing — labels: ${labels.join(", ")}`);
  }
  // The four Session rows sit at the top, then one separator before the existing rows. `hub`
  // replaced the old remote-console probe; both it and `local` target the main window, never the
  // system browser.
  assert.deepEqual(labels.slice(0, 4), ["New Terminal", "New SSH Connection…", "New Serial Connection…", "New Browser Session…"]);
  assert.equal(rows[4].type, "separator", "the Session block is separated from the existing rows");
  assert.ok(labels.includes("Open hub"), "the hub door replaced the console probe");
  assert.ok(!labels.includes("Open console"), "there is no remote-console row and no console window");
  // The rows the deleted surfaces used to own are GONE, not merely unused.
  assert.ok(!labels.includes("Open"), "there is no generic 'Open' row — the tray icon's click focuses the main window");
  assert.ok(!labels.includes("Open terminal"), "the terminal died with the SPA");
  assert.ok(!labels.includes("Open transcript"), "the /activity document retired 2026-12-14");
  assert.ok(!labels.includes("Open panel"), "the /panel document retired 2026-12-14");
  // P2 retired the Rust shell: there is no fallback row, and the data folder names the desktop.
  assert.ok(!labels.includes("Open fallback shell (window only)"), "the fallback shell row is gone");
  assert.ok(!labels.includes("Open shell log folder"), "the data folder row names the desktop data folder");
  const version = rows.find((row) => row.action === undefined && /^Version/.test(row.label));
  assert.equal(version.label, "Version 2.0.3");
  assert.equal(version.enabled, false, "the version row is a fact, not a button");
});

test("a tray with no version says so, and an empty health line leaves four separators", () => {
  const rows = trayMenuRows({ version: "", health: "" });
  const version = rows.find((row) => /^Version/.test(row.label));
  assert.equal(version.label, "Version (not reported)");
  assert.equal(
    rows.filter((row) => row.type === "separator").length,
    4,
    "an empty health line and its neighbours must collapse (never two in a row, never one at an end): the session/local, panes/version, update/diagnostics and logs/quit seams remain",
  );
});

test("the actions the desktop host must implement are exactly these thirteen", () => {
  const actions = trayMenuRows({ version: "2.0.3", health: "running" })
    .map((row) => row.action)
    .filter(Boolean);
  assert.deepEqual(actions, ["new-pty", "new-ssh", "new-serial", "new-browser", "local", "hub", "browser", "harness", "update", "diagnostics", "about", "logs", "quit"]);
});

test("P2 source scan: no shell fallback, --fallback intent, shell-payload, --panel or Rust-shell invocation remains in src/", () => {
  const root = new URL("../src/", import.meta.url);
  // The vendored policy loaders are kept (they are Electron consumers, not Rust-shell residue).
  const policy = /^summrise_(shell|url)_policy\.(js|d\.ts)$/;
  const files = readdirSync(root).filter((name) => /\.(ts|js|html|css)$/.test(name) && !policy.test(name));
  const forbidden = [
    ["fallback-shell", /fallback-shell/],
    ["--fallback", /--fallback/],
    ["--panel", /--panel/],
    ["shell-payload", /shell-payload/],
    ["summrise-shell.exe", /summrise-shell\.exe/],
    ["shell.log", /shell\.log/],
    ["device/shell", /device\/shell/],
    ["Open fallback shell", /Open fallback shell/],
    ["Open shell log folder", /Open shell log folder/],
    ["Rust shell", /Rust shell/i],
  ];
  for (const [label, re] of forbidden) {
    for (const name of files) {
      const source = readFileSync(new URL(name, root), "utf8");
      assert.doesNotMatch(source, re, `${name} still names ${label}`);
    }
  }
});
