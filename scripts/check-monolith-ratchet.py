#!/usr/bin/env python3
"""Monolith ratchet gate: production lines per .rs file may only shrink.

The baseline list (monolith-ratchet.txt, repository root) caps every file that was
already over the threshold when the gate landed. A listed file over its cap fails
by name; a production .rs file that is not listed and exceeds 1500 production
lines fails as a new monolith. Caps only ever move down: when a split lands,
lower the cap in the same change (the script does not police direction, the
list header states the rule).

Production lines are counted the way the monolith plan (task-22) measured them:
everything before the first `#[cfg(test)] mod tests`-style module (a module
whose name is `tests` or ends in `_tests`). Two refinements, each used only
where the plain cut misleads, and recorded per file in the list:

- `minus-test-mods`: subtract every column-0 `#[cfg(test)] mod ...` block
  wherever it sits (inline test modules declared mid-file).
- Test-only paths (a `tests` directory component, `tests.rs`, or
  `ops_http_tests.rs`) are not production code and never trip the new-file rule.

Generated build output (target/) is never scanned.

Usage: python3 scripts/check-monolith-ratchet.py [repo-root]
Exit: 0 = within every cap, 1 = a cap was exceeded (files named), 2 = the gate
itself could not run (missing list, unreadable file).
"""

import re
import sys
from pathlib import Path

NEW_FILE_LIMIT = 1500
CFG_TEST = re.compile(r"^#\[cfg\(test\)\]")
MOD_LINE = re.compile(r"^(\s*)(?:pub(?:\s*\([^)]*\))?\s+)?mod\s+(\w+)")


def _mod_name_after(lines, i):
    """The module name a column-0 #[cfg(test)] at lines[i] introduces, if any."""
    for j in range(i, min(i + 4, len(lines))):
        m = MOD_LINE.match(lines[j])
        if m:
            return m.group(2)
    return None


def first_test_mod_cut(lines):
    """Production lines before the first #[cfg(test)] mod tests/*_tests."""
    for i, line in enumerate(lines):
        if CFG_TEST.match(line):
            name = _mod_name_after(lines, i)
            if name and (name == "tests" or name.endswith("_tests")):
                return i
    return len(lines)


def _without_strings_and_comments(line):
    line = re.sub(r'"(?:\\.|[^"\\])*"', '""', line)
    return line.split("//", 1)[0]


def minus_test_mods(lines):
    """Production lines after subtracting every column-0 cfg(test) mod block."""
    removed = 0
    i = 0
    while i < len(lines):
        if CFG_TEST.match(lines[i]) and _mod_name_after(lines, i):
            j = next(k for k in range(i, min(i + 4, len(lines))) if MOD_LINE.match(lines[k]))
            if lines[j].rstrip().endswith(";"):
                removed += j - i + 1
                i = j + 1
                continue
            depth = 0
            started = False
            k = j
            while k < len(lines):
                for ch in _without_strings_and_comments(lines[k]):
                    if ch == "{":
                        depth += 1
                        started = True
                    elif ch == "}":
                        depth -= 1
                if started and depth == 0:
                    break
                k += 1
            removed += k - i + 1
            i = k + 1
            continue
        i += 1
    return len(lines) - removed


def production_lines(path, mode):
    lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
    if mode == "minus-test-mods":
        return minus_test_mods(lines)
    return first_test_mod_cut(lines)


def is_test_path(rel):
    parts = rel.split("/")
    return "tests" in parts or parts[-1] in ("tests.rs", "ops_http_tests.rs")


def load_caps(list_path):
    """Parse `<path> <cap> [mode]` lines; `#` comments and blanks are skipped."""
    caps = {}
    for lineno, raw in enumerate(list_path.read_text(encoding="utf-8").splitlines(), 1):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        fields = line.split()
        if len(fields) not in (2, 3):
            raise ValueError(f"{list_path}:{lineno}: expected '<path> <cap> [mode]', got {raw!r}")
        path, cap = fields[0], int(fields[1])
        caps[path] = (cap, fields[2] if len(fields) == 3 else "first-test-mod")
    return caps


def main(argv):
    root = Path(argv[1]).resolve() if len(argv) > 1 else Path(__file__).resolve().parent.parent
    list_path = root / "monolith-ratchet.txt"
    if not list_path.is_file():
        print(f"monolith-ratchet: {list_path} is missing", file=sys.stderr)
        return 2
    try:
        caps = load_caps(list_path)
    except (ValueError, OSError) as error:
        print(f"monolith-ratchet: cannot read the ratchet list: {error}", file=sys.stderr)
        return 2

    violations = []
    checked = 0
    for path in sorted(root.rglob("*.rs")):
        rel_parts = path.relative_to(root).parts
        if "target" in rel_parts or ".git" in rel_parts:
            continue
        rel = path.relative_to(root).as_posix()
        entry = caps.get(rel)
        if entry is None and is_test_path(rel):
            continue
        try:
            count = production_lines(path, entry[1] if entry else "first-test-mod")
        except OSError as error:
            print(f"monolith-ratchet: cannot read {rel}: {error}", file=sys.stderr)
            return 2
        checked += 1
        if entry is not None:
            if count > entry[0]:
                violations.append(
                    f"{rel}: {count} production lines exceeds its ratchet cap {entry[0]} (lower the file or the cap only with a split)"
                )
        elif count > NEW_FILE_LIMIT:
            violations.append(
                f"{rel}: {count} production lines over the {NEW_FILE_LIMIT} new-file limit and not on the ratchet list"
            )

    for listed in caps:
        if not (root / listed).is_file():
            violations.append(f"{listed}: on the ratchet list but the file is gone (drop or correct its line)")

    if violations:
        print("monolith-ratchet: over the line:")
        for violation in violations:
            print(f"  {violation}")
        return 1
    print(
        f"monolith-ratchet: ok ({checked} production files checked, {len(caps)} caps enforced, "
        f"new-file limit {NEW_FILE_LIMIT})"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
