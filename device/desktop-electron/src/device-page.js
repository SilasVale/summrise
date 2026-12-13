"use strict";
// Which page belongs to the device itself.
//
// The default window and the tray's rows open the device's React local page (`/console-app`), so
// the tripwire needs one decision the URL policy crate cannot make: "is this URL one of the device's
// own pages, on the origin the agent actually listens on?" It is parsed, not prefix-matched — a foreign
// port, a lookalike host, or userinfo carrying the base host must not pass.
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
  const path = page.pathname;
  // The React local mount, and the root once the S3 root flip lands. The retiring /activity and
  // /panel aliases stay admitted for one release so a host meeting an older device still works.
  return path === "/" || path === "/console-app" || path.startsWith("/console-app/")
    || path === "/activity" || path === "/panel";
}

module.exports = { isDevicePage };
