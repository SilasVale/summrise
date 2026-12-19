# Local-first page and self-hosted group: 2.2.0 acceptance checklist

> **Status note (2026-12-19):** this is a pre-release/candidate-time design record. The operator-directed 2.2.1 canary (see [RELEASE.md](../RELEASE.md)) shipped final code `211a5973` / `339c84de`; the hostless cutover (R-2/S5) was not executed; acceptance remains **PARTIAL / NOT RELEASABLE** (`R-1`..`R-6` NOT RUN).

> **2026-12-18 hostless candidate:** this is the 2.2.0 host-based canary checklist. The approved
> hostless replacement has its own draft checklist,
> [`2026-12-18-hostless-acceptance-checklist.md`](2026-12-18-hostless-acceptance-checklist.md), and
> the candidate is on branch `mcp-ux` under review (not released; status doc §2.2.3, `docs/RELEASE.md`).
> The 2.2.0 canary remains the only published release; rows below still describe the 2.2.0 state.

**Status (at writing, 2026-12-17 evening CST; updated 2026-12-18 after slice 2 landed):**
acceptance plan for the **2.2.0** canary; **not executed yet**. `main` carries **slice 1** (local-first
page, `POST /api/local/mcp`, desktop shell, light brand, landing audit) committed as `d86a90e8` on
top of `4e44ad5e` and pushed, with unit, fixture/browser-gate and real-device Linux evidence; the
landing is deployed (`0d46451d…`, 2026-12-17T13:58Z). **Slice 2** (group backend on the real mesh,
mesh client-dial fix, page group contract, desktop tray group state, real-process group e2e and test
retirement) is **landed on `main` in the slice-2 commits** (`git log --oneline 7e5bb167..main`) with
the page, desktop, mesh and device gates green — still **not installed-candidate accepted**; no
candidate installer has been built or installed.
No row below has been run on an installed candidate and no gate is claimed as passed by this
document; fixture screenshots, unit/desktop logs and `group_e2e` are supporting evidence only. The
held 2.1.0 draft and its evidence are obsolete and satisfy no row here. The living state, open
defects and next steps are in
[`2026-12-17-local-first-status.md`](2026-12-17-local-first-status.md).

**Authority:** `docs/design/2026-12-17-local-first-group-architecture.md` (design of record, §9
acceptance and §10 v1 limits), the operator approval in
`/mnt/build/lanes24/ROUND-20261217-1815-operator-redirect.md`, and the page drawing
`docs/design/assets/2026-12-17-page-architecture-v2.png` (system drawing:
`2026-12-17-no-console-architecture.png`). For the 2.2.0 canary the operational contract is
`/mnt/build/lanes24/lf-group-contract.md` (v2 mesh group RPC), with the runbook
`/mnt/build/lanes24/lf-release-plan.md` and `docs/PRODUCT.md`; where v2 narrows the design it is
recorded in **v1 boundaries** and **D1–D9** below. The 2.2.0 release, UI, desktop and upgrade
runbooks carry the step-by-step commands; this file owns the pass/fail rows, the evidence map and the
sign-off. Where a new route, CLI or evidence name below is still being built, record the actual
name in the evidence index — do not silently replace a check.

## How to read this checklist

- Every row is blocking for the 2.2.0 canary sign-off. `MCP-4` is the only optional row: under the
  default v1 canary decision (`D4`) the host-private listener is deferred/disabled, so `MCP-4` passes
  as `N/A` when the decision is recorded and the row proves no non-loopback `/mcp/all` listener
  exists; if Lead enables the listener, it must be tested instead. The local `/mcp/all` gateway
  (`MCP-3`) stays blocking either way. A missing or empty evidence file is a **FAIL**; a failed row
  is fixed and rerun, not annotated away.
- Run on the **installed 2.2.0 candidate** on real machines (group host `vm2` converted from the
  2.1.0 hub, `DESKTOP-9VH92BJ` = 9VH, `DESKTOP-84T3LIN` = 84T; `DESKTOP-CPH4KB2` stays untouched).
  Fixtures, mocks and loopback harnesses can support a row, never replace its real-machine
  observation.
- Use the private network only (LAN/Tailscale/VPN). No public DNS, public TLS, public port, vendor
  account or console origin is part of any check. Capture a screenshot only after the page has
  settled; for a failed read capture the error state, not a spinner.
- **Terms.** *Operator login/token/cookie* is the retired hub-entry sign-in (`/auth`, `/next`,
  operator token, session cookie); it must not appear on the page or in requests. A *local install
  token* (`/mcp`), a *fleet token* (`/mcp/all`), and a *join/pairing code* are AI-client or
  local-machine credentials, not page sign-ins. The *group address* is the group host's mesh peer
  id (64-hex, not a URL or credential). Never write a raw token or unpresented one-time code into
  evidence; mask to `srm_…<last4>` or a hash. Pairing/join codes are masked in screenshots;
  token-reveal screenshots use throwaway tokens revoked at the end.

### Evidence and preconditions

- Evidence root: `EV=/mnt/build/lanes24/lf-evidence/2.2.0-<UTC>/` with the subfolders used below
  (`local/ group/ roles/ mcp/ offline/ nopublic/ visual/ desktop/ upgrade/ bridge/ release/ host/`).
  Copy host-side evidence into `$EV/host/`; evidence lives outside the repository.
- `00-header.txt`: candidate version `2.2.0`, candidate commit SHA and artifact SHA256s, installed
  paths, machine names/OS builds and OS accounts, private addresses, group name/id, host peer id,
  actual device ports, operator, start/end UTC, evidence root. `00-index.txt`: one line per row with
  verdict (`PASS`/`FAIL`/`N/A`), evidence files, verifier and timestamp.
- Evidence is valid only for the build identified in `00-header.txt`; a rebuild invalidates every
  row that touched the rebuilt component.
- Preconditions: signed 2.2.0 candidate and installer available; 9VH on the old 2.1.0 draft; 84T on
  2.0.50 with the `work.saisi.online` bridge healthy; group host selected and reachable over the
  private network/mesh (`vm2` by default per `lf-release-plan.md`; the converted 2.1.0 hub
  workspace becomes the first group); 9VH and 84T already have device rows in that workspace
  (fresh-device enrollment is a v1 canary carry-forward — an unregistered device gets `not_enrolled`);
  the mesh facts/workspace pin needed for 84T are captured before join; the old-state and bridge
  snapshots (`upgrade/*-before`, `bridge/01-before`) taken before any install; the inherited
  host/topology values (release plan and window-start survey) re-surveyed rather than assumed.
  `DESKTOP-CPH4KB2` stays untouched.
- Variables used below: `SELF=http://127.0.0.1:$PORT` (the device port is shown on the page/Access
  card), `HOST=<group host machine>` (`vm2` by default), `HOST_ENTRY=http://127.0.0.1:7736` (the
  group host's hub entry, probed **on the host**: it binds loopback only; record the actual
  `entry.bind` from `role.json`), `GROUP_ADDR=<group host peer id, 64-hex>` ("Group address" shown
  on the host group panel and entered in `Join a group`; not a URL or IP:port), `HOST_MCP=<host
  private /mcp/all URL only if D4 enables the listener; default: not exposed>`, `DEVICE=<target
  device id or unique name>`, `LOCAL_TOKEN_FILE` and `FLEET_TOKEN_FILE` (0600 files outside the
  repo, never echoed), `SITE=https://summrise.saisi.online` (landing). There is no private HTTP
  group API in v2: group control is mesh RPC to `GROUP_ADDR`; do not probe or expect a host
  `http://<host>:<port>/api/group/*` or control endpoint.

### Core probes (examples; record actual results)

Keep tokens out of process argv: create 0600 header files such as
`/run/summrise/{local,fleet}-auth.header` containing `Authorization: Bearer <token>` (read the
token from its file; never echo it), pass them with `curl -H @file`, and remove them after the
probes. For `MCP-4`, use `$HOST_MCP` in place of `$SELF/mcp/all` only if D4 enables the listener.

```bash
# page origin: headers (expect no Set-Cookie, X-Frame-Options: DENY, a CSP with
# frame-ancestors 'none', Cache-Control: no-store), then body
curl -sS -D "$EV/local/01-headers.txt" -o "$EV/local/01-index.html" "$SELF/"

# local /mcp with the install token
curl -sS -X POST "$SELF/mcp" -H @/run/summrise/local-auth.header \
  -H 'content-type: application/json' -H 'accept: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}' | tee "$EV/mcp/01-local-tools.txt"

# local /mcp/all with the fleet token; target chosen by params.arguments.device.
# The local device forwards the call over its mesh session to the group host, which is the token
# authority; no install token or cookie is accepted.
curl -sS -X POST "$SELF/mcp/all" -H @/run/summrise/fleet-auth.header \
  -H 'content-type: application/json' -H 'accept: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"host.facts","arguments":{"device":"'"$DEVICE"'"}}}' \
  | tee "$EV/mcp/03-local-all.txt"

# retired host routes: probe the group host entry ON THE HOST (127.0.0.1:7736 is loopback only;
# do not expect it from a device or the private network). Record the doors that must stay too.
for spec in 'GET /' 'GET /app' 'POST /auth' 'GET /next' 'POST /logout' 'GET /session' 'GET /events'; do
  set -- $spec; printf '\n== %s %s ==\n' "$1" "$2"
  curl -sS -i -X "$1" "$HOST_ENTRY$2" | head -20
done | tee "$EV/nopublic/02-host-routes.txt"

# keep-working doors on the same host entry: /health 200, /mcp 401 without a token,
# /mcp/all token-gated, /devices preauth still answers (record actual statuses).
curl -sS -o /dev/null -w 'GET /health %{http_code}\n' "$HOST_ENTRY/health" | tee "$EV/nopublic/02-host-keep.txt"
curl -sS -o /dev/null -w 'POST /mcp %{http_code}\n' -X POST "$HOST_ENTRY/mcp" | tee -a "$EV/nopublic/02-host-keep.txt"

# from a device / another private machine: the entry and any host-private /mcp/all must NOT connect
curl -sS -m 3 -o /dev/null -w '%{http_code}\n' "http://<host-private-address>:7736/" || true

# on the host: entry/local loopback, broker/relay private/tailnet, no private HTTP group API,
# no host-private /mcp/all listener while D4 defers it
ss -ltnp | grep -E ':(7736|7737|8443|8444)\b' | tee "$EV/nopublic/05-listeners.txt"
```

### Suggested run order

1. Take before-snapshots: 9VH 2.1.0 draft; 84T 2.0.50 and its bridge; vm2 host workspace, group
   state, nginx/DNS/cloudflared and `home.saisi.online`; candidate artifact hashes (`00-header.txt`).
2. Install/upgrade the 2.2.0 candidate: vm2 group host conversion first, then 9VH, then 84T,
   following the 2.2.0 upgrade runbook and `lf-release-plan.md`. Before joining any group, run the
   local-only rows (`LOC-*`) on a 9VH/84T install and the version/titlebar/tray/icon checks (`WIN-*`,
   `UPG-1`, `UPG-2`). On a plain install, `Create a group` is expected to refuse with 409
   `group_host_required` (record it as the D1 v1 limit).
3. Convert/create the group on the vm2 host (the existing workspace becomes the first group per D3),
   join 9VH and 84T (`GRP-*`), then run roles, pairing, presence, MCP and offline rows (`ROL-*`,
   `MCP-*`, `OFF-*`). Sequence note: run remote-page and aggregate MCP checks before a sole admin
   leaves or is removed; do the last-admin walk through both "one admin" and "two admins" states.
4. After the release plan's retirement step, run `RET-*`; rerun the bridge snapshot after 84T's
   upgrade/reboot (`UPG-4`); capture the visual state matrix (`VIS-*`); record lifecycle CI and
   release identity (`UPG-5`, `UPG-6`); after the canary soak window and low-load gate run, record
   `UPG-7`.
5. Fill `00-index.txt` and the sign-off; attach the independent reviewer's note for `VIS-3`.

## A. Local-only page and local MCP

| ID | Requirement | Pass check (record actual output, not expectation) | Evidence under `$EV/` |
|---|---|---|---|
| LOC-1 | Local origin, no sign-in, framed only by itself | Launch 2.2.0 on a machine with no group (fresh data dir or after leaving). PASS: main window URL is `http://127.0.0.1:$PORT/`; page renders directly with no `/auth`, `/next`, `/login`, login form, token input or login-code field; `GET /` sets no cookie and sends anti-framing/no-store headers (`X-Frame-Options: DENY`, CSP with `frame-ancestors 'none'`, `Cache-Control: no-store`; security review H2 — absence at the candidate is a FAIL); a fresh profile shows onboarding (`LOC-4`) and `Use this machine only` lands `#machine/this/terminal`; after onboarding, first run is Terminal. | `local/01-origin.txt` (URL, status/headers, forbidden-text counts), `local/01-first-run.png` |
| LOC-2 | Six tabs via local MCP | On the local-only page drive all six tabs: Terminal opens a local shell and reads back `echo local-marker-<nonce>`; Screen shows local browser/screen state; Files lists the workspace and opens a file; Runs lists run history or a named empty state; Tools lists this machine's tools/plugins; Machine shows this hostname, version 2.2.0, local health and update. PASS: every tab renders local data without error (an empty state is allowed only where nothing exists yet and must offer the creating action); all local calls hit `127.0.0.1:$PORT` (`/api/local/mcp`, `/api/panel`, `/api/terminal`, `/events`; record actual paths); the page's `/api/local/mcp` raw JSON-RPC works with no token/cookie for `initialize`, `tools/list` and the marker call; the local MCP card is reachable from the avatar menu (`MCP-1`); zero `/api/group/*` or `/fleet` calls. | `local/02-tabs/<tab>.png`, `local/02-tabs.txt` (per-tab content + marker + host/path request counts + local-MCP statuses) |
| LOC-3 | No fleet reads, no "Reading the fleet…" | On the local-only page, interact with every tab and watch requests, page text and aria snapshot for 10 s. PASS: the only group endpoint the local-only page may call is its membership probe `GET /api/group/status` (the not-joined answer; record its status and request count); zero other `/api/group/*` reads or writes (fleet, audit, tokens, epoch, tools/MCP, enroll, pair, create/join), zero legacy `/fleet` or `/api/fleet`, zero `console.saisi.online`; text `Reading the fleet` count 0; no loading skeleton persists past the page's read bound (record the bound); group chip reads `Local only` (record the landed local-only topbar control: `Local only` pill plus `Create or join group` or chip); rail footer reads `Not in a group — Create or join`. | `local/03-nofleet.txt` (request counts, text grep, elapsed times), `local/03-local-only.png` |
| LOC-4 | Onboarding: three choices (Create/Join are target promises; plain-install Create is v1-limited) | Open the first-run / not-joined state. PASS: one onboarding card offers exactly `Use this machine only`, `Create a group`, `Join a group`; each opens its flow; `Use this machine only` lands on Terminal and dismisses onboarding; create/join stay reachable from the group chip and the `Create or join` footer. On a plain install in the 2.2.0 canary, `Create a group` returns 409 with the typed `group_host_required` code and the page shows a named error (no hang, no fake success) — record it as the D1 host-packaging limit (Create/Join remain the target product promises; fresh desktop host packaging is a carry-forward). Record the actual Join field label and placeholder: v2 expects the host peer id as `Group address` (64-hex); the slice-2 page labels it `Group address` and refuses an IP:port locally with a truthful error and no request — the candidate must accept `GROUP_ADDR`; record what it actually shows. | `local/04-onboarding.png`, `local/04-onboarding.txt` (labels, destinations, re-entry, `group_host_required` response, join field label/placeholder) |
| LOC-5 | Remembered route, first-run Terminal | PASS: first run shows onboarding (`LOC-4`); `Use this machine only` lands `#machine/this/terminal`; a subsequent launch with no remembered route lands Terminal; open e.g. Files, quit and relaunch → Files is restored; an invalid hash falls back to Terminal, not an empty page; `#signin` is not a sign-in surface; legacy `#home`/`#machines`/`#activity`/`#access`/`#device/<tab>` resolve per design §3.2 (Fleet targets only when joined; legacy fleet hashes fall back to Terminal when not joined). | `local/05-routes.txt` (hashes before/after each launch, legacy redirects), screenshots optional |
| LOC-6 | Local-only works offline | With the machine off the private network and internet (no group host reachable), repeat Terminal, Files and Machine checks. PASS: local page and six tabs keep working; zero requests to `console.saisi.online` or any public Summrise origin; local `/mcp` and `/api/local/mcp` still work (`MCP-1`). | `local/06-offline.txt` (network state, marker, request hosts) |

## B. Group create, join, info and lifecycle

| ID | Requirement | Pass check (record actual output, not expectation) | Evidence under `$EV/` |
|---|---|---|---|
| GRP-1 | Create/convert group on the host (vm2 first host; v1 canary) | The 2.2.0 canary's first group host is the converted `vm2` 2.1.0 hub: its existing workspace becomes the first group (name `Local` or the workspace name; host device admin; existing device rows become members; tokens/grants/audit/epoch retained). On the host open its local page (`$SELF` on the host; vm2's local origin at plan time `127.0.0.1:7737` — record actual). PASS: the group exists/creates with this machine as initial admin; the host local page calls the in-process `GroupHost` (no self-dial); host services are the hub entry loopback-only (`127.0.0.1:7736`: MCP doors, `/devices` preauth, health; no operator page), group control over the mesh, and broker/relay on private/tailnet interfaces; the page gains Fleet (Overview/Machines/Activity/Access), the topbar chip and the rail footer; the group panel shows group ID, the **group address = host peer id** (64-hex, copyable; not a URL/IP:port), role `Admin`, this machine and a one-time join code (masked). On a **plain install** (not the converted host), `Create a group` returns 409 `group_host_required` (typed code) with a named UI error and no state change — record as the D1 v1 canary host-packaging limit, not a broken create flow (fresh desktop host packaging and fresh-device enrollment are carry-forwards). | `group/01-create.txt` (group id/name, host peer id, role, masked code, `ss -ltnp` listener facts, Create response on host vs plain install), `group/01-create.png` |
| GRP-2 | Join group over the mesh (v2; vm2 host) | On 9VH/84T (already registered in the host workspace) over the private network only, `Join a group` with the host peer id (`GROUP_ADDR`, `Group address`) and the one-time code. PASS: the device dials the host peer id over its mesh session and enrols; the host maps the mesh-authenticated peer to a member role; the machine appears in the group; its page gains Fleet and shows the group; the host member list includes it; reusing the code is refused; a wrong or expired code shows a named error and next action; a device not already registered in the host workspace gets the typed `not_enrolled` refusal with a clear next action (record as the D1 fresh-device enrollment limit; it must never hang or claim success); no browser, account, public URL or operator login is used. Record the mesh facts/workspace pin established on 84T after join. | `group/02-join.txt` (timings, success + reuse + bad-code + unregistered-device responses, member list, mesh facts), `group/02-joined.png` on both machines |
| GRP-3 | Group info on the page (five placements) | With the group online, inspect: topbar; rail footer; group panel opened from the chip; Fleet Overview; Fleet Access. PASS: chip shows group name + state; footer shows name/host/role/member count; panel shows group ID, the group address (host peer id 64-hex), your role, members online/offline, this machine, both MCP endpoints (`/mcp` local and the local `/mcp/all` gateway; no host-private endpoint is promised in v1) and the actions; Overview shows group facts + machine summary + recent activity; Access shows the group context, AI tokens, MCP endpoints, admin pairing and epoch/custody state. Topbar holds only breadcrumb + status pill + group chip + avatar; no duplicate role pill; no `All machines`/`No machine`/`Alerts off` trio; alert pill absent when attention is zero; `Reading the fleet` absent. | `group/03-info/{topbar,rail,panel,overview,access}.png`, `group/03-info.txt` (text per placement, forbidden-text counts) |
| GRP-4 | Rename, leave, remove | PASS: admin rename updates the name in chip/footer/panel/Overview/Access; a member `Leave group` returns that machine to `Local only` with local data intact and removes it from Fleet; admin `Remove machine` removes the target; the removed machine's next local load shows local-only/not joined (or cached unreachable until the host answers) and its group calls are refused (page calls `not_a_member`; existing AI tokens refused per the documented epoch/token rule); the host device cannot be removed/demoted/left while sole admin (`ROL-3`); audit at the host records rename/leave/remove; role changes invalidate existing AI tokens (existing epoch behavior) while token-free page membership follows the new role. A member cannot rename or remove. | `group/04-lifecycle.txt` (responses, member/role snapshots, post-removal token refusal, audit), screenshots |

## C. Roles, admin pairing and presence

| ID | Requirement | Pass check (record actual output, not expectation) | Evidence under `$EV/` |
|---|---|---|---|
| ROL-1 | Member vs admin enforcement | Record every action × actor (member on machine B, admin on host/another machine): read group info/Fleet/audit, remote machine call (including destructive tools for Terminal/Files/Runs), mint/reveal/revoke token, add machine / issue join code (`enroll`), issue admin pairing, redeem pairing, rename, remove machine, leave. PASS: a member can read group info/Fleet/audit and operate machines (v1 member page calls carry full page authority, destructive included — D6; static registry tools only), but every admin action is hidden or disabled in the UI **and** direct calls from B (local proxy and host-backed) are refused with a typed error and no state change; the admin succeeds for each; roles are per-device; a member sees no token secret; pairing redeem works for an authenticated registered device (how a member becomes admin) while pairing issue is admin-only. Record the member remote-call policy and which destructive tools (`terminal.create`/`terminal.write`, `files.write`, `runs.exec`) succeeded. | `roles/01-matrix.txt` (actor, action, UI state, HTTP status/typed error, state before/after, policy note), `roles/01-member.png` |
| ROL-2 | Admin pairing | PASS: admin A issues a one-time pairing code in `Admin pairing` (short TTL; contract at writing ~5 min — record actual TTL); on machine B, `Admin pairing` redeem with that code marks B admin at the host; B's page shows admin affordances without a new login or restart; code reuse is refused; expiry is refused live where TTL permits, otherwise the TTL value and its expiry test are recorded; a member cannot issue a code; audit rows exist for issue and redeem; no operator token, cookie or login is involved; the code is masked in evidence/screenshots. | `roles/02-pairing.txt` (TTL, masked codes, statuses, role before/after, audit rows), screenshots on A and B |
| ROL-3 | Last-admin and host protection | PASS: with exactly one admin, every path that would remove or demote it (its own `Leave group`, an admin remove/demote) is refused with a typed last-admin error and no role change; the host device cannot be removed directly; after pairing a second admin, one admin can leave or be demoted and one admin remains; the now-sole admin's leave is refused; at least one admin always remains; audit records refusal and success. Record the actual refusal status/body. | `roles/03-last-admin.txt` (requests, statuses, role snapshots, audit), `roles/03-last-admin.png` if the page shows the refusal |
| ROL-4 | Presence | With two or more machines joined and running: PASS: host Fleet lists every machine once with `online` (host row always online; presence bumps on authenticated group RPC and heartbeat ~15 s; online = last-seen within ~45 s, broker poll ~10 s — record actual bounds); stop the app/device on B (record method); within the read/heartbeat bound (record seconds) B shows `offline` with last-seen and the member count stays correct; restart B → `online`; a fresh group contains only the machines actually joined (no duplicate or stale legacy rows); removing/revoking B stops its group calls at the host immediately even if the local page still caches `joined`. | `roles/04-presence.txt` (timestamps, fleet snapshots, online/offline/online transitions, bounds), `roles/04-fleet.png` before/after |

## D. MCP doors

| ID | Requirement | Pass check (record actual output, not expectation) | Evidence under `$EV/` |
|---|---|---|---|
| MCP-1 | Local `/mcp` install-token door and MCP card | PASS: `POST $SELF/mcp` with no bearer → 401; with the local install token from the MCP card (copy to a 0600 file, never echo) `initialize`, `tools/list` and `host.facts` → 200; it works with no group and is unchanged by group state; the local MCP card shows the `/mcp` endpoint and where the install token comes from as an AI-client credential, not a page login. Card placement (D7): the local-only operator opens **avatar menu → MCP access** (`device/console-page/web/src/local/LocalApp.tsx`/`LocalGroup.tsx`; `docs/PRODUCT.md`); the joined operator uses Fleet → Access (group context, both endpoints); record both screens. The same-origin `/api/local/mcp` (no token) is separate; no token in a URL or log. | `mcp/01-local.txt` (statuses, masked token, JSON-RPC samples, card locations), `mcp/01-card.png` (local-only MCP access) + `mcp/01-access-card.png` (joined) |
| MCP-2 | Remote group MCP from the page (member policy; polling terminal; 1 MiB limit) | On joined machine A select remote machine B in the machine selector; open Terminal on B and run `echo remote-marker-<nonce>`; also open Files, Runs, Tools and Machine for B. PASS: the marker is read back from B and B's facts are B's (not A's); calls traverse A page → local `/api/group/mcp` (member device authority over the mesh, no AI token, no operator login/cookie) → host group RPC → target B; host audit records the call and B records its target authorization + audit begin/end (redact, keep trace id); member page calls may run the destructive tools needed for Terminal/Files/Runs (v1 policy D6: `allow_destructive=true` for static registry tools; record each tool outcome and the policy); a refusal is explicit. Known v1 limits (record, do not fail the marker/facts checks on them): remote Terminal has **no stream/SSE relay** — it reads via `terminal.read` polling through `/api/group/mcp` (record latency/behavior); the Tools tab reads this machine's `tools/list` (remote plugin tools are not shown/callable; static tools only); remote Files diff/End-record panel routes are local-only; remote Screen (`screen.capture`/`browser.screenshot`) and large payloads (`files.read`/`files.write`, run output, large `terminal.read`) can exceed the 1 MiB mesh frame and return a closed `413`/error — best-effort in v1; long `runs.exec` is bounded by the host→target answer wait (630 s call budget / 625 s dial wait; other calls 30/60 s and 25/55 s, landed in `device/device/src/entry/mcp/forward.rs`; record the actual bound). | `mcp/02-remote-page.txt` (marker, B hostname/facts, request path, audit rows with trace id, member/admin outcome, tool success/policy, polling/latency and 1 MiB/timeout observations), `mcp/02-remote-terminal.png` |
| MCP-3 | Local `/mcp/all` gateway with fleet token | On joined machine A, admin mints a fleet token in Access scoped to B (or the group); `POST $SELF/mcp/all` with the fleet token and `tools/call` `host.facts` with `params.arguments.device` = B. PASS: the local device forwards the raw JSON-RPC over the mesh group RPC to the host (host is the sole token authority; bearer only, no install token or cookie); no token → 401; a device `/mcp` token is refused as the wrong door; missing/invalid `device` → typed error; a token scoped only to A targeting B is refused with no call at B; the fleet token for B → 200 with B's hostname/facts; host and B audit rows exist; host unreachable → bounded `503`/unavailable (no hang); a not-joined machine refuses `/mcp/all` with a typed error and contacts no public origin; body >8 MiB → 413; a remote payload over the 1 MiB mesh frame → closed 413 with message; the token is never printed or cached locally. | `mcp/03-local-all.txt` (statuses/bodies, masked token, target facts, audit rows, not-joined/offline responses, body/frame limit results) |
| MCP-4 | Host private `/mcp/all` (optional; deferred by default) | **Default 2.2.0 canary (`D4`): deferred/disabled.** `lf-group-contract.md` v2 makes the host-private listener optional/later; the local `/mcp/all` gateway (`MCP-3`) is the AI-client path. PASS as `N/A` when the D4 decision is recorded and the row proves no `/mcp/all` listener exists on any non-loopback interface (the host entry's loopback `/mcp/all` door remains for the local gateway; that is not the private listener) and no public/private-network reach to the host entry or a host `/mcp/all`; `ss -ltnp` and external probe recorded. If Lead enables the listener before the window: test `POST $HOST_MCP` with the fleet token and `device`; no token → 401; the token reaches the target and returns its facts; private/tailnet-only; not reachable on any public address; dual audit; then tick PASS rather than N/A. | `mcp/04-host-all.txt` (decision record + absence proof, or enabled-listener results), `nopublic/05-listeners.txt`, external probe output |
| MCP-5 | Token lifecycle and stale-epoch refusal | PASS: an Access-minted fleet token (scope recorded) is revealed once and works; revoke → the next call is refused immediately and the token leaves the live list; a member cannot mint/revoke (`ROL-1`). Epoch: a host-side B7 rotation is host-only and the page shows epoch/custody read-only. If D5 runs a live rotation: a token minted at epoch N is refused after epoch N+1 with the typed stale-epoch refusal at host and target, and an N+1 token works. If D5 waives a live rotation (default canary option): record the waiver and the stale-refusal test evidence (typed stale-epoch refusal for an epoch-N token after an epoch bump at host and target; an N+1 token works; no public origin), as a recorded limit, not a silent PASS. Role/membership changes that bump epoch invalidate existing AI tokens (existing behavior); token-free page membership follows the role. | `mcp/05-token-epoch.txt` (token ids/masks, statuses, epoch values, audit rows, waiver/test evidence), `mcp/05-access-epoch.png` |
| MCP-6 | Token secrecy and local-account caveat | PASS: grep `$EV`, audit/events logs, page storage and process argv/env for the acceptance tokens and `srm_` literals finds only masked forms; no token in a URL; `00-index.txt` cites no raw token; token and join/pair code files are 0600 outside the repo; throwaway tokens used for reveal screenshots are revoked. Record the boundary caveat: the loopback/same-origin gate is a browser CSRF/DNS-rebinding boundary, not an OS-account boundary — any process under the operator's local account can call the local doors with a forged Origin, so token scope does not isolate AI clients from the local OS account; a different local OS account/RDP user is not isolated. | `mcp/06-secrecy.txt` (grep commands, zero-hit results, redaction examples, caveat recorded) |

## E. Host offline and failure states

| ID | Requirement | Pass check (record actual output, not expectation) | Evidence under `$EV/` |
|---|---|---|---|
| OFF-1 | Host offline: cached group, error + Retry | On joined member A with cached group info, stop or blackhole the host (record method). PASS: within the read bound (record seconds; status read ~2 s at the device client and page request bound ~5 s at writing — record actual) the chip shows `Group unreachable`; cached name/host/role/members stay visible; Fleet pages show an explicit error naming the failed read and one `Retry` — not a blank page, not an unbounded `Reading…`; local six tabs keep working (Terminal marker, Files, Machine); a remote call fails with a bounded explicit error; `/api/group/mcp` and `/mcp/all` return closed `503`/unreachable within bound; no console request and no public origin. | `offline/01-unreachable.txt` (method, timings, statuses, text, local markers), `offline/01-unreachable.png` |
| OFF-2 | Recovery | Restart the host; use `Retry` (or automatic recovery; record which). PASS: chip returns online, Fleet data reloads and matches the host, presence is correct, local data unchanged; no reload required unless the release plan documents it (record any reload as a finding). | `offline/02-recovered.txt`, `offline/02-recovered.png` |
| OFF-3 | Cold start while host is down | With the host already down, launch A's app fresh (no cache or stale cache). PASS: local page and six tabs load immediately; chip/panel show unreachable with `Retry`, never a blocking spinner or `Reading the fleet…`; group reads fail within the bound; once the host returns, `Retry` recovers. | `offline/03-cold.txt`, `offline/03-cold.png` |

## F. Public console retirement

| ID | Requirement | Pass check (record actual output, not expectation) | Evidence under `$EV/` |
|---|---|---|---|
| RET-1 | `console.saisi.online` is transitional legacy only; no 2.2.0 dependency | PASS: the 2.2.0 candidate makes no request to or dependency on `console.saisi.online` or any public console origin (`RET-4`), and no 2.2.0 page, login route or MCP surface is served from that origin; record the legacy origin's current DNS/HTTP state as **transitional legacy** (it may still serve the old 2.1.0 page during the canary; no 2.2.0 route or artifact may use it) and the planned closeout: remove/disable the `console.saisi.online` operator-page vhost/upstream, leave a **closed `:443` default** (444/421/404) so stale `console.saisi.online`, `mcp.saisi.online` or unknown `Host` never falls through to `home.saisi.conf`/DSH (`127.0.0.1:18081`), then retire DNS. The vhost/DNS teardown is a post-canary closeout recorded in the release record (`D2`), not a canary-entry condition; `home.saisi.online` and the 84T `work.saisi.online` bridge stay healthy; record DNS answers and `curl -i` statuses/headers for console, `mcp.saisi.online`, unknown Host and `home.saisi.online`. | `nopublic/01-dns-nginx.txt` (DNS query, `curl -i` for console/mcp/unknown/home, nginx `-T` excerpt, `nginx -t`), `nopublic/01-nginx-test.txt` |
| RET-2 | No operator page or login routes on the group host | Probe `HOST_ENTRY` = `http://127.0.0.1:7736` **on the host** (loopback only; the entry is not reachable from devices/private network, which is `RET-5`). PASS: `GET /` returns no operator page and no redirect to `/auth` or `/next`; `GET /app`, `POST /auth`, `GET /next`, `POST /logout`, hub `GET /session` and the page `/events` stream are closed (404/410/typed refusal; never a 200 page, session or SSE); no `Set-Cookie`; the login-link/login-code-for-page flow is removed or proven unable to create a page session; no `summrise-console` process, unit or service exists; the doors that must stay work: `GET /health` 200, `POST /mcp` 401 without a token, `POST /mcp/all` token-gated (401 without a token), `/devices` preauth still answers as a preauth/MCP door (record actual) — these are MCP/preauth/health doors, not an operator page. The local device origin's local-scope `/session` is not this route: it answers local scope with no cookie (`LOC-1`). | `nopublic/02-host-routes.txt` (method/path/status/body class/`Set-Cookie`), `nopublic/02-console-absent.txt` (process/unit/service listing), `nopublic/02-host-keep.txt` (health/MCP/preauth statuses) |
| RET-3 | No operator token, login or cookie in the page | Drive the full journey (onboarding, create on host / plain-install `group_host_required`, join over mesh, pairing, token reveal, remote call, host-offline, Retry) while recording requests, cookies and storage. PASS: zero `/auth`, `/next`, `/logout` requests; no login prompt or operator-token input; no auth cookie in the jar (if any cookie exists at all it is non-auth local state: name and explain it); `document.cookie` and page storage hold no operator/session credential and no token/join/pair code (storage keys are local UI state such as `summrise.local.*`/`summrise.selected.device`); `operator.token` is never requested or consumed by the page; no login code exists for the page; the local-only avatar menu `MCP access` card works without any sign-in. | `nopublic/03-no-login.txt` (route counts, `Set-Cookie` headers, cookie jar, storage key scan), `nopublic/03-journey.png` |
| RET-4 | No runtime dependency on a public console | PASS: the shipped page bundle, desktop app (asar) and running device/hub processes contain no request to `console.saisi.online` or another public console origin (grep built artifacts and process argv/env; explain any historical mention in docs); `/session` and the desktop do not leak `console.saisi.online` (drop/ignore legacy `console.json`/`hub-origin.txt`); a full-journey network capture has zero requests to `console.saisi.online`, public Summrise origins or third-party telemetry; the landing is distribution only and the runtime works with internet off; local + group flows use loopback/private mesh only. | `nopublic/04-runtime-grep.txt` (artifacts, patterns, hit counts), `nopublic/04-network.txt` (host list + counts) |
| RET-5 | Listeners, boundaries and anti-framing | PASS: on the group host `ss -ltnp` shows the hub entry and local device on loopback only (`127.0.0.1:7736`, `127.0.0.1:7737`; record actual), broker/relay on private/tailnet interfaces only, and no public 80/443 Summrise listener, no private HTTP group API, and no host-private `/mcp/all` listener while D4 defers it; off-private-network and other-machine probes cannot reach the host entry, group API or `/mcp/all`; wrong `Host`/foreign `Origin` are refused (record codes); a direct non-loopback connection to a loopback port is refused; `/api/local/mcp` refuses a foreign origin, cross-site fetch, `Origin: null` and non-loopback peer; the local page sends anti-framing/no-store headers (`LOC-1`); the local `/mcp/all` gateway is bearer-only (no cookie/page authority/CORS) and its token is validated only at the host; no CORS headers; `mcp.saisi.online`/unknown `Host` on `:443` does not expose Summrise or reach DSH (`RET-1`). | `nopublic/05-listeners.txt` (`ss -ltnp`, public/other-machine probe, Host/Origin and local-gate probes, header check), `nopublic/05-exposure.txt` |
| RET-6 | 2.1.0 draft and its evidence are obsolete | PASS: `v2.1.0` is not a published release or tag; the release pointer/channel is 2.0.50 or 2.2.0 (never 2.1.0; record actual; a side-loaded canary may intentionally leave the pointer at 2.0.50 per D2); the 2.2.0 release record marks the 2.1.0 draft release/tag/artifacts/evidence obsolete (dated note or superseding record); `/mnt/build/lanes24/evidence/20261217T0500Z/` (owned `summrise`/root; archive or mark obsolete with the right owner), the old A–F hub-entry acceptance and old 2.1.0 acceptance logs are cited nowhere in `$EV`; `$EV/00-index.txt` cites only new 2.2.0 evidence; no 2.1.0 artifact is offered as the current download/update. | `release/01-obsolete-2.1.0.txt` (tag/release/pointer queries, cited-evidence scan, release-record excerpt), `00-index.txt` |

## G. Page visual and IA

| ID | Requirement | Pass check (record actual output, not expectation) | Evidence under `$EV/` |
|---|---|---|---|
| VIS-1 | White palette and visual system | PASS: computed styles and screenshots show white ground `#ffffff`, ink `#121214`, orange accent `#e8590c`, neutral lines and `#fafafa` surfaces; no beige or new brand tint; page title ~20px with a one-line description, one primary action per view, cards only for actionable blocks, tables for lists (design §7); the page token/style tests at the 2.2.0 tree pass and their log is recorded (`cargo test -p summrise-console-page`; page `npm run typecheck`, `npm test`, `npm run build`, `scripts/build-web.sh --check`). | `visual/01-palette.txt` (computed colors, token-test log), `visual/01-local.png` |
| VIS-2 | Layout at 1200×800 and narrow | PASS: at 1200×800 and a narrow width (e.g. 960×800; record actual): rail 208px, topbar 52px, content max ~1160px (or rendered equivalent); no horizontal scroll; no overlap or clipping among topbar items, group chip, avatar and window controls; topbar holds only breadcrumb + status pill + group chip + avatar (local-only: the `Local only` state plus the `Create or join group` control or chip — record actual); role only in panel/footer; alert pill only when attention > 0; the narrow window stays readable and operable; wider content stays centered and bounded. | `visual/02-1200.png`, `visual/02-narrow.png`, `visual/02-layout.txt` (measured widths, overflow/overlap checks, local-only topbar actual) |
| VIS-3 | Required state matrix | Capture and review each state at 1200×800: onboarding; local-only six tabs; local-only `MCP access` from the avatar menu; plain-install Create group error (`group_host_required`); group online member; group admin; group panel (group address/host peer id); Access/MCP card; host offline (cached + error + Retry); add-machine code; admin pairing; token reveal; error banner with Retry; single-machine group. PASS = every state has content, words and a next action; no blank page; no unbounded skeleton; `Reading the fleet` absent; group info visible in every joined state; an independent reviewer signs the matrix against `docs/design/assets/2026-12-17-page-architecture-v2.png`. Fixture screenshots under `/mnt/build/lanes24/lf-evidence/fixture*` are supporting evidence only, not acceptance evidence. | `visual/03-states/<state>.png`, `visual/03-states.txt` (state → file → verdict + reviewer note) |
| VIS-4 | Keyboard and ARIA spot check | PASS: rail/tab navigation and the six tabs are keyboard-operable; exactly one visible current destination/tab carries `aria-current`; group panel/dialog is labelled, focus-trapped and closes with Escape and its close button; focus is visible; the 2.2.0 page's a11y/flow gate log (and the local-origin browser gate `gate:local` log, if wired) or a recorded keyboard walkthrough is attached. | `visual/04-a11y.txt` (gate log or walkthrough, `aria-current` counts, dialog focus checks) |

## H. Windows desktop shell

| ID | Requirement | Pass check (record actual output, not expectation) | Evidence under `$EV/` |
|---|---|---|---|
| WIN-1 | Native Windows titlebar | On 9VH and 84T (installed 2.2.0): PASS: the main window uses the native OS caption bar; drag, double-click maximize/restore, minimize, close and resize work; page content begins below the caption; page topbar controls are not covered by or colliding with the window buttons; the host/browser-session window is native too and draws no page-drawn titlebar/caption buttons; Linux/macOS keep native frames (no regression noted). Record the Windows build. | `desktop/01-titlebar-normal.png`, `01-titlebar-max.png`, `01-titlebar-narrow.png`, `desktop/01-titlebar.txt` (OS build, window rect/frame facts, operator drag/max/close/resize note) |
| WIN-2 | Tray: four items, tooltip, app menu | Open the tray menu on 9VH and 84T. PASS: top-level rows are exactly `Open Summrise`, `New ▸` (`New Terminal`, `New SSH Connection…`, `New Serial Connection…`, `New Browser Session…`), `Check for updates…`, `Quit Summrise`; no old 15-row tray, no `Open console`/`Open hub`/`Open local page`/version/health/diagnostics rows; tooltip reads `Summrise 2.2.0 · Group: <name> · <state>` when this machine is joined and `Summrise 2.2.0 · Local · <state>` when it is not (the shell now polls `GET /api/group/status` and formats `Group: <name>` from the status group name, including a cached unreachable host; `device/desktop-electron/src/tray-menu.js`, `main.ts`, pinned by `test/tray-menu.test.mjs`); record the exact tooltip on 9VH/84T in both the local-only and joined states — real Windows tray observation is still required before claiming the group slot verified (`D8`); About/version/diagnostics/data folder live in the application menu (Help/About), not the tray. | `desktop/02-tray.png`, `desktop/02-tray.txt` (row list, submenu, exact tooltip, whether group slot is wired, app-menu items), `desktop/02-menu.png` |
| WIN-3 | Tray actions, sessions, host window | PASS: `Open Summrise` shows/focuses the main window (local page); each `New ▸` row opens its destination (`New Terminal` opens a shell/session; SSH and Serial open their forms; `New Browser Session…` opens a browser-session window through the 9444 door — `Summrise Browser — about:blank`, falling back to the main page's `#device/browser/open=about%3Ablank` only if the door refuses); session deep links land in the right window; `Check for updates…` opens an informational modal dialog (title `Summrise`, message `Version 2.2.0`, detail that updates are installed by the setup and not downloaded by the app; OK closes; no network check/download/external page) — record exact text, and if the candidate instead performs a bounded update check record that actual behavior/result; `Quit Summrise` exits fully; closing the main window still hides to tray. The Browser/Harness **host window** opens via `--browser`/`--harness` (first or second instance; record the exact launch) — there is no tray/menu row for it in the minimal tray; it has a native titlebar and no operator login page, and a second instance does not create a second tray/helper. | `desktop/03-actions.txt` (row → result, update dialog text, host-window launch), `desktop/03-host-window.png` |
| WIN-4 | New brand icons | PASS: the approved new N3b mark (not the old orange sunrise) appears on tray, taskbar/executable, window icon, Start-menu shortcut, installer (`SummriseSetup-2.2.0-canary.exe` properties) and landing favicon; the installer `.ico` (`device/installer/assets/summrise.ico`) carries the approved multi-sizes — 9 PNG entries 16/20/24/32/40/48/64/128/256 (evidence: `lf-evidence/brand/manifest.json`); the desktop `icon.ico`/`icon.png` carry the new mark; the old mark is absent from installer/desktop/console-page assets and landing assets; the live landing favicon at `$SITE` is the new hashed asset (record URL/hash; old asset 404), `node landing/check.mjs`, `node --test landing/check.test.mjs` and the landing layout gate pass, and the live landing page content/deploy state is recorded (working-tree copy updated; Lead owns deploy). | `desktop/04-icons/{tray,taskbar,window,installer}.png`, `desktop/04-icons.txt` (sizes/hashes, old-mark check), `release/landing-favicon.txt` (live headers/asset hashes, live page state), landing check/test/layout logs |

## I. Upgrades, migration, bridge and release

| ID | Requirement | Pass check (record actual output, not expectation) | Evidence under `$EV/` |
|---|---|---|---|
| UPG-1 | 9VH: 2.1.0 draft → 2.2.0 | Record before: installed version 2.1.0 draft, install path, data dir, old tray/icons, workspace/token/audit counts, absence of console service/process, presence of legacy `console.json`/console/task residue. Upgrade with the 2.2.0 canary installer/update per the release plan, preserving user data. PASS after: app/device reports 2.2.0 (file version, `/health.version`, About/tray); the main window opens the local origin without login and does not leak `console.saisi.online` (legacy `console.json`/hub-origin ignored/migrated); six tabs work; group join over the mesh works (`Group address` = host peer id and one-time code; or local-only if that is the plan); tray, titlebar and icons are the new ones; data is preserved or cleanly re-joined per `UPG-3`; no old 2.1.0 app/tray, console process or service remains; old shortcuts are replaced. | `upgrade/01-9vh-before.txt`, `upgrade/01-9vh-after.txt`, `upgrade/01-versions.txt`, installer/update log, screenshots |
| UPG-2 | 84T: 2.0.50 → 2.2.0 | Same before/after directly from 2.0.50 to 2.2.0 (not through 2.1.0): version, install path, data dir, local-only six tabs, group join over the mesh, tray/titlebar/icons; data preserved or cleanly joined per `UPG-3`; no old 2.0.50 Summrise service conflicts; mesh facts/workspace pin established after join; bridge health is covered by `UPG-4`. | `upgrade/02-84t-before.txt`, `upgrade/02-84t-after.txt`, `upgrade/02-versions.txt`, installer log, screenshots |
| UPG-3 | Workspace/token/audit retention or recorded clean join | Record the migration path chosen by the 2.2.0 plan and prove it: (a) *existing workspace becomes the first group* (the canary default: vm2's migrated 2.1.0 workspace) — pre/post control-store counts and hashes match the migration report; group name, tokens, grants, audit and epoch are retained; pre-upgrade audit rows appear in Fleet Activity; old tokens keep scope/epoch semantics (or are refused only by the documented epoch rule); no duplicate or stale member rows; old console sessions/data are archived, not imported; or (b) *clean join* — old local data stays intact outside the group, the new group contains only actually joined machines, and no stale rows are imported. Record the choice and who executed it (D3). | `upgrade/03-migration.txt` (before/after counts, report paths, audit-continuity sample, member rows), `upgrade/03-activity.png` |
| UPG-4 | 84T `work.saisi.online` bridge untouched | Snapshot 84T's bridge before upgrading: `C:\ProgramData\SummriseBridge\nginx\conf\bridge.conf`, `bridge.ps1`, scheduled task/process definition and tunnel command; probe `work.saisi.online`. After the upgrade and any reboot it caused, repeat. PASS: bridge config/scripts/nginx vhost hashes are unchanged; the ssh tunnel `-L 127.0.0.1:7738:...` is up and 7738 belongs to `ssh.exe`; `work.saisi.online` serves the expected response again (record status/body marker and any interruption window); no 2.2.0 install or console-retirement step edited the bridge; the `console.saisi.online` retirement did not touch `work.saisi.online`, `home.saisi.online`/DSH or its nginx/cloudflared configuration. | `bridge/01-before.txt` + `before.sha256`, `bridge/01-after.txt` + `after.sha256`, `bridge/01-diff.txt` (no bridge diff), `bridge/01-probe.txt`, `bridge/01-ps.txt` (listener/process/task facts) |
| UPG-5 | Windows lifecycle CI covers both upgrades | PASS: the `windows-latest` lifecycle job at the 2.2.0 candidate commit includes and passes `2.0.50 → 2.2.0` and `2.1.0 draft → 2.2.0` upgrade cases; record the run URL, commit, job conclusion and test names/lines. Linux `cargo test`/`xwin check` are not Windows execution proof. A real-machine upgrade (`UPG-1`/`UPG-2`) is still required. | `upgrade/04-lifecycle-ci.txt` (run URL/commit/job/test lines), `upgrade/04-windows-logs.txt` if available |
| UPG-6 | 2.2.0 identity and artifacts | PASS: installed binaries, installer object, desktop About/tray, `/health.version` and the release document all report 2.2.0; no 2.1.0 residue; the candidate artifact shape matches the approved plan (8 roles / 22 assets or a recorded approved variant: launch, device, helper, desktop, hub, broker, relay, setup + sidecars + release docs + `SHA256SUMS`/`READY`), contains no console/shell asset, `scripts/deploy/candidate-check.py` passes; the update source/pointer either offers 2.2.0 or the release plan records the canary as side-loaded with the pointer intentionally left at 2.0.50 (D2); no 2.1.0 artifact is current or offered. | `release/02-version-identity.txt`, `release/02-candidate-check.log`, `release/02-pointer.txt` |
| UPG-7 | Canary soak and low-load gates | PASS: the 2.2.0 canary runs through the release plan's soak window (record duration; the prior runbook's minimum is 60 min unless the plan records another), with no crash/restart loop, stable presence and healthy local + group services; the candidate-commit gate set ran at low load (record `load1` and evidence links) and passed; Windows lifecycle and real-machine results are recorded separately (`UPG-5`, `UPG-1`/`UPG-2`), and Linux-only gate results are not presented as Windows execution proof. | `release/03-soak.txt` (duration, load, restarts/errors, health checks, group presence), `release/03-gates.txt` (gate log links, `load1`) |

## v1 boundaries (accepted, not failures)

These are design §10 limits plus the v1 canary decisions recorded in `lf-group-contract.md` (v2
mesh group RPC), `lf-release-plan.md`, `docs/PRODUCT.md` and D1–D9. Record them in the sign-off;
they are not rows to fail. A row that depends on one of these records the observed limit/decision
in its evidence instead of pretending the capability exists.

- **No browser or phone operator page**, no read-only web view: the desktop shell's local page is the
  only operator UI.
- **One group host, one group per machine, no HA/multi-host/automatic transfer.** The host is a
  single point for group routing/MCP; while it is down local tabs keep working and Fleet errors
  (`OFF-*`). Backup/restore and host migration are operator tasks. One group per machine; several
  groups need separate hosts or a future change.
- **2.2.0 canary host packaging is limited to the converted vm2 host.** The existing 2.1.0 hub
  workspace on vm2 becomes the first group host (host device initial admin; existing device rows
  become members; tokens/grants/audit/epoch retained). On a plain install, `Create a group` returns
  409 `group_host_required` — fresh desktop host packaging (role.json + broker/relay install/service)
  is a carry-forward; `Create`/`Join` remain target product promises on the onboarding card, not a
  claim that a fresh install can host a group in this canary. Fresh-device enrollment is also a
  carry-forward: a device not already registered in the host workspace gets `not_enrolled`; 9VH and
  84T join with their existing device rows (confirm at window start).
- **Public console is transitional legacy until canary acceptance.** `console.saisi.online` and
  `mcp.saisi.online` may still resolve during the canary as legacy; the 2.2.0 candidate, page,
  desktop and group host never load or depend on them (`RET-4`). Teardown (`:443` default-deny
  guard first, then the console vhost/DNS) is a post-canary closeout recorded in the release
  record (`RET-1`, `D2`); the canary records the transitional state, not a silent removal.
- **Group control is mesh RPC, not a private HTTP API.** A member device dials the group host peer
  id (`GROUP_ADDR`, 64-hex `Group address`) over its existing mesh session; the host maps the
  mesh-authenticated peer id to a per-device role and answers. There is no private HTTP group API or
  control listener; the hub entry is loopback-only (`127.0.0.1:7736`: MCP doors, `/devices` preauth,
  `/health`; no operator page). The optional host-private `/mcp/all` listener is deferred/disabled
  in the default canary (`D4`); the local `/mcp/all` gateway is the AI-client path for group calls.
- **No control-fact auto-learn.** Control responses cannot set the group host address:
  auto-learning `host_peer_id` is replayable and stays disabled for 2.2.0. The group address
  (64-hex host peer id) is explicit configuration — entered in Join or seeded by the upgrade
  (`D1`, `GRP-2`).
- **Member page calls vs admin actions.** A group member's page calls (`/api/group/mcp` →
  `page:true`) carry member device authority and allow the destructive tools the Terminal, Files and
  Runs tabs need (`allow_destructive=true` for static registry tools; the v1 default is full
  local-operator page authority, with an optional future membership policy to narrow it). Admin role
  remains separate: token mint/reveal/revoke, join-code/enroll, admin-pairing issue, rename and
  remove are admin-only; pairing redeem is how an authenticated registered device becomes admin.
  Member page calls never carry an AI token or credential, and an AI token never grants page/admin
  authority.
- **Remote Terminal, Screen and large payloads in v1.** No remote SSE/stream relay: remote Terminal
  reads via `terminal.read` polling through `/api/group/mcp` (the page may try the retired stream
  route and fall back); record latency — no live stream is promised. Remote Screen
  (`screen.capture`/`browser.screenshot`), large files, large `runs.exec` output and large
  `terminal.read` bursts are limited by the 1 MiB mesh frame (closed `413`/payload error); remote
  Screen/large payloads are best-effort in v1 (S5 carry-forward). The local `/mcp/all` gateway
  and `/api/group/mcp` accept an 8 MiB HTTP body locally, but a group request frame over 1 MiB is
  refused with `413 payload_too_large` before dialing; large payloads use the host's local/self path
  or a future chunked op. Long remote `runs.exec` is bounded by the host→target answer wait (630 s
  call budget / 625 s dial wait; other calls 30/60 s and 25/55 s, landed in
  `device/device/src/entry/mcp/forward.rs`; record the actual bound). The remote Tools tab reads this machine's
  `tools/list` (remote plugin tools are not shown/callable); remote Files diff/End-record panel
  routes are local-only.
- **Tray tooltip group slot and shell affordances.** The tray's group slot is wired: the tray poll
  reads `GET /api/group/status`; `trayGroupFromStatus` (`device/desktop-electron/src/tray-menu.js`)
  formats `Group: <name>` when the machine is joined (including a cached unreachable host) and
  `Local` otherwise; the last good answer is kept on a failed read; the tooltip is
  `Summrise <version> · Group: <name>/Local · <state>`. WIN-2 records the actual tooltip on 9VH and
  84T both when local-only and when joined; real Windows tray behavior is still a canary observation
  (`D8`). `Check for updates…` is an informational setup-upgrade dialog (no network
  check/download); `New Browser Session…` opens a browser-session window through the 9444 door; the
  Browser/Harness host window opens via `--browser`/`--harness` (first or second instance) with no
  tray/menu row in the minimal tray.
- **OS-account and loopback security boundary.** The local OS account is the operator boundary; there
  is no per-user login or per-user role on a machine, and `member`/`admin` is a per-device group role
  (admin pairing is local-machine pairing, not sign-in). The loopback + Host + same-origin gate is a
  browser CSRF/DNS-rebinding boundary, not an OS-account boundary: any process under the operator's
  local account can forge `Origin`/`Sec-Fetch-Site` and call `/api/local/mcp`, `/api/group/mcp` or
  `/mcp/all`; a different local OS account/RDP user is not isolated, and AI token scope does not
  isolate AI clients from the local OS account. The local page must send anti-framing/no-store
  headers (`X-Frame-Options: DENY`, CSP `frame-ancestors 'none'`, `Cache-Control: no-store`; H2 must
  be fixed before the candidate — absence at `LOC-1`/`RET-5` is a FAIL). No public origin, cookie or
  login route is introduced for any of this.
- **Epoch/custody and B7.** B7 epoch rotation and custody stay a host-side ceremony; the page shows
  state read-only. No browser ceremony. If the canary waives a live rotation (`D5`), the waiver and
  stale-refusal test evidence are recorded; a silent PASS is not allowed.
- **Legacy data outside the migrated group is not imported**; new groups carry no stale or duplicate
  device rows; old console sessions are archived, not migrated; landing is optional distribution,
  not a runtime dependency; offline/side-loaded installs are supported; no vendor account or
  telemetry is required.
- **Windows is the shell and lifecycle target**; Linux/macOS keep native frames and do not reproduce
  the Windows tray; Linux-only runs are not Windows execution proof. The 84T `work.saisi.online`
  bridge and `home.saisi.online`/DSH are out of scope and must stay untouched.

**Not evidence:** the 2.1.0 draft or its evidence (including
`/mnt/build/lanes24/evidence/20261217T0500Z/`), the old hub-entry A–F acceptance, fixture-mode
scripts, slice-1 fixture screenshots/gate previews (`/mnt/build/lanes24/lf-evidence/fixture*`,
`local-gate-preview/`, `/mnt/build/lanes24/lf-fixture/`), jsdom/unit results for visual or window
behavior, and Linux-only runs for Windows behavior. Slice-1 and slice-2 reports/logs (local MCP, desktop, brand, mesh/group
and page evidence, `group_e2e`) and `device/console-page/web/scripts/gate-local.mjs` previews are
supporting evidence only, not installed-candidate real-machine evidence. Automated gates are supporting
evidence; the real-machine observation stands on its own.

## Sign-off

Fill `$EV/00-index.txt` row by row, then complete this summary. `PASS` requires every row PASS, or
an N/A on `MCP-4` under the recorded D4 decision; no other row may be N/A.

| Section | Rows | Verdict | Verifier |
|---|---|---|---|
| A. Local-only page and local MCP | 6 | | |
| B. Group create, join, info, lifecycle | 4 | | |
| C. Roles, pairing, presence | 4 | | |
| D. MCP doors | 6 | | |
| E. Host offline | 3 | | |
| F. Public console retirement | 6 | | |
| G. Page visual and IA | 4 | | |
| H. Windows desktop shell | 4 | | |
| I. Upgrades, migration, bridge, release | 7 | | |

Overall verdict is **PASS** only when all of these hold:

1. Every row is `PASS`, or `MCP-4` is `N/A` under the recorded `D4` decision; none is silently
   skipped.
2. The evidence matches the candidate identity in `00-header.txt`; no row was run on a different
   build.
3. `00-index.txt` cites only 2.2.0 evidence, and row `RET-6` shows the 2.1.0 draft and its evidence
   marked obsolete.
4. An independent reviewer (not the implementer) signed the `VIS-3` state matrix and sampled the
   evidence index, as required by the design §9 release hold.
5. The 2.2.0 release record links this evidence, the recorded v1 limits / waivers (including the
   `D1`/`D2`/`D4`/`D5`/`D8` decisions) and the rollback boundary.

## Decisions to fix before the run

Updated 2026-12-17 evening (task-94) from the v2 mesh contract, `lf-release-plan.md`, `docs/PRODUCT.md`
and the landed slice-1 shell. Items marked **open** still need the Lead/operator before the window;
items marked **decided** are the v1 canary default to record in `$EV/15-signoff/` (or the
appropriate evidence file).

| # | Decision | v1 canary position at 2026-12-17 evening | Rows affected |
|---|---|---|---|
| D1 | Group-host topology, create path and address configuration | **Decided/default:** `vm2` (`100.85.163.159`) is the converted first group host (existing 2.1.0 workspace becomes the first group; host device admin; existing device rows become members); 9VH and 84T join as existing device identities over the mesh (an unregistered device gets `not_enrolled`; fresh enrollment is a carry-forward). A plain install's `Create a group` returns 409 `group_host_required`; fresh desktop host packaging is a carry-forward. Create/Join remain target product promises. **Control-fact auto-learn of `host_peer_id` is replayable and stays disabled for 2.2.0:** the group address (64-hex host peer id) is explicit in the join/config or seeded by the upgrade. Re-survey the actual mapping/addresses and confirm the owner at window start; Lead should confirm the fresh-host limit acceptance (release plan §13 D6). **Before the first host boot:** confirm the 2.1.0 workspace's device rows are only the intended members (hub + 9VH + 84T) — migration promotes every device row to `Member`, so a stale/CPH/bridge row would become a member; back up and record the row list before/after. | RET-1, RET-2, GRP-1..4, UPG-1..6 |
| D2 | Update/release source; transitional `console.saisi.online` until canary acceptance | **Open (Lead/release):** the default canary is side-load/private distribution with the public pointer left at 2.0.50 (`lf-release-plan.md` §0/§11.2); the landing is distribution only (no runtime dependency). `console.saisi.online` and `mcp.saisi.online` remain transitional legacy only until canary acceptance; the 2.2.0 runtime never uses them, and teardown (`:443` default-deny guard first) is a post-canary closeout (`RET-1`). Confirm where 2.2.0 artifacts/pointer live, whether the pointer moves for 2.2.0, and the update source. Record actual in `UPG-6`/`RET-1`. | RET-1, UPG-6 |
| D3 | Migration path: existing workspace as first group vs clean join | **Default/confirm:** (a) the existing vm2 workspace becomes the first group (design §9, release plan); confirm with Lead and name the executor/evidence owner. (b) clean join is the fallback if migration is refused; record either way. | UPG-3, GRP-1 |
| D4 | Host private `/mcp/all` | **Decided/default: deferred/disabled** for the 2.2.0 canary per `lf-group-contract.md` v2 (the local `/mcp/all` gateway covers AI clients). `MCP-4` records `N/A` + the decision and proves no non-loopback `/mcp/all` listener; if Lead explicitly enables a private listener and it lands, test it instead. Record the Lead approval in `$EV/15-signoff/`. | MCP-4, RET-5 |
| D5 | Live B7 epoch rotation during acceptance | **Open:** default is no live rotation in the canary (release plan §13 D7 unless separately approved); if waived, record the waiver + stale-refusal test evidence (epoch-N refused at host and target; N+1 works). If approved, run the host-side ceremony and record the same evidence live. | MCP-5, MCP-3 |
| D6 | Member remote-machine policy | **Decided for v1 canary:** member page calls carry member device authority with destructive consent for the tools Terminal/Files/Runs need (`allow_destructive=true`, static registry tools; full local-operator page authority). Admin role stays separate for tokens, enroll/join codes, pairing issue, rename and remove; pairing redeem is how a member becomes admin. Optional membership policy/narrowing is follow-up. Record the policy and tool outcomes in `mcp/02-remote-page.txt`/`roles/01-matrix.txt`. | MCP-2, ROL-1, ROL-2 |
| D7 | Local-only MCP card placement | **Decided (slice 1, committed `d86a90e8`):** the local-only operator uses **avatar menu → MCP access** (`device/console-page/web/src/local/LocalApp.tsx`, `LocalGroup.tsx`; `docs/PRODUCT.md`); the joined operator uses Fleet → Access (same card with group context). `MCP-1` checks both; record card paths/labels. | MCP-1, LOC-2, VIS-3 |
| D8 | Tray tooltip group slot | **Landed (slice 2):** the tray poll reads `GET /api/group/status`; `trayGroupFromStatus` (`device/desktop-electron/src/tray-menu.js`) formats `Group: <name>` when joined (including cached unreachable) and `Local` otherwise; the last good answer is kept on a failed read; tooltip `Summrise <version> · Group: <name>/Local · <state>`; `test/tray-menu.test.mjs` pins the formatting and `npm test` is 231/231. **Canary check:** WIN-2 records the actual tooltip on 9VH/84T in both states; real Windows tray observation is required before claiming the group slot verified. If the candidate is not joined during the run, record `Local` only and do not claim the joined `Group` slot observed. | WIN-4, WIN-2 |
| D9 | Evidence root/owner, host-evidence copier, independent reviewer, sign-off date | **Open (Lead/operator):** assign the evidence owner, the person who copies host-side evidence into `$EV/host/`, the independent reviewer (not the implementer) for `VIS-3` and index sampling, and the sign-off date. Root layout stays `$EV=/mnt/build/lanes24/lf-evidence/2.2.0-<UTC>/`. | Sign-off, VIS-3 |

## Changelog

- **2026-12-17 (draft, acceptance-doc):** initial 44-row A–I acceptance checklist from design §9, the
  operator redirect and the page drawing; assumed a private host HTTP group entry and treated the
  host-private `/mcp/all` as an optional row (`MCP-4`).
- **2026-12-17 evening (task-94, acceptance-reconcile):** reconciled with the landed slice-1 shell
  (`POST /api/local/mcp`, local page, desktop tray/dialog/args, brand assets, landing audit), the v2
  mesh group-RPC contract (`lf-group-contract.md`), `lf-release-plan.md` and `docs/PRODUCT.md`.
  Updated: status (no row executed; fixture/unit evidence is supporting only); group control over
  mesh (host address = host peer id, no private HTTP group API, host entry loopback-only in `RET-2`,
  `HOST_ENTRY`/`GROUP_ADDR`, probes and listeners); vm2 converted first host and plain-install
  `group_host_required` limit (`GRP-1`, `GRP-2`, `LOC-4`, D1); host-private `/mcp/all` deferred
  (`MCP-4`, D4); local `/mcp/all` gateway details (`MCP-3`); member remote destructive policy and
  admin separation (`MCP-2`, `ROL-1`, D6); remote Terminal polling and 1 MiB mesh / timeout limits
  (`MCP-2`, v1 boundaries); tray tooltip `Local`-only (`WIN-2`, D8), `Check for updates…`
  informational dialog and host window via `--browser`/`--harness` (`WIN-3`); local-only MCP card in
  the avatar menu (`MCP-1`, D7); onboarding first-run vs Terminal (`LOC-1`/`LOC-5`); landing/console
  teardown checks (`:443` default-deny, `mcp.saisi.online`, `home.saisi.online`/DSH) in
  `RET-1`/`RET-5`; anti-framing headers and the loopback/OS-account caveat (`LOC-1`, `RET-5`,
  `MCP-6`, v1 boundaries); D1–D9 statuses. Row IDs, counts and the sign-off table are unchanged
  (44 rows A–I); no row is claimed PASS.
- **2026-12-17 evening (task-105, docs cleanup):** status set to the paused/re-plan truth (at that
  point slice 1 was uncommitted WIP; slice 2 paused WIP, not compiling, group-MCP hook absent; no
  row executed; link to the status doc); `LOC-3` allows the local-only
  `GET /api/group/status` membership probe and requires zero other group/fleet/audit/token/tool
  reads; v1 boundaries add the disabled control-fact auto-learn and the transitional
  `console.saisi.online`/`mcp.saisi.online` state; `RET-1` now checks no 2.2.0 dependency and the
  post-canary teardown plan instead of requiring teardown at canary entry; D1 adds the explicit
  group-address/auto-learn rule and existing-identity join, D2 records the transitional console,
  D8 records the `Local` placeholder; 44 rows and "not executed" unchanged.
- **2026-12-18 (slice 2 landed):** status header records slice 2 landed on `main` in the slice-2
  commits (group backend on the real mesh, mesh client-dial fix, page group contract, desktop tray
  group state, real-process `group_e2e` and test retirement) with no installed candidate yet;
  `LOC-4` records the page's `Group address` label and local IP:port refusal; `MCP-2` and the v1
  boundaries record the landed 30/60/630 s call budgets with 25/55/625 s answer waits and the 413
  pre-check for a group frame over 1 MiB; `WIN-2`/`D8` record the wired tray group slot
  (`GET /api/group/status`, `Group: <name>`/`Local`, keep-last on failed read) with real Windows
  observation still required at canary; status remains "no row executed", 44 rows A–I unchanged.
- **2026-12-18 (2.2.0 canary execution, partial; not signed off):** release `487308970` / tag
  `v2.2.0` (`b4bf79e1`) published with 22 assets (unsigned R1/D2) and pointer/mirror advanced (D3);
  vm2 is the group host and 9VH/84T joined group `Local` (hub admin, 9VH/84T members); hub
  `/api/group/status` reported `online:3 total:3` and a remote-MCP `runs.exec` on 84T returned
  `DESKTOP-84T3LIN` (`lf-evidence/2.2.0-acceptance/84t-remote-proof.json`). 84T's desktop had
  launched before join and kept first-run onboarding until restarted in RDP session 2; its page
  then showed "group host not answering" because the 2 s READ/HEARTBEAT budgets exceed the
  DERP-only 84T↔vm2 path. A temporary local broker on 84T plus an oracle STUN/UDP proxy path
  restored `reachable:true, online:3` (84T 1.4–1.9 s reads, one cold 2 s cached false; 9VH
  1.4–2.0 s; details status §2.2.2 and `84t-local-broker-oracle-path.md`). `work.saisi.online`'s
  MCP profile was moved to a new 84T→work tunnel and verified (`tools/list` 200; `work-mcp-fix.md`).
  `mirror-pointer.py` origin-cap bug (8 MiB prefix vs ~37 MiB device leaf) was fixed with a
  regression test and the 51-test deploy suite passes. Remaining defects: 2 s budgets (2.2.1),
  `last_version` staying `2.0.50`, desktop pre-join stale render, 84T Setup ACL/port override,
  oracle-forwarder target after hub restart. **No acceptance row is claimed PASS and sign-off is
  still open**; the full checklist execution remains the next step.
- **2026-12-18 ~14:40 CST (canary closeout probes; still not signed off):** 84T status 5 reads =
  2080 ms false, 2002 ms false, 1825/1521/1556 ms true 3/3; 9VH = 1934/1855/1456/1511 ms true,
  2002 ms false; 84T remote `runs.exec hostname` 200/228 ms `DESKTOP-84T3LIN`; transient group-MCP
  `503 unavailable` succeeded on retry (`host.facts`, and one earlier probe); 84T `POST
  /api/local/mcp` 403 without Origin and 200 `initialize` + `tools/list` with same-origin headers;
  `GET /` 200, 1,557,041 bytes, no console origin and no `Set-Cookie`, **but no `X-Frame-Options`,
  CSP `frame-ancestors 'none'` or `Cache-Control: no-store`** (O8; local router does not mount the
  entry `door` security-header middleware — a real gap for the anti-framing/no-store expectation).
  Closeout evidence: `lf-evidence/2.2.0-acceptance/canary-closeout.md`. Operator chose the fully
  hostless (decentralized) group architecture as the next design-and-review direction; no row is
  signed off and the 2 s-budget/`last_version`/desktop-stale/O8 fixes remain open.
