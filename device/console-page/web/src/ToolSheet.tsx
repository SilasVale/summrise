import type { CatalogueTool } from "./useToolCatalogue";
import { Sheet } from "./Sheet";

/**
 * One tool's catalogue entry: what it is, its source and whether it can change the machine.
 *
 * The console's static registry carries no `inputSchema` (D1/O21): the schema of a tool is the
 * machine's own `tools/list` fact, so the sheet says where a client reads it instead of drawing a
 * made-up empty argument list.
 *
 * The sheet does not invoke anything. A tool is run by the page whose job it is, with the arguments
 * that page understands; the console never sends a tool's name and arbitrary JSON from here, so the
 * catalogue cannot become a REPL with the operator's authority.
 */
export function ToolSheet({ tool, onClose }: { tool: CatalogueTool; onClose: () => void }) {
  const destructive = tool.destructive;
  const source = "Built-in";

  return (
    <Sheet title={tool.name} onClose={onClose}>
      <div className="tool-detail">
        <header className="tool-detail-head">
          <p className="tool-meta">
            <span className="mono">{tool.capability}</span> · {source}
          </p>
          {destructive !== null && (
            <span className={"chip" + (destructive ? " chip-warn" : "")}>{destructive ? "Destructive" : "Read-only"}</span>
          )}
        </header>
        {tool.description && <p>{tool.description}</p>}
        <p className="hint">This is a catalogue entry. Use the matching workspace to run the tool.</p>
        <section className="schema" aria-label="Input schema">
          <h3>Input</h3>
          <p className="hint">
            The console registry does not carry this tool's input schema; a client reads it from the
            machine's <code className="mono">tools/list</code>.
          </p>
        </section>
      </div>
    </Sheet>
  );
}
