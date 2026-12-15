"use strict";
// The tray's rows as data, so their wording, order and the version row can be tested without
// launching Electron. `main.ts` maps `action` to the one thing that row does; anything without an
// action is a label the poll fills in (version, health).
//
// THE FOUR SESSION ROWS ARE THE RUST SHELL'S (G8-A/G8-B): the top of the tray is a copy of the
// desktop chrome's Session section (`src/app-menu.ts` is the shortcut table; the menu.rs row order is
// new-pty/new-ssh/new-serial/new-browser), and each row delivers the session deep link to the main
// window. The `console` row STAYS: it is the degraded remote-console probe (system browser, local
// fallback) until P1/G7 decides the console's home; no console window exists in this shell.
//
// TWO SURFACES, TWO WINDOWS: the device's local page at `/` (plus the probed remote console row,
// degraded: system browser, never the main window — see `shell-diagnostics.js`) and the two panes
// of the thin host window (Browser, Harness). There is no "Open" row: a row that means "focus
// whatever is already there" is the tray icon's own click. The retired `/activity` (transcript)
// and `/panel` documents are gone from the menu with the routes that served them.
//
// DIAGNOSTICS ROWS (Copy shell diagnostics / About / log folder) are the Rust shell tray's trio
// in degraded form: the text is composed in `shell-diagnostics.js`, the copy is one clipboard
// write, and the log folder is opened, never written by this host.
//
// THE VERSION ROW IS THE POINT: a tray that only says "Browser" and "Quit" makes the running build
// invisible, and "is this the update I installed?" becomes a guessing game. The row is disabled on
// purpose — it is a fact, not a button.
function trayMenuRows(facts) {
  const version = facts && typeof facts.version === "string" ? facts.version : "";
  const health = facts && typeof facts.health === "string" ? facts.health : "";
  const rows = [
    { label: "New Terminal", action: "new-pty" },
    { label: "New SSH Connection\u2026", action: "new-ssh" },
    { label: "New Serial Connection\u2026", action: "new-serial" },
    { label: "New Browser Session\u2026", action: "new-browser" },
    { type: "separator" },
    { label: "Open local page", action: "local" },
    { label: "Open console", action: "console" },
    { label: "Browser", action: "browser" },
    { label: "Harness", action: "harness" },
    // The installed Rust shell, window only: one explicit click, never a boot path. It is a FALLBACK
    // beside the panes, not a fifth surface — the label says "window only" so nobody expects the tray
    // the full shell used to own. Kept while `summrise-shell.exe` ships as the `--panel` fallback.
    { label: "Open fallback shell (window only)", action: "fallback" },
    { type: "separator" },
    { label: version ? "Version " + version : "Version (not reported)", enabled: false },
    { label: "Check for updates\u2026", action: "update" },
    { type: "separator" },
    { label: health, enabled: false },
    { type: "separator" },
    { label: "Copy shell diagnostics", action: "diagnostics" },
    { label: "About Summrise", action: "about" },
    { label: "Open shell log folder", action: "logs" },
    { type: "separator" },
    { label: "Quit Summrise", action: "quit" },
  ];
  // An empty health line is a divider next to a divider; drop it and collapse the seam so the menu
  // never shows two separators in a row (or one at an end).
  const kept = rows.filter((row) => row.type === "separator" || row.label);
  const out = [];
  for (const row of kept) {
    if (row.type === "separator" && (out.length === 0 || out[out.length - 1].type === "separator")) continue;
    out.push(row);
  }
  while (out.length > 0 && out[out.length - 1].type === "separator") out.pop();
  return out;
}
module.exports = { trayMenuRows };
