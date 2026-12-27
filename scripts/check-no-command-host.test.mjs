// Regressions for the no-command-host gate: a real host invocation is caught, a historical
// comment is not, and the caller-requested shell mode is the one allowed literal.
import test from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";

import { findViolations } from "./check-no-command-host.mjs";

function tree(files) {
  const root = mkdtempSync(join(tmpdir(), "no-command-host-"));
  for (const [rel, content] of Object.entries(files)) {
    const abs = join(root, rel);
    mkdirSync(dirname(abs), { recursive: true });
    writeFileSync(abs, content);
  }
  return { root, cleanup: () => rmSync(root, { recursive: true, force: true }) };
}

test("clean product code and installer pass", () => {
  const t = tree({
    "device/device/src/repair_task.rs": `// historically ran powershell.exe; now calls summrise_ops::repair.\nfn f() { let _ = "summrise-ops"; }\n`,
    "device/device/src/capabilities/runs/process.rs": `fn f() { let _ = std::process::Command::new("cmd"); }\n`,
    "device/device/src/capabilities/terminal/shell.rs": `fn f() { let _ = std::env::var("SUMMRISE_TERMINAL_SHELL"); }\n`,
    "device/installer/summrise.nsi": `; old schtasks /create is gone\nnsExec::ExecToStack '"$INSTDIR\\summrise-ops.exe" repair register --install "$INSTDIR"'\n`,
  });
  try {
    assert.deepEqual(findViolations(t.root), []);
  } finally {
    t.cleanup();
  }
});

test("a Rust Command::new host literal is a violation", () => {
  const t = tree({
    "device/device/src/repair_task.rs": `fn f() { std::process::Command::new("powershell.exe"); }\n`,
  });
  try {
    const v = findViolations(t.root);
    assert.ok(v.some((x) => x.rule === "host-command" && x.detail.includes("powershell.exe")), JSON.stringify(v));
  } finally {
    t.cleanup();
  }
});

test("a host token in the repair/terminal/shell-policy production files is a violation", () => {
  for (const rel of [
    "device/device/src/repair_task.rs",
    "device/device/src/capabilities/terminal/shell.rs",
    "device/summrise-shell-policy/src/lifecycle.rs",
  ]) {
    const t = tree({ [rel]: `fn f() { let _ = "schtasks"; }\n` });
    try {
      assert.ok(findViolations(t.root).some((x) => x.rule === "host-token"), rel);
    } finally {
      t.cleanup();
    }
  }
});

test("installer host commands and runner scripts are violations", () => {
  const t = tree({
    "device/installer/summrise.nsi": [
      `nsExec::ExecToStack 'sc.exe query SummriseLaunch'`,
      `nsExec::ExecToStack 'taskkill /F /IM summrise-device.exe'`,
      `FileOpen $9 "$INSTDIR\\repair.cmd" w`,
      `nsExec::ExecToStack '"$INSTDIR\\summrise-ops.exe" task register --name SummriseShellStart'`,
    ].join("\n"),
    "device/installer/runtime-stop.nsh": `!insertmacro RuntimeExec 'cmd /c tasklist | findstr summrise-launch'\n`,
  });
  try {
    const v = findViolations(t.root);
    assert.ok(v.some((x) => x.rule === "installer-host" && x.detail.includes("sc.exe")), JSON.stringify(v));
    assert.ok(v.some((x) => x.rule === "installer-host" && x.detail.includes("taskkill")), JSON.stringify(v));
    assert.ok(v.some((x) => x.rule === "runner-script"), JSON.stringify(v));
    assert.ok(!v.some((x) => x.path.endsWith("runtime-stop.nsh") && x.rule === "runner-script"));
  } finally {
    t.cleanup();
  }
});

test("caller-requested runs shell mode is not a violation in another file", () => {
  const t = tree({
    "device/device/src/capabilities/runs/lifecycle.rs": `fn f() { std::process::Command::new("cmd"); }\n`,
  });
  try {
    assert.ok(findViolations(t.root).some((x) => x.path.endsWith("lifecycle.rs")));
  } finally {
    t.cleanup();
  }
});

test("an inline #[cfg(test)] module may name explicit shells while production code may not", () => {
  const t = tree({
    "device/device/src/capabilities/terminal/shell.rs": [
      `fn f() { let _ = "summrise"; }`,
      `#[cfg(test)]`,
      `mod tests {`,
      `    #[test]`,
      `    fn explicit() { assert_eq!(resolve(Some("powershell.exe")), "powershell.exe"); }`,
      `}`,
    ].join("\n"),
  });
  try {
    assert.deepEqual(findViolations(t.root), []);
  } finally {
    t.cleanup();
  }
  const bad = tree({
    "device/device/src/capabilities/terminal/shell.rs": `fn f() { let _ = "cmd.exe"; }\n#[cfg(test)]\nmod tests { fn t() { let _ = "powershell.exe"; } }\n`,
  });
  try {
    const v = findViolations(bad.root);
    assert.equal(v.filter((x) => x.rule === "host-token").length, 1, JSON.stringify(v));
    assert.ok(v[0].line < 3, "only the production line is reported");
  } finally {
    bad.cleanup();
  }
});

test("an installer deleting or naming a retired .cmd runner is not a dependency", () => {
  const clean = tree({
    "device/installer/summrise.nsi": [
      `Delete "$INSTDIR\\repair.cmd"`,
      `Delete "$INSTDIR\\start-shell.cmd"`,
      `FileWrite $6 "repair task: registration failed; keeping any existing repair.cmd/start-shell.cmd$\\r$\\n"`,
    ].join("\n"),
  });
  try {
    assert.deepEqual(findViolations(clean.root), []);
  } finally {
    clean.cleanup();
  }
  const bad = tree({
    "device/installer/summrise.nsi": `FileWrite $9 "$INSTDIR\\repair.cmd" "@echo off$\\r$\\n"\n`,
  });
  try {
    assert.ok(findViolations(bad.root).some((x) => x.rule === "runner-script"));
  } finally {
    bad.cleanup();
  }
});
