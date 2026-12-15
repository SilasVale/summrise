import type { ToolCatalogueState } from "./useToolCatalogue";
import { toolsReadStateDecision } from "./logic";

/**
 * The catalogue read has three states, and every surface that draws a count or a list branches on
 * this instead of on `tools.length`.
 *
 * A list in hand is `ready` even while a read is in flight: the names on screen are a fact the
 * page holds (the served registry or the embedded fallback). An empty list is `reading` until the
 * registry answers and `failed` when it did not — the fallback names then arrive as a list in
 * hand, so a failure is never drawn as an empty catalogue.
 *
 * The decision is Rust's (`tools_read_state_json` in device/console-logic, via `./logic`); this
 * seam hands it the static catalogue's count and flags it already holds.
 */
export type ToolsReadState = "reading" | "failed" | "ready";

export function toolsReadState(
  read: Pick<ToolCatalogueState, "tools" | "loading" | "error">
): ToolsReadState {
  return toolsReadStateDecision(read.tools.length, read.loading, read.error === null) as ToolsReadState;
}
