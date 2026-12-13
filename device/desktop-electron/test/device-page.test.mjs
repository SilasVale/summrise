import assert from "node:assert/strict";
import test from "node:test";

import { isDevicePage } from "../src/device-page.js";

const base = "http://127.0.0.1:18090";

test("the device page predicate admits the React local mount on the agent's own origin", () => {
  assert.equal(isDevicePage(`${base}/console-app`, base), true);
  assert.equal(isDevicePage(`${base}/console-app#activity`, base), true);
  assert.equal(isDevicePage(`${base}/console-app/device`, base), true);
  assert.equal(isDevicePage(`${base}/`, base), true, "the root after the S3 root flip");
  // One release of transition: the retiring aliases still redirect to the React page.
  assert.equal(isDevicePage(`${base}/activity`, base), true);
  assert.equal(isDevicePage(`${base}/panel`, base), true);

  for (const url of [
    "http://127.0.0.1:50696/activity",
    "http://user@127.0.0.1:18090/activity",
    "http://127.0.0.1:18090@evil.com/activity",
    "http://127.0.0.1:18090.evil.com/activity",
    `${base}/desktop/`,
    `${base}/activity/`,
    `${base}/api/activity`,
    `${base}/console-app-evil`,
    "not a url",
  ]) {
    assert.equal(isDevicePage(url, base), false, url);
  }

  assert.equal(isDevicePage(`${base}/console-app`, "not a url"), false, "a malformed base is refused");
});
