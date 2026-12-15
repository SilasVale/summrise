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
  const events = []; let errors = "";
  child.on("message", event => events.push(event));
  child.stderr.on("data", bytes => { errors += bytes; });
  const send = (action, extra = {}) => child.send({ action, ...extra });
  const until = async predicate => {
    const end = Date.now() + 6000;
    while (!predicate(events)) { assert.ok(Date.now() < end, `main event deadline: ${JSON.stringify(events)}\n${errors}`); await delay(15); }
  };
  t.after(async () => {
    for (const e of events.filter(e => e.kind === "helper" && e.pid)) { try { process.kill(e.pid, "SIGKILL"); } catch {} }
    child.kill("SIGKILL"); await rm(root, { recursive: true, force: true });
  });
  await until(es => es.some(e => e.kind === "loaded") || child.exitCode !== null);
  assert.equal(child.exitCode, null, errors);
  return { events, child, send, until };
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
