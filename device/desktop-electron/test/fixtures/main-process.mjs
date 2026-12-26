import { EventEmitter } from "node:events";
import Module, { createRequire } from "node:module";
import { spawn as realSpawn } from "node:child_process";
import { fileURLToPath } from "node:url";
const require = createRequire(import.meta.url);
const nodeExe = process.execPath;
const config = JSON.parse(process.env.MAIN_FIXTURE);
const record = (kind, data = {}) => process.send?.({ kind, ...data });
// Window state lives under `%LOCALAPPDATA%\Summrise`: point LOCALAPPDATA at the per-test private
// root so the state file is `<root>/Summrise/desktop-window.json`, never the real user's profile.
process.env.LOCALAPPDATA = process.env.MAIN_PRIVATE_ROOT;
const windows = [];
const ipcHandlers = new Map();
let controlHandler;
let trayMenu = [];
let appMenu;
let focusedWindow = null;
let resolveReady;
let nativeReady = false;
let helper;
let finished = false;
const app = new EventEmitter();
Object.assign(app, {
  requestSingleInstanceLock: () => !config.loseLock,
  commandLine: { appendSwitch() {} },
  whenReady: () => new Promise(resolve => { resolveReady = resolve; }),
  isReady: () => nativeReady,
  getPath: () => process.env.MAIN_PRIVATE_ROOT,
  getVersion: () => "fixture",
  getAppPath: () => fileURLToPath(new URL("../../", import.meta.url)),
  setAppUserModelId() {},
  quit() {
    let prevented = false;
    app.emit("before-quit", { preventDefault() { prevented = true; } });
    record("quit", { prevented });
    if (!prevented && !finished) { finished = true; record("allowed-exit"); setTimeout(() => process.exit(0), 70); }
  },
  // The CLI checks answer through `app.exit(code)`: record the code, then end the child so the test
  // can observe both the answer and the absence of any surface.
  exit(code) {
    record("exit", { code });
    if (!finished) { finished = true; setTimeout(() => process.exit(code), 80); }
  },
});
class Contents extends EventEmitter {
  session = { setPermissionRequestHandler() {}, setPermissionCheckHandler() {} };
  url = "about:blank";
  zoom = 1;
  setWindowOpenHandler() {} isDestroyed() { return false; }
  getURL() { return this.url; } getTitle() { return "fixture"; }
  loadURL(url) { this.url = url; record("view-load", { url }); return Promise.resolve(); }
  send() {} canGoBack() { return false; } canGoForward() { return false; }
  setZoomFactor(factor) { this.zoom = factor; record("set-zoom-factor", { id: this.id, factor }); }
  getZoomFactor() { record("get-zoom-factor", { id: this.id, factor: this.zoom }); return this.zoom; }
  reload() { record("reload", { id: this.id }); }
  toggleDevTools() { record("devtools", { id: this.id }); }
  executeJavaScript(script) { record("hash", { id: this.id, script }); return Promise.resolve(); }
}
class Window extends EventEmitter {
  webContents = new Contents();
  contentView = { addChildView() {}, removeChildView() {} };
  dead = false;
  maximized = false;
  fullscreen = false;
  constructor(options) {
    super();
    if (config.windowThrows) throw new Error("fixture window failure");
    // A browser-session window creation failure (G8-B): the 9444 `browserOpen` door throws for a
    // "Summrise Browser — …" window while the main/host windows still build, so the New Browser
    // Session fallback can be exercised.
    if (config.browserWindowThrows && /^Summrise Browser — /.test(String(options?.title || ""))) {
      throw new Error("fixture browser window failure");
    }
    this.id = windows.length; windows.push(this); record("window", { id: this.id, options });
    this.options = options;
    this.visible = false;
    // Give the contents its window id so a `set-zoom-factor` record names the window it applied to.
    this.webContents.id = this.id;
  }
  loadFile(file, options) { this.webContents.url = `file://${file}`; record("file", { id: this.id, file, options }); return Promise.resolve(); }
  loadURL(url) {
    this.webContents.url = url;
    record("load", { id: this.id, url });
    return config.loadFails ? Promise.reject(new Error("fixture load failure")) : Promise.resolve();
  }
  static getFocusedWindow() { return focusedWindow; }
  isDestroyed() { return this.dead; } isMinimized() { return false; } isVisible() { return this.visible; }
  setTitle() {} restore() {} show() { this.visible = true; record("show", { id: this.id }); }
  focus() { record("focus", { id: this.id }); focusedWindow = this; }
  hide() { this.visible = false; record("hide", { id: this.id }); if (focusedWindow === this) focusedWindow = null; }
  destroy() { this.dead = true; if (focusedWindow === this) focusedWindow = null; record("destroy", { id: this.id }); }
  // `close()` is the real window close path the menu's `close-window` row calls: it emits `close`
  // with a vetoable event; the main and host close handlers prevent it and hide to the tray, so an
  // un-vetoed `close()` (a window with no handler) falls through to destroy like Electron's.
  close() {
    let prevented = false;
    this.emit("close", { preventDefault() { prevented = true; record("close-prevented", { id: this.id }); } });
    if (!prevented) this.destroy();
  }
  getBounds() { return { x: 0, y: 0, width: 1200, height: 800 }; }
  // Window-state fixture: the normal (restore-to) bounds are the constructed bounds unless a test
  // pins a recognisable rectangle with MAIN_FIXTURE.normalBounds. `maximize`/`setFullScreen` only
  // record; they do not re-emit the Electron events, so a restore cannot look like a user action.
  getNormalBounds() {
    return config.normalBounds || {
      x: this.options?.x ?? 0, y: this.options?.y ?? 0,
      width: this.options?.width ?? 1200, height: this.options?.height ?? 800,
    };
  }
  maximize() { this.maximized = true; record("maximize", { id: this.id }); }
  unmaximize() { this.maximized = false; record("unmaximize", { id: this.id }); }
  isMaximized() { return this.maximized; }
  isFullScreen() { return this.fullscreen; }
  setFullScreen(flag) { this.fullscreen = !!flag; record("set-fullscreen", { id: this.id, flag: !!flag }); }
}
class Tray extends EventEmitter {
  constructor(icon) { super(); record("tray", { icon }); }
  setToolTip(tip) { record("tray-tooltip", { tip }); }
  setContextMenu(menu) { trayMenu = menu; record("tray-menu", { menu }); }
}
class View { constructor() { record("view"); } webContents = new Contents(); setBounds() {} setVisible() {} }
// `screen` speaks the real Electron shape: each Display carries a `workArea` (DIP). Tests can shape
// the displays with MAIN_FIXTURE.displays, accepting either bare workAreas or Display-like objects.
const displays = (config.displays || [{ x: 0, y: 0, width: 1920, height: 1040, scaleFactor: 1 }]).map((d, i) => {
  const area = d.workArea || d;
  return {
    id: d.id ?? i + 1,
    workArea: { x: area.x, y: area.y, width: area.width, height: area.height },
    scaleFactor: d.scaleFactor ?? area.scaleFactor ?? 1,
  };
});
const electron = { app, BrowserWindow: Window, WebContentsView: View, Tray,
  screen: { getPrimaryDisplay: () => displays[0], getAllDisplays: () => displays },
  Menu: {
    // `main.ts` builds the application menu from `buildAppMenu(...)` and the tray context menu from
    // `tray-menu.js`; both arrive here. The template is recorded (functions are dropped by the IPC
    // serialization) and `setApplicationMenu` above keeps the installed one so a message can click a row.
    setApplicationMenu(menu) { appMenu = menu; record("application-menu", { template: menu }); },
    buildFromTemplate(rows) { record("menu-template", { template: rows }); return rows; },
  },
  nativeImage: { createEmpty() { return {}; }, createFromPath() { return { getSize: () => ({ width: 32, height: 32 }), isEmpty: () => false }; } },
  ipcMain: { handle(channel, handler) { ipcHandlers.set(channel, handler); } }, Notification: class { show() { record("notification"); } },
  session: { defaultSession: { setPermissionRequestHandler() {}, setPermissionCheckHandler() {} } },
  dialog: {
    showErrorBox(title, text) { record("diagnostic", { title, text }); },
    showMessageBox(...args) {
      const options = args.find((arg) => arg && typeof arg === "object" && !("webContents" in arg)) || {};
      record("dialog", { type: options.type, title: options.title, message: options.message, detail: options.detail });
      return Promise.resolve({ response: 1 });
    },
  },
  shell: { openExternal() { record("external"); }, openPath(p) { record("open-path", { path: p }); return Promise.resolve(""); } },
  clipboard: { writeText(text) { record("clipboard", { text }); } },
};
const originalLoad = Module._load;
Module._load = function(request, parent, isMain) {
  if (request === "electron") return electron;
  if (request === "child_process") return { ...require("node:child_process"), spawn(command, argv, options) {
    if (/summrise-helper\.exe$/i.test(command)) {
      const fixture = fileURLToPath(new URL("./helper-process.mjs", import.meta.url));
      helper = realSpawn(config.mode === "missing" ? "/missing/helper" : nodeExe, config.mode === "missing" ? [] : [fixture, config.mode || "ready", String(config.delay || 0)], { ...options, env: { ...process.env, NODE_OPTIONS: "" } });
      record("helper", { pid: helper.pid });
      helper.on("exit", (code) => record("helper-exit", { pid: helper.pid, code }));
      return helper;
    }
    throw new Error(`Unexpected spawn ${command}`);
  }};
  // The fixture's process.execPath names the installed desktop exe; report it present so the
  // required `executable` self-check item passes under plain Node.
  if (request === "fs") return { ...require("node:fs"), existsSync(p) { return /SummriseDesktop\.exe$/i.test(String(p)) || require("node:fs").existsSync(p); } };
  // The HTTP/socket facade represents the external runtime and never binds a product port.
  if (request === "http") return { ...require("node:http"), createServer(handler) { controlHandler = handler; return { listen() { record("listen"); }, close() {} }; }, get(_url, _opts, cb) {
    const req = new EventEmitter(); req.destroy = () => {};
    // `offline: true` makes the device liveness probe fail so the main window shows `offline.html`.
    if (config.offline) { setImmediate(() => req.emit("error", new Error("fixture offline"))); return req; }
    setImmediate(() => cb({ statusCode: 200, resume() {} }));
    return req;
  }};
  return originalLoad.call(this, request, parent, isMain);
};
// The entry probe/session surface: hub `/health` is reachable only when `config.hubReachable` says
// so (the old device-only tests default to the local fallback); the local `/session` answers with
// `config.sessionHubOrigin` when set, else a plain local-scope session without a hub origin. Any
// other fetch (the CDP /json/version self-check) keeps the permissive `{}` answer.
globalThis.fetch = async (url, options) => {
  const target = String(url);
  record("fetch", { url: target, credentials: options?.credentials });
  if (target.includes("/session")) {
    const body = config.sessionHubOrigin
      ? { authenticated: true, via: "local", scope: "local", device_id: "fixture-device", hub_origin: config.sessionHubOrigin }
      : { authenticated: true, via: "local", scope: "local", device_id: "fixture-device" };
    return { ok: true, status: 200, redirected: false, text: async () => JSON.stringify(body) };
  }
  if (target.includes("/health")) {
    if (config.hubReachable) {
      return {
        ok: true,
        status: 200,
        redirected: false,
        text: async () => JSON.stringify(config.hubHealth || { ok: true, role: "hub", scope: "hub" }),
      };
    }
    if (config.hubThrows) throw new Error("fixture hub unreachable");
    return { ok: false, status: config.hubStatus || 503, redirected: false, text: async () => "" };
  }
  // Break-glass operator routes (hardening A1): the desktop's Stop/Resume AI Work rows POST here.
  // Record the request (method, headers, body) so the suite can pin the Origin header and JSON body,
  // and answer with config.operator's status/body (or throw/hang for the failure paths).
  if (target.includes("/api/local/operator/")) {
    const op = config.operator || {};
    const route = target.endsWith("/operator/stop") ? "stop" : target.endsWith("/operator/pause") ? "pause" : "snapshot";
    record("operator-request", {
      url: target,
      route,
      method: options?.method || "GET",
      headers: options?.headers || {},
      body: typeof options?.body === "string" ? options.body : null,
    });
    if (op.throw) throw new Error(op.throw);
    if (op.hang) {
      return new Promise((_, reject) => {
        const abort = () => reject(Object.assign(new Error("The operation was aborted"), { name: "AbortError" }));
        if (options?.signal?.aborted) abort();
        else options?.signal?.addEventListener("abort", abort, { once: true });
      });
    }
    const status = op.status ?? 200;
    const body = route === "stop"
      ? (op.stopBody ?? { v: 1, ok: true, scope: "all", paused: true, changed: true, operator_paused: true, revision: 1, approvals_cancelled: 0, calls_cancelled: 2, at_ms: 1 })
      : route === "pause"
        ? (op.pauseBody ?? { v: 1, ok: true, scope: "all", paused: false, changed: true, operator_paused: false, revision: 2, approvals_cancelled: 0, at_ms: 2 })
        : (op.snapshotBody ?? { v: 1, operator_paused: false, control: { revision: 2, operator_paused: false, paused_tasks: [] }, pending_approvals: [], in_flight: [], tasks: [], policy_revision: 1, page_present: true, page_viewers: 1, at_ms: 3 });
    return { ok: status >= 200 && status < 300, status, redirected: false, text: async () => JSON.stringify(body) };
  }
  return { ok: true, status: 200, redirected: false, text: async () => "{}" };
};
Object.defineProperty(process, "platform", { value: config.platform || "win32" });
Object.defineProperty(process, "execPath", { value: "C:\\Private\\desktop\\SummriseDesktop.exe" });
// The CLI checks read SESSIONNAME as the Node stand-in for the Win32 session id: set it only when
// the test says which session it is simulating, so an unset value keeps its "unreadable" meaning.
if (config.sessionName !== undefined) process.env.SESSIONNAME = config.sessionName;
else delete process.env.SESSIONNAME;
process.argv = ["SummriseDesktop.exe", ...(config.argv || [])];
require("../../src/main.js");
process.on("message", message => {
  if (message.action === "ready") { nativeReady = true; resolveReady?.(); }
  if (message.action === "second") app.emit("second-instance", {}, message.argv || []);
  if (message.action === "quit") app.quit();
  if (message.action === "paint") for (const win of windows) win.emit("ready-to-show");
  // `finish-load` with a `url` (optional `title`, default the main window) simulates a top-level load
  // completing at that URL — the per-origin zoom binder reads `webContents.getURL()` on every load.
  if (message.action === "finish-load") {
    if (message.url !== undefined) {
      const target = message.title
        ? windows.find(w => w.options?.title === message.title)
        : windows.find(w => w.options?.title === "Summrise");
      if (target) target.webContents.url = message.url;
    }
    for (const win of windows) win.webContents.emit("did-finish-load");
  }
  // Simulate a main-frame navigation (CDP-driven or a link) so the tripwire can be exercised.
  if (message.action === "navigate") {
    const target = windows.find(w => w.options?.title === "Summrise");
    if (target) {
      target.webContents.url = message.url;
      target.webContents.emit("did-navigate", {}, message.url);
    }
  }
  // Simulate a main-frame load failure for the current entry page (hub fails mid-load).
  if (message.action === "fail-load") {
    const target = windows.find(w => w.options?.title === "Summrise");
    if (target) {
      target.webContents.emit("did-fail-load", {}, message.errorCode ?? -2, "fixture load failure", message.url, message.isMainFrame !== false);
    }
  }
  // Flip the fixture's hub liveness mid-run (the retry loop / tray hub choice recovering).
  if (message.action === "hub") {
    config.hubReachable = !!message.reachable;
    if (message.sessionHubOrigin !== undefined) config.sessionHubOrigin = message.sessionHubOrigin;
    record("hub-config", { reachable: config.hubReachable });
  }
  // Flip the fixture device's liveness mid-run: the local-first retry loop recovers from offline.
  if (message.action === "device") {
    config.offline = !message.reachable;
    record("device-config", { reachable: !!message.reachable });
  }
  if (message.action === "close") for (const win of windows) win.close();
  // Click an installed application-menu row by its id or label: the template's click handlers only
  // exist in this child, so the test drives them by name.
  if (message.action === "menu-click") {
    let found = null;
    for (const section of appMenu || []) {
      for (const row of section.submenu || []) {
        if ((message.id && row.id === message.id) || (message.label && row.label === message.label)) { found = row; break; }
      }
      if (found) break;
    }
    if (!found) record("menu-missing", { id: message.id, label: message.label });
    else { found.click(); record("menu-clicked", { id: found.id, label: found.label }); }
  }
  // Focus a desktop/session window by exact title or title prefix, or clear focus: the fixture's
  // `BrowserWindow.getFocusedWindow()` answers whoever was focused last.
  if (message.action === "focus-window") {
    const target = windows.find(w => (message.title && w.options?.title === message.title) ||
      (message.prefix && String(w.options?.title || "").startsWith(message.prefix)));
    if (target) target.focus(); else record("focus-missing", { title: message.title, prefix: message.prefix });
  }
  if (message.action === "focus-none") { focusedWindow = null; record("focus-none"); }
  // Click a tray row by its label (the tray rows are rebuilt on every health poll; the latest menu is
  // the one the operator would click).
  if (message.action === "tray-click") {
    const findRow = (rows, label) => {
      for (const row of rows || []) {
        if (row.label === label) return row;
        if (row.submenu) { const hit = findRow(row.submenu, label); if (hit) return hit; }
      }
      return null;
    };
    const row = findRow(trayMenu, message.label);
    if (!row || typeof row.click !== "function") record("tray-missing", { label: message.label });
    else { row.click(); record("tray-clicked", { label: message.label, action: row.action }); }
  }
  // Drive the 9444 loopback control server without a real socket: the same handler a localhost POST hits.
  if (message.action === "http") {
    let status;
    const res = {
      setHeader() {}, writeHead(code) { status = code; },
      end(body) { record("http", { url: message.url, method: message.method || "POST", status, body: typeof body === "string" ? body : "" }); },
    };
    controlHandler?.({ url: message.url, method: message.method || "POST", headers: {} }, res);
  }
  if (message.action === "late-tray") {
    const clickAll = (rows) => {
      for (const row of rows || []) {
        if (row.submenu) clickAll(row.submenu);
        else if (row.label !== "Quit Summrise" && typeof row.click === "function") row.click();
      }
    };
    clickAll(trayMenu);
  }
  if (message.action === "late-ipc") {
    const host = windows.find(w => w.webContents.url.includes("host.html"));
    for (const channel of ["embedded-dsh:open", "embedded-browser:recover"]) {
      ipcHandlers.get(channel)?.({ sender: host?.webContents, senderFrame: { url: host?.webContents.url } });
    }
    record("late-ipc");
  }
  if (message.action === "late-http") {
    let status;
    controlHandler?.({ url: "/api/browser-session/open", method: "POST", headers: {} }, { setHeader() {}, writeHead(code) { status = code; }, end() { record("late-http", { status }); } });
  }
  if (message.action === "snapshot") record("snapshot");
});
record("loaded");
