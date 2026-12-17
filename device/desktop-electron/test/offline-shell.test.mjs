// DOM tests for the offline page: src/offline.html, the static page the main process loads when
// this machine's local entry does not answer. It has no preload and no asset references, so the
// whole page - markup and inline script - is exercised here against the deterministic DOM in
// test/fixtures/dom.mjs.
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createDom } from "./fixtures/dom.mjs";

const read = (p) => readFileSync(new URL(p, import.meta.url), "utf8");
const OFFLINE = read("../src/offline.html");

test("offline.html is the local-entry-unreachable fallback message", () => {
  const { document } = createDom(OFFLINE);
  assert.equal(document.querySelector("title").textContent, "Summrise");
  assert.equal(document.getElementById("heading").textContent, "Device is not answering");
  assert.equal(document.getElementById("note").getAttribute("role"), "status");
  assert.equal(document.querySelector(".status").textContent, "Waiting for device");
  assert.equal(document.getElementById("retry").getAttribute("type"), "button");
  assert.equal(document.getElementById("retry").getAttribute("aria-describedby"), "note");
  assert.ok(document.getElementById("recovery-heading").textContent.includes("Automatic recovery"));
  assert.match(document.getElementById("requested-heading").textContent, /Requested device/);
  assert.equal(document.getElementById("hub"), null, "there is no hub-origin row: the local entry is the only target");
  assert.doesNotMatch(OFFLINE, /hub/i, "the offline page carries no hub origin or hub-first copy");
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

test("offline.html carries the light inline SVG brand mark beside the Summrise wordmark", () => {
  const { document } = createDom(OFFLINE);
  const mark = document.querySelector(".brand .brand-mark");
  assert.ok(mark, "the brand mark sits in the brand row");
  assert.equal(mark.localName, "svg");
  assert.equal(mark.getAttribute("viewBox"), "0 0 48 48");
  assert.equal(mark.getAttribute("aria-hidden"), "true");
  assert.equal(document.querySelectorAll(".brand-mark").length, 1, "one brand mark");
  assert.equal(document.querySelector("span.brand-mark"), null, "no old text monogram");
  const rect = mark.querySelector("rect");
  assert.equal(rect.getAttribute("fill"), "#FFFFFF", "white tile ground");
  assert.equal(rect.getAttribute("stroke"), "#121214", "ink tile border");
  const paths = mark.querySelectorAll("path");
  assert.equal(paths.length, 2);
  assert.equal(paths[0].getAttribute("stroke"), "#121214", "ink squared S");
  assert.equal(paths[1].getAttribute("stroke"), "#e8590c", "orange sun arc");
  assert.equal(document.querySelector(".brand").textContent, "Summrise", "the wordmark stays beside the mark");
  assert.doesNotMatch(OFFLINE, /#b4451f|terracotta/i, "no terracotta brand mark remains");
});

test("the inline script renders the requested local address and the local entry", () => {
  const dom = createDom(OFFLINE, {
    search: "?address=127.0.0.1%3A7737&page=local&local=http%3A%2F%2F127.0.0.1%3A7737%2F",
  });
  dom.runInlineScripts();
  assert.equal(dom.document.getElementById("address").textContent, "127.0.0.1:7737");
  assert.equal(dom.document.getElementById("local").textContent, "http://127.0.0.1:7737/");
  assert.equal(
    dom.document.getElementById("note").textContent,
    "Retrying automatically. The local page opens as soon as the device answers.",
  );
});

test("the inline script defaults to this machine and the local page", () => {
  const dom = createDom(OFFLINE);
  dom.runInlineScripts();
  assert.equal(dom.document.getElementById("address").textContent, "this machine");
  assert.equal(dom.document.getElementById("local").textContent, "this machine");
  assert.equal(
    dom.document.getElementById("note").textContent,
    "Retrying automatically. The local page opens as soon as the device answers.",
  );
});

test("an unknown page parameter is ignored, never rendered as markup", () => {
  const dom = createDom(OFFLINE, { search: "?page=<b>panel</b>&hub=%3Ci%3Eh%3C%2Fi%3E" });
  dom.runInlineScripts();
  assert.equal(
    dom.document.getElementById("note").textContent,
    "Retrying automatically. The local page opens as soon as the device answers.",
  );
  assert.equal(dom.document.querySelector("i"), null, "a hub parameter no longer renders a hub row");
});

test("the requested address is rendered as text, never as markup", () => {
  const dom = createDom(OFFLINE, { search: "?address=%3Cb%3Ex%3C%2Fb%3E&local=%3Cu%3El%3C%2Fu%3E" });
  dom.runInlineScripts();
  assert.equal(dom.document.getElementById("address").textContent, "<b>x</b>");
  assert.equal(dom.document.getElementById("local").textContent, "<u>l</u>");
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
