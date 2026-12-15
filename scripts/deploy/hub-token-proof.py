#!/usr/bin/env python3
"""Prove a client token still works against a hub origin (existing-token proof, B3/B4).

Sends one JSON-RPC `tools/call` (`host.facts`) to `<origin>/mcp/<device-id>` (or `/mcp/all` with
`--aggregate`), authenticating with a `Bearer` token read from a file (or an environment variable;
never from argv). The token is never printed, put in argv, or written to the evidence file; only the
HTTP status and a summary of the JSON-RPC result are recorded. The same script works against the
old console (D0/rollback evidence), the hub loopback entry (`--origin http://127.0.0.1:7736
--host-header console.saisi.online`), and the public origin.

Usage:
  hub-token-proof.py --origin https://console.saisi.online --token-file PATH --device-id HEX \
      [--out evidence.json] [--host-header HOST] [--timeout 30] [--tool host.facts]

  hub-token-proof.py --origin ... --token-env SUMMRISE_TOKEN --aggregate ...

Exit codes: 0 token accepted (HTTP 200 + JSON-RPC result without error), 1 refused/failed, 2 usage/IO.
"""
from __future__ import annotations

import argparse
import datetime
import json
import os
import re
import sys
import urllib.error
import urllib.request
from pathlib import Path


def utc_now():
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def fail(msg, code=1):
    print(f"hub-token-proof: {msg}", file=sys.stderr)
    return code


def summarize_result(result):
    """Describe a JSON-RPC result without echoing it (host.facts is not a secret, but keep evidence small)."""
    if not isinstance(result, dict):
        return {"type": type(result).__name__}
    out = {"keys": sorted(result.keys())}
    if isinstance(result.get("content"), list):
        out["content_types"] = [c.get("type") if isinstance(c, dict) else type(c).__name__ for c in result["content"]]
        texts = [c.get("text", "") for c in result["content"] if isinstance(c, dict) and isinstance(c.get("text"), str)]
        out["text_bytes"] = sum(len(t.encode("utf-8")) for t in texts)
    out["is_error"] = bool(result.get("isError")) if "isError" in result else None
    return out


def write_out(path, doc):
    if not path:
        return
    p = Path(path)
    p.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    fd, tmp = None, None
    try:
        import tempfile
        fd, tmp = tempfile.mkstemp(prefix=".token-proof.", dir=str(p.parent))
        os.write(fd, (json.dumps(doc, indent=2) + "\n").encode("utf-8"))
        os.fchmod(fd, 0o600)
        os.close(fd)
        os.replace(tmp, p)
    except OSError as exc:
        if fd is not None:
            try:
                os.close(fd)
            except OSError:
                pass
        print(f"hub-token-proof: warning: could not write {path}: {exc}", file=sys.stderr)


def main(argv):
    ap = argparse.ArgumentParser(prog="hub-token-proof.py", description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--origin", required=True, help="origin URL, e.g. https://console.saisi.online")
    src = ap.add_mutually_exclusive_group(required=True)
    src.add_argument("--token-file", help="file holding the srm_ token (0600; never printed)")
    src.add_argument("--token-env", help="environment variable holding the token (never argv)")
    target = ap.add_mutually_exclusive_group(required=True)
    target.add_argument("--device-id", help="target device id (64 hex) for /mcp/<id>")
    target.add_argument("--aggregate", action="store_true", help="use /mcp/all (fleet token)")
    ap.add_argument("--host-header", default=None, help="Host header override (loopback hub entry)")
    ap.add_argument("--tool", default="host.facts")
    ap.add_argument("--timeout", type=float, default=30.0)
    ap.add_argument("--out", default=None)
    args = ap.parse_args(argv)

    if args.token_file:
        try:
            token = Path(args.token_file).read_text(encoding="utf-8").strip()
        except OSError as exc:
            return fail(f"cannot read token file: {exc}", 2)
        token_source = "file"
    else:
        token = os.environ.get(args.token_env, "").strip()
        token_source = f"env:{args.token_env}"
    if not token:
        return fail("token is empty", 2)
    if any(ch.isspace() for ch in token):
        return fail("token contains whitespace", 2)

    origin = args.origin.rstrip("/")
    if not re.match(r"^https?://", origin):
        return fail("--origin must be http(s)://…", 2)
    if args.aggregate:
        route = "/mcp/all"
    else:
        if not re.match(r"^[A-Za-z0-9._-]+$", args.device_id or ""):
            return fail("--device-id must be a simple id (hex/url-safe)", 2)
        route = "/mcp/" + args.device_id
    url = origin + route
    body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                       "params": {"name": args.tool, "arguments": {}}}).encode("utf-8")
    headers = {"Content-Type": "application/json", "Accept": "application/json",
               "Authorization": f"Bearer {token}"}
    if args.host_header:
        headers["Host"] = args.host_header
    req = urllib.request.Request(url, data=body, headers=headers, method="POST")

    status = None
    raw = b""
    transport_error = None
    try:
        with urllib.request.urlopen(req, timeout=args.timeout) as resp:
            status = resp.status
            raw = resp.read(1 << 20)
    except urllib.error.HTTPError as exc:
        status = exc.code
        try:
            raw = exc.read(1 << 16)
        except Exception:
            raw = b""
    except Exception as exc:  # URLError, timeout, TLS
        transport_error = f"{type(exc).__name__}: {exc}"

    doc = {
        "schema": 1,
        "tool": "hub-token-proof",
        "at": utc_now(),
        "origin": origin,
        "route": route,
        "host_header": args.host_header,
        "token_source": token_source,
        "rpc_tool": args.tool,
        "http_status": status,
        "ok": False,
        "jsonrpc_error": None,
        "result_summary": None,
        "transport_error": transport_error,
    }
    if transport_error:
        write_out(args.out, doc)
        return fail(f"transport error: {transport_error}")
    if status != 200:
        snippet = raw[:300].decode("utf-8", "replace")
        # The server does not echo credentials; still, keep evidence to a short bounded body.
        doc["body_excerpt"] = snippet
        write_out(args.out, doc)
        return fail(f"HTTP {status} from {origin}{route} (token refused or route closed)")
    try:
        payload = json.loads(raw.decode("utf-8"))
    except Exception as exc:
        doc["body_excerpt"] = raw[:300].decode("utf-8", "replace")
        write_out(args.out, doc)
        return fail(f"HTTP 200 but the body is not JSON: {exc}")
    if not isinstance(payload, dict):
        write_out(args.out, doc)
        return fail("HTTP 200 but the JSON-RPC body is not an object")
    if payload.get("error") is not None:
        err = payload["error"]
        doc["jsonrpc_error"] = err.get("message") if isinstance(err, dict) else str(err)[:200]
        write_out(args.out, doc)
        return fail(f"JSON-RPC error: {doc['jsonrpc_error']}")
    result = payload.get("result")
    if result is None:
        write_out(args.out, doc)
        return fail("HTTP 200 but the JSON-RPC response has no result")
    if isinstance(result, dict) and result.get("isError") is True:
        doc["result_summary"] = summarize_result(result)
        write_out(args.out, doc)
        return fail("JSON-RPC result is an error (isError=true)")
    doc["ok"] = True
    doc["result_summary"] = summarize_result(result)
    write_out(args.out, doc)
    print(f"hub-token-proof: OK token accepted at {origin}{route} (HTTP 200, tools/call {args.tool}, "
          f"isError={doc['result_summary'].get('is_error')}); token never printed")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
