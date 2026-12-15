#!/usr/bin/env node
// Build/stage only. This script never transfers to or executes on a Windows device.
import { mkdir, copyFile, readFile, writeFile, stat, access } from "node:fs/promises";
import { resolve, join } from "node:path";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
const repo = resolve(import.meta.dirname, "..");
const outFlag = process.argv.indexOf("--out");
if (outFlag < 0 || !process.argv[outFlag + 1]) throw new Error("--out is required");
const out = resolve(process.argv[outFlag + 1]);
const evidenceRoot = join(repo, ".superpowers/sdd/evidence/round27");
if (!out.startsWith(evidenceRoot + "/")) throw new Error("stage output must be in ignored Round27 evidence");
await mkdir(out, { recursive: true });
async function exists(path) {
  try { await access(path); return true; } catch { return false; }
}
function run(command, argv, env, name) {
  const result = spawnSync(command, argv, { cwd: repo, env: { ...process.env, ...env }, encoding: "utf8", maxBuffer: 16 * 1024 * 1024 });
  return writeFile(join(out, name + ".log"), (result.stdout || "") + (result.stderr || "")).then(() => {
    if (result.error || result.status !== 0) throw new Error(`${name} failed (${result.status}): ${result.error || result.stderr?.slice(-2000)}`);
  });
}
const targetDir = "/home/zss/build/helper-fixture-r27";
await run("/home/zss/.cargo/bin/cargo", ["xwin", "rustc", "--manifest-path", "device/Cargo.toml", "-p", "summrise-helper", "--example", "helper-lifecycle", "--target", "x86_64-pc-windows-msvc", "--", "--cfg", "test"], { PATH: `/home/zss/.cargo/bin:${process.env.PATH}`, CARGO_TARGET_DIR: targetDir, RUSTFLAGS: "-C target-feature=+crt-static" }, "helper-fixture-xwin");
const artifact = join(targetDir, "x86_64-pc-windows-msvc/debug/examples/helper-lifecycle.exe");
await copyFile(artifact, join(out, "helper-lifecycle.exe"));

// The NSIS harness lives with the helper fixture: its source and the shared
// device/installer/runtime-stop.nsh arrive together. Stage the compiled harness
// when both exist; otherwise stage the harness source and record why the
// compiled form is unavailable, so this task's gate stays honest and usable
// before the installer task lands.
const nsiSource = "device/helper/tests/fixtures/runtime-stop-fixture.nsi";
const sharedStop = "device/installer/runtime-stop.nsh";
const nsiHere = await exists(join(repo, nsiSource));
const stopHere = await exists(join(repo, sharedStop));
const nsisStatus = {
  compiled: nsiHere && stopHere,
  source_staged: nsiHere,
  reason: nsiHere && stopHere
    ? "compiled against the shared installer/runtime-stop.nsh"
    : nsiHere
      ? "shared device/installer/runtime-stop.nsh absent (installer task owns it); harness source staged only"
      : "device/helper/tests/fixtures/runtime-stop-fixture.nsi absent (installer task owns it)",
};
if (nsisStatus.compiled) {
  const nsis = "/home/zss/tools/nsis/usr/bin/makensis";
  await run(nsis, [`-DFIXTURE_OUTFILE=${join(out, "runtime-stop-fixture.exe")}`, nsiSource], { NSISDIR: "/home/zss/tools/nsis/usr/share/nsis" }, "helper-fixture-nsis");
} else if (nsiHere) {
  await copyFile(join(repo, nsiSource), join(out, "runtime-stop-fixture.nsi"));
}
await writeFile(join(out, "nsis-harness.json"), JSON.stringify(nsisStatus, null, 2) + "\n");
await copyFile(join(repo, "device/helper/tests/fixtures/run-helper-fixture.ps1"), join(out, "run-helper-fixture.ps1"));

const staged = ["helper-lifecycle.exe", "run-helper-fixture.ps1", "nsis-harness.json"];
if (nsisStatus.compiled) staged.push("runtime-stop-fixture.exe");
if (nsiHere && !nsisStatus.compiled) staged.push("runtime-stop-fixture.nsi");
const files = [];
for (const path of staged.sort()) {
  const bytes = await readFile(join(out, path));
  files.push({ path, size: bytes.length, sha256: createHash("sha256").update(bytes).digest("hex") });
}
await writeFile(join(out, "inventory.json"), JSON.stringify({ source: "non-shipped cfg(test) example; native execution unexecuted", cargoArtifact: artifact, nsis: nsisStatus, files }, null, 2) + "\n");
const entries = [...staged, "inventory.json"];
await run("python3", ["-c", "import sys,zipfile,pathlib; root=pathlib.Path(sys.argv[1]); names=sys.argv[2].split(','); z=zipfile.ZipFile(root/'helper-fixtures-r27.zip','w',zipfile.ZIP_DEFLATED); [(z.write(root/n,n)) for n in names]; z.close()", out, entries.join(",")], {}, "helper-fixture-zip");
const bundle = await readFile(join(out, "helper-fixtures-r27.zip"));
const report = { path: join(out, "helper-fixtures-r27.zip"), size: (await stat(join(out, "helper-fixtures-r27.zip"))).size, sha256: createHash("sha256").update(bundle).digest("hex"), nsis: nsisStatus, files };
await writeFile(join(out, "bundle.json"), JSON.stringify(report, null, 2) + "\n");
console.log(JSON.stringify(report, null, 2));
