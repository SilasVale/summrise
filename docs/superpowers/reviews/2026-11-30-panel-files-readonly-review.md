# Task 55 Independent Files Layer Review

- **Date:** 2026-11-30
- **Initial scope:** complete diff `661f7ad71a7c60d7c1362d1572a3192ac6723527..12d58053870877a03c80f452c6c353e4778a9dee`
- **Resolution scope:** fixes and limited rereviews through `6ca74008`
- **Method:** read the supplied diff once; inspected the named unchanged dependencies (`capabilities::files`, panel authorization/error handling, and the panel `call()` boundary) only for concrete risks; inspected recorded logs and real-Chrome artifacts. No product edit, commit, push, or deploy was performed by the reviewer.
- **Verdict:** **Approved after fixes.** The two Important and two Minor findings are addressed; the follow-up internal-symlink compatibility finding is also addressed with no new breakage.

## Findings by Severity

### Important 1 — The reused listing sandbox has a canonicalize-then-open symlink race

[`capabilities::files::list`](<../../../device/device/src/capabilities/files.rs#L154-L183>) first calls `resolve_dir`, then opens the returned pathname with `fs::read_dir`. [`resolve_dir`](<../../../device/device/src/capabilities/files.rs#L190-L201>) canonicalizes the requested directory, proves that canonical path is inside the canonical root, and returns a `PathBuf`; it does not return or pin an opened directory handle.

A concurrent process able to modify the workspace can rename the checked directory and replace its pathname with a symlink to a directory outside the root between those steps. `read_dir` then follows the replacement symlink. The panel can consequently serialize outside-root entry names, kinds, and lengths under a normal `workspace` relative path. No file bytes or symlink target are returned, which limits impact, but the root-isolation and symlink-containment guarantees are violated.

The endpoint correctly delegates to the capability rather than inventing a second sandbox; the defect is inherited from the shared implementation and is therefore a cross-task gap, not a reason to duplicate path logic in HTTP.

**Action:** make `list` read through a directory handle anchored to the canonical root with platform-appropriate no-follow/beneath traversal semantics, or an equivalent construction that keeps the containment check and directory open atomic. Add a deterministic race regression test and retain fixed panel refusals. Re-review the capability change and the Task 56 endpoint together.

### Important 2 — The required full Node gate has no green head evidence and regressed from its green baseline

Task 54 explicitly requires `node --test scripts/*.test.mjs` to pass at the completed head. The [baseline log](<../../../.superpowers/sdd/2026-11-30-device-panel-files-readonly-v1/task-54-baseline-node.log#L246-L253>) records **224 passed, 0 failed**. The last complete full-suite artifact, despite its `node-full-green` filename, records **183 passed, 24 failed, 1 cancelled** with `Chromium timed out during Page.navigate` and `owned Chromium required signal fallback`; the new Files observer is among the failures ([full log](<../../../.superpowers/sdd/2026-11-30-device-panel-files-readonly-v1/task-54-node-full-green.log#L120-L120>, [summary](<../../../.superpowers/sdd/2026-11-30-device-panel-files-readonly-v1/task-54-node-full-green.log#L223-L243>)). The sequential diagnostic also failed **29** tests with **3** cancellations ([summary](<../../../.superpowers/sdd/2026-11-30-device-panel-files-readonly-v1/task-54-node-sequential.log#L150-L174>)). The final fix report explicitly says the exact full Node command was not repeated and a focused observer retry hit the same fallback ([report](<../../../.superpowers/sdd/2026-11-30-device-panel-files-readonly-v1/task-54-report.md#L457-L460>)).

The Rust-owned real-Chrome acceptance gate is genuinely green and is strong product evidence, but it is a separate required gate and cannot turn the required full Node command green. Because the same command was green at baseline, the failures cannot be dismissed as proven pre-existing infrastructure behavior.

**Action:** stabilize or isolate the owned-Chromium unit harness, then run the exact full Node command at head and record zero failures without weakening or skipping assertions. A focused substitute is not sufficient for this task's acceptance contract.

### Minor 1 — Valid Unix names containing a backslash make the entire UI listing fail

The capability treats a backslash as an ordinary character on Unix and can return it in a valid UTF-8 entry name. The UI rejects backslashes both in [`normalizedFilesPath`](<../../../device/device/assets/panel-workspace.js#L732-L738>) and in [`validFilesEntry`](<../../../device/device/assets/panel-workspace.js#L746-L752>). One legal Unix entry such as `notes\old.txt` therefore turns an otherwise valid API success into `device returned an invalid listing`, hiding every row in that directory.

**Action:** define and implement a platform-safe contract for literal backslashes: either render/navigate them safely on Unix while preserving Windows separator protections, or deliberately refuse that portable-name subset at the API boundary with a stable typed refusal. Add a Unix fixture and a Windows expectation so the API and UI cannot disagree.

### Minor 2 — Inherited object keys can be misclassified as known Files refusals

The refusal lookup uses `FILES_REFUSALS[code]` on a normal object ([lookup](<../../../device/device/assets/panel-workspace.js#L890-L899>)). Unexpected codes such as `constructor`, `toString`, or `__proto__` resolve through `Object.prototype`, are truthy, and render native function/object text as a “Files refused” sentence instead of taking the generic failed-state branch. The current API does not emit those codes, but malformed or future responses should fail closed with the fixed vocabulary.

**Action:** use `Object.hasOwn(FILES_REFUSALS, code)`, a `Map`, or a null-prototype table, and add a regression asserting that inherited-key error codes produce the generic failed state and no native/object text.

## Verified Strengths and Constraint Coverage

### Sandbox reuse and static symlink containment

- The HTTP handler calls `files::list(&app.files_root, Path::new(&path))` directly and does not implement a second path sandbox ([handler](<../../../device/device/src/http.rs#L828-L872>)).
- The capability rejects parent components, roots/prefixes, and non-UTF-8 path components; canonicalizes both root and candidate; compares path components rather than string prefixes; and requires a directory ([validation](<../../../device/device/src/capabilities/files.rs#L347-L390>)).
- Directory entries are classified without following a listed symlink: a symlink is `other` with length `0`, under its own name only ([listing](<../../../device/device/src/capabilities/files.rs#L164-L180>)). An escaping symlink supplied as the requested directory is refused by canonical containment, and the API test asserts that neither target nor outside secret is named.
- Static escaping-symlink and non-UTF-8 tests pass in the recorded Rust suite. The Important race above is closed by handle-based enumeration and a deterministic swap regression.

### Response bounds and cap behavior

- `MAX_LIST_ENTRIES` is 1000. Exactly 1000 entries can succeed; a 1001st produces `TooManyEntries` before any JSON listing is emitted ([cap](<../../../device/device/src/capabilities/files.rs#L154-L163>)).
- Over-cap and invalid-name failures return no partial `entries`; successful responses always carry `truncated: false` ([wire type](<../../../device/device/src/http.rs#L926-L945>)).
- The success document has only `root`, `path`, `entries`, and `truncated`; an entry has only `name`, `kind`, and `len`. The recorded API tests assert those exact key sets, sorted output, and absence of content fields.
- The UI independently caps at 1000, accepts only known kinds and safe nonnegative integer lengths, requires `truncated === false`, and projects only the three allowed entry fields ([client guard](<../../../device/device/assets/panel-workspace.js#L746-L760>)).

### Refusal privacy

- Authorization failures omit `detail`; request/filesystem refusals use fixed panel sentences; capability and OS error text is never serialized ([mapping](<../../../device/device/src/http.rs#L978-L1025>)).
- The shared error shape omits `detail` when absent ([error body](<../../../device/device/src/http.rs#L3152-L3158>)).
- Tests assert exact refusal shapes and absence of host/root/target detail. The UI ignores server `detail` and selects only fixed local copy.

### Root isolation and authorization

- `AppState` retains only `config.files_root`; `files_shared_root` is absent from application state ([state](<../../../device/device/src/http.rs#L455-L469>)).
- The only accepted query parameter is one strictly decoded UTF-8 `path`; `root=shared`, duplicates, unknown parameters, malformed escapes, and non-UTF-8 encodings are refused ([query parser](<../../../device/device/src/http.rs#L875-L924>)).
- The handler checks the connected loopback peer and this boot's panel token before parsing or listing. It reuses the existing constant-time decoded-token comparison ([authorization](<../../../device/device/src/http.rs#L517-L541>)).
- The root label is always the literal `workspace`; the echoed path contains normalized relative components only.

### Absence of content and write surfaces

- The only new route is `GET /api/panel/files`; there is no panel read-content, preview, diff, upload, delete, rename, or write route.
- The implementation calls metadata listing only. File bytes, symlink targets, absolute host paths, and shared-root selectors are absent from the wire shape.
- The UI creates navigation buttons only for directories. File and `other` rows are plain text spans, not links or action controls.

### UI state honesty

- SSR starts in an explicit `loading` state with the list hidden; JavaScript distinguishes `loading`, `success`, `empty`, `refused`, and `failed` through status text and `data-state`.
- Rows are cleared before each request. The list is visible only for non-empty success; Retry is visible only for refused/failed states.
- A response is successful only when its normalized echoed path equals the normalized requested path. A mismatch retains the last verified breadcrumbs, renders no rows, and Retry repeats the pending path.
- Generation checks retire stale responses after newer navigation, pane hide, and `pagehide`.
- Fixed refusal copy is used; transport, timeout, malformed listing, and `files_unavailable` remain failures rather than empty/success states. Own-property lookup closes the inherited-key defect noted above.

### Breadcrumb bounds

- Breadcrumbs are rendered only from a validated matching response, under one literal `workspace` root.
- Client path normalization rejects empty components, `.`, `..`, and NUL before a request is built; response paths must pass the same normalization and exact requested-path comparison. Literal backslashes remain allowed for Unix-valid names and are encoded as `%5C`; the backend sandbox remains authoritative on every platform.
- Each ancestor button targets a normalized relative prefix; the current crumb is disabled and marked `aria-current="page"`. Refused or failed navigation never fabricate a current breadcrumb.
- The Unix-backslash compatibility gap is closed with display/navigation tests. Path depth is otherwise bounded by the host filesystem; the renderer does not impose a separate component-count cap.

### Keyboard, focus, and clipped-list scrolling

- The Files status is programmatically focusable. Request start moves focus there only when focus was already inside Files, before removing/hiding the active directory, breadcrumb, or Retry control; initial Files-tab activation keeps focus on the tab.
- A visible clipped Files list receives `tabindex="0"`; a fitting or hidden list does not. The policy runs after row/state/view changes and on window resize.
- Recorded Node tests cover clipped/fitting/hidden states and focus through loading, success, breadcrumb navigation, refusal, failure, and Retry.
- Real-Chrome evidence uses native Tab, Shift+Tab, Enter, and PageDown without resetting focus: directory navigation leaves focus on status, Tab reaches the clipped list, PageDown changes `scrollTop`, and breadcrumb return restores status focus.

### Real-Chrome evidence and gate integrity

- The final Rust-owned acceptance log at `69ece4e5` records **1 passed, 0 failed, 1005 filtered out** ([Chrome cargo log](<../../../.superpowers/sdd/2026-11-30-device-panel-files-readonly-v1/task-55-final-chrome.log#L1-L8>)).
- The final driver records Files fixture passes at 390, 1280, and 1440, the complete Files state/Retry interaction, and a final **66 cases / 35 interactions / pass** summary ([driver output](<../../../.superpowers/sdd/2026-11-30-device-panel-files-readonly-v1/task-55-final-driver.stdout.log#L1-L103>)).
- The final machine-readable result records empty/refused/failed distinctions, no fabricated refused path, keyboard Retry recovery, authenticated bounded requests, native long-list scrolling, and zero semantic failures ([results](<../../../.superpowers/sdd/2026-11-30-device-panel-files-readonly-v1/task-55-final-results.json>)).
- Screenshots were inspected for the refused state and the narrow long-list state: refusal shows only the verified root crumb, fixed refusal text, and Retry; the long list is visibly clipped and scrollable.
- No semantic, contrast, focus, viewport, timeout, or case-count threshold was weakened. The browser timing fixture changed from an unreachable HTTP URL to deterministic FTP, while retaining its typed-error, five-second, and failed-tab-cleanup assertions.
- The final full Rust suite records **1004 unit + 11 integration/gate tests passed, 0 failed, 3 pre-existing ignored**; all Files capability/API tests passed. Strict Clippy and fmt logs are clean.
- The canonical sequential full Node gate records **240/240 passed, 0 failed/cancelled** at final code head; focused Files evidence is 13/13. Sequential execution avoids competing Chromium instances without removing assertions or thresholds.

### Preservation of existing behavior

- Existing routes remain additive; no compatibility path was removed or rewritten.
- Panel token minting/header handling, Terminal behavior, Browser controls/cast behavior, and Follow-current mapping remain unchanged. Files is explicitly operator-selected and does not silently replace the current Terminal/Browser view.
- The fixture-only real-token handoff is confined to the test router; production token handling is unchanged.

## Resolved Cross-Task Gaps

1. **Shared capability race:** closed below both the existing MCP Files surface and the new panel endpoint with `cap-std` directory capabilities and a deterministic swap regression.
2. **API/UI name contract:** closed by allowing Unix-valid literal backslashes in client normalization/entry validation while retaining backend sandboxing and exact path-echo checks.
3. **Test infrastructure ownership:** the full Node gate is canonicalized as sequential and records 240/240 at final code head; the independent Rust-owned Chrome gate remains 66/35 green.

## Evidence Inventory

- [Complete initial review diff](<../../../.superpowers/sdd/2026-11-30-device-panel-files-readonly-v1/review-661f7ad7..12d58053.diff>) and [final fix diff](<../../../.superpowers/sdd/2026-11-30-device-panel-files-readonly-v1/review-12d58053..dbe24295.diff>)
- [Task 56 report](<../../../.superpowers/sdd/2026-11-30-device-panel-files-readonly-v1/task-56-report.md>) and [Task 56 review](<../../../.superpowers/sdd/2026-11-30-device-panel-files-readonly-v1/task-56-review.md>)
- [Task 54 report and fix addendum](<../../../.superpowers/sdd/2026-11-30-device-panel-files-readonly-v1/task-54-report.md>), [Task 54 review](<../../../.superpowers/sdd/2026-11-30-device-panel-files-readonly-v1/task-54-review.md>), and [limited rereview](<../../../.superpowers/sdd/2026-11-30-device-panel-files-readonly-v1/task-54-rereview.md>)
- [Task 55 sandbox fix report](<../../../.superpowers/sdd/2026-11-30-device-panel-files-readonly-v1/task-55-sandbox-fix-report.md>), [first limited rereview](<../../../.superpowers/sdd/2026-11-30-device-panel-files-readonly-v1/task-55-rereview.md>), and [compatibility follow-up rereview](<../../../.superpowers/sdd/2026-11-30-device-panel-files-readonly-v1/task-55-rereview-2.md>)
- [Files API/security ruling](<../../../docs/superpowers/reviews/2026-11-30-panel-files-listing.md>)
- [Final real-Chrome cargo log](<../../../.superpowers/sdd/2026-11-30-device-panel-files-readonly-v1/task-55-final-chrome.log>), [driver output](<../../../.superpowers/sdd/2026-11-30-device-panel-files-readonly-v1/task-55-final-driver.stdout.log>), and [machine-readable results](<../../../.superpowers/sdd/2026-11-30-device-panel-files-readonly-v1/task-55-final-results.json>)

## Final Ruling

**Approved.** The shared listing race, full Node evidence gap, Unix-name contract, inherited-key hardening, and follow-up internal-symlink compatibility finding are all closed with tests. Final evidence: Rust 1015 passed / 0 failed / 3 ignored, sequential Node 240/240, real Chrome 66 cases / 35 interactions. This review makes no release, merge, push, publish, or deploy judgment.
