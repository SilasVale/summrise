//! The device's own panel, rendered in Rust.
//!
//! The page is a function of [`PanelFacts`]: the HTTP handler reads every fact once, then renders
//! it, so a browser reload is a fresh read and an enrollment is a plain form POST followed by a
//! redirect. Browser scripts render terminal bytes and copy text already present in the document.

use chrono::{Local, TimeZone};
use maud::{html, Markup, PreEscaped, DOCTYPE};

use crate::console::RetryNote;
use crate::panel_workspace;

/// The newest audit lines the workspace reads. The device's audit can be 64 MiB; a panel reload is a
/// glance, not a log export, so it reads a bounded tail and says when older lines exist.
pub(crate) const TIMELINE_LINES: usize = 200;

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
/// The values are the shipped console overlay (`device/console/web/src/s5-tokens.css`), which is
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
fn style_sheet() -> String {
    let base = format!("{COMPONENTS}{}", panel_workspace::WORKSPACE_COMPONENTS);
    summrise_ui::style(&format!(
        "{base}{MACOS_V2}{MACOS_V2_LAYOUT}{FINAL_S5}{FINAL_P1}{OPS_PARITY}{S5_DEVICE}{S5_DEVICE_COMPONENTS}{FINAL_PHONE_APP_BAR}"
    ))
}

/// The brand mark, the same SVG every surface of the product shows. It is markup, not data.
const BRAND_MARK: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="48" height="48" viewBox="0 0 48 48" aria-hidden="true" focusable="false">
  <!-- Summrise brand mark: the summrise at sunrise — near hill, far ridge, signal over the pass.
       THE ONE MARK. It is 16–30px in real life (Windows tray 16, rail 20/26, console 30),
       so it is drawn for that: three gradients, no scene. The iridescent variant that
       replaced it for three days put twelve gradients and a whole sky into the same
       space; at 16–26px its ribbons collapsed into a smear. Reverted.
       Copies kept in step by src/ui/__tests__/Icon.test.tsx: this file, the panel's
       BrandMark, the console favicon and the landing page's data-URI. -->
  <defs>
    <linearGradient id="summrise-sky" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stop-color="#f59f00"/>
      <stop offset="1" stop-color="#e8590c"/>
    </linearGradient>
    <radialGradient id="summrise-glow" cx=".5" cy=".5" r=".5">
      <stop offset="0" stop-color="#fff8e1" stop-opacity=".55"/>
      <stop offset="1" stop-color="#ffe8a3" stop-opacity="0"/>
    </radialGradient>
    <!-- The material: light gathers at the top edge, the base sits in its own shadow.
         This is what makes the tile read as an object rather than a sticker. -->
    <linearGradient id="summrise-sheen" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stop-color="#ffffff" stop-opacity=".25"/>
      <stop offset=".45" stop-color="#ffffff" stop-opacity="0"/>
      <stop offset="1" stop-color="#7c2d12" stop-opacity=".10"/>
    </linearGradient>
  </defs>

  <rect width="48" height="48" rx="11" fill="url(#summrise-sky)"/>

  <!-- signal rising over the pass -->
  <circle cx="21" cy="14" r="7.5" fill="url(#summrise-glow)"/>
  <circle cx="21" cy="14" r="4" fill="#fff8e1"/>

  <!-- far ridge (haze) -->
  <path fill="#ffffff" opacity=".78" d="M14 41Q26 16 44 41Z"/>
  <!-- near hill (solid) -->
  <path fill="#ffffff" d="M2 41Q12 20 24 41Z"/>

  <rect width="48" height="48" rx="11" fill="url(#summrise-sheen)"/>
</svg>"##;

/// The page's only inline JavaScript: the copy buttons. It moves text the server rendered into the
/// clipboard and decides nothing; everything that reads the device is Rust.
const COPY_SCRIPT: &str = r##"// The page is server-rendered; these buttons only copy text already in the document.
(function () {
  function legacyCopy(text) {
    const area = document.createElement("textarea");
    area.value = text;
    document.body.append(area);
    try {
      area.select();
      return document.execCommand("copy");
    } catch (_) {
      return false;
    } finally {
      area.remove();
    }
  }

  function copy(text) {
    if (navigator.clipboard && navigator.clipboard.writeText) {
      return navigator.clipboard.writeText(text).then(
        function () { return true; },
        function () { return legacyCopy(text); }
      );
    }
    return Promise.resolve(legacyCopy(text));
  }

  for (const button of document.querySelectorAll("[data-copy]")) {
    button.addEventListener("click", async function () {
      const source = document.getElementById(button.dataset.copy);
      if (!source) return;
      // Resolve feedback inside this button's own view: a document-wide lookup returned the
      // hidden sidebar span for the Machine button, so its feedback was never seen or announced.
      const scope = button.closest(".local-sidebar, .machine-details") || button.parentElement;
      const status = button.dataset.status
        ? scope?.querySelector(`[id="${button.dataset.status}"]`) || null
        : null;
      const copied = await copy(source.textContent).catch(function () { return false; });
      if (!copied) {
        source.hidden = false;
        const range = document.createRange();
        range.selectNodeContents(source);
        const selection = window.getSelection();
        if (selection) {
          selection.removeAllRanges();
          selection.addRange(range);
        }
        if (status && button.dataset.refused) status.textContent = button.dataset.refused;
        button.textContent = "Copy refused";
        setTimeout(function () { button.textContent = button.dataset.label; }, 1600);
        return;
      }
      if (status && button.dataset.copied) status.textContent = button.dataset.copied;
      button.textContent = "Copied";
      button.classList.add("copied");
      setTimeout(function () {
        button.textContent = button.dataset.label;
        button.classList.remove("copied");
      }, 1600);
    });
  }
})();"##;

/// One live terminal session, reduced to the facts the page prints.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SessionFacts {
    /// `pty`, `ssh` or `serial`, the registry's own spelling.
    pub(crate) kind: String,
    /// The program, `user@host:port`, or the serial port path.
    pub(crate) shell: String,
    /// The session id, `session-<number>`.
    pub(crate) id: String,
    /// The door that opened the session, as a person reads it (`token srm_7f`, `the panel`).
    pub(crate) holder: String,
    /// The session's umbrella goal: a claim with its author, never an instruction.
    pub(crate) goal: Option<String>,
    pub(crate) goal_by: Option<String>,
    /// The transaction that is working on this session now, and the purpose it claims.
    pub(crate) open_txn: Option<String>,
    pub(crate) open_purpose: Option<String>,
    /// The newest call the bounded audit tail records for this session.
    pub(crate) last_call: Option<String>,
    pub(crate) last_call_at_ms: Option<u64>,
    /// Whether the far end is still producing: the registry's own fact.
    pub(crate) alive: bool,
}

/// One transaction as both Rust pages show it: the declaration, the device's observation, and
/// whether the process still holds the record.
///
/// `retained` is the honest answer to "does a receipt exist here?": a group read only from the
/// audit survives a restart, but its receipt does not. The counters are the device's totals (the
/// registry's own), never a count of the rows a bounded window happens to carry.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub(crate) struct TxnFact {
    pub(crate) id: String,
    pub(crate) purpose: String,
    pub(crate) author: String,
    pub(crate) session: Option<String>,
    /// The work session minted for a device-scope transaction, when this is a live receipt. An
    /// audit-only group (`retained: false`) never carries one: its receipt died with the process and
    /// no id is invented. A terminal-bound transaction keeps only its `session`.
    pub(crate) work_session: Option<String>,
    pub(crate) state: String,
    pub(crate) reason: Option<String>,
    pub(crate) started_at_ms: u64,
    pub(crate) ended_at_ms: Option<u64>,
    pub(crate) calls: u64,
    pub(crate) failures: u64,
    pub(crate) refusals: u64,
    pub(crate) duration_ms: u64,
    pub(crate) retained: bool,
}

/// A token id as a person reads it: the first eight characters, never the whole hash.
///
/// A credential id is 64 hex characters; printed whole it is wider than the card that names it and
/// reads as a wall of hex, not as an attribution. A short id (the fixture's `srm_7f`) is unchanged:
/// shortening it would hide a difference the person already sees.
fn token_attribution(id: &str) -> String {
    if id.chars().count() > 8 {
        id.chars().take(8).collect()
    } else {
        id.to_owned()
    }
}

/// A holder as the pages name it. Attribution only: no rank, no person, no permission.
pub(crate) fn holder_label(holder: &summrise_core::Holder) -> String {
    use summrise_core::HolderKind;

    match holder.kind {
        HolderKind::Install => "the install door".to_owned(),
        HolderKind::Panel => "the panel".to_owned(),
        HolderKind::Console => "the console operator".to_owned(),
        HolderKind::Token => match &holder.token_id {
            Some(id) => format!("token {}", token_attribution(id)),
            None => "a client token".to_owned(),
        },
        HolderKind::Grant => "a console grant".to_owned(),
        HolderKind::Mesh => "a mesh peer".to_owned(),
    }
}

/// Everything the panel shows, read from the same sources `/api/panel` reads.
#[derive(Debug)]
pub(crate) struct PanelFacts {
    pub(crate) version: String,
    pub(crate) channel: String,
    pub(crate) sha256: String,
    pub(crate) pid: u32,
    /// Where the device writes its token and state; the page derives the token path from it.
    pub(crate) data_dir: String,
    /// The loopback MCP endpoint a client on this machine connects to.
    pub(crate) mcp_endpoint: String,
    pub(crate) token_file: String,
    pub(crate) token_command: String,
    /// `None` is "the device could not read its state document", not "there is no state".
    pub(crate) state: Option<serde_json::Value>,
    pub(crate) events: Vec<serde_json::Value>,
    /// The audit's newest lines, oldest first, for the workspace. `None` is "the audit could not be
    /// read"; `Some(vec![])` is "the audit has no lines", which the page says differently.
    pub(crate) audit: Option<Vec<serde_json::Value>>,
    /// True when the audit held more lines than [`TIMELINE_LINES`], so the page says older lines are
    /// not shown instead of presenting the tail as the whole record.
    pub(crate) audit_truncated: bool,
    pub(crate) console_attempt: Option<RetryNote>,
    /// The console this machine is linked to, when `console.json` names one.
    pub(crate) console_url: Option<String>,
    pub(crate) sessions: Vec<SessionFacts>,
    /// Every working registry record plus the transactions the audit names: this process's retained
    /// endings and, with `retained: false`, groups read only from the audit — present so the page can
    /// say the receipt is gone, never as a receipt with zero counts.
    pub(crate) txns: Vec<TxnFact>,
    /// This boot's panel token: the page carries it in its meta tag and its form.
    pub(crate) panel_token: String,
}

/// How an enrollment form POST ended, as the redirect query spells it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum EnrollOutcome {
    /// The console link and token were written.
    Enrolled,
    /// The enrollment was refused; the value is the stable code the redirect carries.
    Failed(String),
}

/// The token file's path and the command that reads it, for a client on this machine.
///
/// The command is the platform's shell spelling: the panel is read by a person at the machine, and
/// the page has no other way to know which shell they have.
pub(crate) fn token_facts(data_dir: &str) -> (String, String) {
    let separator = if data_dir.contains('\\') { '\\' } else { '/' };
    let base = data_dir.trim_end_matches(['/', '\\']);
    let token_file = format!("{base}{separator}token");
    let command = if separator == '\\' {
        format!("Get-Content \"{token_file}\"")
    } else {
        format!("cat \"{token_file}\"")
    };

    (token_file, command)
}

/// The panel with no enrollment result: a plain read of the machine and optional Session selection.
pub(crate) fn page(
    facts: &PanelFacts,
    requested_session: Option<&str>,
    source_boot: &str,
) -> Markup {
    page_with_view(facts, requested_session, None, source_boot)
}

/// The same plain read with a server-selected first-class view (`?view=`).
pub(crate) fn page_with_view(
    facts: &PanelFacts,
    requested_session: Option<&str>,
    view: Option<&str>,
    source_boot: &str,
) -> Markup {
    render_with_view(facts, None, requested_session, view, source_boot)
}

/// The same page with the enrollment form's outcome inside Machine details.
///
/// A failed enrollment is not an error page: the operator still needs the workspace and the form, so
/// the banner is a variant of the page rather than a response that replaces it.
#[allow(dead_code)] // Kept as the stable render entry used by the render tests.
pub(crate) fn enroll_result(
    facts: &PanelFacts,
    outcome: EnrollOutcome,
    requested_session: Option<&str>,
    source_boot: &str,
) -> Markup {
    enroll_result_with_view(facts, outcome, requested_session, None, source_boot)
}

/// An enrollment outcome always lands on Machine, where the form lives.
pub(crate) fn enroll_result_with_view(
    facts: &PanelFacts,
    outcome: EnrollOutcome,
    requested_session: Option<&str>,
    view: Option<&str>,
    source_boot: &str,
) -> Markup {
    let view = if view.is_none() {
        Some("machine")
    } else {
        view
    };
    render_with_view(facts, Some(&outcome), requested_session, view, source_boot)
}

/// The four first-class views. Activity is a preset of the workspace feed (all card kinds, no
/// Session filter) reached by `/activity` or `?view=activity`; it is not a separate legacy page.
/// Anything else (legacy anchors, a bare `?session=`, an unknown name) resolves to Overview.
fn final_view(requested: Option<&str>) -> &'static str {
    match requested.unwrap_or("overview") {
        "activity" | "activity-all" => "activity",
        "work" | "history" => "work",
        "live" | "terminal" => "live",
        "machine" | "machine-details" | "settings" => "machine",
        _ => "overview",
    }
}

fn view_href(view: &str, session: Option<&str>) -> String {
    match session {
        Some(id) if !id.is_empty() => format!("/panel?view={view}&session={id}"),
        _ => format!("/panel?view={view}"),
    }
}

/// ONE navigation surface: the desktop rail, the phone disclosure and the phone app bar all list
/// the same four destinations — Overview, Activity, Terminal, Machine. The old "Workspace views"
/// nav and the machine identity card (which repeated the Running status) are gone. Each rendered
/// route nav (`nav.local-nav`) owns exactly one `aria-current="page"`; the phone tab bar marks its
/// selection with `data-active-view` instead, which is the non-route selection token.
fn panel_navigation(facts: &PanelFacts, view: &str, session: Option<&str>) -> Markup {
    let _ = facts;
    // Timeline is a detail of Overview, so its rail selection is Overview. Activity is a preset of
    // the same feed and owns its own destination. Both have exactly one current route link.
    let current = match view {
        "work" => "overview",
        "activity" => "activity",
        "live" => "live",
        "machine" => "machine",
        _ => "overview",
    };
    let destinations = [
        ("Overview", "/panel".to_owned(), "overview", "O"),
        ("Activity", "/activity".to_owned(), "activity", "A"),
        ("Terminal", view_href("live", session), "live", "T"),
        (
            "Machine",
            "/panel?view=machine#machine-details".to_owned(),
            "machine",
            "M",
        ),
    ];
    let route_links = html! {
        @for (label, href, name, icon) in &destinations {
            a href=(href) data-machine-view=(name)
                aria-current=[(*name == current).then_some("page")] {
                span class="local-nav-icon" aria-hidden="true" { (icon) }
                span class="local-nav-text" { (label) }
            }
        }
    };
    let menu_links = html! {
        @for (label, href, name, icon) in &destinations {
            a href=(href) data-machine-view=(name)
                aria-current=[(*name == current).then_some("page")] {
                span class="local-nav-icon" aria-hidden="true" { (icon) }
                span class="local-nav-text" { (label) }
            }
        }
    };
    let tab_links = html! {
        @for (label, href, name, icon) in &destinations {
            a href=(href) data-machine-view=(name)
                data-active-view=[(*name == current).then_some("true")] {
                span class="tab-icon" aria-hidden="true" { (icon) }
                (label)
            }
        }
    };
    html! {
        a class="device-skip" href="#content" { "Skip to content" }
        aside class="local-sidebar" aria-label="This machine" {
            nav class="local-nav" aria-label="Machine navigation" { (&route_links) }
        }
        details class="local-mobile-menu" {
            summary { "Summrise · Menu" }
            nav class="local-nav" aria-label="Machine navigation" { (&menu_links) }
        }
        nav class="local-tabbar" aria-label="Machine app bar" { (&tab_links) }
    }
}

/// One h1 per page and one global affordance: the Machine details section opens from here, so no
/// second status line is needed in a footer and no machine identity card is needed in the rail.
fn final_head(view: &str, session: Option<&str>) -> Markup {
    let (title, action) = match view {
        "work" => (
            "Timeline",
            html! {
                span class="final-pill" role="status" {
                    span class="dot" aria-hidden="true" {}
                    "Following live · on"
                }
            },
        ),
        "activity" => ("Activity", html! {}),
        "live" => ("Terminal", html! {}),
        "machine" => ("Machine", html! {}),
        _ => ("Overview", html! {}),
    };
    let _ = session;
    html! {
        header class="topbar local-topbar final-head" {
            span class="local-brand-mark" aria-hidden="true" { (PreEscaped(BRAND_MARK)) }
            h1 { (title) }
            div class="head-meta" {
                (action)
                a class="final-link head-machine" href="/panel?view=machine#machine-details" { "Machine details" }
            }
        }
    }
}

/// Overview is the default landing. Its hierarchy is fixed: four compact tiles (machine/runtime,
/// version, console, calls), then at most two real actions, then what is running, then the recent
/// timeline with its Activity-preset entry. Version is printed exactly once, in the second tile;
/// the Machine details section owns the raw build facts and does not repeat that version.
fn overview_view(
    facts: &PanelFacts,
    projected: &panel_workspace::WorkspaceView,
    session: Option<&str>,
) -> Markup {
    let console_url = facts.console_url.as_deref().filter(|url| !url.is_empty());
    // One denominator for both surfaces: the projected call count, not the raw audit-line count
    // (which also holds boot/refusal rows and used to contradict the workspace chip).
    let calls = projected.counts.calls;
    let scope = session.filter(|id| !id.is_empty()).unwrap_or("machine");
    let version = if facts.version.is_empty() {
        "not recorded"
    } else {
        facts.version.as_str()
    };
    html! {
        header class="ops-status" aria-label="Machine status" {
            div class="ops-status-identity" {
                span class="ops-status-brand" { "Summrise" }
                span class="ops-status-machine" { (scope) }
            }
            // No inert mode buttons: without a real stream-mode controller they were dead controls
            // whose aria-pressed never changed. One honest status label owns the fact instead.
            div class="ops-status-right" {
                span class="final-pill" role="status" {
                    span class="dot" aria-hidden="true" {}
                    "Live"
                }
            }
        }
        p class="ops-live-region" role="status" aria-live="polite" aria-atomic="true" {}
        div class="final-strip" role="group" aria-label="Machine at a glance" {
            div class="final-stat" { p class="label" { "Machine · Runtime" } p class="value" { "Running" } }
            div class="final-stat" id="overview-version" { p class="label" { "Version" } p class="value" { "v" (version) } }
            div class="final-stat" { p class="label" { "Console" } p class="value" {
                @if let Some(url) = console_url {
                    a class="final-link" href=(url) target="_blank" rel="noopener noreferrer" { "Open console" }
                } @else {
                    a class="final-link" href="/panel?view=machine#enroll-form" { "Link a console" }
                }
            } }
            div class="final-stat" { p class="label" { "Calls" } p class="value" { (calls) " recorded" } }
        }
        section class="final-card" aria-labelledby="overview-attention" {
            h2 id="overview-attention" { "Needs your attention" }
            div class="final-attention" {
                @if let Some(url) = console_url {
                    div class="final-attention-row" {
                        span { "Console link is active." }
                        a class="final-btn" href=(url) target="_blank" rel="noopener noreferrer" { "Open console" }
                    }
                } @else {
                    div class="final-attention-row" {
                        span { "This machine is not linked to a console." }
                        a class="final-btn" href="/panel?view=machine#enroll-form" { "Enroll this machine" }
                    }
                }
                div class="final-attention-row" {
                    span { "Update status has not been checked yet." }
                    a class="final-btn secondary" href="/panel?view=machine#updates" { "Check now" }
                }
            }
        }
        section class="final-card" aria-labelledby="overview-running" {
            h2 id="overview-running" { "What's running now" }
            @if projected.events.is_empty() {
                div class="final-empty" {
                    p { "No call has been recorded on this machine yet." }
                    a class="final-btn" href=(view_href("live", session)) { "Open Terminal" }
                }
            } @else {
                ul class="final-running-list" {
                    @for event in projected.events.iter().take(3) {
                        li {
                            time datetime=(crate::store::format_utc(event.at_ms / 1_000)) { (event.time) }
                            span { (event.summary) }
                        }
                    }
                }
                a class="final-link" href="/activity" { "See all activity" }
            }
        }
        section class="final-card" aria-labelledby="overview-timeline" {
            h2 id="overview-timeline" { "Recent timeline" }
            a class="final-chip" href="/activity" data-activity-preset="all" { "Activity · all cards" }
            (panel_workspace::recent_timeline(projected, 5))
        }
    }
}

/// Activity is a preset of the workspace feed, not a second legacy page: all card kinds, no Session
/// filter. `/activity` renders this view; `?view=activity&ui_card=all` is the same canonical preset.
fn activity_view(projected: &panel_workspace::WorkspaceView) -> Markup {
    // A second copy of `panel_workspace::activity` would duplicate ids (session-select,
    // workspace-events, ...) while both view panes are in the DOM. The preset reuses the SAME
    // projection and renderer as the Overview timeline, with all card kinds and no Session filter.
    html! {
        section class="final-card activity-preset" aria-labelledby="activity-preset-heading" {
            h2 id="activity-preset-heading" { "Activity · all cards" }
            p class="hint" { "The newest recorded operations, with no card type or Session filtered out." }
            a class="final-chip" href="/panel" data-activity-preset="overview" { "Back to Overview" }
        }
        section class="final-card" aria-label="Recorded activity" {
            (panel_workspace::recent_timeline(projected, panel_workspace::WORKSPACE_EVENTS))
        }
    }
}

/// Work: a master-detail surface. The activity list is the master; the detail is one object.
fn work_view(
    facts: &PanelFacts,
    projected: &panel_workspace::WorkspaceView,
    requested: Option<&str>,
) -> Markup {
    // The detail is the same projection as the master list. A selected Session must be named and
    // counted here too; the old static "No Session selected / Evidence · 0 items" contradicted it.
    let (heading, empty_copy) = match projected.selected_session.as_deref() {
        Some(id) => (
            format!("Session {id}"),
            format!("Calls and evidence recorded for {id}."),
        ),
        None if projected.machine_work => (
            "Unattributed work".to_owned(),
            "Calls with no Session are listed here.".to_owned(),
        ),
        None => (
            "No Session selected".to_owned(),
            "Choose a Session on the left to see its calls and evidence.".to_owned(),
        ),
    };
    let evidence = projected.counts.calls;
    html! {
        div class="final-master-detail" {
            (panel_workspace::activity(facts, projected, requested))
            (panel_workspace::artifacts(projected))
            section class="final-detail" aria-label="Selected work" {
                button class="sheet-back" type="button" aria-label="Back to sessions" { "‹ Sessions" }
                p class="crumb" { "Work / Sessions" }
                h2 { (heading) }
                div class="final-empty" {
                    p { (empty_copy) }
                }
                h3 { "Evidence · " (evidence) " items" }
                p class="hint" { "The full ledger stays at " a href="/activity" { "/activity" } "." }
            }
        }
    }
}

/// Live: one full-width tool at a time, with a compact pty/serial rail. Terminal is the default.
fn live_view_final(
    terminal: Markup,
    selected: Option<&str>,
    initial: &str,
    diff_trigger: Option<(&str, &str)>,
) -> Markup {
    html! {
        div class="final-live" data-session=[selected] {
            (panel_workspace::live_view(selected, initial, terminal, diff_trigger))
        }
    }
}

/// Machine: one grouped settings container. Raw facts stay inside this disclosure, never on the
/// other three views.
fn machine_view_final(facts: &PanelFacts, outcome: Option<&EnrollOutcome>) -> Markup {
    html! {
        div class="final-settings" {
            p class="local-nav-label" { "This machine · settings" }
            (machine_details(facts, outcome))
        }
    }
}

#[allow(dead_code)] // Kept as the stable render entry used by the render tests.
fn render(
    facts: &PanelFacts,
    outcome: Option<&EnrollOutcome>,
    requested: Option<&str>,
    source_boot: &str,
) -> Markup {
    render_with_view(facts, outcome, requested, None, source_boot)
}

fn render_with_view(
    facts: &PanelFacts,
    outcome: Option<&EnrollOutcome>,
    requested: Option<&str>,
    view_param: Option<&str>,
    source_boot: &str,
) -> Markup {
    let view = final_view(view_param);
    let projected = panel_workspace::project(
        facts,
        requested,
        panel_workspace::WORKSPACE_EVENTS,
        source_boot,
    );
    let selected_terminal = panel_workspace::terminal_session(&projected, requested);
    // Terminal is the default tool; a recorded browser event still honours SSR first paint.
    let initial_view = if projected
        .events
        .first()
        .map(|event| event.tool.starts_with("browser."))
        .unwrap_or(false)
    {
        "browser"
    } else {
        "terminal"
    };
    let terminal = terminal_panel(facts);
    // The Files diff trigger needs the newest recorded write path, which Work owns in the flat IA.
    let diff_trigger = projected.events.iter().find_map(|event| {
        (event.tool == "files.write")
            .then(|| panel_workspace::diff_path_from_args(&event.args))
            .flatten()
            .map(|path| {
                (
                    path,
                    event.session.as_deref().unwrap_or("machine").to_owned(),
                )
            })
    });
    let diff_trigger = diff_trigger
        .as_ref()
        .map(|(path, session)| (path.as_str(), session.as_str()));

    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                meta name="summrise-panel" content=(facts.panel_token);
                title { "Summrise — this machine" }
                link rel="stylesheet" href="/panel/xterm.css";
                style { (PreEscaped(style_sheet())) }
            }
            body class="app local-workspace" data-machine-view=(view) {
                (panel_navigation(facts, view, requested))
                div class="local-workspace-body" {
                    (final_head(view, requested))
                    main id="content" tabindex="-1" {
                        div class="final-view" data-view-pane="overview" hidden[view != "overview"] {
                            (overview_view(facts, &projected, requested))
                        }
                        div class="final-view" data-view-pane="activity" hidden[view != "activity"] {
                            (activity_view(&projected))
                        }
                        div class="final-view" data-view-pane="work" hidden[view != "work"] {
                            (work_view(facts, &projected, requested))
                        }
                        div class="final-view" data-view-pane="live" hidden[view != "live"] {
                            (live_view_final(terminal, selected_terminal.as_deref(), initial_view, diff_trigger))
                        }
                        div class="final-view" data-view-pane="machine" hidden[view != "machine"] {
                            (machine_view_final(facts, outcome))
                        }
                    }
                    // One status strip in Overview owns the status; a second footer status line and
                    // its duplicate Machine link are gone — the top bar opens Machine details.
                    pre id="diagnostics" hidden { (diagnostics(facts)) }
                }
                // R10-365 / perf: xterm and the terminal client are only fetched and parsed on the
                // Terminal view. Overview and Activity never pay the 506 ms xterm parse at DCL.
                @if view == "live" {
                    script src="/panel/xterm.js" {}
                    script src="/panel/addon-fit.js" {}
                    script src="/panel/panel-terminal.js" {}
                }
                script src="/panel/panel-workspace.js" {}
                script { (PreEscaped(COPY_SCRIPT)) }
            }
        }
    }
}

/// Terminal keeps its existing registry and element ids. Serial inputs are a closed disclosure, so
/// the common path is a single New pty action and Close rather than five equal-weight controls.
fn terminal_panel(facts: &PanelFacts) -> Markup {
    html! {
        div id="terminal" class="term-panel-body" {
            div class="term-panel-heading" {
                h3 { "Terminal" }
                p class="hint" { "Open a pty or a serial line on this machine. Loopback only; a session does not survive a device restart." }
            }
            div class="term-controls final-term-tools" {
                div class="term-new" role="group" aria-label="New terminal session" {
                    button id="term-pty" class="btn-secondary" type="button" { "New terminal" }
                    label class="term-attach-label" for="term-attach-select" { "Choose a live session" }
                    select id="term-attach-select" disabled[facts.sessions.is_empty()] aria-describedby="term-attach-reason" {
                        @if facts.sessions.is_empty() {
                            option value="" { "No live session" }
                        } @else {
                            @for session in &facts.sessions {
                                option value=(session.id) { (session.kind) " " (session.id) " · " (session.holder) }
                            }
                        }
                    }
                    button id="term-attach" class="btn-secondary" type="button" disabled[facts.sessions.is_empty()] aria-describedby="term-attach-reason" { "Attach session" }
                    span id="term-attach-reason" class="p2-reason" {
                        @if facts.sessions.is_empty() {
                            "No live session to attach. Open a terminal first."
                        } @else {
                            "A live session is available to attach."
                        }
                    }
                    details id="term-serial-details" class="term-serial-details" {
                        summary { "Open serial…" }
                        div class="term-serial-fields" role="group" aria-label="New serial session" {
                            div class="term-field" {
                                label for="term-port" { "Serial port" }
                                input id="term-port" type="text" placeholder="COM3" value="COM3" aria-label="Serial port" title="Serial port";
                            }
                            div class="term-field" {
                                label for="term-baud" { "Baud rate" }
                                input id="term-baud" type="number" placeholder="115200" value="115200" aria-label="Baud rate" title="Baud rate";
                            }
                            button id="term-serial" class="btn-secondary" type="button" { "Open serial" }
                        }
                    }
                }
                button id="term-close" class="term-close btn-tone-danger" type="button" disabled[facts.sessions.is_empty()] aria-describedby="term-close-reason" { "Close" }
                span id="term-close-reason" class="p2-reason" {
                    @if facts.sessions.is_empty() {
                        "No live session to close."
                    } @else {
                        "Closes the attached terminal session."
                    }
                }
            }
            div class="term-surface" {
                div id="term-host" class="term-host" {}
                div class="term-empty" {
                    p class="term-empty-label" { "No pty or serial session is attached." }
                    p class="term-empty-hint" { "Open a terminal or a serial line to start." }
                    button id="term-empty-pty" class="term-empty-cta btn-secondary" type="button" { "New terminal" }
                }
            }
            p class="hint" id="term-status" role="status" { "Uses the selected Session." }
            button id="term-reconnect" class="btn-secondary" type="button" hidden { "Reconnect" }
            button id="term-retry" type="button" hidden { "Retry terminal list" }
            div id="terminal-sessions" class="term-sessions final-session-rail" {
                @if facts.sessions.is_empty() {
                    span class="rail-item" { "No live session on this machine." }
                } @else {
                    ul class="term-session-list" {
                        @for session in &facts.sessions {
                            li {
                                a class="workspace-session-link term-session-link rail-item"
                                    href=(format!("/panel?view=live&session={}", session.id))
                                    data-session=(session.id)
                                {
                                    span class="dot" aria-hidden="true" {}
                                    span class="sr-only" { (if session.alive { "live" } else { "ended" }) ", " }
                                    (session.kind) " " (session.id) " · " (session.holder)
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Connection, enrollment, MCP configuration, Build, Updates and Diagnostics remain available, but
/// behind one collapsed disclosure so they cannot compete with the AI workspace above.
fn machine_details(facts: &PanelFacts, outcome: Option<&EnrollOutcome>) -> Markup {
    let attempt = facts
        .console_attempt
        .as_ref()
        .filter(|note| note.attempts > 0);
    let linked = facts.console_url.as_deref().filter(|url| !url.is_empty());
    let digest = if facts.sha256.is_empty() {
        "unverified"
    } else {
        facts.sha256.as_str()
    };
    let digest_short: String = digest.chars().take(16).collect();
    let chip = match (linked, attempt) {
        (Some(_), _) => html! {
            span id="console-chip" class="chip ok" { "linked" }
        },
        (None, Some(note)) => html! {
            span id="console-chip" class="chip warn" { "retried after " (note.attempts) }
        },
        (None, None) => html! {
            span id="console-chip" class="chip muted" { "not linked" }
        },
    };
    let state_rows = state_rows(facts.state.as_ref());
    let update = facts.state.as_ref().and_then(|state| state.get("update"));
    let update_phase = update
        .and_then(|update| update.get("phase"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("not recorded");
    let update_target = update
        .and_then(|update| update.get("to"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("none");
    let update_outcome = update
        .and_then(|update| update.get("outcome"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("none");
    let update_last = update
        .and_then(|update| update.get("lastResultAtMs"))
        .and_then(serde_json::Value::as_u64)
        .and_then(local_moment);
    let update_last_check = update
        .and_then(|update| update.get("lastCheck"))
        .and_then(|check| check.get("atMs"))
        .and_then(serde_json::Value::as_u64)
        .and_then(local_moment);
    let event_rows = event_rows(&facts.events);
    let config = local_config(facts);

    html! {
        details id="machine-details" class="machine-details" open[outcome.is_some()] {
            summary {
                span { "Machine details" }
                span class="hint" { "Enrollment · Connection · Build · Updates · Diagnostics" }
            }
            div class="machine-details-body" {
                div class="machine-copy-tools" {
                    button id="copy" type="button" data-copy="diagnostics" data-status="machine-copy-status" data-label="Copy diagnostics"
                        data-copied="Diagnostics copied." data-refused="The clipboard refused; select the diagnostics below and copy them." {
                        "Copy diagnostics"
                    }
                    span class="copy-status" id="machine-copy-status" role="status" {}
                }
                div class="machine-detail-grid" {
                    section id="console-settings" class="machine-detail-section" {
                        h3 { "Console" } (chip)
                        @if let Some(url) = linked {
                            dl id="console" {
                                dt { "Console" }
                                dd class="mono" { (url) }
                            }
                            @if let Some(note) = attempt {
                                p class="hint" {
                                    "Last attempt: retried after " (note.attempts) " " (failure_noun(note.attempts)) " — " (note.reason)
                                }
                            }
                            details class="secondary" open[outcome.is_some()] {
                                summary { "Replace the console link" }
                                (enroll_form(facts, outcome))
                            }
                        } @else {
                            p class="hint" {
                                "In the console, create a one-time enrollment code; paste the URL and the code here."
                            }
                            @if let Some(note) = attempt {
                                dl id="console" {
                                    dt { "Link" }
                                    dd { "retried after " (note.attempts) " " (failure_noun(note.attempts)) }
                                    dt { "Reason" }
                                    dd {
                                        @if note.reason.is_empty() { "(none given)" } @else { (note.reason) }
                                    }
                                }
                            }
                            (enroll_form(facts, outcome))
                        }
                    }
                    section id="mcp" class="machine-detail-section" {
                        h3 { "Connect a client" }
                        p class="hint" {
                            "For an MCP client on this machine. The path below is where it reads the token; the device protects the file so only this account can open it. The token is never printed here."
                        }
                        dl id="local" {
                            dt { "MCP endpoint" }
                            dd id="local-endpoint" class="mono" { (facts.mcp_endpoint) }
                            dt { "Install token" }
                            dd id="local-token-file" class="mono" { (facts.token_file) }
                            dt { "Read it" }
                            dd id="local-token-command" class="mono" { (facts.token_command) }
                        }
                        details class="secondary" {
                            summary { "Client configuration" }
                            pre class="config" id="local-config" { (config) }
                            button
                                id="copy-local"
                                type="button"
                                data-copy="local-config"
                                data-status="local-copy-status"
                                data-label="Copy local MCP config"
                                data-copied="Config copied. Paste it into your MCP client and add the token."
                                data-refused="The clipboard refused; select the config and copy it."
                            {
                                "Copy local MCP config"
                            }
                            p class="hint" id="local-copy-status" role="status" {}
                        }
                    }
                    section id="maintenance" class="machine-detail-section" {
                        h3 { "Build" }
                        dl id="build" {
                            // R10-365: the version token lives once, in the Overview tile. An
                            // unsigned checkout never borrows a release channel it did not earn.
                            dt { "Channel" }
                            dd {
                                @if facts.sha256.is_empty() {
                                    "dev build · unsigned checkout"
                                } @else {
                                    (facts.channel)
                                }
                            }
                            dt { "Binary sha256" }
                            dd class="mono" title=(digest) { (digest_short) }
                        }
                        h3 { "Updates" }
                        dl id="updates" {
                            dt { "Phase" }
                            dd { (update_phase) }
                            dt { "Last target" }
                            dd { (update_target) }
                            dt { "Last outcome" }
                            dd { (update_outcome) }
                            dt { "Last result" }
                            dd {
                                @if let Some((local, exact)) = &update_last {
                                    time datetime=(exact) title=(exact) { (local) }
                                } @else {
                                    "never"
                                }
                            }
                            dt { "Last check" }
                            dd {
                                @if let Some((local, exact)) = &update_last_check {
                                    time datetime=(exact) title=(exact) { (local) }
                                } @else {
                                    "not recorded"
                                }
                            }
                        }
                        form method="post" action="/api/panel/update" {
                            input type="hidden" name="panel_token" value=(facts.panel_token);
                            button id="update-now" type="submit" { "Check for updates now" }
                        }
                        p id="update-status" class="hint" role="status" hidden {}
                        p class="hint" {
                            "The device checks its configured update source on its own. A release is applied only after the signature, digest, channel and revocation checks pass."
                        }
                    }
                    section id="machine-diagnostics" class="machine-detail-section" {
                        h3 { "Diagnostics" }
                        dl id="state" {
                            @for (key, value, mono) in &state_rows {
                                dt { (key) }
                                @if *mono {
                                    dd class="mono" { (value) }
                                } @else {
                                    dd { (value) }
                                }
                            }
                        }
                        h3 { "Recent events" }
                        table {
                            thead {
                                tr {
                                    th scope="col" { "when" }
                                    th scope="col" { "event" }
                                }
                            }
                            tbody id="events" {
                                @for row in &event_rows {
                                    tr {
                                        td { (row.when) }
                                        td {
                                            (row.what)
                                            @if let Some(kind) = &row.kind {
                                                span class="kind" { (kind) }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        p class="none" id="no-events" hidden[!facts.events.is_empty()] {
                            "No event has been recorded on this machine."
                        }
                    }
                }
            }
        }
    }
}

/// The enrollment form, shown directly when unlinked and inside the replace disclosure when linked.
fn enroll_form(facts: &PanelFacts, outcome: Option<&EnrollOutcome>) -> Markup {
    html! {
    form id="enroll-form" method="post" action="/panel/enroll" autocomplete="off" {
        input type="hidden" name="panel_token" value=(facts.panel_token);
        h3 { "Enrol this machine" }
        p class="hint" {
            "Paste the console URL and the one-time code from the console's “New enrollment code”."
        }
        label for="enroll-console" { "Console URL" }
        input
            id="enroll-console"
            name="console_url"
            type="text"
            spellcheck="false"
            placeholder="https://console.example"
            required;
        label for="enroll-code" { "One-time code" }
        input
            id="enroll-code"
            name="code"
            type="text"
            spellcheck="false"
            autocomplete="off"
            required;
        label class="check" {
            input id="enroll-force" name="force" type="checkbox" value="on";
            " Replace an existing enrollment"
        }
        p class="hint" {
            "Replacing rotates this machine's console token; the token the console issued before stops working."
        }
        label class="check" {
            input id="enroll-plaintext" name="allow_plaintext" type="checkbox" value="on";
            " Allow plaintext HTTP to a console on a trusted tunnel"
        }
        p class="hint" {
            "Only for a console reached over a private tunnel (WireGuard, Tailscale, an SSH forward): the code and the returned token cross this connection."
        }
        button id="enroll-submit" type="submit" { "Enroll" }
        @if let Some(outcome) = outcome {
            (banner(outcome))
        } @else {
            p id="enroll-status" role="status" {}
        }
    }
        }
}

fn banner(outcome: &EnrollOutcome) -> Markup {
    match outcome {
        EnrollOutcome::Enrolled => html! {
            p class="enroll-status ok" id="enroll-status" role="status" {
                "Enrolled. If the device is restarting to connect, reload this panel in a few seconds; otherwise restart the SummriseLaunch service and reload."
            }
        },
        EnrollOutcome::Failed(code) => html! {
            p class="enroll-status error" id="enroll-status" role="status" {
                "Enrolment failed (" (code) "): " (failure_sentence(code))
            }
        },
    }
}

/// The stable redirect code, in the operator's words. The code is what travels in the URL; this is
/// what the form's reader sees, and the enrollment module's longer sentence stays on `/api/enroll`.
fn failure_sentence(code: &str) -> &'static str {
    match code {
        "bootstrap" => "console-bootstrap.json is not readable as a bootstrap",
        "usage" => "the form is missing the console URL or the one-time code",
        "bad_url" => {
            "the console URL must be an absolute https URL (plain http only for a loopback host)"
        }
        "data_dir" => "the device could not create its data directory",
        "identity" => "the device could not read or mint its identity",
        "console_unreachable" => "the device could not reach the console",
        "console_status" => "the console answered an unexpected status",
        "console_refused" => "the console refused the one-time code or the signature",
        "bad_response" => "the console answered a body the device could not read",
        "console_file" => "the existing console link could not be read",
        "token_conflict" => {
            "a console token already exists; tick “Replace an existing enrollment” to rotate it"
        }
        "write" => "the device could not write the console link",
        "protect" => "the device could not protect the token file",
        "unauthorized" => "this page did not carry this boot's panel token",
        _ => "the device refused the enrollment",
    }
}

fn failure_noun(attempts: u8) -> &'static str {
    if attempts == 1 {
        "failed attempt"
    } else {
        "failed attempts"
    }
}

fn local_config(facts: &PanelFacts) -> String {
    [
        "# Local MCP (this machine)".to_owned(),
        "- id: mcp-summrise-local".to_owned(),
        "  name: '@deepseek-ai/dsh-mcp-client'".to_owned(),
        "  config:".to_owned(),
        "    serverName: summrise-local".to_owned(),
        "    transport: streamable-http".to_owned(),
        format!("    url: {}", facts.mcp_endpoint),
        "    headers:".to_owned(),
        format!(
            "      Authorization: Bearer <contents of {}>",
            facts.token_file
        ),
    ]
    .join("\n")
}

/// `(label, value, is-structured)`: the state document as the table the page prints. A structured
/// value is shown as compact JSON, which is what the HTML page's `JSON.stringify` produced.
fn state_rows(state: Option<&serde_json::Value>) -> Vec<(String, String, bool)> {
    match state {
        None => vec![("state.json".to_owned(), "unreadable".to_owned(), false)],
        Some(serde_json::Value::Object(entries)) => entries
            .iter()
            // Raw audit keys belong to "Copy diagnostics", not to product-visible copy.
            .filter(|(key, _)| !matches!(key.as_str(), "lastVerdict" | "repairOffset"))
            .map(|(key, value)| {
                let structured = matches!(
                    value,
                    serde_json::Value::Array(_)
                        | serde_json::Value::Object(_)
                        | serde_json::Value::Null
                );
                let text = match value {
                    serde_json::Value::String(text) => text.clone(),
                    other => other.to_string(),
                };
                (key.clone(), text, structured)
            })
            .collect(),
        Some(other) => vec![("state.json".to_owned(), other.to_string(), true)],
    }
}

struct EventRow {
    when: String,
    what: String,
    kind: Option<String>,
}

/// The event tail as rows. A tool call writes two lines — `begin` with the tool, `end` with the
/// outcome — and the outcome replaces its call's first text instead of becoming a row that says
/// only "end", exactly as the HTML page merged them.
fn event_rows(events: &[serde_json::Value]) -> Vec<EventRow> {
    let mut rows: Vec<EventRow> = Vec::new();
    for event in events {
        if event.get("event").and_then(serde_json::Value::as_str) == Some("end") {
            if let Some(row) = rows.last_mut() {
                if row.kind.is_some() {
                    let ok = event
                        .get("ok")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false);
                    row.kind = Some(format!(" {}", if ok { "ok" } else { "failed" }));
                }
            }
            continue;
        }
        let when = event_time(event);
        let (what, kind) = if let Some(tool) = event.get("tool").and_then(serde_json::Value::as_str)
        {
            let kind = event
                .get("decision")
                .and_then(serde_json::Value::as_str)
                .or_else(|| event.get("event").and_then(serde_json::Value::as_str))
                .unwrap_or("");
            (tool.to_owned(), Some(format!(" {kind}")))
        } else {
            let what = event
                .get("event")
                .and_then(serde_json::Value::as_str)
                .or_else(|| event.get("kind").and_then(serde_json::Value::as_str))
                .map(str::to_owned)
                .unwrap_or_else(|| event.to_string());
            (what, None)
        };
        rows.push(EventRow { when, what, kind });
    }

    rows
}

fn event_time(event: &serde_json::Value) -> String {
    event
        .get("at_ms")
        .and_then(serde_json::Value::as_u64)
        // The page printed `at_ms || ts_ms`, so a zero `at_ms` is not a timestamp.
        .filter(|milliseconds| *milliseconds != 0)
        .or_else(|| event.get("ts_ms").and_then(serde_json::Value::as_u64))
        .map(|milliseconds| crate::store::format_utc(milliseconds / 1_000))
        .unwrap_or_default()
}

/// The audit's calls: one `begin` line and, when the window carries it, the `end` that closes it.
///
/// The audit writes two lines per call, `begin` and `end`, under one `id`. A call whose `end` is
/// outside the bounded window has no outcome; a call whose `begin` was outside it is not a call at
/// all and is not returned here. The workspace and the transcript both pair this way.
pub(crate) fn call_pairs(
    audit: &[serde_json::Value],
) -> Vec<(&serde_json::Value, Option<&serde_json::Value>)> {
    crate::activity_contract::call_pair_indices(audit)
        .into_iter()
        .map(|pair| (&audit[pair.begin], pair.end.map(|index| &audit[index])))
        .collect()
}

impl crate::activity_contract::CallPairLine for serde_json::Value {
    fn call_id(&self) -> Option<u64> {
        self.get("id").and_then(serde_json::Value::as_u64)
    }

    fn event_kind(&self) -> Option<&str> {
        self.get("event").and_then(serde_json::Value::as_str)
    }
}

/// The instant in this machine's timezone, or `None` when it is not a representable local time.
pub(crate) fn local_at(milliseconds: u64) -> Option<chrono::DateTime<Local>> {
    let milliseconds = i64::try_from(milliseconds).ok()?;
    Local.timestamp_millis_opt(milliseconds).single()
}

/// One moment as the page draws it: the machine's local clock, and the exact UTC instant for the
/// title. The workspace and the Updates section read the same clock; only the reader's timezone differs
/// from the audit's UTC spelling, which stays available on hover.
fn local_moment(milliseconds: u64) -> Option<(String, String)> {
    local_at(milliseconds).map(|at| {
        (
            at.format("%Y-%m-%d %H:%M:%S").to_string(),
            crate::store::format_utc(milliseconds / 1_000),
        )
    })
}

/// The text behind "Copy diagnostics": the HTML page built it from `/api/panel`; the page carries
/// the same facts already, so the server builds it once and the browser only copies it.
fn diagnostics(facts: &PanelFacts) -> String {
    let mut lines = vec![
        "Summrise device diagnostics".to_owned(),
        format!(
            "version {}  channel {}  sha256 {}",
            facts.version,
            facts.channel,
            if facts.sha256.is_empty() {
                "unverified"
            } else {
                facts.sha256.as_str()
            }
        ),
        format!("pid {}", facts.pid),
        format!("data directory: {}", facts.data_dir),
    ];

    match facts
        .console_attempt
        .as_ref()
        .filter(|note| note.attempts > 0)
    {
        Some(note) => {
            let reason = if note.reason.is_empty() {
                "(no reason)"
            } else {
                note.reason.as_str()
            };
            lines.push(format!(
                "console link: retried after {} {} — {}",
                note.attempts,
                failure_noun(note.attempts),
                reason
            ));
        }
        None => lines.push("console link: no failed attempt recorded".to_owned()),
    }

    if let Some(verdict) = facts
        .state
        .as_ref()
        .and_then(|state| state.get("lastVerdict"))
    {
        if let Some(outcome) = verdict.get("outcome").and_then(serde_json::Value::as_str) {
            let detail = verdict
                .get("detail")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            let timestamp = verdict
                .get("ts")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            lines.push(format!("last verdict: {outcome} {detail} at {timestamp}"));
        }
    }

    lines.push("recent events:".to_owned());
    let start = facts.events.len().saturating_sub(10);
    let mut last_tool_line: Option<usize> = None;
    for event in &facts.events[start..] {
        if event.get("event").and_then(serde_json::Value::as_str) == Some("end") {
            if let Some(line) = last_tool_line {
                let ok = event
                    .get("ok")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false);
                lines[line].push_str(if ok { " → ok" } else { " → failed" });
            }
            continue;
        }
        let when = event_time(event);
        if let Some(tool) = event.get("tool").and_then(serde_json::Value::as_str) {
            let decision = event
                .get("decision")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            last_tool_line = Some(lines.len());
            lines.push(format!("  {when}  {tool} {decision}").trim_end().to_owned());
        } else {
            last_tool_line = None;
            let what = event
                .get("event")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| event.to_string());
            lines.push(format!("  {when}  {what}"));
        }
    }

    lines.join("\n")
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    pub(super) fn facts() -> PanelFacts {
        let audit = vec![
            json!({
                "id": 1,
                "ts_ms": 1_761_566_400_000u64,
                "event": "begin",
                "tool": "terminal.create",
                "decision": "allow",
                "transport": "panel"
            }),
            json!({
                "id": 1,
                "ts_ms": 1_761_566_401_000u64,
                "event": "end",
                "ok": true,
                "transport": "panel"
            }),
            json!({ "ts_ms": 1_761_566_402_000u64, "event": "repair" }),
            json!({
                "id": 2,
                "ts_ms": 1_761_566_402_000u64,
                "event": "begin",
                "tool": "runs.exec",
                "decision": "allow",
                "transport": "console"
            }),
            json!({
                "id": 2,
                "ts_ms": 1_761_566_403_000u64,
                "event": "end",
                "ok": false,
                "error_kind": "refused",
                "transport": "console"
            }),
        ];
        let events = audit.clone();
        PanelFacts {
            version: "2.0.3".to_owned(),
            channel: "canary".to_owned(),
            sha256: "b1946ac92492d2347c6235b4d2611184".to_owned(),
            pid: 4242,
            data_dir: "/var/lib/summrise".to_owned(),
            mcp_endpoint: "http://127.0.0.1:18080/mcp".to_owned(),
            token_file: "/var/lib/summrise/token".to_owned(),
            token_command: "cat \"/var/lib/summrise/token\"".to_owned(),
            state: Some(json!({
                "schema": 1,
                "update": {
                    "phase": "idle",
                    "to": null,
                    "outcome": null,
                    "lastResultAtMs": null
                },
                "lastVerdict": {
                    "outcome": "verified",
                    "detail": "the baseline booted",
                    "ts": "2026-10-27T11:00:00Z"
                }
            })),
            events,
            audit: Some(audit),
            audit_truncated: false,
            console_attempt: Some(RetryNote {
                attempts: 2,
                reason: "the tunnel was down".to_owned(),
            }),
            console_url: Some("https://console.example.test".to_owned()),
            sessions: vec![SessionFacts {
                kind: "pty".to_owned(),
                shell: "bash".to_owned(),
                id: "session-1".to_owned(),
                holder: "the panel".to_owned(),
                goal: None,
                goal_by: None,
                open_txn: None,
                open_purpose: None,
                last_call: None,
                last_call_at_ms: None,
                alive: true,
            }],
            txns: Vec::new(),
            panel_token: "a".repeat(64),
        }
    }

    fn opening_tag<'a>(html: &'a str, id: &str) -> &'a str {
        let start = html
            .find('<')
            .and_then(|_| html.find(&format!("id=\"{id}\"")))
            .unwrap_or_else(|| panic!("the page has {id}"));
        let start = html[..start].rfind('<').expect("the element opens");
        let end = html[start..].find('>').expect("the opening tag closes") + start;
        &html[start..=end]
    }

    fn details_block<'a>(html: &'a str, id: &str) -> &'a str {
        let start = html
            .find(&format!("<details id=\"{id}\""))
            .unwrap_or_else(|| panic!("the page has details {id}"));
        let mut cursor = start;
        let mut depth = 0;
        while cursor < html.len() {
            let next_open = html[cursor..].find("<details").map(|at| cursor + at);
            let next_close = html[cursor..].find("</details>").map(|at| cursor + at);
            match (next_open, next_close) {
                (Some(open), Some(close)) if open < close => {
                    depth += 1;
                    cursor = open + "<details".len();
                }
                (_, Some(close)) => {
                    depth -= 1;
                    cursor = close + "</details>".len();
                    if depth == 0 {
                        return &html[start..cursor];
                    }
                }
                (Some(open), None) => {
                    depth += 1;
                    cursor = open + "<details".len();
                }
                (None, None) => break,
            }
        }
        panic!("details {id} closes")
    }

    #[test]
    fn call_pairs_preserves_restart_orphan_and_malformed_line_semantics() {
        let audit = vec![
            serde_json::Value::Null,
            json!({ "event": "begin", "tool": "terminal.write" }),
            json!({ "id": 9, "event": "end", "ok": true }),
            json!({ "id": 7, "event": "begin", "tool": "terminal.write" }),
            json!({ "id": 8, "event": "begin", "tool": "runs.exec" }),
            json!({ "id": 8, "event": "end", "ok": false }),
            json!({ "id": 7, "event": "begin", "tool": "files.read" }),
            json!({ "id": 7, "event": "end", "ok": true }),
        ];

        let pairs: Vec<_> = call_pairs(&audit)
            .into_iter()
            .map(|(begin, end)| {
                (
                    begin.get("id").and_then(serde_json::Value::as_u64),
                    end.and_then(|line| line.get("id").and_then(serde_json::Value::as_u64)),
                )
            })
            .collect();
        assert_eq!(
            pairs,
            vec![(Some(7), None), (Some(8), Some(8)), (Some(7), Some(7))]
        );
    }

    #[test]
    fn workspace_render_shell_has_activity_live_tabs_and_no_timeline() {
        let html = page(&facts(), None, "test-boot").into_string();
        let body = html.split_once("<body").unwrap().1;

        assert_eq!(body.matches("<h1").count(), 1);
        assert!(body.contains("<main id=\"content\" tabindex=\"-1\">"));
        for id in [
            "workspace-events",
            "live-tabs",
            "terminal-pane",
            "browser-pane",
            "files-pane",
            "session-select",
            "follow-current",
        ] {
            assert!(body.contains(&format!("id=\"{id}\"")), "missing {id}");
        }
        let follow = opening_tag(body, "follow-current");
        assert!(follow.contains("aria-pressed=\"true\""));
        assert!(body.split("<a ").skip(1).any(|link| {
            link.contains("href=\"?view=work&amp;session=session-1\"")
                && link.contains("data-session=\"session-1\"")
        }));
        // R10-365: Activity is a first-class destination of the single rail; the typed-card rows
        // must be present, while the legacy raw `timeline-row` stays forbidden.
        assert!(body.contains("data-machine-view=\"activity\""));
        assert!(body.contains("data-view-pane=\"activity\""));
        // Either the typed-card renderer or a closed empty key owns the timeline region; the old
        // assertion only proved what was absent, never that the Ops surface was actually rendered.
        assert!(body.contains("data-ui-card=") || body.contains("data-empty-key="));
        assert!(!body.contains("<li class=\"timeline-row"));
        assert!(opening_tag(body, "terminal-pane").contains("data-session=\"session-1\""));
    }

    #[test]
    fn workspace_render_live_ssh_selection_is_attached() {
        let mut facts = facts();
        facts.sessions[0].kind = "ssh".to_owned();
        let html = page(&facts, None, "test-boot").into_string();
        assert!(opening_tag(&html, "terminal-pane").contains("data-session=\"session-1\""));
    }

    #[test]
    fn workspace_render_stale_closed_selection_is_not_replaced() {
        let mut facts = facts();
        facts.sessions[0].alive = false;
        let html = page(&facts, Some("session-1"), "test-boot").into_string();
        assert!(opening_tag(&html, "terminal-pane").contains("data-session=\"session-1\""));
    }

    /// P7: the rail's dot is colour only; the live/ended state it encodes is also text, so the
    /// state is not conveyed by colour alone (WCAG 1.4.1).
    #[test]
    fn workspace_session_rail_states_live_or_ended_in_text() {
        let live = page(&facts(), None, "test-boot").into_string();
        let link = live
            .split("term-session-link rail-item")
            .nth(1)
            .expect("the live session rail link");
        assert!(
            link.contains(r#"<span class="sr-only">live, </span>"#),
            "a live session states its state: {link}"
        );

        let mut facts = facts();
        facts.sessions[0].alive = false;
        let ended = page(&facts, None, "test-boot").into_string();
        let link = ended
            .split("term-session-link rail-item")
            .nth(1)
            .expect("the ended session rail link");
        assert!(
            link.contains(r#"<span class="sr-only">ended, </span>"#),
            "an ended session states its state: {link}"
        );
    }

    #[test]
    fn workspace_render_unknown_explicit_selection_is_not_replaced() {
        let html = page(&facts(), Some("session-missing"), "test-boot").into_string();
        assert!(opening_tag(&html, "terminal-pane").contains("data-session=\"session-missing\""));
    }

    #[test]
    fn workspace_render_keeps_machine_actions_and_closed_serial_details() {
        let html = page(&facts(), None, "test-boot").into_string();
        let machine = details_block(&html, "machine-details");

        for marker in [
            "action=\"/panel/enroll\"",
            "action=\"/api/panel/update\"",
            "id=\"update-now\"",
            "id=\"update-status\"",
            "id=\"local-config\"",
            "id=\"copy-local\"",
            ">Diagnostics<",
            "id=\"state\"",
            "id=\"events\"",
        ] {
            assert!(machine.contains(marker), "Machine details lacks {marker}");
        }
        let serial = details_block(&html, "term-serial-details");
        assert!(serial.contains("<summary>Open serial…</summary>"));
        assert!(!opening_tag(&html, "term-serial-details").contains(" open"));
        assert!(serial.contains("id=\"term-port\""));
        assert!(serial.contains("id=\"term-baud\""));
        assert!(serial.contains("id=\"term-serial\""));
    }

    /// P8: the update check is a real request; it disables its control while in flight and says
    /// what is happening, so a double submit cannot start two checks.
    #[test]
    fn the_update_check_has_a_busy_state_and_cannot_double_submit() {
        let js = include_str!("../assets/panel-workspace.js");
        for snippet in [
            "form[action='/api/panel/update']",
            "updateButton.disabled = true",
            "updateButton.setAttribute(\"aria-busy\", \"true\")",
            "updateButton.textContent = \"Checking for updates…\"",
            "window.addEventListener(\"pageshow\"",
        ] {
            assert!(
                js.contains(snippet),
                "the update busy state needs {snippet}"
            );
        }
    }

    /// J5-A3: a failing poll retries a bounded number of times, then says the feed is stale
    /// instead of rescheduling itself forever (a rotated token would poll a 403 every second).
    #[test]
    fn the_workspace_poll_retry_is_bounded_and_says_when_it_is_stale() {
        let js = include_str!("../assets/panel-workspace.js");
        assert!(
            js.contains("const WORKSPACE_RETRY_LIMIT = 3"),
            "the retry is bounded: {js}"
        );
        assert!(
            js.contains("workspaceFailures += 1"),
            "failures are counted"
        );
        assert!(
            js.contains("workspaceFailures < WORKSPACE_RETRY_LIMIT"),
            "the loop stops rescheduling at the limit"
        );
        assert!(
            js.contains("Live updates stale. Reload to retry."),
            "the stopped loop says how to retry"
        );
    }

    /// A11y S2: the phone Work sheet is `role=dialog aria-modal=true`, so Tab must stay inside the
    /// detail while it is open, and closing must return focus to the row that opened it.
    #[test]
    fn the_phone_work_sheet_traps_tab_and_restores_focus() {
        // Git checks this asset out with CRLF on Windows; normalise before matching the
        // multi-line snippets below so the source-shape assertion is line-ending agnostic.
        let js = include_str!("../assets/panel-workspace.js").replace("\r\n", "\n");
        for snippet in [
            "function sheetFocusStops()",
            "event.key !== \"Tab\"",
            "sheetDetail.contains(active)",
            "event.preventDefault();\n      last.focus();",
            "event.preventDefault();\n      first.focus();",
            "sheetTrigger.focus();",
            "sheetMaster.removeAttribute(\"inert\")",
        ] {
            assert!(js.contains(snippet), "the modal sheet needs {snippet}");
        }
    }

    #[test]
    fn a3_local_workspace_keeps_navigation_tasks_and_support_reachable() {
        let html = page(&facts(), None, "test-boot").into_string();
        let body = html.split_once("<body").unwrap().1;
        let navigation = body
            .split_once("aria-label=\"Machine navigation\"")
            .expect("the single four-destination rail")
            .1
            .split_once("</nav>")
            .unwrap()
            .0;
        // Exactly one current route per nav surface; the runtime JS keeps one page token per
        // document. All four destinations are present exactly once on this surface.
        assert_eq!(navigation.matches("aria-current=\"page\"").count(), 1);
        for view in ["overview", "activity", "live", "machine"] {
            assert!(
                navigation.contains(&format!("data-machine-view=\"{view}\"")),
                "{view}"
            );
        }
        assert!(body.contains("data-active-view=\"true\""));
        assert!(body.contains("href=\"/panel\""));
        assert!(body.contains("href=\"/activity\""));
        assert!(!body.contains("aria-label=\"Workspace views\""));
        assert!(!navigation.contains(&facts().panel_token));
        assert!(body.contains("id=\"workspace-events\""));
        assert!(body.contains("id=\"terminal-pane\""));
        let machine = details_block(body, "machine-details");
        assert!(machine.contains("id=\"console-settings\""));
        assert!(machine.contains("id=\"mcp\""));
        assert!(machine.contains("id=\"maintenance\""));
        assert!(machine.contains("id=\"machine-diagnostics\""));
        assert!(machine.contains("id=\"state\""));
        assert!(machine.contains("id=\"update-now\""));
        assert_eq!(body.matches("<main ").count(), 1);
        assert_eq!(body.matches("<h1").count(), 1);
    }

    #[test]
    fn console_action_opens_external_destination_without_retargeting_local_actions() {
        let linked = facts();
        let html = page(&linked, None, "test-boot").into_string();
        let anchors: Vec<_> = html
            .split("<a ")
            .skip(1)
            .map(|link| link.split_once("</a>").unwrap().0)
            .collect();
        let console = anchors
            .iter()
            .find(|link| link.ends_with(">Open console"))
            .expect("linked machine has a console action");
        assert!(console.contains("href=\"https://console.example.test\""));
        assert!(
            console.contains("target=\"_blank\""),
            "external console must use the existing new-window navigation door: {console}"
        );
        assert!(console.contains("rel=\"noopener noreferrer\""));
        assert!(!console.contains(&linked.panel_token));
        for link in anchors
            .iter()
            .filter(|link| link.contains("href=\"#") || link.contains("href=\"/"))
        {
            assert!(
                !link.contains("target="),
                "local navigation stays in this page: {link}"
            );
        }
        assert!(anchors
            .iter()
            .any(|link| link.contains("href=\"/panel?view=machine#machine-details\"")));

        let mut unlinked = linked;
        unlinked.console_url = None;
        let html = page(&unlinked, None, "test-boot").into_string();
        assert!(!html.contains(">Open console</a>"));
        let enroll = html
            .split("<a ")
            .skip(1)
            .map(|link| link.split_once("</a>").unwrap().0)
            .find(|link| link.ends_with(">Enroll this machine"))
            .expect("unlinked machine keeps local enrollment entry");
        assert!(enroll.contains("href=\"/panel?view=machine#enroll-form\""));
        assert!(!enroll.contains("target="));
    }

    // Removing the skip destination, serial labels, protected actions or visible primary enrollment
    // would leave keyboard operators unable to find or safely use the same machine controls.
    #[test]
    fn panel_navigation_and_forms_preserve_operator_actions() {
        let mut first = facts();
        first.console_url = None;
        first.console_attempt = None;
        let html = page(&first, None, "test-boot").into_string();
        let body = html.split("<body").nth(1).unwrap();
        let first_link = body
            .split("<a ")
            .nth(1)
            .unwrap()
            .split("</a>")
            .next()
            .unwrap();
        assert!(
            first_link.contains("href=\"#content\""),
            "skip is the first link"
        );
        assert!(html.contains("data-machine-view=\"overview\" data-active-view=\"true\""));
        assert!(html.contains("data-machine-view=\"machine\""));
        assert!(
            html.contains("href=\"/activity\""),
            "the /activity alias stays in Work"
        );
        assert_eq!(html.matches("<h1").count(), 1);
        assert!(html.contains("<main id=\"content\" tabindex=\"-1\">"));
        assert!(html.contains("<label for=\"term-port\">Serial port</label>"));
        assert!(html.contains("<label for=\"term-baud\">Baud rate</label>"));
        assert!(html.contains(
            "class=\"final-btn\" href=\"/panel?view=machine#enroll-form\">Enroll this machine</a>"
        ));
        for (action, fields) in [
            (
                "/panel/enroll",
                vec![
                    "panel_token",
                    "console_url",
                    "code",
                    "force",
                    "allow_plaintext",
                ],
            ),
            ("/api/panel/update", vec!["panel_token"]),
        ] {
            let form = html
                .split("<form ")
                .skip(1)
                .find(|form| form.contains(&format!("action=\"{action}\"")))
                .unwrap()
                .split("</form>")
                .next()
                .unwrap();
            for field in fields {
                assert!(
                    form.contains(&format!("name=\"{field}\"")),
                    "{action}: {field}"
                );
            }
            assert!(form.contains(&format!("value=\"{}\"", first.panel_token)));
        }
        assert!(
            !html.contains("id=\"sidebar-copy-status\""),
            "the sidebar copy action is gone"
        );
        assert!(html.contains("id=\"machine-copy-status\" role=\"status\""));
        assert!(
            !html.contains("id=\"copy-status\""),
            "copy-status id must be unique per instance"
        );
        let connected = page(&facts(), None, "test-boot").into_string();
        assert!(connected.contains(
            "class=\"final-btn\" href=\"https://console.example.test\" target=\"_blank\" rel=\"noopener noreferrer\">Open console</a>"
        ));
        let sections: Vec<_> = [
            "id=\"workspace-events\"",
            "id=\"terminal\"",
            "id=\"machine-details\"",
            "id=\"console-settings\"",
            "id=\"mcp\"",
            "id=\"maintenance\"",
            "id=\"machine-diagnostics\"",
        ]
        .iter()
        .map(|id| html.find(id).expect(id))
        .collect();
        assert!(sections.windows(2).all(|pair| pair[0] < pair[1]));
    }

    /// **THE PANEL IS ON THE SAME TYPE SCALE, BY NAME.** Eighteen declarations resolved to seven
    /// sizes no reader could rank, because the panel used `rem` while the console used `px` and no
    /// gate read either. The first fix pinned the pixels; this one pins the shared steps themselves
    /// (`--fs-2xs` … `--fs-xl`), so the two surfaces cannot drift apart again — a raw pixel value is
    /// now the failure, not a value outside a list.
    #[test]
    fn the_panel_uses_the_shared_type_scale() {
        const ALLOWED: [&str; 9] = [
            "--fs-2xs",
            "--fs-xs",
            "--fs-sm",
            "--fs-base",
            "--fs-md",
            "--fs-lg",
            "--fs-xl",
            "--fs-goal",
            "--fs-purpose",
        ];
        let mut rest = COMPONENTS;
        let mut seen = std::collections::BTreeSet::new();
        while let Some(at) = rest.find("font-size:") {
            let after = &rest[at + "font-size:".len()..];
            let end = after.find([';', '}']).unwrap_or(after.len());
            let value = after[..end].trim();
            if !value.starts_with("inherit") {
                seen.insert(value.to_owned());
                assert!(
                    ALLOWED.iter().any(|token| value.contains(token)),
                    "font-size:{value} is not one of the shared steps {ALLOWED:?}"
                );
            }
            rest = &after[end..];
        }
        assert!(!seen.is_empty(), "the panel declares no font sizes at all");
    }

    /// **SPACING IS THE RHYTHM, AND THE RHYTHM IS THE TOKENS.** Sixty-one padding, margin and gap
    /// declarations used ten pixel values; nine of them were exactly the shared steps and the tenth
    /// (32) was a step the scale was missing. They are tokens now, and a bare length in one of those
    /// properties is the failure.
    #[test]
    fn the_panel_uses_the_shared_spacing_steps() {
        const PROPERTIES: [&str; 5] = ["padding", "margin", "gap", "row-gap", "column-gap"];
        let mut rest = COMPONENTS;
        let mut seen = 0;
        while let Some(at) = PROPERTIES
            .iter()
            .filter_map(|name| rest.find(&format!("{name}:")))
            .min()
        {
            let after = &rest[at..];
            let end = after.find([';', '}']).unwrap_or(after.len());
            let declaration = &after[..end];
            seen += 1;
            assert!(
                !declaration.contains("px"),
                "spacing is written in pixels: {declaration}"
            );
            rest = &after[end..];
        }
        assert!(seen > 0, "the panel declares no spacing at all");
    }

    /// **A TRACKING VALUE IS A STEP, NOT A NUMBER.** The panel set 0.08, 0.05 and -0.02 by hand while
    /// the console set 0.05, 0.04 and -0.011: six numbers for three intents, and nothing read either
    /// sheet. The steps are tokens now (`--tracking-eyebrow`, `--tracking-label`, `--tracking-tight`),
    /// and a bare length here is the failure.
    #[test]
    fn the_panel_uses_the_shared_tracking_steps() {
        let mut rest = COMPONENTS;
        let mut seen = 0;
        while let Some(at) = rest.find("letter-spacing:") {
            let after = &rest[at + "letter-spacing:".len()..];
            let end = after.find([';', '}']).unwrap_or(after.len());
            let value = after[..end].trim();
            seen += 1;
            assert!(
                value.starts_with("var(--tracking-") || value == "normal" || value == "inherit",
                "letter-spacing:{value} is not a shared step"
            );
            rest = &after[end..];
        }
        assert!(seen > 0, "the panel declares no letter spacing at all");
    }

    /// The panel's primary action and its console chip were the two places the surface claimed
    /// something the tokens or the process could not back up.
    #[test]
    fn the_primary_action_and_the_console_chip_tell_the_truth() {
        let css = COMPONENTS;
        assert!(
            css.contains("background: var(--accent-solid); color: var(--accent-fg)"),
            "the submit button must be the measured pair: --accent is a foreground, not a fill"
        );
        assert!(
            !css.contains("background: var(--accent); color: #fff"),
            "a fill drawn in the accent's foreground value is not the measured pair"
        );
        assert!(
            css.contains("#term-pty, #term-serial, #term-close"),
            "the terminal's five controls must not fall back to UA defaults"
        );
        let html = page(&facts(), None, "test-boot").into_string();
        assert!(
            html.contains("retried after 2 failed attempts"),
            "a recorded failure is named: {html}"
        );

        let mut first = facts();
        first.console_attempt = None;
        first.console_url = None;
        let html = page(&first, None, "test-boot").into_string();
        assert!(
            !html.contains("no failed attempt since this process started"),
            "an unlinked card does not print a row about a link that does not exist: {html}"
        );
        assert!(
            html.contains("In the console, create a one-time enrollment code"),
            "the card carries the instruction instead: {html}"
        );
        assert!(
            html.contains(r#"<span id="console-chip" class="chip muted">"#),
            "and the chip beside the title carries the state: {html}"
        );
        assert!(
            !html.contains("class=\"chip ok\" id=\"console-chip\""),
            "the chip must not be green when nothing was observed: {html}"
        );
    }

    /// One rule by its exact opening selector, out of the panel's own sheet.
    pub(super) fn rule<'a>(css: &'a str, selector: &str) -> &'a str {
        let needle = format!("{selector} {{");
        let at = css
            .find(&needle)
            .unwrap_or_else(|| panic!("the sheet styles {selector}: {css}"));
        let open = at + needle.len() - 1;
        let close = css[open..].find('}').expect("the rule closes") + open;
        &css[at..=close]
    }

    /// Product-visible markup minus the hidden Copy diagnostics payload. The payload intentionally
    /// keeps raw support facts, so a product-copy leak check must look at what a reader sees.
    pub(super) fn visible_page(html: &str) -> String {
        let marker = r#"<pre id="diagnostics" hidden>"#;
        let (before, after) = html
            .split_once(marker)
            .unwrap_or_else(|| panic!("the diagnostics payload is in the page"));
        let (_, tail) = after.split_once("</pre>").expect("the payload closes");
        format!("{before}{tail}")
    }

    /// The forced-colors fallback block, by its media query.
    fn forced_colors(css: &str) -> &str {
        let at = css
            .find("@media (forced-colors: active)")
            .expect("the sheet has a forced-colors fallback");
        let open = css[at..].find('{').expect("the media opens") + at;
        let close = css[open..].rfind('}').expect("the media closes") + open;
        &css[at..=close]
    }

    /// **THE PANEL'S FOCUS RING IS THE SAME VISIBLE ACCENT OUTLINE, NOT A 1.37:1 HALO.** The shipped
    /// 2 px `--accent` outline measures 4.84:1 on the paper; a forced-colors session, which drops
    /// shadows and sometimes the author's colours, keeps a `CanvasText` ring.
    #[test]
    fn the_panel_focus_ring_is_the_same_outline() {
        let focus = rule(COMPONENTS, ":focus-visible");
        assert!(
            focus.contains("outline: 2px solid var(--accent)")
                && focus.contains("outline-offset: 2px"),
            "the panel focuses with the accent outline: {focus}"
        );
        assert!(
            !focus.contains("outline: none"),
            "the panel does not hide the outline behind a halo: {focus}"
        );
        let forced = forced_colors(COMPONENTS);
        assert!(
            forced.contains("outline: 2px solid CanvasText"),
            "a forced-colors session keeps a visible ring: {forced}"
        );
    }

    /// The current Session's goal remains a badged claim in the document face, not an instruction.
    #[test]
    fn the_panel_goal_is_set_in_the_document_face() {
        let mut facts = facts();
        facts.sessions[0].goal = Some("ship the installer".to_owned());
        facts.sessions[0].goal_by = Some("token srm_7f".to_owned());
        let html = page(&facts, None, "test-boot").into_string();
        assert!(
            html.contains(r#"<p class="workspace-goal">"#),
            "the workspace draws the goal line: {html}"
        );
        assert!(html.contains("ship the installer"));
        let goal = rule(panel_workspace::WORKSPACE_COMPONENTS, ".workspace-goal");
        assert!(goal.contains("font-family:var(--font-serif)"));
    }

    /// **THE TERMINAL'S CANVAS IS THE SHEET, EVEN WITHOUT THE SHEET.** The page reads `--term-canvas`,
    /// but a page rendered on its own must still be the device surface: the script's hard-coded fallbacks are the
    /// light palette's values, not the previous warm palette.
    #[test]
    fn the_panel_terminal_canvas_is_the_sheet() {
        let js = include_str!("../assets/panel-terminal.js");
        assert!(
            js.contains(r##"token("--term-canvas", token("--surface", "#ffffff"))"##),
            "the canvas falls back to the sheet: {js}"
        );
        assert!(
            !js.contains("#fbf9f4"),
            "the terminal's fallback canvas is not the previous warm paper: {js}"
        );
        for (token, value) in [
            ("--ink", "#22312c"),
            ("--accent", "#335f51"),
            ("--term-selection", "rgba(51,95,81,.18)"),
        ] {
            let read = format!(r#"token("{token}", "{value}")"#);
            assert!(
                js.contains(&read),
                "the {token} fallback is the the device surface value: {js}"
            );
        }
        assert!(
            js.contains("getComputedStyle(document.documentElement)"),
            "the theme still reads the page's tokens: {js}"
        );
        assert!(
            js.contains("getComputedStyle(document.body)"),
            "the S5 light/dark tokens live on body, not :root: {js}"
        );
        assert!(
            !js.contains("#a855f7") && !js.contains("#0891b2"),
            "the hardcoded sub-4.5 brights are gone: {js}"
        );
    }

    /// A failed poll or keystroke used to be retried/swallowed behind a "live" label forever.
    /// The pane now stops after a bounded number of failures, states the reason, and offers Reconnect.
    #[test]
    fn the_panel_terminal_surfaces_connection_loss_and_offers_reconnect() {
        let js = include_str!("../assets/panel-terminal.js");
        assert!(
            js.contains("disconnected: ${reason} · Reconnect to resume"),
            "a lost poll connection is stated, not hidden: {js}"
        );
        assert!(
            js.contains("keystroke not delivered: ${reason}"),
            "a failed write is surfaced instead of swallowed: {js}"
        );
        assert!(
            js.contains("const POLL_RETRY_LIMIT = 3"),
            "the poll retry is bounded: {js}"
        );
        assert!(
            js.contains("generation === loopGeneration"),
            "Reconnect replaces the old read loop: {js}"
        );
        assert!(
            js.contains(r#"document.getElementById("term-reconnect")"#),
            "the Reconnect control is wired: {js}"
        );
        assert!(
            js.contains("}, true).catch((error) => {"),
            "the write is checked for an HTTP error instead of being swallowed: {js}"
        );
    }

    /// P0: the light terminal used to paint the dark root palette on a forced-white canvas
    /// (green 1.54:1). Every ANSI role is now an S5 body token with >=4.5:1 on that canvas,
    /// and the four dead `.xterm-foreground-*` selectors became real `.xterm-fg-N` rules.
    #[test]
    fn light_terminal_ansi_is_aa_on_white_and_matches_xterm_classes() {
        let css = FINAL_S5;
        let light = css
            .split("body.local-workspace {")
            .nth(1)
            .expect("the light body scope")
            .split('}')
            .next()
            .unwrap();
        let value = |name: &str| -> String {
            light
                .split(';')
                .map(|decl| {
                    let decl = decl.trim();
                    if decl.starts_with("/*") {
                        decl.split("*/").last().unwrap_or("").trim()
                    } else {
                        decl
                    }
                })
                .find_map(|decl| {
                    decl.strip_prefix(&format!("{name}:"))
                        .map(str::trim)
                        .map(str::to_owned)
                })
                .unwrap_or_else(|| panic!("light S5 declares {name}: {light}"))
        };
        for (name, role) in [
            ("--ink", "black"),
            ("--term-red", "red"),
            ("--term-green", "green"),
            ("--term-yellow", "yellow"),
            ("--term-blue", "blue"),
            ("--term-magenta", "magenta"),
            ("--term-cyan", "cyan"),
            ("--muted", "white"),
            ("--term-bright-black", "bright black"),
            ("--term-bright-red", "bright red"),
            ("--term-bright-green", "bright green"),
            ("--term-bright-yellow", "bright yellow"),
            ("--term-bright-blue", "bright blue"),
            ("--term-bright-magenta", "bright magenta"),
            ("--term-bright-cyan", "bright cyan"),
            ("--term-bright-white", "bright white"),
        ] {
            let ratio = contrast_ratio(&value(name), "#ffffff");
            assert!(
                ratio >= 4.5,
                "{role} ({name}) must reach AA on the white canvas: {ratio:.2}:1"
            );
        }
        let faint = contrast_ratio(&value("--faint"), "#ffffff");
        assert!(
            faint >= 4.5,
            "the documented S5 faint adaptation must reach AA: {faint:.2}:1"
        );
        assert!(!css.contains("--faint:#8b8b90"), "the 3.39:1 faint is gone");
        assert!(
            css.contains("--term-magenta:#d2a8ff") && css.contains("--term-bright-cyan:#22d3ee"),
            "dark mode keeps its own AA palette"
        );
        for n in 1..=15 {
            assert!(
                css.contains(&format!(".final-live .xterm .xterm-fg-{n} {{")),
                "xterm's DOM renderer emits xterm-fg-{n}"
            );
        }
        assert!(
            !css.contains("xterm-foreground-"),
            "the selectors that matched nothing are removed"
        );
    }

    /// The 12px floor applies to every visible label, including the small mobile metadata that
    /// used to be 9.5-11.5px. Truncation, not shrinking type, keeps the sticky header stable.
    #[test]
    fn final_panel_text_never_drops_below_12px() {
        let css = style_sheet();
        for selector in [
            ".final-machine-card .card-version",
            ".final-machine-card .card-scope",
            ".final-copy",
            ".final-pill",
            ".final-stat .label",
            ".final-detail .crumb",
            ".settings-row > summary .row-title small",
            ".final-mobile-summary .card-version",
            ".final-mobile-summary .card-scope",
            ".local-tabbar a",
        ] {
            let text = rule(&css, selector);
            assert!(
                text.contains("font-size:12px")
                    || text.contains("font-size:12.5px")
                    || text.contains("font-size:13px"),
                "{selector} must stay at or above the 12px floor: {text}"
            );
        }
        assert!(
            rule(&css, ".final-stat .value").contains("overflow-wrap:anywhere"),
            "long version/channel strings wrap instead of overflowing the mobile strip"
        );
    }

    /// Unique ids, resolvable anchors, a named stat group and non-duplicated SVG defs.
    #[test]
    fn final_panel_a11y_ids_anchors_and_groups_are_resolvable() {
        let html = page(&facts(), None, "test-boot").into_string();
        let id = "machine-copy-status";
        assert_eq!(
            html.matches(&format!("id=\"{id}\"")).count(),
            1,
            "{id} must appear exactly once"
        );
        assert!(
            !html.contains("id=\"sidebar-copy-status\""),
            "no sidebar copy status remains"
        );
        assert!(
            !html.contains("id=\"copy-status\""),
            "no duplicate copy status"
        );
        assert!(
            html.contains("role=\"group\" aria-label=\"Machine at a glance\""),
            "the stat strip has an accessible grouping"
        );
        assert!(
            html.contains("href=\"/panel?view=machine#machine-details\"")
                && html.contains("href=\"/panel?view=machine#updates\""),
            "both in-page links reach a view where their target is visible"
        );
        assert_eq!(html.matches("id=\"summrise-sky\"").count(), 1);
        assert_eq!(
            html.matches("id=\"summrise-sky-mobile\"").count(),
            0,
            "one painted brand mark: the duplicate mobile copy is gone"
        );
        assert!(
            html.contains("aria-hidden=\"true\" focusable=\"false\""),
            "the decorative brand mark is hidden from assistive tech"
        );
    }

    /// The keyboard contract lives in the assets: roving tabs, Escape/focus restore on the
    /// mobile sheet, a hash handler that opens collapsed details, and scoped copy feedback.
    #[test]
    fn final_panel_keyboard_and_copy_feedback_follow_the_active_control() {
        let js = include_str!("../assets/panel-workspace.js");
        for snippet in [
            "tab.tabIndex = 0",
            "event.key === \"Escape\"",
            "sheetTrigger.focus()",
            "sheetMaster.setAttribute(\"inert\", \"\")",
            "window.addEventListener(\"hashchange\", openHashTarget)",
        ] {
            assert!(
                js.contains(snippet),
                "the keyboard contract needs {snippet}"
            );
        }
        assert!(
            COPY_SCRIPT.contains("button.closest(\".local-sidebar, .machine-details\")"),
            "copy feedback resolves in the button's own view"
        );
    }

    /// Rendered current-page semantics belong to the nav the reader can actually see: the desktop
    /// rail at wide widths and the bottom app bar on a phone. A closed disclosure is not a nav.
    #[test]
    fn the_rendered_current_marker_is_owned_by_the_visible_nav() {
        let js = include_str!("../assets/panel-workspace.js");
        assert!(
            js.contains("document.querySelector(\"nav.local-tabbar\")"),
            "the runtime must be able to mark the visible phone app bar"
        );
        assert!(
            js.contains("removeAttribute(\"aria-current\")") && js.contains("setAttribute(\"aria-current\", \"page\")"),
            "the runtime moves the single page token to the rendered nav, clearing closed menu links"
        );
        assert!(
            js.contains("window.matchMedia(\"(max-width: 700px)\")"),
            "the owner follows the same breakpoint as the CSS nav surfaces"
        );
    }

    /// Write the panel for a screenshot pass, the way the console's own review renderer does.
    ///
    /// Ignored by default — it writes files and exists to be looked at:
    ///   SUMMRISE_PANEL_DIR=/tmp/panel cargo test -p summrise-device --bin summrise-device \
    ///       -- --ignored render_panel_for_review
    #[test]
    #[ignore = "writes review pages; the CI step \"the device panel fits the window\" runs it by name with --ignored"]
    fn render_panel_for_review() {
        let Some(dir) = std::env::var_os("SUMMRISE_PANEL_DIR") else {
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).expect("the review directory");
        std::fs::write(
            dir.join("panel.html"),
            page(&facts(), None, "test-boot").into_string(),
        )
        .expect("the panel is written");
        let mut empty = facts();
        empty.sessions.clear();
        empty.events.clear();
        empty.audit = Some(Vec::new());
        empty.state = None;
        std::fs::write(
            dir.join("panel-empty.html"),
            page(&empty, None, "test-boot").into_string(),
        )
        .expect("the empty panel is written");

        let mut fresh = facts();
        fresh.sessions.clear();
        fresh.events.clear();
        fresh.audit = Some(Vec::new());
        fresh.state = None;
        fresh.console_url = None;
        fresh.console_attempt = None;
        std::fs::write(
            dir.join("panel-fresh.html"),
            page(&fresh, None, "test-boot").into_string(),
        )
        .expect("the first-run panel is written");

        let mut working = facts();
        working.sessions[0].goal = Some("Ship the isolated workspace".to_owned());
        working.sessions[0].goal_by = Some("fixture author".to_owned());
        working.sessions[0].open_txn = Some("txn-working".to_owned());
        working.sessions[0].open_purpose = Some("Verify the rendered panel".to_owned());
        working.audit = Some(vec![
            json!({"id":1,"ts_ms":1_761_566_400_000u64,"event":"begin","tool":"terminal.create",
                "decision":"allow","transport":"panel","args":"session=session-1"}),
            json!({"id":1,"ts_ms":1_761_566_401_000u64,"event":"end","ok":true,
                "outcome":"opened","transport":"panel"}),
        ]);
        std::fs::write(
            dir.join("panel-workspace-working.html"),
            page(&working, Some("session-1"), "test-boot").into_string(),
        )
        .expect("the working Session workspace is written");

        let mut machine = facts();
        machine.sessions.clear();
        machine.txns.clear();
        machine.audit = Some(vec![
            json!({"id":2,"ts_ms":1_761_566_402_000u64,"event":"begin","tool":"runs.exec",
                "decision":"allow","transport":"loopback","args":"command=cargo test"}),
            json!({"id":2,"ts_ms":1_761_566_403_000u64,"event":"end","ok":true,
                "outcome":"exit status 0","transport":"loopback"}),
        ]);
        std::fs::write(
            dir.join("panel-workspace-machine.html"),
            page(&machine, Some("machine"), "test-boot").into_string(),
        )
        .expect("the Machine work workspace is written");

        let mut bounded = facts();
        bounded.sessions.clear();
        bounded.txns.clear();
        let long = "VeryLongWorkspaceSegment超长工作目录".repeat(12);
        bounded.data_dir = format!("/tmp/{long}/summrise");
        (bounded.token_file, bounded.token_command) = token_facts(&bounded.data_dir);
        bounded.console_url = Some(format!("https://console.example.test/{long}"));
        let mut lines = vec![json!({
            "id": 0,
            "ts_ms": 1_761_566_400_000u64 - 60_000,
            "event": "begin",
            "tool": "host.facts",
            "decision": "allow",
            "transport": "loopback"
        })];
        for index in 0..100u64 {
            let at = 1_761_566_400_000u64 + index * 60_000;
            let tool = if index % 2 == 0 {
                "host.facts"
            } else {
                "runs.exec"
            };
            lines.push(json!({
                "id": index + 1,
                "ts_ms": at,
                "event": "begin",
                "tool": tool,
                "decision": "allow",
                "args": if tool == "runs.exec" { format!("command={long}") } else { String::new() },
                "transport": if index % 3 == 0 { "console" } else { "loopback" }
            }));
            lines.push(json!({
                "id": index + 1,
                "ts_ms": at + 1_000,
                "event": "end",
                "ok": index % 17 != 0,
                "error_kind": if index % 17 == 0 { Some("refused") } else { None },
                "transport": if index % 3 == 0 { "console" } else { "loopback" }
            }));
        }
        bounded.events = lines[lines.len() - 10..].to_vec();
        bounded.audit = Some(lines[lines.len() - TIMELINE_LINES..].to_vec());
        bounded.audit_truncated = true;
        std::fs::write(
            dir.join("panel-workspace-bounded-long.html"),
            page(&bounded, Some("machine"), "test-boot").into_string(),
        )
        .expect("the bounded long workspace is written");
    }

    #[test]
    fn the_page_renders_every_section_from_the_facts() {
        let html = page(&facts(), None, "test-boot").into_string();

        for fact in [
            "Connect a client",
            "Terminal",
            "Build",
            "Console",
            "Open console",
            "Diagnostics",
            "Updates",
            "AI activity",
            "Live view",
            "Machine details",
            "Open serial…",
            "Browser",
            "Files",
            "Check for updates now",
            "idle",
            "never",
            "id=\"state\"",
            "Recent events",
            "canary",
            "v2.0.3",
            "http://127.0.0.1:18080/mcp",
            "/var/lib/summrise/token",
            "cat &quot;/var/lib/summrise/token&quot;",
            "The path below is where it reads the token",
            "verified",
            "retried after 2 failed attempts",
            "the tunnel was down",
            "pty",
            "bash",
            "session-1",
        ] {
            assert!(
                html.contains(fact),
                "{fact:?} is missing from the page: {html}"
            );
        }
        assert!(
            html.contains(&format!(
                r#"<meta name="summrise-panel" content="{}">"#,
                "a".repeat(64)
            )),
            "the script and the form read this boot's token from the meta tag"
        );
        assert!(
            html.contains(r#"<pre id="diagnostics" hidden>"#),
            "the diagnostics text is rendered by the server and only copied by the browser"
        );
        assert!(
            html.contains(r#"<script src="/panel/panel-workspace.js"></script>"#)
                && !html.contains(r#"<script src="/panel/xterm.js"></script>"#),
            "Overview loads the workspace client but never the xterm parse at DCL"
        );
        assert!(
            page_with_view(&facts(), None, Some("live"), "test-boot")
                .into_string()
                .contains(r#"<script src="/panel/xterm.js"></script>"#),
            "the Terminal view loads xterm on its own page"
        );
        assert!(html.contains(r#"action="/panel/enroll""#));
        assert!(html.contains(r#"name="panel_token""#));
        let live_html = page_with_view(&facts(), None, Some("live"), "test-boot").into_string();
        assert!(live_html.contains("/panel/panel-terminal.js"));
        assert!(html.contains(r#"<script src="/panel/panel-workspace.js"></script>"#));
        assert!(live_html.contains("/panel/xterm.js"));
        assert!(live_html.contains("/panel/addon-fit.js"));
        assert!(
            html.contains(r#"id="no-events" hidden"#),
            "a recorded event hides the empty-state line"
        );
        assert!(
            html.contains(summrise_ui::TOKENS),
            "the page renders the shared tokens, so its palette is the console's"
        );
        assert!(
            html.contains(r#"<header class="topbar local-topbar final-head">"#)
                && html.contains(r#"class="ops-status" aria-label="Machine status""#),
            "the page shell is the console's: a top bar and one status strip"
        );
        assert!(
            html.contains("Machine · Runtime")
                && html.contains("Machine details")
                && !html.contains(r#"class="statusbar""#)
                && !html.contains(r#"class="side""#),
            "one status strip owns the facts; there is no duplicate footer line"
        );
        // R10-365: version appears exactly once, in the Overview version tile — never in a sidebar,
        // mobile summary, footer or duplicate Machine build row.
        assert_eq!(
            html.matches("v2.0.3").count(),
            1,
            "the version string is stated exactly once"
        );
        assert!(
            html.contains("&lt;contents of /var/lib/summrise/token&gt;"),
            "the config block shows the placeholder where the token goes"
        );
    }

    #[test]
    fn the_status_strip_labels_a_dev_build_instead_of_borrowing_a_channel() {
        let mut dev = facts();
        dev.sha256.clear();
        dev.version = "0.1.0".to_owned();
        dev.channel = "stable".to_owned();
        let html = page(&dev, None, "test-boot").into_string();
        assert!(
            html.contains("v0.1.0") && html.contains("dev build · unsigned checkout"),
            "the version tile and the unsigned-channel row tell one truthful story: {html}"
        );
        assert!(
            html.contains("unverified"),
            "an unsigned checkout states it has no verified digest"
        );
        assert!(
            !html.contains("v0.1.0 · Stable") && !html.contains(">stable</dd>"),
            "a dev binary is never presented as a signed Stable release"
        );
    }

    #[test]
    fn the_workspace_shell_anchors_the_status_strip_at_the_viewport_bottom() {
        let css = style_sheet();
        let column = rule(&css, ".local-workspace-body");
        assert!(column.contains("min-height:100vh"), "{column}");
        assert!(column.contains("flex-direction:column"), "{column}");
        let main = rule(&css, ".local-workspace main");
        assert!(
            main.contains("flex:1 0 auto"),
            "main grows so the footer falls: {main}"
        );
        let bar = rule(&css, ".statusbar");
        assert!(bar.contains("min-height:40px"), "{bar}");
        assert!(bar.contains("border-top:1px solid var(--line)"), "{bar}");
        assert!(bar.contains("env(safe-area-inset-bottom"), "{bar}");
        assert!(
            css.contains(
                ".statusbar { min-height: calc(112px + env(safe-area-inset-bottom, 0px));"
            ),
            "the mobile fixed action gets its own row below the status text"
        );
        assert!(
            css.contains(
                "body.local-workspace { display:flex; flex-direction:column; height:100vh; }"
            ),
            "on mobile the menu and the column share one viewport-height flex parent"
        );
        assert!(
            css.contains(".local-workspace-body { flex:1 1 auto; min-height:0; overflow:auto; }"),
            "the mobile column shrinks to the viewport and scrolls inside itself"
        );
        assert!(
            css.contains(".statusbar { position:sticky; bottom:0; z-index:10; }"),
            "the status strip stays pinned while the column scrolls"
        );
    }

    #[test]
    fn the_phone_has_one_bottom_app_bar_and_a_scroll_area_that_clears_it() {
        let css = style_sheet();
        assert_eq!(
            css.split(FINAL_PHONE_APP_BAR).count(),
            2,
            "the phone fix is in the sheet exactly once"
        );
        assert_eq!(
            css.split(FINAL_PHONE_APP_BAR).nth(1),
            Some(""),
            "the phone fix is the last cascade layer"
        );
        let phone = FINAL_PHONE_APP_BAR;
        assert!(
            phone.contains("@media (max-width:700px) {"),
            "the fix is phone-only, so the 1280 layout is unchanged: {phone}"
        );
        assert!(
            rule(phone, ".statusbar").contains("display:none"),
            "the redundant strip is hidden, leaving one bottom app bar"
        );
        assert!(
            rule(phone, ".local-tabbar a .tab-icon").contains("display:none"),
            "the single-letter decoration is gone; the label is the name"
        );
        let bar = rule(phone, ".local-tabbar");
        assert!(
            bar.contains("order:2") && bar.contains("position:static"),
            "the bar is a flex child at the viewport bottom, never an overlay: {bar}"
        );
        assert!(
            bar.contains("env(safe-area-inset-bottom,0px)"),
            "the bar carries its own safe area: {bar}"
        );
        assert!(
            rule(phone, ".local-workspace-body").contains("order:1"),
            "the scrolling column precedes the bar in the flex flow"
        );
        assert!(
            rule(phone, ".local-workspace main")
                .contains("padding-bottom:calc(72px + env(safe-area-inset-bottom,0px))"),
            "the last card clears the in-flow bar with a full bar-height of room"
        );
        assert!(
            rule(phone, ".local-workspace-body")
                .contains("scroll-padding-bottom:calc(80px + env(safe-area-inset-bottom,0px))"),
            "an in-column jump lands above the bar, not under it"
        );
        assert!(
            rule(phone, ".final-mobile-summary").contains("padding:4px 16px"),
            "the summary is compact so the CTA clears the bar at 778px too"
        );
        assert!(
            rule(phone, ".local-mobile-menu > summary::after").contains("margin-right:8px"),
            "the menu chevron stays inside its gutter"
        );
        // The duplicate footer status line is gone: one strip in Overview owns the status, and
        // Machine details opens from the top bar on every breakpoint.
        let html = page(&facts(), None, "test-boot").into_string();
        assert!(
            html.contains(r#"class="ops-status" aria-label="Machine status""#)
                && !html.contains(r#"<footer class="statusbar">"#)
                && html.contains("Machine details"),
            "one status strip, no duplicate footer line"
        );
    }

    /// The filled CTA keeps desktop density, but the same control must clear the 40px touch floor
    /// once it is reachable by finger. The phone layer comes last AND repeats the scoped selector,
    /// otherwise `.local-workspace .final-btn` (higher specificity than `.final-btn`) keeps winning.
    #[test]
    fn final_buttons_keep_desktop_density_and_clear_the_phone_touch_floor() {
        let desktop = rule(FINAL_S5, ".final-btn, .local-workspace .final-btn");
        assert!(
            desktop.contains("min-height:32px"),
            "desktop keeps the compact 32px CTA: {desktop}"
        );
        assert!(
            desktop.contains("background:var(--ink)") && desktop.contains("color:var(--panel)"),
            "the phone override must not repaint the S5 ink primary button: {desktop}"
        );
        assert!(
            FINAL_PHONE_APP_BAR.contains("@media (max-width:700px)"),
            "the touch floor is phone-only"
        );
        let phone = rule(
            FINAL_PHONE_APP_BAR,
            ".final-btn, .local-workspace .final-btn, .ops-mode, .local-mobile-menu nav a, .workspace-session-form button",
        );
        assert!(
            phone.contains("min-height:44px"),
            "the scoped selector must beat the 32px base rule: {phone}"
        );
    }

    /// A closed mobile menu must not leave its two route links laid out under the sticky page
    /// header. Chromium keeps a closed `<details>` child's box, so those 358x32 links read as
    /// visible-but-occluded to hit testing; hiding the nav until `open` removes the phantom
    /// targets without touching the desktop menu or the menu's markup.
    #[test]
    fn the_closed_mobile_menu_hides_its_route_links_from_hit_testing() {
        let selector = ".local-mobile-menu:not([open]) > nav";
        assert_eq!(
            style_sheet().matches(selector).count(),
            1,
            "the closed-menu rule is in the sheet exactly once"
        );
        assert!(
            rule(FINAL_PHONE_APP_BAR, selector).contains("display:none"),
            "the closed menu's nav is not a phantom hit target under the sticky header"
        );
        assert!(
            FINAL_PHONE_APP_BAR.contains("@media (max-width:700px)"),
            "the fix is phone-only, so 1280 keeps its desktop layout"
        );
        let html = page(&facts(), None, "test-boot").into_string();
        assert!(
            html.contains(r#"<details class="local-mobile-menu""#),
            "the disclosure markup stays; opening it still shows both links"
        );
    }

    /// The Updates card's two moments are the LAST ones, not a current target: `to` is the target of
    /// the last applied update, which can be older than the build above it. The labels say so, the
    /// last check the state actually carries is drawn, and both moments are local with the exact UTC
    /// instant in the title (the workspace clock is local too).
    #[test]
    fn the_updates_card_labels_the_last_result_and_shows_the_last_check_locally() {
        let check_at = Local
            .with_ymd_and_hms(2026, 11, 6, 17, 26, 2)
            .single()
            .expect("a real local time")
            .timestamp_millis() as u64;
        let result_at = Local
            .with_ymd_and_hms(2026, 11, 4, 19, 11, 5)
            .single()
            .expect("a real local time")
            .timestamp_millis() as u64;
        let mut facts = facts();
        facts.state = Some(json!({
            "schema": 1,
            "update": {
                "phase": "idle",
                "to": "0.3.273",
                "outcome": "applied",
                "lastResultAtMs": result_at,
                "lastCheck": { "atMs": check_at, "trigger": "channel" }
            }
        }));

        let html = page(&facts, None, "test-boot").into_string();
        let card = html
            .split(r#"<dl id="updates">"#)
            .nth(1)
            .and_then(|rest| rest.split("</dl>").next())
            .expect("the Updates card is on the page");

        assert!(card.contains("<dt>Last target</dt>"), "{card}");
        assert!(card.contains("<dt>Last outcome</dt>"), "{card}");
        assert!(card.contains("<dt>Last check</dt>"), "{card}");
        assert!(
            !card.contains("<dt>Target</dt>"),
            "the applied target is never a current target: {card}"
        );
        assert!(card.contains("<dd>0.3.273</dd>"), "{card}");
        assert!(card.contains("<dd>applied</dd>"), "{card}");
        assert!(card.contains("2026-11-04 19:11:05"), "{card}");
        assert!(card.contains("2026-11-06 17:26:02"), "{card}");
        assert!(
            card.contains(&format!(
                r#"title="{}""#,
                crate::store::format_utc(check_at / 1_000)
            )),
            "the exact instant is in the last check's title: {card}"
        );
        assert!(
            card.contains(&format!(
                r#"title="{}""#,
                crate::store::format_utc(result_at / 1_000)
            )),
            "the exact instant is in the last result's title: {card}"
        );
    }

    /// A state document written before `lastCheck` existed has no check to show; the card says it
    /// was not recorded rather than inventing "never" or a time.
    #[test]
    fn the_updates_card_says_the_last_check_was_not_recorded() {
        let html = page(&facts(), None, "test-boot").into_string();
        let card = html
            .split(r#"<dl id="updates">"#)
            .nth(1)
            .and_then(|rest| rest.split("</dl>").next())
            .expect("the Updates card is on the page");

        assert!(card.contains("<dt>Last check</dt>"), "{card}");
        assert!(card.contains("not recorded"), "{card}");
    }

    #[test]
    fn a_tool_end_row_joins_its_call_instead_of_printing_end() {
        let html = page(&facts(), None, "test-boot").into_string();

        assert!(html.contains("terminal.create"));
        assert!(
            html.contains(r#"<span class="kind"> ok</span>"#),
            "the outcome is the call's own row: {html}"
        );
        assert!(!html.contains(">end<"), "the raw end row is not printed");
    }

    /// Local noon on a fixed day, in whatever timezone the test host has. The panel groups by the
    /// same local calendar, so the fixture's days stay the days under any `TZ`.
    fn local_noon(year: i32, month: u32, day: u32) -> u64 {
        let date = chrono::NaiveDate::from_ymd_opt(year, month, day).expect("a real day");
        let noon = date.and_hms_opt(12, 0, 0).expect("a real time");
        Local
            .from_local_datetime(&noon)
            .earliest()
            .expect("noon exists on this host")
            .timestamp_millis() as u64
    }

    fn begin(id: u64, at: u64, tool: &str, transport: &str) -> serde_json::Value {
        json!({
            "id": id,
            "ts_ms": at,
            "event": "begin",
            "tool": tool,
            "decision": "allow",
            "transport": transport
        })
    }

    fn end(
        id: u64,
        at: u64,
        ok: bool,
        error_kind: Option<&str>,
        transport: &str,
    ) -> serde_json::Value {
        json!({
            "id": id,
            "ts_ms": at,
            "event": "end",
            "ok": ok,
            "error_kind": error_kind,
            "transport": transport
        })
    }

    /// `count` calls on one local day, newest first, one `begin`/`end` pair each.
    fn calls_on_one_day(count: usize, noon: u64) -> Vec<serde_json::Value> {
        let mut audit = Vec::with_capacity(count * 2);
        for index in 0..count as u64 {
            let at = noon + index * 60_000;
            audit.push(begin(index + 1, at, &format!("tool-{index:02}"), "console"));
            audit.push(end(index + 1, at + 1_000, true, None, "console"));
        }
        audit
    }

    #[test]
    fn the_panel_has_no_theme_control() {
        let html = page(&facts(), None, "test-boot").into_string();
        assert!(
            !html.contains(r#"id="theme""#),
            "the panel offers no theme toggle"
        );
        assert!(
            !html.contains("summrise-theme"),
            "the panel stores no theme choice"
        );
        assert!(
            !html.contains("data-theme"),
            "the panel declares no theme attribute"
        );
    }

    #[test]
    fn the_workspace_escapes_the_tool_name_it_reads_from_the_audit() {
        let mut facts = facts();
        facts.audit = Some(vec![
            begin(
                1,
                1_761_566_400_000,
                "<script>alert(1)</script>",
                "loopback",
            ),
            end(1, 1_761_566_401_000, true, None, "loopback"),
        ]);
        let html = page(&facts, Some("machine"), "test-boot").into_string();
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(!html.contains("<script>alert(1)</script>"));
    }

    #[test]
    fn the_workspace_says_when_it_is_empty_bounded_or_unreadable() {
        let mut empty = facts();
        empty.audit = Some(Vec::new());
        // M0-T6: the closed empty set is E1–E7 (AI Ops UI §6). A named Session with no rows is
        // E5 (filter empty); the machine window is E1. No near-synonym is generated for either.
        let html = page(&empty, None, "test-boot").into_string();
        assert!(html.contains("No steps match these filters."));
        assert!(html.contains("data-empty-key=\"E5\""));
        let machine = page(&empty, Some("machine"), "test-boot").into_string();
        assert!(machine.contains("No call has been recorded on this machine yet."));
        assert!(machine.contains("data-empty-key=\"E1\""));
        assert!(!html.contains("No call has been recorded for this Session."));
        assert!(!html.contains("older lines are not shown"));

        let mut bounded = facts();
        bounded.audit_truncated = true;
        let html = page(&bounded, None, "test-boot").into_string();
        assert!(html.contains("The newest 200 lines; older lines are not shown."));

        let mut unreadable = facts();
        unreadable.audit = None;
        let html = page(&unreadable, None, "test-boot").into_string();
        assert!(html.contains("id=\"workspace-unreadable\""));
        assert!(!html.contains("No call has been recorded on this machine."));
        // Unknown is not zero: an unreadable audit has no counts to report, so the counts row is
        // suppressed rather than printing "0 calls 0 failures 0 refused" beside the note.
        assert!(
            !html.contains("class=\"workspace-counts\""),
            "an unreadable audit must not print a counts row: {html}"
        );
        assert!(
            !html.contains("0 failures"),
            "an unreadable audit must not print zero failures: {html}"
        );
        let mut readable = facts();
        readable.audit = Some(Vec::new());
        let html = page(&readable, None, "test-boot").into_string();
        assert!(
            html.contains("class=\"workspace-counts\""),
            "a readable audit still reports its counts: {html}"
        );
    }

    #[test]
    fn the_workspace_caps_the_event_page_without_drawing_raw_timeline_rows() {
        let noon = local_noon(2026, 11, 6);
        let mut facts = facts();
        facts.audit = Some(calls_on_one_day(60, noon));
        let html = page(&facts, Some("machine"), "test-boot").into_string();
        // The same feed is painted in the Activity preset and the Timeline pane; count within the
        // Timeline pane so the bound is asserted per surface, not over both panes at once.
        let work = html.split("data-view-pane=\"work\"").nth(1).unwrap();
        assert_eq!(
            work.matches("class=\"workspace-event ops-card\"").count(),
            50
        );
        assert_eq!(work.matches("data-ui-card=").count(), 50);
        assert!(html.contains("Newest 50 of 60 calls in this window."));
        assert!(!html.contains("<li class=\"timeline-row"));
    }

    #[test]
    fn the_workspace_keeps_machine_actions_below_activity_and_live_view() {
        let html = page(&facts(), None, "test-boot").into_string();
        let activity = html.find("id=\"workspace-events\"").expect("activity");
        let terminal = html.find("id=\"terminal-pane\"").expect("live Terminal");
        let machine = html
            .find("id=\"machine-details\"")
            .expect("machine details");
        assert!(activity < terminal && terminal < machine);
        let details = details_block(&html, "machine-details");
        for id in [
            "console-settings",
            "mcp",
            "maintenance",
            "machine-diagnostics",
        ] {
            assert!(details.contains(&format!("id=\"{id}\"")));
        }
    }

    #[test]
    fn an_empty_page_says_there_are_no_sessions_events_or_readable_state() {
        let mut facts = facts();
        facts.sessions.clear();
        facts.events.clear();
        facts.audit = Some(Vec::new());
        facts.state = None;
        facts.console_attempt = None;
        facts.console_url = None;

        let html = page(&facts, None, "test-boot").into_string();

        assert!(html.contains("No live session on this machine."));
        assert!(html.contains("No event has been recorded on this machine."));
        assert!(html.contains("No call has been recorded on this machine yet."));
        assert!(
            !html.contains(r#"id="no-events" hidden"#),
            "the empty-state line is visible when there is no event"
        );
        assert!(html.contains("unreadable"));
        // **THE OLD TEST PINNED THE LIE**: it asserted a green "connected" chip for a page whose
        // facts carry no attempt at all. No note means nothing was observed, not that the link works.
        assert!(html.contains(r#"<span id="console-chip" class="chip muted">"#));
        assert!(!html.contains(r#"<span id="console-chip" class="chip ok">"#));
    }

    #[test]
    fn workspace_render_enrollment_outcome_opens_its_parent_disclosures() {
        for (outcome, class) in [
            (EnrollOutcome::Enrolled, "ok"),
            (EnrollOutcome::Failed("token_conflict".to_owned()), "error"),
        ] {
            let html = enroll_result(&facts(), outcome, None, "test-boot").into_string();
            assert!(opening_tag(&html, "machine-details").contains(" open"));
            let status = html
                .find(&format!("class=\"enroll-status {class}\""))
                .expect("the outcome banner is rendered");
            let parent = html[..status]
                .rfind("<details")
                .expect("the banner has a disclosure parent");
            let end = html[parent..].find('>').expect("the parent opens") + parent;
            assert!(
                html[parent..=end].contains(" open"),
                "the outcome is visible without opening a parent disclosure: {}",
                &html[parent..=end]
            );
        }
        let plain = page(&facts(), None, "test-boot").into_string();
        assert!(!opening_tag(&plain, "machine-details").contains(" open"));
    }

    #[test]
    fn the_enrollment_banner_reports_success_and_names_the_failure_code() {
        let enrolled =
            enroll_result(&facts(), EnrollOutcome::Enrolled, None, "test-boot").into_string();
        assert!(enrolled.contains(r#"class="enroll-status ok""#));
        assert!(enrolled.contains("Enrolled."));
        assert!(
            enrolled.contains(r#"<details class="secondary" open>"#),
            "the linked console's outcome is visible after the redirect"
        );

        let failed = enroll_result(
            &facts(),
            EnrollOutcome::Failed("token_conflict".to_owned()),
            None,
            "test-boot",
        )
        .into_string();
        assert!(failed.contains(r#"class="enroll-status error""#));
        assert!(failed.contains("Enrolment failed (token_conflict)"));
        assert!(failed.contains("Replace an existing enrollment"));
    }

    #[test]
    fn the_token_path_and_read_command_follow_the_data_directory() {
        let (file, command) = token_facts("/var/lib/summrise/");
        assert_eq!(file, "/var/lib/summrise/token");
        assert_eq!(command, "cat \"/var/lib/summrise/token\"");

        let (file, command) = token_facts(r"C:\ProgramData\Summrise\data\\");
        assert_eq!(file, r"C:\ProgramData\Summrise\data\token");
        assert_eq!(
            command,
            "Get-Content \"C:\\ProgramData\\Summrise\\data\\token\""
        );
    }

    #[test]
    fn the_diagnostics_copy_is_a_report_of_the_same_facts() {
        let text = diagnostics(&facts());

        assert!(
            text.contains("version 2.0.3  channel canary  sha256 b1946ac92492d2347c6235b4d2611184")
        );
        assert!(text.contains("pid 4242"));
        assert!(
            text.contains("console link: retried after 2 failed attempts — the tunnel was down")
        );
        assert!(text.contains("last verdict: verified the baseline booted at 2026-10-27T11:00:00Z"));
        assert!(text.contains("terminal.create allow → ok"));
        assert!(text.contains("  repair"));
    }

    /// The local navigation and the skip target stay available in the same workspace.
    #[test]
    fn the_page_frame_keeps_one_main_and_reachable_local_navigation() {
        let html = page(&facts(), None, "test-boot").into_string();
        let body = html.split_once("<body").unwrap().1;
        let skip = body.find("href=\"#content\"").expect("skip target");
        let sidebar = body
            .find("class=\"local-sidebar\"")
            .expect("desktop navigation");
        let menu = body
            .find("class=\"local-mobile-menu\"")
            .expect("phone disclosure");
        let main = body
            .find("<main id=\"content\" tabindex=\"-1\">")
            .expect("focusable main");
        assert!(skip < sidebar && sidebar < menu && menu < main);
        assert_eq!(body.matches("<main ").count(), 1);
        assert!(body[sidebar..main].contains("class=\"local-tabbar\""));
        assert!(!body[sidebar..main].contains("class=\"final-machine-card\""));
        assert!(!body[sidebar..main].contains("aria-label=\"Workspace views\""));
    }

    #[test]
    fn the_workspace_summary_names_holder_goal_and_open_transaction() {
        let mut facts = facts();
        facts.sessions = vec![SessionFacts {
            kind: "pty".to_owned(),
            shell: "bash".to_owned(),
            id: "session-1".to_owned(),
            holder: "token srm_7f".to_owned(),
            goal: Some("ship the installer".to_owned()),
            goal_by: Some("token srm_7f".to_owned()),
            open_txn: Some("txn-9".to_owned()),
            open_purpose: Some("verify the suite".to_owned()),
            last_call: Some("terminal.write".to_owned()),
            last_call_at_ms: Some(1_761_566_403_000),
            alive: true,
        }];
        let html = page(&facts, None, "test-boot").into_string();
        let start = html
            .find("class=\"workspace-session-summary\"")
            .expect("session summary");
        let summary = &html[start..html[start..].find("</div>").unwrap() + start];
        assert!(summary.contains("session-1") && summary.contains("token srm_7f"));
        assert!(summary.contains("ship the installer") && summary.contains("CLAIM"));
        assert!(summary.contains("txn-9"));
        assert!(summary.contains("terminal.write"));
    }

    /// **THE COLLAPSED MACHINE DETAILS READ AS ONE CONTROL, NOT TWO GLUED WORDS — AND THE NATIVE
    /// MARKER STAYS BESIDE THE LABEL AT EVERY WIDTH.** Two inline spans with no spacer rendered
    /// "Machine detailsConnection · Build · …". The gap is the hint's own inline `margin-left`; the
    /// summary has no block, flex or grid wrapper, so there is nothing full-width for the native
    /// list-item marker to be pushed above (a 390px flex row did exactly that: marker, label and
    /// hints became three lines). The summary itself stays `list-item`, so it is still a native
    /// disclosure rather than a hand-drawn one.
    #[test]
    fn the_collapsed_machine_details_keep_the_label_apart_from_its_sections() {
        let html = page(&facts(), None, "test-boot").into_string();
        let details = details_block(&html, "machine-details");
        let summary = details.split("</summary>").next().expect("the summary");
        assert_eq!(
            summary.matches("<span").count(),
            2,
            "the label and the hints are the summary's only children: {summary}"
        );
        assert!(
            summary.contains(r#"<span>Machine details</span><span class="hint">"#),
            "the inline label is followed directly by the inline hints: {summary}"
        );
        assert!(
            summary.contains("Connection · Build · Updates · Diagnostics"),
            "the collapsed line keeps its section hints: {summary}"
        );
        assert!(
            !summary.contains("machine-details-summary"),
            "no block/flex wrapper can orphan the native marker above the label: {summary}"
        );
        let native = workspace_rule(".machine-details > summary");
        assert!(
            !native.contains("display:flex")
                && !native.contains("display:grid")
                && !native.contains("display:inline-flex"),
            "the summary keeps its native list-item marker: {native}"
        );
        let gap = workspace_rule(".machine-details > summary > .hint");
        assert!(
            gap.contains("margin-left:var(--sp-3)"),
            "the separation is the hint's inline margin, not a layout row: {gap}"
        );
    }

    /// **THE EMPTY TERMINAL CANVAS IS AN EMPTY STATE, NOT THE PAGE'S LARGEST OBJECT.** A fixed 20rem
    /// canvas with one centered sentence dominated the Live view and pushed the AI activity pane
    /// below the fold at 390px. The canvas still expands to 20rem the moment a terminal attaches
    /// (the host is no longer `:empty`); only the placeholder state is compact.
    #[test]
    fn the_empty_terminal_canvas_is_compact_and_expands_when_attached() {
        let placed = rule(COMPONENTS, ".term-host");
        assert!(
            placed.contains("height: calc(20rem - 2 * var(--sp-2) - 2px)"),
            "an attached terminal still gets the 20rem canvas: {placed}"
        );
        let empty = rule(COMPONENTS, ".term-host:empty");
        assert!(
            empty.contains("height: calc(10rem - 2 * var(--sp-2) - 2px)"),
            "the placeholder canvas is compact: {empty}"
        );
        assert!(
            rule(COMPONENTS, ".term-host:empty + .term-empty").contains("display:grid"),
            "the empty overlay is tied to the empty host, not a second terminal surface"
        );
        let mut empty_facts = facts();
        empty_facts.sessions.clear();
        let html = page(&empty_facts, None, "test-boot").into_string();
        assert!(
            html.contains("class=\"term-empty-label\">No pty or serial session is attached."),
            "the compact state still says what is missing: {html}"
        );
        assert!(
            html.contains("id=\"term-empty-pty\""),
            "the empty state carries a real next action: {html}"
        );
        assert!(
            html.contains(
                "id=\"term-close\" class=\"term-close btn-tone-danger\" type=\"button\" disabled"
            ),
            "a Close with no session to close is disabled at first paint: {html}"
        );
        assert!(
            COMPONENTS.contains(
                ".btn-tone-danger:disabled, .btn-secondary:disabled, .term-close:disabled { color: var(--disabled-fg)"
            ),
            "a disabled Close also reads as disabled at rest, not only on click"
        );
    }

    /// **THE BROWSER'S ACTION ROW HAS A PRIMARY ACTION.** Navigate / Close tab / Stop browser were
    /// three identical equal-weight buttons. Navigate is the pane's commit action and now uses the
    /// panel's measured primary pair; the two secondary controls stay neutral so the row reads in
    /// the order it acts.
    #[test]
    fn the_browser_action_row_has_a_primary_navigate() {
        let navigate = workspace_rule("#browser-navigate");
        assert!(
            navigate.contains("background:var(--accent-solid)")
                && navigate.contains("color:var(--accent-fg)"),
            "Navigate is the primary action: {navigate}"
        );
        let actions = workspace_rule(".browser-actions button");
        assert!(
            actions.contains("background:var(--surface)"),
            "the secondary controls stay neutral: {actions}"
        );
    }

    /// **THE AI ACTIVITY PANE HAS ONE COUNT, NOT TWO.** A bare "1" badge in the pane head duplicated
    /// the "1 call · 0 failures · 0 refused" row below it, read like an unread badge, and printed a
    /// confident "0" on the unreadable-audit page. The counts row is the single, labelled place a
    /// count appears.
    #[test]
    fn the_activity_pane_head_does_not_duplicate_the_counts_row() {
        let html = page(&facts(), None, "test-boot").into_string();
        let start = html
            .find("id=\"workspace-events\"")
            .expect("the activity pane");
        let activity = &html[start..];
        let head = activity.split("</header>").next().expect("the pane head");
        assert!(head.contains("AI activity"), "{head}");
        assert!(
            !head.contains("class=\"chip"),
            "the pane head carries no duplicate count badge: {head}"
        );
        assert!(
            activity.contains("class=\"workspace-counts\""),
            "the labelled counts row remains the one count"
        );
    }

    /// One workspace rule by its exact opening selector, out of the shared sheet the page embeds.
    fn workspace_rule(selector: &str) -> String {
        let needle = format!("{selector} {{");
        let css = style_sheet();
        let at = css
            .find(&needle)
            .unwrap_or_else(|| panic!("the sheet styles {selector}"));
        let open = at + needle.len() - 1;
        let close = css[open..].find('}').expect("the rule closes") + open;
        css[at..=close].to_owned()
    }

    /// An unclassified tool keeps its own name and the generic `other` group; it is never dropped.
    #[test]
    fn the_workspace_keeps_an_unknown_tool_explicit() {
        let mut facts = facts();
        let at = 1_761_566_402_500u64;
        facts.audit = Some(vec![
            begin(1, at, "mystery.tool", "loopback"),
            end(1, at + 100, true, None, "loopback"),
        ]);
        let html = page(&facts, Some("machine"), "test-boot").into_string();
        assert!(html.contains("data-group=\"other\""));
        assert!(html.contains("mystery.tool"));
    }

    /// V2 is a token override, not a second stylesheet: it must be the last thing in the cascade and
    /// must keep the shared sheet's reduced-motion escape hatch. The blue alternative is documented
    /// as a token swap, so changing the accent never means editing component rules.
    #[test]
    fn the_v2_tokens_are_the_last_word_in_the_sheet() {
        let css = style_sheet();
        assert!(
            css.contains(MACOS_V2_LAYOUT)
                && css.find(MACOS_V2_LAYOUT).unwrap() < css.find(FINAL_S5).unwrap(),
            "the final S5 layer is the last rule set in the sheet"
        );
        let v2_at = css.find(MACOS_V2).expect("the visual override is present");
        let layout_at = css
            .find(MACOS_V2_LAYOUT)
            .expect("the layout override is present");
        assert!(
            v2_at < layout_at,
            "layout follows the V2 tokens in the cascade"
        );
        assert_eq!(css.matches(MACOS_V2).count(), 1, "V2 is injected once");
        assert_eq!(
            css.matches(MACOS_V2_LAYOUT).count(),
            1,
            "the layout is injected once"
        );
        assert!(css.contains("@media (prefers-reduced-motion:reduce)"));
        for token in [
            "-apple-system,BlinkMacSystemFont,\"SF Pro Text\",\"Segoe UI Variable\",system-ui",
            "--fs-base:13px",
            "--lh-body:1.38",
            "--accent:#b4451f",
            "--faint:#6f6f74",
            "--dur-interaction:150ms",
            "#0062cc",
        ] {
            assert!(MACOS_V2.contains(token), "{token} is the V2 language");
        }
    }

    /// The measured pairs behind the visual language: a frosted 232px rail with a warm selection,
    /// 10px cards with a double shadow, 26px segmented cells, a recessed dark terminal with an icon
    /// empty state, semantic outcome chips, and a dark token swap. The narrow strip is one row and
    /// the AI activity stays above Live view in DOM order — no `order` reversal to desync reading.
    #[test]
    fn the_v2_shell_and_dark_tokens_keep_their_measured_pairs() {
        for pair in [
            "grid-template-columns:232px minmax(0,1fr)",
            "backdrop-filter:saturate(180%) blur(20px)",
            "--sidebar-selected:#f4e6df",
            "border-radius:10px; background:var(--panel); box-shadow:var(--shadow)",
            "--shadow:0 1px 2px rgba(0,0,0,.05),0 8px 18px -12px rgba(0,0,0,.10)",
            "min-height:var(--control-h)",
            "--term-canvas:#1e1f22",
            "--term-ink:#d4d4d4",
            "term-empty-label::before",
            "--ok-soft:#e7f5ec",
            "--warn-soft:#fdf3e0",
            "--danger-soft:#fdecea",
            "@media (prefers-color-scheme: dark)",
            "--accent:#ff9d73",
            "--faint:#98989f",
            "--term-canvas:#161618",
            "position:sticky; top:0",
            "flex-wrap:nowrap; overflow-x:auto",
            "height:190px !important",
            ".hero h1 { margin-top:3px; font-size:23px; }",
        ] {
            assert!(MACOS_V2.contains(pair), "{pair} is in the V2 language");
        }
        assert!(
            !MACOS_V2.contains("height:230px"),
            "the empty terminal is no longer 230px tall"
        );
        assert!(
            !MACOS_V2.contains("order:-1"),
            "visual order never diverges from the DOM"
        );
        let html = page(&facts(), Some("machine"), "test-boot").into_string();
        for hook in [
            "id=\"workspace-events\"",
            "id=\"workspace-event-list\"",
            "id=\"live-tabs\"",
            "role=\"tablist\"",
            "id=\"term-host\"",
            "class=\"term-empty\"",
            "id=\"follow-current\"",
            "aria-live=\"polite\"",
        ] {
            assert!(
                html.contains(hook),
                "{hook} is preserved for the browser script"
            );
        }
        let activity = html.find("id=\"workspace-events\"").expect("activity pane");
        let live = html.find("aria-label=\"Live view\"").expect("live pane");
        assert!(
            activity < live,
            "AI activity precedes Live view in the document"
        );
    }

    /// WCAG 2.1 relative luminance and contrast ratio for two opaque sRGB hex colours.
    pub(super) fn contrast_ratio(foreground: &str, background: &str) -> f64 {
        fn luminance(color: &str) -> f64 {
            let hex = if color.len() == 4 && color.starts_with('#') {
                format!(
                    "#{0}{0}{1}{1}{2}{2}",
                    &color[1..2],
                    &color[2..3],
                    &color[3..4]
                )
            } else {
                color.to_owned()
            };
            assert!(
                hex.starts_with('#') && hex.len() == 7,
                "opaque hex colour: {hex}"
            );
            let channel = |at: usize| {
                let value =
                    u8::from_str_radix(&hex[at..at + 2], 16).expect("hex byte") as f64 / 255.0;
                if value <= 0.04045 {
                    value / 12.92
                } else {
                    ((value + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * channel(1) + 0.7152 * channel(3) + 0.0722 * channel(5)
        }
        let (fg, bg) = (luminance(foreground), luminance(background));
        (fg.max(bg) + 0.05) / (fg.min(bg) + 0.05)
    }

    /// The dark scheme's `:root`, found after the light one in the same sheet.
    fn dark_root(css: &str) -> &str {
        let at = css
            .find("@media (prefers-color-scheme: dark)")
            .expect("the sheet swaps tokens for dark mode");
        let open = css[at..].find(":root {").expect("the dark root") + at;
        let close = css[open..].find('}').expect("the dark root closes") + open;
        &css[open..=close]
    }

    fn token<'a>(root: &'a str, name: &str) -> &'a str {
        root.split(';')
            .find_map(|decl| decl.trim().strip_prefix(&format!("{name}:")).map(str::trim))
            .unwrap_or_else(|| panic!("{root} declares {name}"))
    }

    /// The 390px browser gate measures every visible text and control: metadata starts at 12px,
    /// key text at 13px, controls at 32px, and text at 4.5:1. V2's compact rhythm shipped 11px
    /// metadata, 12px key text, 26-30px controls, muted tabs at 4.26:1 on the segmented track,
    /// and a zero-sized navigation icon that broke DOM measurement. Keep the compact design while
    /// meeting those floors instead of relaxing the gate.
    #[test]
    fn v2_compact_rhythm_still_meets_text_control_and_contrast_floors() {
        let light = rule(MACOS_V2, ":root");
        assert_eq!(token(light, "--control-h"), "32px");
        let muted = token(light, "--muted");
        let track = token(light, "--segment-track");
        let ratio = contrast_ratio(muted, track);
        assert!(
            ratio >= 4.5,
            "unselected live tabs must reach 4.5:1 on the segmented track: {muted} on {track} = {ratio:.2}"
        );
        for rule_text in MACOS_V2.split('}') {
            // The aria-hidden nav glyph is decoration: the browser helper skips it by design.
            if rule_text.contains(".local-nav-icon") {
                continue;
            }
            for declaration in rule_text.split(';') {
                let declaration = declaration.trim();
                if let Some(size) = declaration.strip_prefix("font-size:") {
                    assert!(
                        size != "0" && !size.starts_with("11px") && !size.starts_with("11.5px"),
                        "V2 hid text with a sub-12px font: {declaration}"
                    );
                }
                if let Some(height) = declaration.strip_prefix("min-height:") {
                    assert!(
                        !["26px", "28px", "30px"].contains(&height),
                        "V2 control below the 32px touch floor: {declaration}"
                    );
                }
            }
        }
        assert!(
            !MACOS_V2
                .contains(".workspace-activity .workspace-session-form label { display:none; }"),
            "the Activity filter label must stay visible so the select keeps its accessible name"
        );
        assert!(
            rule(MACOS_V2, ".workspace-counts-caption").contains("font-size:13px"),
            "the bounded-window caption is key text, not 12px metadata"
        );
    }

    /// The dark unselected live-tab label was `#a1a1a6` on `--panel-2 #3a3a3c` = 4.41:1, below AA
    /// for 13px text. `--muted` is now `#a8a8ad`: 4.79:1 on `--panel-2`, and it clears AA on the
    /// other dark surfaces it paints on too.
    #[test]
    fn dark_muted_text_clears_aa_on_every_recessed_surface() {
        let dark = dark_root(MACOS_V2);
        let muted = token(dark, "--muted");
        assert_eq!(muted, "#a8a8ad", "the documented dark muted value");
        for surface in ["--panel", "--panel-2", "--panel-3"] {
            let bg = token(dark, surface);
            let ratio = contrast_ratio(muted, bg);
            assert!(
                ratio >= 4.5,
                "--muted {muted} on {surface} {bg} = {ratio:.2}:1, below the AA floor"
            );
        }
        // The workspace sheet paints the unselected tab label: muted text on the panel-2 track.
        let track = rule(panel_workspace::WORKSPACE_COMPONENTS, "#live-tabs");
        assert!(
            track.contains("background:var(--panel-2)"),
            "the tab track is panel-2"
        );
        let tab = rule(panel_workspace::WORKSPACE_COMPONENTS, ".live-tab");
        assert!(
            tab.contains("color:var(--muted)"),
            "the unselected tab label is muted"
        );
        // FINAL_S5 is appended last and re-declares the dark palette on body.local-workspace, so
        // that scope must carry the same value or the cascade would restore the failing pair.
        let dark_s5 = FINAL_S5
            .split("@media (prefers-color-scheme: dark)")
            .nth(1)
            .expect("the S5 sheet restores dark tokens");
        assert_eq!(
            token(rule(dark_s5, "body.local-workspace"), "--muted"),
            muted
        );
    }

    /// **THE DARK CTA WAS WHITE ON #ff9d73 — 2.03:1, AN AA FAILURE.** Every filled accent button
    /// takes its text from `--accent-fg`, which is dark ink in dark mode and white in light.
    #[test]
    fn filled_accent_buttons_meet_aa_contrast_in_both_schemes() {
        let (light, dark) = (rule(MACOS_V2, ":root"), dark_root(MACOS_V2));
        for (root, solid, fg) in [(light, "#b4451f", "#fff"), (dark, "#ff9d73", "#2c2c2e")] {
            assert_eq!(token(root, "--accent-solid"), solid);
            assert_eq!(token(root, "--accent-fg"), fg);
            let ratio = contrast_ratio(fg, solid);
            assert!(
                ratio >= 4.5,
                "{fg} on {solid} measures {ratio:.2}:1, below the AA 4.5:1 floor"
            );
        }
        for (root, hover) in [(light, "#9b3a18"), (dark, "#ffb28e")] {
            let fg = token(root, "--accent-fg");
            assert_eq!(token(root, "--accent-hover"), hover);
            assert!(
                contrast_ratio(fg, hover) >= 4.5,
                "the hover fill {hover} with {fg} must stay AA"
            );
        }
        for css in [COMPONENTS, MACOS_V2, panel_workspace::WORKSPACE_COMPONENTS] {
            for group in css.split('}') {
                if group.contains("background: var(--accent-solid)")
                    || group.contains("background:var(--accent-solid)")
                    || group.contains("background: var(--accent-hover)")
                    || group.contains("background:var(--accent-hover)")
                {
                    assert!(
                        !group.contains("color:#fff")
                            && !group.contains("color: #fff")
                            && !group.contains("color:white"),
                        "no filled accent button hard-codes white text: {group}"
                    );
                }
            }
        }
        for filled in [
            rule(COMPONENTS, ".button.primary, form button, .btn-primary"),
            rule(MACOS_V2, ".button.primary"),
            rule(
                panel_workspace::WORKSPACE_COMPONENTS,
                ".workspace-session-form button",
            ),
            rule(panel_workspace::WORKSPACE_COMPONENTS, "#browser-navigate"),
            rule(panel_workspace::WORKSPACE_COMPONENTS, "#files-retry"),
        ] {
            assert!(
                filled.contains("var(--accent-fg)"),
                "every filled accent button reads --accent-fg: {filled}"
            );
        }
    }

    /// The shipped layout is the evidence's Desktop B + Mobile M2 recommendation, not the mock's
    /// split rail. It keeps one vertical flow, a compact mobile hero, one scrollable tab row and a
    /// thumb-reachable primary action that never covers the last card or clips an explanation.
    #[test]
    fn the_recommended_layout_is_desktop_b_and_mobile_m2() {
        for rule in [
            "@media (min-width:901px)",
            "max-width:1440px",
            "grid-template-columns:minmax(0,1fr)",
            "grid-column:2; grid-row:1",
            "grid-column:1; grid-row:3",
            "grid-column:2; grid-row:3",
            "grid-column:2; grid-row:4",
            "grid-column:1 / -1; grid-row:5",
            "height:180px !important",
            "@media (max-width:640px)",
            "font-size:20px",
            "order:1; display:flex; flex-direction:column",
            "order:2;",
            "flex-wrap:nowrap; gap:2px",
            "overflow-x:auto",
            "height:112px !important",
            "position:fixed;left:0;right:0;bottom:0",
            "padding:12px 16px 84px",
            "env(safe-area-inset-bottom)",
            "scroll-padding-bottom:84px",
            "scroll-margin-bottom:84px",
        ] {
            assert!(
                MACOS_V2_LAYOUT.contains(rule),
                "{rule} is the recommended layout: {MACOS_V2_LAYOUT}"
            );
        }
        assert!(
            !MACOS_V2_LAYOUT.contains("grid-row:6"),
            "the desktop activity rows end at 5; no empty row 3 band"
        );
        assert!(
            !MACOS_V2_LAYOUT.contains("text-overflow:ellipsis"),
            "no explanation is clipped away; the hint wraps"
        );
        assert!(
            !MACOS_V2_LAYOUT.contains("workspace-session-summary { display:none"),
            "a session summary is restyled, never hidden"
        );
        assert!(
            MACOS_V2_LAYOUT.contains(
                ".workspace-activity > p.hint, .workspace-activity > .workspace-session-summary p"
            ),
            "both repaired machine-work and real session summaries are laid out"
        );
        let html = page(&facts(), Some("machine"), "test-boot").into_string();
        for hook in [
            "id=\"session-end\"",
            "class=\"workspace-counts\"",
            "id=\"enroll-form\"",
        ] {
            assert!(html.contains(hook), "{hook} survives the layout change");
        }
    }
}

#[cfg(test)]
mod final_view_tests {
    use super::tests::{contrast_ratio, facts, rule, visible_page};
    use super::*;
    use serde_json::json;

    fn empty_facts() -> PanelFacts {
        PanelFacts {
            version: "0.1.0".to_owned(),
            channel: "stable".to_owned(),
            sha256: String::new(),
            pid: 4242,
            data_dir: "/tmp/panel-design-data".to_owned(),
            mcp_endpoint: "http://127.0.0.1:18090/mcp".to_owned(),
            token_file: "/tmp/panel-design-data/token".to_owned(),
            token_command: "cat \"/tmp/panel-design-data/token\"".to_owned(),
            state: Some(
                json!({ "lastVerdict": { "outcome": "ok", "detail": "unclaimed start", "ts": "2026-12-03T00:00:00Z" }, "repairOffset": 0 }),
            ),
            events: vec![],
            audit: Some(vec![]),
            audit_truncated: false,
            console_attempt: None,
            console_url: None,
            sessions: vec![],
            txns: vec![],
            panel_token: "srm_test".to_owned(),
        }
    }

    #[test]
    fn four_views_are_server_selected_and_legacy_names_resolve() {
        // The four first-class destinations are Overview, Activity (a preset of the same feed),
        // Terminal and Machine. Legacy names still resolve to the documented pane, never to a
        // second nav destination; unknown names land on Overview.
        assert_eq!(final_view(None), "overview");
        assert_eq!(final_view(Some("overview")), "overview");
        assert_eq!(final_view(Some("activity")), "activity");
        assert_eq!(final_view(Some("activity-all")), "activity");
        assert_eq!(final_view(Some("work")), "work");
        assert_eq!(final_view(Some("history")), "work");
        assert_eq!(final_view(Some("live")), "live");
        assert_eq!(final_view(Some("terminal")), "live");
        assert_eq!(final_view(Some("machine")), "machine");
        assert_eq!(final_view(Some("machine-details")), "machine");
        assert_eq!(final_view(Some("settings")), "machine");
        assert_eq!(final_view(Some("nonsense")), "overview");
        for view in ["overview", "activity", "live", "machine"] {
            let html = page_with_view(&empty_facts(), None, Some(view), "test-boot").into_string();
            assert!(
                html.contains(&format!("data-machine-view=\"{view}\"")),
                "{view} is a rail destination"
            );
            let pane = format!("class=\"final-view\" data-view-pane=\"{view}\"");
            assert!(html.contains(&pane), "{view} pane is always in the DOM");
            // The nav and the phone bar each mark exactly one destination on every view. Count
            // inside the body: the head carries the stylesheet, whose selectors name these tokens.
            let body = html.split_once("<body").unwrap().1;
            assert_eq!(
                body.matches("aria-current=\"page\"").count(),
                2,
                "one current per rendered route nav surface"
            );
            assert_eq!(
                body.matches("data-active-view=\"true\"").count(),
                1,
                "one active phone-bar destination"
            );
        }
        // `?session=` still selects a terminal session and is preserved on every view link.
        let html = page_with_view(&empty_facts(), Some("session-1"), Some("live"), "test-boot")
            .into_string();
        assert!(
            html.contains("session=session-1"),
            "legacy session survived"
        );
    }

    #[test]
    fn primary_views_never_leak_developer_facts() {
        let facts = empty_facts();
        // All four panes stay in the SSR DOM; raw audit keys are gone from product copy, and the
        // one functional developer path (the token read command) stays inside the machine pane.
        let html = page_with_view(&facts, None, Some("overview"), "test-boot").into_string();
        let visible = visible_page(&html);
        let machine_at = visible.find("data-view-pane=\"machine\"").unwrap();
        for leak in ["pid 4242", "lastVerdict", "repairOffset"] {
            assert!(
                !visible.contains(leak),
                "{leak} must not be product-visible"
            );
        }
        let cat_at = visible
            .find("cat &quot;")
            .expect("the token read command stays in Machine details");
        assert!(
            cat_at > machine_at,
            "the token command leaked outside Machine details"
        );
        if let Some(at) = visible.find("unverified") {
            assert!(
                at > machine_at,
                "the unsigned digest stays in Machine details"
            );
        }
        assert!(html.contains("id=\"machine-diagnostics\""));
    }

    #[test]
    fn overview_has_one_primary_call_to_action() {
        let html =
            page_with_view(&empty_facts(), None, Some("overview"), "test-boot").into_string();
        // One primary action in the empty-state card, not the retired "Open Live view" copy.
        assert_eq!(html.matches("Open Terminal").count(), 1, "no duplicate CTA");
        // One status strip and two real attention rows, not a second status line or action list.
        assert!(html.contains("Needs your attention"));
        assert!(html.contains("ops-status"));
        assert!(!html.contains("Action items"));
        assert!(html.contains("What's running now"));
        assert!(html.contains("No call has been recorded on this machine yet."));
        assert_eq!(html.matches("<h1").count(), 1);
    }

    #[test]
    fn terminal_uses_the_approved_labels_and_disabled_attach() {
        let html = page_with_view(&empty_facts(), None, Some("live"), "test-boot").into_string();
        for label in [
            "New terminal",
            "Attach session",
            "Open serial…",
            "id=\"terminal-sessions\"",
            "id=\"term-reconnect\"",
        ] {
            assert!(html.contains(label), "{label}");
        }
        assert!(
            html.contains("id=\"term-attach\" class=\"btn-secondary\" type=\"button\" disabled")
        );
        assert!(html.contains("No pty or serial session is attached."));
        assert!(
            !html.contains("id=\"nav-copy\""),
            "the Live view has no sidebar copy action"
        );
    }

    #[test]
    fn sidebar_is_flat_and_machine_card_is_not_a_link() {
        let html =
            page_with_view(&empty_facts(), None, Some("overview"), "test-boot").into_string();
        // One flat rail: four real destinations, one current route, no second "Workspace views"
        // nav and no machine identity card pretending to be a link.
        let aside = html
            .split("<aside class=\"local-sidebar\"")
            .nth(1)
            .expect("the single flat sidebar")
            .split("</aside>")
            .next()
            .unwrap();
        assert_eq!(aside.matches("data-machine-view=\"").count(), 4);
        assert_eq!(aside.matches("aria-current=\"page\"").count(), 1);
        for (view, href) in [
            ("overview", "href=\"/panel\""),
            ("activity", "href=\"/activity\""),
            ("live", "href=\"/panel?view=live\""),
            ("machine", "href=\"/panel?view=machine#machine-details\""),
        ] {
            assert!(
                aside.contains(href),
                "{view} is a sibling destination with its real route"
            );
            assert!(aside.contains(&format!("data-machine-view=\"{view}\"")));
        }
        assert!(!html.contains("aria-label=\"Workspace views\""));
        assert!(!html.contains("class=\"final-machine-card\""));
        assert!(!aside.contains("data-machine-view=\"this-machine\""));
        // Machine details is reached from the rail/phone bar, not a card: the one phone bar is
        // still present and carries the same four destinations with one active selection.
        let bar = html
            .split("class=\"local-tabbar\"")
            .nth(1)
            .expect("mobile four-tab bar exists")
            .split("</nav>")
            .next()
            .unwrap();
        assert_eq!(bar.matches("data-machine-view=\"").count(), 4);
        assert_eq!(bar.matches("data-active-view=\"true\"").count(), 1);
        assert_eq!(bar.matches("aria-current=\"page\"").count(), 0);
    }

    #[test]
    fn s5_is_light_first_and_dark_only_follows_the_system() {
        let css = style_sheet();
        // R2: S5 literals live once at :root; the scoped rules read them, so computed output is
        // unchanged and the light/dark card radius can no longer drift apart.
        assert!(css.contains("--s5-bg:#fff"));
        assert!(css.contains("--s5-card-radius:20px"));
        assert!(css.contains("--s5-shadow:0 8px 30px rgba(17,17,26,.06)"));
        assert!(css.contains("--card-radius:var(--s5-card-radius)"));
        assert!(css.contains("--shadow:var(--s5-shadow)"));
        assert!(css.contains("@media (prefers-color-scheme: dark)"));
        assert!(css.contains("@media (max-width:700px)"));
        assert!(
            css.contains("min-height:64px") || css.contains("64px + env(safe-area-inset-bottom")
        );
    }

    /// The S5 light layer completes the A3 sheet on the device pages: every public name the
    /// shipped console overlay re-declares is re-declared here with the same value, after every
    /// A3 layer, and scoped to the workspace body. Light only - the block is scoped to
    /// `prefers-color-scheme: light`, so it never overrides the dark scheme, and no theme
    /// attribute may appear in this layer.
    #[test]
    fn s5_device_layer_completes_the_palette_after_a3() {
        let css = style_sheet();
        let layer = css
            .find(S5_DEVICE)
            .expect("the S5 device layer is appended");
        for earlier in [
            summrise_ui::TOKENS,
            MACOS_V2,
            MACOS_V2_LAYOUT,
            FINAL_S5,
            OPS_PARITY,
        ] {
            assert!(
                css.find(earlier).expect("the earlier layer") < layer,
                "S5 is appended after every A3 layer"
            );
        }
        // The phone layout layer is deliberately the last rule set in the sheet; S5 is a token
        // layer, so it must not push the phone fix out of that position.
        assert!(
            layer < css.find(FINAL_PHONE_APP_BAR).expect("the phone layer"),
            "the phone fix stays last"
        );
        // Light only: the legacy dark block keeps its own ink on the dark terminal canvas, so
        // the ANSI black/white roles stay readable there.
        assert!(S5_DEVICE.contains("@media (prefers-color-scheme: light)"));
        assert!(!S5_DEVICE.contains("prefers-color-scheme: dark"));
        assert!(!S5_DEVICE.contains("data-theme"));
        let scope = S5_DEVICE
            .split("body.local-workspace {")
            .nth(1)
            .expect("the workspace scope")
            .split("\n}")
            .next()
            .unwrap();
        // The shipped console overlay's 37 declarations: 33 changed, 1 new (--surface-solid)
        // and 3 re-declared unchanged (--accent-fg, --surface, --surface-chip).
        let declared = [
            ("--bg", "#ffffff"),
            ("--surface-solid", "#ffffff"),
            ("--panel", "#ffffff"),
            ("--panel-2", "color-mix(in srgb, var(--ink) 3%, #ffffff)"),
            ("--panel-3", "color-mix(in srgb, var(--ink) 5%, #ffffff)"),
            ("--sidebar", "#ffffff"),
            ("--surface", "var(--panel)"),
            ("--surface-chip", "var(--panel-3)"),
            ("--surface-recessed", "#ffffff"),
            ("--ink", "#1d1d1f"),
            ("--muted", "#6e6e73"),
            ("--faint", "#6e6e73"),
            ("--line", "#ececf0"),
            ("--line-soft", "#ececf0"),
            ("--line-strong", "#8b8b90"),
            ("--accent", "#1d1d1f"),
            ("--accent-solid", "#1d1d1f"),
            ("--accent-hover", "#000000"),
            ("--accent-fg", "#ffffff"),
            ("--accent-soft", "#f2f2f5"),
            ("--accent-on-soft", "#1d1d1f"),
            ("--sidebar-ink", "#1d1d1f"),
            ("--sidebar-muted", "#6e6e73"),
            ("--sidebar-selected", "#ffffff"),
            ("--sidebar-focus", "#1d1d1f"),
            ("--ok", "#1a7138"),
            ("--warn", "#7d5800"),
            ("--danger", "#c0392b"),
            ("--focus-ring", "#1d1d1f"),
            (
                "--shadow",
                "0 8px 30px rgba(17,17,26,.06), 0 2px 8px rgba(17,17,26,.04), inset 0 1px 0 rgba(255,255,255,.9)",
            ),
            ("--shadow-pop", "var(--shadow)"),
            ("--shadow-2", "var(--shadow)"),
            ("--elev-2", "var(--shadow)"),
            ("--radius", "20px"),
            ("--term-canvas", "#ffffff"),
            ("--term-selection", "rgba(11,98,196,.14)"),
            ("--scrim", "color-mix(in srgb, #1d1d1f 36%, transparent)"),
        ];
        assert_eq!(
            declared.len(),
            37,
            "the layer is the shipped overlay, not a new mapping"
        );
        for (name, value) in declared {
            assert!(
                scope.contains(&format!("{name}:{value}")),
                "{name} is S5's {value}: {scope}"
            );
            assert_eq!(
                scope.matches(&format!("{name}:")).count(),
                1,
                "{name} is declared once"
            );
        }
        // Every text pair the layer paints reads at AA on its white ground, and the control
        // boundary keeps the 3:1 non-text floor the base sheet's #d9d9de missed.
        for (name, value) in [
            ("--ink", "#1d1d1f"),
            ("--muted", "#6e6e73"),
            ("--faint", "#6e6e73"),
            ("--ok", "#1a7138"),
            ("--warn", "#7d5800"),
            ("--danger", "#c0392b"),
        ] {
            let ratio = contrast_ratio(value, "#ffffff");
            assert!(ratio >= 4.5, "{name} must reach AA on white: {ratio:.2}:1");
        }
        // The control boundary is painted on white and, for the secondary button's hover, on
        // the --accent-soft wash; both keep WCAG's 3:1 non-text floor (#8b8b90 is 3.39 / 3.03).
        assert!(contrast_ratio("#8b8b90", "#ffffff") >= 3.0);
        assert!(contrast_ratio("#8b8b90", "#f2f2f5") >= 3.0);
        // The component deltas the token layer cannot express: S5 card elevation, the light
        // terminal canvas and the ink focus ring.
        assert!(css.contains(".local-workspace .card { box-shadow: var(--shadow); }"));
        assert!(css.contains(".local-workspace .term-host { background: var(--term-canvas); }"));
        assert!(
            css.contains(".local-workspace :focus-visible { outline-color: var(--focus-ring); }")
        );
        // The light layer's --muted on the A3 segment track is 4.26:1; the tab strip restores its
        // intended --panel-2 ground in the light scheme, where that pair reads 4.78:1.
        let tab_strip = ".local-workspace #live-tabs { background: var(--panel-2); }";
        let light = S5_DEVICE_COMPONENTS
            .split("@media (prefers-color-scheme: light)")
            .nth(1)
            .expect("the live-tabs fix is scoped to the light scheme");
        assert!(
            light.contains(tab_strip),
            "inactive live tabs need the --panel-2 ground in light: {light}"
        );
        let fixed = contrast_ratio("#6e6e73", "#f8f8f8");
        assert!(
            fixed >= 4.5,
            "inactive live tabs must reach AA: {fixed:.2}:1"
        );
        // The dark scheme keeps the #1f1f21 track, where --muted stays well above AA.
        assert!(contrast_ratio("#a1a1a6", "#1f1f21") >= 4.5);
    }

    /// The empty canvas already carries a "New terminal" action. The toolbar copy must yield to it
    /// while the host is empty, so a user never sees two identical primary actions at once.
    #[test]
    fn polish_p1_live_empty_state_has_one_new_terminal_cta() {
        let html = page_with_view(&empty_facts(), None, Some("live"), "test-boot").into_string();
        assert_eq!(
            html.matches(">New terminal</button>").count(),
            2,
            "both actions exist in the DOM; CSS decides which one is visible"
        );
        let css = style_sheet();
        assert!(
            css.contains(".term-panel-body:has(.term-host:empty) #term-pty { display:none; }"),
            "the toolbar CTA is hidden while the empty-state CTA owns the canvas"
        );
        assert!(
            css.contains(".term-host:empty + .term-empty { display:grid; }"),
            "the empty-state CTA is displayed exactly while the host is empty"
        );
    }

    #[test]
    fn polish_p1_dark_scheme_keeps_the_s5_card_radius() {
        let dark = FINAL_S5
            .split("@media (prefers-color-scheme: dark)")
            .nth(1)
            .expect("the final dark block")
            .split("body.local-workspace {")
            .nth(1)
            .expect("the dark workspace scope")
            .split('}')
            .next()
            .unwrap();
        assert!(
            dark.contains("--card-radius:var(--s5-card-radius)"),
            "dark cards must keep the light 20px radius from the root token: {dark}"
        );
    }

    /// The primary button paints `--accent-fg` over `--accent-hover` on hover. In dark both were
    /// `#f5f5f7`, so the label vanished (1.00:1); the hover fill must stay a fill, not become ink.
    #[test]
    fn s5_dark_primary_button_hover_keeps_aa_text_contrast() {
        let dark = FINAL_S5
            .split("@media (prefers-color-scheme: dark)")
            .nth(1)
            .expect("the final dark block")
            .split("body.local-workspace {")
            .nth(1)
            .expect("the dark workspace scope")
            .split('}')
            .next()
            .unwrap();
        let token = |name: &str| -> &str {
            dark.split(';')
                .find_map(|decl| decl.trim().strip_prefix(&format!("{name}:")))
                .map(str::trim)
                .unwrap_or_else(|| panic!("dark workspace declares {name}: {dark}"))
        };
        let (fg, hover) = (token("--accent-fg"), token("--accent-hover"));
        let ratio = contrast_ratio(fg, hover);
        assert!(
            ratio >= 4.5,
            "primary button hover text must reach AA: {fg} on {hover} = {ratio:.2}:1"
        );
    }

    /// The S5 dark layer must author the S5 dark contract's own source tokens instead of
    /// inheriting the light `:root` literals: a browser witness measured `--s5-bg` still `#fff`
    /// and `.final-card` still carrying the light card inset under
    /// `prefers-color-scheme: dark`. `design-system-s5.md` §1 changes only colour and shadow in
    /// dark, so the radius stays inherited from the light layer rather than re-authored.
    #[test]
    fn s5_dark_layer_authors_the_s5_dark_tokens() {
        let dark = FINAL_S5
            .split("@media (prefers-color-scheme: dark)")
            .nth(1)
            .expect("the final dark block")
            .split("body.local-workspace {")
            .nth(1)
            .expect("the dark workspace scope")
            .split('}')
            .next()
            .unwrap();
        // Comments mention token names, so drop them before reading declarations.
        let mut scope = String::new();
        let mut rest = dark;
        while let Some(start) = rest.find("/*") {
            scope.push_str(&rest[..start]);
            match rest[start + 2..].find("*/") {
                Some(end) => rest = &rest[start + 2 + end + 2..],
                None => {
                    rest = "";
                    break;
                }
            }
        }
        scope.push_str(rest);
        let declared = |name: &str| -> String {
            let at = scope
                .find(&format!("{name}:"))
                .unwrap_or_else(|| panic!("{name} is declared in the dark S5 scope: {scope}"));
            scope[at + name.len() + 1..]
                .split(';')
                .next()
                .unwrap()
                .trim()
                .to_owned()
        };
        // The contract's dark canvas and hairline, not the light `:root` values.
        assert_eq!(declared("--s5-bg"), "#121214");
        assert_eq!(declared("--s5-line"), "#343438");
        // The card shadow is the dark variant: neutral-black ambient plus the 6% inner highlight.
        let shadow = declared("--s5-shadow");
        assert_eq!(
            shadow,
            "0 8px 30px rgba(0,0,0,.32), 0 2px 8px rgba(0,0,0,.28), inset 0 1px 0 rgba(255,255,255,.06)"
        );
        assert!(
            !shadow.contains("rgba(17,17,26"),
            "the light ambient leaked into dark: {shadow}"
        );
        // `.final-card` paints `--shadow`; in dark it resolves through the dark S5 token.
        assert_eq!(declared("--shadow"), "var(--s5-shadow)");
        // Geometry is not a theme value: it stays inherited from the light layer.
        assert!(
            !scope.contains("--s5-card-radius:"),
            "the dark layer must not re-author geometry"
        );
    }

    /// S5 owns the dark scheme's geometry and neutral ink: a token the light layer sets must not
    /// silently fall back to A3 in dark (10px corners, terracotta selection and sidebar focus).
    /// The light layer is the palette source this audit pinned, so it must stay byte-identical.
    #[test]
    fn s5_dark_layer_keeps_the_light_geometry_and_drops_the_a3_accents() {
        let declared = |sheet: &str, name: &str| -> String {
            let at = sheet
                .find(&format!("{name}:"))
                .unwrap_or_else(|| panic!("{name} is declared in {sheet}"));
            sheet[at + name.len() + 1..]
                .split(';')
                .next()
                .unwrap()
                .trim()
                .to_owned()
        };
        let light = S5_DEVICE
            .split("body.local-workspace {")
            .nth(1)
            .expect("the S5 light scope")
            .split("\n}")
            .next()
            .unwrap();
        let dark = FINAL_S5
            .split("@media (prefers-color-scheme: dark)")
            .nth(1)
            .expect("the final dark block")
            .split("body.local-workspace {")
            .nth(1)
            .expect("the dark workspace scope")
            .split('}')
            .next()
            .unwrap();
        // Light keeps the S5 geometry; the terminal selection is the contract's blue ink.
        assert_eq!(declared(light, "--radius"), "20px");
        assert_eq!(declared(light, "--term-selection"), "rgba(11,98,196,.14)");
        assert_eq!(declared(light, "--sidebar-focus"), "#1d1d1f");
        // Dark keeps the same geometry instead of A3's 10px --radius.
        assert_eq!(declared(dark, "--card-radius"), "var(--s5-card-radius)");
        assert_eq!(declared(dark, "--radius"), "var(--s5-card-radius)");
        // The S5 dark contract's values, not A3's: neutral/blue ink, no warm accent.
        assert_eq!(declared(dark, "--term-selection"), "rgba(125,184,255,.22)");
        assert_eq!(declared(dark, "--sidebar-focus"), "#f5f5f7");
        assert_eq!(declared(dark, "--bg"), "#121214");
        assert_eq!(declared(dark, "--panel"), "#1c1c1f");
        assert_eq!(declared(dark, "--line"), "#343438");
        assert_eq!(declared(dark, "--line-strong"), "#48484e");
        assert_eq!(declared(dark, "--faint"), "#8e8e94");
        for (name, value) in [
            ("--term-canvas", "#121214"),
            ("--term-ink", "#f5f5f7"),
            ("--term-muted", "#a1a1a6"),
            ("--term-border", "#343438"),
            ("--term-green", "#5bd68f"),
            ("--term-red", "#ff7a6e"),
            ("--term-blue", "#7db8ff"),
            ("--term-yellow", "#e0b357"),
            ("--ok", "#5bd68f"),
            ("--warn", "#e0b357"),
            ("--danger", "#ff7a6e"),
        ] {
            assert_eq!(declared(dark, name), value, "{name} is the S5 dark value");
        }
        for name in [
            "--accent",
            "--accent-solid",
            "--accent-soft",
            "--focus-ring",
            "--sidebar-focus",
            "--term-selection",
        ] {
            let value = declared(dark, name);
            for a3 in ["#ff9d73", "#ffb28e", "rgba(255,157,115"] {
                assert!(
                    !value.contains(a3),
                    "{name} keeps the A3 terracotta {a3} in dark: {value}"
                );
            }
        }
    }

    #[test]
    fn polish_p1_disabled_controls_use_explicit_aa_tokens() {
        for scope in [
            FINAL_S5
                .split("body.local-workspace {")
                .nth(1)
                .expect("the light workspace scope")
                .split('}')
                .next()
                .unwrap(),
            FINAL_S5
                .split("@media (prefers-color-scheme: dark)")
                .nth(1)
                .expect("the final dark block")
                .split("body.local-workspace {")
                .nth(1)
                .expect("the dark workspace scope")
                .split('}')
                .next()
                .unwrap(),
        ] {
            let declared = |sheet: &str, name: &str| -> String {
                sheet
                    .split(';')
                    .find_map(|decl| {
                        decl.trim()
                            .strip_prefix(&format!("{name}:"))
                            .map(str::trim)
                            .map(str::to_owned)
                    })
                    .unwrap_or_else(|| panic!("{name} is declared in {sheet}"))
            };
            let value = |name: &str| -> String {
                let raw = declared(scope, name);
                match raw.strip_prefix("var(").and_then(|v| v.strip_suffix(')')) {
                    Some(root_name) => declared(MACOS_V2, root_name),
                    None => raw,
                }
            };
            let (fg, bg) = (value("--disabled-fg"), value("--disabled-bg"));
            let ratio = contrast_ratio(&fg, &bg);
            assert!(
                ratio >= 4.5,
                "disabled text must reach AA: {fg} on {bg} = {ratio:.2}:1"
            );
        }
        assert!(
            COMPONENTS.contains(
                ".btn-tone-danger:disabled, .btn-secondary:disabled, .term-close:disabled { color: var(--disabled-fg); background: var(--disabled-bg)"
            ),
            "disabled controls read the explicit tokens instead of the visible-text faint"
        );
    }

    #[test]
    fn polish_p1_footer_machine_details_hit_area() {
        let link = rule(FINAL_P1, ".statusbar .status-link");
        assert!(link.contains("display:inline-flex"), "{link}");
        assert!(link.contains("min-height:32px"), "{link}");
        assert!(
            !link.contains("font-size:"),
            "the 12px footer text size is inherited, not grown: {link}"
        );
    }

    #[test]
    fn polish_p1_flat_nav_icons_match_the_view_links() {
        let sheets = format!("{FINAL_S5}{FINAL_P1}");
        let dark_at = sheets
            .find("@media (prefers-color-scheme: dark)")
            .expect("the final dark block");
        let dark = &sheets[dark_at..];
        for view in ["overview", "work", "live", "machine"] {
            let selector = format!(r#".local-nav a[data-machine-view="{view}"] .local-nav-icon"#);
            let light_rule = rule(MACOS_V2, &selector);
            assert!(
                light_rule.contains("background-image:url(\"data:image/svg+xml"),
                "{selector} paints an icon: {light_rule}"
            );
            assert!(
                light_rule.contains("stroke-width%3D%271.5%27"),
                "{selector} uses the 1.5px ink stroke: {light_rule}"
            );
            assert!(
                light_rule.contains("stroke-linejoin%3D%27round%27%3E"),
                "{selector} carries a well-formed closing SVG attribute: {light_rule}"
            );
            assert!(
                dark.contains(&selector) && dark.contains("stroke%3D%27%23f5f5f7%27"),
                "dark nav icons use the dark ink token"
            );
        }
        assert!(
            !MACOS_V2.contains("a[href=\"/panel\"] .local-nav-icon"),
            "the pre-flat-nav href selectors are gone"
        );
        let html =
            page_with_view(&empty_facts(), None, Some("overview"), "test-boot").into_string();
        assert!(html.contains("data-machine-view=\"overview\""));
        assert!(html.contains("data-machine-view=\"machine\""));
    }

    #[test]
    fn polish_p1_summary_copy_matches_the_counts_it_renders() {
        // The Overview strip must print the projection's own call count, and the empty-state
        // sentence must appear exactly when that count is zero — never a stale "5" or a
        // contradictory "no call" beside a populated count.
        let expected = panel_workspace::project(&facts(), None, 20, "test-boot")
            .counts
            .calls;
        let populated = page_with_view(&facts(), None, Some("overview"), "test-boot").into_string();
        assert!(
            populated.contains(&format!(">{expected} recorded</p>")),
            "the strip counts the projected calls: {expected}"
        );
        assert_eq!(
            populated.contains("No call has been recorded on this machine yet."),
            expected == 0,
            "the empty-state claim must match the projected count"
        );
        let empty =
            page_with_view(&empty_facts(), None, Some("overview"), "test-boot").into_string();
        assert!(empty.contains("No call has been recorded on this machine yet."));
        let work =
            page_with_view(&facts(), Some("session-1"), Some("work"), "test-boot").into_string();
        assert!(
            work.contains("Session session-1"),
            "the detail names the selected session: {work}"
        );
        assert!(
            !work.contains("No Session selected"),
            "a selected session must not read as unselected"
        );
    }

    /// C5: a column header must name its column to a screen reader's table navigation.
    #[test]
    fn p2_recent_events_headers_declare_column_scope() {
        let html = page_with_view(&empty_facts(), None, Some("machine"), "test-boot").into_string();
        assert!(
            html.contains(r#"<th scope="col">when</th>"#),
            "the time column needs an explicit scope"
        );
        assert!(
            html.contains(r#"<th scope="col">event</th>"#),
            "the event column needs an explicit scope"
        );
        assert!(
            !html.contains("<th>when</th>") && !html.contains("<th>event</th>"),
            "no unscoped header remains"
        );
    }

    /// C2: a disabled control must say why, not only look disabled.
    #[test]
    fn p2_disabled_live_controls_explain_why() {
        let empty = page_with_view(&empty_facts(), None, Some("live"), "test-boot").into_string();
        for fragment in [
            r#"id="term-attach-select" disabled aria-describedby="term-attach-reason""#,
            r#"id="term-attach" class="btn-secondary" type="button" disabled aria-describedby="term-attach-reason""#,
            r#"id="term-attach-reason" class="p2-reason""#,
            "No live session to attach. Open a terminal first.",
            r#"id="term-close" class="term-close btn-tone-danger" type="button" disabled aria-describedby="term-close-reason""#,
            r#"id="term-close-reason" class="p2-reason""#,
            "No live session to close.",
        ] {
            assert!(empty.contains(fragment), "{fragment} is missing: {empty}");
        }
        let with_session = page_with_view(&facts(), None, Some("live"), "test-boot").into_string();
        assert!(
            with_session.contains("A live session is available to attach."),
            "the reason must track the enabled state"
        );
        assert!(
            FINAL_P1.contains(".p2-reason") && FINAL_P1.contains("clip:rect(0,0,0,0)"),
            "the reason is available to assistive tech without moving the layout"
        );
    }

    /// The attach select is in the Live view an operator meets by default, so its label must
    /// be visible text: an sr-only hint names the control for assistive tech but gives a sighted
    /// user nothing to associate with the select (the a11y gate fails it as `input-label`).
    #[test]
    fn p2_attach_select_has_a_visible_label() {
        let html = page_with_view(&facts(), None, Some("live"), "test-boot").into_string();
        assert!(
            html.contains(
                r#"<label class="term-attach-label" for="term-attach-select">Choose a live session</label>"#
            ),
            "the attach select needs a visible label: {html}"
        );
        assert!(
            !html.contains(r#"<label class="sr-only" for="term-attach-select">"#),
            "the attach select's label must not be for assistive technology only"
        );
    }

    /// C3: one token swap must restyle every component; dark must only keep real overrides.
    #[test]
    fn p2_final_components_read_tokens_not_literals() {
        for selector in [
            r#".final-nav a[aria-current="page"]"#,
            ".final-btn, .local-workspace .final-btn",
            ".final-btn.secondary, .local-workspace .final-btn.secondary",
        ] {
            let rule = rule(FINAL_S5, selector);
            for literal in ["#fff", "#1d1d1f", "#d9d9de"] {
                assert!(
                    !rule.contains(literal),
                    "{selector} still hard-codes {literal}: {rule}"
                );
            }
        }
        let hover = rule(FINAL_P1, ".final-btn.secondary:hover");
        assert!(
            !hover.contains("#f5f5f7"),
            "the hover fill is a token: {hover}"
        );
        let selected = rule(FINAL_S5, r#".final-nav a[aria-current="page"]"#);
        assert!(selected.contains("background:var(--panel)"), "{selected}");
        assert!(
            selected.contains("border:1px solid var(--ink)"),
            "{selected}"
        );
        let filled = rule(FINAL_S5, ".final-btn, .local-workspace .final-btn");
        assert!(filled.contains("background:var(--ink)"), "{filled}");
        assert!(filled.contains("color:var(--panel)"), "{filled}");
        let secondary = rule(
            FINAL_S5,
            ".final-btn.secondary, .local-workspace .final-btn.secondary",
        );
        assert!(
            secondary.contains("border-color:var(--line-strong)"),
            "{secondary}"
        );
        assert!(hover.contains("var(--accent-soft)"), "{hover}");
        let dark = FINAL_P1
            .split("@media (prefers-color-scheme: dark) {")
            .nth(1)
            .expect("the final dark block")
            .split("\n}")
            .next()
            .expect("the dark block closes");
        for redundant in [
            r#".final-nav a[aria-current="page"]"#,
            ".final-btn.secondary,",
            ".final-stat, .final-card",
        ] {
            assert!(
                !dark.contains(redundant),
                "{redundant} merely restated a token value: {dark}"
            );
        }
        let dark_filled = dark
            .split('}')
            .find(|group| group.contains(".final-btn, .local-workspace .final-btn"))
            .expect("the one dark override that changes paint");
        assert!(
            dark_filled.contains("background:var(--panel-2)"),
            "{dark_filled}"
        );
        assert!(dark_filled.contains("color:var(--ink)"), "{dark_filled}");
    }

    /// C1: product-visible copy is plain language; raw audit keys live in the copy payload.
    #[test]
    fn p2_machine_details_use_plain_language_and_keep_raw_facts_in_copy() {
        let html = page_with_view(&facts(), None, Some("machine"), "test-boot").into_string();
        let visible = visible_page(&html);
        // The machine pane names plain destinations and artifacts, not raw audit field names.
        for plain in [
            "<dt>MCP endpoint</dt>",
            "<dt>Install token</dt>",
            "<dt>Read it</dt>",
        ] {
            assert!(visible.contains(plain), "{plain} is a plain row label");
        }
        assert!(
            visible.contains("<dt>Console</dt>") && visible.contains("console.example.test"),
            "the linked console is named plainly, without raw audit keys"
        );
        for raw in ["pid 4242", "lastVerdict", "repairOffset"] {
            assert!(!visible.contains(raw), "{raw} must not be product-visible");
        }
        assert!(
            visible.contains("The path below is where it reads the token"),
            "the token path needs plain-language guidance"
        );
        let text = diagnostics(&facts());
        assert!(
            text.contains("pid 4242"),
            "support facts stay in the copy payload"
        );
        assert!(
            text.contains("last verdict: verified"),
            "the raw verdict stays in the copy payload"
        );
    }
}

/// A standalone answer page for a panel form action.
///
/// A form action is a browser navigation, so its answer is a page, not a JSON body: what
/// happened, the facts that matter, an optional next step and the way back to the panel. It
/// reuses the panel's document shell and style sheet so it reads as the same application.
pub(crate) fn action_page(
    title: &str,
    heading: &str,
    message: &str,
    next: Option<&str>,
    facts: &[(&str, String)],
    form: Option<Markup>,
    back_links: &[(&str, &str)],
) -> Markup {
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                title { (title) }
                style { (PreEscaped(style_sheet())) }
            }
            body class="app local-workspace" {
                header class="topbar" {
                    a class="brand" href="/panel" {
                        (PreEscaped(BRAND_MARK))
                        span class="brand-name" { "Summrise" }
                    }
                }
                main id="content" tabindex="-1" class="action-page" {
                    section class="card" {
                        div class="card-body" {
                            p class="eyebrow" { "This machine" }
                            h1 { (heading) }
                            p class="lede" { (message) }
                            @if let Some(next) = next {
                                p class="hint" { (next) }
                            }
                            @if !facts.is_empty() {
                                dl class="action-facts" {
                                    @for (name, value) in facts {
                                        dt { (name) }
                                        dd { (value) }
                                    }
                                }
                            }
                            @if let Some(form) = form {
                                (form)
                            }
                            nav class="action-back" aria-label="Back to the panel" {
                                @for (href, label) in back_links {
                                    a class="button" href=(href) { (label) }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The confirmation form: the same abort endpoint with the explicit yes, so the first press can
/// only ask and the second press is the one that ends the record.
pub(crate) fn abort_confirm_form(id: &str, panel_token: &str) -> Markup {
    html! {
        form class="action-form" method="post" action=(format!("/api/panel/txns/{id}/abort")) {
            input type="hidden" name="panel_token" value=(panel_token);
            input type="hidden" name="confirm" value="yes";
            button type="submit" class="button danger" { "Abort transaction" }
        }
    }
}

/// The answer page of a failed "Check for updates now": the reason, what the operator can do next,
/// and the way back to the Updates card.
pub(crate) fn update_error_page(reason: &str) -> Markup {
    action_page(
        "Summrise — update check",
        "The update check did not start",
        reason,
        Some("The scheduled checks still run. Retry from Updates, or check the update source in Machine details."),
        &[],
        None,
        &[("/panel#updates", "Back to Updates"), ("/panel", "Open the panel")],
    )
}

// Legacy Activity ledger fixtures: kept only for the gated renderer tests.
/// The shared Owner recovery form for the Activity ledger. A transaction is a
/// record, not an atomic operation: the button ends the record; it does not roll work back.
///
/// The form is one native POST and works without JavaScript: the endpoint answers a confirmation
/// page first, and only its explicit yes ends the record. Its destructive weight is carried by the
/// surface's `.txn-abort` styling, and the consequence sentence is bound to the button so a screen
/// reader announces what the action ends before it is pressed.
#[cfg(test)]
pub(crate) fn txn_abort_form(id: &str, panel_token: &str) -> Markup {
    let hint_id = format!("txn-abort-hint-{id}");
    html! {
        form method="post" action=(format!("/api/panel/txns/{id}/abort")) class="txn-abort" {
            input type="hidden" name="panel_token" value=(panel_token);
            p class="hint" id=(hint_id.clone()) { "Ends this working transaction record. It does not undo work already done." }
            button type="submit" aria-describedby=(hint_id) { "Abort transaction" }
        }
    }
}
