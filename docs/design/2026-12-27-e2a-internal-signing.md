# E2a internal-trust Authenticode signing (2026-12-27)

**Status:** implemented in v2.2.16, carried in v2.2.17, v2.2.18, v2.2.19 and v2.2.20; **internal trust only**.

**Release closeout (2026-12-29):** v2.2.20 carries the same E2a internal-trust
signing as 2.2.16/2.2.17/2.2.18/2.2.19: 7 payload files signed and verified in CI (launch, device, helper,
ops, ops-bootstrap, desktop, Setup); root installed on 9VH/84T; payload and Setup verified on both
during the rollout and again through the rollback drill. This remains internal trust only; E2b is
still an OWNER decision.

**Prior closeout (2026-12-29):** v2.2.18 carried the same E2a internal-trust
signing as 2.2.16/2.2.17: 7 payload files signed and verified in CI (launch, device, helper, ops,
ops-bootstrap, desktop, Setup); root installed on 9VH/84T; payload and Setup verified on both
during the rollout. This remains internal trust only; E2b is still an OWNER decision.

**Prior closeout (2026-12-28):** v2.2.17 carried the same E2a internal-trust
signing as 2.2.16: 7 payload files signed and verified in CI (launch, device, helper, ops,
ops-bootstrap, desktop, Setup); root 6b67429e... installed on 9VH/84T; payload and Setup
verified on both during the rollout. This remains **internal trust only**; E2b public trust
is an OWNER decision and is not claimed; SmartScreen may still warn on machines without the
root. The E2b options memo (`e2b-signing-options.md`, evidence root) recommends SignPath
Foundation (free OSS, HSM, GitHub Action) with an SSL.com OV + eSigner fallback; no purchase
or pipeline change was made.

## Decision

The Windows payload (`summrise-launch.exe`, `summrise-device.exe`, `summrise-helper.exe`, the
Electron `SummriseDesktop.exe`) and `SummriseSetup-<version>-<channel>.exe` are Authenticode-signed
in the installer workflow with a Summrise internal code-signing certificate. The signer is supplied
only through GitHub Actions secrets; the private key never enters the repository, the build logs or
the release bundle. The public root is committed so the CI runner and managed devices can verify the
chain.

E2a is a managed-device trust decision, not public trust: 9VH and 84T import the root into their
machine trust stores during the v2.2.16 rollout; machines we do not manage do not trust it. Public
trust remains E2b; no marketing or release note may call an E2a artifact publicly trusted.

## Certificate hierarchy

| Item | Value |
|---|---|
| Root CA | `C=CN, O=Summrise, CN=Summrise Internal Root CA` |
| Root SHA-256 | `6b67429e20201ba7a214cde0497c001898d3afc2d31084ad8331993d745adc40` |
| Root validity | 2026-12-27 → 2036-12-24 (10 years) |
| Leaf | `C=CN, O=Summrise, CN=Summrise Internal Code Signing` |
| Leaf SHA-256 | `1b0e029b2c1a3dded37ac66123ebdcc8e9a473a9f52701eed79548b54a79d870` |
| Leaf validity | 2026-12-27 → 2028-12-26 (2 years) |
| Key | RSA 4096 for root and leaf; SHA-256 signatures |
| Leaf extensions | `CA:FALSE`, `keyUsage=digitalSignature`, `extendedKeyUsage=codeSigning` |
| Root extensions | `CA:TRUE, pathlen:0`, `keyUsage=keyCertSign,cRLSign` |

Committed public files:

- `device/installer/signing/summrise-internal-root.cer` (DER, the file CI imports and Windows
  `Import-Certificate` accepts)
- `device/installer/signing/summrise-internal-root.pem` (same certificate, PEM form for OpenSSL)

The private half — `root.key`, `leaf.key`, `signing.pfx` and the PFX password — lives only in the
restricted release-evidence folder `/home/zss/lf-evidence/2.2.16-release/e2a/` (mode 600) until the
release window closes, not in git. The PFX and password are stored as the repository secrets
`WINDOWS_SIGNING_PFX` (base64 of the PFX) and `WINDOWS_SIGNING_PFX_PASSWORD`; the existing
`.github/workflows/installer.yml` signing steps read those two secrets.

## How the workflow uses it

1. `sign the payload exes, when a certificate is configured` writes the PFX from the secret to
   `$RUNNER_TEMP/signing.pfx` and signs the payload exes — launch, device, helper, the native ops
   runner `summrise-ops.exe` and the migration-only `summrise-ops-bootstrap.exe` — plus the
   Electron exe, with `signtool sign /fd SHA256 /tr http://timestamp.digicert.com /td SHA256`.
2. `sign the installer, when a certificate is configured` signs the Setup.
3. `verify the internal-trust signatures, when a certificate is configured` (new in v2.2.16) imports
   the committed root into `Cert:\LocalMachine\Root` on the elevated ephemeral runner (a new
   anchor in the user `Root` store waits for a confirmation window that CI cannot answer — the
   step stalled there in installer runs `52079004442` and `52096446472` — while the machine store
   import is silent), then runs `signtool verify /pa /all /v` and reads the embedded signer
   certificate on the seven signed files: launch, device, helper, ops, the bootstrap bridge, the
   Electron exe and the Setup. The job fails if any artifact is missing, unsigned, untrusted, or
   signed by a subject other than `Summrise Internal Code Signing`. The step is bounded to 20
   minutes and the Windows job to 90; the signer subject is read from the file's certificate table
   instead of `Get-AuthenticodeSignature`, which re-verifies the whole 200 MB installer and can
   take minutes per file on a runner.
4. The no-certificate branch is preserved: with `WINDOWS_SIGNING_PFX` absent, the signing steps and
   the verification step print that the build is unsigned and continue. Local and unsigned builds
   therefore keep working; a release with a configured signer cannot silently ship unsigned.
5. `scripts/check-e2a-signing.mjs` (a static gate in CI's `device` job) pins the root certificate
   digest and the workflow wiring, and rejects private key/PFX files under the public signing tree.

The signing secrets were added to `SilasVale/summrise` on 2026-12-27 (repository secrets now include
`WINDOWS_SIGNING_PFX`, `WINDOWS_SIGNING_PFX_PASSWORD` alongside the launcher/release seeds).

## Managed-device trust root (B4)

The trust root is installed with the product's own native `summrise-ops` runner (no PowerShell or
`certutil`): the evidence script `e2a_trust.py` uploads the runner to the device workspace, pins the
root certificate's SHA-256, and calls

```
summrise-ops cert install-root --file <workspace>\summrise-internal-root.cer --sha256 <pin> --store root,trusted-publisher
summrise-ops trust verify --file <workspace>\summrise-internal-root.cer --subject-contains "CN=Summrise Internal Code Signing"
```

against each managed device (9VH, 84T; any operator Windows machine used for verification), then
verifies the installed payload and the downloaded Setup. `cert install-root` is idempotent and
writes the machine `LocalMachine\Root` and `LocalMachine\TrustedPublisher` stores, so the runner
must be elevated (the ops task runs as SYSTEM); `trust verify` reports each file's WinVerifyTrust
result and signer subject, and the check fails unless every file is `Valid` with the expected
subject. The rollout records the root thumbprint/fingerprint and the verification output in the
release evidence and removes the uploaded certificate file from the device workspace; the trust
root stays installed in the machine stores on the managed devices. External machines are not
touched.

This is a one-time security decision: only devices the operator manages should trust the root; the
root is not installed by the product installer on customer machines.

## Renewal and revocation

- **Renewal:** the leaf expires 2028-12-26 and the root 2036-12-24. Before the leaf expiry, generate
  a new leaf under the same root (or a new root if policy requires), set the PFX/password secrets,
  update the expected leaf fingerprint in the runbook and release evidence, and verify a build on
  the Windows runner. Rotating the root requires distributing the new public root to managed
  devices and updating the pinned SHA-256 in `scripts/check-e2a-signing.mjs` and
  `e2a_trust.py` in one commit.
- **Revocation:** remove the PFX/password secrets first (signing stops immediately), then remove the
  root from `LocalMachine\Root`/`TrustedPublisher` on managed devices and remove the public root
  from the repo in a follow-up commit. Because E2a is internal trust, there is no public CRL/OCSP
  dependency; the fleet trust store is the revocation boundary.
- **Compromise:** treat the leaf key as compromised if the PFX or its password leaks; revoke as
  above, rotate the leaf and re-sign the next release. Root compromise requires rotating the root
  and re-installing it on managed devices.

## Verification and limits

- CI verifies signatures on the ephemeral Windows runner (the job that builds the artifacts); the
  release evidence records the verification step output and the root fingerprint.
- `signtool verify /pa /all` plus the pinned signer subject prove the chain to the imported root,
  not public trust. SmartScreen and other machines without the root will still show an unknown
  publisher; that is the honest E2a state.
- The launcher's own seed signatures (`SUMMRISE_LAUNCHER_SEED`, `SUMMRISE_RELEASE_SEED`) are unchanged
  and remain the update-path trust anchor; E2a only adds Authenticode to the shipped Windows images.

## OWNER items (not claimed done here)

- **E2b public trust:** choose SignPath Foundation vs Azure Trusted Signing; both need operator
  involvement and identity/application. The same two signing secrets and verification step can be
  reused once a publicly trusted certificate is available.
- **B4 external pilot:** a non-owner operator/machine and its sign-off remain OWNER.
- **B5 release wording:** `docs/RELEASE.md` and `docs/PILOT.md` must say "internal-trust signed
  (E2a); public trust (E2b) open; SmartScreen may still warn without the root" — no "signed" claim
  without the qualifier, and the R1/D2 waiver wording stays accurate.
