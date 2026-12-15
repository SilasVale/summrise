// THE MAIN-WINDOW ENTRY DECISIONS (G7), WITHOUT ELECTRON OR A NETWORK.
//
// Every table in `src/hub-entry.js` is pinned here: the configured-origin precedence (including the
// fail-closed explicit values), origin validation/normalization, the local-entry port (7737, never
// the retired 18080 default or the hub-entry listener 7736), the hub probe's exact acceptance
// rule, the three-way target choice and the document tripwire allowlist. The fetch stubs never
// touch a socket or the real `fetch`.
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const hub = require("../src/hub-entry.js");

const HUB = "https://console.saisi.online/";
const LOCAL = "http://127.0.0.1:7737/";

function response({ status = 200, ok = status >= 200 && status < 300, body = "{}", redirected = false } = {}) {
  return {
    status,
    ok,
    redirected,
    text: async () => (typeof body === "string" ? body : JSON.stringify(body)),
  };
}

test("the default hub origin is the deployment origin, and the default local port is 7737", () => {
  assert.equal(hub.DEFAULT_HUB_ORIGIN, HUB);
  assert.equal(hub.DEFAULT_LOCAL_PORT, 7737);
  assert.equal(hub.localEntryBase({ env: {} }), LOCAL);
  assert.equal(hub.localEntryBase({ env: { SUMMRISE_PORT: "18090" } }), "http://127.0.0.1:18090/");
  assert.equal(hub.localEntryBase({ env: { SUMMRISE_PORT: "18090" }, devicePortFile: 7737 }), "http://127.0.0.1:18090/", "SUMMRISE_PORT is what the device reads first");
  assert.equal(hub.localEntryBase({ env: {}, devicePortFile: 18090, configPort: 18080 }), "http://127.0.0.1:18090/", "the written device.port is the bound port");
  assert.equal(hub.localEntryBase({ env: {}, configPort: 7740 }), "http://127.0.0.1:7740/", "config.yaml is the pre-first-run boot value");
  assert.equal(hub.localEntryBase({ env: { SUMMRISE_PORT: "0" }, configPort: 7740 }), "http://127.0.0.1:7740/", "zero is not a port; fall through");
  assert.equal(hub.localEntryBase({ env: { SUMMRISE_PORT: "nope" }, defaultPort: 7750 }), "http://127.0.0.1:7750/", "a malformed env value falls to the caller's default");
  assert.equal(hub.localEntryBase({ env: {} }), LOCAL, "the canonical default is 7737, not the retired 18080 and not the hub listener 7736");
});

test("localEntryBase never derives a port from the hub-entry listener", () => {
  const base = hub.localEntryBase({ env: {} });
  assert.equal(base, "http://127.0.0.1:7737/");
  assert.notEqual(new URL(base).port, "7736");
  assert.notEqual(new URL(base).port, "18080");
});

test("validateOrigin accepts bare http(s) origins and normalizes them", () => {
  assert.equal(hub.validateOrigin("https://console.saisi.online"), HUB);
  assert.equal(hub.validateOrigin("  https://console.saisi.online/  "), HUB);
  assert.equal(hub.validateOrigin("https://console.saisi.online:443/"), HUB, "the default port is elided");
  assert.equal(hub.validateOrigin("http://127.0.0.1:7737"), "http://127.0.0.1:7737/");
  assert.equal(hub.validateOrigin("http://localhost:18090/"), "http://localhost:18090/");
  assert.equal(hub.validateOrigin("http://[::1]:7737/"), "http://[::1]:7737/");
});

test("validateOrigin rejects userinfo, paths, queries, fragments and non-http(s) schemes", () => {
  for (const bad of [
    "", "   ", null, undefined, 42, {},
    "console.saisi.online", "//console.saisi.online/",
    "file:///C:/x", "javascript:alert(1)", "ws://127.0.0.1:7736/", "ftp://example.com/",
    "https://user@console.saisi.online/", "https://user:pass@console.saisi.online/",
    "https://console.saisi.online/app", "https://console.saisi.online/app/",
    "https://console.saisi.online/?x=1", "https://console.saisi.online/?", "https://console.saisi.online/#x", "https://console.saisi.online/#",
    "http://127.0.0.1.evil.example:7736/",
  ]) {
    if (bad === "http://127.0.0.1.evil.example:7736/") continue; // a valid origin, refused by the tripwire relative to the configured one
    assert.equal(hub.validateOrigin(bad), null, `must reject ${JSON.stringify(bad)}`);
  }
});

test("resolveHubOrigin follows argv > env > local /session > file > default", () => {
  const fileState = { state: "named", origin: "https://file.example/" };
  const session = { state: "named", origin: "https://session.example/" };
  const argv = ["SummriseDesktop.exe", "--hub-origin", "https://argv.example"];
  const env = { SUMMRISE_HUB_ORIGIN: "https://env.example" };

  assert.deepEqual(
    hub.resolveHubOrigin({ argv, env, sessionHubOrigin: session, fileState }),
    { origin: "https://argv.example/", source: "argv" },
    "argv wins over env, session and file",
  );
  assert.deepEqual(
    hub.resolveHubOrigin({ argv: ["SummriseDesktop.exe"], env, sessionHubOrigin: session, fileState }),
    { origin: "https://env.example/", source: "env" },
    "env wins over session and file",
  );
  assert.deepEqual(
    hub.resolveHubOrigin({ argv: [], env: {}, sessionHubOrigin: session, fileState }),
    { origin: "https://session.example/", source: "session" },
    "the local entry's /session value is authoritative over the file",
  );
  assert.deepEqual(
    hub.resolveHubOrigin({ argv: [], env: {}, sessionHubOrigin: { state: "absent" }, fileState }),
    { origin: "https://file.example/", source: "file" },
    "an absent session value falls through to the file",
  );
  assert.deepEqual(
    hub.resolveHubOrigin({ argv: [], env: {}, sessionHubOrigin: { state: "unreachable" }, fileState: { state: "absent" } }),
    { origin: HUB, source: "default" },
    "absent/unreachable session and absent file fall through to the product default",
  );
  assert.deepEqual(
    hub.resolveHubOrigin({ argv: [], env: {}, sessionHubOrigin: undefined, fileState: undefined, productDefault: "https://staging.saisi.online" }),
    { origin: "https://staging.saisi.online/", source: "default" },
    "the caller may name the product default",
  );
});

test("empty env is explicitly none; an invalid explicit value is none + error and never falls through", () => {
  const envOnly = { SUMMRISE_HUB_ORIGIN: "https://env.example" };
  assert.deepEqual(
    hub.resolveHubOrigin({ argv: [], env: { SUMMRISE_HUB_ORIGIN: "" }, sessionHubOrigin: { state: "named", origin: "https://session.example/" }, fileState: { state: "named", origin: "https://file.example/" } }),
    { origin: null, source: "env", error: "SUMMRISE_HUB_ORIGIN is present but empty: hub entry disabled" },
    "present-but-empty env disables the hub entry instead of falling through",
  );
  assert.deepEqual(
    hub.resolveHubOrigin({ argv: [], env: { SUMMRISE_HUB_ORIGIN: "not a url" }, sessionHubOrigin: { state: "named", origin: "https://session.example/" } }),
    { origin: null, source: "env", error: 'SUMMRISE_HUB_ORIGIN is not a bare http(s) origin: "not a url"' },
  );
  assert.deepEqual(
    hub.resolveHubOrigin({ argv: ["SummriseDesktop.exe", "--hub-origin", "https://console.saisi.online/app"], env: envOnly, fileState: undefined }),
    { origin: null, source: "argv", error: '--hub-origin is not a bare http(s) origin: "https://console.saisi.online/app"' },
    "a path in argv is invalid, not a page origin",
  );
  assert.deepEqual(
    hub.resolveHubOrigin({ argv: ["SummriseDesktop.exe", "--hub-origin"], env: envOnly }),
    { origin: null, source: "argv", error: "--hub-origin requires a URL" },
  );
  assert.deepEqual(
    hub.resolveHubOrigin({ argv: ["SummriseDesktop.exe", "--hub-origin="], env: envOnly }),
    { origin: null, source: "argv", error: "--hub-origin is empty: hub entry disabled" },
  );
});

test("--hub-origin accepts both spellings and the last value wins; unrelated flags are ignored", () => {
  assert.deepEqual(hub.parseHubOriginArg(["app", "--hub-origin=https://a.example"]), { present: true, value: "https://a.example", error: undefined });
  assert.deepEqual(hub.parseHubOriginArg(["app", "--hub-origin", "https://a.example", "--hub-origin=https://b.example"]), { present: true, value: "https://b.example", error: undefined });
  assert.deepEqual(hub.parseHubOriginArg(["app", "--check-window", "--hub-origin", "https://a.example"]), { present: true, value: "https://a.example", error: undefined });
  assert.deepEqual(hub.parseHubOriginArg(["app", "--check-window"]), { present: false, value: undefined, error: undefined });
  assert.deepEqual(
    hub.resolveHubOrigin({ argv: ["app", "--hub-origin=https://staging.saisi.online"], env: { SUMMRISE_HUB_ORIGIN: "https://env.example" } }),
    { origin: "https://staging.saisi.online/", source: "argv" },
  );
});

test("an invalid local /session or file value fails closed; an invalid explicit default is reported", () => {
  assert.deepEqual(
    hub.resolveHubOrigin({ argv: [], env: {}, sessionHubOrigin: { state: "invalid", raw: "console.saisi.online", error: "GET /session: bad" }, fileState: { state: "named", origin: "https://file.example/" } }),
    { origin: null, source: "session", error: "GET /session: bad" },
    "a broken authoritative session value does not silently fall back to the file or the default",
  );
  assert.deepEqual(
    hub.resolveHubOrigin({ argv: [], env: {}, sessionHubOrigin: { state: "absent" }, fileState: { state: "invalid", raw: "nope", error: "hub-origin.txt: bad" } }),
    { origin: null, source: "file", error: "hub-origin.txt: bad" },
    "a broken recorded origin does not silently dial production",
  );
  assert.deepEqual(
    hub.resolveHubOrigin({ argv: [], env: {}, productDefault: "not-a-url" }),
    { origin: null, source: "default", error: 'product default is not a bare http(s) origin: "not-a-url"' },
  );
  assert.deepEqual(
    hub.resolveHubOrigin({ argv: [], env: { SUMMRISE_HUB_ORIGIN: "https://env.example" }, fileState: { state: "invalid", raw: "nope", error: "ignored" } }),
    { origin: "https://env.example/", source: "env" },
    "an invalid lower-precedence file never matters once env decides",
  );
});

test("readHubOriginFile reads one trimmed line from <install>/etc/hub-origin.txt and fails closed on a bad line", (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "summrise-hub-origin-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  fs.mkdirSync(path.join(root, "etc"), { recursive: true });
  const file = path.join(root, "etc", "hub-origin.txt");
  assert.deepEqual(hub.readHubOriginFile({}, root), { state: "absent" }, "a missing file is unknown");
  fs.writeFileSync(file, "\n  \n");
  assert.deepEqual(hub.readHubOriginFile({}, root), { state: "absent" }, "an empty file is unknown");
  fs.writeFileSync(file, "  https://staging.saisi.online  \n");
  assert.deepEqual(hub.readHubOriginFile({}, root), { state: "named", origin: "https://staging.saisi.online/" });
  fs.writeFileSync(file, "https://staging.saisi.online/page\n");
  assert.deepEqual(hub.readHubOriginFile({}, root), {
    state: "invalid",
    raw: "https://staging.saisi.online/page",
    error: `${file}: not a bare http(s) origin: "https://staging.saisi.online/page"`,
  });
});

test("readHubOriginFile can be pointed at an explicit file and reports an unreadable path", (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "summrise-hub-origin-file-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const file = path.join(root, "origin.txt");
  fs.writeFileSync(file, "https://canary.saisi.online\n");
  assert.deepEqual(hub.readHubOriginFile({ SUMMRISE_HUB_ORIGIN_FILE: file }, "/ignored"), { state: "named", origin: "https://canary.saisi.online/" });
  const dir = path.join(root, "dir");
  fs.mkdirSync(dir);
  const unreadable = hub.readHubOriginFile({ SUMMRISE_HUB_ORIGIN_FILE: dir });
  assert.equal(unreadable.state, "unreadable");
  assert.match(unreadable.error, /origin\.txt|EISDIR|illegal operation/i);
});

test("readLocalSessionHubOrigin asks GET <local-entry>/session without credentials and validates hub_origin", async () => {
  const calls = [];
  const fetchImpl = async (url, options) => {
    calls.push({ url, options });
    return response({ body: { authenticated: true, via: "local", scope: "local", device_id: "dev-1", hub_origin: "https://staging.saisi.online" } });
  };
  const result = await hub.readLocalSessionHubOrigin("http://127.0.0.1:7737", { fetchImpl });
  assert.deepEqual(result, { state: "named", origin: "https://staging.saisi.online/" });
  assert.equal(calls[0].url, "http://127.0.0.1:7737/session");
  assert.equal(calls[0].options.credentials, "omit");
  assert.equal(calls[0].options.redirect, "manual");
  assert.equal("authorization" in calls[0].options.headers, false, "no credential is sent to the local entry");
});

test("readLocalSessionHubOrigin treats omitted, invalid, failed and timed-out answers as the documented states", async () => {
  const local = "http://127.0.0.1:18090/";
  assert.deepEqual(await hub.readLocalSessionHubOrigin(local, { fetchImpl: async () => response({ body: { scope: "local" } }) }), { state: "absent" });
  assert.deepEqual(await hub.readLocalSessionHubOrigin(local, { fetchImpl: async () => response({ body: { hub_origin: "" } }) }), { state: "absent" });
  const invalid = await hub.readLocalSessionHubOrigin(local, { fetchImpl: async () => response({ body: { hub_origin: "console.saisi.online/app" } }) });
  assert.equal(invalid.state, "invalid");
  assert.equal(invalid.raw, "console.saisi.online/app");
  assert.match(invalid.error, /hub_origin is not a bare http\(s\) origin/);
  const nonString = await hub.readLocalSessionHubOrigin(local, { fetchImpl: async () => response({ body: { hub_origin: 42 } }) });
  assert.equal(nonString.state, "invalid");
  assert.equal(nonString.raw, 42);
  const down = await hub.readLocalSessionHubOrigin(local, { fetchImpl: async () => response({ status: 503, body: "{}" }) });
  assert.equal(down.state, "unreachable");
  assert.match(down.error, /HTTP 503/);
  const threw = await hub.readLocalSessionHubOrigin(local, { fetchImpl: async () => { throw new Error("ECONNREFUSED"); } });
  assert.equal(threw.state, "unreachable");
  assert.match(threw.error, /ECONNREFUSED/);
  const redirect = await hub.readLocalSessionHubOrigin(local, { fetchImpl: async () => response({ redirected: true }) });
  assert.equal(redirect.state, "unreachable");
  assert.match(redirect.error, /redirect/);
  const notJson = await hub.readLocalSessionHubOrigin(local, { fetchImpl: async () => response({ body: "<html>" }) });
  assert.equal(notJson.state, "unreachable");
  assert.match(notJson.error, /not JSON/);
  const hung = await hub.readLocalSessionHubOrigin(local, {
    timeoutMs: 20,
    fetchImpl: () => new Promise(() => { /* never answers */ }),
  });
  assert.equal(hung.state, "unreachable");
  assert.match(hung.error, /timed out/);
});

test("probeHub accepts only HTTP 2xx JSON objects from <origin>/health, never credentials and never throws", async () => {
  const calls = [];
  const ok = async (url, options) => {
    calls.push({ url, options });
    return response({ body: { ok: true, role: "hub", scope: "hub" } });
  };
  assert.equal(await hub.probeHub("https://console.saisi.online", { fetchImpl: ok }), true);
  assert.equal(calls[0].url, "https://console.saisi.online/health");
  assert.equal(calls[0].options.credentials, "omit");
  assert.equal(calls[0].options.redirect, "manual");
  assert.equal("authorization" in calls[0].options.headers, false);

  const cases = [
    ["5xx", async () => response({ status: 503, body: "{}" })],
    ["404", async () => response({ status: 404, body: "{}" })],
    ["non-JSON", async () => response({ body: "<html>ok</html>" })],
    ["array", async () => response({ body: "[]" })],
    ["null", async () => response({ body: "null" })],
    ["redirect", async () => response({ redirected: true })],
    ["3xx", async () => response({ status: 302, body: "{}" })],
    ["fetch throws", async () => { throw new Error("DNS failure"); }],
  ];
  for (const [name, fetchImpl] of cases) {
    assert.equal(await hub.probeHub("https://console.saisi.online", { fetchImpl }), false, `${name} must not be reachable`);
  }
  assert.equal(await hub.probeHub("https://console.saisi.online", { timeoutMs: 20, fetchImpl: () => new Promise(() => {}) }), false, "a hung probe times out");
  assert.equal(await hub.probeHub("not a url", { fetchImpl: ok }), false, "an invalid origin is never probed");
  assert.equal(await hub.probeHub("https://console.saisi.online", { fetchImpl: null }), false, "no fetch implementation is unreachable, not a throw");
});

test("chooseEntryTarget is the three-way table: hub, local, offline", () => {
  assert.deepEqual(
    hub.chooseEntryTarget({ hubOrigin: HUB, hubReachable: true, localReachable: true, localBase: LOCAL }),
    { kind: "hub", url: HUB },
  );
  assert.deepEqual(
    hub.chooseEntryTarget({ hubOrigin: HUB, hubReachable: false, localReachable: true, localBase: LOCAL }),
    { kind: "local", url: LOCAL },
  );
  assert.deepEqual(
    hub.chooseEntryTarget({ hubOrigin: null, hubReachable: true, localReachable: true, localBase: LOCAL }),
    { kind: "local", url: LOCAL },
    "a reachable boolean without a configured origin is not a hub target",
  );
  assert.deepEqual(
    hub.chooseEntryTarget({ hubOrigin: HUB, hubReachable: false, localReachable: false, localBase: LOCAL }),
    { kind: "offline" },
  );
  assert.deepEqual(
    hub.chooseEntryTarget({ hubOrigin: HUB, hubReachable: false, localReachable: true, localBase: "http://127.0.0.1:18090" }),
    { kind: "local", url: "http://127.0.0.1:18090/" },
    "the local target is the resolved local entry",
  );
  assert.deepEqual(
    hub.chooseEntryTarget({ hubOrigin: HUB, hubReachable: true }),
    { kind: "hub", url: HUB },
    "localBase is only needed for a local target",
  );
});

test("the hub document tripwire admits exactly /, /app and /next on the configured origin", () => {
  for (const url of [
    HUB, `${HUB}app`, `${HUB}next`, `${HUB}app?device=dev-1`, `${HUB}next?code=abc`, `${HUB}#section`,
  ]) {
    assert.equal(hub.isHubEntryPage(url, HUB), true, `${url} is a hub document`);
  }
  for (const url of [
    `${HUB}console-app`, `${HUB}console-app/`, `${HUB}console-app/app`,
    `${HUB}session`, `${HUB}health`, `${HUB}auth`, `${HUB}logout`, `${HUB}entry/identity`,
    "https://console.saisi.online.evil.example/", "https://console.saisi.online.evil.example/app",
    "https://user@console.saisi.online/", "https://user:pass@console.saisi.online/app",
    "http://console.saisi.online/", "https://console.saisi.online:8443/", "https://example.com/",
    "file:///C:/offline.html",
  ]) {
    assert.equal(hub.isHubEntryPage(url, HUB), false, `${url} must be refused`);
  }
  assert.equal(hub.isHubEntryPage(HUB, null), false, "no configured origin admits nothing");
  assert.equal(hub.isHubEntryPage(HUB, "not a url"), false);
});

test("the local document tripwire admits only / and /app; /next and /console-app are hub-only or retired", () => {
  for (const url of [LOCAL, `${LOCAL}app`, `${LOCAL}?device=dev-1`, `${LOCAL}app#x`]) {
    assert.equal(hub.isLocalEntryPage(url, LOCAL), true, `${url} is a local document`);
  }
  for (const url of [
    `${LOCAL}next`, `${LOCAL}next?code=abc`, `${LOCAL}console-app`, `${LOCAL}console-app/app`,
    `${LOCAL}session`, `${LOCAL}health`, `${LOCAL}api/health`, `${LOCAL}auth`, `${LOCAL}logout`, `${LOCAL}entry/identity`,
    "http://127.0.0.1.evil.example:7737/", "http://127.0.0.1.evil.example:7737/app",
    "http://user@127.0.0.1:7737/", "http://127.0.0.1:18090/", "http://127.0.0.1:7736/",
    "https://console.saisi.online/", "https://example.com/", "file:///C:/offline.html",
  ]) {
    assert.equal(hub.isLocalEntryPage(url, LOCAL), false, `${url} must be refused`);
  }
  assert.equal(hub.isLocalEntryPage(LOCAL, null), false);
});

test("isAdmittedEntryPage is the union: hub documents on the hub origin, local documents on the local entry", () => {
  const origins = { hubOrigin: HUB, agentBase: LOCAL };
  assert.equal(hub.isAdmittedEntryPage(`${HUB}next`, origins), true);
  assert.equal(hub.isAdmittedEntryPage(`${HUB}app`, origins), true);
  assert.equal(hub.isAdmittedEntryPage(LOCAL, origins), true);
  assert.equal(hub.isAdmittedEntryPage(`${LOCAL}app`, origins), true);
  assert.equal(hub.isAdmittedEntryPage(`${LOCAL}next`, origins), false, "/next is not a local document");
  assert.equal(hub.isAdmittedEntryPage(`${HUB}console-app`, origins), false);
  assert.equal(hub.isAdmittedEntryPage("https://console.saisi.online.evil.example/", origins), false);
  assert.equal(hub.isAdmittedEntryPage("https://user@console.saisi.online/", origins), false);
  assert.equal(hub.isAdmittedEntryPage("https://example.com/", origins), false);
  assert.equal(hub.isAdmittedEntryPage(`${HUB}session`, origins), false);
  assert.equal(hub.isAdmittedEntryPage(LOCAL, { hubOrigin: null, agentBase: LOCAL }), true, "no hub configured still admits the local entry");
  assert.equal(hub.isAdmittedEntryPage(`${HUB}next`, { hubOrigin: null, agentBase: LOCAL }), false);
  assert.equal(hub.isAdmittedEntryPage(`${LOCAL}next`, { hubOrigin: HUB, agentBase: LOCAL }), false);
});
