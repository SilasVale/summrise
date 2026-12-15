#!/usr/bin/env bash
# Shared hub-unit render/update helpers, sourced by install-hub.sh and deploy-hub.sh. Not executed.
#
# The hub unit passes the existing `summrise-device` release flags so `/health.version` is the
# release version (2.1.0):
#   --release-version <X.Y.Z> --release-sha <64hex> --release-channel <canary|stable>
# `packaging/linux/summrise-hub.service` is a TEMPLATE for these three placeholders:
# install-hub.sh renders it (first install/re-provision); deploy-hub.sh updates the installed unit's
# release flags in place (upgrade/rollback). Never install the raw template.

hub_unit_facts() { # hub_unit_facts <unit-file> -> "version|sha|channel" (empty fields if absent)
  python3 - "$1" <<'PY'
import re, sys
try:
    text = open(sys.argv[1], encoding="utf-8").read()
except OSError:
    print("||")
    raise SystemExit(0)
facts = []
for line in text.splitlines():
    if line.strip().startswith("ExecStart="):
        for flag in ("--release-version", "--release-sha", "--release-channel"):
            m = re.search(re.escape(flag) + r"(?:\s+|=)(\S+)", line)
            facts.append(m.group(1) if m else "")
        break
print("|".join(facts) if facts else "||")
PY
}

hub_unit_render() { # template out install_dir data_dir user group port relay no_relay root_public_key version sha channel
  [[ $# -eq 13 ]] || { echo "hub-unit: internal error: render needs 13 arguments" >&2; return 2; }
  python3 - "$@" <<'PY'
import os, re, sys
(template, out, install_dir, data_dir, user, group, port, relay, no_relay,
 root_public_key, version, sha, channel) = sys.argv[1:14]
if not re.match(r"^[0-9]+\.[0-9]+\.[0-9]+$", version):
    sys.exit(f"hub-unit: invalid release version {version!r}")
if not re.match(r"^[0-9a-f]{64}$", sha):
    sys.exit("hub-unit: release sha must be 64 lowercase hex")
if channel not in ("canary", "stable"):
    sys.exit(f"hub-unit: invalid release channel {channel!r}")
if no_relay not in ("0", "1"):
    sys.exit("hub-unit: internal no_relay flag must be 0 or 1")
if not re.match(r"^[0-9]+$", port):
    sys.exit("hub-unit: invalid port")
try:
    text = open(template, encoding="utf-8").read()
except OSError as exc:
    sys.exit(f"hub-unit: cannot read unit template {template}: {exc}")
text = text.replace("/opt/summrise-hub", install_dir)
text = text.replace("/var/lib/summrise-hub", data_dir)
text = re.sub(r"(?m)^User=summrise$", lambda m: f"User={user}", text)
text = re.sub(r"(?m)^Group=summrise$", lambda m: f"Group={group}", text)
if "--port 7737" not in text:
    sys.exit("hub-unit: unit template lacks '--port 7737'")
text = text.replace("--port 7737", f"--port {port}")
if no_relay == "1":
    text = re.sub(r"(?m)^Environment=SUMMRISE_MESH_RELAY=.*\n?", "", text)
else:
    if relay:
        if "100.85.163.159:8444" not in text:
            sys.exit("hub-unit: unit template lacks the default relay line")
        text = text.replace("100.85.163.159:8444", relay)
if root_public_key:
    def add_root(m):
        return m.group(1) + f" --root-public-key-file {root_public_key}"
    text, n = re.subn(r"(?m)^(ExecStart=.*)$", add_root, text, count=1)
    if n != 1:
        sys.exit("hub-unit: unit template lacks ExecStart")
for placeholder, value in (("__RELEASE_VERSION__", version), ("__RELEASE_SHA__", sha),
                           ("__RELEASE_CHANNEL__", channel)):
    text = text.replace(placeholder, value)
left = sorted(set(re.findall(r"__[A-Z][A-Z0-9_]*__", text)))
if left:
    sys.exit("hub-unit: unresolved template placeholders: " + ", ".join(left))
exec_lines = [ln for ln in text.splitlines() if ln.strip().startswith("ExecStart=")]
if len(exec_lines) != 1:
    sys.exit(f"hub-unit: unit template must have exactly one ExecStart line (got {len(exec_lines)})")
line = exec_lines[0]
for flag, value in (("--release-version", version), ("--release-sha", sha),
                    ("--release-channel", channel)):
    if not re.search(re.escape(flag) + r"\s+" + re.escape(value) + r"(?:\s|$)", line):
        sys.exit(f"hub-unit: rendered ExecStart lacks {flag} {value}")
open(out, "w", encoding="utf-8").write(text)
os.chmod(out, 0o644)
PY
}

hub_unit_set_release() { # installed-unit out version sha channel
  [[ $# -eq 5 ]] || { echo "hub-unit: internal error: set-release needs 5 arguments" >&2; return 2; }
  python3 - "$@" <<'PY'
import os, re, sys
unit, out, version, sha, channel = sys.argv[1:6]
if not re.match(r"^[0-9]+\.[0-9]+\.[0-9]+$", version):
    sys.exit(f"hub-unit: invalid release version {version!r}")
if not re.match(r"^[0-9a-f]{64}$", sha):
    sys.exit("hub-unit: release sha must be 64 lowercase hex")
if channel not in ("canary", "stable"):
    sys.exit(f"hub-unit: invalid release channel {channel!r}")
try:
    text = open(unit, encoding="utf-8").read()
except OSError as exc:
    sys.exit(f"hub-unit: cannot read installed unit {unit}: {exc}")
lines = text.splitlines(keepends=True)
changed = False
flag_re = re.compile(r"[ \t]+--release-(?:version|sha|channel)(?:=|[ \t]+)\S+")
for i, line in enumerate(lines):
    stripped = line.lstrip()
    if not stripped.startswith("ExecStart="):
        continue
    if changed:
        sys.exit("hub-unit: installed unit has more than one ExecStart line")
    newline = "\n" if line.endswith("\n") else ""
    body = line[:-1] if newline else line
    body = re.sub(r"\r$", "", body)
    body = flag_re.sub("", body).rstrip()
    body += (f" --release-version {version} --release-sha {sha}"
             f" --release-channel {channel}")
    lines[i] = body + newline
    changed = True
if not changed:
    sys.exit("hub-unit: installed unit has no ExecStart line")
text = "".join(lines)
if "__RELEASE_" in text or re.search(r"__[A-Z][A-Z0-9_]*__", text):
    sys.exit("hub-unit: installed unit still has unresolved template placeholders; re-run install-hub.sh")
exec_lines = [ln for ln in text.splitlines() if ln.strip().startswith("ExecStart=")]
if len(exec_lines) != 1:
    sys.exit("hub-unit: installed unit must have exactly one ExecStart line")
line = exec_lines[0]
for flag, value in (("--release-version", version), ("--release-sha", sha),
                    ("--release-channel", channel)):
    matches = re.findall(re.escape(flag) + r"(?:\s+|=)(\S+)", line)
    if matches != [value]:
        sys.exit(f"hub-unit: updated ExecStart has {flag} values {matches!r}, expected [{value!r}]")
open(out, "w", encoding="utf-8").write(text)
os.chmod(out, 0o644)
PY
}
