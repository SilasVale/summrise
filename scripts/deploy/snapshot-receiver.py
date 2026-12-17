#!/usr/bin/env python3
r"""snapshot-receiver.py — one-shot, tailnet-only upload receiver for the 9VH -> vm2 snapshot transfer.

Why: 9VH has no SSH server (`100.74.250.98:22` refused from vm2) and no Python, so the state-only
snapshot cannot be pulled with scp. 9VH can reach vm2 on the tailnet, so the operator pushes the
kit's snapshot files with PowerShell `Invoke-WebRequest -Method Put` into this receiver. Product
origin: the m6-prep rehearsal receiver (`/mnt/build/lanes24/m6-snapshot-receiver.py`, self-tested);
this is the reviewed repo copy, runbook: `the removed M6 rollback runbook (git history)` §2.2 / `m6-cutover.md` E3.

Security / behaviour:
  - binds ONE numeric address (`--bind 100.85.163.159` by default; never a wildcard); bind the tailnet
    IP on the vm2 side and stop the receiver when the transfer is done;
  - every request must carry `X-Upload-Token: <token>` compared in constant time; the token is read
    from a 0600 owner-only file and never appears in argv, output or HTTP responses;
  - only the exact snapshot allowlist is accepted: `snapshot.sha256`, `backup.json`, the state files
    under `snapshot/data/` (7 allowlist names + sessions.json/operator.token/console-token.json) and
    `snapshot/data/audit.db` (`-wal`/`-shm`/`-journal`); no traversal, no console tree;
  - per-file and total size caps (default 128 MiB / 256 MiB), atomic writes (unique temp in the
    destination directory + rename), files 0600, destination dir 0700;
  - `POST /done` replies with the upload summary and stops the server; `--max-seconds` is a hard
    deadline. The operator then verifies `snapshot.sha256` and `backup.json` (and `verify-rollback-kit.py`
    on vm2 where Python exists; 9VH itself uses `backup-console-host.ps1 -VerifyOnly`).

Usage (on vm2 as zss; see the removed M6 rollback runbook (git history) §2.2):
  T=/var/lib/summrise-hub/import/console-2.0.50-$TS
  install -d -m 0700 "$T"; (umask 077; openssl rand -hex 16 > "$T.token"); chmod 600 "$T.token"
  python3 scripts/deploy/snapshot-receiver.py --dest "$T" --token-file "$T.token" &
  # 9VH: PUT each of snapshot.sha256, backup.json and snapshot\data\* to
  #      http://100.85.163.159:39444/<relpath> with header X-Upload-Token
  # 9VH: POST http://100.85.163.159:39444/done with the same header and no body
  # vm2: wait for RECEIVER_STOPPED; (cd "$T" && sha256sum -c snapshot.sha256)
Exit codes: 0 clean shutdown (including deadline), 2 usage/config error, 1 fatal.
"""
from __future__ import annotations

import argparse
import hashlib
import hmac
import ipaddress
import json
import os
import stat
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import urlsplit

MIN_TOKEN_LEN = 16
DEFAULT_MAX_FILE_BYTES = 128 * 1024 * 1024
DEFAULT_MAX_TOTAL_BYTES = 256 * 1024 * 1024

STATE_FILES = (
    "workspace.json", "tokens.json", "devices.json", "codes.json",
    "join-codes.json", "connections.json", "peer-revocations.json",
)
SNAPSHOT_DATA_FILES = STATE_FILES + ("sessions.json", "operator.token", "console-token.json")
EXACT_ALLOWED = {
    "snapshot.sha256",
    "backup.json",
    *(f"snapshot/data/{name}" for name in SNAPSHOT_DATA_FILES),
}
AUDIT_DB_NAMES = {"audit.db", "audit.db-wal", "audit.db-shm", "audit.db-journal"}


def allowed_rel(rel: str) -> bool:
    if rel in EXACT_ALLOWED:
        return True
    if rel.startswith("snapshot/data/"):
        return rel[len("snapshot/data/"):] in AUDIT_DB_NAMES
    return False


class State:
    def __init__(self, dest: Path, token: bytes, deadline: float, max_file: int, max_total: int):
        self.dest = dest
        self.token = token
        self.deadline = deadline
        self.max_file = max_file
        self.max_total = max_total
        self.lock = threading.Lock()
        self.files = 0
        self.bytes = 0
        self.reserved = 0
        self.stop = threading.Event()

    def reserve(self, length: int) -> bool:
        with self.lock:
            if length > self.max_file or self.bytes + self.reserved + length > self.max_total:
                return False
            self.reserved += length
            return True

    def release(self, length: int) -> None:
        with self.lock:
            self.reserved = max(0, self.reserved - length)

    def commit(self, length: int) -> tuple[int, int]:
        with self.lock:
            self.reserved = max(0, self.reserved - length)
            self.bytes += length
            self.files += 1
            return self.files, self.bytes


def make_handler(st: State):
    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"
        server_version = "summrise-snapshot-receiver/1"

        def log_message(self, fmt, *args):  # no headers/token; keep stderr quiet for request lines
            _ = fmt, args

        def log_request(self, code="-", size="-"):
            path = urlsplit(self.path).path
            sys.stderr.write(f"http: {self.command} {path} -> {code}\n")

        def _reply(self, code, obj):
            body = json.dumps(obj, sort_keys=True).encode()
            self.send_response(code)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Connection", "close")
            self.close_connection = True
            self.end_headers()
            try:
                self.wfile.write(body)
            except OSError:
                pass

        def _authorized(self) -> bool:
            sent = self.headers.get("X-Upload-Token", "")
            try:
                return hmac.compare_digest(sent.encode("utf-8", "replace"), st.token)
            except Exception:  # noqa: BLE001 - malformed header is just unauthorized
                return False

        def _rel(self):
            raw = urlsplit(self.path).path
            if not raw.startswith("/") or "%" in raw or "\\" in raw or ".." in raw or "//" in raw:
                return None
            return raw[1:]

        def do_GET(self):  # noqa: N802 - BaseHTTPRequestHandler naming
            self._reply(405, {"ok": False, "error": "method_not_allowed"})

        def do_HEAD(self):  # noqa: N802
            self._reply(405, {"ok": False, "error": "method_not_allowed"})

        def do_PUT(self):  # noqa: N802
            if not self._authorized():
                self._reply(403, {"ok": False, "error": "forbidden"})
                return
            rel = self._rel()
            if rel is None or not allowed_rel(rel):
                self._reply(400, {"ok": False, "error": "path_not_allowed", "path": (rel or "")[:120]})
                return
            try:
                length = int(self.headers.get("Content-Length", ""))
            except (TypeError, ValueError):
                self._reply(400, {"ok": False, "error": "missing_content_length"})
                return
            if length < 0:
                self._reply(400, {"ok": False, "error": "bad_content_length"})
                return
            if length > st.max_file:
                self._reply(413, {"ok": False, "error": "too_large", "max_file_bytes": st.max_file})
                return
            if not st.reserve(length):
                self._reply(413, {"ok": False, "error": "too_large", "max_total_bytes": st.max_total})
                return
            target = st.dest / rel
            tmp = None
            try:
                target.parent.mkdir(parents=True, exist_ok=True)
                d = target.parent
                while d != st.dest and st.dest in d.parents:
                    os.chmod(d, 0o700)
                    d = d.parent
                fd, tmp_name = _mkstemp_in(target.parent, target.name)
                tmp = Path(tmp_name)
                h = hashlib.sha256()
                got = 0
                with os.fdopen(fd, "wb") as out:
                    while got < length:
                        chunk = self.rfile.read(min(1 << 20, length - got))
                        if not chunk:
                            break
                        out.write(chunk)
                        h.update(chunk)
                        got += len(chunk)
                    out.flush()
                    os.fsync(out.fileno())
                if got != length:
                    raise IOError(f"short read {got}/{length}")
                os.chmod(tmp, 0o600)
                os.replace(tmp, target)
                tmp = None
            except Exception as exc:  # noqa: BLE001 - report and keep serving
                st.release(length)
                if tmp is not None:
                    try:
                        tmp.unlink()
                    except OSError:
                        pass
                self._reply(500, {"ok": False, "error": "write_failed", "detail": str(exc)[:160]})
                return
            total_files, total_bytes = st.commit(length)
            digest = h.hexdigest()
            print(f"UPLOADED {rel} bytes={got} sha256={digest}", flush=True)
            self._reply(201, {"ok": True, "path": rel, "bytes": got, "sha256": digest,
                              "files": total_files, "total_bytes": total_bytes})

        def do_POST(self):  # noqa: N802
            if not self._authorized():
                self._reply(403, {"ok": False, "error": "forbidden"})
                return
            if self._rel() != "done":
                self._reply(404, {"ok": False, "error": "unknown_post"})
                return
            with st.lock:
                summary = {"ok": True, "done": True, "files": st.files, "bytes": st.bytes}
            self._reply(200, summary)
            print(f"DONE files={summary['files']} bytes={summary['bytes']}", flush=True)
            st.stop.set()

    return Handler


def _mkstemp_in(directory: Path, stem: str):
    """Unique temp file in directory, 0600, never following a symlink."""
    for _ in range(8):
        name = directory / f".{stem}.{os.getpid()}.{threading.get_ident()}.part"
        try:
            fd = os.open(name, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
            return fd, str(name)
        except FileExistsError:
            continue
    raise IOError("could not create a unique temp file")


def _read_token(path: Path) -> bytes:
    try:
        st = path.stat()
    except OSError as exc:
        raise SystemExit(f"snapshot-receiver: token file not readable: {exc}")
    if not stat.S_ISREG(st.st_mode):
        raise SystemExit("snapshot-receiver: token file is not a regular file")
    if stat.S_IMODE(st.st_mode) & 0o077:
        raise SystemExit("snapshot-receiver: token file must be owner-only (0600); chmod 600 it")
    try:
        token = path.read_text(encoding="utf-8").strip()
    except (OSError, UnicodeError) as exc:
        raise SystemExit(f"snapshot-receiver: token file not readable: {exc}")
    if len(token) < MIN_TOKEN_LEN:
        raise SystemExit(f"snapshot-receiver: token file must hold at least {MIN_TOKEN_LEN} characters")
    return token.encode("utf-8")


def _validate_bind(bind: str):
    try:
        ip = ipaddress.ip_address(bind)
    except ValueError:
        raise SystemExit("snapshot-receiver: --bind must be a numeric tailnet IP (not a hostname or wildcard)")
    if ip.is_unspecified or ip.is_multicast:
        raise SystemExit("snapshot-receiver: refusing wildcard/multicast bind; use the tailnet IP")
    return str(ip)


def main(argv=None):
    ap = argparse.ArgumentParser(prog="snapshot-receiver.py", description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--bind", default="100.85.163.159", help="tailnet IP to bind (never a wildcard)")
    ap.add_argument("--port", type=int, default=39444, help="TCP port (0 picks a free port)")
    ap.add_argument("--dest", required=True, help="destination directory (created/set 0700)")
    ap.add_argument("--token-file", required=True, help="0600 file holding the ephemeral upload token")
    ap.add_argument("--max-seconds", type=int, default=900, help="hard deadline in seconds")
    ap.add_argument("--max-file-bytes", type=int, default=DEFAULT_MAX_FILE_BYTES)
    ap.add_argument("--max-total-bytes", type=int, default=DEFAULT_MAX_TOTAL_BYTES)
    a = ap.parse_args(argv)
    if a.port < 0 or a.port > 65535:
        print("snapshot-receiver: --port must be 0..65535", file=sys.stderr)
        return 2
    if a.max_seconds < 1:
        print("snapshot-receiver: --max-seconds must be >= 1", file=sys.stderr)
        return 2
    if a.max_file_bytes < 1 or a.max_total_bytes < 1 or a.max_file_bytes > a.max_total_bytes:
        print("snapshot-receiver: size caps must satisfy 1 <= max-file-bytes <= max-total-bytes", file=sys.stderr)
        return 2
    try:
        bind = _validate_bind(a.bind)
        token = _read_token(Path(a.token_file))
    except SystemExit as exc:
        print(str(exc), file=sys.stderr)
        return 2
    dest = Path(a.dest)
    if dest.exists() and not dest.is_dir():
        print(f"snapshot-receiver: --dest '{dest}' exists and is not a directory", file=sys.stderr)
        return 2
    try:
        dest.mkdir(parents=True, exist_ok=True)
        os.chmod(dest, 0o700)
    except OSError as exc:
        print(f"snapshot-receiver: cannot prepare destination: {exc}", file=sys.stderr)
        return 2
    if stat.S_IMODE(dest.stat().st_mode) & 0o077:
        print("snapshot-receiver: destination dir is not owner-only after chmod 0700", file=sys.stderr)
        return 2

    st = State(dest, token, time.time() + a.max_seconds, a.max_file_bytes, a.max_total_bytes)
    try:
        srv = ThreadingHTTPServer((bind, a.port), make_handler(st))
    except OSError as exc:
        print(f"snapshot-receiver: cannot bind {bind}:{a.port}: {exc}", file=sys.stderr)
        return 1
    srv.daemon_threads = True
    srv.timeout = 1.0
    actual_port = srv.server_address[1]

    def stopper():
        while not st.stop.is_set():
            if time.time() > st.deadline:
                print("snapshot-receiver: deadline reached, stopping", file=sys.stderr, flush=True)
                st.stop.set()
                break
            time.sleep(0.25)
        try:
            srv.shutdown()
        except Exception:  # noqa: BLE001 - best effort during shutdown
            pass

    threading.Thread(target=stopper, daemon=True).start()
    print(f"RECEIVER_READY bind={bind}:{actual_port} dest={dest} allowed={len(EXACT_ALLOWED) + len(AUDIT_DB_NAMES)} max_seconds={a.max_seconds} max_file_bytes={a.max_file_bytes} max_total_bytes={a.max_total_bytes}", flush=True)
    try:
        srv.serve_forever(poll_interval=0.25)
    except KeyboardInterrupt:
        pass
    finally:
        srv.server_close()
    print(f"RECEIVER_STOPPED files={st.files} bytes={st.bytes}", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
