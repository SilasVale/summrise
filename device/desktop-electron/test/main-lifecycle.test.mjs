import test from "node:test";
import assert from "node:assert/strict";
import { fork, spawn } from "node:child_process";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
const facade = new URL("./fixtures/main-process.mjs", import.meta.url);
async function start(t, config = {}) {
  const root = await mkdtemp(join(tmpdir(), "summrise-main-"));
  const child = fork(facade, [], { env: { ...process.env, MAIN_FIXTURE: JSON.stringify(config), MAIN_PRIVATE_ROOT: root }, silent: true });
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
  return { events, child, send, until, output: () => output, closed };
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
