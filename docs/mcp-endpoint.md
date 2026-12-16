# `mcp.saisi.online`: a public MCP door, and nothing else

> **Status: live, 2026-11-04; door owner changed in S5 P3 (2026-12-16).** One hostname for MCP
> clients, reachable from anywhere, while the operator page stays on the tailnet at
> `console.saisi.online`. The three `/mcp*` doors are the **hub entry's**
> (`device/device/src/entry/mcp/`: `/mcp`, `/mcp/:device`, `/mcp/all`); the console mounts no
> `/mcp*` row since S5 P3 (see [CONSOLE-ROUTES.md](CONSOLE-ROUTES.md)). The origin below is the
> pre-cutover deployment record; moving the public edge to the hub entry is C5e's deploy handoff.

A client configures it exactly as the console's Connect sheet prints:

```yaml
- id: mcp-summrise
  name: '@deepseek-ai/dsh-mcp-client'
  config:
    serverName: summrise
    transport: streamable-http
    url: https://mcp.saisi.online/mcp/<device_id>   # or /mcp/all for the fleet
    headers:
      Authorization: Bearer <secret>
```

The token is a workspace MCP token minted by the control role; moving the endpoint does not change it.

## What carries it

| piece | value |
|---|---|
| DNS | `CNAME mcp.saisi.online → f27ca571-….cfargotunnel.com`, **proxied** (Cloudflare terminates TLS) |
| tunnel ingress | `mcp.saisi.online → https://100.85.163.159` with `noTLSVerify: true` (self-signed origin) |
| origin (pre-P3 record) | nginx `mcp-saisi.conf` on 100.85.163.159:443 → `http://100.74.250.98:19000` (the console; `/mcp*` now belongs to the hub entry) |
| exposed paths | `^~ /mcp` only; everything else is `404` |

A proxied A record to the tailnet address is refused by Cloudflare (`9003: Target 100.85.163.159 is
not allowed for a proxied record`), which is also what a proxied record to any private IP produces at
the edge — the 1002 the operator saw. The CNAME-to-tunnel form is the supported one.

## Why the origin is nginx and not the console

The console resolves an operator only from a console session (an explicit `/auth` or `/join`
exchange) or from an entry principal the entry verified. A request header never becomes an
identity: `Cf-Access-Jwt-Assertion`, `x-forwarded-user` and the other edge headers are inert, so a
request that names itself is anonymous (`401`) wherever it arrives from. The nginx front still
terminates TLS and exposes only `/mcp`; the hub entry's MCP doors are the same `/mcp*` paths and
bearer checks, with no console relay in front of them. A tunnel pointed straight at the console
would expose every console route on that name.

## The checks that define "working"

```
GET  https://mcp.saisi.online/               -> 404   (no operator UI on this name)
GET  https://mcp.saisi.online/fleet          -> 404
POST https://mcp.saisi.online/mcp/<id>       -> 401   {"error":"unauthorized"}
POST https://mcp.saisi.online/mcp/all        -> 401
GET  https://console.saisi.online/           -> 200   (unchanged)
```

`401` is the door's own JSON: it proves the path reaches the MCP door and that a credential is
required. Since S5 P3 the console role answers those two `POST` paths with `404`; the checks above
are against the hub entry that owns `/mcp*` (the edge cutover is C5e's).

## What a client sees behind the door

The door is transport only; the interface is `docs/CONNECT-MCP.md`. Three behaviors are worth knowing
from here, all answered by the hub-entry MCP door around the device's own MCP server:

- On `/mcp/all`, `device` may be omitted when the token reaches exactly one machine; zero or several
  refuse with HTTP 400 / `-32602` naming the candidates.
- `tools/list` accepts `params.capability` or `params.capabilities` to trim the list by capability
  group; an unknown group is a `-32602` naming the groups the endpoint advertises.
- A bare `runs.exec` (no `session`, no `txn`) rides a one-shot transaction and its answer carries
  `txn`, `session` and `auto: true`; a `txn_ended` refusal carries `next` naming `txn.begin`.

For example, a token that reaches one machine needs no `device` argument at all:

```bash
curl -sS -X POST "https://mcp.saisi.online/mcp/all" \
  -H "authorization: Bearer srm_…" \
  -H 'content-type: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"host.facts","arguments":{}}}'
```

and a trimmed list is one extra param:

```bash
curl -sS -X POST "https://mcp.saisi.online/mcp/all" \
  -H "authorization: Bearer srm_…" \
  -H 'content-type: application/json' \
  -d '{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{"capability":"memory"}}'
```

## Renewal and residual risk

- The origin certificate is **self-signed** (`~/.config/dsh-tls-mcp`, expires 2029-02-06) and is only
  ever seen by cloudflared, which ignores it (`noTLSVerify`). The browser sees Cloudflare's.
- Since C5c-4 the console no longer trusts `X-Forwarded-User` from any peer (and no longer reads
  Access/trusted-proxy headers); an operator identity comes only from an explicit session or the
  entry's verified principal. The public door still terminates TLS at the edge; the hub entry's
  own host/hygiene/security layers are the origin's defense.
