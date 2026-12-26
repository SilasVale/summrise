# The landing page

The public face of the product: `public/` is the whole site, deployed as static assets on
Cloudflare Workers at **https://summrise.saisi.online**.

> **State at the 2026-12-26 v2.2.14 landing update.** The landing copy, Chinese dictionary and
> hero preview describe the **hostless** product with the **read-only desktop workbench** and the
> automation default: an English-first page with a 中/EN switch, a local page whose AI 工作台 is a
> read-only workbench (a 320px operations sidebar, a main Run/Browser/Terminal window, a live strip
> of up to three other running tasks, an execution film of the task's runs, a task Dock, an idle
> local Dock and honest failure, disconnect and idle states), routine MCP tool calls that execute
> without per-call approval, and a live record on the local page. The workbench renders no pause,
> approve/reject, takeover/handback, end, cancel or retry control and no screen/mouse/keyboard
> automation; the backend Task API and policy remain for compatibility and rollback. The rail has
> four destinations — AI 工作台, 本机, 群组 (only while joined) and 接入与策略. The hero is a capture
> from the 2.2.14 real-browser gate (`local-page-preview.24694d5c4a.png`, 1600×896: the multi-task
> read-only workbench, four rail destinations, fixture task “修复 checkout 布局”, test machine label
> `DESKTOP-84T3LIN`; fixture data, not live data). Release truth lives in `../docs/RELEASE.md`; the
> social card is still the earlier 2026-12-18 hostless render (see the residual note under Images).

## Why this is not Rust

The repository's rule is "prefer Rust": the local page's pure decisions are Rust/wasm because the
page is rendered from the product's own state. This page is the opposite: it has no state, no
session and no authentication, and its whole job is to be a document a CDN can serve without a
process. A Rust server here would add a runtime, a deploy and a failure mode to buy nothing. What
the rule buys — a check that runs where the other end runs — is `check.mjs`, wired into
`ci.yml`'s `landing` job and the `landing-deploy` workflow.

## What is here

The names below are the current tree (2026-12-26). `fingerprint.mjs` rewrites the hashed infix of
every asset and every reference in the page, `og.html`, this README, `check.mjs` and
`render-og.sh`. Never hand-edit a hashed name; run the fingerprint flow.

```
public/
  index.html          the page: English in the markup, so it renders without JavaScript
  assets/site.c824bea66e.css     the stylesheet; light and dark tokens match device/ui
  assets/site.610df8d232.js      language switch, newest-release lookup, per-file size/version, sticky nav
  assets/lang-zh.771d4b2f8b.js   the Chinese strings, one dictionary
  assets/favicon.f14f542bed.svg  the light N3b brand mark, 48-square SVG; content hash matches the name
  assets/local-page-preview.24694d5c4a.png  real-browser-gate design preview of the 2.2.14 read-only workbench (hero; 1600×896)
  assets/activity-redacted.b8776750c3.png   real AI-activity crop, redacted; pre-local-first panel render
  assets/og.835d0117e5.png       1200x630 social card, rendered from og.html
  assets/manifest.json  content-addressed name map (written by fingerprint.mjs)
  _headers            cache policy: the page revalidates, assets are immutable
og.html               the social card: page tokens, hero copy, light N3b mark, miniature hostless local page
render-og.sh          re-renders the social card from og.html, then runs fingerprint.mjs
check.mjs             the gate: translations, anchors, assets, light brand marks, contrast, social card
check.test.mjs        the gate's negative tests (unmodified page, placeholders, retired console link, dark brand tile)
fingerprint.mjs       content-addresses the assets and rewrites every reference
wrangler.jsonc        the Worker: static assets only, plus the custom domain
```

`local-page-preview.24694d5c4a.png` is a **labelled design-preview capture** of the 2.2.14
read-only desktop workbench (the multi-task gate capture `workbench-multi-1600x896.png` from
`device/console-page/web/scripts/gate-local.mjs`, run on 2026-12-26), not live data: it shows a
fixture task “修复 checkout 布局” in the 320px operations sidebar's plan, a main Run window with
live output, a live strip of three other running tasks, the task Dock and window overview, and the
four rail destinations — AI 工作台, 本机, 群组 and 接入与策略. The topbar shows the test machine
label `DESKTOP-84T3LIN`; no customer data, tokens or IPs are visible. The workbench is read-only:
there are no pause, approve/reject, takeover/handback, end or cancel controls, no draggable
windows, and no Mission Control. This replaces the earlier MCP-automation capture of the 2.2.3
AI-operations desktop (which showed draggable Browser/Terminal windows, a Pause / Take over
sidebar and the old icon rail). Evidence:
`/home/zss/lf-evidence/2.2.14-implementation/gate/` (`workbench-multi-1600x896.png`,
`gate-report.json`, `gate-local.log`).
`activity-redacted.b8776750c3.png` is a real redacted crop from the pre-local-first
server-rendered panel; it is retained until the new local page gets a captured activity crop, and
the page labels it as a local panel render with a fixture session.

## Preview it

```bash
python3 -m http.server 8080 --directory landing/public --bind 127.0.0.1
# http://127.0.0.1:8080/           English (the default)
# http://127.0.0.1:8080/?lang=zh   Chinese
```

Loopback only, deliberately: no process in this repository listens on a non-loopback socket.

## Check it

Run from the repository root:

```bash
node landing/check.mjs
node --test landing/check.test.mjs
CHROME=/path/to/chrome node scripts/layout-gate.mjs landing/public 390 768 1280
node scripts/check-brand-assets.mjs
node scripts/check-hostless-copy.mjs
node --test scripts/check-hostless-copy.test.mjs
node landing/fingerprint.mjs          # twice; the second run must say 0 renamed
```

`layout-gate.mjs` needs Chrome/Chromium: CI installs Chromium, and a local run without a system
browser sets `CHROME` (the Playwright Chromium under `~/.cache/ms-playwright` works).

`check.mjs` (CI `landing` job, `landing-deploy`, and `scripts/pre-push-gates.sh`) fails on: a
string that exists in only one language (either direction), a duplicate id, an anchor that points
at nothing, a referenced file that is missing, a missing title or description, the wrong brand
mark (the header and footer must carry the light N3b tile, the SVG favicon must be the light
48-square mark, and a dark tile is rejected), placeholder text, a missing download row / hero
preview image / lazy activity image / no-JS pending state, a text colour under WCAG AA 4.5:1 on
the surface it is actually drawn on (in **both** light and dark tokens; the current count is 26
text pairs and 4 non-text pairs), a social card that is not 1200x630 with `og:image` and
`twitter:image` pointing at the current card, or any `console.saisi.online` reference. On the
current tree it reports: 127 strings in two languages, 34 ids, 26 contrast pairs >= 4.5:1 in light
and dark, 4 non-text pairs >= 3:1.

`check.test.mjs` is the gate's own negative suite: the unmodified page passes, placeholder words
are rejected in any letter case, a retired console link is rejected and a dark brand tile is
rejected (4 tests). CI's `landing` job runs it. `layout-gate.mjs` is the CI landing job's
phone/tablet/desktop check (390/768/1280): a page that scrolls sideways fails (3 cells, 0 failures
on the current tree). `fingerprint.mjs` is idempotent: two runs must print the same line and the
second must say `0 renamed` (the local pre-push guard checks both); on the current tree both runs
say `7 assets, 0 renamed`.

`scripts/check-hostless-copy.mjs` is the copy ban-list gate: it scans this page, the Chinese
dictionary, `og.html` and the current product/client/architecture docs for retired host-shaped
wording (`host_peer_id`, group-host authority, host/group address, `host_unreachable`/`host-down`,
“all group machines”, “MCP (all machines)”, `group_host_required`, `/mcp/:device`, host-minted /
host aggregate / host router, device-token wording and the old landing labels). It allowlists the
historical records/designs and keeps `host.facts`, Electron-host and hosted-console wording legal.
The page's rendered strings are asserted by the page's jsdom suite; the copy gate can also scan the
page source with `--include-page`. Run it on every copy change; wire it into CI with the page
lanes (it is not yet a `ci.yml` step — see `../scripts/check.sh`).

The contrast list is not decoration. Before it existed, `--faint` measured **3.31:1** on the paper
— the meta line, the kickers and the captions, all of them small text. The measurement is what
moved it to `#6f6a60` (4.90:1), and re-introducing `#8a867d` fails the gate with that number in
the message.

## Change the copy

English is the default and lives in `index.html`; Chinese lives in
`assets/lang-zh.771d4b2f8b.js`. A translatable element carries `data-i18n="key"`, and the gate
refuses a key on only one side:

1. add `data-i18n="section.thing"` to the element in `index.html`, with its English text as content;
2. add `"section.thing": "……"` to `assets/lang-zh.771d4b2f8b.js`.

HTML is allowed in both: the switch swaps `innerHTML`, so `<br>`, `<em>` and the brand's inline
`<svg>` survive translation. The document title and meta description are the two strings the
switch cannot reach through the markup; they live in `assets/lang-zh.771d4b2f8b.js` as
`meta.title` and `meta.description` and `assets/site.610df8d232.js` applies them.

The page's story is the approved **hostless** product (2026-12-18 architecture) and the 2.2.14
read-only desktop workbench: one local page on `127.0.0.1` with a labelled rail — AI 工作台, 本机,
群组 (only while joined), 接入与策略 — where 本机, 群组 and 接入与策略 are inline pages; a private
group of your own machines — no fixed host — where admins approve changes together; one MCP door
(`/mcp` this machine, `/mcp/all` the machines a fleet token names, directly); a read-only AI
workbench that shows the tasks an AI client runs (320px operations sidebar, main
Run/Browser/Terminal window, live strip of up to three other running tasks, execution film, task
Dock, honest failure/disconnect/idle states); automatic execution by default; and a record of every
call. Local tools (Terminal, Files, Runs and read-only Screen) stay operator-driven. The workbench
renders no pause, approve/reject, takeover/handback, end, cancel or retry control and no
screen/mouse/keyboard automation (no CUA); the backend Task API and policy remain for API
compatibility and rollback. It does not advertise features gated behind `SUMMRISE_OPS_STREAM` (off
by default), and it carries no console operator view or `console.saisi.online` link — `check.mjs`
refuses the retired origin and `scripts/check-hostless-copy.mjs` keeps the retired host-shaped
wording out.

**Deploy timing.** The copy describes the approved hostless product; the operator-directed 2.2.1
canary (release commit `339c84de`, tag `v2.2.1`, release `489217009`) ships the hostless group base
in the tree, with the hostless cutover (R-2/S5) not executed (vm2 runs 2.2.1 in legacy host mode)
and acceptance PARTIAL / NOT RELEASABLE (`R-1`..`R-6` NOT RUN). The 2.2.0 canary (`b4bf79e1`,
release `487308970`) remains history; 2.1.0 is held and obsolete. The 2.2.0 canary was the
host-backed group and its v1 boundaries are narrower than this copy: `vm2` ran the host role,
existing devices joined, Create a group is deferred on a plain install, fresh-device enrolment is
deferred, the host-role `/mcp/all` listener is deferred (the local `/mcp/all` gateway stays), and
console teardown follows the canary. Those 2.2.0 facts remain history; the hostless cutover
(R-2/S5) has not happened and the operator-run migration remains separate. The cutover removes
the hub relay and the temporary canary transport workarounds. Deploy the page only with a release
that backs the copy; the deploy is held for the Lead/operator. See
[`docs/design/2026-12-18-hostless-group-architecture.md`](../docs/design/2026-12-18-hostless-group-architecture.md)
and [`docs/design/2026-12-17-local-first-status.md`](../docs/design/2026-12-17-local-first-status.md).

## Nothing is a hardcoded number that can be fetched

The download block asks `api.github.com` for the newest **non-draft** release and fills the version,
the exact asset names, their sizes and their links from it. The fetch is bounded (8 s). If the API
is unreachable, every link still points at the releases page and the status says so — a page that
prints a version somebody typed would lie after the next release.

At the 2026-12-17 audit the newest non-draft release was **v2.0.50**, whose setup asset was
`SummriseSetup-2.0.50-canary.exe` (109,185,187 B ≈ 104.1 MiB). That is a snapshot, not a current
claim: newer releases may have shipped since, and the page never hardcodes either number.

## Fingerprint and cache

```bash
node landing/fingerprint.mjs
```

Run it **after any CSS/JS/image/favicon/OG edit** and commit the rewritten references together
with the new asset names. `_headers` gives `/assets/*` a year of immutable caching and keeps
`/index.html` on `must-revalidate`; without the hash, an immutable cache would pin an old
stylesheet forever. Re-running with unchanged bytes is a no-op.

`fingerprint.mjs` rewrites every reference in `public/index.html`, `og.html`, `check.mjs`,
`render-og.sh` and this README. It does **not** rewrite the repository-root `README.md`, whose
hero image points at `landing/public/assets/local-page-preview.24694d5c4a.png`; if a preview
replacement or asset pass renames that file, update the root README by hand. The preview file's
current hash (`24694d5c4a`) matches this tree; the 2026-12-26 landing pass updates the root README
to the same asset.

## Render the social card

```bash
./landing/render-og.sh          # needs Chrome/Chromium; writes the current OG asset, then fingerprints
CHROME=/path/to/chrome ./landing/render-og.sh
```

`og.html` is the 1200x630 card: the page's light tokens and hero copy, the light N3b mark, and a
miniature of the earlier hostless local-first page (six Machine tabs, Fleet group “home” when
joined, the In sync group card with Admins 2 of 5 and 2 reachable, the record row and `/mcp` +
`/mcp/all` reaching the machines a fleet token names). It is a hand-built miniature, not a
screenshot, and has not yet been redrawn for the 2.2.14 four-destination rail (see the residual
note under Images).
`render-og.sh` writes the PNG the manifest currently names and then runs `fingerprint.mjs`, so new
bytes replace the old hash instead of leaving two cards; `check.mjs` pins `og:image`/`twitter:image`
to the current card and requires 1200x630. `CHROME` wins when set; otherwise the script prefers
the locked Playwright headless shell (the full Chrome `--screenshot` CLI can hang in a headless
container), then a system Chrome/Chromium. The card is deterministic: with an unchanged `og.html`
a re-run rewrites the same bytes and fingerprints to `0 renamed`. The current card is
`assets/og.835d0117e5.png` (1200x630, 112,570 B), rendered from the light-mark hostless `og.html`
on 2026-12-18.

## Brand: one light mark

The unified brand mark is the **light** N3b symbol — white rounded tile `#FFFFFF`, ink border and
squared S `#121214`, orange sun arc `#e8590c` — canonical at
`device/console-page/web/src/logo.svg`. The landing uses it in the header and footer brand links,
the favicon (`width/height 48`, `viewBox="0 0 48 48"`), the `og.html` card brand and the card's
miniature rail. The old orange sunrise and the dark ink tile are not part of this page; `check.mjs`
asserts the header and footer tiles and the light favicon, and rejects any dark tile.

The favicon's content is the light 48-square mark under its content hash,
`assets/favicon.f14f542bed.svg`; the old dark favicon hash (`ecac70f931`) and old OG hash
(`66f45358aa`) are no longer in `public/assets`, and `og.835d0117e5.png` replaced the previous
render. The previous deploy `0d46451d…` still serves the 2026-12-17 tree with its own OG card
(`3d3c9fb2a7`); the hostless copy and the current card are not live yet.

The cross-tree brand gate (`node scripts/check-brand-assets.mjs`) checks the landing favicon and
OG content hashes against these names and the manifest alongside the desktop, installer and
embedded-page icons; it passes on the current tree (9 assets verified).

## Images

The hero is a **design-preview capture** of the 2.2.14 read-only desktop workbench,
`local-page-preview.24694d5c4a.png` (multi-task capture from the real-browser `gate-local.mjs`
gate; test machine label `DESKTOP-84T3LIN`, fixture tasks, 1600×896), replacing the earlier 2.2.3
AI-operations-desktop capture. It is labelled as a design preview from the real-browser gate, not
live data.

**Residual:** `og.html` and the rendered social card are still the 2026-12-18 hostless render.
The card's miniature shows the old six-tab rail and the source description still says “six
machine tabs”; neither matches the 2.2.14 four-destination rail and read-only workbench. Updating
it needs a redraw and a re-render (`render-og.sh`), and `check.mjs`/`check-brand-assets.mjs` pin
the current card hash and 1200×630 size, so it was deliberately left out of this pass. A follow-up
should redraw the miniature, re-render the card and run `fingerprint.mjs` twice.

The record section still uses `activity-redacted.b8776750c3.png`, a real 2x crop of the
pre-local-first server-rendered panel's AI-activity section with a recorded terminal call. Its old
capture/redaction tools (`capture-hero.sh`, `capture-activity.mjs`, `redact-panel.mjs` and the
console-era `browser-gate.mjs`) were removed from the tree on 2026-12-17; they remain in git
history only. The retained crop is static; both the page and this README label it as a local panel
render with a fixture session, not live data. Recapturing it from the new local page is a
follow-up. The landing checks are `check.mjs`, `check.test.mjs`, `layout-gate.mjs` and
`check-hostless-copy.mjs`; the real browser proof for the local page is
`device/console-page/web/scripts/gate-local.mjs`.

The console-era screenshots and the old sunrise hero image were removed from `public/assets` on
2026-12-17 (they carried the retired console UI and real machine hostnames); they remain in git
history only.

## Deploy

```bash
CLOUDFLARE_API_TOKEN=$(cat ~/.cloudflare-token) \
CLOUDFLARE_ACCOUNT_ID=8e9ea6cb01f2336a2f00039a51f96c6d \
wrangler deploy
```

`wrangler.jsonc` carries the custom domain (`summrise.saisi.online`, `custom_domain: true`), so the
DNS record and the certificate are created by the deploy. The `workers.dev` URL also exists; on a
network that poisons `workers.dev` it is not reachable, which is why the page has its own name.

**Deploy record (2026-12-20 15:40 CST; deploy of 02:45 CST).** The 2026-12-20 update was **deployed** to
`summrise.saisi.online` (wrangler 4.147.0, Worker version `c9bba40c-68af-4e0d-9d91-97352b1f6780`)
following the operator's 2026-12-20 instruction to update the landing page. The live index sha256
was `474b24519c3d…` (23,556 bytes), with the then-current Chinese dictionary and preview capture,
`favicon.f14f542bed.svg` and `og.835d0117e5.png` all answering 200 on the custom domain. Evidence:
`/mnt/build/lanes24/lf-evidence/next-phase-20261220/landing/` (`live-20261220-final.png`,
`tree-before-deploy.sha256`, `live-before-20261220.html`; the old live tree served index sha256
`c783accc…`). The deploy published the next-candidate **copy and preview** (real MCP-driven desktop
capture, English default + 中/EN, automation default). That deployed copy described the 2.2.3-era
AI-operations desktop while `v2.2.3` was installed on hub/9VH/84T and the landing's dynamic release
line rendered `2.2.3` (DOM check in
`/mnt/build/lanes24/lf-evidence/2.2.3-release/landing-dom-after.txt`).
Acceptance remains PARTIAL / NOT RELEASABLE (`R-1`..`R-6` NOT RUN). This is the last recorded
landing deploy: it published the 2.2.3-era copy and preview. The 2026-12-26 v2.2.14 copy, hero
capture and dictionary in this tree have not been deployed by that pass. Before any future
deploy, run `node landing/check.mjs`, `node --test landing/check.test.mjs`, the layout gate and
`node scripts/check-hostless-copy.mjs` on the final tree, re-run `fingerprint.mjs` twice, then
verify the live index/favicon/OG/preview hashes after deploy. CI's `landing` job and the dry-run
`landing-deploy` workflow run the same gates; this deploy used the operator's local Cloudflare
token (`~/cloudflare-token`) and did not require the GitHub Actions environment.
