#!/usr/bin/env python3
"""Cross-check the release role list and asset count across every source.

The role list is copied in several layers (Python staging helper, Rust release crate, finalizer,
verifier, CI, tests, fixtures, docs). P2 retired `shell` and C5e retired `console`; R1 sets the
final 2.1.0 contract at 8 roles / 22 assets: launch, device, helper, desktop, hub, broker, relay,
setup. This script fails until every source agrees and `console`/`shell` stay absent everywhere.

Run: python3 scripts/test-release-role-contract.py
"""
from __future__ import annotations

import hashlib
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# R1 final 2.1.0 command (shell and console retired): 8 roles / 22 assets.
EXPECTED_ROLES = ["launch", "device", "helper", "desktop", "hub", "broker", "relay", "setup"]
EXPECTED_COUNT = 22
RETIRED = {"console", "shell"}

errors: list[str] = []
ok: list[str] = []


def check(condition: bool, message: str) -> None:
    (ok if condition else errors).append(message)


def read(rel: str) -> str:
    path = ROOT / rel
    if not path.is_file():
        errors.append(f"{rel}: file is missing")
        return ""
    return path.read_text(encoding="utf-8")


def words(text: str) -> list[str]:
    return re.findall(r"[a-z][a-z0-9_-]*", text)


def extract_python_roles(rel: str, pattern: str, label: str) -> list[str]:
    source = read(rel)
    match = re.search(pattern, source, re.S | re.M)
    if not match:
        errors.append(f"{rel}: cannot locate {label}")
        return []
    return re.findall(r"['\"]([a-z][a-z0-9_-]*)['\"]", match.group(1))


def compare_roles(rel: str, label: str, roles: list[str], suffix: list[str] | None = None) -> None:
    observed = list(roles) + list(suffix or [])
    check(observed == EXPECTED_ROLES,
          f"{rel} ({label}): {observed!r} == {EXPECTED_ROLES!r}" if observed == EXPECTED_ROLES
          else f"{rel} ({label}): {observed!r} != {EXPECTED_ROLES!r}")


# 1. Python staging helper (the canonical writer/oracle).
compare_roles(
    "scripts/stage-release-bundle.py", "ROLES",
    extract_python_roles("scripts/stage-release-bundle.py", r"^ROLES\s*=\s*\((.*?)\)", "ROLES tuple"))

# 2. Test-side staging helper ROLES.
compare_roles(
    "scripts/test-stage-release-bundle.py", "ROLES",
    extract_python_roles("scripts/test-stage-release-bundle.py",
                         r"^ROLES\s*=\s*\((.*?)\)", "ROLES tuple"))

# 3. Rust release crate ROLES const.
rust_const = read("device/release/src/release_bundle/consts.rs")
match = re.search(r"pub const ROLES:\s*\[&str;\s*\d+\]\s*=\s*\[(.*?)\];", rust_const, re.S)
if not match:
    errors.append("device/release/src/release_bundle/consts.rs: cannot locate ROLES")
else:
    compare_roles("device/release/src/release_bundle/consts.rs", "ROLES",
                  re.findall(r"\"([a-z][a-z0-9_-]*)\"", match.group(1)))

# 4. Rust finalize validator names(): roles list + setup special case.
assets_rs = read("device/release/src/finalize_validate/assets.rs")
match = re.search(r"for role in \[(.*?)\]\s*\{\s*\n\s*stems\.push", assets_rs, re.S)
if not match:
    errors.append("device/release/src/finalize_validate/assets.rs: cannot locate names() role list")
else:
    compare_roles("device/release/src/finalize_validate/assets.rs", "names()",
                  re.findall(r"\"([a-z][a-z0-9_-]*)\"", match.group(1)), ["setup"])

# 5. Python finalizer ROLES tuple (names() iterates it; setup is the last member).
compare_roles(
    "scripts/finalize-release.py", "ROLES",
    extract_python_roles("scripts/finalize-release.py",
                         r"^ROLES\s*=\s*\((.*?)\)", "ROLES tuple"))

# 6. summrise-stage CLI: allowed/required role flags, usage line, and input order.
stage_bin = read("device/release/src/bin/summrise-stage/release_bundle.rs")
for label in ("allowed", "required"):
    block = re.search(rf"fn run_stage.*?{label}\.extend\(\[(.*?)\]\);", stage_bin, re.S)
    if not block:
        errors.append(f"device/release/src/bin/summrise-stage/release_bundle.rs: cannot locate {label} roles")
    else:
        names = re.findall(r"\"([a-z][a-z0-9_-]*)\"", block.group(1))
        compare_roles("device/release/src/bin/summrise-stage/release_bundle.rs", f"{label} roles",
                      [n for n in names if n not in ("launcher-seed", "release-seed")])
usage = re.search(r"fn usage_line.*?\"stage\"\s*=>\s*\{(.*?)\}", stage_bin, re.S)
if not usage:
    errors.append("device/release/src/bin/summrise-stage/release_bundle.rs: cannot locate stage usage")
else:
    usage_roles = re.findall(r"--([a-z][a-z0-9_-]*)\s+PATH", usage.group(1))
    compare_roles("device/release/src/bin/summrise-stage/release_bundle.rs", "stage usage",
                  [r for r in usage_roles if r in EXPECTED_ROLES])

# 7. Rust bundle CLI tests + fixture generator.
for rel, pattern, label in [
    ("device/release/tests/release_bundle_cli.rs",
     r"const ROLES:\s*\[&str;\s*\d+\]\s*=\s*\[(.*?)\];", "ROLES"),
    ("device/release/tests/fixtures/release-bundle/generate_corpus.py",
     r"^ROLES\s*=\s*\((.*?)\)", "ROLES"),
]:
    source = read(rel)
    match = re.search(pattern, source, re.S | re.M)
    if not match:
        errors.append(f"{rel}: cannot locate {label}")
    else:
        compare_roles(rel, label, re.findall(r"['\"]([a-z][a-z0-9_-]*)['\"]", match.group(1)))

# 8. CI installer stage invocation passes exactly the roles.
installer = read(".github/workflows/installer.yml")
stage_block = re.search(r"python scripts/stage-release-bundle\.py stage \\\n(.*?)\n\s*--signer", installer, re.S)
if not stage_block:
    errors.append(".github/workflows/installer.yml: cannot locate the stage-release-bundle.py stage invocation")
else:
    ci_roles = re.findall(r"--([a-z][a-z0-9_-]*)\s", stage_block.group(1))
    compare_roles(".github/workflows/installer.yml", "stage args", ci_roles)

# 9. Verifier legacy default count.
verify = read("scripts/verify-release.py")
match = re.search(r"^DEFAULT_EXPECTED_COUNT\s*=\s*(\d+)", verify, re.M)
if not match:
    errors.append("scripts/verify-release.py: cannot locate DEFAULT_EXPECTED_COUNT")
else:
    check(int(match.group(1)) == EXPECTED_COUNT,
          f"scripts/verify-release.py: DEFAULT_EXPECTED_COUNT={match.group(1)} == {EXPECTED_COUNT}"
          if int(match.group(1)) == EXPECTED_COUNT
          else f"scripts/verify-release.py: DEFAULT_EXPECTED_COUNT={match.group(1)} != {EXPECTED_COUNT}")

# 10. Docs state the same asset count.
docs = read("docs/RELEASE-FINALIZE.md")
needle = f"{EXPECTED_COUNT}-asset"
check(needle in docs,
      f"docs/RELEASE-FINALIZE.md: names the {needle} set"
      if needle in docs else f"docs/RELEASE-FINALIZE.md: no '{needle}' asset-count reference")

# 11. Structural count: 2 assets per role + 6 fixed (release json+sidecar, inventory+sidecar,
# SHA256SUMS, READY).
check(2 * len(EXPECTED_ROLES) + 6 == EXPECTED_COUNT,
      f"role/count formula: 2*{len(EXPECTED_ROLES)}+6 == {EXPECTED_COUNT}"
      if 2 * len(EXPECTED_ROLES) + 6 == EXPECTED_COUNT
      else f"role/count formula: 2*{len(EXPECTED_ROLES)}+6 != {EXPECTED_COUNT}")

# 12. Retired roles: only allowed while they are still expected (legacy R0 sets); once a role is
# not expected, any remaining appearance in a role-list source is a failure. `installer.yml` and
# the finalizer may keep stale-cleanup strings for a retired binary name (`summrise-shell.exe`),
# so the workflow check is that no `--shell` role argument or `summrise-shell-<v>` asset stem
# survives, and the other three role lists must not name the retired role at all.
if RETIRED.isdisjoint(EXPECTED_ROLES):
    # A quoted role literal is a role-list member; comments may explain the retirement by name.
    def quoted_retired(source: str) -> bool:
        return any(re.search(r"['\"]" + re.escape(role) + r"['\"]", source) for role in RETIRED)
    for rel, source in [
        ("scripts/stage-release-bundle.py", read("scripts/stage-release-bundle.py")),
        ("device/release/src/release_bundle/consts.rs", rust_const),
        ("scripts/finalize-release.py", read("scripts/finalize-release.py")),
    ]:
        check(not quoted_retired(source),
              f"{rel}: retired roles absent from release role lists"
              if not quoted_retired(source)
              else f"{rel}: retired roles still named in a release role list")
    installer = read(".github/workflows/installer.yml")
    shell_role = "--shell" in installer or "summrise-shell-" in installer
    check(not shell_role,
          ".github/workflows/installer.yml: no --shell role argument or summrise-shell-* asset"
          if not shell_role
          else ".github/workflows/installer.yml: retired shell role still passed or named as an asset")
else:
    ok.append("legacy set still includes retired roles (R1 removes them)")

# 13. Helper revision-9 pin parity: the trusted helper pin must be the exact bytes of the checked-in
# staging helper (rev-9 is byte-identical), and the local revision-9 copy must match when present.
helper_bytes = (ROOT / "scripts" / "stage-release-bundle.py").read_bytes()
helper_sha = hashlib.sha256(helper_bytes).hexdigest()
core = read("device/release/src/finalize_validate/core.rs")
core_path = re.search(r'pub const TRUSTED_HELPER: &str = "([^"]+)"', core)
core_sha = re.search(r'pub const TRUSTED_HELPER_SHA: &str =\s*\n?\s*"([0-9a-f]{64})"', core)
fin = read("scripts/finalize-release.py")
fin_path = re.search(r"TRUSTED_HELPER=E/'([^']+)'", fin)
fin_sha = re.search(r"TRUSTED_HELPER_SHA='([0-9a-f]{64})'", fin)
if not (core_path and core_sha and fin_path and fin_sha):
    errors.append("helper revision-9 pins: cannot locate TRUSTED_HELPER path/sha in core.rs or finalize-release.py")
else:
    check("revision-9" in core_path.group(1) and "revision-9" in fin_path.group(1),
          "helper pins: both sources name revision-9")
    check(core_path.group(1).endswith(fin_path.group(1)),
          "helper pins: core.rs and finalize-release.py name the same revision-9 path")
    check(core_sha.group(1) == helper_sha and fin_sha.group(1) == helper_sha,
          f"helper pins: TRUSTED_HELPER_SHA == sha256(scripts/stage-release-bundle.py) ({helper_sha[:12]}…)")
    local_helper = Path("/home/zss/summrise-product/.superpowers/sdd/continuation-cad0a3a9/full-product-ui-refactor/a3-redesign/continuation-e7a56696") / fin_path.group(1)
    if local_helper.is_file():
        local_bytes = local_helper.read_bytes()
        check(local_bytes == helper_bytes,
              "helper rev-9 local copy is byte-identical to scripts/stage-release-bundle.py"
              if local_bytes == helper_bytes else
              "helper rev-9 local copy differs from scripts/stage-release-bundle.py")
    else:
        ok.append("helper rev-9 local copy not present on this host (pins still checked)")

# 14. CI handoff: the Linux artifact job and the approved role-contract step exist once.
installer = read(".github/workflows/installer.yml")
check(re.search(r"^  linux-artifacts:", installer, re.M) is not None,
      ".github/workflows/installer.yml: linux-artifacts job" if re.search(r"^  linux-artifacts:", installer, re.M)
      else ".github/workflows/installer.yml: no linux-artifacts job")
check(installer.count("scripts/test-release-role-contract.py") >= 1,
      ".github/workflows/installer.yml: role-contract CI step present"
      if installer.count("scripts/test-release-role-contract.py") >= 1
      else ".github/workflows/installer.yml: role-contract CI step missing")
check("needs: linux-artifacts" in installer,
      ".github/workflows/installer.yml: windows-installer depends on linux-artifacts"
      if "needs: linux-artifacts" in installer
      else ".github/workflows/installer.yml: windows-installer does not need linux-artifacts")

for line in ok:
    print("ok: " + line)
if errors:
    for line in errors:
        print("FAIL: " + line, file=sys.stderr)
    print(f"ROLE_CONTRACT_FAIL {len(errors)} mismatch(es)", file=sys.stderr)
    sys.exit(1)
print(f"ROLE_CONTRACT_OK {len(EXPECTED_ROLES)} roles / {EXPECTED_COUNT} assets")
