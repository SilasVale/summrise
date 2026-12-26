import test from "node:test";
import assert from "node:assert/strict";
import { fork, spawn } from "node:child_process";
import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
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
  // The CLI checks answer on stdout (the named check-window lines and --self-check's JSON document),
  // so the helper keeps it; `closed` resolves after stdio is flushed, which is when it is complete.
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
const ui = events => events.filter(e => ["window", "tray", "show", "dialog", "listen"].includes(e.kind));

test("early_navigation_waits_for_admission", async t => {
  const f = await start(t, { delay: 400 });
  f.send("ready");
  // `--fallback` is no longer an intent: the old shortcut focuses the main window like anything
  // else unrecognised, never the retired fallback binary.
  for (const argv of [["--browser"], ["--harness"], ["--fallback"], []]) f.send("second", { argv });
  await delay(180);
  assert.deepEqual(ui(f.events), [], "nothing may bypass native admission");
  await f.until(es => es.some(e => e.kind === "tray"));
  f.send("paint");
  await f.until(es => es.some(e => e.kind === "focus"));
  const navigation = f.events.filter(e => (e.kind === "file" && ["browser", "harness"].includes(e.options?.query?.tab)) || e.kind === "focus");
  assert.deepEqual(navigation.filter(e => e.kind === "file").slice(-2).map(e => e.options.query.tab), ["browser", "harness"]);
  assert.equal(f.events.filter(e => e.kind === "window").length, 2, "one main and one host");
  assert.equal(f.events.some(e => e.kind === "fallback"), false, "no fallback shell is spawned");
  f.send("close"); await f.until(es => es.some(e => e.kind === "hide"));
  assert.ok(!f.events.some(e => e.kind === "helper-exit"), "close/hide retains helper");
  f.send("quit"); await f.until(es => es.some(e => e.kind === "allowed-exit"));
});

test("an old --fallback shortcut is ignored and never spawns the retired shell", async t => {
  const f = await start(t, { argv: ["--fallback"] });
  f.send("ready");
  await f.until(es => es.some(e => e.kind === "tray"));
  f.send("second", { argv: ["--fallback"] });
  await f.until(es => es.some(e => e.kind === "focus"));
  assert.equal(f.events.some(e => e.kind === "fallback"), false, "the fixture has no fallback shell to spawn");
  assert.deepEqual(f.events.filter(e => e.kind === "window").map(e => e.options.title).sort(), ["Summrise", "Summrise Browser"], "the main and host windows exist; no fallback window");
  assert.equal(f.events.some(e => e.kind === "helper-exit"), false, "the helper is unaffected by the ignored flag");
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
  // An old shortcut passing `--fallback` no longer survives failed native admission: there is no
  // window-only fallback binary to open, so the admission dialog/exit stands and no UI appears.
  const explicit = await start(t, { mode: "missing", argv: ["--fallback"] });
  explicit.send("second", { argv: ["--fallback"] }); explicit.send("ready");
  await explicit.until(es => es.some(e => e.kind === "allowed-exit"));
  assert.equal(explicit.events.some(e => e.kind === "fallback"), false);
  assert.equal(explicit.events.some(e => e.kind === "window" || e.kind === "tray"), false);
  assert.match(explicit.events.find(e => e.kind === "diagnostic").text, /summrise-helper\.exe.*repair/i);
  const nonWindows = await start(t, { platform: "linux", argv: ["--fallback"] });
  nonWindows.send("ready"); await nonWindows.until(es => es.some(e => e.kind === "tray"));
  assert.equal(nonWindows.events.some(e => e.kind === "helper"), false);
  assert.equal(nonWindows.events.some(e => e.kind === "fallback"), false, "--fallback is ignored on non-Windows too");
  nonWindows.send("quit"); await nonWindows.until(es => es.some(e => e.kind === "allowed-exit"));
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
  assert.deepEqual(late.filter(e => ["window", "view", "show", "dialog", "tray"].includes(e.kind)), []);
  assert.equal(late.filter(e => e.kind === "allowed-exit").length, 1);
});

/** The exit code the fixture recorded through app.exit, after the child really ended (so stdout
 *  was flushed before the assertions read it). */
async function exitOf(f) {
  await f.until(es => es.some(e => e.kind === "exit"));
  await f.closed;
  return f.events.find(e => e.kind === "exit").code;
}

// THE INSTALLER SMOKE: session 0 is a named refusal with exit 2, an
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
  assert.match(out, /check-window: opening http:\/\/127\.0\.0\.1:7737\//);
  assert.match(out, /check-window: window and view built for http:\/\/127\.0\.0\.1:7737\//);
  assert.equal(f.events.some(e => e.kind === "load" && e.url === "http://127.0.0.1:7737/"), true, "the window loaded the default page");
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
    "shell-policy", "url-policy", "hub-origin", "local-entry", "entry-target"]) {
    assert.equal(doc.checks.find(c => c.name === name)?.ok, true, name);
  }
  for (const gone of ["hub-tripwire-admits-hub-origin", "hub-tripwire-rejects-lookalike", "hub-tripwire-rejects-foreign"]) {
    assert.equal(doc.checks.find(c => c.name === gone), undefined, `${gone} retired with the hub origin`);
  }
  assert.equal(doc.checks.find(c => c.name === "local-entry").detail, "http://127.0.0.1:7737/");
  assert.match(doc.checks.find(c => c.name === "hub-origin").detail, /not configured \(local-first; the hub entry is retired\)/);
  assert.match(doc.checks.find(c => c.name === "entry-target").detail, /local http:\/\/127\.0\.0\.1:7737\/ when it answers; offline page otherwise/);
  assert.equal(f.events.some(e => e.kind === "fetch"), false,
    "self-check probes nothing: no hub /health and no local /session (the hub origin is retired)");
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
  await f.until(es => es.some(e => e.kind === "load" && e.id === main.id && e.url === "http://127.0.0.1:7737/"));
  f.send("close");
  await f.until(es => es.filter(e => e.kind === "hide").length >= 2);
  const saved = savedState(f.root);
  assert.deepEqual(saved.main, {
    x: 111, y: 222, width: 1010, height: 710,
    maximized: false, fullscreen: false, zoomFactor: 1,
    zoomByOrigin: { "http://127.0.0.1:7737": 1 },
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
    zoomByOrigin: { "http://127.0.0.1:7737": 1.5 },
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
  g.send("finish-load", { url: "http://127.0.0.1:7737/" });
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
// The application menu is the desktop host's shortcut table plus Help (About/version, diagnostics,
// data folder — the rows the minimal tray no longer lists). Accelerators are application-level (not
// `globalShortcut`), so these tests click the installed template's rows in the forked main process and
// assert what each one dispatches. Session rows deliver the Session fragments to the MAIN window
// (no console window); `close-window` hides the focused desktop window and never quits; a focused
// browser-session window is never a shortcut target at all.
test("the shortcut menu is installed once and every row reaches its dispatch", async t => {
  const f = await start(t);
  f.send("ready");
  await f.until(es => es.some(e => e.kind === "tray"));
  const installed = f.events.filter(e => e.kind === "application-menu");
  assert.equal(installed.length, 1, "the application menu is installed exactly once");
  const template = installed[0].template;
  assert.deepEqual(template.map(section => section.label), ["Session", "Window", "AI", "Help"], "the installed menu is the shortcut table plus AI and Help");
  assert.equal(template.reduce((n, section) => n + section.submenu.length, 0), 15, "all ten shortcut rows plus two AI rows and three Help rows are installed");
  const main = windowOptions(f, "Summrise");
  assert.ok(main, "the main window is created");
  await f.until(es => es.some(e => e.kind === "load" && e.id === main.id && e.url === "http://127.0.0.1:7737/"));

  // The Session rows reach the main window's page as the Session fragments (G8-B).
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

  // The Window rows dispatch their window actions on the focused (or default main) desktop window.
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

  // HELP: About/version opens the About dialog; diagnostics copies the desktop facts; the data
  // folder is opened (never written by this host). These moved out of the tray into Help.
  const dialogsBefore = f.events.filter(e => e.kind === "dialog").length;
  f.send("menu-click", { id: "about" });
  await f.until(es => es.filter(e => e.kind === "dialog").length > dialogsBefore);
  assert.equal(f.events.filter(e => e.kind === "dialog").length, dialogsBefore + 1, "About is one info dialog");
  const about = f.events.filter(e => e.kind === "dialog").at(-1);
  assert.equal(about.title, "About Summrise");
  assert.match(about.message, /^Summrise fixture/);
  assert.match(about.message, /Local entry on this machine: http:\/\/127\.0\.0\.1:7737\//);
  assert.doesNotMatch(about.message, /hub|console\.saisi\.online/i, "About names no hub origin");
  f.send("menu-click", { id: "diagnostics" });
  await f.until(es => es.some(e => e.kind === "clipboard"));
  const copied = f.events.find(e => e.kind === "clipboard").text;
  assert.match(copied, /^Summrise desktop fixture/);
  assert.match(copied, /Local entry: http:\/\/127\.0\.0\.1:7737\//);
  assert.doesNotMatch(copied, /hub|console\.saisi\.online/i, "diagnostics names no hub origin");
  f.send("menu-click", { id: "logs" });
  await f.until(es => es.some(e => e.kind === "open-path"));
  assert.match(f.events.find(e => e.kind === "open-path").path, /Summrise$/, "Help opens the desktop data folder");
  f.send("quit");
  await f.until(es => es.some(e => e.kind === "allowed-exit"));
});

test("close-window hides the focused desktop window and never quits", async t => {
  const f = await start(t);
  f.send("ready");
  await f.until(es => es.some(e => e.kind === "tray"));
  const main = windowOptions(f, "Summrise");
  const host = windowOptions(f, "Summrise Browser");
  assert.ok(main && host, "both desktop windows exist");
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
  assert.equal(f.events.filter(e => e.kind === "window").length, 2, "both desktop windows still exist (hidden to the tray)");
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

// G8-B: the four Session rows deliver the Session fragments to the main window. On an admitted
// device page the fragment is a JSON-literal hash script; on the offline page the entry URL with the
// fragment is loaded instead. There is no console window anywhere (the count stays main + host).
test("a session row sets the fragment on the device page and loads it when the offline page is showing", async t => {
  // Scenario A: an admitted device page receives the fragment as a hash script (tray row).
  const f = await start(t);
  f.send("ready");
  await f.until(es => es.some(e => e.kind === "tray"));
  await f.until(es => es.some(e => e.kind === "tray-menu"));
  const main = windowOptions(f, "Summrise");
  await f.until(es => es.some(e => e.kind === "load" && e.id === main.id && e.url === "http://127.0.0.1:7737/"));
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
  await g.until(es => es.some(e => e.kind === "load" && e.id === offMain.id && e.url === "http://127.0.0.1:7737/#device/terminal/new=ssh"));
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
  await f.until(es => es.some(e => e.kind === "load" && e.id === main.id && e.url === "http://127.0.0.1:7737/"));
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
  await g.until(es => es.some(e => e.kind === "load" && e.id === gMain.id && e.url === "http://127.0.0.1:7737/"));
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
  await f.until(es => es.some(e => e.kind === "load" && e.id === main.id && e.url === "http://127.0.0.1:7737/"));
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
  f.send("finish-load", { url: "http://127.0.0.1:7737/" });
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
    zoomByOrigin: { "http://hub.example:7736": 1.5, "http://127.0.0.1:7737": 1.25, "file://": 0.9 },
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
  await loadAt("http://127.0.0.1:7737/", 1.25);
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
    zoomByOrigin: { "http://hub.example:7736": 1.5, "http://127.0.0.1:7737": 1.25 },
  } });
  f.send("ready");
  await f.until(es => es.some(e => e.kind === "tray"));
  const main = windowOptions(f, "Summrise");
  f.send("finish-load", { url: "http://127.0.0.1:7737/" });
  await f.until(es => es.some(e => e.kind === "set-zoom-factor" && e.id === main.id && e.factor === 1.25));
  // The operator zooms the local page one step: 1.25 -> 1.4 (the ten-percent step rounds 13.5 up).
  f.send("menu-click", { id: "zoom-in" });
  await f.until(es => es.some(e => e.kind === "set-zoom-factor" && e.id === main.id && e.factor === 1.4));
  f.send("close");
  await f.until(es => es.filter(e => e.kind === "hide").length >= 2);
  const saved = savedState(f.root);
  assert.equal(saved.main.zoomFactor, 1.4, "the current origin's factor becomes the legacy default");
  assert.equal(saved.main.zoomByOrigin["http://127.0.0.1:7737"], 1.4, "the current origin's zoom is stored");
  assert.equal(saved.main.zoomByOrigin["http://hub.example:7736"], 1.5, "the other origin's saved zoom is preserved");
  assert.deepEqual(Object.keys(saved.main.zoomByOrigin).sort(), ["http://127.0.0.1:7737", "http://hub.example:7736"],
    "the flush records only the current origin and keeps the other saved origin");
  f.send("quit");
  await f.until(es => es.some(e => e.kind === "allowed-exit"));
});

// ── LOCAL-FIRST ENTRY, OFFLINE, TRIPWIRE, TRAY AND ICONS ───────────────────────────────────────
// The main window loads THIS machine's local entry (`http://127.0.0.1:<device port>/`, 7737 by
// default) whenever it answers, and the static offline page when it does not. There is no hub
// origin, no console.saisi.online load, no login page and no hub probe — even when hub-shaped env
// is present. A foreign/lookalike/userinfo main-frame navigation snaps back to the local entry; the
// tray is minimal and its tooltip carries version · Local · state.

test("local_first_loads_the_local_entry_and_ignores_hub_shaped_env", async t => {
  const f = await start(t, {
    hubReachable: true,
    sessionHubOrigin: "https://staging.example",
    env: { SUMMRISE_HUB_ORIGIN: "https://hub.example", SUMMRISE_CUSTOM_CAPTION: "1" },
  });
  f.send("ready");
  await f.until(es => es.some(e => e.kind === "tray"));
  const main = windowOptions(f, "Summrise");
  await f.until(es => es.some(e => e.kind === "load" && e.id === main.id && e.url === "http://127.0.0.1:7737/"));
  await f.untilOutput(/\[summrise\] entry: local http:\/\/127\.0\.0\.1:7737\//);
  assert.equal(f.events.some(e => e.kind === "fetch" && /\/health$/.test(e.url)), false, "no hub /health probe");
  assert.equal(f.events.some(e => e.kind === "fetch" && /\/session$/.test(e.url)), false, "no local /session read for a hub origin");
  assert.equal(f.events.some(e => e.kind === "load" && /hub\.example|staging\.example|console\.saisi/.test(e.url)), false,
    "no hub or public-console origin is ever loaded");
  assert.equal(f.events.some(e => e.kind === "load" && e.url !== "http://127.0.0.1:7737/"), false,
    "the main window loads only the local entry");
  assert.equal(f.events.some(e => e.kind === "external"), false, "the local page loads in the main window, never the system browser");
  assert.equal(f.events.filter(e => e.kind === "window").length, 2, "no console window: main + host only");
  assert.doesNotMatch(f.output(), /hub origin/i, "no hub-origin boot log");
  f.send("quit");
  await f.until(es => es.some(e => e.kind === "allowed-exit"));
});

test("local_entry_unreachable_shows_the_offline_page_naming_the_local_entry", async t => {
  const f = await start(t, { offline: true, env: { SUMMRISE_HUB_ORIGIN: "https://hub.example" } });
  f.send("ready");
  await f.until(es => es.some(e => e.kind === "tray"));
  const main = windowOptions(f, "Summrise");
  await f.until(es => es.some(e => e.kind === "file" && e.id === main.id && /offline\.html$/.test(e.file)));
  const offline = f.events.find(e => e.kind === "file" && e.id === main.id && /offline\.html$/.test(e.file));
  assert.deepEqual(offline.options.query, {
    address: "127.0.0.1:7737/",
    local: "http://127.0.0.1:7737/",
    page: "local",
  }, "the offline page names this machine's local entry and no hub origin");
  assert.equal("hub" in offline.options.query, false, "no hub origin is passed to the offline page");
  await f.untilOutput(/\[summrise\] entry: offline \(local entry http:\/\/127\.0\.0\.1:7737\/ is not answering\)/);
  assert.equal(f.events.some(e => e.kind === "fetch" && /\/(health|session)$/.test(e.url)), false,
    "no hub probe or /session read while offline");
  assert.equal(f.events.some(e => e.kind === "load"), false, "the offline page is a file load; no remote origin is loaded");
  f.send("quit");
  await f.until(es => es.some(e => e.kind === "allowed-exit"));
});

test("local_entry_recovery_moves_the_window_from_offline_to_the_local_page", async t => {
  const f = await start(t, { offline: true });
  f.send("ready");
  await f.until(es => es.some(e => e.kind === "tray"));
  const main = windowOptions(f, "Summrise");
  await f.until(es => es.some(e => e.kind === "file" && e.id === main.id && /offline\.html$/.test(e.file)));
  // The device starts answering; the automatic retry re-probes the local entry and loads it.
  f.send("device", { reachable: true });
  await f.until(es => es.some(e => e.kind === "load" && e.id === main.id && e.url === "http://127.0.0.1:7737/"));
  await f.untilOutput(/\[summrise\] entry: local http:\/\/127\.0\.0\.1:7737\//);
  f.send("quit");
  await f.until(es => es.some(e => e.kind === "allowed-exit"));
});

test("local_page_fails_mid_load_falls_back_to_the_offline_page_once", async t => {
  const f = await start(t);
  f.send("ready");
  await f.until(es => es.some(e => e.kind === "tray"));
  const main = windowOptions(f, "Summrise");
  await f.until(es => es.some(e => e.kind === "load" && e.id === main.id && e.url === "http://127.0.0.1:7737/"));
  f.send("fail-load", { url: "http://127.0.0.1:7737/" });
  await f.until(es => es.some(e => e.kind === "file" && e.id === main.id && /offline\.html$/.test(e.file)));
  await f.untilOutput(/\[summrise\] entry: offline \(local entry http:\/\/127\.0\.0\.1:7737\/ is not answering\)/);
  f.send("quit");
  await f.until(es => es.some(e => e.kind === "allowed-exit"));
});

test("foreign_lookalike_and_userinfo_navigations_snap_back_to_the_local_entry", async t => {
  const cases = [
    ["https://console.saisi.online/", /blocked stray navigation to https:\/\/console\.saisi\.online\//],
    ["https://hub.example/", /blocked stray navigation to https:\/\/hub\.example\//],
    ["https://user@127.0.0.1:7737/", /blocked stray navigation to https:\/\/user@127\.0\.0\.1:7737\//],
    ["http://127.0.0.1.evil.example:7737/", /blocked stray navigation to http:\/\/127\.0\.0\.1\.evil\.example:7737\//],
  ];
  for (const [stray, line] of cases) {
    const f = await start(t);
    f.send("ready");
    await f.until(es => es.some(e => e.kind === "tray"));
    const main = windowOptions(f, "Summrise");
    await f.until(es => es.some(e => e.kind === "load" && e.id === main.id && e.url === "http://127.0.0.1:7737/"));
    const localLoads = () => f.events.filter(e => e.kind === "load" && e.id === main.id && e.url === "http://127.0.0.1:7737/").length;
    const before = localLoads();
    f.send("navigate", { url: stray });
    await f.until(es => es.some(e => e.kind === "load" && e.id === main.id && e.url === "http://127.0.0.1:7737/") && localLoads() > before);
    await f.untilOutput(line);
    f.send("quit");
    await f.until(es => es.some(e => e.kind === "allowed-exit"));
  }
});

test("check_window_loads_only_the_local_entry_and_probes_nothing", async t => {
  const f = await start(t, { argv: ["--check-window"], sessionName: "Console", hubReachable: true, env: { SUMMRISE_HUB_ORIGIN: "https://hub.example" } });
  // Seed a recognisable saved state: a check that restored it would create the window at x=40.
  seedState(f.root, { main: { x: 40, y: 30, width: 1000, height: 700, maximized: false, fullscreen: false, zoomFactor: 1.1 } });
  f.send("ready");
  assert.equal(await exitOf(f), 0);
  assert.equal(f.events.some(e => e.kind === "load" && e.url === "http://127.0.0.1:7737/"), true, "the smoke loads the local entry");
  assert.equal(f.events.some(e => e.kind === "fetch"), false, "check-window probes nothing (no hub, no local /session)");
  const main = f.events.find(e => e.kind === "window");
  assert.notEqual(main.options.x, 40, "check-window does not restore the saved window state");
  assert.match(f.output(), /check-window: opening http:\/\/127\.0\.0\.1:7737\//);
  assert.match(f.output(), /check-window: window and view built for http:\/\/127\.0\.0\.1:7737\//);
  assert.equal(f.events.some(e => e.kind === "tray"), false, "a check owns no surface");
});

test("tray_is_minimal_uses_the_new_icon_and_carries_version_Local_state_in_its_tooltip", async t => {
  const f = await start(t);
  f.send("ready");
  await f.until(es => es.some(e => e.kind === "tray"));
  await f.until(es => es.some(e => e.kind === "tray-menu"));
  await f.until(es => es.some(e => e.kind === "tray-tooltip" && /^Summrise fixture \u00b7 Local \u00b7 /.test(e.tip)));
  const trayEvent = f.events.find(e => e.kind === "tray");
  assert.match(String(trayEvent.icon), /icon\.ico$/, "Windows tray uses the multi-size icon.ico");
  const main = windowOptions(f, "Summrise");
  assert.match(String(main.options.icon), /icon\.png$/, "the main window icon is icon.png");
  const host = windowOptions(f, "Summrise Browser");
  assert.match(String(host.options.icon), /icon\.png$/, "the host window icon is icon.png");
  // Tray rows: Open Summrise · New ▸ · Stop AI Work · Resume AI Work · Check for updates… · Quit Summrise.
  const menu = f.events.filter(e => e.kind === "tray-menu").at(-1).menu;
  const top = menu.filter(row => row.type !== "separator");
  assert.deepEqual(top.map(row => row.label), ["Open Summrise", "New", "Stop AI Work", "Resume AI Work", "Check for updates\u2026", "Quit Summrise"]);
  assert.deepEqual(top.find(row => row.label === "New").submenu.map(row => row.label),
    ["New Terminal", "New SSH Connection\u2026", "New Serial Connection\u2026", "New Browser Session\u2026"]);
  // The tooltip carries version · Local · state; the old status row is gone from the menu.
  const tip = f.events.filter(e => e.kind === "tray-tooltip").at(-1).tip;
  assert.match(tip, /^Summrise fixture \u00b7 Local \u00b7 /, "tooltip: Summrise <version> · Local · <state>");
  assert.equal(menu.some(row => /^Version/.test(String(row.label || ""))), false, "no version row in the tray");
  // Open Summrise focuses the main window; Check for updates… opens the version dialog.
  f.send("tray-click", { label: "Open Summrise" });
  await f.until(es => es.some(e => e.kind === "tray-clicked" && e.label === "Open Summrise"));
  await f.until(es => es.some(e => e.kind === "focus" && e.id === main.id));
  const dialogsBefore = f.events.filter(e => e.kind === "dialog").length;
  f.send("tray-click", { label: "Check for updates\u2026" });
  await f.until(es => es.filter(e => e.kind === "dialog").length > dialogsBefore);
  const update = f.events.filter(e => e.kind === "dialog").at(-1);
  assert.equal(update.title, "Summrise");
  assert.match(update.message, /^Version fixture$/);
  // /api/shell/icon-status reports both resolved icons as used and natively decodable.
  f.send("http", { url: "/api/shell/icon-status", method: "GET" });
  await f.until(es => es.some(e => e.kind === "http" && e.url === "/api/shell/icon-status"));
  const icons = JSON.parse(f.events.find(e => e.kind === "http" && e.url === "/api/shell/icon-status").body).icons;
  assert.equal(icons.tray.used, true);
  assert.match(icons.tray.path, /icon\.ico$/);
  assert.equal(icons.window.used, true);
  assert.match(icons.window.path, /icon\.png$/);
  assert.equal(f.events.some(e => e.kind === "external"), false, "the tray never opens the system browser");
  f.send("quit");
  await f.until(es => es.some(e => e.kind === "allowed-exit"));
});

// ── BREAK-GLASS AI CONTROL (hardening A1) ───────────────────────────────────────────────────────
// The read-only workbench renders no pause/resume control. The tray and the application menu's AI
// section call the local operator routes on this machine's loopback origin: Stop AI Work POSTs
// /api/local/operator/stop, Resume AI Work POSTs /api/local/operator/pause {scope:"all",paused:false}.
// Both carry the local Origin header and no bearer, and every click ends in a visible dialog.
test("break-glass tray and menu rows stop and resume AI work through the local operator routes", async t => {
  const f = await start(t, {
    operator: {
      stopBody: { v: 1, ok: true, scope: "all", paused: true, changed: true, operator_paused: true, revision: 3, approvals_cancelled: 1, calls_cancelled: 2, at_ms: 10 },
      pauseBody: { v: 1, ok: true, scope: "all", paused: false, changed: true, operator_paused: false, revision: 4, approvals_cancelled: 0, at_ms: 11 },
    },
  });
  f.send("ready");
  await f.until(es => es.some(e => e.kind === "tray-menu"));
  const operatorRequests = () => f.events.filter(e => e.kind === "operator-request");
  const dialogs = () => f.events.filter(e => e.kind === "dialog");

  // Tray: Stop AI Work.
  f.send("tray-click", { label: "Stop AI Work" });
  await f.until(es => es.some(e => e.kind === "operator-request" && e.route === "stop"));
  await f.until(es => es.some(e => e.kind === "dialog"));
  const stop = operatorRequests().find(e => e.route === "stop");
  assert.equal(stop.url, "http://127.0.0.1:7737/api/local/operator/stop");
  assert.equal(stop.method, "POST");
  assert.equal(stop.headers.origin, "http://127.0.0.1:7737", "the local Origin header passes the same-origin gate");
  assert.equal(stop.headers["content-type"], "application/json");
  assert.equal(stop.headers.authorization, undefined, "the operator route needs no bearer token");
  assert.equal(stop.body, "{}");
  const stopped = dialogs().at(-1);
  assert.equal(stopped.type, "info");
  assert.equal(stopped.message, "AI work stopped — 2 calls cancelled");
  assert.match(stopped.detail, /Cancelled 1 pending approval\./);
  assert.match(stopped.detail, /Resume AI Work/);

  // Application menu: Resume AI Work.
  f.send("menu-click", { id: "resume-ai" });
  await f.until(es => es.some(e => e.kind === "operator-request" && e.route === "pause"));
  await f.until(es => es.filter(e => e.kind === "dialog").length >= 2);
  const resume = operatorRequests().find(e => e.route === "pause");
  assert.equal(resume.url, "http://127.0.0.1:7737/api/local/operator/pause");
  assert.equal(resume.method, "POST");
  assert.equal(resume.headers.origin, "http://127.0.0.1:7737");
  assert.equal(resume.headers["content-type"], "application/json");
  assert.equal(resume.headers.authorization, undefined);
  assert.equal(resume.body, JSON.stringify({ scope: "all", paused: false }));
  const resumed = dialogs().at(-1);
  assert.equal(resumed.type, "info");
  assert.equal(resumed.message, "AI work resumed");

  // Application menu: Stop AI Work; tray: Resume AI Work.
  f.send("menu-click", { id: "stop-ai" });
  await f.until(es => es.filter(e => e.kind === "operator-request" && e.route === "stop").length >= 2);
  await f.until(es => es.filter(e => e.kind === "dialog").length >= 3);
  assert.equal(dialogs().at(-1).message, "AI work stopped — 2 calls cancelled");
  f.send("tray-click", { label: "Resume AI Work" });
  await f.until(es => es.filter(e => e.kind === "operator-request" && e.route === "pause").length >= 2);
  await f.until(es => es.filter(e => e.kind === "dialog").length >= 4);
  assert.equal(dialogs().at(-1).message, "AI work resumed");
  assert.equal(operatorRequests().length, 4, "two stops and two resumes, one request per click");

  f.send("quit");
  await f.until(es => es.some(e => e.kind === "allowed-exit"));
});

test("break-glass HTTP failure is a visible error dialog with a retry hint", async t => {
  const f = await start(t, {
    operator: {
      status: 503,
      stopBody: { error: { code: "audit_unavailable", message: "the audit log is not writable" } },
    },
  });
  f.send("ready");
  await f.until(es => es.some(e => e.kind === "tray-menu"));
  f.send("tray-click", { label: "Stop AI Work" });
  await f.until(es => es.some(e => e.kind === "dialog"));
  const failed = f.events.filter(e => e.kind === "dialog").at(-1);
  assert.equal(failed.type, "error");
  assert.equal(failed.message, "Could not stop AI work");
  assert.match(failed.detail, /HTTP 503 audit_unavailable: the audit log is not writable/);
  assert.match(failed.detail, /Retry from the tray, or run scripts\/operator-stop stop --port 7737\./);
  f.send("quit");
  await f.until(es => es.some(e => e.kind === "allowed-exit"));
});

test("break-glass transport failure and timeout are visible error dialogs", async t => {
  const unreachable = await start(t, { operator: { throw: "connect ECONNREFUSED 127.0.0.1:7737" } });
  unreachable.send("ready");
  await unreachable.until(es => es.some(e => e.kind === "tray-menu"));
  unreachable.send("tray-click", { label: "Resume AI Work" });
  await unreachable.until(es => es.some(e => e.kind === "dialog"));
  const down = unreachable.events.filter(e => e.kind === "dialog").at(-1);
  assert.equal(down.type, "error");
  assert.equal(down.message, "Could not resume AI work");
  assert.match(down.detail, /could not reach http:\/\/127\.0\.0\.1:7737/);
  assert.match(down.detail, /Retry from the tray, or run scripts\/operator-stop resume --port 7737\./);
  unreachable.send("quit");
  await unreachable.until(es => es.some(e => e.kind === "allowed-exit"));

  const hung = await start(t, { operator: { hang: true } });
  hung.send("ready");
  await hung.until(es => es.some(e => e.kind === "tray-menu"));
  hung.send("tray-click", { label: "Stop AI Work" });
  await hung.until(es => es.some(e => e.kind === "dialog"));
  const timeout = hung.events.filter(e => e.kind === "dialog").at(-1);
  assert.equal(timeout.type, "error");
  assert.equal(timeout.message, "Could not stop AI work");
  assert.match(timeout.detail, /no answer within 5 s/);
  assert.match(timeout.detail, /Retry from the tray/);
  hung.send("quit");
  await hung.until(es => es.some(e => e.kind === "allowed-exit"));
});

test("the_desktop_runtime_carries_no_public_console_origin_or_hub_entry_precedence", () => {
  const src = new URL("../src/", import.meta.url);
  const files = readdirSync(src).filter(name => /\.(ts|js|html|css)$/.test(name) && !/^summrise_(shell|url)_policy/.test(name));
  assert.ok(files.length > 15, `${files.length} runtime sources scanned`);
  const forbidden = [
    "console.saisi.online", "SUMMRISE_HUB_ORIGIN", "--hub-origin", "hub-origin.txt",
    "DEFAULT_HUB_ORIGIN", "probeHub", "resolveHubOrigin", "readLocalSessionHubOrigin",
  ];
  for (const name of files) {
    const source = readFileSync(new URL(name, src), "utf8");
    for (const needle of forbidden) {
      assert.equal(source.includes(needle), false, `${name} must not carry ${needle}`);
    }
  }
});
