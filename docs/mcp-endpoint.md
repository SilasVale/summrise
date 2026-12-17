# MCP doors: local `/mcp`, local `/mcp/all`, and the retired `mcp.saisi.online`

> **Status (2026-12-17 ~22:00 CST).** The local door `POST /mcp` with the install token and the
> page bridge `POST /api/local/mcp` are current and committed with slice 1 (`d86a90e8`). The local
> `/mcp/all` gateway is a **2.2.0 canary target** and preserved WIP on
> `wip/lf-snapshot-20261217` (not on `main`) — not usable. The public `mcp.saisi.online` door is
> **retired** and kept only as transitional legacy until the canary proves. The same holds for
> `console.saisi.online`. Current state:
> [the status document](design/2026-12-17-local-first-status.md); client configuration:
> [`CONNECT-MCP.md`](CONNECT-MCP.md).

The local-first architecture has **no public MCP origin**. A client on a Summrise machine calls a
localhost endpoint on that machine; a client elsewhere may later reach the group host over the
operator's own private network. `mcp.saisi.online` is not part of either path.

## The doors today

| Path | Where | Credential | Status |
|---|---|---|---|
| `POST /mcp` | local device `http://127.0.0.1:<port>/mcp` | device install token (`<data>/token`) | **current** |
| `POST /api/local/mcp` | local device, same-origin page | none (loopback + same-origin gate) | **current**; the page's six Machine tabs |
| `POST /mcp/all` | local device gateway → mesh → group host MCP router | fleet token (`srm_…`) | **canary target**; paused WIP, not usable |
| `POST /mcp/all`, `POST /mcp/:device` | group host private listener | fleet token / short-lived grant | **deferred** for the canary; private listener loopback-only |
| `POST https://mcp.saisi.online/mcp/<device_id>`, `/mcp/all` | old public edge → hub entry | old hub-entry grant or `srm_…` token | **retired**; transitional legacy hostname only |
| `POST https://console.saisi.online/mcp/...` | old public console/hub-entry origin | old hub-entry grant or token | **retired**; transitional legacy origin only |

No public MCP origin is promised or required, and the 2.2.0 canary makes no nginx vhost change for
MCP. The host-private `/mcp/all` is deferred; the default is the localhost gateway on a Summrise
machine.

## Local `/mcp` — the current door

`POST http://127.0.0.1:<port>/mcp` on the machine itself, with
`Authorization: Bearer <the 64 hex characters in <data>/token>`:

- It is the device's own MCP surface: 57 built-in tools plus every running plugin's tools, MCP
  `2025-06-18`, JSON answers (no SSE), no `Mcp-Session-Id`.
- The listener is loopback-only. A request without the install token is `401`; the body cap is
  8 MiB. The token is the machine owner's credential, not a page login, and is never printed by
  the page, audit or logs.
- The page's **MCP access** card shows the endpoint, the install-token path and a client
  configuration. The full client contract is [`CONNECT-MCP.md`](CONNECT-MCP.md).

A minimal check from the machine:

```bash
TOKEN="$(cat <data>/token)"
curl -sS -X POST http://127.0.0.1:<port>/mcp \
  -H "authorization: Bearer $TOKEN" \
  -H 'content-type: application/json' \
  -H 'accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}'
```

`<port>` is the value in `<data>\device.port` (`18090` on the published 2.0.50 canary builds;
compiled default `7737`).

## Local `/mcp/all` — canary target, paused WIP

The target is one endpoint per joined machine: `POST http://127.0.0.1:<port>/mcp/all` with a
fleet token, forwarding over the device's mesh session to the group host's MCP router; the target
is chosen by the required `device` argument and the host routes the call to that machine. This is
**not usable**:

- the group backend is preserved WIP on `wip/lf-snapshot-20261217`, not on `main`; it was not
  compiling at the pause and no group suite is green;
- the group MCP hook (`entry/mcp/group.rs`) is absent and the host answers `mcp_unavailable`;
- the gateway sends aggregate calls without `device` while the host requires it, so real calls
  fail `400 invalid_request` before the hook;
- the 1 MiB mesh frame limit is not yet mapped to `413`, and page remote MCP through the host's
  loopback `/mcp/:device` (a host-minted short-lived grant) is not wired or proven.

Do not configure `/mcp/all` in a client, and do not treat the group page's token controls as
working, until the group backend lands and is verified. The target contract and the preserved
`/mcp/all` behavior are in [`CONNECT-MCP.md`](CONNECT-MCP.md#the-group-doors-paused-wip-canary-target);
the open must-fixes are in the status document.

## Retired: the public door (`mcp.saisi.online`)

`mcp.saisi.online` used to be a public MCP hostname: Cloudflare tunnel → nginx → the hub entry's
`/mcp*` doors, while the operator page lived at `console.saisi.online`. Both are retired by the
2026-12-17 local-first design. At the pause the DNS records and vhosts remain only as
**transitional legacy** until the 2.2.0 canary proves; teardown follows the canary (with the
`:443` default-deny guard first). They are not part of the product, no new configuration should
point at them, and no client should be configured with their old URLs, grants or hub-entry tokens.

The old public-door mechanics — Cloudflare tunnel/CNAME, the self-signed origin certificate, the
noTLSVerify ingress, the `/mcp*`-only nginx vhost, the `401`/`404` probe matrix, the hub-entry
grant and token model — are historical (git history). [`CONNECT-MCP.md`](CONNECT-MCP.md#legacy-and-retired)
summarizes what retired; the old public edge is not a runbook for the current system.

## Checks that define "working"

For the current local door, on the machine:

```bash
# no bearer -> 401 before the body is read
curl -s -o /dev/null -w '%{http_code}\n' -X POST http://127.0.0.1:<port>/mcp \
  -H 'content-type: application/json' -d '{"jsonrpc":"2.0","id":1,"method":"tools/list"}'

# with the install token -> tools/list answers the live catalogue
TOKEN="$(cat <data>/token)"
curl -sS -X POST http://127.0.0.1:<port>/mcp \
  -H "authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}'
```

The local page must load on `http://127.0.0.1:<port>/` with no `console.saisi.online` request and
no sign-in; the page bridge is exercised by `npm run gate:local` in `device/console-page/web`
(5 fixture legs pass on the 19:35 dist; wired into `package.json` and CI's `console-web` job; the
real-device leg and a joined-group fixture are pending). Group checks — local `/mcp/all` with a
fleet token reaching a selected machine, host
and target audit rows, stale-epoch refusal, and the private host door — are pending the group
backend; the acceptance items are in
[`design/2026-12-17-local-first-acceptance.md`](design/2026-12-17-local-first-acceptance.md).
