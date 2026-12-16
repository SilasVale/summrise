#!/usr/bin/env bash
# Build the console's React page and, with --check, fail when the committed page is stale.
#
# The page is embedded in the device binary (the `summrise-console-page` crate, mounted by the
# device entry) with include_str!, so a source change that does not update
# device/console-page/web/dist/index.html still compiles and still ships yesterday's UI. This is
# the gate CI runs after npm ci/typecheck/test; run it from the repository root.
set -euo pipefail
REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$REPO_ROOT/device/console-page/web"
# THE WASM LOGIC IS PART OF THIS PAGE. A source edit that did not rebuild it is a stale artifact.
# The check is now the Rust xtask (device job runs it authoritatively); a page-only checkout
# without cargo falls back to the frozen node original, loudly, until it is deleted.
if command -v cargo >/dev/null 2>&1; then
    cargo run --quiet --manifest-path "$REPO_ROOT/device/Cargo.toml" -p summrise-xtask -- console-logic
    # The page's payload types are generated from Rust too: a declaration edited without
    # regenerating leaves a TS type that lies, so --check is part of this gate.
    if [[ "${1:-}" == "--check" ]]; then
        cargo run --quiet --manifest-path "$REPO_ROOT/device/Cargo.toml" -p summrise-xtask -- payload-contract --check
    fi
else
    echo "build-web: cargo not found; falling back to node scripts/check-console-logic.mjs (transition)" >&2
    node ../../../scripts/check-console-logic.mjs
fi
npm run build
if [[ "${1:-}" == "--check" ]]; then
    # **THE PATHSPEC IS THE CHECK.** `git -C ../..` used to run inside device/, where the pathspec
    # `device/console-page/web/dist/index.html` matched nothing, so the diff always passed and this gate
    # could not fail. The root is now computed once, and a stale page is a red build with a sentence
    # that says how to fix it.
    if ! git -C "$REPO_ROOT" diff --exit-code -- device/console-page/web/dist/index.html; then
        echo "build-web: the committed page is stale — commit device/console-page/web/dist/index.html" >&2
        exit 1
    fi
fi
