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
