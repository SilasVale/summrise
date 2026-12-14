#!/usr/bin/env bash
# Refresh the committed console page on one PR branch: merge main, rebuild dist, verify, push.
#
# device/console-page/web/dist/index.html is a build artifact that is committed on purpose
# (include_str! embeds it, so the binary is built from a tree with no Node in it). Every console
# branch that merges main conflicts on that generated file; this script does by hand what the
# lanes did 8 times in one day: merge origin/main, let the rebuild resolve dist, run the stale
# page gate, and optionally push.
#
# Usage: scripts/refresh-console-dist.sh [--worktree PATH] [--push] [--dry-run]
#
#   --worktree PATH  the branch's worktree (default: the current directory)
#   --push           push the refreshed branch with --force-with-lease after the gate passes
#   --dry-run        print the plan and change nothing (no fetch, no merge, no build; a dirty
#                    worktree is reported, not refused)
#
# It refuses a dirty worktree (real runs only), a detached HEAD, the main branch, or any merge
# conflict beyond dist/index.html (that merge is aborted and the worktree restored). The page is
# never hand-edited: a dist conflict is resolved by rebuilding it from the merged sources. One
# build is enough: the post-merge rebuild is skipped after that, and the final --check build is
# skipped when the committed page already equals the build output (compared by blob hash).
set -euo pipefail

DIST="device/console-page/web/dist/index.html"
WT="$PWD"
PUSH=0
DRY_RUN=0
export GIT_TERMINAL_PROMPT=0

usage() {
    cat <<'EOF'
Usage: scripts/refresh-console-dist.sh [--worktree PATH] [--push] [--dry-run]

  --worktree PATH  the branch's worktree (default: the current directory)
  --push           push the refreshed branch with --force-with-lease after the gate passes
  --dry-run        print the plan and change nothing (no fetch, no merge, no build; a dirty
                   worktree is reported, not refused)
EOF
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --worktree)
            [ "$#" -ge 2 ] || { echo "refresh-console-dist: --worktree needs a path" >&2; exit 2; }
            WT="$2"; shift 2 ;;
        --push) PUSH=1; shift ;;
        --dry-run) DRY_RUN=1; shift ;;
        -h|--help) usage; exit 0 ;;
        *) echo "refresh-console-dist: unknown argument: $1" >&2; usage >&2; exit 2 ;;
    esac
done

say() { echo "refresh-console-dist: $*"; }
die() { echo "refresh-console-dist: $*" >&2; exit 2; }

# One build per run: BUILT remembers that the page was already rebuilt from the merged tree.
BUILT=0
build_page() {
    "$WT/scripts/build-web.sh"
    BUILT=1
}

# The target must be the root of a worktree, not a subdirectory of one.
[ -d "$WT" ] || die "not a directory: $WT"
WT="$(cd "$WT" && pwd -P)"
top="$(git -C "$WT" rev-parse --show-toplevel 2>/dev/null)" || die "not a git worktree: $WT"
[ "$(cd "$top" && pwd -P)" = "$WT" ] || die "not a worktree root: $WT (root is $top)"

cd "$WT"
BRANCH="$(git symbolic-ref -q --short HEAD)" || die "detached HEAD: check out the branch first"
case "$BRANCH" in
    main|master) die "refusing to refresh $BRANCH: this tool is for PR branches" ;;
esac

# A dry run only reads: it reports a dirty worktree instead of refusing it.
dirty="$(git status --porcelain)"
if [ -n "$dirty" ] && [ "$DRY_RUN" = 0 ]; then
    printf '%s\n' "$dirty" >&2
    die "dirty worktree: commit or stash first"
fi

# On this network the direct GitHub route sometimes stalls; the local relay is the fallback.
# Retry through it on a TLS error, a timeout, or a connection failure.
RELAY="socks5h://127.0.0.1:1081"
TIMEOUT=()
command -v timeout >/dev/null 2>&1 && TIMEOUT=(timeout 90)
net_git() {
    local out rc attempt
    for attempt in 1 2 3; do
        out="$("${TIMEOUT[@]}" git "$@" 2>&1)" && rc=0 || rc=$?
        if [ "$rc" -eq 0 ]; then
            printf '%s\n' "$out"
            return 0
        fi
        # Many worktrees share this object store; another agent may hold the ref lock.
        if grep -qi 'cannot lock ref' <<<"$out" && [ "$attempt" -lt 3 ]; then
            say "ref lock held by another git process; retry $attempt in 2s" >&2
            sleep 2
            continue
        fi
        break
    done
    if [ "$rc" -eq 124 ] || grep -qiE 'tls|ssl|gnutls|handshake|timed? ?out|could not resolve|failed to connect' <<<"$out"; then
        say "direct route failed (rc $rc); retrying through the local relay $RELAY" >&2
        "${TIMEOUT[@]}" git -c "http.proxy=$RELAY" "$@"
    else
        printf '%s\n' "$out" >&2
        return "$rc"
    fi
}

main_state() {
    if git merge-base --is-ancestor origin/main HEAD; then
        echo "already merged (origin/main $(git rev-parse --short origin/main))"
    else
        echo "will merge origin/main $(git rev-parse --short origin/main)"
    fi
}

# Node is only needed to build the page; the dependency tree is gitignored and shared between
# worktrees on this box, so link the main checkout's copy instead of installing per worktree.
MAIN_WT="$(dirname "$(cd "$(git rev-parse --git-common-dir)" && pwd -P)")"
NODE_MODULES="$WT/device/console-page/web/node_modules"
NODE_PLAN="present"
if [ ! -d "$NODE_MODULES" ]; then
    if [ -d "$MAIN_WT/device/console-page/web/node_modules" ]; then
        NODE_PLAN="link from $MAIN_WT/device/console-page/web/node_modules"
    else
        NODE_PLAN="MISSING - run npm ci in device/console-page/web first"
    fi
fi

if [ "$DRY_RUN" = 1 ]; then
    say "DRY RUN - nothing is changed"
    printf '  worktree:    %s\n' "$WT"
    printf '  branch:      %s\n' "$BRANCH"
    if [ -n "$dirty" ]; then
        printf '  dirty:       yes - a real run would refuse; the dry run only reports it:\n'
        printf '%s\n' "$dirty" | sed 's/^/               /'
    else
        printf '  dirty:       no\n'
    fi
    printf '  main:        %s (not fetched in a dry run)\n' "$(main_state)"
    printf '  node_modules: %s\n' "$NODE_PLAN"
    printf '  plan:\n'
    printf '    git fetch origin main\n'
    printf '    git merge --no-edit origin/main\n'
    printf '    # a dist-only conflict: rebuild %s and commit the merge\n' "$DIST"
    printf '    # (no second rebuild after the merge; no dist conflict: one rebuild + commit if changed)\n'
    printf '    %s/scripts/build-web.sh --check   # skipped if the committed page equals the build output\n' "$WT"
    if [ "$PUSH" = 1 ]; then
        printf '    git fetch origin %s   # the lease is compared with the real remote tip\n' "$BRANCH"
        printf '    git push --force-with-lease origin HEAD:%s\n' "$BRANCH"
    else
        printf '    (no push: pass --push to update origin/%s)\n' "$BRANCH"
    fi
    exit 0
fi

# --- real run -------------------------------------------------------------------------------
if [ "$NODE_PLAN" = "MISSING - run npm ci in device/console-page/web first" ]; then
    die "$NODE_PLAN"
fi
if [ ! -d "$NODE_MODULES" ]; then
    say "linking node_modules from $MAIN_WT/device/console-page/web/node_modules"
    ln -s "$MAIN_WT/device/console-page/web/node_modules" "$NODE_MODULES"
fi

say "fetching origin/main"
net_git fetch origin main

say "merging origin/main into $BRANCH"
if ! git merge --no-edit origin/main; then
    mapfile -t conflicts < <(git diff --name-only --diff-filter=U)
    if [ "${#conflicts[@]}" -eq 0 ]; then
        git merge --abort 2>/dev/null || true
        die "merge failed without conflicts; aborted"
    fi
    bad=()
    for f in "${conflicts[@]}"; do [ "$f" = "$DIST" ] || bad+=("$f"); done
    if [ "${#bad[@]}" -ne 0 ]; then
        git merge --abort
        echo "refresh-console-dist: refusing: conflicts beyond $DIST (${bad[*]}); merge aborted, worktree restored" >&2
        exit 3
    fi
    say "dist-only conflict: resolving by rebuilding the page"
    if ! build_page; then
        say "rebuild failed; trying to abort the merge" >&2
        git merge --abort 2>/dev/null || say "merge left in progress: resolve or run git merge --abort" >&2
        exit 4
    fi
    git add "$DIST"
    git commit --no-edit
fi

if [ "$BUILT" = 1 ]; then
    say "skipping the post-merge rebuild: the dist-only conflict was already rebuilt from the merged sources"
else
    say "rebuilding $DIST"
    build_page
    git add "$DIST"
    if ! git diff --cached --quiet; then
        git commit -m "chore(console-web): rebuild dist on main"
    fi
fi

say "verifying the committed page is fresh"
built_hash="$(git hash-object "$DIST")"
head_hash="$(git rev-parse "HEAD:$DIST")"
if [ "$built_hash" = "$head_hash" ]; then
    say "committed page is the build output (blob $(git rev-parse --short "$head_hash")); skipping the redundant --check build"
else
    "$WT/scripts/build-web.sh" --check
fi

if [ "$PUSH" = 1 ]; then
    # --force-with-lease compares against the remote-tracking ref; fetching only main leaves
    # origin/<branch> stale, so the lease can refuse a push that would have been safe. Fetch the
    # branch itself so the lease is compared with the real remote tip.
    say "fetching origin/$BRANCH for an accurate --force-with-lease"
    if ! net_git fetch origin "+refs/heads/$BRANCH:refs/remotes/origin/$BRANCH"; then
        say "warning: could not fetch origin/$BRANCH (new branch or network); the lease will use the existing tracking ref" >&2
    fi
    say "pushing $BRANCH (--force-with-lease)"
    net_git push --force-with-lease origin "HEAD:$BRANCH" || die "push failed"
fi

git log --oneline -2
git rev-parse HEAD
