// THE INSTALLER'S CLI CHECKS: `--self-check` AND `--check-window`.
//
// WHY THIS FILE EXISTS. The Rust shell answers the installer's smoke through `--check-window`
// (`device/shell/src/app/window.rs`): session 0 is refused by name with exit 2, an interactive
// session builds the window and its view and exits 0, and a build failure exits 1. The Electron
// host needs the same answer before the Rust shell can retire, and it needs one check that does
// not require a window at all: `--self-check` reports the host's own decisions as one
// machine-readable document.
//
// WHAT THIS FILE OWNS: the argument decision, the session refusal, the check items and the exit
// code they imply. WHAT IT DOES NOT: Electron. `main.ts` supplies the facts and creates the
// window; every decision here is a pure function so `node --test` can pin it without a display.
import * as path from "path";
import { isHubEntryPage, isLocalEntryPage, validateOrigin } from "./hub-entry";

/** The two one-shot checks this host answers. */
export type CheckMode = "self-check" | "check-window";

/** One item of a check: `name` is the stable contract, `detail` is for the operator. */
export interface CheckItem {
  name: string;
  ok: boolean;
  required: boolean;
  detail: string;
}

/** Bump when the document's stable shape changes. */
export const CHECK_SCHEMA = 1;

/**
 * Which check `argv` asks for, or null for a normal launch.
 *
 * `--check-window` wins when both are present, the same way the Rust shell decides `--check-window`
 * before any other flag: the window smoke is the one that must always answer on the exit code.
 */
export function checkMode(argv: readonly string[]): CheckMode | null {
  if (argv.includes("--check-window")) return "check-window";
  if (argv.includes("--self-check")) return "self-check";
  return null;
}

/** A refusal is final: the check must not wait for an event loop it cannot get. */
export interface SessionRefusal {
  code: number;
  line: string;
}

/** The Rust shell's two named refusals, verbatim (`window.rs`, `check_window`). */
export const SESSION_LINES = {
  session0: "check-window: this is session 0, which has no interactive desktop",
  unknown: "check-window: cannot read the session id",
} as const;

/**
 * Whether this process can show a window, decided before one is created.
 *
 * THE RUST SHELL ASKS WIN32 FOR THE NUMERIC SESSION ID; NODE CANNOT. The environment's
 * `SESSIONNAME` is the equivalent fact: a process in session 0 carries "Services", an interactive
 * one carries "Console" or an RDP name. An absent value is the "cannot read the session id" case,
 * refused exactly like session 0 rather than risking the hang the refusal exists to prevent.
 * Non-Windows platforms have no session-0 window station, so they proceed.
 */
export function sessionRefusal(platform: string, sessionName: string | undefined): SessionRefusal | null {
  if (platform !== "win32") return null;
  const name = (sessionName ?? "").trim();
  if (name === "") return { code: 2, line: SESSION_LINES.unknown };
  if (/^services$/i.test(name)) return { code: 2, line: SESSION_LINES.session0 };
  return null;
}

/** The session as one operator-readable line; the self-check reports it, it never refuses on it. */
export function sessionLabel(platform: string, sessionName: string | undefined): string {
  if (platform !== "win32") return `${platform}: no Windows session model`;
  const name = (sessionName ?? "").trim();
  if (name === "") return "windows session: unreadable (SESSIONNAME unset)";
  return /^services$/i.test(name) ? "windows session 0 (Services)" : `windows session: ${name}`;
}

/**
 * The named lines the window smoke prints, mirroring the Rust shell's `check-window:` log lines.
 * `window and view built` keeps the Rust wording on purpose: the installer's matcher reads it, and
 * "view" here is the loaded BrowserWindow's web contents (Electron has no WebView2 view to build).
 */
export const CHECK_WINDOW_LINES = {
  opening: (page: string): string => `check-window: opening ${page}`,
  built: (page: string): string => `check-window: window and view built for ${page}`,
  noWindow: "check-window: the window could not be built",
  loadFailed: (url: string, error: string): string => `check-window: the page did not load: ${url}: ${error}`,
  timeout: (ms: number): string => `check-window: the page did not load within ${ms} ms`,
  failed: (name: string, detail: string): string => `check-window: ${name}: ${detail}`,
} as const;

/** The window smoke's own hard stop: a check that cannot hang. */
export const CHECK_WINDOW_TIMEOUT_MS = 15000;

/** Everything the no-window self-check reports, supplied by `main.ts`. */
export interface SelfCheckFacts {
  platform: string;
  sessionName: string | undefined;
  installRoot: string;
  appPath: string;
  appPathExists: boolean;
  execPath: string;
  execPathExists: boolean;
  configPath: string;
  configExists: boolean;
  configReadable: boolean;
  agentBase: string;
  devicePage: string;
  devicePageIsBaseOrigin: boolean;
  /** The resolved hub origin (canonical, trailing slash) or null when none is configured. */
  hubOrigin: string | null;
  /** Which source decided the hub origin (`argv`/`env`/`session`/`file`/`default`). */
  hubOriginSource: string;
  /** A named reason when an explicit/recorded value was invalid or explicitly empty. */
  hubOriginError?: string;
  /** The local entry base (`http://127.0.0.1:<device port>/`); `devicePage` is `<localEntry>`. */
  localEntry: string;
  policyConstantsOk: boolean;
  agentPort: number;
  dshPort: number;
  helperPath: string;
  helperExists: boolean;
  shellPath: string;
  shellExists: boolean;
}

function portOk(port: number): boolean {
  return Number.isInteger(port) && port > 0 && port < 65536;
}

function pathnameOf(url: string): string | null {
  try {
    return new URL(url).pathname;
  } catch {
    return null;
  }
}

/** The device origin with a lookalike host (`127.0.0.1.evil.example`): a prefix match would admit
 *  it, the parsed-origin tripwire must not. */
function lookalikeHost(base: string): string {
  try {
    const u = new URL(base);
    const port = u.port ? `:${u.port}` : "";
    return `${u.protocol}//${u.hostname}.evil.example${port}/`;
  } catch {
    return "http://127.0.0.1.evil.example/";
  }
}

/** The same admitted page with userinfo in front: the tripwire refuses it by the parsed fields. */
function withUserinfo(url: string): string {
  try {
    const u = new URL(url);
    u.username = "evil";
    u.password = "secret";
    return u.toString();
  } catch {
    return url;
  }
}

/** A lookalike of the configured hub host: a prefix match would admit it, the parsed-origin
 *  tripwire must not. */
function lookalikeHubOrigin(hubOrigin: string): string {
  try {
    const u = new URL(hubOrigin);
    return `${u.protocol}//${u.hostname}.evil.example${u.port ? `:${u.port}` : ""}/`;
  } catch {
    return "https://console.saisi.online.evil.example/";
  }
}

/** The local entry is the loopback device entry: bare `http://127.0.0.1:<port>/`, never the
 *  hub-entry listener (7736) and never a remote origin. */
function localEntryShapeOk(url: string): boolean {
  const origin = validateOrigin(url);
  if (!origin) return false;
  const parsed = new URL(origin);
  return parsed.protocol === "http:" && parsed.hostname === "127.0.0.1" && parsed.port !== "7736";
}

/**
 * The self-check's items, each a decision this host makes at boot. `required` is what the exit
 * code counts: a missing device config or a transition payload is reported, not failed.
 */
export function selfCheckItems(f: SelfCheckFacts): CheckItem[] {
  const items: CheckItem[] = [];
  const add = (name: string, ok: boolean, required: boolean, detail: string): void => {
    items.push({ name, ok, required, detail });
  };

  // THE PAYLOAD THIS PROCESS IS: where the host runs from, and the executable that is running.
  add(
    "install-root",
    path.win32.isAbsolute(f.installRoot) || path.posix.isAbsolute(f.installRoot),
    true,
    f.installRoot || "(empty)",
  );
  add("app-payload", f.appPathExists, true, f.appPath);
  add("executable", f.execPathExists, true, f.execPath);
  // The config is the device's, not the shell's: a fresh install may not have one yet, so its
  // absence is reported, not failed. The token's VALUE is never read here (see self-check.js).
  add(
    "config",
    f.configExists && f.configReadable,
    false,
    `${f.configPath} exists=${f.configExists} readable=${f.configReadable}`,
  );
  // THE TWO POLICY MODULES: the shell policy parses its constants table, and the URL policy's
  // origin predicate admits the page the window opens.
  add("shell-policy", f.policyConstantsOk, true, "the shellConstants() table parses as JSON");
  add("url-policy", f.devicePageIsBaseOrigin, true, `${f.agentBase} is the device page's origin`);
  add("agent-port", portOk(f.agentPort), true, String(f.agentPort));
  add("dsh-port", portOk(f.dshPort), true, String(f.dshPort));

  // THE DEFAULT PAGE AND THE TRIPWIRE: the window opens `/`, the tripwire admits it, and the
  // foreign/lookalike/userinfo forms are refused. These are the predicates the window's
  // will-navigate and did-navigate handlers use, checked without a window.
  add("default-page", pathnameOf(f.devicePage) === "/", true, f.devicePage);
  add("tripwire-admits-default-page", isLocalEntryPage(f.devicePage, f.agentBase), true, f.devicePage);
  add("tripwire-rejects-foreign-page", !isLocalEntryPage("https://example.com/", f.agentBase), true, "https://example.com/");
  const lookalike = lookalikeHost(f.agentBase);
  add("tripwire-rejects-lookalike-host", !isLocalEntryPage(lookalike, f.agentBase), true, lookalike);
  const userinfo = withUserinfo(f.devicePage);
  add("tripwire-rejects-userinfo", !isLocalEntryPage(userinfo, f.agentBase), true, userinfo);

  // G7: THE HUB ORIGIN, THE LOCAL ENTRY AND THE HUB-SIDE TRIPWIRE. `hub-origin` and `entry-target`
  // are reported, not failed; a configured hub whose tripwire predicate is broken IS required, so
  // a bad allowlist cannot pass self-check silently. No hub fetch happens here.
  const hub = typeof f.hubOrigin === "string" ? validateOrigin(f.hubOrigin) : null;
  const hubConfigured = hub !== null;
  const hubDetail = hubConfigured
    ? `${hub} (source: ${f.hubOriginSource})`
    : `not configured (source: ${f.hubOriginSource}${f.hubOriginError ? `: ${f.hubOriginError}` : ""})`;
  add("hub-origin", !f.hubOrigin || hubConfigured, false, hubDetail);
  add("local-entry", localEntryShapeOk(f.localEntry), true, f.localEntry);
  add(
    "entry-target",
    true,
    false,
    hubConfigured
      ? `hub ${hub} preferred; local ${f.localEntry} fallback`
      : `local ${f.localEntry} (no hub configured)`,
  );
  const hubLookalike = hubConfigured ? lookalikeHubOrigin(hub) : "(not configured)";
  add(
    "hub-tripwire-admits-hub-origin",
    hubConfigured ? isHubEntryPage(hub, hub) : true,
    hubConfigured,
    hubConfigured ? hub : "hub origin not configured",
  );
  add(
    "hub-tripwire-rejects-lookalike",
    hubConfigured ? !isHubEntryPage(hubLookalike, hub) : true,
    hubConfigured,
    hubLookalike,
  );
  add(
    "hub-tripwire-rejects-foreign",
    hubConfigured ? !isHubEntryPage("https://example.com/", hub) : true,
    hubConfigured,
    "https://example.com/",
  );

  // TRANSITION PAYLOADS: today the helper is how native capability exists and the Rust shell is
  // the `--panel` fallback. Both are reported; neither fails while that is the design.
  add("helper-payload", f.helperExists, false, f.helperPath);
  add("shell-payload", f.shellExists, false, f.shellPath);
  // Informational: a self-check needs no window, so session 0 is not a refusal here.
  add("session", true, false, sessionLabel(f.platform, f.sessionName));
  return items;
}

/** What the window smoke observed once its window finished (or failed) loading. */
export interface WindowCheckFacts {
  devicePage: string;
  agentBase: string;
  loadedUrl: string | null;
  loadOk: boolean;
}

/** The window smoke's items: the page, the tripwire and the document that actually loaded. */
export function windowCheckItems(f: WindowCheckFacts): CheckItem[] {
  const items: CheckItem[] = [];
  const add = (name: string, ok: boolean, detail: string): void => {
    items.push({ name, ok, required: true, detail });
  };
  add("default-page", pathnameOf(f.devicePage) === "/", f.devicePage);
  add("tripwire-admits-default-page", isLocalEntryPage(f.devicePage, f.agentBase), f.devicePage);
  add("tripwire-rejects-foreign-page", !isLocalEntryPage("https://example.com/", f.agentBase), "https://example.com/");
  add("page-loaded", f.loadOk, f.loadedUrl ?? "no document loaded");
  add(
    "loaded-url-is-device-page",
    f.loadedUrl !== null && isLocalEntryPage(f.loadedUrl, f.agentBase),
    f.loadedUrl ?? "no document loaded",
  );
  return items;
}

/** The exit code the items imply: 0 when every required item passed, 1 otherwise. */
export function exitCodeFor(items: readonly CheckItem[]): number {
  return items.some((item) => item.required && !item.ok) ? 1 : 0;
}

/**
 * One machine-readable document for stdout. `extra` carries mode-specific facts (the report adds
 * nothing the items do not already say), and `exit_code` repeats the process's answer so a caller
 * that captured the output can still see it.
 */
export function checkReport(
  mode: CheckMode,
  items: readonly CheckItem[],
  extra: Record<string, unknown> = {},
): string {
  const failed = items.filter((item) => item.required && !item.ok).map((item) => item.name);
  return JSON.stringify(
    {
      ok: failed.length === 0,
      check: mode,
      schema: CHECK_SCHEMA,
      at: new Date().toISOString(),
      exit_code: failed.length === 0 ? 0 : 1,
      ...extra,
      failed,
      checks: items,
    },
    null,
    2,
  );
}
