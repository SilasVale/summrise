"use strict";
// The application menu's diagnostics/About texts and the desktop data folder.
//
// LOCAL-FIRST (2026-12-17): the desktop loads this machine's local entry only; there is no hub or
// public-console origin to name. Diagnostics and About carry the build, the last health observation,
// the local entry and the desktop data folder — no credential, no token, no origin that is not on
// this machine.
//
// THE DATA FOLDER: `%LOCALAPPDATA%\Summrise` holds `desktop-window.json`; this host writes no log
// file of its own. Non-Windows installs fall back to Electron's userData dir.
const path = require("path");
const os = require("os");

/** The desktop data folder: `%LOCALAPPDATA%\Summrise` (where `desktop-window.json` lives), else
 *  Electron's userData dir (where this host's own support files would go). */
function desktopDataFolder(env = process.env, userData = "") {
  if (env.LOCALAPPDATA) return path.join(env.LOCALAPPDATA, "Summrise");
  if (userData) return userData;
  return path.join(os.homedir(), ".summrise");
}

/** The text the application menu's diagnostics row copies: the desktop build, the last health
 *  answer, the local entry and the desktop data folder. No token, no grant, no device identity.
 *  The last line names the FOLDER, not a file: this host writes no log file. */
function diagnosticsText(facts) {
  const version = facts && facts.version ? facts.version : "unknown";
  const electron = facts && facts.electronVersion ? ` (Electron ${facts.electronVersion})` : "";
  const health = facts && facts.health ? facts.health : "unknown";
  const local = (facts && (facts.localEntry || facts.localUrl)) || "";
  return (
    `Summrise desktop ${version}${electron}\n` +
    `Health: ${health}\n` +
    `Local entry: ${local}\n` +
    `Desktop data folder: ${(facts && facts.dataFolder) || ""}\n`
  );
}

/** The About box text. It names the build, the local entry and the desktop data folder; main.ts
 *  reads the device token for tray facts, so no credential clause is promised. */
function aboutText(facts) {
  const version = facts && facts.version ? facts.version : "unknown";
  const electron = facts && facts.electronVersion ? ` (Electron ${facts.electronVersion})` : "";
  const local = (facts && (facts.localEntry || facts.localUrl)) || "";
  return (
    `Summrise ${version}${electron}\n\n` +
    `Local entry on this machine: ${local}\n` +
    `Desktop data folder: ${(facts && facts.dataFolder) || ""}\n\n` +
    "Quitting closes this tray and window. The device service runs separately; " +
    "updates arrive through the Summrise setup."
  );
}

module.exports = {
  desktopDataFolder,
  diagnosticsText,
  aboutText,
};
