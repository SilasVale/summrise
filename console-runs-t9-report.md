# Console Run Recovery T9 — whole-branch gate report

Worktree `.superpowers/worktrees/console-run-recovery`, branch `feat/console-run-recovery`,
true final HEAD `6d257c54` (base `a7b383e1`, unpushed/unmerged). Serial gate, 2026-12-01 UTC.

| Gate | Command | Exit | Count / evidence |
|---|---|---:|---|
| Step 1 | `test -f docs/superpowers/reviews/2026-12-08-console-run-recovery.md` | 1 | note absent, as required |
| Typecheck | `npm --prefix device/console/web run typecheck` | 0 | no diagnostics |
| Web tests | `npm --prefix device/console/web test` | 0 | 92 files / 1907 tests passed |
| Browser | `PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH=/usr/bin/google-chrome npm --prefix device/console/web run gate:browser` | 0 | 283 steps; `rendered.json passed=true`, 164 checks; REAL headless Chrome; 1 planted 500 excused |
| Rust tests | `cargo test --manifest-path device/Cargo.toml -p summrise-console --offline -j 2` | 0 | 515 passed / 0 failed / 2 ignored (1272.40 s + 326.48 s under load) |
| Rust format | `cargo fmt --manifest-path device/Cargo.toml -p summrise-console -- --check` | 0 | no diff |
| Rust lint | `cargo clippy --manifest-path device/Cargo.toml -p summrise-console --all-targets --offline -j 2 -- -D warnings` | 0 | 0 warnings, 42.46 s |
| Console logic | `node scripts/check-console-logic.mjs` | 0 | `console-logic: ok` |
| Architecture | `node scripts/check-architecture.mjs` | 0 | 16 packages / 27 edges / 0 upward |
| Node tests | `node --test --test-concurrency=1 scripts/*.test.mjs` | **1** | 254 tests: 249 pass, 5 fail — all pre-existing `owned Chromium required signal fallback` in untouched `scripts/device-ui-browser.test.mjs`; zero recovery failures |
| Dependency diff | `git diff --name-only a7b383e1...HEAD -- device/Cargo.toml device/Cargo.lock` | 0 | empty |

**Totals:** 10 of 11 gate commands exit 0; the single exit-1 is the whole-suite Node runner whose
only five failures are pre-existing Chromium teardown races in an untouched file (Step 1's exit 1
is the required failing check, not a gate failure).

**Post-commit re-runs (honest):** two further browser-gate runs from the clean committed tree exited
1 under load 11–17 — one at the pre-existing A3 matrix `memory` surface wait (after both new
recovery steps passed), one at Chrome launch (`dbus` connect error). The green browser-gate evidence
above was produced with byte-identical gate and bundle content; no assertion was weakened.

Cargo/rustc guard was 5 at precondition, 9 before `cargo test`, 1 after it and 1 before fmt/clippy
— other agents' builds shared the host; both Rust gates used `-j 2` as instructed.

## Browser-gate evidence summary

- Real `/usr/bin/google-chrome`, headless; `browser-gate: PASS — 283 steps`; `rendered.json`
  `passed=true` with 164 checks; 21 bytes written; marker echoed; too-old cursor refused once and
  paged with one limited read at 1024, stream resumed at 1050; one deliberately planted HTTP 500
  excused.
- New recovery case logged both legs: the uncertain `runs.exec` answer closes as `unknown_result`
  with no success/exit wording, and **Check status** makes exactly one bounded read and draws a
  neutral warning chip "The result is not confirmed" with no `Observed exit` line.
- Evidence scan: no token, key, command body, secret or output preview. The gate's own `inputs.json`
  carries three provenance paths by design (pre-existing), none copied into the note/report.
- `driver.exit` / `realBrowser` / cast-frame fields belong to the operator-gated device UI browser
  acceptance, **unexecuted**; they were not fabricated for this gate.

## Inconsistencies / failures recorded

1. The committed `device/console/web/dist/index.html` was stale (04:38, before T5–T8), with zero
   occurrences of the new UI strings. Two browser-gate runs failed at the new case; rebuilding with
   `npm --prefix device/console/web run build` (exit 0) made the third run pass. The regenerated
   artifact is included so the gate reproduces; this is a build-artifact refresh, flagged as a
   deviation from the nominal two-file T9 change.
2. `node --test` exit 1 from five pre-existing Chromium-infra teardown failures in untouched
   `scripts/device-ui-browser.test.mjs`; no assertion was weakened and no console-run-recovery
   test failed.
3. Plan/Task 9 lists no build step while the gate serves the committed bundle; the build above was
   required. The plan's `driver.exit`/`realBrowser`/cast-frame expectation belongs to a different,
   unexecuted acceptance test.
4. `RUNS-CLOSURE.md:68` describes a 64-entry boot-scoped dedupe while this plan calls the residual
   "512-row"; both are recorded as the same unchanged restart/dedupe obligation.

Note: `docs/superpowers/reviews/2026-12-08-console-run-recovery.md`
(`test -f` && `grep -c unexecuted` → exit 0, count 2).

**Scope:** an honest console row proves what the device asserted about a run — not that the command
was correct, that output was complete, or that an accepted run is durable. Windows-native,
installed-device, native helper, canary/Task 8, hosted/multi-user and every merge/push/deploy are
`unexecuted`.
