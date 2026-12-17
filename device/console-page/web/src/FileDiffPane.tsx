/**
 * The Files diff pane (panel-retirement G5): in device-local context only, the bounded
 * before/after diff of the open file against the copy its work session captured before
 * its first write, from the retained loopback endpoint the old panel consumed
 * (`GET /api/panel/files/diff?path=&session=`).
 *
 * The pane exists only where the device itself served this page: without the
 * bootstrapped panel token it renders nothing, so a console-served copy of the same
 * bundle keeps today's Files page unchanged. The token is a hint, not a credential -
 * every request still carries it in the panel header and the endpoint re-authorizes
 * (loopback + token) per request. Refusals never echo the device's detail sentence;
 * each typed code maps to its own sentence, as the panel's did. Diff text is painted
 * as text, never markup: a line carrying tags stays literal.
 */
import { useEffect, useId, useRef, useState } from "react";
import {
  deviceLocalPanelToken,
  fetchBootstrapPanelToken,
  isDeviceLocalPath,
  isLocalScope
} from "./deviceLocal";
import { fetchWithTimeout } from "./net/timeouts";

type FetchFn = (input: string, init?: RequestInit) => Promise<Response>;

/// The default door for the loopback reads: the global fetch, bounded as an ordinary read.
/// Module level, so a render does not hand effects a new function identity.
const loopbackRead: FetchFn = (input, init) => fetchWithTimeout(input, init, "read");

type DiffKind = "context" | "added" | "removed";
type DiffLine = { kind: DiffKind; text: string };
type FileDiff = { lines: DiffLine[]; truncated: boolean; newFile: boolean };

/** What the pane shows: a status sentence, and the last good diff when one was painted. */
type PaneState = {
  phase: "idle" | "loading" | "ready" | "refused" | "failed";
  sentence: string;
  diff: FileDiff | null;
};

/**
 * The endpoint's refusal vocabulary in the pane's own words. The device's detail
 * sentence is never shown: it may carry a host path, and the code alone says what the
 * operator can do next. Mirrors the old panel's `FILES_DIFF_REFUSALS`.
 */
const DIFF_REFUSALS: Readonly<Record<string, string>> = {
  unauthorized: "panel authorization was not accepted",
  loopback_only: "this panel is available only on this machine",
  bad_query: "the request was malformed",
  bad_path: "the path must stay inside the workspace",
  outside_workspace: "the path resolves outside the workspace",
  not_found: "the workspace has no such file",
  no_baseline: "no baseline exists for this session in this boot",
  not_text: "the file is not UTF-8 text",
  files_unavailable: "the workspace could not be read"
};

const DIFF_KINDS: readonly DiffKind[] = ["context", "added", "removed"];

/**
 * A workspace-relative path with no empty, `.` or `..` component - the same rule the
 * panel applied before asking, so a path the endpoint would refuse is never sent.
 */
function normalizedFilesPath(value: string): string | null {
  if (value.includes("\0")) return null;
  if (value === "") return "";
  const parts = value.split("/");
  if (parts.some((part) => part === "" || part === "." || part === "..")) return null;
  return parts.join("/");
}

/**
 * Only the bounded wire shape enters the pane: schema 1, the requested path and
 * session echoed back, honest booleans, and lines of the three kinds with string
 * text. Anything else is an invalid answer, not a diff.
 */
function validFileDiff(
  answer: unknown,
  requestedPath: string,
  requestedSession: string
): FileDiff | null {
  if (typeof answer !== "object" || answer === null) return null;
  const view = answer as Record<string, unknown>;
  if (view.schema_version !== 1) return null;
  if (typeof view.path !== "string" || normalizedFilesPath(view.path) !== normalizedFilesPath(requestedPath)) {
    return null;
  }
  if (view.session !== requestedSession) return null;
  if (view.baseline !== "available" && view.baseline !== "none") return null;
  if (typeof view.new_file !== "boolean" || typeof view.truncated !== "boolean") return null;
  if (!Array.isArray(view.lines)) return null;
  const lines: DiffLine[] = [];
  for (const line of view.lines) {
    if (typeof line !== "object" || line === null) return null;
    const candidate = line as Record<string, unknown>;
    if (typeof candidate.kind !== "string" || !(DIFF_KINDS as readonly string[]).includes(candidate.kind)) {
      return null;
    }
    if (typeof candidate.text !== "string") return null;
    lines.push({ kind: candidate.kind as DiffKind, text: candidate.text });
  }
  return { lines, truncated: view.truncated, newFile: view.new_file };
}

/** The painted text: one signed line per diff line, joined as plain text. */
function paintDiff(diff: FileDiff): string {
  return diff.lines
    .map((line) => `${line.kind === "added" ? "+ " : line.kind === "removed" ? "- " : "  "}${line.text}`)
    .join("\n");
}

/** The ready sentence: a truncated window is explicitly partial, never the whole change. */
function readySentence(diff: FileDiff): string {
  if (diff.newFile) {
    return `New file in this session — every line was added.${diff.truncated ? " First 200 diff lines only." : ""}`;
  }
  return diff.truncated
    ? "Workspace diff ready — first 200 diff lines only."
    : "Workspace diff ready.";
}

/**
 * What this session changed in the open file. Rendered by the Files page under a text
 * file in the workspace root; keyed by path there, so a new file starts closed again.
 */
export function FileDiffPane({
  path,
  fetchFn
}: {
  path: string;
  /** Test seam for the loopback calls; production uses the global fetch. */
  fetchFn?: FetchFn;
}) {
  const [token, setToken] = useState<string | null>(() => deviceLocalPanelToken());
  // Local-first entry: no panel token exists; the loopback page gate is the proof.
  const localFirst = isLocalScope();
  const [session, setSession] = useState("machine");
  const [pane, setPane] = useState<PaneState>({ phase: "idle", sentence: "", diff: null });
  const generation = useRef(0);
  const sessionInputId = useId();

  // The boot fetch in main.tsx usually lands first; asking again here shares that one
  // mint+redeem through the cache, and outside the device-local mount it never asks.
  useEffect(() => {
    if (token || localFirst) return;
    const pathname = window.location.pathname;
    if (!isDeviceLocalPath(pathname)) return;
    let live = true;
    void fetchBootstrapPanelToken(pathname, fetchFn).then((bootstrapped) => {
      if (live && bootstrapped) setToken(bootstrapped);
    });
    return () => {
      live = false;
    };
  }, [token, fetchFn, localFirst]);

  if (!token && !localFirst) return null;

  const doFetch = fetchFn ?? loopbackRead;

  const showDiff = async () => {
    const sid = session.trim() || "machine";
    const normalized = normalizedFilesPath(path);
    const gen = ++generation.current;
    if (normalized === null || normalized === "") {
      setPane((current) => ({
        phase: "failed",
        sentence: "Diff could not be loaded: the path is not a workspace file.",
        diff: current.diff
      }));
      return;
    }
    setPane((current) => ({ phase: "loading", sentence: "Loading workspace diff…", diff: current.diff }));
    try {
      const response = await doFetch(
        `/api/panel/files/diff?path=${encodeURIComponent(normalized)}&session=${encodeURIComponent(sid)}`,
        {
          headers: { ...(token ? { "x-summrise-panel": token } : {}), accept: "application/json" },
          cache: "no-store"
        }
      );
      if (generation.current !== gen) return;
      if (!response.ok) {
        let code: string | null = null;
        try {
          const body = (await response.json()) as { error?: unknown };
          if (typeof body?.error === "string") code = body.error;
        } catch {
          code = null;
        }
        if (generation.current !== gen) return;
        const reason = code ? DIFF_REFUSALS[code] : undefined;
        // A typed refusal (notably no_baseline and not_text) keeps the last good diff
        // painted under its sentence; an untyped failure says so without pretending.
        setPane((current) =>
          reason
            ? { phase: "refused", sentence: `Diff refused: ${reason}.`, diff: current.diff }
            : {
                phase: "failed",
                sentence: "Diff could not be loaded. Check the machine connection, then retry.",
                diff: current.diff
              }
        );
        return;
      }
      const diff = validFileDiff(await response.json(), normalized, sid);
      if (generation.current !== gen) return;
      if (!diff) {
        setPane((current) => ({
          phase: "failed",
          sentence: "Diff could not be loaded: the device returned an invalid answer.",
          diff: current.diff
        }));
        return;
      }
      setPane({ phase: "ready", sentence: readySentence(diff), diff });
    } catch {
      if (generation.current !== gen) return;
      setPane((current) => ({
        phase: "failed",
        sentence: "Diff could not be loaded. Check the machine connection, then retry.",
        diff: current.diff
      }));
    }
  };

  const closeDiff = () => {
    generation.current += 1;
    setPane({ phase: "idle", sentence: "", diff: null });
  };

  return (
    <section className="files-diff" aria-label="File change in session">
      <h4>Change in this session</h4>
      <p className="hint">
        What the work session below changed in this file, compared with the copy it
        captured before its first write on this machine. The diff is bounded: the first
        200 diff lines, read from the first 64 KiB of the current file — a change
        larger than that is shown cut, and said so. A file that is not UTF-8 text is
        refused. Writes made outside any session are attributed to{" "}
        <span className="mono">machine</span>.
      </p>
      <div className="files-actions">
        <label htmlFor={sessionInputId}>
          Work session{" "}
          <input
            id={sessionInputId}
            value={session}
            onChange={(event) => setSession(event.target.value)}
          />
        </label>
        <button
          type="button"
          className="mini primary"
          disabled={pane.phase === "loading"}
          onClick={() => void showDiff()}
        >
          {pane.phase === "loading" ? "Loading…" : "Show change"}
        </button>
        {pane.diff && (
          <button type="button" className="mini" onClick={closeDiff}>
            Close
          </button>
        )}
      </div>
      {pane.sentence && (
        <p className="files-diff-status" role="status" data-state={pane.phase}>
          {pane.sentence}
        </p>
      )}
      {pane.diff && (
        <pre className="files-diff-text" tabIndex={0} aria-label="Workspace diff text">
          {paintDiff(pane.diff)}
        </pre>
      )}
    </section>
  );
}
