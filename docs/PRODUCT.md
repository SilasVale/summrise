# The product

> **This file is the canonical statement of what Summrise is.** The landing page, the README and the
> design records point here instead of restating it, because a product story told in four places is
> four stories that drift. The plan that makes this statement true is
> `docs/design/capability-hub-2026-11-02.md`.

## One sentence

> **Summrise is the capability hub for AI on a real machine: one MCP door with hands that work on
> install, plugins when one is missing, and a console that shows every call and lets its owner take
> the keyboard back.**

The second half is the product. Every tool in this space can give an agent a shell; what almost none
do is make handing a real machine over **something a person can watch and reverse**. A hub that
cannot be watched is a remote shell with branding; a console that cannot extend the hub is a
monitoring page. Summrise is the two halves in one runtime.

## Who it is for

One operator, a small number of real Windows machines, and AI clients that need to do work rather than
describe it. The machine may be on a bad network and behind a NAT. The operator may be nowhere near it.
The free path must stay free.

**Not for:** multi-tenant teams that need policy and compliance evidence, people who want a hosted
sandbox, or people who want an agent orchestrator with tasks, plans and teams. Those are different
products.

## The model

```
Capability ── declares ──▶ Tool ── called by ──▶ Call ── recorded as ──▶ Record
     built-in (Rust) or plugin (MCP server)      on a Device, reached through Reachability
```

The original four nouns are kept (Device, Session, Record, Reachability); **Capability** is the
object the hub organizes.

| noun | what it is | the failure when it is wrong |
|---|---|---|
| **Capability** | a named group of tools with one job: e.g. `terminal`, `files`, `screen`, `browser`, `runs`, `host`, or a plugin's namespace | a catalogue nobody can explain, or a plugin that is a second product |
| **Device** | a real Windows machine: `summrise-launch` supervises `summrise-device` | an update that cannot be recalled, or a machine that cannot repair itself |
| **Session** | the live object a stateful tool returns: a terminal, an SSH or serial link, a browser page, a run | "it said it ran it" with no evidence |
| **Record** | the audit row every call leaves, and the token scope that allowed it | an action nobody can attribute, or a permission nobody can revoke |
| **Reachability** | how the operator gets to the device: the console from anywhere, the device's own local page on the machine | a device unreachable exactly when it is wanted |

A **grant** is an internal wire format between the console and the device, not a noun the operator
manages. The consent the operator gives is the **token**: which tools, which device, destructive or
not. There is no approval queue in the console and no ninety-second hold; the decision happens when
the token is minted, and the record shows every call it made.

## The pillars

Five promises, in the order an operator feels them. Each names the code that keeps it.

1. **Hands — the agent operates the real machine.** Terminal, SSH, serial, Chrome on the device's own
   network and profile, files under a declared root. Not a lookalike. *(device/device capabilities;
   the tool catalogue the device serves.)*
2. **One door — the hub is extendable without a fork.** One MCP door (a per-device path and a fleet
   path); the built-ins come first; a missing capability is a plugin away, and its tools appear
   behind the same door, under the same token, in the same record. *(the MCP surface; the plugin
   host; `plugins.*`.)*
3. **Record and brake — handing it over stays reversible.** Every call is an audit row; a token names
   its tools and whether destructive calls are allowed, and is revoked in one action. The operator
   opens the same machine's terminal or screen and takes the keyboard back; the workspace is the
   brake, not a queue that asks permission after the fact. *(the audit record, `audit.db`; token
   scope; the Device destination.)*
4. **Operations — the machine maintains itself.** The launcher owns the app binary: verifies at boot,
   repairs what is missing, swaps only against a signed release document. A bad network is a design
   input. *(summrise-launch; release signatures; the repair path.)*
5. **Distance — the operator can be anywhere.** The device dials out; nothing listens inbound by
   default. One console sees the fleet. The device's local page at `127.0.0.1` still works when the
   console does not, and it is the only surface that can say why the console cannot. *(the console
   channel; the local React page.)*

## The five surfaces

The console is one hub per machine, not a control panel of features:

**Overview · Machines · Activity · Access · Device**

- **Overview** (the `#home` address) is the hub at a glance: the fleet's numbers and the selected
  machine's live pulse, today's failures when there are any, recent activity, and the doors to
  Access and Add a machine. Before a machine is chosen it is the fleet.
- **Machines** is the fleet list, machine selection and **Add a machine**.
- **Activity** is the record: every call, its sentence, its token, its device and its result, with the
  evidence behind the row.
- **Access** is the workspace's reachability and credential management: which tokens exist, what
  each may reach, and how to rotate or revoke one.
- **Device** is the operator's hands, and the machine's own answer: Terminal · Screen · Files · Runs ·
  **Tools** · Machine. **Tools** is every tool the device advertises — built-in and plugin, grouped by
  capability — with the plugin list as a section of the same answer.

Overview and Memory are not Device tabs: Overview is Home's question (and the Machine tab's live
facts), Memory is a capability Tools owns as its `#tools-memory` section. Their old addresses
(`#device/overview`, `#device/memory`) still resolve to the destination that answers them.

**Connect is a sheet, not a surface**: a verb with a focused job (endpoint, client config, one mint).
The fifth destination is **Device**, and the **Machine** tab inside it is the selected machine's own
page, not a second destination. The fleet is Home's zero state; the account menu holds the identity,
the console version, Connect a client, Tokens, Copy console URL, Documentation and Sign out (Settings
and About do not earn a destination). A capability the AI reaches through MCP does not earn a
permanent rail seat, and a sixth destination needs a deletion in the same change.

## What the product is not

- **Not a cloud IDE or sandbox.** The work happens on the machine the work belongs to.
- **Not remote desktop.** A person does not watch a person; an agent works and a person can intervene.
- **Not multi-tenant SaaS.** One operator, a handful of machines, each enrolled deliberately.
- **Not a per-device public hostname.** A tunnel per device is the shape this replaces.
- **Not a plugin marketplace.** v1 installs an MCP server from a directory the operator trusts. There
  is no registry, signature or sandbox, and installing is trusting; the product says so plainly.
- **Not an orchestrator.** Tasks, plans, teams and conversation threads belong to the agent client.
- **No runtime Node in the console; one desktop shell.** One launcher, one app, one console, one
  desktop shell. The operator page is React 19 built at build time into one HTML file and embedded
  in the signed runtime artifacts: the device runtime serves it at the local entry and, while the
  console role remains in the P2 interim set (C5e removes it), the console serves the same page at
  the hub entry. There is no npm install or Node runtime on the machine. The one desktop shell is
  Electron (`SummriseDesktop.exe`, built from `device/desktop-electron`, with its pinned
  Electron/Chromium):
  a tray and main window over the hub page with the local entry at `/` when the hub is unreachable,
  plus the helper (`summrise-helper.exe`) it owns as its native child. No WebView2 runtime is
  required, and no Rust desktop shell, window-only fallback or legacy Electron panes and preload
  bridges ship. The 9444 control-door policy stays Rust (`device/summrise-shell-policy`), loaded as
  wasm by the Electron host, which is a client of the loopback route the old host used to bind, not
  its listener.

## The design rules

The operator asked for the Apple register. These are the rules that register reduces to here — each one
is a constraint on a change, not a mood.

1. **The product is the subject.** A screen shows the machine, the capability or the call before it
   explains anything about itself. Chrome recedes.
2. **One primary action, one accent.** The accent marks the action you want taken. If two things
   carry the accent, one of them is wrong. Destructive actions are never the accent fill.
3. **One type scale, one spacing rhythm.** The `--fs-*` scale, 14px body; space comes from a named
   scale, so two screens built at different times still line up.
4. **Progressive disclosure.** Fleet → hub → capability → tool → call. A first visit shows the
   machines; the catalogue appears once a machine is chosen; a tool's form appears when asked for.
   Disclosure starts from an answer, not a menu: at 1280×800 the first screen already holds the
   current state and the one next action, in at most four blocks, without scrolling.
5. **States are visible without hovering.** Focus, hover, current, disabled, empty, loading, waiting,
   offline, failed. Every state has words and a next action; an empty state teaches the first step.
6. **Motion explains change, and nothing else.** 120–180 ms; with `prefers-reduced-motion`, the
   product is still complete.
7. **Copy is the interface.** Verb-first buttons, sentence case, no jargon before it is defined, no
   policy language. An error names the next action.
8. **The keyboard is a first-class surface.** Every action reachable by Tab, a visible focus ring,
   Escape closes a sheet, the first Tab stop is Skip to content.
9. **Trust is stated, not implied.** "Installing a plugin runs its code with this machine's
   privileges" appears where the install happens.
10. **Deletion is part of the design.** Every addition names what it replaces. The default answer to
    "and also" is no.
11. **Measured, not argued.** Contrast and type are a Rust test; landing is
    `scripts/layout-gate.mjs`; the console page is captured at 360/390/800/1280 in two passes
    (the page has one light palette) by `device/console-page/web/scripts/screenshot.mjs`; and the
    destinations are pinned by
    `device/console-page/web/src/layoutContract.test.ts`. A change that moves a page nobody
    meant to touch is a finding.
12. **One destination, one question.** A destination answers exactly one question its operator
    arrived with, and its name is that question: Overview asks what the hub is doing, Machines
    which machine to work on, Activity what happened, Access who may connect, Device what to do
    on the selected machine. If a sentence cannot state a destination's task, it is a section of
    another destination, not a destination. A destination that needs two sentences is two
    destinations, the count does not grow without a deletion (rule 10), and the number of tabs is
    a consequence of this rule, not a target. The Device workspace holds six tabs: Terminal,
    Screen, Files, Runs, Tools and Machine (Overview and Memory retired). The list, the questions
    and the tab count are pinned in
    `docs/superpowers/specs/layout-contract.json` and checked by
    `device/console-page/web/src/layoutContract.test.ts`.
13. **A common task is three steps.** From the destination where a common task starts to the
    result the operator wanted, the count is at most three actions: one to open, one to choose,
    one to confirm. Typing is not a step but submitting is, a sheet is the step that opened it,
    and a jump to another destination is a step.
14. **One intention, one path.** A task has exactly one way in, and the path is one of three
    shapes: finish in place, expand in place (sheet, drawer, inline), or jump to a destination
    that offers a one-click return. A second path to the same task is deleted, not documented; a
    legacy address may resolve to the canonical one, but it is never a second control on screen.
    `device/console-page/web/src/surfaceLinkWasm.test.ts` holds the canonical address round-trip.

## How we know it works

Numbers read from the world, not from the repository:

- minutes and steps from a clean machine to a first successful MCP call;
- share of sessions that end with a recorded call rather than an unattributed action;
- plugin installs that reach a healthy `tools/list`, and the time to get there;
- calls that needed the operator to take over, and whether the takeover worked;
- install and upgrade success on a real machine, and incidents within 24 h of an upgrade;
- how many devices run the current release, and how many can say what they run;
- audit completeness: calls that left a row, and calls that did not.

The free path stays free, and no process listens on a non-loopback socket on a development box.

## Where the words live

- **This file** — the product, its model, its pillars, its surfaces and its rules.
- `docs/design/capability-hub-2026-11-02.md` — the plan of record: the IA, the screen specs, the
  plugin contract and the acceptance lines.
- `docs/superpowers/plans/2026-11-02-capability-hub-v1.md` — the task map that implements it.
- `landing/` — the public page; English in `landing/public/index.html`, Chinese in the hashed
  `assets/lang-zh.js` under `landing/public/assets/`, both checked by `landing/check.mjs`.
- `README.md`, `docs/QUICKSTART.md`, `docs/CONNECT-MCP.md`, `docs/PLUGINS.md` — how to install,
  connect and write a plugin.
- `device/console-page/web/` — the React page; `device/console/` — the Rust console that embeds it.

When the story changes, it changes here first; everything else points at it.
