# Forge MCP and TAPD status: work-host source, plugin track, deferred media fix

- **Date:** 2026-12-17
- **Status:** record. The operator deferred implementation; this note preserves what was
  verified and the paths left open. No source, binary, profile, or plugin change was made.
- **Scope:** the Forge MCP source and runtime behind `work.saisi.online`; the Summrise
  plugin track from 2026-11-30; the TAPD access gap reported on 2026-12-16.

## Decision

The operator asked for a record of the state and postponed the fix ("先记录下文档，先不做了").
Direct TAPD API calls stay the working path for comment/description images and attachments
until a code change is scheduled.

## Verified state (2026-12-17)

### Forge source and runtime on the work host

- `work.saisi.online` is served through `DESKTOP-84T3LIN`; its DSH runs on `10.10.61.83`,
  reached from `DESKTOP-84T3LIN` with
  `ssh -i C:\ProgramData\SummriseBridge\dsh-workspace -p 22122 zhengsaisi@10.10.61.83`.
- The source checkout is `/home/zhengsaisi/summrise-forge`, branch `master`, HEAD `19a112b`
  (2026-10-26), clean. It is **7 commits ahead of `origin/master`** (`a4dab8d..19a112b`,
  pipeline and job fixes; `3f0459c` also touches `crates/forge-server/src/main.rs`). Its
  `origin` is `https://v.saisi.online/api/git/SilasVale/summrise-forge.git`; the `local`
  remote points to `/home/zhengsaisi/vale-forge`, which no longer exists. The GitHub mirror
  `SilasVale/summrise-forge` (`master`) is at `714394f` (2026-10-06), behind the work
  checkout by those 7 commits.
- Running MCP server: `/home/zhengsaisi/.local/bin/vale-forge` (5,747,528 B, 2026-11-17
  16:38, sha256 `57f9aa136196d9cc72b534334fce1c940e07d9f355b04ea4b15c2cf92bfbc0d1`), config
  `/home/zhengsaisi/.vale-forge.json`. The checkout's own build artifact
  `target/release/summrise-forge` is from 2026-10-26 and there is no `target/release/vale-forge`;
  the running binary's provenance is therefore unverified. Rebuild and compare before
  replacing it.
- Work DSH `~/.dsh/profiles/web/cordis.patch.yml` (lines 31-53) sets up two MCP servers:
  `mcp-summrise` (`serverName: summrise`, aggregate endpoint `http://127.0.0.1:7736/mcp/all`)
  and a direct stdio `mcp-forge` (`serverName: forge`, `command:
  /home/zhengsaisi/.local/bin/vale-forge`, `VALE_FORGE_CONFIG`, `VALE_FORGE_DISABLED_TOOLS:
  board`, `VALE_FORGE_HOT_RELOAD: "1"`). Forge is still launched directly, not as a plugin
  or through the gateway.
- No Kiln installation exists on the work host: no `~/.local/bin/kiln`, no `~/.config/kiln`,
  no `~/kiln*`. On `DESKTOP-84T3LIN` (which runs `summrise-device` 2.0.50 canary),
  `plugins.list` returns `[]`; no Summrise plugin is installed there either.

### The plugin track: Forge was not made a plugin; Kiln was

On 2026-11-30 the question "我们有这种vale-forge仓库是不是能作为插件整合呢" was answered as
technically feasible because Forge is a Rust stdio MCP server and Summrise plugins are stdio
MCP child processes ([PLUGINS.md](../../PLUGINS.md)). The resulting
[Kiln design](2026-11-30-kiln-compile-plugin-design.md) evaluated two shapes:

- **Approach A, native private Forge plugin** — add the Summrise manifest/ping/annotations
  to the private Forge repository. Rejected: it inherits mixed read/write tools, plaintext
  credential configuration, board duplication, and a second release chain.
- **Approach C, device MCP plugin + `ssh.exec` broker + work CLI** — chosen. The
  Summrise-owned Forge replacement is **Kiln**, optional and installed only on trusted
  build-control devices. TAPD and board control are explicit V1 non-goals.

Kiln is implemented in [device/kiln](../../../device/kiln) with the optional manifest and
operator guide in [examples/plugins/kiln](../../../examples/plugins/kiln/README.md), but it is
not installed on the work host or on `DESKTOP-84T3LIN`. Forge and its TAPD surface remain in
the separate `summrise-forge` repository and the direct `mcp-forge` entry; the plugin track
never covered TAPD.

### TAPD MCP gap

Forge exposes nine TAPD actions (`tapd_fields()`, `crates/forge-server/src/main.rs:1350` in the
work tree): `tapd_discover_workspaces`, `tapd_get_bug`, `tapd_get_bug_comments`,
`tapd_search_bugs`, `tapd_search_my_work`, `tapd_update_bug`, `tapd_create_bug`,
`tapd_get_story`, `tapd_search_stories`.

- `tapd_get_bug_comments` reuses the bug detail path with a `/comments` suffix
  (`crates/forge-server/src/main.rs:967-986`, suffix at lines 975-980), so it calls
  `GET /bugs/{id}/comments` and gets 403. The working read endpoint is
  `GET /comments?workspace_id=<ws>&entry_type=bug|bug_remark&entry_id=<long bug ID>&limit=200`
  (use `entry_type=stories` for stories). `entry_type`/`entry_id` are the filter parameters;
  `entity_type`/`entity_id` do not filter and return project-wide comments.
- No action wraps `/files/get_image` or `/attachments/down`; the source has no reference to
  `files/get_image`, `attachments/down`, or `entry_type`, and nothing extracts image or
  attachment links from comment/description HTML. Only the metadata of the bug/story and
  comment text are returned.
- `~/.vale-forge.json` has `tapd_workspace_ids` empty (keys: `default`, `projects`,
  `tapd_api_token`, `tapd_base_url`, `tapd_user_nick`, `tapd_workspace_ids`). A call without
  an explicit `workspace_id` therefore has no default workspace. TAPD also requires the long
  ID (for example `1159443127001125427` for T1125427), not the short ID.

## Working direct-API path (verified 2026-12-16)

Use the TAPD open API at `https://api.tapd.cn` with `Authorization: Bearer <tapd_api_token>`:

1. **Comments.** `GET /comments?workspace_id=<ws>&entry_type=bug|bug_remark&entry_id=<long ID>&limit=200`.
   A token placed in a URL parameter returns 422 `invalid access token`; the bearer header
   works.
2. **Images referenced by comment or description HTML.** An image appears as
   `<img src="/tfl/captures/YYYY-MM/tapd_...png">`. Strip any `?<timestamp>` suffix, then call
   `GET /files/get_image?workspace_id=<ws>&image_path=<path>`; the answer carries a signed
   `download_url` (300 s lifetime) that must be downloaded immediately. Do not fetch
   `www.tapd.cn/tfl/captures/...` directly: it returns a 0-byte body.
3. **Attachments.** A link with `data-is-tapd-attachment="true"` has an href like
   `/59443127/attachments/preview_attachments/<attachment ID>/...`. List with
   `GET /attachments?workspace_id=<ws>&entry_id=<long ID>`, then call
   `GET /attachments/down?workspace_id=<ws>&id=<attachment ID>` and download the returned
   `download_url` immediately. Opening the attachment link directly in the browser only
   redirects to the login page.
4. **Format caveat.** A file named `.png` can contain JPEG bytes; detect the content type or
   save it under the real extension before reading it as an image.

The 2026-12-16 check fetched a comment image and a comment `.xls` attachment (3,170,304 B),
plus the two description images and the pcapng attachments of T1125427 (the first pcapng is
52 MB; the other two are fetchable the same way).

## If work resumes

- **Patch Forge.** Fix `tapd_get_bug_comments` and add media/attachment actions in
  `crates/forge-server/src/main.rs`; rebuild and replace `/home/zhengsaisi/.local/bin/vale-forge`;
  restart the work DSH's MCP client. Reconcile the 7 unpushed commits and the running binary
  first so the rebuild does not move the deployed binary backwards.
- **Make TAPD a Summrise plugin.** Install a TAPD plugin on `DESKTOP-84T3LIN` and expose it
  through `mcp_summrise`. This matches the Kiln direction but is new scope: the Kiln V1
  non-goals exclude TAPD and no TAPD plugin exists today.
- **Keep direct API calls.** Nothing to change; the recipe above is the fallback.

## Evidence

- `10.10.61.83` via `DESKTOP-84T3LIN`, 2026-12-17: `git -C ~/summrise-forge status`,
  `git log`, `git branch -vv`, `git remote -v`; `ls -la ~/.local/bin/vale-forge` and `sha256sum`;
  `~/.vale-forge.json` key/empty-field inspection; `~/.dsh/profiles/web/cordis.patch.yml`
  lines 31-53; absence checks for Kiln.
- `DESKTOP-84T3LIN`: `host_facts` (summrise-device 2.0.50 canary) and `plugins.list` (`[]`).
- `SilasVale/summrise-forge` on GitHub (`master` at `714394f`) compared with the work
  checkout; `crates/forge-server/src/main.rs` lines 960-992 and media/attachment grep.
- TAPD direct-API results are from the 2026-12-16 session and were not re-run on 2026-12-17.
