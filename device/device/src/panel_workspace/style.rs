//! The workspace shell's component stylesheet.

/// The workspace shell's component rules. Palette, type, spacing and focus remain the shared product
/// tokens; this sheet only gives the activity/live split and the collapsed machine controls shape.
pub(crate) const WORKSPACE_COMPONENTS: &str = r##"
  .workspace-shell { display:grid; gap:var(--sp-5); min-width:0; }
  .workspace-hero .actions { margin-left:auto; }
  .workspace-layout { display:grid; grid-template-columns:minmax(20rem, 1fr) minmax(0, 1.55fr); gap:var(--sp-5); align-items:start; min-width:0; }
  .workspace-activity, .workspace-live { min-width:0; border:1px solid var(--line); border-radius:var(--radius); background:var(--panel); }
  .workspace-pane-head { display:flex; flex-wrap:wrap; align-items:center; gap:var(--sp-2) var(--sp-3); padding:var(--sp-4); border-bottom:1px solid var(--line); }
  .workspace-pane-head h2 { margin:0; font-size:var(--fs-lg); font-weight:var(--fw-semi); }
  .workspace-pane-head .hint { margin-left:auto; }
  .workspace-session-bar { display:grid; gap:var(--sp-3); padding:var(--sp-4); border-bottom:1px solid var(--line); }
  .workspace-session-form { display:grid; grid-template-columns:minmax(0, 1fr) auto; gap:var(--sp-2); margin:0; padding:0; border:0; }
  .workspace-session-form label { grid-column:1 / -1; }
  .workspace-session-form select { min-width:0; min-height:var(--control-h); font:inherit; font-size:var(--fs-base); color:var(--ink); background:var(--surface); border:1px solid var(--line-strong); border-radius:var(--radius-sm2); padding:0 var(--sp-2); }
  .workspace-session-form button { min-height:var(--control-h); font:inherit; font-size:var(--fs-base); font-weight:var(--fw-semi); padding:var(--sp-2) var(--sp-3); border:1px solid transparent; border-radius:var(--radius-sm2); background:var(--accent-solid); color:var(--accent-fg); cursor:pointer; }
  .workspace-session-links { display:flex; flex-wrap:wrap; gap:var(--sp-2); }
  .workspace-session-link { max-width:100%; padding:var(--sp-1) var(--sp-2); border:1px solid var(--line); border-radius:var(--radius-pill); color:var(--muted); font-size:var(--fs-base); text-decoration:none; overflow-wrap:anywhere; }
  .workspace-session-link[aria-current="page"], .workspace-session-link[data-active-session="true"] { border-color:var(--accent); color:var(--accent); }
  .workspace-session-summary { display:grid; gap:var(--sp-2); margin:0; padding:var(--sp-4); border-bottom:1px solid var(--line); }
  .workspace-session-summary h3 { margin:0; font-size:var(--fs-base); font-weight:var(--fw-semi); overflow-wrap:anywhere; }
  .workspace-session-summary p { margin:0; }
   /* Ending work is destructive: danger tone by default, never only on hover. */
   #session-end { min-height:var(--control-h); font:inherit; font-size:var(--fs-base); font-weight:var(--fw-semi); padding:var(--sp-2) var(--sp-3); border:1px solid var(--danger); border-radius:var(--radius-sm2); background:var(--danger-soft); color:var(--danger); cursor:pointer; }
   #session-end:disabled { color:var(--disabled-fg); background:var(--disabled-bg); border-color:var(--line); cursor:not-allowed; }
  .workspace-goal { font-family:var(--font-serif); }
  .workspace-counts { display:flex; flex-wrap:wrap; align-items:center; gap:var(--sp-1) var(--sp-2); margin:0; padding:var(--sp-3) var(--sp-4); border-bottom:1px solid var(--line); }
  .workspace-counts .chip { color:var(--muted); }
  .workspace-counts .chip.ok { color:var(--ok); }
  .workspace-counts .chip.fail { color:var(--danger); }
  .workspace-counts-caption { color:var(--faint); font-size:var(--fs-sm); }
  .workspace-event-list {
    list-style:none; max-height:36rem; margin:0; padding:0; overflow:auto;
    scrollbar-width:thin; scrollbar-color:var(--line-strong) transparent;
  }
  .workspace-event-list::-webkit-scrollbar { width: var(--sp-2-5); }
  .workspace-event-list::-webkit-scrollbar-track { background: transparent; }
  .workspace-event-list::-webkit-scrollbar-thumb { background: var(--line-strong); border-radius: var(--radius-pill); }
  /* The bounded list scrolls, but Chrome's overlay scrollbars draw nothing at rest, so the row cut at
     the card edge read as broken. The wrapper paints a bottom fade only while the live layer measures
     more activity below (`data-scrollable`), and clears it at the end of the list; the fade is a
     pointer-events-free overlay on the wrapper, never a background on a text ancestor, so the
     accessibility contract can still measure every row's contrast. The thin painted scrollbar is the
     pointer-user equivalent.
     THE SAME MEASUREMENT OPENS THE CLIPPED WINDOW TO THE KEYBOARD. The list is the scroll container, so
     the live layer gives it `tabindex="0"` exactly while `scrollHeight > clientHeight` — a list that
     already shows every row is not an interactive region and adds no Tab stop, and below 900px
     (max-height:none) the measurement sees no clip at all. The page's universal `:focus-visible` ring
     (2px solid accent, 2px offset) is deliberately not overridden here, so the focused region keeps
     the same visible outline every other control uses. */
  .workspace-event-scroll { position:relative; min-width:0; }
  .workspace-event-scroll::after { content:""; position:absolute; left:0; right:var(--sp-2-5); bottom:0; height:2.5rem; background:linear-gradient(transparent, var(--panel)); opacity:0; pointer-events:none; transition:opacity var(--dur-interaction); }
  .workspace-event-scroll[data-scrollable="true"]::after { opacity:1; }
  .workspace-event { display:grid; grid-template-columns:auto minmax(0, 1fr) auto; gap:var(--sp-1) var(--sp-3); align-items:baseline; padding:var(--sp-3) var(--sp-4); border-bottom:1px solid var(--line); min-width:0; }
  .workspace-event:last-child { border-bottom:0; }
  .workspace-event-time { color:var(--muted); font-family:var(--font-mono); font-size:var(--fs-sm); }
  .workspace-event-summary { min-width:0; font-size:var(--fs-base); overflow-wrap:anywhere; }
  .workspace-event-group { color:var(--faint); font-size:var(--fs-base); text-transform:uppercase; letter-spacing:var(--tracking-label); }
  .workspace-event-evidence { grid-column:2 / -1; min-width:0; }
  .workspace-event-evidence summary { cursor:pointer; color:var(--muted); font-size:var(--fs-base); }
  .workspace-event-evidence dl { margin-top:var(--sp-2); }
  .workspace-event-evidence dd { white-space:pre-wrap; }
  .workspace-note { margin:0; padding:var(--sp-3) var(--sp-4); color:var(--muted); font-size:var(--fs-base); line-height:1.6; border-top:1px solid var(--line); }
  /* The follow toggle carries its own state: a green dot and "Following live" while pressed, so the
     state is readable without hovering. The dot is a pseudo-element, leaving textContent to JS. */
  #follow-current { margin-left:auto; min-height:var(--control-h); font:inherit; font-size:var(--fs-base); font-weight:var(--fw-semi); padding:var(--sp-2) var(--sp-3); border:1px solid var(--line-strong); border-radius:var(--radius-sm2); background:var(--surface); color:var(--ink); cursor:pointer; }
  #follow-current[aria-pressed="true"]::before { content:""; display:inline-block; width:var(--sp-2); height:var(--sp-2); margin-right:var(--sp-2); border-radius:var(--radius-pill); background:var(--ok); vertical-align:middle; }
  /* Live status only speaks when it is not the default: an idle status stays in the accessibility
     tree but out of sight, so the header shows one state concept instead of two competing badges. */
  .workspace-status-chip.is-idle { position:absolute; width:1px; height:1px; margin:-1px; padding:0; overflow:hidden; clip-path:inset(50%); white-space:nowrap; }
  /* Segmented control: one recessed track, one raised selected cell with an accent indicator. */
  #live-tabs { display:flex; flex-wrap:wrap; gap:var(--sp-1); padding:var(--sp-1); border-bottom:1px solid var(--line); background:var(--panel-2); border-radius:var(--radius-sm2); }
  .live-tab { display:inline-flex; flex-wrap:wrap; align-items:baseline; gap:var(--sp-2); min-height:var(--control-h); padding:var(--sp-2) var(--sp-3); border:1px solid transparent; border-radius:var(--radius-sm2); background:transparent; color:var(--muted); font:inherit; font-size:var(--fs-base); font-weight:var(--fw-semi); cursor:pointer; }
  .live-tab[aria-selected="true"] { background:var(--panel); color:var(--accent); border-color:var(--line); box-shadow:var(--elev-segment), inset 0 -2px 0 var(--accent); }
  .live-tab:disabled { color:var(--faint); background:transparent; border-style:dashed; cursor:not-allowed; }
  .live-tab-stage { font-size:var(--fs-base); font-weight:500; }
  .workspace-view-pane { min-width:0; padding:var(--sp-4); }
  .workspace-view-pane[hidden] { display:none; }
  .workspace-disabled { display:grid; place-items:center; min-height:20rem; margin:0; color:var(--muted); text-align:center; line-height:1.6; }
  .browser-controls { display:grid; gap:var(--sp-3); min-width:0; }
  .browser-controls label { font-size:var(--fs-base); font-weight:600; }
  #browser-targets, #browser-address { width:100%; min-width:0; min-height:var(--control-h); font:inherit; font-size:var(--fs-base); color:var(--ink); background:var(--surface); border:1px solid var(--line-strong); border-radius:var(--radius-xs); padding:var(--sp-2) var(--sp-3); }
  .browser-address-row { display:grid; grid-template-columns:minmax(0, 1fr) auto; gap:var(--sp-2); align-items:end; }
  .browser-address-row label { grid-column:1 / -1; }
  .browser-address-hint { position:absolute; width:1px; height:1px; margin:-1px; padding:0; border:0; overflow:hidden; clip-path:inset(50%); white-space:nowrap; }
  .browser-actions { display:flex; flex-wrap:wrap; gap:var(--sp-2); }
  .browser-actions button { flex:1 1 8rem; min-height:var(--control-h); font:inherit; font-size:var(--fs-base); font-weight:600; padding:var(--sp-2) var(--sp-3); border:1px solid var(--line-strong); border-radius:var(--radius-xs); background:var(--surface); color:var(--ink); cursor:pointer; }
  /* One primary in the row: Navigate commits the address; Close/Stop stay neutral so the row reads
     in the order it acts instead of as three equal-weight buttons. */
  #browser-navigate { background:var(--accent-solid); color:var(--accent-fg); border-color:transparent; }
  #browser-navigate:hover { background:var(--accent-hover); color:var(--accent-fg); }
  #browser-operation { margin:var(--sp-3) 0 0; font-size:var(--fs-base); font-weight:var(--fw-semi); overflow-wrap:anywhere; }
  .browser-stage { min-width:0; margin-top:var(--sp-3); }
  #browser-frame { display:block; width:100%; max-width:100%; min-height:16rem; max-height:32rem; object-fit:contain; border:1px solid var(--line-strong); border-radius:var(--radius-xs); background:var(--term-canvas); }
  #browser-frame[hidden] { display:none; }
  #browser-placeholder { min-height:16rem; border:1px dashed var(--line-strong); border-radius:var(--radius-xs); }
  #browser-status, #browser-frame-time { margin:var(--sp-3) 0 0; overflow-wrap:anywhere; }
  .files-breadcrumbs, .files-list { min-width:0; }
  .files-breadcrumb-list { display:flex; flex-wrap:wrap; gap:var(--sp-1) var(--sp-2); list-style:none; margin:0 0 var(--sp-3); padding:0; }
  .files-breadcrumb-list li { min-width:0; }
  .files-breadcrumb-list li + li::before { content:"/"; margin-right:var(--sp-2); color:var(--faint); }
  .files-breadcrumb { min-height:var(--control-h); max-width:100%; padding:var(--sp-2) var(--sp-3); border:1px solid var(--line-strong); border-radius:var(--radius-xs); background:var(--surface); color:var(--accent); font:inherit; font-size:var(--fs-base); font-weight:600; overflow-wrap:anywhere; cursor:pointer; }
  .files-breadcrumb:disabled { color:var(--ink); cursor:default; }
  .files-status { margin:0 0 var(--sp-3); color:var(--muted); font-size:var(--fs-base); font-weight:var(--fw-semi); overflow-wrap:anywhere; }
  .files-status[data-state="refused"], .files-status[data-state="failed"] { color:var(--error); }
  #files-retry { min-height:var(--control-h); margin-bottom:var(--sp-3); padding:var(--sp-2) var(--sp-3); border:1px solid transparent; border-radius:var(--radius-xs); background:var(--accent-solid); color:var(--accent-fg); font:inherit; font-size:var(--fs-base); font-weight:600; cursor:pointer; }
  #files-retry[hidden], #files-list[hidden] { display:none; }
  .files-list { list-style:none; max-height:36rem; margin:0; padding:0; overflow:auto; border:1px solid var(--line-strong); border-radius:var(--radius-xs); scrollbar-width:thin; scrollbar-color:var(--line-strong) transparent; }
  .files-row { display:grid; grid-template-columns:minmax(0, 1fr) auto auto auto; gap:var(--sp-1) var(--sp-3); align-items:center; min-width:0; padding:var(--sp-3) var(--sp-4); border-bottom:1px solid var(--line); font-size:var(--fs-base); }
  .files-row:last-child { border-bottom:0; }
  .files-name, .files-kind, .files-length { min-width:0; }
  .files-name { overflow-wrap:anywhere; }
  .files-kind, .files-length { color:var(--muted); font-size:var(--fs-base); white-space:nowrap; }
  .files-directory, .files-preview-button, .files-diff-button { width:100%; min-height:var(--control-h); padding:var(--sp-2) var(--sp-3); border:1px solid var(--line); border-radius:var(--radius-xs); background:var(--surface); color:var(--accent); font:inherit; font-size:var(--fs-base); font-weight:600; text-align:left; overflow-wrap:anywhere; cursor:pointer; }
  .files-preview-button, .files-diff-button { box-sizing:border-box; width:auto; max-width:100%; white-space:nowrap; }
  /* The preview and diff regions are bounded, independently scrollable windows. Every box is
     min-width:0 and long lines wrap, so neither content nor a diff can create horizontal overflow
     at 390/1280/1440. Both panes share this one no-overflow rule set and the same box model. */
  .files-preview, .files-diff { min-width:0; margin-top:var(--sp-4); }
  .files-preview[hidden], .files-diff[hidden] { display:none; }
  .files-preview-status { margin:0 0 var(--sp-2); color:var(--muted); font-size:var(--fs-base); font-weight:var(--fw-semi); overflow-wrap:anywhere; }
  .files-preview-status[data-state="refused"], .files-preview-status[data-state="failed"] { color:var(--error); }
  .files-preview-close { box-sizing:border-box; min-height:var(--control-h); margin:0 0 var(--sp-2); padding:var(--sp-2) var(--sp-3); border:1px solid var(--line-strong); border-radius:var(--radius-xs); background:var(--surface); color:var(--ink); font:inherit; font-size:var(--fs-base); font-weight:600; cursor:pointer; }
  .files-preview-close[hidden] { display:none; }
  .files-preview-text { box-sizing:border-box; display:block; min-width:0; width:100%; max-width:100%; max-height:24rem; margin:0; padding:var(--sp-3); overflow:auto; white-space:pre-wrap; overflow-wrap:anywhere; border:1px solid var(--line-strong); border-radius:var(--radius-xs); background:var(--term-canvas); color:var(--ink); font-family:var(--font-mono); font-size:var(--fs-base); scrollbar-width:thin; scrollbar-color:var(--line-strong) transparent; }
  .files-diff-status { margin:0 0 var(--sp-2); color:var(--muted); font-size:var(--fs-base); font-weight:var(--fw-semi); overflow-wrap:anywhere; }
  .files-diff-status[data-state="refused"], .files-diff-status[data-state="failed"] { color:var(--error); }
  .files-diff-close { box-sizing:border-box; min-height:var(--control-h); margin:0 0 var(--sp-2); padding:var(--sp-2) var(--sp-3); border:1px solid var(--line-strong); border-radius:var(--radius-xs); background:var(--surface); color:var(--ink); font:inherit; font-size:var(--fs-base); font-weight:600; cursor:pointer; }
  .files-diff-close[hidden] { display:none; }
  .files-diff-text { box-sizing:border-box; display:block; min-width:0; width:100%; max-width:100%; max-height:24rem; margin:0; padding:var(--sp-3); overflow:auto; white-space:pre-wrap; overflow-wrap:anywhere; border:1px solid var(--line-strong); border-radius:var(--radius-xs); background:var(--term-canvas); color:var(--ink); font-family:var(--font-mono); font-size:var(--fs-base); scrollbar-width:thin; scrollbar-color:var(--line-strong) transparent; }
  .ops-status { margin:0 0 var(--sp-3); color:var(--muted); font-size:var(--fs-base); font-weight:var(--fw-semi); overflow-wrap:anywhere; }
  .ops-status[data-state="missing"], .ops-status[data-state="failed"] { color:var(--error); }
  .ops-list { list-style:none; max-height:36rem; margin:0; padding:0; overflow:auto; border:1px solid var(--line-strong); border-radius:var(--radius-xs); scrollbar-width:thin; scrollbar-color:var(--line-strong) transparent; }
  .ops-list[hidden] { display:none; }
  .ops-row { display:grid; grid-template-columns:auto minmax(0, 1fr) auto; gap:var(--sp-1) var(--sp-3); align-items:baseline; min-width:0; padding:var(--sp-3) var(--sp-4); border-bottom:1px solid var(--line); font-size:var(--fs-base); }
  .ops-row:last-child { border-bottom:0; }
  .ops-time { color:var(--muted); font-family:var(--font-mono); font-size:var(--fs-sm); }
  .ops-summary { min-width:0; overflow-wrap:anywhere; }
  .ops-group { margin-right:var(--sp-2); color:var(--faint); font-size:var(--fs-base); text-transform:uppercase; letter-spacing:var(--tracking-label); }
   .machine-details { min-width:0; border:1px solid var(--line); border-radius:var(--radius); background:var(--panel); }
  .machine-details > summary { min-height:var(--control-h); padding:var(--sp-3) var(--sp-4); font-size:var(--fs-base); font-weight:var(--fw-semi); color:var(--ink); cursor:pointer; }
  /* The summary's label and its section hints are two items, not one word. They stay inline and the
     gap is the hint's own margin, so the native list-item marker always shares the first line with
     the label: a block or flex wrapper would be full-width at 390px and orphan the marker above it
     (the summary would grow to three lines). The summary itself stays list-item, so it is still a
     native disclosure. */
  .machine-details > summary > .hint { margin-left:var(--sp-3); }
  .machine-details[open] > summary { border-bottom:1px solid var(--line); }
  .machine-details-body { display:grid; gap:var(--sp-5); padding:var(--sp-4); }
  .machine-detail-section { min-width:0; }
  .machine-detail-section > h3 { margin:0 0 var(--sp-3); font-size:var(--fs-base); font-weight:var(--fw-semi); }
  .machine-detail-grid { display:grid; grid-template-columns:repeat(2, minmax(0, 1fr)); gap:var(--sp-5); }
  .machine-copy-tools { display:flex; flex-wrap:wrap; align-items:center; gap:var(--sp-2); margin-bottom:var(--sp-4); }
  .term-panel-body { display:grid; gap:var(--sp-3); min-width:0; }
  .term-panel-heading { display:flex; flex-wrap:wrap; align-items:baseline; gap:var(--sp-2) var(--sp-3); }
  .term-panel-heading h3 { margin:0; font-size:var(--fs-base); font-weight:var(--fw-semi); }
  .term-panel-heading .hint { margin:0; }
  .term-serial-details { min-width:0; }
  .term-serial-details > summary { min-height:var(--control-h); padding:var(--sp-2) 0; color:var(--muted); font-size:var(--fs-base); cursor:pointer; }
  .term-serial-fields { display:flex; flex-wrap:wrap; align-items:end; gap:var(--sp-2); padding:var(--sp-2) 0 var(--sp-3); }
  .term-sessions { margin:0; padding-top:var(--sp-3); border-top:1px solid var(--line); }
  .term-session-list { display:flex; flex-wrap:wrap; gap:var(--sp-2); list-style:none; margin:var(--sp-2) 0 0; padding:0; }
  .term-session-link { max-width:100%; overflow-wrap:anywhere; }
  @media (max-width: 900px) {
    .workspace-layout, .machine-detail-grid { grid-template-columns:minmax(0, 1fr); }
    /* Reading order is DOM order: the AI activity summary stays above Live view. */
    .workspace-event-list { max-height:none; }
    .workspace-event { grid-template-columns:minmax(0, 1fr) auto; }
    .workspace-event-time { grid-column:1; }
    .workspace-event-summary { grid-column:1 / -1; }
    .workspace-event > .chip { grid-column:2; grid-row:1; justify-self:end; }
    .workspace-event-evidence { grid-column:1 / -1; }
  }
  @media (max-width: 600px) {
    .workspace-hero .actions { margin-left:0; width:100%; }
    .workspace-event { grid-template-columns:auto minmax(0, 1fr); }
    .workspace-event > .chip { grid-column:2; justify-self:start; }
    .workspace-event-evidence { grid-column:1 / -1; }
    .workspace-session-form { grid-template-columns:minmax(0, 1fr); }
    .workspace-pane-head .hint { margin-left:0; }
    #follow-current { margin-left:0; }
    .ops-row { grid-template-columns:auto minmax(0, 1fr); }
    .ops-row > .chip { grid-column:2; justify-self:start; }
    /* Two columns, not a ragged wrap: Terminal/Browser share row one and Files/Operations row two,
       so the narrow tablist reads as a deliberate 2-row control at every width. */
    #live-tabs { display:grid; grid-template-columns:repeat(2, minmax(0, 1fr)); }
    .live-tab { justify-content:center; }
    .browser-address-row { grid-template-columns:minmax(0, 1fr); }
    .browser-address-row button { width:100%; }
    .term-close { margin-left:0; }
  }
"##;
