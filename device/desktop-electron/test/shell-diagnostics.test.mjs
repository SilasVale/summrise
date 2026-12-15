import assert from "node:assert/strict";
import { createServer } from "node:net";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import {
  DEFAULT_CONSOLE_URL,
  chooseConsoleTarget,
  configuredConsole,
  consoleLabel,
  diagnosticsText,
  aboutText,
  probeTcp,
  readConsoleFile,
  resolveConfiguredConsole,
  shellLogFolder,
  validateConsoleUrl,
} from "../src/shell-diagnostics.js";

test("the default is the product console and an empty setting removes it", () => {
  assert.equal(configuredConsole(undefined, { state: "absent" }), DEFAULT_CONSOLE_URL);
  assert.equal(configuredConsole("", { state: "absent" }), null);
  assert.equal(configuredConsole("   ", { state: "absent" }), null);
  assert.equal(configuredConsole(" http://console:7736/ ", { state: "absent" }), "http://console:7736/");
  // A target the window must never open is not a console.
  assert.equal(configuredConsole("file:///C:/Summrise/panel.html", { state: "absent" }), null);
  assert.equal(configuredConsole("javascript:alert(1)", { state: "absent" }), null);
  assert.equal(configuredConsole("http://", { state: "absent" }), null);
  assert.equal(configuredConsole("http://host:0/", { state: "absent" }), null);
});

test("the env value decides alone; the file decides only in its absence", () => {
  const named = { state: "named", url: "http://file-console:7736/" };
  assert.equal(configuredConsole("http://env-console:7736/", named), "http://env-console:7736/");
  assert.equal(configuredConsole("", named), null, "an explicit empty env removes even a named console");
  assert.equal(configuredConsole(undefined, named), "http://file-console:7736/");
  assert.equal(configuredConsole(undefined, { state: "named", url: "file:///nope" }), null);
  // A mesh-only link is an instruction, and an unreadable one is never guessed at.
  assert.equal(configuredConsole(undefined, { state: "unnamed" }), null);
  assert.equal(configuredConsole(undefined, { state: "unreadable" }), null);
});

test("console.json on disk names the console, and only its absence selects the default", (t) => {
  const root = mkdtempSync(join(tmpdir(), "summrise-console-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const env = { SUMMRISE_DATA: root };

  assert.deepEqual(readConsoleFile(env), { state: "absent" });
  assert.equal(resolveConfiguredConsole(env), DEFAULT_CONSOLE_URL);

  writeFileSync(join(root, "console.json"), '{"url":"http://console:7736/","token_file":"/tmp/x"}');
  assert.deepEqual(readConsoleFile(env), { state: "named", url: "http://console:7736/" });
  assert.equal(resolveConfiguredConsole(env), "http://console:7736/");

  writeFileSync(join(root, "console.json"), '{"mesh_broker":"wss://broker.example"}');
  assert.equal(resolveConfiguredConsole(env), null, "a mesh-only link names no console");

  writeFileSync(join(root, "console.json"), "not json");
  assert.deepEqual(readConsoleFile(env), { state: "unreadable" });
  assert.equal(resolveConfiguredConsole(env), null);

  assert.equal(
    resolveConfiguredConsole({ ...env, SUMMRISE_CONSOLE_URL: "" }),
    null,
    "the env still wins over the file when present",
  );
});

test("the choice keeps an answering console and falls back to the local page otherwise", () => {
  const local = "http://127.0.0.1:7737/";
  assert.equal(chooseConsoleTarget("http://console:7736/", true, local), "http://console:7736/");
  assert.equal(chooseConsoleTarget("http://console:7736/", false, local), local);
  assert.equal(chooseConsoleTarget(null, false, local), local);
  assert.equal(consoleLabel(null), "Not configured; opens the local page");
  assert.equal(consoleLabel("http://console:7736/"), "http://console:7736/");
});

test("a loopback listener is reachable and a malformed url is not", async (t) => {
  const server = createServer((socket) => socket.end());
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  t.after(() => server.close());
  const { port } = server.address();
  assert.equal(await probeTcp(`http://127.0.0.1:${port}/`), true);
  assert.equal(await probeTcp("http://127.0.0.1:notaport/"), false);
  assert.equal(await probeTcp("file:///C:/Summrise/panel.html"), false);
  assert.equal(await probeTcp("http://127.0.0.1:1/", 300), false, "nothing listens on port 1 here");
});

test("url validation accepts http/https origins and rejects the rest", () => {
  assert.equal(validateConsoleUrl("https://console.example/path?q=1"), "https://console.example/path?q=1");
  assert.equal(validateConsoleUrl("http://[::1]:7737/"), "http://[::1]:7737/");
  assert.equal(validateConsoleUrl("ftp://console.example/"), null);
  assert.equal(validateConsoleUrl("console.example"), null);
  assert.equal(validateConsoleUrl(undefined), null);
  assert.equal(validateConsoleUrl(42), null);
});

test("the diagnostics copy carries the build, health, both addresses and the log folder — no credential", () => {
  const text = diagnosticsText({
    version: "9.9.9",
    electronVersion: "45.6.1",
    health: "running",
    consoleUrl: "http://console:7736/",
    localUrl: "http://127.0.0.1:7737/",
    logFolder: "C:\\Users\\op\\AppData\\Local\\Summrise",
  });
  assert.match(text, /^Summrise shell 9\.9\.9 \(Electron 45\.6\.1\)\n/);
  assert.match(text, /Health: running\n/);
  assert.match(text, /Console: http:\/\/console:7736\/\n/);
  assert.match(text, /Local page: http:\/\/127\.0\.0\.1:7737\/\n/);
  assert.match(text, /Shell log folder: .*Summrise\n$/);
  assert.doesNotMatch(text, /token|authorization|credential/i);

  const bare = diagnosticsText({ localUrl: "http://127.0.0.1:7737/", logFolder: "/tmp/x" });
  assert.match(bare, /Console: Not configured; opens the local page\n/);
});

test("the about text names the build, the console label and the local page", () => {
  const text = aboutText({
    version: "9.9.9",
    electronVersion: "45.6.1",
    consoleUrl: null,
    localUrl: "http://127.0.0.1:7737/",
    logFolder: "C:\\Users\\op\\AppData\\Local\\Summrise",
  });
  assert.match(text, /^Summrise 9\.9\.9 \(Electron 45\.6\.1\)\n\n/);
  assert.match(text, /Console: Not configured; opens the local page\n/);
  assert.match(text, /Local page on this device: http:\/\/127\.0\.0\.1:7737\/\n/);
  assert.match(text, /device service runs separately/);
});

test("the log folder follows LOCALAPPDATA, else the caller's userData", () => {
  assert.equal(
    shellLogFolder({ LOCALAPPDATA: "C:\\Users\\op\\AppData\\Local" }, "ignored"),
    join("C:\\Users\\op\\AppData\\Local", "Summrise"),
  );
  assert.equal(shellLogFolder({}, "/home/op/.config/SummriseDesktop"), "/home/op/.config/SummriseDesktop");
});
