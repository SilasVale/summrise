# C3 follow-up: the loopback-only panel reads

Status: implemented. The note was written at `fe3622d5` (main merged) as a
design note only; branch `feat/c3-panel-principal` (worktree
`/home/zss/wt-c3-l3033`) now carries the gate (`5cce548a`) and its tests
(`925bf796`).

The three routes below are the panel reads the C3 slice did not touch: they
check the peer address and nothing else. This note asks whether they should
also require a credential, and if so which one.

## The routes today

| Route | Handler (`device/device/src/http.rs`) | Gate | Answers |
|---|---|---|---|
| `GET /api/panel` | `panel_snapshot` | loopback peer | release version/channel/sha256, pid, `data_dir`, the full state document, the bounded event tail, the update and forward event tails, `console_attempt` |
| `GET /api/panel/txns` | `panel_txns` | loopback peer | working-transaction count and cap, and each working record's id, state, purpose, session, author, retained flag |
| `GET /api/terminal` | `panel_terminal` | loopback peer | live terminal sessions: id, kind, shell, start time, holder, goal |

Every other panel route (terminal create/write/read/close/resize, browser,
files, workspace, ops, runs, session end, txn abort, enroll, `/ops/frames`,
`/journal/read`) now runs `panel_authorized_or_principal` after C3.

## Who reads them

- `GET /api/panel`: the `swap_ingest` integration test
  (`device/device/tests/swap_ingest.rs`); operators and scripts with `curl`.
  No JavaScript in the tree fetches it: the panel page renders its facts
  server-side from the same sources (`panel/facts.rs`), and the Electron
  legacy panel that `program-ledger.md` records as its old reader is not in
  the current tree.
- `GET /api/panel/txns`: no client in the tree. The Activity page's abort form
  posts to `/api/panel/txns/:id/abort`, a different route; only the http tests
  read the list.
- `GET /api/terminal`: `panel-terminal.js` (`attachExisting`), which already
  sends `x-summrise-panel` on every call, token-gated or not.

## What loopback-only defends, and what it does not

The listener binds `127.0.0.1` (`loopback_addr`), and each handler checks the
`ConnectInfo` peer. The public entry door is a separate, explicit route matrix
(`entry/door.rs`): it mounts `/events`, `/ops/frames`, `/terminal/.../stream`
and `/activity/shot/...`, not these paths, so a remote caller cannot reach them
through it. What remains in reach:

| Caller | Can reach? | Can read today? | Panel token stops it? | C1 principal stops it? |
|---|---|---|---|---|
| Remote client | no (not mounted on the entry door) | - | - | - |
| Cross-site page, no rebinding | sends a simple GET, cannot read the JSON (no CORS) | no | n/a | n/a |
| Cross-site page, DNS rebinding | yes: peer is loopback, and the loopback listener has no Host allowlist (the public entry door does, `entry/headers.rs::host_gate`) | yes | no: it can read `/panel`, which serves the token | yes |
| Another local user or process | yes | yes | no: `/panel` is loopback-only and serves the token | yes |
| Same-user malware | yes | yes | no | no (it can read `<data>` directly) |

The state document, `<install>`/`<data>` paths, forward history, transaction
purposes and terminal goals are all owner-level detail. Note that
`GET /api/panel` serves the same state document `/api/state` protects with the
install token: it is a second, token-less door on that document.

## What a gate would actually buy

- **Panel token.** Cheap but weak: `/panel` is unauthenticated on loopback, so
  any caller that can reach these routes can also read the token. It stops a
  cross-site request that can send but not read, which is the threat
  `panel_authorized`'s own comment names. It does not stop a local process or
  a rebinding page.
- **C1 principal.** A real cryptographic credential, but no panel client can
  present one: the panel page has no console session to mint an assertion
  from, and `GET /api/terminal` is fetched by that page. The flag is also off
  by default. Requiring it would break the terminal list and needs a new
  assertion source on the page - out of scope for a read-only cleanup.

The mitigation that actually addresses the browser case is a Host allowlist
on the loopback listener (`127.0.0.1[:port]`, `localhost[:port]`, `[::1]`):
the entry door already has one (`entry/headers.rs::host_gate`), and applying
the same check to the loopback surface is independent of these routes and
keeps every current client working.

## If a gate were added: cost and trade-offs

- `GET /api/terminal`: zero client migration (the only client already sends
  the token). Tests need the token in their requests.
- `GET /api/panel/txns`: zero client migration; tests only.
- `GET /api/panel`: the `swap_ingest` test must obtain the token (it can read
  it from `/panel`'s meta tag, as the panel tests do). No production client
  breaks. `curl` diagnostics gain one step: scrape `/panel` for the token
  first.
- All three: a token gate makes the routes consistent with their siblings but
  must not be sold as a confidentiality boundary while `/panel` stays open.
  It also does not change the second-user story, which the product does not
  claim (`docs/design/v1-release-notes.md`, "Known boundaries").

## Recommendation

1. Add the panel-token gate to all three (`panel_authorized_or_principal` is
   not needed; `panel_authorized` suffices until a panel client can hold a
   principal). It costs no client migration and removes the inconsistency.
2. Do not require the C1 principal on these routes. The principal work stays
   on the mutating routes C3 covered; a panel-page assertion source is a
   separate design.
3. Treat the token as hygiene, not a boundary: the browser-rebinding hole is
   closed by a Host allowlist, not by these gates, and multi-user isolation is
   not a product claim.
4. If `GET /api/panel` is deliberately kept as an open diagnostics surface,
   record that choice where the release notes already discuss it rather than
   leaving it implicit.
