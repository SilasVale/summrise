// THE DIAGNOSTICS/ABOUT TEXTS AND THE DESKTOP DATA FOLDER (local-first): the local entry and the
// desktop data folder, never a hub/public-console origin and never a credential. The Help menu rows
// in the application menu quote these texts; the folder row names `%LOCALAPPDATA%\Summrise`, where
// desktop-window.json lives, and this host writes no log file of its own.
import test from "node:test";
import assert from "node:assert/strict";
import { join } from "node:path";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const {
  desktopDataFolder,
  diagnosticsText,
  aboutText,
} = require("../src/shell-diagnostics.js");

test("the diagnostics copy carries the build, health, local entry and data folder — no credential", () => {
  const text = diagnosticsText({
    version: "9.9.9",
    electronVersion: "45.6.1",
    health: "running",
    localEntry: "http://127.0.0.1:7737/",
    dataFolder: "C:\\Users\\op\\AppData\\Local\\Summrise",
  });
  assert.match(text, /^Summrise desktop 9\.9\.9 \(Electron 45\.6\.1\)\n/);
  assert.match(text, /Health: running\n/);
  assert.match(text, /Local entry: http:\/\/127\.0\.0\.1:7737\/\n/);
  assert.match(text, /Desktop data folder: .*Summrise\n$/);
  assert.doesNotMatch(text, /token|authorization|credential|SUMMRISE_CONSOLE_URL|console\.json|^Console:/im);
  assert.doesNotMatch(text, /hub|console\.saisi\.online/i, "no hub/public-console origin is named");

  const bare = diagnosticsText({ localEntry: "http://127.0.0.1:7737/", dataFolder: "/tmp/x" });
  assert.match(bare, /Health: unknown\n/);
  assert.match(bare, /Local entry: http:\/\/127\.0\.0\.1:7737\/\n/);
});

test("the about text names the build, the local entry and the data folder", () => {
  const text = aboutText({
    version: "9.9.9",
    electronVersion: "45.6.1",
    localEntry: "http://127.0.0.1:7737/",
    dataFolder: "C:\\Users\\op\\AppData\\Local\\Summrise",
  });
  assert.match(text, /^Summrise 9\.9\.9 \(Electron 45\.6\.1\)\n\n/);
  assert.match(text, /Local entry on this machine: http:\/\/127\.0\.0\.1:7737\/\n/);
  assert.match(text, /Desktop data folder: .*Summrise\n/);
  assert.match(text, /device service runs separately/);
  assert.doesNotMatch(text, /hub|console\.saisi\.online/i, "no hub/public-console origin is named");

  const unconfigured = aboutText({ localEntry: "http://127.0.0.1:18090/", dataFolder: "/tmp/x" });
  assert.match(unconfigured, /Local entry on this machine: http:\/\/127\.0\.0\.1:18090\/\n/);
});

test("the desktop data folder follows LOCALAPPDATA, else the caller's userData", () => {
  assert.equal(
    desktopDataFolder({ LOCALAPPDATA: "C:\\Users\\op\\AppData\\Local" }, "ignored"),
    join("C:\\Users\\op\\AppData\\Local", "Summrise"),
  );
  assert.equal(desktopDataFolder({}, "/home/op/.config/SummriseDesktop"), "/home/op/.config/SummriseDesktop");
});
