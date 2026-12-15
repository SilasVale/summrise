// THE DIAGNOSTICS/ABOUT TEXTS AND THE LOG FOLDER (G7): the configured hub origin and the local
// entry, never a remote-console URL and never a credential. There is no console.json /
// SUMMRISE_CONSOLE_URL source in the host any more; `hub-entry.js` owns the origin decisions.
import test from "node:test";
import assert from "node:assert/strict";
import { join } from "node:path";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const {
  hubOriginLabel,
  shellLogFolder,
  diagnosticsText,
  aboutText,
} = require("../src/shell-diagnostics.js");

test("the diagnostics copy carries the build, health, hub origin, local entry and log folder — no credential", () => {
  const text = diagnosticsText({
    version: "9.9.9",
    electronVersion: "45.6.1",
    health: "running",
    hubOrigin: "https://console.saisi.online/",
    hubSource: "session",
    localEntry: "http://127.0.0.1:7737/",
    logFolder: "C:\\Users\\op\\AppData\\Local\\Summrise",
  });
  assert.match(text, /^Summrise shell 9\.9\.9 \(Electron 45\.6\.1\)\n/);
  assert.match(text, /Health: running\n/);
  assert.match(text, /Hub origin: https:\/\/console\.saisi\.online\/\n/);
  assert.match(text, /Local entry: http:\/\/127\.0\.0\.1:7737\/\n/);
  assert.match(text, /Shell log folder: .*Summrise\n$/);
  assert.doesNotMatch(text, /token|authorization|credential|SUMMRISE_CONSOLE_URL|console\.json|^Console:/im);

  const bare = diagnosticsText({ localEntry: "http://127.0.0.1:7737/", logFolder: "/tmp/x" });
  assert.match(bare, /Hub origin: Not configured; local entry only\n/);
  assert.match(bare, /Local entry: http:\/\/127\.0\.0\.1:7737\/\n/);
});

test("the about text names the build, the hub origin and the local entry", () => {
  const text = aboutText({
    version: "9.9.9",
    electronVersion: "45.6.1",
    hubOrigin: "https://console.saisi.online/",
    localEntry: "http://127.0.0.1:7737/",
    logFolder: "C:\\Users\\op\\AppData\\Local\\Summrise",
  });
  assert.match(text, /^Summrise 9\.9\.9 \(Electron 45\.6\.1\)\n\n/);
  assert.match(text, /Hub origin: https:\/\/console\.saisi\.online\/\n/);
  assert.match(text, /Local entry on this machine: http:\/\/127\.0\.0\.1:7737\/\n/);
  assert.match(text, /device service runs separately/);

  const unconfigured = aboutText({ localEntry: "http://127.0.0.1:18090/", logFolder: "/tmp/x" });
  assert.match(unconfigured, /Hub origin: Not configured; local entry only\n/);
  assert.match(unconfigured, /Local entry on this machine: http:\/\/127\.0\.0\.1:18090\/\n/);
});

test("the hub-origin label names the origin or says the local entry is the only target", () => {
  assert.equal(hubOriginLabel("https://console.saisi.online/"), "https://console.saisi.online/");
  assert.equal(hubOriginLabel(null), "Not configured; local entry only");
  assert.equal(hubOriginLabel(""), "Not configured; local entry only");
});

test("the log folder follows LOCALAPPDATA, else the caller's userData", () => {
  assert.equal(
    shellLogFolder({ LOCALAPPDATA: "C:\\Users\\op\\AppData\\Local" }, "ignored"),
    join("C:\\Users\\op\\AppData\\Local", "Summrise"),
  );
  assert.equal(shellLogFolder({}, "/home/op/.config/SummriseDesktop"), "/home/op/.config/SummriseDesktop");
});
