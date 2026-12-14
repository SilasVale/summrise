//! The panel's style sheet: device-local component rules and the layered overrides.
//!
//! Cascade order is part of the contract: every override comes last ([`style_sheet`]).

use crate::panel_workspace;

/// Device-local component rules; shared palette, typography, radii and focus come from summrise_ui.
pub(crate) const COMPONENTS: &str = r##"  body.app { flex-direction: column; }
  body { padding: 0; font-variant-numeric: tabular-nums; -webkit-font-smoothing: antialiased; }
  header.topbar { height:auto; }
  .topbar > svg { width: 28px; height: 28px; flex: none; }
  .brand-name { font-size: var(--fs-lg); font-weight: 650; letter-spacing: var(--tracking-tight); }
  .device-nav { margin-left: auto; }
  .copy-tools { display: flex; flex-wrap: wrap; align-items: center; gap: var(--sp-2); }
  .copy-status { color: var(--muted); font-size: var(--fs-base); }
  main > *, .connection-grid > *, .maintenance-grid > *, .card-body > * { min-width: 0; }
  main .card { margin-bottom: 0; }
  .panel-group { display: grid; gap: var(--sp-3); }
  .group-label, .eyebrow { margin: 0; color: var(--faint); font-size: var(--fs-xs); font-weight: 600; letter-spacing: var(--tracking-label); text-transform: uppercase; }
  .connection-grid { display:grid; grid-template-columns:repeat(2,minmax(0,1fr)); gap:var(--sp-5); align-items:start; }
  .maintenance-grid { display:grid; gap:var(--sp-4); }
  #terminal { grid-column: 1 / -1; }
  .hero { padding:0; border:0; background:transparent; box-shadow:none; }
  .hero-identity { min-width: 0; }
  .hero h1 { margin: var(--sp-2) 0 0; font-size: var(--fs-xl); line-height: var(--lh-page); letter-spacing: var(--tracking-display); font-weight: var(--fw-display); }
  .hero .meta { margin:var(--sp-3) 0 0; color:var(--muted); font-size:var(--fs-base); }
  .lede { margin:var(--sp-3) 0 0; color:var(--muted); font-size:var(--fs-base); max-width:var(--measure); }
  .hero .actions { display:flex; flex-wrap:wrap; gap:var(--sp-2); }
  .copy-tools { margin-left:auto; }
  .local-support .card { border:0; background:transparent; }
  .local-support .card-head, .local-support .card-body { padding-left:0; padding-right:0; }
  .card-head { min-height: 48px; padding: var(--sp-3) var(--sp-4); }
  .card-head h2 { color: var(--ink); font-size: var(--fs-lg); text-transform: none; letter-spacing: normal; }
  .card-body { padding: var(--sp-4); }
  .card .card-body > * + * { margin-top: var(--sp-3); }
  .hint, .none { color: var(--muted); font-size: var(--fs-md); line-height: 1.6; }
  p.hint, p.none { margin: 0; }
  dl { display: grid; grid-template-columns: minmax(7rem, .4fr) minmax(0, 1fr); gap: var(--sp-2) var(--sp-3); margin: 0; }
  dt { color: var(--muted); font-size: var(--fs-base); }
  dd { margin: 0; overflow-wrap: anywhere; font-size: var(--fs-base); }
  .mono, code { font-family: var(--font-mono); font-size: var(--fs-base); }
  /* Text for assistive tech only: a 1 px clipped box that takes no layout. */
  .sr-only { position:absolute; width:1px; height:1px; overflow:hidden; clip:rect(0 0 0 0); clip-path:inset(50%); white-space:nowrap; border:0; }
  /* One button system: every control shares the same box, and its tone comes from a single
     modifier — primary (one per view), secondary (neutral), danger (destructive) or toggle. */
  .button, header button, #copy-local, #term-pty, #term-serial, #term-close,
  .btn-primary, .btn-secondary, .btn-tone-danger, .btn-toggle {
    display: inline-flex; align-items: center; justify-content: center; min-height: var(--control-h);
    font-family: var(--font); font-size: var(--fs-base); font-weight: var(--fw-semi); line-height: 1.3;
    padding: var(--sp-2) var(--sp-3); border: 1px solid var(--line-strong); border-radius: var(--radius-sm2);
    background: var(--surface); color: var(--ink); cursor: pointer; text-decoration: none;
  }
  .button:hover, header button:hover, #copy-local:hover, #term-pty:hover, #term-serial:hover, #term-close:hover { background: var(--panel-2); border-color: var(--accent); }
  .button.primary, form button, .btn-primary { background: var(--accent-solid); color: var(--accent-fg); border-color: transparent; }
  .button.primary:hover, form button:hover, .btn-primary:hover { background: var(--accent-hover); color: var(--accent-fg); }
  .btn-secondary, .button.secondary { background: var(--surface); color: var(--ink); border-color: var(--line-strong); }
  .btn-tone-danger, .button.danger { background: var(--danger-soft); color: var(--danger); border-color: var(--danger); }
  .btn-tone-danger:hover, .button.danger:hover { background: var(--danger-soft); border-color: var(--danger); }
  /* A disabled action must look disabled at rest, not only refuse the click. */
  /* Disabled keeps its own paint (muted fill and border) instead of fading the text with opacity:
     opacity lowers the text contrast below the 4.5:1 floor the browser gate measures. */
  .btn-tone-danger:disabled, .btn-secondary:disabled, .term-close:disabled { color: var(--disabled-fg); background: var(--disabled-bg); border-color: var(--line); cursor: not-allowed; }
  .btn-toggle[aria-pressed="true"] { background: var(--panel-2); color: var(--accent); border-color: var(--accent); }
  header button.copied, #copy-local.copied { border-color: var(--ok); color: var(--ok); }
  /* Chips keep the shared pill radius; the panel no longer squares them off. */
  .chip { height: auto; min-height: 24px; white-space: normal; font-size: var(--fs-base); }
  /* An anchor into a disclosure must leave the page head on screen: the details section sits
     below the H1, so a small margin scrolls that heading away entirely (768/1280 gallery). */
  #enroll-form, #machine-details { scroll-margin-top: calc(104px + var(--sp-4)); }
  form { display: grid; gap: var(--sp-2); margin-top: var(--sp-4); padding-top: var(--sp-4); border-top: 1px solid var(--line); }
  form h3 { margin: 0 0 var(--sp-1); font-size: var(--fs-base); font-weight: 600; }
  form label { color: var(--muted); font-size: var(--fs-base); }
  input[type="checkbox"], input[type="radio"] { accent-color: var(--accent); }
  form input[type="text"], #term-port, #term-baud {
    width: 100%; min-width: 0; font: inherit; font-size: var(--fs-base); color: var(--ink);
    padding: var(--sp-2); border: 1px solid var(--line-strong); border-radius: var(--radius-xs); background: var(--panel);
  }
  form .check { display: flex; align-items: flex-start; gap: var(--sp-2); min-height: var(--control-h); color: var(--ink); }
  form .check input { flex: none; margin: var(--sp-1) 0 0; }
  form .hint { margin: 0; color: var(--muted); font-size: var(--fs-base); }
  form button { justify-self: start; min-height: var(--control-h); font: inherit; font-size: var(--fs-base); font-weight: 600; padding: var(--sp-2) var(--sp-3); border: 1px solid transparent; border-radius: var(--radius-xs); cursor: pointer; }
  form button:disabled { background: var(--disabled-bg); color: var(--disabled-fg); border-color: var(--line); cursor: progress; }
  .enroll-status { margin: 0; min-height: 1.35em; font-size: var(--fs-base); color: var(--muted); }
  .enroll-status.ok { color: var(--ok); }
  .enroll-status.error { color: var(--error); }
  details.secondary, details.diagnostics { border: 1px solid var(--line); border-radius: var(--radius); background: var(--panel); padding: var(--sp-3) var(--sp-4); }
  details.secondary summary, details.diagnostics summary { display: list-item; min-height: var(--control-h); padding: var(--sp-1) 0; font-size: var(--fs-base); font-weight: 600; color: var(--ink); cursor: pointer; }
  details.secondary[open] summary, details.diagnostics[open] summary { margin-bottom: var(--sp-3); }
  details.secondary form { margin-top: 0; }
  .config { margin: var(--sp-2) 0; max-width: 100%; padding: var(--sp-3); white-space: pre-wrap; overflow-wrap: anywhere; background: var(--surface-recessed); border: 1px solid var(--line); border-radius: var(--radius-xs); font-family: var(--font-mono); font-size: var(--fs-base); line-height: 1.6; color: var(--ink); }
  #diagnostics:not([hidden]) { margin: var(--sp-4) var(--device-gutter); padding: var(--sp-4); white-space: pre-wrap; overflow-wrap: anywhere; background: var(--panel); border: 1px solid var(--line); border-radius: var(--radius); }
  .term-controls { display: flex; flex-wrap: wrap; align-items: end; gap: var(--sp-3); }
  .term-new, .term-serial-fields { display: flex; flex-wrap: wrap; align-items: end; gap: var(--sp-2); }
  .term-field { display: grid; gap: var(--sp-1); width: 8rem; max-width: 100%; }
  .term-field label { color: var(--muted); font-size: var(--fs-base); }
  .term-attach-label { align-self: center; color: var(--muted); font-size: var(--fs-base); }
  .term-close { margin-left: auto; }
  /* The terminal sizes itself from the box this pane offers it, so that box must be the
     content area: a border-box height hides this pane's own padding and border from the
     measurement, the terminal then renders one row more than the pane can show, and that
     last row is cut off. content-box keeps the measured height equal to the space the
     terminal really has; the height is compensated so the pane still occupies 20rem. */
  .term-host { box-sizing: content-box; height: calc(20rem - 2 * var(--sp-2) - 2px); min-width: 0; overflow: hidden; background: var(--panel-2); border: 1px solid var(--line); border-radius: var(--radius-sm2); box-shadow: inset 0 1px 2px var(--line); padding: var(--sp-2); }
  /* The empty state is an overlay beside the host, so xterm keeps an untouched element to mount into.
     It carries one instruction and one real action, and disappears as soon as a session attaches
     (the host stops matching :empty). The host compacts to 10rem until then. */
  .term-surface { position:relative; min-width:0; }
  .term-empty { display:none; position:absolute; inset:0; place-content:center; justify-items:center; gap:var(--sp-2); padding:var(--sp-4); text-align:center; pointer-events:none; }
  .term-host:empty + .term-empty { display:grid; }
  .term-empty-label { margin:0; color:var(--muted); font-size:var(--fs-base); }
  .term-empty-hint { margin:0; color:var(--faint); font-size:var(--fs-base); }
  .term-empty-cta { pointer-events:auto; }
  .term-host:empty { height: calc(10rem - 2 * var(--sp-2) - 2px); }
  .xterm .xterm-viewport { background-color: var(--term-canvas); }
  .term-sessions { margin-top: var(--sp-3); padding-top: var(--sp-3); border-top: 1px solid var(--line); }
  .diagnostics-body { display: grid; gap: var(--sp-4); }
  .diagnostics-body .card { border: 0; box-shadow: none; }
  .diagnostics-body .card-head, .diagnostics-body .card-body { padding-left: 0; padding-right: 0; }
  table { width: 100%; border-collapse: collapse; table-layout: fixed; }
  th, td { text-align: left; padding: var(--sp-2); border-bottom: 1px solid var(--line); font-size: var(--fs-base); overflow-wrap: anywhere; vertical-align: top; }
  th { color: var(--faint); font-size: var(--fs-sm); font-weight: 600; }
  th:first-child { width: 35%; }
  tr:last-child td { border-bottom: 0; }
  .statusbar { height: auto; min-height: 40px; padding: var(--sp-2) var(--device-gutter); padding-bottom: calc(var(--sp-2) + env(safe-area-inset-bottom, 0px)); white-space: normal; }
  .statusbar .sep { color: var(--line-strong); opacity: 1; }
  :focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
  @media (forced-colors: active) { :focus-visible { outline: 2px solid CanvasText; } }
  @media (max-width: 800px) {
    .hero { flex-direction: column; align-items: start; }
    .connection-grid, .maintenance-grid { grid-template-columns: minmax(0, 1fr); }
    dl { grid-template-columns: minmax(7rem, .35fr) minmax(0, 1fr); }
  }
  /* The mobile primary action is a fixed ~59px strip at the viewport bottom. Reserve its room
     inside the bar so the status text keeps a full 40px row directly above it, never under it. */
  @media (max-width: 640px) {
    .statusbar { min-height: calc(112px + env(safe-area-inset-bottom, 0px)); padding-bottom: calc(64px + env(safe-area-inset-bottom, 0px)); }
  }
  /* The answer page of a panel form action: one card, the outcome, the way back. */
  .topbar .brand { display: inline-flex; align-items: center; gap: var(--sp-2); color: inherit; text-decoration: none; }
  .topbar .brand svg { width: 28px; height: 28px; flex: none; }
  .action-page { display: flex; justify-content: center; padding: var(--sp-6) var(--sp-4); }
  .action-page .card { width: 100%; max-width: 720px; margin: 0; }
  .action-page h1 { margin: var(--sp-2) 0 0; font-size: var(--fs-xl); line-height: var(--lh-page); }
  .action-facts { display: grid; grid-template-columns: max-content minmax(0, 1fr); gap: var(--sp-2) var(--sp-4); margin: var(--sp-4) 0 0; }
  .action-facts dt { color: var(--muted); }
  .action-facts dd { margin: 0; overflow-wrap: anywhere; }
  .action-form { display: grid; justify-items: start; gap: var(--sp-3); margin: var(--sp-4) 0 0; }
  .action-back { display: flex; flex-wrap: wrap; gap: var(--sp-2); margin-top: var(--sp-5); }
  @media (max-width: 600px) {
    .action-page { padding: var(--sp-4) var(--sp-3); }
    .action-facts { grid-template-columns: minmax(0, 1fr); gap: var(--sp-1); }
    header.topbar { gap: var(--sp-2); padding: var(--sp-3) var(--device-gutter); }
    .device-nav { margin-left: auto; }
    .copy-tools { width: 100%; }
    .hero { padding: var(--sp-4); gap: var(--sp-4); }
    .hero .actions { width: 100%; }
    dl { grid-template-columns: minmax(0, 1fr); gap: var(--sp-1); }
    dt:not(:first-child) { margin-top: var(--sp-2); }
    .term-close { margin-left: 0; }
  }
"##;

/// V2 — the macOS-native visual language with modern texture.
///
/// Appended last by [`style_sheet`], so its `:root` overrides this surface's palette while the
/// shared token block stays the console's. The accent remains the product's terracotta; the
/// system-blue alternative is a documented token swap (`--accent`, `--accent-solid`,
/// `--accent-hover`, `--accent-soft`, `--accent-on-soft`, `--focus-ring` → `#007aff`, `#007aff`,
/// `#0062cc`, `#e8f1ff`, `#005bbb`, `#007aff`), not a second palette. Dark mode is a token swap
/// under `prefers-color-scheme`, never a duplicate stylesheet: the terminal is the only genuinely
/// dark surface, so its 16-colour palette is adjusted with it. Filled accent buttons read
/// `--accent-fg`, which is white in light and the dark ink in dark (6.85:1 on `#ff9d73`).
pub(crate) const MACOS_V2: &str = r##"
/* --- V2 tokens: system font stack, 13px/1.38, compact rhythm ------------------------------- */
html { -webkit-text-size-adjust:100%; }
:root {
  color-scheme: light;
  --bg:#f2f2f5; --panel:#fff; --panel-2:#f6f6f8; --panel-3:#ededf0;
  --ink:#1d1d1f; --muted:#5d5d63; --faint:#6f6f74;
  /* Disabled text gets its own measured pair instead of borrowing the visible-text faint. */
  --disabled-fg:#737378; --disabled-bg:#fff;
  --line:#e6e6ea; --line-strong:#cfcfd6; --line-soft:#e6e6ea;
  --accent:#b4451f; --accent-solid:#b4451f; --accent-hover:#9b3a18;
  --accent-soft:#fbeee8; --accent-on-soft:#8f3618; --accent-fg:#fff; --focus-ring:#b4451f;
  /* System-blue alternative, one token swap: --accent/#007aff, --accent-solid/#007aff,
     --accent-hover/#0062cc, --accent-soft/#e8f1ff, --accent-on-soft/#005bbb,
     --focus-ring/#007aff (dark #0a84ff). No component rule needs to change. */
  --ok:#1a7138; --warn:#7d5800; --danger:#a52a22;
  --ok-soft:#e7f5ec; --warn-soft:#fdf3e0; --danger-soft:#fdecea;
  --sidebar:rgba(247,247,249,.82); --sidebar-ink:#1d1d1f; --sidebar-muted:#6e6e73;
  --sidebar-selected:#f4e6df; --sidebar-focus:#b4451f;
  --font:-apple-system,BlinkMacSystemFont,"SF Pro Text","Segoe UI Variable",system-ui,"PingFang SC","Hiragino Sans GB","Microsoft YaHei",sans-serif;
  --font-serif:var(--font);
  --mono:ui-monospace,"SF Mono",Menlo,Consolas,monospace; --font-mono:var(--mono);
  --fs-2xs:12px; --fs-xs:12px; --fs-sm:12px; --fs-base:13px; --fs-md:13px;
  --fs-lg:17px; --fs-xl:29px; --fs-metric:29px;
  --lh-body:1.38; --lh-tight:1.3; --lh-page:1.1; --lh-section:1.3;
  --control-h:32px; --control-pad-y:5px;
  --radius:10px; --radius-sm:10px; --radius-sm2:7px; --radius-xs:7px;
  --radius-lg:10px; --radius-pill:999px;
  --shadow:0 1px 2px rgba(0,0,0,.05),0 8px 18px -12px rgba(0,0,0,.10);
  --shadow-1:var(--shadow); --shadow-pop:0 16px 36px -14px rgba(0,0,0,.20); --shadow-2:var(--shadow-pop);
  --elev-segment:0 1px 2px rgba(0,0,0,.12); --elev-2:var(--shadow-pop);
  --dur-interaction:150ms;
  /* The terminal is dark in both schemes; these tokens drive xterm's canvas and palette. */
  --term-canvas:#1e1f22; --term-selection:rgba(180,69,31,.35);
  --term-ink:#d4d4d4; --term-muted:#a1a1a6;
  --term-black:#5a5a5e; --term-red:#ff6b6b; --term-green:#7ee787; --term-yellow:#e3b341;
  --term-blue:#79c0ff; --term-magenta:#d2a8ff; --term-cyan:#56d4dd; --term-white:#d4d4d4;
  --term-cta-border:#48484a; --term-cta-bg:#2c2d31; --term-cta-hover:#3a3a3c;
  --segment-track:#ebebee; --segment-thumb:#fff; --segment-ink:#1d1d1f;
  --control-bg:#fff; --input-bg:#fff;
  --topbar-bg:rgba(255,255,255,.78); --mobile-menu-bg:rgba(250,250,252,.86);
  --nav-hover:rgba(0,0,0,.05);
  --surface:var(--panel); --surface-chip:var(--panel-3); --hover:var(--panel-2);
  --surface-recessed:var(--panel-2);
  /* S5 "White + Soft Card" source literals, promoted here so the scoped S5 sheet below reads one
     set of values. The legacy defaults above stay untouched: surfaces outside body.local-workspace
     keep their byte-identical computed values, and dark keeps its own scoped overrides. */
  --device-gutter:20px;
  --s5-bg:#fff; --s5-line:#ececf0; --s5-card-radius:20px;
  --s5-shadow:0 8px 30px rgba(17,17,26,.06), 0 2px 8px rgba(17,17,26,.04), inset 0 1px 0 #fff;
}
@media (prefers-color-scheme: dark) {
  :root {
    color-scheme: dark;
    --bg:#1c1c1e; --panel:#2c2c2e; --panel-2:#3a3a3c; --panel-3:#333335;
    --ink:#f5f5f7; --muted:#a8a8ad; --faint:#98989f;
    --disabled-fg:#aaaab0; --disabled-bg:#3a3a3c;
    --line:#3a3a3c; --line-strong:#545458; --line-soft:#3a3a3c;
    --accent:#ff9d73; --accent-solid:#ff9d73; --accent-hover:#ffb28e;
    --accent-soft:rgba(255,157,115,.16); --accent-on-soft:#ffb28e; --accent-fg:#2c2c2e; --focus-ring:#ff9d73;
    --ok:#6ee7a0; --warn:#ffd60a; --danger:#ff9a8f;
    --ok-soft:rgba(48,209,88,.16); --warn-soft:rgba(255,214,10,.14); --danger-soft:rgba(255,105,97,.16);
    --sidebar:rgba(42,42,44,.80); --sidebar-ink:#f5f5f7; --sidebar-muted:#a1a1a6;
    --sidebar-selected:#4a3a33; --sidebar-focus:#ff9d73;
    --shadow:0 1px 2px rgba(0,0,0,.24),0 8px 18px -12px rgba(0,0,0,.5);
    --shadow-pop:0 16px 36px -14px rgba(0,0,0,.55);
    --term-canvas:#161618; --term-selection:rgba(255,157,115,.35);
    --term-cta-border:#545458; --term-cta-bg:#3a3a3c; --term-cta-hover:#4a4a4c;
    --segment-track:#1f1f21; --segment-thumb:#3a3a3c; --segment-ink:#f5f5f7;
    --control-bg:#3a3a3c; --input-bg:#1f1f21;
    --topbar-bg:rgba(40,40,42,.78); --mobile-menu-bg:rgba(40,40,42,.86);
    --nav-hover:rgba(255,255,255,.07);
    --surface-recessed:#1f1f21;
  }
}
/* --- shell: frosted rail, icon rows, warm selection pill --------------------------------- */
body.local-workspace {
  grid-template-columns:232px minmax(0,1fr);
  background:var(--bg); color:var(--ink);
  font:var(--fs-base)/var(--lh-body) var(--font);
  -webkit-font-smoothing:antialiased; text-rendering:optimizeLegibility;
}
.local-sidebar {
  padding:20px 12px; background:var(--sidebar);
  -webkit-backdrop-filter:saturate(180%) blur(20px); backdrop-filter:saturate(180%) blur(20px);
  border-right:1px solid var(--line);
}
.local-brand { margin-bottom:26px; font-size:17px; font-weight:650; letter-spacing:-.012em; }
.local-brand svg { width:27px; height:27px; flex:none; border-radius:6px; box-shadow:0 1px 2px rgba(0,0,0,.16); }
.local-nav-label { padding:0 10px; margin:0 0 8px; font-size:12px; letter-spacing:.08em; text-transform:uppercase; color:var(--muted); }
.local-nav { gap:2px; }
.local-nav a { min-height:32px; padding:0 10px; border-radius:9px; color:var(--muted); font-size:var(--fs-base); font-weight:500; }
.local-nav a:hover { background:var(--nav-hover); color:var(--ink); }
.local-nav a[aria-current="page"] { background:var(--sidebar-selected); color:var(--accent-on-soft); font-weight:600; }
/* The brand is the /panel route link, not a nav row: keep its original undisturbed presentation. */
.local-sidebar > nav.local-nav > a.local-brand,
.local-sidebar > nav.local-nav > a.local-brand:hover,
.local-sidebar > nav.local-nav > a.local-brand[aria-current="page"] { min-height:32px; padding:0; border:0; border-radius:0; background:transparent; color:var(--ink); font-size:17px; font-weight:650; letter-spacing:-.012em; }
/* The letter behind the painted icon is aria-hidden decoration, not page text. */
.local-nav-icon { width:18px; height:18px; font-size:0; background-repeat:no-repeat; background-position:center; background-size:16px 16px; }
/* Flat-nav icons are keyed to the view, not the retired /panel and /activity hrefs. Each is a
   16px line glyph with a 1.5px ink stroke and aria-hidden letter behind it; no brand artwork. */
.local-nav a[data-machine-view="overview"] .local-nav-icon { background-image:url("data:image/svg+xml,%3Csvg%20xmlns%3D%27http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%27%20width%3D%2716%27%20height%3D%2716%27%20viewBox%3D%270%200%2016%2016%27%20fill%3D%27none%27%20stroke%3D%27%231d1d1f%27%20stroke-width%3D%271.5%27%20stroke-linecap%3D%27round%27%20stroke-linejoin%3D%27round%27%3E%3Ccircle%20cx%3D%278%27%20cy%3D%278%27%20r%3D%275.2%27%2F%3E%3Cpath%20d%3D%27M8%202.8v10.4M2.8%208h10.4%27%2F%3E%3C%2Fsvg%3E"); }
.local-nav a[data-machine-view="work"] .local-nav-icon { background-image:url("data:image/svg+xml,%3Csvg%20xmlns%3D%27http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%27%20width%3D%2716%27%20height%3D%2716%27%20viewBox%3D%270%200%2016%2016%27%20fill%3D%27none%27%20stroke%3D%27%231d1d1f%27%20stroke-width%3D%271.5%27%20stroke-linecap%3D%27round%27%20stroke-linejoin%3D%27round%27%3E%3Crect%20x%3D%272.5%27%20y%3D%273.5%27%20width%3D%2711%27%20height%3D%279%27%20rx%3D%271.6%27%2F%3E%3Cpath%20d%3D%27M5.5%203.5V2.8h5v.7M2.5%207.5h11%27%2F%3E%3C%2Fsvg%3E"); }
.local-nav a[data-machine-view="live"] .local-nav-icon { background-image:url("data:image/svg+xml,%3Csvg%20xmlns%3D%27http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%27%20width%3D%2716%27%20height%3D%2716%27%20viewBox%3D%270%200%2016%2016%27%20fill%3D%27none%27%20stroke%3D%27%231d1d1f%27%20stroke-width%3D%271.5%27%20stroke-linecap%3D%27round%27%20stroke-linejoin%3D%27round%27%3E%3Crect%20x%3D%272%27%20y%3D%272.5%27%20width%3D%2712%27%20height%3D%2711%27%20rx%3D%271.6%27%2F%3E%3Cpath%20d%3D%27M5%206.5l2%201.8-2%201.8M8.5%2010.2h2.7%27%2F%3E%3C%2Fsvg%3E"); }
.local-nav a[data-machine-view="machine"] .local-nav-icon { background-image:url("data:image/svg+xml,%3Csvg%20xmlns%3D%27http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%27%20width%3D%2716%27%20height%3D%2716%27%20viewBox%3D%270%200%2016%2016%27%20fill%3D%27none%27%20stroke%3D%27%231d1d1f%27%20stroke-width%3D%271.5%27%20stroke-linecap%3D%27round%27%20stroke-linejoin%3D%27round%27%3E%3Crect%20x%3D%272.5%27%20y%3D%272.5%27%20width%3D%2711%27%20height%3D%274.5%27%20rx%3D%271.2%27%2F%3E%3Crect%20x%3D%272.5%27%20y%3D%279%27%20width%3D%2711%27%20height%3D%274.5%27%20rx%3D%271.2%27%2F%3E%3Cpath%20d%3D%27M5%204.8h.01M5%2011.2h.01%27%2F%3E%3C%2Fsvg%3E"); }
.local-scope { margin:20px 10px 0; font-size:12px; line-height:1.45; color:var(--faint); }
/* --- toolbar and page header -------------------------------------------------------------- */
.topbar { min-height:46px; padding:0 20px; background:var(--topbar-bg); -webkit-backdrop-filter:saturate(180%) blur(18px); backdrop-filter:saturate(180%) blur(18px); border-bottom:1px solid var(--line); }
.local-breadcrumb { font-size:13px; color:var(--muted); gap:6px; }
.local-breadcrumb strong { color:var(--ink); font-weight:600; }
.local-workspace main { padding:18px 20px 24px; }
.workspace-hero { gap:16px; padding:0 0 15px; margin-bottom:16px; border-bottom:1px solid var(--line); }
.hero .eyebrow { margin:0; font-size:12px; letter-spacing:.08em; text-transform:uppercase; color:var(--faint); }
.hero h1 { margin:6px 0 0; font-size:28px; line-height:1.1; font-weight:650; letter-spacing:-.022em; }
.hero .meta { margin:6px 0 0; font-size:13px; color:var(--muted); }
.hero .lede { margin:6px 0 0; font-size:13px; color:var(--muted); }
.hero .actions { margin-left:auto; align-self:center; gap:8px; }
/* --- one button system, semantic chips, focus --------------------------------------------- */
.button, header button, #copy-local, #term-pty, #term-serial, #term-close, #follow-current {
  min-height:var(--control-h); padding:5px 11px; border:1px solid var(--line-strong); border-radius:8px;
  background:var(--control-bg); color:var(--ink); font-family:var(--font);
  font-size:var(--fs-base); font-weight:500; box-shadow:0 1px 2px rgba(0,0,0,.06);
}
.button.primary { background:var(--accent-solid) !important; color:var(--accent-fg) !important; border-color:transparent !important; font-weight:600; box-shadow:0 1px 2px rgba(0,0,0,.16); }
.button.primary:hover { background:var(--accent-hover) !important; }
.workspace-session-form button { border-radius:8px; font-size:var(--fs-base); font-weight:600; }
.local-workspace select, .local-workspace input[type="text"], .local-workspace input[type="number"] { border:1px solid var(--line-strong); border-radius:7px; background:var(--input-bg); color:var(--ink); font-size:var(--fs-base); }
.chip, .claim-badge { border-radius:999px !important; }
.chip { min-height:22px; padding:1px 8px; font-size:13px; font-weight:500; }
.chip.ok, .chip.online { background:var(--ok-soft); color:var(--ok); }
.chip.warn { background:var(--warn-soft); color:var(--warn); }
.chip.fail, .chip.alert, .chip.failed { background:var(--danger-soft); color:var(--danger); }
.local-workspace :focus-visible { outline:2px solid var(--focus-ring); outline-offset:2px; }
.local-workspace a, .local-workspace button, .local-workspace select {
  transition:background-color var(--dur-interaction), color var(--dur-interaction),
             border-color var(--dur-interaction), box-shadow var(--dur-interaction);
}
/* --- cards: 10px radius, a double light shadow, compact pane rhythm ----------------------- */
.workspace-shell { gap:14px; }
.workspace-layout { grid-template-columns:minmax(230px,260px) minmax(0,1.6fr); gap:14px; }
.workspace-activity, .workspace-live { border:1px solid var(--line); border-radius:10px; background:var(--panel); box-shadow:var(--shadow); overflow:hidden; }
.workspace-pane-head { padding:11px 13px; border-bottom:1px solid var(--line); }
.workspace-pane-head h2 { font-size:14px; font-weight:600; }
.workspace-session-bar { padding:11px 13px; gap:8px; }
.workspace-session-form label { font-size:13px; color:var(--muted); }
.workspace-counts { padding:8px 13px; gap:6px; }
.workspace-counts .chip, .workspace-event-time, .ops-time { font-variant-numeric:tabular-nums; }
/* The bounds caption reads as key text, not metadata: it explains why the window is partial. */
.workspace-counts-caption { font-size:13px; }
.workspace-note { padding:10px 13px; font-size:13px; color:var(--muted); }
.workspace-session-summary { padding:0 13px 12px; }
.workspace-session-summary h3 { margin:0 0 4px; font-size:13px; }
.workspace-event { grid-template-columns:auto minmax(0,1fr) auto; padding:8px 13px; gap:2px 8px; }
.workspace-event-time { font-size:12px; }
.ops-row { padding:8px 13px; }
.workspace-note.none::before { content:''; display:inline-block; width:16px; height:16px; margin-right:7px; vertical-align:-3px; background:url("data:image/svg+xml,%3Csvg%20xmlns%3D%27http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%27%20width%3D%2716%27%20height%3D%2716%27%20viewBox%3D%270%200%2016%2016%27%20fill%3D%27none%27%20stroke%3D%27%236e6e73%27%20stroke-width%3D%271.4%27%20stroke-linecap%3D%27round%27%20stroke-linejoin%3D%27round%27%3E%3Cpath%20d%3D%27M3%203.5h10v9H3zM5.5%206.5h5M5.5%209.5h3%27%2F%3E%3C%2Fsvg%3E") center/16px 16px no-repeat; opacity:.75; }
/* The bounded list is the only other code surface; keep its text on paper, not on the terminal. */
.files-preview-text, .files-diff-text, #browser-frame { background:var(--panel-2); color:var(--ink); }
/* --- segmented control: 32px cells on a recessed track ------------------------------------ */
#live-tabs { display:inline-flex; flex-wrap:nowrap; gap:2px; padding:2px; margin:8px 13px 0; background:var(--segment-track); border:1px solid var(--line); border-radius:9px; }
.live-tab { min-height:32px; padding:4px 10px; border:0; border-radius:7px; background:transparent; color:var(--muted); font-size:13px; font-weight:500; }
.live-tab[aria-selected="true"] { background:var(--segment-thumb); color:var(--segment-ink); box-shadow:0 1px 3px rgba(0,0,0,.14); }
/* --- recessed terminal: dark canvas, icon + text empty state ------------------------------ */
.workspace-view-pane { padding:12px 13px 14px; }
.term-panel-heading h3 { margin:0; font-size:13px; font-weight:600; }
.term-panel-heading .hint, #term-status, .term-sessions { font-size:13px; color:var(--muted); }
.term-controls { gap:8px; }
.term-surface { padding:6px; border-radius:10px; background:var(--term-canvas); box-shadow:inset 0 1px 5px rgba(0,0,0,.30); }
/* content-box, as in the base sheet: the fitter must size rows to the canvas itself, or the
   last row extends past the host's padded content box and the browser audit sees clipped text. */
.term-host { box-sizing:content-box !important; height:190px !important; min-height:190px; border:0 !important; border-radius:7px; padding:12px; background:var(--term-canvas); color:var(--term-ink); }
.term-host:empty, .term-host:empty::before { height:190px !important; }
.term-host:empty::before { content:none; }
.term-empty { gap:8px; color:var(--term-ink); }
.term-empty-label { margin:0; color:#f5f5f7; font-size:13px; font-weight:600; }
.term-empty-label::before { content:''; display:block; width:30px; height:30px; margin:0 auto 2px; background:url("data:image/svg+xml,%3Csvg%20xmlns%3D%27http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%27%20width%3D%2722%27%20height%3D%2722%27%20viewBox%3D%270%200%2022%2022%27%20fill%3D%27none%27%20stroke%3D%27%23d4d4d4%27%20stroke-width%3D%271.5%27%20stroke-linecap%3D%27round%27%20stroke-linejoin%3D%27round%27%3E%3Crect%20x%3D%272.5%27%20y%3D%273.5%27%20width%3D%2717%27%20height%3D%2715%27%20rx%3D%273%27%2F%3E%3Cpath%20d%3D%27M6.5%208.5l3%202.8-3%202.8M11.5%2014.2h3.2%27%2F%3E%3C%2Fsvg%3E") center/contain no-repeat; opacity:.9; }
.term-empty-hint { margin:0; color:var(--term-muted); font-size:13px; }
.term-empty-cta { min-height:32px; padding:5px 12px; border:1px solid var(--term-cta-border); border-radius:7px; background:var(--term-cta-bg); color:#f5f5f7; font-size:13px; font-weight:500; }
.term-empty-cta:hover { background:var(--term-cta-hover); }
.machine-details > summary { min-height:44px; padding:10px 13px; font-size:13px; font-weight:600; color:var(--ink); }
.machine-details-body { padding:0 13px 14px; }
/* --- 390px: stacked cards, collapsible rail, sticky menu, no overflow --------------------- */
@media (max-width:700px) {
  .local-workspace { --device-gutter:16px; }
  /* The menu is a sibling above the column. Both need one definite-height flex parent or a
     min-height:100vh column starts below the menu and pushes the status bar off the viewport. */
  body.local-workspace { display:flex; flex-direction:column; height:100vh; }
  /* The column is the scroll box: a non-shrinking child taller than the viewport would hang
     below the body, so it shrinks to the remaining flex space and scrolls its own content. */
  .local-workspace-body { flex:1 1 auto; min-height:0; overflow:auto; }
  .statusbar { position:sticky; bottom:0; z-index:10; }
  .local-sidebar { display:none; }
  .local-mobile-menu { display:block; position:sticky; top:0; z-index:20; padding:0 16px; min-height:52px; background:var(--mobile-menu-bg); -webkit-backdrop-filter:saturate(180%) blur(18px); backdrop-filter:saturate(180%) blur(18px); border-bottom:1px solid var(--line); }
  .local-mobile-menu > summary { display:flex; align-items:center; min-height:52px; padding:0; list-style:none; font-size:14px; font-weight:600; color:var(--ink); cursor:pointer; }
  .local-mobile-menu > summary::-webkit-details-marker { display:none; }
  .local-mobile-menu > summary::before { content:""; width:24px; height:24px; margin-right:8px; border-radius:6px; background:url("data:image/svg+xml,%3Csvg%20xmlns%3D%27http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%27%20width%3D%2724%27%20height%3D%2724%27%20viewBox%3D%270%200%2024%2024%27%3E%3Crect%20width%3D%2724%27%20height%3D%2724%27%20rx%3D%276%27%20fill%3D%27%23b4451f%27%2F%3E%3Cpath%20d%3D%27M7%208.5h10v7H7z%27%20fill%3D%27none%27%20stroke%3D%27white%27%20stroke-width%3D%271.6%27%20stroke-linejoin%3D%27round%27%2F%3E%3Ccircle%20cx%3D%2712%27%20cy%3D%2712%27%20r%3D%272%27%20fill%3D%27white%27%2F%3E%3C%2Fsvg%3E") center/24px 24px no-repeat; }
  .local-mobile-menu > summary::after { content:"\203A"; margin-left:auto; font-size:24px; line-height:1; color:var(--muted); }
  .local-workspace main { padding:16px; }
  .topbar { min-height:36px; padding:0 16px; }
  .workspace-hero { flex-direction:column; align-items:stretch; gap:8px; padding:0 0 12px; margin-bottom:12px; }
  .hero h1 { margin-top:3px; font-size:23px; }
  .hero .meta, .hero .lede { margin-top:3px; font-size:13px; }
  .hero .actions { margin-left:0; width:100%; display:grid; grid-template-columns:1fr; gap:6px; }
  .hero .actions .button { justify-content:center; padding:5px 8px; font-size:13px; text-align:center; }
  .term-empty { gap:5px; }
  .term-empty-label::before { width:22px; height:22px; margin-bottom:0; }
  .workspace-layout { grid-template-columns:minmax(0,1fr); gap:14px; }
  /* One row, never a 2x2 block: the tablist scrolls in place when four labels cannot fit. */
  #live-tabs { display:flex; flex-wrap:nowrap; overflow-x:auto; max-width:100%; margin:8px 13px 0; scrollbar-width:none; }
  #live-tabs::-webkit-scrollbar { display:none; }
  .live-tab { flex:0 0 auto; justify-content:center; padding:4px 10px; font-size:13px; white-space:nowrap; }
  .term-host, .term-host:empty, .term-host:empty::before { height:130px !important; }
  .workspace-pane-head { padding:10px 12px; }
  .workspace-view-pane { padding:12px; }
  .workspace-session-bar, .workspace-counts { padding-left:12px; padding-right:12px; }
}
"##;

/// The layout recommendation from `.superpowers/sdd/round36-release/layout-variants.md`: Desktop B
/// (one vertical app flow) + Mobile M2 (compact hero, activity first, thumb-reachable sticky CTA).
/// Only geometry changes; every colour, type and control token stays in [`MACOS_V2`]. It is appended
/// after V2 so its breakpoints win without editing the visual language.
pub(crate) const MACOS_V2_LAYOUT: &str = r##"
/* --- Desktop B: one vertical app flow, not a split ----------------------------------------- */
@media (min-width:901px) {
  /* R10-365: 1080px left the panel at only 54% column utilisation on a 2015px viewport. */
  .local-workspace main { width:100%; max-width:1440px; margin-inline:auto; padding:16px 24px 24px; }
  .workspace-shell { gap:20px; }
  .workspace-hero { display:flex; flex-direction:row; align-items:center; gap:16px; padding:0 0 12px; margin-bottom:14px; }
  .workspace-hero .hero-identity { display:flex; flex-wrap:wrap; align-items:baseline; gap:0 10px; min-width:0; }
  .workspace-hero .eyebrow, .workspace-hero .lede { display:none; }
  .workspace-hero h1 { margin:0; white-space:nowrap; }
  .workspace-hero .meta { margin:0; white-space:nowrap; }
  .workspace-hero .actions { margin-left:auto; flex:0 0 auto; gap:8px; }
  .workspace-hero .actions .btn-secondary { display:none; }
  .workspace-layout { display:grid; grid-template-columns:minmax(0,1fr); gap:20px; align-items:stretch; }
  .workspace-activity { order:1; display:grid; grid-template-columns:minmax(0,1fr) auto; align-content:start; }
  .workspace-live { order:2; }
  /* Counts sit on the card header's right, so the header row is one aligned strip. */
  .workspace-activity > .workspace-pane-head { grid-column:1; grid-row:1; min-height:46px; padding:10px 16px; }
  .workspace-activity > .workspace-counts { grid-column:2; grid-row:1; display:flex; flex-wrap:nowrap; align-items:center; justify-content:flex-end; gap:6px; margin:0; padding:0 16px; border-bottom:1px solid var(--line); }
  .workspace-activity > .workspace-session-bar { grid-column:1 / -1; grid-row:2; display:flex; align-items:center; gap:12px; padding:10px 16px; }
  .workspace-activity .workspace-session-form { grid-template-columns:minmax(0,320px) auto; align-items:center; }
  .workspace-activity .workspace-session-links { margin-left:auto; }
  .workspace-activity > .workspace-note.none { grid-column:1; grid-row:3; }
  /* The machine-work `<p>` is repaired by the parser into sibling h3/p.hint nodes; a selected
     Session is a `<div>` that keeps its own children. Style both, never hide either. */
  .workspace-activity > h3, .workspace-activity > .workspace-session-summary { grid-column:2; grid-row:3; margin:0; align-self:end; }
  .workspace-activity > p.hint { grid-column:2; grid-row:4; margin:0; padding-right:16px; white-space:normal; overflow-wrap:anywhere; }
  .workspace-activity .workspace-session-summary { display:grid; align-content:end; gap:2px; padding:0; border:0; }
  .workspace-activity > .workspace-session-end { grid-column:1 / -1; grid-row:5; justify-self:start; }
  #live-tabs { flex-wrap:nowrap; white-space:nowrap; overflow-x:auto; margin:10px 16px 0; }
  .live-tab { flex:0 0 auto; white-space:nowrap; }
  .workspace-view-pane { padding:12px 16px 16px; }
  .term-host, .term-host:empty, .term-host:empty::before { height:180px !important; min-height:180px !important; }
  .machine-details { margin-top:20px; }
}
/* --- Mobile M2: compact hero, activity first, thumb-reachable primary action --------------- */
@media (max-width:640px) {
  .local-workspace { scroll-padding-bottom:84px; }
  .local-workspace main { padding:12px 16px 84px; }
  .local-mobile-menu { min-height:44px; }
  .local-mobile-menu > summary { min-height:44px; }
  .topbar { min-height:32px; }
  .workspace-shell { gap:12px; }
  .workspace-hero { display:flex; flex-direction:column; gap:5px; padding:0 0 8px; margin-bottom:12px; }
  .workspace-hero .eyebrow, .workspace-hero .lede { display:none; }
  .hero h1 { margin:0; font-size:20px; line-height:1.15; }
  .hero .meta { display:flex; align-items:center; gap:6px; margin:0; font-size:13px; white-space:normal; }
  .hero .meta .chip { flex:0 0 auto; min-height:22px; padding:0 7px; font-size:13px; }
  .hero .actions { position:fixed;left:0;right:0;bottom:0;z-index:30; display:flex; width:auto; margin:0; padding:10px 16px calc(10px + env(safe-area-inset-bottom)); background:var(--mobile-menu-bg); -webkit-backdrop-filter:saturate(180%) blur(18px); backdrop-filter:saturate(180%) blur(18px); border-top:1px solid var(--line); box-shadow:0 -2px 12px rgba(0,0,0,.06); }
  .hero .actions .button.primary { display:flex; width:100%; min-height:38px; align-items:center; justify-content:center; padding:5px 8px; font-size:13px; }
  .hero .actions .btn-secondary { display:none; }
  .hero .actions .button.primary:focus-visible { outline:2px solid var(--focus-ring); outline-offset:-2px; }
  .workspace-layout { grid-template-columns:minmax(0,1fr); gap:12px; }
  .workspace-activity { order:1; display:flex; flex-direction:column; }
  .workspace-live { order:2; }
  .workspace-activity > .workspace-pane-head { order:0; padding:10px 12px; }
  .workspace-activity > .workspace-counts { order:1; display:flex; flex-wrap:nowrap; gap:6px; margin:0; padding:8px 12px; border-bottom:1px solid var(--line); }
  .workspace-activity > .workspace-session-bar { order:2; display:flex; flex-wrap:wrap; align-items:center; gap:8px; padding:9px 12px; }
  .workspace-activity .workspace-session-form { display:flex; flex:1 1 100%; align-items:center; gap:6px; min-width:0; }
  /* The filter keeps its visible label at every width: the select's accessible name and the
     semantic tree both depend on it, and a hidden label is not an acceptable phone compromise. */
  .workspace-activity .workspace-session-form label { flex:1 1 auto; font-size:13px; white-space:nowrap; }
  .workspace-activity .workspace-session-form select { flex:1 1 auto; width:auto; min-width:0; min-height:var(--control-h); }
  .workspace-activity .workspace-session-form button { flex:0 0 auto; min-height:var(--control-h); padding:4px 10px; font-size:13px; }
  .workspace-activity .workspace-session-links { flex:0 1 auto; min-width:0; }
  .workspace-activity > .workspace-note.none, .workspace-activity > h3, .workspace-activity > p.hint, .workspace-activity > .workspace-session-summary { order:3; }
  .workspace-activity > h3, .workspace-activity > .workspace-session-summary h3 { margin:8px 0 0; font-size:13px; }
  /* No ellipsis on the explanation: wrap it so no operator loses the "does not guess an owner" half. */
  .workspace-activity > p.hint, .workspace-activity > .workspace-session-summary p { margin:3px 0 0; font-size:13px; line-height:1.3; white-space:normal; overflow-wrap:anywhere; }
  .workspace-activity > .workspace-session-summary { display:grid; gap:2px; margin:0; padding:0; border:0; }
  .workspace-activity > .workspace-note.none { margin:8px 0 0; }
  .workspace-activity > .workspace-session-end { order:4; align-self:flex-start; min-height:var(--control-h); padding:4px 10px; font-size:13px; }
  /* One scrollable row, with a thin painted thumb as the affordance (never a hidden 2x2 grid). */
  #live-tabs { display:flex; flex-wrap:nowrap; gap:2px; padding:2px; margin:8px 12px 0; overflow-x:auto; overflow-y:hidden; -webkit-overflow-scrolling:touch; scrollbar-width:thin; }
  #live-tabs::-webkit-scrollbar { display:block; height:6px; }
  #live-tabs::-webkit-scrollbar-thumb { background:var(--line-strong); border-radius:var(--radius-pill); }
  .live-tab { flex:0 0 auto; min-height:var(--control-h); padding:4px 10px; white-space:nowrap; font-size:13px; }
  .workspace-view-pane { padding:10px 12px 12px; }
  .term-host, .term-host:empty, .term-host:empty::before { height:112px !important; min-height:112px !important; }
  .term-empty { gap:4px; }
  .term-empty-label::before { width:20px; height:20px; margin-bottom:0; }
  .workspace-live, .machine-details { scroll-margin-bottom:84px; }
}
"##;

/// R10-40 final design: flat sidebar, S5 "White + Soft Card", light terminal, pinned footer and
/// macOS hierarchy. This sheet is appended last so it wins the cascade without deleting the earlier
/// rules that other surfaces and tests still rely on. Dark values are restored inside their own
/// `prefers-color-scheme: dark` block: light is the only authored palette.
pub(crate) const FINAL_S5: &str = r##"
@media (prefers-color-scheme: light) {
  body.local-workspace {
    --bg:var(--s5-bg); --panel:var(--s5-bg); --panel-2:var(--s5-bg); --panel-3:#fafafa; --sidebar:var(--s5-bg);
    /* S5 adaptation: the base sheet's --faint #8b8b90 is 3.39:1 on this white canvas.
       This documented local exception is 4.72:1 and keeps the same quiet hierarchy. */
    --ink:#1d1d1f; --muted:#5d5d63; --faint:#737378;
    --disabled-fg:#737378; --disabled-bg:var(--s5-bg);
    --line:var(--s5-line); --line-strong:#d9d9de; --line-soft:var(--s5-line);
    --card-radius:var(--s5-card-radius);
    --shadow:var(--s5-shadow);
    --accent:#1d1d1f; --accent-hover:#1d1d1f; --accent-solid:#1d1d1f; --accent-fg:#fff;
    --accent-soft:#f5f5f7; --accent-on-soft:#1d1d1f; --focus-ring:#1d1d1f;
    --sidebar-selected:#fff; --nav-hover:rgba(0,0,0,.045);
    --ok:#1a7138; --warn:#7d5800; --danger:#a52a22;
    --term-bg:var(--s5-bg); --term-canvas:var(--s5-bg); --term-ink:#1d1d1f; --term-fg:#1d1d1f;
    --term-muted:#6e6e73; --term-border:var(--s5-line); --term-cta-bg:var(--s5-bg); --term-cta-hover:#f5f5f7;
    --term-cta-border:#d9d9de; --term-green:#1a7f37; --term-red:#c0392b;
    --term-blue:#0b62c4; --term-yellow:#8a5a00; --term-magenta:#8331a0; --term-cyan:#0e7490;
    /* All 16 ANSI roles are >=4.5:1 on #fff (green 5.08, cyan 5.36, magenta 7.21). */
    --term-bright-black:#737378; --term-bright-red:#a52a22; --term-bright-green:#146c34;
    --term-bright-yellow:#7a4b00; --term-bright-blue:#1d4ed8; --term-bright-magenta:#7e22ce;
    --term-bright-cyan:#0e7490; --term-bright-white:#1d1d1f;
    background:#fff;
  }
}
@media (prefers-color-scheme: dark) {
  body.local-workspace {
    /* The S5 dark contract (design-system-s5.md §1): the same ink and hierarchy as light, only
       the colour values and the shadow change. */
    --bg:#121214; --panel:#1c1c1f; --panel-2:#3a3a3c; --panel-3:#333335; --sidebar:#121214;
    --ink:#f5f5f7; --muted:#a8a8ad; --faint:#8e8e94;
    --disabled-fg:#aaaab0; --disabled-bg:#3a3a3c;
    --line:#343438; --line-strong:#48484e; --line-soft:#343438;
    /* The S5 source tokens are authored for dark as well: `:root` carries the light literals, and
       without these the dark layer inherits `--s5-bg:#fff` and the light card inset. */
    --s5-bg:#121214; --s5-line:#343438;
    --s5-shadow:0 8px 30px rgba(0,0,0,.32), 0 2px 8px rgba(0,0,0,.28), inset 0 1px 0 rgba(255,255,255,.06);
    /* Radius is not a colour: the contract keeps it identical in both schemes. */
    --card-radius:var(--s5-card-radius);
    --radius:var(--s5-card-radius);
    --shadow:var(--s5-shadow);
    --accent:#f5f5f7; --accent-hover:#4a4a4c; --accent-solid:#3a3a3c; --accent-fg:#f5f5f7;
    --accent-soft:#3a3a3c; --accent-on-soft:#f5f5f7; --focus-ring:#f5f5f7;
    --sidebar-selected:#3a3a3c; --sidebar-focus:#f5f5f7; --nav-hover:rgba(255,255,255,.06);
    --ok:#5bd68f; --warn:#e0b357; --danger:#ff7a6e;
    --term-bg:#121214; --term-canvas:#121214; --term-ink:#f5f5f7; --term-fg:#f5f5f7;
    /* panel-terminal.js reads --term-selection for xterm; the contract's dark value is blue ink,
       not A3's terracotta. */
    --term-selection:rgba(125,184,255,.22);
    --term-muted:#a1a1a6; --term-border:#343438; --term-cta-bg:#3a3a3c; --term-cta-hover:#48484a;
    --term-cta-border:#48484e; --term-green:#5bd68f; --term-red:#ff7a6e;
    --term-blue:#7db8ff; --term-yellow:#e0b357; --term-magenta:#d2a8ff; --term-cyan:#56d4dd;
    --term-black:#a1a1a6; --term-white:#f5f5f7;
    /* Bright roles also meet 4.5:1 on the dark #121214 canvas. */
    --term-bright-black:#a1a1a6; --term-bright-red:#ff7b72; --term-bright-green:#7ee787;
    --term-bright-yellow:#f2cc60; --term-bright-blue:#7db8ff; --term-bright-magenta:#c084fc;
    --term-bright-cyan:#22d3ee; --term-bright-white:#f5f5f7;
  }
}
/* Flat sidebar: identity is a card, not a link; the four views are the only navigation. */
.final-machine-card { margin:0 0 18px; padding:16px; border:1px solid var(--line); border-radius:10px; background:var(--panel); box-shadow:var(--shadow); }
.final-machine-card .card-title { margin:0 0 6px; font-size:13px; font-weight:650; }
.final-machine-card .card-running { display:flex; align-items:center; gap:6px; margin:0 0 5px; color:var(--ok); font-size:13px; font-weight:600; }
.final-machine-card .card-running::before { content:''; width:8px; height:8px; border-radius:50%; background:var(--ok); }
.final-machine-card .card-version { display:inline-block; padding:2px 7px; border-radius:9px; background:var(--accent-soft); color:var(--accent-on-soft); font-size:13px; font-weight:600; }
.final-machine-card .card-scope { margin:5px 0 0; color:var(--muted); font-size:13px; }
.final-nav { display:flex; flex-direction:column; gap:2px; }
.final-nav a { display:flex; align-items:center; gap:10px; min-height:34px; padding:0 10px; border-radius:8px; color:var(--muted); font-size:13px; font-weight:500; text-decoration:none; }
.final-nav a:hover { background:var(--nav-hover); color:var(--ink); }
.route-nav { gap:2px; }
.final-nav a[aria-current="page"] { position:relative; background:var(--panel); border:1px solid var(--ink); color:var(--ink); font-weight:600; box-shadow:0 1px 2px rgba(0,0,0,.06); }
.final-nav a[aria-current="page"]::before { content:''; position:absolute; left:0; top:7px; bottom:7px; width:2px; border-radius:2px; background:var(--ink); }
.final-copy { display:block; width:100%; min-height:32px; margin:12px 0 0; padding:6px 10px; border:0; border-top:1px solid var(--line); background:transparent; color:var(--muted); font-size:13px; text-align:left; cursor:pointer; }
.final-copy:hover { color:var(--ink); }
/* One page head, one primary action; no repeated runtime metadata. */
.final-head { justify-content:space-between; }
.final-head h1 { margin:0; font-size:22px; font-weight:650; letter-spacing:-.02em; }
.final-head .head-meta { display:flex; align-items:center; gap:8px; }
.final-pill { display:inline-flex; align-items:center; gap:6px; padding:3px 9px; border:1px solid var(--line); border-radius:11px; color:var(--muted); font-size:13px; }
.final-pill .dot { width:7px; height:7px; border-radius:50%; background:var(--ok); }
.final-view { display:grid; gap:14px; max-width:980px; }
.final-view[hidden] { display:none !important; }
.final-card { min-width:0; padding:18px; border:1px solid var(--line); border-radius:var(--card-radius); background:var(--panel); box-shadow:var(--shadow); }
.final-card > h2, .final-card > h3 { margin:0 0 8px; font-size:15px; font-weight:650; }
.final-card > p { margin:0 0 8px; color:var(--muted); font-size:13px; }
.final-strip { display:grid; grid-template-columns:repeat(4,minmax(0,1fr)); gap:10px; }
.final-stat { padding:12px 14px; border:1px solid var(--line); border-radius:var(--card-radius); background:var(--panel); box-shadow:var(--shadow); }
.final-stat .label { margin:0 0 4px; color:var(--muted); font-size:12px; }
.final-stat .value { margin:0; color:var(--ink); font-size:16px; font-weight:650; overflow-wrap:anywhere; }
.final-attention { display:grid; gap:8px; }
.final-attention-row { display:flex; align-items:center; justify-content:space-between; gap:10px; padding:10px 0; border-bottom:1px solid var(--line-soft); font-size:13px; }
.final-attention-row:last-child { border-bottom:0; }
.final-empty { display:grid; justify-items:center; gap:7px; padding:20px 12px; text-align:center; }
/* One readable sentence and at most one action carry an empty state. A bare bordered square read
   as an unchecked checkbox, so no decorative glyph is painted at all. */
.final-empty p { max-width:34em; margin:0; color:var(--muted); font-size:13px; line-height:1.45; }
.final-btn, .local-workspace .final-btn { min-height:32px; padding:6px 14px; border:1px solid var(--ink); border-radius:9px; background:var(--ink); color:var(--panel); font-size:13px; font-weight:600; text-decoration:none; cursor:pointer; }
.final-btn.secondary, .local-workspace .final-btn.secondary { background:var(--panel); border-color:var(--line-strong); color:var(--ink); }
.final-link { color:var(--accent); font-size:13px; text-decoration:none; }
/* Work: master-detail with one protagonist. */
.final-master-detail { display:grid; grid-template-columns:300px minmax(0,1fr); align-items:start; gap:14px; }
.final-master-detail > * { min-width:0; }
/* Work's master column is a two-column grid; the event list must own a full row, otherwise a long
   session summary in the adjacent cell stretches the rows and the list clips even when short. */
.final-master-detail .workspace-event-scroll { grid-column:1 / -1; }
.final-detail { padding:18px; border:1px solid var(--line); border-radius:var(--card-radius); background:var(--panel); box-shadow:var(--shadow); }
.final-detail .crumb { margin:0 0 6px; color:var(--muted); font-size:13px; }
/* Live: one full-width tool, a light terminal and a compact session rail. */
.final-live .workspace-live { border:0; background:transparent; box-shadow:none; }
.final-live .term-surface { padding:0; border:1px solid var(--term-border); border-radius:var(--card-radius); background:var(--term-bg); box-shadow:var(--shadow); overflow:hidden; }
.final-live .term-host { height:186px !important; min-height:186px !important; border:0 !important; border-radius:0; padding:12px; background:var(--term-bg); color:var(--term-ink); }
.final-live .term-host:empty { height:186px !important; }
.final-live .term-host:empty::before { content:none; }
.final-live .term-empty-label { color:var(--term-fg); font-size:13px; }
.final-live .term-empty-label::before { filter:none; }
.final-live .term-empty-hint { color:var(--term-muted); }
.final-live .term-empty-cta { background:var(--term-cta-bg); border-color:var(--term-cta-border); color:var(--term-ink); }
.final-live .xterm, .final-live .xterm-viewport, .final-live .xterm-screen { background:var(--term-bg) !important; color:var(--term-ink) !important; }
/* xterm's DOM renderer emits `.xterm-fg-N` (0-7 normal, 8-15 bright); the old
   name-based overrides matched nothing, so these rules now use the theme's AA tokens. */
.final-live .xterm .xterm-fg-1 { color:var(--term-red) !important; }
.final-live .xterm .xterm-fg-2 { color:var(--term-green) !important; }
.final-live .xterm .xterm-fg-3 { color:var(--term-yellow) !important; }
.final-live .xterm .xterm-fg-4 { color:var(--term-blue) !important; }
.final-live .xterm .xterm-fg-5 { color:var(--term-magenta) !important; }
.final-live .xterm .xterm-fg-6 { color:var(--term-cyan) !important; }
.final-live .xterm .xterm-fg-7 { color:var(--term-muted) !important; }
.final-live .xterm .xterm-fg-8 { color:var(--term-bright-black) !important; }
.final-live .xterm .xterm-fg-9 { color:var(--term-bright-red) !important; }
.final-live .xterm .xterm-fg-10 { color:var(--term-bright-green) !important; }
.final-live .xterm .xterm-fg-11 { color:var(--term-bright-yellow) !important; }
.final-live .xterm .xterm-fg-12 { color:var(--term-bright-blue) !important; }
.final-live .xterm .xterm-fg-13 { color:var(--term-bright-magenta) !important; }
.final-live .xterm .xterm-fg-14 { color:var(--term-bright-cyan) !important; }
.final-live .xterm .xterm-fg-15 { color:var(--term-bright-white) !important; }
.final-session-rail { display:flex; flex-wrap:wrap; gap:8px; min-height:32px; padding:8px 10px; border:1px solid var(--line); border-radius:var(--card-radius); background:var(--panel); box-shadow:var(--shadow); }
.final-session-rail .rail-item { display:inline-flex; align-items:center; gap:6px; min-height:32px; padding:4px 10px; border:1px solid var(--line); border-radius:8px; color:var(--muted); font-size:13px; text-decoration:none; }
.final-session-rail .rail-item .dot { width:7px; height:7px; border-radius:50%; background:var(--ok); }
.final-term-tools { display:flex; flex-wrap:wrap; align-items:center; gap:8px; }
.final-term-tools .term-serial-fields { display:flex; flex-wrap:wrap; gap:8px; }
/* Machine: grouped rows with disclosure, macOS System Settings style. */
.final-settings { border:1px solid var(--line); border-radius:var(--card-radius); background:var(--panel); box-shadow:var(--shadow); overflow:hidden; }
.final-settings > .local-nav-label { margin:14px 14px 6px; }
.settings-row { border-top:1px solid var(--line-soft); }
.settings-row:first-of-type { border-top:0; }
.settings-row > summary { display:grid; grid-template-columns:30px minmax(0,1fr) auto 18px; align-items:center; gap:11px; min-height:58px; padding:10px 14px; list-style:none; cursor:pointer; }
.settings-row > summary::-webkit-details-marker { display:none; }
.settings-row > summary .row-icon { display:grid; place-items:center; width:30px; height:30px; border-radius:7px; background:var(--accent-soft); }
.settings-row > summary .row-title { min-width:0; font-size:13px; font-weight:650; }
.settings-row > summary .row-title small { display:block; overflow:hidden; color:var(--muted); font-size:13px; font-weight:400; text-overflow:ellipsis; white-space:nowrap; }
.settings-row > summary .chevron { color:var(--faint); font-size:20px; transition:transform .15s ease; }
.settings-row[open] > summary { background:var(--panel-2); }
.settings-row[open] > summary .chevron { transform:rotate(90deg); }
.settings-row-body { padding:4px 14px 15px 55px; border-top:1px solid var(--line-soft); }
.settings-row-body .machine-detail-grid { display:grid; gap:12px; }
.settings-row-body .machine-detail-section { padding:0; border:0; }
/* Mobile: bottom 4-tab bar, 12px floor, 32px targets, no overflow. */
.final-mobile-summary { display:none; }
.local-tabbar { display:none; }
@media (max-width:700px) {
  body.local-workspace { overflow-x:hidden; }
  .local-sidebar { display:none; }
  .local-mobile-menu { display:block; }
  .final-mobile-summary { position:sticky; top:0; z-index:20; display:flex; align-items:center; flex-wrap:wrap; gap:8px; min-height:56px; padding:8px 16px; border-bottom:1px solid var(--line); background:var(--panel); }
  .final-mobile-summary svg { width:26px; height:26px; flex:none; }
  /* Every chip label must stay inside its reachable bounds: ellipsis hides text from the
     keyboard/scroll audit, so these wrap instead of clipping. */
  .final-mobile-summary .name { flex:1 1 auto; min-width:0; overflow-wrap:anywhere; font-size:13px; font-weight:600; }
  .final-mobile-summary .card-version { flex:0 1 auto; min-width:0; overflow-wrap:anywhere; font-size:13px; }
  .final-mobile-summary .card-scope { flex:0 1 auto; min-width:0; overflow-wrap:anywhere; font-size:13px; }
  .local-workspace main { padding-bottom:96px; font-size:13px; }
  .final-head h1 { font-size:19px; }
  .final-strip { grid-template-columns:repeat(2,minmax(0,1fr)); }
  .final-master-detail { grid-template-columns:minmax(0,1fr); }
  .final-card, .final-detail { padding:14px; }
  .final-attention-row { flex-wrap:wrap; }
  .local-tabbar { position:fixed; right:0; bottom:0; left:0; z-index:30; display:grid; grid-template-columns:repeat(4,1fr); min-height:calc(64px + env(safe-area-inset-bottom,0px)); padding-bottom:env(safe-area-inset-bottom,0px); border-top:1px solid var(--line); background:var(--panel); }
  .local-tabbar a { display:grid; place-items:center; gap:2px; min-height:64px; border-radius:8px; color:var(--muted); font-size:13px; text-decoration:none; }
  .local-tabbar a .tab-icon { font-size:18px; line-height:1; }
  .local-tabbar a[aria-current="page"] { background:var(--accent-soft); color:var(--accent-on-soft); font-weight:600; }
  .settings-row > summary { grid-template-columns:30px minmax(0,1fr) 18px; min-height:54px; padding:9px 11px; }
  .settings-row > summary .row-status { display:none; }
  .settings-row-body { padding:4px 11px 14px 11px; }
  .final-live .term-host, .final-live .term-host:empty { height:124px !important; min-height:124px !important; }
}
@media (prefers-reduced-motion:reduce) { .settings-row > summary .chevron { transition:none; } }
"##;

/// S5 "White + Soft Card" light layer for the device's own pages.
///
/// A3 is still the canonical sheet (`summrise_ui::TOKENS`); this block is appended after every A3
/// layer and re-declares only the *public* custom properties, so each component moves to S5 by
/// reading the names it already reads - no layout, component structure or business logic changes.
/// The values are the shipped console overlay (`device/console-page/web/src/s5-tokens.css`), which is
/// the S5 contract's console-side implementation; scoping them to the workspace body leaves the
/// dark block above and any non-workspace surface byte-identical. Light only: the block is scoped
/// to `prefers-color-scheme: light`, so it never re-declares a token in the dark scheme (whose
/// terminal canvas needs its own ink); the single-light contract still forbids authoring a
/// second scheme here.
pub(crate) const S5_DEVICE: &str = r##"
@media (prefers-color-scheme: light) {
body.local-workspace {
  /* Surfaces: pure white ground, white cards, no grey panels. */
  --bg:#ffffff; --surface-solid:#ffffff; --panel:#ffffff;
  --panel-2:color-mix(in srgb, var(--ink) 3%, #ffffff);
  --panel-3:color-mix(in srgb, var(--ink) 5%, #ffffff);
  --sidebar:#ffffff; --surface:var(--panel); --surface-chip:var(--panel-3);
  --surface-recessed:#ffffff;
  /* Text and hairlines: ink + semantic greys only. */
  --ink:#1d1d1f; --muted:#6e6e73; --faint:#6e6e73;
  --line:#ececf0; --line-soft:#ececf0; --line-strong:#8b8b90;
  /* Ink primary / white secondary buttons; neutral washes instead of terracotta. */
  --accent:#1d1d1f; --accent-solid:#1d1d1f; --accent-hover:#000000;
  --accent-fg:#ffffff; --accent-soft:#f2f2f5; --accent-on-soft:#1d1d1f;
  --sidebar-ink:#1d1d1f; --sidebar-muted:#6e6e73;
  --sidebar-selected:#ffffff; --sidebar-focus:#1d1d1f;
  /* Semantic status colours: the only non-ink accents on the page. */
  --ok:#1a7138; --warn:#7d5800; --danger:#c0392b;
  --focus-ring:#1d1d1f;
  /* One soft neutral ambient shadow, 20px cards and a white terminal. */
  --shadow:0 8px 30px rgba(17,17,26,.06), 0 2px 8px rgba(17,17,26,.04), inset 0 1px 0 rgba(255,255,255,.9);
  --shadow-pop:var(--shadow); --shadow-2:var(--shadow); --elev-2:var(--shadow);
  --radius:20px;
  --term-canvas:#ffffff; --term-selection:rgba(11,98,196,.14);
  --scrim:color-mix(in srgb, #1d1d1f 36%, transparent);
}
}
"##;

/// The S5 component deltas the token layer cannot express. The panel is the surface that renders
/// these components, so only its sheet appends this block; the Activity document keeps the token
/// layer alone and inherits the same colours.
pub(crate) const S5_DEVICE_COMPONENTS: &str = r##"
/* S5 component deltas the token layer cannot express. */
.local-workspace .card { box-shadow: var(--shadow); }
.local-workspace .term-host { background: var(--term-canvas); }
.local-workspace :focus-visible { outline-color: var(--focus-ring); }
/* The light layer's --muted (#6e6e73) on the A3 segment track (#ebebee) is 4.26:1, below AA.
   The tab strip already intends --panel-2 (panel_workspace.rs), which is 4.78:1 under the S5
   tokens. Light only: the dark scheme keeps its #1f1f21 track, where --muted is 6.40:1. */
@media (prefers-color-scheme: light) {
  .local-workspace #live-tabs { background: var(--panel-2); }
}
"##;

/// P1: a mobile master-detail sheet, restrained micro-interactions and dark polish. Kept as a
/// separate cascade layer so P0's measured light tokens remain untouched.
pub(crate) const FINAL_P1: &str = r##"
.final-btn, .final-btn.secondary, .final-session-rail .rail-item, .settings-row > summary {
  transition:background-color .15s ease, border-color .15s ease, box-shadow .15s ease;
}
.final-btn:hover { box-shadow:0 4px 14px rgba(17,17,26,.12); }
.final-btn.secondary:hover { background:var(--accent-soft); }
/* P8: the update check is a real request; the busy state is visible and the control cannot
   start a second one. Keep the disabled paint explicit (not opacity) so the text keeps its
   measured contrast. */
#update-now[disabled] { background:var(--disabled-bg); color:var(--disabled-fg); border-color:var(--line); cursor:progress; }
/* A disabled control's reason is for assistive tech only: no layout, no second visual cue. */
.p2-reason { position:absolute; width:1px; height:1px; padding:0; margin:-1px; overflow:hidden; clip:rect(0,0,0,0); white-space:nowrap; border:0; }
/* One New terminal action at a time: the empty canvas owns it until a session attaches. */
.term-panel-body:has(.term-host:empty) #term-pty { display:none; }
/* The footer link is a real 32px target; its 12px text size is inherited, not changed. */
.statusbar .status-link { display:inline-flex; align-items:center; min-height:32px; padding:0 6px; }
.final-nav a:focus-visible, .local-tabbar a:focus-visible {
  outline:2px solid var(--focus-ring); outline-offset:-2px;
}
.final-detail .sheet-back { display:none; }
@media (prefers-color-scheme: dark) {
  /* Only the filled CTA keeps a different paint in dark; the other rules already read tokens. */
  .final-btn, .local-workspace .final-btn { background:var(--panel-2); border-color:var(--panel-2); color:var(--ink); }
  .local-nav a[data-machine-view="overview"] .local-nav-icon { background-image:url("data:image/svg+xml,%3Csvg%20xmlns%3D%27http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%27%20width%3D%2716%27%20height%3D%2716%27%20viewBox%3D%270%200%2016%2016%27%20fill%3D%27none%27%20stroke%3D%27%23f5f5f7%27%20stroke-width%3D%271.5%27%20stroke-linecap%3D%27round%27%20stroke-linejoin%3D%27round%27%3E%3Ccircle%20cx%3D%278%27%20cy%3D%278%27%20r%3D%275.2%27%2F%3E%3Cpath%20d%3D%27M8%202.8v10.4M2.8%208h10.4%27%2F%3E%3C%2Fsvg%3E"); }
  .local-nav a[data-machine-view="work"] .local-nav-icon { background-image:url("data:image/svg+xml,%3Csvg%20xmlns%3D%27http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%27%20width%3D%2716%27%20height%3D%2716%27%20viewBox%3D%270%200%2016%2016%27%20fill%3D%27none%27%20stroke%3D%27%23f5f5f7%27%20stroke-width%3D%271.5%27%20stroke-linecap%3D%27round%27%20stroke-linejoin%3D%27round%27%3E%3Crect%20x%3D%272.5%27%20y%3D%273.5%27%20width%3D%2711%27%20height%3D%279%27%20rx%3D%271.6%27%2F%3E%3Cpath%20d%3D%27M5.5%203.5V2.8h5v.7M2.5%207.5h11%27%2F%3E%3C%2Fsvg%3E"); }
  .local-nav a[data-machine-view="live"] .local-nav-icon { background-image:url("data:image/svg+xml,%3Csvg%20xmlns%3D%27http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%27%20width%3D%2716%27%20height%3D%2716%27%20viewBox%3D%270%200%2016%2016%27%20fill%3D%27none%27%20stroke%3D%27%23f5f5f7%27%20stroke-width%3D%271.5%27%20stroke-linecap%3D%27round%27%20stroke-linejoin%3D%27round%27%3E%3Crect%20x%3D%272%27%20y%3D%272.5%27%20width%3D%2712%27%20height%3D%2711%27%20rx%3D%271.6%27%2F%3E%3Cpath%20d%3D%27M5%206.5l2%201.8-2%201.8M8.5%2010.2h2.7%27%2F%3E%3C%2Fsvg%3E"); }
  .local-nav a[data-machine-view="machine"] .local-nav-icon { background-image:url("data:image/svg+xml,%3Csvg%20xmlns%3D%27http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%27%20width%3D%2716%27%20height%3D%2716%27%20viewBox%3D%270%200%2016%2016%27%20fill%3D%27none%27%20stroke%3D%27%23f5f5f7%27%20stroke-width%3D%271.5%27%20stroke-linecap%3D%27round%27%20stroke-linejoin%3D%27round%27%3E%3Crect%20x%3D%272.5%27%20y%3D%272.5%27%20width%3D%2711%27%20height%3D%274.5%27%20rx%3D%271.2%27%2F%3E%3Crect%20x%3D%272.5%27%20y%3D%279%27%20width%3D%2711%27%20height%3D%274.5%27%20rx%3D%271.2%27%2F%3E%3Cpath%20d%3D%27M5%204.8h.01M5%2011.2h.01%27%2F%3E%3C%2Fsvg%3E"); }
}
@media (max-width:700px) {
  .final-master-detail.sheet-open > .final-detail {
    position:fixed; inset:auto 0 0; z-index:40; max-height:78vh; overflow:auto;
    border-radius:20px 20px 0 0; padding-bottom:calc(96px + env(safe-area-inset-bottom,0px));
    box-shadow:0 -8px 30px rgba(17,17,26,.12);
  }
  .final-master-detail.sheet-open > .final-detail .sheet-back {
    display:inline-flex; align-items:center; min-height:32px; margin:0 0 10px;
    padding:4px 10px; border:1px solid var(--line-strong); border-radius:9px;
    background:var(--panel); color:var(--ink); font-size:13px; cursor:pointer;
  }
}
@media (prefers-reduced-motion:reduce) {
  .final-btn, .final-btn.secondary, .final-session-rail .rail-item, .settings-row > summary { transition:none; }
}
/* R10-365: one rail, four destinations. The brand is decoration in the top bar; no machine card and
   no second "Workspace views" nav repeat the rail or the single status strip. */
.local-brand-mark { display:inline-flex; align-items:center; margin-right:10px; }
.local-brand-mark svg { width:22px; height:22px; border-radius:5px; }
.final-head .head-meta { flex-wrap:wrap; }
.head-machine { min-height:32px; display:inline-flex; align-items:center; white-space:nowrap; }
.local-nav a[data-machine-view="activity"] .local-nav-icon { background-image:url("data:image/svg+xml,%3Csvg%20xmlns%3D%27http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%27%20width%3D%2716%27%20height%3D%2716%27%20viewBox%3D%270%200%2016%2016%27%20fill%3D%27none%27%20stroke%3D%27%231d1d1f%27%20stroke-width%3D%271.5%27%20stroke-linecap%3D%27round%27%20stroke-linejoin%3D%27round%27%3E%3Ccircle%20cx%3D%278%27%20cy%3D%278%27%20r%3D%275.2%27%2F%3E%3Cpath%20d%3D%27M8%204.8v3.4l2.3%201.4%27%2F%3E%3C%2Fsvg%3E"); }
.final-chip { display:inline-flex; align-items:center; min-height:40px; padding:4px 10px; border:1px solid var(--line-strong); border-radius:9px; color:var(--accent); font-size:13px; text-decoration:none; }
/* The Console tile's link is a real control, not a 92x18 text run. */
.final-stat .value a { display:inline-flex; align-items:center; min-height:32px; }
/* An ID rule above set cursor:pointer on the disabled Close button; specificity must win here. */
#term-close:disabled, button:disabled { cursor:not-allowed; }
.workspace-session-link { min-height:40px; display:inline-flex; align-items:center; }
.local-nav a { min-height:40px; }
.final-running-list, .timeline-recent { list-style:none; min-width:0; margin:0 0 8px; padding:0; display:grid; gap:6px; }
.final-running-list li { display:grid; grid-template-columns:auto minmax(0,1fr); gap:8px; min-width:0; font-size:13px; }
.final-running-list time, .timeline-recent time { color:var(--muted); font-variant-numeric:tabular-nums; }
.final-running-list span, .timeline-recent span { min-width:0; overflow-wrap:anywhere; }
.timeline-recent-row { display:grid; grid-template-columns:auto auto minmax(0,1fr); gap:8px; min-width:0; align-items:baseline; font-size:13px; }
/* Wide-viewport repro (2015/1920): an `auto` meta column took max-content and squeezed the pane
   head to one character per line. Bound that column and give every grid child a real minimum. */
@media (min-width:701px) {
  .final-master-detail { grid-template-columns:minmax(280px,320px) minmax(0,1fr); }
  .workspace-activity { grid-template-columns:minmax(0,1fr) minmax(0,16rem); min-width:0; }
  .workspace-activity > * { min-width:0; }
  .workspace-activity .workspace-pane-head h2 { overflow-wrap:anywhere; }
  .workspace-activity .workspace-counts, .workspace-activity .workspace-session-links { flex-wrap:wrap; min-width:0; }
  /* The empty state gets the full pane, not a 99px meta column with four orphaned lines. */
  .workspace-activity > #workspace-empty, .workspace-activity > #workspace-unreadable { grid-column:1 / -1; }
  .ops-empty { min-width:18rem; }
  .final-master-detail .ops-artifacts, .final-master-detail .final-detail { min-width:0; }
  .final-view { max-width:1200px; }
}
/* The shared UI sheet turns the rail into a 72px icon column at 701-1000px, which collapses every
   label to a 1px clipped box. This surface needs readable destinations at 768/900/1024, so keep
   the full rail there. (device/ui/src/lib.rs is outside this lane's write scope.) */
@media (min-width:701px) and (max-width:1000px) {
  body.local-workspace { grid-template-columns:232px minmax(0,1fr); }
  .local-sidebar .local-brand-name, .local-sidebar .local-nav-text, .local-sidebar .local-nav-label, .local-sidebar .local-scope { position:static; width:auto; height:auto; overflow:visible; clip-path:none; }
  .local-nav a { justify-content:flex-start; padding:0 10px; }
  .local-brand { justify-content:flex-start; }
  .final-live, .workspace-live, .workspace-pane-head, #terminal-pane { min-width:0; max-width:100%; }
}
"##;

/// R10-259: phone widths get ONE bottom app bar, not a status strip stacked on a tab bar. The
/// strip's facts already live in the top summary (scope, version) and in the Machine tab, so it is
/// hidden at phone widths; the four tabs keep their labels but lose the single-letter decoration.
/// The scroll column compensates for the one bar plus the safe area, so the last control — the
/// "Open Live view" button in "What's running now" — is fully tappable instead of sitting under a
/// fixed layer. Desktop keeps its footer and sidebar untouched: every rule here is phone-only.
pub(crate) const FINAL_PHONE_APP_BAR: &str = r##"
@media (max-width:700px) {
  .statusbar { display:none; }
  /* R10-365: the four Overview tiles are the landing's primary facts and stay visible on a phone.
     The old suppression existed only because the bar used to be fixed; it is a flex sibling now. */
  /* The bar is the last flex child, not a fixed sheet: the scrolling column ends ABOVE it, so no
     control can sit under it at any phone height. Order moves it after the column in the DOM's
     flex flow; the menu and summary keep their sticky gutter at the top. */
  /* A jump or a programmatic scroll inside the column must land a full bar-height above the
     bottom tab bar, not flush with the scroller's clipped edge. */
  .local-workspace-body { order:1; scroll-padding-bottom:calc(80px + env(safe-area-inset-bottom,0px)); }
  .local-tabbar { order:2; position:static; right:auto; bottom:auto; left:auto; flex:0 0 auto;
    min-height:calc(56px + env(safe-area-inset-bottom,0px)); padding-bottom:env(safe-area-inset-bottom,0px); }
  .local-tabbar a { min-height:56px; gap:0; }
  /* The label is the control's accessible name; the letter beside it adds no meaning. */
  .local-tabbar a .tab-icon { display:none; }
  /* Keep a bar-height of clearance after the last card. The scroller ends where the bar begins,
     so a control that sits flush with that edge reads as clipped even though it can be scrolled. */
  .local-workspace main { padding-bottom:calc(72px + env(safe-area-inset-bottom,0px)); }
  /* Keep the top summary to two tight rows: at a 778px-high phone the last CTA would otherwise
     land on the bar's top edge, and a tap there would be stolen by a tab. */
  .final-mobile-summary { min-height:44px; padding:4px 16px; gap:4px 8px; }
  /* Keep the menu chevron inside its gutter instead of riding the right edge. */
  .local-mobile-menu > summary::after { margin-right:8px; }
  /* A closed disclosure must not leave its route links laid out under the sticky page header:
     Chromium keeps a closed <details> child's box, so these two 358x32 links read as
     visible-but-occluded to hit testing even though no tap can ever reach them. Hide the nav until
     the menu is open; opening it still shows both links fully hittable above the header. */
  .local-mobile-menu:not([open]) > nav { display:none; }
  /* Overview's rows stack into one column so a long summary never clips at 390. */
  .final-running-list li, .timeline-recent-row { grid-template-columns:minmax(0,1fr); gap:2px; }
  .final-stat .value { font-size:14px; }
  .final-strip { gap:8px; }
  .final-stat { padding:10px; }
  /* A deep-linked details section clears the sticky top bar on a phone. */
  #machine-details, #enroll-form { scroll-margin-top:calc(104px + env(safe-area-inset-top,0px)); }
  /* Real touch targets at phone width, including the disclosure and the filter submit. The scoped
     selector matches the base `.local-workspace .final-btn` rule so specificity, not source order,
     lets the phone layer win; the S5 ink paint is untouched and desktop keeps its 32px density. */
  .final-btn, .local-workspace .final-btn, .ops-mode, .local-mobile-menu nav a, .workspace-session-form button { min-height:44px; }
  .local-mobile-menu nav a { display:flex; align-items:center; }
  .workspace-session-link, .workspace-note a, .final-link, .final-chip, .local-nav a { min-height:40px; display:inline-flex; align-items:center; }
  #enroll-force, #enroll-plaintext { min-width:40px; min-height:40px; }
  .final-stat .value a { min-height:44px; }
  /* 320px live view: the terminal shell must never be wider than its padded column. */
  .final-live, .workspace-live, .workspace-pane-head, #terminal-pane, .final-view { min-width:0; max-width:100%; }
  /* A copyable token command scrolls as one line instead of wrapping mid-path. */
  #local-token-command, #local-token-command * { white-space:nowrap; overflow-x:auto; }
}
"##;

/// M0-T6 device/console parity (AI Ops UI §2/§3/§6/§11). This sheet is last so it cannot be
/// overridden by the legacy surface: one status strip, typed cards, one artifacts pane and the
/// closed E1–E7 empty states. It reuses the pinned tokens and never introduces a new accent colour.
pub(crate) const OPS_PARITY: &str = r##"
  .ops-status { display:grid; gap:var(--sp-2); margin:0 0 var(--sp-4); padding:var(--sp-3) var(--sp-4); border:1px solid var(--line); border-radius:var(--radius); background:var(--panel); }
  .ops-status-identity { display:flex; flex-wrap:wrap; align-items:baseline; gap:var(--sp-1) var(--sp-2); min-width:0; }
  .ops-status-machine { font-weight:var(--fw-semi); overflow-wrap:anywhere; }
  .ops-status-health { display:inline-flex; align-items:center; gap:var(--sp-1); color:var(--muted); }
  .ops-status-health::before { content:''; width:7px; height:7px; border-radius:50%; background:var(--ok); }
  .ops-status-attention { color:var(--ink); font-weight:var(--fw-semi); }
  .ops-status-right { display:flex; flex-wrap:wrap; align-items:center; gap:var(--sp-2); min-width:0; }
  .ops-modes { display:inline-flex; gap:var(--sp-1); padding:var(--sp-1); border-radius:var(--radius-sm2); background:var(--panel-2); }
  .ops-mode { min-height:32px; padding:var(--sp-1) var(--sp-2); border:1px solid transparent; border-radius:var(--radius-sm2); background:transparent; color:var(--muted); font:inherit; font-size:13px; cursor:pointer; }
  .ops-mode[aria-pressed="true"] { background:var(--panel); border-color:var(--line); color:var(--accent); }
  .ops-timeline { display:grid; gap:var(--sp-2); margin:0; padding:0; list-style:none; min-width:0; }
  .ops-card { display:grid; grid-template-columns:auto minmax(0,1fr) auto; gap:var(--sp-1) var(--sp-3); align-items:baseline; padding:var(--sp-3) var(--sp-4); border:1px solid var(--line); border-radius:var(--radius); background:var(--panel); min-width:0; }
  .ops-card-summary { min-width:0; overflow-wrap:anywhere; }
  .ops-card-frame { color:var(--accent); text-decoration:none; }
  .final-master-detail .ops-artifacts { grid-column:1 / -1; }
  .ops-artifacts { display:grid; gap:var(--sp-2); margin:var(--sp-4) 0 0; padding:var(--sp-4); border:1px solid var(--line); border-radius:var(--radius); background:var(--panel); min-width:0; }
  .ops-artifacts h2 { margin:0; font-size:var(--fs-lg); }
  .ops-artifact-links { display:flex; flex-wrap:wrap; gap:var(--sp-2); margin:0; padding:0; list-style:none; }
  .ops-empty { display:grid; justify-items:center; gap:var(--sp-2); padding:var(--sp-5) var(--sp-4); text-align:center; }
  .ops-empty p { max-width:34em; margin:0; color:var(--muted); }
  .local-nav a[data-active-view="true"], .local-tabbar a[data-active-view="true"] { background:var(--accent-soft); color:var(--accent-on-soft); font-weight:var(--fw-semi); }
  @media (max-width:700px) {
    .ops-status { padding:var(--sp-2) var(--sp-3); }
    .ops-artifacts { margin-top:var(--sp-3); padding:var(--sp-3); }
  }
"##;

/// Canonical UI prefix, shared device presentation, this surface's components, V2 tokens, then
/// the recommended layout and the final layers. Cascade order is part of the contract: every
/// override must come last.
pub(crate) fn style_sheet() -> String {
    let base = format!("{COMPONENTS}{}", panel_workspace::WORKSPACE_COMPONENTS);
    summrise_ui::style(&format!(
        "{base}{MACOS_V2}{MACOS_V2_LAYOUT}{FINAL_S5}{FINAL_P1}{OPS_PARITY}{S5_DEVICE}{S5_DEVICE_COMPONENTS}{FINAL_PHONE_APP_BAR}"
    ))
}
