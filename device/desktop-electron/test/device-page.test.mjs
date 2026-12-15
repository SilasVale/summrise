import assert from "node:assert/strict";
import test from "node:test";

import { isDevicePage } from "../src/device-page.js";

const base = "http://127.0.0.1:18090";

test("the device page predicate admits the local page at / and its current aliases on the agent's own origin", () => {
  // Verified against the current device router: static page merged at the root (`/`, `/app`)
  // and nested at `/console-app` (router.rs + console-page static_route_table).
  assert.equal(isDevicePage(`${base}/`, base), true);
  assert.equal(isDevicePage(`${base}/?theme=dark`, base), true);
  assert.equal(isDevicePage(`${base}/app`, base), true);
  assert.equal(isDevicePage(`${base}/console-app`, base), true);
  assert.equal(isDevicePage(`${base}/console-app/`, base), true);
  assert.equal(isDevicePage(`${base}/console-app/app`, base), true);
  assert.equal(isDevicePage(`${base}/console-app#activity`, base), true);

  for (const url of [
    "http://127.0.0.1:50696/",
    "http://user@127.0.0.1:18090/",
    "http://127.0.0.1:18090@evil.com/",
    "http://127.0.0.1:18090.evil.com/",
    `${base}/desktop/`,
    `${base}/activity`,
    `${base}/panel`,
    `${base}/api/activity`,
    `${base}/next`,
    `${base}/favicon.ico`,
    `${base}/assets/icon.png`,
    `${base}//evil.com/`,
    "not a url",
  ]) {
    assert.equal(isDevicePage(url, base), false, url);
  }

  assert.equal(isDevicePage(`${base}/`, "not a url"), false, "a malformed base is refused");
});
