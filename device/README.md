# The device runtime

The two-runtime architecture is implemented here through the phase-5 cutover: the supervisor, the
app, the capability layer and the update path. The legacy `agent/` tree is gone. The current
architecture is the local-first page and the hostless group (cutover executed 2026-12-20); the
current map is [docs/ARCHITECTURE.md](../docs/ARCHITECTURE.md) and the design rationale is
[docs/MASTER-DESIGN.md](../docs/MASTER-DESIGN.md). The current release is
[docs/RELEASE.md](../docs/RELEASE.md).

The workspace has twenty-two members (`device/Cargo.toml`), six of which own decisions and files:

| crate | what it owns | what it may write |
|---|---|---|
| `core` | every decision that is a value (state schema, `authorize`, session transitions, grants, the registry) | nothing — no I/O |
| `release` | the signed release document and its channels; **the one update decision** (`select`); the offline `summrise-release sign` tool | nothing at runtime |
| `launch` | the app binary and its baseline; the SCM service; the swap; the repair log | `<install>/summrise-device.exe`, `<install>/baseline/{current,previous,pending}/*`, `<install>/versions/<version>/*`, `<install>/current.txt`, `<install>/previous.txt`, `<install>/swap.result.json`, `<install>/repair.log`, `<data>/token`, `<data>/console.json` (the deployment link: mesh facts and shared root; legacy name), `<data>/launcher.pid`, `<data>/app.pid` |
| `device` | the running app: sessions, HTTP/MCP, the mesh transport, the group host's audit index (S4b), update staging | `<data>/state.json`, `<data>/device.lock`, `<data>/device.pid`, `<data>/identity.key`, `<data>/console-token.json` (boot credential; legacy filename kept), `<data>/console.json` (deployment link: legacy name; mesh facts), `<install>/summrise-device.new.exe`, `<install>/summrise-device.new.json`, `<install>/versions/<version>/*` (the versioned stage), `<install>/swap.request.json`, `<data>/events.jsonl`, `<data>/audit.db` (the group host's audit index when this device is the group host; 8 MiB record, no import), `<data>/memory.jsonl`, `<data>/runs.jsonl`, `<data>/known_hosts.json`, `<data>/monitors.json`, `<data>/workspace/` |
| `control` | the hub role's control stores and in-process router: workspace, devices, tokens, grants and pre-auth enrollment (the console service and its crate retired in C5e) | `<data>/control/` (`workspace.json`, `devices.json`, `tokens.json`, `codes.json`, `join-codes.json`, `connections.json`, `peer-revocations.json`) |
| `mesh` | the broker/relay library and its two binaries | nothing under the device's install or data directory |

The other members are libraries and surfaces: `protocol` (the wire), `record` and `bus` (the record
and its change feed), `console-page` (the embedded static page role), `plugin-host` and `plugin-sdk` (the plugin
subsystem), `kiln` (remote compile), `helper` (`summrise-helper.exe`, the Electron-owned native
child), `desktop-electron` (the Electron desktop shell: local-page window, native Windows titlebar,
minimal tray, helper host, browser sessions), `ui` (the design tokens), `winsec` and `winsys` (the Windows platform),
`ops` (`summrise-ops.exe` and the `summrise_ops` library: the native Windows operations — Task Scheduler COM,
SCM services, certificate/WinTrust, ACLs, processes, WinHTTP — shared by the installer, the launcher and the
device; it names no workspace crate),
`summrise-shell-policy` and `summrise-url-policy` (Rust decisions compiled to committed wasm and
consumed by `device/desktop-electron`; their Rust tests are the decisions' record), and `xtask`
(the build and contract commands).

`console-logic` is not a member: it has its own manifest (`device/console-logic/Cargo.toml`) and
holds the local page's pure decisions, built to wasm for `device/console-page/web`.

The 2.1.0 draft/tag is held and obsolete (never published; do not reuse); the local-first/group
architecture ships as **2.2.0** (canary first; 2.0.50 is the last published release). Current
release status and tooling state are in [docs/RELEASE.md](../docs/RELEASE.md); the 2.2.0 release
shape and the build/finalize procedures are pending the 2.2.0 release plan, and the old 2.1.0
release/M6 procedures are historical (git history). The `release` crate owns the role model and
signed document.

**The two one-writer rules are the design.** Only the serving `device` app writes the state document
(the stager writes files, never the document); only `launch` writes the app binary. If a change needs
a second writer, the design is wrong, not the rule.

The capability registry declares **57 tools** across fourteen capabilities: `files`, `memory`,
`terminal` (PTY, SSH and serial behind `terminal.create`), `browser`, `monitor`, `runs`, `system`,
`host`, `screen`, `forward`, `state`, `journal`, `plugins` and `txn`.

The baseline is three generation directories, never a flat pair:

```text
<install>\baseline\current\   summrise-device.exe + baseline.json   the pair that boots
<install>\baseline\previous\  summrise-device.exe + baseline.json   the pair a failed update returns to
<install>\baseline\pending\   summrise-device.exe + baseline.json   staged, not yet proven by health
```

## Run it

The full local sweep over every workspace member. CI's `device` job runs an explicit `-p` list
instead (`.github/workflows/ci.yml`), so this is wider than CI and heavier on a small machine; for
the CI-equal gate run `scripts/check.sh` from the repository root.

```bash
cd device
cargo test --workspace          # the Linux suite; the Windows lifecycle test is a no-op here
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check

cargo xwin check --target x86_64-pc-windows-msvc --workspace --all-targets
cargo xwin clippy --target x86_64-pc-windows-msvc --workspace --all-targets -- -D warnings
```

The Windows lane (`device (the Windows lifecycle)` in `ci.yml`) is the acceptance test: it builds with
**two distinct fixture keys**, runs `summrise-launch run`, kills the supervisor (the child must die
with it), deletes the app binary (the launcher restores it from the baseline), stages a validly signed
broken update (the swap rolls back byte-identically), and installs/starts/stops/deletes the service.
Every test that needs the real SCM service, or a different build (the unkeyed rebuild), is `#[ignore]`d
and run by exact name from its own CI step: the `sc.exe` service mode, the product installer's
baseline seed, the launcher-key-signed seed with a **release-key** refusal (the two-key seam), the
token mint plus its `sc qfailure` restart-policy assertion, and the placeholder-key refusal. A skipped
step therefore fails the job rather than passing it.

## Install, migrate and supervise

`summrise-launch --install-service` gives an install its first bootable generation **before** it
registers anything:

1. `baseline\current\` is already a complete pair (sidecar parses, binary hashes to it) — leave it
   alone;
2. the pre-generation flat pair `baseline\summrise-device.exe` + `baseline\summrise-device.json`
   exists — copy both into `current\`, renaming the sidecar to `baseline.json`, and verify the sha;
3. otherwise seed `current\` from the installer's `<install>\summrise-device.exe` plus the sidecar
   passed with `--seed-sidecar <path>`, verifying the signature with the embedded **launcher** key
   and the binary's sha256.

If none of the three is possible the installer exits non-zero and registers nothing. An install that
started a service into `NeedsHuman` would be an install that reported success and served nothing.

There is one supervisor per install. `run` and the service both take a `Global\` named mutex keyed by
a digest of the install path; a second supervisor exits non-zero and names the install instead of
racing the first one through the swap transaction. The mutex name lives in the global namespace, so a
supervisor started from a non-elevated prompt needs the privilege the service already has
(Administrator or SYSTEM).

There is also one **serving app** per data directory. Before its first read or write of
`state.json`, `summrise-device` takes an advisory lock on `<data>/device.lock` (`flock` on Unix,
`LockFileEx` on Windows, through `std::fs::File::try_lock`) and records its pid in `<data>/device.pid`
(the pid record is diagnostic, never the lock: a Windows lock is mandatory, so the refused process
could not read the locked file's own bytes). A second `run` on the same `<data>` exits non-zero and
names the data directory and the holder's pid instead of racing the first process's read-modify-write
of the document. The kernel releases the lock when the holder exits, including on a crash, so a stale
pid cannot keep the next start out. The hidden `--stage` and `--check-update` modes are short-lived
helpers, not the serving app, so they may run beside the service — the canary update path depends on
that.

The launcher starts the child with `--install`, `--data`, `--port`, `--token-file` and the three
release facts from the booted baseline sidecar: `--release-version`, `--release-sha` and
`--release-channel`. The app records those facts in `state.json` and `/api/health` instead of
re-deriving a version (or a constant channel) from its own compile time.

## Joining a group (group backend paused WIP)

**Retired by the 2026-12-17 local-first design:** the `--enroll <hub-entry-url>` path registered a
device through the retired public hub entry (`POST <entry>/devices`) and persisted the hub entry
origin in `<data>/console.json`. There is no public hub entry or operator page any more, so no
`<hub-entry-url>` enrollment is current.

**State and confirmed 2.2.0 canary scope (2026-12-17 ~22:00 CST):** the group backend
(`device/device/src/group/**`, `http/src/group.rs`, `http/src/group_client.rs`, the mesh group
frames) is preserved WIP on `wip/lf-snapshot-20261217`, not on `main`; it was not compiling at the
pause, and no group suite is green — no real
join works yet. For the canary the host is `vm2`, migrated from the 2.1.0 hub to the private group
host with a loopback-only listener; the existing `DESKTOP-9VH92BJ` (9VH) and
`DESKTOP-84T3LIN` (84T) join as existing workspace devices with their existing identity
(`DESKTOP-CPH4KB2` stays untouched; 84T's `work.saisi.online` bridge is not touched); a fresh
device cannot enrol yet (`not_enrolled`); desktop **Create a group** is deferred and a plain
install answers `409 group_host_required`; the group address is explicit (an upgrade-seeded host
peer id or the operator-entered address), not auto-learned — control-fact auto-learn of
`host_peer_id` is replayable and must stay disabled for 2.2.0; host-private `/mcp/all` is
deferred. The join runs over the operator's private network and enrols the device with the group
host; the local page's `Join a group` is the entry. The exact CLI, request path, credential files
(the WIP writes `group-client.json` and migrates the legacy deployment link), labels and restart
behaviour are unsettled — no flag is invented here, and do not invent an `--enroll`.

The legacy on-disk names (`<data>/console.json`, `<data>/console-token.json`) remain part of the
existing on-disk contract for now; `<data>/identity.key` is still the device's mesh identity (see
"Not here yet").

## The deployment link (`console.json`)

A supervised app cannot be given its remote flags on its command line: the SCM starts a fixed argv.
The launcher therefore persists them as `<data>/console.json` (mode 0600 on Unix, written
atomically), and the join/enrollment merge writes the mesh facts into the same file rather than
replacing it. S5 P4 retired the device→console link and its flags, and C5e deleted the console
crate while keeping the on-disk names (`console.json`, `console-token.json`) for the
legacy backup and rollback contract. **Group backend (paused WIP):** the file keeps its legacy
name and carries the mesh facts; the group's own facts are added by the join flow when it lands. The old
hub-origin `url` member (and the retired console members `token_file`/`allow_plaintext`) is not part
of the local-first link; the example below shows the mesh facts only:

```json
{
  "mesh_broker": "https://broker.example.test:8443",
  "mesh_broker_pin": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
  "mesh_relay": "127.0.0.1:9000",
  "mesh_stun": "203.0.113.10:3478"
}
```

Every field is optional, and an absent one is **omitted**, never written as `null`: a mesh-only
install writes `mesh_broker` and `mesh_relay`, and an install with neither writes no file at all.
The retired console members (`token_file`, `allow_plaintext`) and the old hub-origin `url` are not
written by the join/enrollment flow or the launcher; an old link that carries them still loads (they
are ignored). A relay or a STUN reflector
without a broker is refused: the relay is the floor a rendezvous leads to, and a reflection is an
address the rendezvous publishes. The launcher checks the broker is an `http://` or `https://`
`host:port` origin, the relay and STUN reflector are `host:port` addresses, and the pin facts agree
with the scheme (`https` needs a pin, a plaintext broker refuses one, a next pin needs a current
one) before writing them, so a supervised install does not register a service that can only fail at
startup. It passes none of those facts to the child. The enrollment merge preserves `mesh_stun` when it
merges the deployment link, and a launcher rewrite that names the mesh but not a reflector, pin or
next pin carries the installed one forward, so a broker/relay update cannot silently disable the
direct path or lock a TLS client out.

The file (and the command line) can also carry the set form: `mesh_brokers` and `mesh_relays` are
comma-separated. A legacy single `mesh_broker`/`mesh_relay` is the one-element set; when both forms are
present they must name the same single endpoint, because an older binary reads only the legacy member.
A broker entry is `<origin>[#pin=<64 lowercase hex>]`: the pin travels with its endpoint, is required
on `https` and refused on `http`.

Every broker in the set is spoken to. The session publishes its registration at all of them (at join
and on every refresh), unions their lookup answers (deduped by kind and address, primary order first,
capped at `MAX_CANDIDATES`), leaves the same signed relay note at each, and polls every inbox. One
broker down does not fail a join, lookup, relay request or poll: a failed endpoint is backed off for
1 s..30 s and tried again later, never removed. A join fails only when no broker takes the
registration, and a session whose brokers are all down keeps serving direct connections. Each broker
keeps its own table, so one peer occupies one slot per broker.

A relay entry is a `host:port` socket address, and the relay set is ordered. A connect probes the
entries from its cursor with a bounded TCP connect, leaves **one** signed note naming the first
reachable relay, and pairs there; a failed pairing advances the cursor to the next entry. The relay
choice travels inside the signed session id (`<32 hex>@<relay>`), so the requester's key
authenticates it: a target refuses a relay it does not configure (one typed log line, no dial)
instead of dialing outside its operator's set. The relay stays opaque — no relay identity or pin is
added, and the peers still pin each other inside the splice.

Both ends of a pair must configure the same relay set. With drifted sets the target can refuse the
note and the dialer sees its request expire; there is no negotiation. Mixed fleets: an old requester
sends no suffix and a new target meets it at the primary relay; a new requester and an old target
work while the primary relay is reachable, because the probe tries the primary first and the old
target ignores the suffix, pairing on the primary under the whole string as the name.
`SUMMRISE_C2_RELAY_SET=0` restores the legacy random session id and the primary relay; nothing is
deleted.

Resolution is per feature, and the order is **flag → environment → file**:

| feature | flag | environment |
|---|---|---|
| mesh | `--mesh-broker` + `--mesh-relay` (optional `--mesh-stun`), or the sets `--mesh-brokers` + `--mesh-relays` | `SUMMRISE_MESH_BROKER` + `SUMMRISE_MESH_RELAY` (optional `SUMMRISE_MESH_STUN`), or `SUMMRISE_MESH_BROKERS` + `SUMMRISE_MESH_RELAYS` |

The retired console link flags (`--console-url`, `--console-token-file`) and environment variables
(`SUMMRISE_CONSOLE_URL`, `SUMMRISE_CONSOLE_TOKEN_FILE`) are unknown arguments/variables now; the
deployment link's old hub-origin `url` is not a runtime origin, and the enrollment credential is read
from `<data>/console-token.json` directly at boot (no flag, no env, no `SUMMRISE_NODE`).

`--mesh-stun <addr>` makes the join ask a STUN reflector on the same UDP socket QUIC will own, before
the endpoint is built: a NAT mapping belongs to that socket's 5-tuple, so a reflection asked on a
separate socket would name a port QUIC is not listening on. An unspecified bind (`0.0.0.0` or
`[::]`) is never a candidate: with `--mesh-stun` the reflected address is the published candidate;
if the reflector is silent, the join falls back to the local address the kernel would use to reach
it, with the QUIC socket's own port. A reflector that is silent, dead or malformed is one log line
— it costs the direct path, not the session. Naming a reflector also moves the mesh socket off
loopback (it binds `0.0.0.0:0`), because a loopback-bound socket's reflection is `127.0.0.1` and no
other machine can use it; without `--mesh-stun` the socket stays on `127.0.0.1:0` and a peer
elsewhere uses the relay floor.

The app reads the file at start **only** for a feature whose own flag and environment are both
absent: a mesh flag never grafts the file's relay, reflector or pins onto the broker the operator
named. The link's `url` is read as the hub origin (never dialed); the legacy console link flags
named. The link's old hub-origin `url` is not a runtime origin (never dialed); the legacy console
link flags and environment variables are unknown arguments now. When the file is absent, the mesh
stays off and no origin is recorded.
An unreadable link, one that is group/world-readable (it names mesh trust facts), one that names a
relay/reflector with no broker, and one that names no fact at all are each a startup error naming
the file — not a device that quietly serves without a mesh. Re-running `--install-service` without
the flags leaves an existing link in place; removing the file is how the operator disarms it.

The same boundary decides which broker URLs are accepted: a plaintext `http://` broker must be a
loopback or private/tailnet address literal (or `localhost`), because the rendezvous is unauthenticated
plaintext; a public plaintext broker is a startup refusal. A host name is refused for plaintext because
its address is not known before it is resolved. `https://` brokers need a pin (in the URL as
`#pin=<64 hex>`, or in the configured trust) and are dialed over TLS 1.3 with that pin as the only
trust anchor: it is checked against the broker certificate's Ed25519 subject public key, with no
CA store, hostname check or expiry.

The broker itself (`summrise-broker`) listens on loopback by default (`127.0.0.1:0`, an ephemeral
port). While it is plaintext, it refuses a bind outside the local boundary: loopback, RFC 1918
private, link-local, IPv6 unique-local (`fc00::/7`) and the IPv4 shared range `100.64.0.0/10` (a
tailnet) are accepted; the wildcard, multicast, documentation ranges and public addresses exit 2
before the socket is bound. `--allow-public-bind` overrides that refusal for a plaintext broker
behind a TLS terminator and prints a warning naming the plaintext control plane. A tailnet bind is
already WireGuard-encrypted; loopback is not user-scoped.

`--tls-identity <path>` serves HTTPS (TLS 1.3) instead, and a public bind is then allowed because
the control plane is no longer plaintext. `--init-identity <path>` mints an identity (never
overwriting an existing file) and prints its pin; `--print-pin --tls-identity <path>` prints an
existing pin and binds nothing. The pin is the broker's Ed25519 public key (64 lowercase hex), and
a client pins that key instead of trusting a CA, a hostname or an expiry. Serving still prints
exactly one line on stdout, the bound address; TLS facts and the pin go to stderr. The group host's
control role and the mesh client both accept a pinned `https://` broker and dial it over TLS; the plaintext
loopback/tailnet broker stays the default and the rollback. A client of a pinned `https://` broker
uses no CA store and no hostname check: a certificate that does not carry the pin fails the
handshake as a typed pin mismatch, and a TLS failure never retries plaintext.

The mesh broker hop is the one TLS boundary phase 2b adds. What each hop trusts:

| Hop | Terminates at | Observer sees | Protected by |
|---|---|---|---|
| operator -> local page | local device loopback | page and local APIs | loopback + same-origin gate (no operator token; the local OS account is the operator) |
| group device -> group host | group host private listener | group control and group MCP | paused WIP: target is mesh RPC + device credential over the operator's private network; loopback-only host listener |
| group host -> broker | broker | broker metadata | **broker TLS + pinned broker key** |
| device -> broker | broker | broker metadata | **broker TLS + pinned broker key** |
| peer -> peer | each peer | frames | self-signed cert pinned to peer id + challenge/exporter hello |
| peer -> relay | relay process | session id, ciphertext lengths | peer TLS pinned end-to-end inside the splice |
| device -> STUN | reflector | source address | none (spoofable = DoS only) |
| AI client -> local `/mcp` | device loopback | calls | install token (current) |
| AI client -> local `/mcp/all` | device loopback, gateway to the group host | group tool calls | fleet token; canary target, paused WIP — not usable |

The pin authenticates the broker only. It does not authenticate clients, hide metadata from the
broker host, or rate-limit `/lookup`; the relay and the STUN reflector stay untrusted/public.

## Health is readiness, not liveness

`GET /api/health` re-reads `<data>/state.json` on every probe:

- readable document (an absent one is a fresh document, not a failure) → `200
  {"status":"ok","version":"<release>","channel":"<stable|canary>","pid":<pid>}`;
- unreadable document (torn, or a schema this build cannot parse) → `503
  {"status":"degraded","reason":"state: <error>"}`.

The app's own watchdog and the launcher's two swap probes require a 200 whose body says
`"status":"ok"`; anything else is a failed probe, and two consecutive failures make the app exit so
the supervisor restarts it. A device that cannot read its own state document is therefore not healthy,
and it recovers without a restart the moment the document is replaced.

## The local page (`GET /`)

The device runtime serves the React page on this machine's local origin
`http://127.0.0.1:<device-port>/`; the Electron main window loads only that origin. There is no
login, no operator token entry, no `/auth`, `/next` or `/logout`, and no operator session cookie:
the loopback listener and the same-origin gate are the operator proof, and the local OS account is
the operator boundary. The page's six Machine tabs call `POST /api/local/mcp` with a raw JSON-RPC
body on loopback (no token); when the machine has joined a group, group data and remote machine
calls go through the local group proxy (`/api/group/*`), and fleet reads exist only then. The
local-first page is landed and committed with slice 1 (`d86a90e8`); its group views render from the
proxy contract against fixtures, and the real group backend — including the
`/api/group/*` routes — is paused WIP and not live.

The current AI-client door is the local `POST /mcp` with the install token (`<data>/token`, this
machine). The group `POST /mcp/all` with a fleet token — each tool call naming its `device` — is a
**2.2.0 canary target and paused WIP, not usable at the pause**: the local gateway and the host
contract disagree and the group MCP hook (`entry/mcp/group.rs`) is absent, so the host answers
`mcp_unavailable`. Group tokens are AI-client credentials, never an operator sign-in; they are
intended to be minted and revoked in Fleet → Access (admin) once the group backend lands. The
local page's **MCP access** card (in the avatar menu; also Fleet → Access when joined) shows this
machine's `/mcp` endpoint, install-token path and copyable client configuration. The old
Connect-a-client / Clients-and-tokens sheet, the hub-entry `/mcp/<device-id>` door and the public
`/mcp/all` are retired. [`docs/CONNECT-MCP.md`](../docs/CONNECT-MCP.md) is the client contract.

### Historical (before 2026-11-04): the maud page at `/`

The section below describes the server-rendered page that `console/src/page.html` used to be. That
file is no longer in the tree: the React page above replaced it on 2026-11-04. Kept as the record of
what the old page did.

The console served one page at `/`: `console/src/page.html`, embedded with `include_str!` so the
binary carried its own UI and there was no build step. Its CSS and JavaScript were inline and it used
no framework.

The page asked for the operator token, exchanged it at `POST /auth`, and kept the session token in a
JavaScript variable. Nothing was written to browser storage; a comment in the page said the token
stays in memory, and the integration test asserted the page contains no token and no storage call.

It listed `GET /devices` with `last_seen_ms` rendered as an age, built a grant form from a hardcoded
list of the registry's 28 tool names (then the whole registry; it now declares 57, `POST /grants`),
called `state.get` through `POST /mcp` with that grant and pretty-printed the answer, and showed the
newest 20 lines of `GET /audit?limit=20`. The page's tool list was compared with
`summrise_core::registry` by a test, and every path in its route table was probed against the router,
so a renamed tool or a missing route failed CI rather than a browser.

The hub-entry page described above was itself retired by the 2026-12-17 local-first architecture;
the local page at the device's own origin is the only operator surface.

### Looking at it without a release

The current local-origin real-browser gate is `npm run gate:local` in
`device/console-page/web` (`scripts/gate-local.mjs`, wired into `package.json` and CI's
`console-web` job). Its five fixture legs pass on the 19:35 dist; its `real` leg (`--device-bin`,
a real local-role device) and a joined-group fixture are pending. It drives the committed
`dist/index.html` in real Chromium behind a gate-owned loopback fixture and writes screenshots
plus `evidence.json` to `LOCAL_GATE_ROOT` (default
`/mnt/build/lanes24/lf-evidence/local-gate/` on the build host). The old page gates
(the sign-in/old-page gates, the a11y/keyboard scripts and the old screenshot tooling) were
removed from `device/console-page/web/scripts/` in the 2026-12-17 cleanup; they are in git history
only, targeted the retired sign-in or the old five-surface page, and must not be resurrected. The
current visual evidence is the fixture capture (20 PNGs at
1200×800 and 760 narrow, under `/mnt/build/lanes24/lf-evidence/fixture/`) and the `gate-local`
screenshots; the destination set and widths, and a replacement screenshot tool, are still to be
wired into `docs/PRODUCT.md` rule 11.

## Reading a device's state

The local page reads a device's state through the local page MCP (`POST /api/local/mcp`) with the
`state.get` tool; there is no grant or operator token on that loopback path. The `state.get` tool
(capability `state`, non-destructive) returns the same document `/api/state` would answer plus
`health` — `status` (`ok` or `degraded`), the release `version`, the serving `pid`, and `poisoned`,
which is `true` when `state.json` cannot be read. A poisoned document is a successful call with
`state: null`, `health.status: "degraded"`, `health.poisoned: true` and a `reason` naming the parse
error, so the page can show the failure instead of rendering the device as offline. Local calls
audit at the local device; group reads go through the group host and the target device (group
backend paused WIP).

## Updates

The stager writes files; the app writes the document; the launcher installs. `--stage` and
`--check-update` verify the release and write it to the layout the install uses — the flat staged pair
and `<install>/swap.request.json` without `<install>/current.txt`, or
`<install>/versions/<version>/` (the exe plus its signed `summrise-device.json`) with it, where the
stager then runs the launcher's `--apply` so the new version is serving when the command returns. Both
modes **never write `state.json`**, so they can run while the service serves (and even against a
read-only document). `--check-update` **reads** it for the installed version and the rollback memory;
it refuses (exit 2) when there is no state document to read rather than treating the memory as empty
(a document that exists but cannot be parsed is a failed attempt, exit 1). `--stage` reads it only when `--data` is given: a digest in `rolled_back` is refused (exit 4)
unless `--force-reinstall <sha256>` names exactly that digest, and the override is appended to
`<data>/events.jsonl` before staging. Without `--data`, `--stage` cannot see the memory and stages —
the guard is opt-in by naming the state document, and the mode's help says so.

On a pre-versioned install the serving app reads the request at start and every second
(`SWAP_POLL_INTERVAL`; the supervisor consumes the request on its own two-second poll) and records
`update.phase = "staged"` / `update.to`. A request naming a version the document already records is
not recorded again, so a lingering request cannot flip a finished update back to `staged`. On a
versioned install the scheduled check stages into `versions/<version>/`, runs the launcher's
`--install-version`, and exits under its supervisor so the new pointer is started; a directory that
already holds different bytes is never overwritten, and a failed health probe leaves `current.txt`
where it was and keeps the staged directory for inspection.

The same poll folds `<install>/swap.result.json` into `update.outcome` / `update.lastResultAtMs` and
`lastVerdict` (`updated to X`, `rolled back from X`, `repaired from baseline`, or `refused: …`).
`lastResultAtMs` is what makes that idempotent across restarts; a genuine repair is also in
`<install>/repair.log`, and its event is `repaired_from_baseline` in `<data>/events.jsonl`.

Every start also rewrites the release facts from the booted sidecar: `install.version`,
`baseline.{version,sha256}` and `install.channel`. A device updated to a canary build therefore
records `install.channel = "canary"` (and `/api/health` says `"channel":"canary"`), and a restart
under a stable sidecar records `stable` again — the channel is a fact, not a constant.

`summrise-release::select` is the **only** update decision:

- a **stable** device refuses a **canary** document;
- a **canary** device accepts both channels;
- a version **older** than the installed one is a downgrade (exit 4);
- a version **equal** to the installed one is `UpToDate`: `--check-update` writes no swap request,
  changes nothing, prints `up_to_date <version>` and exits **0**, so re-running a check is a safe,
  successful no-op.

`summrise-device --check-update` exits 0 for `applied` or `up_to_date`, 3 for `rolled_back`, 4 for a
refused document, a remembered digest, or a refused swap, 1 for a failed attempt, and 2 for a usage
error (including a state document it cannot read). A rolled-back artifact is refused by digest, not by
version: the same version rebuilt with a different digest is allowed. The operator-only
`summrise-launch --apply` is the last resort: a digest this device rolled back is named in a warning
and audited as `operator_apply_rolled_back` in `<data>/events.jsonl`, and the transaction continues.

## Signing keys are compile-time

Three public keys are embedded; each fails closed on the all-zero placeholder. The launcher and
release keys have no runtime override. The control grant key (env name `SUMMRISE_CONSOLE_GRANT_KEY`
kept) is the compile-time **build pin** for the workspace root: a hub role may name a configured root anchor (`--root-public-key-file`
or `role.json` `control.root_public_key_file`) which wins over the build pin and is cross-checked
with it (`root_anchor_mismatch`); a placeholder build plus a configured anchor is allowed.

| build variable | embedded in | verifies |
|---|---|---|
| `SUMMRISE_LAUNCHER_PUBKEY` | `summrise-launch` | the seed sidecar and the baseline generation — the launcher is never replaced by an update, so changing this key is a full-reinstall boundary |
| `SUMMRISE_RELEASE_PUBKEY` | `summrise-device` **and** `summrise-launch` | every `release.json` (policy and artifact signature) and the staged `<install>\summrise-device.new.json` the launcher checks before a swap |
| `SUMMRISE_CONSOLE_GRANT_KEY` | `summrise-device` | the workspace root anchor for assertions, grants, routes, revocations, enrollment credentials and subkey certificates (the **public** key is compiled in; the root seed stays on the holder's offline medium) |

A release document signed with the release key cannot seed the baseline, and a sidecar signed with
the launcher key cannot be applied as an update. That split is the point of the first two keys.

## Hub role and custody

A device with `<data>/role.json` `"role": "hub"` is its group's control authority: it opens the
hosted control store under `<data>/control` (epoch subkey only), serves the **private group host**
(group registry, membership, roles, tokens, grants, audit, epoch custody, presence, the MCP router
and the broker/relay roles; no operator page and no public listener), and keeps no root seed. The
private listener is loopback-only; the group control/MCP doors are paused WIP and not live (no
`entry/mcp/group.rs` hook; the host answers `mcp_unavailable`; the group backend was not compiling
at the pause). The public `console.saisi.online` entry is retired. `device/device/src/hub.rs` opens the role before
anything binds; `ceremony.rs` is the one-shot CLI (`--subkey-init`, `--sign-subkey`,
`--control-bump-epoch`); `control_broadcast.rs` delivers signed epoch facts over the mesh to
registered nodes (M5 P7) where the node's admission confirms the pin as `Admitted::Control` without
an answer or refusal audit row. The old `entry/browser/door.rs` browser call door retired with the
hub-entry page.

The operator procedure — root-anchor precedence, custody files (`secrets/epoch-N.seed` +
`epoch-N.cert.json`, 7-day certificates), rotation (`restart, not hot reload`), the rollback
boundary and T0/M4b semantics (root-signed subkey certificates do not move T0) — is
[docs/OPERATIONS.md](../docs/OPERATIONS.md#the-hub-role-and-key-custody).

## Not here yet

- **The broker is plaintext by default.** `summrise-broker` speaks HTTP unless it is given
  `--tls-identity`, and a plaintext bind outside
  loopback/private/link-local/unique-local/tailnet needs `--allow-public-bind` and a TLS
  terminator. With `--tls-identity` the broker serves TLS 1.3 and a public bind needs no
  override; clients pin its key and dial `https://` with no CA fallback. The pinned TLS client is
  wired: the group host's control role and the mesh client accept `https://` broker URLs that name the
  broker's key, and refuse one that does not.
- **The mesh has no separate operator surface.** A device joins the mesh when `--mesh-broker` is
  configured, serves the same MCP frame the group host routes, and writes `<data>/identity.key` as
  its peer id. Mesh readiness reporting and peer dials for group reads (events, journal, fleet) move
  to the private group host; their routes are pending the group backend (paused WIP). There is no
  console WebSocket.
- **A reflection is a hypothesis, not a guaranteed path.** `--mesh-stun` publishes the address the
  reflector saw on the socket QUIC owns; whether a direct path opens still depends on both peers'
  NATs (a per-destination NAT only forwards an inbound datagram from a source it has a mapping for),
  and the relay floor remains the fallback. The STUN exchange is one request with a two-second
  deadline at join time, never a per-connection cost.
- The local page reads this machine's state through the local page MCP (`POST /api/local/mcp`) with
  the `state.get` tool (see “Reading a device's state”); adding a separate hub state route would be
  a second data path and a second thing to authorize. Group reads go through the group host and the
  local `/api/group/*` proxy (group backend paused WIP). The old hub-entry route table
  `device/device/src/entry/routes/matrix.rs` and its page/login routes retired with the hub entry
  (git history); the group host's device-authenticated reads are pending the group backend.
- The group host does not generate the device's identity: the device still loads or mints
  `<data>/identity.key`, which is also its mesh peer id. The retired `--enroll` path and its
  hand-registration rule are replaced by the group join flow (group backend paused WIP).
- ~~`agent/` is untouched.~~ The legacy `agent/` tree was deleted at the phase-5 cutover.
