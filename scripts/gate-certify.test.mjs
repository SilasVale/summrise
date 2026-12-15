// Regressions for scripts/gate-certify.sh — the load guard, the retry contract, the exit-code
// passthrough, the serialisation lock, and the evidence summary.
//
// These tests never start a browser: every "gate" is a small bash script that records what the
// wrapper passed it. The real gate-resource-guard.sh is used so the lock/setsid/exit path is the
// production one; tests pass --min-mib 0 and a unique --lock so a loaded host never blocks them.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const SCRIPT = fileURLToPath(new URL("./gate-certify.sh", import.meta.url));
const REPO_ROOT = fileURLToPath(new URL("../", import.meta.url));
const HTML = '<!doctype html><meta charset="utf-8"><title>gate-certify fixture</title>\n';

let lockCounter = 0;
function nextLock() {
  lockCounter += 1;
  return `gate-certify-test-${process.pid}-${lockCounter}`;
}
function lockFileFor(name) {
  return join(tmpdir(), `summrise-gate-${name}.lock`);
}

function baseEnv(overrides = {}) {
  const env = { ...process.env };
  for (const key of [
    "NODE_OPTIONS",
    "CONSOLE_GATE_LOAD_MAX",
    "GATE_CERTIFY_LOAD1",
    "GATE_CERTIFY_LOAD1_FILE",
    "GATE_CERTIFY_CORES",
    "GATE_CERTIFY_ARTIFACT_ROOT",
    "GATE_CERTIFY_GUARD",
    "CONSOLE_GATE_ROOT",
    "DESTRUCTIVE_OUT",
    "CONSOLE_SHOT_ROOT",
  ]) {
    delete env[key];
  }
  return { ...env, ...overrides };
}

function runCertify(args, { cwd = REPO_ROOT, env = {} } = {}) {
  const result = spawnSync(SCRIPT, args, {
    cwd,
    env: baseEnv(env),
    encoding: "utf8",
    timeout: 30_000,
  });
  assert.equal(result.error, undefined, `gate-certify could not start: ${result.error}`);
  return result;
}

function runCertifyAsync(args, { cwd = REPO_ROOT, env = {} } = {}) {
  return new Promise((resolvePromise, reject) => {
    const child = spawn(SCRIPT, args, { cwd, env: baseEnv(env) });
    let stdout = "";
    let stderr = "";
    child.stdout.setEncoding("utf8");
    child.stderr.setEncoding("utf8");
    child.stdout.on("data", (chunk) => {
      stdout += chunk;
    });
    child.stderr.on("data", (chunk) => {
      stderr += chunk;
    });
    child.on("error", reject);
    child.on("close", (status) => resolvePromise({ status, stdout, stderr }));
  });
}

// A disposable worktree root: a fake dist/index.html, and (optionally) a real one-commit git repo
// so HEAD is an actual commit SHA rather than `unavailable`.
function makeWorkspace(t, { withGit = true } = {}) {
  const work = mkdtempSync(join(tmpdir(), "gate-certify-test-"));
  t.after(() => rmSync(work, { recursive: true, force: true }));
  const root = join(work, "root");
  mkdirSync(join(root, "device/console-page/web/dist"), { recursive: true });
  writeFileSync(join(root, "device/console-page/web/dist/index.html"), HTML);
  let head = null;
  if (withGit) {
    const git = (...args) => spawnSync("git", ["-C", root, ...args], { encoding: "utf8" });
    const init = git("init", "-q");
    assert.equal(init.status, 0, `git init failed: ${init.stderr}`);
    const add = git("add", ".");
    assert.equal(add.status, 0, `git add failed: ${add.stderr}`);
    const commit = git(
      "-c",
      "user.name=Gate Certify",
      "-c",
      "user.email=gate-certify@example.invalid",
      "-c",
      "commit.gpgsign=false",
      "commit",
      "-q",
      "-m",
      "fixture"
    );
    assert.equal(commit.status, 0, `git commit failed: ${commit.stderr}`);
    head = git("rev-parse", "HEAD").stdout.trim();
    assert.match(head, /^[0-9a-f]{40}$/);
  }
  return {
    work,
    root,
    artifacts: join(work, "artifacts"),
    head,
    htmlSha: createHash("sha256").update(HTML).digest("hex"),
  };
}

function writeFake(t, dir, name, body) {
  const file = join(dir, name);
  writeFileSync(file, `#!/usr/bin/env bash\nset -u\n${body}\n`);
  chmodSync(file, 0o755);
  return file;
}

function summaryFields(text) {
  const fields = {};
  for (const line of text.split("\n")) {
    const match = /^gate-certify: ([a-z0-9-]+)=(.*)$/.exec(line);
    if (match && !(match[1] in fields)) fields[match[1]] = match[2];
  }
  return fields;
}

function attemptLines(text) {
  return text
    .split("\n")
    .filter((line) => /^gate-certify: attempt \d+ exit=\d+/.test(line));
}

function skippedLines(text) {
  return text
    .split("\n")
    .filter((line) => /^gate-certify: attempt \d+ skipped=load-guard /.test(line));
}

function attemptField(line, key) {
  const match = new RegExp(`(?:^| )${key}=(\\S+)`).exec(line);
  return match ? match[1] : undefined;
}

// ---------------------------------------------------------------------------------------------
// Load guard
// ---------------------------------------------------------------------------------------------

test("load guard SKIPs without running the command and exits 3", (t) => {
  const lock = nextLock();
  t.after(() => rmSync(lockFileFor(lock), { force: true }));
  const ws = makeWorkspace(t);
  const marker = join(ws.work, "command-ran");
  const fake = writeFake(t, ws.work, "should-not-run.sh", 'touch "$1"');
  const summary = join(ws.work, "summary.txt");

  const result = runCertify(
    [
      "--root", ws.root,
      "--label", "skip-case",
      "--load-max", "6",
      "--lock", lock,
      "--min-mib", "0",
      "--artifacts", ws.artifacts,
      "--summary", summary,
      "--", "bash", fake, marker,
    ],
    { env: { GATE_CERTIFY_LOAD1: "78.6", GATE_CERTIFY_CORES: "6" } }
  );

  assert.equal(result.status, 3);
  assert.deepEqual(result.stdout, "");
  assert.ok(
    result.stderr.split("\n").includes("gate-certify: SKIP — host load 78.6 on 6 cores exceeds 6"),
    `missing exact SKIP line:\n${result.stderr}`
  );
  assert.equal(existsSync(marker), false, "the command must not run when load exceeds the limit");
  assert.equal(existsSync(ws.artifacts), false, "a load SKIP must not create artifact directories");

  const text = readFileSync(summary, "utf8");
  const fields = summaryFields(text);
  assert.equal(fields.label, "skip-case");
  assert.equal(fields.root, ws.root);
  assert.equal(fields.head, ws.head);
  assert.equal(fields["html-sha256"], ws.htmlSha);
  assert.equal(fields.load1, "78.6");
  assert.equal(fields["load1-source"], "env");
  assert.equal(fields["load1-at-start"], "78.6", "a start SKIP records the load that refused it");
  assert.equal(fields["load1-at-start-source"], "env");
  assert.equal(fields.cores, "6");
  assert.equal(fields["load-max"], "6");
  assert.equal(fields["load-max-source"], "cli");
  assert.equal(fields["attempts-run"], "0");
  assert.equal(fields.reason, "load-guard");
  assert.equal(fields.result, "SKIP");
  assert.equal(fields.exit, "3");
  assert.match(fields.started, /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$/);
  assert.match(fields.ended, /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$/);
  assert.equal(fields.artifacts, "not-created");
  assert.equal(attemptLines(text).length, 0);
});

test("load guard is off when neither --load-max nor CONSOLE_GATE_LOAD_MAX is set", (t) => {
  const lock = nextLock();
  t.after(() => rmSync(lockFileFor(lock), { force: true }));
  const ws = makeWorkspace(t, { withGit: false });
  const summary = join(ws.work, "summary.txt");

  const result = runCertify(
    [
      "--root", ws.root,
      "--lock", lock,
      "--min-mib", "0",
      "--artifacts", ws.artifacts,
      "--summary", summary,
      "--", "bash", "-c", "echo ran-without-guard",
    ],
    { env: { GATE_CERTIFY_LOAD1: "999", GATE_CERTIFY_CORES: "6" } }
  );

  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /ran-without-guard/);
  const fields = summaryFields(readFileSync(summary, "utf8"));
  assert.equal(fields.load1, "999");
  assert.equal(fields["load1-at-start"], "999", "the actual start load is recorded even with no guard");
  assert.equal(fields["load1-at-start-source"], "env");
  assert.equal(fields["load-max"], "unset");
  assert.equal(fields["load-max-source"], "unset");
  assert.equal(fields.result, "PASS");
  assert.equal(fields.reason, "ok");
  assert.equal(fields.exit, "0");
});

test("CONSOLE_GATE_LOAD_MAX is the default and the CLI --load-max wins", (t) => {
  const ws = makeWorkspace(t, { withGit: false });
  const load = "6.5";
  const cores = "6";

  function invoke(extraArgs, env, label) {
    const lock = nextLock();
    t.after(() => rmSync(lockFileFor(lock), { force: true }));
    const summary = join(ws.work, `${label}.summary`);
    const result = runCertify(
      [
        "--root", ws.root,
        "--label", label,
        "--lock", lock,
        "--min-mib", "0",
        "--artifacts", join(ws.artifacts, label),
        "--summary", summary,
        ...extraArgs,
        "--", "bash", "-c", "echo ran",
      ],
      { env: { ...env, GATE_CERTIFY_CORES: cores } }
    );
    return { result, summary: summaryFields(readFileSync(summary, "utf8")), text: readFileSync(summary, "utf8") };
  }

  // The env var alone rejects load 6.5 against 6.
  const envOnly = invoke([], { CONSOLE_GATE_LOAD_MAX: "6", GATE_CERTIFY_LOAD1: load }, "env-only");
  assert.equal(envOnly.result.status, 3);
  assert.equal(envOnly.summary["load-max-source"], "env");
  assert.equal(envOnly.summary.result, "SKIP");
  assert.ok(
    envOnly.result.stderr.includes("gate-certify: SKIP — host load 6.5 on 6 cores exceeds 6"),
    envOnly.result.stderr
  );

  // The CLI beats a stricter env var: load 6.5 passes against --load-max 10.
  const cliWins = invoke(["--load-max", "10"], { CONSOLE_GATE_LOAD_MAX: "6", GATE_CERTIFY_LOAD1: load }, "cli-wins");
  assert.equal(cliWins.result.status, 0, cliWins.result.stderr);
  assert.equal(cliWins.summary["load-max"], "10");
  assert.equal(cliWins.summary["load-max-source"], "cli");
  assert.equal(cliWins.summary.result, "PASS");

  // The CLI also beats a looser env var: load 6.5 is refused against --load-max 6.
  const cliRefuses = invoke(["--load-max", "6"], { CONSOLE_GATE_LOAD_MAX: "100", GATE_CERTIFY_LOAD1: load }, "cli-refuses");
  assert.equal(cliRefuses.result.status, 3);
  assert.equal(cliRefuses.summary["load-max"], "6");
  assert.equal(cliRefuses.summary["load-max-source"], "cli");

  // The comparison is strict: load equal to the limit is not "exceeds".
  const atLimit = invoke(["--load-max", "6"], { GATE_CERTIFY_LOAD1: "6" }, "at-limit");
  assert.equal(atLimit.result.status, 0, atLimit.result.stderr);
  assert.equal(atLimit.summary.result, "PASS");
});

test("a load SKIP line names the effective env limit when CONSOLE_GATE_LOAD_MAX is used", (t) => {
  const ws = makeWorkspace(t, { withGit: false });
  const lock = nextLock();
  t.after(() => rmSync(lockFileFor(lock), { force: true }));
  const result = runCertify(
    ["--root", ws.root, "--lock", lock, "--min-mib", "0", "--artifacts", ws.artifacts, "--", "true"],
    { env: { CONSOLE_GATE_LOAD_MAX: "0.5", GATE_CERTIFY_LOAD1: "0.6", GATE_CERTIFY_CORES: "6" } }
  );
  assert.equal(result.status, 3);
  assert.ok(
    result.stderr.includes("gate-certify: SKIP — host load 0.6 on 6 cores exceeds 0.5"),
    result.stderr
  );
});

// ---------------------------------------------------------------------------------------------
// Attempts / exit codes
// ---------------------------------------------------------------------------------------------

test("attempts retry a failed gate with a fresh artifact directory and pass on the second run", (t) => {
  const lock = nextLock();
  t.after(() => rmSync(lockFileFor(lock), { force: true }));
  const ws = makeWorkspace(t);
  const state = join(ws.work, "attempt-count");
  const record = join(ws.work, "attempt-records");
  const summary = join(ws.work, "summary.txt");
  const callerRoot = join(ws.work, "caller-console-root");
  const fake = writeFake(
    t,
    ws.work,
    "flaky-gate.sh",
    `
state="$1"; record="$2"
n=0
if [[ -f $state ]]; then n=$(<"$state"); fi
n=$(( n + 1 ))
printf '%s\\n' "$n" > "$state"
if ! mkdir "$CONSOLE_GATE_ROOT"; then
  echo "artifact root already existed: $CONSOLE_GATE_ROOT" >&2
  exit 91
fi
printf 'n=%s root=%s destructive=%s shot=%s attempt=%s\\n' \\
  "$n" "$CONSOLE_GATE_ROOT" "$DESTRUCTIVE_OUT" "$CONSOLE_SHOT_ROOT" "\${GATE_CERTIFY_ATTEMPT:-}" >> "$record"
echo "fake-gate: FAIL on run $n"
if (( n < 2 )); then exit 1; fi
echo "fake-gate: PASS on run $n"
exit 0
`
  );

  const result = runCertify(
    [
      "--root", ws.root,
      "--label", "retry-case",
      "--attempts", "2",
      "--load-max", "10",
      "--lock", lock,
      "--min-mib", "0",
      "--artifacts", ws.artifacts,
      "--summary", summary,
      "--", "bash", fake, state, record,
    ],
    {
      env: {
        GATE_CERTIFY_LOAD1: "0.5",
        GATE_CERTIFY_CORES: "6",
        CONSOLE_GATE_ROOT: callerRoot,
        DESTRUCTIVE_OUT: join(ws.work, "caller-destructive"),
        CONSOLE_SHOT_ROOT: join(ws.work, "caller-shots"),
      },
    }
  );

  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /fake-gate: FAIL on run 1/);
  assert.match(result.stdout, /fake-gate: PASS on run 2/);
  assert.equal(readFileSync(state, "utf8").trim(), "2");

  const records = readFileSync(record, "utf8").trim().split("\n");
  assert.equal(records.length, 2, "the gate should have run exactly twice");
  const roots = records.map((line) => /(?:^| )root=(\S+)/.exec(line)[1]);
  assert.notEqual(roots[0], roots[1], "each attempt must get a fresh CONSOLE_GATE_ROOT");
  for (const root of roots) {
    assert.ok(root.startsWith(ws.artifacts), `artifact root escaped --artifacts: ${root}`);
    assert.ok(existsSync(root), `the gate should have created ${root}`);
    assert.notEqual(root, callerRoot, "the wrapper must override an inherited CONSOLE_GATE_ROOT");
  }
  assert.match(records[0], /attempt=1\b/);
  assert.match(records[1], /attempt=2\b/);
  assert.ok(
    records.every((line) => /destructive=\S+/.test(line) && /shot=\S+/.test(line)),
    "destructive/screenshot output env vars should be set"
  );
  assert.ok(!records.some((line) => line.includes("caller-destructive")));
  assert.ok(!records.some((line) => line.includes("caller-shots")));

  const text = readFileSync(summary, "utf8");
  const fields = summaryFields(text);
  const attempts = attemptLines(text);
  assert.equal(fields.attempts, "2");
  assert.equal(fields["attempts-run"], "2");
  assert.equal(fields.result, "PASS");
  assert.equal(fields.reason, "ok");
  assert.equal(fields.exit, "0");
  assert.equal(attempts.length, 2);
  assert.match(attempts[0], /attempt 1 exit=1 /);
  assert.match(attempts[1], /attempt 2 exit=0 /);
  assert.notEqual(attemptField(attempts[0], "console-gate-root"), attemptField(attempts[1], "console-gate-root"));
  for (const attempt of attempts) {
    const log = attemptField(attempt, "log");
    assert.ok(existsSync(log), `attempt log missing: ${log}`);
    assert.match(readFileSync(log, "utf8"), /^gate-certify: attempt=\d+\/\d+$/m);
  }
  assert.match(readFileSync(attemptField(attempts[0], "log"), "utf8"), /fake-gate: FAIL on run 1/);
  assert.match(readFileSync(attemptField(attempts[1], "log"), "utf8"), /fake-gate: PASS on run 2/);
  assert.ok(existsSync(join(fields.artifacts, "summary.txt")), "the run directory keeps its own summary");
});

test("all attempts failing returns the last failed attempt's exit code and stops at --attempts", (t) => {
  const lock = nextLock();
  t.after(() => rmSync(lockFileFor(lock), { force: true }));
  const ws = makeWorkspace(t, { withGit: false });
  const state = join(ws.work, "attempt-count");
  const summary = join(ws.work, "summary.txt");
  const fake = writeFake(
    t,
    ws.work,
    "always-fails.sh",
    `
state="$1"
n=0
if [[ -f $state ]]; then n=$(<"$state"); fi
n=$(( n + 1 ))
printf '%s\\n' "$n" > "$state"
if (( n == 1 )); then exit 7; fi
exit 9
`
  );

  const result = runCertify(
    [
      "--root", ws.root,
      "--attempts", "2",
      "--load-max", "10",
      "--lock", lock,
      "--min-mib", "0",
      "--artifacts", ws.artifacts,
      "--summary", summary,
      "--", "bash", fake, state,
    ],
    { env: { GATE_CERTIFY_LOAD1: "0.5", GATE_CERTIFY_CORES: "6" } }
  );

  assert.equal(result.status, 9, "the last failed attempt's exit code is the wrapper's exit code");
  assert.equal(readFileSync(state, "utf8").trim(), "2", "the wrapper must stop at --attempts 2");
  const text = readFileSync(summary, "utf8");
  const fields = summaryFields(text);
  const attempts = attemptLines(text);
  assert.equal(fields.result, "FAIL");
  assert.equal(fields.reason, "attempts-exhausted");
  assert.equal(fields.exit, "9");
  assert.equal(fields["attempts-run"], "2");
  assert.equal(attempts.length, 2);
  assert.match(attempts[0], /attempt 1 exit=7 /);
  assert.match(attempts[1], /attempt 2 exit=9 /);
  assert.match(result.stderr, /gate-certify: FAIL — .*exit=9 .*attempts=2\/2 /);
});

test("default --attempts is 1 and the command's exit code is returned unchanged", (t) => {
  const lock = nextLock();
  t.after(() => rmSync(lockFileFor(lock), { force: true }));
  const ws = makeWorkspace(t, { withGit: false });
  const state = join(ws.work, "attempt-count");
  const summary = join(ws.work, "summary.txt");
  const fake = writeFake(
    t,
    ws.work,
    "exit-42.sh",
    'printf x >> "$1"; exit 42'
  );

  const result = runCertify(
    [
      "--root", ws.root,
      "--load-max", "10",
      "--lock", lock,
      "--min-mib", "0",
      "--artifacts", ws.artifacts,
      "--summary", summary,
      "--", "bash", fake, state,
    ],
    { env: { GATE_CERTIFY_LOAD1: "0.5", GATE_CERTIFY_CORES: "6" } }
  );

  assert.equal(result.status, 42);
  assert.equal(readFileSync(state, "utf8"), "x", "with the default --attempts 1 the command runs once");
  const fields = summaryFields(readFileSync(summary, "utf8"));
  assert.equal(fields.attempts, "1");
  assert.equal(fields["attempts-run"], "1");
  assert.equal(fields.result, "FAIL");
  assert.equal(fields.exit, "42");
  assert.equal(attemptLines(readFileSync(summary, "utf8")).length, 1);
});

test("a command exit 3 is a SKIP and is not retried", (t) => {
  const lock = nextLock();
  t.after(() => rmSync(lockFileFor(lock), { force: true }));
  const ws = makeWorkspace(t, { withGit: false });
  const state = join(ws.work, "attempt-count");
  const summary = join(ws.work, "summary.txt");
  const fake = writeFake(t, ws.work, "exit-3.sh", 'printf x >> "$1"; echo "gate says skip"; exit 3');

  const result = runCertify(
    [
      "--root", ws.root,
      "--attempts", "3",
      "--load-max", "10",
      "--lock", lock,
      "--min-mib", "0",
      "--artifacts", ws.artifacts,
      "--summary", summary,
      "--", "bash", fake, state,
    ],
    { env: { GATE_CERTIFY_LOAD1: "0.5", GATE_CERTIFY_CORES: "6" } }
  );

  assert.equal(result.status, 3);
  assert.equal(readFileSync(state, "utf8"), "x", "exit 3 must not be retried");
  const text = readFileSync(summary, "utf8");
  const fields = summaryFields(text);
  assert.equal(fields.attempts, "3");
  assert.equal(fields["attempts-run"], "1");
  assert.equal(fields.result, "SKIP");
  assert.equal(fields.reason, "command-exit-3");
  assert.equal(fields.exit, "3");
  const attempts = attemptLines(text);
  assert.equal(attempts.length, 1);
  assert.match(attempts[0], /attempt 1 exit=3 /);
  assert.match(result.stderr, /gate-certify: SKIP — command exited 3 on attempt 1\/3; not retried /);
});

// ---------------------------------------------------------------------------------------------
// Evidence summary
// ---------------------------------------------------------------------------------------------

test("summary records root, HEAD, dist sha256, load, cores, times and the attempt table", (t) => {
  const lock = nextLock();
  t.after(() => rmSync(lockFileFor(lock), { force: true }));
  const ws = makeWorkspace(t);
  const summary = join(ws.work, "evidence.summary.txt");
  const rootEntriesBefore = readdirSync(ws.root).sort();
  const callerCwd = REPO_ROOT;

  const result = runCertify(
    [
      "--root", ws.root,
      "--label", "evidence",
      "--load-max", "10",
      "--lock", lock,
      "--min-mib", "0",
      "--artifacts", ws.artifacts,
      "--summary", summary,
      "--", "bash", "-c", "echo command-output; pwd",
    ],
    { cwd: callerCwd, env: { GATE_CERTIFY_LOAD1: "1.25", GATE_CERTIFY_CORES: "6" } }
  );

  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /command-output/);
  assert.ok(
    result.stdout.split("\n").includes(ws.root),
    "the command must run with --root as its working directory, not the wrapper's cwd"
  );
  assert.deepEqual(readdirSync(ws.root).sort(), rootEntriesBefore, "the tested root must not be modified");

  const text = readFileSync(summary, "utf8");
  const fields = summaryFields(text);
  assert.equal(fields.label, "evidence");
  assert.equal(fields.root, ws.root);
  assert.equal(fields.head, ws.head);
  assert.equal(fields["html-sha256"], ws.htmlSha);
  assert.equal(fields.load1, "1.25");
  assert.equal(fields["load1-source"], "env");
  assert.equal(fields["load1-at-start"], "1.25");
  assert.equal(fields["load1-at-start-source"], "env");
  assert.equal(fields.cores, "6");
  assert.equal(fields["cores-source"], "env");
  assert.match(fields["mem-available-mib"], /^(unavailable|[0-9]+)$/);
  assert.equal(fields["load-max"], "10");
  assert.equal(fields["load-max-source"], "cli");
  assert.equal(fields.attempts, "1");
  assert.equal(fields.lock, lock);
  assert.equal(fields["min-mib"], "0");
  assert.equal(fields["guard-timeout"], "600s");
  assert.equal(fields.guard, join(REPO_ROOT, "scripts/gate-resource-guard.sh"));
  assert.match(fields.started, /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$/);
  assert.match(fields.ended, /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$/);
  assert.match(fields.duration, /^\d+s$/);
  assert.ok(fields.artifacts.startsWith(ws.artifacts), fields.artifacts);
  assert.equal(fields["attempts-run"], "1");
  assert.equal(fields.reason, "ok");
  assert.equal(fields.result, "PASS");
  assert.equal(fields.exit, "0");

  const attempts = attemptLines(text);
  assert.equal(attempts.length, 1);
  const attempt = attempts[0];
  assert.match(attempt, /attempt 1 exit=0 wait=\d+s run=\d+s duration=\d+s load1-at-start=1\.25 /);
  assert.equal(attemptField(attempt, "load1-at-start-source"), "env");
  const gateRoot = attemptField(attempt, "console-gate-root");
  const log = attemptField(attempt, "log");
  assert.ok(gateRoot.startsWith(join(fields.artifacts, "attempt-1")), gateRoot);
  assert.equal(existsSync(gateRoot), false, "a non-browser command never creates CONSOLE_GATE_ROOT");
  assert.ok(existsSync(log), `attempt log missing: ${log}`);
  const logText = readFileSync(log, "utf8");
  assert.match(logText, /command-output/);
  assert.match(logText, /^gate-certify: head=/m);
  assert.match(logText, /^gate-certify: html-sha256=/m);
  assert.match(logText, /^gate-certify: attempt=1\/1$/m);
  assert.match(logText, /^gate-certify: attempt 1 exit=0 /m);
  assert.ok(existsSync(join(fields.artifacts, "summary.txt")));
  assert.match(result.stderr, /gate-certify: PASS — label=evidence root=.* exit=0 attempts=1\/1 duration=\d+s load1-at-start=1\.25 load1=1\.25 cores=6 log=/);
});

test("--root defaults to the cwd and --label to the root basename", (t) => {
  const lock = nextLock();
  t.after(() => rmSync(lockFileFor(lock), { force: true }));
  const ws = makeWorkspace(t, { withGit: false });
  const summary = join(ws.work, "defaults.summary");

  const result = runCertify(
    ["--load-max", "10", "--lock", lock, "--min-mib", "0", "--artifacts", ws.artifacts, "--summary", summary, "--", "bash", "-c", "pwd"],
    { cwd: ws.root, env: { GATE_CERTIFY_LOAD1: "0.5", GATE_CERTIFY_CORES: "6" } }
  );

  assert.equal(result.status, 0, result.stderr);
  assert.ok(result.stdout.split("\n").includes(ws.root));
  const fields = summaryFields(readFileSync(summary, "utf8"));
  assert.equal(fields.root, ws.root);
  assert.equal(fields.label, basename(ws.root));
  assert.equal(fields.head, "unavailable");
  assert.equal(fields["html-sha256"], ws.htmlSha);
});

// ---------------------------------------------------------------------------------------------
// Safety / usage
// ---------------------------------------------------------------------------------------------

test("refuses --summary and --artifacts paths inside the tested root", (t) => {
  const ws = makeWorkspace(t, { withGit: false });
  const marker = join(ws.work, "command-ran");
  const fake = writeFake(t, ws.work, "mark.sh", 'touch "$1"');

  const summaryResult = runCertify(
    [
      "--root", ws.root,
      "--lock", nextLock(),
      "--min-mib", "0",
      "--summary", join(ws.root, "summary.txt"),
      "--", "bash", fake, marker,
    ],
    { env: { GATE_CERTIFY_LOAD1: "0.5" } }
  );
  assert.equal(summaryResult.status, 2);
  assert.match(summaryResult.stderr, /refusing to write --summary inside the tested root/);
  assert.equal(existsSync(join(ws.root, "summary.txt")), false);
  assert.equal(existsSync(marker), false);

  const artifactsResult = runCertify(
    [
      "--root", ws.root,
      "--lock", nextLock(),
      "--min-mib", "0",
      "--artifacts", join(ws.root, "artifacts"),
      "--", "bash", fake, marker,
    ],
    { env: { GATE_CERTIFY_LOAD1: "0.5" } }
  );
  assert.equal(artifactsResult.status, 2);
  assert.match(artifactsResult.stderr, /refusing to write artifacts inside the tested root/);
  assert.equal(existsSync(join(ws.root, "artifacts")), false);
  assert.equal(existsSync(marker), false);
});

test("usage errors exit 2 before running the command", (t) => {
  const ws = makeWorkspace(t, { withGit: false });
  const marker = join(ws.work, "command-ran");
  const fake = writeFake(t, ws.work, "mark.sh", 'touch "$1"');

  const noCommand = runCertify(["--root", ws.root, "--", ]);
  assert.equal(noCommand.status, 2);
  assert.match(noCommand.stderr, /no command given after '--'/);

  const badAttempts = runCertify(
    ["--root", ws.root, "--attempts", "0", "--lock", nextLock(), "--min-mib", "0", "--", "bash", fake, marker],
    { env: { GATE_CERTIFY_LOAD1: "0.5" } }
  );
  assert.equal(badAttempts.status, 2);
  assert.match(badAttempts.stderr, /--attempts must be a positive integer/);

  const badLoadMax = runCertify(
    ["--root", ws.root, "--load-max", "heavy", "--lock", nextLock(), "--min-mib", "0", "--", "bash", fake, marker],
    { env: { GATE_CERTIFY_LOAD1: "0.5" } }
  );
  assert.equal(badLoadMax.status, 2);
  assert.match(badLoadMax.stderr, /load max must be a non-negative number/);

  assert.equal(existsSync(marker), false);
});

test("an empty --load-max or CONSOLE_GATE_LOAD_MAX is refused instead of disabling the guard", (t) => {
  const ws = makeWorkspace(t, { withGit: false });
  const marker = join(ws.work, "command-ran");
  const fake = writeFake(t, ws.work, "mark.sh", 'touch "$1"');
  const args = (extra = []) => [
    "--root", ws.root,
    ...extra,
    "--lock", nextLock(),
    "--min-mib", "0",
    "--", "bash", fake, marker,
  ];

  // `--load-max=` and `--load-max ""` are the same explicit empty value; a script doing
  // `--load-max "$MAX"` with $MAX unset must be refused, not silently run unguarded.
  for (const extra of [["--load-max="], ["--load-max", ""]]) {
    const result = runCertify(args(extra), { env: { GATE_CERTIFY_LOAD1: "0.5" } });
    assert.equal(result.status, 2, `empty ${JSON.stringify(extra)} must be a usage error: ${result.stderr}`);
    assert.match(result.stderr, /--load-max must not be empty/);
  }

  const emptyEnv = runCertify(args(), { env: { CONSOLE_GATE_LOAD_MAX: "", GATE_CERTIFY_LOAD1: "0.5" } });
  assert.equal(emptyEnv.status, 2, `empty CONSOLE_GATE_LOAD_MAX must be refused: ${emptyEnv.stderr}`);
  assert.match(emptyEnv.stderr, /CONSOLE_GATE_LOAD_MAX must not be empty/);

  assert.equal(existsSync(marker), false, "no configuration refusal may run the command");
});

// ---------------------------------------------------------------------------------------------
// Serialisation / wait accounting (real guard + flock)
// ---------------------------------------------------------------------------------------------

test("two concurrent invocations on one --lock run one at a time", async (t) => {
  const lock = nextLock();
  t.after(() => rmSync(lockFileFor(lock), { force: true }));
  const ws = makeWorkspace(t, { withGit: false });
  const events = join(ws.work, "events");
  const fake = writeFake(
    t,
    ws.work,
    "slow-gate.sh",
    `
events="$1"
printf 'start %s\\n' "$$" >> "$events"
sleep 0.5
printf 'end %s\\n' "$$" >> "$events"
`
  );

  const invoke = (label) =>
    runCertifyAsync(
      [
        "--root", ws.root,
        "--label", label,
        "--load-max", "10",
        "--lock", lock,
        "--min-mib", "0",
        "--artifacts", join(ws.artifacts, label),
        "--summary", join(ws.work, `${label}.summary`),
        "--", "bash", fake, events,
      ],
      { env: { GATE_CERTIFY_LOAD1: "0.5", GATE_CERTIFY_CORES: "6" } }
    );

  const [first, second] = await Promise.all([invoke("one"), invoke("two")]);
  assert.equal(first.status, 0, first.stderr);
  assert.equal(second.status, 0, second.stderr);

  const lines = readFileSync(events, "utf8").trim().split("\n");
  assert.equal(lines.length, 4);
  const [firstStart, firstEnd, secondStart, secondEnd] = lines;
  const firstPid = firstStart.split(" ")[1];
  const secondPid = secondStart.split(" ")[1];
  assert.deepEqual(lines, [
    `start ${firstPid}`,
    `end ${firstPid}`,
    `start ${secondPid}`,
    `end ${secondPid}`,
  ], "the two commands must not overlap on the same lock");
  assert.notEqual(firstPid, secondPid);
});

test("summary records the wait for a held lock separately from command run time", async (t) => {
  const lock = nextLock();
  const lockFile = lockFileFor(lock);
  t.after(() => rmSync(lockFile, { force: true }));
  const ws = makeWorkspace(t, { withGit: false });
  const marker = join(ws.work, "lock-held");
  const summary = join(ws.work, "wait.summary");

  // Hold the guard's lock file the way gate-resource-guard.sh does (flock on an fd), and write the
  // marker only after the lock is actually held so the wrapper cannot race the holder.
  const holder = spawn(
    "bash",
    ["-c", 'exec 9>"$1"; flock -x 9; : > "$2"; sleep 1.6', "_", lockFile, marker],
    { stdio: "ignore" }
  );
  const holderDone = new Promise((resolve) => holder.on("close", resolve));
  try {
    const ready = spawnSync(
      "bash",
      ["-c", 'for _ in $(seq 1 200); do [[ -f "$1" ]] && exit 0; sleep 0.02; done; exit 1', "_", marker],
      { encoding: "utf8" }
    );
    assert.equal(ready.status, 0, "the lock holder did not acquire the lock in time");

    const result = runCertify(
      [
        "--root", ws.root,
        "--label", "wait-case",
        "--load-max", "10",
        "--lock", lock,
        "--min-mib", "0",
        "--artifacts", ws.artifacts,
        "--summary", summary,
        "--", "bash", "-c", "echo waited-and-ran",
      ],
      { env: { GATE_CERTIFY_LOAD1: "0.5", GATE_CERTIFY_CORES: "6" } }
    );
    assert.equal(result.status, 0, result.stderr);
    assert.match(result.stdout, /waited-and-ran/);

    const text = readFileSync(summary, "utf8");
    const attempts = attemptLines(text);
    assert.equal(attempts.length, 1);
    const waitSeconds = Number(attemptField(attempts[0], "wait").replace(/s$/, ""));
    assert.ok(
      waitSeconds >= 1,
      `expected the wrapper to record a lock wait of at least 1s, got ${attemptField(attempts[0], "wait")}: ${attempts[0]}`
    );
    assert.match(attempts[0], /attempt 1 exit=0 wait=\d+s run=\d+s duration=\d+s /);
  } finally {
    await holderDone;
  }
});

// ---------------------------------------------------------------------------------------------
// The load guard at the actual start and per attempt (review I1)
// ---------------------------------------------------------------------------------------------

test("the load guard is evaluated at the actual start after the lock wait, not only before queuing", async (t) => {
  const lock = nextLock();
  const lockFile = lockFileFor(lock);
  t.after(() => rmSync(lockFile, { force: true }));
  const ws = makeWorkspace(t, { withGit: false });
  // GATE_CERTIFY_LOAD1_FILE is read afresh on every reading, so the same run can queue on a quiet
  // 0.5 host and reach the lock's other side on a busy 9.
  const loadFile = join(ws.work, "load1");
  writeFileSync(loadFile, "0.5\n");
  const marker = join(ws.work, "command-ran");
  const fake = writeFake(t, ws.work, "mark.sh", 'touch "$1"');
  const summary = join(ws.work, "lock-skip.summary");
  const ready = join(ws.work, "lock-ready");
  const release = join(ws.work, "lock-release");

  // Hold the guard's lock the way gate-resource-guard.sh does, and write the marker only after the
  // flock is held so the wrapper cannot race the holder. The holder lets go only when told.
  const holder = spawn(
    "bash",
    [
      "-c",
      'exec 9>"$1"; flock -x 9; : > "$2"; for _ in $(seq 1 600); do [[ -f "$3" ]] && exit 0; sleep 0.02; done; exit 1',
      "_",
      lockFile,
      ready,
      release,
    ],
    { stdio: "ignore" }
  );
  const holderDone = new Promise((resolve) => holder.on("close", resolve));
  try {
    const readyResult = spawnSync(
      "bash",
      ["-c", 'for _ in $(seq 1 200); do [[ -f "$1" ]] && exit 0; sleep 0.02; done; exit 1', "_", ready],
      { encoding: "utf8" }
    );
    assert.equal(readyResult.status, 0, "the lock holder did not acquire the lock in time");

    const pending = runCertifyAsync(
      [
        "--root", ws.root,
        "--label", "lock-skip",
        "--load-max", "6",
        "--lock", lock,
        "--min-mib", "0",
        "--artifacts", ws.artifacts,
        "--summary", summary,
        "--", "bash", fake, marker,
      ],
      { env: { GATE_CERTIFY_LOAD1_FILE: loadFile, GATE_CERTIFY_CORES: "6" } }
    );
    // The wrapper passed its wrapper-start check and wrote attempt 1's log header before entering
    // the guard; from then on it is queued on the held lock. Only now does the host become busy,
    // and only then is the lock released.
    const queued = spawnSync(
      "bash",
      ["-c", 'for _ in $(seq 1 500); do ls "$1"/*/attempt-1/attempt.log >/dev/null 2>&1 && exit 0; sleep 0.02; done; exit 1', "_", ws.artifacts],
      { encoding: "utf8" }
    );
    assert.equal(queued.status, 0, "the wrapper never queued on the held lock");
    writeFileSync(loadFile, "9\n");
    writeFileSync(release, "go\n");

    const result = await pending;
    assert.equal(result.status, 3, result.stderr);
    assert.ok(
      result.stderr.split("\n").includes("gate-certify: SKIP — host load 9 on 6 cores exceeds 6"),
      `missing exact at-start SKIP line:\n${result.stderr}`
    );
    // The guard pipeline's output is tee'd to the wrapper's stdout (the attempt log); the shim's
    // refusal is the reason line there, and the wrapper's own SKIP line ends stderr.
    assert.ok(
      result.stdout.split("\n").includes("gate-certify: load at start 9 exceeds load-max=6 — not starting the command"),
      `the start shim's refusal should be logged:\n${result.stdout}\n${result.stderr}`
    );
    assert.equal(existsSync(marker), false, "the command must not run when the start load exceeds the limit");

    const text = readFileSync(summary, "utf8");
    const fields = summaryFields(text);
    assert.equal(fields.load1, "0.5", "the summary still records the wrapper-start (pre-lock) reading");
    assert.equal(fields["load1-source"], "file");
    assert.equal(fields["load1-at-start"], "9", "the certification reading is the load at actual start");
    assert.equal(fields["load1-at-start-source"], "file");
    assert.equal(fields["attempts-run"], "0", "the refused attempt never ran the command");
    assert.equal(fields.reason, "load-guard");
    assert.equal(fields.result, "SKIP");
    assert.equal(fields.exit, "3");
    assert.equal(attemptLines(text).length, 0);
    const skipped = skippedLines(text);
    assert.equal(skipped.length, 1);
    assert.match(skipped[0], /attempt 1 skipped=load-guard load1-at-start=9 load1-at-start-source=file /);
    assert.ok(existsSync(fields.artifacts), "the queued run's directory exists because it entered the guard");
  } finally {
    // Never leave the holder waiting if an assertion above failed.
    writeFileSync(release, "go\n");
    await holderDone;
  }
});

test("a retry is not started when the load rose above the limit after the previous attempt", (t) => {
  const lock = nextLock();
  t.after(() => rmSync(lockFileFor(lock), { force: true }));
  const ws = makeWorkspace(t, { withGit: false });
  const loadFile = join(ws.work, "load1");
  writeFileSync(loadFile, "0.5\n");
  const state = join(ws.work, "attempt-count");
  const summary = join(ws.work, "retry-skip.summary");
  const fake = writeFake(
    t,
    ws.work,
    "busy-retry.sh",
    `
state="$1"; load_file="$2"
printf x >> "$state"
# The host becomes busy while attempt 1 fails: the retry must not start.
printf '9\\n' > "$load_file"
exit 7
`
  );

  const result = runCertify(
    [
      "--root", ws.root,
      "--label", "retry-skip",
      "--attempts", "2",
      "--load-max", "6",
      "--lock", lock,
      "--min-mib", "0",
      "--artifacts", ws.artifacts,
      "--summary", summary,
      "--", "bash", fake, state, loadFile,
    ],
    { env: { GATE_CERTIFY_LOAD1_FILE: loadFile, GATE_CERTIFY_CORES: "6" } }
  );

  assert.equal(result.status, 3, result.stderr);
  assert.equal(readFileSync(state, "utf8"), "x", "only attempt 1 may run; the retry must not start");
  assert.ok(
    result.stderr.split("\n").includes("gate-certify: SKIP — host load 9 on 6 cores exceeds 6"),
    `missing exact SKIP line:\n${result.stderr}`
  );
  assert.match(result.stderr, /attempt 2\/2 not started — load1=9 exceeds load-max=6/);

  const text = readFileSync(summary, "utf8");
  const fields = summaryFields(text);
  assert.equal(fields.load1, "0.5");
  assert.equal(fields["load1-at-start"], "9", "the refused retry's reading is the summary's at-start value");
  assert.equal(fields["load1-at-start-source"], "file");
  assert.equal(fields["attempts-run"], "1", "only the attempt whose command ran is counted");
  assert.equal(fields.reason, "load-guard");
  assert.equal(fields.result, "SKIP");
  assert.equal(fields.exit, "3");
  const attempts = attemptLines(text);
  assert.equal(attempts.length, 1);
  assert.match(attempts[0], /attempt 1 exit=7 wait=\d+s run=\d+s duration=\d+s load1-at-start=0\.5 load1-at-start-source=file /);
  const skipped = skippedLines(text);
  assert.equal(skipped.length, 1);
  assert.match(skipped[0], /attempt 2 skipped=load-guard load1-at-start=9 load1-at-start-source=file/);
});
