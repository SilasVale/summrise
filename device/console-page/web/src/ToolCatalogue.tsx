import { useMemo, useState } from "react";
import { filterTools, groupByCapability } from "./capabilities";
import { ToolSheet } from "./ToolSheet";
import { toolsReadState } from "./toolsRead";
import { EmptyState } from "./ui/EmptyState";
import { Notice } from "./ui/Notice";
import type { ToolCatalogueState } from "./useToolCatalogue";
import { Skeleton } from "./ui/Skeleton";
import { localDoorActive } from "./localDoor";

/**
 * Every tool in the console's built-in registry, grouped by capability, read once from `/tools`
 * and kept usable by the embedded fallback when that read fails (D1/O21). The list is no longer a
 * per-machine `tools/list` read: plugin tools live in the selected machine's `plugins.list`
 * section, and a client reads a machine's own `tools/list` over MCP.
 *
 * This is the catalogue half of the Tools tab; the tab's `<h2>` and the plugin section live in
 * `ToolsTab.tsx`. The offline notice is the Device shell's, above both sections, so this one does
 * not repeat it, and a machine being offline no longer empties or labels the catalogue.
 *
 * THE HEADER NEVER CLAIMS A READ IS IN PROGRESS UNLESS ONE IS. `Reading the console's tool
 * registry…` is the reading state alone; a finished read that brought no registry keeps the
 * fallback names and says what failed, never a silent empty list.
 */
export function ToolCatalogue({
  catalogue,
  tool,
  onTool,
  onBrowser
}: {
  catalogue: ToolCatalogueState;
  /// The open tool's name, from the fragment; null closes the sheet.
  tool: string | null;
  onTool: (name: string | null) => void;
  onBrowser: () => void;
}) {
  const [query, setQuery] = useState("");
  const tools = catalogue.tools;
  const groups = useMemo(() => groupByCapability(filterTools(tools, query)), [tools, query]);
  const capabilities = useMemo(() => groupByCapability(tools).length, [tools]);
  const openTool = tool ? tools.find((entry) => entry.name === tool) ?? null : null;
  // One reading/failed/ready state for the header and the body, so an unfinished read cannot be
  // drawn as a finished empty catalogue.
  const read = toolsReadState(catalogue);
  const missingTool = tool !== null && read !== "reading" && tools.length > 0 && !openTool;
  // The failure notice above the fallback list is the failure's one statement; the count line
  // states the list in hand.
  const subtitle =
    tools.length > 0
      ? `${tools.length} tools · ${capabilities} capabilit${capabilities === 1 ? "y" : "ies"}`
      : read === "reading"
        ? "Reading the console's tool registry…"
        : null;

  return (
    <>
      <div className="tools-section-head tools-catalogue-head">
        {subtitle !== null && <p className="page-sub">{subtitle}</p>}
        <label className="search-field">
          <span className="sr-only">Search tools</span>
          <input
            type="search"
            aria-label="Search tools"
            placeholder="Search tools"
            value={query}
            onChange={(event) => setQuery(event.target.value)}
          />
        </label>
      </div>

      {read === "reading" ? (
        <Skeleton label="Reading the tool registry">
          {[0, 1, 2].map((row) => (
            <Skeleton.Row key={row} />
          ))}
        </Skeleton>
      ) : (
        <>
          {catalogue.error !== null && (
            // The raw answer is evidence, not the page's sentence: it stays the notice's title,
            // where the one Retry sits beside a consequence the operator can read.
            <Notice
              title={catalogue.error}
              action={<button type="button" onClick={() => catalogue.retry()}>Retry</button>}
            >
              {localDoorActive()
                ? "This machine could not list its tools over the local MCP door; this is the built-in fallback list."
                : "The console could not read its tool registry; this is the built-in fallback list."}
            </Notice>
          )}
          {missingTool && (
            <Notice action={<button type="button" onClick={() => onTool(null)}>Dismiss</button>}>
              That tool is not on this machine.
            </Notice>
          )}
          {groups.length === 0 ? (
            <EmptyState action={<button type="button" onClick={() => setQuery("")}>Clear the search</button>}>
              <p>No tool matches “{query}”.</p>
            </EmptyState>
          ) : (
            <div className="cap-groups">
              {groups.map((group) => (
                <section className="card cap-group" key={group.name} aria-labelledby={`cap-${group.name}`}>
                  <div className="cap-group-head">
                    <h3 id={`cap-${group.name}`}>{group.name}</h3>
                    <span className="chip">
                      {group.plugin ? `Plugin · ${group.plugin}` : "Built-in"}
                    </span>
                    <span className="cap-summary">
                      {group.tools.length} tool{group.tools.length === 1 ? "" : "s"}
                      {group.destructive > 0
                        ? ` · ${group.destructive} can change this machine`
                        : ""}
                    </span>
                    {group.name === "browser" && (
                      <button type="button" className="mini cap-open-browser" onClick={onBrowser}>
                        Open browser
                      </button>
                    )}
                  </div>
                  <p className="cap-job">{group.description}</p>
                  <div className="tool-list">
                    {group.tools.map((entry) => (
                      <button
                        type="button"
                        className="tool-row"
                        key={entry.name}
                        onClick={() => onTool(entry.name)}
                      >
                        <span className="tool-name mono">{entry.name}</span>
                        {entry.description && (
                          <span className="tool-description">{entry.description}</span>
                        )}
                        <span className="tool-chevron" aria-hidden="true">
                          ›
                        </span>
                      </button>
                    ))}
                  </div>
                </section>
              ))}
            </div>
          )}
        </>
      )}

      {openTool && (
        <ToolSheet key={openTool.name} tool={openTool} onClose={() => onTool(null)} />
      )}
    </>
  );
}
