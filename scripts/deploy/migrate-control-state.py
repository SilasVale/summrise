#!/usr/bin/env python3
"""Copy-based migration of the old console control store into the hub's `<data>/control/`.

This is the deployment transform owned by the M4/M6 cutover (taskbook §4.2-§4.3, §1.5.2;
`c5b-m3b-design` §5, §8). It does **not** transform the console's store shapes: M3b reads the
console files/shapes directly under `<data>/control/`. What this tool does:

  inventory  read-only counts/fields/manifest of a console state directory; report has NO secrets.
             The source may be the real console root (`C:\\SummriseConsole`, where state files sit
             beside the exe/page/backups) or a state-only snapshot; non-allowlist entries are
             ignored/recorded, never copied. The allowlist is the 7 console-shape files, but a
             legacy store may legitimately have only 5 (join-codes/peer-revocations absent = empty).
             A legacy workspace row (e.g. `{"id","name"}` only) reads with defaults: grant_epoch 1,
             policy open for 1 principal, principals 1, no granted/members/service_grants/shares/mesh.
  import     copy the allowlisted state files present into `<hub-data>/<store_dir>/` (default `control`),
             then (production) run `summrise-device --designate-hub --data <hub-data>` OR leave
             `workspace.hub` unset for the runbook's designate step. `--hub-node-id` (set `hub` in
             `workspace.json`) exists only as a fixture/recovery option; production does not use it.
  compare    diff two inventory reports (before vs after); exit 1 on any structural difference.

What is never copied: `sessions.json`, `audit.db*`/`audit.jsonl`, `denials.db*`/`denials.jsonl`,
`p3-migration.json`, `login.code` (transient one-time code, <=2 min TTL), `refresh.json` (the
C5c-1 hub-only signed-in browser refresh store: hash-only rows, recorded as skipped and never
migrated into or over a hub store), `page/`, `installer/`, console logs/backups, the root seed /
subkey seeds (`*.seed`, `grant.key`, `subkey.*`), and `operator.token` (a config secret, copied
only when `--operator-token-dest` names an explicit destination outside the store).

Report contents are counts, field names, hashed workspace id, public device ids and file hashes;
token hashes, token names, operator token and seed bytes never appear. The source is read-only;
the destination is written atomically (temp+rename, 0600) into a 0700 directory. Refuses a
non-empty destination without `--force`; refuses a malformed allowlisted state file (STOP, no silent
quarantine); ignores non-state files in the console root (recorded under `excluded.unknown`, never
copied); refuses `grant_epoch == 0` unless explicitly overridden (epoch-0 needs the M4 ceremony).

Usage:
  migrate-control-state.py inventory --source DIR [--report FILE] [--now-ms N]
  migrate-control-state.py import --source DIR --hub-data DIR [--store-dir control] [--report FILE]
        [--dry-run] [--force] [--role-json PATH] [--designate-hub] [--device-binary PATH]
        [--hub-node-id HEX] [--operator-token-dest PATH] [--allow-epoch-0]
  migrate-control-state.py compare --before REPORT --after REPORT

Exit codes: 0 ok, 1 refused/failed or comparison differs, 2 usage error.
"""
from __future__ import annotations

import argparse
import datetime
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

SCHEMA = 1
CONTROL_FILES = (
    "workspace.json",
    "tokens.json",
    "devices.json",
    "codes.json",
    "join-codes.json",
    "connections.json",
    "peer-revocations.json",
)
REQUIRED_CONTROL = ("workspace.json",)
HEX64 = re.compile(r"^[0-9a-f]{64}$")

SKIP_NAMES = {
    "sessions.json": "sessions are not migrated; browsers re-sign in",
    "operator.token": "config secret: copied only with --operator-token-dest, never into control/",
    "login.code": "one-time login code (transient, <=2 min TTL, hash-only; never migrated)",
    "refresh.json": "hub-only C5c-1 browser refresh store (hash-only rows; never migrated from or over a hub store)",
    "p3-migration.json": "console-only migration marker",
    "control.lock": "control-store lock; not migrated",
    "audit.jsonl": "audit archive (exported separately)",
    "denials.jsonl": "denials archive (exported separately)",
}
SKIP_PREFIXES = {
    "audit.db": "audit database (exported/archived separately)",
    "denials.db": "denials database (exported/archived separately)",
    "console.log": "console log",
}
SKIP_DIRS = {
    "page": "console-only page directory (embedded page in 2.1.0)",
    "installer": "console-only installer staging",
    "logs": "console logs",
    "backups": "console backup copies",
}
CUSTODY_NAMES = {"grant.seed", "grant.key", "subkey.seed", "subkey.cert.json"}
WORKSPACE_DEFAULT_FIELDS = ("grant_epoch", "policy", "principals", "granted", "members",
                            "service_grants", "shares", "mesh")


class MigrationError(Exception):
    pass


def utc_now():
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def is_custody_name(name: str) -> bool:
    low = name.lower()
    return (low in CUSTODY_NAMES or low.endswith(".seed") or low.startswith("grant.seed")
            or low.startswith("grant.key") or low.startswith("subkey.") or low.startswith("root.seed"))


def rows_of(obj, what: str):
    """Return the row list from a console store file (list, or a wrapper with a known list key)."""
    if isinstance(obj, list):
        return obj
    if isinstance(obj, dict):
        for key in ("devices", "tokens", "codes", "rows", "items", "entries", "connections"):
            val = obj.get(key)
            if isinstance(val, list):
                return val
        if all(isinstance(v, dict) for v in obj.values()):
            return list(obj.values())
    raise MigrationError(f"{what}: expected a JSON list of rows (or a wrapped row list)")


def as_int(value, what: str, default=None):
    if value is None:
        if default is not None:
            return default
        raise MigrationError(f"{what}: missing integer")
    if isinstance(value, bool) or not isinstance(value, int):
        raise MigrationError(f"{what}: expected an integer, got {type(value).__name__}")
    return value


def count_items(value):
    if isinstance(value, (list, dict)):
        return len(value)
    return 0


def read_json(path: Path, what: str):
    try:
        raw = path.read_bytes()
    except OSError as exc:
        raise MigrationError(f"cannot read {what} ({path}): {exc}") from exc
    try:
        return json.loads(raw.decode("utf-8")), raw
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise MigrationError(f"{what} is not valid JSON ({path}): {exc}") from exc


def _token_kind(tok):
    kind = tok.get("kind")
    if kind is None:
        return "(absent)"
    if isinstance(kind, str):
        return kind
    return json.dumps(kind, sort_keys=True)


def _token_role(tok):
    role = tok.get("role")
    if role is None:
        return "(absent)"
    return role if isinstance(role, str) else json.dumps(role, sort_keys=True)


def _is_expired(row, now_ms):
    exp = row.get("expires_at_ms")
    return isinstance(exp, int) and not isinstance(exp, bool) and exp <= now_ms


def _is_spent(row):
    if row.get("spent") is True:
        return True
    if row.get("spent_at_ms") not in (None, 0, False):
        return True
    if row.get("used") is True:
        return True
    if row.get("status") == "spent":
        return True
    return False


def inventory_workspace(obj, now_ms):
    if not isinstance(obj, dict):
        raise MigrationError("workspace.json: expected a JSON object")
    epoch_present = "grant_epoch" in obj
    epoch = as_int(obj.get("grant_epoch"), "workspace.json grant_epoch") if epoch_present else 1
    wid = obj.get("id")
    if not isinstance(wid, str) or not wid:
        raise MigrationError("workspace.json: missing id")
    principals_present = "principals" in obj
    principals_raw = obj.get("principals")
    if isinstance(principals_raw, int) and not isinstance(principals_raw, bool):
        principals_effective = max(1, principals_raw)
    else:
        principals_effective = 1
    policy_present = "policy" in obj
    policy_raw = obj.get("policy")
    # Console read defaults: absent policy is computed from the persisted principal count
    # (`WorkspacePolicy::default_for`: one principal = open, more = strict); absent principals = 1.
    policy_effective = policy_raw if policy_present else ("open" if principals_effective <= 1 else "strict")
    defaults_applied = [k for k in WORKSPACE_DEFAULT_FIELDS if k not in obj]
    fields = {}
    for key in ("id", "name", "policy", "principals", "granted", "grant_epoch", "members",
                "service_grants", "shares", "mesh", "hub"):
        present = key in obj
        entry = {"present": present}
        if present:
            val = obj[key]
            entry["type"] = type(val).__name__
            if key in ("principals", "grant_epoch"):
                entry["value"] = val if isinstance(val, int) and not isinstance(val, bool) else None
            elif key in ("members", "service_grants", "shares", "granted"):
                entry["count"] = count_items(val)
            elif key == "mesh":
                entry["present_non_null"] = val is not None
            entry["count"] = count_items(val) if key in ("members", "service_grants", "shares", "granted") else entry.get("count")
        fields[key] = entry
    return {
        "id_sha256": sha256_bytes(wid.encode("utf-8")),
        "grant_epoch": epoch,
        "grant_epoch_present": epoch_present,
        "policy": policy_raw,
        "policy_present": policy_present,
        "policy_effective": policy_effective,
        "principals": principals_raw,
        "principals_present": principals_present,
        "principals_effective": principals_effective,
        "defaults_applied": defaults_applied,
        "fields": fields,
        "members_count": count_items(obj.get("members")),
        "service_grants_count": count_items(obj.get("service_grants")),
        "shares_count": count_items(obj.get("shares")),
        "mesh_present": obj.get("mesh") is not None,
        "hub_present": "hub" in obj and obj.get("hub") not in (None, ""),
        "hub": obj.get("hub") if isinstance(obj.get("hub"), str) else None,
    }


def inventory_tokens(obj, now_ms):
    rows = rows_of(obj, "tokens.json")
    by_kind, by_role, fields = {}, {}, set()
    epoch_present = epoch_absent = expired = live = 0
    for idx, row in enumerate(rows):
        if not isinstance(row, dict):
            raise MigrationError(f"tokens.json: row {idx} is not an object")
        fields.update(row.keys())
        if "hash" not in row or not isinstance(row.get("hash"), str):
            raise MigrationError(f"tokens.json: row {idx} has no hash")
        kind = _token_kind(row)
        role = _token_role(row)
        by_kind[kind] = by_kind.get(kind, 0) + 1
        by_role[role] = by_role.get(role, 0) + 1
        if row.get("grant_epoch") is None:
            epoch_absent += 1
        else:
            epoch_present += 1
        if _is_expired(row, now_ms):
            expired += 1
        else:
            live += 1
    return {
        "total": len(rows),
        "by_kind": dict(sorted(by_kind.items())),
        "by_role": dict(sorted(by_role.items())),
        "epoch_present": epoch_present,
        "epoch_absent": epoch_absent,
        "expired": expired,
        "live": live,
        "fields_present": sorted(fields),
        "hash_values_included": False,
    }


def inventory_devices(obj, now_ms):
    rows = rows_of(obj, "devices.json")
    fields = set()
    ids = []
    for idx, row in enumerate(rows):
        if not isinstance(row, dict):
            raise MigrationError(f"devices.json: row {idx} is not an object")
        fields.update(row.keys())
        did = row.get("id") or row.get("device_id")
        if isinstance(did, str) and did:
            ids.append(did)
    return {"count": len(rows), "ids": sorted(ids), "fields_present": sorted(fields)}


def inventory_codes(obj, now_ms):
    rows = rows_of(obj, "codes.json")
    fields = set()
    spent = expired = unspent = 0
    for idx, row in enumerate(rows):
        if not isinstance(row, dict):
            raise MigrationError(f"codes.json: row {idx} is not an object")
        fields.update(row.keys())
        if _is_spent(row):
            spent += 1
        elif _is_expired(row, now_ms):
            expired += 1
        else:
            unspent += 1
    return {"total": len(rows), "unspent": unspent, "spent": spent, "expired": expired,
            "fields_present": sorted(fields), "hashes_included": False}


def inventory_joins(obj, now_ms):
    rows = rows_of(obj, "join-codes.json")
    fields = set()
    roles, spent, expired, outstanding = {}, 0, 0, 0
    for idx, row in enumerate(rows):
        if not isinstance(row, dict):
            raise MigrationError(f"join-codes.json: row {idx} is not an object")
        fields.update(row.keys())
        role = row.get("role")
        if isinstance(role, str):
            roles[role] = roles.get(role, 0) + 1
        if _is_spent(row):
            spent += 1
        elif _is_expired(row, now_ms):
            expired += 1
        else:
            outstanding += 1
    return {"total": len(rows), "outstanding": outstanding, "spent": spent, "expired": expired,
            "by_role": dict(sorted(roles.items())), "fields_present": sorted(fields), "hashes_included": False}


def inventory_connections(obj, now_ms):
    if isinstance(obj, list):
        count = len(obj)
        kind = "list"
    elif isinstance(obj, dict):
        kind = "dict"
        lists = [v for v in obj.values() if isinstance(v, list)]
        count = sum(len(v) for v in lists) if lists else len(obj)
    else:
        raise MigrationError("connections.json: expected a list or object")
    return {"present": True, "shape": kind, "count": count}


def inventory_revocations(obj, now_ms):
    if isinstance(obj, list):
        return {"present": True, "revocation_epoch": None, "count": len(obj), "keys": []}
    if not isinstance(obj, dict):
        raise MigrationError("peer-revocations.json: expected a snapshot object or list")
    epoch = obj.get("revocation_epoch")
    count = 0
    for key in ("revocations", "revoked", "entries", "ids", "revoked_ids"):
        if isinstance(obj.get(key), list):
            count = len(obj[key])
            break
    return {"present": True, "revocation_epoch": epoch if isinstance(epoch, int) and not isinstance(epoch, bool) else None,
            "count": count, "keys": sorted(obj.keys())}


def classify_entry(name: str, is_dir: bool):
    """Return (kind, reason) for a top-level entry: control, skip, custody, unknown."""
    if name in CONTROL_FILES and not is_dir:
        return "control", None
    if name in SKIP_NAMES and not is_dir:
        return "skip", SKIP_NAMES[name]
    for prefix, reason in SKIP_PREFIXES.items():
        if name.startswith(prefix):
            return "skip", reason
    if is_custody_name(name) and not is_dir:
        return "custody", "custody material (root/subkey seed); never copied; holder-owned"
    if is_dir and name in SKIP_DIRS:
        return "skip", SKIP_DIRS[name]
    if not is_dir and (name.endswith(".bak") or name.endswith(".bad") or name.endswith(".tmp")):
        return "skip", "console backup/temp/repair copy (not live state)"
    if not is_dir and name.endswith(".log"):
        return "skip", "console log"
    return "unknown", "unrecognized entry in the console data directory"


def manifest_of(directory: Path, names):
    rows = []
    for name in sorted(names):
        path = directory / name
        rows.append({"path": name, "bytes": path.stat().st_size, "sha256": sha256_file(path)})
    return rows


def inventory_dir(directory: Path, allow_unknown=False, now_ms=None, include_manifest=True):
    if not directory.is_dir():
        raise MigrationError(f"source data dir does not exist: {directory}")
    now_ms = int(datetime.datetime.now(datetime.timezone.utc).timestamp() * 1000) if now_ms is None else now_ms
    entries = sorted(directory.iterdir(), key=lambda p: p.name)
    control_present = []
    skipped, custody, unknown, absent = [], [], [], []
    for path in entries:
        kind, reason = classify_entry(path.name, path.is_dir())
        if kind == "control":
            control_present.append(path.name)
        elif kind == "skip":
            skipped.append({"name": path.name, "reason": reason})
        elif kind == "custody":
            custody.append({"name": path.name, "reason": reason})
        else:
            unknown.append(path.name)
    for name in CONTROL_FILES:
        if name not in control_present:
            absent.append(name)
    if not any(name in control_present for name in REQUIRED_CONTROL):
        raise MigrationError("source data dir has no workspace.json; not a console control store")
    parsed = {}
    for name in control_present:
        path = directory / name
        if path.is_dir():
            raise MigrationError(f"{name}: expected a file, found a directory")
        obj, raw = read_json(path, name)
        parsed[name] = (obj, raw)

    inv = {
        "schema": SCHEMA,
        "kind": "console-control-inventory",
        "at": utc_now(),
        "source": {"path": str(directory)},
        "files": {
            "present": control_present,
            "absent": absent,
            "manifest": manifest_of(directory, control_present) if include_manifest else [],
        },
        "workspace": None,
        "tokens": {"total": 0, "by_kind": {}, "by_role": {}, "epoch_present": 0, "epoch_absent": 0,
                   "expired": 0, "live": 0, "fields_present": [], "hash_values_included": False, "absent": True},
        "devices": {"count": 0, "ids": [], "fields_present": [], "absent": True},
        "codes": {"total": 0, "unspent": 0, "spent": 0, "expired": 0, "fields_present": [], "hashes_included": False, "absent": True},
        "joins": {"total": 0, "outstanding": 0, "spent": 0, "expired": 0, "by_role": {}, "fields_present": [], "hashes_included": False, "absent": True},
        "connections": {"present": False, "shape": None, "count": 0},
        "revocations": {"present": False, "revocation_epoch": None, "count": 0, "keys": []},
        "excluded": {"skipped": skipped, "custody": custody, "unknown": unknown},
        "operator_token": {"present": False, "bytes": None},
        "warnings": [],
        "ok": True,
    }
    if "workspace.json" in parsed:
        inv["workspace"] = inventory_workspace(parsed["workspace.json"][0], now_ms)
        defaulted = inv["workspace"].get("defaults_applied") or []
        if defaulted:
            inv["warnings"].append(
                "workspace.json: legacy/minimal row; console-read defaults applied for absent field(s): "
                + ", ".join(defaulted))
    if "tokens.json" in parsed:
        inv["tokens"] = {**inventory_tokens(parsed["tokens.json"][0], now_ms), "absent": False}
    if "devices.json" in parsed:
        inv["devices"] = {**inventory_devices(parsed["devices.json"][0], now_ms), "absent": False}
    if "codes.json" in parsed:
        inv["codes"] = {**inventory_codes(parsed["codes.json"][0], now_ms), "absent": False}
    if "join-codes.json" in parsed:
        inv["joins"] = {**inventory_joins(parsed["join-codes.json"][0], now_ms), "absent": False}
    if "connections.json" in parsed:
        inv["connections"] = inventory_connections(parsed["connections.json"][0], now_ms)
    if "peer-revocations.json" in parsed:
        inv["revocations"] = inventory_revocations(parsed["peer-revocations.json"][0], now_ms)
    if "operator.token" in [p.name for p in entries]:
        p = directory / "operator.token"
        if p.is_file():
            inv["operator_token"] = {"present": True, "bytes": p.stat().st_size}
    if "tokens.json" not in parsed:
        inv["warnings"].append("tokens.json absent: no pre-existing tokens to preserve")
    for name in absent:
        if name != "tokens.json":
            inv["warnings"].append(f"{name} absent from source (reported; hub will treat as empty)")
    if custody:
        inv["warnings"].append("custody-shaped file(s) present in the data dir and NOT copied: "
                               + ", ".join(c["name"] for c in custody))
    if unknown:
        inv["warnings"].append(
            f"{len(unknown)} non-state file(s)/dir(s) in the source ignored (recorded in excluded.unknown; never copied)")
    raw_bytes = {name: parsed[name][1] for name in parsed}
    return inv, {name: parsed[name][0] for name in parsed}, raw_bytes


def _compare_inventories(before, after, allow_hub_added=True, allow_designate_norm=False):
    """Compare two inventories, allowing only the changes a successful designation makes.

    `summrise-device --designate-hub` does two things beyond setting `workspace.hub`: it
    normalizes the console's implicit workspace defaults into explicit fields (`grant_epoch: 1`,
    `principals: 1`) and it registers the hub's own node id as a device row.  Both are semantic
    no-ops for the migrated state (the effective values before and after are equal), but they
    change the raw presence shape, the device count, the devices.json hash and the workspace.json
    hash.  Without this allowance a real 9VH migration fails its own post-designate compare even
    though every preserved value is intact; see the real-console fixture test.
    """
    diffs = []

    def cmp(path, a, b):
        if a != b:
            diffs.append({"path": path, "before": a, "after": b})

    bw, aw = before.get("workspace") or {}, after.get("workspace") or {}
    for key in ("id_sha256", "grant_epoch", "grant_epoch_present", "policy", "policy_present",
                "policy_effective", "principals", "principals_present", "principals_effective",
                "defaults_applied", "members_count", "service_grants_count", "shares_count",
                "mesh_present"):
        if allow_designate_norm and key in (
                "grant_epoch_present", "principals", "principals_present", "defaults_applied"):
            continue
        cmp(f"workspace.{key}", bw.get(key), aw.get(key))
    # field presence/types for the required console fields
    bf = bw.get("fields", {})
    af = aw.get("fields", {})
    for key in ("id", "name", "policy", "principals", "granted", "grant_epoch", "members",
                "service_grants", "shares", "mesh"):
        if allow_designate_norm and key in ("grant_epoch", "principals"):
            continue
        cmp(f"workspace.fields.{key}", bf.get(key), af.get(key))
    if allow_designate_norm:
        # A designation may make an implicit default explicit, never drop a field that was
        # already explicit and never change its effective value.
        if bw.get("grant_epoch_present") and not aw.get("grant_epoch_present"):
            diffs.append({"path": "workspace.grant_epoch_present",
                          "before": True, "after": False})
        if bw.get("principals_present") and not aw.get("principals_present"):
            diffs.append({"path": "workspace.principals_present",
                          "before": True, "after": False})
        if aw.get("principals_present") and aw.get("principals") != aw.get("principals_effective"):
            diffs.append({"path": "workspace.principals",
                          "before": bw.get("principals_effective"),
                          "after": aw.get("principals")})
        before_defaults = set(bw.get("defaults_applied") or [])
        after_defaults = set(aw.get("defaults_applied") or [])
        if not after_defaults <= before_defaults or not ((before_defaults - after_defaults)
                                                         <= {"grant_epoch", "principals"}):
            diffs.append({"path": "workspace.defaults_applied",
                          "before": sorted(before_defaults),
                          "after": sorted(after_defaults)})
    if not allow_hub_added:
        cmp("workspace.hub_present", bw.get("hub_present"), aw.get("hub_present"))

    def strip_volatile(section, volatile):
        out = dict(section)
        for key in volatile:
            out.pop(key, None)
        return out

    cmp("tokens", strip_volatile(before.get("tokens", {}), ("expired", "live")),
        strip_volatile(after.get("tokens", {}), ("expired", "live")))
    bdev = before.get("devices", {})
    adev = after.get("devices", {})
    hub_id = aw.get("hub") if aw.get("hub_present") else None
    hub_device_added = False
    if allow_hub_added and allow_designate_norm and hub_id:
        b_ids = list(bdev.get("ids") or [])
        a_ids = list(adev.get("ids") or [])
        b_rest = {k: v for k, v in bdev.items() if k not in ("count", "ids")}
        a_rest = {k: v for k, v in adev.items() if k not in ("count", "ids")}
        hub_device_added = (
            bdev.get("count") == len(b_ids)
            and adev.get("count") == len(a_ids)
            and hub_id not in b_ids
            and sorted(b_ids + [hub_id]) == sorted(a_ids)
            and b_rest == a_rest
        )
    if not hub_device_added:
        cmp("devices", bdev, adev)
    cmp("codes", strip_volatile(before.get("codes", {}), ("expired", "unspent")),
        strip_volatile(after.get("codes", {}), ("expired", "unspent")))
    cmp("joins", strip_volatile(before.get("joins", {}), ("expired", "outstanding")),
        strip_volatile(after.get("joins", {}), ("expired", "outstanding")))
    cmp("connections", before.get("connections", {}), after.get("connections", {}))
    cmp("revocations", before.get("revocations", {}), after.get("revocations", {}))
    cmp("files.absent", before.get("files", {}).get("absent"), after.get("files", {}).get("absent"))
    return diffs


def _devices_only_hub_added(before_bytes, after_bytes, hub_id):
    """True when devices.json changed only by appending the hub's own node row.

    The inventory comparison can see the added id; this byte-level check makes sure no existing
    device row was rewritten and no second row was smuggled in.  Designate writes the file with a
    different JSON layout, so the bytes differ even when the rows are preserved.
    """
    if not hub_id or before_bytes is None or after_bytes is None:
        return False
    try:
        before = json.loads(before_bytes.decode("utf-8"))
        after = json.loads(after_bytes.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError):
        return False
    if not isinstance(before, list) or not isinstance(after, list):
        return False

    def by_id(rows):
        out = {}
        for row in rows:
            if not isinstance(row, dict) or not isinstance(row.get("id"), str) or not row["id"]:
                return None
            out[row["id"]] = row
        return out

    old, new = by_id(before), by_id(after)
    if old is None or new is None or hub_id in old:
        return False
    if set(new) != set(old) | {hub_id}:
        return False
    return all(new[device_id] == row for device_id, row in old.items())


def write_report(report, path):
    if not path:
        return
    p = Path(path)
    p.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    text = json.dumps(report, indent=2, sort_keys=False) + "\n"
    fd, tmp = tempfile.mkstemp(prefix=".report.", dir=str(p.parent))
    try:
        os.write(fd, text.encode("utf-8"))
        os.fchmod(fd, 0o600)
        os.close(fd)
        os.replace(tmp, p)
    except BaseException:
        try:
            os.close(fd)
        except OSError:
            pass
        try:
            os.unlink(tmp)
        except OSError:
            pass
        raise


def atomic_write(path: Path, data: bytes, mode=0o600):
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    fd, tmp = tempfile.mkstemp(prefix="." + path.name + ".", dir=str(path.parent))
    try:
        os.write(fd, data)
        os.fchmod(fd, mode)
        os.close(fd)
        os.replace(tmp, path)
    except BaseException:
        try:
            os.close(fd)
        except OSError:
            pass
        try:
            os.unlink(tmp)
        except OSError:
            pass
        raise


def validate_role(role_path: Path, hub_data: Path, store_dir: str):
    obj, _ = read_json(role_path, "role.json")
    problems = []
    if not isinstance(obj, dict) or obj.get("role") != "hub":
        problems.append("role must be hub")
    entry = obj.get("entry") if isinstance(obj, dict) else None
    control = obj.get("control") if isinstance(obj, dict) else None
    if not isinstance(entry, dict):
        problems.append("entry object missing")
    if not isinstance(control, dict):
        problems.append("control object missing")
    if problems:
        raise MigrationError("role.json: " + "; ".join(problems))
    r_store = control.get("store_dir")
    if not isinstance(r_store, str) or not r_store:
        raise MigrationError("role.json: control.store_dir missing")
    if r_store != store_dir:
        raise MigrationError(f"role.json control.store_dir is '{r_store}' but --store-dir is '{store_dir}'")
    epoch = control.get("min_epoch")
    if isinstance(epoch, bool) or not isinstance(epoch, int):
        raise MigrationError("role.json: control.min_epoch must be an integer")
    custody = {}
    for field in ("subkey_key_file", "subkey_certificate_file"):
        value = control.get(field)
        if not isinstance(value, str) or not value:
            raise MigrationError(f"role.json: control.{field} missing")
        p = Path(value) if os.path.isabs(value) else hub_data / value
        if not p.exists():
            raise MigrationError(f"custody file for control.{field} does not exist: {p}")
        if not p.is_file():
            raise MigrationError(f"custody path for control.{field} is not a file: {p}")
        mode = p.stat().st_mode & 0o777
        if field == "subkey_key_file" and mode & 0o077:
            raise MigrationError(f"subkey key file {p} is mode {oct(mode)}; expected owner-only (e.g. 0600)")
        custody[field] = {"exists": True, "mode": oct(mode)}
    # M4a: root anchor is public (64 lowercase hex) and named by control.root_public_key_file.
    # It is optional when the compiled build pin is the anchor, but when named the hub (and
    # --designate-hub) resolve it at open time, so a missing/malformed file is a STOP before the
    # copy. Never a root seed; a seed in this path is refused by shape.
    root_anchor = control.get("root_public_key_file")
    if root_anchor is not None:
        if not isinstance(root_anchor, str) or not root_anchor.strip():
            raise MigrationError("role.json: control.root_public_key_file must be a non-empty path")
        p = Path(root_anchor) if os.path.isabs(root_anchor) else hub_data / root_anchor
        if not p.exists():
            raise MigrationError(f"root anchor file for control.root_public_key_file does not exist: {p}")
        if not p.is_file():
            raise MigrationError(f"root anchor path for control.root_public_key_file is not a file: {p}")
        try:
            text = p.read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError) as exc:
            raise MigrationError(f"root anchor file {p} is unreadable: {exc}")
        if not re.fullmatch(r"[0-9a-f]{64}\n?", text):
            raise MigrationError(f"root anchor file {p} must hold one 64-lowercase-hex Ed25519 public key (optional trailing newline)")
        custody["root_public_key_file"] = {"exists": True, "path": root_anchor}
    return {"role_json": str(role_path), "store_dir": r_store, "min_epoch": epoch, "custody": custody}


def cmd_inventory(args):
    now_ms = args.now_ms
    inv, _, _ = inventory_dir(Path(args.source), allow_unknown=args.allow_unknown, now_ms=now_ms)
    inv["source"]["manifest_sha256"] = sha256_bytes(json.dumps(inv["files"]["manifest"], sort_keys=True).encode("utf-8"))
    write_report(inv, args.report)
    w = inv["workspace"]
    print(f"migrate-control-state: inventory source={args.source} workspace_id_sha256={w['id_sha256'][:16]}… "
          f"epoch={w['grant_epoch']} members={w['members_count']} service_grants={w['service_grants_count']} "
          f"shares={w['shares_count']} tokens={inv['tokens']['total']} devices={inv['devices']['count']} "
          f"codes={inv['codes']['total']} joins={inv['joins']['total']} revocations={inv['revocations']['count']} "
          f"connections={inv['connections'].get('count', 0)} "
          f"excluded={len(inv['excluded']['skipped'])} ignored={len(inv['excluded']['unknown'])} "
          f"custody={len(inv['excluded']['custody'])}")
    if w["hub_present"]:
        print(f"migrate-control-state: workspace.hub is already set ({w['hub']})")
    else:
        print("migrate-control-state: workspace.hub is UNSET (expected on a console store; designate after copy)")
    if inv["warnings"]:
        for warning in inv["warnings"]:
            print(f"migrate-control-state: WARN {warning}", file=sys.stderr)
    print("migrate-control-state: OK (read-only; report has no token/seed values)")
    return 0


def cmd_import(args):
    source = Path(args.source)
    hub_data = Path(args.hub_data)
    store_dir = args.store_dir
    if not re.match(r"^[A-Za-z0-9._-]+$", store_dir) or store_dir in (".", ".."):
        raise MigrationError(f"--store-dir must be a simple relative name (got {store_dir!r})")
    dest = hub_data / store_dir
    now_ms = args.now_ms
    if args.hub_node_id and args.designate_hub:
        raise MigrationError("--hub-node-id and --designate-hub are mutually exclusive")
    if args.hub_node_id and not HEX64.match(args.hub_node_id):
        raise MigrationError("--hub-node-id must be 64 lowercase hex (the hub's own node id)")
    if args.designate_hub:
        binary = Path(args.device_binary)
        if not (binary.is_file() and os.access(binary, os.X_OK)):
            raise MigrationError(f"--designate-hub needs an executable device binary at {binary} (pass --device-binary)")
        role_path = Path(args.role_json) if args.role_json else hub_data / "role.json"
        if not role_path.is_file():
            raise MigrationError(f"--designate-hub needs role.json (looked at {role_path}); install-hub writes it first")
    if args.operator_token_dest:
        tok_dest = Path(args.operator_token_dest).resolve()
        dest_resolved = dest.resolve()
        if tok_dest == dest_resolved or dest_resolved in tok_dest.parents:
            raise MigrationError("--operator-token-dest must be outside the control store directory")
        if not (source / "operator.token").is_file():
            raise MigrationError(f"--operator-token-dest given but {source}/operator.token does not exist")

    inv, parsed, raw = inventory_dir(source, allow_unknown=args.allow_unknown, now_ms=now_ms)
    ws = inv["workspace"]
    if ws["grant_epoch"] == 0 and not args.allow_epoch_0:
        raise MigrationError("source workspace grant_epoch is 0: the subkey-only hub control role cannot open/mint epoch 0; "
                             "run the M4 ceremony (epoch >= 1) before migration (or pass --allow-epoch-0 only for a dry review)")
    if ws["hub_present"] and not args.force:
        raise MigrationError("source workspace.json already carries 'hub'; this is not a pristine console store (pass --force to re-import)")
    role_check = None
    if args.role_json:
        role_check = validate_role(Path(args.role_json), hub_data, store_dir)
        if role_check["min_epoch"] > ws["grant_epoch"]:
            raise MigrationError(f"role.json min_epoch {role_check['min_epoch']} > workspace grant_epoch {ws['grant_epoch']}; the hub would refuse the chain")

    dest_existed = dest.exists()
    dest_entries = sorted(p.name for p in dest.iterdir()) if dest.is_dir() else []
    if dest.exists() and not dest.is_dir():
        raise MigrationError(f"destination {dest} exists and is not a directory")
    if dest_entries and not args.force:
        raise MigrationError(f"destination {dest} is not empty ({len(dest_entries)} entries); refusing without --force (single-writer migration)")
    extras = [name for name in dest_entries if name not in CONTROL_FILES and name != "control.lock"]
    if extras and args.force:
        raise MigrationError(f"destination {dest} contains non-state entries {extras}; refusing to import over them")
    if args.force and any(name not in CONTROL_FILES for name in dest_entries if name != "control.lock"):
        raise MigrationError("destination contains unexpected entries; clean it first")
    missing_required = [name for name in REQUIRED_CONTROL if name not in inv["files"]["present"]]
    if missing_required:
        raise MigrationError(f"source is missing required state file(s): {missing_required}")

    planned = []
    for name in CONTROL_FILES:
        if name in raw:
            planned.append({"path": name, "bytes": len(raw[name]), "sha256": sha256_bytes(raw[name])})

    report = {
        "schema": SCHEMA,
        "kind": "console-control-import",
        "at": utc_now(),
        "dry_run": bool(args.dry_run),
        "source": inv["source"],
        "dest": {
            "hub_data": str(hub_data),
            "control_dir": str(dest),
            "store_dir": store_dir,
            "existed": dest_existed,
            "entries_before": dest_entries,
            "planned_files": planned,
            "hub_binding": {"mode": "designate" if args.designate_hub else ("transform" if args.hub_node_id else "none"),
                            "hub_node_id": args.hub_node_id, "designated": False, "hub_after_present": None},
            "operator_token": {"copied": False, "dest": args.operator_token_dest or None},
            "custody": role_check,
        },
        "before": inv,
        "after": None,
        "comparison": None,
        "ok": True,
    }

    if args.dry_run:
        print(f"migrate-control-state: DRY-RUN would copy {len(planned)} file(s) to {dest}: "
              + ", ".join(p["path"] for p in planned))
        print(f"migrate-control-state: DRY-RUN hub binding mode = {report['dest']['hub_binding']['mode']}"
              + (" (would set workspace.hub)" if args.hub_node_id else "")
              + (" (would run designate after copy)" if args.designate_hub else " (left unset for runbook designate)"))
        if args.operator_token_dest:
            print(f"migrate-control-state: DRY-RUN would copy operator.token -> {args.operator_token_dest} (0600; never printed)")
        if role_check:
            print(f"migrate-control-state: DRY-RUN custody check OK (min_epoch={role_check['min_epoch']})")
        write_report(report, args.report)
        print("migrate-control-state: DRY-RUN_OK (no destination changes; only the report was written)")
        return 0

    # --- copy (atomic, 0600) ---------------------------------------------------
    dest.mkdir(parents=True, exist_ok=True, mode=0o700)
    try:
        os.chmod(dest, 0o700)
    except OSError:
        pass
    copied = []
    for name in CONTROL_FILES:
        if name not in raw:
            continue
        data = raw[name]
        if name == "workspace.json" and args.hub_node_id:
            obj = json.loads(data.decode("utf-8"))
            existing = obj.get("hub")
            if existing not in (None, "") and existing != args.hub_node_id:
                raise MigrationError(f"workspace.json already has hub={existing}; refusing to overwrite with --hub-node-id {args.hub_node_id}")
            obj["hub"] = args.hub_node_id
            data = (json.dumps(obj, indent=2) + "\n").encode("utf-8")
        atomic_write(dest / name, data, 0o600)
        copied.append(name)
    for name in CONTROL_FILES:
        if name not in raw and (dest / name).exists() and args.force:
            # stale state file from a previous destination: leave it, report a warning (never delete silently)
            report["dest"].setdefault("warnings", []).append(f"destination had stale {name} not present in source; left in place")
    if args.operator_token_dest:
        tok_dest = Path(args.operator_token_dest)
        tok_dest.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        atomic_write(tok_dest, (source / "operator.token").read_bytes(), 0o600)
        report["dest"]["operator_token"] = {"copied": True, "dest": str(tok_dest), "mode": "0600"}
        print(f"migrate-control-state: copied operator.token -> {tok_dest} (0600; value never printed)")

    # --- hub binding ------------------------------------------------------------
    designated_out = None
    if args.designate_hub:
        binary = str(Path(args.device_binary))
        hub_arg = str(hub_data)
        cmd = [binary, "--designate-hub", "--data", hub_arg]
        print(f"migrate-control-state: running designate: {binary} --designate-hub --data {hub_arg}")
        proc = subprocess.run(cmd, capture_output=True, text=True)
        designated_out = (proc.stdout + proc.stderr).strip()
        if designated_out:
            for line in designated_out.splitlines()[-5:]:
                print(f"migrate-control-state: designate: {line}")
        if proc.returncode != 0:
            raise MigrationError(f"--designate-hub failed with exit {proc.returncode}; hub binding NOT established "
                                 f"(store files were copied; fix and re-run designate manually; do not start the hub)")
        report["dest"]["hub_binding"]["designated"] = True
    # --- after inventory + comparison ------------------------------------------
    after, _, after_raw = inventory_dir(dest, allow_unknown=False, now_ms=now_ms)
    # source has no hub; before inventory recorded hub absent, after may have it.
    before_for_cmp = json.loads(json.dumps(inv))
    diffs = _compare_inventories(before_for_cmp, after, allow_hub_added=True,
                                 allow_designate_norm=args.designate_hub)
    # file hashes: everything except workspace.json (which may gain "hub") must be byte-identical.
    # Designate also appends its own device row to devices.json; that one file may differ, but
    # only when the byte-level check proves every pre-existing row is untouched.
    src_manifest = {row["path"]: row["sha256"] for row in inv["files"]["manifest"]}
    dst_manifest = {row["path"]: row["sha256"] for row in after["files"]["manifest"]}
    hub_device_added = (
        args.designate_hub
        and _devices_only_hub_added(raw.get("devices.json"), after_raw.get("devices.json"),
                                    after["workspace"].get("hub"))
    )
    for name in sorted(set(src_manifest) | set(dst_manifest)):
        if name not in src_manifest:
            diffs.append({"path": f"file.{name}", "before": None, "after": dst_manifest[name]})
            continue
        if name not in dst_manifest:
            diffs.append({"path": f"file.{name}", "before": src_manifest[name], "after": None})
            continue
        if name == "workspace.json":
            # workspace.json may legitimately gain "hub" through --hub-node-id or a successful
            # --designate-hub; any other byte change is a diff.
            if args.hub_node_id is None and not args.designate_hub:
                if src_manifest[name] != dst_manifest[name]:
                    diffs.append({"path": "file.workspace.json.bytes", "before": src_manifest[name], "after": dst_manifest[name]})
            continue
        if name == "devices.json" and hub_device_added:
            continue
        if src_manifest[name] != dst_manifest[name]:
            diffs.append({"path": f"file.{name}.bytes", "before": src_manifest[name], "after": dst_manifest[name]})
    hub_after_present = after["workspace"]["hub_present"]
    report["dest"]["hub_binding"]["hub_after_present"] = hub_after_present
    if args.designate_hub and not hub_after_present:
        diffs.append({"path": "workspace.hub", "before": None, "after": "still unset after --designate-hub"})
    if args.hub_node_id and after["workspace"].get("hub") != args.hub_node_id:
        diffs.append({"path": "workspace.hub", "before": None, "after": "transform did not set the requested hub id"})
    report["after"] = after
    report["comparison"] = {"ok": not diffs, "diffs": diffs}
    report["ok"] = not diffs
    write_report(report, args.report)
    if diffs:
        for d in diffs:
            print(f"migrate-control-state: DIFF {d['path']}: {d['before']!r} -> {d['after']!r}", file=sys.stderr)
        print(f"migrate-control-state: FAIL comparison found {len(diffs)} difference(s); files are in {dest}", file=sys.stderr)
        return 1
    binding = report["dest"]["hub_binding"]["mode"]
    print(f"migrate-control-state: imported {len(copied)} file(s) into {dest}; comparison OK "
          f"(tokens={after['tokens']['total']} devices={after['devices']['count']} epoch={after['workspace']['grant_epoch']} "
          f"hub_binding={binding} hub_present={hub_after_present})")
    if binding == "none":
        print("migrate-control-state: workspace.hub is still UNSET by design; run "
              "`summrise-device --designate-hub --data <hub-data>` (service stopped) before starting the hub")
    print("migrate-control-state: OK")
    return 0


def cmd_compare(args):
    before_doc = json.load(open(args.before, encoding="utf-8"))
    after_doc = json.load(open(args.after, encoding="utf-8"))
    designate = bool(((after_doc.get("dest") or {}).get("hub_binding") or {}).get("designated"))
    before = before_doc
    after = after_doc
    if before.get("kind") == "console-control-import":
        before = before["before"]
    if after.get("kind") == "console-control-import":
        after = after["after"] or {}
    diffs = _compare_inventories(before, after, allow_hub_added=True,
                                 allow_designate_norm=designate)
    if diffs:
        for d in diffs:
            print(f"migrate-control-state: DIFF {d['path']}: {d['before']!r} -> {d['after']!r}")
        print(f"migrate-control-state: compare FAIL ({len(diffs)} difference(s))")
        return 1
    print("migrate-control-state: compare OK (before/after agree on every preserved field and count)")
    return 0


def build_parser():
    p = argparse.ArgumentParser(prog="migrate-control-state.py", description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="command", required=True)

    pi = sub.add_parser("inventory", help="read-only inventory report of a console root or state-only snapshot")
    pi.add_argument("--source", required=True)
    pi.add_argument("--report", default=None)
    pi.add_argument("--allow-unknown", action="store_true",
                    help="retained for compatibility; non-state entries are always ignored/recorded, never copied")
    pi.add_argument("--now-ms", type=int, default=None, help="reference clock for expiry counts (tests)")
    pi.set_defaults(func=cmd_inventory)

    pimp = sub.add_parser("import", help="copy the allowlisted state files present into <hub-data>/<store-dir> and verify")
    pimp.add_argument("--source", required=True)
    pimp.add_argument("--hub-data", required=True)
    pimp.add_argument("--store-dir", default="control")
    pimp.add_argument("--report", default=None)
    pimp.add_argument("--dry-run", action="store_true")
    pimp.add_argument("--force", action="store_true")
    pimp.add_argument("--role-json", default=None, help="hub role.json: check store_dir/min_epoch/custody paths")
    pimp.add_argument("--designate-hub", action="store_true",
                      help="after copy run `<device-binary> --designate-hub --data <hub-data>` (production binding)")
    pimp.add_argument("--device-binary", default="/opt/summrise-hub/summrise-device")
    pimp.add_argument("--hub-node-id", default=None,
                      help="fixture/recovery ONLY: set workspace.hub to this 64-hex id instead of designate")
    pimp.add_argument("--operator-token-dest", default=None,
                      help="copy operator.token to this explicit path (0600, outside control/); never printed")
    pimp.add_argument("--allow-unknown", action="store_true",
                      help="retained for compatibility; non-state entries are always ignored/recorded, never copied")
    pimp.add_argument("--allow-epoch-0", action="store_true", help="review/recovery only; epoch 0 cannot open on the hub")
    pimp.add_argument("--now-ms", type=int, default=None)
    pimp.set_defaults(func=cmd_import)

    pc = sub.add_parser("compare", help="compare two inventory reports")
    pc.add_argument("--before", required=True)
    pc.add_argument("--after", required=True)
    pc.set_defaults(func=cmd_compare)
    return p


def main(argv):
    args = build_parser().parse_args(argv)
    try:
        return args.func(args)
    except MigrationError as exc:
        print(f"migrate-control-state: error: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
