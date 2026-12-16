#!/usr/bin/env bash
# scripts/hub-entry-fixture.sh — write one throwaway hub-role data directory for the hub smokes
# (`smoke-entry-door.sh`, `smoke-enroll-hub.sh`) and the entry-pair mirror proof.
#
#   scripts/hub-entry-fixture.sh init --data DIR --install DIR --entry-bind ADDR \
#       [--allowed-host HOST]... [--identity-seed-hex HEX]
#       Writes DIR/role.json, DIR/root.pub, DIR/identity.key, DIR/control/subkey.seed,
#       DIR/control/subkey.cert.json and DIR/token, creates DIR/install, and prints
#       `root_public_key=<64 hex>`, `hub_node_id=<64 hex>` and `entry_bind=<addr>`.
#
#   scripts/hub-entry-fixture.sh node-identity --data DIR [--seed-hex HEX]
#       Writes a node's DIR/identity.key and prints `node_id=<64 hex>`. The smoke seeds the
#       node's bearer before the hub opens (tokens load at open), so it needs the node id first.
#
#   scripts/hub-entry-fixture.sh seed-enroll-code --data DIR --code HEX [--ttl-ms N]
#       Adds one unspent enrollment code (SHA-256 hash only) to DIR/control/codes.json.
#
#   scripts/hub-entry-fixture.sh seed-token --data DIR --device DEVICE_ID --token-out FILE \
#       [--fleet] [--name NAME] [--role operator|admin|member] [--tools CSV]
#       Adds one permanent `srm_` bearer's record (SHA-256 hash only) to DIR/control/tokens.json
#       and writes the secret to FILE (0600). Prints `token_id=<64 hex>`; never prints the secret.
#
# The fixture root is the PUBLIC test seed `[0x31; 32]` from `device/device/tests/common/mod.rs`
# (public key 48075a597e721a156e2e0799de5cc0c5324dc6e7eaf1cdd46250868ec53215dd, the
# SUMMRISE_CONSOLE_GRANT_KEY the CI test step already pins). It is never a production key: the
# device binary under test is built with that public key as its compile-time root anchor, and the
# epoch-1 subkey certificate this helper signs is valid for seven days. Signing uses openssl 3.x
# (Ed25519), the dependency `scripts/console-live-check.sh` already takes.
#
# M4a root-anchor contract: role.json names `control.root_public_key_file` (`root.pub`, the public
# test key above) and the binary is built with `SUMMRISE_CONSOLE_GRANT_KEY` set to the same key, so
# boot resolves the configured anchor and cross-checks it against the build pin (they must agree).
# The root seed is used only here, to sign the fixture certificate; no process ever reads it.
#
# Why `seed-enroll-code` and `seed-token` exist: the operator routes that mint codes and tokens
# (`POST /enroll`, `POST /tokens`) sit behind the hub entry's assertion cookie, and the entry's
# `/auth` exchange is not wired on this tree (C5c-1/2; `LocalControlPlane` answers unavailable).
# The smokes still drive the real enrollment wire (`POST /devices` via `summrise-device --enroll`)
# and the real bearer doors (`/mcp/<device>`): they seed the two control-store records the
# control role itself loads, checked by the same loader as operator-created rows. No product
# code, no production flag and no real /var/lib path is touched.
set -uo pipefail

if [ "${1:-}" = "-h" ] || [ "${1:-}" = "--help" ]; then
    sed -n '2,/^set -uo pipefail/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//'
    exit 0
fi

command -v python3 >/dev/null 2>&1 || { echo "hub-entry-fixture: python3 is required" >&2; exit 2; }
command -v openssl >/dev/null 2>&1 || { echo "hub-entry-fixture: openssl (3.x, for Ed25519) is required" >&2; exit 2; }

exec python3 - "$@" <<'PY'
import base64
import hashlib
import json
import os
import re
import secrets
import subprocess
import sys
import tempfile
import time

FIXTURE_ROOT_SEED_HEX = "31" * 32
ROOT_PUBLIC_HEX = "48075a597e721a156e2e0799de5cc0c5324dc6e7eaf1cdd46250868ec53215dd"
ED25519_PKCS8_PREFIX = bytes.fromhex("302e020100300506032b657004220420")
DEFAULT_TOOLS = "state.get,files.read"
ENROLLMENT_TTL_MS = 15 * 60 * 1000

USAGE = """usage:
  hub-entry-fixture.sh init --data DIR --install DIR --entry-bind ADDR
      [--allowed-host HOST]... [--identity-seed-hex HEX]
  hub-entry-fixture.sh node-identity --data DIR [--seed-hex HEX]
  hub-entry-fixture.sh seed-enroll-code --data DIR --code HEX [--ttl-ms N]
  hub-entry-fixture.sh seed-token --data DIR --device DEVICE_ID --token-out FILE
      [--fleet] [--name NAME] [--role operator|admin|member] [--tools CSV]
"""


def die(message):
    print(f"hub-entry-fixture: {message}", file=sys.stderr)
    raise SystemExit(2)


def sha256_hex(text):
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def write_private(path, text):
    parent = os.path.dirname(path)
    if parent:
        os.makedirs(parent, exist_ok=True)
    with open(path, "w", encoding="utf-8") as handle:
        handle.write(text)
    os.chmod(path, 0o600)


def read_json(path, default):
    try:
        with open(path, encoding="utf-8") as handle:
            return json.load(handle)
    except FileNotFoundError:
        return default
    except Exception as error:
        die(f"{path} is not readable JSON: {error}")


def pem_from_seed(seed_hex):
    seed = bytes.fromhex(seed_hex)
    if len(seed) != 32:
        die("a seed must be exactly 32 bytes (64 hex characters)")
    body = base64.b64encode(ED25519_PKCS8_PREFIX + seed).decode("ascii")
    lines = "\n".join(body[i : i + 64] for i in range(0, len(body), 64))
    return f"-----BEGIN PRIVATE KEY-----\n{lines}\n-----END PRIVATE KEY-----\n"


def openssl(args, what):
    result = subprocess.run(["openssl", *args], capture_output=True)
    if result.returncode != 0:
        detail = result.stderr.decode("utf-8", "replace").strip()
        die(f"openssl failed while {what}: {detail} (openssl 3.x with Ed25519 support is required)")
    return result.stdout


def public_hex(pem_path):
    der = openssl(["pkey", "-in", pem_path, "-pubout", "-outform", "DER"], "reading a public key")
    if len(der) < 32:
        die("openssl returned a public key shorter than 32 bytes")
    return der[-32:].hex()


def sign_raw(key_path, data, what):
    with tempfile.NamedTemporaryFile(delete=False) as handle:
        handle.write(data)
        message_path = handle.name
    try:
        return openssl(
            ["pkeyutl", "-sign", "-rawin", "-inkey", key_path, "-in", message_path], what
        )
    finally:
        os.unlink(message_path)


def parse_flags(argv, value_flags, switch_flags=()):
    values = {}
    switches = set()
    index = 0
    while index < len(argv):
        flag = argv[index]
        if flag in switch_flags:
            switches.add(flag)
            index += 1
            continue
        if flag not in value_flags:
            die(f"unknown argument {flag!r}\n{USAGE.strip()}")
        if index + 1 >= len(argv):
            die(f"{flag} needs a value")
        value = argv[index + 1]
        if flag in values:
            if isinstance(values[flag], list):
                values[flag].append(value)
            else:
                values[flag] = [values[flag], value]
        else:
            values[flag] = value
        index += 2
    return values, switches


def is_lower_hex(text, length):
    return isinstance(text, str) and len(text) == length and all(c in "0123456789abcdef" for c in text)


def workspace_id(data_dir):
    path = os.path.join(data_dir, "control", "workspace.json")
    if not os.path.isfile(path):
        return None
    workspace = read_json(path, {})
    ident = workspace.get("id")
    if not is_lower_hex(ident, 32):
        die(f"{path} names no 32-hex workspace id")
    return ident


def cmd_init(argv):
    values, _ = parse_flags(
        argv,
        ["--data", "--install", "--entry-bind", "--allowed-host", "--identity-seed-hex"],
    )
    for required in ("--data", "--install", "--entry-bind"):
        if required not in values:
            die(f"init needs {required}\n{USAGE.strip()}")
    data = os.path.abspath(values["--data"])
    install = os.path.abspath(values["--install"])
    entry_bind = values["--entry-bind"]
    if not re.fullmatch(r"127\.0\.0\.1:[0-9]{1,5}", entry_bind):
        die(f"--entry-bind must be a loopback 127.0.0.1:<port> address: {entry_bind!r}")
    port = int(entry_bind.rsplit(":", 1)[1])
    if not 1 <= port <= 65535:
        die(f"--entry-bind port is out of range: {entry_bind!r}")
    hosts = values.get("--allowed-host", ["localhost"])
    if isinstance(hosts, str):
        hosts = [hosts]
    hosts = [host.strip().lower() for host in hosts]
    for host in hosts:
        if not host or len(host) > 253 or any(c.isspace() or c in "/\\@?#" for c in host):
            die(f"--allowed-host is not a bare host name: {host!r}")
    if "--identity-seed-hex" in values:
        identity_seed = values["--identity-seed-hex"].strip().lower()
        if not is_lower_hex(identity_seed, 64):
            die("--identity-seed-hex must be 64 lowercase hex characters")
    else:
        identity_seed = secrets.token_hex(32)

    os.makedirs(os.path.join(data, "control"), mode=0o700, exist_ok=True)
    os.makedirs(install, mode=0o700, exist_ok=True)
    os.chmod(data, 0o700)

    tempdir = tempfile.mkdtemp(prefix="hub-fixture-keys.")
    try:
        root_pem = os.path.join(tempdir, "root.pem")
        write_private(root_pem, pem_from_seed(FIXTURE_ROOT_SEED_HEX))
        derived = public_hex(root_pem)
        if derived != ROOT_PUBLIC_HEX:
            die(f"the fixture root seed derived {derived}, not the pinned {ROOT_PUBLIC_HEX}")

        identity_pem = os.path.join(tempdir, "identity.pem")
        write_private(identity_pem, pem_from_seed(identity_seed))
        hub_node_id = public_hex(identity_pem)
        write_private(os.path.join(data, "identity.key"), identity_seed + "\n")

        subkey_seed = secrets.token_hex(32)
        subkey_pem = os.path.join(tempdir, "subkey.pem")
        write_private(subkey_pem, pem_from_seed(subkey_seed))
        subkey_public = public_hex(subkey_pem)
        write_private(os.path.join(data, "control", "subkey.seed"), subkey_seed + "\n")

        issued_at_ms = int(time.time() * 1000)
        message = f"summrise-subkey-v1\n1\n{subkey_public}\n{issued_at_ms}".encode("utf-8")
        signature = sign_raw(root_pem, message, "signing the epoch-1 subkey certificate")
        certificate = {
            "epoch": 1,
            "public_key": subkey_public,
            "issued_at_ms": issued_at_ms,
            "signature": signature.hex(),
        }
        write_private(
            os.path.join(data, "control", "subkey.cert.json"),
            json.dumps(certificate, separators=(",", ":")) + "\n",
        )
    finally:
        for name in ("root.pem", "identity.pem", "subkey.pem"):
            path = os.path.join(tempdir, name)
            if os.path.exists(path):
                os.unlink(path)
        os.rmdir(tempdir)

    role = {
        "role": "hub",
        "entry": {"bind": entry_bind, "allowed_hosts": hosts},
        "control": {
            "store_dir": "control",
            "subkey_key_file": "control/subkey.seed",
            "subkey_certificate_file": "control/subkey.cert.json",
            "root_public_key_file": "root.pub",
            "min_epoch": 1,
        },
    }
    write_private(os.path.join(data, "role.json"), json.dumps(role, indent=2) + "\n")
    # The public root anchor, as M4a's role contract expects on the hub host. 0600 is harmless;
    # the anchor is public and the contract puts no ownership or mode requirement on it.
    write_private(os.path.join(data, "root.pub"), ROOT_PUBLIC_HEX + "\n")
    write_private(os.path.join(data, "token"), secrets.token_hex(32) + "\n")

    print(f"root_public_key={ROOT_PUBLIC_HEX}")
    print(f"hub_node_id={hub_node_id}")
    print(f"entry_bind={entry_bind}")


def cmd_node_identity(argv):
    values, _ = parse_flags(argv, ["--data", "--seed-hex"])
    if "--data" not in values:
        die(f"node-identity needs --data\n{USAGE.strip()}")
    data = os.path.abspath(values["--data"])
    if "--seed-hex" in values:
        seed = values["--seed-hex"].strip().lower()
        if not is_lower_hex(seed, 64):
            die("--seed-hex must be 64 lowercase hex characters")
    else:
        seed = secrets.token_hex(32)
    os.makedirs(data, mode=0o700, exist_ok=True)
    os.chmod(data, 0o700)
    write_private(os.path.join(data, "identity.key"), seed + "\n")
    tempdir = tempfile.mkdtemp(prefix="node-identity.")
    try:
        pem_path = os.path.join(tempdir, "identity.pem")
        write_private(pem_path, pem_from_seed(seed))
        node_id = public_hex(pem_path)
    finally:
        pem_path = os.path.join(tempdir, "identity.pem")
        if os.path.exists(pem_path):
            os.unlink(pem_path)
        os.rmdir(tempdir)
    print(f"node_id={node_id}")
    print(f"identity_file={os.path.join(data, 'identity.key')}")


def cmd_seed_enroll_code(argv):
    values, _ = parse_flags(argv, ["--data", "--code", "--ttl-ms"])
    for required in ("--data", "--code"):
        if required not in values:
            die(f"seed-enroll-code needs {required}\n{USAGE.strip()}")
    data = os.path.abspath(values["--data"])
    code = values["--code"].strip()
    if not is_lower_hex(code, 64):
        die("--code must be 64 lowercase hex characters")
    ttl_ms = ENROLLMENT_TTL_MS
    if "--ttl-ms" in values:
        try:
            ttl_ms = int(values["--ttl-ms"])
        except ValueError:
            die("--ttl-ms must be an integer")
        if ttl_ms <= 0:
            die("--ttl-ms must be positive")
    control = os.path.join(data, "control")
    path = os.path.join(control, "codes.json")
    codes = read_json(path, [])
    if not isinstance(codes, list):
        die(f"{path} is not a JSON list")
    workspace = workspace_id(data)
    if workspace is None:
        die(f"{path} needs {os.path.join(control, 'workspace.json')} (run --designate-hub first)")
    entry = {
        "code_hash": sha256_hex(code),
        "expires_at_ms": int(time.time() * 1000) + ttl_ms,
        "workspace": workspace,
    }
    if any(item.get("code_hash") == entry["code_hash"] for item in codes if isinstance(item, dict)):
        die("that enrollment code is already seeded")
    codes.append(entry)
    write_private(path, json.dumps(codes, separators=(",", ":")) + "\n")
    print(f"enrollment_code_hash={entry['code_hash']}")
    print(f"workspace={workspace}")


def cmd_seed_token(argv):
    values, switches = parse_flags(
        argv,
        ["--data", "--device", "--token-out", "--name", "--role", "--tools"],
        ("--fleet",),
    )
    for required in ("--data", "--device", "--token-out"):
        if required not in values:
            die(f"seed-token needs {required}\n{USAGE.strip()}")
    data = os.path.abspath(values["--data"])
    device = values["--device"].strip()
    if not is_lower_hex(device, 64):
        die("--device must be the target device's 64-lowercase-hex id")
    role = values.get("--role", "operator")
    if role not in ("operator", "admin", "member"):
        die("--role must be operator, admin or member")
    tools = [tool.strip() for tool in values.get("--tools", DEFAULT_TOOLS).split(",")]
    if not tools or any(not tool for tool in tools):
        die("--tools must be a non-empty comma-separated list")
    if any(tool in ("runs.exec", "host.restart") for tool in tools):
        # The smoke token must not carry destructive tools; keep the fixture least-privilege.
        die("--tools must name only non-destructive tools for the smoke fixture")
    workspace = workspace_id(data)
    if workspace is None:
        die("seed-token needs a designated workspace (run --designate-hub first)")

    token = "srm_" + secrets.token_hex(32)
    token_id = secrets.token_hex(32)
    now_ms = int(time.time() * 1000)
    fleet = "--fleet" in switches
    record = {
        "id": token_id,
        "name": values.get("--name", f"smoke-{device[:8]}"),
        "kind": "fleet" if fleet else "device",
        "device_id": "" if fleet else device,
        "tools": tools,
        "allow_destructive": False,
        "created_at_ms": now_ms,
        "owner_hex": workspace,
        "hash": sha256_hex(token),
        "grant_epoch": 1,
        "role": role,
    }
    if fleet:
        record["device_ids"] = [device]
    path = os.path.join(data, "control", "tokens.json")
    tokens = read_json(path, [])
    if not isinstance(tokens, list):
        die(f"{path} is not a JSON list")
    tokens.append(record)
    write_private(path, json.dumps(tokens, separators=(",", ":")) + "\n")
    write_private(os.path.abspath(values["--token-out"]), token + "\n")
    print(f"token_id={token_id}")
    print(f"token_file={os.path.abspath(values['--token-out'])}")


def main():
    if len(sys.argv) < 2:
        die(f"a subcommand is required\n{USAGE.strip()}")
    command, argv = sys.argv[1], sys.argv[2:]
    if command == "init":
        cmd_init(argv)
    elif command == "node-identity":
        cmd_node_identity(argv)
    elif command == "seed-enroll-code":
        cmd_seed_enroll_code(argv)
    elif command == "seed-token":
        cmd_seed_token(argv)
    else:
        die(f"unknown subcommand {command!r}\n{USAGE.strip()}")


main()
PY
