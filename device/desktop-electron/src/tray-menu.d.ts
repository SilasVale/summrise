// The typed twin of `tray-menu.js` (hand-written CJS): the minimal tray's rows (Open Summrise ·
// New ▸ session rows · Check for updates… · Quit Summrise) and the version · Local/Group · state
// tooltip, so `main.ts` maps a tested table without Electron.
export const TRAY_GROUP_LOCAL: string;

export interface TrayRow {
  label?: string;
  action?: string;
  type?: string;
  enabled?: boolean;
  submenu?: TrayRow[];
}

export function trayMenuRows(): TrayRow[];
export function trayTooltip(facts?: { version?: string; group?: string; state?: string }): string;

/** The tooltip's group slot from `GET /api/group/status`: `Group: <name>` when joined, `Local` otherwise. */
export function trayGroupFromStatus(status: unknown): string;
