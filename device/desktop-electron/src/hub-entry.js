"use strict";
// WHICH ENTRY THE MAIN WINDOW LOADS, AND WHICH DOCUMENTS IT MAY KEEP (local-first, 2026-12-17).
//
// Summrise is local-first: opening the desktop app always opens THIS machine's local entry
// (`http://127.0.0.1:<SUMMRISE_PORT>/`; 7737 by default, 18090 on the published canary). There is no
// hub-origin precedence, no public console origin and no login page in the desktop runtime: when the
// local entry answers the window loads it, and when it does not the window shows the static
// `offline.html` until it does. Group state reaches the page through the local device, never through a
// second browser origin.
//
// This module owns the pure decisions: origin validation, the local-entry port resolution, the
// local-or-offline target choice and the local document tripwire. It needs no Electron import
// (fs/path/url only), so `node --test` pins every table without a window. `main.ts` owns WHEN they run.
//
// DOCUMENT ALLOWLIST: local `/` and `/app` only. `/console-app*` is retired and never admitted;
// `/next`, `/session`, `/health`, `/auth`, `/logout` and `/entry/identity` are not documents (they are
// hub-entry/login routes or XHR endpoints, and the local page never asks for them).
const DEFAULT_LOCAL_PORT = 7737;
const LOCAL_PORT_ENV = "SUMMRISE_PORT";
/** Entry paths admitted as MAIN-FRAME documents. Order is documentation only; membership is exact. */
const LOCAL_DOCUMENT_PATHS = Object.freeze(["/", "/app"]);

function finitePort(value) {
  const n = typeof value === "number" ? value : Number.parseInt(String(value).trim(), 10);
  return Number.isInteger(n) && n > 0 && n < 65536 ? n : null;
}

/** A bare http(s) ORIGIN (no path, query, fragment or userinfo), canonicalized with a trailing
 *  slash, or null. `http://127.0.0.1:7737` and `http://127.0.0.1:7737/` both become
 *  `http://127.0.0.1:7737/`; `/app`, `?x`, `#x`, `user@host`, `file:` and `javascript:` are
 *  refused. Lookalike HOSTS are valid origins in the abstract — the tripwire refuses them by
 *  comparing parsed origins against the local entry. */
function validateOrigin(value) {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  if (trimmed === "") return null;
  // A raw `?` or `#` is a query/fragment even when empty; an origin is not a page.
  if (trimmed.includes("?") || trimmed.includes("#")) return null;
  let url;
  try {
    url = new URL(trimmed);
  } catch {
    return null;
  }
  if (url.protocol !== "http:" && url.protocol !== "https:") return null;
  if (url.hostname === "") return null;
  if (url.username !== "" || url.password !== "") return null;
  if (url.pathname !== "/") return null;
  return `${url.origin}/`;
}

function parsedPage(url) {
  let page;
  try {
    page = new URL(url);
  } catch {
    return null;
  }
  if (page.username !== "" || page.password !== "") return null;
  return page;
}

function parsedBase(base) {
  let parsed;
  try {
    parsed = new URL(base);
  } catch {
    return null;
  }
  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return null;
  if (parsed.username !== "" || parsed.password !== "") return null;
  if (parsed.hostname === "") return null;
  return parsed;
}

/** Whether `url` is a main-frame DOCUMENT on this machine's local entry. Local paths are `/` and
 *  `/app` only: `/next` is a retired hub-entry redirect and stays refused here, and `/console-app*`
 *  is retired. Origin equality is parsed (host/port/protocol), userinfo is refused, and query/hash
 *  are allowed on a document. */
function isLocalEntryPage(url, agentBase) {
  const base = parsedBase(agentBase);
  if (!base) return false;
  const page = parsedPage(url);
  if (!page) return false;
  if (page.origin !== base.origin) return false;
  return LOCAL_DOCUMENT_PATHS.includes(page.pathname);
}

/** The main-frame allowlist: this machine's local entry documents only. Offline `file:` pages are
 *  admitted separately by the host. `origins` keeps the object shape so call sites read as an
 *  allowlist even though only one origin is admitted. */
function isAdmittedEntryPage(url, { agentBase } = {}) {
  return isLocalEntryPage(url, agentBase);
}

/** The local entry base: `http://127.0.0.1:<port>/`. The port follows the device's own precedence:
 *  `SUMMRISE_PORT` (non-zero, valid) > the device's written `device.port` > `config.yaml`'s
 *  `server.port` (pre-first-run boot) > 7737. Never 18080-by-default and never the retired hub-entry
 *  listener 7736. `devicePortFile` is the already-read number from `device-port.js`. */
function localEntryBase({ env = process.env, configPort, devicePortFile, defaultPort = DEFAULT_LOCAL_PORT } = {}) {
  let port = null;
  if (env && typeof env[LOCAL_PORT_ENV] === "string") port = finitePort(env[LOCAL_PORT_ENV]);
  if (port === null && devicePortFile !== undefined && devicePortFile !== null) port = finitePort(devicePortFile);
  if (port === null && configPort !== undefined && configPort !== null) port = finitePort(configPort);
  if (port === null) port = finitePort(defaultPort) || DEFAULT_LOCAL_PORT;
  return `http://127.0.0.1:${port}/`;
}

/** The local-first target: this machine's local entry when it answers, else the static offline page.
 *  There is no second origin to prefer; `localBase` is the resolved local entry (default 7737 for
 *  pure callers). */
function chooseEntryTarget({ localReachable, localBase } = {}) {
  if (localReachable === true) {
    const base = parsedBase(localBase);
    return { kind: "local", url: base ? `${base.origin}/` : `http://127.0.0.1:${DEFAULT_LOCAL_PORT}/` };
  }
  return { kind: "offline" };
}

module.exports = {
  DEFAULT_LOCAL_PORT,
  LOCAL_PORT_ENV,
  LOCAL_DOCUMENT_PATHS,
  validateOrigin,
  isLocalEntryPage,
  isAdmittedEntryPage,
  localEntryBase,
  chooseEntryTarget,
};
