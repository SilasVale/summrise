// THE SHORTCUT MENU'S TABLE AND TEMPLATE (G8-A) PLUS HELP/ABOUT.
//
// The application menu is the desktop's shortcut table — Session then Window — followed by the AI
// break-glass section (Stop AI Work / Resume AI Work) and Help, which carries About/version,
// diagnostics and the desktop data folder that the minimal tray no longer lists. The Session/Window
// rows are the ten-row table; AI adds two rows and Help three, all without chords.
// The shortcuts are NOT system-wide hotkeys: `main.ts` installs this table as an application menu and
// hides the menu bar until Alt asks for it. This file pins the table itself (labels, chords, actions,
// unique/parseable accelerators), the one-click-one-dispatch contract of `buildAppMenu`, the window
// zoom stepping (and the deliberate difference from the embedded views' policy wasm clamp), and the
// source fact that no `globalShortcut` is registered anywhere in `src/`.
//
// It reads the compiled `.js` twins (`npm test` runs `build:js` first); `app-menu.ts` imports Electron
// types only, so no Electron runtime is needed here.
import test from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { readdirSync, readFileSync } from "node:fs";

const require = createRequire(import.meta.url);
const { sections, rows, buildAppMenu, steppedZoom, ZOOM_MIN, ZOOM_MAX, ZOOM_STEP } = require("../src/app-menu.js");
const ROOT = new URL("../", import.meta.url);
const read = (p) => readFileSync(new URL(p, ROOT), "utf8");

// The desktop's Session/Window rows, verbatim: ids, labels, chords, actions.
const SHORTCUT_ROWS = [
  { id: "new-pty", label: "New Terminal", accelerator: "CmdOrCtrl+Shift+T", action: "new-pty" },
  { id: "new-ssh", label: "New SSH Connection\u2026", accelerator: "CmdOrCtrl+Shift+S", action: "new-ssh" },
  { id: "new-serial", label: "New Serial Connection\u2026", accelerator: "CmdOrCtrl+Shift+P", action: "new-serial" },
  { id: "new-browser", label: "New Browser Session\u2026", accelerator: "CmdOrCtrl+Shift+B", action: "new-browser" },
  { id: "close-window", label: "Close Window", accelerator: "Ctrl+W", action: "close-window" },
  { id: "reload", label: "Reload Window", accelerator: "Ctrl+R", action: "reload" },
  { id: "zoom-in", label: "Zoom In", accelerator: "CmdOrCtrl+=", action: "zoom-in" },
  { id: "zoom-out", label: "Zoom Out", accelerator: "CmdOrCtrl+-", action: "zoom-out" },
  { id: "zoom-reset", label: "Reset Zoom to 100%", accelerator: "CmdOrCtrl+0", action: "zoom-reset" },
  { id: "toggle-devtools", label: "Open Developer Tools", accelerator: "CmdOrCtrl+Shift+I", action: "toggle-devtools" },
];

// Help now owns About/version, diagnostics and the data folder (moved out of the tray).
const HELP_ROWS = [
  { id: "about", label: "About Summrise", action: "about" },
  { id: "diagnostics", label: "Copy Shell Diagnostics", action: "diagnostics" },
  { id: "logs", label: "Open Desktop Data Folder", action: "logs" },
];

// The break-glass AI rows (hardening A1): deliberate clicks, no accelerator.
const AI_ROWS = [
  { id: "stop-ai", label: "Stop AI Work", action: "stop-ai" },
  { id: "resume-ai", label: "Resume AI Work", action: "resume-ai" },
];

const MENU_ROWS = [...SHORTCUT_ROWS, ...AI_ROWS, ...HELP_ROWS];

test("the menu table is Session, Window, AI and Help: ten shortcut rows plus two AI rows and About/diagnostics/data folder", () => {
  assert.deepEqual(sections(), [
    { label: "Session", rows: SHORTCUT_ROWS.slice(0, 4) },
    { label: "Window", rows: SHORTCUT_ROWS.slice(4) },
    { label: "AI", rows: AI_ROWS },
    { label: "Help", rows: HELP_ROWS },
  ], "four sections: four Session rows, six Window rows, two AI rows and three Help rows, in display order");
  assert.deepEqual(rows(), MENU_ROWS, "the flattened table is the fifteen rows exactly");
  assert.equal(rows().length, 15);
});

test("every chord parses and no two rows share one; AI and Help rows carry no chord", () => {
  // Electron accelerator grammar as the table uses it: a modifier prefix plus one key; Shift/Alt may
  // stack. `CmdOrCtrl` and `Ctrl` are both legal prefixes (the Rust table uses Ctrl+W / Ctrl+R for the
  // two window-key rows).
  const chord = /^(CmdOrCtrl|Ctrl)(\+(Shift|Alt|CmdOrCtrl|Ctrl))*\+[A-Za-z0-9=\-]$/;
  for (const row of rows()) {
    if (row.accelerator === undefined) {
      assert.equal(
        [...AI_ROWS, ...HELP_ROWS].some((plain) => plain.id === row.id),
        true,
        `${row.id} is the only kind of row without a chord`,
      );
      continue;
    }
    assert.match(row.accelerator, chord, `${row.id} carries a parseable accelerator: ${row.accelerator}`);
  }
  const chords = rows().map((row) => row.accelerator).filter(Boolean);
  assert.equal(chords.length, 10, "the ten shortcut rows carry the ten chords");
  assert.equal(new Set(chords).size, chords.length, `no two rows may share a chord: ${chords.join(", ")}`);
});

test("the AI section is Stop AI Work then Resume AI Work, with no accelerator", () => {
  const ai = sections().find((section) => section.label === "AI");
  assert.ok(ai, "the application menu carries an AI section");
  assert.deepEqual(ai.rows.map((row) => ({ id: row.id, label: row.label, action: row.action })), AI_ROWS);
  assert.equal(ai.rows.some((row) => row.accelerator !== undefined), false, "stop/resume are deliberate clicks, not chords");
  assert.equal(rows().some((row) => row.id === "stop-ai" && row.accelerator !== undefined), false);
  assert.equal(rows().some((row) => row.id === "resume-ai" && row.accelerator !== undefined), false);
});

test("each row's click dispatches its own action exactly once", () => {
  for (const section of sections()) {
    for (const row of section.rows) {
      const dispatched = [];
      const template = buildAppMenu((action) => dispatched.push(action));
      assert.deepEqual(template.map((s) => s.label), ["Session", "Window", "AI", "Help"], "the template installs the four sections, no Electron default menu");
      const submenu = template.find((s) => s.label === section.label).submenu;
      const item = submenu.find((candidate) => candidate.label === row.label);
      assert.ok(item, `${row.label} is a row of the ${section.label} submenu`);
      assert.equal(item.id, row.id);
      if (row.accelerator === undefined) {
        assert.equal("accelerator" in item, false, `${row.label} carries no accelerator key`);
      } else {
        assert.equal(item.accelerator, row.accelerator);
      }
      item.click();
      assert.deepEqual(dispatched, [row.action], `${row.label} dispatches ${row.action} exactly once`);
    }
  }
  // One full pass: all fifteen rows dispatch their own action, in table order, once each.
  const all = [];
  for (const section of buildAppMenu((action) => all.push(action))) {
    for (const item of section.submenu) item.click();
  }
  assert.deepEqual(all, MENU_ROWS.map((row) => row.action));
});

test("stepped zoom is the desktop's: ten-percent steps clamped to 0.5–2.0", () => {
  assert.equal(ZOOM_MIN, 0.5);
  assert.equal(ZOOM_MAX, 2.0);
  assert.equal(ZOOM_STEP, 0.1);
  assert.equal(steppedZoom(1.0, 0.1), 1.1, "100% + one step is 110%");
  assert.equal(steppedZoom(2.0, 0.1), 2.0, "200% + one step stays at the 200% clamp");
  assert.equal(steppedZoom(0.5, -0.1), 0.5, "50% - one step stays at the 50% clamp");
  assert.equal(steppedZoom(0.55, 0.1), 0.7, "rounding is ((current + delta) * 10).round() / 10: 0.65 rounds up to 0.7");
  assert.equal(steppedZoom(1.1, 0.1), 1.2, "floating point 1.1 + 0.1 is rounded to the whole tenth");
  assert.equal(steppedZoom(2.0, -0.1), 1.9);
  assert.equal(steppedZoom(1.0, -10), ZOOM_MIN, "a large negative step clamps to the floor");
  assert.equal(steppedZoom(1.0, 10), ZOOM_MAX, "a large positive step clamps to the ceiling");
});

test("the window zoom clamp is NOT the embedded view's: the policy wasm answers 3.0 where the window answers 2.0", () => {
  const policy = require("../src/summrise_shell_policy.js");
  assert.equal(policy.zoomFactor(9), 3, "the embedded views' policy wasm clamps at 3.0");
  assert.equal(steppedZoom(2.0, 0.1), 2.0, "the window menu clamps at 2.0 — do not unify the two ranges");
  assert.equal(ZOOM_MAX, 2.0);
  assert.notEqual(policy.zoomFactor(9), ZOOM_MAX, "the two zoom ceilings are deliberately different");
});

test("no global shortcut is registered and the application menu replaces the null menu", () => {
  const sourceFiles = readdirSync(new URL("src/", ROOT), { withFileTypes: true })
    .filter((entry) => entry.isFile() && /\.(ts|js)$/.test(entry.name))
    .map((entry) => entry.name);
  for (const name of sourceFiles) {
    assert.doesNotMatch(read(`src/${name}`), /globalShortcut/, `${name} must not register a system-wide hotkey (globalShortcut)`);
  }
  const main = read("src/main.ts");
  assert.match(main, /Menu\.setApplicationMenu\(Menu\.buildFromTemplate\(buildAppMenu\(dispatchMenu\)\)\)/,
    "the table is installed as the application menu");
  assert.doesNotMatch(main, /Menu\.setApplicationMenu\(null\)/, "the no-application-menu decision is gone");
  assert.equal((main.match(/Menu\.setApplicationMenu\(/g) || []).length, 1, "the application menu is installed once");
  assert.match(main, /import \{ buildAppMenu, steppedZoom, ZOOM_STEP/, "the table is imported from app-menu.ts, not copied");
});
