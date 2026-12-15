#!/usr/bin/env python3
"""Loopback HTTP fixture for scripts/deploy tests. Never binds anything but 127.0.0.1:0.

Modes:
  health  dynamic /health from --state-file ("version|role|scope|status" rewritten per request);
          used to fake a systemd restart for deploy-hub.sh tests.
  hub     approximates the hub entry at the public origin (and loopback with --host-header):
          /health, /session, /, /fleet, /tokens, /workspace, /members, /mcp/<id>, /mcp/all,
          /auth, /installer*, /ops/*, /peer/resolve, /next, unknown routes.
  local   approximates a node's local entry: /api/health, /health, /session (local scope), /,
          closed control rows, /mcp/all hub_only.

Flags let a test mutate one behaviour at a time (bad scope, 200 on a closed local row, forged
header accepted, ...) so both the good and the bad paths of the acceptance/exposure tools are
exercised. Nothing here is production code.
"""
from __future__ import annotations

import argparse
import json
import os
import signal
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

FIXTURE_DEVICE_ID = "a" * 64
FIXTURE_NONCE = "b" * 64


def parse_args(argv):
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--mode", choices=["health", "hub", "local"], required=True)
    p.add_argument("--port-file", required=True)
    p.add_argument("--state-file", default="")
    p.add_argument("--allowed-hosts", default="")
    p.add_argument("--ignore-host", action="store_true")
    p.add_argument("--version", default="2.1.0")
    p.add_argument("--role", default="")
    p.add_argument("--scope", default="")
    p.add_argument("--page-meta-version", default="")
    p.add_argument("--state", default="ok")
    p.add_argument("--fleet-status", type=int, default=401)
    p.add_argument("--tokens-status", type=int, default=401)
    p.add_argument("--workspace-status", type=int, default=401)
    p.add_argument("--members-status", type=int, default=401)
    p.add_argument("--auth-status", type=int, default=400)
    p.add_argument("--installer-status", type=int, default=404)
    p.add_argument("--ops-status", type=int, default=404)
    p.add_argument("--peer-resolve-status", type=int, default=404)
    p.add_argument("--next-status", type=int, default=404)
    p.add_argument("--mcp-unauth-status", type=int, default=401)
    p.add_argument("--mcp-auth-token-file", default="")
    p.add_argument("--forged-header-ok", action="store_true")
    p.add_argument("--local-fleet-status", type=int, default=404)
    p.add_argument("--local-tokens-status", type=int, default=404)
    p.add_argument("--local-workspace-status", type=int, default=404)
    p.add_argument("--local-mcp-all-status", type=int, default=403)
    p.add_argument("--local-mcp-all-body", default='{"error":"hub_only"}')
    p.add_argument("--device-id", default=FIXTURE_DEVICE_ID)
    p.add_argument("--session-authenticated", default="true")
    p.add_argument("--session-via", default="")
    p.add_argument("--session-scope", default="")
    return p.parse_args(argv)


class Fixture:
    def __init__(self, args):
        self.args = args
        self.mode = args.mode
        self.version = args.version
        self.role = args.role or ("hub" if args.mode == "hub" else "node")
        self.scope = args.scope or ("hub" if args.mode == "hub" else "local")
        self.page_meta = args.page_meta_version or args.version
        allowed = args.allowed_hosts
        if not allowed:
            allowed = "console.saisi.online" if args.mode == "hub" else "127.0.0.1,localhost"
        self.allowed_hosts = {h.strip().lower() for h in allowed.split(",") if h.strip()}
        self.token = ""
        if args.mcp_auth_token_file:
            self.token = Path(args.mcp_auth_token_file).read_text(encoding="utf-8").strip()

    def health_doc(self):
        if self.mode == "health":
            try:
                raw = Path(self.args.state_file).read_text(encoding="utf-8").strip()
            except OSError:
                return None, 503, {"status": "down"}
            parts = [p.strip() for p in raw.replace("|", " ").split()]
            if len(parts) < 4:
                return None, 503, {"status": "bad-state-file"}
            version, role, scope, status = parts[:4]
            return {"status": status, "version": version, "role": role, "scope": scope,
                    "devices": 1, "features": {"assertion": True, "control": True}}, 200, None
        if self.mode == "hub":
            return {"status": self.args.state, "version": self.version, "role": self.role,
                    "scope": self.scope, "devices": 1,
                    "features": {"assertion": True, "control": True}}, 200, None
        return {"status": self.args.state, "version": self.version, "role": self.role,
                "scope": self.scope, "devices": 0}, 200, None

    def host_ok(self, host_header):
        if self.args.ignore_host:
            return True
        host = (host_header or "").strip().lower()
        if host.startswith("["):
            name = host.split("]")[0] + "]"
        else:
            name = host.split(":")[0]
        return name in self.allowed_hosts


def make_handler(fx: Fixture):
    class Handler(BaseHTTPRequestHandler):
        server_version = "summrise-deploy-fixture/1"

        def log_message(self, *args):
            pass

        def send_json(self, status, doc):
            body = json.dumps(doc).encode()
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def send_text(self, status, text, ctype="text/plain; charset=utf-8", headers=None):
            body = text.encode()
            self.send_response(status)
            self.send_header("Content-Type", ctype)
            self.send_header("Content-Length", str(len(body)))
            for k, v in (headers or {}).items():
                self.send_header(k, v)
            self.end_headers()
            self.wfile.write(body)

        def page(self):
            self.send_text(200, f'<!doctype html><html><head><meta name="console-version" content="{fx.page_meta}" /></head><body>fixture</body></html>',
                           "text/html; charset=utf-8")

        def bearer(self):
            auth = self.headers.get("Authorization", "")
            if auth.startswith("Bearer "):
                return auth[len("Bearer "):].strip()
            return ""

        def read_body(self):
            try:
                n = int(self.headers.get("Content-Length", "0"))
            except ValueError:
                n = 0
            return self.rfile.read(n) if n > 0 else b""

        def do_GET(self):
            self.handle_any("GET")

        def do_POST(self):
            self.read_body()
            self.handle_any("POST")

        def handle_any(self, method):
            path = self.path.split("?", 1)[0]
            if fx.mode == "health":
                # health mode ignores Host: it exists only to fake a systemd restart for deploy-hub.sh.
                if path == "/health":
                    doc, status, extra = fx.health_doc()
                    self.send_json(status, doc if doc is not None else extra)
                else:
                    self.send_json(404, {"error": "not_found"})
                return
            if not fx.host_ok(self.headers.get("Host", "")):
                self.send_json(421, {"error": "misdirected_request"})
                return

            if fx.mode == "hub":
                self.handle_hub(method, path)
            else:
                self.handle_local(method, path)

        def handle_hub(self, method, path):
            if path == "/health":
                doc, status, extra = fx.health_doc()
                self.send_json(status, doc if doc is not None else extra)
                return
            if path == "/session":
                self.send_json(200, {"authenticated": False, "via": "entry", "scope": fx.scope})
                return
            if path == "/entry/identity":
                self.send_json(200, {"nonce": FIXTURE_NONCE, "proxy": True})
                return
            if path in ("/", "/app"):
                self.page()
                return
            if path in ("/fleet", "/tokens", "/workspace", "/members") or path.startswith("/fleet/"):
                forged = self.headers.get("X-Forwarded-User", "")
                if path == "/fleet" and forged and fx.args.forged_header_ok:
                    self.send_json(200, {"devices": [], "online": 0, "forged": True})
                    return
                status = {"/fleet": fx.args.fleet_status, "/tokens": fx.args.tokens_status,
                          "/workspace": fx.args.workspace_status, "/members": fx.args.members_status}.get(
                              path, fx.args.fleet_status)
                self.send_json(status, {"error": "unauthorized" if status == 401 else "refused"})
                return
            if path == "/auth":
                self.send_json(fx.args.auth_status, {"error": "invalid_request", "typed": "token_or_code"})
                return
            if path == "/next":
                if fx.args.next_status in (301, 302, 303, 307, 308):
                    self.send_text(fx.args.next_status, "", headers={"Location": "/"})
                else:
                    self.send_json(fx.args.next_status, {"error": "entry_route_unknown", "status": fx.args.next_status})
                return
            if path == "/installer" or path.startswith("/installer/"):
                self.send_json(fx.args.installer_status, {"error": "retired"})
                return
            if path.startswith("/ops/"):
                self.send_json(fx.args.ops_status, {"error": "retired"})
                return
            if path == "/peer/resolve":
                self.send_json(fx.args.peer_resolve_status, {"error": "retired"})
                return
            if path.startswith("/devices/") and path.endswith("/channel"):
                self.send_json(404, {"error": "retired"})
                return
            if path == "/mcp/all" or path.startswith("/mcp/"):
                if fx.token and self.bearer() == fx.token:
                    self.send_json(200, {"jsonrpc": "2.0", "id": 1, "result": {"content": [{"type": "text", "text": "ok"}], "isError": False}})
                    return
                self.send_json(fx.args.mcp_unauth_status, {"error": "unauthorized"})
                return
            self.send_json(404, {"error": "entry_route_unknown", "status": 404})

        def handle_local(self, method, path):
            if path in ("/health", "/api/health"):
                self.send_json(200, {"status": "ok", "version": fx.version, "role": "node",
                                     "scope": "local", "devices": 0})
                return
            if path == "/session":
                self.send_json(200, {"authenticated": fx.args.session_authenticated == "true",
                                     "via": fx.args.session_via or "local",
                                     "scope": fx.args.session_scope or "local",
                                     "device_id": fx.args.device_id})
                return
            if path in ("/", "/app"):
                self.page()
                return
            if path == "/mcp/all":
                status = fx.args.local_mcp_all_status
                if status == 403 and fx.args.local_mcp_all_body:
                    self.send_json(403, json.loads(fx.args.local_mcp_all_body))
                else:
                    self.send_json(status, {"error": "refused"})
                return
            if path in ("/fleet", "/tokens", "/workspace", "/members", "/devices"):
                status = {"/fleet": fx.args.local_fleet_status, "/tokens": fx.args.local_tokens_status,
                          "/workspace": fx.args.local_workspace_status}.get(path, 404)
                self.send_json(status, {"error": "refused" if status != 404 else "entry_route_unknown"})
                return
            self.send_json(404, {"error": "entry_route_unknown", "status": 404})

    return Handler


def main(argv):
    args = parse_args(argv)
    fx = Fixture(args)
    server = ThreadingHTTPServer(("127.0.0.1", 0), make_handler(fx))
    port_file = Path(args.port_file)
    tmp = port_file.with_suffix(port_file.suffix + ".tmp")
    tmp.write_text(str(server.server_address[1]), encoding="utf-8")
    os.replace(tmp, port_file)
    stop = threading.Event()

    def shutdown(*_):
        stop.set()
        threading.Thread(target=server.shutdown, daemon=True).start()

    signal.signal(signal.SIGTERM, shutdown)
    signal.signal(signal.SIGINT, shutdown)
    try:
        server.serve_forever(poll_interval=0.1)
    finally:
        server.server_close()
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
