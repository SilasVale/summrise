# Architecture

The engineering map of the hub: what runs, what owns what, and where it lives. The product
statement is [PRODUCT.md](PRODUCT.md); the design record is [design/](design/) and the
decision records are [superpowers/specs/](superpowers/specs/). This page was moved out of
`README.md` so the README can stay a product front page.

## The hub

The hub is the device runtime:

- **`summrise-device`** advertises the built-in capabilities (terminal, files, browser, runs, screen,
  host, and the rest in `device/core/src/registry.rs`), executes their tools, writes the audit row and
  serves MCP over loopback and the console channel with one authorization check. It also hosts
  plugins: each installed plugin is an MCP server child process, and its tools are advertised behind
  the same endpoint as `<namespace>.<tool>`, under the same token and in the same record.
- **`summrise-launch`** starts, restarts, updates and repairs the app. It is the only process that
  writes `<install>/summrise-device.exe`, so an update cannot race the process it replaces.
- **`summrise-console`** is the window and the door: it enrolls devices, serves the operator page,
  proxies MCP to each device, mints tokens, and reads each device's live tool list for the page. It
  does not execute tools and does not own plugin state.
- **`summrise-shell`** is the tray process in the user's session: the icon, the console window, and
  the helper the device calls to launch Chrome or capture that session's screen.

## The console

The console has four global destinations and a workspace for the selected machine:

| Destination | What it is |
|---|---|
| **Overview** | The fleet at a glance: machine status, today's activity and access to the selected machine. |
| **Machines** | The fleet list, machine selection and **Add a machine**. |
| **Activity** | The record: every call, its sentence, its device and its result; a row opens the evidence behind it. |
| **Access** | **Endpoint**, **Clients** and **Tokens** for connecting clients and managing their credentials. |
| **Device** | The selected machine's workspace: **Overview** · Terminal · Screen · Files · Runs · **Tools** · Memory · Machine · **Events**. **Tools** is the whole catalogue — built-in and plugin, grouped by capability — with the plugin list as a section of the same page. |

**Connect a client** is also a quick sheet with **Endpoint**, **Clients** and **Tokens**. It opens
from Overview, Device and the account menu. The account menu holds the console version, the console
URL, the docs link, Tokens and sign out.

Behind the page, the console owns one local workspace - the tenancy unit that owns its devices,
tokens and sessions. `workspace.json` persists its id and name, a principal count, explicit device
grants and an optional policy. The policy is `Open` (the single-owner default: a same-workspace
member may call every service) or `Strict` (the multi-principal default: a call needs an explicit
grant); the profile in force is an admin's explicit choice when set, else one principal is Open and
more than one is Strict, and a cross-workspace target is refused under both. The aggregate MCP door
checks the profile after resolving the target and refuses `-32001` with a `workspace_policy_denied`
audit row; the admin-only policy and grant setters write `workspace.policy` and `workspace.grant`
rows (#192).

A device announces the services it offers on its channel: its status frame carries an optional,
versioned registration of at most 64 validated names. The console keeps them in an in-memory
directory keyed by workspace and device id, bounded to 64 names per device and 4096 in total, and
drops a row once the channel is no longer online - a registration is the device's whole claim, so a
reconnect that offers less keeps nothing old (#185, #189). A service name resolves the aggregate MCP
`device` argument inside one workspace only: exact device id first, then a unique device name, then
a unique service; several machines offering the name are refused as ambiguous rather than guessed,
and the token's allow-list narrows the matches first (#190). The fleet list and the page's device
picker draw the same names under each machine (#191).

The page is its own role. `summrise-console-page` serves the committed `dist/index.html` and icon by
default; `SUMMRISE_CONSOLE_PAGE_DIR` points it at a runtime directory instead, stamped with the same
version and ops mode. A UI change deploys without rebuilding or restarting the console, and an
unreadable configured directory is an error at request time, never a silent fallback (#178).

## The MCP interface

The console carries one MCP endpoint per device (`/mcp/<device-id>`) and one aggregate endpoint
(`/mcp/all`) for a token spanning several; `docs/mcp-endpoint.md` covers the public door and
`docs/CONNECT-MCP.md` is the client's long form. Both routes speak MCP `2025-06-18` over
streamable HTTP, answer JSON, and forward each call to the device's own MCP server. Around that
forwarding the console shapes the interface:

- The aggregate route injects the `device` argument into every tool schema and marks it optional
  only when the token reaches exactly one registered machine; an omitted value defaults to that
  machine, and zero or several refuse with `-32602` naming the candidates (#173).
- `tools/list` on either route may be trimmed with `params.capability` / `params.capabilities`
  (a tool's group is its name before the first dot). The console answers the filter before the
  grant allow-list, and an unknown group is a `-32602` naming the advertised groups (#182).
- The aggregate list advertises a stable flattened alias beside each dotted tool name
  (`runs_exec` beside `runs.exec`). A call naming the alias is rewritten only when the credential
  does not permit the name exactly and exactly one permitted tool flattens to it; the device
  accepts the alias too, and the audit keeps the real name (#177).
- A client's bare `runs.exec` (no `session`, no `txn`) rides a one-shot session-bound transaction
  the console opens and ends under the caller's grant; the answer carries `txn`, `session` and
  `auto: true` (#176).
- A refusal carries `next` (`error.data.next`, or `structuredContent.next` for a tool-level
  error) naming the next call: `txn_ended` names `txn.begin`, and `session_required` names
  `terminal.create` (#175).

## Repository layout

```
device/
  core/              pure decisions: the state document, grants, sessions, the registry, the plugin manifest
  protocol/          the wire types shared by the device, console and plugin host
  record/            the record: one SQLite database per process, a row per event, one sequence
  bus/               the record's change feed: envelopes, sequence, replay-then-live subscription
  launch/            the supervisor and the only writer of the app binary
  device/            the app: capabilities, local HTTP/MCP, the console channel, the plugin host
  console/           the window: operator sessions, enrollment, tokens, the device channel, audit, React page
  console-page/      the page role: the built page, its assets, and the live event stream
  console-logic/     the console page's decisions, in Rust
  mesh/              the device-to-device mesh: pinned QUIC identities, frames, a signed rendezvous
  release/           the signed release document, channels, revocation lists, the signer
  plugin-host/       one MCP child per plugin, one lifecycle and one log
  plugin-sdk/        Rust client for the per-plugin capability broker
  kiln/              Summrise-owned remote compile orchestration
  shell/             the tray icon and window: one process, the system's WebView2, the console page
  ui/                the design tokens both surfaces render through
  winsec/            the DACL the device's files live under on Windows
  winsys/            the Windows calls safe crates cannot make
  activity-contract/ versioned activity schemas and fixtures (data, not a crate)
  run-limits/        the run-limit contract data
  desktop-electron/  the legacy Electron local surface (tray, window, menu, browser host)
  installer/         the Windows installer (NSIS)
examples/
  plugins/hello/     the reference plugin: an MCP server in one PowerShell file
  plugins/kiln/      an optional example that compiles plugins
landing/             the public page, English and Chinese, checked by landing/check.mjs
```

## The console's URLs

The destination is the fragment. A reload keeps it, and the selected machine is stored separately:

```
#home                      #machines                  #activity
#access                    #device/overview           #device/terminal
#device/screen             #device/files              #device/runs
#device/tools              #device/tools/<tool>       #device/memory
#device/machine            #run/<device-id>/<run-id>
```

`#home` remains the address for **Overview**. The previous shell's fragments keep working as aliases:
`#terminal`, `#screen`, `#files`, `#runs`, `#system` and `#audit` open the matching section or
destination; `#devices` opens Overview. `#capabilities`, `#capabilities/<tool>` and `#plugins` open
**Device → Tools** when a machine is selected, or Overview when none is selected. There is one
navigation; the old names are bookmarks, not a second rail.

## Console HTTP routes

The console serves one HTTP surface from two roles: the control role in
`device/console/src/http.rs` and the page role in `device/console-page/src/lib.rs`. The complete
table — 55 method+path pairs, each with its auth class, purpose and response shape, grouped by
area, plus every public route and its justification (including the intentional unauthenticated
diagnostic exemption `/ops/health`) — is [CONSOLE-ROUTES.md](CONSOLE-ROUTES.md). The router is the
contract; that page is the map, kept in step with it.

## Looking at the page without a live console

The screenshot harness serves the built file from loopback, answers the JSON routes with fixtures,
and captures the destinations and the Device workspace in light and dark:

```bash
cd device/console/web
node scripts/screenshot.mjs r13
```

The gallery is `/tmp/console-react-shot/r13/index.html`.

## Where things are

- `docs/RELEASE.md` — how a release is published, deployed and verified against the world.
- `docs/superpowers/specs/` — the designs and decisions, including the ones that were reversed.
- `device/console/web/` — the React page and its screenshot harness; the built `dist/index.html` is
  committed and embedded in the console binary.
- `device/device/src/panel.rs` — the device's own panel, rendered in Rust from the same design tokens.
- `docs/OPERATIONS.md` — build, test, install, update and onboarding commands.
