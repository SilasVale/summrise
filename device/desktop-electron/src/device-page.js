"use strict";
// Which page belongs to the device itself.
//
// The main window now loads the device's own React page at the root (`/`), so the tripwire needs
// one decision the URL policy crate cannot make: "is this URL one of the device's own pages, on
// the origin the agent actually listens on?" It is parsed, not prefix-matched — a foreign port,
// a lookalike host, or userinfo carrying the base host must not pass.
//
// THE PATHS, VERIFIED against the current device router (2026-12-15):
//   * `/` and `/app` — the console-page static route table (`device/console-page/src/static_page.rs`
//     `static_route_table`), merged at the root by `device/device/src/http/router.rs` so `/`
//     serves the device-local React page.
//   * `/console-app` and `/console-app/app` — the same static router nested at `/console-app`
//     (the transition alias); `/console-app/` is its explicit redirect source.
// Retired documents (`/activity`, `/panel`, deleted 2026-12-14) are NOT admitted. `/next` is not
// admitted either: it is served by the console and the device's public entry bind, not on this
// loopback origin — the root page's `?code=` redirect to `/next` therefore lands on a 404 here,
// and the tripwire's snap back to `/` is the recovery. Assets (`/favicon.ico`, `/assets/*`) are
// subresources, never main-frame documents, so they stay out.
const DEVICE_PAGE_PATHS = new Set(["/", "/app", "/console-app", "/console-app/", "/console-app/app"]);

function isDevicePage(url, base) {
  let page;
  let origin;
  try {
    page = new URL(url);
    origin = new URL(base);
  } catch {
    return false;
  }
  if (page.username !== "" || page.password !== "") return false;
  if (page.origin !== origin.origin) return false;
  return DEVICE_PAGE_PATHS.has(page.pathname);
}

module.exports = { isDevicePage };
