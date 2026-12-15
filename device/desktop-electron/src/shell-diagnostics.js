"use strict";
// The Rust shell's diagnostics trio, in degraded Electron form.
//
// The Rust shell (`device/shell`) resolves which page a window opens by probing a configured
// remote console (`src/console.rs`): `SUMMRISE_CONSOLE_URL`, else `<data>/console.json`'s `url`,
// else the product default — and falls back to the device-local page when nothing answers. Its
// tray also copies shell diagnostics and opens About / the log folder (`app/clipboard.rs`,
// `app/about.rs`, `app/tray.rs`).
//
// DEGRADED here, deliberately (route-A scope — see the delivery report's trade-offs):
//   * The console opens in the SYSTEM BROWSER (`shell.openExternal` in main.ts), never inside
//     the main window: that window's will-navigate/tripwire admit only the device origin, and
//     admitting a remote origin is a separate security decision, not a restore edit.
//   * The probe is ONE bounded TCP connect (900 ms, the Rust shell's budget) instead of the
//     Rust shell's "first four resolved addresses": `net.connect` resolves and tries addresses
//     itself, so the bound is the timeout, not an address count.
//   * This host writes NO `shell.log`; the folder named here is `%LOCALAPPDATA%\Summrise` —
//     where the fallback Rust shell (`--panel`) writes its log — so the entry stays truthful
//     while the fallback exists. Non-Windows installs fall back to Electron's userData dir.
//   * Diagnostics/About carry no credential and no token, exactly as the Rust versions do.
//
// RESOLUTION MIRRORS `device/shell/src/console.rs` case for case: an env value that is present
// (even empty) decides alone — empty or non-http(s) means "no console here"; a console.json
// that names no `url` (mesh-only link) or cannot be read/parsed also means no console; only a
// MISSING file falls through to the product default. The default is still probed before use, so
// a stale default ends at the local page rather than an error page.
const fs = require("fs");
const net = require("net");
const path = require("path");

const DEFAULT_CONSOLE_URL = "http://100.74.250.98:7736/";
const CONSOLE_ENV = "SUMMRISE_CONSOLE_URL";
const CONSOLE_FILE = "console.json";
const PROBE_TIMEOUT_MS = 900;

/** A trimmed http(s) URL with a host and a usable port, or null. `file:`/`javascript:` targets
 *  and empty values are "no console", never a window target (the Rust shell's rule). */
function validateConsoleUrl(value) {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  if (trimmed === "") return null;
  let url;
  try {
    url = new URL(trimmed);
  } catch {
    return null;
  }
  if (url.protocol !== "http:" && url.protocol !== "https:") return null;
  if (url.hostname === "") return null;
  if (url.port !== "" && Number.parseInt(url.port, 10) === 0) return null;
  return trimmed;
}

/** What `<data>/console.json` says: named (a url), unnamed (a link with no url), or unreadable
 *  (not JSON, or not an object). Absence is the caller's case — see `readConsoleFile`. */
function parseConsoleFile(text) {
  let value;
  try {
    value = JSON.parse(text);
  } catch {
    return { state: "unreadable" };
  }
  if (value === null || typeof value !== "object" || Array.isArray(value)) {
    return { state: "unreadable" };
  }
  const url = value.url;
  if (typeof url === "string" && url.trim() !== "") return { state: "named", url };
  return { state: "unnamed" };
}

/** `<data>/console.json` with `<data>` resolved as `device-port.js` resolves it: `SUMMRISE_DATA`,
 *  else `%ProgramData%\Summrise`. The Rust shell hardcodes `C:\ProgramData\Summrise`; the
 *  Electron roots already honor `ProgramData`, and this follows them. */
function consoleFilePath(env = process.env) {
  const programData = env.ProgramData || env.PROGRAMDATA || "C:\\ProgramData";
  const data = env.SUMMRISE_DATA || path.join(programData, "Summrise");
  return path.join(data, CONSOLE_FILE);
}

/** The console file's state: `{state:"absent"}` when no file exists — the one case that selects
 *  the product default — a parse result when it was read, `{state:"unreadable"}` otherwise. */
function readConsoleFile(env = process.env) {
  let text;
  try {
    text = fs.readFileSync(consoleFilePath(env), "utf8");
  } catch (error) {
    return error && error.code === "ENOENT" ? { state: "absent" } : { state: "unreadable" };
  }
  return parseConsoleFile(text);
}

/** The configured console URL or null, from an already-read env value and file state — the pure
 *  half of the Rust shell's `configured()`, split so tests need no filesystem or environment. */
function configuredConsole(envValue, file) {
  if (envValue !== undefined) return validateConsoleUrl(envValue);
  if (!file || file.state === "absent") return DEFAULT_CONSOLE_URL;
  if (file.state === "named") return validateConsoleUrl(file.url);
  return null;
}

/** Read at each use rather than cached: enrollment can name a console after launch, and a stale
 *  decision is exactly the failure the fallback exists to remove. */
function resolveConfiguredConsole(env = process.env) {
  return configuredConsole(env[CONSOLE_ENV], readConsoleFile(env));
}

/** The console this process is configured to use, in words (the Rust About box's label). */
function consoleLabel(consoleUrl) {
  return consoleUrl || "Not configured; opens the local page";
}

/** The choice, separated from the probe so it can be tested on any host (the Rust `choose`). */
function chooseConsoleTarget(consoleUrl, reachable, localUrl) {
  return consoleUrl && reachable ? consoleUrl : localUrl;
}

/** Whether something accepts a TCP connection at the console's authority within the budget. A
 *  malformed or non-http(s) URL is unreachable by definition. */
function probeTcp(url, timeoutMs = PROBE_TIMEOUT_MS) {
  return new Promise((resolve) => {
    let target;
    try {
      target = new URL(url);
    } catch {
      resolve(false);
      return;
    }
    if (target.protocol !== "http:" && target.protocol !== "https:") {
      resolve(false);
      return;
    }
    const port = target.port === ""
      ? (target.protocol === "https:" ? 443 : 80)
      : Number.parseInt(target.port, 10);
    if (target.hostname === "" || !Number.isInteger(port) || port <= 0 || port > 65535) {
      resolve(false);
      return;
    }
    let settled = false;
    const socket = net.connect({ host: target.hostname, port });
    const done = (reachable) => {
      if (settled) return;
      settled = true;
      socket.destroy();
      resolve(reachable);
    };
    socket.setTimeout(timeoutMs, () => done(false));
    socket.once("connect", () => done(true));
    socket.once("error", () => done(false));
  });
}

/** The folder the shell log lives in: `%LOCALAPPDATA%\Summrise` where the Rust shell writes
 *  `shell.log`, else Electron's userData dir (where this host's own support files would go). */
function shellLogFolder(env = process.env, userData = "") {
  if (env.LOCALAPPDATA) return path.join(env.LOCALAPPDATA, "Summrise");
  if (userData) return userData;
  return path.join(require("os").homedir(), ".summrise");
}

/** The text the tray's diagnostics row copies: the shell build, the last health answer, the two
 *  addresses and the log folder. No token, no grant, no device identity (the Rust copy's rule).
 *  The last line names the FOLDER, not a file: this host writes no shell.log. */
function diagnosticsText(facts) {
  const version = facts && facts.version ? facts.version : "unknown";
  const electron = facts && facts.electronVersion ? ` (Electron ${facts.electronVersion})` : "";
  const health = facts && facts.health ? facts.health : "unknown";
  return (
    `Summrise shell ${version}${electron}\n` +
    `Health: ${health}\n` +
    `Console: ${consoleLabel(facts && facts.consoleUrl)}\n` +
    `Local page: ${(facts && facts.localUrl) || ""}\n` +
    `Shell log folder: ${(facts && facts.logFolder) || ""}\n`
  );
}

/** The About box text (the Rust `show_about`, minus the credential clause this host cannot
 *  promise: main.ts reads the device token for tray facts). */
function aboutText(facts) {
  const version = facts && facts.version ? facts.version : "unknown";
  const electron = facts && facts.electronVersion ? ` (Electron ${facts.electronVersion})` : "";
  return (
    `Summrise ${version}${electron}\n\n` +
    `Console: ${consoleLabel(facts && facts.consoleUrl)}\n` +
    `Local page on this device: ${(facts && facts.localUrl) || ""}\n` +
    `Shell log folder: ${(facts && facts.logFolder) || ""}\n\n` +
    "Quitting closes this tray and window. The device service runs separately; " +
    "updates arrive through the Summrise setup."
  );
}

module.exports = {
  DEFAULT_CONSOLE_URL,
  CONSOLE_ENV,
  CONSOLE_FILE,
  PROBE_TIMEOUT_MS,
  validateConsoleUrl,
  parseConsoleFile,
  consoleFilePath,
  readConsoleFile,
  configuredConsole,
  resolveConfiguredConsole,
  consoleLabel,
  chooseConsoleTarget,
  probeTcp,
  shellLogFolder,
  diagnosticsText,
  aboutText,
};
