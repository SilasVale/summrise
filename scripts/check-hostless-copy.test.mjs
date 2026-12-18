// Regressions for the hostless copy ban-list gate. Each case builds a small private copy of the
// current-copy surfaces (never modifies the real tree) and proves one rule, the allowed technical
// host wording, the historical/design allowlist, the page-source opt-in or the CLI; the final
// tests run the gate on the repository itself.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, unlinkSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { tmpdir } from "node:os";
import test from "node:test";
import { fileURLToPath } from "node:url";
import {
  BAN_RULES,
  HISTORICAL_ALLOWLIST,
  LANG_ZH_DIR,
  LANG_ZH_PATTERN,
  SCAN_FILES,
  checkHostlessCopy,
  checkText,
  isAllowlistedHistorical,
  resolveScanFiles
} from "./check-hostless-copy.mjs";

const repoRoot = fileURLToPath(new URL("../", import.meta.url));
const script = fileURLToPath(new URL("./check-hostless-copy.mjs", import.meta.url));

/** Copy the real current-copy surfaces into a temp root, preserving relative paths. */
function copyCurrentCopy(root) {
  for (const rel of SCAN_FILES) {
    const target = join(root, rel);
    mkdirSync(dirname(target), { recursive: true });
    copyFileSync(join(repoRoot, rel), target);
  }
  const assets = join(repoRoot, LANG_ZH_DIR);
  const lang = readdirSync(assets).find((name) => LANG_ZH_PATTERN.test(name));
  assert.ok(lang, "the repository has a lang-zh dictionary");
  const target = join(root, LANG_ZH_DIR, lang);
  mkdirSync(dirname(target), { recursive: true });
  copyFileSync(join(assets, lang), target);
}

function withFixture(run) {
  const root = mkdtempSync(join(tmpdir(), "hostless-copy-"));
  try {
    copyCurrentCopy(root);
    run(root);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

function runCli(root, ...args) {
  return spawnSync(process.execPath, [script, "--root", root, ...args], {
    cwd: repoRoot,
    encoding: "utf8"
  });
}

function append(root, rel, text) {
  const target = join(root, rel);
  writeFileSync(target, `${text}\n`, { flag: "a" });
}

/* ---------- the real tree ---------- */

test("the repository passes the gate and scans the current-copy surfaces", () => {
  const result = checkHostlessCopy();
  assert.deepEqual(result.failures, []);
  assert.equal(result.strictAllowlist, true);
  assert.equal(result.filesScanned.length, SCAN_FILES.length + 1, "docs + landing page/card + lang-zh");
  assert.ok(result.filesScanned.includes("docs/PRODUCT.md"));
  assert.ok(result.filesScanned.includes("README.md"));
  assert.ok(result.filesScanned.includes("docs/QUICKSTART.md"));
  assert.ok(result.filesScanned.includes("docs/CONNECT-MCP.md"));
  assert.ok(result.filesScanned.includes("docs/ARCHITECTURE.md"));
  assert.ok(result.filesScanned.includes("landing/public/index.html"));
  assert.ok(result.filesScanned.includes("landing/og.html"));
  assert.ok(result.filesScanned.some((file) => LANG_ZH_PATTERN.test(file.split("/").pop())));
  assert.ok(
    result.filesScanned.every((file) => !file.startsWith("docs/design/") && file !== "docs/RELEASE.md"),
    "historical records/design docs are not scanned"
  );

  const run = runCli(repoRoot);
  assert.equal(run.status, 0, run.stdout + run.stderr);
  assert.match(
    run.stdout,
    new RegExp(`hostless-copy: ok — ${result.filesScanned.length} current-copy files scanned, ${BAN_RULES.length} ban rules, 0 violations`)
  );
});

/* ---------- banned host-shaped phrases ---------- */

const BANNED = [
  ["host_peer_id on the join payload", "The join sends {host_peer_id, code}.", "host-peer-id"],
  ["host peer id as the address", "Type the host's 64-hex peer id.", "host-peer-id"],
  ["group host as authority", "The group host owns the registry.", "group-host"],
  ["capitalised Group host", "Group host is unreachable.", "group-host"],
  ["host of the group", "The machine is the host of the group.", "group-host"],
  ["group address", "Enter the group address and a one-time code.", "host-address"],
  ["host address", "The join takes a host address.", "host-address"],
  ["host_unreachable error", "The gateway answers 503 host_unreachable.", "host-unreachable"],
  ["Host unreachable state", "State: Host unreachable.", "host-unreachable"],
  ["host-down leg", "The host-down fixture leg.", "host-unreachable"],
  ["group_host_required refusal", "Create a group answers 409 group_host_required.", "host-unreachable"],
  ["all group machines scope", "Mint a token for all group machines.", "all-machines-scope"],
  ["MCP (all machines) label", "The MCP (all machines) row.", "all-machines-scope"],
  ["MCP · all machines label", "MCP · all machines", "all-machines-scope"],
  ["any machine in the group", "/mcp/all reaches any machine in the group.", "all-machines-scope"],
  ["every machine in your group", "/mcp/all reaches every machine in your group.", "all-machines-scope"],
  ["all-machines wildcard scope", "The all-machines scope is here to stay.", "all-machines-wildcard"],
  ["device-kind token", "Use a device-kind token for the group.", "device-token"],
  ["device token for local /mcp", "the local /mcp uses the device token", "device-token"],
  ["/mcp/:device route", "The host serves /mcp/:device for grants.", "host-private-mcp-route"],
  ["/mcp/<device-id> route", "The hub entry's /mcp/<device-id> route.", "host-private-mcp-route"],
  ["host-minted per-call grant", "The host mints a host-minted per-call grant.", "host-authority"],
  ["the host aggregate", "The host aggregate resolves the target.", "host-authority"],
  ["the host router", "The host router forwards the call.", "host-authority"],
  ["the host is unreachable", "The host is unreachable; retry later.", "host-authority"],
  ["the host's panel", "The host's group panel shows the address.", "host-authority"],
  ["via the host", "The request goes via the host.", "host-authority"],
  ["host-private listener", "The host-private listener stays loopback-only.", "host-authority"],
  ["a private group you host", "A private group you host yourself.", "you-host-the-group"],
  ["host the group", "One machine will host the group.", "you-host-the-group"],
  ["self-hosted group", "A private self-hosted group.", "self-hosted-group"],
  ["Admin pairing label", "Admin pairing is a one-time code.", "admin-pairing"],
  ["zh host wording", "主机地址", "zh-host-authority"],
  ["zh self-hosted wording", "自托管私有分组", "zh-self-hosted"],
  ["zh all-machines wording", "MCP · 全部机器", "zh-all-machines"],
  ["zh device-token wording", "设备令牌", "zh-device-token"],
  ["zh admin-pairing wording", "管理员配对", "zh-admin-pairing"]
];

test("each retired host-shaped phrase fails with its rule", () => {
  for (const [label, text, rule] of BANNED) {
    const failures = checkText(text);
    assert.ok(
      failures.some((failure) => failure.rule === rule),
      `${label}: expected rule ${rule}, got ${failures.map((failure) => failure.rule).join(", ") || "none"}`
    );
  }
});

test("a banned phrase appended to a current-copy doc fails the CLI and names file and line", () => {
  withFixture((root) => {
    append(root, "docs/PRODUCT.md", "The group host owns the group.");
    const result = checkHostlessCopy({ root });
    const failure = result.failures.find((entry) => entry.file === "docs/PRODUCT.md" && entry.rule === "group-host");
    assert.ok(failure, JSON.stringify(result.failures));
    assert.ok(failure.line > 0);
    assert.match(failure.excerpt, /group host owns/);

    const run = runCli(root);
    assert.equal(run.status, 1, run.stdout + run.stderr);
    assert.match(run.stderr, /FAIL docs\/PRODUCT\.md:\d+ \[group-host\]/);
  });
});

/* ---------- allowed technical / historical / negated wording ---------- */

const ALLOWED = [
  "`host.facts` and `host.restart` stay tool names on the device.",
  "The Electron host loads the local page in one window; the host window is unchanged.",
  "Use host:port addresses, the hosts file and monitor.add's host argument.",
  "Not a hosted console or hosted sandbox; no public origin is required.",
  "A group is private and stays on your own machines; no machine is the host.",
  "There is no host service, port or address, and no host listener exists.",
  "The 2.2.0 host role and its host-private listener are retained only for rollback.",
  "The retired 2.2.0 host-minted per-call grant and host aggregate are gone.",
  "2.2.0's host-private /mcp/all listener is deferred.",
  "Legacy all-machines scopes become explicit device lists.",
  "Device tokens are retired; re-mint as fleet tokens.",
  "The 2.2.0 canary keeps the earlier host-based group.",
  "The host role (2.2.0) is retained for rollback.",
  "mcp.json · /mcp this machine · /mcp/all for group machines",
  "The group is a private group of your own machines.",
  "host.facts is an exempt read; host.restart is a destructive host tool.",
  "The capability named host exposes host facts; it is not group authority."
];

test("technical host wording, explicit negations and historical 2.2.0 lines pass", () => {
  for (const line of ALLOWED) {
    assert.deepEqual(checkText(line), [], `should pass: ${line}`);
  }
});

test("a negation or historical qualifier does not excuse an unrelated banned phrase on the same line", () => {
  // A line that names 2.2.0 may keep the historical host role, but a retired surface that is not
  // marked historical (e.g. a current claim that the group host owns the registry) is not excused
  // by a bare "no" elsewhere on the line for the strict rules.
  const failures = checkText("2.2.0 is old; the group host owns the registry.");
  assert.ok(failures.some((failure) => failure.rule === "group-host"));
  const failures2 = checkText("The host_peer_id stays as the join address in 2.2.0.");
  assert.ok(failures2.some((failure) => failure.rule === "host-peer-id"));
});

/* ---------- historical allowlist ---------- */

test("historical paths are allowlisted explicitly, and only the listed paths", () => {
  for (const rel of [
    "docs/design/2026-12-18-hostless-group-architecture.md",
    "docs/design/2026-12-17-local-first-status.md",
    "docs/RELEASE.md",
    "docs/OPERATIONS.md",
    "docs/README.md",
    "landing/README.md"
  ]) {
    assert.equal(isAllowlistedHistorical(rel), true, `${rel} is allowlisted`);
  }
  for (const rel of [
    "docs/PRODUCT.md",
    "README.md",
    "docs/QUICKSTART.md",
    "docs/CONNECT-MCP.md",
    "docs/ARCHITECTURE.md",
    "landing/public/index.html",
    "landing/public/assets/lang-zh.6f1cc4f399.js",
    "docs/design.md"
  ]) {
    assert.equal(isAllowlistedHistorical(rel), false, `${rel} is current copy`);
  }
  assert.equal(HISTORICAL_ALLOWLIST.length, 5);
  assert.ok(HISTORICAL_ALLOWLIST.every((entry) => entry.reason && entry.reason.length > 20));
});

test("banned phrases in historical records/design docs do not fail the current-copy gate", () => {
  withFixture((root) => {
    mkdirSync(join(root, "docs", "design"), { recursive: true });
    writeFileSync(join(root, "docs", "design", "2026-12-17-local-first-status.md"), "The group host listens on loopback; host_peer_id is the address.\n");
    writeFileSync(join(root, "docs", "RELEASE.md"), "2.2.0: the group host is vm2; the host answers host_unreachable.\n");
    writeFileSync(join(root, "landing", "README.md"), "The previous preview showed host · your private network and every machine in the group.\n");
    const result = checkHostlessCopy({ root });
    assert.deepEqual(result.failures, []);
    // The same phrases in a scanned current-copy file still fail.
    append(root, "docs/ARCHITECTURE.md", "The group host listens on loopback.");
    const failed = checkHostlessCopy({ root });
    assert.ok(failed.failures.some((failure) => failure.file === "docs/ARCHITECTURE.md" && failure.rule === "group-host"));
  });
});

/* ---------- page-source opt-in ---------- */

test("page source is scanned only with --include-page, and can be scanned once the page lanes land", () => {
  withFixture((root) => {
    const pageFile = "device/console-page/web/src/localApi.ts";
    mkdirSync(dirname(join(root, pageFile)), { recursive: true });
    writeFileSync(join(root, pageFile), 'export const HOST_REASON = "the group host is not answering";\n');

    const defaultScan = checkHostlessCopy({ root });
    assert.deepEqual(defaultScan.failures, [], "page source is not scanned by default");
    assert.ok(!defaultScan.filesScanned.includes(pageFile));

    const pageScan = checkHostlessCopy({ root, includePage: true });
    assert.ok(pageScan.filesScanned.includes(pageFile));
    assert.ok(pageScan.failures.some((failure) => failure.file === pageFile && failure.rule === "group-host"));

    const run = runCli(root, "--include-page");
    assert.equal(run.status, 1, run.stdout + run.stderr);
    assert.match(run.stderr, /FAIL device\/console-page\/web\/src\/localApi\.ts:1 \[group-host\]/);
  });
});

/* ---------- fixture hygiene ---------- */

test("a missing current-copy surface fails the gate", () => {
  withFixture((root) => {
    unlinkSync(join(root, "landing", "og.html"));
    const result = checkHostlessCopy({ root });
    assert.ok(result.failures.some((failure) => failure.rule === "missing-copy-surface" && failure.file === "landing/og.html"));
    assert.equal(runCli(root).status, 1);
  });
});

test("a fixture root is not held to the repository allowlist; a stale entry fails under strict mode", () => {
  withFixture((root) => {
    const stale = [{ path: "docs/does-not-exist.md", reason: "test stale allowlist entry" }];
    const nonStrict = checkHostlessCopy({ root, allowlist: stale });
    assert.deepEqual(nonStrict.failures, [], "fixture roots report stale entries without failing");
    assert.deepEqual(nonStrict.staleAllowlist, ["docs/does-not-exist.md"]);

    const strict = checkHostlessCopy({ root, strictAllowlist: true, allowlist: stale });
    assert.ok(strict.failures.some((failure) => failure.rule === "stale-allowlist"));
  });
});

test("the clean fixture passes the CLI and --help prints usage", () => {
  withFixture((root) => {
    const run = runCli(root);
    assert.equal(run.status, 0, run.stdout + run.stderr);
    assert.match(run.stdout, /hostless-copy: ok — 8 current-copy files scanned/);
  });
  const help = spawnSync(process.execPath, [script, "--help"], { encoding: "utf8" });
  assert.equal(help.status, 0);
  assert.match(help.stdout, /usage: node scripts\/check-hostless-copy\.mjs/);
});

test("resolveScanFiles finds the one lang-zh dictionary and reports a missing one", () => {
  withFixture((root) => {
    const { files, missing } = resolveScanFiles(root);
    assert.deepEqual(missing, []);
    assert.equal(files.length, SCAN_FILES.length + 1);
    assert.ok(files.some((file) => file.startsWith(LANG_ZH_DIR) && LANG_ZH_PATTERN.test(file.split("/").pop())));
    for (const rel of SCAN_FILES) assert.ok(existsSync(join(root, rel)), `${rel} exists in fixture`);
  });
});
