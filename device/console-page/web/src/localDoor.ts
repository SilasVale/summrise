/**
 * Where a tool call in the local-first page is sent.
 *
 * The local-first page (design 2026-12-17 §4) talks to this machine through `POST /api/local/mcp`
 * (raw JSON-RPC, loopback page gate, no credential) and to another group machine through the
 * local group proxy (`POST /api/group/mcp`, device-authenticated over the mesh). Both are chosen
 * by the selected machine, not by a component: every reused tab calls `callTool(grant, ...)` with
 * the same `Grant` shape it always did, and this module is the one switch that decides the door.
 *
 * The hub entry (the legacy page kept for the existing suite and the hub origin) never enters the
 * local door: with no local machine recorded, `transportFor` answers `"hub"` and `terminal.ts`
 * keeps its `/mcp` + principal path byte for byte.
 *
 * Both MCP doors are bounded by `long` in `net/timeouts.ts` (650 s), at or above the O10 caller
 * floors (35 s non-tool, 65 s tools/call, 640 s runs.*): the page is the outermost caller and
 * must not abort before the device/gateway's own 30/60/630 s budgets and the target's answer.
 * The 7 s/10 s group read/action bounds in `localApi.ts` govern the group status surface and
 * never a tool call.
 */
export type ToolTransport = "hub" | "local" | "group";

/** This machine's id while the local-first page is mounted; null on the hub page. */
let localMachineId: string | null = null;

/** Enter the local-first transport for this machine. Called by the local shell before its tabs draw. */
export function enterLocalDoor(machineId: string): void {
  localMachineId = machineId === "" ? null : machineId;
}

/** Leave the local-first transport (the local shell unmounted). */
export function leaveLocalDoor(): void {
  localMachineId = null;
}

/** The local machine id while the local-first page is mounted, otherwise null. */
export function localMachine(): string | null {
  return localMachineId;
}

/** True when the local-first page is mounted (any machine selected). */
export function localDoorActive(): boolean {
  return localMachineId !== null;
}

/** True when `deviceId` is this machine on the local-first page. */
export function isLocalMachine(deviceId: string | null | undefined): boolean {
  return localMachineId !== null && deviceId != null && deviceId === localMachineId;
}

/** The door one device tool call takes: this machine locally, a group machine via the proxy, else the hub `/mcp`. */
export function transportFor(deviceId: string): ToolTransport {
  if (localMachineId === null) return "hub";
  return deviceId === localMachineId ? "local" : "group";
}

/** Test seam: forget the local door so a hub case starts from `"hub"` again. */
export function resetLocalDoorForTest(): void {
  localMachineId = null;
}

export const LOCAL_MCP_PATH = "/api/local/mcp";
export const GROUP_MCP_PATH = "/api/group/mcp";
