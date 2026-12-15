import test from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";
import { setTimeout as delay } from "node:timers/promises";
const require = createRequire(import.meta.url);
const fixture = fileURLToPath(new URL("./fixtures/helper-process.mjs", import.meta.url));
const alive = pid => { try { process.kill(pid, 0); return true; } catch { return false; } };

// Mutations caught: premature readiness, missing failure listeners, accepting chatter,
// leaving stdin open on Quit, restarting after failure, or terminating a process tree.
test("ready_eof_missing_and_failures_are_bounded", { timeout: 35000 }, async () => {
  const { startHelperHost } = require("../src/helper-host.js");
  for (const [mode, want] of [["ready", "ready"], ["partial", "ready"], ["oversized", "unavailable"], ["invalid", "unavailable"], ["exit-70", "unavailable"], ["exit-73", "owner-conflict"], ["exit-77", "unavailable"], ["stderr", "ready"]]) {
    let child;
    const logs = [];
    const host = startHelperHost({ execPath: "C:\\Summrise\\desktop\\SummriseDesktop.exe", platform: "win32", log: line => logs.push(line), spawn: (command, argv, options) => {
      assert.equal(command, "C:\\Summrise\\summrise-helper.exe");
      assert.deepEqual(argv, []);
      assert.deepEqual(options, { detached: false, windowsHide: true, stdio: ["pipe", "pipe", "pipe"] });
      child = spawn(process.execPath, [fixture, mode], { ...options, env: { ...process.env, NODE_OPTIONS: "" } });
      return child;
    }});
    assert.equal(await host.ready, want, mode);
    const start = Date.now();
    await Promise.all([host.stop(), host.stop()]);
    assert.ok(Date.now() - start < 5100, mode);
    assert.equal(alive(child.pid), false, mode);
    assert.ok(logs.join("\n").length < 10000, "stderr is bounded");
  }
  const missing = startHelperHost({ execPath: "C:\\not-installed\\desktop\\SummriseDesktop.exe", platform: "win32" });
  assert.equal(await missing.ready, "unavailable");
  await missing.stop();
  let crashed;
  const logs = [];
  const crash = startHelperHost({ execPath: "C:\\Summrise\\desktop\\SummriseDesktop.exe", platform: "win32", log: l => logs.push(l), spawn: (_c, _a, o) => crashed = spawn(process.execPath, [fixture, "crash"], { ...o, env: { ...process.env, NODE_OPTIONS: "" } }) });
  assert.equal(await crash.ready, "ready");
  await delay(200);
  assert.equal(alive(crashed.pid), false);
  assert.match(logs.join("\n"), /exit|stopped/i);
  await crash.stop();
  let slow;
  const timeout = startHelperHost({ execPath: "C:\\Summrise\\desktop\\SummriseDesktop.exe", platform: "win32", spawn: (_c, _a, o) => slow = spawn(process.execPath, [fixture, "timeout"], { ...o, env: { ...process.env, NODE_OPTIONS: "" } }) });
  const start = Date.now();
  assert.equal(await timeout.ready, "unavailable");
  assert.ok(Date.now() - start >= 9900 && Date.now() - start < 11000);
  await timeout.stop();
  assert.equal(alive(slow.pid), false);
  let stubborn;
  const force = startHelperHost({ execPath: "C:\\Summrise\\desktop\\SummriseDesktop.exe", platform: "win32", spawn: (_c, _a, o) => stubborn = spawn(process.execPath, [fixture, "ignore-eof"], { ...o, env: { ...process.env, NODE_OPTIONS: "" } }) });
  assert.equal(await force.ready, "ready");
  const stopAt = Date.now();
  await force.stop();
  assert.ok(Date.now() - stopAt >= 3900 && Date.now() - stopAt < 5100, "retained-child termination at four seconds");
  assert.equal(alive(stubborn.pid), false);
});
