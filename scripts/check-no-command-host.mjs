#!/usr/bin/env node
// THE NO-COMMAND-HOST GATE (v2.2.16).
//
// The installed product must not depend on Windows-provided command hosts or utilities:
// powershell/pwsh, cmd, schtasks, sc, icacls, taskkill, tasklist, findstr, curl. It uses Win32
// APIs through summrise-ops or its own binaries. No .cmd/.ps1 runner is installed by the
// installer. This gate scans the production surfaces that can start a process or write a runner:
//
//   * Rust production sources (device/device/src, device/launch/src, device/helper/src,
//     device/ops/src): Command::new("...") with a banned literal, and the repair/terminal/policy
//     files for banned host tokens;
//   * Electron production sources: child_process literals and banned host tokens;
//   * device/installer/*.nsi|*.nsh: banned host commands outside comments and any .cmd/.ps1
//     runner write;
//   * the shell-policy wasm exports (no schtasks inside the policy).
//
// Caller-requested programs are not scanned: runs.exec's argv is caller input, terminal's shell
// is caller/operator input, plugins are operator-installed, and builds use their toolchain.
//
//   node scripts/check-no-command-host.mjs [--root DIR] [--verbose]
// Exit codes: 0 clean, 1 violation, 2 usage/unreadable root.

import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative, sep } from "node:path";
import { fileURLToPath } from "node:url";

export const repoRoot = fileURLToPath(new URL("../", import.meta.url));

const HOSTS = new Set([
  "powershell",
  "powershell.exe",
  "pwsh",
  "pwsh.exe",
  "cmd",
  "cmd.exe",
  "schtasks",
  "schtasks.exe",
  "sc",
  "sc.exe",
  "icacls",
  "icacls.exe",
  "taskkill",
  "taskkill.exe",
  "tasklist",
  "tasklist.exe",
  "findstr",
  "findstr.exe",
  "curl",
  "curl.exe",
]);

const RUST_DIRS = ["device/device/src", "device/launch/src", "device/helper/src", "device/ops/src"];
const JS_DIRS = ["device/desktop-electron/src"];
const INSTALLER_FILES = [
  "device/installer/summrise.nsi",
  "device/installer/runtime-stop.nsh",
];
const SHELL_POLICY_DIR = "device/summrise-shell-policy/src";

// The one caller-requested shell mode: runs.exec with shell:true starts cmd /C on Windows and
// sh -c on Unix. It is explicit input, not an implicit dependency. Everything else in the
// production sources must not name a host.
const RUST_ALLOW = new Map([
  ["device/device/src/capabilities/runs/process.rs", new Set(["cmd", "sh"])],
]);

function isTestPath(rel) {
  return (
    rel.includes("/tests/") ||
    rel.endsWith("/tests.rs") ||
    rel.includes("/test/") ||
    rel.endsWith(".test.mjs") ||
    rel.endsWith(".test.ts")
  );
}

// Strip Rust // and /* */ comments while preserving string literals, so historical comments do
// not fail the gate and a real call cannot hide behind a comment.
export function stripRustComments(source) {
  let out = "";
  let i = 0;
  let state = "code";
  while (i < source.length) {
    const c = source[i];
    const n = source[i + 1];
    if (state === "code") {
      if (c === "/" && n === "/") {
        state = "line";
        i += 2;
        continue;
      }
      if (c === "/" && n === "*") {
        state = "block";
        i += 2;
        continue;
      }
      if (c === '"') state = "string";
      else if (c === "'") state = "char";
      out += c;
      i++;
    } else if (state === "line") {
      if (c === "\n") {
        state = "code";
        out += c;
      }
      i++;
    } else if (state === "block") {
      if (c === "*" && n === "/") {
        state = "code";
        i += 2;
      } else {
        i++;
      }
    } else if (state === "string") {
      out += c;
      if (c === "\\") {
        out += source[i + 1] ?? "";
        i += 2;
        continue;
      }
      if (c === '"') state = "code";
      i++;
    } else {
      out += c;
      if (c === "\\") {
        out += source[i + 1] ?? "";
        i += 2;
        continue;
      }
      if (c === "'") state = "code";
      i++;
    }
  }
  return out;
}

// Blank `#[cfg(test)] mod tests { ... }` blocks so tests may name explicit caller shells or old
// file names; only production code is a dependency. Comments are already stripped.
export function stripRustInlineTests(source) {
  const re = /#\[cfg\(test\)\]\s*(?:#\[[^\]]*\]\s*)*mod\s+[A-Za-z_][A-Za-z0-9_]*\s*\{/g;
  let out = "";
  let last = 0;
  let m;
  while ((m = re.exec(source))) {
    const open = m.index + m[0].length - 1;
    let depth = 1;
    let state = "code";
    let j = open + 1;
    while (j < source.length && depth > 0) {
      const c = source[j];
      if (state === "code") {
        if (c === '"') state = "string";
        else if (c === "'") {
          const rest = source.slice(j + 1, j + 4);
          if (rest[0] === "\\" || rest[1] === "'" || rest[0] === "'") state = "char";
        } else if (c === "{") depth++;
        else if (c === "}") depth--;
      } else if (state === "string") {
        if (c === "\\") j++;
        else if (c === '"') state = "code";
      } else if (state === "char") {
        if (c === "\\") j++;
        else if (c === "'") state = "code";
      }
      j++;
    }
    out += source.slice(last, m.index);
    out += "\n".repeat(source.slice(m.index, j).split("\n").length - 1);
    last = j;
    re.lastIndex = j;
  }
  out += source.slice(last);
  return out;
}

// Strip // comments and /* */ comments from JS/TS without touching strings. Good enough for the
// generated policy/source files; a URL inside a string is preserved.
export function stripJsComments(source) {
  return stripRustComments(source);
}

// Remove NSIS `;` comments outside single/double-quoted strings.
export function stripNsisComments(source) {
  let out = "";
  let quote = "";
  for (let i = 0; i < source.length; i++) {
    const c = source[i];
    if (quote) {
      out += c;
      if (c === "\\") {
        out += source[i + 1] ?? "";
        i++;
      } else if (c === quote) {
        quote = "";
      }
      continue;
    }
    if (c === "'" || c === '"') {
      quote = c;
      out += c;
      continue;
    }
    if (c === ";") {
      while (i < source.length && source[i] !== "\n") i++;
      out += "\n";
      continue;
    }
    out += c;
  }
  return out;
}

function commandLiterals(source) {
  const hits = [];
  const re = /\b(?:Command::new|TokioCommand::new|std::process::Command::new|spawn|execFile|execSync|exec)\s*\(\s*["']([^"']+)["']/g;
  let m;
  while ((m = re.exec(source))) hits.push(m[1]);
  return hits;
}

function lineAt(source, index) {
  return source.slice(0, index).split("\n").length;
}

function scanRust(root, rel, violations) {
  const abs = join(root, rel);
  const raw = readFileSync(abs, "utf8");
  const source = stripRustInlineTests(stripRustComments(raw));
  const allow = RUST_ALLOW.get(rel) ?? new Set();
  for (const lit of commandLiterals(source)) {
    if (HOSTS.has(lit.toLowerCase()) && !allow.has(lit.toLowerCase())) {
      violations.push({
        path: rel,
        line: lineAt(source, source.indexOf(`"${lit}"`)),
        rule: "host-command",
        detail: `starts OS host ${JSON.stringify(lit)}`,
      });
    }
  }
  // The repair, terminal and shell-policy files are the places a host can hide in arguments
  // rather than in Command::new's first argument.
  const special =
    rel.endsWith("/repair_task.rs") ||
    rel.endsWith("/capabilities/terminal/shell.rs") ||
    rel.startsWith("device/summrise-shell-policy/src/");
  if (special) {
    const re = /\b(?:powershell(?:\.exe)?|pwsh(?:\.exe)?|schtasks|icacls|taskkill|tasklist|findstr|curl|sc\.exe|cmd(?:\.exe)?)\b/gi;
    let m;
    while ((m = re.exec(source))) {
      violations.push({
        path: rel,
        line: lineAt(source, m.index),
        rule: "host-token",
        detail: `names OS host ${JSON.stringify(m[0])} in production code`,
      });
    }
  }
}

function scanJs(root, rel, violations) {
  const abs = join(root, rel);
  const raw = readFileSync(abs, "utf8");
  const source = stripJsComments(raw);
  for (const lit of commandLiterals(source)) {
    if (HOSTS.has(lit.toLowerCase())) {
      violations.push({ path: rel, line: 1, rule: "host-command", detail: `starts OS host ${JSON.stringify(lit)}` });
    }
  }
  if (rel.includes("summrise_shell_policy")) {
    const re = /\b(?:powershell(?:\.exe)?|pwsh(?:\.exe)?|schtasks)\b/gi;
    let m;
    while ((m = re.exec(source))) {
      violations.push({ path: rel, line: lineAt(source, m.index), rule: "host-token", detail: `policy names ${JSON.stringify(m[0])}` });
    }
  }
}

function scanInstaller(root, rel, violations) {
  const abs = join(root, rel);
  if (!existsSync(abs)) return;
  const raw = readFileSync(abs, "utf8");
  const source = stripNsisComments(raw);
  const re = /\b(?:powershell(?:\.exe)?|pwsh(?:\.exe)?|schtasks|icacls(?:\.exe)?|taskkill(?:\.exe)?|tasklist(?:\.exe)?|findstr(?:\.exe)?|curl(?:\.exe)?|sc\.exe)\b|(?<![\w.\\/\-])cmd(?:\.exe)?\b/gi;
  let m;
  while ((m = re.exec(source))) {
    violations.push({ path: rel, line: lineAt(source, m.index), rule: "installer-host", detail: `installer names OS host ${JSON.stringify(m[0])}` });
  }
  // A runner is a .cmd/.ps1 path the installer opens, writes or embeds (not a message naming an
  // old file it is about to delete).
  const runner = /(?:FileOpen\s+\$\w+\s+"[^"]*|File\s+\/oname=[^\s"]*|FileWrite\s+\$\w+\s+"[^"]*\\[^"]*)\.(?:cmd|ps1)\b/gi;
  while ((m = runner.exec(source))) {
    violations.push({ path: rel, line: lineAt(source, m.index), rule: "runner-script", detail: `installer writes a .cmd/.ps1 runner (${m[0].slice(0, 60)})` });
  }
}

function walk(root, rel, out) {
  const abs = join(root, rel);
  if (!existsSync(abs)) return;
  const st = statSync(abs);
  if (st.isFile()) {
    out.push(rel);
    return;
  }
  for (const name of readdirSync(abs)) {
    if (name === "node_modules" || name === "target" || name === "vendor" || name === "dist") continue;
    walk(root, `${rel}/${name}`, out);
  }
}

export function findViolations(root = repoRoot) {
  const violations = [];
  for (const dir of RUST_DIRS) {
    const files = [];
    walk(root, dir, files);
    for (const rel of files.filter((f) => f.endsWith(".rs") && !isTestPath(f))) scanRust(root, rel, violations);
  }
  for (const dir of JS_DIRS) {
    const files = [];
    walk(root, dir, files);
    for (const rel of files.filter((f) => /\.(?:ts|tsx|js|mjs)$/.test(f) && !isTestPath(f))) scanJs(root, rel, violations);
  }
  for (const rel of INSTALLER_FILES) scanInstaller(root, rel, violations);
  const policy = [];
  walk(root, SHELL_POLICY_DIR, policy);
  for (const rel of policy.filter((f) => f.endsWith(".rs") && !isTestPath(f))) scanRust(root, rel, violations);
  violations.sort((a, b) => (a.path + a.line).localeCompare(b.path + b.line));
  return violations;
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  let root = repoRoot;
  let verbose = false;
  for (let i = 2; i < process.argv.length; i++) {
    if (process.argv[i] === "--root") {
      root = process.argv[++i];
      if (!root) {
        console.error("check-no-command-host: --root needs a directory");
        process.exit(2);
      }
    } else if (process.argv[i] === "--verbose") {
      verbose = true;
    } else {
      console.error(`check-no-command-host: unknown argument ${process.argv[i]}`);
      process.exit(2);
    }
  }
  if (!existsSync(root)) {
    console.error(`check-no-command-host: root is not a directory: ${root}`);
    process.exit(2);
  }
  const violations = findViolations(root);
  if (verbose) {
    console.log(`scanned: rust=${RUST_DIRS.join(",")} js=${JS_DIRS.join(",")} installer=${INSTALLER_FILES.join(",")}`);
  }
  if (violations.length) {
    for (const v of violations) console.error(`${v.path}:${v.line}: ${v.rule}: ${v.detail}`);
    console.error(`check-no-command-host: FAIL — ${violations.length} violation(s)`);
    process.exit(1);
  }
  console.log("check-no-command-host: PASS — no Windows command host in the product surfaces");
}
