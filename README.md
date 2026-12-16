<h1 align="center">Summrise</h1>

<p align="center">
  <img src="device/console-page/web/src/logo.svg" width="88" height="88" alt="Summrise"><br>
  <strong>The capability hub for AI on a real machine.</strong><br>
  One MCP endpoint with hands that work on install, plugins when one is missing, and a console that shows every call and lets its owner take the keyboard back.
</p>

<p align="center"><a href="https://github.com/SilasVale/summrise/releases"><img src="https://img.shields.io/github/v/release/SilasVale/summrise?include_prereleases&label=release&color=6f6a60" alt="Release"></a> <a href="https://github.com/SilasVale/summrise/actions/workflows/ci.yml"><img src="https://github.com/SilasVale/summrise/actions/workflows/ci.yml/badge.svg" alt="CI"></a> <a href="docs/QUICKSTART.md"><img src="https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-6f6a60" alt="Windows 10 and 11"></a></p>

<p align="center"><img src="landing/public/assets/console-home.47f21fcaba.png" width="860" alt="The Summrise console, with example data"></p>

An AI client can already talk. Summrise is what lets it **work**: a real Windows machine behind one
MCP endpoint, a record of everything it did there, and a person who can watch and reverse it.

- **Hands, not a lookalike.** A terminal, files, Chrome, the screen and runs on the machine the work
  belongs to - not a hosted sandbox.
- **One door.** Built-in and plugin tools behind the same endpoint, the same token and the same
  record; a missing capability is a plugin away.
- **The brake stays yours.** Every call is an auditable row, a token names the tools and whether
  destructive calls are allowed, and the console is where you take the keyboard back.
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
The console shows the fleet, every call and its evidence, and opens the same machine's terminal or screen when a person needs to take over.

</td>
<td width="50%" valign="top">

**Reach it anywhere**<br>
The device dials out - nothing listens inbound by default - and the device's local page at `127.0.0.1` still works when the hub entry does not.

</td>
</tr>
</table>

## Quickstart

```bat
:: 1. install (Windows 10/11; the current installer is on the releases page)
SummriseSetup-<version>-<channel>.exe /S /D=C:\SummriseInstall
:: 2. open the hub page and enrol this machine
::    https://console.saisi.online  ->  Machines -> Add a machine
:: 3. connect a client and make the first call
::    Access -> Endpoint, then paste the endpoint and token into your MCP client
```

## Docs

- **[Quick start](docs/QUICKSTART.md)** - install, enrol, first call, first plugin.
- **[Product](docs/PRODUCT.md)** - what it is, the model, the pillars and the design rules.
- **[Architecture](docs/ARCHITECTURE.md)** - the hub's parts, the page and the repository layout.
- **[Operations](docs/OPERATIONS.md)** - build, test, install, update, onboard, release.
- **[Release](docs/RELEASE.md)** - how a release is published, deployed and proved.
- **[All documentation](docs/README.md)** - every living document, and the records kept as written.
- **Console:** <https://console.saisi.online> · **Public site:** <https://summrise.saisi.online>

## License

See [LICENSE](LICENSE).
