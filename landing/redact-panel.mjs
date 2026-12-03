#!/usr/bin/env node
// Redact a real panel render before it becomes a public marketing asset.
//
//   node redact-panel.mjs <rendered-panel.html> <out.html> [--static]
//
// The input is produced by the device's own render_panel_for_review test — real product
// markup, fixture values. Prefer the `panel-workspace-working.html` variant: it renders an
// attached session and a recorded call, unlike the default overview. This step removes
// credential-shaped values and endpoint details, then applies the landing page's S5 preview
// skin so the capture shares the page's visual language. It fails closed: if anything
// secret-shaped survives, no output is written.
//
// `--static` removes the workspace polling script. A screenshot served from a bare loopback
// directory has no `/api/panel/workspace`, so that poller would flip the rendered "Live"
// chip to "Live updates disconnected" and hide the active state the capture is meant to show.
// Removing that one script leaves the product's server-rendered state untouched.
import { readFileSync, writeFileSync } from "node:fs";

const [, , input, output, ...flags] = process.argv;
const staticCapture = flags.includes("--static");
if (!input || !output) {
  console.error("redact-panel: usage: node redact-panel.mjs <in.html> <out.html> [--static]");
  process.exit(2);
}

let html = readFileSync(input, "utf8");
const changes = [];

function replace(name, pattern, replacement) {
  const before = html;
  html = html.replace(pattern, replacement);
  if (html !== before) changes.push(name);
}

// Fixture console token (64 'a's) appears in hidden forms twice.
replace("console token", /a{32,}/g, "REDACTED");
// Fixture binary digest shown in the Device card.
replace("binary digest", /\b[0-9a-f]{32}\b/gi, "redacted-digest");
// Loopback endpoint and the token-file path shown by the local MCP help.
replace("MCP port", /(http:\/\/127\.0\.0\.1:)\d+(\/mcp)/g, "$1<port>$2");
replace("token file path", /\/var\/lib\/summrise\/token/g, "<token file>");
replace("Bearer placeholder", /(Bearer\s+&lt;)[^&]*(>)/g, "$1redacted$2");

// Presentational only: the panel's A3 tokens are replaced with the landing page's S5 ones.
// No markup, behaviour or copy changes; the capture remains the real rendered panel.
const skin = `<style id="landing-s5-skin">:root{
  --bg:#ffffff; --panel:#ffffff; --panel-2:#f8f8fa; --panel-3:#f2f2f5;
  --ink:#1d1d1f; --muted:#6e6e73; --faint:#6e6e73;
  --line:#ececf0; --line-strong:#d9d9de; --line-soft:#ececf0;
  --accent:#1d1d1f; --accent-solid:#1d1d1f; --accent-hover:#000000;
  --accent-soft:#f7f7f8; --accent-fg:#ffffff; --accent-on-soft:#1d1d1f;
  --focus-ring:#1d1d1f; --sidebar:#ffffff; --sidebar-ink:#1d1d1f;
  --sidebar-muted:#6e6e73; --sidebar-selected:#f7f7f8; --sidebar-focus:#1d1d1f;
  --danger:#a52a22;
  --shadow:0 1px 2px rgba(17,17,26,.04),0 8px 30px rgba(17,17,26,.06);
}</style>`;
if (!html.includes("</head>")) throw new Error("redact-panel: no </head> in the render");
html = html.replace("</head>", `${skin}</head>`);

if (staticCapture) {
  const pollScript = '<script src="/panel/panel-workspace.js"></script>';
  if (!html.includes(pollScript)) {
    throw new Error("redact-panel: live-poll script not found; refusing a silent static capture");
  }
  html = html.replace(pollScript, "<!-- live polling disabled for the static capture -->");
  changes.push("frozen live poll");
}

// Fail closed on anything that looks like a live credential or host detail.
const residual = [
  ["credential-shaped value", /[a-f0-9]{32,}/i],
  ["hidden token value", /panel_token" value="(?!REDACTED")[A-Za-z0-9_-]{8,}"/],
  ["bearer value", /Bearer\s+[A-Za-z0-9._-]{12,}/],
  ["numeric loopback port", /127\.0\.0\.1:\d+/],
];
for (const [name, pattern] of residual) {
  if (pattern.test(html)) {
    console.error(`redact-panel: refusing to write — ${name} survived redaction`);
    process.exit(1);
  }
}

writeFileSync(output, html);
console.log(`redact-panel: redacted ${changes.join(", ") || "nothing"}; wrote ${output}`);
