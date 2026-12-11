# The landing page

The public face of the product: `public/` is the whole site, deployed as static assets on
Cloudflare Workers at **https://summrise.saisi.online**.

## Why this is not Rust

The repository's rule is "prefer Rust", and the console's pages are Rust because they are rendered
from the product's own state. This page is the opposite: it has no state, no session and no
authentication, and its whole job is to be a document a CDN can serve without a process. A Rust
server here would add a runtime, a deploy and a failure mode to buy nothing. What the rule buys —
a check that runs where the other end runs — is `check.mjs`, wired into `ci.yml`'s `landing` job.

## What is here

```
public/
  index.html          the page: English in the markup, so it renders without JavaScript
  assets/site.d38bf2d70f.css     the stylesheet; light and dark tokens match device/ui
  assets/site.25b34c2b05.js      language switch, newest-release lookup, per-file size/version, sticky nav
  assets/lang-zh.6cdb5127c3.js   the Chinese strings, one dictionary
  assets/console-home.47f21fcaba.png       the console's Home, captured from the live console, labelled sample data
  assets/console-home-720.6f6c3876b7.webp  small-screen variant (srcset; loading="lazy")
  assets/panel-hero-redacted.7e1c26301f.png  the hero's real active panel render, redacted (capture-hero.sh)
  assets/activity-redacted.b8776750c3.png  a real AI-activity crop, redacted (capture-activity.mjs)
  assets/og.173f8498af.png       1200x630 social card, rendered from og.html
  assets/manifest.json  content-addressed name map (written by fingerprint.mjs)
  _headers            cache policy: the page revalidates, assets are immutable
check.mjs             the gate: translations, anchors, assets, contrast (light+dark), social card
fingerprint.mjs       content-addresses the assets and rewrites every reference
render-og.sh          re-renders public/assets/og.173f8498af.png from og.html
capture-hero.sh       regenerates the hero image from the real panel, offline
capture-activity.mjs  regenerates the activity crop from the same real panel, offline
redact-panel.mjs      redaction + S5 skin; refuses to emit a credential-shaped capture
wrangler.jsonc        the Worker: static assets only, plus the custom domain
```

The filenames shown here are the source names. After `node fingerprint.mjs` they carry a
`<sha256:10>` infix; `manifest.json` records the mapping.

## Preview it

```bash
python3 -m http.server 8080 --directory public --bind 127.0.0.1
# http://127.0.0.1:8080/          English (the default)
# http://127.0.0.1:8080/?lang=zh  Chinese
```

Loopback only, deliberately: no process in this repository listens on a non-loopback socket.

## Check it

```bash
node check.mjs
```

It fails on: a string that exists in only one language (either direction), a duplicate id, an anchor
that points at nothing, a referenced file that is missing, a missing title or description, a
placeholder left in the page, a text colour under WCAG AA 4.5:1 on the surface it is actually drawn
on (in **both** light and dark tokens), a missing download row / lazy console image / no-JS pending
state, or a social card that is not 1200x630.

The contrast list is not decoration. Before it existed, `--faint` measured **3.31:1** on the paper —
the meta line, the kickers and the captions, all of them small text. The measurement is what moved it
to `#6f6a60` (4.90:1), and re-introducing `#8a867d` fails the gate with that number in the message.

## Change the copy

English is the default and lives in `index.html`; Chinese lives in `assets/lang-zh.6cdb5127c3.js`. A translatable
element carries `data-i18n="key"`, and the gate refuses a key on only one side:

1. add `data-i18n="section.thing"` to the element in `index.html`, with its English text as content;
2. add `"section.thing": "……"` to `lang-zh.6cdb5127c3.js`.

HTML is allowed in both: the switch swaps `innerHTML`, so `<br>`, `<em>` and the brand's
`<span class="sun">` survive translation. The document title and meta description are the two
strings the switch cannot reach through the markup; they live in `lang-zh.6cdb5127c3.js` as `meta.title` and
`meta.description` and `site.25b34c2b05.js` applies them.

The page's story is deliberately **what ships today**: signed published releases, a local-first
device with one MCP endpoint, terminal/files/browser tools, a call record and takeover, and a
separate console operator view. It does not advertise features gated behind `SUMMRISE_OPS_STREAM`
(off by default), nor claim the managed-pack-on-update defect is fixed.

## Nothing is a hardcoded number that can be fetched

The download block asks `api.github.com` for the newest **non-draft** release and fills the version,
the exact asset names, their sizes and their links from it. The fetch is bounded (8 s). If the API
is unreachable, every link still points at the releases page and the status says so — a page that
prints a version somebody typed would lie after the next release.

Measured 2026-12-05 (a snapshot, not a current claim: newer canaries have shipped since): the newest
non-draft release was **v2.0.42** (canary, published 2026-12-04), whose setup asset was
`SummriseSetup-2.0.42-canary.exe` (187,174,165 B ≈ 178.5 MB). The page never hardcodes either
number; the screenshot fixture used for review mirrors these API facts.

## Fingerprint and cache

```bash
node fingerprint.mjs     # hashes asset bytes, renames files, rewrites references, writes manifest.json
```

Run it **after any CSS/JS/image edit** and commit the rewritten references together with the new
asset names. `_headers` gives `/assets/*` a year of immutable caching and keeps `/index.html` on
`must-revalidate`; without the hash, an immutable cache would pin an old stylesheet forever.
Re-running with unchanged bytes is a no-op.

## Render the social card

```bash
./render-og.sh          # needs Chrome/Chromium; writes public/assets/og.173f8498af.png
```

`og.html` carries the page's S5 tokens and the current hero copy, with the logo unchanged. The
meta block in `index.html` points at `/assets/og.173f8498af.png` and declares 1200x630 plus an image alt.
Re-run `fingerprint.mjs` after regenerating it.

## Capture the images

```bash
./capture-hero.sh       # writes public/assets/panel-hero-redacted.7e1c26301f.png
node capture-activity.mjs     # writes public/assets/activity-redacted.b8776750c3.png
```

The hero no longer uses an illustrative mock, and it no longer shows an empty overview. The
hero script renders the **`working` variant** of the product's own `render_panel_for_review` test —
an attached pty session with a recorded call — using the same renderer as `scripts/panel-preview.sh`.
It needs no device, console login or network beyond loopback; it needs the Rust toolchain (found
under `~/.cargo/bin` too), Node, Python and Chrome/Chromium (`CHROME=/path/to/chrome` overrides
discovery). `redact-panel.mjs --static` removes the fixture console token, binary digest, loopback
port, token file path and bearer placeholder, injects the S5 preview skin, and removes the
workspace poller so the screenshot cannot flip the rendered "Live" chip to "Live updates
disconnected". It **fails closed** on any credential-shaped survivor, and `capture-hero.sh`
additionally refuses an empty call record.

The record section uses a real crop of that same panel's AI-activity section, taken at 2x so the
small text is readable. Both in-page captures are labelled as redacted local panel renders with a
fixture session — never as a live fleet or with invented machine names.

`assets/console-home.47f21fcaba.png` is different: it is captured from the current public console's Workspace
overview and explicitly labelled **example data** in both the image and its caption. Its 720 px WebP
sibling is the mobile `srcset` choice; the 1440 px PNG is `loading="lazy"` and only fetched when the
section is near the viewport.

## Deploy

```bash
CLOUDFLARE_API_TOKEN=$(cat ~/.cloudflare-token) \
CLOUDFLARE_ACCOUNT_ID=8e9ea6cb01f2336a2f00039a51f96c6d \
wrangler deploy
```

`wrangler.jsonc` carries the custom domain (`summrise.saisi.online`, `custom_domain: true`), so the
DNS record and the certificate are created by the deploy. The `workers.dev` URL also exists; on a
network that poisons `workers.dev` it is not reachable, which is why the page has its own name.
