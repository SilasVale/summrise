import assert from "node:assert/strict";
import test from "node:test";

import { isDevicePage } from "../src/device-page.js";

const base = "http://127.0.0.1:7737";

test("the device page predicate admits only the local entry's / and /app on its own origin", () => {
  assert.equal(isDevicePage(`${base}/`, base), true);
  assert.equal(isDevicePage(`${base}/?theme=dark`, base), true);
  assert.equal(isDevicePage(`${base}/app`, base), true);
  assert.equal(isDevicePage(`${base}/app#x`, base), true);

  for (const url of [
    "http://127.0.0.1:18090/",
    "http://127.0.0.1:7736/",
    "http://user@127.0.0.1:7737/",
    "http://127.0.0.1:7737@evil.com/",
    "http://127.0.0.1.evil.example:7737/",
    `${base}/console-app`,
    `${base}/console-app/`,
    `${base}/console-app/app`,
    `${base}/console-app#activity`,
    `${base}/next`,
    `${base}/session`,
    `${base}/health`,
    `${base}/auth`,
    `${base}/logout`,
    `${base}/entry/identity`,
    `${base}/desktop/`,
    `${base}/activity`,
    `${base}/panel`,
    `${base}/api/activity`,
    `${base}/favicon.ico`,
    `${base}/assets/icon.png`,
    `${base}//evil.com/`,
    "not a url",
  ]) {
    assert.equal(isDevicePage(url, base), false, url);
  }

  assert.equal(isDevicePage(`${base}/`, "not a url"), false, "a malformed base is refused");
});
