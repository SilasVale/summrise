// THE INSTALLER'S CLI CHECKS AS PURE DECISIONS.
//
// `cli-check.ts` owns the argument decision, the session refusal, the check items and the exit
// code. None of it needs Electron, a display or a device: this suite pins the contract the Rust
// shell's `--check-window` already has (flag name, named refusal lines, exit codes 0/1/2) and the
// shape of the JSON document `--self-check` prints.
import test from "node:test";
import assert from "node:assert/strict";

import {
  CHECK_SCHEMA, CHECK_WINDOW_LINES, SESSION_LINES,
  checkMode, sessionRefusal, sessionLabel, selfCheckItems, windowCheckItems, exitCodeFor, checkReport,
} from "../src/cli-check.js";

/** A healthy Windows install: every required self-check item passes. */
const goodFacts = () => ({
  platform: "win32",
  sessionName: "Console",
  installRoot: "C:\\Program Files\\Summrise",
  appPath: "C:\\Program Files\\Summrise\\desktop\\resources\\app.asar",
  appPathExists: true,
  execPath: "C:\\Program Files\\Summrise\\desktop\\SummriseDesktop.exe",
  execPathExists: true,
  configPath: "C:\\ProgramData\\Summrise\\etc\\config.yaml",
  configExists: true,
  configReadable: true,
  agentBase: "http://127.0.0.1:7737",
  devicePage: "http://127.0.0.1:7737/",
  devicePageIsBaseOrigin: true,
  hubOrigin: "https://console.saisi.online/",
  hubOriginSource: "default",
  hubOriginError: "",
  localEntry: "http://127.0.0.1:7737/",
  policyConstantsOk: true,
  agentPort: 7737,
  dshPort: 18081,
  helperPath: "C:\\Program Files\\Summrise\\summrise-helper.exe",
  helperExists: true,
  shellPath: "C:\\Program Files\\Summrise\\summrise-shell.exe",
  shellExists: true,
});

const byName = (items, name) => items.find((item) => item.name === name);

test("check_mode_decides_before_any_other_flag", () => {
  assert.equal(checkMode([]), null);
  assert.equal(checkMode(["SummriseDesktop.exe", "--show"]), null);
  assert.equal(checkMode(["--self-check"]), "self-check");
  assert.equal(checkMode(["--check-window"]), "check-window");
  // The Rust shell decides `--check-window` before every other flag; the Electron parser keeps
  // that precedence when both diagnostics are asked for.
  assert.equal(checkMode(["--self-check", "--check-window"]), "check-window");
  assert.equal(checkMode(["--check-window", "--panel", "--browser-session"]), "check-window");
});

test("session_zero_is_refused_by_name_with_exit_2", () => {
  assert.deepEqual(sessionRefusal("win32", "Services"), { code: 2, line: SESSION_LINES.session0 });
  assert.equal(sessionRefusal("win32", "SERVICES")?.code, 2, "the session name is case-insensitive");
  assert.deepEqual(sessionRefusal("win32", undefined), { code: 2, line: SESSION_LINES.unknown });
  assert.deepEqual(sessionRefusal("win32", "  "), { code: 2, line: SESSION_LINES.unknown });
  assert.equal(sessionRefusal("win32", "Console"), null);
  assert.equal(sessionRefusal("win32", "RDP-Tcp#4"), null);
  // Non-Windows has no session-0 window station: the check proceeds and the platform is reported.
  assert.equal(sessionRefusal("linux", undefined), null);
  assert.match(sessionLabel("linux", undefined), /linux/);
  assert.match(sessionLabel("win32", "Services"), /session 0/);
  assert.match(sessionLabel("win32", undefined), /unreadable/);
});

test("self_check_passes_a_healthy_install_and_reports_every_decision", () => {
  const items = selfCheckItems(goodFacts());
  assert.equal(exitCodeFor(items), 0);
  assert.equal(items.every((item) => !item.required || item.ok), true);
  for (const name of [
    "install-root", "app-payload", "executable", "config", "shell-policy", "url-policy",
    "agent-port", "dsh-port", "default-page", "tripwire-admits-default-page",
    "tripwire-rejects-foreign-page", "tripwire-rejects-lookalike-host",
    "tripwire-rejects-userinfo", "hub-origin", "local-entry", "entry-target",
    "hub-tripwire-admits-hub-origin", "hub-tripwire-rejects-lookalike",
    "hub-tripwire-rejects-foreign", "helper-payload", "shell-payload", "session",
  ]) {
    assert.ok(byName(items, name), `missing item ${name}`);
  }
  // The lookalike really is a different origin: a prefix match would have admitted it.
  assert.match(byName(items, "tripwire-rejects-lookalike-host").detail, /evil\.example/);
  assert.match(byName(items, "tripwire-rejects-userinfo").detail, /evil/);
  assert.equal(byName(items, "hub-origin").ok, true);
  assert.match(byName(items, "hub-origin").detail, /source: default/);
  assert.equal(byName(items, "local-entry").ok, true);
  assert.equal(byName(items, "local-entry").required, true);
  assert.equal(byName(items, "hub-tripwire-admits-hub-origin").required, true);
  assert.equal(byName(items, "hub-tripwire-rejects-lookalike").required, true);
  assert.equal(byName(items, "hub-tripwire-rejects-foreign").required, true);
  assert.match(byName(items, "entry-target").detail, /hub https:\/\/console\.saisi\.online\/ preferred; local http:\/\/127\.0\.0\.1:7737\/ fallback/);
});

test("self_check reports an unconfigured hub without requiring the hub tripwire items", () => {
  const items = selfCheckItems({
    ...goodFacts(),
    hubOrigin: null,
    hubOriginSource: "env",
    hubOriginError: "SUMMRISE_HUB_ORIGIN is present but empty: hub entry disabled",
  });
  assert.equal(exitCodeFor(items), 0);
  assert.equal(byName(items, "hub-origin").ok, true);
  assert.equal(byName(items, "hub-origin").required, false);
  assert.match(byName(items, "hub-origin").detail, /not configured \(source: env: SUMMRISE_HUB_ORIGIN is present but empty/);
  for (const name of ["hub-tripwire-admits-hub-origin", "hub-tripwire-rejects-lookalike", "hub-tripwire-rejects-foreign"]) {
    assert.equal(byName(items, name).required, false, name);
    assert.equal(byName(items, name).ok, true, name);
  }
  assert.match(byName(items, "entry-target").detail, /local http:\/\/127\.0\.0\.1:7737\/ \(no hub configured\)/);
});

test("a configured hub's broken tripwire is a required self-check failure", () => {
  // The hub-origin item itself is informational, but a configured hub's allowlist predicates are
  // required: a bad allowlist cannot pass the self-check silently.
  const items = selfCheckItems({ ...goodFacts(), hubOrigin: "https://console.saisi.online/" });
  for (const name of ["hub-tripwire-admits-hub-origin", "hub-tripwire-rejects-lookalike", "hub-tripwire-rejects-foreign"]) {
    assert.equal(byName(items, name).required, true, name);
  }
  // An invalid non-canonical hub string is reported (and not admitted): hub-origin ok=false is
  // information only, so the exit code still comes from required items.
  const invalid = selfCheckItems({ ...goodFacts(), hubOrigin: "https://console.saisi.online/app" });
  assert.equal(byName(invalid, "hub-origin").ok, false);
  assert.equal(byName(invalid, "hub-origin").required, false);
});

test("self_check_fails_only_required_items", () => {
  // A missing device config is a fresh install, not a broken shell: reported, exit stays 0.
  const noConfig = selfCheckItems({ ...goodFacts(), configExists: false, configReadable: false });
  assert.equal(byName(noConfig, "config").ok, false);
  assert.equal(byName(noConfig, "config").required, false);
  assert.equal(exitCodeFor(noConfig), 0);

  for (const broken of [
    { execPathExists: false },
    { appPathExists: false },
    { agentPort: 0 },
    { dshPort: 70000 },
    { policyConstantsOk: false },
    { devicePageIsBaseOrigin: false },
    { devicePage: "https://example.com/" },
    { devicePage: "http://127.0.0.1:7737/panel" },
    { localEntry: "https://example.com/" },
  ]) {
    assert.equal(exitCodeFor(selfCheckItems({ ...goodFacts(), ...broken })), 1, JSON.stringify(broken));
  }
});

test("window_check_items_are_the_page_the_tripwire_and_the_loaded_document", () => {
  const good = windowCheckItems({
    devicePage: "http://127.0.0.1:7737/",
    agentBase: "http://127.0.0.1:7737",
    loadedUrl: "http://127.0.0.1:7737/",
    loadOk: true,
  });
  assert.equal(exitCodeFor(good), 0);

  const notLoaded = windowCheckItems({
    devicePage: "http://127.0.0.1:7737/",
    agentBase: "http://127.0.0.1:7737",
    loadedUrl: null,
    loadOk: false,
  });
  assert.equal(exitCodeFor(notLoaded), 1);
  assert.equal(byName(notLoaded, "page-loaded").ok, false);

  const hijacked = windowCheckItems({
    devicePage: "http://127.0.0.1:7737/",
    agentBase: "http://127.0.0.1:7737",
    loadedUrl: "https://example.com/",
    loadOk: true,
  });
  assert.equal(exitCodeFor(hijacked), 1, "a document that is not the device page fails the smoke");
  assert.equal(byName(hijacked, "loaded-url-is-device-page").ok, false);
});

test("the_report_is_one_document_whose_verdict_matches_the_exit_code", () => {
  const pass = JSON.parse(checkReport("self-check", selfCheckItems(goodFacts())));
  assert.equal(pass.ok, true);
  assert.equal(pass.check, "self-check");
  assert.equal(pass.schema, CHECK_SCHEMA);
  assert.equal(pass.exit_code, 0);
  assert.deepEqual(pass.failed, []);
  assert.equal(new Date(pass.at).toISOString(), pass.at);
  assert.equal(Array.isArray(pass.checks), true);

  const fail = JSON.parse(checkReport("self-check", selfCheckItems({ ...goodFacts(), execPathExists: false })));
  assert.equal(fail.ok, false);
  assert.equal(fail.exit_code, 1);
  assert.deepEqual(fail.failed, ["executable"]);
  assert.equal(exitCodeFor(selfCheckItems({ ...goodFacts(), execPathExists: false })), fail.exit_code);

  const window = JSON.parse(checkReport("check-window", windowCheckItems({
    devicePage: "http://127.0.0.1:7737/",
    agentBase: "http://127.0.0.1:7737",
    loadedUrl: "http://127.0.0.1:7737/",
    loadOk: true,
  }), { extra: "carried" }));
  assert.equal(window.check, "check-window");
  assert.equal(window.extra, "carried");
});

test("the_window_lines_keep_the_rust_shell_wording", () => {
  // The installer's matcher reads these exact strings; changing one is a contract change.
  assert.equal(CHECK_WINDOW_LINES.opening("http://127.0.0.1:7737/"),
    "check-window: opening http://127.0.0.1:7737/");
  assert.equal(CHECK_WINDOW_LINES.built("http://127.0.0.1:7737/"),
    "check-window: window and view built for http://127.0.0.1:7737/");
  assert.match(CHECK_WINDOW_LINES.failed("page-loaded", "no document loaded"),
    /^check-window: page-loaded: /);
  assert.match(CHECK_WINDOW_LINES.timeout(15000), /within 15000 ms/);
});
