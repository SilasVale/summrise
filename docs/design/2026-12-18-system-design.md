# System design: the Summrise local-first product (2026-12-18)

**Status:** design consolidation, 2026-12-18; candidate closeout 2026-12-19. Not a release record,
acceptance record or claim of a release. Repository `summrise-product`; the hostless candidate was
integrated on `mcp-ux` (off `main` `6af122a3`) and fast-forwarded into `main` at **`5ef77ce9`** on
2026-12-19 (final code HEAD; merge hash and gates recorded in
`/mnt/build/lanes24/lf-evidence/hostless-design/release-checklist.md`).

| Tag | Meaning |
|---|---|
| **[L]** | Landed on `main`: local-first slice 1, the host-based group slice 2, the published `v2.2.0` canary. |
| **[C]** | Hostless candidate (Slices 1–5 plus O8/O9/O10/MCP-usability fixes), implemented and independently reviewed on `mcp-ux` and merged to `main` 2026-12-19; **not released, deployed, tagged or reflected in the 2.2.0 mirror/pointer**. |
| **[F]** | Final direction from the 2026-12-18 MCP/UI design (repo home [2026-12-18-mcp-api.md](2026-12-18-mcp-api.md), rewritten 2026-12-19 under operator decision D11; decisions D1–D11 in `.../final-ui-mcp/design/DECISIONS.md`): **implementation in progress on branch `final-ui-mcp`**; not merged to `main`, pushed, released or verified; `v2.2.0` untouched. Task core (`task.*`) is committed on the branch (`e71df8a3`); the remaining surfaces are in progress. |
| unmarked | Applies across the design or states a boundary; not a claim that a feature ships. |

**Honest state.** The `v2.2.0` canary (`b4bf79e1`) is published and deployed to vm2/9VH/84T; its
remote MCP through the `vm2` hub has been unreliable since about 20:00 CST 2026-12-18, and that
host-relayed path is what the hostless candidate replaces. No hostless candidate and no final
MCP-UX build is deployed or tagged. **Final UI/MCP** is in progress on branch `final-ui-mcp`
(not merged, pushed, released or verified; `v2.2.0` untouched); its contract home is
[2026-12-18-mcp-api.md](2026-12-18-mcp-api.md) (D11 rewrite), its acceptance checklist is
[2026-12-19-final-ui-mcp-acceptance.md](2026-12-19-final-ui-mcp-acceptance.md) (draft; all rows
`NOT RUN — verification pending`), and its decisions are `.../final-ui-mcp/design/DECISIONS.md`
(D1–D11). Independent verdicts on the candidate: Slice 1 SIGN OFF,
Slice 2 APPROVE (at `1cf28a96`, mesh-split and clippy deltas checked at `78a712ca`), Slice 3 APPROVE
(at `0fcb97cf`, clippy delta checked at `7046eeb1`), Slice 5 **APPROVE at `5ef77ce9`**; P1-3 (page
ops/recovery blob, fresh-device pending recovery), R-7 effective proof-merge and R-8 strict order
are fixed in the candidate. Final closeout fixes before merge: `e76792ba` (mesh QUIC idle 900 s →
30 s while keeping the 10 s keep-alive, so quiet calls survive and a restarted node's stale kept
channel is detected; fixes the M5 pin-write drill regression from `357d070f`) and `5ef77ce9`
(`mcp_hub` M1 HTTP-200 expectations) + `adcd7c9e` (console-logic stamp). The candidate was
fast-forwarded into `main` at `5ef77ce9` on 2026-12-19 after the Lead gates (full CI workspace
tests exit 0, clippy `-D warnings` 0, dry run 0, page/build-web gates 0); the
migration CLI dry run is the only end-to-end migration evidence (no pilot, no `Local` cutover).
`docs/RELEASE.md` and `docs/design/2026-12-17-local-first-status.md` own release truth.

**Authorities.** [PRODUCT.md](../PRODUCT.md) (statement, model, page shape, design rules);
[hostless architecture](2026-12-18-hostless-group-architecture.md) (approved; decisions §13);
[local-first group architecture](2026-12-17-local-first-group-architecture.md) (page/product rules;
fixed-host parts superseded); [acceptance checklist](2026-12-18-hostless-acceptance-checklist.md)
(M1–M8, S5.1–S5.9, O8/O9/O10); [migration runbook](../operations/hostless-migration-runbook.md);
the 2026-12-18 MCP/UI design (repo home [2026-12-18-mcp-api.md](2026-12-18-mcp-api.md), rewritten under operator D11; authoritative for `[F]`) and the [final UI/MCP acceptance checklist](2026-12-19-final-ui-mcp-acceptance.md) (draft; NOT RUN);
[status handoff](2026-12-17-local-first-status.md), [docs/README.md](../README.md),
[ARCHITECTURE.md](../ARCHITECTURE.md), [CONNECT-MCP.md](../CONNECT-MCP.md); and the code for what
exists. PRODUCT.md and CONNECT-MCP.md were reconciled to the final design by the docs lane; the former differences and their resolution are in §8.

## 1. Functional Requirements (FR)

What the system must do. `[F]` = final-direction, in progress on `final-ui-mcp` (not merged/released/verified); `[C]` = candidate only.

### 1.1 Local machine and page — FR-L

- **FR-L1 [L]** Serve the operator page only on this machine's loopback origin `http://127.0.0.1:<device-port>/` behind the loopback and same-origin gate; expose no login route, operator token entry, operator session cookie, public console origin or vendor cloud in the runtime path; [C] send `X-Frame-Options`, `Content-Security-Policy: frame-ancestors 'none'` and `Cache-Control: no-store` on `/` and `/api/*` (O8).
- **FR-L2 [L]** On first run show one onboarding card — `Use this machine only`, `Create a group`, `Join a group`; `Use this machine only` enters Machine with no Fleet, first run lands on this machine's Terminal, and Create/Join stay reachable from the group chip and rail footer.
- **FR-L3 [L]** Always provide Machine's six tabs — Terminal, Screen, Files, Runs, Tools, Machine — with no group and no network; show terminal/SSH/serial sessions, screen, files under declared roots, runs, the full built-in and plugin catalogue by capability, and machine health/update/host facts/recent local operations; a local tab never reads Fleet, and an unanswered read becomes a named error with Retry, never an unbounded skeleton.
- **FR-L4 [L]** Present Fleet (Overview, Machines, Activity, Access) only while joined; never mount Fleet routes on a local-only machine; resolve unknown or invalid routes to this machine's Terminal; remember the last valid route and selected machine locally.
- **FR-L5 [L]** Provide the local MCP doors — `POST /mcp` with the install token from `<data>/token`, and `POST /api/local/mcp` for the page's Machine tabs (raw JSON-RPC 2.0, loopback and same-origin, no token) — and show the MCP access card without a group (avatar menu); AI tokens never grant page access or group admin.
- **FR-L6 [L]** Serve the page in the one Electron desktop shell with the native Windows titlebar, a minimal tray, and an offline page when the local page does not answer; no WebView2, Node runtime or second operator surface; plugin installation states that it runs code with machine privileges.
- **FR-L7 [F]** Adopt the final AI-operations layout on the same rail/tab architecture: AI-operations sidebar (tasks, plan, call cards, approvals, pause/takeover), display stage (Browser/Terminal/Files/Runs windows plus Screen) and topbar task; keep `aria-current`, keyboard, contrast and `gate:local` semantics; no AI task shows "No AI tasks" with recent tasks/clients.

### 1.2 Self-hosted group — FR-G

- **FR-G1 [C]** Let a group be the operator's own machines sharing one signed group state (members, admins, policy, epoch, token metadata), stored locally on every member and merged peer-to-peer; one group per machine; no host service, port or address. The landed 2.2.0 canary still runs the earlier host-backed group, retained for rollback only.
- **FR-G2 [C]** Let any installed machine create a group locally: genesis generation 0 with nonce, name, recovery-anchor public key, creator as first admin and epoch 1; require the 64-hex anchor public key generated and kept offline; no in-page keygen and no create-without-anchor.
- **FR-G3 [C]** Let an admin issue a single-use, member-only invite (random 128-bit code, hash only stored, short TTL, current-epoch binding, 16-live-invite cap) and show the code/URI once with unsigned bootstrap hints; every fence clears outstanding invites, and a removed device can re-join only with a fresh invite causally after its removal/leave. A joiner verifies group ID, genesis/fence chain and invite (hints are never truth), fetches only join data through the pre-membership RPC, signs `member.add` with the invite witness, and becomes a member only after peers verify and merge it; bad invites change no state and answer a named error.
- **FR-G4 [C]** Require admin promotion to select a current member in Fleet, collect the target's local acceptance (admin-acceptance signature) and the current-admin quorum `q(A) = floor(|A|/2) + 1`; a pairing code is correlation UX only and never authority.
- **FR-G5 [C]** Apply membership and admin changes only through canonical rules: at most one admin removed or demoted per fence; no admin fence can empty the admin set; admin removal/demotion/leave, policy change and recovery bump the token epoch; non-admin removal tombstones tokens scoped to that device without a global epoch bump.
- **FR-G6 [C]** Support an offline Ed25519 recovery anchor: only an anchor-signed recovery fence can set or rotate the anchor public key; it resets members and a non-empty admin set (admins ⊆ members), bumps the epoch, carries no live tokens at the new epoch but keeps only the unexpired prior revocations (tombstones), and re-folds an applied admin branch; every newly added or re-admitted device signs member acceptance and a newly added non-member admin also signs admin acceptance, while promoting an existing member needs no admin acceptance; admin quorum cannot rotate the anchor.
- **FR-G7 [C]** Resolve same-generation admin-fence conflicts deterministically: same eligible signer set → lowest `record_id`; different eligible sets → no winner (deadlock at the previous fence, admin changes paused, page shows recovery-needed) until an anchor recovery fence; re-fold to the common head and drop the losing branch, its included/derived operations and invites (reissue required). Provide online mesh co-sign and offline signed-blob exchange with pending/sign/withdraw/decline/expiry states and no privileged proposer.
- **FR-G8 [C]** Carry sync, join, proposals, MCP calls and audit fanout over pinned peer-to-peer mesh sessions; optional broker/relay/STUN is untrusted transport only and never grants authority; no public listener, vendor DNS/TLS or relay authority; page remote calls and group AI calls must work with the old hub/group-host process stopped, one direct hop, target never forwards. Presence is this machine's own authenticated observation within 45 s, labelled "as seen by this machine" and advisory; after a removal fence merges, the removed device keeps local data/tabs, shows `joined:false, removed:true`, is refused, and needs a fresh invite; a partitioned member keeps its last merged state and shows out-of-sync.

### 1.3 AI client integration and MCP — FR-M

- **FR-M1 [L/C]** Keep the four doors distinct — `/mcp` install token; `/mcp/all` fleet token only (direct target, explicit machine list); `/api/local/mcp` page bridge (loopback same-origin, no token); `/api/group/mcp` page group proxy (page caller grant only, never an AI token) — and support `initialize`, `tools/list` and `tools/call` for built-in and plugin tools; AI tokens never open the page or admin rights.
- **FR-M2 [C]** Bind Sessions and transactions to a holder (stable page-holder id for page calls, token id plus caller for AI tokens, install/panel/legacy identities where applicable); only the holder may read, attach, write or close its Session or use its transaction; a foreign read returns `session_not_owned`, never `txn_required`; the page never auto-attaches or polls another holder's Session and stops with jittered backoff; owner close/diagnostic reads need no new transaction; the page-holder id survives grant renewal; moving a bearer token to another caller loses its Sessions.
- **FR-M3 [C]** Implement direct one-hop group MCP with target-side verification: caller membership; credential kind/door; token hash, revocation, expiry, epoch, scope, tool and destructive policy; or page-grant signature, caller, target, group, epoch, nonce, expiry, scope and destructive policy; the target authenticates the caller and credential itself, never trusting the caller gateway, and never forwards.
- **FR-M4 [C]** Enforce the deadline hierarchy and client floors: gateway 30 s (non-`tools/call`), 60 s (ordinary), 630 s (`runs.*`); caller HTTP floors 35/65/640 s; target returns by 25/55/625 s; tool budget 20/50/620 s; a 43 s `runs.exec` returns its result or structured timeout/cancel, never a gateway 502 while the tool runs; over-budget calls fail structured before the caller floor; an explicit async run returns a run id by 625 s; the target kills its process group on timeout; caller disconnect cancels by default for `runs.exec`.
- **FR-M5 [C]** Return MCP-readable failures on `/mcp/all` as HTTP-200 JSON-RPC errors or `isError` tool results carrying `code`, `trace`, `cause`, `target`, `tool`, `may_have_run`, `retryable`, `next_action` and optional `retry_after_ms`; transport/protocol failures keep HTTP statuses (401/403/404/413/429/503/504); `may_have_run` is true only for a sent `tools/call` that timed out or never answered (or hit internal/bad-gateway), never for refusals or `tools/list`. Audit every call: local rows (`scope: local`) at the serving device; group rows (`scope: group`) at caller and target, joined by trace (target authoritative; caller `sent_unacked` when no answer); refusals carry error kind; no payloads or plaintext tokens; local-only rows stay local; Activity fans out group rows from reachable members, names partial/unreachable peers and is advisory.
- **FR-M6 [C]** Keep `txn.begin/commit/abort` as legacy/compat aliases for existing clients, with `commit`/`abort` as declarations that do not revert side effects; keep legacy `txn_*` error codes for old tools; new clients use `task.*`; page and new clients never show `txn`.
- **FR-M7 [F]** Provide the Task API as the new client's single entry: `task.begin {title, plan?, device?}` → `{task_id, state:"running", started_at_ms, plan}`; `task.update {task_id, plan?, title?}`; `task.end {task_id, outcome:"completed"|"aborted", reason?}` → receipt (`calls`, `failures`, `refusals`, `approvals`, `sessions`, `duration_ms`); `task.status {task_id}`; title 1..=200 single-line characters, plan ≤12 steps of ≤80 characters, reason ≤200; only the task holder may update, end or read it.
- **FR-M8 [F]** Bind Calls to a Task via `_meta.summrise = {"task":"<task_id>","plan_step":<0..n>}` or inheritance from a named Session of that task; reject mismatches with `task_session_mismatch`, missing context with `task_required`, and unknown/ended/foreign tasks with `task_unknown`/`task_ended`/`task_not_owned`; `task.end` stops new calls (`task_ended`) but keeps terminal Sessions and Runs for the operator (browser pages close with the task per existing rules).
- **FR-M9 [F]** Treat Task as the public working context and transaction (multiple Sessions, many Calls; Sessions belong to the Task holder; `txn` internal/compat only); make each Call one action card and one audit begin/end, with title from `tool` plus normalized arguments, step title when `plan_step` is set, state from events and duration from `ms` (never AI-supplied display copy); optional plan with Step = 1..n Calls, counted by step; add `browser.click {selector, button?}` and `browser.type {selector, text, submit?}`; with no plan show "N calls run / M waiting for approval", not `3/5`.
- **FR-M10 [F]** Implement Approval as the operator's decision on one concrete Call, separate from Authorization: Allow/Deny/Ask from token scope and policy; Deny cannot be bypassed; Ask or a policy match creates a pending approval on the target without executing; pending → `allow_once`/`denied`/`expired`/`cancelled`/`unavailable`; allowed calls execute once with the same parameters; no "always allow", no parameter change, no AI self-approval; only the target machine's local loopback, same-origin page decides; group remote pages stay read-only. Default policy: ask for `terminal.write`, `runs.exec`, `files.write`, `files.mkdir`, `host.restart`; allow browser `open/navigate/eval/click/type`; never ask for reads; operator can adjust per machine/client in Access with audited changes, AI cannot.
- **FR-M11 [F]** Implement read-only Observation on local `GET /api/local/observe` (SSE) and group `GET /api/group/observe`: frames carry `task_id`, `session_id`, `tool`, `call`, `client` and state; terminal screen text ≤2 fps, browser JPEG ≤2 fps with size caps, Run output tail; no input, write, resize or close; no holder change; no persistence or replay; no call-record entry; ends on page close, task end, session end or holder change; Files and Screen are not observation channels.
- **FR-M12 [F]** Implement Pause, Takeover and Handover on the target machine's local page only: pause a task or all local AI calls (new calls refused `operator_paused`/`task_paused` with a retry hint; page calls unaffected; in-flight calls finish unless the operator cancels; only the operator resumes); takeover pauses the task, waits for or cancels in-flight calls on selected Sessions (default all active), and atomically hands those Sessions to the local page holder (task state `handed_over`); the operator continues in the same Terminal/Browser window, may hand back or end the task; handover persists across page close/reload; AI cannot take back or self-restore; remote group pages cannot approve, pause or take over.
- **FR-M13 [F]** Record `initialize.clientInfo.name/version` per MCP connection/token and surface `client_name`/`client_version` in audit and `/events`, falling back to the token name or "local AI"; `clientInfo` is attribution, not identity proof; show connected AI clients, approval policy, tokens and endpoints in Access.

### 1.4 Group workbench and Fleet — FR-F

- **FR-F1 [L/C]** Render Fleet only while joined: Overview (group facts, role, sync/recovery state, anchor, epoch, machines with local presence, pending admin changes, Invite a machine), Machines (role, presence, reachability, promote/remove), Activity (group-scope rows from reachable members, partial/unreachable named), Access (local `/mcp` plus install token, group `/mcp/all` plus fleet tokens, config, scope, mint/reveal/revoke, epoch/anchor/migration facts); the hostless read model and states are [C].
- **FR-F2 [L/C]** Keep group facts on the page, not in a destination: topbar group chip, rail footer and group panel with group ID, name, role, admins, members, sync state and last merged time, anchor fingerprint, token epoch, both MCP endpoints and Invite/Promote/Admin changes/Recovery/Rename/Leave; panel and sheets are sheets.
- **FR-F3 [C]** Distinguish hostless states: not joined; joined fresh; joined with zero peers reachable (cached facts plus Retry, local tabs unaffected); stale/syncing; specific peer unreachable; pending co-signature; target acceptance pending; removed after sync; removal pending sync; admin-conflict deadlock (only anchor recovery resolves it; included ops/invites reissued); recovery needed; never a host/host-address state.
- **FR-F4 [C]** Enforce Access rules: admin-only token management; explicit non-empty machine-list selection (no "all group machines"); plaintext shown once; revoke in one action; epoch/anchor/migration facts; `last_used` shown as "Not tracked — see Activity"; label ownership in `terminal.list` and the UI (holder labels) and never auto-attach to another holder's Session. Expose recovery/proposal UI: pending proposals, signers and missing signers, accept/decline/withdraw, expiry, offline blob import/export, anchor recovery import/accept, admin-conflict explanation and invite-reissue warning.
- **FR-F5 [C]** Keep page and landing copy free of host/host-address/"all group machines" wording; explain invite reissue, co-sign pending/deadlock and recovery; preserve the light brand, design rules 1–18, `aria-current`, keyboard/contrast/layout gates and `gate:local` semantics; reflect group state in the tray/tooltip.
- **FR-F6 [F]** Apply the final visual system and AI-operations page to the same navigation and tabs, updating page tests/contracts in the same change; observation windows are labelled read-only with no editable cursor or input; no second navigation.

### 1.5 Migration, rollback and legacy boundary — FR-X

- **FR-X1 [C]** Export a signed migration bundle from the 2.2.0 host: allowlist (no stale rows), group name, member IDs/names/roles, workspace epoch E, token records valid at E (hash only, explicit device scopes, plugin tool names, `allow_destructive`, expiry), legacy `None` epoch mapped only at E=1, `device`-kind and expired tokens excluded, pre-cutover token IDs/hashes and rollback metadata, audit digest, host signature and bundle hash; no bearer tokens or invite codes.
- **FR-X2 [C]** Build hostless genesis from the bundle: new 64-hex group ID from nonce, epoch E, anchor public key, post-migration admins (all sign), members from the allowlist and migrated tokens; genesis binds the bundle hash and rollback metadata digest; the old-host signature authorizes export only, never genesis authority; import is idempotent and refuses a different genesis over an existing ledger.
- **FR-X3 [C]** Enforce the flag-day barrier: stop the old host and verify `/mcp/all` and group RPC are silent before any hostless write; no dual-running authority; maintenance window with all members upgraded recommended; import with `--retire-legacy` moves `control/`, `secrets/`, `role.json`, `group.json` and `group-client.json` to the offline backup and refuses `legacy_authority_present` without retirement; hostless state lives in `<data>/group-hostless/v1/`, which 2.2.0 cannot interpret as authority. Refuse legacy authority on hostless targets (old host/console/root/subkey grants, routes, control facts, old token frames, old group RPC); hostless ignores old `control/`, `group.json`, `group-client.json`; no auto-learn of `host_peer_id`.
- **FR-X4 [C]** Provide executable rollback: clean before any hostless admin write (stop hostless, restore backup and 2.2.0 binaries, restart, re-enroll); lossy after writes (option b: restore, revoke every named pre-cutover token, re-enroll all, every member leaves 2.2.0 host mode, hostless-minted tokens lost, no E+1 dependency); `rollback-plan`/`rollback-check` report the decision through snake_case plan fields (`rollback_class`, `rollback_option`, `revoke_on_restored_host`, `revoked_during_hostless`, `hostless_minted_lost`, `device_kind_replacement_required`, `re_enroll_members`, `leave_host_mode_required`, `option_a`); no tag/mirror move, auto-downgrade or forbidden shortcut.
- **FR-X5 [C]** Provide the offline anchor ceremony (P1-3 candidate, in integration): keygen only on the offline medium with fingerprint verified and an offline backup; `anchor-head [--proof-out]` from an honest synced member or backup (a bare non-genesis head is not a chain proof) → `anchor-prepare` → `anchor-sign` → `anchor-verify [--import-out/--blob-out]` → page import of the raw signed fence JSON or `{fence,genesis,fences}` wrapper / base64url blob, or `anchor-blob`; stale or losing `prev_fence` rejected; rotation signed by the outgoing anchor; acceptance as in FR-G6.
- **FR-X6 [C]** Retire canary transport workarounds once direct reachability is proven with the host stopped: oracle STUN/UDP forwarder, 84T local broker, hub UDP target file, work reverse tunnel and hub `/mcp/all` relay; point work at a direct member `/mcp/all`; record before/after topology; keep the work bridge as transport; pilot on a new test group before migrating `Local`; keep `v2.2.0` tag/mirror/pointer/canary untouched; issue fresh invites after cutover.

### 1.6 Failure handling and limits — FR-E

- **FR-E1 [C]** Bound and shape failures: target offline/unreachable → 503 plus `Retry-After`; rate limit → 429 plus `Retry-After`; timeout/cancel → 504 with structured payload and trace; stale epoch → 401 `stale_epoch` with direction; unknown/removed/non-member → `unknown_device` or generic refusal (anti-oracle); oversized → 413 before dialing or mutation; malformed → closed refusal. Give actionable remediation: `stale_epoch` distinguishes `caller_behind`, `target_behind` and `token_stale`; `token_not_synced` differs from `invalid_token`; restart hints name the needed restart; slow/unavailable lookup returns a fast named error plus `Retry-After`, never a 3 s broker cliff or hang; cached/direct candidates first; a failed group read never blanks a local tab, a local tab never reads Fleet, and every 5xx/timeout carries a trace and cause.
- **FR-E2 [C]** Enforce caps (16 members, 16 live invites, 64 tokens including tombstones, snapshot ≤1 MiB, 512 fences, 1024 stored ops, 256 ops per fence, 8 copies per fence, pending ≤32 proposals / 64 ops / 512 KiB, 8 MiB HTTP body, 1 MiB mesh frame, 8 MiB group audit file, 200 Activity rows per peer per page) and rate limits/backpressure (per-peer op limits: ping 120/min, sync 60/min, push 120/min, join 10/min, propose 120/min, withdraw/decline 60/min, per-invite join 20/min; direct calls 240/min per peer; effective proof merges 30/min per peer, with no-op proofs (proof head already at or behind the target) not counted and not merged (R-7 fix under way; candidate behavior); audit reads 60/min; per-caller/tool refusal rate limit with `retry_after_ms`; bounded refusal cache/audit aggregation; Activity fanout 1.5 s per peer and 5 s overall; probes 15 s, sync 20 s; page backoff with jitter). Cap overflows return named closed refusals and never change valid state.
- **FR-E3 [C]** Preserve durability and restart behavior: atomic owner-only writes (private sibling, `sync_all`, rename, directory fsync), size-bounded decode, fail-closed on corrupt, foreign, oversized or looser-mode files; `ledger.json` is the only authority and canonical state is recomputed on load; losing `node.json` or `presence.json` never changes the signed chain; malformed state is a closed error, never a silent reset.

## 2. Non-functional Requirements (NFR)

| Area | ID | Requirement |
|---|---|---|
| Security | **S1** | The local OS account is the operator boundary: the page is loopback-only behind a same-origin gate, with no operator password, session cookie, login route, public console origin or vendor cloud in the runtime path. |
| Security | **S2** | Credential separation is strict: install token for local `/mcp`; fleet token for `/mcp/all`; page grant for `/api/group/mcp`; page bridge loopback-only; AI tokens never grant page access or admin rights, and page grants/install tokens never open AI-client doors. |
| Security | **S3** | Every target verifies caller membership and its own credential; brokers/relays and caller gateways are never authorities; removed members cannot forward; legacy host/console/root/subkey authority is refused; group admin is a per-device role, not a browser session. |
| Security | **S4** | Holder ownership binds Sessions and transactions; a foreign read returns `session_not_owned`; the page never attaches to or polls a foreign Session; observation is a read-only projection; takeover is an explicit, audited handover. Operator-only decisions (approval, pause, resume, takeover, handover) happen only on the target machine's local same-origin page; remote pages are read-only; AI cannot self-approve, self-resume or take Sessions back. |
| Security | **S5** | Group state is safe under concurrency and replay (canonical fence chain, quorum/acceptance, non-empty admin set, one removal per fence, anchor-only rotation, fresh-invite re-admission, monotonic tombstones, replay caches). Data minimization: no token plaintext, invite code, grant or bearer in logs, replicated state, audit payloads or evidence; no public listener or vendor dependency; audit stores no payloads. |
| Directness / latency | **P1** | Group calls are direct one-hop caller-to-target calls over the mesh; no host relay, no second hop, no per-call broker route-lookup cliff; a hub or former host is an ordinary peer; calls must work with the hub/host process stopped. |
| Directness / latency | **P2** | Deadline hierarchy: caller HTTP timeout > gateway deadline > target return point > tool budget (30/60/630 s gateway, 35/65/640 s caller, 25/55/625 s target); a 43 s `runs.exec` must not trigger the old 31 s gateway 502; clients below the floor raise it or use an async run. |
| Directness / latency | **P3** | Page and sync budgets: page group reads 7 s and actions 10 s, above the device's 5 s read / 8 s action budgets; page sync wait defaults to 1.5 s and caps at 3 s; Activity fanout 1.5 s per peer and 5 s overall; presence probes 15 s, sync 20 s, presence window 45 s, stale 60 s; no 1 Hz polling (O9/O10). |
| Directness / latency | **P4** | Candidate lookup: cached direct candidates first; freshness 15 s, stale 120 s; direct phase bound 3.5 s, lookup bound 8 s, minimum lookup 400 ms; a slow/unavailable lookup returns a fast named error with `Retry-After`; N=16 fanout load is measured before fixing budgets. |
| Reliability / durability | **R1** | Signed records are immutable and canonical state is a pure function of them; conflicting or anchor-recovery fences re-fold from records; corrupt, foreign, oversized or looser-mode stores are closed errors, never silent resets. |
| Reliability / durability | **R2** | Partition behavior is explicit: last merged state retained, out-of-sync shown, local tabs working, reachability until peers merge a removal, admin changes may block or deadlock, anchor recovery resolves conflict, revocation is eventual on a partitioned target. |
| Reliability / durability | **R3** | Restart/crash safety: state is persisted atomically before in-memory adoption; `node.json`/`presence.json` are non-authoritative; pending ops/proposals live in `node.json`; import is idempotent; restart hints appear where state was captured at launch. |
| Reliability / durability | **R4** | Migration/rollback are executable and reversible as specified: backup before stopping the old host; clean rollback before hostless writes, lossy option (b) after writes; dry run and test-group pilot before `Local`; no auto-downgrade, moved tag/mirror or hostless state read as 2.2.0 authority. No HA/failover promise: offline targets, offline quorums, lost admin keys and lost anchor are honest limits; group cap 16 with all-to-all sessions; anchor loss removes break-glass and anchor compromise is root. |
| Observability / audit | **O1** | Every call leaves an audit row: local rows at the serving device, group rows at caller and target joined by trace, with tool, outcome, caller/peer, credential kind/id (never secret), holder, session/txn, epoch, trace and duration; refusals carry the error kind; target row is authoritative for a served result; caller records `sent_unacked` otherwise. Fleet Activity is an advisory union of group-scope rows from reachable members only, bounded in time/rows, deduplicating by trace and naming unreachable peers/observation time; it is not complete or tamper-evident. |
| Observability / audit | **O2** | The page reads one data plane — `/events` (self-only SSE), local audit/journal and group fanout — never a new AI-operations database; observation is not persisted; Activity is a Fleet view of Record; refusal aggregates/rate limits prevent audit storms; `/events` carries running calls and pending approvals; no secrets; `last_used` is not replicated. |
| Operability / migration | **M1** | Offline anchor custody: seed only on the offline medium plus backup, owner-only, fingerprint verified on both media, separate from every member key, never in a runtime data directory or the migration bundle. |
| Operability / migration | **M2** | Migration binding: bundle signed by the pinned old-host identity; genesis binds bundle hash and rollback metadata digest; old host authorizes export only; allowlist explicit; token mapping deterministic; no bearer tokens, invite codes or old host credentials carried. |
| Operability / migration | **M3** | Operator ceremony and flag day: one-shot CLI (`summrise-device hostless-genesis ...`) and wrappers print one JSON report on success and a named refusal (`code: detail`) on failure with exit 0/1/2; import is idempotent; the stopped-host guard refuses pre-retirement import; dry run proves CLI dispatch/report/exit paths, not live cutover. The cutover is operator-run, one-way, after pilot and sign-off; rollback decision recorded before cutover; backup/restore/reinstall tested; topology before/after and removed workarounds recorded; `v2.2.0` tag/mirror/pointer/canary untouched; status/RELEASE/PRODUCT/client docs state the true canary and candidate state (a skipped row is "not run"). |
| Resource / platforms | **C1** | Acceptance runs on a 6-core / 11 GB host: at most two cargo builds at once, `CARGO_BUILD_JOBS=1–2`, private targets via cargo-slot, no parallel full suites, no builds concurrent with live-canary validation; record `free -h`, `uptime`, `df -h /mnt/build`; heavy zram swap is a failure signal; rerun isolated when load exceeds 30. |
| Resource / platforms | **C2** | Windows is the execution target (lifecycle/upgrade on `windows-latest`); Linux runs portable Rust tests; `cargo xwin check` is compile-only; macOS smoke is provisional. The page is React 19 embedded in pinned Electron/Chromium with no runtime Node or WebView2. Transport is pinned QUIC/TLS mesh over the private network; one group per machine; 2.2.0 boundary, namespace isolation and legacy refusal hold. |
| UX / design / accessibility | **U1** | One light brand mark only (white tile, ink S, orange arc); white ground, ink `#121214`, orange accent `#e8590c`, no dark mode; brand gate and fingerprint flow enforced. |
| UX / design / accessibility | **U2** | Every state has words and a next action; every unanswered read becomes a named error with Retry, never an unbounded skeleton; copy is verb-first, sentence case, no jargon before definition, no policy language; trust is stated where granted (plugin install runs code with machine privileges). |
| UX / design / accessibility | **U3** | Keyboard and measured accessibility: Skip to content first, Tab-reachable actions, visible focus, Escape closes sheets, one `aria-current="page"` per navigation group; measured contrast/type (shared token contract; local palette follow-up; independent audit 0 failures across 18 states); rendered-page layout gates at 390/768/1280. |
| UX / design / accessibility | **U4** | Design rules 1–18: one primary action and accent, progressive disclosure, at most four blocks above the fold at 1200×800, motion 120–180 ms with reduced-motion completeness, common task in at most three steps, one intention one path, deletion as part of design. |
| UX / design / accessibility | **U5** | Real-browser and real-process proof: `gate:local` (fixture legs plus real-device and hostless joined-group legs where applicable), jsdom/typecheck/build and `cargo test -p summrise-console-page`; jsdom alone is not a browser proof; old pre-local-first gates and screenshots are retired. |
| Honesty / status | **H1** | No document, page, tray or release note claims a release, deployment, acceptance or gate that did not run; the hostless candidate is merged to `main` (`5ef77ce9`), not released; the 2.2.0 canary's hub-relayed MCP is unreliable; the final MCP-UX direction is in progress on `final-ui-mcp` (not merged/released/verified). |
| Honesty / status | **H2** | `docs/RELEASE.md` and the status handoff carry the current truth; 2.2.0 canary, 2.2.1 incident, hostless candidate and final direction are distinguishable; pending operator decisions are named as pending. |

## 3. Core Entities

Final vocabulary: **Task** = workbench work unit; **Session** = live object (terminal/SSH/serial, browser page, run); **Call** = one `tools/call`/action card; **txn** = internal/compat; **Client** = AI client; **Authorization** = what the client may do; **Approval** = operator decision on one Call; **Observation** = read-only; **Pause/Takeover/Handover** = operator actions. `[F]` = final-direction, no code yet.

| Entity | Meaning and identity | Key fields | Lifecycle, ownership, invariants | Home |
|---|---|---|---|---|
| **Device / Machine** | Real machine running `summrise-launch` and `summrise-device`; one group at most. Identity: Ed25519 key pair; peer id = public key hex. | peer id, name, addresses, role, local port, version | Install, onboard, create/join/leave/remove, upgrade; operator boundary = local OS account; member iff in canonical snapshot; no public listener. | `device/launch`, `device/device`, `<data>/identity.key`; design §6.1 |
| **Group** | Set of machines sharing one signed group state; not a host. Identity: 64-hex `SHA-256` over domain tag `summrise-group-id-v1` plus the canonical unsigned genesis body. | id, name, members, admins, policy, epoch, anchor pubkey | Create, rename, migrate; one group per machine; no host service/port/address; rename keeps ID. | `group/fence/model.rs`, `chain.rs`; design §6.1 |
| **Member** | Device in canonical `Snapshot.members`; role member or admin. | device id, role, local presence observation | Admitted by fresh invite + `member.add`; leaves/is removed; admin removal only by fence; admin ⊆ members; cap 16. | `fence/model.rs`, `reduce.rs`, `hostless/node.rs` |
| **Invitation** | Admin-signed single-use member-only invite; identity `invite_id`; code hash only (128-bit code). | id, issuer, code_hash, expires_at_ms, target_device_id, epoch, used_by | Mint/revoke/consume; every fence clears; live cap 16; TTL 1 min–1 h (~10 min proposed); re-join needs fresh invite causally after removal; race winner lowest `record_id`. | `fence/model.rs`, `hostless/protocol.rs` |
| **Token** | AI-client bearer: install token (`<data>/token`, local `/mcp`) or fleet token (`srm_…`, `/mcp/all`). Identity: token id; hash-only registry. | id, name, token_hash, kind, explicit `device_ids`, tools, allow_destructive, expiry, issuer, epoch | Admin mint (plaintext shown once); target verify; revoke = monotonic tombstone; epoch bump stales old tokens; `device` kind retired for hostless; `last_used` not replicated. | `fence/model.rs`, `mcp/door.rs`, `hostless/node.rs` |
| **Page caller grant** | Short-lived device-signed page credential for `/api/group/mcp`; not a token. Identity: `jti` + caller/target binding. | domain `summrise-group-page-grant-v1`, group, caller, target, target_epoch, scope (`page`/`tools_list`), tool, allow_destructive, page_holder, iat, exp, jti, signature | Minted per caller→target call; renewed for same page-holder id; TTL 5 min (max 6); replay cache 4096; never logged/replicated; accepted only on `/api/group/mcp`. | `group/direct_mcp/frame.rs`, `mod.rs`; design §6.5 |
| **Holder** | Ownership party for a Session, transaction or Task. | kind + id: `page:<caller>:<page_holder>`, `token:<token_id>:<caller>`, `install`, `panel`, legacy `console:operator`/`grant`/`mesh` | Only holder reads/writes/closes its Session or uses its transaction; foreign read → `session_not_owned`; page-holder id survives renewal; moving a bearer changes holder and loses Sessions. | `device/core/src/session/holder.rs`, `direct_mcp/frame.rs` |
| **Session** | Live object returned by a stateful tool: terminal PTY, SSH/serial link, browser page, or run. | session id, kind, holder, task_id [F], label, state | Created by task calls; owned by task/session holder; window shows it; Files and Screen are not Sessions; retained after task end except browser pages. | `device/core/src/session`, `capabilities/*`; contract §1 |
| **Task** [F] | AI work unit on a target machine: `task_id`, title, optional plan, state, machine and AI client. | task_id, title (1..=200), plan, state (`running`/`handed_over`/`completed`/`aborted`/`expired`), timestamps, device, client | Created by `task.begin`; holder = initiating client (token + caller) or operator after handover; multiple Sessions and Calls; ends by `task.end` or expiry; ended tasks refuse calls `task_ended`. | contract §1, §3.1; in progress on `final-ui-mcp`, not verified |
| **Plan / PlanStep** [F] | Optional ordered declaration; Step = 1..n Calls via `_meta.summrise.plan_step`. | plan (≤12 steps), title (≤80 chars), current step | Declared/updated by `task.begin`/`task.update`; untrusted text, escaped, never used for auth/routing; no plan → no `3/5`. | contract §1, §3.3; in progress on `final-ui-mcp`, not verified |
| **Call** | One `tools/call`: one action card and one audit begin/end. Identity: call/trace. | tool, normalized args summary, trace, duration, result, task_id [F], session_id, plan_step [F], may_have_run | Admitted by Authorization (+ Approval [F]); bound to a working transaction/Task; starts, waits, completes, fails or is refused; title derived from tool + args. | `mcp/call.rs`, `mcp/audit.rs`, `direct_mcp/exec.rs` |
| **Transaction (`txn`)** | Internal working/authorization envelope; legacy public name kept as compat. Identity: txn id + holder. | id, holder, purpose, session binding, observed calls/failures/refusals/duration | `txn.begin/commit/abort` are task begin/end aliases [F]; commit/abort declarations do not revert side effects; audit keeps `txn` and `task_id`; page/new clients do not show `txn`. | `mcp/txn_lifecycle.rs`, `mcp/call.rs`, `http/txn_facts.rs` |
| **Approval** [F] | Operator decision on one Call; distinct from Authorization. | approval_id, task, call/trace, tool, arg digest, session, holder, expires_at, decision | `pending` → `allow_once`/`denied`/`expired`/`cancelled`/`unavailable`; no execution while pending; one-time, same args; only target local page decides; no always-allow; current candidate has token `allow_destructive` plus `approval_required` compat refusal (`-32002`). | contract §3.4; current `mcp/call.rs` |
| **Observation** [F] | Read-only frame/snapshot channel showing an AI task's Sessions to local or member pages. | stream (SSE/mesh), task_id, session_id, tool, call, client, state, frame kind/rate | Read-only; no input/write/resize/close; no holder change; not a tool or call record; no persistence/replay; ends on page close, task/session end or holder change; backpressure drops frames; Files/Screen excluded. | contract §3.5; in progress on `final-ui-mcp`, not verified |
| **Fence** | Signed administrative checkpoint; canonical chain node. Identity: content-derived `record_id` over `{v, group_id, kind, parents, body}`. | generation, prev_fence, reason (genesis/admin_add/admin_remove/admin_leave/policy/epoch_bump/compact/recovery), snapshot, ops, signatures, admin/member acceptances, anchor_sig, id | Generation 0 = genesis; prev = canonical head; at most one admin removed/demoted; same-eligible tie lowest `record_id`; different eligible sets deadlock; anchor recovery wins; losing branches are history only. | `group/fence/model.rs`, `chain.rs`; design §6.2 |
| **Snapshot** | Complete post-state carried by a fence. | name, members, admins, epoch, anchor_pubkey, policy, tokens, revocations | ≤1 MiB; no live invites; admins non-empty ⊆ members; epoch monotonic; active tokens kept only when epoch unchanged; recovery keeps no live tokens and only unexpired prior revocations; compact prunes expired tokens/tombstones. | `fence/model.rs`; design §6.2 |
| **Operation (op)** | Signed non-fence change referencing the canonical head. | author, fence_id, parents, payload, sig, id | `invite`, `invite.revoke`, `member.add`, `member.remove`, `leave`, `token.mint`, `token.revoke`, `settings.rename`; applied only on current fence; dropped if not in a new snapshot (reissue); revoke/remove win ties. | `fence/model.rs`, `reduce.rs` |
| **Proposal** | Pending fence body/snapshot hash co-signed by admins; not authority until threshold. | fence body/hash, proposer, eligible signers, collected/missing signers, pairing code, state, expiry | Online `propose`/`withdraw`/`decline` via mesh or offline blob; no privileged proposer; page shows pending/sign/withdraw/expiry; TTL 24 h; pending cap 32. | `hostless/node.rs`, `fencebuild.rs`, `hostless/store.rs` |
| **Recovery anchor / proposal / record** | Offline Ed25519 anchor key pair (public key in snapshot; seed never on runtime) and the offline-prepared recovery fence with its local record. | anchor_pubkey, fingerprint, offline seed/backup; `summrise-hostless-recovery-proposal` v1 (prev_fence + unsigned fence), canonical-head proof, signed fence, acceptances, `RecoveryRecord`, `retained_revocations` | Only anchor-signed recovery sets/rotates anchor; carries no ops or admin signatures, bumps epoch, carries no live tokens at the new epoch but only unexpired prior revocations (`retained_revocations`), and re-folds an applied admin branch; newly added/re-admitted devices sign member acceptance, a newly added non-member admin also signs admin acceptance, and promoting an existing member needs none (R9). Ceremony (P1-3, in integration): `anchor-head [--proof-out]` (bare non-genesis head is not a chain proof) → `anchor-prepare` → `anchor-sign` → `anchor-verify [--import-out/--blob-out]` → page import (raw fence JSON or `{fence,genesis,fences}` wrapper / base64url blob) or `anchor-blob`; stale/losing `prev_fence` rejected; rotation signed by outgoing anchor; losing anchor removes break-glass, compromise is root. | `migration/anchor.rs`, `fence/model.rs`, `hostless/store.rs`, `http/group_hostless.rs`, `console-page/web/src/localApi.ts`; runbook §6 |
| **Ledger / Store** | Pure state core over signed records (`resolve` canonical chain, `live` folds ops), plus node-local persistence at `<data>/group-hostless/v1/`. | `ledger.json` (fences/ops, ≤8 MiB), `node.json` (hints, local invite codes, proposal notes/declines, deferred cleanup, invite-reissue, last recovery), `presence.json` (own observations) | Owner-only, atomic, size-bounded, fail-closed; `ledger.json` is authority and re-folded on load; `node.json`/`presence.json` are never authority; caps 512 fences, 1024 ops, 256 ops/fence, 8 copies/fence. | `group/fence/{chain,reduce,store}.rs`, `group/hostless/store.rs` |
| **Migration bundle / genesis / rollback plan** | Signed read-only export from the 2.2.0 host, the generation-0 fence built from it, and the executable rollback report. | bundle: source (group, host id, workspace, epoch), allowlist, members, admins, anchor, policy, epoch E, tokens, excluded/pre-cutover tokens, materialized scopes, audit digest, signature, bundle_hash. genesis: group id (from nonce), nonce, epoch E, admins, members allowlist, anchor, migrated tokens, `GenesisBundleBinding`, signatures. rollback (snake_case): `rollback_class` (`clean`/`lossy`), `rollback_option` (`clean_restore`/`b`), `revoke_on_restored_host`, `revoked_during_hostless`, `hostless_minted_lost`, `device_kind_replacement_required`, `re_enroll_members`, `leave_host_mode_required`, `option_a` | Bundle verified with pinned host pubkey; hash-only tokens, no bearers/invite codes; genesis binds bundle hash + rollback metadata digest, is signed by all admins and imports idempotently; old host authorizes export only; `clean` before any hostless admin write, `lossy` (option b) after writes, option (a) unavailable; forbidden shortcuts rejected. | `group/migration/{bundle,genesis,rollback}.rs`, `fence/model.rs`; runbook §3–5 |
| **Audit row / Record / Activity** | Local `events.jsonl` row plus journal, and group-scope fan-out rows. | group row: scope, role (caller/target), kind, ts, trace, group, caller/target, door, credential kind/id, token, holder, method, tool, session, txn, epoch, duration, status, outcome, refusal, sentence, reached | Local rows audit at device (`scope: local`); group rows audit caller and target (`scope: group`), join by trace; no payloads; 8 MiB cap; local-only rows never leave; Activity is a Fleet view of group rows from reachable members, advisory. | `mcp/audit.rs`, `group/direct_mcp/audit.rs`, `http/events_local.rs`, `http/journal_read.rs` |
| **Client (AI client)** | MCP client (DeepSeek Harness, Claude Desktop, etc.). | `initialize.clientInfo.name/version`; token; caller; recent task/state | Bound to connection/token; audit/events carry `client_name`/`client_version`; fallback token name or "local AI"; `clientInfo` is attribution, not identity proof. | contract §3.2; current audit has token/caller attribution |
| **Epoch** | Monotonic `token_epoch` in the canonical snapshot. | epoch integer | Bumped by admin removal/demotion/leave, policy change, recovery or explicit `epoch.bump`; stales old tokens/grants; target enforces highest merged epoch; proof advances a lagging target; `stale_epoch` carries direction. | `fence/model.rs`, `direct_mcp/exec.rs`, `admission.rs` |
| **Capability / Tool** | Named tool group (built-in Rust or plugin namespace); a Tool is called by a Call. | capability name, tool name, schema, transaction requirement, destructive class | Built-ins from the registry; plugins add `<namespace>.<tool>`; installing runs code with machine privileges; token scope/policy apply per tool. | `device/core/src/registry.rs`, `device/device/src/capabilities`, `device/plugin-host` |
| **Legacy host (`GroupHost`)** | The 2.2.0 host role and control store; rollback/history only, never hostless authority. | role `hub`, `control/` (`group.json`, `workspace.json`, `devices.json`, `tokens.json`, `subkey.seed`), `secrets/`, `role.json`, `group-client.json`; mounts only health, `/mcp`, `/mcp/all`, `/mcp/:device`, pre-assertion `POST /devices` | Stopped at the flag-day barrier; files moved to offline backup; hostless ignores them; hostless namespace is unreadable by 2.2.0; no page/login on the host role. | `http/group.rs` legacy paths, `group/host.rs`, `group/store.rs`, `migration/legacy.rs` |

## 4. High-Level Design

Diagram-first; legend as in the header. Rules live in the architecture record.

### 4.1 Component and topology

```mermaid
flowchart TB
  subgraph DESK["Operator desktop: Electron shell, titlebar, tray [L]"]
    PAGE["Local page: Machine 6 tabs, Fleet when joined [L]<br/>hostless UI [C] · final AI-ops UI [F]"]
  end
  subgraph DEV["summrise-device, loopback only [L/C]"]
    HTTP["Local HTTP: page, /api/panel*, /api/terminal*, /api/runs, /journal/read, /events [L]"]
    DOOR["MCP doors: POST /mcp install token · POST /api/local/mcp page bridge [L]"]
    NODE["Hostless group node [C]: fence ledger, sync, join, proposals, direct MCP, audit"]
    CAP["Capabilities, plugins, audit: events.jsonl + journal [L] · group audit [C]"]
    MESH["Mesh: pinned QUIC/TLS, broker/relay untrusted [L/C]"]
    HTTP --> DOOR
    HTTP --> NODE
    DOOR --> CAP
    NODE --> CAP
    NODE --> MESH
  end
  AI["AI client [L/C]"] -->|"POST /mcp install token [L]"| DOOR
  AI -->|"POST /mcp/all fleet token [C]"| NODE
  PAGE -->|"/api/group/mcp page grant [C]"| NODE
  PAGE -.->|"final: approvals + observation [F]"| HTTP
  MESH <-->|"direct RPC + mcp.call, one hop [C]"| PEERS["Other members, same runtime [C]"]
  OFF["Offline tooling: anchor seed/backup, bundle, genesis, recovery, rollback plan [C]"] -->|"import genesis / recovery"| NODE
  LEG["2.2.0 legacy host + control store: rollback only, retired at flag day [L]"] -.->|"never hostless authority"| NODE
```

The **page [L]** talks to local HTTP and the group proxy; **local doors [L]** serve page-scope and
install-token calls; the **hostless node [C]** runs per member with target-side verification and
its ledger as sole authority; **direct MCP [C]** keeps fleet tokens on `/mcp/all` and page grants on
`/api/group/mcp`; **offline tooling [C]** holds the anchor seed; **legacy host [L]** is stopped
before hostless writes and never consulted as authority.

### 4.2 Direct one-hop calls (fleet token, page grant, local install token)

```mermaid
sequenceDiagram
  participant AI as AI client
  participant PG as Local page
  participant G as Caller node
  participant T as Target node
  participant A as Audit
  AI->>G: POST /mcp with install token, no group hop
  G-->>AI: local result or JSON-RPC error
  alt Fleet token on /mcp/all
    AI->>G: POST /mcp/all with fleet token and target
    G->>G: resolve member, cached candidates first, mint trace
    G->>T: mcp.call target, trace, request, caller, epoch, fleet token
  else Page grant on /api/group/mcp
    PG->>G: POST /api/group/mcp with device_id, request, holder header
    G->>G: loopback + same-origin, sign grant for stable holder id
    G->>T: mcp.call target, trace, request, caller, epoch, page grant
  end
  T->>T: admit member, epoch/proof, token or grant, scope, holder
  T->>A: target row, scope group, trace, true status
  T-->>G: result, structured refusal/timeout, or closed refusal code
  G->>A: caller row, scope group, trace, sent_unacked if no answer
  G-->>AI: HTTP 200 MCP-readable answer, or 401/413/429/503/504
  Note over G,T: Target never forwards. Unknown/removed/non-member target returns unknown_device.
```

Failure points: admission (401 `stale_epoch`, 403 scope/non-member, 404 `unknown_device`, 413, 429),
deadlines (504 structured), transport (503 `target_unreachable` + `Retry-After`, caller row
`sent_unacked`); credentials never mix and no second device sees the call.

### 4.3 Create, join, invite, membership and fence fold

```mermaid
flowchart TD
  C0["Offline anchor pair, paste public key, genesis g0: creator = first admin, epoch 1"] --> C1["Admin invite: single-use member-only code hash, TTL, hints, shown once"]
  C1 --> J1["Joiner join.fetch/submit: pin peer ids, verify genesis, chain, invite"]
  J1 --> J2{"Valid?"}
  J2 -- "no" --> JX["Named refusal, no state change. Hints are never truth"]
  J2 -- "yes" --> J3["Joiner signs member.add with witness, peers verify and merge. Lowest record_id wins race"]
  J3 --> OPS["Ops on head: token.mint/revoke, invite/revoke, member.remove, leave, rename"]
  OPS --> F1["Admin fence g+1: target acceptance, q(A) signatures, mesh or offline blob"]
  F1 --> F2{"Quorum, acceptance, snapshot valid?"}
  F2 -- "no" --> F1
  F2 -- "yes" --> F3["Apply fence: new Snapshot, epoch rule, invites cleared, old-fence ops reissued"]
  F3 --> CF{"Same-generation conflicting fences?"}
  CF -- "same eligible set" --> TIE["Lowest record_id wins"]
  CF -- "different eligible sets" --> DEAD["Deadlock at previous fence, admin changes paused, recovery needed"]
  CF -- "none" --> COMP["compact fence q(A): prune expired, keep unexpired tombstones"]
  DEAD --> REC["Anchor recovery fence g+1 wins, re-fold drops losing branch and its ops/invites"]
  TIE --> DONE["Head advances, Fleet syncs, presence is local observation"]
  COMP --> DONE
  REC --> DONE
```

### 4.4 Task and Call lifecycle (final direction — in progress on `final-ui-mcp`; not verified)

```mermaid
stateDiagram-v2
  [*] --> running: task.begin title, optional plan
  running --> running: task.update, Calls bind _meta.summrise.task
  running --> paused: operator pause
  paused --> running: operator resume, AI cannot resume
  running --> handed_over: takeover - pause, wait or cancel in-flight, atomic handover
  handed_over --> running: operator hands back
  running --> completed: task.end completed
  running --> aborted: task.end aborted
  handed_over --> completed: operator ends task
  handed_over --> aborted: operator aborts task
  running --> expired: task expiry
  paused --> expired: expiry
```

```mermaid
stateDiagram-v2
  [*] --> dispatched: tools/call admitted
  dispatched --> waiting_approval: Ask or policy match, no side effect
  dispatched --> executing: Allow
  waiting_approval --> executing: operator allow_once, same arguments
  waiting_approval --> denied: operator deny
  waiting_approval --> expired: deadline or 60 s
  waiting_approval --> cancelled: disconnect or operator cancel
  waiting_approval --> unavailable: target page absent or unreachable
  executing --> completed: result or tool isError
  executing --> failed: structured timeout or cancel
```

Pause blocks new Calls (`operator_paused`/`task_paused`); page Calls continue; in-flight Calls finish
by default unless the operator cancels; takeover waits/cancels in-flight Calls on selected Sessions.
`txn.begin/commit/abort` remain compat aliases for task begin/end with no plan and never undo effects.

### 4.5 Migration, genesis, recovery and rollback

```mermaid
flowchart TD
  subgraph PREP["Pre-cutover, 2.2.0 canary live"]
    A1["Promote 2nd and 3rd admins, offline anchor-keygen, fingerprint, back up seed, back up 2.2.0 control/, secrets/, role.json, audit.db"] --> A3["export-bundle, verify-bundle with pinned host key"]
    A3 --> A4["prepare genesis, admins sign, build + verify<br/>binds bundle hash + rollback metadata digest, epoch = E"]
  end
  subgraph FLAG["Flag day, one-way, operator-run"]
    B1["Stop old host, verify /mcp/all + group RPC silent, import genesis with --retire-legacy per member<br/>refuse legacy_authority_present, idempotent"] --> B3["Prove direct page + fleet calls with host stopped, M1-M8, rollback-plan + check, record decision"]
    B3 --> B5["Retire canary workarounds, record topology, fresh invites, sign-off, v2.2.0 untouched"]
  end
  subgraph ROLL["Rollback"]
    R0{"Any hostless admin write?"}
    R0 -- "none: clean" --> R1["Stop hostless, restore 2.2.0 backup + binaries, restart, re-enroll"]
    R0 -- "yes: lossy option b" --> R2["Restore 2.2.0, revoke named pre-cutover tokens, re-enroll all, all leave host mode"]
  end
  subgraph REC["Recovery / anchor rotation"]
    C1["anchor-head --proof-out from honest member or backup, anchor-prepare with prev_fence = head + optional new anchor<br/>offline anchor-sign, anchor-verify --import-out/--blob-out, collect acceptances"] --> C3["page import (raw fence, wrapper or base64url blob) or anchor-blob, applies and re-folds losing branch"]
  end
  A4 --> B1
  B3 -. "decision" .-> R0
  DEAD["Admin conflict deadlock, lost admin or anchor recovery"] -.-> C1
```

### 4.6 Storage layout, trust boundaries and the retired host boundary

| Location | Contents | Authority and durability |
|---|---|---|
| `<data>/group-hostless/v1/ledger.json` [C] | Signed fences/ops; canonical state recomputed by `Ledger` on load | **Only authority**; owner-only atomic write (`sync_all`, rename, dir fsync), ≤8 MiB, fail-closed |
| `<data>/group-hostless/v1/node.json`, `presence.json` [C] | Local hints, invite codes, proposal notes/declines, deferred cleanup, invite-reissue, last recovery; own peer observations | Non-replicated, non-authoritative; loss never changes the signed chain |
| `<data>/events.jsonl` + journal [L]; group audit store [C] | Local Record rows and page feed; `scope: group` caller/target rows joined by trace | Local only; payload-free; group audit ≤8 MiB; Activity reads reachable peers only |
| `<data>/token`, `<data>/identity.key` [L] | Install token file; Ed25519 device identity | Owner-only; never replicated; install token is a local AI credential |
| `<data>/control/`, `secrets/`, `role.json`, `group.json`, `group-client.json` [L] | 2.2.0 host store, epoch subkey custody, host client config | Moved to offline backup at flag day; **never hostless authority**; 2.2.0 cannot open hostless state |
| Offline medium [C] | `anchor.seed`, `anchor.pub`, bundle, genesis, recovery blobs, rollback plan | Seed only offline plus backup; bundle carries token hashes only, no bearers/invite codes |

Trust boundaries: (1) local OS account / loopback + same-origin page — no login or cookie; (2) AI
credentials at `/mcp` and `/mcp/all`, page grant at `/api/group/mcp`, page bridge at `/api/local/mcp`
— never interchangeable; (3) target-side group admission — every target verifies membership and
credential; broker/relay and caller gateway are untrusted transport; (4) offline anchor — sole
recovery root, old host/subkey never authority; (5) operator-only approval/pause/takeover/handover
[F] on the target local page; (6) plugin install runs code with machine privileges.

**Retired legacy host boundary.** The 2.2.0 `GroupHost` (`role: hub`, `EntryMode::GroupHost`) mounts
only `/health`, `/mcp`, `/mcp/all`, `/mcp/:device` and pre-assertion `POST /devices`; no page, auth,
session or control mount. Its control store and epoch subkey are retained for rollback only;
hostless targets refuse old grants, routes, control facts, subkey/old token frames and old group
RPC; `device` tokens and `/mcp/:device` are retired for hostless; `host_peer_id` auto-learn stays
removed. At flag day the old host is stopped before hostless writes, its files move to the offline
backup, and hostless never reads them.

## 5. API Design

Code and docs are authoritative; `[F]` marks final-direction surfaces whose task core is committed
on `final-ui-mcp` (`e71df8a3`) and whose remaining parts are in progress (not merged/released/verified). The contract is versioned by capability and error code, not by a v1/v2 split.

### 5.1 MCP tool surface

| Area | Surface | Status | Contract |
|---|---|---|---|
| Task API | `task.begin {title, plan?, device?}`; `task.update {task_id, plan?, title?}`; `task.end {task_id, outcome, reason?}`; `task.status {task_id}` | **[F]** | New client's only task entry. `device` only on `/mcp/all`; task created on target; receipt carries calls/failures/refusals/approvals/sessions/duration. |
| Call binding | `_meta.summrise = {"task":"<task_id>","plan_step":<0..n>}` | **[F]** | Bound to the Task's working transaction; mismatch `task_session_mismatch`; missing `task_required`; unknown/ended/foreign `task_unknown`/`task_ended`/`task_not_owned`. |
| Compat transaction | `txn.begin {session?, purpose, goal?}`; `txn.commit`; `txn.abort` | **[C]** current; **[F]** alias | Maps to `task.begin {title: purpose}` / completed / aborted; legacy `txn_*` codes stay for old tools; declarations do not revert side effects; page/new clients do not show `txn`. |
| Capability tools | Registry groups (files, memory, terminal, browser, monitor, runs, system, host, screen, forward, state, journal, plugins, txn) and plugin `<namespace>.<tool>` | **[L]** | Standard `tools/list` and `tools/call`; token scope, destructive policy, holder and audit apply; install token local, fleet token group. |
| Readable browser actions | `browser.click {selector, button?}`; `browser.type {selector, text, submit?}` | **[F]** | First-class actions analysable by approval policy; `browser.eval` stays for advanced cases. Windows: Browser = page Session, Terminal = PTY, Runs = run Sessions; Files/Screen are not Sessions; card title from tool + args, never AI copy. |

### 5.2 MCP error and refusal shape

| Failure class | Shape | Status |
|---|---|---|
| Target-answered failure | HTTP 200 JSON-RPC error or `isError` tool result with `data`/`structuredContent`: `code`, `trace`, `cause`, `target`, `tool`, `may_have_run`, `retryable`, `next_action`, optional `retry_after_ms`; audit keeps true status | **[C]** (M1, `/mcp/all`); **[F]** unified across backend failures |
| Local `/mcp` errors | JSON-RPC errors (`-32602` arguments, `-32001` denied, `-32002` approval/`approval_required` compat, internal) and `isError` tool results | **[C]** |
| Transport / deadline at HTTP boundary | 401 + `WWW-Authenticate` for missing/stale/unknown bearer (`stale_epoch`); 403 for non-fleet credential, non-member caller or scope; 404 `unknown_device` (anti-oracle); 413 `payload_too_large` before dial/mutation; 429 `rate_limited` + `Retry-After`; 503 `target_unreachable`/`not_joined`/`not_member` + `Retry-After`; 504 `timeout` with structured payload and trace | **[C]** |
| Session / operator-state refusals | Target JSON-RPC error body: `session_not_owned`, `txn_required`, `session_required`, `txn_ended`; `approval_denied`, `approval_expired`, `approval_cancelled`, `approval_unavailable`, `operator_paused`/`task_paused`, `task_ended` [F]; `approval_required` only as old-client compat; page stops, backs off and shows a named state | **[C]/[F]** |

`may_have_run` is true only for a sent `tools/call` that may have executed (transport failure, timeout, internal/bad-gateway); `/mcp/all` keeps HTTP 200 for MCP-readable failures so clients such as DSH do not hide the body, while only local token-auth failures stay 401; audit keeps the real transport status (`502`/`413`/etc.).

### 5.3 HTTP endpoints

| Surface | Endpoint | Status | Purpose / credential |
|---|---|---|---|
| Local page, panel, sessions | `GET /`, `/session`, `/health`, `/api/health`, `/api/state`, `/events` (SSE), `/journal/read`; `/api/panel*`, `/api/runs/:id`, `/api/terminal*` | **[L]** | Loopback page, local facts and Machine-tab reads/Session operations; no operator token/cookie; O8 headers **[C]**; `/events` self-only. |
| Local MCP doors | `POST /mcp`; `POST /api/local/mcp` | **[L]** | `/mcp`: `Authorization: Bearer <install token>`, local AI client, this machine only, 401 before body read. `/api/local/mcp`: one raw JSON-RPC 2.0 request, loopback + same-origin, no token, device-scope tools for Machine tabs. |
| Group AI door | `POST /mcp/all` | **[C]** | Fleet token only; direct target named by `device` (single-device default when unambiguous); page grant/install/legacy grant refused. |
| Group page door | `POST /api/group/mcp` | **[C]** | `{device_id, request}`; no bearer or authority field (`unsupported_authority`, `device_in_wrapper`); caller device signs page grant; one direct hop. |
| Hostless group surface | `GET /api/group/{status,fleet,audit,tokens,epoch,invites,proposals,recovery}`; `POST /api/group/{create,join,enroll,invite,promote,accept,pair,pair/redeem,rename,leave,policy,compact,epoch/bump,sync}`; `DELETE /api/group/tokens/:id`; `POST /api/group/invites/:id/revoke`, `/machines/:id/remove`; proposals `{import,export,:id/sign,:id/withdraw,:id/decline}`; recovery `{export,import,accept}` | **[C]** | Page's local group surface over local canonical state + direct peer calls; hostless mode when hostless state exists or no legacy host; legacy host delegates for old canaries. `enroll` maps to invite, `pair` to promote, `pair/redeem` to pairing-code accept in hostless mode. |
| Final approval / observation | `GET /api/local/approvals`; `POST /api/local/approvals/:id/decision` (`allow_once` or `deny`); `GET /api/local/observe` (SSE); `GET /api/group/observe` | **[F]** | Local same-origin operator approval; read-only observation streams. Pause/takeover/handover page actions have no fixed HTTP path in the contract yet; the final implementation must pin them. |
| Legacy host | `/mcp/:device`, pre-assertion `POST /devices` on the 2.2.0 host listener | **[L]**, retired for hostless | Rollback/history only; hostless targets refuse these shapes and `device` tokens. |

### 5.4 Group mesh protocol, frames and offline tooling

Hostless RPC rides the pinned mesh in its own envelope `{"hostless":{"op":"...","params":{...},"id":<u64>}}` with `{ok:true, result}` or `{ok:false, error:{code,message}}`, disjoint from the legacy `{"group":...}` namespace.

| Surface | Shapes and rules | Status |
|---|---|---|
| Membership/transport ops | `ping`, `sync`, `push`, `join.fetch`, `join.submit`, `join.witness`, `propose`, `withdraw`, `decline`; pre-membership ops take the invite code/id only and expose no tokens, audit, MCP or general state; `invite_not_synced` asks retry/backoff or another hint | **[C]** |
| Direct MCP frame | `mcp.call` params: `group_id`, `target`, `trace`, `request` (raw JSON-RPC), `caller_device_id`, `epoch`, `door` (`page`/`fleet`), exactly one credential (`page_grant` or `fleet_token`), optional `deadline_ms` and `epoch_proof` (≤64 canonical fence records); target never forwards | **[C]** |
| Audit fanout | `audit.read` from a member for `scope: group` rows only; bounded per peer; response carries rows and `observed_ms`; partial/unreachable peers named | **[C]** |
| Invite link / epoch proof | Invite: group ID (64 hex), invite ID, one-time code, unsigned bootstrap hints (2–3 peer IDs with direct addresses or broker URL/pin); hints never truth; peer ID pinned. Epoch proof: caller attaches canonical fence copies proving a newer epoch; target verifies and merges before admission; bare higher epoch refused; effective proof merges ≤30/min per peer, with no-op proofs (proof head already at or behind the target) not counted and not merged (R-7 fix under way; candidate behavior); `stale_epoch` names the machine behind (`caller_behind`/`target_behind`/`token_stale`); `token_not_synced` differs from `invalid_token` | **[C]** |
| Recovery blob | `summrise-hostless-recovery-proposal` v1: `prev_fence` + unsigned recovery fence (or bare fence plus `--prev-fence` canonical head); the page also accepts raw signed fence JSON or a `{fence,genesis,fences}` wrapper encoded as base64url (`anchor-blob`); no raw invite codes, secrets or bearer tokens; offline signed; acceptance as in FR-G6 | **[C]** (P1-3 in integration) |
| Migration CLI | `summrise-device hostless-genesis <cmd>`: `export-bundle`, `verify-bundle`, `prepare`, `sign`, `build`, `verify`, `import`, `rollback-plan`, `rollback-check`, `inspect`, `anchor-keygen`, `anchor-inspect`, `anchor-head [--proof-out]`, `anchor-prepare`, `anchor-sign`, `anchor-verify [--import-out/--blob-out]`, `anchor-blob` (P1-3 candidate, in integration); wrappers `scripts/deploy/hostless-genesis.sh`, `scripts/deploy/hostless-dry-run.sh`. Output: one JSON report on success, named refusal `code: detail` on failure, exit 0/1/2; `import --retire-legacy`; `legacy_authority_present`; `hostless_state_exists`; dry-run drives real processes and parses reports | **[C]** |

### 5.5 Authentication, authorization, holders and approval policy

| Door | Credential | Authorization | Holder |
|---|---|---|---|
| Local doors (`POST /mcp`, `POST /api/local/mcp`) | `/mcp`: install token from `<data>/token`; bridge: none (loopback + same-origin) | Local device tools only; bridge is page-scope and never an AI token or group door; install is owner credential, no group | `install` (legacy local rules) or page local; audit `scope: local` |
| `POST /mcp/all` group AI | Fleet token `srm_…` only; explicit non-empty machine list, tools, `allow_destructive`, expiry, epoch | Target verifies caller membership + token hash/revocation/expiry/epoch/scope/tool/destructive | `token:<token_id>:<caller>`; moving bearer loses Sessions |
| `POST /api/group/mcp` page | No bearer from page; caller device signs page grant | Caller membership; grant bound to caller/target/group/epoch/nonce/expiry/scope; destructive policy; page-holder header | `page:<caller>:<page_holder>`; stable across grant renewal |
| Final approval / pause / takeover | Operator at target local loopback page | Approval policy + token scope; operator-only; Deny cannot be bypassed | AI task holder or page holder after handover [F] |
| Group mesh sync/join/propose | Peer identity + signed records; pre-membership invite code | Membership/roles from canonical state; pre-membership ops limited and rate-limited | Peer/device; no authority from broker |

Approval policy defaults **[F]**: ask for `terminal.write`, `runs.exec`, `files.write`, `files.mkdir`, `host.restart`; allow browser `open/navigate/eval/click/type`; never ask for reads; operator can adjust per machine/client in Access with audited changes, AI cannot. Current candidate **[C]** uses token scope (`allow_destructive`) plus the `approval_required` compat refusal (`-32002`), with no pending queue.

### 5.6 Versioning and compatibility

- `txn.begin/commit/abort` remain accepted aliases; `txn_*` error codes remain for old tools; new clients use `task.*`; `txn` is not user-facing.
- `approval_required` is kept only as the old-client/test compat name; final clients see `approval_denied`, `approval_expired`, `approval_cancelled`, `approval_unavailable`.
- Hostless targets refuse legacy authority; 2.2.0 cannot open or authorize hostless state; hostless ignores old control/group files and uses its own `hostless` namespace; `device` tokens and `/mcp/:device` are excluded from migration and retired for hostless. `v2.2.0` tag/mirror/pointer/canary are untouched; migration is a separate operator-run flag day; final MCP-UX delivery is all-at-once (no partial v1), with `txn.*` retained for already-connected clients.

## 6. Deep Dives

Invariants, edge cases, tradeoffs and residuals for the hardest areas; rules live in the approved
architecture and code.

### 6.1 State core, fences and recovery

- **Pure reduction.** Canonical state is a deterministic function of signed records: `Ledger::resolve` selects the canonical fence chain, `Ledger::live` folds valid ops over the head; conflict handling recomputes from the common head, so a bad apply order cannot leave partial state.
- **Fence shape.** Every fence carries a complete post-state snapshot (no live invites), `prev_fence` = canonical head, `generation = prev + 1`, at most one admin removed/demoted (`|T| ≤ 1`), admins non-empty ⊆ members, monotonic epoch, and only anchor recovery may change/rotate the anchor key. A recovery fence carries no ops or admin signatures, carries no live tokens at the new epoch but only unexpired prior revocations (`retained_revocations`), and re-folds an applied admin branch; this is what stops a removed admin's causal past from replay.
- **Quorum and consent.** `q(A) = floor(|A|/2)+1` is computed from the previous fence's admin set; only signatures from the eligible set count. For `admin_remove` the eligible set is the other admins `A \ {target}` and the threshold stays `q(A)` (A2 cannot remove either admin, A3 needs both others, A4 needs all three others); for `admin_leave` all admins are eligible, the leaver must sign, and at least one admin must remain (a sole admin cannot leave); for `admin_add`, policy, epoch and compact all admins are eligible at `q(A)`, and added admins must be current members after folding the fence's ops and sign admin acceptance. A1 can do normal ops and add admins but cannot leave or remove itself.
- **Conflicts and re-fold (P5).** Same-generation fences with the same eligible signer set resolve by lowest `record_id` (same authority, no privilege gain). Different eligible sets (remove X vs Y, removal vs none, leave vs non-consensual removal) have no canonical winner: the chain stays at the previous fence and admin changes pause until an anchor recovery fence. An anchor fence at the same generation wins and re-folds; a recovery naming an already-applied fence re-folds rather than rejecting (P5); a fresh device importing a recovery naming it holds only a pending proof, rebuilds the chain, signs its acceptance, then imports.
- **Join-aware promotion (R8 deviation).** A non-recovery admin fence may promote a device that becomes a member through a valid invite and joiner-signed `member_add` in the same fence: the member add is consent, while `admin_acceptance` stays mandatory. Anchor recovery is the only path that can add a non-member admin. Under recovery, R9 applies: newly added/re-admitted devices sign member acceptance, a newly added non-member admin also signs admin acceptance, and promoting an existing member needs no admin acceptance. The deviation is recorded in the slice-1 fixes record.
- **Revocation monotonicity (R5/B2).** A revoke must cite its creation record as causal parent; the reducer waits for the mint so concurrent mint+revoke both apply and the tombstone wins; an already-applied revoke does not veto its own target; unexpired or never-expiring tombstones survive compaction and epoch bumps, and re-mint of the same id/hash is refused; expired tombstones are pruned by a compact fence. An epoch bump drops active tokens but keeps unexpired/never-expiring tombstones.
- **Pending, ancestors and junk (P1).** Missing-parent records stay pending and are never applied; invalid ancestors never become valid later. Unsigned junk and missing-parent `member_add` from non-members are refused before storage so receive caps (512 fences, 1024 ops) cannot be filled by junk. Caps: 16 members, 16 invites, 64 tokens, snapshot ≤1 MiB, 256 ops/fence, 8 copies/fence; cap overflow returns a named refusal.
- **Tradeoff and residual.** Safety costs availability: fences drop concurrent ops (reissue); conflict deadlock needs the offline anchor; 1–2 admin groups need the anchor to remove an admin; anchor compromise is root. No Byzantine consensus or global order on MCP calls. Open: state-core re-review and final-candidate sign-off, live pilot, 16-member load evidence; `refuse_legacy_target_frame` remains a pure classifier with no production caller.

### 6.2 Hostless membership and transport

- **Create and join.** Genesis needs an offline anchor public key; the seed never reaches a runtime data directory. Join is the only pre-membership path: `join.fetch`/`join.submit`/`join.witness` exchange genesis/fence/invite data, never tokens, audit, MCP or general state; limits are 10/min per peer and 20/min per invite, 10 s budget, 600 KiB payload, ≤256 records. The joiner verifies the chain and invite, signs `member.add` with a witness, and peers verify invite signature/hash, epoch, TTL, unused status and causal position before merging. Hints (≤8 peers, ≤8 addresses each) are unsigned; a member that has not merged the invite returns `invite_not_synced` and the joiner tries another hint or backs off.
- **Invite races.** Same-invite `member.add` race: lowest `record_id` wins, losers are ignored and do not consume the invite; the loser retries with a fresh invite. Every fence clears outstanding invites (reissue after admin changes), and a pre-removal invite cannot re-admit a removed device; re-join needs a fresh invite causally after its latest removal/leave.
- **Transport and candidates.** Hostless RPC uses its own `hostless` namespace on the pinned mesh, leaving 2.2.0's `group` namespace untouched. Broker/relay/STUN are untrusted rendezvous/NAT fallback; direct addresses are configured when no broker exists. Candidate cache keeps fresh entries 15 s and stale entries 120 s; direct phase bound 3.5 s, lookup bound 8 s (minimum 400 ms); cached/seeded candidates first; slow or unavailable lookup returns a named error with `Retry-After` rather than the old 3 s broker cliff or a hang.
- **Sync, presence, quotas.** Sync every 20 s (8 s budget, 600 KiB, ≤256 records); push/propose 8 s; join 10 s. Presence probes every 15 s with a 2 s ping and a 45 s online window; stale at 60 s; never 1 Hz. Inbound pending is bounded (32 proposals, 64 ops, 512 KiB); over-cap records are refused or ignored and never affect valid state. P1 receive caps apply before records reach the ledger.
- **Removal and partition races.** Non-admin removal is one admin op plus scoped token tombstones (no global epoch bump); admin removal/leave is a fence plus epoch bump; a removed gateway cannot forward even an unrevoked fleet token because every target re-checks caller membership. A partitioned member keeps cached membership and may still be reachable until it merges the removal; peers enforce on their side. Promotion/co-sign targeting an offline member waits in pending state; concurrent admin/token/invite ops may be dropped by a fence and reissued.
- **Tradeoff and residual.** No global order across MCP calls, no automatic failover, advisory presence/Activity, 16-member all-to-all, admin quorum offline blocks admin changes. Open: real 3-member pilot, N=16 load measurement, Windows lifecycle, canary topology retirement, operator TLS pinning for broker hints.

### 6.3 Direct one-hop MCP, authorization and holders

- **Credential matrix.** `/mcp` takes the install token only; `/mcp/all` a fleet token only; `/api/group/mcp` no bearer (loopback + same-origin) and uses a page grant minted by the caller device; `/api/local/mcp` is the page bridge with no token. Page grant on `/mcp/all`, fleet/install token on the page door, and legacy grants are refused. The page proxy refuses `Authorization` and `grant`/`token`/`principal` fields (`unsupported_authority`) and a second target selector in `params.arguments.device` (`device_in_wrapper`).
- **Target admission order (fail closed).** Frame/target/group; caller membership; door matches credential; epoch/proof; token hash against the canonical snapshot, tombstone/expiry/epoch, explicit device scope, tool coverage, destructive policy; or page-grant signature by the mesh caller, group/target/epoch, nonce replay cache, expiry with skew, exact tool or `tools_list` scope, destructive policy; then holder construction. Unknown/removed/non-member targets collapse to `unknown_device` (anti-oracle); a foreign or forged token gets the same not-synced answer as an unsynced mint (no token oracle).
- **Epoch proofs (R5) and R12.** A caller ahead of the target may attach up to 64 canonical fence records; the target verifies and merges them before admission and never accepts a bare higher epoch number. Caller ahead without proof gets `stale_epoch` cause `target_behind` (sync the target); caller behind gets `caller_behind`; an older-epoch token gets `token_stale` (re-mint). R12 separates same-epoch absence (no record or tombstone → retryable `token_not_synced`, sync the target, do not loop on re-mint) from a tombstone or expired record (`invalid_token`, re-mint). Effective proof merges are limited to 30/min per peer: no-op proofs whose head is already at or behind the target are not counted and do not merge (R-7 fix under way; candidate behavior); calls to 240/min.
- **Holder and O9.** The page sends `x-summrise-page-holder`; the caller derives a stable page-holder id for the page tab/device/target and keeps it across 5-minute grant renewals (new `jti`/expiry, same holder), so create → renew → read/txn survives. Token holders are `token_id + caller`; moving the bearer changes the holder and loses its Sessions. A foreign read is `session_not_owned`, not `txn_required`; the page stops, backs off with jitter and does not poll foreign Sessions; owner close/diagnostic reads need no extra transaction. Refusal rate limits, bounded caches and audit aggregation prevent the O9 1 Hz audit storm (5,234 denies / 36 MB observed on the canary).
- **Deadlines and readable failures.** Caller HTTP timeout > gateway deadline > target return point > tool budget (35/65/640 > 30/60/630 > 25/55/625 > 20/50/620 s); the target returns a structured result/timeout before the gateway limit, kills its process group on timeout, and defaults to cancel on caller disconnect for `runs.exec`. Over-budget calls fail structured; an async run id may return by 625 s. `/mcp/all` maps failures to HTTP-200 MCP answers with `code`/`trace`/`cause`/`target`/`tool`/`may_have_run`/`retryable`/`next_action` (and `retry_after_ms` when retryable); `may_have_run` is true only for a sent `tools/call` that timed out or never answered; audit keeps the true status and caller/target trace join.
- **No relay and tradeoffs.** The target never forwards; the caller resolves against its canonical member set and dials directly; candidates are cached; hub-stopped operation is M2/M5 evidence. Revocation is eventual on a partitioned target; bearer tokens are bearer credentials; explicit device lists keep scope deterministic; `last_used` is not replicated. Residuals: M1–M6 real DSH, real-browser and pilot evidence; client timeout floors (640 s or async); the legacy-target-frame classifier has no production caller; page backoff state coverage in `gate:local`.

### 6.4 Final Task / Session / Call model (implementation in progress on `final-ui-mcp`; not verified)

- **What is public.** Task is the workbench work unit; Session is the live object; Call is one `tools/call` and one action card; `txn` is internal/compat. Plan/Step are optional declarations (≤12 steps, ≤80 chars per title; Step = 1..n Calls), never facts. Client is the AI client; Holder is ownership; Authorization is the token/policy gate; Approval is the operator's per-Call decision; Observation is read-only; Pause/Takeover/Handover are operator actions.
- **Task lifecycle and invariants.** `task.begin` opens a task-scoped working transaction on the target; Calls bind by `_meta.summrise` or session inheritance; mismatches/unknown/ended/foreign tasks are named errors. `task.end` stops new Calls but retains terminal Sessions and Runs (browser pages close with the task); handed-over Sessions stay the operator's and the task cannot reclaim them. Audit rows keep `txn` and add `task_id`; page/new clients never display `txn`; `txn.*` maps to no-plan tasks. Titles/plan/steps are untrusted text: escaped, length-bounded, never used for authorization or routing; action-card text derives from tool and arguments.
- **Approval mechanics.** Authorization is evaluated first (`Allow`/`Deny`/`Ask`); Deny cannot be bypassed by approval. Ask or a policy match creates a pending approval on the target without executing; the Call waits at most `min(call deadline, 60 s)`; the approval binds tool, normalized argument digest, holder/task/session, call trace and expiry; `allow_once` executes once with identical arguments; deny, expiry, disconnect or an absent page is a structured refusal with no side effect. No reuse, no argument change, no always-allow/remember; only the target local loopback/same-origin page decides; pending queue/concurrency/wait are capped; every request/decision/result is recorded and pushed on `/events` (`approval.requested`). Group remote pages only read the pending/result state; target page absent/unreachable yields `approval_unavailable` or timeout.
- **Pause, takeover, handover.** Pause is task-level or all local AI; new Calls are refused `operator_paused`/`task_paused` with a retry hint; page Calls are unaffected; in-flight Calls finish by default (the operator may cancel separately); only the operator resumes. Takeover pauses the task, waits for or cancels in-flight Calls on selected Sessions (default all active), then atomically hands them to the page holder, writes a `handover` row (task, session, before/after holder, time), and sets the task `handed_over`; the operator continues in the same Terminal/Browser window and may hand back or end. Handover persists after page close/reload; AI cannot take back or self-restore. Only the target local page can pause or take over.
- **Observation.** Local SSE `/api/local/observe`; group `/api/group/observe` via a read-only mesh request after the target verifies caller membership and epoch. Frames are terminal screen text (≤2 fps), browser screenshot/JPEG (≤2 fps, size-capped) and Run output tail, carrying task, session, tool, call, client and state. No input/write/resize/close; holder unchanged (page tools still cannot read/write an AI Session); not a tool call (at most observation start/stop records); nothing persisted or replayed; page close, task end, session end or holder change ends it; frame dropping and concurrency caps provide backpressure. Files and Screen stay on `files.*`/`screen.capture`.
- **Disconnect/reconnect.** Client disconnect cancels pending approvals and, by default, running `runs.exec` (async runs stay retrievable by run id); terminal Sessions and Runs remain for the operator. A reconnect from the same caller with the same token has the same holder and retains ownership; moving the bearer to another caller loses its Sessions. The page holder survives grant renewal and page reload for handed-over Sessions; observation ends on page close.
- **Tradeoffs and residuals (large).** The final design direction is approved and implementation is in progress on branch `final-ui-mcp` (not merged, released or verified): the task core (`task.*`) is committed (`e71df8a3`); Task binding, lean profiles/image blocks, approvals, event-driven observation, pause/takeover/handover, `browser.click`/`browser.type` and the Option D Chinese AI-operations page are in progress; the hostless candidate still uses token scope plus the legacy `approval_required` compat path until the final implementation lands. The former PRODUCT.md contradictions ("no approval queue", "not an orchestrator", no Task model, old page) were resolved by the docs-lane rewrite of PRODUCT.md/CONNECT-MCP and are recorded in §8. The final page redesign, Access client/profile/policy UI, and security reviews for task-scoped transactions, approvals, observation/streams and handover are pending; delivery is all at once, with no v1 partial release and no release claim. **D9/D10/D11:** interruption is layered (immediate transport/cancel, explicit lifecycle, resume, last-resort 30-min idle expiry with optional `idle_timeout_ms`, capacity eviction) and all live channels are event/connection-driven with no polling or presence heartbeat (`observe.follow`, `ai_detached`, page presence from `/events` SSE); one Task language (`txn` never visible to AI or page; no old-client compat); lean AI surface (core ~30 tools, full adds management); page = Option D Chinese AI-operations workbench; see contract and acceptance D9-1/D10-1/D11-1.

### 6.5 Migration, recovery and rollback

- **Bundle and genesis binding.** The bundle is a read-only signed export: pinned old-host pubkey verifies it; allowlist selects members (stale rows excluded by allowlist, never by editing `devices.json`); tokens are hash-only with explicit scopes, `grant_epoch` = E, legacy `None` mapped only if E = 1, plugin tool names preserved, `device`-kind and expired tokens excluded; pre-cutover token IDs/hashes, excluded tokens, materialized legacy scopes and rollback metadata are recorded; audit digest included; no bearer or invite code. Genesis binds group id, nonce, fence id, bundle hash and rollback metadata digest; all admins sign; the old-host signature authorizes export only and is never a genesis signature. This prevents retained old-host authority or an unrelated host key from minting authority over the migrated group.
- **Flag-day barrier and store isolation.** Stop the old host and verify `/mcp/all`/group RPC are silent before any hostless write; no dual-running authority. Import on each member with `--retire-legacy` moves `control/`, `secrets/`, `role.json`, `group.json`, `group-client.json` into the offline backup; `legacy_authority_present` refuses pre-retirement import; import is idempotent and `hostless_state_exists` refuses a different genesis. Hostless state lives in `group-hostless/v1/`, which 2.2.0 cannot interpret; hostless ignores old host files and refuses old grants/routes/control facts/subkey frames. This prevents the old host from remaining an alternate root of authority.
- **Anchor ceremony (P1-3 candidate, in integration).** The seed exists only on the offline medium plus backup, fingerprinted and verified on both media, never in a runtime directory or the bundle; an anchor equal to a member is refused. Ceremony: `anchor-head [--proof-out]` on an honest synced member or the offline backup (a bare non-genesis head is not a chain proof) → `anchor-prepare` → `anchor-sign` → `anchor-verify [--import-out/--blob-out]` → page import of the raw signed fence JSON or `{fence,genesis,fences}` wrapper / base64url blob, or `anchor-blob`; a stale or losing `prev_fence` is rejected (`stale_prev_fence`/`fence_not_canonical`). Recovery proposal v1 carries `prev_fence` + unsigned fence; the recovery fence wins over same-generation admin fences, bumps the epoch, carries no ops or admin signatures, carries no live tokens at the new epoch but only the unexpired prior revocations (`retained_revocations`), and re-folds any applied admin branch. Newly added or re-admitted devices sign member acceptance; a newly added non-member admin also signs admin acceptance, while promoting an existing member needs no admin acceptance (R9). The outgoing anchor signs a rotation, and the old seed is retired only after the new backup and verified fence.
- **Rollback paths.** Before any hostless admin write the plan is `clean`/`clean_restore`: stop hostless, move its ledger aside, restore the 2.2.0 backup and binaries, restart, re-enroll. After hostless writes the plan is `lossy`/option (b): restore and reinstall 2.2.0, revoke every named pre-cutover token on the restored host (nothing revoked hostless may revive), re-enroll every member, require every member to leave 2.2.0 host mode, accept that hostless-minted tokens are lost, and depend on no E+1 custody (`option_a` is reported unavailable). The plan's snake_case fields are `rollback_class`, `rollback_option`, `revoke_on_restored_host`, `revoked_during_hostless`, `hostless_minted_lost`, `device_kind_replacement_required`, `re_enroll_members`, `leave_host_mode_required` and `option_a`. Forbidden: moving the `v2.2.0` tag/mirror/pointer, assuming auto-downgrade, reading hostless state as 2.2.0 authority, restoring the old host while hostless members still serve group traffic.
- **Topology retirement.** Only after direct reachability is proven with the host stopped: remove the oracle STUN/UDP forwarder, 84T local broker, hub `/home/ubuntu/hub_mesh_target.txt`, work reverse tunnel and hub `/mcp/all` relay; point work at a direct member `/mcp/all`; keep the work bridge as transport; record the post-cutover topology and removed workarounds (M5).
- **Residuals.** The migration has not run on the live canary or `Local`; only library tests and a synthetic CLI dry-run (`scripts/deploy/hostless-dry-run.sh`, exit 0 on 2026-12-18) are recorded. Pilot on a new test group, Windows reinstall/downgrade, operator decisions (window, admin set, anchor custody, rollback option, token re-mint, deployment/root actions) and M1–M8/S5 sign-offs remain. The dry run proves CLI dispatch/report/exit paths, not live cutover.

### 6.6 Security threat model and failure modes

| Threat / failure | Mitigation | Honest residual |
|---|---|---|
| Non-member or removed device calls MCP | Target verifies caller membership + credential; removed gateway cannot forward; membership checked per call | Eventual revocation on a partition until sync |
| Removed/compromised admin's stale branch | Canonical fence chain; ops reference current head; epoch bump; anchor recovery | Anchor needed to remove one of 1–2 admins; anchor compromise is root |
| Forged membership/token/role, replay | Domain-separated signatures, quorum + acceptance, content IDs, tombstones, nonces, grant caller/target binding, replay cache | No proof-of-work/Sybil resistance; admission is admin invite |
| Zero-admin / lockout | Non-empty admins ⊆ members; one removal per fence; removal quorum counts only non-target admins; leave must leave an admin; deadlock → anchor | Lost anchor and all admin keys means restore or new group |
| Invite race/replay | Single-use winner, fresh invite causally after removal, fences clear invites, rate limits | Stolen bearer invite race stays an operator risk (single-use, TTL) |
| Stolen bearer token | Hash-only registry, explicit device list, tools/expiry/epoch/destructive checks, caller member, tombstone revoke | Token is bearer; scope and expiry are the limits |
| Broker/relay attacker | Pinned peer identity + signed hello; hints untrusted; forged records fail signatures; relay sees ciphertext | Broker availability is an operator concern |
| O9 refusal storm / O10 timeout / O8 headers | Holder ownership, stop + jittered backoff, refusal rate-limit/cache/audit aggregation; deadline table + structured failures; CSP/anti-framing/no-store | M1–M8 and real-browser proof pending; `refuse_legacy_target_frame` has no production caller |
| Malicious/oversized data | Frame/body caps, 413 before mutation, state/pending caps, per-peer limits, unknown-kind handling | Caps fixed at 16/16/64/1 MiB; over-cap refusals need operator action |
| Privacy | Private mesh, hash-only tokens, no payloads, local rows stay local, no vendor origin | Audit metadata (token/tool names, trace) is visible to members in group Activity |
| Operator boundary | OS account, loopback + same-origin, no login/cookie; approval/pause/takeover target-page only [F] | Shared OS account is a shared operator; the page is not a multi-user console |

**Rejected alternatives.** Rotating coordinator or Raft/PBFT group state (over-engineered, availability/privacy mismatch); device-local autonomy only (no shared membership); host relay or host-owned state (the failure being removed); public console/login and per-device public hostnames (retired); host-side pairing/subkey as authority; all-machines token wildcard; `device` tokens and the host-private route; global epoch bump for any removal; remote approval/pause/takeover or AI self-approval; "always allow/remember"; partial v1 delivery; automatic migration/downgrade; auto-learned `host_peer_id`; per-call replicated `last_used`. **Durability, crash and platform.** Hostless stores use owner-only atomic writes (private sibling, `sync_all`, rename, directory fsync), size-bounded decode and fail-closed behavior; `ledger.json` is saved before in-memory adoption, and a restart re-folds canonical state. `node.json`/`presence.json` loss never changes the signed chain; malformed state is never silently reset. In-process PoCs were not sufficient: a real-process 3-node hostless e2e exposed a client-session broker-registration overwrite bug (fixed via an unregistered client join) that in-process PoCs had missed. Linux runs the portable Rust tests; Windows lifecycle/ACL/atomic-replace evidence comes from `windows-latest` or operator runs, not Linux tests; `cargo xwin check` is compile-only. Residuals/open items are tracked in the status document and acceptance checklist, not duplicated here: real-process hostless e2e, final review sign-offs, real pilot, M1–M8/S5, Windows lifecycle, N=16 load, topology retirement, final MCP-UX implementation and reviews, plus legacy cleanup follow-ups (hub-entry page retirement, `check-no-console` allowlist, monolith split, local-page palette token contract).

## 7. Cross-cutting flows and state machines

| Flow | Transitions | Failure / refusal surface | Diagram |
|---|---|---|---|
| Task [F] | `begin` → `running`; `update`; operator pause ↔ `paused`; takeover → `handed_over`; hand back → `running`; `end` → `completed`/`aborted`; expiry → `expired` | `task_required`, `task_unknown`, `task_ended`, `task_not_owned`, `task_session_mismatch`, `task_paused`, `operator_paused` | §4.4 |
| Call / approval [F] | admitted → `waiting_approval` (Ask/policy) or executing (Allow); allow_once → executing; deny/expire/cancel/unavailable → terminal; executing → completed/failed | `approval_denied/expired/cancelled/unavailable`; structured timeout/cancel; `may_have_run`; audit true status | §4.4 |
| Group membership / fence [C] | create → invite → join → ops → admin fence (quorum + acceptance) → apply; tie or deadlock; anchor recovery; compact | invalid/used/expired invite; `state_cap_reached`; stale-fence ops dropped; `legacy_authority_present`; `hostless_state_exists` | §4.3 |
| MCP door / token [C] | client → `/mcp` (install) or `/mcp/all` (fleet) or page → `/api/group/mcp` (grant) → target admission → execute → audit | 401 `stale_epoch`/missing bearer; 403 scope/non-member; 404 `unknown_device`; 413; 429; 503; 504; `session_not_owned`; `token_not_synced` vs `invalid_token` | §4.2 |
| Migration / rollback [C] | prep → backup → bundle → genesis → stop host → import/retire → prove direct MCP → rollback plan/check → topology retirement → sign-off | legacy refusal, unsafe anchor, stale prev fence, missing acceptance, wrong anchor, rollback mismatch, forbidden shortcuts | §4.5 |
| Task end / handover [F] | task end: new calls refused, terminal/run Sessions retained, browser pages closed; handover: selected Sessions to page holder, persistent; observation ends on holder change | `task_ended`, `session_not_owned`, `task_paused`; no cross-machine pause/approve | §4.4, §6.4 |

## 8. Where the design lives, open gaps and boundaries

| Document | Owns |
|---|---|
| [PRODUCT.md](../PRODUCT.md) | Product statement, model (incl. Task/Plan/Step/Call/Client/Holder/Authorization/Approval/Observation/Pause/Takeover/Handover), final page shape, design rules 1–18 (2/15 Option D), current bounds; reconciled to the final design at the docs lane |
| [hostless architecture](2026-12-18-hostless-group-architecture.md), [local-first architecture](2026-12-17-local-first-group-architecture.md) | Approved hostless design (state core, direct MCP, tokens, audit, migration, decisions §13, review record §14); local page/product rules with fixed-host parts superseded |
| [2026-12-18-mcp-api.md](2026-12-18-mcp-api.md) (repo contract home; D11 rewrite; D1–D11 in `.../DECISIONS.md`) + [2026-12-19-final-ui-mcp-acceptance.md](2026-12-19-final-ui-mcp-acceptance.md) (draft; all rows NOT RUN) | Final Task/Session/Call language, Task API, lean tools/profiles, event-driven observation, approvals, pause/takeover/handover, layered interruption/no polling, Option D Chinese AI-operations page; authoritative for `[F]`; delivery in progress on `final-ui-mcp` (not merged/released/verified) |
| [hostless acceptance checklist](2026-12-18-hostless-acceptance-checklist.md), [migration runbook](../operations/hostless-migration-runbook.md) | M1–M8, S5.1–S5.9, O8/O9/O10, gates and sign-offs; draft flag-day, rollback (b), anchor ceremony and evidence |
| [status handoff](2026-12-17-local-first-status.md), [docs/README.md](../README.md) | Living truth, landed vs candidate, index and current-versus-record split |
| [ARCHITECTURE.md](../ARCHITECTURE.md), [CONNECT-MCP.md](../CONNECT-MCP.md), [mcp-endpoint.md](../mcp-endpoint.md) | Engineering map, client contract, door map — reconciled to the final design (in progress) |

| Area | Landed on `main` | Candidate on `mcp-ux` | Final direction |
|---|---|---|---|
| Local page, local doors | Local-first slice 1 page, `/mcp`, `/api/local/mcp` | O8 headers, O9 page stop/backoff, hostless Fleet/group UI, P1-3 page recovery ops | AI-operations page, Task sidebar, observation, pause/takeover UI |
| Group | 2.2.0 host-based group (slice 2); canary deployed, hub MCP unreliable | Hostless fence core, node/transport, direct MCP, page/Fleet, migration tooling | Final MCP-UX sits on hostless base |
| MCP semantics | txn/legacy flow, token scope, 2.2.0 doors | Direct one-hop `/mcp/all` + `/api/group/mcp`, O9 holder, O10 deadlines, M1 failures, refusal controls | `task.*`, approvals, observation, pause/takeover/handover, `browser.click/type`, clientInfo, txn aliases |
| Migration / release | `v2.2.0` canary published | Bundle/genesis/anchor/rollback CLI and dry run; merged to `main`; not executed; not released or deployed | Not built |

**Open gaps and residuals (high level).** Independent slice reviews are complete and the hostless candidate is merged to `main`; **no hostless release/deploy/tag** and no final-candidate acceptance sign-off. **Final UI/MCP** is in progress on `final-ui-mcp` (not merged/pushed/released/verified); every acceptance row is `NOT RUN — verification pending` and docs-lane gates are recorded under `/mnt/build/lanes24/lf-evidence/final-ui-mcp/gates/docs-final/` (not a row PASS). Remaining: a real 3-member test-group pilot and `Local` cutover, a real-browser hostless joined-group run, Windows lifecycle/upgrade, pure-cold/low-load runs (16-member/43 s-class evidence), M1–M8/S5 acceptance, final-candidate gates/reviews and operator decisions (migration window, admin set, anchor custody, rollback option, version/tag, release sign-off).

**Flag-day boundaries.** One-way, operator-run cutover after approval and pilot; no hostless state written while the old host answers; `v2.2.0` tag/mirror/pointer/canary untouched; rollback decision recorded before cutover, option (b) selected; old-host files retired into offline backup; hostless state isolated in `group-hostless/v1/`; fresh invites only after cutover; no release claim until acceptance and operator sign-off.

**Former contradictions and drift — resolved at the docs lane (2026-12-19).** (1) PRODUCT.md's "There is no approval queue and no ninety-second hold" and "Not an orchestrator. Tasks, plans, teams and conversation threads belong to the agent client" are rewritten: token = standing authorization plus per-Call operator approval on the target local page, and Summrise is not an agent-team/chat/cloud orchestrator while it is the operator's AI-operations surface around a client-supplied Task. (2) PRODUCT.md now carries Task/Plan/Step/Call/Client/Holder/Authorization/Approval/Observation/Pause/Takeover/Handover on the original Capability/Device/Session/Record/Reachability model; `txn` is internal only and never visible to AI or page. (3) The contract has a repository home [2026-12-18-mcp-api.md](2026-12-18-mcp-api.md) (rewritten under D11) and an acceptance checklist [2026-12-19-final-ui-mcp-acceptance.md](2026-12-19-final-ui-mcp-acceptance.md) in the tree and index. (4) ARCHITECTURE.md and CONNECT-MCP.md are updated to the hostless base merged to `main` at `5ef77ce9` (not released), the 2.2.0 canary truth, the final doors, the lean AI surface, events/connections first-class (no polling/heartbeat; `observe.follow`; `ai_detached`) and the final direction in progress on `final-ui-mcp`; stale slice-2/slice-4 and host-aggregate statements are removed or marked historical. (5) The 2.2.0/hostless acceptance records remain open; the final checklist is all `NOT RUN — verification pending`, and the hostless checklist still records a synthetic CLI dry-run only (real pilot, `Local` migration, Windows lifecycle and M1–M8 remain open). Residual drift is tracked in `docs/design/2026-12-17-local-first-status.md` and the acceptance checklists.

## 9. Traceability

| Requirement / surface | Authoritative owner | Executable checks / gates | Status |
|---|---|---|---|
| FR-L1–L6, FR-F1–F2, FR-F5; local page, six tabs, Fleet, doors, copy | PRODUCT.md surfaces/rules; status §2.1–2.2; ARCHITECTURE.md | `npm run typecheck`, `npm test`, `npm run build`, `scripts/build-web.sh --check`, `gate:local`; `localRoutes.test.ts`, `LocalApp.test.tsx`; `cargo test -p summrise-console-page`; tray tests | [L] (O8 in L1 is [C]) |
| FR-L7, FR-M7–M13, FR-F6; final AI-ops page, Task API, approvals, observation, pause/takeover/handover, clientInfo | [2026-12-18-mcp-api.md](2026-12-18-mcp-api.md) (D11 rewrite); [2026-12-19-final-ui-mcp-acceptance.md](2026-12-19-final-ui-mcp-acceptance.md); PRODUCT.md | Acceptance rows L7-*, D1-1, M7-*–M13-*, D2-1, D9-1, D10-1, D11-1, F6-* — **all NOT RUN — verification pending**; docs-lane gates green for the docs commit (`/mnt/build/lanes24/lf-evidence/final-ui-mcp/gates/docs-final/`); implementation/tests/browser gates/security reviews in progress | `[F]` in progress — not verified |
| FR-M2, O8/O9 | hostless design §6.5; acceptance checklist §3; status §2.2.1/2.2.3 | O8 header regressions (`36f1061c`/`f6f8b769` line); holder ownership/refusal tests; `gate:local` backoff assertions; O9 review | [C] |
| FR-G1–G8, FR-F3–F4 | hostless design §6.2–6.8, §7, §9, §13; PRODUCT.md group definition | `group::fence` tests (quorum, conflict, re-fold, invite race, recovery, caps); `hostless` node tests (B1/B2/P1/P5); `group_e2e`; `gate:local` joined-group legs; `check-hostless-copy.mjs`; page group tests | [C] |
| FR-M1, M3–M6; API doors, direct MCP, deadlines, failures, audit, txn compat | hostless design §6.5–6.7; CONNECT-MCP; mcp-endpoint | `direct_mcp` tests (admission, R5/R12, grants, timeout, fanout, 43 s); `mcp/refusal` tests; O9/O10 evidence; M1–M6; R-7 effective proof-merge fix (`de683dbe`), R-8 strict epoch order (`42627581`/`0fcb97cf`) | [C] merged to `main` |
| FR-X1–X6, FR-E3; migration, anchor, rollback, durability | hostless design §10; migration runbook §3–6; acceptance checklist S5.1–S5.9 | `cargo test -p summrise-device --bin summrise-device group::migration`; `scripts/deploy/hostless-dry-run.sh`; `hostless-genesis.sh`; anchor ceremony P1-3 tests (`anchor-head --proof-out`, `anchor-prepare`, `anchor-sign`, `anchor-verify --import-out/--blob-out`, `anchor-blob`; page raw-fence/wrapper/blob import); S5.1–S5.9 rows; M5 topology | [C] merged to `main`; P1-3 fixed `78a712ca`; live pilot not run |
| FR-E1–E2, NFR-P; deadlines, failures, rates, limits | hostless design §6.5–6.8, §8; acceptance M1–M5/M7; CONNECT-MCP failure map | direct/refusal/rate-limit tests; 43 s/over-budget regressions; fanout/partials; `cargo-slot` + low-load records | [C] |
| NFR-R, O, M, C, X | hostless design §6.2, §6.7–6.8, §10; PRODUCT.md Record; AGENTS/CI | store/caps/re-fold tests; audit fanout/dedupe; `check-activity-contract.mjs`; `free -h`/`uptime`/`df -h`, serialized runs; `cargo fmt --check`, clippy, CI device tests, `cargo xwin check`; Windows lifecycle; namespace/legacy-refusal tests | [L]/[C] |
| NFR-U, FR-F5; brand, a11y, design rules | PRODUCT.md rules 1–18 (2/15 Option D); local-first architecture; AGENTS page gates | `gate:local` (real browser; baseline legs green; final AI-operations legs in progress), `layout-gate.mjs`, token test/palette extension, `check-brand-assets.mjs`, `check-no-console.mjs`, `check-hostless-copy.mjs`, `build-web.sh --check`; fixture/real evidence | `[L]` baseline; `[F]` D1 palette/final audit in progress — NOT RUN |
| NFR-H1–H2, NFR-M3; status, copy, sign-off | status doc, RELEASE.md, acceptance checklists, docs index | docs-lane gates (`check-hostless-copy`, `check-no-console`, `doc-gate-map`, `check-architecture`, `git diff --check`); M8 truthful-status row; operator sign-off; independent docs review | docs reconciled; acceptance NOT RUN; review/sign-off pending |
| API (§5) | `docs/design/2026-12-18-mcp-api.md`; `mcp/{call,door,dispatch,refusal}.rs`; `http/{router,group,group_hostless,local_mcp}.rs`; `group/hostless/protocol.rs`; `group/direct_mcp/*`; `group/migration/*`; runbook | module tests; `hostless-dry-run.sh`; M1/M2/O9/O10; MCP JSON-RPC/error tests; route/authority tests; CLI report/refusal tests | [L]/[C]/[F] per §5 |

**Code references by entity:** state core `device/device/src/group/fence/**`; membership/transport
`group/hostless/**`; direct MCP/audit `group/direct_mcp/**`; migration `group/migration/**`; MCP
`device/device/src/mcp/**`; HTTP `device/device/src/http/**`; holder `device/core/src/session/holder.rs`;
page `device/console-page/web/src/local/**` + `localApi.ts`; desktop `device/desktop-electron`;
mesh `device/mesh`; launcher `device/launch`.
