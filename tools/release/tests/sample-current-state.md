# Sample current-state block

This fixture is for `tools/release/current-state --check`. The block between the
markers is the rendered Markdown for `tools/release/tests/sample-closeout-values.json`.

<!-- BEGIN CURRENT-STATE -->
### Current state — v2.2.15

- **Release:** `v2.2.15`, tag `v2.2.15`, GitHub release `500000001`, published `2026-12-27T10:00:00Z (18:00:00 CST 2026-12-27)`
- **Source:** `main` `0123456789abcdef0123456789abcdef01234567` (short `01234567`)
- **CI:** source `520000001` — attempt 1, all five jobs success, 09:00:00–09:20:00Z, run completed 09:20:10Z; installer `520000002` — attempt 1, both jobs success, Linux hub/broker/relay and Windows installer 09:25:00–09:55:00Z, 22 assets in the draft release bundle
- **Pointer:** `aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa` (605 B; previous `bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb`); rollback `2.2.14`
- **Verify:** 67 PASS / 0 FAIL, VERDICT=PASS
- **Rollout:** hub oracle `100.85.163.159:34337` → `100.85.163.159:35001`; 9VH `18:01:00–18:02:00 CST`; 84T `18:03:00–18:04:00 CST`; backup `/var/backups/summrise-pre-2.2.15-20261227T095900Z`
- **Cleanup:** 9VH task-0000000000000000-aaaaaa-1 and 84T task-0000000000000000-bbbbbb-1 paused+completed; running_after=[] on both
- **Tests:** page 208 files; 4900 passed, 2 expected fail; device 4210 passed / 0 failed across the 18 workspace crates; gate all 7 legs passed
- **Live verify:** PASS 18:10:00–18:12:00 CST — sample live verification summary
- **Acceptance:** accepted canary, PARTIAL / WAIVED (R-3 NOT RUN)
- **Evidence:** `/home/zss/lf-evidence/2.2.15-hardening`
- **Notes:** Sample fixture only; not a real release.
<!-- END CURRENT-STATE -->
