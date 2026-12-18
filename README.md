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
MCP endpoint, a record of everything it did there, and a person who can watch and reverse it.

- **Hands, not a lookalike.** A terminal, files, Chrome, the screen and runs on the machine the work
  belongs to - not a hosted sandbox.
- **One door.** Built-in and plugin tools behind the same endpoint, the same token and the same
  record; a missing capability is a plugin away.
- **The brake stays yours.** Every call is an auditable row, a token names the tools and whether
  destructive calls are allowed, and the page is where you take the keyboard back.
- **It maintains itself.** The launcher verifies, repairs and swaps the app only against a signed
  release document, so a bad network or a bad build is a recoverable state.

<table>
<tr>
<td width="50%" valign="top">

**Operate the real machine**<br>
Terminal (PTY, SSH, serial), files, browser, screen capture, runs and monitors - on the device, under one authorization check.

</td>
<td width="50%" valign="top">

**Extend without forking**<br>
A plugin is an MCP server installed from a directory; its tools appear as `<namespace>.<tool>` behind the same door.

</td>
</tr>
<tr>
<td width="50%" valign="top">

**Watch and reverse**<br>
The page shows this machine, and the fleet when you join a group: every call and its evidence, and the same machine's terminal or screen when a person needs to take over.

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
::    (no browser console and no public console origin; a join uses an invite link from an
::    admin)
:: 3. connect a client and make the first call
::    MCP access on the page (avatar menu; Fleet -> Access when joined): this machine's
::    http://127.0.0.1:<port>/mcp with its install token, or the group's /mcp/all with
::    a fleet token and the target device (the token's explicit machine list)
```

The approved direction is a **hostless group**: no fixed host, admins approve changes together,
every call goes directly from caller to target, and creating a group requires an offline-generated
recovery-anchor public key. The 2.2.0 canary still runs the earlier host-based group until the
operator-run migration and cutover; its remote MCP through the `vm2` hub is currently unreliable
(2026-12-18 incident), and the hostless candidate is not deployed yet. The cutover removes the hub
relay and the temporary canary transport workarounds and replaces them with direct calls. See
[Release](docs/RELEASE.md) and [Quick start](docs/QUICKSTART.md) for what is current.

## Docs

- **[Quick start](docs/QUICKSTART.md)** - install, use alone or join a group, first call, first plugin.
- **[Product](docs/PRODUCT.md)** - what it is, the model, the pillars and the design rules.
- **[Architecture](docs/ARCHITECTURE.md)** - the runtime's parts, the local page and the repository layout.
- **[Operations](docs/OPERATIONS.md)** - build, test, install, update, onboard, release.
- **[Release](docs/RELEASE.md)** - how a release is published, deployed and proved.
- **[All documentation](docs/README.md)** - every living document, and the records kept as written.
- **Public site:** <https://summrise.saisi.online>

## License

See [LICENSE](LICENSE).
