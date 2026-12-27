#!/usr/bin/env node
// check-e2a-signing.mjs — the E2a internal-trust signing invariants.
//
// E2a is "internal trust": a root/public pair committed to the repo, a Windows signer supplied
// only through GitHub secrets, and a CI verification step that fails when signing was configured
// but an artifact is unsigned. This gate pins the public half and the workflow wiring so a later
// edit cannot silently drop the verification or replace the trust anchor.
//
// It does NOT hold any private key or PFX: those live only in GitHub Actions secrets and in the
// restricted release-evidence folder. A local/unsigned build remains possible (no certificate
// secret); the CI verification step is guarded the same way as the signing steps.
import { createHash } from "node:crypto";
import { readFileSync, existsSync } from "node:fs";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO = path.resolve(HERE, "..");
const ROOT_CER = path.join(REPO, "device", "installer", "signing", "summrise-internal-root.cer");
const WORKFLOW = path.join(REPO, ".github", "workflows", "installer.yml");
const PUBLISHER = path.join(REPO, "scripts", "publish-canary.bash");
const EXPECTED_ROOT_SHA256 = "6b67429e20201ba7a214cde0497c001898d3afc2d31084ad8331993d745adc40";

const failures = [];
function check(condition, message) {
  if (condition) console.log(`ok: ${message}`);
  else {
    failures.push(message);
    console.error(`FAIL: ${message}`);
  }
}

check(existsSync(ROOT_CER), "the E2a public root certificate is committed");
if (existsSync(ROOT_CER)) {
  const digest = createHash("sha256").update(readFileSync(ROOT_CER)).digest("hex");
  check(
    digest === EXPECTED_ROOT_SHA256,
    `the committed root certificate matches the pinned SHA-256 (${EXPECTED_ROOT_SHA256})`
  );
}

const workflow = readFileSync(WORKFLOW, "utf8");
for (const secret of ["secrets.WINDOWS_SIGNING_PFX", "secrets.WINDOWS_SIGNING_PFX_PASSWORD"]) {
  check(workflow.includes(secret), `installer.yml reads ${secret}`);
}
check(
  /signtool verify \/pa \/all/.test(workflow),
  "installer.yml runs signtool verify /pa /all after signing"
);
check(
  workflow.includes("device/installer/signing/summrise-internal-root.cer"),
  "installer.yml imports the committed E2a root certificate for verification"
);
check(
  /no signing certificate configured; signature verification skipped/.test(workflow),
  "installer.yml keeps the unsigned/no-certificate branch"
);
check(
  workflow.includes("SummriseSetup-$env:VERSION-$env:CHANNEL.exe"),
  "installer.yml verifies the Setup executable as well as the payload exes"
);
check(
  workflow.includes(
    "for exe in summrise-launch summrise-device summrise-helper summrise-ops summrise-ops-bootstrap; do"
  ),
  "installer.yml signs summrise-ops.exe and the bridge-only summrise-ops-bootstrap.exe with the payload exes"
);
check(
  workflow.includes("'device/target/release/summrise-ops.exe'"),
  "installer.yml verifies summrise-ops.exe in the E2a signed-file list"
);
check(
  (workflow.match(/device\/target\/release\/summrise-ops\.exe/g) ?? []).length >= 2,
  "installer.yml carries the signed summrise-ops.exe in the E2a list and the run artifact"
);
check(
  workflow.includes("'device/target/release/summrise-ops-bootstrap.exe'"),
  "installer.yml verifies summrise-ops-bootstrap.exe in the E2a signed-file list"
);
check(
  (workflow.match(/device\/target\/release\/summrise-ops-bootstrap\.exe/g) ?? []).length >= 2,
  "installer.yml carries the signed summrise-ops-bootstrap.exe in the E2a list and the run artifact"
);

// The canary publisher is the other Setup producer: it must build the ops runner, sign it with the
// other payload exes and copy it into the NSIS SOURCE, or the publisher path would ship a Setup
// without (or with an unsigned) summrise-ops.exe. The bridge-only bootstrap is never bundled.
const publisher = readFileSync(PUBLISHER, "utf8");
check(
  publisher.includes('[ -n "$ops_source" ] || cargo_packages+=(-p summrise-ops)'),
  "publish-canary.bash builds summrise-ops with the payload exes"
);
check(
  publisher.includes('for file in "$launch_artifact" "$device_artifact" "$helper_artifact" "$ops_artifact"; do'),
  "publish-canary.bash signs summrise-ops.exe with the other payload exes"
);
check(
  publisher.includes('cp "$ops_artifact" "$nsis_source/summrise-ops.exe"'),
  "publish-canary.bash copies summrise-ops.exe into the NSIS SOURCE"
);
check(
  !publisher.includes('nsis_source/summrise-ops-bootstrap.exe'),
  "publish-canary.bash never bundles the migration-only bootstrap helper"
);

// No private key material may appear under the installer/signing tree or in repository files.
for (const name of [
  "device/installer/signing/summrise-internal-root.key",
  "device/installer/signing/signing.pfx",
  "device/installer/signing/pfx-password.txt",
]) {
  check(!existsSync(path.join(REPO, name)), `no private signing material at ${name}`);
}

if (failures.length > 0) {
  console.error(`check-e2a-signing: ${failures.length} failure(s)`);
  process.exit(1);
}
console.log("check-e2a-signing: PASS");
