<h1 align="center">Summrise</h1>

<p align="center">
  <img src="device/console-page/web/src/logo.svg" width="88" height="88" alt="Summrise"><br>
  <strong>The local-first capability hub for AI on a real machine.</strong><br>
  One MCP endpoint with hands that work on install, plugins when one is missing, and a local page that shows every call and lets its owner take the keyboard back.
</p>

<p align="center"><a href="https://github.com/SilasVale/summrise/releases"><img src="https://img.shields.io/github/v/release/SilasVale/summrise?include_prereleases&label=release&color=6f6a60" alt="Release"></a> <a href="https://github.com/SilasVale/summrise/actions/workflows/ci.yml"><img src="https://github.com/SilasVale/summrise/actions/workflows/ci.yml/badge.svg" alt="CI"></a> <a href="docs/QUICKSTART.md"><img src="https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-6f6a60" alt="Windows 10 and 11"></a></p>

<!-- Hero: the landing's labelled design preview, sample data only. The file is content-addressed
     (landing/public/assets/local-page-preview.ded1da9ffa.png); landing/fingerprint.mjs rewrites the
     landing page and its README, not this root README, so update this src by hand if a preview
     replacement renames the file. See landing/README.md. -->
<p align="center"><img src="landing/public/assets/local-page-preview.ded1da9ffa.png" width="860" alt="Design preview of the Summrise local-first page with the hostless group panel, sample data"></p>

An AI client can already talk. Summrise is what lets it **work**: a real Windows machine behind one
MCP endpoint, a record of everything it did there, and a person who can watch the AI's Task live,
approve one call, pause it or take the keyboard back.

- **Hands, not a lookalike.** A terminal, files, Chrome, the screen and runs on the machine the work
  belongs to - not a hosted sandbox.
- **One door, one Task language.** A Task API (`task.begin` -> calls -> `task.end`) with lean AI
  profiles, plugin tools behind the same endpoint, token and record; `txn` never visible to the AI
  or the page.
- **The brake stays yours.** Every call is an auditable row and an action card; a token names the
  tools and destructive consent; a call that needs confirmation waits for your `允许一次` or `拒绝`
  on this machine's local page; you can pause, take over the same window, hand back or end.
- **Watch read-only, act only here.** Observation is a read-only stream; approvals, pause, takeover
  and handover are decided only on the executing machine's local page. Group pages observe remote
  Tasks read-only.
- **It maintains itself.** The launcher verifies, repairs and swaps the app only against a signed
  release document, so a bad network or a bad build is a recoverable state.

<table>
<tr>
<td width="50%" valign="top">

**Operate the real machine**<br>
Terminal (PTY, SSH, serial), files, browser with readable `browser.click` / `browser.type`, screen capture, runs and monitors - on the device, under one authorization check.

</td>
<td width="50%" valign="top">

**Extend without forking**<br>
A plugin is an MCP server installed from a directory; its tools appear as `<namespace>.<tool>` behind the same door.

</td>
</tr>
<tr>
<td width="50%" valign="top">

**Watch, approve, reverse**<br>
The Option D Chinese AI-operations workbench: topbar Task/status/pause, an AI-ops sidebar with plan, action cards and `等待确认` approval cards, and stage windows (Browser, Terminal, Files, Runs, Screen). Take over in the same window; the AI cannot reclaim.

</td>
<td width="50%" valign="top">

**Reach it anywhere**<br>
The device dials only the machines in its own group over the operator's private network; no public listener. The page is this machine's own at `127.0.0.1`, and its six machine tabs keep working when peers are unreachable or the group is out of sync.

</td>
</tr>
</table>

## Quickstart

```bat
:: 1. install (Windows 10/11; the current installer is on the releases page)
SummriseSetup-<version>-<channel>.exe /S /D=C:\SummriseInstall
:: 2. open Summrise on this machine's local page: use it alone, or create/join a group
::    (no browser console and no public console origin; a join uses an invite link from an admin)
:: 3. connect a client and begin a Task
::    MCP access on the page (avatar menu; Fleet -> Access when joined): this machine's
::    http://127.0.0.1:<port>/mcp with its install token; task.begin -> calls -> task.end.
::    A group's /mcp/all takes a fleet token and an explicit machine list.
```

**Where it stands (2026-12-19, after the operator-directed 2.2.1 canary).** The **final UI/MCP
direction** - Task API, lean AI profiles, approvals on the target local page, read-only
observation, pause/takeover/handover, events and connections first-class (no polling or
heartbeat), the Option D Chinese AI-operations page and Access - is shipped in the `v2.2.1`
canary: release commit `339c84de` with tag `v2.2.1`, release `489217009`. The hostless group base
merged at `5ef77ce9` is included, but the hostless migration/cutover (R-2/S5) was **not**
executed and vm2 stays in legacy host mode until the operator's hostless flag day. `v2.2.0`
remains in history with its mirror/assets for rollback. The final UI/MCP contract home is
[`docs/design/2026-12-18-mcp-api.md`](docs/design/2026-12-18-mcp-api.md). Acceptance in
[`docs/design/2026-12-19-final-ui-mcp-acceptance.md`](docs/design/2026-12-19-final-ui-mcp-acceptance.md)
remains **PARTIAL / NOT RELEASABLE**; local rows are `PASS`/`PARTIAL`, `R-1`..`R-6` are NOT RUN,
and the canary did not re-verify any row. See [Release](docs/RELEASE.md) and
[Quick start](docs/QUICKSTART.md).

## Docs

- **[Quick start](docs/QUICKSTART.md)** - install, use alone or join a group, first call, first plugin.
- **[Product](docs/PRODUCT.md)** - what it is, the Task/Call model, the AI-operations page and the design rules.
- **[Final MCP/UI design](docs/design/2026-12-18-mcp-api.md)** - Task API, events/connections, lean tools, approvals, observation, pause/takeover/handover, page direction.
- **[Final acceptance checklist (closeout; PARTIAL / NOT RELEASABLE)](docs/design/2026-12-19-final-ui-mcp-acceptance.md)** - 36 rows: local `PASS`/`PARTIAL`, `[R]` rows `NOT RUN`; the 2.2.1 canary did not re-verify any row.
- **[Architecture](docs/ARCHITECTURE.md)** - the runtime's parts, the local page and the repository layout.
- **[Operations](docs/OPERATIONS.md)** - build, test, install, update, onboard, release.
- **[Release](docs/RELEASE.md)** - 2.2.1 canary record (plus 2.2.0 history), hostless cutover not executed, acceptance boundary.
- **[All documentation](docs/README.md)** - every living document, and the records kept as written.
- **Public site:** <https://summrise.saisi.online>

## License

See [LICENSE](LICENSE).
