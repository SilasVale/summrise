// The typed twin of `tray-menu.js` (hand-written CJS): the minimal tray's rows (Open Summrise ·
// New ▸ session rows · Stop AI Work · Resume AI Work · Check for updates… · Quit Summrise) and the
// version · Local/Group · state tooltip, so `main.ts` maps a tested table without Electron.
export const TRAY_GROUP_LOCAL: string;
export const TRAY_STATE_REMOVED: string;

export interface TrayRow {
  label?: string;
  action?: string;
  type?: string;
  enabled?: boolean;
  submenu?: TrayRow[];
}

export function trayMenuRows(): TrayRow[];
export function trayTooltip(facts?: { version?: string; group?: string; state?: string }): string;

/** The tooltip's group slot from `GET /api/group/status`: `Group: <name>` when joined and fresh,
 *  `(out of sync)` / `(recovery needed)` suffixes for those states, `Local` when not a member. */
export function trayGroupFromStatus(status: unknown): string;

/** True when one `GET /api/group/status` answer reports a removed machine (tooltip state `removed`). */
export function trayRemovedFromStatus(status: unknown): boolean;
