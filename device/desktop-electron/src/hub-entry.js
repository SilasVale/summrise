"use strict";
// WHICH ORIGIN THE MAIN WINDOW LOADS, AND WHICH DOCUMENTS IT MAY KEEP (G7).
//
// The window opens the product hub first (`https://console.saisi.online/` by deployment record) and
// falls back to this machine's local entry (`http://127.0.0.1:<SUMMRISE_PORT>/`; 7737 by default,
// 18090 on the published canary). The local entry is LOCAL SCOPE on every machine, including the
// hub host: no sign-in, no fleet/control and no cross-device reach. It is never the hub-entry
// listener (7736) — that listener serves the public origin behind the reverse proxy.
//
// This module owns the pure decisions: origin validation, the configured-origin precedence, the
// local-entry port resolution, the hub probe, the three-way target choice and the document
// tripwire. It needs no Electron import (fs/path/url only), so `node --test` pins every table
// without a window. `main.ts` owns WHEN they run.
//
// PRECEDENCE (highest first): `--hub-origin` argv > `SUMMRISE_HUB_ORIGIN` env > local entry
// `GET /session` `hub_origin` (authoritative once the local entry answers) > `<install>\etc\
// hub-origin.txt` > `DEFAULT_HUB_ORIGIN`. A present-but-invalid explicit value (argv/env) is NOT
// configured and returns an error for the named log; it never falls through to another source and
// never crashes. Empty env is explicitly none. The local `/session` value and the file are both
// fail-closed when present-but-invalid: a broken recorded origin must not silently dial production.
//
// DOCUMENT ALLOWLIST: hub `/`, `/app` and (while the entry keeps the login-code redirect) `/next`;
// local `/`, `/app`. `/console-app*` is retired and never admitted; `/session`, `/health`,
// `POST /auth`, `POST /logout` and `/entry/identity` are XHR/subresource routes, not documents.
const fs = require("fs");
const path = require("path");

/** The deployment origin (`final-deploy-taskbook` §2.2 / hub-role-design §1.2): production hub at
 *  `https://console.saisi.online`. Staging canary uses `--hub-origin` or the recorded session/file
 *  value; this default is only for a node with no recorded hub origin. */
const DEFAULT_HUB_ORIGIN = "https://console.saisi.online/";
/** The device-local entry port when nothing overrides it (fleet convention since 2026-11-04). */
const DEFAULT_LOCAL_PORT = 7737;
const HUB_ORIGIN_ENV = "SUMMRISE_HUB_ORIGIN";
const HUB_ORIGIN_FILE = "hub-origin.txt";
const HUB_ORIGIN_FLAG = "--hub-origin";
const LOCAL_PORT_ENV = "SUMMRISE_PORT";
/** Entry paths admitted as MAIN-FRAME documents. Order is documentation only; membership is exact. */
const HUB_DOCUMENT_PATHS = Object.freeze(["/", "/app", "/next"]);
const LOCAL_DOCUMENT_PATHS = Object.freeze(["/", "/app"]);
const HUB_PROBE_TIMEOUT_MS = 2500;
const SESSION_PROBE_TIMEOUT_MS = 1500;

function finitePort(value) {
  const n = typeof value === "number" ? value : Number.parseInt(String(value).trim(), 10);
  return Number.isInteger(n) && n > 0 && n < 65536 ? n : null;
}

/** A bare http(s) ORIGIN (no path, query, fragment or userinfo), canonicalized with a trailing
 *  slash, or null. `https://console.saisi.online` and `https://console.saisi.online/` both become
 *  `https://console.saisi.online/`; `/app`, `?x`, `#x`, `user@host`, `file:` and `javascript:` are
 *  refused. Lookalike HOSTS are valid origins in the abstract — the tripwire refuses them by
 *  comparing parsed origins against the configured one. */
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

/** Whether `url` is a main-frame DOCUMENT on the configured hub origin. Origin equality is parsed
 *  (host/port/protocol), userinfo is refused, and the pathname must be exactly one of `/`, `/app`,
 *  `/next`. Query/hash are allowed on a document (the login-code redirect carries one); every
 *  non-document route (`/session`, `/health`, `/auth`, `/logout`, `/entry/identity`) and the
 *  retired `/console-app*` are refused. */
function isHubEntryPage(url, hubOrigin) {
  const origin = validateOrigin(hubOrigin);
  if (!origin) return false;
  const page = parsedPage(url);
  if (!page) return false;
  if (page.origin !== new URL(origin).origin) return false;
  return HUB_DOCUMENT_PATHS.includes(page.pathname);
}

/** Whether `url` is a main-frame DOCUMENT on this machine's local entry. Local paths are `/` and
 *  `/app` only: `/next` is a hub-entry redirect and stays refused here, and `/console-app*` is
 *  retired on both. */
function isLocalEntryPage(url, agentBase) {
  const base = parsedBase(agentBase);
  if (!base) return false;
  const page = parsedPage(url);
  if (!page) return false;
  if (page.origin !== base.origin) return false;
  return LOCAL_DOCUMENT_PATHS.includes(page.pathname);
}

/** The main-frame allowlist: hub documents (when a hub origin is configured) plus local documents.
 *  Offline `file:` pages are admitted separately by the host. */
function isAdmittedEntryPage(url, { hubOrigin, agentBase } = {}) {
  return isHubEntryPage(url, hubOrigin) || isLocalEntryPage(url, agentBase);
}

/** The hub liveness URL: `GET <origin>/health` (2xx JSON). A host record, not a page. */
function hubProbeUrl(origin) {
  const canonical = validateOrigin(origin);
  return canonical ? `${canonical}health` : "";
}

/** Parse the `--hub-origin` acceptance/debug flag. The LAST occurrence wins; a missing value (end
 *  of argv or the next `--flag`) is an explicit error, not an empty origin. */
function parseHubOriginArg(argv = []) {
  let present = false;
  let value;
  let error;
  const args = Array.isArray(argv) ? argv : [];
  for (let i = 0; i < args.length; i += 1) {
    const arg = args[i];
    if (typeof arg !== "string") continue;
    if (arg === HUB_ORIGIN_FLAG) {
      present = true;
      const next = args[i + 1];
      if (typeof next !== "string" || next.startsWith("--")) {
        value = undefined;
        error = `${HUB_ORIGIN_FLAG} requires a URL`;
      } else {
        value = next;
        error = undefined;
        i += 1;
      }
    } else if (arg.startsWith(`${HUB_ORIGIN_FLAG}=`)) {
      present = true;
      value = arg.slice(HUB_ORIGIN_FLAG.length + 1);
      error = undefined;
    }
  }
  return { present, value, error };
}

/** Read `<install>\etc\hub-origin.txt`: one trimmed origin line. Missing or empty is `absent`
 *  (unknown, so the next source decides); a non-empty invalid value is `invalid` (fail closed).
 *  `installRoot` is passed by `main.ts`; tests may pass `env.SUMMRISE_HUB_ORIGIN_FILE` instead. */
function readHubOriginFile(env = process.env, installRoot = "") {
  let file = "";
  if (env && typeof env.SUMMRISE_HUB_ORIGIN_FILE === "string" && env.SUMMRISE_HUB_ORIGIN_FILE !== "") {
    file = env.SUMMRISE_HUB_ORIGIN_FILE;
  } else {
    const root = installRoot || (env && env.SUMMRISE_INSTALL_ROOT) || "";
    if (root === "") return { state: "absent" };
    file = path.join(root, "etc", HUB_ORIGIN_FILE);
  }
  let text;
  try {
    text = fs.readFileSync(file, "utf8");
  } catch (error) {
    if (error && error.code === "ENOENT") return { state: "absent" };
    return { state: "unreadable", error: `${file}: ${error && error.message ? error.message : String(error)}` };
  }
  const trimmed = text.trim();
  if (trimmed === "") return { state: "absent" };
  const origin = validateOrigin(trimmed);
  if (!origin) {
    return { state: "invalid", raw: trimmed, error: `${file}: not a bare http(s) origin: ${JSON.stringify(trimmed)}` };
  }
  return { state: "named", origin };
}

/** `GET <local-entry>/session` and its optional `hub_origin`. Never throws and never sends
 *  credentials. Returns `{state:"named", origin}` (valid absolute http(s) origin), `{state:"absent"}`
 *  (the entry answered without `hub_origin`), `{state:"invalid", raw, error}` (the entry named a
 *  value that is not a bare origin — fail closed) or `{state:"unreachable", error}` (no usable
 *  answer; the caller falls through to the file/default). */
async function readLocalSessionHubOrigin(localBase, options = {}) {
  const fetchImpl = options && Object.prototype.hasOwnProperty.call(options, "fetchImpl")
    ? options.fetchImpl
    : globalThis.fetch;
  const timeoutMs = options && Number.isFinite(options.timeoutMs) ? options.timeoutMs : SESSION_PROBE_TIMEOUT_MS;
  if (typeof fetchImpl !== "function") return { state: "unreachable", error: "fetch is unavailable" };
  const base = parsedBase(localBase);
  if (!base) return { state: "unreachable", error: `not a local entry base: ${JSON.stringify(localBase)}` };
  const url = `${base.origin}/session`;
  let timer;
  let controller;
  try {
    controller = typeof AbortController === "function" ? new AbortController() : undefined;
    const timeout = new Promise((resolve) => {
      timer = setTimeout(() => {
        try { controller && controller.abort(); } catch { /* already settled */ }
        resolve({ state: "unreachable", error: `GET ${url} timed out after ${timeoutMs} ms` });
      }, timeoutMs);
    });
    const request = Promise.resolve()
      .then(() => fetchImpl(url, {
        signal: controller && controller.signal,
        credentials: "omit",
        redirect: "manual",
        headers: { accept: "application/json" },
      }))
      .then(async (response) => {
        if (!response || response.redirected === true) {
          return { state: "unreachable", error: `GET ${url}: redirect or no response` };
        }
        const status = typeof response.status === "number" ? response.status : (response.ok === true ? 200 : 0);
        if (response.ok !== true && !(status >= 200 && status < 300)) {
          return { state: "unreachable", error: `GET ${url}: HTTP ${status}` };
        }
        let document;
        try {
          document = JSON.parse(await response.text());
        } catch (error) {
          return { state: "unreachable", error: `GET ${url}: not JSON: ${error && error.message ? error.message : String(error)}` };
        }
        if (document === null || typeof document !== "object" || Array.isArray(document)) {
          return { state: "unreachable", error: `GET ${url}: not a JSON object` };
        }
        if (!Object.prototype.hasOwnProperty.call(document, "hub_origin")) return { state: "absent" };
        const raw = document.hub_origin;
        if (raw === undefined || raw === null || raw === "") return { state: "absent" };
        if (typeof raw !== "string") {
          return { state: "invalid", raw, error: `GET ${url}: hub_origin is not a string` };
        }
        const origin = validateOrigin(raw);
        if (!origin) {
          return { state: "invalid", raw, error: `GET ${url}: hub_origin is not a bare http(s) origin: ${JSON.stringify(raw)}` };
        }
        return { state: "named", origin };
      })
      .catch((error) => ({
        state: "unreachable",
        error: `GET ${url}: ${error && error.message ? error.message : String(error)}`,
      }));
    return await Promise.race([request, timeout]);
  } finally {
    if (timer) clearTimeout(timer);
  }
}

/** Resolve the configured hub origin from the documented precedence. Pure: the caller supplies the
 *  already-read file and local-session answers (main reads them only when argv/env did not decide).
 *  `sessionHubOrigin` accepts the `readLocalSessionHubOrigin` result or a raw string for tests.
 *  Returns `{origin: string|null, source: "argv"|"env"|"session"|"file"|"default", error?}`. */
function resolveHubOrigin({ argv = [], env = process.env, sessionHubOrigin, fileState, productDefault = DEFAULT_HUB_ORIGIN } = {}) {
  const arg = parseHubOriginArg(argv);
  if (arg.present) {
    if (arg.error) return { origin: null, source: "argv", error: arg.error };
    const trimmed = typeof arg.value === "string" ? arg.value.trim() : "";
    if (trimmed === "") return { origin: null, source: "argv", error: `${HUB_ORIGIN_FLAG} is empty: hub entry disabled` };
    const origin = validateOrigin(trimmed);
    if (!origin) {
      return { origin: null, source: "argv", error: `${HUB_ORIGIN_FLAG} is not a bare http(s) origin: ${JSON.stringify(trimmed)}` };
    }
    return { origin, source: "argv" };
  }
  if (env && Object.prototype.hasOwnProperty.call(env, HUB_ORIGIN_ENV) && env[HUB_ORIGIN_ENV] !== undefined) {
    const raw = env[HUB_ORIGIN_ENV];
    const trimmed = typeof raw === "string" ? raw.trim() : "";
    if (trimmed === "") {
      return { origin: null, source: "env", error: `${HUB_ORIGIN_ENV} is present but empty: hub entry disabled` };
    }
    const origin = validateOrigin(trimmed);
    if (!origin) {
      return { origin: null, source: "env", error: `${HUB_ORIGIN_ENV} is not a bare http(s) origin: ${JSON.stringify(trimmed)}` };
    }
    return { origin, source: "env" };
  }
  // The local entry's /session answer: `named` is authoritative; `invalid` is fail-closed;
  // `absent`/`unreachable` (or a raw empty string) is unknown and falls through to the file.
  if (sessionHubOrigin !== undefined && sessionHubOrigin !== null) {
    let state = "unknown";
    let raw;
    let priorError;
    if (typeof sessionHubOrigin === "string") {
      if (sessionHubOrigin.trim() !== "") { state = "value"; raw = sessionHubOrigin; }
    } else if (typeof sessionHubOrigin === "object") {
      if (sessionHubOrigin.state === "named") { state = "value"; raw = sessionHubOrigin.origin; }
      else if (sessionHubOrigin.state === "invalid") { state = "invalid"; raw = sessionHubOrigin.raw; priorError = sessionHubOrigin.error; }
    }
    if (state === "invalid") {
      return { origin: null, source: "session", error: priorError || "local /session named an invalid hub_origin" };
    }
    if (state === "value") {
      const origin = validateOrigin(raw);
      if (!origin) {
        return { origin: null, source: "session", error: `local /session hub_origin is not a bare http(s) origin: ${JSON.stringify(raw)}` };
      }
      return { origin, source: "session" };
    }
  }
  if (fileState !== undefined && fileState !== null) {
    if (fileState.state === "named") {
      const origin = validateOrigin(fileState.origin);
      if (!origin) {
        return { origin: null, source: "file", error: `hub-origin.txt is not a bare http(s) origin: ${JSON.stringify(fileState.origin)}` };
      }
      return { origin, source: "file" };
    }
    if (fileState.state === "invalid") {
      return { origin: null, source: "file", error: fileState.error || "hub-origin.txt is invalid" };
    }
  }
  if (productDefault === null || productDefault === undefined) return { origin: null, source: "default" };
  const fallback = validateOrigin(productDefault);
  if (!fallback) {
    return { origin: null, source: "default", error: `product default is not a bare http(s) origin: ${JSON.stringify(productDefault)}` };
  }
  return { origin: fallback, source: "default" };
}

/** The local entry base: `http://127.0.0.1:<port>/`. The port follows the device's own precedence:
 *  `SUMMRISE_PORT` (non-zero, valid) > the device's written `device.port` > `config.yaml`'s
 *  `server.port` (pre-first-run boot) > 7737. Never 18080-by-default and never the hub-entry
 *  listener 7736. `devicePortFile` is the already-read number from `device-port.js`. */
function localEntryBase({ env = process.env, configPort, devicePortFile, defaultPort = DEFAULT_LOCAL_PORT } = {}) {
  let port = null;
  if (env && typeof env[LOCAL_PORT_ENV] === "string") port = finitePort(env[LOCAL_PORT_ENV]);
  if (port === null && devicePortFile !== undefined && devicePortFile !== null) port = finitePort(devicePortFile);
  if (port === null && configPort !== undefined && configPort !== null) port = finitePort(configPort);
  if (port === null) port = finitePort(defaultPort) || DEFAULT_LOCAL_PORT;
  return `http://127.0.0.1:${port}/`;
}

/** The three-way target: hub when configured AND reachable, else local when reachable, else the
 *  static offline page. `localBase` is the resolved local entry (default 7737 for pure callers). */
function chooseEntryTarget({ hubOrigin, hubReachable, localReachable, localBase } = {}) {
  const hub = validateOrigin(hubOrigin);
  if (hub && hubReachable === true) return { kind: "hub", url: hub };
  if (localReachable === true) {
    const base = parsedBase(localBase);
    return { kind: "local", url: base ? `${base.origin}/` : `http://127.0.0.1:${DEFAULT_LOCAL_PORT}/` };
  }
  return { kind: "offline" };
}

/** `GET <hub-origin>/health`, bounded and credential-free. True only for HTTP 2xx with a JSON
 *  object body, no redirect. TLS/DNS/timeout/5xx/non-JSON/redirect/throw all answer false; this
 *  function never throws and never rejects. */
function probeHub(origin, options = {}) {
  const canonical = validateOrigin(origin);
  const fetchImpl = options && Object.prototype.hasOwnProperty.call(options, "fetchImpl")
    ? options.fetchImpl
    : globalThis.fetch;
  const timeoutMs = options && Number.isFinite(options.timeoutMs) ? options.timeoutMs : HUB_PROBE_TIMEOUT_MS;
  if (!canonical || typeof fetchImpl !== "function") return Promise.resolve(false);
  return new Promise((resolve) => {
    let settled = false;
    let timer;
    const controller = typeof AbortController === "function" ? new AbortController() : undefined;
    const done = (ok) => {
      if (settled) return;
      settled = true;
      if (timer) clearTimeout(timer);
      resolve(ok);
    };
    timer = setTimeout(() => {
      try { controller && controller.abort(); } catch { /* already settled */ }
      done(false);
    }, timeoutMs);
    Promise.resolve()
      .then(() => fetchImpl(hubProbeUrl(canonical), {
        signal: controller && controller.signal,
        credentials: "omit",
        redirect: "manual",
        headers: { accept: "application/json" },
      }))
      .then(async (response) => {
        if (!response || response.redirected === true) return done(false);
        const status = typeof response.status === "number" ? response.status : (response.ok === true ? 200 : 0);
        if (response.ok !== true && !(status >= 200 && status < 300)) return done(false);
        let document;
        try {
          document = JSON.parse(await response.text());
        } catch {
          return done(false);
        }
        done(document !== null && typeof document === "object" && !Array.isArray(document));
      })
      .catch(() => done(false));
  });
}

module.exports = {
  DEFAULT_HUB_ORIGIN,
  DEFAULT_LOCAL_PORT,
  HUB_ORIGIN_ENV,
  HUB_ORIGIN_FILE,
  HUB_ORIGIN_FLAG,
  LOCAL_PORT_ENV,
  HUB_DOCUMENT_PATHS,
  LOCAL_DOCUMENT_PATHS,
  HUB_PROBE_TIMEOUT_MS,
  SESSION_PROBE_TIMEOUT_MS,
  validateOrigin,
  isHubEntryPage,
  isLocalEntryPage,
  isAdmittedEntryPage,
  hubProbeUrl,
  parseHubOriginArg,
  readHubOriginFile,
  readLocalSessionHubOrigin,
  resolveHubOrigin,
  localEntryBase,
  chooseEntryTarget,
  probeHub,
};
