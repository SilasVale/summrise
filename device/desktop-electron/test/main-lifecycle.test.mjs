import test from "node:test";
import assert from "node:assert/strict";
import { fork, spawn } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
const facade = new URL("./fixtures/main-process.mjs", import.meta.url);
async function start(t, config = {}) {
  const root = await mkdtemp(join(tmpdir(), "summrise-main-"));
  // `SUMMRISE_WINDOW_STATE` is pinned per test: an ambient `=0` must not silently turn the
  // window-state tests into kill-switch tests, while `config.env` can still set it explicitly.
  const child = fork(facade, [], { env: { ...process.env, SUMMRISE_WINDOW_STATE: "", ...(config.env || {}), MAIN_FIXTURE: JSON.stringify(config), MAIN_PRIVATE_ROOT: root }, silent: true });
  const events = []; let errors = ""; let output = "";
  child.on("message", event => events.push(event));
  child.stderr.on("data", bytes => { errors += bytes; });
  // The CLI checks answer on stdout (the Rust shell's lines, and --self-check's JSON document), so
  // the helper keeps it; `closed` resolves after stdio is flushed, which is when it is complete.
  child.stdout.on("data", bytes => { output += bytes; });
  const closed = new Promise(resolve => child.once("close", resolve));
  const send = (action, extra = {}) => child.send({ action, ...extra });
  const until = async predicate => {
    // 20 s, not 6: the suite runs many forked children at once and this machine's load is often
    // above 30, where a cold child can take seconds to reach its first event. A longer deadline
    // changes no assertion, only how long a genuinely stuck child is waited for.
    const end = Date.now() + 20000;
    while (!predicate(events)) { assert.ok(Date.now() < end, `main event deadline: ${JSON.stringify(events)}\n${errors}`); await delay(15); }
  };
  t.after(async () => {
    for (const e of events.filter(e => e.kind === "helper" && e.pid)) { try { process.kill(e.pid, "SIGKILL"); } catch {} }
    child.kill("SIGKILL"); await rm(root, { recursive: true, force: true });
  });
  await until(es => es.some(e => e.kind === "loaded") || child.exitCode !== null);
  assert.equal(child.exitCode, null, errors);
  // Console lines (the `[summrise] …` notes) arrive on the same stdout as the CLI check answers; the
  // shortcut-ignore paths are asserted on them, so wait for a pattern rather than sleeping.
  const untilOutput = async (re) => {
    const end = Date.now() + 20000;
    while (!re.test(output)) {
      assert.ok(Date.now() < end, `main stdout deadline: ${JSON.stringify(output)}\n${errors}`);
      await delay(15);
    }
  };
  return { events, child, send, until, untilOutput, output: () => output, closed, root };
}
const ui = events => events.filter(e => ["window", "tray", "fallback", "show", "dialog", "listen"].includes(e.kind));

test("early_navigation_waits_for_admission", async t => {
  const f = await start(t, { delay: 400 });
  f.send("ready");
  for (const argv of [["--browser"], ["--harness"], ["--fallback"], []]) f.send("second", { argv });
  await delay(180);
  assert.deepEqual(ui(f.events), [], "nothing may bypass native admission");
  await f.until(es => es.some(e => e.kind === "tray"));
  f.send("paint");
  await f.until(es => es.some(e => e.kind === "fallback") && es.some(e => e.kind === "focus"));
  const navigation = f.events.filter(e => (e.kind === "file" && ["browser", "harness"].includes(e.options?.query?.tab)) || e.kind === "fallback" || e.kind === "focus");
  assert.deepEqual(navigation.filter(e => e.kind === "file").slice(-2).map(e => e.options.query.tab), ["browser", "harness"]);
  assert.equal(f.events.filter(e => e.kind === "window").length, 2, "one main and one host");
  assert.equal(f.events.find(e => e.kind === "fallback").argv[0], "--panel");
  f.send("close"); await f.until(es => es.some(e => e.kind === "hide"));
  assert.ok(!f.events.some(e => e.kind === "helper-exit"), "close/hide retains helper");
  f.send("quit"); await f.until(es => es.some(e => e.kind === "allowed-exit"));
});

test("quit_cancels_pending_ready_and_resumes_once", async t => {
  for (const mode of ["ready", "exit-77"]) {
    const f = await start(t, { mode, delay: 350 });
    f.send("ready"); await f.until(es => es.some(e => e.kind === "helper"));
    f.send("second", { argv: ["--browser"] });
    f.send("quit"); f.send("quit"); f.send("paint"); f.send("late-ipc"); f.send("late-http");
    await f.until(es => es.some(e => e.kind === "allowed-exit"));
    assert.deepEqual(ui(f.events), []);
    assert.equal(f.events.filter(e => e.kind === "quit" && e.prevented).length, 2);
    assert.equal(f.events.filter(e => e.kind === "allowed-exit").length, 1);
    assert.ok(f.events.some(e => e.kind === "helper-exit"));
    assert.equal(f.events.find(e => e.kind === "late-http")?.status, 503);
  }
  const before = await start(t);
  before.send("quit"); before.send("ready");
  await before.until(es => es.some(e => e.kind === "allowed-exit"));
  assert.equal(before.events.some(e => e.kind === "helper"), false);
  assert.deepEqual(ui(before.events), []);
});

test("early_host_requests_then_conflict_cancel_all_ui", async t => {
  const f = await start(t, { mode: "exit-73", delay: 200 });
  f.send("ready");
  for (const argv of [["--browser"], ["--harness"], []]) f.send("second", { argv });
  await f.until(es => es.some(e => e.kind === "allowed-exit"));
  assert.deepEqual(ui(f.events), []);
  assert.match(f.events.find(e => e.kind === "diagnostic").text, /owner|already|another/i);
});

test("windows_missing_helper_never_competes_with_a_legacy_owner", async t => {
  const sentinel = spawn(process.execPath, ["-e", "setInterval(()=>{}, 1000)"]);
  t.after(() => sentinel.kill());
  for (const mode of ["missing", "exit-77"]) {
    const f = await start(t, { mode, delay: 150 });
    for (const argv of [["--browser"], ["--harness"], []]) f.send("second", { argv });
    f.send("ready");
    await f.until(es => es.some(e => e.kind === "allowed-exit"));
    assert.deepEqual(ui(f.events), []);
    assert.match(f.events.find(e => e.kind === "diagnostic").text, /repair.*summrise-helper\.exe|summrise-helper\.exe.*repair/is);
    assert.equal(sentinel.exitCode, null);
  }
  const explicit = await start(t, { mode: "missing", argv: ["--fallback"] });
  explicit.send("second", { argv: ["--fallback"] }); explicit.send("ready");
  await explicit.until(es => es.some(e => e.kind === "allowed-exit"));
  assert.equal(explicit.events.filter(e => e.kind === "fallback").length, 2);
  assert.equal(explicit.events.some(e => e.kind === "window" || e.kind === "tray"), false);
  const nonWindows = await start(t, { platform: "linux", argv: ["--fallback"] });
  nonWindows.send("ready"); await nonWindows.until(es => es.some(e => e.kind === "tray"));
  assert.equal(nonWindows.events.some(e => e.kind === "helper"), false);
  await nonWindows.until(es => es.some(e => e.kind === "fallback"));
  assert.ok(nonWindows.events.some(e => e.kind === "fallback"));
  nonWindows.send("quit");
});

test("losing_lock_allocates_no_helper_and_initial_start_shows_the_window", async t => {
  const f = await start(t, { loseLock: true });
  await f.until(es => es.some(e => e.kind === "allowed-exit"));
  assert.equal(f.events.some(e => e.kind === "helper"), false);
  const winner = await start(t);
  winner.send("ready"); await winner.until(es => es.some(e => e.kind === "tray"));
  winner.send("paint"); await delay(60);
  assert.equal(winner.events.some(e => e.kind === "show"), true, "route-A decision: the window shows at launch (SUMMRISE_START_VISIBLE=0 opts back to tray-first)");
  winner.send("quit"); await winner.until(es => es.some(e => e.kind === "allowed-exit"));
});

// Mutations caught: IPC or HTTP reopening views/browser windows while before-quit waits on a child.
test("running_quit_rejects_late_view_and_browser_requests", async t => {
  const f = await start(t, { mode: "ignore-eof" });
  f.send("ready"); await f.until(es => es.some(e => e.kind === "tray"));
  await f.until(es => es.some(e => e.kind === "tray-menu"));
  const before = f.events.length;
  f.send("quit"); f.send("late-tray"); f.send("late-ipc"); f.send("late-http"); f.send("paint");
  f.send("second", { argv: ["--fallback"] });
  await f.until(es => es.some(e => e.kind === "allowed-exit"));
  const late = f.events.slice(before);
  assert.equal(late.find(e => e.kind === "late-http")?.status, 503);
  assert.deepEqual(late.filter(e => ["window", "view", "show", "fallback", "dialog", "tray"].includes(e.kind)), []);
  assert.equal(late.filter(e => e.kind === "allowed-exit").length, 1);
});

/** The exit code the fixture recorded through app.exit, after the child really ended (so stdout
 *  was flushed before the assertions read it). */
async function exitOf(f) {
  await f.until(es => es.some(e => e.kind === "exit"));
  await f.closed;
  return f.events.find(e => e.kind === "exit").code;
}

// THE INSTALLER SMOKE, PARITY WITH THE RUST SHELL: session 0 is a named refusal with exit 2, an
// interactive session gets a real window on the default page, and the exit code is the answer.
test("check_window_refuses_session_0_by_name_and_builds_no_surface", async t => {
  const f = await start(t, { argv: ["--check-window"], sessionName: "Services" });
  assert.equal(await exitOf(f), 2);
  assert.match(f.output(), /check-window: this is session 0, which has no interactive desktop/);
  assert.equal(f.events.some(e => ["window", "tray", "helper", "listen"].includes(e.kind)), false);
});

test("check_window_builds_the_default_page_and_pins_the_tripwire", async t => {
  const f = await start(t, { argv: ["--check-window"], sessionName: "Console" });
  f.send("ready");
  assert.equal(await exitOf(f), 0);
  const out = f.output();
  assert.match(out, /check-window: opening http:\/\/127\.0\.0\.1:18080\//);
  assert.match(out, /check-window: window and view built for http:\/\/127\.0\.0\.1:18080\//);
  assert.equal(f.events.some(e => e.kind === "load" && e.url === "http://127.0.0.1:18080/"), true, "the window loaded the default page");
  assert.equal(f.events.some(e => ["tray", "helper", "listen"].includes(e.kind)), false, "a check owns no surface");
});

test("check_window_exits_1_when_the_window_or_the_page_fails", async t => {
  const noWindow = await start(t, { argv: ["--check-window"], sessionName: "Console", windowThrows: true });
  noWindow.send("ready");
  assert.equal(await exitOf(noWindow), 1);
  assert.match(noWindow.output(), /check-window: the window could not be built/);

  const noLoad = await start(t, { argv: ["--check-window"], sessionName: "Console", loadFails: true });
  noLoad.send("ready");
  assert.equal(await exitOf(noLoad), 1);
  assert.match(noLoad.output(), /check-window: the page did not load/);
  assert.match(noLoad.output(), /check-window: page-loaded: no document loaded/);
});

// THE NO-WINDOW CHECK: one machine-readable document on stdout, and no window, tray, helper or
// 9444 listener ever created.
test("self_check_prints_one_document_without_building_any_surface", async t => {
  const f = await start(t, { argv: ["--self-check"] });
  assert.equal(await exitOf(f), 0);
  const out = f.output();
  const doc = JSON.parse(out.slice(out.indexOf("{")));
  assert.equal(doc.check, "self-check");
  assert.equal(doc.schema, 1);
  assert.equal(doc.ok, true);
  assert.equal(doc.exit_code, 0);
  for (const name of ["default-page", "tripwire-admits-default-page", "tripwire-rejects-foreign-page",
    "tripwire-rejects-lookalike-host", "tripwire-rejects-userinfo", "agent-port", "dsh-port",
    "shell-policy", "url-policy"]) {
    assert.equal(doc.checks.find(c => c.name === name)?.ok, true, name);
  }
  assert.equal(f.events.some(e => ["window", "tray", "helper", "listen"].includes(e.kind)), false);
});

// ── WINDOW STATE (G9) ────────────────────────────────────────────────────────────────────────────
// The state file is `<root>/Summrise/desktop-window.json` because the fixture points LOCALAPPDATA at
// MAIN_PRIVATE_ROOT. These tests fork the real `main.js`, so they pin the wiring the pure-module
// suite cannot: restore at BrowserWindow construction, save on close, flush on quit, and the field
// kill switch.
const statePath = root => join(root, "Summrise", "desktop-window.json");
const seedState = (root, keys) => {
  mkdirSync(join(root, "Summrise"), { recursive: true });
  writeFileSync(statePath(root), JSON.stringify({ version: 1, ...keys }), "utf8");
};
const savedState = root => JSON.parse(readFileSync(statePath(root), "utf8"));
const windowOptions = (f, title) => f.events.find(e => e.kind === "window" && e.options?.title === title);

test("a_saved_window_state_is_restored_at_creation", async t => {
  const f = await start(t);
  seedState(f.root, { main: { x: 40, y: 30, width: 1000, height: 700, maximized: false, fullscreen: false, zoomFactor: 1.1 } });
  f.send("ready");
  await f.until(es => es.some(e => e.kind === "tray"));
  const main = windowOptions(f, "Summrise");
  assert.ok(main, "the main window is created");
  assert.equal(main.options.x, 40, "the remembered x is restored as DIP");
  assert.equal(main.options.y, 30);
  assert.equal(main.options.width, 1000);
  assert.equal(main.options.height, 700);
  assert.equal(main.options.minWidth, 800, "the minimum size is set because the restored size is above it");
  assert.equal(main.options.minHeight, 600);
  f.send("finish-load");
  await f.until(es => es.some(e => e.kind === "set-zoom-factor" && e.id === main.id));
  assert.equal(f.events.find(e => e.kind === "set-zoom-factor" && e.id === main.id).factor, 1.1,
    "the remembered zoom factor is applied on the first did-finish-load");
});

test("the_host_window_restores_its_own_record", async t => {
  const f = await start(t);
  seedState(f.root, {
    main: { x: 40, y: 30, width: 1000, height: 700, maximized: false, fullscreen: false, zoomFactor: 1 },
    host: { x: 120, y: 80, width: 900, height: 650, maximized: false, fullscreen: false, zoomFactor: 1 },
  });
  f.send("ready");
  await f.until(es => es.some(e => e.kind === "tray"));
  f.send("second", { argv: ["--browser"] });
  f.send("paint");
  await f.until(es => es.some(e => e.kind === "show"));
  const host = windowOptions(f, "Summrise Browser");
  const main = windowOptions(f, "Summrise");
  assert.ok(host && main, "both the host and the main window are created");
  assert.equal(host.options.x, 120, "the host window restores the host record");
  assert.equal(host.options.y, 80);
  assert.equal(host.options.width, 900);
  assert.equal(host.options.height, 650);
  assert.notDeepEqual(
    [host.options.x, host.options.y, host.options.width, host.options.height],
    [main.options.x, main.options.y, main.options.width, main.options.height],
    "the host window never borrows the main window's record (and vice versa)",
  );
  assert.equal(f.events.filter(e => e.kind === "window").length, 2, "opening the host reuses the window created at boot");
});

test("a_maximized_window_restores_maximized_before_showing", async t => {
  const f = await start(t);
  seedState(f.root, { main: { x: 40, y: 30, width: 1000, height: 700, maximized: true, fullscreen: false, zoomFactor: 1 } });
  f.send("ready");
  await f.until(es => es.some(e => e.kind === "tray"));
  const main = windowOptions(f, "Summrise");
  assert.ok(main, "the main window is created");
  f.send("paint");
  await f.until(es => es.some(e => e.kind === "show" && e.id === main.id));
  const maximizeAt = f.events.findIndex(e => e.kind === "maximize" && e.id === main.id);
  const showAt = f.events.findIndex(e => e.kind === "show" && e.id === main.id);
  assert.ok(maximizeAt > -1, "the remembered maximized state is applied");
  assert.ok(showAt > -1, "the main window still shows on its first paint");
  assert.ok(maximizeAt < showAt, "maximize happens before show, so the window never flashes at its normal size");
  // Sibling rule: fullscreen wins over maximized and is applied on first paint. A file carrying both
  // flags must not maximize the window; it enters fullscreen from the ready-to-show tick.
  const g = await start(t);
  seedState(g.root, { main: { x: 40, y: 30, width: 1000, height: 700, maximized: true, fullscreen: true, zoomFactor: 1 } });
  g.send("ready");
  await g.until(es => es.some(e => e.kind === "tray"));
  const fullMain = windowOptions(g, "Summrise");
  assert.ok(fullMain, "the main window is created for the fullscreen record");
  g.send("paint");
  await g.until(es => es.some(e => e.kind === "show" && e.id === fullMain.id));
  assert.equal(g.events.some(e => e.kind === "maximize" && e.id === fullMain.id), false,
    "fullscreen wins over maximized: the window is not maximized first");
  const fullAt = g.events.findIndex(e => e.kind === "set-fullscreen" && e.id === fullMain.id && e.flag === true);
  const fullShowAt = g.events.findIndex(e => e.kind === "show" && e.id === fullMain.id);
  assert.ok(fullAt > -1, "the remembered fullscreen state is applied");
  assert.ok(fullAt < fullShowAt, "fullscreen is set in ready-to-show before the window is shown");
});

test("closing_a_window_saves_its_geometry", async t => {
  const f = await start(t, { normalBounds: { x: 111, y: 222, width: 1010, height: 710 } });
  f.send("ready");
  await f.until(es => es.some(e => e.kind === "tray"));
  // Wait for the main window's first device-page load so the flush records a known origin's zoom
  // (the per-origin map keys on the URL that is loaded when the window closes).
  const main = windowOptions(f, "Summrise");
  await f.until(es => es.some(e => e.kind === "load" && e.id === main.id && e.url === "http://127.0.0.1:18080/"));
  f.send("close");
  await f.until(es => es.filter(e => e.kind === "hide").length >= 2);
  const saved = savedState(f.root);
  assert.deepEqual(saved.main, {
    x: 111, y: 222, width: 1010, height: 710,
    maximized: false, fullscreen: false, zoomFactor: 1,
    zoomByOrigin: { "http://127.0.0.1:18080": 1 },
  }, "closing the main window writes its normal bounds, state and the current origin's zoom to the state file");
});

test("quit_flushes_state_for_hidden_windows", async t => {
  const f = await start(t);
  f.send("ready");
  await f.until(es => es.some(e => e.kind === "tray"));
  f.send("second", { argv: ["--browser"] });
  f.send("paint");
  await f.until(es => es.some(e => e.kind === "show"));
  f.send("close");
  await f.until(es => es.filter(e => e.kind === "hide").length >= 2);
  assert.equal(existsSync(statePath(f.root)), true, "close already writes while the windows hide");
  // Delete the close-written file so the quit path itself has to flush both hidden windows.
  rmSync(statePath(f.root), { force: true });
  f.send("quit");
  await f.until(es => es.some(e => e.kind === "allowed-exit"));
  const saved = savedState(f.root);
  assert.equal(saved.version, 1);
  assert.ok(saved.main, "quit flushes the hidden main window's geometry");
  assert.ok(saved.host, "quit flushes the hidden host window's geometry");
});

test("the_window_state_kill_switch_writes_nothing", async t => {
  // Scenario A: no state file at all — ready, close and quit must not create one.
  const f = await start(t, { env: { SUMMRISE_WINDOW_STATE: "0" } });
  f.send("ready");
  await f.until(es => es.some(e => e.kind === "tray"));
  f.send("close");
  await f.until(es => es.filter(e => e.kind === "hide").length >= 2);
  f.send("quit");
  await f.until(es => es.some(e => e.kind === "allowed-exit"));
  assert.equal(existsSync(statePath(f.root)), false, "SUMMRISE_WINDOW_STATE=0 writes no state file");
  // Scenario B: a good record is already on disk — the kill switch neither restores nor overwrites it.
  const g = await start(t, { env: { SUMMRISE_WINDOW_STATE: "0" } });
  seedState(g.root, { main: {
    x: 40, y: 30, width: 1000, height: 700, maximized: false, fullscreen: false, zoomFactor: 1.1,
    zoomByOrigin: { "http://127.0.0.1:18080": 1.5 },
  } });
  const before = readFileSync(statePath(g.root), "utf8");
  g.send("ready");
  await g.until(es => es.some(e => e.kind === "tray"));
  const main = windowOptions(g, "Summrise");
  assert.ok(main);
  assert.notEqual(main.options.x, 40, "with the kill switch set the saved position is not restored");
  assert.equal(main.options.width, 1200);
  assert.equal(main.options.height, 800);
  // The saved per-origin zoom is not restored either: the default 100% is applied on load, never 1.5.
  g.send("finish-load", { url: "http://127.0.0.1:18080/" });
  await g.until(es => es.some(e => e.kind === "set-zoom-factor" && e.id === main.id && e.factor === 1));
  assert.equal(g.events.some(e => e.kind === "set-zoom-factor" && e.id === main.id && e.factor === 1.5), false,
    "with the kill switch set no saved zoom-by-origin entry is applied");
  g.send("close");
  await g.until(es => es.filter(e => e.kind === "hide").length >= 2);
  g.send("quit");
  await g.until(es => es.some(e => e.kind === "allowed-exit"));
  assert.equal(readFileSync(statePath(g.root), "utf8"), before, "with the kill switch set the state file is left byte-for-byte untouched");
});

// ── THE SHORTCUT MENU AND SESSION DEEP LINKS (G8-A + G8-B) ──────────────────────────────────────
// The application menu is the Rust shell's ten-row table. Accelerators are application-level (not
// `globalShortcut`), so these tests click the installed template's rows in the forked main process and
// assert what each one dispatches. Session rows deliver the Rust shell's fragments to the MAIN window
// (no console window); `close-window` hides the focused shell window and never quits; a focused
// browser-session window is never a shortcut target at all.
test("the shortcut menu is installed once and every row reaches its dispatch", async t => {
  const f = await start(t);
  f.send("ready");
  await f.until(es => es.some(e => e.kind === "tray"));
  const installed = f.events.filter(e => e.kind === "application-menu");
  assert.equal(installed.length, 1, "the application menu is installed exactly once");
  const template = installed[0].template;
  assert.deepEqual(template.map(section => section.label), ["Session", "Window"], "the installed menu is the two-section shortcut table");
  assert.equal(template.reduce((n, section) => n + section.submenu.length, 0), 10, "all ten rows are installed");
  const main = windowOptions(f, "Summrise");
  assert.ok(main, "the main window is created");
  await f.until(es => es.some(e => e.kind === "load" && e.id === main.id && e.url === "http://127.0.0.1:18080/"));

  // The Session rows reach the main window's page as the Rust shell's fragments (G8-B).
  for (const [id, fragment] of [
    ["new-pty", "#device/terminal/new=local"],
    ["new-ssh", "#device/terminal/new=ssh"],
    ["new-serial", "#device/terminal/new=serial"],
  ]) {
    f.send("menu-click", { id });
    await f.until(es => es.some(e => e.kind === "hash" && e.id === main.id && e.script === "window.location.hash = " + JSON.stringify(fragment) + ";"));
  }
  // New Browser Session tries the 9444 browser-open door first: a controlled browser window, no hash.
  f.send("menu-click", { id: "new-browser" });
  await f.until(es => es.some(e => e.kind === "window" && String(e.options?.title || "").startsWith("Summrise Browser — ")));
  assert.equal(f.events.some(e => e.kind === "hash" && e.script.includes("browser/open")), false,
    "the browser-session door handled New Browser Session; the main page got no browser fragment");
  await f.untilOutput(/session link: #device\/terminal\/new=ssh -> main-page/);

  // The Window rows dispatch their window actions on the focused (or default main) shell window.
  f.send("menu-click", { id: "reload" });
  await f.until(es => es.some(e => e.kind === "reload" && e.id === main.id));
  f.send("menu-click", { id: "zoom-in" });
  await f.until(es => es.some(e => e.kind === "set-zoom-factor" && e.id === main.id && e.factor === 1.1));
  f.send("menu-click", { id: "zoom-out" });
  await f.until(es => es.some(e => e.kind === "set-zoom-factor" && e.id === main.id && e.factor === 1));
  f.send("menu-click", { id: "zoom-in" });
  await f.until(es => es.filter(e => e.kind === "set-zoom-factor" && e.id === main.id && e.factor === 1.1).length >= 2);
  f.send("menu-click", { id: "zoom-reset" });
  await f.until(es => es.filter(e => e.kind === "set-zoom-factor" && e.id === main.id && e.factor === 1).length >= 2);
  f.send("menu-click", { id: "toggle-devtools" });
  await f.until(es => es.some(e => e.kind === "devtools" && e.id === main.id));
  f.send("menu-click", { id: "close-window" });
  await f.until(es => es.some(e => e.kind === "hide" && e.id === main.id));
  assert.equal(f.events.some(e => e.kind === "quit"), false, "close-window on the main window hides it and never quits");
  f.send("quit");
  await f.until(es => es.some(e => e.kind === "allowed-exit"));
});

test("close-window hides the focused shell window and never quits", async t => {
  const f = await start(t);
  f.send("ready");
  await f.until(es => es.some(e => e.kind === "tray"));
  const main = windowOptions(f, "Summrise");
  const host = windowOptions(f, "Summrise Browser");
  assert.ok(main && host, "both shell windows exist");
  // The host is focused: the shortcut hides the host and leaves the main window alone.
  f.send("focus-window", { title: "Summrise Browser" });
  await f.until(es => es.some(e => e.kind === "focus" && e.id === host.id));
  f.send("menu-click", { id: "close-window" });
  await f.until(es => es.some(e => e.kind === "hide" && e.id === host.id));
  assert.equal(f.events.some(e => e.kind === "hide" && e.id === main.id), false, "the unfocused main window is untouched");
  // The main window is focused now: the shortcut hides only the main window; the app never quits.
  f.send("focus-window", { title: "Summrise" });
  await f.until(es => es.some(e => e.kind === "focus" && e.id === main.id && es.filter(f2 => f2.kind === "focus" && f2.id === main.id).length >= 1));
  f.send("menu-click", { id: "close-window" });
  await f.until(es => es.some(e => e.kind === "hide" && e.id === main.id));
  assert.equal(f.events.some(e => e.kind === "quit"), false, "a window shortcut never quits the app");
  assert.equal(f.events.filter(e => e.kind === "window").length, 2, "both shell windows still exist (hidden to the tray)");
  f.send("quit");
  await f.until(es => es.some(e => e.kind === "allowed-exit"));
});

test("a focused browser session is not a shortcut target", async t => {
  const f = await start(t);
  f.send("ready");
  await f.until(es => es.some(e => e.kind === "tray"));
  // Open a real browser-session window through the 9444 control handler, then give it focus.
  f.send("http", { url: "/api/browser-session/open", method: "POST" });
  await f.until(es => es.some(e => e.kind === "window" && String(e.options?.title || "").startsWith("Summrise Browser — ")));
  const session = f.events.find(e => e.kind === "window" && String(e.options?.title || "").startsWith("Summrise Browser — "));
  f.send("focus-window", { prefix: "Summrise Browser — " });
  await f.until(es => es.some(e => e.kind === "focus" && e.id === session.id));
  const before = f.events.length;
  for (const id of ["close-window", "reload", "zoom-in", "toggle-devtools", "new-ssh"]) f.send("menu-click", { id });
  await f.until(es => es.filter(e => e.kind === "menu-clicked").length >= 5);
  await f.untilOutput(/shortcut ignored: focused window is a browser session/);
  const after = f.events.slice(before);
  for (const kind of ["hide", "reload", "set-zoom-factor", "devtools", "hash", "destroy"]) {
    assert.equal(after.some(e => e.kind === kind), false, `a shortcut fired on a focused browser session must not emit ${kind}`);
  }
  assert.equal(f.events.filter(e => e.kind === "window").length, 3, "the browser session window is still there (main + host + session)");
  f.send("quit");
  await f.until(es => es.some(e => e.kind === "allowed-exit"));
});

// G8-B: the four Session rows deliver the Rust shell's fragments to the main window. On an admitted
// device page the fragment is a JSON-literal hash script; on the offline page the entry URL with the
// fragment is loaded instead. There is no console window anywhere (the count stays main + host).
test("a session row sets the fragment on the device page and loads it when the offline page is showing", async t => {
  // Scenario A: an admitted device page receives the fragment as a hash script (tray row).
  const f = await start(t);
  f.send("ready");
  await f.until(es => es.some(e => e.kind === "tray"));
  await f.until(es => es.some(e => e.kind === "tray-menu"));
  const main = windowOptions(f, "Summrise");
  await f.until(es => es.some(e => e.kind === "load" && e.id === main.id && e.url === "http://127.0.0.1:18080/"));
  f.send("tray-click", { label: "New SSH Connection…" });
  const sshScript = 'window.location.hash = "#device/terminal/new=ssh";';
  await f.until(es => es.some(e => e.kind === "hash" && e.id === main.id && e.script === sshScript));
  await f.untilOutput(/session link: #device\/terminal\/new=ssh -> main-page/);
  assert.equal(f.events.filter(e => e.kind === "window").length, 2, "no console window: the count stays main + host");
  f.send("quit");
  await f.until(es => es.some(e => e.kind === "allowed-exit"));

  // Scenario B: the offline file page is replaced by the entry URL plus the fragment (menu row).
  const g = await start(t, { offline: true });
  g.send("ready");
  await g.until(es => es.some(e => e.kind === "tray"));
  const offMain = windowOptions(g, "Summrise");
  await g.until(es => es.some(e => e.kind === "file" && e.id === offMain.id && /offline\.html$/.test(e.file)));
  g.send("menu-click", { id: "new-ssh" });
  await g.until(es => es.some(e => e.kind === "load" && e.id === offMain.id && e.url === "http://127.0.0.1:18080/#device/terminal/new=ssh"));
  await g.untilOutput(/session link: #device\/terminal\/new=ssh -> load/);
  assert.equal(g.events.some(e => e.kind === "hash"), false, "the offline file page gets no hash script; the entry URL + fragment is loaded instead");
  assert.equal(g.events.filter(e => e.kind === "window").length, 2, "no console window: main + host only");
  g.send("quit");
  await g.until(es => es.some(e => e.kind === "allowed-exit"));
});

test("new browser tries the 9444 door first and falls back to the fragment", async t => {
  // Scenario A: the browser-session door opens a controlled window; the main page gets no fragment.
  const f = await start(t);
  f.send("ready");
  await f.until(es => es.some(e => e.kind === "tray"));
  const main = windowOptions(f, "Summrise");
  await f.until(es => es.some(e => e.kind === "load" && e.id === main.id && e.url === "http://127.0.0.1:18080/"));
  f.send("menu-click", { id: "new-browser" });
  const session = await (async () => {
    await f.until(es => es.some(e => e.kind === "window" && String(e.options?.title || "").startsWith("Summrise Browser — ")));
    return f.events.find(e => e.kind === "window" && String(e.options?.title || "").startsWith("Summrise Browser — "));
  })();
  assert.equal(session.options.title, "Summrise Browser — about:blank", "browserOpen opened a controlled browser-session window on about:blank");
  assert.equal(f.events.some(e => e.kind === "hash" && e.script.includes("browser/open")), false, "the main page got no browser fragment on the happy path");
  await f.untilOutput(/session link: #device\/browser\/open=about%3Ablank -> browser-window/);
  f.send("quit");
  await f.until(es => es.some(e => e.kind === "allowed-exit"));

  // Scenario B: the door throws; the main-window fragment is delivered instead (tray row).
  const g = await start(t, { browserWindowThrows: true });
  g.send("ready");
  await g.until(es => es.some(e => e.kind === "tray"));
  await g.until(es => es.some(e => e.kind === "tray-menu"));
  const gMain = windowOptions(g, "Summrise");
  await g.until(es => es.some(e => e.kind === "load" && e.id === gMain.id && e.url === "http://127.0.0.1:18080/"));
  g.send("tray-click", { label: "New Browser Session…" });
  await g.until(es => es.some(e => e.kind === "hash" && e.id === gMain.id && e.script === 'window.location.hash = "#device/browser/open=about%3Ablank";'));
  await g.untilOutput(/session link: #device\/browser\/open=about%3Ablank -> main-page/);
  assert.equal(g.events.filter(e => e.kind === "window").length, 2, "the failed door left no window; main + host only");
  g.send("quit");
  await g.until(es => es.some(e => e.kind === "allowed-exit"));
});

test("a repeat session click delivers the fragment again and does not rewrite the hash itself", async t => {
  const f = await start(t);
  f.send("ready");
  await f.until(es => es.some(e => e.kind === "tray"));
  const main = windowOptions(f, "Summrise");
  await f.until(es => es.some(e => e.kind === "load" && e.id === main.id && e.url === "http://127.0.0.1:18080/"));
  const loadsBefore = f.events.filter(e => e.kind === "load" && e.id === main.id).length;
  const script = 'window.location.hash = "#device/terminal/new=local";';
  for (let click = 1; click <= 2; click++) {
    f.send("menu-click", { id: "new-pty" });
    await f.until(es => es.filter(e => e.kind === "hash" && e.id === main.id && e.script === script).length >= click);
  }
  assert.equal(
    f.events.filter(e => e.kind === "hash" && e.id === main.id && e.script === script).length,
    2,
    "a repeated click delivers the same fragment again — one-shot is the page's job, not the sender's",
  );
  assert.equal(
    f.events.filter(e => e.kind === "load" && e.id === main.id).length,
    loadsBefore,
    "delivery never navigates or rewrites the hash itself",
  );
  f.send("quit");
  await f.until(es => es.some(e => e.kind === "allowed-exit"));
});

// ── PER-ORIGIN ZOOM (G9 follow-up) ───────────────────────────────────────────────────────────────
// `desktop-window.json` keeps the legacy `zoomFactor` default and an additive `zoomByOrigin` map.
// The binder applies the loaded URL's entry (or the default) on every top-level load; a flush writes
// the current origin's factor and preserves the other origins; `--check-window` never touches state.
const mainZoomEvents = (f, id) => f.events.filter(e => e.kind === "set-zoom-factor" && e.id === id);

test("a_saved_zoom_applies_on_the_first_load", async t => {
  const f = await start(t);
  seedState(f.root, { main: { x: 40, y: 30, width: 1000, height: 700, maximized: false, fullscreen: false, zoomFactor: 1.25 } });
  f.send("ready");
  await f.until(es => es.some(e => e.kind === "tray"));
  const main = windowOptions(f, "Summrise");
  assert.ok(main, "the main window is created");
  assert.equal(mainZoomEvents(f, main.id).length, 0, "no zoom is applied at construction");
  f.send("finish-load", { url: "http://127.0.0.1:18080/" });
  await f.until(es => es.some(e => e.kind === "set-zoom-factor" && e.id === main.id && e.factor === 1.25));
  assert.deepEqual(mainZoomEvents(f, main.id).map(e => e.factor), [1.25],
    "the saved 1.25 (a legacy record, no origin map) is applied once on the first load");
  f.send("quit");
  await f.until(es => es.some(e => e.kind === "allowed-exit"));
});

test("a_switched_origin_applies_that_origins_saved_zoom_or_the_default", async t => {
  const f = await start(t);
  seedState(f.root, { main: {
    x: 40, y: 30, width: 1000, height: 700, maximized: false, fullscreen: false, zoomFactor: 1.1,
    zoomByOrigin: { "http://hub.example:7736": 1.5, "http://127.0.0.1:18080": 1.25, "file://": 0.9 },
  } });
  f.send("ready");
  await f.until(es => es.some(e => e.kind === "tray"));
  const main = windowOptions(f, "Summrise");
  assert.ok(main);
  const loadAt = async (url, factor) => {
    const before = mainZoomEvents(f, main.id).filter(e => e.factor === factor).length;
    f.send("finish-load", { url });
    await f.until(es => es.filter(e => e.kind === "set-zoom-factor" && e.id === main.id && e.factor === factor).length > before);
  };
  await loadAt("http://hub.example:7736/", 1.5);
  await loadAt("http://127.0.0.1:18080/", 1.25);
  await loadAt("file:///C:/Users/operator/AppData/Local/Summrise/offline.html", 0.9);
  await loadAt("http://unknown.example:9999/", 1.1);
  await loadAt("about:blank", 1.1);
  assert.deepEqual(mainZoomEvents(f, main.id).map(e => e.factor), [1.5, 1.25, 0.9, 1.1, 1.1],
    "each top-level load applies the saved factor for its origin, the legacy default for unknown/opaque URLs, exactly once");
  f.send("quit");
  await f.until(es => es.some(e => e.kind === "allowed-exit"));
});

test("a_flush_records_the_current_origins_zoom_and_keeps_the_other_origins", async t => {
  const f = await start(t);
  seedState(f.root, { main: {
    x: 40, y: 30, width: 1000, height: 700, maximized: false, fullscreen: false, zoomFactor: 1.1,
    zoomByOrigin: { "http://hub.example:7736": 1.5, "http://127.0.0.1:18080": 1.25 },
  } });
  f.send("ready");
  await f.until(es => es.some(e => e.kind === "tray"));
  const main = windowOptions(f, "Summrise");
  f.send("finish-load", { url: "http://127.0.0.1:18080/" });
  await f.until(es => es.some(e => e.kind === "set-zoom-factor" && e.id === main.id && e.factor === 1.25));
  // The operator zooms the local page one step: 1.25 -> 1.4 (the ten-percent step rounds 13.5 up).
  f.send("menu-click", { id: "zoom-in" });
  await f.until(es => es.some(e => e.kind === "set-zoom-factor" && e.id === main.id && e.factor === 1.4));
  f.send("close");
  await f.until(es => es.filter(e => e.kind === "hide").length >= 2);
  const saved = savedState(f.root);
  assert.equal(saved.main.zoomFactor, 1.4, "the current origin's factor becomes the legacy default");
  assert.equal(saved.main.zoomByOrigin["http://127.0.0.1:18080"], 1.4, "the current origin's zoom is stored");
  assert.equal(saved.main.zoomByOrigin["http://hub.example:7736"], 1.5, "the other origin's saved zoom is preserved");
  assert.deepEqual(Object.keys(saved.main.zoomByOrigin).sort(), ["http://127.0.0.1:18080", "http://hub.example:7736"],
    "the flush records only the current origin and keeps the other saved origin");
  f.send("quit");
  await f.until(es => es.some(e => e.kind === "allowed-exit"));
});
