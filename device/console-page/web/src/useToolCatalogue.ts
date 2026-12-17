import { useCallback, useEffect, useState } from "react";
import { api, HttpError, type ToolInfo } from "./api";
import { readLocalToolList } from "./localApi";
import { localDoorActive } from "./localDoor";

// The page's one tool catalogue: the console's static registry at `GET /tools` (D1/O21). No
// per-machine read exists any more — the embedded copy below is the fallback that keeps the forms
// and the Tools tab usable when the registry cannot be read. The order is
// `device/core/src/registry/tools.rs`'s capability order, so a diff against the registry is readable.
export const TOOL_NAMES = [
  "files.read", "files.write", "files.mkdir", "files.list",
  "memory.append", "memory.update", "memory.delete", "memory.search", "memory.list", "memory.export",
  "terminal.create", "terminal.write", "terminal.read", "terminal.resize", "terminal.close", "terminal.list", "terminal.screen",
  "browser.list", "browser.open", "browser.navigate", "browser.eval", "browser.screenshot", "browser.close", "browser.shutdown",
  "monitor.add", "monitor.remove", "monitor.list", "monitor.probe", "monitor.status",
  "runs.exec", "runs.list", "runs.get",
  "system.process_list", "system.process_kill", "system.net_test",
  "host.facts",
  "screen.capture",
  "state.get", "journal.get", "journal.read"
];

/**
 * One tool the page offers. `destructive` is `null` while the page has only the fallback names:
 * the flag was not read, and a surface that printed `false` for it would claim no tool can change
 * a machine without having asked the registry. `description` is absent from the fallback for the
 * same reason. `source` is always the built-in registry: plugin tools live in the selected
 * machine's `plugins.list` section, not in this catalogue.
 */
export type CatalogueTool = {
  name: string;
  description?: string;
  destructive: boolean | null;
  capability: string;
  source: "builtin";
};

/** Where the returned list came from: the served registry, or the embedded fallback. */
export type CatalogueSource = "registry" | "fallback";

export type ToolCatalogueState = {
  tools: CatalogueTool[];
  source: CatalogueSource;
  loading: boolean;
  error: string | null;
  retry: () => void;
};

const capabilityOf = (name: string): string => name.split(".")[0] || "other";

/** The embedded fallback: names a page can offer before the registry answers, with unread flags. */
export const FALLBACK_CATALOGUE: CatalogueTool[] = TOOL_NAMES.map((name) => ({
  name,
  destructive: null,
  capability: capabilityOf(name),
  source: "builtin"
}));

// The served registry is shared by every consumer; a failed or empty answer is not cached, so a
// retry (or a later mount) reads again. One in-flight read at a time: the surfaces mount at
// different moments and a per-hook read would ask `/tools` once per surface.
let cached: CatalogueTool[] | null = null;
let inFlight: Promise<CatalogueTool[]> | null = null;
let generation = 0;

/** Test seam: the cache is shared state and a test must be able to start from a clean console. */
export function resetToolCatalogueCache() {
  cached = null;
  inFlight = null;
  generation += 1;
}

function mapServed(served: ToolInfo[]): CatalogueTool[] {
  const mapped: CatalogueTool[] = [];
  for (const entry of Array.isArray(served) ? served : []) {
    if (typeof entry?.name !== "string" || entry.name === "") continue;
    const tool: CatalogueTool = {
      name: entry.name,
      // A served entry without a boolean flag is not a `false`: it is a flag this page cannot read,
      // and surfaces say so instead of counting it as read-only.
      destructive: typeof entry.destructive === "boolean" ? entry.destructive : null,
      capability: capabilityOf(entry.name),
      source: "builtin"
    };
    if (typeof entry.description === "string") tool.description = entry.description;
    mapped.push(tool);
  }
  return mapped;
}

function failureSentence(cause: unknown): string {
  if (cause instanceof HttpError) {
    if (cause.message && cause.message !== cause.code) return cause.message;
    if (cause.code) return cause.code;
  }
  if (cause instanceof Error && cause.message) return cause.message;
  return "the console registry could not be read";
}

function readRegistry(): Promise<CatalogueTool[]> {
  if (inFlight) return inFlight;
  const mine = generation;
  // The local-first page has no `/tools` registry route: the machine's own MCP `tools/list` is the
  // catalogue, and it carries the destructive hint in `annotations` (the fallback list cannot).
  const source: Promise<CatalogueTool[]> = localDoorActive()
    ? readLocalToolList().then((served) =>
        served.map((entry) => {
          const tool: CatalogueTool = {
            name: entry.name,
            destructive: entry.destructive,
            capability: capabilityOf(entry.name),
            source: "builtin"
          };
          if (typeof entry.description === "string") tool.description = entry.description;
          return tool;
        })
      )
    : api.tools().then(mapServed);
  const pending = source
    .then((tools) => {
      if (mine === generation && tools.length > 0) cached = tools;
      return tools;
    })
    .finally(() => {
      if (mine === generation) inFlight = null;
    });
  inFlight = pending;
  return pending;
}

/**
 * Read the console's static tool registry once, cached for the session, with the embedded
 * fallback when the registry cannot answer. A non-empty answer replaces the fallback; an empty
 * answer or transport failure keeps the fallback and sets `error`; `retry` reads again.
 */
export function useToolCatalogue(): ToolCatalogueState {
  // The first paint reads the cache when another surface already loaded the registry, so a second
  // mount does not flash the fallback.
  const initial = cached;
  const [tools, setTools] = useState<CatalogueTool[]>(() => initial ?? []);
  const [source, setSource] = useState<CatalogueSource>(initial ? "registry" : "fallback");
  const [loading, setLoading] = useState(initial === null);
  const [error, setError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    // A cached registry answer needs no read on mount; an explicit retry always reads.
    const hit = cached;
    if (attempt === 0 && hit) {
      setTools(hit);
      setSource("registry");
      setLoading(false);
      setError(null);
      return;
    }
    let current = true;
    setLoading(true);
    setError(null);
    readRegistry()
      .then((served) => {
        if (!current) return;
        if (served.length > 0) {
          setTools(served);
          setSource("registry");
          setError(null);
        } else {
          // An empty answer is a failure for a catalogue: the page keeps the embedded names rather
          // than drawing a machine with no tools.
          setTools(FALLBACK_CATALOGUE);
          setSource("fallback");
          setError("the console registry answered no tools");
        }
        setLoading(false);
      })
      .catch((cause) => {
        if (!current) return;
        setTools(FALLBACK_CATALOGUE);
        setSource("fallback");
        setError(failureSentence(cause));
        setLoading(false);
      });
    return () => {
      current = false;
    };
  }, [attempt]);

  const retry = useCallback(() => {
    // The press is visible as a read immediately: the fallback list gives way to the reading state
    // rather than lingering under the stale error for another paint.
    setTools([]);
    setSource("fallback");
    setLoading(true);
    setError(null);
    setAttempt((value) => value + 1);
  }, []);

  return { tools, source, loading, error, retry };
}
