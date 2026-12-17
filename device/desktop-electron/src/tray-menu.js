"use strict";
// THE TRAY'S ROWS AND TOOLTIP AS DATA, so their wording, order and action set can be tested without
// launching Electron. `main.ts` maps each `action` to the one thing that row does.
//
// MINIMAL TRAY (local-first architecture, 2026-12-17 §7): the top-level rows are exactly
//   Open Summrise · New ▸ (New Terminal, New SSH Connection…, New Serial Connection…, New Browser
//   Session…) · Check for updates… · Quit Summrise
// The tray icon's click and the Open Summrise row focus the local-page window; the four Session rows
// are the desktop's shortcut table (the same ids/labels `src/app-menu.ts` installs) and each delivers
// one session deep link to the main window.
//
// THE OLD ROWS ARE GONE, NOT HIDDEN: "Open local page (this machine)" and "Open hub" named a
// two-origin entry that no longer exists; the host window's "Browser"/"Harness" rows left the tray
// (the hidden host window still opens from `--browser`/`--harness`); the version row, the health
// line, "Copy shell diagnostics", "About Summrise" and "Open desktop data folder" live in the
// application menu's Help section (About/version/diagnostics/data folder), not in the tray. There
// is no generic "Open" row and no "Open console" row.
//
// THE TOOLTIP CARRIES THE FACTS THE TRAY NO LONGER SHOWS AS ROWS: `Summrise <version> · <Local or
// Group state> · <state>`. For now the group state is `Local` (the shell has no group state yet);
// `<state>` is the live observation computed by the policy crate (`refreshTrayHealth`).
const TRAY_GROUP_LOCAL = "Local";

function trayMenuRows() {
  return [
    { label: "Open Summrise", action: "open" },
    { type: "separator" },
    {
      label: "New",
      submenu: [
        { label: "New Terminal", action: "new-pty" },
        { label: "New SSH Connection\u2026", action: "new-ssh" },
        { label: "New Serial Connection\u2026", action: "new-serial" },
        { label: "New Browser Session\u2026", action: "new-browser" },
      ],
    },
    { type: "separator" },
    { label: "Check for updates\u2026", action: "update" },
    { type: "separator" },
    { label: "Quit Summrise", action: "quit" },
  ];
}

/** The tray's tooltip: `Summrise <version> · <Local or Group> · <state>`. Empty/missing facts keep
 *  the separators and name the gap rather than hiding a field. */
function trayTooltip(facts) {
  const version = facts && typeof facts.version === "string" && facts.version ? facts.version : "unknown";
  const group = facts && typeof facts.group === "string" && facts.group ? facts.group : TRAY_GROUP_LOCAL;
  const state = facts && typeof facts.state === "string" && facts.state ? facts.state : "unknown";
  return `Summrise ${version} \u00b7 ${group} \u00b7 ${state}`;
}

module.exports = { TRAY_GROUP_LOCAL, trayMenuRows, trayTooltip };
