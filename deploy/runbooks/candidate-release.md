# Candidate release gate (candidate before pointer)

`candidate-check.py` is the **deploy-side precondition/evidence gate** run between the signed candidate
build and the pointer advance (taskbook §3.1/§3.2, Phase B/J; B-11). It is read-only: it hashes the
candidate directory, parses its metadata, and does one GET of the public pointer (or reads a header
file). It never writes the candidate, the mirror or the pointer.

Ownership is split:

- **Release lane** owns the asset map/`ROLES`, finalizer (`finalize-release.py`), verifier
  (`verify-release.py`), signed sidecars, candidate mode and the pointer CAS (S4/S6, D3/D10/D16).
  This tool does **not** replace them; E2 runs the verifier, E1 checks the pointer after S6.
- **Deploy lane** (this tool) checks, before any pointer advance, that the candidate set is complete
  and internally consistent, contains no console/shell assets, and that the public pointer is still
  at the previous release.

Re-verify B-11 on the landed release tree before Phase B: if the role list, suffixes or candidate
mode changed, update `candidate-check.py --expected-roles`/the asset-name map and the fixture tests in
the same commit, or report the contradiction to Lead.

## Expected set

Default 8 roles / 22 assets (D3/D16):

- per role: the artifact + `.sidecar.json` (16)
- fixed 6: `release-<v>-<ch>.json` + `.sidecar.json`, `inventory.json` + `.sidecar.json`,
  `SHA256SUMS`, `READY`

Role names (default `--expected-roles launch,device,helper,desktop,hub,broker,relay,setup`):

- Windows: `summrise-launch-<v>-<ch>.exe`, `summrise-device-<v>-<ch>.exe`,
  `summrise-helper-<v>-<ch>.exe`, `SummriseSetup-<v>-<ch>.exe`; desktop:
  `SummriseDesktop-<v>-<ch>.zip`
- Linux; `summrise-hub-<v>-<ch>-linux-x86_64`, `summrise-broker-<v>-<ch>-linux-x86_64`,
  `summrise-relay-<v>-<ch>-linux-x86_64`
- Fallback shape (D3): `--expected-roles launch,device,helper,hub,broker,relay,setup` → 20 assets
  (Linux artifacts separately signed); `--expected-count` guards an accidental mismatch.
- `summrise-console*` and `summrise-shell*` are always forbidden in a 2.1.0 candidate; any asset for
  a role outside `--expected-roles` is an unexpected-role failure.

If the release lane's landed asset map uses different stems or names, stop (B-11) and update the
map/tests before using the gate; do not pass a wider `--expected-roles` just to silence a mismatch.

## Run (Phase B, before any pointer advance)

```bash
TS=$(date -u +%Y%m%dT%H%MZ)
EV=/var/lib/summrise-hub/evidence
python3 scripts/deploy/candidate-check.py \
  --candidate-dir /home/zss/staging/candidate-2.1.0 \
  --version 2.1.0 --channel canary \
  --expected-roles launch,device,helper,desktop,hub,broker,relay,setup \
  --pointer-url https://console.saisi.online/installers/release-canary.json \
  --previous-version 2.0.50 \
  --previous-pointer-sha <raw sha256 of the recorded 2.0.50 pointer> \
  --out "$EV/candidate-check-2.1.0-$TS.json"
```

- `--previous-version 2.0.50` is the current published pointer (`deploy/site-values.md`); confirm the
  pointer bytes/sha in the Phase 0 survey and pass `--previous-pointer-sha` so the gate also detects a
  pointer change during the candidate phase.
- `--pointer-file FILE` works with a saved pointer copy (offline review); `--skip-pointer-check` is for
  an offline pre-review only and is recorded as SKIPPED (never acceptance evidence).
- Exit codes: `0` all checks PASS (`CANDIDATE_OK N assets`), `1` any FAIL (`CANDIDATE_FAIL`), `2`
  usage/IO. Evidence JSON: `schema`, `checks[]`, `expected_assets[]`, `summary.pointer`, `ok`.

## Checks performed

1. **asset_set** — every expected asset is present.
2. **no_console_or_shell** — no `summrise-console*`/`summrise-shell*` anywhere.
3. **no_unexpected_role_assets** — no artifact for a role outside `--expected-roles`.
4. **sha256sums** — `SHA256SUMS` parses as `<sha256>  <name>`, every listed file exists and matches,
   and every expected asset except `SHA256SUMS`/`READY` is covered.
5. **ready** — `READY` exists and is non-empty.
6. **inventory** — `inventory.json` decodes; names the expected assets or all roles; version matches
   when present.
7. **release_json** — `release-<v>-<ch>.json` decodes; `version`/`channel` match; the Windows device
   artifact exists and its sha256 equals the release document's `sha256`; `artifactUrl`, when present,
   points at that artifact.
8. **sidecars** — every `.sidecar.json` decodes; `version`/`channel`, when present, match.
9. **pointer_untouched** — the pointer parses; its version is the previous release (not the
   candidate and not an unknown version); raw bytes match `--previous-pointer-sha` when given.

## Ordering and what happens next

1. Release lane builds/signs the candidate (Phase B) and produces the candidate directory/S4 evidence.
2. **Run `candidate-check.py` (above)** and save the report; fix the candidate or the release map and
   re-run on any FAIL. Do not advance the pointer while it fails.
3. Drills (Phase G/H) and acceptance (Phase I) use the candidate artifact; the pointer remains
   2.0.50 until then.
4. Phase J (release lane): S6 advances the pointer via CAS; run E1 (`curl $ORIGIN/installers/release-canary.json`
   → version 2.1.0, raw sha/bytes = S4, artifactUrl = v2.1.0/canary device exe) and E2/E3 (`verify-release.py`,
   mirror `SHA256SUMS` 22/22, console URL 404, v2.0.50 mirror still 16/16) immediately after.
5. After the pointer is 2.1.0, `candidate-check.py` **must fail** (`candidate-before-pointer violated`)
   — that is the intended post-advance signal; do not rerun it as an acceptance gate after S6.

## Evidence

`candidate-check-2.1.0-<TS>.json` (with `checks` and `summary.pointer`), `RELEASE.md` pins/E5/E6
(release/docs lanes), and `verify-release` evidence. `candidate-check --skip-pointer-check` output is
explicitly marked and must not be cited as pointer-untouched proof.
