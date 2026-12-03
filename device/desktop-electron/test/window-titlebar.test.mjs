// The 36px title bar: DOM placement, drag regions, responsive/RTL/high-contrast CSS and the caption
// IPC. Source checks, like the shell's other structural pins — `host.html` is the document Electron
// loads and `host.css` is the sheet it uses, so the properties are asserted where they are declared.
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const read = (p) => readFileSync(new URL(p, import.meta.url), "utf8");
const html = read("../src/host.html");
const css = read("../src/host.css");
const hostJs = read("../src/host.js");
const CHANNELS = ["mode", "minimize", "toggle-maximize", "close"];

test("the titlebar is inside the workspace shell, before the utility header, outside panes/sidebar", () => {
  const header = html.indexOf('id="window-titlebar"');
  const shell = html.indexOf('class="workspace-shell"');
  const utility = html.indexOf('class="utility-header"');
  const sidebarEnd = html.indexOf("</aside>");
  const firstPane = html.indexOf('id="browser-pane"');
  assert.ok(header > shell && header < utility, "titlebar must be the first child of .workspace-shell");
  assert.ok(header > sidebarEnd, "titlebar is not inside .host-sidebar");
  assert.ok(header < firstPane, "titlebar is not inside a pane");
  assert.match(html, /<header id="window-titlebar"[^>]*role="toolbar"[^>]*aria-label="Window controls">/);
  assert.match(html, /<span id="window-title" class="window-title">/);
});

test("the brand mark is verbatim, and no caption button steals a pinned control ID", () => {
  const brand = '<span class="brand-mark" aria-hidden="true">S</span>';
  assert.equal(html.split(brand).length - 1, 2, "titlebar reuses the EXACT sidebar brand mark, unchanged");
  const buttons = [...html.matchAll(/<button[^>]*data-win-action="([^"]+)"[^>]*>/g)].map((m) => m[0]);
  assert.equal(buttons.length, 3, "minimize / maximize / close");
  for (const action of ["minimize", "maximize", "close"]) {
    const button = buttons.find((b) => b.includes(`data-win-action="${action}"`));
    assert.ok(button, `${action} button exists`);
    assert.doesNotMatch(button, /\sid=/, `${action} button adds no id (gate's exact control-ID assertion)`);
  }
});

test("the strip is a drag region and ONLY its buttons opt out; slots are never app-regions", () => {
  const titlebarCss = css.slice(css.indexOf(".window-titlebar {"), css.indexOf(".notice {"));
  assert.match(css, /--titlebar-h:\s*36px/);
  assert.match(titlebarCss, /\.window-titlebar\s*\{[^}]*min-height:\s*var\(--titlebar-h\)/);
  assert.match(titlebarCss, /\.window-titlebar\s*\{[^}]*-webkit-app-region:\s*drag/);
  assert.match(titlebarCss, /\.window-titlebar button\s*\{[^}]*-webkit-app-region:\s*no-drag/);
  assert.doesNotMatch(titlebarCss, /#[0-9a-fA-F]{3,8}/, "no new colour literal in the titlebar rules");
  assert.doesNotMatch(css, /\.slot\s*\{[^}]*app-region/, "native views are separate renderers, never drag regions");
  assert.match(titlebarCss, /text-overflow:\s*ellipsis/, "the title truncates instead of overflowing");
});

test("RTL, high contrast and 390px are safe", () => {
  assert.match(css, /\[dir="rtl"\]\s*\.caption-buttons\s*\{\s*flex-direction:\s*row-reverse/);
  assert.match(hostJs, /document\.documentElement\.dir\s*=\s*"rtl"/, "locale sets RTL direction");
  const narrow = css.slice(css.indexOf("@media (max-width: 760px)"), css.indexOf("@media (max-width: 760px) and"));
  assert.match(narrow, /\.window-titlebar\s*\{[^}]*min-height:\s*40px/, "390px gets 40px titlebar targets");
  assert.match(narrow, /\.caption-button\s*\{[^}]*min-width:\s*40px/);
  assert.match(narrow, /\.utility-note\s*\{\s*display:\s*none/);
  const hc = css.slice(css.indexOf("@media (forced-colors: active)"));
  assert.match(hc, /\.window-titlebar\s*\{[^}]*Canvas/, "titlebar follows system colours");
  assert.match(hc, /\.caption-button\s*\{[^}]*ButtonFace/, "caption buttons follow system colours");
});

test("caption commands ride the one IPC door through a third, host-only bridge", () => {
  for (const file of ["src/main.ts", "src/main.js"]) {
    const source = read(`../${file}`);
    for (const channel of CHANNELS) {
      assert.match(source, new RegExp(`ipcHandle\\("window-controls:${channel}"`), `${file} registers ${channel} behind the door`);
    }
    assert.equal((source.match(/ipcMain\.handle\s*\(/g) || []).length, 1, `${file} still has ONE raw handler site`);
  }
  for (const file of ["src/preload.ts", "src/preload.js"]) {
    const source = read(`../${file}`);
    assert.match(source, /exposeInMainWorld\("summriseWindowControls"/, `${file} exposes a THIRD narrow bridge`);
    for (const channel of CHANNELS) {
      assert.match(source, new RegExp(`ipcRenderer\\.invoke\\("window-controls:${channel}"`), `${file} exposes ${channel}`);
    }
    assert.match(source, /THREE host-only bridges/);
  }
  assert.match(hostJs, /controls\.mode\(\)/, "the renderer asks the main process before drawing buttons");
  assert.match(hostJs, /dblclick/, "double-click toggles maximize on the frameless fallback");
  assert.match(hostJs, /querySelectorAll\("\[data-win-action\]"\)/);
  assert.doesNotMatch(hostJs, /ipcRenderer/, "the host page itself never touches raw IPC");
});
