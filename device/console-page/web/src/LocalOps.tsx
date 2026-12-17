import { useCallback, useEffect, useState } from "react";
import { deviceLocalPanelToken, fetchBootstrapPanelToken, isDeviceLocalPath, isLocalScope } from "./deviceLocal";
import { fetchWithTimeout } from "./net/timeouts";
import { ErrorLine } from "./ui/ErrorLine";
import { parseOperationsView, type OperationsView } from "./localOpsView";

/**
 * G6 (panel-retirement design §2): the Operations surface on the device-local page only.
 *
 * It consumes the retained local projection endpoint `GET /api/panel/ops` (loopback + this
 * boot's panel token, same gate as the other panel reads) and draws exactly what the device
 * projected — the bounded operation rows, the missing-session answer, the truncation flag —
 * never a row the device did not send. Attribution stays the device's: this component only
 * names the copies it was given.
 *
 * Remote (console-served) context renders nothing. The endpoint is loopback-only and needs
 * the panel token this page's bootstrap mints, neither of which a remote deployment has; the
 * flag-gated remote OpsWorkspace is a different surface and is not merged into this one.
 */

export const PANEL_TOKEN_HEADER = "x-summrise-panel";

export interface LocalOpsProps {
  /** Defaults to the device-local path check; false renders nothing. */
  enabled?: boolean;
  /** Test seam; defaults to the global fetch. */
  fetchFn?: (input: string, init?: RequestInit) => Promise<Response>;
  /** Test seam; defaults to the bootstrapped panel token. */
  getToken?: () => string | null;
}

/// The default door for the panel reads: the global fetch, bounded as an ordinary read. Module
/// level, so a render does not hand effects a new function identity.
const panelRead: (input: string, init?: RequestInit) => Promise<Response> = (input, init) =>
  fetchWithTimeout(input, init, "read");

export function LocalOps({ enabled, fetchFn = panelRead, getToken = deviceLocalPanelToken }: LocalOpsProps) {
  const local =
    enabled ??
    (typeof window !== "undefined" && isDeviceLocalPath(window.location.pathname));
  // The local-first entry's loopback page gate is the proof: `/api/panel/ops` is read with no
  // header there. The legacy console-served page keeps its bootstrapped panel token.
  const localFirst = isLocalScope();
  const [view, setView] = useState<OperationsView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [filterText, setFilterText] = useState("");
  const [session, setSession] = useState("");

  const load = useCallback(
    async (forSession: string) => {
      setLoading(true);
      setError(null);
      try {
        let token = getToken();
        if (!localFirst && (token === null || token === "")) {
          const pathname =
            typeof window !== "undefined" ? window.location.pathname : "";
          await fetchBootstrapPanelToken(pathname, fetchFn);
          token = getToken();
          if (token === null || token === "") {
            setError("The panel token is not available yet; reload the page to create one.");
            setView(null);
            return;
          }
        }
        const query = forSession === "" ? "limit=50" : `session=${encodeURIComponent(forSession)}&limit=50`;
        const response = await fetchFn(`/api/panel/ops?${query}`, {
          headers: { ...(token ? { [PANEL_TOKEN_HEADER]: token } : {}), accept: "application/json" },
        });
        if (!response.ok) {
          setError(`The device refused the operations read (HTTP ${response.status}). No operations are shown.`);
          setView(null);
          return;
        }
        let body: unknown;
        try {
          body = await response.json();
        } catch {
          setError("The device's operations answer was not valid JSON. No operations are shown.");
          setView(null);
          return;
        }
        const read = parseOperationsView(body);
        if (!read.ok) {
          setError(`The device's operations answer was not understood (${read.error}). No operations are shown.`);
          setView(null);
          return;
        }
        setView(read.view);
      } catch {
        setError("The operations read did not reach the device. No operations are shown.");
        setView(null);
      } finally {
        setLoading(false);
      }
    },
    [fetchFn, getToken, localFirst]
  );

  useEffect(() => {
    if (local) void load("");
    // One read on mount; later reads are the Refresh / filter actions below.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [local]);

  if (!local) return null;

  return (
    <section className="panel local-ops" aria-label="Operations on this machine">
      <div className="section-heading">
        <h3>Operations on this machine</h3>
      </div>
      <p className="hint">
        This machine's own bounded projection (runs, forwards, monitors, screen and state calls),
        read locally. It is not the remote Operations workspace.
      </p>
      <form
        className="local-ops-filter"
        onSubmit={(event) => {
          event.preventDefault();
          setSession(filterText.trim());
          void load(filterText.trim());
        }}
      >
        <label>
          Session
          <input
            value={filterText}
            onChange={(event) => setFilterText(event.target.value)}
            placeholder="machine (all sessions)"
            aria-label="Session filter"
          />
        </label>
        <button type="submit" disabled={loading}>
          Apply
        </button>
        <button
          type="button"
          disabled={loading}
          onClick={() => {
            setFilterText("");
            setSession("");
            void load("");
          }}
        >
          Refresh
        </button>
      </form>
      {error !== null && (
        <ErrorLine>
          {error}
        </ErrorLine>
      )}
      {view?.missing_session ? (
        <p className="hint">No such Session on this machine.</p>
      ) : view !== null && view.operations.length === 0 ? (
        <p className="hint">
          {session === "" ? "No operations in this window yet." : "No operations for this Session in this window."}
        </p>
      ) : view !== null ? (
        <ul className="local-ops-rows">
          {view.operations.map((row, index) => (
            <li key={`${row.time}-${row.tool}-${index}`} className="local-ops-row">
              <span className="local-ops-time">{row.time}</span>
              <code className="local-ops-tool">{row.tool}</code>
              <span className="local-ops-summary">{row.summary}</span>
              <span className="local-ops-status">
                {row.status} · {row.outcome}
              </span>
            </li>
          ))}
        </ul>
      ) : null}
      {view?.truncated && (
        <p className="hint">Older operations may exist beyond this bounded window.</p>
      )}
      {loading && <p className="hint">Reading this machine's operations…</p>}
    </section>
  );
}
