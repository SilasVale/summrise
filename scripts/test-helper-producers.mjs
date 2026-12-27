#!/usr/bin/env node
// Execute the producer command sections against disposable compiler/signing/NSIS tools.
// A missing helper or omitted signing/file input changes the produced payload bytes.
import { readFile, writeFile, mkdir, mkdtemp, rm, copyFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { tmpdir } from "node:os";
import { spawnSync } from "node:child_process";
import assert from "node:assert/strict";
const repo = resolve(import.meta.dirname, "..");
const workflow = await readFile(join(repo, ".github/workflows/installer.yml"), "utf8");
const publisher = await readFile(join(repo, "scripts/publish-canary.bash"), "utf8");
function section(name) {
  const start = workflow.indexOf(`      - name: ${name}\n`);
  assert.ok(start >= 0, `workflow section ${name}`);
  const block = workflow.slice(start).split(/\n      - (?:name:|uses:)/)[0];
  const run = block.split("        run: |\n")[1];
  assert.ok(run, `workflow executable section ${name}`);
  return run.split("\n").filter(l => l.startsWith("          ")).map(l => l.slice(10)).join("\n");
}
let passed = 0;
for (const producer of ["publisher", "workflow"]) for (const signed of [false, true]) for (const missing of [true, false]) {
  const root = await mkdtemp(join(tmpdir(), "summrise-producer-"));
  try {
    for (const dir of ["scripts", "device/installer", "device/target/release", "bin", "out", "temp"]) await mkdir(join(root, dir), { recursive: true });
    await writeFile(join(root, "scripts/publish-canary.bash"), publisher);
    // The committed-console-page check is orthogonal to the four-PE proof. Shim it to pass so the
    // publisher reaches the build/sign/package section under test instead of aborting on a file
    // this disposable root intentionally omits.
    await writeFile(join(root, "scripts/build-web.sh"), "#!/usr/bin/env bash\nexit 0\n", { mode: 0o755 });
    await copyFile(join(repo, "device/installer/summrise.nsi"), join(root, "device/installer/summrise.nsi"));
    await writeFile(join(root, "temp/fake.pfx"), "fake certificate, never a credential");
    const tool = `#!/usr/bin/env node
const fs = require('fs'), path = require('path');
const root = process.env.PRODUCER_ROOT, args = process.argv.slice(2), tool = path.basename(process.argv[1]);
// The runtime producer builds and signs five executables: the three release payload exes plus the
// installer's native operations runner and its migration-only bootstrap helper. Only the first
// four are bundled by NSIS; the bootstrap is bridge/run-artifact material (summrise.nsi never
// names it), and the release bundle stays 8 roles / 22 assets.
const files = ['summrise-launch','summrise-device','summrise-helper','summrise-ops','summrise-ops-bootstrap'];
if (tool === 'cargo') {
 if (args.includes('summrise-release')) {
  const signer = '#!/usr/bin/env node\\nconst fs=require("fs"); const a=process.argv.slice(2); fs.writeFileSync(a[a.indexOf("--out")+1], "fixture sidecar");';
  for (const suffix of ['', '.exe']) { fs.writeFileSync(root+'/device/target/release/summrise-release'+suffix, signer, {mode:0o755}); }
 } else {
  const target = args.includes('--target') ? args[args.indexOf('--target')+1]+'/' : '';
  const dir = root+'/device/target/'+target+'release'; fs.mkdirSync(dir,{recursive:true});
  for (const f of files) if (!(process.env.MISSING_HELPER==='1' && f==='summrise-helper')) fs.writeFileSync(dir+'/'+f+'.exe', 'PE:'+f);
 }
} else if (tool === 'signtool') fs.appendFileSync(args.at(-1), ':signed');
else if (tool === 'cygpath') console.log(path.resolve(args.at(-1)));
else if (tool === 'makensis') {
 const defines = Object.fromEntries(args.filter(x=>x.startsWith('-D')).map(x=>x.slice(2).split(/=(.*)/s).slice(0,2)));
 const source=defines.SOURCE, nsi=fs.readFileSync(args.at(-1),'utf8');
 const payload={};
 for (const name of files) {
  // The packaging shim consumes the actual NSIS File directives, not a test's required-file list.
  const quoted='"'+String.fromCharCode(36)+'{SOURCE}'+String.fromCharCode(92)+name+'.exe"';
  if (nsi.includes(quoted)) payload[name+'.exe']=fs.readFileSync(path.join(source,name+'.exe'),'utf8');
 }
 fs.writeFileSync('SummriseSetup-'+defines.VERSION+'-'+defines.CHANNEL+'.exe', JSON.stringify(payload));
} else process.exit(99);
`;
    for (const name of ["cargo", "signtool", "makensis", "cygpath"]) await writeFile(join(root, "bin", name), tool, { mode: 0o755 });
    // The release signer is a separate real subprocess, seeded through the compiler shim.
    const env = { ...process.env, PRODUCER_ROOT: root, NODE_OPTIONS: "", PATH: `${root}/bin:${process.env.PATH}`, MISSING_HELPER: missing ? "1" : "0", SUMMRISE_LAUNCHER_PUBKEY: "fixture", SUMMRISE_RELEASE_PUBKEY: "fixture", SUMMRISE_CONSOLE_GRANT_KEY: "fixture", RUNNER_TEMP: `${root}/temp`, GITHUB_WORKSPACE: root, VERSION: "2.0.18", CHANNEL: "canary", PORT: "18090", SUMMRISE_SIGN_PFX: signed ? `${root}/temp/fake.pfx` : "", PFX_BASE64: signed ? Buffer.from("fixture").toString("base64") : "", PFX_PASSWORD: "", GITHUB_ENV: `${root}/temp/env` };
    let result;
    if (producer === "publisher") result = spawnSync("bash", ["scripts/publish-canary.bash", "--version", "2.0.18", "--mirror", "http://127.0.0.1:18100", "--launcher-key", "fixture", "--release-key", "fixture", "--out", `${root}/out`], { cwd: root, env, encoding: "utf8" });
    else {
      const signingName = /      - name: (sign the payload exes, when a certificate is configured)/.exec(workflow)?.[1];
      assert.ok(signingName);
      const build = section("build the runtime");
      const sign = section(signingName);
      let pack = section("build the installer").replace('makensis="/c/Program Files (x86)/NSIS/makensis.exe"', `makensis="${root}/bin/makensis"`);
      const setupSigner = spawnSync("cargo", ["build", "-p", "summrise-release"], { cwd: root, env, encoding: "utf8" });
      assert.equal(setupSigner.status, 0, setupSigner.stderr);
      await writeFile(join(root, "device/target/release/summrise-device.sidecar.json"), "fixture");
      result = spawnSync("bash", ["-c", `${build}\n(\n${sign}\n)\n${pack}`], { cwd: root, env, encoding: "utf8" });
    }
    if (missing) assert.notEqual(result.status, 0, `${producer} packaged a missing required executable\n${result.stdout}\n${result.stderr}`);
    else {
      assert.equal(result.status, 0, `${producer}: ${result.stdout}\n${result.stderr}`);
      const packed = await readFile(join(root, producer === "publisher" ? "out" : "device/installer", "SummriseSetup-2.0.18-canary.exe"), "utf8");
      const payload = JSON.parse(packed.replace(/:signed$/, ""));
      assert.equal(payload["summrise-helper.exe"], `PE:summrise-helper${signed ? ":signed" : ""}`, `${producer} omitted or failed to sign/package helper`);
      assert.equal(payload["summrise-ops.exe"], `PE:summrise-ops${signed ? ":signed" : ""}`, `${producer} omitted or failed to sign/package the ops runner`);
      assert.equal(payload["summrise-ops-bootstrap.exe"], undefined, `${producer} bundled the migration-only bootstrap helper`);
      const built = await readFile(join(root, producer === "publisher" ? "device/target/x86_64-pc-windows-msvc/release" : "device/target/release", "summrise-helper.exe"));
      assert.equal(payload["summrise-helper.exe"], built.toString(), "source-to-packaged byte identity");
    }
    passed++;
    console.log(`PASS ${producer} ${signed ? "signed" : "unsigned"} ${missing ? "missing helper refused" : "helper bytes packaged"}`);
  } finally { await rm(root, { recursive: true, force: true }); }
}
console.log(`${passed} producer behavior cases passed; subprocess shims, no actual publish/sign/install or Windows CI execution`);
