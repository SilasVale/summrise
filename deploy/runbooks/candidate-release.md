# Candidate release gate (candidate before pointer)

`candidate-check.py` is the **deploy-side precondition/evidence gate** run between the signed candidate
build and the pointer advance (taskbook §3.1/§3.2, Phase B/J; B-11). It is read-only: it hashes the
candidate directory, parses its metadata, verifies signatures through `summrise-release`, and does one
GET of the public pointer (or reads a header file). It never writes the candidate, the mirror or the
pointer.

Ownership is split:

- **Release lane** owns the asset map/`ROLES`, finalizer (`finalize-release.py`), verifier
  (`verify-release.py`), signed sidecars, candidate mode and the pointer CAS (S4/S6, D3/D10/D16).
  This tool does **not** replace them; E2 runs the verifier, E1 checks the pointer after S6.
- **Deploy lane** (this tool) checks, before any pointer advance, that the candidate set is complete
  and internally consistent, contains no console/shell assets, verifies the sidecar/document
  signatures with the per-role keys, and that the public pointer is still at the previous release.

**Current tree (`165becde`, R1 landed):** C5e retired the console crate/routes/assets/deploy scripts
and R1 landed the final **8 roles / 22 assets** shape (`launch,device,helper,desktop,hub,broker,relay,
setup`; helper revision-9 `49479614…`, 19,615 B; six release-source pins; Linux `hub`/`broker`/`relay`
built by the `linux-artifacts` CI job; 22-file draft; `SHA256SUMS` 20 entries). C5e's 3-role/12-asset
interim and P2's 4-role/14-asset set are historical. The D3 fallback is **6 roles / 18 assets**
(`launch,device,setup,hub,broker,relay`) only with recorded Lead approval; D16 7 roles/20 assets
(no `desktop`) is a separate option. `candidate-check.py` defaults to 8/22 with the 6/18 fallback
(unchanged by C5e/R1); the historical C5e 3/12 flags (`--expected-roles launch,device,setup
--expected-count 12`, `mirror-pointer.py --roles launch,device,setup --expect-assets 12`) remain only
for reproducing an interim review. Rollback keeps the 2.0.50 mirror **16/16**. `summrise-console*` /
`summrise-shell*` remain forbidden in a 2.1.0 candidate.

B-11 is resolved: the 8-role/22-asset map, helper revision-9 and Linux artifacts landed in R1
(`165becde`). At Phase A re-verify the candidate role list, suffixes and signing-key map against this
contract; if the landed release differs, stop and report to Lead rather than editing the contract from
the deploy lane.

## Expected set and canonical names

**Default: 8 roles / 22 assets** (release-impl-taskbook §1.1, D3/D16):

- per role: the artifact + its canonical sidecar (16)
- fixed 6: `release-<v>-<ch>.json` + sidecar, `inventory.json` + sidecar, `SHA256SUMS`, `READY`
- `SHA256SUMS` lists **20 entries** (22 assets minus `SHA256SUMS` + `READY`); helper revision-9
  (`49479614e46da554677f73f03d9789f7c98d4a7351f8bb4b51114a38a9df5486`, 19,615 B) and six
  release-source pins are R1 facts; Linux `hub`/`broker`/`relay` come from the `linux-artifacts` job

**Canonical sidecar names** (release convention, taskbook §1.2; `candidate-check.py` enforces these):

- extension-bearing leaves **replace** the extension: `Path(artifact).with_suffix(".sidecar.json")`:
  - `summrise-launch-<v>-<ch>.exe` → `summrise-launch-<v>-<ch>.sidecar.json` (same for `device`,
    `helper`; `summrise-console`/`summrise-shell` sidecars follow the same rule in the old union,
    which remains only for the v2.0.50 rollback window and is forbidden in a 2.1.0 candidate)
  - `SummriseSetup-<v>-<ch>.exe` → `SummriseSetup-<v>-<ch>.sidecar.json`
  - `SummriseDesktop-<v>-<ch>.zip` → `SummriseDesktop-<v>-<ch>.sidecar.json`
  - `release-<v>-<ch>.json` → `release-<v>-<ch>.sidecar.json`
  - `inventory.json` → `inventory.sidecar.json`
- extensionless Linux leaves **append**: `summrise-hub-<v>-<ch>-linux-x86_64` →
  `summrise-hub-<v>-<ch>-linux-x86_64.sidecar.json` (same for `broker`, `relay`).
- Old appended names (`*.exe.sidecar.json`, `*.zip.sidecar.json`, `*.json.sidecar.json`) are
  **not** canonical and fail `canonical_sidecar_names`; the nginx snippet union regex rejects them
  too.

Role names (default `--expected-roles launch,device,helper,desktop,hub,broker,relay,setup`):

- Windows artifacts: `summrise-launch-<v>-<ch>.exe`, `summrise-device-<v>-<ch>.exe`,
  `summrise-helper-<v>-<ch>.exe`, `SummriseSetup-<v>-<ch>.exe`; desktop:
  `SummriseDesktop-<v>-<ch>.zip`
- Linux artifacts: `summrise-hub-<v>-<ch>-linux-x86_64`, `summrise-broker-<v>-<ch>-linux-x86_64`,
  `summrise-relay-<v>-<ch>-linux-x86_64`

**Fallback shape (D3, only with recorded Lead approval): 6 roles / 18 assets** —
`--expected-roles launch,device,setup,hub,broker,relay` (no `helper`, no `desktop`; desktop and
helper ride inside Setup; Linux artifacts separately signed, same directory/inventory/`SHA256SUMS`).
Pass `--expected-count 18` to guard an accidental mismatch. The separate D16 option (omit `desktop`
only → 7 roles / 20 assets) is not the fallback; do not use either shape without the recorded
decision.

`summrise-console*` and `summrise-shell*` are always forbidden in a 2.1.0 candidate; any asset for a
role outside `--expected-roles` is an unexpected-role failure.

## Signing keys (per role, taskbook §1.2)

| Artifact / document | Sidecar must verify with |
|---|---|
| `summrise-launch-*`, `summrise-device-*`, `summrise-helper-*`, `SummriseDesktop-*`, `SummriseSetup-*` | **launcher** public key (`SUMMRISE_LAUNCHER_PUBKEY`) |
| `summrise-hub-*`, `summrise-broker-*`, `summrise-relay-*` (Linux) | **release** public key (`SUMMRISE_RELEASE_PUBKEY`) |
| `release-<v>-<ch>.json` sidecar, `inventory.json` sidecar, and the release document's internal signatures (`verify-document`) | **release** public key (`SUMMRISE_RELEASE_PUBKEY`) |

`candidate-check.py` runs `summrise-release verify-artifact` once per artifact sidecar with the
mapped key and `summrise-release verify-document` on the release document with the release key:

```
summrise-release verify-artifact --artifact A --sidecar S --public-key <launcher|release> \
    --version V --channel C
summrise-release verify-document --document release-<v>-<ch>.json --public-key <release> \
    --version V --channel C
```

The public keys are public, never secrets; pass them from release evidence (`SUMMRISE_LAUNCHER_PUBKEY`
/ `SUMMRISE_RELEASE_PUBKEY`), record the exact command/key map in the evidence `summary.signature_policy`.
`--release-cmd` defaults to `summrise-release` on `PATH` (pass a path when the pinned binary is not on
`PATH`). The pinned `summrise-release` binary must be the release-lane-pinned one; no trusted-CLI rebuild
is in scope here. Helper revision-9 signs Windows artifact sidecars with the launcher key (the split
above is the same one helper/verify must use; release lane owns that revision). `--skip-signature-check`
is an **offline-review escape hatch only**: it records the signature rows as SKIPPED and
`summary.signature_check = "skipped"`; never cite it as acceptance evidence.

## Run (Phase B, before any pointer advance)

```bash
TS=$(date -u +%Y%m%dT%H%MZ)
EV=/var/lib/summrise-hub/evidence
python3 scripts/deploy/candidate-check.py \
  --candidate-dir /home/zss/staging/candidate-2.1.0 \
  --version 2.1.0 --channel canary \
  --expected-roles launch,device,helper,desktop,hub,broker,relay,setup \
  --launcher-public-key "$SUMMRISE_LAUNCHER_PUBKEY" \
  --release-public-key "$SUMMRISE_RELEASE_PUBKEY" \
  --release-cmd /path/to/pinned/summrise-release \
  --pointer-url https://console.saisi.online/installers/release-canary.json \
  --previous-version 2.0.50 \
  --previous-pointer-sha <raw sha256 of the recorded 2.0.50 pointer> \
  --out "$EV/candidate-check-2.1.0-$TS.json"
```

Fallback invocation: `--expected-roles launch,device,setup,hub,broker,relay --expected-count 18` with
the same keys/pointer arguments.

- `--previous-version 2.0.50` is the current published pointer (`deploy/site-values.md`); confirm the
  pointer bytes/sha in the Phase 0 survey and pass `--previous-pointer-sha` so the gate also detects a
  pointer change during the candidate phase.
- `--pointer-file FILE` works with a saved pointer copy (offline review); `--skip-pointer-check` is for
  an offline pre-review only and is recorded as SKIPPED (never acceptance evidence).
- Missing/invalid public keys or an unresolvable `--release-cmd` are **usage errors (exit 2)** before any
  check runs; a verifier refusal is a FAIL row (exit 1).
- Exit codes: `0` all checks PASS (`CANDIDATE_OK N assets (R roles; signatures verified)`), `1` any FAIL
  (`CANDIDATE_FAIL`), `2` usage/IO. Evidence JSON: `schema`, `checks[]`, `expected_assets[]`,
  `summary.pointer`, `summary.signature_check`, `summary.signature_policy` (`launcher_roles`,
  `release_roles`, public keys, `release_cmd`, canonical invocation templates), `ok`.

## Checks performed

1. **asset_set** — every expected asset is present (canonical name table above).
2. **no_console_or_shell** — no `summrise-console*`/`summrise-shell*` anywhere.
3. **no_unexpected_role_assets** — no artifact for a role outside `--expected-roles`.
4. **canonical_sidecar_names** — no old appended sidecars (`*.exe.sidecar.json`, `*.zip.sidecar.json`,
   `release-*.json.sidecar.json`, `inventory.json.sidecar.json`).
5. **sha256sums** — `SHA256SUMS` parses as `<sha256>  <name>`, every listed file exists and matches,
   and every expected asset except `SHA256SUMS`/`READY` is covered.
6. **ready** — `READY` exists and is non-empty.
7. **inventory** — `inventory.json` decodes; names the expected assets or all roles; version matches
   when present.
8. **release_json** — `release-<v>-<ch>.json` decodes; `version`/`channel` match; the Windows device
   artifact exists and its sha256 equals the release document's `sha256`; `artifactUrl`, when present,
   points at that artifact.
9. **sidecars** — every `.sidecar.json` decodes; `version`/`channel`, when present, match.
10. **sidecar_signatures** — every artifact sidecar verifies through `summrise-release verify-artifact`
    with the per-role key in the table above (Windows roles → launcher; Linux roles → release; release
    document + inventory → release); the row detail records the key map and invocation template.
11. **release_doc_signatures** — `summrise-release verify-document` verifies the release document's
    internal signatures with the release key.
12. **pointer_untouched** — the pointer parses; its version is the previous release (not the
    candidate and not an unknown version); raw bytes match `--previous-pointer-sha` when given.

## Ordering and what happens next

1. Release lane builds/signs the candidate (Phase B) and produces the candidate directory/S4 evidence.
2. **Run `candidate-check.py` (above)** and save the report; fix the candidate or the release map and
   re-run on any FAIL. Do not advance the pointer while it fails.
3. Drills (Phase G/H) and acceptance (Phase I) use the candidate artifact; the pointer remains
   2.0.50 until then.
4. Phase J (release lane): S6 advances the pointer via CAS; run E1 (`curl $ORIGIN/installers/release-canary.json`
   → version 2.1.0, raw sha/bytes = S4, artifactUrl = v2.1.0/canary device exe) and E2/E3 (`verify-release.py`,
   mirror `SHA256SUMS` 22/22 or the approved 18/18 fallback, console URL 404, v2.0.50 mirror still
   16/16) immediately after.
5. After the pointer is 2.1.0, `candidate-check.py` **must fail** (`candidate-before-pointer violated`)
   — that is the intended post-advance signal; do not rerun it as an acceptance gate after S6.

## Evidence

`candidate-check-2.1.0-<TS>.json` (with `checks`, `summary.pointer`, `summary.signature_policy`),
`RELEASE.md` pins/E5/E6 (release/docs lanes), and `verify-release` evidence. `candidate-check
--skip-pointer-check` / `--skip-signature-check` rows are explicitly marked SKIPPED and must not be
cited as pointer-untouched or signature proof.
