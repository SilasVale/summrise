// THE MAIN-WINDOW ENTRY DECISIONS (local-first, 2026-12-17), WITHOUT ELECTRON OR A NETWORK.
//
// Every table in `src/hub-entry.js` is pinned here: origin validation/normalization, the local-entry
// port (7737, the written device.port, config.yaml's server.port; never the retired 18080 default or
// the hub-entry listener 7736), the local-or-offline target choice and the local document tripwire.
// The hub/public-console origin is retired: there is no configured-origin precedence, no hub probe
// and no second admitted origin.
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const entry = require("../src/hub-entry.js");

const LOCAL = "http://127.0.0.1:7737/";

test("the default local port is 7737 and localEntryBase follows SUMMRISE_PORT > device.port > config > 7737", () => {
  assert.equal(entry.DEFAULT_LOCAL_PORT, 7737);
  assert.equal(entry.localEntryBase({ env: {} }), LOCAL);
  assert.equal(entry.localEntryBase({ env: { SUMMRISE_PORT: "18090" } }), "http://127.0.0.1:18090/");
  assert.equal(entry.localEntryBase({ env: { SUMMRISE_PORT: "18090" }, devicePortFile: 7737 }), "http://127.0.0.1:18090/", "SUMMRISE_PORT is what the device reads first");
  assert.equal(entry.localEntryBase({ env: {}, devicePortFile: 18090, configPort: 18080 }), "http://127.0.0.1:18090/", "the written device.port is the bound port");
  assert.equal(entry.localEntryBase({ env: {}, configPort: 7740 }), "http://127.0.0.1:7740/", "config.yaml is the pre-first-run boot value");
  assert.equal(entry.localEntryBase({ env: { SUMMRISE_PORT: "0" }, configPort: 7740 }), "http://127.0.0.1:7740/", "zero is not a port; fall through");
  assert.equal(entry.localEntryBase({ env: { SUMMRISE_PORT: "nope" }, defaultPort: 7750 }), "http://127.0.0.1:7750/", "a malformed env value falls to the caller's default");
  assert.equal(entry.localEntryBase({ env: {} }), LOCAL, "the canonical default is 7737, not the retired 18080 and not the hub listener 7736");
});

test("localEntryBase never derives a port from the retired hub-entry listener", () => {
  const base = entry.localEntryBase({ env: {} });
  assert.equal(base, LOCAL);
  assert.notEqual(new URL(base).port, "7736");
  assert.notEqual(new URL(base).port, "18080");
});

test("validateOrigin accepts bare http(s) origins and normalizes them", () => {
  assert.equal(entry.validateOrigin("http://127.0.0.1:7737"), LOCAL);
  assert.equal(entry.validateOrigin("  http://127.0.0.1:7737/  "), LOCAL);
  assert.equal(entry.validateOrigin("http://127.0.0.1:18090"), "http://127.0.0.1:18090/");
  assert.equal(entry.validateOrigin("http://localhost:18090/"), "http://localhost:18090/");
  assert.equal(entry.validateOrigin("http://[::1]:7737/"), "http://[::1]:7737/");
});

test("validateOrigin rejects userinfo, paths, queries, fragments and non-http(s) schemes", () => {
  for (const bad of [
    "", "   ", null, undefined, 42, {},
    "127.0.0.1:7737", "//127.0.0.1:7737/",
    "file:///C:/x", "javascript:alert(1)", "ws://127.0.0.1:7736/", "ftp://example.com/",
    "http://user@127.0.0.1:7737/", "http://user:pass@127.0.0.1:7737/",
    "http://127.0.0.1:7737/app", "http://127.0.0.1:7737/app/",
    "http://127.0.0.1:7737/?x=1", "http://127.0.0.1:7737/?", "http://127.0.0.1:7737/#x", "http://127.0.0.1:7737/#",
  ]) {
    assert.equal(entry.validateOrigin(bad), null, `must reject ${JSON.stringify(bad)}`);
  }
  assert.equal(entry.validateOrigin("http://127.0.0.1.evil.example:7737/"), "http://127.0.0.1.evil.example:7737/",
    "a lookalike host is a valid origin in the abstract; the tripwire refuses it relative to the local entry");
});

test("chooseEntryTarget is the local-first table: local when it answers, offline otherwise", () => {
  assert.deepEqual(
    entry.chooseEntryTarget({ localReachable: true, localBase: LOCAL }),
    { kind: "local", url: LOCAL },
  );
  assert.deepEqual(
    entry.chooseEntryTarget({ localReachable: false, localBase: LOCAL }),
    { kind: "offline" },
  );
  assert.deepEqual(
    entry.chooseEntryTarget({ localReachable: true, localBase: "http://127.0.0.1:18090" }),
    { kind: "local", url: "http://127.0.0.1:18090/" },
    "the local target is the resolved local entry, canonicalized",
  );
  assert.deepEqual(
    entry.chooseEntryTarget({ localReachable: true }),
    { kind: "local", url: LOCAL },
    "localBase is optional; the default is the 7737 local entry",
  );
  assert.deepEqual(entry.chooseEntryTarget({ localReachable: true, localBase: "not a url" }), { kind: "local", url: LOCAL },
    "an invalid local base cannot invent another origin; the default local entry is used");
  assert.deepEqual(
    entry.chooseEntryTarget({ localReachable: true, localBase: LOCAL, hubOrigin: "https://hub.example/", hubReachable: true }),
    { kind: "local", url: LOCAL },
    "a hub-shaped input can no longer win: the hub origin is retired",
  );
  assert.deepEqual(entry.chooseEntryTarget({ hubOrigin: "https://hub.example/", hubReachable: true }), { kind: "offline" },
    "a reachable hub flag with no local answer is still offline: the main window never loads a hub origin");
});

test("the local document tripwire admits only / and /app; /next and /console-app are retired", () => {
  for (const url of [LOCAL, `${LOCAL}app`, `${LOCAL}?device=dev-1`, `${LOCAL}app#x`]) {
    assert.equal(entry.isLocalEntryPage(url, LOCAL), true, `${url} is a local document`);
  }
  for (const url of [
    `${LOCAL}next`, `${LOCAL}next?code=abc`, `${LOCAL}console-app`, `${LOCAL}console-app/app`,
    `${LOCAL}session`, `${LOCAL}health`, `${LOCAL}api/health`, `${LOCAL}auth`, `${LOCAL}logout`, `${LOCAL}entry/identity`,
    "http://127.0.0.1.evil.example:7737/", "http://127.0.0.1.evil.example:7737/app",
    "http://user@127.0.0.1:7737/", "http://127.0.0.1:18090/", "http://127.0.0.1:7736/",
    "https://console.saisi.online/", "https://example.com/", "file:///C:/offline.html",
  ]) {
    assert.equal(entry.isLocalEntryPage(url, LOCAL), false, `${url} must be refused`);
  }
  assert.equal(entry.isLocalEntryPage(LOCAL, null), false);
  assert.equal(entry.isLocalEntryPage(LOCAL, "not a url"), false);
});

test("isAdmittedEntryPage is the local-entry allowlist only: no hub origin is admitted", () => {
  const origins = { agentBase: LOCAL };
  assert.equal(entry.isAdmittedEntryPage(LOCAL, origins), true);
  assert.equal(entry.isAdmittedEntryPage(`${LOCAL}app`, origins), true);
  assert.equal(entry.isAdmittedEntryPage(`${LOCAL}next`, origins), false, "/next is not a local document");
  assert.equal(entry.isAdmittedEntryPage("https://console.saisi.online/", origins), false, "the public console origin is not admitted");
  assert.equal(entry.isAdmittedEntryPage("https://console.saisi.online/app", origins), false);
  assert.equal(entry.isAdmittedEntryPage("https://example.com/", origins), false);
  assert.equal(entry.isAdmittedEntryPage(`${LOCAL}session`, origins), false);
  assert.equal(entry.isAdmittedEntryPage(LOCAL, {}), false, "no local base admits nothing");
  assert.equal(entry.isAdmittedEntryPage(LOCAL, { agentBase: LOCAL, hubOrigin: "https://hub.example/" }), true,
    "a hubOrigin key in the allowlist object changes nothing");
  assert.equal(entry.isAdmittedEntryPage("https://hub.example/", { agentBase: LOCAL, hubOrigin: "https://hub.example/" }), false,
    "a hub origin listed beside the local entry is still refused");
});

test("the entry module carries no public-console origin or hub-origin precedence", () => {
  const source = readFileSync(new URL("../src/hub-entry.js", import.meta.url), "utf8");
  for (const gone of [
    "console.saisi.online", "DEFAULT_HUB_ORIGIN", "SUMMRISE_HUB_ORIGIN", "hub-origin.txt",
    "parseHubOriginArg", "readHubOriginFile", "readLocalSessionHubOrigin", "resolveHubOrigin",
    "probeHub", "isHubEntryPage",
  ]) {
    assert.doesNotMatch(source, new RegExp(gone.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")), `hub-entry.js must not carry ${gone}`);
  }
  const exports = Object.keys(entry).sort();
  assert.deepEqual(exports, [
    "DEFAULT_LOCAL_PORT", "LOCAL_DOCUMENT_PATHS", "LOCAL_PORT_ENV",
    "chooseEntryTarget", "isAdmittedEntryPage", "isLocalEntryPage", "localEntryBase", "validateOrigin",
  ], "the export set is the local-first entry API only");
});
