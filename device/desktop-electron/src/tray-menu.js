"use strict";
// THE TRAY'S ROWS AND TOOLTIP AS DATA, so their wording, order and action set can be tested without
// launching Electron. `main.ts` maps each `action` to the one thing that row does.
//
// MINIMAL TRAY + BREAK-GLASS (local-first architecture, 2026-12-17 §7; hardening A1, 2026-12-27):
// the top-level rows are exactly
//   Open Summrise · New ▸ (New Terminal, New SSH Connection…, New Serial Connection…, New Browser
//   Session…) · Stop AI Work · Resume AI Work · Check for updates… · Quit Summrise
// The two break-glass rows call the local operator routes (stop all AI work / resume it) and are
// the only AI controls outside the read-only workbench; they carry no system-wide hotkey.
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
// Group: name> · <state>`. The group slot comes from this machine's local group state
// (`GET /api/group/status`, hostless contract):
//   - `Local`: not in a group (never joined, left, removed) or the answer is missing/malformed;
//   - `Group: <name>`: joined and in sync;
//   - `Group: <name> (out of sync)`: joined, stale/syncing/waiting for peers or pending changes;
//   - `Group: <name> (recovery needed)`: an admin conflict or a recovery-needed group.
// The group name is this machine's local group state, never a guess from a config or another
// machine; host-shaped fields are never read. `<state>` is the live observation computed by the
// policy crate (`refreshTrayHealth`), or `removed` when this machine was removed from its group.
const TRAY_GROUP_LOCAL = "Local";
const TRAY_STATE_REMOVED = "removed";

/** The group name from the local status payload, trimmed; `""` when absent. */
function trayGroupName(status) {
  const group = status.group && typeof status.group === "object" ? status.group : null;
  return group && typeof group.name === "string" ? group.name.trim() : "";
}

/** True when a status payload reports a removed machine: it is local-only, not a group member. */
function trayRemovedFromStatus(status) {
  return !!status && typeof status === "object" && status.removed === true;
}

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
    { label: "Stop AI Work", action: "stop-ai" },
    { label: "Resume AI Work", action: "resume-ai" },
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

/** The tooltip's group slot from one `GET /api/group/status` answer (hostless mapping, slice 4
 *  §1.4). `Local` when this machine is not a member (never joined, left, removed) or the answer is
 *  missing/malformed; `Group: <name>` when joined and fresh; `(out of sync)` for a stale, syncing
 *  or waiting-for-peers group (or pending local changes); `(recovery needed)` for an admin conflict
 *  or recovery-needed group. Reads only local membership facts: `joined`, `removed`, `left`,
 *  `group.name`, `sync` and `recovery`; host-shaped fields are never read. */
function trayGroupFromStatus(status) {
  if (!status || typeof status !== "object") return TRAY_GROUP_LOCAL;
  if (status.removed === true || status.left === true || status.joined !== true) return TRAY_GROUP_LOCAL;
  const name = trayGroupName(status);
  if (!name) return TRAY_GROUP_LOCAL;
  const sync = status.sync && typeof status.sync === "object" ? status.sync : null;
  const recovery = status.recovery && typeof status.recovery === "object" ? status.recovery : null;
  const conflict = !!sync && typeof sync.admin_conflict === "object" && sync.admin_conflict !== null;
  if (conflict || (!!recovery && recovery.needed === true)) return `Group: ${name} (recovery needed)`;
  const state = sync && typeof sync.state === "string" ? sync.state : "";
  const pendingOps = sync && typeof sync.pending_ops === "number" ? sync.pending_ops : 0;
  const totalPeers = sync && typeof sync.total_peers === "number" ? sync.total_peers : 0;
  const reachablePeers = sync && typeof sync.reachable_peers === "number" ? sync.reachable_peers : null;
  const waitingForPeers = totalPeers > 0 && reachablePeers === 0;
  if (state === "stale" || state === "syncing" || state === "waiting_for_peers" || pendingOps > 0 || waitingForPeers) {
    return `Group: ${name} (out of sync)`;
  }
  return `Group: ${name}`;
}

module.exports = {
  TRAY_GROUP_LOCAL,
  TRAY_STATE_REMOVED,
  trayGroupFromStatus,
  trayMenuRows,
  trayRemovedFromStatus,
  trayTooltip,
};
