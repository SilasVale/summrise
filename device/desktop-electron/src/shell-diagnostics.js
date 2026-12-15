"use strict";
// The tray's diagnostics/About texts and the desktop data folder.
//
// G7 replaced the remote-console probe with a configured HUB ORIGIN and a LOCAL ENTRY: the main
// window loads the hub first and falls back to this machine's local entry; the diagnostics and
// About box name both, so an operator can see what this window will open and where the hub is
// recorded (or that none is configured). The old console URL / console-file source and the
// system-browser door are gone — there is no remote-console probe in this host.
//
// THE DATA FOLDER: `%LOCALAPPDATA%\Summrise` holds `desktop-window.json`; this host writes no log
// file of its own. Non-Windows installs fall back to Electron's userData dir. Diagnostics/About
// carry no credential and no token.
const path = require("path");
const os = require("os");

/** The hub-origin label shared by diagnostics and About. */
function hubOriginLabel(hubOrigin) {
  return hubOrigin || "Not configured; local entry only";
}

/** The desktop data folder: `%LOCALAPPDATA%\Summrise` (where `desktop-window.json` lives), else
 *  Electron's userData dir (where this host's own support files would go). */
function desktopDataFolder(env = process.env, userData = "") {
  if (env.LOCALAPPDATA) return path.join(env.LOCALAPPDATA, "Summrise");
  if (userData) return userData;
  return path.join(os.homedir(), ".summrise");
}

/** The text the tray's diagnostics row copies: the desktop build, the last health answer, the hub
 *  origin, the local entry and the desktop data folder. No token, no grant, no device identity.
 *  The last line names the FOLDER, not a file: this host writes no log file. */
function diagnosticsText(facts) {
  const version = facts && facts.version ? facts.version : "unknown";
  const electron = facts && facts.electronVersion ? ` (Electron ${facts.electronVersion})` : "";
  const health = facts && facts.health ? facts.health : "unknown";
  const local = (facts && (facts.localEntry || facts.localUrl)) || "";
  return (
    `Summrise desktop ${version}${electron}\n` +
    `Health: ${health}\n` +
    `Hub origin: ${hubOriginLabel(facts && facts.hubOrigin)}\n` +
    `Local entry: ${local}\n` +
    `Desktop data folder: ${(facts && facts.dataFolder) || ""}\n`
  );
}

/** The About box text. It names the build, the hub origin, the local entry and the desktop data
 *  folder; main.ts reads the device token for tray facts, so no credential clause is promised. */
function aboutText(facts) {
  const version = facts && facts.version ? facts.version : "unknown";
  const electron = facts && facts.electronVersion ? ` (Electron ${facts.electronVersion})` : "";
  const local = (facts && (facts.localEntry || facts.localUrl)) || "";
  return (
    `Summrise ${version}${electron}\n\n` +
    `Hub origin: ${hubOriginLabel(facts && facts.hubOrigin)}\n` +
    `Local entry on this machine: ${local}\n` +
    `Desktop data folder: ${(facts && facts.dataFolder) || ""}\n\n` +
    "Quitting closes this tray and window. The device service runs separately; " +
    "updates arrive through the Summrise setup."
  );
}

module.exports = {
  hubOriginLabel,
  desktopDataFolder,
  diagnosticsText,
  aboutText,
};
