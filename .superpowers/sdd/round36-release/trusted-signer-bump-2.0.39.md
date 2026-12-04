# Trusted signer revision bump — 2.0.39 (task-537 / R10-291)

Verdict: **PASS** — HOLD preserved, no execute run, no push. Written 2026-12-04 UTC.

## Blocker and reason

- `.superpowers/sdd/round36-release/evidence-2.0.39/hold-smoke-2.0.39/helper-verify.stderr`:
  `verify-artifact failed ... has 186837260 bytes; expected 1..=134217728`.
- Frozen `E/trusted-cli-copy-1/summrise-release` (sha `c9d5a844a258ff19bf1d27ddfef0e9f7429368ebdc71429e11b0c0b70dafb951`, 3,019,024 B) enforces the obsolete 128 MiB cap.
- CI's bundle-building CLI (`e9a407bf22f2aec7c4f629e42f07a777ae7ad997e40c28b39d9fd58d03e05b7c`, 784,896 B) has the 512 MiB cap.
- Branch `docs/goal-loop-recovery` at `c3435508` had `MAX_BYTES=128*1024*1024`, while main/tag `v2.0.39` (`27cb4839`) has `512*1024*1024`; restored 512 MiB here with the tag's verifier-matching comment.

## Build (reproducible)

- Worktree created at tag commit: `/home/zss/summrise-product/.superpowers/worktrees/trusted-signer-2039` → `27cb4839482e95fbf0606d45ac637c3b61a0aaab` (tag `v2.0.39`).
- Toolchain: `rustc 1.98.1 (48a229cea 2026-09-01)`, `cargo 1.98.1 (797e8a9bc 2026-08-05)` (repo `rust-toolchain.toml` override).
- Command: `CARGO_BUILD_JOBS=1 nice -n 10 cargo build --release --manifest-path device/Cargo.toml -p summrise-release`.
- Log: `trusted-signer-bump-2.0.39.build.log` — `Finished release profile [optimized] target(s) in 52.20s`, `BUILD_EXIT=0`.
- Cap source in that tree: `device/release/src/verify.rs:22 pub const MAX_ARTIFACT_BYTES: u64 = 512 * 1024 * 1024;`.
- Output: `device/target/release/summrise-release`, sha256 `5188ef9832a28474e181962c235d6ffb6e493edf31f63eeed39af5b37c6117f3`, 1,229,752 B.
- The CI bundle CLI (`e9a407bf…`, 784,896 B) is from a different host/profile; the same tag source does not imply byte-identical binaries. The pin below is to the locally built, hash-verified frozen copy.

## Frozen trust copy and pins

- Installed with `install -m 0555` to `E/trusted-cli-copy-2/summrise-release` (`E` from `finalize-release.py:20`), mode `0555`, sha256 `5188ef9832a28474e181962c235d6ffb6e493edf31f63eeed39af5b37c6117f3`, 1,229,752 B; provenance recorded in `trusted-cli-copy-2/pins.json`.
- copy-1 re-hashed after installation: still `c9d5a844a258…`, 3,019,024 B — untouched.
- `scripts/finalize-release.py`: `MAX_BYTES=512*1024*1024`; `TRUSTED_CLI=E/'trusted-cli-copy-2/summrise-release'`; `TRUSTED_CLI_SHA='5188ef…'`; `TRUSTED_CLI_BYTES=1229752`; comment records the old pin and bump reason.
- `scripts/test-finalize-release.py`: **no change needed** — lines 44–45 read `finalizer.TRUSTED_CLI`, `finalizer.TRUSTED_CLI_SHA`, `finalizer.TRUSTED_CLI_BYTES` from the imported module; `git diff --stat -- scripts/test-finalize-release.py` is empty.

## Real-bundle verification (new signer)

Log: `trusted-signer-bump-2.0.39.verify.log` — setup artifact 186,837,260 B:

```
verify-artifact --artifact SummriseSetup-2.0.39-canary.exe ... --public-key e6d4efe3… 
  verified artifact 2.0.39 (canary) sha256 55ffe973bdffbf6c35b106f47b7052c702305381fbfb448f74b94843f86024c3   rc=0
verify-artifact --artifact inventory.json ... --public-key 84c2693e…
  verified artifact 2.0.39 (canary) sha256 10067e68df595b93b8a651385fc698a949884b8507079684213d5a8d9533e253   rc=0
verify-document --document release-2.0.39-canary.json ... --public-key 84c2693e…
  verified document 2.0.39 (canary) sha256 c73f07d7e7c991cfa021cef1b40b10ad4a121a44cad4b23a5555aad50b8deb8b (policy and artifact signatures; freshness checked)   rc=0
```

No `expected 1..=134217728` error. Full frozen-helper chain also passes (`trusted-signer-bump-2.0.39.helper-verify.log`): `READY: complete signed bundle verified for source 27cb4839…`, `HELPER_EXIT=0`, run on a scratch copy of the bundle so the evidence bundle was not mutated.

## Tests

Log: `trusted-signer-bump-2.0.39.tests.log`.

- `python3 -m py_compile scripts/finalize-release.py` → `PY_COMPILE_EXIT=0`.
- `python3 scripts/test-finalize-release.py` → **7 tests, all ok, 0.163 s, `TEST_EXIT=0`**.
- Pin constant check → `MAX_BYTES 536870912 ==512MiB True`, `sha match True bytes match True`, exit 0.
- `python3 scripts/test-stage-release-bundle.py` fails to parse (`SyntaxError: source code cannot contain null bytes`; 214 NULs in the working file, HEAD blob has none) — observed anomaly outside this task's write scope; **not modified**. The finalizer suite and the frozen helper's real verify both pass.

## Rule check (trusted-toolchain revision bump)

(a) The old pin is deliberately **unchanged** in `trusted-cli-copy-1/` and recorded in the code comment, `pins.json`, and this evidence as read-only historical evidence of the pre-bump toolchain; rewriting it would destroy audit provenance. (b) The new binary was built locally from the **released tag's source** `v2.0.39`/`27cb4839`, whose verifier cap is 512 MiB, using the recorded toolchain and command. (c) It is pinned by both sha256 `5188ef…` and byte length `1,229,752` in `finalize-release.py` and mode `0555` in the frozen copy. (d) A reviewer can independently verify by recreating the worktree at `27cb4839`, running the recorded cargo command with the recorded rustc/cargo, comparing sha256/bytes, rerunning the two verification logs' commands plus the 7 tests, and confirming copy-1's hash is unchanged. No push, no release execute, pointer unchanged.
