# Release tools

Reusable release helpers extracted from the 2.2.14/2.2.15 closeout scripts and the v2.2.16
release checks. Phase 1 covers the current-state helper and evidence retention; v2.2.16 adds the
versioned page-marker table for the local page; credentials/live-environment rollout, live-verify
and cleanup drivers remain with the per-release evidence until a generic release-conductor
extraction is justified.

## What is reusable now

- `current-state` — validates a `closeout-values.json`-like file and renders a compact Markdown or
  JSON current-state block. It never edits docs; `--check` compares a marker block.
- `prune-evidence` — classifies large evidence intermediates, prints a plan with byte counts, and
  deletes only safe intermediates with `--apply`. `--dry-run` is the default.
- `page-markers` + `page-markers.json` — checks a saved or served local page bundle for the
  versioned one-task/settings/overlay marker sets (`all`, `home`, `access`, `update`). It is the
  shared in-repo table: at release time the per-release D2/live scripts (kept with the evidence
  package because they carry host paths and tokens) are reconciled against this table and
  `page-markers` must pass on the committed dist, so a page rename cannot drift silently between
  releases.
- `test_current_state.py`, `test_prune_evidence.py` — tests; the prune tests build temporary
  evidence trees. `test_page_markers.py` builds temporary page fixtures.
  `tests/sample-closeout-values.json` and `tests/sample-current-state.md` are the current-state
  fixture.

## What stays Phase 2

- Extracting `rollout*.py`, `live_verify_*.py`, `run_cleanup.py`, `finalize-steps.sh`,
  `advance-pointer.sh`, `hub-switch.sh` and the release conductor from the per-release evidence
  directories into `tools/release/` (v2.2.16 keeps them in `/home/zss/lf-evidence/2.2.16-release/`
  because they carry release-time tokens, host paths and operator windows; only the marker table
  and its tests are versioned here; the release-time page/D2/live drivers live in the evidence
  package and are reconciled against `page-markers.json`).
- Generating `EVIDENCE.md`/`CLOSEOUT` from the evidence directory.
- Automating the disk-budget check in CI or the release runbook.
- Wiring `current-state --check` into a docs gate; the docs lane owns the marker block in the
  living docs.

## page-markers

```
tools/release/page-markers --html device/console-page/web/dist/index.html
tools/release/page-markers --url http://127.0.0.1:7737/ --require home,access,update
tools/release/page-markers --html ... --json
```

Exit 0 means every selected marker literal is present; exit 1 names the missing or unknown
markers. The table is the v2.2.16 page; update it in the same commit as a marker rename (the test
rejects a required key with no literal).

## current-state

```
tools/release/current-state <closeout-values.json>
tools/release/current-state <closeout-values.json> --format json
tools/release/current-state <closeout-values.json> --check docs/RELEASE.md
```

The input is the closeout-values file used by the 2.2.14/2.2.15 closeout scripts. Required keys:

`source_sha`, `source_short`, `release_id`, `published`, `source_ci`, `source_ci_result`,
`installer_ci`, `installer_ci_result`, `pointer`, `pointer_prev`, `pointer_bytes`, `verify_result`,
`backup`, `oracle_before`, `oracle_after`, `rollout_9vh`, `rollout_84t`, `cleanup`, `page_tests`,
`device_tests`, `gate_result`, `live_verify`.

Optional keys: `version`, `rollback`, `tag`, `release_url`, `acceptance`, `evidence_root`, `notes`.
`version` is derived from the `backup` path (`summrise-pre-<version>-...`) when omitted; `tag`
defaults to `v<version>`. `rollback` is omitted from the Markdown summary when the input does not
record it (the 2.2.14 values file predates the key; add it for 2.2.15 and later). `_note` and
unknown keys are ignored.

Validation rejects placeholders (values starting with `<`, containing `TBD` or `TODO`, or empty),
missing keys, and these shapes:

- `source_sha` 40 lowercase hex; `source_short` 8 lowercase hex and equal to `source_sha[:8]`.
- `pointer` and `pointer_prev` 64 lowercase hex; `pointer_bytes` a positive integer.
- `release_id`, `source_ci`, `installer_ci` non-negative integers.
- `published` is `YYYY-MM-DDTHH:MM:SSZ` or `YYYY-MM-DDTHH:MM:SSZ (HH:MM:SS CST YYYY-MM-DD)`; when
  the CST parenthetical is present it must equal UTC+8.
- `rollout_9vh`/`rollout_84t` are `HH:MM:SS–HH:MM:SS CST` (en dash or hyphen; `UTC` also accepted)
  with end not before start.
- `oracle_before`/`oracle_after` are `host:port` with port 1..65535.
- `backup` is an absolute path; a `summrise-pre-` backup must end in `-YYYYMMDDTHHMMSSZ`, and an
  explicit `version` must match the version in the backup name.

`--check FILE` extracts the text between `<!-- BEGIN CURRENT-STATE -->` and
`<!-- END CURRENT-STATE -->`, normalizes line endings, trailing whitespace and surrounding blank
lines, and compares it with the rendered block. A mismatch prints a unified diff and exits 1. The
file is only read, never written. The marker block is:

```markdown
<!-- BEGIN CURRENT-STATE -->
### Current state — v2.2.15

- **Release:** ...
<!-- END CURRENT-STATE -->
```

Exit codes: `0` valid (and `--check` matched); `1` validation errors or `--check` mismatch; `2` bad
usage or unreadable input (missing file, invalid JSON, missing or duplicate markers).

## prune-evidence

```
tools/release/prune-evidence <evidence-dir> [<evidence-dir> ...]
tools/release/prune-evidence <evidence-dir> --apply
tools/release/prune-evidence <evidence-dir> --json
tools/release/prune-evidence <evidence-dir> --verbose
```

`--dry-run` is the default and deletes nothing. `--apply` deletes only the files in the printed
prune plan. `--min-bytes N` sets the binary-artifact threshold (default 1 MiB). `--json` emits the
plan and summary as JSON; `--verbose` also lists kept files.

Prune categories:

- `draft-asset` — files at least `--min-bytes` under `draft/` or `draft-assets/` that are not
  protected.
- `extracted-bundle` — files at least `--min-bytes` under `artifact-extracted/`, `extracted/` or
  `release-bundle/` that are not protected.
- `downloaded-artifact` — large binary artifacts at the evidence root, under `downloads/` or
  `artifacts/`, or matching an artifact name prefix anywhere (`workflow-artifact*`,
  `SummriseRelease-*`, `SummriseDesktop-*`, `SummriseSetup-*`, `summrise-*`, `release-*`).
- `pycache` — non-protected files under any `__pycache__` directory.
- `large-binary` — other large binary artifacts (binary extension) outside the directories above.

Kept categories: `protected` (the record), `small` (below `--min-bytes`), `other` (large files that
are not recognized intermediates). Symlinks are never followed or deleted; a root that is itself a
symlink is resolved before validation.

Never deleted: `.json`, `.md`, `.txt`, `.log`, `.png`/`.jpg`/`.jpeg`/`.webp`/`.gif`/`.svg`,
`.sha256`, `.lock`, `.py`, `.sh`, `.mjs`, `.js`, `.ps1`, `.conf`, `.template`, `.pub`, `.yaml`,
`.yml`, `.toml`, `.csv`, `.html`, `.css`, `.pdf`, `.xml`, `.out`, `.pid`, `.sum`/`.sums`,
`.asc`/`.sig`, `.pem`/`.crt`/`.key`/`.gpg`, `.rst`, `.ini`, `.cfg`, `.env`, `.example`, compressed
logs/metadata (`.log.gz`, `.json.gz`, ...), and the extensionless `SHA256SUMS`, `READY`, `CLOSEOUT`,
`EVIDENCE`, `CHECKLIST`, `RELEASE-RUNBOOK`, `LICENSE`, `NOTICE`, `README`, `CHANGELOG`, `AUTHORS`.
Files under `release-authority*` directories are metadata and are kept regardless of extension.

Refused roots (exit 2): `/`, `$HOME` and its ancestors, the repository root and anything inside the
repository, the evidence collection root (`.../lf-evidence`), home subdirectories outside an
`lf-evidence` directory, lanes subdirectories outside `/mnt/build/lanes24/lf-evidence`, system roots
(`/home`, `/mnt`, `/mnt/build`, `/mnt/build/lanes24`, `/tmp`, `/var`, `/etc`, `/usr`, `/opt`,
`/root`, `/boot`, `/dev`, `/proc`, `/sys`), hidden paths, missing paths, files, duplicate roots and
overlapping roots. Pass one release evidence directory, not the collection root.

Exit codes: `0` plan printed or apply succeeded; `1` apply had deletion errors; `2` bad usage or
invalid/refused input.

## Evidence retention rule

Keep the reviewable record: JSON, Markdown, text, logs, screenshots, checksums, metadata and
scripts. The large intermediate copies — the downloaded workflow artifact zip, the draft release
assets and the extracted release bundle — may be pruned **after publication verification**, never
before. Wait until the release is published, the pointer is advanced and `verify-release` reports
PASS (for example `verify-release.json`, `artifact-verified.json` and `release-published.json` are
present and consistent). Then run `prune-evidence <evidence-dir>` (dry-run), review the plan, and
run `--apply`. The script does not read the release state; the operator owns that gate.

Disk budget: target at most 100 MB per release evidence directory after pruning. The 2.2.14
evidence was 1,480,533,633 B (1.4 GiB) before pruning and 16,939,257 B (16.2 MiB) after; the
2.2.15 evidence was about 11 MiB before pruning (it is still being filled by the Phase 1 lanes).
The 2.2.14 dry-run classified 19 files (1,463,594,376 B) as safe intermediates:
`workflow-artifact.zip` (437,317,363 B), 7 draft assets (513,094,748 B), 7 extracted-bundle files
(513,094,748 B) and 4 `__pycache__` files (87,517 B). The 2.2.15 dry-run classified one
`__pycache__` file (38,406 B). Phase 1 ran dry-runs only; no `--apply` was run against real
evidence.

No credential literals: evidence must not contain tokens, passwords, private keys or other
credential literals. These tools never read or write credentials; redact secrets before saving
evidence.

## Verification

```
python3 tools/release/test_current_state.py
python3 tools/release/test_prune_evidence.py
python3 -m unittest discover -s tools/release -p 'test_*.py'
```

Both test files also run directly. The tests use temporary fixtures and assert that dry-run deletes
nothing, `--apply` removes only safe intermediates, protected files survive, dangerous roots are
refused, and `--check` never modifies the checked file.
