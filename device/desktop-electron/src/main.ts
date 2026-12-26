// Summrise Desktop — the thin Electron host (B2), restored route-A (2026-12-15).
//
// RUST OWNS THE DEVICE; THIS FILE OWNS WINDOWS, BOUNDS, THE TRAY AND RETRIES. The device pages,
// data, grouping, counts and tokens are the device's. This file is view/host glue only, and it
// holds no page server, no SPA, no shim and no page translation.
//
// TWO WINDOWS, ONE PRIVILEGED FRAME:
//   * the MAIN window is LOCAL-FIRST (2026-12-17 architecture): it loads THIS machine's local entry
//     (`http://127.0.0.1:<SUMMRISE_PORT>/`, 7737 by default) whenever it answers, and the static
//     `offline.html` when it does not. There is no hub/public-console origin, no login page and no
//     hub-origin precedence in the runtime. The main window has NO preload, so the local page — or
//     anything it navigates to — cannot reach IPC at all. There is no console window.
//   * the HOST window (`hostWin`) is hidden at boot and loads `src/host.html`. It is the ONLY frame
//     with `preload.js`, and it hosts the two native `WebContentsView`s: the browser an AI also
//     drives over CDP :9333, and the harness on this machine's loopback. The `--browser`/`--harness`
//     launch args (and a second instance carrying them) open it; the tray is minimal plus the
//     break-glass Stop AI Work / Resume AI Work rows.
//
// EVERY SHELL WINDOW USES THE PLATFORM'S NATIVE FRAME (`window-chrome.ts`): the OS draws the title
// bar, drag region, caption buttons and resize edges, and page content begins below the caption. No
// hidden titlebar overlay, no frameless fallback and no page-drawn caption buttons.
//
// THE ONE IPC DOOR is `ipcHandle` below: `ipcMain.handle` is called there and nowhere else, and
// `frameOk` admits only the host window's own `webContents` (plus the URL policy's second half). The
// main window and every other frame are refused before a handler runs. `test/ipc-door.test.mjs` pins
// the single-door structure and the channel set against the preload.
//
// THE 9444 LOOPBACK SERVER IS A CONTROL API, NOT A PAGE SERVER (Ruling 8): it keeps
// browser-open/close/list and icon-status; the two agent-task routes died with the wait page.
//
// The policy lives in two Rust crates and is required here as wasm (`summrise_url_policy` for URL/
// origin/port decisions, `summrise_shell_policy` for everything else). Where a decision composes a
// url-policy predicate, THIS file evaluates the predicate and passes its answer in — the two crates
// must not depend on each other, because each glue compiles its own `.wasm` and the port state would
// exist twice.
import { app, BrowserWindow, Tray, Menu, nativeImage, ipcMain, Notification, session, screen, dialog, shell, clipboard } from "electron";
import * as path from "path";
import * as fs from "fs";
import * as http from "http";
import { startHelperHost, HelperHost } from "./helper-host";
import { windowChrome } from "./window-chrome";
// THE SHORTCUT MENU (G8-A): the desktop's ten Session/Window rows as one table, consumed by the
// application menu below and (for the four Session rows) the tray's New ▸ submenu. The AI section
// carries the break-glass Stop AI Work / Resume AI Work rows (hardening A1); the Help section carries
// About/version, diagnostics and the data folder that the tray no longer lists. Application
// accelerators only — no system-wide hotkey; see `app-menu.ts` for why and for the window zoom clamp.
import { buildAppMenu, steppedZoom, ZOOM_STEP, type MenuAction, type SessionAction } from "./app-menu";
// THE SESSION DEEP LINKS (G8-B): the four Session fragments, the JSON-escaped hash script and the
// hash-vs-load decision. The target is the MAIN window; this host has no console window.
import { sessionFragment, hashScript, deepLinkTarget } from "./console-links";
// WINDOW STATE (G9): where the two desktop windows remember their DIP geometry, maximized/fullscreen
// state and per-origin page zoom. The pure rules live in the hand-written `src/window-state.js`
// (+ `.d.ts` twin), which owns the state file format. The file is
// `%LOCALAPPDATA%\Summrise\desktop-window.json` — a DIFFERENT file from the device's own state,
// and never the device data directory.
import {
  windowStatePath, readWindowState, restoreWindowRecord, recordWindow, saveWindowRecord,
  zoomOriginOf, zoomForOrigin, recordZoom,
  WINDOW_DEFAULT, WINDOW_MIN, SAVE_DEBOUNCE_MS,
  type WindowKey, type DisplayArea, type RestoredWindow,
} from "./window-state";

import {
  isBaseOrigin, frameUrlOk, controlOriginOk, sanitizeBrowserUrl, certBypassAllowed, agentBase,
  getAgentPort, setAgentPort, parseAgentPort, setDshPort, dshBase, dshOrigins, isDshUrl,
} from "./summrise_url_policy";
import {
  deviceToken, tokenCacheFresh, authorization, resolveDshPort,
  trayIconName, windowIconName, usesAppUserModelId, aumidReport, agentHostLabel, shellConstants,
  forbiddenFrame, cdpEndpoint,
  dshTarget, embeddedPopupTarget, embeddedRecoverUrl, shownUrl, dshPopupTarget, dshHome,
  controlPath, controlQuery, controlIsPreflight, controlRoute, corsAllowOrigin,
  nextRetryMs, shouldRetryLoad, statusIsAlive, tripwireLog,
  cdpUserAgent, cdpUserAgentOurs, cdpSelfCheckOk, cdpWarningForeign, cdpWarningNotResponding,
  cdpWarningUnreachable, refreshTrayHealth, trayShouldWatch,
} from "./summrise_shell_policy";
// THE TWO EMBEDDED VIEWS ARE ONE MODULE, INSTANTIATED TWICE. `embedded-slot.ts` holds the pattern
// (state, place, navigate, reload, recover) and this file builds BOTH instances from it, with the
// differences that are load-bearing passed in as configuration: the load door, the popup decision,
// the recovery target, the state's url fallback, the `gone` channel, and the browser-only nav
// channel. Every `ipcHandle` registration stays HERE, because this file holds the ONE IPC door.
import { embeddedSlot, EmbeddedNavSlot, EmbeddedSlot, SlotBounds } from "./embedded-slot";
// THE BROWSER-SESSION WINDOWS ARE THEIR OWN MODULE. It owns the session table and the three
// operations an AI drives; this file lends it the one load door, the window icon and the cap.
import {
  browserSessionsBind, browserOpen, browserClose, browserList, browserCloseAll,
} from "./browser-sessions";

/** EVERY POLICY NUMBER THIS HOST READS, from `device/summrise-shell-policy`; `shellConstants()` is the
 *  one parse. A key the host no longer reads (the agent task, the menu flush, the scheduled-task timeout,
 *  the control probe, the harness-table fetch) is NOT declared here — the crate's table still carries
 *  it, but this interface is the shell's half of the contract, not a copy of the crate's. */
interface ShellConstants {
  CDP_PORT: number; CTRL_PORT: number; MAX_BROWSER_WINDOWS: number;
  RETRY_START_MS: number; TRIPWIRE_BACKOFF_MS: number;
  AGENT_PROBE_BOOT_MS: number; AGENT_PROBE_TRAY_MS: number; AGENT_PROBE_DEFAULT_MS: number;
  STATUS_FETCH_MS: number; CDP_CHECK_MS: number; TRAY_POLL_MS: number;
  CORS_ALLOW_METHODS: string; CORS_ALLOW_HEADERS: string; CORS_VARY: string;
  FORBIDDEN_ORIGIN: string; NOT_FOUND: string;
  ABOUT_BLANK: string; DESKTOP_AUMID: string; AUMID_SET_FAILED: string;
}
const K: ShellConstants = JSON.parse(shellConstants());
// The handful the shell reads often enough that `K.` at every use site would be noise. They are still
// the table's values — destructuring a copy of the parse, not a second declaration.
const {
  AGENT_PROBE_DEFAULT_MS, AGENT_PROBE_BOOT_MS, AGENT_PROBE_TRAY_MS,
  STATUS_FETCH_MS, CDP_CHECK_MS, TRAY_POLL_MS, RETRY_START_MS, TRIPWIRE_BACKOFF_MS,
} = K;

import { installRootFrom } from "./install-root";
// THE INSTALL ROOT is `<install>`: the installed app is `<install>\desktop\resources\app.asar`, so
// its `src` is four levels below it. `<install>\etc\config.yaml` (token, agent port) and every other
// install-root-relative path derive from this one const.
const INSTALL_ROOT = installRootFrom(__dirname);
// WINDOW STATE (G9) paths and the field rollback switch. Lazily evaluated: `app.getPath("userData")`
// runs only when a window is built or flushed, never at module load. `SUMMRISE_WINDOW_STATE=0`
// disables both restoring and saving and leaves the state file untouched.
const windowStateFile = (): string => windowStatePath(process.env, app.getPath("userData"));
const WINDOW_STATE_ENABLED = process.env.SUMMRISE_WINDOW_STATE !== "0";
// THE SELF-CHECK IS A HOST-OWNED READ over those same paths (see the route branch below). It is its
// own module — fs/crypto and nothing else — so the facts it composes are testable without Electron.
import { collectSelfCheck, SELF_CHECK_METHOD, SELF_CHECK_PATH } from "./self-check";
let _tokenCache: { at: number; tok: string | null } = { at: 0, tok: null };
function agentToken(fresh = false): string | null {
  if (!fresh && tokenCacheFresh(_tokenCache.at, Date.now())) return _tokenCache.tok;
  let raw: string | undefined;
  try {
    raw = fs.readFileSync(path.join(INSTALL_ROOT, "etc", "config.yaml"), "utf8");
  } catch { /* no local config — vitals stay hidden, same as before */ }
  // The pattern is the policy crate's and deliberately NARROWER than the CLI's parser. The failure
  // mode if the issued token ever stops matching is SILENT (no credential, 401, blank vitals), so
  // widen it in the crate before debugging here.
  const tok = deviceToken(raw) ?? null;
  _tokenCache = { at: Date.now(), tok };
  return tok;
}
function authHeaders(): Record<string, string> {
  const value = authorization(agentToken());
  return value ? { authorization: value } : {};
}
// Agent bind port (custom-port installs): SUMMRISE_PORT (the device's own precedence), then the
// written device.port, then the pre-first-run config.yaml server.port, else 7737. Resolved once at
// boot before any probe/window; the Rust URL policy's predicates follow via setAgentPort.
import { readDevicePort } from "./device-port";
// THE ENTRY DECISIONS: the local-entry port, the local-or-offline target choice and the local
// document tripwire. Local-first (2026-12-17): the hub/public-console origin is retired, so there is
// no second origin to probe or prefer. Pure CJS, no Electron, pinned by `test/hub-entry.test.mjs`;
// this file owns WHEN they run.
import {
  localEntryBase, chooseEntryTarget, isLocalEntryPage, isAdmittedEntryPage,
  DEFAULT_LOCAL_PORT, type EntryTarget,
} from "./hub-entry";
// START-VISIBLE BY DEFAULT (operator route-A decision, 2026-12-15): the window shows at launch.
// `SUMMRISE_START_VISIBLE=0` restores the old tray-first start; `--show` is still accepted and is
// now an affirmation, not the trigger. Closing the window still hides to the tray (see below).
const START_VISIBLE = process.env.SUMMRISE_START_VISIBLE !== "0";
/** `--browser`/`--harness` open the thin host window on that tab (the tray is hidden by Windows 11 by
 *  default and the deploy needs to photograph the panes). A SECOND instance routes them too. The
 *  main window always targets this machine's local entry when it answers, else the offline page. */
type DesktopPhase = "waiting" | "running" | "closing" | "quit-ready";
type StartupIntent = "main" | "browser" | "harness";
let phase: DesktopPhase = "waiting";
const startupIntents: StartupIntent[] = [];
if (process.argv.includes("--harness")) startupIntents.push("harness");
else if (process.argv.includes("--browser")) startupIntents.push("browser");
let helperHost: HelperHost | undefined;
let shutdown: Promise<void> | undefined;
const stopUi: Array<() => void> = [];
function dispatchIntent(intent: StartupIntent): void {
  if (phase !== "running") return;
  if (intent === "main") focusMain();
  else openHost(intent);
}
function requestIntent(intent: StartupIntent): void {
  if (phase === "waiting") startupIntents.push(intent);
  else dispatchIntent(intent);
}
// THE DIAGNOSTICS TRIO ARE THEIR OWN MODULE (hand-written JS): the diagnostics/About texts and the
// desktop data folder, naming the local entry. This file owns only WHEN they run (the application
// menu's Help rows) and what copying/opening does (clipboard / dialog / folder).
import { desktopDataFolder, diagnosticsText, aboutText } from "./shell-diagnostics";
// THE TRAY'S ROWS AND TOOLTIP ARE DATA (`tray-menu.js`): the minimal top-level rows plus the
// break-glass Stop AI Work / Resume AI Work rows, the New ▸ Session submenu and the version ·
// Local/Group · state tooltip. This file maps each action to its one effect.
import {
  TRAY_GROUP_LOCAL,
  TRAY_STATE_REMOVED,
  trayGroupFromStatus,
  trayMenuRows,
  trayRemovedFromStatus,
  trayTooltip,
  type TrayRow,
} from "./tray-menu";
// THE INSTALLER'S CLI CHECKS: the argument decision, the session refusal, the check items and the
// exit code they imply live in `cli-check.ts` so they are testable without Electron. This file
// supplies the facts and creates the one window the window smoke needs.
import {
  checkMode, sessionRefusal, selfCheckItems, windowCheckItems, checkReport, exitCodeFor,
  CHECK_WINDOW_LINES, CHECK_WINDOW_TIMEOUT_MS, type CheckMode,
} from "./cli-check";
// THE CHECK-MODE EXIT FLUSH (G2): on Windows a piped stdout write is asynchronous, so an immediate
// process exit can truncate the JSON document / named lines the installer CI captures. Every check
// exit waits for stdout's flush barrier (with a one-shot timeout fallback) before ending the process;
// the normal launch/quit paths below are untouched.
import { flushThenExit } from "./cli-exit";

/** The pre-first-run config.yaml `server.port`, when readable. A device writes its actual bound
 *  port to `device.port`; this covers boot before the first write. */
function configServerPort(): number | undefined {
  try {
    return parseAgentPort(fs.readFileSync(path.join(INSTALL_ROOT, "etc", "config.yaml"), "utf8")) ?? undefined;
  } catch {
    return undefined;
  }
}
/** The local entry base: SUMMRISE_PORT > device.port > config.yaml server.port > 7737. */
function resolveLocalEntry(): string {
  return localEntryBase({
    env: process.env,
    configPort: configServerPort(),
    devicePortFile: readDevicePort(process.env, INSTALL_ROOT),
    defaultPort: DEFAULT_LOCAL_PORT,
  });
}
function bootAgentPort(): number {
  const parsed = new URL(resolveLocalEntry());
  return Number.parseInt(parsed.port || (parsed.protocol === "https:" ? "443" : "80"), 10);
}
/** The entry configuration: local-first, so the only local fact the shell needs is the local entry
 *  base (`http://127.0.0.1:<device port>/`). The offline page is the fallback, never a second origin. */
interface EntryConfig {
  localEntry: string;
}
let entryConfig: EntryConfig = { localEntry: resolveLocalEntry() };
// Remote-verifiable icon facts (GET /api/shell/icon-status on the 9444 control server): every surface
// records what it resolved so local tooling can read it back.
const iconReport: Record<string, unknown> = { platform: process.platform };
function statSize(p: string): number {
  try {
    return fs.existsSync(p) ? fs.statSync(p).size : -1;
  } catch {
    return -1;
  }
}
// Brand icon for every native surface: resolve the icon path (existsSync guarded) and record the
// outcome for /api/shell/icon-status.
function resolveIcon(name: string, reportKey: string): string {
  const p = path.join(__dirname, "..", name);
  let out = "";
  try {
    out = fs.existsSync(p) ? p : "";
  } catch {
    out = "";
  }
  iconReport[reportKey] = { path: p, size: statSize(p), used: out !== "" };
  return out;
}
// Tray on Windows needs .ico; BrowserWindow takes .png on ALL platforms (Chromium's ICO parser has
// choked on PNG-compressed 256px entries, silently falling back to the stock electron.exe icon).
function appIcon(): string {
  return resolveIcon(trayIconName(process.platform), "tray");
}
function windowIcon(): string {
  return resolveIcon(windowIconName(), "window");
}
// Native-decode probe: file-exists is NOT proof Electron can use the image. Report what nativeImage
// itself says, so /api/shell/icon-status is ground truth.
function probeImage(p: string): Record<string, unknown> {
  try {
    if (!p) return { empty: true, reason: "no-path" };
    const img = nativeImage.createFromPath(p);
    const sz = img.getSize();
    return { empty: img.isEmpty(), width: sz.width, height: sz.height };
  } catch (e) {
    return { empty: true, reason: String(e).slice(0, 120) };
  }
}

/** The main window: a Rust device page (or the offline page), NO preload. */
let win: BrowserWindow | null = null;
/** The window that holds the narrow preload and the two native views. Hidden at boot; created ONCE
 *  (before the browser slot's eager `ensure()`), reloaded per open, hidden on close. */
let hostWin: BrowserWindow | null = null;
let tray: Tray | null = null;
/** The last tab the host page was asked for (`browser` at boot). */
let hostTab: "browser" | "harness" = "browser";
/** `ready-to-show` fires once per window; a second open must SHOW, not wait for an event that will
 *  never fire again. */
let hostReady = false;
/** The main window's requested device page. The device serves ONE local page now (at `/`), so
 *  this is a single-value type kept for the load loop's shape: the offline page carries it in its
 *  query, and the eventual load uses it. */
type DevicePage = "local";
let desiredPage: DevicePage = "local";
/** The entry the load loop last chose; `selectedEntryUrl()` is the tripwire's snap-back target. */
let selectedEntry: EntryTarget = { kind: "offline" };
/** Generation token: a slow probe from an old tick must not overwrite a newer evaluation's answer. */
let entryGeneration = 0;
let lastEntrySelectionLog = "";
const hostPageFile = path.join(__dirname, "host.html");
const offlinePageFile = path.join(__dirname, "offline.html");
const offlinePageName = path.basename(offlinePageFile);

/** WHAT THE TRAY KNOWS, carried between polls. Module scope so the application menu's Help rows and
 *  the tray tooltip quote the same latest observation. */
let trayFacts: { version: string; uptime: string; sessions: number; cpu: number | null; mem: number | null } =
  { version: "", uptime: "", sessions: 0, cpu: null, mem: null };
/** The last health line the poll computed; diagnostics/About quote the latest observation. */
let trayHealthLabel = "";
/** The tooltip's group slot from the last answered `/api/group/status`: `Local` until a group is
 *  joined, then `Group: <name>` with `(out of sync)` / `(recovery needed)` when applicable. Kept
 *  across a failed poll (keep-last), so a transient read failure does not flip a joined machine
 *  back to `Local`. */
let trayGroupLabel = TRAY_GROUP_LOCAL;
/** Whether the last answered status reported this machine removed (tooltip state `removed`). */
let trayGroupRemoved = false;
/** WHEN /api/status last ANSWERED (null = it never has since launch). */
let trayLastAnsweredAt: number | null = null;

/** The facts every diagnostics/About surface quotes, resolved fresh at the click: the build, the last
 *  health answer, the local entry and the desktop data folder. No credential. */
function desktopFacts() {
  return {
    version: (typeof app.getVersion === "function" ? app.getVersion() : "") || trayFacts.version || "unknown",
    electronVersion: process.versions.electron || "",
    health: trayHealthLabel || "unknown",
    localEntry: entryConfig.localEntry,
    dataFolder: desktopDataFolder(process.env, app.getPath("userData")),
  };
}

/** The "Check for updates…" dialog the tray row opens (updates are installed by the setup, never
 *  downloaded by the app; the dialog states the running version). */
function showUpdateDialog(): void {
  if (phase !== "running") return;
  void win?.focus();
  const version = (typeof app.getVersion === "function" ? app.getVersion() : "") || trayFacts.version;
  dialog.showMessageBox(win ?? undefined as unknown as BrowserWindow, {
    type: "info",
    title: "Summrise",
    message: version ? `Version ${version}` : "Version not reported",
    detail: "Updates are installed by the Summrise setup, not downloaded by the app. "
      + "Running the setup again upgrades this install and keeps it serving.",
    buttons: ["OK"],
  });
}

// ── BREAK-GLASS AI CONTROL (hardening A1, 2026-12-27) ─────────────────────────────────────────
// The read-only workbench renders no pause/resume control, so the tray and the application menu's
// AI section are the desktop's outside-the-workbench control of all AI work. Both call the local
// operator routes on this machine's loopback origin: `POST /api/local/operator/stop` pauses all AI
// work and cancels in-flight calls and pending approvals; `POST /api/local/operator/pause
// {scope:"all", paused:false}` resumes it. The routes are loopback + same-origin only: the request
// carries the local `Origin` header and no bearer token (an AI token is not a substitute). Every
// click ends in a visible dialog — success with the counts, or a failure sentence with a retry hint.
/** The local operator routes' request timeout: a break-glass click must answer quickly or say so. */
const OPERATOR_TIMEOUT_MS = 5000;

/** One local operator route answer: `ok` only when the HTTP status is 2xx and the JSON body says
 *  `ok:true`; every other outcome is a named failure the caller shows to the operator. */
interface OperatorAnswer {
  ok: boolean;
  status: number;
  body: Record<string, unknown> | null;
  failure: string;
}

/** The server's `{"error":{"code","message"}}` (or `{"error":"code","message"}`) as one sentence. */
function operatorErrorText(body: Record<string, unknown> | null): string {
  if (!body) return "";
  const error = body.error;
  let code = "";
  let message = "";
  if (error && typeof error === "object" && !Array.isArray(error)) {
    const record = error as Record<string, unknown>;
    if (typeof record.code === "string") code = record.code;
    if (typeof record.message === "string") message = record.message;
  } else if (typeof error === "string") {
    code = error;
  }
  if (!message && typeof body.message === "string") message = body.message;
  return [code, message].filter(Boolean).join(": ");
}

/** POST one local operator route with the loopback same-origin headers. No bearer: these routes are
 *  loopback + same-origin only and do not accept an AI token as a substitute. Never throws: a
 *  timeout, transport error, non-2xx or malformed body comes back as a named failure. */
async function postOperator(path: string, body: unknown): Promise<OperatorAnswer> {
  const base = agentBase();
  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), OPERATOR_TIMEOUT_MS);
  try {
    const response = await fetch(`${base}${path}`, {
      method: "POST",
      headers: { "content-type": "application/json", origin: base },
      body: JSON.stringify(body),
      signal: ctrl.signal,
    });
    const text = await response.text();
    let parsed: unknown = null;
    try { parsed = text ? JSON.parse(text) : null; } catch { /* non-JSON body */ }
    const record = parsed && typeof parsed === "object" && !Array.isArray(parsed)
      ? parsed as Record<string, unknown>
      : null;
    if (!response.ok) {
      const detail = operatorErrorText(record);
      return {
        ok: false,
        status: response.status,
        body: record,
        failure: `HTTP ${response.status}${detail ? ` ${detail}` : ""}`,
      };
    }
    if (!record || record.ok !== true) {
      return {
        ok: false,
        status: response.status,
        body: record,
        failure: "the local API answered without an ok result",
      };
    }
    return { ok: true, status: response.status, body: record, failure: "" };
  } catch (error) {
    const aborted = error instanceof Error && (error.name === "AbortError" || /abort/i.test(error.message));
    return {
      ok: false,
      status: 0,
      body: null,
      failure: aborted
        ? `no answer within ${OPERATOR_TIMEOUT_MS / 1000} s`
        : `could not reach ${base} (${error instanceof Error ? error.message : String(error)})`,
    };
  } finally {
    clearTimeout(timer);
  }
}

/** The parent for a host dialog: the main window while it is alive and visible, else no parent (a
 *  hidden window must not swallow the break-glass result). */
function dialogParent(): BrowserWindow {
  const main = win && !win.isDestroyed() && win.isVisible() ? win : undefined;
  return main as unknown as BrowserWindow;
}

/** Show one break-glass result as a visible dialog; a tray/menu click is never a silent dead click. */
function showOperatorResult(message: string, detail: string, error = false): void {
  console.log(`[summrise] operator: ${message}${detail ? ` — ${detail}` : ""}`);
  void dialog.showMessageBox(dialogParent(), {
    type: error ? "error" : "info",
    title: "Summrise",
    message,
    detail,
    buttons: ["OK"],
  });
}

/** The retry hint names the same loopback port this host resolved, so a custom-port install gets a
 *  working command. */
function operatorRetryHint(command: "stop" | "resume" | "status"): string {
  return `Retry from the tray, or run scripts/operator-stop ${command} --port ${getAgentPort()}.`;
}

/** Stop AI Work (hardening A1): pause all AI work, cancel in-flight calls and pending approvals. */
async function stopAiWork(): Promise<void> {
  if (phase !== "running") return;
  const answer = await postOperator("/api/local/operator/stop", {});
  if (phase !== "running") return;
  if (!answer.ok) {
    showOperatorResult("Could not stop AI work", `${answer.failure}. ${operatorRetryHint("stop")}`, true);
    return;
  }
  const body = answer.body ?? {};
  const paused = body.operator_paused === true || body.paused === true;
  if (!paused) {
    showOperatorResult("Could not stop AI work", `The local API answered but AI work is not paused. ${operatorRetryHint("status")}`, true);
    return;
  }
  const calls = typeof body.calls_cancelled === "number" ? body.calls_cancelled : 0;
  const approvals = typeof body.approvals_cancelled === "number" ? body.approvals_cancelled : 0;
  const callWord = calls === 1 ? "call" : "calls";
  const approvalWord = approvals === 1 ? "approval" : "approvals";
  showOperatorResult(
    `AI work stopped — ${calls} ${callWord} cancelled`,
    `Cancelled ${approvals} pending ${approvalWord}. New AI calls are paused until you choose Resume AI Work.`,
  );
}

/** Resume AI Work (hardening A1): the existing `POST /api/local/operator/pause {scope:"all",
 *  paused:false}` resume path. */
async function resumeAiWork(): Promise<void> {
  if (phase !== "running") return;
  const answer = await postOperator("/api/local/operator/pause", { scope: "all", paused: false });
  if (phase !== "running") return;
  if (!answer.ok) {
    showOperatorResult("Could not resume AI work", `${answer.failure}. ${operatorRetryHint("resume")}`, true);
    return;
  }
  const body = answer.body ?? {};
  if (body.operator_paused === true || body.paused === true) {
    showOperatorResult("Could not resume AI work", `The local API answered but AI work is still paused. ${operatorRetryHint("status")}`, true);
    return;
  }
  showOperatorResult("AI work resumed", "New AI calls are accepted again.");
}

/** The tripwire's snap-back target: the selected entry when it is the local entry, else the local
 *  entry (the offline page is never a snap-back target). */
function selectedEntryUrl(): string {
  return selectedEntry.kind === "local" && selectedEntry.url ? selectedEntry.url : entryConfig.localEntry;
}
/** Log the chosen entry only when it changes (retry ticks re-evaluate without spamming). */
function logEntrySelection(target: EntryTarget, localEntry: string): void {
  const key = target.kind === "offline" ? "offline" : `${target.kind} ${target.url}`;
  if (key === lastEntrySelectionLog) return;
  lastEntrySelectionLog = key;
  if (target.kind === "local") {
    console.log(`[summrise] entry: local ${target.url}`);
  } else {
    console.log(`[summrise] entry: offline (local entry ${localEntry} is not answering)`);
  }
}
/** Whether a URL is the static offline file (with or without its `?address=` query). Matched by the
 *  parsed file name rather than an exact string prefix: the same file is spelled `file:///C:/…` on
 *  Windows and `file:///home/…` here, and a drive-letter/encoding difference must not make the
 *  tripwire treat the offline page as foreign. */
function isOfflinePage(url: string): boolean {
  let parsed: URL;
  try { parsed = new URL(url); } catch { return false; }
  if (parsed.protocol !== "file:") return false;
  const base = parsed.pathname.slice(parsed.pathname.lastIndexOf("/") + 1);
  try { return decodeURIComponent(base) === offlinePageName; } catch { return base === offlinePageName; }
}

// IPC audit #2: the preload is only attached to the host window, but the frame check stays explicit
// and is applied ONCE, in the door. The main window (a device page, no preload) and every other frame
// fail; the host page's own `webContents` passes by SENDER, with `frameUrlOk` the URL-policy second
// half. The sender half is not optional: a `file://` host page is not a device URL, so `frameUrlOk`
// alone refuses the exact URL the app loads (`test/ipc-door.test.mjs` pins the two uses).
function frameOk(e: Electron.IpcMainInvokeEvent): boolean {
  return (!!hostWin && !hostWin.isDestroyed() && e.sender === hostWin.webContents) || frameUrlOk(e.senderFrame?.url || "");
}
// THE ONE REFUSAL a forbidden frame gets. The value is the policy crate's, so the one refusal has one
// owner; `Object.freeze` is this file's guarantee to itself.
const FORBIDDEN_FRAME: Readonly<{ ok: false; error: string }> = Object.freeze(JSON.parse(forbiddenFrame()));
// THE ONE IPC DOOR: `ipcMain.handle` is called HERE and nowhere else, so the frame check above is
// applied ONCE per channel and no handler can forget it. A handler that registered itself elsewhere
// would be silent (main.ts imports electron, so no node suite can import it) — the pin is the source
// check in test/ipc-door.test.mjs. Handlers get the invoke ARGUMENTS only.
function ipcHandle<A extends unknown[], R>(channel: string, fn: (...args: A) => R): void {
  ipcMain.handle(channel, (e: Electron.IpcMainInvokeEvent, ...args: A) => {
    if (!frameOk(e)) return FORBIDDEN_FRAME;
    if (phase !== "running") return FORBIDDEN_FRAME;
    return fn(...args);
  });
}
/** Whether the hide-to-tray notification has been shown (once per launch). */
let hideNotified = false;

/** The screen workAreas in DIP, primary display first and the rest deduplicated. `scaleFactor` is
 *  deliberately not read: Electron's `screen`/`BrowserWindow` geometry is already DIP, and
 *  `restoreWindowRecord` never rescales it. */
function displayAreas(): DisplayArea[] {
  const areas: DisplayArea[] = [];
  const seen = new Set<string>();
  for (const display of [screen.getPrimaryDisplay(), ...screen.getAllDisplays()]) {
    const workArea = display?.workArea;
    if (!workArea) continue;
    const key = `${workArea.x},${workArea.y},${workArea.width},${workArea.height}`;
    if (seen.has(key)) continue;
    seen.add(key);
    areas.push({ x: workArea.x, y: workArea.y, width: workArea.width, height: workArea.height });
  }
  return areas;
}

/** The restored state for one shell window (`main` or `host`). Read fresh at every window creation
 *  (the host is rebuilt per open); with the kill switch set no file is read at all. */
function restoredWindow(key: WindowKey): RestoredWindow {
  if (!WINDOW_STATE_ENABLED) return restoreWindowRecord(null, displayAreas(), WINDOW_DEFAULT);
  return restoreWindowRecord(readWindowState(windowStateFile())[key], displayAreas(), WINDOW_DEFAULT);
}

/** Set `minWidth`/`minHeight` only when the restored dimension is at least the minimum: a workArea
 *  smaller than the minimum must not make the window un-fittable. */
function minWindowSize(bounds: { width: number; height: number }): { minWidth?: number; minHeight?: number } {
  return {
    ...(bounds.width >= WINDOW_MIN.width ? { minWidth: WINDOW_MIN.width } : {}),
    ...(bounds.height >= WINDOW_MIN.height ? { minHeight: WINDOW_MIN.height } : {}),
  };
}

/** Persist one shell window's state (G9). `resize`/`move` debounce by SAVE_DEBOUNCE_MS;
 *  maximize/unmaximize/fullscreen transitions and `close` (hide-to-tray still fires `close`) flush
 *  immediately. The flush is also pushed into `stopUi`, so `before-quit` writes the hidden windows'
 *  last geometry before the process exits. It is idempotent and a no-op for a destroyed window, and
 *  a failed write is swallowed: persistence never blocks quit. With `SUMMRISE_WINDOW_STATE=0`
 *  nothing is bound and the state file is never touched. */
function bindWindowState(target: BrowserWindow, key: WindowKey): void {
  if (!WINDOW_STATE_ENABLED) return;
  let timer: NodeJS.Timeout | undefined;
  const flush = (): void => {
    if (timer) { clearTimeout(timer); timer = undefined; }
    try {
      if (!target || target.isDestroyed()) return;
      let zoom = 1;
      try { zoom = target.webContents.getZoomFactor(); } catch { zoom = 1; }
      // PER-ORIGIN ZOOM (G9 follow-up): the current origin's factor is written into the map and
      // `zoomFactor` follows it; `saveWindowRecord` merges the map over the state on disk so the
      // other origins are preserved. With no readable URL/origin the legacy record (zoomFactor only)
      // keeps the previous behaviour and the saved map is left untouched by the merge.
      let loadedUrl = "";
      try { loadedUrl = target.webContents.getURL(); } catch { loadedUrl = ""; }
      const origin = zoomOriginOf(loadedUrl);
      const record = recordWindow(target, zoom);
      saveWindowRecord(windowStateFile(), key, origin ? recordZoom(record, origin, zoom) : record);
    } catch { /* geometry persistence is best-effort and must never block quit */ }
  };
  const soon = (): void => {
    if (timer) clearTimeout(timer);
    timer = setTimeout(flush, SAVE_DEBOUNCE_MS);
    timer.unref(); // a pending geometry save never keeps the process alive
  };
  target.on("resize", soon);
  target.on("move", soon);
  target.on("maximize", flush);
  target.on("unmaximize", flush);
  target.on("enter-full-screen", flush);
  target.on("leave-full-screen", flush);
  target.on("close", flush);
  stopUi.push(flush);
}

/** Re-apply the remembered zoom on EVERY TOP-LEVEL LOAD of a shell window (G9 per-origin): resolve the
 *  loaded URL's origin with `zoomOriginOf`, then apply the saved factor for that origin or the legacy
 *  `zoomFactor` default when the origin is unknown or the URL is empty (an about:blank load, or an
 *  Electron load reporting no URL). `setZoomFactor` never starts a load, so there is no navigation
 *  loop; and the saved factor is applied only on a load, so an operator's zoom set between loads is
 *  not overwritten. `saved` is the restore-time record; the file is read fresh at every window build. */
function bindRestoredZoom(target: BrowserWindow, saved: RestoredWindow): void {
  target.webContents.on("did-finish-load", () => {
    if (!target || target.isDestroyed()) return;
    let origin = "";
    try { origin = zoomOriginOf(target.webContents.getURL()); } catch { origin = ""; }
    const factor = zoomForOrigin(saved, origin);
    try { target.webContents.setZoomFactor(factor); } catch { /* gone */ }
  });
}

/** Build (or rebuild) the host window. The ONLY window with a preload and the only frame `frameOk`
 *  accepts by sender. */
function createHostWindow(): BrowserWindow {
  hostReady = false;
  const saved = restoredWindow("host");
  const host = new BrowserWindow({
    ...saved.bounds,
    ...minWindowSize(saved.bounds),
    title: "Summrise Browser",
    show: false,
    backgroundColor: "#ffffff",
    ...windowChrome(),
    ...(windowIcon() ? { icon: windowIcon() } : {}),
    webPreferences: {
      preload: path.join(__dirname, "preload.js"),
      contextIsolation: true,
      nodeIntegration: false,
      // Defense in depth: the preload is static/safe, but sandbox removes any Node escape path.
      sandbox: true,
      // The panes must paint while the window is hidden or behind another app.
      backgroundThrottling: false,
    },
  });
  // Restore the remembered presentation. Maximize before the first show so the window never flashes
  // at its normal size; apply fullscreen on first paint (a fullscreen constructor can flash); apply
  // the saved per-origin zoom on every top-level finished load (the binder resolves the loaded URL's
  // origin). `saved` is read fresh for every host window creation.
  if (saved.maximized) host.maximize();
  if (saved.fullscreen) host.once("ready-to-show", () => { if (!host.isDestroyed()) host.setFullScreen(true); });
  bindRestoredZoom(host, saved);
  // THE HOST DOCUMENT IS ONE LOCAL FILE. A navigation away from it is never the point and a popup
  // would be an unmanaged window; both are refused.
  host.webContents.on("will-navigate", (event) => { event.preventDefault(); });
  host.webContents.setWindowOpenHandler(() => ({ action: "deny" }));
  // The title is the shell's; a page title must not replace "Summrise Browser".
  host.on("page-title-updated", (event) => { event.preventDefault(); });
  // CLOSE HIDES TO THE TRAY (quit destroys): the tray's Browser/Harness rows bring it back.
  host.on("close", (event) => {
    if (!(app as any).isQuitting) {
      event.preventDefault();
      host.hide();
    }
  });
  // A crashed host renderer cannot drive its views any more: hide them rather than leave a native
  // page floating over a dead document. The next open reloads the host page, which re-places them.
  host.webContents.on("render-process-gone", () => {
    if ((app as any).isQuitting) return;
    try { browserSlot.place(null); } catch { /* the view may already be gone */ }
    // ONLY AN EXISTING VIEW. `place(null)` calls `ensure()`, and the harness slot is LAZY: hiding a
    // view that was never built would CREATE it at about:blank, and the next Harness open would read
    // that record as an already-started pane. `state()` reads the record without creating anything.
    try { if (dshSlot.state().visible) dshSlot.place(null); } catch { /* the view may already be gone */ }
  });
  host.once("ready-to-show", () => { if (phase === "running") hostReady = true; });
  bindWindowState(host, "host");
  return host;
}

/** Open the host window on a tab: create it if needed, reload it on that tab, then show/focus. The
 *  side effect is the contract: Browser and Harness are reachable even when Windows 11 hides the
 *  tray icon, and the deploy can photograph either pane. */
function openHost(tab: "browser" | "harness"): void {
  if (phase !== "running" || !app.isReady()) return;
  hostTab = tab;
  if (!hostWin || hostWin.isDestroyed()) hostWin = createHostWindow();
  void hostWin.loadFile(hostPageFile, { query: { tab } }).catch(() => { /* the local host page */ });
  const reveal = (): void => {
    if (phase !== "running" || !hostWin || hostWin.isDestroyed()) return;
    hostWin.setTitle("Summrise Browser");
    hostWin.show();
    hostWin.focus();
  };
  if (hostReady) reveal();
  else hostWin.once("ready-to-show", reveal);
}

function focusMain(): void {
  if (phase !== "running" || !win || win.isDestroyed()) return;
  if (win.isMinimized()) win.restore();
  win.show();
  win.focus();
}

/** Deliver one Session row's deep link to the MAIN window (G8-B). Both the tray's Session rows and
 *  the application menu's Session rows call this. The fragment is the Session protocol's
 *  (`console-links.ts`); an admitted device page gets `window.location.hash = <JSON literal>` through
 *  `executeJavaScript`, while an offline, foreign or not-yet-loaded main window is first loaded at the
 *  intended entry URL plus the fragment and then focused. Delivery never rewrites or deduplicates the
 *  hash — consuming it is the page's job, so a repeat click triggers the form again.
 *
 *  `New Browser Session…` first tries the 9444 browser-open door (`browserOpen`, the same function the
 *  control route calls): when it opens a controlled browser-session window the main page gets no
 *  fragment. Only when that door fails or is refused does this fall back to the main-window fragment
 *  `#device/browser/open=about%3Ablank`. No console window is created or targeted anywhere. */
function deliverSessionLink(action: SessionAction): void {
  if (phase !== "running") return;
  const fragment = sessionFragment(action);
  if (action === "new-browser") {
    try {
      const opened = browserOpen(K.ABOUT_BLANK);
      if (opened && opened.ok) {
        console.log(`[summrise] session link: ${fragment} -> browser-window`);
        return;
      }
    } catch { /* the 9444 door refused; fall through to the main-window fragment */ }
  }
  if (!win || win.isDestroyed()) {
    console.log(`[summrise] session link: ${fragment} -> no main window`);
    return;
  }
  const currentUrl = win.webContents.getURL();
  const target = deepLinkTarget({
    mainPageAdmitted: isAdmittedEntryPage(currentUrl, { agentBase: entryConfig.localEntry }),
    offline: isOfflinePage(currentUrl),
  });
  if (target === "hash") {
    void win.webContents.executeJavaScript(hashScript(fragment)).catch(() => { /* page may be navigating */ });
    focusMain();
    console.log(`[summrise] session link: ${fragment} -> main-page`);
    return;
  }
  // Offline, foreign or unloaded: load the local entry URL WITH the fragment, then focus.
  void win.loadURL(selectedEntryUrl() + fragment).catch(() => { /* the load loop retries */ });
  focusMain();
  console.log(`[summrise] session link: ${fragment} -> load`);
}

/** Do what an application-menu row (or its accelerator) says (G8-A). The break-glass AI rows (Stop /
 *  Resume AI Work) and the Help rows (About/version, diagnostics, data folder) are handled first:
 *  they never need a target window, and the AI rows must work even while a browser-session window
 *  is focused. The remaining rows target the FOCUSED shell window (the main
 *  window or the host window); a focused browser-session window is NEVER a shortcut target — those
 *  are AI-driven arbitrary web pages, not an operator surface, so `Ctrl+W` there must not destroy
 *  the AI's window and it must not fall back to the main window. With no shell window focused the
 *  main window is the default; with no shell window alive the press is only logged.
 *
 *  `close-window` calls `close()` on the target: the main window and the host window both prevent
 *  the close and hide to the tray while the app is not quitting, so a shortcut can never quit the
 *  product. Zoom uses the window zoom table (`steppedZoom`, 0.5–2.0), separate from the embedded
 *  views' policy wasm range. */
function dispatchMenu(action: MenuAction): void {
  if (phase !== "running") return;
  if (action === "stop-ai") {
    void stopAiWork();
    return;
  }
  if (action === "resume-ai") {
    void resumeAiWork();
    return;
  }
  if (action === "about") {
    void win?.focus();
    dialog.showMessageBox(win ?? undefined as unknown as BrowserWindow, {
      type: "info",
      title: "About Summrise",
      message: aboutText(desktopFacts()),
      buttons: ["OK"],
    });
    return;
  }
  if (action === "diagnostics") {
    clipboard.writeText(diagnosticsText(desktopFacts()));
    console.log("[summrise] shell diagnostics copied to the clipboard");
    return;
  }
  if (action === "logs") {
    void openDesktopDataFolder();
    return;
  }
  const focused = BrowserWindow.getFocusedWindow();
  if (focused && focused !== win && focused !== hostWin) {
    console.log("[summrise] shortcut ignored: focused window is a browser session");
    return;
  }
  let target: BrowserWindow | null;
  if (focused === win || focused === hostWin) target = focused;
  else if (win && !win.isDestroyed()) target = win;
  else if (hostWin && !hostWin.isDestroyed()) target = hostWin;
  else target = null;
  if (!target) {
    console.log("[summrise] shortcut ignored: no shell window");
    return;
  }
  switch (action) {
    case "new-pty":
    case "new-ssh":
    case "new-serial":
    case "new-browser":
      deliverSessionLink(action);
      return;
    case "close-window":
      target.close();
      return;
    case "reload":
      target.webContents.reload();
      return;
    case "zoom-in":
      try { target.webContents.setZoomFactor(steppedZoom(target.webContents.getZoomFactor(), ZOOM_STEP)); } catch { /* gone */ }
      return;
    case "zoom-out":
      try { target.webContents.setZoomFactor(steppedZoom(target.webContents.getZoomFactor(), -ZOOM_STEP)); } catch { /* gone */ }
      return;
    case "zoom-reset":
      try { target.webContents.setZoomFactor(1); } catch { /* gone */ }
      return;
    case "toggle-devtools":
      target.webContents.toggleDevTools();
      return;
  }
}

/** Open the desktop data folder: `%LOCALAPPDATA%\Summrise`, which holds `desktop-window.json`
 *  and the desktop's support files (this host writes no log file; the folder is the entry).
 *  A failure is a visible dialog rather than a dead click. */
async function openDesktopDataFolder(): Promise<void> {
  const dir = desktopDataFolder(process.env, app.getPath("userData"));
  try {
    fs.mkdirSync(dir, { recursive: true });
  } catch { /* shell.openPath below reports the failure */ }
  const failure = await shell.openPath(dir);
  if (failure) {
    console.error(`[summrise] desktop data folder could not be opened: ${dir}: ${failure}`);
    dialog.showErrorBox("Summrise", `Could not open the desktop data folder:\n\n${dir}\n${failure}`);
  }
}

// ── THE INSTALLER'S CLI CHECKS ────────────────────────────────────────────────────────────────
// One-shot, decided BEFORE the single-instance mutex, the helper, the tray and the 9444 listener:
// a check answers on its exit code and owns no surface. `cli-check.ts` owns the decisions; this
// file supplies the facts and the one window the window smoke creates.
/** The flags and the Windows session name, read once: neither the argv nor the environment changes
 *  under this process. `--check-window` wins over `--self-check` (see `checkMode`). */
const CHECK_MODE: CheckMode | null = checkMode(process.argv);
/** The Node-visible stand-in for the Windows session id (see `sessionRefusal`). */
const SESSION_NAME = process.env.SESSIONNAME;
async function runCliCheck(mode: CheckMode): Promise<void> {
  // The same custom-port resolution the normal boot does before any window or probe: the checks
  // read the same origin predicates, so they must see the same ports.
  const agentPort = bootAgentPort();
  const dshPort = bootDshPort();
  setAgentPort(agentPort);
  setDshPort(dshPort);
  if (mode === "self-check") await runSelfCheck(agentPort, dshPort);
  else runCheckWindow();
}

/** `--self-check`: no window, every decision reported as one JSON document on stdout, and the exit
 *  code is the same verdict for a caller that cannot read stdout. */
async function runSelfCheck(agentPort: number, dshPort: number): Promise<void> {
  const configPath = path.join(INSTALL_ROOT, "etc", "config.yaml");
  const helperPath = path.join(INSTALL_ROOT, "summrise-helper.exe");
  let configReadable = false;
  try {
    const fd = fs.openSync(configPath, "r");
    fs.closeSync(fd);
    configReadable = true;
  } catch { /* absent or denied: reported, not failed */ }
  let policyConstantsOk = false;
  try {
    JSON.parse(shellConstants());
    policyConstantsOk = true;
  } catch { /* the wasm table did not load */ }
  // Local-first: the one entry decision is the local entry base (7737, or the custom device port).
  // No hub probe and no `/session` read happens here.
  const localEntry = resolveLocalEntry();
  entryConfig = { localEntry };
  const devicePage = localEntry;
  const items = selfCheckItems({
    platform: process.platform,
    sessionName: SESSION_NAME,
    installRoot: INSTALL_ROOT,
    appPath: app.getAppPath(),
    appPathExists: fs.existsSync(app.getAppPath()),
    execPath: process.execPath,
    execPathExists: fs.existsSync(process.execPath),
    configPath,
    configExists: fs.existsSync(configPath),
    configReadable,
    agentBase: agentBase(),
    devicePage,
    devicePageIsBaseOrigin: isBaseOrigin(devicePage),
    localEntry,
    policyConstantsOk,
    agentPort,
    dshPort,
    helperPath,
    helperExists: fs.existsSync(helperPath),
  });
  console.log(checkReport("self-check", items));
  flushThenExit(exitCodeFor(items), { exit: (c) => app.exit(c) });
}

/** `--check-window`: the installer's window smoke, on Electron. Session 0 is refused by name
 *  with exit 2 before a window is built; an interactive session builds the main window on the
 *  LOCAL entry (deterministic, no hub probe and no window-state read), pins the local tripwire
 *  decisions, and exits 0. A window that cannot be built or a page that cannot load exits 1. */
function runCheckWindow(): void {
  const refusal = sessionRefusal(process.platform, SESSION_NAME);
  if (refusal) {
    // No event loop, no window: the answer is the named refusal line and exit 2.
    console.log(refusal.line);
    flushThenExit(refusal.code, { exit: (c) => app.exit(c) });
    return;
  }
  void app.whenReady().then(async () => {
    // D7: the smoke's page is the local loopback entry. Never probe the hub here and never read
    // the window state file: this smoke must answer from the installed tree alone.
    const page = resolveLocalEntry();
    console.log(CHECK_WINDOW_LINES.opening(page));
    let checkWin: BrowserWindow;
    try {
      checkWin = new BrowserWindow({
        width: 1200, height: 800, title: "Summrise",
        // The window smoke builds a VISIBLE window: the point is the real window station, and a
        // hidden one would prove less. Session 0 was refused above.
        show: true,
        backgroundColor: "#ffffff",
        ...windowChrome(),
        ...(windowIcon() ? { icon: windowIcon() } : {}),
        // The same no-preload sandbox the main window has: the smoke must exercise the frame the
        // operator gets, and a preload would give the page a reach it must not have.
        webPreferences: {
          contextIsolation: true, nodeIntegration: false, sandbox: true, backgroundThrottling: false,
        },
      });
    } catch {
      console.log(CHECK_WINDOW_LINES.noWindow);
      flushThenExit(1, { exit: (c) => app.exit(c) });
      return;
    }
    let loadOk = false;
    let error = "";
    let timer: NodeJS.Timeout | undefined;
    try {
      // `loadURL` resolves when the page finished loading and rejects when it failed, so the
      // smoke's success line means a document was really loaded. The race is the hard stop.
      await Promise.race([
        checkWin.loadURL(page),
        new Promise<never>((_, reject) => {
          timer = setTimeout(
            () => reject(new Error(CHECK_WINDOW_LINES.timeout(CHECK_WINDOW_TIMEOUT_MS))),
            CHECK_WINDOW_TIMEOUT_MS,
          );
        }),
      ]);
      loadOk = true;
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
    } finally {
      if (timer) clearTimeout(timer);
    }
    const loadedUrl = loadOk ? checkWin.webContents.getURL() : null;
    const items = windowCheckItems({ devicePage: page, agentBase: page, loadedUrl, loadOk });
    if (loadOk) console.log(CHECK_WINDOW_LINES.built(page));
    else console.log(CHECK_WINDOW_LINES.loadFailed(page, error));
    for (const item of items) {
      if (item.required && !item.ok) console.log(CHECK_WINDOW_LINES.failed(item.name, item.detail));
    }
    try { checkWin.destroy(); } catch { /* already gone */ }
    flushThenExit(exitCodeFor(items), { exit: (c) => app.exit(c) });
  });
}

if (CHECK_MODE) void runCliCheck(CHECK_MODE);

// stage-m: SINGLE-INSTANCE LOCK — a second Summrise exits, and its argv is routed to the running
// instance: `--browser`/`--harness` open the host window, anything else focuses the main window.
// A CLI check takes no lock: it is not a second surface, and each check decides its own
// diagnostics before any mutex for the same reason.
const gotTheLock = CHECK_MODE ? false : app.requestSingleInstanceLock();
if (!gotTheLock && !CHECK_MODE) {
  app.quit();
} else if (gotTheLock) {
  app.on("second-instance", (_event, argv) => {
    if (argv.includes("--harness")) requestIntent("harness");
    else if (argv.includes("--browser")) requestIntent("browser");
    else requestIntent("main");
  });
}

// CDP must be enabled before app ready — pass it through Chromium switches. A CLI check opens no
// CDP target, so it starts no debugging port.
if (!CHECK_MODE) app.commandLine.appendSwitch("remote-debugging-port", String(K.CDP_PORT));
// Lab-device self-signed certs (OpenWrt-style ONT defaults): bypass cert errors ONLY on
// private-network hosts — the public internet keeps full validation. Registered before ready so no
// navigation can race it.
app.on("certificate-error", (event, _webContents, url, _error, _certificate, callback) => {
  if (certBypassAllowed(String(url || ""))) {
    event.preventDefault();
    callback(true);
    return;
  }
  callback(false);
});
// Hidden windows: Chromium flips visibilityState to "hidden" and stops requestAnimationFrame, so the
// native views' pages stop painting. backgroundThrottling:false alone does NOT restore rAF for hidden
// pages; these renderer-level switches do.
app.commandLine.appendSwitch("disable-renderer-backgrounding");
app.commandLine.appendSwitch("disable-backgrounding-occluded-windows");

/** Tell a first run how Windows 11 hides new tray icons, and offer the one settings page that fixes
 *  it. The hint is written to `userData`, so it is shown once per profile, not once per launch. */
let trayHintPending = false;

function offerTraySettingsOnce(): void {
  try {
    const marker = path.join(app.getPath("userData"), "tray-settings-shown");
    if (fs.existsSync(marker)) return;
    // NOT A MODAL OVER SOMEONE ELSE'S FULL-SCREEN APP: the dialog waits for the Summrise window
    // itself to be focused. The marker is written only when the hint is actually shown.
    trayHintPending = true;
  } catch { /* the hint is a courtesy; a machine that refuses it still has a working tray */ }
}

function showTrayHintIfPending(): void {
  if (phase !== "running" || !trayHintPending) return;
  trayHintPending = false;
  try {
    const marker = path.join(app.getPath("userData"), "tray-settings-shown");
    fs.mkdirSync(path.dirname(marker), { recursive: true });
    fs.writeFileSync(marker, new Date().toISOString());
    void dialog.showMessageBox({
      type: "info",
      title: "Summrise tray icon",
      message: "If you do not see the Summrise icon in the notification area",
      detail: "Windows 11 hides new tray icons by default. Open Settings → Personalization → Taskbar → Other system tray icons and turn on Summrise.",
      buttons: ["Open settings", "Later"],
      defaultId: 0,
      cancelId: 1,
    }).then((choice) => {
      if (phase === "running" && choice.response === 0) void shell.openExternal("ms-settings:taskbar");
    });
  } catch { /* the hint is a courtesy; a machine that refuses it still has a working tray */ }
}

// --- Browser-session control: shared core (used by both IPC and HTTP) ---
/** THE ONE LOAD DOOR (stage-n hardening): every raw URL this shell is asked to load — a
 *  browser-session window, the embedded browser view, a `window.open()` from a page inside it — is
 *  decided HERE and nowhere else.
 *
 *  Only http/https/about:blank survive; file:// and every other scheme collapse to "about:blank",
 *  because a loadable file:// would hand the AI a local-file read primitive via the shared CDP
 *  endpoint (:9333). The DECISION itself is the Rust policy's `sanitizeBrowserUrl()`; this function
 *  is that predicate's ONE call site in the shell (`test/ipc-door.test.mjs` pins the count), so a
 *  new load site cannot quietly reach for a weaker policy of its own. */
function loadTarget(raw: string | undefined): string {
  return sanitizeBrowserUrl(raw);
}
// ── THE BROWSER SLOT: THE FIRST INSTANCE OF `embedded-slot.ts` ─────────────────────────────────
// Everything the slot needs is either a function object this file owns (the window getter and the
// one load door) or a policy answer only THIS view may use — the popup decision and the recovery
// target keep this view a general browser while the harness's is confined to its own loopback origin.
const browserSlot: EmbeddedNavSlot = embeddedSlot({
  // A GETTER, not the value: the window does not exist yet and is nulled when it closes.
  win: () => hostWin,
  door: loadTarget,
  // `target=_blank` through the ONE load door: its argument is the DECIDED target, and a refused
  // scheme answers `undefined` — DROPPED rather than collapsed to `about:blank`, so an external link
  // cannot erase the page the operator is reading.
  popupTarget: (raw) => embeddedPopupTarget(loadTarget(raw)),
  // The last DECIDED url, or the crate's blank fallback: recovering a crashed view must not fetch a
  // third-party home page to do it.
  recoverUrl: (lastDecided) => embeddedRecoverUrl(lastDecided),
  // This state feeds the host page's address bar, which must never go blank: a view that cannot
  // answer reports the last url the door decided for it. (The harness's record does the opposite.)
  stateUrl: (live, lastDecided) => shownUrl(live, lastDecided),
  goneChannel: "embedded-browser:gone",
  // THE BROWSER-ONLY SURFACE: nav pushes, canBack/canFwd, and go/zoom. The harness instance has none.
  navChannel: "embedded-browser:nav",
});
// The browser-session windows' seam, bound ONCE here. Three things this file owns and the sessions do
// not: the ONE load door above, the window icon, and the cap's number.
browserSessionsBind({ loadTarget, windowIcon, maxBrowserWindows: K.MAX_BROWSER_WINDOWS });

// ── THE EMBEDDED VIEWS' IPC — THE REGISTRATIONS STAY HERE ──────────────────────────────────────
// The slot's state and operations are `embedded-slot.ts`. These lines do NOT go with it: this file
// holds the ONE `ipcMain.handle` door, and `test/ipc-door.test.mjs` pins the channels registered
// behind that door against the ones `preload.ts` invokes. A handler registered in the module would be
// a second door.
ipcHandle("embedded-browser:recover", () => browserSlot.recover());
ipcHandle("embedded-browser:navigate", (url: string) => browserSlot.navigate(String(url || "")));
ipcHandle("embedded-browser:back", () => browserSlot.go(-1));
ipcHandle("embedded-browser:fwd", () => browserSlot.go(1));
ipcHandle("embedded-browser:reload", () => browserSlot.reload());
ipcHandle("embedded-browser:zoom", (factor: number) => browserSlot.zoom(factor));
ipcHandle("embedded-browser:place", (bounds: SlotBounds | null) => {
  browserSlot.place(bounds);
  return { ok: true };
});
ipcHandle("embedded-browser:state", () => browserSlot.state());

// ── THE HARNESS VIEW: the harness's own UI, embedded in Summrise ───────────────────────────────
//
// WHY LOOPBACK AND NOT THE PUBLIC HOSTNAME. The harness runs on THIS machine (127.0.0.1:18081), and
// this view is a window ON this machine — so loopback is the correct address, not the remote one.
// Going out to the tunnel hostname instead would mean a Cloudflare round trip for every asset, an
// Access login inside the shell, and a certificate story — for a service that is already here.
//
// A SECOND view, not a re-use of the browser one: the browser view is a single-tab internet browser
// an AI drives over CDP, and navigating it to the harness would throw that session away.
/** The harness's port. Env first (a deployment may move it), else the component's default — the range
 *  test and the fallback are the policy crate's, the env read is this file's. */
function bootDshPort(): number {
  return resolveDshPort(process.env.SUMMRISE_DSH_PORT);
}
/** The ONE load door for this view: its own origin, or nothing. `isDshUrl` is the URL policy's
 *  predicate over its own port list, and this file evaluates it because that list is state the two
 *  wasm modules must not each hold a copy of. The serialization of an admitted target — and the
 *  refusal of everything else — is the shell policy's. */
function dshTargetFor(raw: string): string {
  return dshTarget(raw, isDshUrl(raw));
}
// THE HARNESS INSTANCE, built ONCE here from the SAME factory as the browser slot. The window is a
// getter because it does not exist yet; `door` is the load door above. The LIFECYCLE IS THE CALLER'S,
// NOT A PARAMETER: this slot is created LAZILY (nothing calls `ensure()` until the pane's `open()`
// navigates), where the browser's is created eagerly at startup.
const dshSlot: EmbeddedSlot = embeddedSlot({
  win: () => hostWin,
  door: dshTargetFor,
  // Over its own door, and only the harness's origin is admitted — an external `target=_blank` is
  // dropped rather than navigating this pane away from the harness.
  popupTarget: (raw) => dshPopupTarget(raw, isDshUrl(raw)),
  // Always the harness home: a crash recovery that lands somewhere other than the harness is a view
  // the operator did not ask for.
  recoverUrl: () => dshHome(dshBase()),
  // This record describes the LIVE view and nothing else — a dead webContents reports blank rather
  // than its last url (the browser slot's address bar is the opposite case).
  stateUrl: (live) => shownUrl(live, ""),
  goneChannel: "embedded-dsh:gone",
  // NO navChannel: the harness pane has no address bar and no back/fwd buttons.
});
/** Open (or re-focus) the harness at its configured address. Idempotent — and the `open` OPERATION
 *  stays in this file because the lifecycle is the caller's: this is the call that CREATES the
 *  harness's view (the slot builds it lazily inside `navigate`), through the ONE door above. */
function dshOpen(): { ok: boolean; url: string } {
  return dshSlot.navigate(dshHome(dshBase()));
}
ipcHandle("embedded-dsh:open", () => dshOpen());
ipcHandle("embedded-dsh:place", (bounds: SlotBounds | null) => {
  dshSlot.place(bounds);
  return { ok: true };
});
ipcHandle("embedded-dsh:state", () => dshSlot.state());
// SELECT A HOST: the slot's `navigate` already refuses anything `isDshUrl` does not admit, so this
// channel can only reach a door the policy configured — and it answers with the address it actually
// loaded, which for a refusal is `about:blank`.
ipcHandle("embedded-dsh:go", (url) => dshSlot.navigate(String(url)));
ipcHandle("embedded-dsh:reload", () => dshSlot.reload());
ipcHandle("embedded-dsh:recover", () => dshSlot.recover());
// THE HARNESS SELECTOR'S DOORS. `dshOrigins()` is the URL policy's own list (the default harness
// origin plus any door the policy was told about); the device serves no `/api/workspace/harnesses`
// route, so this is the whole table — never a list this shell keeps a second copy of.
ipcHandle("embedded-dsh:targets", () => ({ ok: true, targets: dshOrigins() }));

// --- Agent lifecycle (stage-m: the device owns it; this host only probes) ---
// review #2 (HIGH): a raw TCP connect only proves the PORT is held — an agent that is wedged but
// still listening keeps the connect succeeding. Liveness = GET /api/health answers within the budget.
function agentResponds(timeoutMs = AGENT_PROBE_DEFAULT_MS): Promise<boolean> {
  return new Promise((res) => {
    let done = false;
    const finish = (v: boolean) => { if (!done) { done = true; res(v); } };
    const req = http.get(`${agentBase()}/api/health`, { timeout: timeoutMs }, (r) => {
      r.resume();
      // ANY HTTP response = the accept loop is alive (this is the exact thing the TCP probe could not
      // see). The health route needs no token, so its normal 200 and its degraded 5xx both count;
      // only no answer at all (timeout / connection error) is dead.
      finish(statusIsAlive(r.statusCode));
    });
    req.on("timeout", () => { req.destroy(); finish(false); });
    req.on("error", () => finish(false));
  });
}

// THE 9444 LOOPBACK CONTROL API (Ruling 8): browser-open/close/list and icon-status. A JSON control
// surface for native tooling and the CDP/deploy path — NOT a page server (the shim that served the
// SPA is gone), and no agent task routes (the wait page that called them is gone).
const httpServer = http.createServer((req, res) => {
  // THE REQUEST PARSE AND THE ROUTER ARE THE POLICY CRATE'S. `controlPath` resolves the request target
  // against the loopback base the way `new URL(req.url, "http://127.0.0.1")` did, and a malformed
  // request target answers `undefined` instead of throwing out of this listener.
  if (phase !== "running") { res.writeHead(503); res.end(); return; }
  const pathname = controlPath(req.url) ?? "";
  const send = (obj: unknown, code = 200) => {
    // A CLIENT THAT HUNG UP MUST NOT MAKE A LATE ANSWER THROW. The self-check branch below answers
    // after a hash and a health probe; a probe that disconnects first leaves this response finished,
    // and `writeHead` on it throws `ERR_HTTP_HEADERS_SENT` out of the promise chain. Dropping the
    // answer is the only correct thing to do with it.
    if (res.writableEnded || res.destroyed) return;
    // review #8: was ACAO:* with no origin check — ANY web page open in ANY local browser could POST
    // /api/browser-session/open (loopback is exempt from mixed-content blocking). Reflect the origin,
    // and reject requests from foreign origins (reads included — the GET routes expose session URLs
    // and device facts). "null" and absent (native tooling/curl) stay allowed.
    res.setHeader("access-control-allow-origin", corsAllowOrigin(req.headers.origin));
    res.setHeader("access-control-allow-methods", K.CORS_ALLOW_METHODS);
    res.setHeader("access-control-allow-headers", K.CORS_ALLOW_HEADERS);
    res.setHeader("vary", K.CORS_VARY);
    res.writeHead(code, { "content-type": "application/json", "cache-control": "no-store" });
    res.end(JSON.stringify(obj));
  };
  // A PREFLIGHT IS ANSWERED BEFORE THE VETO: moving the check below would start 403-ing legitimate
  // CORS preflights and the plain-browser path would stop working with no other symptom.
  if (controlIsPreflight(req.method ?? "")) return send({ ok: true });
  // THE DECISION ITSELF IS RUST (device/summrise-url-policy) and was an inline regex with NO `$`
  // ANCHOR, so `http://127.0.0.1.evil.com` passed — the same class as the `startsWith(BASE)` bug that
  // crate exists to kill.
  if (!controlOriginOk(req.headers.origin)) {
    return send({ ok: false, error: K.FORBIDDEN_ORIGIN }, 403);
  }
  try {
    // THE HOST-OWNED READ ROUTE: `/api/shell/self-check`, GET only. It sits AFTER the preflight and
    // the origin veto above (so it inherits both) and BEFORE the policy router — the crate's table
    // has no such route, and `controlRoute("GET", SELF_CHECK_PATH)` returning "not-found" is pinned by
    // a test. A POST falls through to the router's 404; no second listener, no page server, nothing
    // started. The document carries the token's PRESENCE as a boolean only (`agentToken(true) !==
    // null`); the config body is never passed in or read here. `fresh` is deliberate: the tray's
    // 60 s cache can still hold a null swallowed while the config was denied, and a readable config
    // must not answer `token_present:false` because of it. The tray keeps the cached `agentToken()`.
    // The answer is async (hashes + health probe), so a failure is a JSON 500 rather than an
    // exception out of the listener.
    if (req.method === SELF_CHECK_METHOD && pathname === SELF_CHECK_PATH) {
      void collectSelfCheck({
        installRoot: INSTALL_ROOT,
        configPath: path.join(INSTALL_ROOT, "etc", "config.yaml"),
        tokenPresent: agentToken(true) !== null,
        agentBase: agentBase(),
        agentHealth: () => agentResponds(),
        appPath: app.getAppPath(),
        exePath: process.execPath,
        electron: process.versions.electron,
        appVersion: app.getVersion(),
        currentPath: path.join(INSTALL_ROOT, "current.txt"),
        previousPath: path.join(INSTALL_ROOT, "previous.txt"),
      }).then(send, (e) => send({ ok: false, error: String(e) }, 500));
      return;
    }
    // THE ROUTE TABLE IS THE POLICY CRATE'S, INCLUDING ITS ASYMMETRY, which is the original behaviour
    // and not an accident to tidy: `/list` and `/icon-status` have NO method guard (a POST reaches the
    // same reader), while `/open` and `/close` require POST and a GET to one of them falls through to
    // the 404. The agent-task routes are not in the surviving set any more: they fall through to the
    // same 404.
    switch (controlRoute(req.method ?? "", pathname)) {
      case "browser-open": return send(browserOpen(controlQuery(req.url, "url") || K.ABOUT_BLANK));
      case "browser-close": return send(browserClose(controlQuery(req.url, "id") || ""));
      case "browser-list": return send(browserList());
      case "icon-status": return send({ ok: true, icons: iconReport,
        native: {
          tray: probeImage(String((iconReport["tray"] as any)?.path || "")),
          window: probeImage(String((iconReport["window"] as any)?.path || "")),
        } });
      default: send({ ok: false, error: K.NOT_FOUND }, 404);
    }
  } catch (e) {
    send({ ok: false, error: String(e) }, 500);
  }
});

if (gotTheLock) {
  // TASKBAR GROUPING AND THE TASKBAR GROUP'S ICON — HALF ONE OF TWO, AND THIS IS THE HALF THAT IS A
  // PRECONDITION RATHER THAN A HINT. Microsoft's rule for System.AppUserModel.RelaunchIconResource is
  // a three-step lookup (window property; else a shortcut with the same ID; else the backing
  // executable). Which step is reachable at all depends on THIS call. The value, the platform test
  // and the report strings are the policy crate's; the shortcut half is written by the CLI, and
  // `agent/tests/shared_literals.rs` compares the two from both sources.
  try {
    if (usesAppUserModelId(process.platform)) app.setAppUserModelId(K.DESKTOP_AUMID);
    iconReport["appUserModelId"] = aumidReport(process.platform);
  } catch {
    iconReport["appUserModelId"] = K.AUMID_SET_FAILED;
  }
  app.whenReady().then(async () => {
    if (phase !== "waiting") return;
    // Custom-port installs: pin every origin predicate + probe/load URL to the agent's actual bind
    // port BEFORE any window or probe exists.
    setAgentPort(bootAgentPort());
    // The harness view's door, pinned the same way and for the same reason: a predicate that ran
    // before this line would check a port nothing is listening on.
    setDshPort(bootDshPort());
    // Resolve the local entry while helper admission runs: the one origin the main window may load.
    // There is no hub origin, no `/session` read and no recorded-origin file.
    const bootLocalEntry = resolveLocalEntry();

    helperHost = startHelperHost({ execPath: process.execPath });
    const admission = await helperHost.ready;
    if (phase !== "waiting") return;
    if (process.platform === "win32" && admission !== "ready") {
      const detail = admission === "owner-conflict"
        ? "Another native Summrise owner is already running. Quit it before starting Summrise Desktop."
        : "The installed summrise-helper.exe could not establish native ownership. Repair the Summrise installation and start it again.";
      console.error(`[summrise] ${detail}`);
      dialog.showErrorBox("Summrise native helper", detail);
      app.quit();
      return;
    }
    entryConfig = { localEntry: bootLocalEntry };
    phase = "running";

    // ── THE HOST WINDOW: created ONCE, after the ports are pinned and BEFORE the browser slot's
    // eager `ensure()` (the slot's window getter is this window, and a view created before it would
    // have nothing to attach to). It stays hidden until a second instance or `--browser`/`--harness`
    // asks for it. The null check is not decoration: a
    // `second-instance` that lands in the same tick as `ready` can call `openHost` first, and the
    // boot must adopt that window rather than orphan it under a second one.
    if (!hostWin || hostWin.isDestroyed()) {
      hostWin = createHostWindow();
      void hostWin.loadFile(hostPageFile, { query: { tab: hostTab } }).catch(() => { /* the local host page */ });
    }

    // THE APPLICATION MENU IS THE SHORTCUT TABLE (G8-A) PLUS HELP, installed ONCE after admission.
    // Removing the old menu template alone would leave Electron's default File/Edit/View/Window/Help
    // menu; this replaces it with the Session/Window/Help rows, and `autoHideMenuBar` (window-chrome.ts)
    // keeps the bar out of the way until Alt asks for it. The tray's context menu is separate.
    Menu.setApplicationMenu(Menu.buildFromTemplate(buildAppMenu(dispatchMenu)));

    // review #7: with no handler Electron AUTO-GRANTS every permission request (media/geolocation/
    // clipboard) — deny by default for all windows, especially the remote-browser ones.
    try {
      session.defaultSession.setPermissionRequestHandler((_wc, _perm, cb) => cb(false));
      session.defaultSession.setPermissionCheckHandler(() => false);
    } catch { /* non-fatal */ }
    httpServer.listen(K.CTRL_PORT, "127.0.0.1");
    console.log(`[summrise] browser-session control: http://127.0.0.1:${K.CTRL_PORT}`);

    // ── THE MAIN WINDOW: THIS MACHINE'S LOCAL PAGE, NO PRELOAD, NATIVE FRAME. This is the B1 review
    // item: the main window loads the Rust page, so if it carried the preload that page could drive
    // the host. It does not.
    const saved = restoredWindow("main");
    win = new BrowserWindow({
      ...saved.bounds,
      ...minWindowSize(saved.bounds),
      title: "Summrise",
      // NO WHITE FLASH: created hidden, shown on the first paint. backgroundColor paints that first
      // frame in the local page's white ground (#ffffff), so no beige or default grey shows
      // through before the page's own paint.
      show: false,
      backgroundColor: "#ffffff",
      ...windowChrome(),
      // Taskbar + title-bar icon: without this Windows shows the stock electron.exe icon. PNG —
      // Chromium's ICO parser has choked on PNG-compressed 256px entries.
      ...(windowIcon() ? { icon: windowIcon() } : {}),
      webPreferences: {
        // NO PRELOAD. The only frame that may invoke IPC is `hostWin`; a device page must not be
        // able to reach the host at all (the B1 review item).
        contextIsolation: true,
        nodeIntegration: false,
        sandbox: true,
        // Hidden windows keep painting (the device's own UI may use rAF).
        backgroundThrottling: false,
      },
    });
    // Restore the remembered presentation: maximize before the first show (no normal-size flash);
    // fullscreen on first paint; the saved per-origin zoom on every top-level finished load, so the
    // device page and each other origin keep their own factor (and the operator's zoom between loads
    // is not overwritten). `bindWindowState` goes in before the show handler below, in the same tick
    // as the constructor.
    if (saved.maximized) win.maximize();
    if (saved.fullscreen) win.once("ready-to-show", () => { if (win && !win.isDestroyed()) win.setFullScreen(true); });
    bindRestoredZoom(win, saved);
    bindWindowState(win, "main");
    // The other half of show:false — the first paint shows the window. Registered in the same tick as
    // the constructor, before any load can happen, so there is no window in which the event is missed.
    win.once("ready-to-show", () => { if (phase === "running" && START_VISIBLE) win?.show(); });
    win.on("focus", () => { showTrayHintIfPending(); });
    // A local page may link within this machine's local origin (the offline file is the other
    // admitted document); anything else — foreign, lookalike, userinfo, another port, a retired
    // `/console-app` path or a non-document route — is refused. The main window has no bridge, so
    // this is defense in depth; the tripwire below catches CDP-driven navigation, which bypasses
    // will-navigate.
    const entryAdmitted = (url: string): boolean =>
      isAdmittedEntryPage(url, { agentBase: entryConfig.localEntry });
    win.webContents.on("will-navigate", (e, url) => {
      if (!entryAdmitted(url) && !isOfflinePage(url)) e.preventDefault();
    });
    // round-258 (device-caught): CDP-driven navigation (an attached playwright/AI) BYPASSES
    // will-navigate — a browser_navigate call hijacked the main window and the panel vanished.
    // Tripwire: the moment the MAIN window lands anywhere that is not an admitted local-entry
    // document, the offline page or about:blank, snap it straight back to the selected local entry.
    let snappingBack = false;
    win.webContents.on("did-navigate", (_e, url) => {
      if (phase !== "running" || snappingBack) return;
      if (entryAdmitted(url) || isOfflinePage(url) || url === K.ABOUT_BLANK) return;
      console.log(tripwireLog(url));
      snappingBack = true;
      win?.loadURL(selectedEntryUrl()).catch(() => { /* retry below */ }).finally(() => {
        if (phase !== "running") return;
        setTimeout(() => { snappingBack = false; }, TRIPWIRE_BACKOFF_MS);
      });
    });
    // A target=_blank from an entry page must NOT get a preload-bearing window; route it to a
    // sandboxed browser session instead.
    win.webContents.setWindowOpenHandler(({ url }) => {
      if (phase === "running") browserOpen(url);
      return { action: "deny" };
    });

    // ── THE LOCAL-FIRST ENTRY LOAD LOOP: LOCAL ENTRY WHEN IT ANSWERS, ELSE OFFLINE ───────────────
    // `loadEntry` resolves the local entry base fresh, probes the device (HTTP /api/health via
    // `agentResponds`) and chooses local -> offline. There is no hub probe: the local entry is the
    // only runtime origin. On a local or offline state a policy-owned backoff (`nextRetryMs`, capped)
    // re-evaluates, so the window leaves the offline page as soon as the device answers and returns
    // to it if the device stops answering. The tray's "Open Summrise" row re-enters the same loop.
    let retryMs = RETRY_START_MS;
    let retryTimer: NodeJS.Timeout | null = null;
    let failureFallbackUsed = false;
    const resetRetry = (): void => { retryMs = RETRY_START_MS; };
    const nextRetry = (): number => { retryMs = nextRetryMs(retryMs); return retryMs; };
    const cancelRetry = (): void => {
      if (retryTimer) { clearTimeout(retryTimer); retryTimer = null; }
    };
    stopUi.push(cancelRetry);
    const offlineQuery = (config: EntryConfig): { address: string; page: DevicePage; local: string } => ({
      address: agentHostLabel(config.localEntry),
      page: desiredPage,
      local: config.localEntry,
    });
    const loadOfflinePage = (force = false, config: EntryConfig = entryConfig): void => {
      if (phase !== "running") return;
      // DO NOT RE-LOAD A PAGE THAT IS ALREADY SHOWING: the automatic retry is the backoff above and
      // the Retry button is the manual reload. A reload every 2-30 s would flicker and wipe what the
      // page says it observed (the old wait page carried the same guard). `force` is for the ONE case
      // where the page is stale rather than being retried. The query carries `address`/`page` and the
      // local entry the page is waiting for.
      if (!force && isOfflinePage(win?.webContents.getURL() ?? "")) return;
      void win?.loadFile(offlinePageFile, { query: offlineQuery(config) })
        .catch(() => { /* the retry loop below is the recovery */ });
    };
    const scheduleRetry = (): void => {
      if (phase !== "running") return;
      cancelRetry();
      retryTimer = setTimeout(() => {
        retryTimer = null;
        failureFallbackUsed = false;
        void loadEntry();
      }, nextRetry());
    };
    /** Re-evaluate the local entry and navigate only when the window is not already on it.
     *  `afterFailureUrl` excludes the page that just failed from this one evaluation, so a
     *  mid-load local-page failure falls to the offline page instead of reloading the same page
     *  immediately; the next backoff tick probes the device again. */
    const loadEntry = async (options: { afterFailureUrl?: string } = {}): Promise<void> => {
      if (phase !== "running") return;
      const generation = ++entryGeneration;
      cancelRetry();
      const localBase = resolveLocalEntry();
      entryConfig = { localEntry: localBase };
      const failedLocal = !!(options.afterFailureUrl && isLocalEntryPage(options.afterFailureUrl, localBase));
      const localReachable = failedLocal ? false : await agentResponds(AGENT_PROBE_BOOT_MS);
      if (phase !== "running" || generation !== entryGeneration) return;
      const target = chooseEntryTarget({ localReachable, localBase });
      selectedEntry = target;
      logEntrySelection(target, localBase);
      const current = win?.webContents.getURL() ?? "";
      if (target.kind === "local") {
        resetRetry();
        scheduleRetry();
        if (!isLocalEntryPage(current, localBase)) {
          void win?.loadURL(target.url).catch(() => { /* did-fail-load re-evaluates once */ });
        }
        return;
      }
      scheduleRetry();
      loadOfflinePage(false, entryConfig);
    };
    /** The tray's "Open Summrise" row: ensure the main window targets this machine's local entry
     *  when it answers (else the offline page) and focus the window. Never opens the system browser. */
    const openSummrise = (): void => {
      if (phase !== "running") return;
      desiredPage = "local";
      focusMain();
      void loadEntry();
    };
    // A main-frame load failure of the local entry re-evaluates ONCE with that page excluded
    // (local fails mid-load → offline). A second failure in the same chain goes through the policy
    // backoff instead of looping; a successful page resets the flag. `shouldRetryLoad` excludes
    // ERR_ABORTED and subframe failures (a same-URL reload dispatches did-fail-load(-3) on the main
    // frame; subframe failures fired too).
    win.webContents.on("did-fail-load", (_e, errorCode, _desc, url, isMainFrame) => {
      if (!shouldRetryLoad(!!isMainFrame, errorCode)) return;
      const failedUrl = typeof url === "string" ? url : "";
      const wasEntry = isAdmittedEntryPage(failedUrl, { agentBase: entryConfig.localEntry });
      if (!failureFallbackUsed && wasEntry) {
        failureFallbackUsed = true;
        void loadEntry({ afterFailureUrl: failedUrl });
        return;
      }
      scheduleRetry();
    });
    // The offline page's own load is one more evaluation (the Retry button reloads it, and the
    // automatic backoff is already running): probe the local entry without reloading the offline
    // file in place. A successful local document clears the one-shot failure flag.
    win.webContents.on("did-finish-load", () => {
      if (phase !== "running") return;
      const current = win?.webContents.getURL() ?? "";
      if (isOfflinePage(current)) {
        void loadEntry();
        return;
      }
      failureFallbackUsed = false;
    });
    void loadEntry();
    // round-259: eagerly create the browser view at startup (hidden) so an attached playwright/AI
    // ALWAYS has its own dedicated page to drive. NO EAGER NAVIGATION: it used to load bing.com on
    // every launch. about:blank is a first-class CDP target, and the user/AI navigates it next
    // (`loadTarget` is the one door). This is the BROWSER slot's lifecycle and it lives here on
    // purpose: the browser's view is created eagerly, the harness's is created lazily by its pane.
    try {
      browserSlot.ensure();
    } catch { /* non-fatal */ }
    console.log(`[summrise] CDP endpoint: ${cdpEndpoint(K.CDP_PORT)} (playwright connectOverCDP)`);
    // stage-n: CDP self-check — if 9333 is occupied by another process (a second browser/electron),
    // remote-debugging-port silently fails and AI driving would hit the WRONG target. Probe
    // /json/version and verify the User-Agent belongs to this app.
    (async () => {
      try {
        const ctrl = new AbortController();
        const t = setTimeout(() => ctrl.abort(), CDP_CHECK_MS);
        const r = await fetch(`http://127.0.0.1:${K.CDP_PORT}/json/version`, { signal: ctrl.signal });
        clearTimeout(t);
        if (r.ok) {
          const ua = cdpUserAgent(await r.text());
          if (cdpUserAgentOurs(ua)) {
            console.log(cdpSelfCheckOk(K.CDP_PORT));
          } else {
            console.warn(cdpWarningForeign(K.CDP_PORT, ua));
          }
        } else {
          console.warn(cdpWarningNotResponding(K.CDP_PORT));
        }
      } catch {
        console.warn(cdpWarningUnreachable(K.CDP_PORT));
      }
    })();
    // Startup intents (`--browser`/`--harness` and second-instance requests) are queued
    // until admission succeeds and dispatched at the END of boot, after the host window and browser
    // view exist — so the Browser tab is never an empty pane. See the dispatch loop below.

    win.on("close", (e) => {
      if (!(app as any).isQuitting) {
        e.preventDefault();
        win?.hide();
        // stage-n: first close hides to tray — tell the user once so they don't think the app
        // exited (a silent hide reads as 'closed').
        if (!hideNotified) {
          hideNotified = true;
          try {
            new Notification({ title: "Summrise", body: "Summrise is still running in the system tray." }).show();
          } catch { /* notifications unavailable — harmless */ }
        }
      }
    });
    // Windows requires .ico for tray; macOS/Linux accept .png. Both files carry the approved brand
    // mark (multi-size icon.ico, 256px icon.png) and are the same assets the window icon and the
    // packaged executable use.
    const iconPath = appIcon();
    tray = new Tray(iconPath ? iconPath : nativeImage.createEmpty());
    // THE TOOLTIP CARRIES WHAT THE MINIMAL TRAY NO LONGER SHOWS AS ROWS: version · Local/Group · state.
    // The group slot is `Local` until the poll below reads `GET /api/group/status`, then
    // `Group: <name>` while this machine is joined; `<state>` is the policy crate's live observation.
    const trayVersion = (): string =>
      (typeof app.getVersion === "function" ? app.getVersion() : "") || trayFacts.version || "unknown";
    tray.setToolTip(trayTooltip({ version: trayVersion(), group: TRAY_GROUP_LOCAL, state: "starting" }));
    console.log(`[summrise] icons ${JSON.stringify(iconReport)}`);
    offerTraySettingsOnce();
    tray.on("click", () => focusMain());
    // stage-n: tray reflects live agent state — tooltip refreshed on a 30 s poll and on demand.
    // stage-n: guards the single loadEntry re-entry loop (see tray hook).
    let agentWatchActive = false;
    const refreshTray = async (): Promise<void> => {
      if (phase !== "running") return;
      // HTTP liveness, not the TCP probe (see agentResponds above): a wedged-but-listening agent must
      // show as STOPPED, not "running".
      const running = await agentResponds(AGENT_PROBE_TRAY_MS);
      if (phase !== "running") return;
      const observedAt = Date.now();
      // THE PARSE, THE KEEP-LAST RULE, THE VITALS LINE AND THE TOOLTIP'S WORDING ARE ONE CALL INTO THE
      // POLICY CRATE, and this file hands over the RAW BODY rather than a parsed object: `r.json()`
      // throwing into a `catch { keep last }` IS the keep-last rule, so the parse belongs where the
      // rule is.
      let statusText = "";
      if (running) {
        try {
          const ctrl = new AbortController();
          const t = setTimeout(() => ctrl.abort(), STATUS_FETCH_MS);
          const r = await fetch(`${agentBase()}/api/status`, { signal: ctrl.signal, headers: authHeaders() });
          clearTimeout(t);
          if (r.ok) statusText = await r.text();
        } catch { /* keep last */ }
      }
      if (phase !== "running") return;
      // THE LOCAL TIME ZONE IS A HOST FACT AND IT IS PASSED PER INSTANT: wasm has no clock and no zone
      // database, and the two clock faces the tooltip can print are up to a DST boundary apart.
      const next = JSON.parse(refreshTrayHealth(JSON.stringify({
        running,
        statusText,
        prev: trayFacts,
        observedAt,
        lastAnsweredAt: trayLastAnsweredAt,
        tzOffsetMin: new Date(observedAt).getTimezoneOffset(),
        lastTzOffsetMin: new Date(trayLastAnsweredAt ?? observedAt).getTimezoneOffset(),
      }))) as {
        facts: typeof trayFacts;
        health: string;
        lastAnsweredAt: number | null;
      };
      trayFacts = next.facts;
      trayLastAnsweredAt = next.lastAnsweredAt;
      const health = next.health;
      trayHealthLabel = health;
      // The group slot is a second bounded read of this machine's own loopback API. A machine that
      // is not joined answers `{joined:false}` (still `Local`); a joined member names `Group:
      // <name>` and its sync/recovery state from local canonical facts. A failed read keeps the
      // last label and removed flag, like `statusText` above keeps the last health facts.
      if (running) {
        try {
          const ctrl = new AbortController();
          const t = setTimeout(() => ctrl.abort(), STATUS_FETCH_MS);
          const r = await fetch(`${agentBase()}/api/group/status`, { signal: ctrl.signal });
          clearTimeout(t);
          if (r.ok) {
            const status: unknown = await r.json();
            trayGroupLabel = trayGroupFromStatus(status);
            trayGroupRemoved = trayRemovedFromStatus(status);
          }
        } catch { /* keep last */ }
      }
      if (phase !== "running") return;
      // The agent died WHILE the main window was showing the local entry: re-enter the load loop so
      // the window swaps to the offline page (and the automatic retry takes over). A mid-load failure
      // is handled by did-fail-load instead. One loop guard so repeated tray polls cannot stack
      // retries. The CONJUNCTION is the policy crate's; the ORIGIN half is this file's
      // `isLocalEntryPage`, evaluated only when the window is live.
      const liveWindow = win && !win.isDestroyed() ? win : null;
      if (trayShouldWatch(running, agentWatchActive, liveWindow !== null,
          liveWindow ? isLocalEntryPage(liveWindow.webContents.getURL(), entryConfig.localEntry) : false)) {
        agentWatchActive = true;
        void loadEntry();
      }
      if (running && agentWatchActive) agentWatchActive = false;
      // THE TOOLTIP NAMES THE OBSERVATION, NOT A VERDICT: the crate computes it from one poll with the
      // instant it was observed, because a relative age would freeze for the next 30 s.
      tray!.setToolTip(trayTooltip({
        version: trayVersion(),
        group: trayGroupLabel,
        state: trayGroupRemoved ? TRAY_STATE_REMOVED : health,
      }));
      // THE MENU'S ROWS ARE DATA (`tray-menu.js`), so the wording, order and exact action set are
      // tested without Electron. This file owns only what each action DOES. The New ▸ submenu carries
      // the four Session rows; the break-glass Stop AI Work / Resume AI Work rows call the local
      // operator routes; About/version, diagnostics and the data folder live in the application
      // menu's Help section, not the tray.
      const rows = trayMenuRows();
      const trayItem = (row: TrayRow): Electron.MenuItemConstructorOptions => {
        if (row.type === "separator") return { type: "separator" };
        if (row.submenu) return { label: row.label, submenu: row.submenu.map(trayItem) };
        switch (row.action) {
          case "open": return { label: row.label, click: () => openSummrise() };
          case "new-pty": return { label: row.label, click: () => deliverSessionLink("new-pty") };
          case "new-ssh": return { label: row.label, click: () => deliverSessionLink("new-ssh") };
          case "new-serial": return { label: row.label, click: () => deliverSessionLink("new-serial") };
          case "new-browser": return { label: row.label, click: () => deliverSessionLink("new-browser") };
          case "stop-ai": return { label: row.label, click: () => { void stopAiWork(); } };
          case "resume-ai": return { label: row.label, click: () => { void resumeAiWork(); } };
          case "update": return { label: row.label, click: () => showUpdateDialog() };
          case "quit": return { label: row.label, click: () => { (app as any).isQuitting = true; app.quit(); } };
          default: return { label: row.label, enabled: false };
        }
      };
      tray!.setContextMenu(Menu.buildFromTemplate(rows.map(trayItem)));
    };
    refreshTray();
    const trayTimer = setInterval(() => { void refreshTray(); }, TRAY_POLL_MS);
    stopUi.push(() => clearInterval(trayTimer));
    for (const intent of startupIntents.splice(0)) dispatchIntent(intent);
  });
}

app.on("before-quit", (event) => {
  if (!gotTheLock || phase === "quit-ready") return;
  event.preventDefault();
  if (phase === "closing") return;
  phase = "closing";
  (app as any).isQuitting = true;
  startupIntents.length = 0;
  for (const stop of stopUi.splice(0)) stop();
  httpServer.close();
  browserCloseAll();
  shutdown = (helperHost?.stop() ?? Promise.resolve()).finally(() => {
    phase = "quit-ready";
    app.quit();
  });
});
