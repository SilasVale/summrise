import type { AuditLine } from "./api";
import type { AuditRange } from "./auditTime";
import { auditFailedDecision, inDayWindowDecision } from "./logic";

/**
 * What the audit table is narrowing by. `device` is an exact id and `""` means every device; `token`
 * is a token's record id and `""` means every token, including the calls a grant authenticated; `tool`
 * is empty for every tool; `status` is one of the two outcomes the operator can name.
 */
export type AuditFilter = {
  device: string;
  token: string;
  tool: string;
  status: "all" | "ok" | "failed";
};

/**
 * Whether the exchange failed, in the operator's sense.
 *
 * The HTTP status is not enough. A device's JSON-RPC error is returned to the caller as HTTP 200 (an
 * MCP client treats a non-2xx as a transport failure and would lose the error's code), and the console
 * records that 200 with `detail: "jsonrpc error -32002"` — so a refused tool call was a green 200 in
 * the table. The live stream says so directly with `ok: false`, and that is the same failure. The
 * derived outcome is the one the status filter and the row's warning read.
 *
 * The decision is Rust (`activity_audit_failed` in device/console-logic); this keeps the name the
 * table and the filter import.
 */
export function auditFailed(line: AuditLine): boolean {
  return auditFailedDecision(line);
}

/**
 * Whether the line's moment is inside the half-open window `[from, to)`.
 *
 * The window's bounds are the page's one day (`todayWindow` in `auditTime.ts`), and the comparison
 * is Rust's (`activity_in_day_window`), the same one `/audit/day`'s count applies - so a filter and
 * the number it was opened from cannot disagree about a line at the edge.
 */
export function inDay(line: Pick<AuditLine, "ts_ms">, window: AuditRange): boolean {
  return inDayWindowDecision(line.ts_ms, window.from, window.to);
}

/**
 * The lines the filter keeps, in the order they arrived.
 *
 * The tool field matches the tool name or the detail. The detail is searched for every line, not only
 * the tool-less ones: a device error carries its JSON-RPC code there, and that is how an operator finds
 * "the calls the device refused". The token field is an exact record id: a line a grant authenticated
 * has none, so it belongs to no token's filter and only "All tokens" shows it.
 */
export function filterAudit(
  lines: AuditLine[],
  filter: AuditFilter,
  day: AuditRange | null = null
): AuditLine[] {
  const tool = filter.tool.trim().toLowerCase();
  if (filter.device === "" && filter.token === "" && tool === "" && filter.status === "all") {
    return lines;
  }
  return lines.filter((line) => {
    if (filter.device !== "" && line.device_id !== filter.device) return false;
    if (filter.token !== "" && line.token_id !== filter.token) return false;
    if (tool !== "") {
      const inTool = (line.tool ?? "").toLowerCase().includes(tool);
      const inDetail = (line.detail ?? "").toLowerCase().includes(tool);
      if (!inTool && !inDetail) return false;
    }
    // The Status filter is the day's outcome filter: it names what happened on the day the
    // header counts. A chosen range is the explicit date scope, so `day` is null then and the
    // range's own answer bounds the rows.
    const dayKeeps = day === null || inDay(line, day);
    if (filter.status === "ok" && (!dayKeeps || auditFailed(line))) return false;
    if (filter.status === "failed" && (!dayKeeps || !auditFailed(line))) return false;
    return true;
  });
}
