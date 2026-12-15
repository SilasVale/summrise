"use strict";
// Which page belongs to this device's LOCAL entry.
//
// P1 (G7) moved the document allowlist into `hub-entry.js`: the main window loads the hub origin
// first and falls back to the local entry, so one module owns both allowlists and their common
// refusal rules (parsed origin, no userinfo, exact pathname). This module is the local-entry half,
// kept as the named predicate the self-check and window smoke call.
//
// THE LOCAL PATHS ARE `/` AND `/app` ONLY. `/console-app*` was the transition alias and is NOT
// admitted (retired with the local console path set); `/next` is a hub-entry login-code redirect,
// never a local document; `/session`, `/health`, `/auth`, `/logout` and `/entry/identity` are not
// documents. Assets/API routes are subresources and are never main-frame documents.
const { isLocalEntryPage } = require("./hub-entry");

function isDevicePage(url, base) {
  return isLocalEntryPage(url, base);
}

module.exports = { isDevicePage };
