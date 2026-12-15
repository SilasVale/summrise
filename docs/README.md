# Documentation

Every living document, one line each. Records are listed separately at the end: they are kept as
written and are not updated.

## Start here

| Document | What it answers |
|---|---|
| [../README.md](../README.md) | What Summrise is, in one page. |
| [PRODUCT.md](PRODUCT.md) | The canonical product statement: the model, the pillars, the surfaces, the design rules. |
| [QUICKSTART.md](QUICKSTART.md) | From an installed device to a first MCP call and a first plugin. |
| [CONNECT-MCP.md](CONNECT-MCP.md) | Connecting an AI client: the endpoint, tokens, grants and the protocol lifecycle. |
| [PLUGINS.md](PLUGINS.md) | Writing, installing and debugging a plugin; the manifest, protocol and errors. |

## Operate and release

| Document | What it answers |
|---|---|
| [OPERATIONS.md](OPERATIONS.md) | Build, test, install, update, onboard and cut a release. |
| [RELEASE.md](RELEASE.md) | How a release is published, deployed and verified against the world; the release ledger. |
| [release-notes-p1-electron-canary.md](release-notes-p1-electron-canary.md) | Draft release notes for the next internal canary (the P1 Electron desktop surface). |
| [console-deploy.md](console-deploy.md) | Deploying the console and rolling it back. |
| [operations/device-browser.md](operations/device-browser.md) | The device browser: pack, discovery and diagnostics. |
| [operations/gate-memory.md](operations/gate-memory.md) | Gate memory and process hygiene on the build host. |
| [mcp-endpoint.md](mcp-endpoint.md) | The public MCP door at `mcp.saisi.online`. |
| [ux-quality-bar.md](ux-quality-bar.md) | The UX standard every UI lane and gate is held to. |

## Engineering

| Document | What it answers |
|---|---|
| [ARCHITECTURE.md](ARCHITECTURE.md) | The hub's parts, the console destinations, the repository layout and the console URLs. |
| [../device/README.md](../device/README.md) | The device runtime: workspace members, supervision, enrolment, updates and keys. |
| [../device/console-logic/README.md](../device/console-logic/README.md) | The console page's decisions, in Rust. |
| [../device/activity-contract/README.md](../device/activity-contract/README.md) | Activity Contract V1: schemas, fixtures and compatibility. |
| [../landing/README.md](../landing/README.md) | The public landing page: assets, checks, capture, deploy. |
| [../examples/plugins/hello/README.md](../examples/plugins/hello/README.md) | The reference plugin. |
| [../examples/plugins/kiln/README.md](../examples/plugins/kiln/README.md) | The optional Kiln plugin example. |

## Records (kept as written)

These are the historical record. They are not rewritten when the product moves on; the living
state is in the documents above, and the current release is the top of [RELEASE.md](RELEASE.md).

- [design/](design/) - the design record: capability hub, console reviews, architecture, parity,
  backlog and the program ledger.
- [superpowers/specs/](superpowers/specs/) and [superpowers/plans/](superpowers/plans/) - the specs
  and the daily plans of the autonomous loop.
- `release-notes-*.md` in this directory - the bilingual notes for each release, named by date and
  version.
- [docs-addendum-2.0.40-deploy-pass.md](docs-addendum-2.0.40-deploy-pass.md) - the 2.0.40 deployment
  recovery.
- [../console-runs-t9-report.md](../console-runs-t9-report.md) - the console runs T9 report.
