#!/usr/bin/env bash
# ── THE MUTATION THAT MUST FAIL THIS GATE (run 2026-10-09 in the agent repository) ─────────────────
# MUTATION: in device/summrise-shell-policy/src/boot.rs, the shell_constants() entry
#           `"CONTROL_PROBE_MS": 1_000.0,` -> `"CONTROL_PROBE_MS": 2_000.0,` — a change to the CODE.
#           A COMMENT edit is NOT a mutation: it rebuilds and produces the same bytes, and this gate is
#           right to pass on that (the same note the url-policy gate carries).
# RESULT:   exit 1 —
#             ::error::../desktop-electron/src/summrise_shell_policy_bg.wasm is STALE — the crate
#             changed without a rebuild. Fix it with: bash device/summrise-shell-policy/build.sh, then commit
#           and exit 0 again the moment the source is restored (the gate builds into a scratch directory,
#           so it never writes the tree it is judging).
#
# shell-policy-wasm-freshness — THE COMMITTED WASM POLICY MUST BE WHAT THE CRATE BUILDS.
#
# ── WHY THIS IS A SIBLING OF url-policy-wasm-freshness.bash AND NOT AN EXTENSION OF IT ────────────
#
# The two crates are peers that do NOT depend on each other (see device/summrise-shell-policy/Cargo.toml
# for the measured reason: wasm-bindgen exports the whole crate GRAPH, so a dependency would put a second
# copy of the url policy's `thread_local!` port state into this module). Two peers, one build script and
# one `--check` each — and a SINGLE gate covering both would carry a mutation proof that breaks only ONE
# of them, which is a weaker proof than either of these has. The three "cheap questions" below are
# deliberately repeated rather than factored into a shared library: a third artifact between two gates is
# a third thing whose own correctness nothing proves, and the overlap is twelve lines.
#
# ── WHY IT EXISTS, and it is the cost landing 6b was warned about ─────────────────────────────────
#
# The desktop shell's decisions are Rust compiled to wasm, and the glue + the module are COMMITTED (a
# checkout has no wasm-pack, and every job builds from the committed file). So a Rust edit that nobody
# rebuilt ships the OLD DECISIONS, silently, on the next release. **NOTHING ELSE IN THIS REPOSITORY CAN
# SEE THAT**: `device/desktop-electron`'s `npm test` loads the committed bytes, so it passes on a stale
# artifact, and `cargo test -p summrise-shell-policy` tests the SOURCE.
#
# AND THE FAILURE IS LOUDER THAN THE URL POLICY'S WOULD HAVE BEEN: `main.js` requires BOTH glues, and the
# shell policy is the one that answers whether the agent's port is 18080 or the deployment's — a device
# that received a new main.js and a stale module would run the new code against the old answers.
#
# ── WHAT IT RUNS, AND WHY IT IS NOT A SECOND COPY OF THE BUILD ────────────────────────────────────
#
# `device/summrise-shell-policy/build.sh --check` — the SAME script and the same command a build uses, with
# the output going to a scratch directory instead of the tree. It rebuilds the module and compares bytes:
#
#   a fresh build  vs  device/desktop-electron/src/   (glue, types, module)
#
# and it exits 1 naming each stale file with the command that refreshes it. A second wasm-pack line here
# is how a gate and a build would come to disagree about what "fresh" means.
#
# ── IT EXITS 2 WHEN IT CANNOT RUN AT ALL ─────────────────────────────────────────────────────────
#
# `cargo`, `wasm-pack` and the `wasm32-unknown-unknown` target are all required, and exit 2 means "n/a":
# a host without them cannot make this judgement, and saying so is better than a green that means
# nothing. THE CHEAP QUESTIONS COME FIRST — a target check before a tool install.
#
# AND THE JUDGEMENT HAS ONE TREE, NOT TWO: device/desktop-electron/src is the only copy of these files
# in this repository (there is no npm copy), so a fresh build compared against it is the whole check.
set -uo pipefail
cd "$(dirname "$0")/../.." || exit 1
export PATH="$HOME/.cargo/bin:$PATH"

if ! command -v cargo >/dev/null 2>&1; then
  echo "  n/a no cargo on PATH — the freshness check rebuilds the wasm module"
  exit 2
fi
if ! command -v wasm-pack >/dev/null 2>&1; then
  echo "  n/a no wasm-pack on PATH — the freshness check rebuilds the wasm module"
  exit 2
fi
if ! rustup target list --installed 2>/dev/null | grep -qx wasm32-unknown-unknown; then
  echo "  n/a the wasm32-unknown-unknown target is not installed, so the module cannot be rebuilt"
  exit 2
fi

# THE STATUS IS KEPT BY EXITING, NOT BY PRINTING (`cmd && echo ok || echo FAIL` throws it away), and the
# build's own output is not swallowed: a compile error must read as a compile error, not as a stale
# artifact. `--check` exits 1 with `::error::` lines that name the file and the fix.
if ! bash device/summrise-shell-policy/build.sh --check; then
  echo "shell-policy-wasm-freshness: the committed wasm policy is NOT what device/summrise-shell-policy builds."
  echo "  The files are COMMITTED, so this is the only place the drift could be caught: rebuild, commit,"
  echo "  and re-run. If the crate did not change, the build is not reproducible — say so rather than"
  echo "  committing a different artifact."
  exit 1
fi
exit 0
