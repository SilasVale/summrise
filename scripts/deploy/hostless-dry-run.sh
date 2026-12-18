#!/usr/bin/env bash
# Local dry run of the slice-5 hostless migration tooling on a synthetic 2.2.0 host store.
#
# Everything happens in a temporary directory with generated test keys: no live host, no canary,
# no network, no /opt or /var/lib/summrise path. It exercises the real CLI namespace
# (`summrise-device hostless-genesis ...`) end to end:
#
#   export-bundle -> verify-bundle (pinned --host-pubkey; bare call is a usage refusal)
#   -> build -> verify -> import (refusal, then with retirement) -> member imports -> inspect
#   -> rollback-plan -> rollback-check -> anchor-head (plain head + chain proof)
#   -> anchor-prepare -> anchor-sign -> anchor-verify -> anchor-blob decode
#
# Usage: scripts/deploy/hostless-dry-run.sh [--device-bin PATH] [--keep]
#
# --device-bin defaults to $SUMMRISE_DEVICE_BIN or device/target/{release,debug}/summrise-device.
# --keep prints the fixture directory and leaves it in place (otherwise it is removed on exit).
# The record is written to --out PATH when given; otherwise it is printed to stdout.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
BIN="${SUMMRISE_DEVICE_BIN:-}"
KEEP=0
OUT=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --device-bin) BIN="${2:?--device-bin needs a path}"; shift 2 ;;
    --keep) KEEP=1; shift ;;
    --out) OUT="${2:?--out needs a path}"; shift 2 ;;
    -h|--help) sed -n '2,18p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "hostless-dry-run.sh: unknown argument $1" >&2; exit 2 ;;
  esac
done
if [[ -z "$BIN" ]]; then
  for candidate in "$ROOT/device/target/release/summrise-device" "$ROOT/device/target/debug/summrise-device"; do
    [[ -x "$candidate" ]] && BIN="$candidate" && break
  done
fi
if [[ -z "$BIN" || ! -x "$BIN" ]]; then
  echo "hostless-dry-run.sh: no summrise-device binary; pass --device-bin or build device/target/debug/summrise-device" >&2
  exit 2
fi

WORK="$(mktemp -d "${TMPDIR:-/tmp}/summrise-hostless-dry-run.XXXXXX")"
cleanup() {
  if [[ "$KEEP" == 1 ]]; then
    echo "dry-run fixture kept at $WORK" >&2
  else
    rm -rf -- "$WORK"
  fi
}
trap cleanup EXIT

fail() { echo "hostless-dry-run: FAIL $*" >&2; exit 1; }
step() { echo "== $*" >&2; }
run() { "$BIN" hostless-genesis "$@"; }
# expect_refusal <expected-code> <args...>: the CLI must exit 1 and print a refusal with that code.
expect_refusal() {
  local expected="$1" rc=0 out err
  shift
  set +e
  out="$("$BIN" hostless-genesis "$@" 2>"$WORK/refusal.err")"
  rc=$?
  set -e
  if [[ $rc != 1 ]]; then
    fail "expected refusal $expected (exit 1), got exit $rc for: $*"
  fi
  if [[ -s "$WORK/refusal.err" ]]; then
    cat "$WORK/refusal.err" >&2 || true
  fi
  python3 - "$expected" "$WORK" <<'PY'
import os, re, sys
expected, work = sys.argv[1], sys.argv[2]
# A refusal is printed to stderr as
# `summrise-device: hostless-genesis <command>: <code>: <detail>` and exits 1 (usage errors
# print a different sentence and exit 2), so the code is parsed from the refusal line only.
path = f"{work}/refusal.err"
text = open(path).read() if os.path.exists(path) else ""
match = re.match(r"^summrise-device: hostless-genesis \S+: ([a-z0-9_]+): ", text)
if match is None or match.group(1) != expected:
    raise SystemExit(f"expected refusal code {expected}, got: {text!r}")
PY
}

# expect_usage <required-text> <args...>: missing/invalid CLI flags must be a usage error (exit 2).
expect_usage() {
  local pattern="$1" rc=0
  shift
  set +e
  "$BIN" hostless-genesis "$@" >/dev/null 2>"$WORK/usage.err"
  rc=$?
  set -e
  if [[ $rc != 2 ]]; then
    fail "expected usage error (exit 2), got exit $rc for: $*"
  fi
  if ! grep -q -- "$pattern" "$WORK/usage.err"; then
    cat "$WORK/usage.err" >&2 || true
    fail "usage error did not mention $pattern for: $*"
  fi
}

NOW_MS="$(python3 -c 'import time; print(int(time.time() * 1000))')"
AS_OF_MS="$((NOW_MS + 5000))"
NONCE="0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
WORKSPACE="427b2801d9877324791cb743600910d0"

step "generate offline anchor and test device keys"
mkdir -p "$WORK/offline"
run anchor-keygen --out "$WORK/offline/anchor" > "$WORK/anchor-keygen.json"
for name in hub nine eight cph; do
  run anchor-keygen --out "$WORK/keys/$name" > "$WORK/keys-$name.json"
done
HUB_PUB="$(tr -d '\r\n' < "$WORK/keys/hub/anchor.pub")"
NINE_PUB="$(tr -d '\r\n' < "$WORK/keys/nine/anchor.pub")"
EIGHT_PUB="$(tr -d '\r\n' < "$WORK/keys/eight/anchor.pub")"
CPH_PUB="$(tr -d '\r\n' < "$WORK/keys/cph/anchor.pub")"
ANCHOR_PUB="$(tr -d '\r\n' < "$WORK/offline/anchor/anchor.pub")"
for name in hub nine eight; do
  mkdir -p "$WORK/members/$name"
  cp "$WORK/keys/$name/anchor.seed" "$WORK/members/$name/identity.key"
  chmod 600 "$WORK/members/$name/identity.key"
done
mkdir -p "$WORK/hub-data"
cp "$WORK/keys/hub/anchor.seed" "$WORK/hub-data/identity.key"
chmod 600 "$WORK/hub-data/identity.key"

step "write synthetic 2.2.0 host data directory (canary shape, stale CPH rows, 5 tokens)"
python3 - "$WORK" "$HUB_PUB" "$NINE_PUB" "$EIGHT_PUB" "$CPH_PUB" "$NOW_MS" "$WORKSPACE" <<'PY'
import hashlib, json, os, pathlib, sys
work, hub, nine, eight, cph, now, ws = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4], sys.argv[5], int(sys.argv[6]), sys.argv[7]
data = pathlib.Path(work) / "hub-data"
control = data / "control"
control.mkdir(parents=True, exist_ok=True)
def w(rel, obj, private=False):
    p = pathlib.Path(rel) if os.path.isabs(rel) else data / rel
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(json.dumps(obj, indent=2) + "\n")
    if private:
        os.chmod(p, 0o600)
def tid(name): return hashlib.sha256(f"dry-run-token-id:{name}".encode()).hexdigest()
def thash(name): return hashlib.sha256(f"dry-run-token-hash:{name}".encode()).hexdigest()
w(control / "workspace.json", {"id": ws, "name": "Local", "grant_epoch": 1, "hub": hub})
w(control / "group.json", {
    "v": 1, "name": "Local", "created_at_ms": now - 100000, "updated_at_ms": now - 1000,
    "hub_peer_id": hub, "hub_device_id": hub,
    "roles": {hub: "admin", nine: "admin", eight: "admin", cph: "member"},
    "join_codes": [], "pairing_codes": [], "presence": {hub: {"last_seen_ms": now - 1000}},
})
w(control / "devices.json", [
    {"id": pub, "public_key": pub, "name": name, "owner": ws, "registered_at_ms": now - 50000,
     "last_seen_ms": now - 1000, "last_version": "2.0.50",
     "token_hash": hashlib.sha256(f"channel:{pub}".encode()).hexdigest()}
    for pub, name in [(hub, "DESKTOP-HUB"), (nine, "DESKTOP-9VH"), (eight, "DESKTOP-84T"),
                      (cph, "DESKTOP-CPH4KB2"), ("f" * 64, "DESKTOP-CPH4KB2")]
])
tokens = [
    {"id": tid("work-dsh-mcp"), "name": "work-dsh-mcp", "kind": "fleet", "device_id": "",
     "device_ids": [hub, nine, eight], "tools": ["plugin.work", "files.read", "runs.exec", "state.get", "host.facts"],
     "allow_destructive": True, "created_at_ms": now - 20000, "expires_at_ms": None,
     "hash": thash("work-dsh-mcp"), "owner_hex": ws, "grant_epoch": 1},
    {"id": tid("future-fleet"), "name": "future-fleet", "kind": "fleet", "device_id": "",
     "device_ids": [hub, eight], "tools": ["state.get"], "allow_destructive": False,
     "created_at_ms": now - 20000, "expires_at_ms": now + 3600000,
     "hash": thash("future-fleet"), "owner_hex": ws, "grant_epoch": 1},
    {"id": tid("legacy-fleet"), "name": "legacy-fleet", "kind": "fleet", "device_id": "",
     "device_ids": [hub, nine], "tools": ["state.get"], "allow_destructive": False,
     "created_at_ms": now - 20000, "expires_at_ms": None,
     "hash": thash("legacy-fleet"), "owner_hex": ws},
    {"id": tid("expired-fleet"), "name": "expired-fleet", "kind": "fleet", "device_id": "",
     "device_ids": [nine], "tools": ["state.get"], "allow_destructive": False,
     "created_at_ms": now - 20000, "expires_at_ms": now - 1000,
     "hash": thash("expired-fleet"), "owner_hex": ws, "grant_epoch": 1},
    {"id": tid("local-84t"), "name": "local-84t", "kind": "device", "device_id": eight,
     "tools": ["state.get"], "allow_destructive": False, "created_at_ms": now - 20000,
     "expires_at_ms": None, "hash": thash("local-84t"), "owner_hex": ws, "grant_epoch": 1},
]
w(control / "tokens.json", tokens)
w("role.json", {"role": "hub", "entry": "group_host", "epoch": 1})
# Old host custody/custody-shaped files that retirement must move out of the live data dir.
(data / "control" / "subkey.seed").write_text("00" * 32 + "\n")
(data / "secrets").mkdir(parents=True, exist_ok=True)
(data / "secrets" / "epoch-1.seed").write_text("11" * 32 + "\n")
(data / "secrets" / "root.pub").write_text("22" * 32 + "\n")
for p in [data / "control" / "subkey.seed", data / "secrets" / "epoch-1.seed", data / "secrets" / "root.pub"]:
    os.chmod(p, 0o600)
# A member's old host-mode membership record (9VH); 84T is clean.
w(pathlib.Path(work) / "members" / "nine" / "group-client.json",
  {"host_peer_id": hub, "group_name": "Local", "role": "member", "local_admin": False})
# Retained non-authority meshes: audit index and a transport pointer.
(data / "audit.db").write_bytes(b"SQLite format 3\x00dry-run-audit-index")
w("console.json", {"mesh": {"broker": "https://example.invalid:8443"}})
PY

ALLOWLIST="$HUB_PUB,$NINE_PUB,$EIGHT_PUB"

step "export and verify the migration bundle"
run export-bundle --data "$WORK/hub-data" --allowlist "$ALLOWLIST" \
  --anchor-file "$WORK/offline/anchor/anchor.pub" --out "$WORK/bundle.json" --now-ms "$NOW_MS" \
  > "$WORK/export-report.json"
python3 - "$WORK" <<'PY'
import json, sys
work = sys.argv[1]
r = json.load(open(f"{work}/export-report.json"))
# export-bundle prints the verification report nested under `report`; the top-level fields are
# the written path, excluded token rows, pre-cutover count and materialized scopes.
assert r["status"] == "exported", r
report = r["report"]
assert len(report["members"]) == 3, report["members"]
assert len(report["admins"]) == 3, report["admins"]
assert report["migrated_tokens"] == 3 and report["excluded_tokens"] == 2 and report["pre_cutover_tokens"] == 5, report
assert r["pre_cutover_tokens"] == 5 and len(r["excluded_tokens"]) == 2, r
assert {t["name"] for t in r["excluded_tokens"]} == {"expired-fleet", "local-84t"}, r["excluded_tokens"]
bundle = json.load(open(f"{work}/bundle.json"))
assert report["bundle_hash"] == bundle["bundle_hash"], (report["bundle_hash"], bundle["bundle_hash"])
assert report["epoch"] == bundle["body"]["epoch"] == 1
assert len(bundle["body"]["members"]) == 3
names = {t["name"] for t in bundle["body"]["tokens"]}
assert names == {"work-dsh-mcp", "future-fleet", "legacy-fleet"}, names
assert "local-84t" not in names
work_token = next(t for t in bundle["body"]["tokens"] if t["name"] == "work-dsh-mcp")
assert "plugin.work" in work_token["tools"] and work_token["allow_destructive"] is True
assert work_token["device_ids"] and "" not in work_token["device_ids"]
assert bundle["body"]["materialized_legacy_scopes"] == []
assert not any("srm_" in json.dumps(bundle) for _ in [0])
print("bundle:", report["bundle_hash"], "epoch", report["epoch"])
PY
run verify-bundle --bundle "$WORK/bundle.json" --host-pubkey "$HUB_PUB" > "$WORK/verify-bundle.json"
# The pinned old-host device id is mandatory: a bare verify-bundle is a usage error, never a
# bundle that authorizes itself from its own signer.
expect_usage "--host-pubkey" verify-bundle --bundle "$WORK/bundle.json"

step "build, verify and import genesis (refuse while old authority is live, then retire it)"
run build --bundle "$WORK/bundle.json" --host-pubkey "$HUB_PUB" \
  --key-file "$WORK/members/hub/identity.key" \
  --key-file "$WORK/members/nine/identity.key" \
  --key-file "$WORK/members/eight/identity.key" \
  --genesis-nonce "$NONCE" --as-of-ms "$AS_OF_MS" --now-ms "$NOW_MS" \
  --out "$WORK/genesis.json" > "$WORK/build-report.json"
run verify --genesis "$WORK/genesis.json" --host-pubkey "$HUB_PUB" > "$WORK/verify-genesis.json"
python3 - "$WORK" <<'PY'
import json, sys
work = sys.argv[1]
g, v = (json.load(open(f"{work}/{name}")) for name in ("genesis.json", "verify-genesis.json"))
# verify prints `{"status":"valid","genesis":...,"report":{...}}`; the facts are in report.
assert v["status"] == "valid", v
vr = v["report"]
assert vr["complete"] is True and len(vr["admins"]) == 3 and vr["tokens"] == 3, vr
assert g["genesis_nonce"] == vr["genesis_nonce"] == "0123456789abcdef" * 4, g["genesis_nonce"]
assert g["group_id"] == g["fence"]["group_id"] == vr["group_id"], g["group_id"]
assert g["fence"]["snapshot"]["epoch"] == 1 and vr["epoch"] == 1
assert g["fence"]["snapshot"]["revocations"] == []
assert g["fence"]["id"] == vr["genesis_id"], (g["fence"]["id"], vr["genesis_id"])
print("genesis:", vr["genesis_id"], "group", vr["group_id"])
PY
# Before retirement the old host authority is present: hostless writes must be refused.
expect_refusal legacy_authority_present import --genesis "$WORK/genesis.json" --host-pubkey "$HUB_PUB" \
  --data "$WORK/hub-data" --now-ms "$NOW_MS"
[[ ! -e "$WORK/hub-data/group-hostless/v1/ledger.json" ]] || fail "refused import must not write a ledger"
# Retire the old host authority into the offline backup and import as the ex-hub member.
run import --genesis "$WORK/genesis.json" --host-pubkey "$HUB_PUB" --data "$WORK/hub-data" \
  --retire-legacy "$WORK/offline/hub-legacy" --now-ms "$NOW_MS" > "$WORK/import-hub.json"
python3 - "$WORK" <<'PY'
import json, os, pathlib, sys
work = pathlib.Path(sys.argv[1])
r = json.load(open(work / "import-hub.json"))
# import prints `{"status":"imported","report":{...}}`; the retirement facts live in report.
report = r["report"]
assert r["status"] == "imported" and report["status"] == "imported", r
moved = [m["relative_path"] for m in report["retired"]["moved"]]
assert set(moved) == {"role.json", "control", "secrets"}, moved
data = work / "hub-data"
assert not (data / "control").exists() and not (data / "secrets").exists() and not (data / "role.json").exists()
assert (data / "identity.key").is_file() and (data / "audit.db").is_file() and (data / "console.json").is_file()
backup = work / "offline" / "hub-legacy"
assert (backup / "control" / "group.json").is_file() and (backup / "secrets" / "epoch-1.seed").is_file()
assert (backup / "retirement-manifest.json").is_file()
ledger_text = (data / "group-hostless" / "v1" / "ledger.json").read_text()
assert "host_peer_id" not in ledger_text and "hub_peer_id" not in ledger_text
print("hub import:", r["status"], "retired", moved)
PY
run import --genesis "$WORK/genesis.json" --host-pubkey "$HUB_PUB" --data "$WORK/members/nine" \
  --retire-legacy "$WORK/offline/9vh-legacy" --now-ms "$NOW_MS" > "$WORK/import-nine.json"
run import --genesis "$WORK/genesis.json" --host-pubkey "$HUB_PUB" --data "$WORK/members/eight" --now-ms "$NOW_MS" > "$WORK/import-eight.json"
python3 - "$WORK" <<'PY'
import json, pathlib, sys
work = pathlib.Path(sys.argv[1])
for name in ("nine", "eight"):
    r = json.load(open(work / f"import-{name}.json"))
    assert r["status"] == "imported" and r["report"]["status"] == "imported", r
    assert (work / "members" / name / "group-hostless" / "v1" / "ledger.json").is_file()
nine = json.load(open(work / "import-nine.json"))
assert [m["relative_path"] for m in nine["report"]["retired"]["moved"]] == ["group-client.json"], nine
assert (work / "offline" / "9vh-legacy" / "group-client.json").is_file(), nine
assert (work / "offline" / "9vh-legacy" / "retirement-manifest.json").is_file(), nine
print("members imported")
PY

step "inspect, rollback plan/check, canonical head"
run inspect --data "$WORK/hub-data" > "$WORK/inspect-hub.json"
run rollback-plan --bundle "$WORK/bundle.json" --genesis "$WORK/genesis.json" --host-pubkey "$HUB_PUB" --data "$WORK/hub-data" \
  --out "$WORK/rollback-plan.json" --now-ms "$NOW_MS" > "$WORK/rollback-plan-report.json"
run rollback-check --bundle "$WORK/bundle.json" --genesis "$WORK/genesis.json" --host-pubkey "$HUB_PUB" \
  --data "$WORK/hub-data" --data "$WORK/members/nine" --data "$WORK/members/eight" \
  > "$WORK/rollback-check.json"
run anchor-head --data "$WORK/members/nine" --out "$WORK/head.json" --proof-out "$WORK/head-proof.json" \
  > "$WORK/head-report.json"
python3 - "$WORK" <<'PY'
import json, pathlib, sys
work = pathlib.Path(sys.argv[1])
facts = json.load(open(work / "inspect-hub.json"))
# inspect prints the old-authority facts under `legacy`; the top-level also names the ledger path.
legacy = facts["legacy"]
assert legacy["hard_files"] == [] and legacy["hostless_state_present"] is True, facts
assert legacy["host_mode"] is False and facts["hostless_ledger"] is True, facts
assert facts["identity_error"] is None, facts
plan = json.load(open(work / "rollback-plan.json"))
# The plan is snake_case (`rollback.rs`): class/option, counters, named tokens and option_a.
assert plan["rollback_class"] == "clean" and plan["rollback_option"] == "clean_restore", plan
assert plan["hostless_ops_applied"] == 0 and plan["hostless_admin_writes"] is False
assert len(plan["revoke_on_restored_host"]) == 5
assert {t["name"] for t in plan["revoke_on_restored_host"]} == {
    "work-dsh-mcp", "future-fleet", "legacy-fleet", "expired-fleet", "local-84t",
}, plan["revoke_on_restored_host"]
assert [t["name"] for t in plan["device_kind_replacement_required"]] == ["local-84t"]
assert len(plan["re_enroll_members"]) == 3
assert plan["option_a"]["available"] is False and plan["option_a"]["canary_available"] is False
check = json.load(open(work / "rollback-check.json"))
# rollback-check prints `{"status":"clean","report":{...}}`; exit 0 only when every dir is clean.
assert check["status"] == "clean" and check["report"]["clean"] is True, check
assert len(check["report"]["dirs"]) == 3 and all(d["clean"] for d in check["report"]["dirs"]), check
head = json.load(open(work / "head-report.json"))
assert head["status"] == "exported" and head["head_fence"] == plan["last_hostless_fence"] == plan["genesis_id"], (
    head["head_fence"], plan["last_hostless_fence"], plan["genesis_id"])
assert head["proof_format"] == "summrise-hostless-canonical-head", head
head_proof = json.load(open(work / "head-proof.json"))
assert head_proof["format"] == head["proof_format"] and head_proof["head"]["id"] == head["head_fence"], head_proof
assert head_proof["genesis"]["id"] == head["head_fence"], head_proof
head_fence = json.load(open(work / "head.json"))
assert head_fence["id"] == head["head_fence"] and head_fence["kind"] == "genesis", head_fence
print("rollback clean; named pre-cutover tokens:", sorted(t["name"] for t in plan["revoke_on_restored_host"]))
PY

step "offline recovery-anchor ceremony (head proof -> prepare -> sign -> verify -> blob)"
# The head proof is the chain proof a synced member exports; the plain head.json is only a
# display and is refused as --prev-fence. anchor-prepare builds the unsigned recovery (epoch 2,
# same members/admins/anchor: no R9 acceptances needed); the offline anchor signs; anchor-verify
# re-checks it through the state core and writes the fresh-device wrapper and blob.
run anchor-prepare --data "$WORK/members/nine" --epoch 2 --now-ms "$NOW_MS" \
  --out "$WORK/recovery-proposal.json" > "$WORK/recovery-prepare-report.json"
run anchor-sign --fence "$WORK/recovery-proposal.json" --seed-file "$WORK/offline/anchor/anchor.seed" \
  --data "$WORK/members/nine" --out "$WORK/recovery-signed.json" > "$WORK/recovery-sign-report.json"
run anchor-verify --fence "$WORK/recovery-signed.json" --data "$WORK/members/nine" \
  --import-out "$WORK/recovery-import.json" --blob-out "$WORK/recovery-import.blob" \
  > "$WORK/recovery-verify-report.json"
run anchor-blob --decode --in "$WORK/recovery-import.blob" --out "$WORK/recovery-decoded.json" \
  > "$WORK/recovery-blob-report.json"
python3 - "$WORK" <<'PY'
import json, pathlib, sys
work = pathlib.Path(sys.argv[1])
prepared = json.load(open(work / "recovery-prepare-report.json"))
assert prepared["status"] == "prepared", prepared
pr = prepared["report"]
assert pr["ledger_validated"] is True, pr
assert pr["prev_fence_id"] == json.load(open(work / "head.json"))["id"], pr
assert pr["previous_epoch"] == 1 and pr["new_epoch"] == 2 and pr["generation"] == 1, pr
assert pr["rotated"] is False and pr["retained_revocations"] == [], pr
assert pr["acceptance_spec"]["required_admin_acceptances"] == [], pr
assert pr["acceptance_spec"]["required_member_acceptances"] == [], pr
signed = json.load(open(work / "recovery-sign-report.json"))
assert signed["status"] == "signed", signed
verified = json.load(open(work / "recovery-verify-report.json"))
assert verified["status"] == "valid", verified
vr = verified["report"]
assert vr["recovery_fence_id"] == pr["recovery_fence_id"], (vr, pr)
assert vr["new_epoch"] == 2 and vr["generation"] == 1 and vr["rotated"] is False, vr
assert vr["signed_by_anchor"] == pr["anchor_before"] == pr["anchor_after"], vr
wrapper = json.load(open(work / "recovery-import.json"))
# Fresh-device proof wrapper: the new recovery fence plus the genesis/chain it extends.
assert wrapper["fence"]["id"] == pr["recovery_fence_id"], wrapper["fence"]["id"]
assert wrapper["genesis"]["id"] == pr["prev_fence_id"], wrapper["genesis"]["id"]
assert all(f["id"] != wrapper["fence"]["id"] for f in wrapper["fences"]), wrapper["fences"]
assert all(f["generation"] < wrapper["fence"]["generation"] for f in wrapper["fences"]), wrapper["fences"]
decoded = json.load(open(work / "recovery-decoded.json"))
assert decoded == wrapper, "anchor-blob --decode must reproduce the wrapper byte-for-byte in meaning"
assert (work / "recovery-import.blob").read_text().strip(), "blob is non-empty"
print("anchor ceremony: recovery", pr["recovery_fence_id"], "epoch", pr["new_epoch"],
      "wrapper fences", len(wrapper["fences"]), "ops", len(wrapper.get("ops", [])))
PY

step "named refusals (no allowlist, tampered bundle, runtime-dir anchor)"
expect_refusal allowlist_required export-bundle --data "$WORK/hub-data" \
  --anchor-file "$WORK/offline/anchor/anchor.pub" --out "$WORK/should-not-exist.json"
python3 - "$WORK" <<'PY'
import json, pathlib, sys
work = pathlib.Path(sys.argv[1])
bundle = json.load(open(work / "bundle.json"))
bundle["body"]["source"]["group_name"] = "Tampered"
json.dump(bundle, open(work / "bundle-tampered.json", "w"))
PY
expect_refusal bundle_hash_mismatch verify-bundle --bundle "$WORK/bundle-tampered.json" --host-pubkey "$HUB_PUB"
expect_refusal anchor_in_runtime_dir anchor-keygen --out "$WORK/hub-data"

step "record"
python3 - "$WORK" "$OUT" "$BIN" <<'PY'
import hashlib, json, pathlib, sys
work = pathlib.Path(sys.argv[1]); out = sys.argv[2]; binary = sys.argv[3]
def sha(p): return hashlib.sha256((work / p).read_bytes()).hexdigest()
def sha_path(p): return hashlib.sha256(pathlib.Path(p).read_bytes()).hexdigest()
record = {
    "format": "summrise-hostless-migration-dry-run",
    "version": 1,
    "fixture": "synthetic 2.2.0 host store; deterministic shape, generated test keys; no live host",
    "device_bin": {"path": str(pathlib.Path(binary).resolve()), "sha256": sha_path(binary)},
    "checks": {
        "bundle_verified": True,
        "genesis_verified": True,
        "old_authority_refused_before_retirement": True,
        "retirement_moved_control_secrets_role": True,
        "member_imports": 3,
        "rollback_clean": True,
        "rollback_named_pre_cutover_tokens": 5,
        "anchor_head_matches_genesis": True,
        "anchor_recovery_ceremony": True,
        "refusals": ["legacy_authority_present", "allowlist_required", "bundle_hash_mismatch", "anchor_in_runtime_dir"],
        "usage_refusals": ["--host-pubkey"],
    },
    "hashes": {
        "bundle": sha("bundle.json"),
        "genesis": sha("genesis.json"),
        "rollback_plan": sha("rollback-plan.json"),
        "ledger": sha("hub-data/group-hostless/v1/ledger.json"),
    },
    "evidence_files": ["export-report.json", "verify-bundle.json", "build-report.json",
                       "verify-genesis.json", "import-hub.json", "import-nine.json",
                       "import-eight.json", "inspect-hub.json", "rollback-plan.json",
                       "rollback-check.json", "head-report.json", "head.json", "head-proof.json",
                       "recovery-prepare-report.json", "recovery-proposal.json",
                       "recovery-sign-report.json", "recovery-signed.json",
                       "recovery-verify-report.json", "recovery-import.json",
                       "recovery-import.blob", "recovery-decoded.json",
                       "anchor-keygen.json", "bundle.json", "genesis.json"],
}
text = json.dumps(record, indent=2) + "\n"
if out:
    pathlib.Path(out).write_text(text)
print(text, end="")
PY
