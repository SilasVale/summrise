// DOM tests for the offline / fallback shell: src/offline.html, the static page the main process
// loads when the device does not answer (main.js `showOffline`). It has no preload and no asset
// references, so the whole page - markup and inline script - is exercised here against the
// deterministic DOM in test/fixtures/dom.mjs.
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createDom } from "./fixtures/dom.mjs";

const read = (p) => readFileSync(new URL(p, import.meta.url), "utf8");
const OFFLINE = read("../src/offline.html");

test("offline.html is the device-unreachable fallback message", () => {
  const { document } = createDom(OFFLINE);
  assert.equal(document.querySelector("title").textContent, "Summrise");
  assert.equal(document.getElementById("heading").textContent, "Device is not answering");
  assert.equal(document.getElementById("note").getAttribute("role"), "status");
  assert.equal(document.querySelector(".status").textContent, "Waiting for device");
  assert.equal(document.getElementById("retry").getAttribute("type"), "button");
  assert.equal(document.getElementById("retry").getAttribute("aria-describedby"), "note");
  assert.ok(document.getElementById("recovery-heading").textContent.includes("Automatic recovery"));
  assert.match(document.getElementById("requested-heading").textContent, /Requested device/);
});

test("offline.html is self-contained: no src/href assets and a locked-down CSP", () => {
  const { document } = createDom(OFFLINE);
  assert.equal(document.querySelectorAll("[src], [href]").length, 0, "nothing is fetched");
  const csp = document.querySelector('meta[http-equiv="Content-Security-Policy"]');
  assert.ok(csp, "the page declares its policy");
  const policy = csp.getAttribute("content");
  assert.match(policy, /default-src 'none'/);
  assert.match(policy, /style-src 'unsafe-inline'/);
  assert.match(policy, /script-src 'unsafe-inline'/);
});

test("the inline script renders the requested address, the hub origin and the local entry", () => {
  const dom = createDom(OFFLINE, {
    search: "?address=console.saisi.online&page=local&hub=https%3A%2F%2Fconsole.saisi.online%2F&local=http%3A%2F%2F127.0.0.1%3A7737%2F",
  });
  dom.runInlineScripts();
  assert.equal(dom.document.getElementById("address").textContent, "console.saisi.online");
  assert.equal(dom.document.getElementById("hub").textContent, "https://console.saisi.online/");
  assert.equal(dom.document.getElementById("local").textContent, "http://127.0.0.1:7737/");
  assert.equal(
    dom.document.getElementById("note").textContent,
    "Retrying automatically. The hub is tried first; this machine's local entry opens as soon as the device answers.",
  );
});

test("the inline script defaults to this machine and an unconfigured hub", () => {
  const dom = createDom(OFFLINE);
  dom.runInlineScripts();
  assert.equal(dom.document.getElementById("address").textContent, "this machine");
  assert.equal(dom.document.getElementById("hub").textContent, "Not configured; local entry only");
  assert.equal(dom.document.getElementById("local").textContent, "this machine");
  assert.equal(
    dom.document.getElementById("note").textContent,
    "Retrying automatically. The local page opens as soon as the device answers.",
  );
});

test("an unknown page parameter is ignored, never rendered as markup", () => {
  const dom = createDom(OFFLINE, { search: "?page=<b>panel</b>" });
  dom.runInlineScripts();
  assert.equal(
    dom.document.getElementById("note").textContent,
    "Retrying automatically. The local page opens as soon as the device answers.",
  );
});

test("the requested address is rendered as text, never as markup", () => {
  const dom = createDom(OFFLINE, { search: "?address=%3Cb%3Ex%3C%2Fb%3E&hub=%3Ci%3Eh%3C%2Fi%3E&local=%3Cu%3El%3C%2Fu%3E" });
  dom.runInlineScripts();
  assert.equal(dom.document.getElementById("address").textContent, "<b>x</b>");
  assert.equal(dom.document.getElementById("hub").textContent, "<i>h</i>");
  assert.equal(dom.document.getElementById("local").textContent, "<u>l</u>");
  assert.equal(dom.document.querySelector("i"), null, "no element was injected from hub");
  assert.equal(dom.document.querySelector("u"), null, "no element was injected from local");
  assert.equal(dom.document.querySelector("b"), null, "no element was injected");
});

test("the retry button is focused and reloads the page", () => {
  const dom = createDom(OFFLINE, { search: "?address=agent%3A8437" });
  dom.runInlineScripts();
  const retry = dom.document.getElementById("retry");
  assert.equal(dom.document.activeElement, retry, "the only action is focused on load");
  retry.click();
  assert.equal(dom.location.reloadCount, 1);
});
