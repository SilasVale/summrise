import { test } from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const {
  TRAY_GROUP_LOCAL,
  TRAY_STATE_REMOVED,
  trayGroupFromStatus,
  trayMenuRows,
  trayRemovedFromStatus,
  trayTooltip,
} = require("../src/tray-menu.js");
const { sections } = require("../src/app-menu.js");

const topRows = (rows) => rows.filter((row) => row.type !== "separator");

test("the tray is minimal plus break-glass: Open Summrise, New ▸, Stop/Resume AI Work, Check for updates…, Quit Summrise", () => {
  const rows = trayMenuRows();
  assert.deepEqual(
    topRows(rows).map((row) => row.label),
    ["Open Summrise", "New", "Stop AI Work", "Resume AI Work", "Check for updates\u2026", "Quit Summrise"],
    "top-level rows exactly: Open Summrise · New ▸ · Stop AI Work · Resume AI Work · Check for updates… · Quit Summrise",
  );
  assert.deepEqual(
    topRows(rows).map((row) => row.action ?? "submenu"),
    ["open", "submenu", "stop-ai", "resume-ai", "update", "quit"],
    "the top-level actions are focus-the-window, the New submenu, the two break-glass AI actions, the update dialog and quit",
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

test("the break-glass section sits between New and Check for updates: Stop AI Work then Resume AI Work", () => {
  const rows = trayMenuRows();
  assert.deepEqual(
    rows.map((row) => row.label ?? "---"),
    [
      "Open Summrise", "---", "New", "---",
      "Stop AI Work", "Resume AI Work", "---",
      "Check for updates\u2026", "---", "Quit Summrise",
    ],
    "the break-glass rows are one section between New ▸ and Check for updates…, with separators around it",
  );
  const stop = rows.find((row) => row.action === "stop-ai");
  const resume = rows.find((row) => row.action === "resume-ai");
  assert.equal(stop.label, "Stop AI Work");
  assert.equal(resume.label, "Resume AI Work");
  assert.ok(rows.indexOf(stop) < rows.indexOf(resume), "Stop AI Work is above Resume AI Work");
  assert.ok(rows.indexOf(resume) < rows.findIndex((row) => row.action === "update"), "both sit before Check for updates…");
  assert.ok(rows.indexOf(resume) < rows.findIndex((row) => row.action === "quit"), "both sit before Quit Summrise");
  assert.equal(rows.some((row) => row.enabled === false), false, "the break-glass rows are enabled");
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

test("the actions the desktop host must implement are exactly the tray's nine", () => {
  const actions = trayMenuRows().flatMap((row) => (row.submenu || [row]).map((r) => r.action)).filter(Boolean);
  assert.deepEqual(actions, ["open", "new-pty", "new-ssh", "new-serial", "new-browser", "stop-ai", "resume-ai", "update", "quit"]);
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
    "a joined status names the group; host-shaped fields are ignored, not required",
  );
  assert.equal(
    trayGroupFromStatus({ joined: true, reachable: false, group: { name: " home " } }),
    "Group: home",
    "a retired host-shaped reachable:false field never becomes a host-down tray label",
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

test("hostless mapping §1.4: joined+fresh names the group; out-of-sync and recovery-needed add suffixes", () => {
  const joined = { joined: true, group: { name: "Local" } };
  assert.equal(
    trayGroupFromStatus({ ...joined, sync: { state: "fresh", pending_ops: 0, total_peers: 2, reachable_peers: 2 } }),
    "Group: Local",
    "a fresh joined group carries no warning suffix",
  );
  for (const [label, sync] of [
    ["stale", { state: "stale" }],
    ["syncing", { state: "syncing" }],
    ["waiting_for_peers", { state: "waiting_for_peers" }],
    ["pending local changes", { state: "fresh", pending_ops: 2 }],
    ["no reachable peer while the group has peers", { state: "fresh", total_peers: 3, reachable_peers: 0 }],
  ]) {
    assert.equal(
      trayGroupFromStatus({ ...joined, sync }),
      "Group: Local (out of sync)",
      `${label} maps to the out-of-sync suffix`,
    );
  }
  assert.equal(
    trayGroupFromStatus({ ...joined, sync: { state: "fresh", total_peers: 2, reachable_peers: 0 } }),
    "Group: Local (out of sync)",
    "waiting for peers is inferred when a multi-member group has no reachable peer",
  );
  assert.equal(
    trayGroupFromStatus({ ...joined, sync: { state: "fresh", pending_ops: 0, total_peers: 0, reachable_peers: 0 } }),
    "Group: Local",
    "a sole-member group with no peers is fresh, not waiting for peers",
  );
  for (const [label, status] of [
    ["admin conflict", { ...joined, sync: { state: "fresh", admin_conflict: { generation: 4, candidates: [] } } }],
    ["recovery needed", { ...joined, sync: { state: "fresh" }, recovery: { needed: true, reason: "lost_admin" } }],
    ["conflict with stale sync", { ...joined, sync: { state: "stale", admin_conflict: { generation: 4 } } }],
  ]) {
    assert.equal(
      trayGroupFromStatus(status),
      "Group: Local (recovery needed)",
      `${label} maps to the recovery-needed suffix (recovery overrides out-of-sync)`,
    );
  }
  assert.equal(
    trayGroupFromStatus({ ...joined, sync: { state: "fresh" }, recovery: { needed: false, reason: null, pending: null } }),
    "Group: Local",
    "recovery.needed:false does not append recovery-needed",
  );
  assert.equal(
    trayGroupFromStatus({ ...joined, sync: { state: "fresh", admin_conflict: null }, recovery: { needed: false } }),
    "Group: Local",
    "admin_conflict:null does not append recovery-needed",
  );
});

test("hostless mapping §1.4: not joined, left and removed stay Local; removed sets the tooltip state", () => {
  for (const [label, status] of [
    ["never joined", { joined: false }],
    ["left the group", { joined: false, left: true, group: { name: "Local" } }],
    ["removed after sync", { joined: false, removed: true, group: { name: "Local" } }],
    ["removed while a stale joined flag remains", { joined: true, removed: true, group: { name: "Local" } }],
    ["left while a stale joined flag remains", { joined: true, left: true, group: { name: "Local" } }],
    ["legacy host config pending", { joined: false, legacy: { host_config_present: true }, group: { name: "Local" } }],
  ]) {
    assert.equal(trayGroupFromStatus(status), TRAY_GROUP_LOCAL, `${label} keeps Local`);
  }
  assert.equal(TRAY_STATE_REMOVED, "removed");
  assert.equal(trayRemovedFromStatus({ joined: false, removed: true }), true, "removed:true is the removed state");
  assert.equal(trayRemovedFromStatus({ joined: false, left: true }), false, "left is not removed");
  assert.equal(trayRemovedFromStatus({ joined: true, removed: false }), false, "a joined machine is not removed");
  assert.equal(trayRemovedFromStatus(null), false, "a missing answer is not removed");
  assert.equal(
    trayTooltip({ version: "2.2.1", group: trayGroupFromStatus({ removed: true, group: { name: "Local" } }), state: TRAY_STATE_REMOVED }),
    "Summrise 2.2.1 \u00b7 Local \u00b7 removed",
    "a removed machine reads Local and removed in the tooltip",
  );
  assert.equal(
    trayTooltip({ version: "2.2.1", group: trayGroupFromStatus({ joined: true, group: { name: "Local" }, sync: { state: "fresh" } }), state: "answered 00:00:00" }),
    "Summrise 2.2.1 \u00b7 Group: Local \u00b7 answered 00:00:00",
    "a joined machine keeps the live health state",
  );
});

test("hostless mapping: host-shaped fields and role/admins cannot change the tray slot", () => {
  assert.equal(
    trayGroupFromStatus({
      joined: true,
      role: "admin",
      admins: ["a".repeat(64)],
      host: "10.0.0.5",
      host_peer_id: "b".repeat(64),
      hub_peer_id: "c".repeat(64),
      reachable: false,
      group: { name: "home" },
      sync: { state: "fresh" },
    }),
    "Group: home",
    "role/admins are page facts; host-shaped fields are ignored and never make a host-down label",
  );
  assert.equal(
    trayGroupFromStatus({ joined: true, group: { name: "home" }, sync: { state: "fresh" }, recovery: { needed: false } }),
    "Group: home",
    "a recovery object that is not needed adds no suffix",
  );
  assert.equal(trayGroupFromStatus({ joined: true, group: { name: "home" }, sync: "stale" }), "Group: home",
    "a malformed sync value is tolerated as fresh");
  assert.equal(trayGroupFromStatus({ joined: true, group: { name: "home" }, sync: { state: "fresh", admin_conflict: false } }),
    "Group: home",
    "a falsy admin_conflict is not a conflict");
});

test("hostless copy: tray-menu.js contains none of the retired host-shaped phrases", () => {
  const source = readFileSync(new URL("../src/tray-menu.js", import.meta.url), "utf8");
  for (const [label, re] of [
    ["host_peer_id", /host_peer_id/i],
    ["hub_peer_id", /hub_peer_id/i],
    ["group host wording", /\bgroup[- ]host\b/i],
    ["host unreachable wording", /host[ _-]?unreachable|host[ _-]?down/i],
    ["all group machines wording", /all group machines/i],
    ["MCP (all machines) wording", /MCP\s*[·(]\s*all machines/i],
    ["host address wording", /\b(?:group|host) address\b/i],
    ["/mcp/:device wording", /mcp\/(?::device|<device)/i],
  ]) {
    assert.doesNotMatch(source, re, `tray-menu.js must not name ${label}`);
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
