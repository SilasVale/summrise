# Finalizing a release: from release candidate to channel pointer

[`RELEASE.md`](RELEASE.md) covers building and publishing bytes to the canary mirror. This document
covers the other half: the GitHub release lane that takes an already-built, signed **release candidate
(RC)** through independent verification, publication, the pointer compare-and-swap (CAS), the operator
window, the soak and the evidence pack.

It is written from the scripts that actually run the lane - `scripts/finalize-release.py`,
`scripts/stage-release-bundle.py`, `scripts/verify-release.py` and `scripts/verify-release.sh`. Every
flag below was read from those scripts' `--help` output; if a script changes, re-read its `--help`
before copying a command. The finalizer's source is short enough to read: the authority precheck is
`precheck_authority` (L106-116) and `validate_authority` (L118-125), and the executed sequence is
`run` (L341-399).

The 2.1.0 lane adds **candidate-before-pointer** (D10): the candidate phase verifies the draft, writes
the exact verified bytes to a local candidate directory, and proves the public channel pointer is
still the previous release — without staging, publishing or moving anything. Acceptance and the
rollback drills run on that candidate; S4 then runs once after acceptance. The legacy 2.0.x sequence
(S3 → S4) remains below; 2.1.0 inserts S3c between them and adds the hub verifier mode in S6.

**Current asset set (R1, 2.1.0).** R1 completes the console-free 2.1.0 release shape: the
**8-role / 22-asset** set. The eight roles are `launch`, `device`, `helper`, `desktop`, `hub`,
`broker`, `relay` and `setup`; each role's artifact plus its `.sidecar.json` makes 16 role leaves,
and the 6 fixed leaves are `release-<v>-<ch>.json` + sidecar, `inventory.json` + sidecar,
`SHA256SUMS` and `READY`. Windows roles are `summrise-launch|device|helper-<v>-<ch>.exe`,
`SummriseSetup-<v>-<ch>.exe` and `SummriseDesktop-<v>-<ch>.zip`; the Linux roles are extensionless
`summrise-hub|broker|relay-<v>-<ch>-linux-x86_64`, built natively in the `linux-artifacts` job.
The Electron desktop payload and the native helper are standalone assets **and** travel inside
`SummriseSetup`, so one install still brings them; there is **no `summrise-shell-*` and no
`summrise-console-*` asset or role** (`--forbid-retired-roles` refuses both). R1 pins helper
revision-9 (`49479614e46da554677f73f03d9789f7c98d4a7351f8bb4b51114a38a9df5486`, 19,615 bytes,
2026-12-17) and the copy-2 trusted CLI (`699b0763…`, 1,229,752 bytes), and pins six release-source
files (the release entry's `main.rs`/`commands.rs` split is covered; `.gitattributes` keeps all
seven pinned paths LF). The rev-9 helper path is hardcoded in `finalize_validate/core.rs` and
`scripts/finalize-release.py`:
`/home/zss/summrise-product/.superpowers/sdd/continuation-cad0a3a9/full-product-ui-refactor/a3-redesign/continuation-e7a56696/release-bundle-prep/revision-9/helper/stage-release-bundle.py`.
It is gitignored, so a clean host must restore the byte-identical repo copy
`scripts/stage-release-bundle.py` to that exact path (mode 555), verify sha256
`49479614…5486` and 19,615 bytes, and keep it immutable; a host backup is
`/mnt/build/r1-revision-9-helper/stage-release-bundle.py`. Do not edit rev-9 — a change needs a new
revision. The pre-C5e P2 interim was the
4-role / 14-asset set (console retained), C5e was the interim 3-role / 12-asset set, and the legacy
2.0.x records below keep their historical 16 assets (console + shell). Deploy D3 accepts 8/22 and
the 6-role / 18-asset fallback (`launch,device,setup,hub,broker,relay`); D16 accepts 7/20 with
`desktop` omitted (hub/broker/relay/helper retained; separate, unselected option). Rollback pointer:
the previous signed 2.0.x release (its installer and assets stay
on the mirror); the executor procedure is `final-deploy` §6 phase 7/§8.2 and the rollback evidence is
pinned by `--rollback-manifest` below.

## Notation

```bash
VERSION=2.0.50; CHANNEL=canary; TAG=v$VERSION
REPO=SilasVale/summrise
WT=/home/zss/summrise-product   # main worktree at $MAIN; see the note below
E=/home/zss/summrise-product/.superpowers/sdd/round36-release        # local evidence root (never published)
EV=$E/evidence-$VERSION
CFG=$E/finalize-config-$VERSION.json
LOCK=$E/finalize-publish.lock
FREEZE=/home/zss/summrise-product/.superpowers/sdd/release-freeze.json   # merge-freeze lock
FIN=$WT/scripts/finalize-release.py
MAIN=$(git -C "$WT" rev-parse origin/main)
ARTIFACT_BASE=https://console.saisi.online/installers/releases/$TAG/$CHANNEL
POINTER=https://console.saisi.online/installers/release-$CHANNEL.json
RELAY=socks5h://127.0.0.1:1081        # tailnet SOCKS relay for git, when direct TLS fails
# never print this, never put it in argv or a log:
TOKEN=$(sed -n 's|https://[^:]*:\([^@]*\)@github.com|\1|p' ~/.git-credentials | head -1)
ghapi(){ p=$1; shift; curl -fsS -H "Authorization: Bearer $TOKEN" \
  -H 'Accept: application/vnd.github+json' "https://api.github.com$p" "$@"; }
```

> **Note:** The Notation block above uses the 2.0.50 instance values (`VERSION=2.0.50`, `WT` = the
> main worktree). For the next release, set `VERSION` to the Lead-approved version and point `WT` at
> the actual clean release worktree — the main worktree above, or a fresh worktree created at `$MAIN`
> — and verify `HEAD == origin/main` and a clean status (S0) before running any step. Do not copy
> these instance values into the next release.

`E/` is local draft evidence, not part of the published docs tree (the same convention as the release
records in `RELEASE.md`). The finalizer reads the token from `~/.git-credentials` in-process; nothing in
this procedure passes it on a command line.

## Rules that apply to every step

### HOLD first

`finalize-release.py` is HOLD by default. Without `--execute`, or when the config's `go` is not `true`,
it runs only the authority precheck and prints:

```
{"state": "HOLD", "executed": false}
```

with exit code 0. HOLD does **not** validate the config, the draft assets, the evidence root, the
mapping or the publication lock - a probe with a nonexistent evidence directory and a bogus
`--config-sha256` still returns HOLD 0. A HOLD pass is a necessary gate, never permission to publish:
it only proves that the authority tuple it was given is not stale. Run the HOLD form first at every
step, and if it refuses, fix the tuple - do not reach for `--skip-authority-precheck`, which is for
offline rehearsal only.

### The authority tuple

The one identity every gate repeats:

```
main == tag(peeled) == source_sha == draft.target_commitish
```

- `main` is the tip of `main` at the freeze; `tag(peeled)` is `git rev-parse $TAG^{}`; `source_sha` is
  the frozen source; `draft_target` is the draft release's `target_commitish`.
- The finalizer checks it before any asset download (configured pins, `precheck_authority`), again
  after the draft download, and twice during finalize against live GitHub snapshots
  (`validate_authority`). It also pins the CI run (`main`, `ci.yml`, push, attempt-1 success) and the
  installer run (`$TAG`, `installer.yml`, push or dispatch, success) to the same source SHA.
- Incomplete tuple: `release-finalizer: authority tuple main` (then `tag`, then `draft_target`).
  Stale tuple: `release-finalizer: stale authority tuple: main/tag/source SHA differs: main=… tag=…
  source=… draft_target=…; refusing before any asset download`.
- **Do not push or merge to `main` between tagging and the pointer CAS.** A docs-only PR is still a
  push. Merge docs after the pointer is finalized (S10).

### Exactly once

The draft phase and the finalize phase each run **once**. A second invocation must be refused, never
retried or resumed. The finalize phase sets `draft=false` (irreversible) and moves the pointer.

### No pointer edits, no lock deletion, no tag rewrite

The pointer is CAS-managed. Never hand-edit it, never delete a live publication lock, never delete or
re-push a tag, never `sc start` a device service and call it a rollback. A refusal is a stop, not a
retry.

### Evidence first, then GO

Each step writes its evidence to `$EV`, the Lead reads it, and only then does the next step run. The
finalizer's receipt directory is `$EV/release-final-<random>/` (mode 0700), one file per observation:
`authority-before.json`, `authority-after-download.json`, `draft-verified.json`, `mirror-stage.json`,
`same-host-files.json`, `same-host-revocations.json`, `authority-before-publish.json`, `publish.json`,
`public-asset-source.json`, `authority-public.json`, `pointer-promote.json`, `pointer-public.json`,
`result.json`; a refusal writes `failure.json`.

### The merge freeze is an enforced lock

The 2.0.48/2.0.49 retrospective found the freeze was advisory: other lanes kept merging while the
release waited, `main` moved eight times in 90 minutes, and a merge after the tag made
`main != tag(peeled)`, which the finalizer refuses. `scripts/release-freeze.sh` turns the notice into
a checked lock that every merge lane and merge script honors before merging:

```bash
scripts/release-freeze.sh begin "$MAIN" "$VERSION" --reason "release $VERSION"
scripts/release-freeze.sh status          # frozen sha, version, age, stale flag
scripts/release-freeze.sh guard           # merge lanes: exit 75 while frozen, 0 otherwise
scripts/release-freeze.sh end             # Lead only, after the pointer CAS is verified
```

The order is **freeze -> tag -> finalize -> pointer CAS -> end**. From `begin` until `end` no PR is
merged and no commit is pushed to `main` - a docs-only PR is still a push. The docs PR (S10) waits
for `end`.

- `begin` refuses if a freeze is already active or if a publication lock
  (`$LOCK`/`finalize-publish.lock`) exists; it records the full 40-hex frozen sha, the version, the
  start time and the owner as JSON.
- `guard` exits 75 (`EX_TEMPFAIL`) while frozen and fails closed on an unreadable or foreign lock, so
  a corrupt lock blocks merges instead of allowing them.
- `status` reports the frozen sha, version and age. A freeze older than
  `RELEASE_FREEZE_STALE_AFTER` (default 6 h) is reported as `stale: true` - it is never auto-cleared,
  because a stale freeze still means the release is mid-flight and only the Lead can decide to lift
  it.
- `end` is the Lead's explicit action; `--sha` verifies it ends the expected freeze, and it refuses
  while a finalize lock is live (`--force` only on an explicit Lead decision).
- The lock lives in the main worktree's `.superpowers/sdd/` (gitignored), so all worktrees of the
  checkout share it. `RELEASE_FREEZE_LOCK`, `RELEASE_FINALIZE_LOCK` and `RELEASE_FREEZE_ROOT`
  override the paths for a different evidence root.

## The procedure at a glance

| step | gate | ends when |
|---|---|---|
| S0 | RC ready | tag, installer run, 22-asset 2.1.0 draft (12 for the C5e interim, 14 for the pre-C5e P2 interim, 16 for a legacy 2.0.x cut), CI attempt-1 green, pointer anchor recorded |
| S1 | authority receipts | `AUTHORITY: … agree for $MAIN` |
| S2 | config + HOLD | config pinned, HOLD prints `executed:false` |
| S3 | draft phase | `DRAFT_VERIFIED`, `published:false` |
| S3c | candidate phase (2.1.0, D10) | `CANDIDATE_VERIFIED`, candidate files written, `pointer_unchanged:true`; acceptance/drills use the candidate; **no stage/publish/promote** |
| S4 | finalize phase | `PUBLISHED_DELIVERED_AND_POINTER_VERIFIED`, `pointer_last:true` |
| S5 | negative probe | second finalize refused, pointer unchanged |
| S6 | public verifier | 41 PASS / 0 FAIL, wrapper ok |
| S7 | operator window | hub entry, devices and wire matrix green |
| S8 | soak | SOAK-GREEN matrix, no pointer drift |
| S9 | evidence pack | pack verified, masking clean |
| S10 | docs and record | release record merged, round record written |

## S0 · RC ready (read-only)

The RC is ready when an annotated tag has triggered the installer workflow and a 22-asset 2.1.0 draft exists (12
for the C5e interim, 14 for the pre-C5e P2 interim, 16 for a legacy 2.0.x cut). This
step re-reads all of it live; any new push to `main` voids the CI run.

```bash
cd "$WT"
git fetch origin main
MAIN=$(git rev-parse origin/main); echo "MAIN=$MAIN"
test "$(git rev-parse HEAD)" = "$MAIN" && echo "worktree at main"
test -z "$(git status --porcelain)" && echo "clean"
test "$(git rev-parse "$TAG^{}")" = "$MAIN" && echo "tag peeled to main"
test ! -e "$LOCK" && echo "lock absent"
ghapi "/repos/$REPO/pulls?state=open" | jq 'length'
ghapi "/repos/$REPO/actions/workflows/ci.yml/runs?head_sha=$MAIN&event=push" \
  | jq -r '.workflow_runs[0] | [.id,.run_attempt,.status,.conclusion] | @tsv'
ghapi "/repos/$REPO/actions/workflows/installer.yml/runs?head_branch=$TAG" \
  | jq -r '.workflow_runs[0] | [.id,.run_attempt,.status,.conclusion] | @tsv'
ghapi "/repos/$REPO/releases?per_page=100" \
  | jq -r --arg t "$TAG" '.[] | select(.tag_name==$t) | [.id,.draft,.target_commitish] | @tsv'
curl -fsS "$POINTER" -o /tmp/ptr.json
wc -c < /tmp/ptr.json; sha256sum /tmp/ptr.json; jq -r .version /tmp/ptr.json
POINTER_PREV=$(sha256sum /tmp/ptr.json | cut -d' ' -f1); echo "POINTER_PREV=$POINTER_PREV"
```

**Expected** `MAIN=<sha>`, `worktree at main`, `clean`, `tag peeled to main`, `lock absent`, `0` open PRs; one
CI run `attempt 1 completed success`; one installer run `attempt 1 completed success`; one release
`<DRAFT_ID> true <MAIN>`; pointer bytes (605 for the current format), version of the previous release,
and a raw sha256.

**Verify** `MAIN == git rev-parse "$TAG^{}"`; `jq -r .target_commitish` of the draft equals `MAIN`;
the pointer's raw sha256 is `POINTER_PREV` - never the `sha256` field inside the document.

**Rollback** none: the step changes nothing. Record `MAIN`, `CI_RUN_ID`, `INSTALLER_RUN_ID`, `DRAFT_ID`
and `POINTER_PREV` in your shell or the run ledger.

## S1 · Authority receipts

`stage-release-bundle.py authority` compares the API receipts with each other and with the signed
inventory. It accepts JSON files, not values.

```bash
mkdir -p "$EV/authority"
ghapi "/repos/$REPO/commits/main"        > "$EV/authority/main.json"
ghapi "/repos/$REPO/commits/$TAG"        > "$EV/authority/tag.json"
ghapi "/repos/$REPO/actions/runs/$CI_RUN_ID"        > "$EV/authority/ci-run.json"
ghapi "/repos/$REPO/actions/runs/$INSTALLER_RUN_ID" > "$EV/authority/installer-run.json"
ghapi "/repos/$REPO/releases/$DRAFT_ID"  > "$EV/authority/draft-release.json"
python3 -B "$WT/scripts/stage-release-bundle.py" authority \
  --main "$EV/authority/main.json" --tag-receipt "$EV/authority/tag.json" \
  --ci "$EV/authority/ci-run.json" --installer "$EV/authority/installer-run.json" \
  --inventory "$EV/draft/leaves/inventory.json" \
  --source-sha "$MAIN" --checkout-sha "$(git -C "$WT" rev-parse HEAD)" \
  --tag "$TAG" --version "$VERSION" --channel "$CHANNEL" \
  --installer-run-id "$INSTALLER_RUN_ID"
```

**Expected** exit 0 and

```
AUTHORITY: checkout/main/tag/CI/installer/inventory agree for <MAIN>
```

**Verify** the tuple by hand, because the script trusts the files you saved:

```bash
jq -r .sha "$EV/authority/main.json" "$EV/authority/tag.json"
jq -r .head_sha "$EV/authority/ci-run.json" "$EV/authority/installer-run.json"
jq -r .target_commitish "$EV/authority/draft-release.json"
# all five lines must be $MAIN
```

Optional `--release-before/--release-after/--bundle` additionally requires normalized draft snapshots
(`isDraft`, `tagName`, `assets[{name,id,size}]`); they must be given all together or not at all.

**Rollback** none: read-only.

## S2 · Config, HOLD smoke and the HOLD gate

The config is built offline by the checked-in `$WT/scripts/build-finalize-config.py` (it reads the
trusted pins and validators from `$FIN`; it fetches nothing). Its only writes are `$CFG` and
`$CFG.sha256`. Create the release-source-root worktree first: the finalizer verifies that the
trusted bundle's source pins are readable from it.

```bash
RSR=$WT-finalize
git -C "$WT" worktree add --detach "$RSR" "$MAIN"
test -d "$RSR" && echo "RSR ready"

# normalize the draft assets to 22 rows (2.1.0 set; 12 C5e interim, 14 pre-C5e P2, 16 legacy 2.0.x) carrying sha256 (the API calls it digest):
mkdir -p "$EV/draft"
jq '[.assets[] | {id, name, size, state, sha256:(.digest | sub("^sha256:"; ""))}]' \
  "$EV/authority/draft-release.json" > "$EV/draft/draft-assets.json"
test "$(jq length "$EV/draft/draft-assets.json")" = 22 && echo "22 asset rows"

INVENTORY_SHA256=$(sha256sum "$EV/draft/leaves/inventory.json" | cut -d' ' -f1)
LAUNCHER_PUBKEY=<verified launcher public key>; RELEASE_PUBKEY=<verified release public key>
POINTER_PATH=<production channel pointer path>   # the file $POINTER serves; outside the artifact root
python3 -B "$WT/scripts/build-finalize-config.py" --finalizer "$FIN" \
  --version "$VERSION" --tag "$TAG" --source-sha "$MAIN" --channel "$CHANNEL" \
  --authority-from-source-sha \
  --release-id "$DRAFT_ID" --ci-run-id "$CI_RUN_ID" --installer-run-id "$INSTALLER_RUN_ID" \
  --inventory "$EV/draft/leaves/inventory.json" --inventory-sha256 "$INVENTORY_SHA256" \
  --assets "$EV/draft/draft-assets.json" --sha256-map "$EV/draft/leaves/SHA256SUMS" \
  --launcher-public-key "$LAUNCHER_PUBKEY" --release-public-key "$RELEASE_PUBKEY" \
  --pointer-previous "$POINTER_PREV" --pointer-path "$POINTER_PATH" \
  --publication-lock "$LOCK" --receipt "$E/mapping-receipt-2.0.50.json" \
  --checkout "$WT" --release-source-root "$RSR" \
  --check-mapping --config "$CFG" --config-sha256-out "$CFG.sha256"
```

**Expected** one JSON line with `"state":"CONFIG_BUILT"`, the config path and bytes, its
`config_sha256`, and `"checks":["trusted_pins","generator_crosschecks","validate_config",
"validate_mapping"]`.

`--authority-from-source-sha` pins the authority tuple the finalizer reads
(`authority.{main_sha,tag_sha,draft_target_commitish}`) to `$MAIN`; S1 already proved main,
tag(peeled) and the draft target agree. Verify it rather than editing the config by hand, and confirm
the sidecar still matches the final raw bytes - it is just 64 hex and a newline:

```bash
jq --arg m "$MAIN" -e '.authority == {main_sha:$m, tag_sha:$m, draft_target_commitish:$m}' \
  "$CFG" >/dev/null && echo "authority pinned"
test "$(sha256sum "$CFG" | cut -d' ' -f1)" = "$(cat "$CFG.sha256")" && echo "sidecar matches"
grep -c 'TODO:' "$CFG" || true; grep -c 'TBD-' "$CFG" || true   # both 0 (count both spellings)
python3 -m json.tool "$CFG" >/dev/null && echo "json ok"
jq -r '[.authority.main_sha,.authority.tag_sha,.source_sha,.authority.draft_target_commitish]|unique|length' "$CFG"   # 1
```

The artifact root comes from the mapping receipt; `--artifact-root` supplies it when the receipt
carries none and must agree with the receipt when the receipt carries one. The publication lock is
outside the public artifact root by contract: the builder refuses a lock inside the artifact root
whenever a mapping block is built, and the finalizer re-checks it before the finalize phase takes
the lock.

The HOLD gate (no `--execute`; never `--skip-authority-precheck`):

```bash
python3 -B "$FIN" --config "$CFG" --config-sha256 "$(cat "$CFG.sha256")" --evidence "$EV"
```

**Expected** exactly

```
{"state": "HOLD", "executed": false}
```

exit 0.

**Verify** HOLD checked only the configured tuple. If it prints `release-finalizer: authority tuple
tag` (incomplete) or the stale-tuple line, fix the config - do not bypass.

Optional local bundle pre-check, on a **copy** (a failed `verify` deletes `READY` from `--out`):

```bash
cp -a "$EV/draft/leaves" "$EV/draft/verify-copy"
python3 -B "$WT/scripts/stage-release-bundle.py" verify \
  --signer "$SIGNER" --out "$EV/draft/verify-copy" \
  --version "$VERSION" --channel "$CHANNEL" --source-sha "$MAIN" \
  --mirror "$ARTIFACT_BASE" \
  --launcher-pubkey "$LAUNCHER_PUBKEY" --release-pubkey "$RELEASE_PUBKEY" \
  --release-source-root "$RSR"
```

**Expected** `READY: complete signed bundle verified for source <MAIN>`.

**Rollback** the config is the only write; fix inputs and rebuild (never edit a pin by hand).

## S3 · Draft phase, exactly once

Flip `go` only on an explicit Lead GO, after the last HOLD, and re-pin the sidecar:

```bash
jq '.go = true' "$CFG" > "$CFG.tmp" && mv "$CFG.tmp" "$CFG"
sha256sum "$CFG" | cut -d' ' -f1 > "$CFG.sha256"; CONFIG_SHA256=$(cat "$CFG.sha256")
mkdir -p "$EV/receipts"
python3 -B "$FIN" --config "$CFG" --config-sha256 "$CONFIG_SHA256" --evidence "$EV" \
  --execute --phase draft | tee "$EV/receipts/execute-draft-$VERSION.log"
```

Always pass `--phase` explicitly: the argparse default is `draft`, but the intent should never be
implicit.

**Expected** a JSON line with `"state": "DRAFT_VERIFIED"`, `"published": false` and the evidence
directory. The finalizer downloaded all 22 draft assets (12 for the C5e interim, 14 for pre-C5e P2, 16 for legacy 2.0.x), verified the trusted helper and native
signatures, and re-checked the authority tuple after the download.

**Verify**

```bash
RECEIPT_DIR=$(ls -dt "$EV"/release-final-* | head -1); echo "$RECEIPT_DIR"
jq . "$RECEIPT_DIR/draft-verified.json"
jq -r '.inventory.sha256' "$RECEIPT_DIR/draft-verified.json"   # == config inventory_sha256
```

**Rollback** none needed: the phase is read-only against GitHub; the receipt directory is new. A
refusal is a STOP - read `failure.json`, fix the cause, and ask the Lead for a new GO.

## S3c · Candidate phase (2.1.0 default, before the pointer; D10)

The pointer CAS is irreversible and devices are forward-only, so acceptance, Drill A and Drill B run
**before** any mirror stage or pointer move. `--phase candidate` downloads and verifies the draft
exactly as the draft phase does, requires a complete `pointer_previous` `{sha256,bytes}` pin in the
config, and proves the live public pointer still hashes to it. It then copies the verified draft
bytes to a fresh `--candidate-out` directory (0600 files, 0700 directory) and records the rollback
evidence. It never acquires the publication lock, never calls the mirror adapter, never publishes,
never stages and never writes the pointer; the mirror's `atomic_new` stage target is untouched, so
S4 can still stage exactly once after acceptance.

```bash
CANDIDATE="$EV/candidate-$VERSION"
# Optional but recommended: the previous release's recorded SHA256SUMS (2.0.50 = 16 leaves) for
# the rollback evidence; it is pinned in the receipt and never fetched or edited here.
PREV_SUMS="$E/previous-2.0.50-SHA256SUMS"
python3 -B "$FIN" --config "$CFG" --config-sha256 "$CONFIG_SHA256" --evidence "$EV" \
  --execute --phase candidate --candidate-out "$CANDIDATE" \
  --rollback-manifest "$PREV_SUMS" \
  | tee "$EV/receipts/execute-candidate-$VERSION.log"
```

**Expected** one JSON line:

```json
{"assets": 22, "candidate_dir": ".../candidate-2.1.0", "evidence": ".../release-final-...",
 "pointer_unchanged": true, "published": false, "state": "CANDIDATE_VERIFIED"}
```

(`assets` is the release's role/asset count: 22 for the current 8-role 2.1.0 set, 12 for the C5e interim 3-role set, 14 for the pre-C5e P2 4-role interim, 16 for legacy 2.0.x.)

The evidence directory holds `candidate-verified.json` (`state`, `published:false`, `assets`,
`candidate_dir`, `inventory`, `pointer_previous`, `pointer_unchanged:true`, `pointer` proof,
`files` pins, and `rollback` when requested), `pointer-unchanged.json`, and
`rollback-manifest.json` when `--rollback-manifest` is given. The candidate directory's file set and
byte pins equal the verified draft; the pointer bytes are unchanged.

**Verify**

```bash
RECEIPT_DIR=$(ls -dt "$EV"/release-final-* | head -1); echo "$RECEIPT_DIR"
jq . "$RECEIPT_DIR/candidate-verified.json"
jq -r '.state, .published, .pointer_unchanged, .assets' "$RECEIPT_DIR/candidate-verified.json"
test "$(find "$CANDIDATE" -maxdepth 1 -type f | wc -l)" = "$(jq -r '.assets' "$RECEIPT_DIR/candidate-verified.json")"
curl -fsS "$POINTER" | sha256sum          # still equals POINTER_PREV
```

**Properties and refusals** (all fixture-tested): a second candidate run with a new directory is
read-only and returns the same state; an existing non-empty `--candidate-out` is refused without
deleting anything; a candidate directory inside the mirror artifact root or containing the pointer
path is refused; a pointer that moved since S0 refuses with `candidate-before-pointer violated` and
writes no candidate bytes; an absent/incomplete `pointer_previous` pin or a malformed rollback
SHA256SUMS is refused; a `go:false`/non-`--execute` invocation is HOLD and downloads nothing;
`--candidate-out`/`--rollback-manifest` are refused on other phases. A candidate run never leaves a
mirror/version directory, a publication lock, a `publish.json` or a moved pointer.

**Acceptance**: Phase C/E/G/H/I and Drill A/B install the candidate artifacts (hub binary + sidecar,
Setup, etc.) from the candidate directory (or the CI draft bytes it was verified from). The pointer
stays at the previous release; no public mirror version directory exists yet.

**Rollback evidence**: `--rollback-manifest` pins the previous version's `SHA256SUMS` (sha256,
bytes, file list) in `candidate-verified.json` without fetching it; the operator keeps that version's
directory and `SummriseSetup-<previous>-canary.exe` on the mirror until the rollback window closes
(D11/D20). `verify-release.py --previous-version 2.0.50 --previous-sha256sums FILE
--previous-base-url URL` (S6) re-proves the old directory still serves its exact manifest, every
listed leaf, and `READY`. Rollback execution/kit verification remains deploy-lane
(`verify-rollback-kit.py`, `backup-console-host.ps1`, `restore-console-host.ps1`,
`deploy-hub.sh --rollback`); the release lane never edits the pointer to roll back.

**Rollback of the step itself** none needed: no mirror/GitHub/pointer state is written. On a
refusal, read `failure.json`; fix the pointer drift or inputs and get a fresh Lead GO. Do **not**
run S4 until acceptance is green; do not reuse a candidate directory across runs.

## S4 · Finalize phase: publish and the pointer CAS, exactly once

Re-anchor the pointer immediately before, and confirm no lock:

```bash
curl -fsS "$POINTER" -o /tmp/ptr-g6.json
test "$(sha256sum /tmp/ptr-g6.json | cut -d' ' -f1)" = "$POINTER_PREV" && echo "pointer still previous"
test ! -e "$LOCK" && echo "lock absent"
```

Run under a long timeout or as a managed background job - the 2.0.47 finalize outlived a 900 s wrapper
during public-asset re-verification:

```bash
python3 -B "$FIN" --config "$CFG" --config-sha256 "$CONFIG_SHA256" --evidence "$EV" \
  --execute --phase finalize | tee "$EV/receipts/execute-finalize-$VERSION.log"
```

**Expected**

```json
{"evidence": "<$EV/release-final-…>", "pointer_last": true, "state": "PUBLISHED_DELIVERED_AND_POINTER_VERIFIED"}
```

(key order is `sort_keys`; the values are what matter.)

**Verify** the receipts, in this order:

```bash
RECEIPT_DIR=$(ls -dt "$EV"/release-final-* | head -1)
jq . "$RECEIPT_DIR/publish.json"           # {"draft":false,"id":<DRAFT_ID>}
jq . "$RECEIPT_DIR/pointer-promote.json"   # promoted:true, previous_sha256==$POINTER_PREV, the new sha256
jq . "$RECEIPT_DIR/pointer-public.json"    # status 200, redirects 0, bytes and sha256 of the live pointer
jq -r '.state, .pointer_last, (.files|length)' "$RECEIPT_DIR/result.json"   # … true 22 (2.1.0; 12 C5e, 14 P2, 16 legacy)
curl -fsS "$POINTER" | sha256sum           # == pointer-promote.json .sha256
```

The pointer CAS is the finalizer's own `MirrorClient.promote`: the expected previous value is
`pointer_previous` from the config (`$POINTER_PREV`), the frozen adapter takes an exclusive lock and
swaps only if the live pointer still hashes to it. A changed pointer is a refusal, not a retry.

**Rollback** the pointer is not rollback-able and `draft=false` is irreversible; devices are
forward-only. If the CAS refused, read `failure.json`, re-GET the pointer, rebuild the config and get
the Lead to re-authorize. If the process died after publish but before the pointer move, recover only
through the finalizer's own `MirrorClient.promote` path and follow the 2.0.47 lesson in
[`MAINTENANCE.md`](MAINTENANCE.md) - never hand-edit the pointer, never delete a live lock.

## S5 · The second finalize must be refused

A negative test, not a retry: run it only after S4's receipts are recorded, with Lead GO.

```bash
python3 -B "$FIN" --config "$CFG" --config-sha256 "$CONFIG_SHA256" --evidence "$EV" \
  --execute --phase finalize; echo "rc=$?"
PROBE_DIR=$(ls -dt "$EV"/release-final-* | head -1)
jq . "$PROBE_DIR/failure.json"
curl -fsS "$POINTER" | sha256sum
```

**Expected** `rc=1`; `failure.json` with `"state":"STOPPED"`, a reason such as
`release identity/state differs`, `"no_old_files_deleted":true` and `"pointer_unchanged":true`; the
pointer sha unchanged from S4. **Never a third invocation.**

## S6 · Public verifier

The manifest is per release (`version`, `tag`, `channel`, `source_sha`, `pointer_sha256`,
`pointer_bytes`, asset rows — 22 for the current 8-role 2.1.0 set, 12 for the C5e interim,
14 for the pre-C5e P2 interim, 16 for legacy 2.0.x, optionally `roles`); the release lane derives it from the draft. With the manifest ready:

```bash
mkdir -p "$EV/verify"
GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=http.proxy GIT_CONFIG_VALUE_0="$RELAY" \
python3 "$WT/scripts/verify-release.py" --version "$VERSION" \
  --manifest "$E/verify-manifest-$VERSION.json" \
  --pointer-previous "$POINTER_PREV" --timeout 300 --retries 3 \
  --out "$EV/verify/verify-release-$VERSION-evidence.json" \
  | tee "$EV/verify/verify-release-$VERSION-run.log"

bash "$WT/scripts/verify-release.sh" "$VERSION" \
  --mirror "$ARTIFACT_BASE" --console https://console.saisi.online --console-version "$VERSION"
```

For the **2.1.0 hub origin** (the default count is 22; the C5e interim was 12 and the pre-C5e P2
interim was 14; a legacy 2.0.x manifest carries `roles`/`--expected-count 16`; the 2.1.0 manifest
carries `roles` or `--expected-count 22`):

```bash
python3 "$WT/scripts/verify-release.py" --version "$VERSION" \
  --manifest "$E/verify-manifest-$VERSION.json" \
  --hub-url https://console.saisi.online --forbid-retired-roles \
  --pointer-previous "$POINTER_PREV" --timeout 300 --retries 3 \
  --previous-version 2.0.50 --previous-sha256sums "$NOW_PREV_SUMS" \
  --out "$EV/verify/verify-release-$VERSION-evidence.json" \
  | tee "$EV/verify/verify-release-$VERSION-run.log"

bash "$WT/scripts/verify-release.sh" "$VERSION" \
  --mirror "$ARTIFACT_BASE" --hub https://console.saisi.online
```

`--hub-url`/`--origin-url` asserts the hub's `/health` is 200 JSON with `status=ok`,
`version=$VERSION`, `role=hub`, `scope=hub`, and the page meta is `$VERSION`; the actual health JSON
is recorded in the evidence `inputs`. `--forbid-retired-roles` fails if any `summrise-shell*` asset
is listed (`summrise-shell*` and `summrise-console*` are both refused after C5e). `--expected-count` (or a manifest `expected_count`/`roles`) sets
the required asset count; `--console-url` remains the legacy 2.0.x mode (health `/health` + page meta
only) and is mutually exclusive with `--hub-url`. `--previous-version` + `--previous-sha256sums`
(+ optional `--previous-base-url`) proves the previous versioned directory is still intact for
rollback. `verify-release.sh --hub` performs the same hub health/page checks; `--console` remains
legacy (`--console-version` is legacy-only).

`$RELAY` is the tailnet SOCKS relay described in `RELEASE.md` §"When GitHub's TLS endpoint drops";
public HTTP stays direct.

**Expected** `TOTAL <N> PASS / 0 FAIL   VERDICT=PASS` plus `EVIDENCE_JSON <path>` (41 for the legacy
2.0.x set; the 2.1.0 count includes the hub checks, each of the 22 assets, and the rollback rows);
the wrapper prints `verify-release: ok`.

**Verify** the pointer names this version, every leaf hashes to its published digest,
`SHA256SUMS`/`READY` agree, the tag object differs from its peeled commit and the peeled commit is
`source_sha`, and the hub `/health` (`status=ok`, `role=hub`, `scope=hub`) and page meta are
`$VERSION` (after S7); with `--previous-version`, the old directory's SHA256SUMS/leaves/READY are
intact.

**Rollback** none: read-only. A FAIL is a STOP; do not weaken a check.

## S7 · Operator window: hub entry, devices, wire

This is the human-gated half. For the 2.1.0 hub the operator window follows the pinned M6
procedures: [deploy/runbooks/m6-cutover.md](../deploy/runbooks/m6-cutover.md) and
[deploy/runbooks/acceptance.md](../deploy/runbooks/acceptance.md); for a legacy 2.0.x host the
retired console deploy runbook was removed in C5e (its record is in `docs/RELEASE.md`). The release
plan's G8-G10 covers the device apply and the wire matrix (one `sc stop SummriseLaunch` per device
through an interactive session, never `sc start`).

Checkpoint matrix, all read-only:

| check | expected |
|---|---|
| hub entry `/health` (or legacy console `/health`), page meta | `$VERSION` |
| device `current`/`previous` | `$VERSION` / previous, service RUNNING |
| device `update.applied` | exactly one, `rolledBack=[]` |
| installed exe sha/size | equals the pointer's artifact |
| wire §(a)-(f) | every row PASS or a recorded N/A with a reason |
| hub entry residual of the previous version | 0 |

**Rollback** hub entry: for a 2.1.0 hub follow the M6 rollback table; for a legacy 2.0.x console
host restore the `.bak-<previous>` binary only on explicit Lead instruction, then re-verify sha, size
and loopback health. Devices: the supervisor auto-rolls-back from `previous`; a bad
release that starts is contained by a new higher version or revocations. Never edit `current.txt`,
never `sc start`, never a second stop.

## S8 · Soak gate

The pointer must not drift, and the fleet must stay on the new version for the whole window (the
2.0.47 window used 7 rounds / 30 min; the plan asks for at least 60 min).

```bash
curl -fsS "$POINTER" -o /tmp/soak-p1.json; sleep 61
curl -fsS "$POINTER" -o /tmp/soak-p2.json; cmp /tmp/soak-p1.json /tmp/soak-p2.json && echo "pointer stable"
curl -fsS https://console.saisi.online/health | jq '{version,uptime_s,devices}'
curl -fsS https://console.saisi.online/fleet  | jq .    # device rows: online state and versions
```

Read-only device checks via Summrise MCP `state.get` / `host.facts` on 9VH, 84T (and CPH4KB2, expected
offline on the old version).

**Expected** SOAK-GREEN: pointer unchanged across 61 s and equal to S4's new sha; `/health` `$VERSION`
with a continuously increasing uptime; both devices online on `$VERSION`; `current/previous` as in S7;
one `update.applied` each; delivery present; `rolledBack=[]`; no restart loop; 0 app errors; page meta
`$VERSION`; previous-version residual 0; no second swap (a legacy 2.0.x console host keeps its
`.bak-<previous>`).

**Verify** save the two pointer reads and the health/fleet outputs under `$EV/soak/`.

**Rollback** the pointer is never edited for a soak failure. Record the matrix and let the Lead decide
fix-forward or revocations; a device that rolled itself back is reported, not restarted by hand.

## S9 · Evidence pack: build and verify

The pack is a curated, text-only copy of the raw evidence with its own manifest, READMEs and
`SHA256SUMS`. Member selection is raw artifacts only - no summaries, no placeholders, no `.exe`/`.zip`,
nothing over 2 MB. Stage members under `$EV/pack-v1/<section>/` with one `README.md` per section and a
root `README.md`; every member is recorded in `$EV/pack-manifest-$VERSION.tsv` as
`STATUS<TAB>member<TAB>source<TAB>note` (STATUS: PACKED, PENDING, EXCLUDED-MASKING,
EXCLUDED-PLACEHOLDER, EXCLUDED-FILTER). A missing source is a README gap row, never a placeholder.

```bash
EV=…; PK=$EV/pack-v1; TAR=evidence-pack-$VERSION-v1.tar.gz; SIDE=$TAR.sha256
install -d -m 0700 "$EV"; mkdir -p "$PK"/{verify,wire,release,docs,devices,o1,ci}

# masking, fail closed, before the tar; the exact leaked PAT comes from ~/.git-credentials
PAT=$(sed -n 's|https://[^:]*:\([^@]*\)@github.com|\1|p' ~/.git-credentials | head -1)
umask 077; printf '%s\n' "$PAT" > /tmp/.pat-pattern
grep -rlaF -f /tmp/.pat-pattern "$PK" || true; shred -u /tmp/.pat-pattern   # expect empty
grep -rInaE 'ghp_|github_pat_|BEGIN [A-Z ]*PRIVATE KEY|AKIA|ASIA|X-Amz-Signature|jwt=' "$PK" || true
find "$PK" -type f -size +2M                                          # empty

# in-pack manifest (self-excluded), then the deterministic tar
( cd "$PK" && find . -type f ! -path './SHA256SUMS' -print0 | LC_ALL=C sort -z \
    | xargs -0 sha256sum > SHA256SUMS )
( cd "$PK" && find . -type f | LC_ALL=C sort ) > "$EV/member-list.txt"
tar --format=gnu --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner \
  -C "$PK" -cf - -T "$EV/member-list.txt" | gzip -n > "$EV/$TAR"
( cd "$EV" && sha256sum "$TAR" > "$SIDE" && sha256sum -c "$SIDE" )
```

**Expected** no masking hits, no large files; the sidecar prints `evidence-pack-$VERSION-v1.tar.gz: OK`.

**Verify**

```bash
M=$(wc -l < "$EV/member-list.txt")
test "$(tar -tzf "$EV/$TAR" | wc -l)" = "$M" && echo "tar members == $M"
test "$(wc -l < "$PK/SHA256SUMS")" = "$((M-1))" && echo "SHA256SUMS covers all but itself"
tar -tzf "$EV/$TAR" | grep -E '^/|(^|/)\.\.(/|$)|/$'                    # empty: no absolute, .., dirs
gzip -t "$EV/$TAR" && echo "gzip ok"
rm -rf /tmp/pack-check && mkdir -p /tmp/pack-check
tar -xzf "$EV/$TAR" -C /tmp/pack-check
( cd /tmp/pack-check && sha256sum -c SHA256SUMS )                       # 0 FAILED
comm -3 <(cd "$PK" && find . -type f ! -path './SHA256SUMS' | LC_ALL=C sort) \
        <(tar -tzf "$EV/$TAR" | LC_ALL=C sort)                          # empty
```

**Expected** member count matches three ways (staged tree, tar, `SHA256SUMS` + 1), 0 FAILED on the
fresh extract, clean path safety, masking CLEAN. The pack verdict ladder is PACK-VERIFIED /
PACK-VERIFIED-WITH-WAIVER / PACK-INCOMPLETE / PACK-MISMATCH; a waiver is a Lead-signed row in the root
README (member, reason, owner) and never hides a masking hit.

**Rollback** the pack is additive under `$EV`: delete and rebuild it if a member is wrong. Never patch
a pack in place.

## S10 · Docs, release body and record

Now that the pointer is finalized, `main` may advance again.

```bash
cd "$WT"   # or a fresh worktree from origin/main
git switch -c docs/release-$VERSION
# edit docs/RELEASE.md (release record with the live pins: 22 in the 2.1.0 set, 12 C5e, 14 P2, 16 legacy 2.0.x),
# docs/release-notes-<date>-$VERSION-canary.md
git push origin docs/release-$VERSION
printf '{"title":"docs: release %s","head":"docs/release-%s","base":"main"}\n' \
  "$VERSION" "$VERSION" > /tmp/pr.json
ghapi -X POST "/repos/$REPO/pulls" -d @/tmp/pr.json
# merge only when checks are green:
ghapi -X PUT "/repos/$REPO/pulls/<PR>/merge" -d '{"merge_method":"squash"}'
```

With `gh` available the same is `gh pr create` / `gh pr merge --squash`.

**Expected** PR merged, checks green (or the approved flake policy recorded), `main` tip equals the
merge commit, and the release notes page answers 200.

**Verify** the pins in the record equal S0/S3's live pins; the release body matches the merged
notes page.

**Rollback** revert the docs commit; the pointer and the published release are unaffected.

## Abort and rollback matrix

| where | abort | rollback |
|---|---|---|
| S0/S1 red, dirty tree, main moved | fix, re-read `MAIN`, back to S0 | tag/push/finalize |
| S2 config or HOLD red | fix inputs, rebuild config | edit a pin by hand |
| S3 draft refusal | read `failure.json`, STOP | retry, resume |
| S3c candidate refusal / pointer moved / bad candidate dir | read `failure.json`, fix drift or inputs, Lead re-authorizes | resume the step, hand-edit the pointer |
| S4 finalize refusal / CAS / lock | read `result.json`/`failure.json`; re-GET pointer, rebuild config, Lead re-authorizes | rerun, resume, hand-edit pointer, delete lock |
| S4 published but promote failed | record the published-but-unpromoted split; Lead decides fix-forward | a second promote |
| S8 soak red | record the matrix; Lead decides fix-forward or revocations | edit the pointer |
| S7 hub/console red | on a 2.1.0 hub follow the M6 rollback table; on a legacy 2.0.x console host restore `.bak-<previous>` only on explicit Lead instruction, re-verify | rerun the swap |

## Appendix · Producing the RC (tag, installer run, draft)

Given for completeness; this document starts once it is done.

```bash
cd "$WT" && git fetch origin main && MAIN=$(git rev-parse origin/main)
# 60 s freeze watcher: six reads, ten seconds apart, no drift
for i in $(seq 1 6); do git ls-remote origin refs/heads/main; sleep 10; done
git -c tag.gpgsign=false tag -a "$TAG" -m "Summrise $VERSION ($CHANNEL)" "$MAIN"
git cat-file -t "$TAG"                                   # tag
test "$(git rev-parse "$TAG^{}")" = "$MAIN" && echo "peeled == main"
scripts/push-via-relay.sh "refs/tags/$TAG"               # or git push origin "refs/tags/$TAG"
git ls-remote origin "refs/tags/$TAG*"                   # tag object and peeled $MAIN
```

The tag push triggers `installer.yml`, which builds and signs the bundle (it runs
`stage-release-bundle.py stage`), creates the draft on the tag only, uploads the assets (22 in the 2.1.0 set, 12 C5e,
14 P2, 16 legacy 2.0.x), re-downloads
and byte-compares them, and asserts the release is still a draft. It never touches the pointer. Watch it
with `ghapi "/repos/$REPO/actions/runs/$INSTALLER_RUN_ID/jobs"`; the log must contain
`AUTHORITY: … agree for $MAIN` and `READY: complete signed bundle verified`.

If the tag or installer fails: keep the failed tag, STOP. No tag delete or rewrite, no second push, no
unauthorized rerun.
