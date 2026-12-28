#!/usr/bin/env python3
"""Back up, verify and restore the hub's state (control store, workspace, role, refresh, certs).

The hub on `vm2` keeps its whole state under one data dir (`/var/lib/summrise-hub` by default):
the control store (`control/`), the static role file (`role.json`), custody material (`secrets/`:
epoch subkey seed + root-signed certificate, public root anchor, operator token), the hub's node
identity (`identity.key`), the browser refresh store (`entry-sessions.json`), the files root
(`workspace/`), the audit journal (`events.jsonl`), optional `state.json` / `workspace-pin.json`
and the mesh broker identity (`mesh/broker.key`). Rollback and hub-move need a verified, complete
copy of exactly these; `import/` (console snapshot archive) and `evidence/` are never part of a
hub-state kit.

Usage:
  hub-state.py backup  --hub-data DIR --kit DIR [--allow-stale-cert] [--out FILE]
  hub-state.py verify  --kit DIR [--allow-stale-cert] [--out FILE]
  hub-state.py restore --kit DIR --hub-data DIR [--apply] [--force] [--owner USER] [--out FILE]

The control store allowlist is the seven console-shape files plus the hub-only `refresh.json`
(C5c-1: `{"schema":"control.refresh.v1","rows":[{refresh_hash,principal_id,workspace,role,
expires_at_ms,created_at_ms}]}`, hash-only, 0600 — backup/verify/restore validate that shape and
never print row values), plus the atomic-writer's `.bak` companion of any allowlisted state file
(the control store keeps the previous complete JSON as `<name>.bak` on every rewrite; it is
preserved so a rollback keeps the same recovery copy the hub had). `control.lock` (advisory lock,
mode is not part of the store) and the
transient `control/login.code` (hash-only one-time code, <=2 min TTL, spent on use) are skipped
rather than copied; a kit never carries them. `login.code` is re-minted with
`summrise-device --login-link` after a restore/move.

Backup is offline-safe: it refuses while the control lock (`control/control.lock`) is held by a
running hub, refuses any root-seed material under the hub data dir, refuses unknown files under
`control/` or `secrets/`, and writes a 0700 kit of 0600 files with a `manifest.json` (sha256,
bytes, mode per file; no secret values). Verify re-checks the kit without touching the host.
Restore is dry-run by default (`--apply` writes): it verifies the kit first, refuses a held
control lock, archives any existing managed paths to a sibling `<hub-data>.pre-restore-<TS>/`
(never under the data dir), writes the kit files with their recorded modes, and re-verifies the
restored state. It never edits nginx, the mirror, the pointer, systemd units or the release.

No secret value is ever printed (seed, operator token, refresh tokens, identity key). Exit codes:
0 ok, 1 refusal/failure, 2 usage.
"""
from __future__ import annotations

import argparse
import datetime
import fcntl
import hashlib
import json
import os
import pwd
import grp
import re
import shutil
import stat
import sys
import tempfile
import time
from pathlib import Path

SCHEMA = "hub-state.v1"
MANIFEST = "manifest.json"
CONTROL_FILES = ("workspace.json", "tokens.json", "devices.json", "codes.json",
                 "join-codes.json", "connections.json", "peer-revocations.json",
                 "refresh.json")
# Transient control-store entries that are never backed up / never allowed in a kit.
TRANSIENT_CONTROL_FILES = {
    "login.code": "one-time login code (hash-only, expires in <=2 min; spent on use)",
}
REFRESH_SCHEMA = "control.refresh.v1"
REFRESH_ROLES = {"member", "operator", "admin"}
MAX_REFRESH_ROWS = 256
HEX32 = re.compile(r"[0-9a-f]{32}")
ROOT_FILES = ("role.json", "identity.key", "entry-sessions.json", "state.json",
              "events.jsonl", "workspace-pin.json")
ROOT_SEED_NAMES = {"grant.seed", "grant.key", "root.seed", "root.key", "root_seed", "root-seed"}
ALLOWED_SECRET_PATTERNS = (
    re.compile(r"^epoch-[0-9]+\.seed$"),
    re.compile(r"^epoch-[0-9]+\.cert\.json$"),
)
ALLOWED_SECRET_NAMES = {"root.pub", "operator.token"}
CONTROL_BACKUP_RE = re.compile(r"^(.+)\.bak$")
EXCLUDED_DIRS = {"import": "console migration snapshot archive (not hub state)",
                 "evidence": "reports and acceptance evidence (not hub state)"}
MAX_CERT_AGE_MS = 7 * 24 * 60 * 60 * 1000
HEX64 = re.compile(r"[0-9a-f]{64}")


def is_control_state_or_backup(name: str) -> bool:
    """Whether `name` under `control/` is an allowlisted state file or its atomic-write `.bak`."""
    if name in CONTROL_FILES:
        return True
    match = CONTROL_BACKUP_RE.match(name)
    return bool(match and match.group(1) in CONTROL_FILES)
HEX128 = re.compile(r"[0-9a-f]{128}")


class StateError(Exception):
    pass


def now_ms() -> int:
    return int(time.time() * 1000)


def utc_now() -> str:
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def utc_stamp() -> str:
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y%m%dT%H%M%SZ")


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def load_json(path: Path, label: str):
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except OSError as exc:
        raise StateError(f"cannot read {label} {path}: {exc}")
    except Exception as exc:
        raise StateError(f"{label} {path} is not valid JSON: {exc}")


def mode_of(path: Path) -> int:
    return stat.S_IMODE(path.stat().st_mode)


def cert_summary(cert: dict, want_epoch: int, allow_stale: bool) -> dict:
    """Validate the M4a epoch certificate shape/epoch/lifetime; return public summary fields."""
    if not isinstance(cert, dict):
        raise StateError("subkey certificate is not a JSON object")
    epoch, pub, issued, sig = (cert.get(k) for k in ("epoch", "public_key", "issued_at_ms", "signature"))
    probs = []
    if isinstance(epoch, bool) or not isinstance(epoch, int):
        probs.append(f"epoch={epoch!r}")
    elif epoch != want_epoch:
        probs.append(f"epoch {epoch} != workspace grant_epoch {want_epoch}")
    if not isinstance(pub, str) or not HEX64.fullmatch(pub):
        probs.append("public_key is not 64 lowercase hex")
    if not isinstance(sig, str) or not HEX128.fullmatch(sig):
        probs.append("signature is not 128 lowercase hex")
    age_ms = None
    left_h = None
    if isinstance(issued, bool) or not isinstance(issued, int):
        probs.append(f"issued_at_ms={issued!r}")
    else:
        age_ms = now_ms() - issued
        left_h = (MAX_CERT_AGE_MS - age_ms) / 3600000.0
        if age_ms < -5 * 60 * 1000:
            probs.append(f"issued_at_ms is in the future by {-age_ms} ms")
        elif age_ms > MAX_CERT_AGE_MS and not allow_stale:
            probs.append(f"certificate is {age_ms/3600000.0:.1f}h old; 7-day MAX_SUBKEY_CERT_AGE_MS exceeded (renew with the holder or pass --allow-stale-cert)")
        elif age_ms > MAX_CERT_AGE_MS:
            probs.append(f"WARN stale: certificate is {age_ms/3600000.0:.1f}h old (>7 days)")
    if probs and not all(p.startswith("WARN stale") for p in probs):
        raise StateError("; ".join(probs))
    return {"epoch": epoch, "issued_at_ms": issued, "age_h": round(age_ms / 3600000.0, 2) if age_ms is not None else None,
            "left_h": round(left_h, 2) if left_h is not None else None,
            "stale_warning": any(p.startswith("WARN stale") for p in probs)}


def validate_role(doc, label: str) -> dict:
    if not isinstance(doc, dict) or doc.get("role") != "hub":
        raise StateError(f"{label}: role must be 'hub'")
    entry, control = doc.get("entry"), doc.get("control")
    if not isinstance(entry, dict) or not isinstance(control, dict):
        raise StateError(f"{label}: entry and control objects are required")
    if not re.match(r"^(127\.\d+\.\d+\.\d+|\[::1\]):\d+$", str(entry.get("bind", ""))):
        raise StateError(f"{label}: entry.bind must be loopback")
    if not isinstance(entry.get("allowed_hosts"), list) or not entry["allowed_hosts"]:
        raise StateError(f"{label}: entry.allowed_hosts must be non-empty")
    store = control.get("store_dir")
    if not isinstance(store, str) or not store or store.startswith("/") or "/" in store or store in (".", ".."):
        raise StateError(f"{label}: control.store_dir must be a simple relative name")
    if isinstance(control.get("min_epoch"), bool) or not isinstance(control.get("min_epoch"), int):
        raise StateError(f"{label}: control.min_epoch must be an integer")
    for key in ("subkey_key_file", "subkey_certificate_file"):
        if not isinstance(control.get(key), str) or not control.get(key):
            raise StateError(f"{label}: control.{key} is required")
    root = control.get("root_public_key_file")
    if root is not None and (not isinstance(root, str) or not root.strip()):
        raise StateError(f"{label}: control.root_public_key_file must be a non-empty path")
    for key in ("subkey_key_file", "subkey_certificate_file", "root_public_key_file"):
        val = control.get(key)
        if isinstance(val, str) and not val.startswith("/"):
            norm = os.path.normpath(val)
            if norm == store or norm.startswith(store + "/") or norm == ".." or norm.startswith("../"):
                raise StateError(f"{label}: control.{key} must stay outside the control store and data dir")
    return {"store_dir": store, "min_epoch": control["min_epoch"],
            "root_public_key_file": root, "subkey_key_file": control["subkey_key_file"],
            "subkey_certificate_file": control["subkey_certificate_file"]}


def under_data(data: Path, rel_or_abs: str) -> Path:
    p = Path(rel_or_abs)
    return p if p.is_absolute() else data / p


def require_portable_paths(role: dict) -> None:
    """A hub-state kit is relocatable: custody/anchor paths must be relative to the data dir."""
    for key in ("subkey_key_file", "subkey_certificate_file", "root_public_key_file"):
        val = role.get(key)
        if val and Path(val).is_absolute():
            raise StateError(f"role.json control.{key} is absolute ({val}); use a path relative to the hub data dir so the kit restores on another host/dir")


def scan_root_seed(data: Path) -> list[str]:
    """Root seed material must never be on the hub (any name in ROOT_SEED_NAMES; any .seed/.key
    outside the documented custody paths, ignoring user files under workspace/)."""
    bad = []
    for root, dirs, files in os.walk(data):
        rel_root = os.path.relpath(root, data)
        for name in files:
            rel = name if rel_root == "." else os.path.join(rel_root, name)
            low = name.lower()
            if low in ROOT_SEED_NAMES:
                bad.append(rel)
                continue
            if rel.startswith("workspace" + os.sep):
                continue
            if name.endswith(".seed") and not re.fullmatch(r"secrets/epoch-[0-9]+\.seed", rel):
                bad.append(rel + " (unexpected seed path)")
            elif name.endswith(".key") and rel not in ("identity.key", "mesh/broker.key"):
                bad.append(rel + " (unexpected key path)")
    return bad


def validate_refresh_store(path: Path) -> dict:
    """Validate the C5c-1 control refresh store: hash-only rows, schema exact, mode 0600.

    `refresh.json` is the hub's own signed-in browser-session authority (not the console store):
    it appears after the first sign-in and stays forever (all-revoked is `rows: []`). Row values
    are never printed or returned; only the row count is reported. A plaintext refresh/token field
    or any unrecognized key is a refusal, as is a loose mode (the product writes 0600).
    """
    if path.is_symlink() or not path.is_file():
        raise StateError("control/refresh.json is not a regular file")
    mode = mode_of(path)
    if mode != 0o600:
        raise StateError(f"control/refresh.json is mode {mode:04o}; expected 0600 (hash-only browser refresh store)")
    doc = load_json(path, "control/refresh.json")
    if not isinstance(doc, dict):
        raise StateError("control/refresh.json is not a JSON object")
    if set(doc) != {"schema", "rows"}:
        raise StateError(f"control/refresh.json keys must be exactly schema+rows (got {', '.join(sorted(map(str, doc))) or 'none'})")
    if doc["schema"] != REFRESH_SCHEMA:
        raise StateError(f"control/refresh.json schema {doc['schema']!r} != {REFRESH_SCHEMA!r}")
    rows = doc["rows"]
    if not isinstance(rows, list):
        raise StateError("control/refresh.json rows must be a list")
    if len(rows) > MAX_REFRESH_ROWS:
        raise StateError(f"control/refresh.json has {len(rows)} rows; the control store caps live rows at {MAX_REFRESH_ROWS}")
    want_keys = {"refresh_hash", "principal_id", "workspace", "role", "expires_at_ms", "created_at_ms"}
    for i, row in enumerate(rows):
        if not isinstance(row, dict):
            raise StateError(f"control/refresh.json row {i} is not an object")
        if set(row) != want_keys:
            raise StateError(f"control/refresh.json row {i} keys must be exactly {', '.join(sorted(want_keys))} (got {', '.join(sorted(map(str, row))) or 'none'})")
        if not isinstance(row["refresh_hash"], str) or not HEX64.fullmatch(row["refresh_hash"]):
            raise StateError(f"control/refresh.json row {i} refresh_hash is not sha256 hex (hash-only rows; plaintext is never stored)")
        for key in ("principal_id", "workspace"):
            if not isinstance(row[key], str) or not HEX32.fullmatch(row[key]):
                raise StateError(f"control/refresh.json row {i} {key} is not 32 lowercase hex")
        if row["role"] not in REFRESH_ROLES:
            raise StateError(f"control/refresh.json row {i} role {row['role']!r} is not one of {', '.join(sorted(REFRESH_ROLES))}")
        for key in ("expires_at_ms", "created_at_ms"):
            if isinstance(row[key], bool) or not isinstance(row[key], int) or row[key] < 0:
                raise StateError(f"control/refresh.json row {i} {key} must be a non-negative integer")
        if row["expires_at_ms"] <= row["created_at_ms"]:
            raise StateError(f"control/refresh.json row {i} expires_at_ms must be after created_at_ms")
    return {"schema": REFRESH_SCHEMA, "rows": len(rows)}


def lock_held(data: Path) -> bool:
    """True when a hub process holds the advisory control lock (control.lock is flocked)."""
    lock = data / "control" / "control.lock"
    if not lock.exists():
        return False
    try:
        with open(lock, "r+b") as fh:
            try:
                fcntl.flock(fh.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                return True
            finally:
                try:
                    fcntl.flock(fh.fileno(), fcntl.LOCK_UN)
                except OSError:
                    pass
    except OSError:
        return False
    return False


def collect_paths(data: Path):
    """Return (copy_files, excluded, unknown): relpath -> source path for every managed file."""
    copy = {}
    excluded = []
    unknown = []
    role_path = data / "role.json"
    if not role_path.is_file():
        raise StateError(f"role.json not found under {data} (not a provisioned hub data dir)")
    role = validate_role(load_json(role_path, "role.json"), "role.json")
    require_portable_paths(role)
    copy["role.json"] = role_path
    store_rel = role["store_dir"]
    control_dir = data / store_rel
    if not control_dir.is_dir():
        raise StateError(f"control store dir not found: {control_dir}")
    for p in sorted(control_dir.iterdir()):
        if p.name == "control.lock":
            if p.is_symlink() or not p.is_file():
                raise StateError(f"{store_rel}/control.lock is not a regular file")
            excluded.append(f"{store_rel}/control.lock")
            continue
        if p.name in TRANSIENT_CONTROL_FILES:
            if p.is_symlink() or not p.is_file():
                raise StateError(f"{store_rel}/{p.name} is not a regular file (transient control-store entry)")
            excluded.append(f"{store_rel}/{p.name} (transient: {TRANSIENT_CONTROL_FILES[p.name]}; not backed up — re-mint after restore)")
            continue
        if p.is_dir():
            raise StateError(f"unexpected directory under control store: {store_rel}/{p.name}")
        if not is_control_state_or_backup(p.name):
            raise StateError(f"unrecognized control-store file {store_rel}/{p.name}; update hub-state.py's allowlist before backing up (never drop state silently)")
        copy[f"{store_rel}/{p.name}"] = p
    if not (control_dir / "workspace.json").is_file():
        raise StateError(f"required state file missing: {store_rel}/workspace.json")
    # secrets/: strict custody allowlist (unknown names are a stop, not a silent skip)
    secrets_dir = data / "secrets"
    if not secrets_dir.is_dir():
        raise StateError(f"secrets dir not found: {secrets_dir}")
    root_rel = role["root_public_key_file"]
    root_name = Path(root_rel).name if root_rel and not root_rel.startswith("/") and Path(root_rel).parent == Path("secrets") else None
    for p in sorted(secrets_dir.iterdir()):
        if p.is_dir():
            raise StateError(f"unexpected directory under secrets/: {p.name}")
        if p.name in ALLOWED_SECRET_NAMES or any(rx.match(p.name) for rx in ALLOWED_SECRET_PATTERNS) or p.name == root_name:
            copy[f"secrets/{p.name}"] = p
        else:
            raise StateError(f"unrecognized file under secrets/: {p.name} (custody stop)")
    # root files
    for name in ROOT_FILES:
        p = data / name
        if p.is_file():
            copy[name] = p
        elif p.exists() and not p.is_file():
            raise StateError(f"unexpected non-file at hub data root: {name}")
    mesh_key = data / "mesh" / "broker.key"
    if mesh_key.is_file():
        copy["mesh/broker.key"] = mesh_key
    if role["root_public_key_file"]:
        anchor = under_data(data, role["root_public_key_file"])
        if anchor.is_file():
            copy[str(anchor.relative_to(data))] = anchor
    # workspace/ files root (may be large; part of hub state)
    ws_dir = data / "workspace"
    if ws_dir.is_dir():
        for root, dirs, files in os.walk(ws_dir):
            dirs.sort()
            for name in sorted(files):
                p = Path(root) / name
                if p.is_symlink():
                    raise StateError(f"symlink under workspace/ is not backed up: {p.relative_to(data)}")
                copy[str(p.relative_to(data))] = p
    # top-level unmanaged files are reported, never copied
    known_top = {"role.json", "secrets", "mesh", "workspace", "control", store_rel} | set(ROOT_FILES) | set(EXCLUDED_DIRS)
    for p in sorted(data.iterdir()):
        if p.name in known_top:
            continue
        if p.is_dir():
            unknown.append(p.name + "/")
        elif p.is_file():
            unknown.append(p.name)
    for name, why in EXCLUDED_DIRS.items():
        if (data / name).is_dir():
            excluded.append(f"{name}/ ({why})")
    return role, copy, excluded, unknown


def validate_state_files(data: Path, role: dict, allow_stale: bool, scope_label: str) -> dict:
    """Validate the managed state (used by backup pre-check and verify-on-kit)."""
    store_rel = role["store_dir"]
    control_dir = data / store_rel
    ws = load_json(control_dir / "workspace.json", f"{store_rel}/workspace.json")
    if not isinstance(ws, dict):
        raise StateError("workspace.json is not a JSON object")
    grant_epoch = ws.get("grant_epoch")
    if isinstance(grant_epoch, bool) or not isinstance(grant_epoch, int):
        raise StateError(f"workspace.json: grant_epoch must be an integer (got {grant_epoch!r})")
    if role["min_epoch"] > grant_epoch:
        raise StateError(f"role.json min_epoch {role['min_epoch']} > workspace grant_epoch {grant_epoch}; the hub would refuse the chain")
    if role["min_epoch"] < 0:
        raise StateError("role.json min_epoch must be non-negative")
    # custody
    seed_path = under_data(data, role["subkey_key_file"])
    cert_path = under_data(data, role["subkey_certificate_file"])
    if not seed_path.is_file():
        raise StateError(f"subkey seed missing: {role['subkey_key_file']}")
    if not cert_path.is_file():
        raise StateError(f"subkey certificate missing: {role['subkey_certificate_file']}")
    if mode_of(seed_path) not in (0o600, 0o400):
        raise StateError(f"subkey seed {role['subkey_key_file']} is mode {mode_of(seed_path):04o}; expected owner-only")
    if cert_path.resolve().parent == control_dir.resolve() or str(cert_path.resolve()).startswith(str(control_dir.resolve()) + os.sep):
        raise StateError("subkey certificate must not be inside the control store")
    cert = load_json(cert_path, "subkey certificate")
    cert_info = cert_summary(cert, grant_epoch, allow_stale)
    cert_info["file"] = role["subkey_certificate_file"]
    cert_info["seed_file"] = role["subkey_key_file"]
    root_anchor = None
    if role["root_public_key_file"]:
        anchor_path = under_data(data, role["root_public_key_file"])
        if not anchor_path.is_file():
            raise StateError(f"root anchor file missing: {role['root_public_key_file']}")
        text = anchor_path.read_text(encoding="utf-8")
        if not re.fullmatch(r"[0-9a-f]{64}\n?", text):
            raise StateError(f"root anchor {role['root_public_key_file']} is not one 64-lowercase-hex Ed25519 public key")
        root_anchor = {"file": role["root_public_key_file"], "present": True}
    else:
        root_anchor = {"file": None, "present": False, "anchor": "compiled build pin"}
    identity = (data / "identity.key").is_file()
    if not identity:
        raise StateError("identity.key missing (the hub's node identity; workspace.hub names this node id)")
    if data.joinpath("identity.key").stat().st_size == 0:
        raise StateError("identity.key is empty")
    refresh_path = control_dir / "refresh.json"
    control_refresh = None
    if refresh_path.exists() or refresh_path.is_symlink():
        control_refresh = validate_refresh_store(refresh_path)
    transient = sorted(p.name for p in control_dir.iterdir()
                       if p.name in TRANSIENT_CONTROL_FILES and p.is_file() and not p.is_symlink())
    tokens_present = (control_dir / "tokens.json").is_file()
    devices_present = (control_dir / "devices.json").is_file()
    tokens_count = None
    if tokens_present:
        toks = load_json(control_dir / "tokens.json", "tokens.json")
        tokens_count = len(toks) if isinstance(toks, list) else None
    devices_count = None
    if devices_present:
        devs = load_json(control_dir / "devices.json", "devices.json")
        devices_count = len(devs) if isinstance(devs, list) else None
    refresh = (data / "entry-sessions.json").is_file()
    return {
        "workspace": {
            "grant_epoch": grant_epoch,
            "hub_present": isinstance(ws.get("hub"), str) and bool(ws.get("hub")),
            "workspace_id_sha256": hashlib.sha256(str(ws.get("id", "")).encode("utf-8")).hexdigest() if "id" in ws else None,
            "mesh_present": isinstance(ws.get("mesh"), dict),
        },
        "control": {
            "store_dir": store_rel,
            "present": sorted(p.name for p in control_dir.iterdir() if p.name in CONTROL_FILES),
            "refresh": control_refresh,
            "transient": transient,
            "tokens_count": tokens_count,
            "devices_count": devices_count,
        },
        "custody": {"certificate": cert_info, "root_anchor": root_anchor,
                    "seeds": sorted(p.name for p in (data / "secrets").glob("epoch-*.seed"))},
        "identity_present": identity,
        "refresh_store_present": refresh,
        "scope": scope_label,
    }


def write_kit_manifest(kit: Path, doc: dict) -> None:
    out = kit / MANIFEST
    tmp = kit / f".{MANIFEST}.tmp.{os.getpid()}"
    with open(tmp, "w", encoding="utf-8") as fh:
        json.dump(doc, fh, indent=2, sort_keys=True)
        fh.write("\n")
    os.chmod(tmp, 0o600)
    os.replace(tmp, out)


def cmd_backup(args) -> int:
    data = Path(args.hub_data).resolve()
    kit = Path(args.kit).resolve()
    if not data.is_dir():
        raise StateError(f"hub data dir not found: {data}")
    if kit == data or data in kit.parents:
        raise StateError(f"kit must be outside the hub data dir: {kit}")
    if lock_held(data):
        raise StateError("the hub is running (control.lock is held); stop summrise-hub before backing up")
    bad = scan_root_seed(data)
    if bad:
        raise StateError("root/foreign seed material under hub data (custody stop): " + "; ".join(bad[:8]))
    role, copy, excluded, unknown = collect_paths(data)
    state = validate_state_files(data, role, args.allow_stale_cert, "backup-source")
    if kit.exists():
        if not kit.is_dir():
            raise StateError(f"kit path exists and is not a directory: {kit}")
        if any(kit.iterdir()):
            raise StateError(f"kit dir is not empty: {kit} (refusing to overwrite an existing kit; use a new --kit dir)")
    kit.mkdir(parents=True, exist_ok=True)
    os.chmod(kit, 0o700)
    files = []
    for rel in sorted(copy):
        src = copy[rel]
        dst = kit / rel
        dst.parent.mkdir(parents=True, exist_ok=True)
        # every kit dir under the root is 0700
        os.chmod(dst.parent, 0o700)
        for parent in dst.parents:
            if parent == kit:
                break
            os.chmod(parent, 0o700)
        digest = sha256_file(src)
        size = src.stat().st_size
        src_mode = mode_of(src)
        shutil.copyfile(src, dst)
        os.chmod(dst, 0o600)
        files.append({"path": rel, "bytes": size, "sha256": digest, "source_mode": f"{src_mode:04o}"})
    manifest = {
        "schema": SCHEMA,
        "kind": "hub-state-kit",
        "created_at": utc_now(),
        "tool": "scripts/deploy/hub-state.py",
        "hub_data": str(data),
        "files": files,
        "total_files": len(files),
        "total_bytes": sum(f["bytes"] for f in files),
        "state": state,
        "excluded": excluded,
        "excluded_unknown": unknown,
        "notes": [
            "The kit is secret (custody seeds, operator token, refresh hashes, node identity): keep 0700/0600, never in the repo or chat.",
            "control/refresh.json (C5c-1 hub-only, hash-only browser refresh rows) is preserved; control/login.code is transient (<=2 min) and is not copied — re-mint with --login-link after a restore.",
            "import/ and evidence/ are excluded; the legacy console rollback kit was retired from the tree in 2.2.17 (git history holds it).",
            "No root seed is present (root seed stays with the offline holder and is never on the hub).",
        ],
    }
    # Re-read the staged files to prove the copy is complete before publishing the manifest.
    for entry in files:
        p = kit / entry["path"]
        if sha256_file(p) != entry["sha256"] or p.stat().st_size != entry["bytes"]:
            raise StateError(f"staged copy mismatch for {entry['path']}; kit incomplete")
    write_kit_manifest(kit, manifest)
    if args.out:
        Path(args.out).write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n", encoding="utf-8")
        os.chmod(args.out, 0o600)
    print(f"hub-state: BACKUP_OK kit={kit} files={manifest['total_files']} bytes={manifest['total_bytes']}")
    ctl = state["control"]
    refresh_note = f"control_refresh_rows={ctl['refresh']['rows']}" if ctl["refresh"] else "control_refresh=absent"
    transient_note = ("; transient skipped: " + ", ".join(ctl["transient"])) if ctl["transient"] else ""
    print(f"hub-state: workspace grant_epoch={state['workspace']['grant_epoch']} hub_present={state['workspace']['hub_present']} "
          f"tokens={ctl['tokens_count']} devices={ctl['devices_count']} {refresh_note} "
          f"refresh_store={state['refresh_store_present']} cert_epoch={state['custody']['certificate']['epoch']} "
          f"cert_left_h={state['custody']['certificate']['left_h']}{transient_note}")
    if state["custody"]["certificate"]["stale_warning"]:
        print("hub-state: WARNING certificate is older than 7 days; renew before the restored hub starts", file=sys.stderr)
    if unknown:
        print("hub-state: note: unmanaged files were not copied: " + ", ".join(unknown[:8]), file=sys.stderr)
    return 0


def read_manifest(kit: Path) -> dict:
    if not kit.is_dir():
        raise StateError(f"kit dir not found: {kit}")
    mf = kit / MANIFEST
    if not mf.is_file():
        raise StateError(f"kit has no {MANIFEST}: {kit}")
    try:
        doc = json.loads(mf.read_text(encoding="utf-8"))
    except Exception as exc:
        raise StateError(f"kit manifest unreadable: {exc}")
    if not isinstance(doc, dict) or doc.get("schema") != SCHEMA or doc.get("kind") != "hub-state-kit":
        raise StateError(f"kit manifest schema is not {SCHEMA} hub-state-kit")
    if not isinstance(doc.get("files"), list) or not doc["files"]:
        raise StateError("kit manifest lists no files")
    for entry in doc["files"]:
        if not isinstance(entry, dict) or not isinstance(entry.get("path"), str):
            raise StateError("kit manifest has a malformed file entry")
        rel = entry["path"]
        if rel.startswith("/") or ".." in Path(rel).parts:
            raise StateError(f"kit manifest path escapes the kit: {rel}")
        if "sha256" not in entry or not isinstance(entry["sha256"], str) or not HEX64.fullmatch(entry["sha256"]):
            raise StateError(f"kit manifest hash malformed for {rel}")
        if not isinstance(entry.get("bytes"), int):
            raise StateError(f"kit manifest bytes malformed for {rel}")
    return doc


def verify_kit(kit: Path, allow_stale: bool, scope_label: str) -> dict:
    manifest = read_manifest(kit)
    listed = {e["path"] for e in manifest["files"]}
    # Transient control entries are never kit state: fail on a manifest claim before the generic
    # structural allowlist turns it into a less specific message.
    listed_names = {Path(r).name for r in listed}
    if "control.lock" in listed_names:
        raise StateError("kit must not carry control.lock")
    if "login.code" in listed_names:
        raise StateError("kit must not carry login.code (transient one-time login code; re-mint with --login-link after restore)")
    # no unlisted files in the kit (except the manifest itself)
    actual = set()
    for root, dirs, files in os.walk(kit):
        for name in files:
            rel = os.path.relpath(os.path.join(root, name), kit)
            if rel == MANIFEST:
                continue
            actual.add(rel)
        for name in dirs:
            p = Path(root) / name
            if p.is_symlink():
                raise StateError(f"kit contains a symlink: {p.relative_to(kit)}")
    if actual - listed:
        raise StateError("kit has unlisted files: " + ", ".join(sorted(actual - listed)[:8]))
    # every listed file exists, is 0600/0400, matches sha/bytes, and is one of the managed paths
    for entry in manifest["files"]:
        rel = entry["path"]
        p = kit / rel
        if p.is_symlink() or not p.is_file():
            raise StateError(f"kit file missing or not a regular file: {rel}")
        if mode_of(p) not in (0o600, 0o400):
            raise StateError(f"kit file {rel} is mode {mode_of(p):04o}; expected 0600")
        if p.stat().st_size != entry["bytes"]:
            raise StateError(f"kit file {rel} size {p.stat().st_size} != manifest {entry['bytes']}")
        if sha256_file(p) != entry["sha256"]:
            raise StateError(f"kit file {rel} sha256 mismatch")
    # role + control: the allowlist in the manifest must include workspace.json
    if "role.json" not in listed:
        raise StateError("kit is missing role.json")
    role = validate_role(load_json(kit / "role.json", "kit role.json"), "kit role.json")
    require_portable_paths(role)
    store = role["store_dir"]
    if f"{store}/workspace.json" not in listed:
        raise StateError(f"kit is missing {store}/workspace.json")
    root_files = set(ROOT_FILES) | {"mesh/broker.key"}
    if role["root_public_key_file"]:
        root_files.add(role["root_public_key_file"])
    # A transient entry under the store is never kit state even if it was left unlisted/unwritten
    # to the manifest (a directory named login.code would otherwise slip past the file checks).
    for transient in ("control.lock", "login.code"):
        candidate = kit / store / transient
        if candidate.exists() or candidate.is_symlink():
            raise StateError(f"kit must not carry {store}/{transient} (transient control-store entry)")
    # structural allowlist: only managed paths may appear
    for rel in listed:
        if rel in root_files or rel.startswith("workspace/"):
            continue
        if rel.startswith(store + "/"):
            if not is_control_state_or_backup(rel[len(store) + 1:]):
                raise StateError(f"kit holds an unrecognized control-store file: {rel}")
            continue
        if rel.startswith("control/"):
            raise StateError(f"kit holds a control-store path outside role.json store_dir ({store}): {rel}")
        if rel.startswith("secrets/"):
            name = rel[len("secrets/"):]
            if "/" in name or not (name in ALLOWED_SECRET_NAMES or any(rx.match(name) for rx in ALLOWED_SECRET_PATTERNS)):
                raise StateError(f"kit holds an unrecognized secret path: {rel}")
            continue
        raise StateError(f"kit holds an unrecognized path: {rel}")
    if "identity.key" not in listed:
        raise StateError("kit is missing identity.key (hub node identity)")
    bad = scan_root_seed(kit)
    if bad:
        raise StateError("kit holds root/foreign seed material: " + "; ".join(bad[:8]))
    state = validate_state_files(kit, role, allow_stale, scope_label)
    # manifest state must agree with the files that are actually present (no stale manifest claims)
    if state["workspace"]["grant_epoch"] != manifest.get("state", {}).get("workspace", {}).get("grant_epoch"):
        raise StateError("kit manifest workspace grant_epoch does not match the files")
    cert_epoch = state["custody"]["certificate"]["epoch"]
    if cert_epoch != state["workspace"]["grant_epoch"]:
        raise StateError(f"certificate epoch {cert_epoch} != workspace grant_epoch {state['workspace']['grant_epoch']}")
    if not state["refresh_store_present"]:
        # A hub with no browser sessions yet is valid; record it rather than fail.
        state["refresh_store_note"] = "entry-sessions.json absent (no browser refresh sessions yet)"
    return {"manifest": manifest, "role": role, "state": state}


def cmd_verify(args) -> int:
    kit = Path(args.kit).resolve()
    result = verify_kit(kit, args.allow_stale_cert, "kit")
    state = result["state"]
    report = {"action": "verify", "at": utc_now(), "kit": str(kit), "ok": True,
              "files": result["manifest"]["total_files"], "bytes": result["manifest"]["total_bytes"],
              "state": state}
    if args.out:
        Path(args.out).write_text(json.dumps(report, indent=2, sort_keys=True) + "\n", encoding="utf-8")
        os.chmod(args.out, 0o600)
    ctl = state["control"]
    refresh_note = f"control_refresh_rows={ctl['refresh']['rows']}" if ctl["refresh"] else "control_refresh=absent"
    print(f"hub-state: VERIFY_OK kit={kit} files={report['files']} bytes={report['bytes']} "
          f"grant_epoch={state['workspace']['grant_epoch']} hub_present={state['workspace']['hub_present']} "
          f"cert_epoch={state['custody']['certificate']['epoch']} cert_left_h={state['custody']['certificate']['left_h']} "
          f"{refresh_note} refresh_store={state['refresh_store_present']}")
    if state["custody"]["certificate"]["stale_warning"]:
        print("hub-state: WARNING certificate is older than 7 days; renew before the restored hub starts", file=sys.stderr)
    if args.out:
        print(f"hub-state: report {args.out}")
    return 0


def resolve_owner(spec: str):
    if not spec:
        return None
    if ":" in spec:
        user, group = spec.split(":", 1)
    else:
        user, group = spec, None
    try:
        pw = pwd.getpwnam(user)
    except KeyError:
        raise StateError(f"owner user does not exist: {user}")
    if group:
        try:
            gr = grp.getgrnam(group)
            gid = gr.gr_gid
        except KeyError:
            raise StateError(f"owner group does not exist: {group}")
    else:
        gid = pw.pw_gid
    return pw.pw_uid, gid, user


def cmd_restore(args) -> int:
    kit = Path(args.kit).resolve()
    data = Path(args.hub_data).resolve()
    result = verify_kit(kit, args.allow_stale_cert, "restore-kit")
    manifest = result["manifest"]
    owner = resolve_owner(args.owner)
    if args.owner and os.geteuid() != 0:
        raise StateError("--owner requires root (chown)")
    if args.apply and lock_held(data):
        raise StateError("the hub is running (control.lock is held); stop summrise-hub before restoring")
    _ = owner
    # Managed paths that exist at the destination (only these are archived/replaced).
    managed_top = {"role.json", "identity.key", "entry-sessions.json", "state.json", "events.jsonl",
                   "workspace-pin.json", "secrets", "mesh", "workspace"}
    store_rel = result["role"]["store_dir"]
    managed_top |= {store_rel}
    existing = sorted(p.name for p in data.iterdir() if p.name in managed_top) if data.is_dir() else []
    if existing and not args.force:
        raise StateError(f"destination already holds hub state ({', '.join(existing)}); pass --force to archive it to a sibling dir and restore")
    archive = None
    if existing:
        archive = Path(str(data) + f".pre-restore-{utc_stamp()}")
    plan = {"action": "restore", "at": utc_now(), "kit": str(kit), "hub_data": str(data),
            "apply": bool(args.apply), "files": manifest["total_files"], "bytes": manifest["total_bytes"],
            "existing_archived": existing, "archive_dir": str(archive) if archive else None,
            "grant_epoch": result["state"]["workspace"]["grant_epoch"],
            "cert_epoch": result["state"]["custody"]["certificate"]["epoch"]}
    if not args.apply:
        print(f"hub-state: RESTORE_DRY_RUN kit={kit} -> {data}: {manifest['total_files']} files, {manifest['total_bytes']} bytes; "
              f"grant_epoch={plan['grant_epoch']}; existing={existing or 'none'}"
              + (f"; would archive to {archive}" if archive else "")
              + ("; pass --apply to write" if not existing else "; --force will archive the existing state before replacing"))
        if args.out:
            Path(args.out).write_text(json.dumps(plan, indent=2, sort_keys=True) + "\n", encoding="utf-8")
            os.chmod(args.out, 0o600)
        return 0
    # --apply
    if data.exists():
        if not data.is_dir():
            raise StateError(f"destination is not a directory: {data}")
        if data.is_symlink():
            raise StateError(f"destination must not be a symlink: {data}")
    data.parent.mkdir(parents=True, exist_ok=True)
    if not data.exists():
        data.mkdir(mode=0o700)
        os.chmod(data, 0o700)
    if owner and os.geteuid() == 0:
        os.chown(data, owner[0], owner[1])
    if existing:
        assert archive is not None
        if archive.exists():
            raise StateError(f"archive dir already exists: {archive}")
        archive.mkdir(mode=0o700)
        os.chmod(archive, 0o700)
        for name in existing:
            shutil.move(str(data / name), str(archive / name))
        if owner and os.geteuid() == 0:
            for root, dirs, files in os.walk(archive):
                os.chown(root, owner[0], owner[1])
                for n in dirs + files:
                    os.chown(os.path.join(root, n), owner[0], owner[1])
        print(f"hub-state: archived existing state to {archive}")
    # Write directories first (0700), then files atomically with recorded modes.
    dirs = set()
    for entry in manifest["files"]:
        d = Path(entry["path"]).parent
        while str(d) not in ("", "."):
            dirs.add(d)
            d = d.parent
    for d in sorted(dirs, key=lambda x: (len(x.parts), str(x))):
        p = data / d
        p.mkdir(parents=True, exist_ok=True)
        os.chmod(p, 0o700)
        if owner and os.geteuid() == 0:
            os.chown(p, owner[0], owner[1])
    for entry in manifest["files"]:
        rel = entry["path"]
        src = kit / rel
        dst = data / rel
        dst.parent.mkdir(parents=True, exist_ok=True)
        tmp = dst.parent / f".{dst.name}.restore.{os.getpid()}"
        shutil.copyfile(src, tmp)
        mode = int(str(entry.get("source_mode", "0600")), 8)
        # Secrets/identity/journal stay owner-only regardless of the recorded source mode.
        if rel.startswith("secrets/") or rel in ("identity.key", "events.jsonl", "mesh/broker.key"):
            mode = 0o600
        os.chmod(tmp, mode)
        if owner and os.geteuid() == 0:
            os.chown(tmp, owner[0], owner[1])
        os.replace(tmp, dst)
        if os.geteuid() == 0:
            # best-effort fsync the directory entry so a crash leaves a complete file or none
            try:
                fd = os.open(dst.parent, os.O_RDONLY)
                os.fsync(fd)
                os.close(fd)
            except OSError:
                pass
    if owner and os.geteuid() == 0:
        os.chown(data, owner[0], owner[1])
    # Re-verify the restored tree against the kit's manifest.
    for entry in manifest["files"]:
        p = data / entry["path"]
        if not p.is_file() or sha256_file(p) != entry["sha256"] or p.stat().st_size != entry["bytes"]:
            raise StateError(f"restored file mismatch: {entry['path']}")
    restored_state = validate_state_files(data, result["role"], args.allow_stale_cert, "restored")
    report = dict(plan)
    report.update({"ok": True, "restored_state": restored_state})
    if args.out:
        Path(args.out).write_text(json.dumps(report, indent=2, sort_keys=True) + "\n", encoding="utf-8")
        os.chmod(args.out, 0o600)
    print(f"hub-state: RESTORE_OK kit={kit} -> {data}: {manifest['total_files']} files, {manifest['total_bytes']} bytes; "
          f"grant_epoch={restored_state['workspace']['grant_epoch']} cert_epoch={restored_state['custody']['certificate']['epoch']}"
          + (f"; previous state archived at {archive}" if archive else ""))
    print("hub-state: next: verify custody/role (`scripts/deploy/hub-ceremony.sh --check`), start summrise-hub, then re-run hub-acceptance/exposure; nginx and the mirror/pointer were not touched; control/login.code is transient and was not restored (re-mint a link with --login-link if needed)")
    if restored_state["custody"]["certificate"]["stale_warning"]:
        print("hub-state: WARNING restored certificate is older than 7 days; renew before starting the hub", file=sys.stderr)
    return 0


def main(argv=None) -> int:
    p = argparse.ArgumentParser(description="Back up, verify or restore hub state (control/workspace/role/refresh/certs).",
                                formatter_class=argparse.RawDescriptionHelpFormatter, epilog=__doc__)
    sub = p.add_subparsers(dest="command", required=True)
    b = sub.add_parser("backup", help="copy hub state into a new 0700/0600 kit with a manifest")
    b.add_argument("--hub-data", default="/var/lib/summrise-hub")
    b.add_argument("--kit", required=True)
    b.add_argument("--allow-stale-cert", action="store_true", help="record a certificate older than 7 days instead of refusing")
    b.add_argument("--out", default="")
    v = sub.add_parser("verify", help="verify a kit (hashes, modes, custody, workspace/cert consistency)")
    v.add_argument("--kit", required=True)
    v.add_argument("--allow-stale-cert", action="store_true")
    v.add_argument("--out", default="")
    r = sub.add_parser("restore", help="restore a verified kit (dry-run unless --apply)")
    r.add_argument("--kit", required=True)
    r.add_argument("--hub-data", default="/var/lib/summrise-hub")
    r.add_argument("--apply", action="store_true")
    r.add_argument("--force", action="store_true", help="archive existing managed state to <hub-data>.pre-restore-<TS> and replace")
    r.add_argument("--owner", default="", help="USER[:GROUP] owner for restored files (requires root)")
    r.add_argument("--allow-stale-cert", action="store_true")
    r.add_argument("--out", default="")
    args = p.parse_args(argv)
    try:
        if args.command == "backup":
            return cmd_backup(args)
        if args.command == "verify":
            return cmd_verify(args)
        if args.command == "restore":
            return cmd_restore(args)
    except StateError as exc:
        print(f"hub-state: {exc}", file=sys.stderr)
        return 1
    return 2


if __name__ == "__main__":
    sys.exit(main())
