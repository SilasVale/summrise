import { EventEmitter } from "node:events";
import Module, { createRequire } from "node:module";
import { spawn as realSpawn } from "node:child_process";
import { fileURLToPath } from "node:url";
const require = createRequire(import.meta.url);
const nodeExe = process.execPath;
const config = JSON.parse(process.env.MAIN_FIXTURE);
const record = (kind, data = {}) => process.send?.({ kind, ...data });
const windows = [];
const ipcHandlers = new Map();
let controlHandler;
let trayMenu = [];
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
  setWindowOpenHandler() {} isDestroyed() { return false; }
  getURL() { return this.url; } getTitle() { return "fixture"; }
  loadURL(url) { this.url = url; record("view-load", { url }); return Promise.resolve(); }
  send() {} canGoBack() { return false; } canGoForward() { return false; }
  setZoomFactor() {} getZoomFactor() { return 1; }
}
class Window extends EventEmitter {
  webContents = new Contents();
  contentView = { addChildView() {}, removeChildView() {} };
  dead = false;
  constructor(options) {
    super();
    if (config.windowThrows) throw new Error("fixture window failure");
    this.id = windows.length; windows.push(this); record("window", { id: this.id, options });
  }
  loadFile(file, options) { this.webContents.url = `file://${file}`; record("file", { id: this.id, file, options }); return Promise.resolve(); }
  loadURL(url) {
    this.webContents.url = url;
    record("load", { id: this.id, url });
    return config.loadFails ? Promise.reject(new Error("fixture load failure")) : Promise.resolve();
  }
  isDestroyed() { return this.dead; } isMinimized() { return false; }
  setTitle() {} restore() {} show() { record("show", { id: this.id }); }
  focus() { record("focus", { id: this.id }); } hide() { record("hide", { id: this.id }); }
  destroy() { this.dead = true; record("destroy", { id: this.id }); }
  getBounds() { return { x: 0, y: 0, width: 1200, height: 800 }; }
}
class Tray extends EventEmitter { constructor() { super(); record("tray"); } setToolTip() {} setContextMenu(menu) { trayMenu = menu; record("tray-menu"); } }
class View { constructor() { record("view"); } webContents = new Contents(); setBounds() {} setVisible() {} }
const electron = { app, BrowserWindow: Window, WebContentsView: View, Tray,
  Menu: { setApplicationMenu() {}, buildFromTemplate: rows => rows },
  nativeImage: { createEmpty() { return {}; }, createFromPath() { return { getSize: () => ({ width: 32, height: 32 }), isEmpty: () => false }; } },
  ipcMain: { handle(channel, handler) { ipcHandlers.set(channel, handler); } }, Notification: class { show() { record("notification"); } },
  session: { defaultSession: { setPermissionRequestHandler() {}, setPermissionCheckHandler() {} } },
  dialog: { showErrorBox(title, text) { record("diagnostic", { title, text }); }, showMessageBox() { record("dialog"); return Promise.resolve({ response: 1 }); } },
  shell: { openExternal() { record("external"); }, openPath(p) { record("open-path", { path: p }); return Promise.resolve(""); } },
  clipboard: { writeText(text) { record("clipboard", { text }); } },
};
const originalLoad = Module._load;
Module._load = function(request, parent, isMain) {
  if (request === "electron") return electron;
  if (request === "child_process") return { ...require("node:child_process"), spawn(command, argv, options) {
    if (/summrise-shell\.exe$/i.test(command)) {
      record("fallback", { argv, options });
      const marker = realSpawn(nodeExe, ["-e", "process.exit(0)"], options);
      return marker;
    }
    if (/summrise-helper\.exe$/i.test(command)) {
      const fixture = fileURLToPath(new URL("./helper-process.mjs", import.meta.url));
      helper = realSpawn(config.mode === "missing" ? "/missing/helper" : nodeExe, config.mode === "missing" ? [] : [fixture, config.mode || "ready", String(config.delay || 0)], { ...options, env: { ...process.env, NODE_OPTIONS: "" } });
      record("helper", { pid: helper.pid });
      helper.on("exit", (code) => record("helper-exit", { pid: helper.pid, code }));
      return helper;
    }
    throw new Error(`Unexpected spawn ${command}`);
  }};
  if (request === "fs") return { ...require("node:fs"), existsSync(p) { return /summrise-shell\.exe$/i.test(String(p)) || /SummriseDesktop\.exe$/i.test(String(p)) || require("node:fs").existsSync(p); } };
  // The HTTP/socket facade represents the external runtime and never binds a product port.
  if (request === "http") return { ...require("node:http"), createServer(handler) { controlHandler = handler; return { listen() { record("listen"); }, close() {} }; }, get(_url, _opts, cb) {
    const req = new EventEmitter(); req.destroy = () => {};
    setImmediate(() => cb({ statusCode: 200, resume() {} }));
    return req;
  }};
  return originalLoad.call(this, request, parent, isMain);
};
globalThis.fetch = async () => ({ ok: true, text: async () => "{}" });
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
  if (message.action === "close") for (const win of windows) win.emit("close", { preventDefault() { record("close-prevented", { id: win.id }); } });
  if (message.action === "late-tray") { for (const row of trayMenu) if (row.label !== "Quit") row.click?.(); }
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
