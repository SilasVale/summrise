"use strict";
// The tray's diagnostics/About texts and the shell log folder, in degraded Electron form.
//
// G7 replaced the remote-console probe with a configured HUB ORIGIN and a LOCAL ENTRY: the main
// window loads the hub first and falls back to this machine's local entry; the diagnostics and
// About box name both, so an operator can see what this window will open and where the hub is
// recorded (or that none is configured). The old console URL / console-file source and the
// system-browser door are gone — there is no remote-console probe in this host.
//
// DEGRADED, deliberately (route-A scope — see the delivery report's trade-offs):
//   * This host writes NO `shell.log`; the folder named here is `%LOCALAPPDATA%\Summrise` —
//     where the fallback Rust shell (`--panel`) writes its log — so the entry stays truthful
//     while the fallback exists. Non-Windows installs fall back to Electron's userData dir.
//   * Diagnostics/About carry no credential and no token, exactly as the Rust versions do.
const path = require("path");
const os = require("os");

/** The hub-origin label shared by diagnostics and About. */
function hubOriginLabel(hubOrigin) {
  return hubOrigin || "Not configured; local entry only";
}

/** The folder the shell log lives in: `%LOCALAPPDATA%\Summrise` where the Rust shell writes
 *  `shell.log`, else Electron's userData dir (where this host's own support files would go). */
function shellLogFolder(env = process.env, userData = "") {
  if (env.LOCALAPPDATA) return path.join(env.LOCALAPPDATA, "Summrise");
  if (userData) return userData;
  return path.join(os.homedir(), ".summrise");
}

/** The text the tray's diagnostics row copies: the shell build, the last health answer, the hub
 *  origin, the local entry and the log folder. No token, no grant, no device identity. The last
 *  line names the FOLDER, not a file: this host writes no shell.log. */
function diagnosticsText(facts) {
  const version = facts && facts.version ? facts.version : "unknown";
  const electron = facts && facts.electronVersion ? ` (Electron ${facts.electronVersion})` : "";
  const health = facts && facts.health ? facts.health : "unknown";
  const local = (facts && (facts.localEntry || facts.localUrl)) || "";
  return (
    `Summrise shell ${version}${electron}\n` +
    `Health: ${health}\n` +
    `Hub origin: ${hubOriginLabel(facts && facts.hubOrigin)}\n` +
    `Local entry: ${local}\n` +
    `Shell log folder: ${(facts && facts.logFolder) || ""}\n`
  );
}

/** The About box text (the Rust `show_about`, minus the credential clause this host cannot
 *  promise: main.ts reads the device token for tray facts). */
function aboutText(facts) {
  const version = facts && facts.version ? facts.version : "unknown";
  const electron = facts && facts.electronVersion ? ` (Electron ${facts.electronVersion})` : "";
  const local = (facts && (facts.localEntry || facts.localUrl)) || "";
  return (
    `Summrise ${version}${electron}\n\n` +
    `Hub origin: ${hubOriginLabel(facts && facts.hubOrigin)}\n` +
    `Local entry on this machine: ${local}\n` +
    `Shell log folder: ${(facts && facts.logFolder) || ""}\n\n` +
    "Quitting closes this tray and window. The device service runs separately; " +
    "updates arrive through the Summrise setup."
  );
}

module.exports = {
  hubOriginLabel,
  shellLogFolder,
  diagnosticsText,
  aboutText,
};
