# Device panel AI workspace — Task 6 author verification

Date: 2026-11-28

Reviewed code range: `9fe019c1..7621dcf7`

Branch: `feat/device-panel-ai-workspace`

> This is the Task 6 author verification note. It is **not** the later independent whole-branch review.

## Result

**PASS — every Task 6 gate is green.** The initial clippy failure was reproduced, fixed exactly as authorized in `7621dcf7`, and all gates were rerun. The fix removed dead state and applied two behavior-preserving lint simplifications; no deferred Minor or other behavior was changed.

| Gate | Exit | Fresh result | Evidence |
|---|---:|---|---|
| `cargo fmt --manifest-path device/Cargo.toml --all -- --check` | 0 | Clean | [final static log](<../../../.superpowers/sdd/2026-11-28-device-panel-ai-workspace-stages-1-2/task-6-fix-static-green.log>) |
| `cargo clippy --manifest-path device/Cargo.toml -p summrise-device --all-targets -- -D warnings` | 0 | Clean; no warnings | [final static log](<../../../.superpowers/sdd/2026-11-28-device-panel-ai-workspace-stages-1-2/task-6-fix-static-green.log>) |
| `cargo test --manifest-path device/Cargo.toml -p summrise-device` | 0 | 954 passed, 0 failed, 3 intentionally ignored across unit/integration groups | [final full-suite log](<../../../.superpowers/sdd/2026-11-28-device-panel-ai-workspace-stages-1-2/task-6-fix-full-suite.log>) |
| Preview render + `node scripts/layout-gate.mjs … 390 1280` | 0 | 6 pages × 2 widths; 0 failures; every page had one `h1` and no overflow/clipping/spill | [final layout log](<../../../.superpowers/sdd/2026-11-28-device-panel-ai-workspace-stages-1-2/task-6-fix-layout-gate.log>) · [preserved pages/screenshots](</tmp/device-panel-workspace-layout-final-fix.sXC7xg/>) |
| Ignored real-browser acceptance | 0 | 60/60 visual cases, 32/32 interactions, `driver.exit = 0` | [final acceptance log](<../../../.superpowers/sdd/2026-11-28-device-panel-ai-workspace-stages-1-2/task-6-fix-browser-acceptance.log>) · [results.json](</tmp/device-panel-workspace-final/device-ui-uhxxVm/results.json>) · [evidence summary](<../../../.superpowers/sdd/2026-11-28-device-panel-ai-workspace-stages-1-2/task-6-fix-browser-evidence-summary.json>) |
| `git diff --check 9fe019c1..7621dcf7` | 0 | No whitespace errors | [preserved final diff](<../../../.superpowers/sdd/2026-11-28-device-panel-ai-workspace-stages-1-2/task-6-fix-final-review.diff>) (SHA-256 `81f62bc239e9b5f7f135f9b8bf5e4024acf352879612ad0c4cda18b880360921`) |

All Cargo commands used `PATH=/home/zss/.cargo/bin:$PATH` and `--manifest-path device/Cargo.toml`. The pre-fix Chrome evidence remains archived at `/tmp/device-panel-workspace-final-pre-clippy-fix.iDlUkF`.

## Authorized static remediation

Commit `7621dcf7` made only these changes:

1. Removed dead `PanelFacts::rendered_at_ms` and its stored initializer/assignment references. The local timestamp in [`panel_facts`](<../../../device/device/src/http.rs#L1146-L1151>) remains because `txn_facts` still needs it.
2. Replaced the hostless-URL guard in [`scrub_browser_url`](<../../../device/device/src/mcp.rs#L2311>) with `url.host_str()?;`.
3. Replaced `.find(&format!("<"))` with `.find('<')` in [`opening_tag`](<../../../device/device/src/panel.rs#L1172>).

The exact [code-fix diff](<../../../.superpowers/sdd/2026-11-28-device-panel-ai-workspace-stages-1-2/task-6-fix-code.diff>) is 2 insertions and 13 deletions across four owning files. The [RED reproduction](<../../../.superpowers/sdd/2026-11-28-device-panel-ai-workspace-stages-1-2/task-6-fix-clippy-red.log>) exited 101; the final static gate exited 0.

## Spec review checks

| Check | Author finding and evidence |
|---|---|
| Session isolation | Explicit selection uses the shared precedence in [`activity::select_session`](<../../../device/device/src/activity.rs#L1393-L1417>). [`project`](<../../../device/device/src/panel_workspace.rs#L70-L102>) returns no events and `missing_session=true` for an unknown id instead of substituting another Session. Event filtering compares the resolved Session exactly; only Terminal calls may fall back to a `session=` argument ([`session_for_row`](<../../../device/device/src/panel_workspace.rs#L342-L366>)). Selection, stale/unknown selection, transaction-owned Browser calls, and non-Terminal non-guessing tests passed in the fresh suite. |
| Machine work | Machine work includes only rows with no resolved Session; Session work is excluded. An unscoped Files call stays in Machine work, while a retained live transaction still supplies Session ownership if its begin row aged out. API tests `panel_workspace_api_machine_view_excludes_session_work` and projection tests passed. |
| Unknown / failed / refused states | [`event_status`](<../../../device/device/src/panel_workspace.rs#L285-L309>) maps deny/ask to Refused, a bad/missing receipt end to Failed, no end to Working, and unrecognized values to Unknown. A running call updates to failed without changing its id. Unreadable audit is distinct from an empty audit. Fresh projection/render tests and the browser live-update case passed; the latter observed in-place deduplication, preserved raw status, escaped untrusted text, retained rows on disconnect, and recovery labelling. |
| Browser target isolation | The client renders only when both the response target and request target equal `selectedTarget`, and rejects stale generations ([`panel-workspace.js`](<../../../device/device/assets/panel-workspace.js#L314-L327>)). Target change, pane hide, and `pagehide` stop the old cast. Chrome evidence observed old-target stop, stale/mismatched-frame rejection, stopped old polling, pane-hide/pagehide cleanup, labelled screenshot fallback, and failed Close/Stop retaining the current target. The real Browser case recorded two distinct cast-frame hashes, a page change between frames, and exercised Open/Navigate/Close/Stop plus serialized rapid Stop→Open. |
| Token and network boundaries | Workspace and every Browser route check loopback plus panel authorization before registry access ([`panel_workspace_api`](<../../../device/device/src/http.rs#L779-L802>), [`panel_browser_allowed`](<../../../device/device/src/http.rs#L2120>)). The auth test covered all eight Browser routes with both missing token and non-loopback peer; both returned 403. Browser list/cast/screenshot/cleanup polls are not audited, while operator actions are. Existing enrollment/update forms keep their protected `panel_token` fields, and tokenless mutation refusal passed in Chrome. |
| Layout and forms | The static gate passed all six rendered pages at 390 and 1280. Chrome passed 20 fixtures at each of 390/1280/1440, including the bounded-long workspace case at 390 with one `h1`, one `main`, no overflow, and no failures. The 390 screenshot shows Live view before AI activity. [`machine_details`](<../../../device/device/src/panel.rs#L515-L714>) remains collapsed by default and retains Console/enrollment, MCP configuration, Build, Updates, Diagnostics, recent events, and copy actions; an enrollment outcome opens it. Render tests and real enrollment/update interactions passed. |

No additional Critical or Important behavioral finding was identified by this author review. All Task 6 gates pass; this note does not replace independent whole-branch review.

## Deferred to stage 3 / separate plans

- Files preview/diff and bounded file-content rendering.
- Runs / Forward / Monitor / Screen specialized live views.
- Stable `work_session_id` for Browser/Files-only work without a Terminal Session.
- Multi-user remote access, deployment, signed release, and device upgrade.

## Ledger deferred-minor list

The following minors are copied from the SDD ledger and deduplicated where the ledger repeated a finding. They were not changed by the authorized clippy fix.

- **Task 1:** the comment near `mcp::summarize_args` still says `runs.exec` is the only argument-retention exception; Browser URL summaries are now a second exception.
- **Task 3:** initial Terminal attachment calls fit/focus twice.
- **Task 3:** a failed `/api/terminal` fetch is reported as “selected session is not live”; transport failure should be distinguished from a successful empty/nonmatching list.
- **Task 4:** `panel_browser_targets` lowercases each URL up to five times; hoist the lowercase value.
- **Task 4:** `router_with_browser` overrides only the panel registry after MCP construction; document/restrict it to panel-only tests or inject before MCP construction.
- **Task 5:** same-target relist changes “Screenshot fallback” back to “Live cast” until the next screenshot.
- **Task 5:** a live update that gains a Transaction toggles only the `dd`, leaving its `dt` label hidden.
- **Task 5:** retired cast/screenshot request-map entries can accumulate while transports hang; abort or retire slots in `stopCast`.
- **Task 5:** non-JSON/empty error responses lose the `HTTP <status>` fallback and report a JSON parse error instead.

## Accepted operational tradeoff

The ledger's Task 5 ruling intentionally gives Browser action POSTs no client timeout: the queue waits for the real router response so a late server action cannot relaunch Chrome after Stop. A genuinely hung action can therefore block later panel Browser actions until reload. This is an accepted safety tradeoff, not an unnoticed test failure.
