import { test } from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const { trayGroupFromStatus, trayMenuRows, trayTooltip, TRAY_GROUP_LOCAL } = require("../src/tray-menu.js");
const { sections } = require("../src/app-menu.js");

const topRows = (rows) => rows.filter((row) => row.type !== "separator");

test("the tray is minimal: Open Summrise, New ▸, Check for updates…, Quit Summrise", () => {
  const rows = trayMenuRows();
  assert.deepEqual(
    topRows(rows).map((row) => row.label),
    ["Open Summrise", "New", "Check for updates\u2026", "Quit Summrise"],
    "top-level rows exactly: Open Summrise · New ▸ · Check for updates… · Quit Summrise",
  );
  assert.deepEqual(
    topRows(rows).map((row) => row.action ?? "submenu"),
    ["open", "submenu", "update", "quit"],
    "the top-level actions are focus-the-window, the New submenu, the update dialog and quit",
  );
  const submenu = rows.find((row) => row.label === "New").submenu;
  assert.deepEqual(
    submenu.map((row) => row.label),
    ["New Terminal", "New SSH Connection\u2026", "New Serial Connection\u2026", "New Browser Session\u2026"],
    "New ▸ carries the four Session rows of the desktop shortcut table",
  );
  assert.deepEqual(submenu.map((row) => row.action), ["new-pty", "new-ssh", "new-serial", "new-browser"]);
  assert.deepEqual(
    submenu.map((row) => ({ label: row.label, action: row.action })),
    sections().find((section) => section.label === "Session").rows.map((row) => ({ label: row.label, action: row.action })),
    "the tray's New ▸ submenu is the same four Session rows the application menu installs",
  );
});

test("every old tray row is gone, not merely hidden", () => {
  const rows = trayMenuRows();
  const labels = rows.flatMap((row) => [row.label, ...(row.submenu || []).map((s) => s.label)]).filter(Boolean);
  for (const gone of [
    "Open local page (this machine)", "Open hub", "Browser", "Harness",
    "Copy shell diagnostics", "About Summrise", "Open desktop data folder",
    "Open", "Open console", "Open terminal", "Open transcript", "Open panel",
    "Open fallback shell (window only)", "Open shell log folder",
  ]) {
    assert.ok(!labels.includes(gone), `${gone} must not be a tray row — labels: ${labels.join(", ")}`);
  }
  assert.equal(labels.some((label) => /^Version/.test(label)), false, "the version row moved to the About dialog (Help menu)");
  assert.equal(labels.some((label) => /^(running|answered|reachability)/.test(label)), false, "the health/status row moved to the tooltip");
  // The tray carries no live facts as rows; the facts live in the tooltip and the Help menu.
  assert.equal(rows.some((row) => row.enabled === false), false, "no disabled status/version rows remain");
});

test("the actions the desktop host must implement are exactly the tray's seven", () => {
  const actions = trayMenuRows().flatMap((row) => (row.submenu || [row]).map((r) => r.action)).filter(Boolean);
  assert.deepEqual(actions, ["open", "new-pty", "new-ssh", "new-serial", "new-browser", "update", "quit"]);
});

test("the tooltip carries Summrise version · Local/Group · state", () => {
  assert.equal(TRAY_GROUP_LOCAL, "Local");
  assert.equal(
    trayTooltip({ version: "2.2.0", group: "Local", state: "answered 00:00:00 \u00b7 v2.2.0, up 3m 24s, 2 sessions" }),
    "Summrise 2.2.0 \u00b7 Local \u00b7 answered 00:00:00 \u00b7 v2.2.0, up 3m 24s, 2 sessions",
  );
  assert.equal(
    trayTooltip({ version: "2.2.0", group: "Group: home", state: "online" }),
    "Summrise 2.2.0 \u00b7 Group: home \u00b7 online",
    "the group slot is ready for group state; local is only the current value",
  );
  assert.equal(trayTooltip({ version: "2.2.0", state: "reachability NOT VERIFIED \u00b7 no reply since launch" }),
    "Summrise 2.2.0 \u00b7 Local \u00b7 reachability NOT VERIFIED \u00b7 no reply since launch",
    "an omitted group defaults to Local");
  assert.equal(trayTooltip({}), "Summrise unknown \u00b7 Local \u00b7 unknown",
    "missing facts keep the three fields and name the gap");
});

test("the tooltip's group slot comes from /api/group/status: Group: <name> when joined, Local otherwise", () => {
  assert.equal(
    trayGroupFromStatus({ joined: true, reachable: true, group: { name: "home" } }),
    "Group: home",
    "a reachable joined status names the group",
  );
  assert.equal(
    trayGroupFromStatus({ joined: true, reachable: false, group: { name: " home " } }),
    "Group: home",
    "a cached/host-down status still names the confirmed group, trimmed",
  );
  assert.equal(
    trayTooltip({
      version: "2.2.0",
      group: trayGroupFromStatus({ joined: true, group: { name: "home" } }),
      state: "answered 00:00:00 \u00b7 v2.2.0, up 3m 24s, 2 sessions",
    }),
    "Summrise 2.2.0 \u00b7 Group: home \u00b7 answered 00:00:00 \u00b7 v2.2.0, up 3m 24s, 2 sessions",
    "the wired group label feeds the one tooltip formatter",
  );
  for (const [label, status] of [
    ["not joined", { joined: false }],
    ["a bare auto-join candidate", { joined: false, reachable: false, host_peer_id: "a".repeat(64) }],
    ["a joined status with no group facts", { joined: true }],
    ["a joined status with an empty group name", { joined: true, group: { name: "   " } }],
    ["a malformed answer", null],
  ]) {
    assert.equal(trayGroupFromStatus(status), TRAY_GROUP_LOCAL, `${label} keeps Local`);
  }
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
