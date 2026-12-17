import { StrictMode, useEffect, useState, type CSSProperties } from "react";
import { createRoot } from "react-dom/client";
import type { Session } from "./api";
import { App } from "./App";
import { ErrorBoundary } from "./ErrorBoundary";
import {
  browserEntryIdentityStorage,
  checkEntryIdentity,
  type EntryIdentityVerdict,
} from "./entryIdentity";
import {
  fetchBootstrapPanelToken,
  isDeviceLocalEntry,
  noteLocalScope,
  probeLocalFirstSession,
} from "./deviceLocal";
import { wasmReady } from "./logic";
import { fetchWithTimeout } from "./net/timeouts";
import "./tokens.css";
import "./app.css";

// The entry identity gate (brief C3-7, web half): before the app mounts, this
// origin's `/entry/identity` document is checked and pinned per origin (see
// entryIdentity.ts). An origin with no identity route — the loopback console —
// answers `not-entry-origin` and the app mounts exactly as before. A blocked
// verdict (pin mismatch, invalid document, unreachable endpoint) replaces the
// app with the warning: the app is never mounted behind a door whose identity
// changed under this origin. A first visit shows the pinned device id for
// comparison against the console's fleet list; it stays dismissible, not a gate.

const PANEL_STYLE: CSSProperties = {
  maxWidth: "42rem",
  margin: "4rem auto",
  padding: "1.5rem",
  lineHeight: 1.5,
};

const CODE_STYLE: CSSProperties = {
  fontFamily: "ui-monospace, monospace",
  overflowWrap: "anywhere",
};

/**
 * The boot's reads (entry identity, panel token), bounded by the bootstrap deadline so a door that
 * accepts the page but never answers cannot hang the boot. The deadline and its reasoning live in
 * `net/timeouts.ts`; this page only decides that its boot work is bootstrap work.
 */
const bootFetch: typeof fetch = (input, init) => fetchWithTimeout(input, init, "bootstrap");

/** The one sentence a thrown value can offer; a panel never prints "[object Object]". */
function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/**
 * The first paint: everything the page can say before wasm exists.
 *
 * It must stay free of logic.ts calls. The module is imported for `wasmReady` alone, and every
 * function in it throws until the instance is up. The status is a live region so a screen reader
 * hears the boot; nothing animates, so motion and forced-colors need no special case.
 */
function BootShell() {
  return (
    <main style={PANEL_STYLE} aria-busy="true">
      <h1 style={{ fontSize: "1.25rem", marginTop: 0 }}>Summrise console</h1>
      <p role="status">Starting the console…</p>
    </main>
  );
}

/**
 * The wasm failure panel. It replaces the page instead of leaving a blank tab: an operator who
 * sees nothing cannot tell a slow boot from a crashed one. Like ErrorBoundary's panel it calls no
 * logic function, offers the one action that can recover, and keeps the raw message behind a
 * disclosure for a bug report.
 */
function WasmFailure({ error }: { error: unknown }) {
  return (
    <main style={PANEL_STYLE} role="alert">
      <h1 style={{ fontSize: "1.25rem", marginTop: 0 }}>The console could not start</h1>
      <p>
        This page failed to load the WebAssembly logic it runs on. The device is still running;
        reload the console to try again.
      </p>
      <details>
        <summary>Technical detail</summary>
        <p style={CODE_STYLE}>{errorMessage(error)}</p>
      </details>
      <button type="button" onClick={() => window.location.reload()}>
        Reload
      </button>
    </main>
  );
}

type WasmState =
  | { phase: "starting" }
  | { phase: "ready" }
  | { phase: "failed"; error: unknown };

/**
 * The boot order: wasm, then the identity gate, then the app.
 *
 * `wasm` is a parameter so the ordering and failure paths are testable without mocking the module
 * graph; the page always passes the default, logic.ts's `wasmReady`.
 */
export function Boot({ wasm = wasmReady }: { wasm?: Promise<void> }) {
  const [state, setState] = useState<WasmState>({ phase: "starting" });

  useEffect(() => {
    let cancelled = false;
    void wasm.then(
      () => {
        if (!cancelled) setState({ phase: "ready" });
      },
      (error: unknown) => {
        if (!cancelled) setState({ phase: "failed", error });
      },
    );
    return () => {
      cancelled = true;
    };
  }, [wasm]);

  if (state.phase === "failed") return <WasmFailure error={state.error} />;
  if (state.phase === "starting") return <BootShell />;
  return <EntryGate />;
}

type BootMode = "probing" | "local" | "legacy";

export function EntryGate() {
  const [verdict, setVerdict] = useState<EntryIdentityVerdict | null>(null);
  const [noticeDismissed, setNoticeDismissed] = useState(false);
  // The canonical root is both the local-first entry and the console's address: only `/session`
  // tells them apart. A `scope: "local"` answer mounts the local page directly - the retired hub
  // boot reads (`/entry/identity`, `/api/panel/bootstrap`) never run, because the local origin has
  // neither route. Anything else (hub, refusal, timeout) keeps the hub boot below unchanged.
  const [mode, setMode] = useState<BootMode>(() =>
    window.location.pathname === "/" ? "probing" : "legacy"
  );
  const [localSession, setLocalSession] = useState<Session | null>(null);
  // **THE DEVICE-LOCAL TOKEN IS PART OF THE BOOT, NOT A LATE ARRIVAL.** G1-G7 read
  // `isDeviceLocalPath`/`deviceLocalPanelToken` synchronously on their first render to decide
  // whether to draw their local-only controls, so at an address the device may be serving the app
  // waits for the bootstrap attempt to settle before mounting. A refusal settles it too: the local
  // door stays closed and the page keeps the remote copy instead of a half-local one.
  const [localSettled, setLocalSettled] = useState(
    () => window.location.pathname === "/" || !isDeviceLocalEntry(window.location.pathname)
  );

  useEffect(() => {
    if (mode !== "probing") return;
    let cancelled = false;
    void probeLocalFirstSession(bootFetch).then((session) => {
      if (cancelled) return;
      if (session !== null) {
        noteLocalScope("local");
        setLocalSession(session);
        setMode("local");
        return;
      }
      // Not the local-first page: the hub boot's bootstrap (on a device-served root) must settle
      // before the app mounts, exactly as before this probe existed.
      setLocalSettled(!isDeviceLocalEntry(window.location.pathname));
      setMode("legacy");
    });
    return () => {
      cancelled = true;
    };
  }, [mode]);

  useEffect(() => {
    if (mode !== "legacy") return;
    // Device-local bootstrap (panel-retirement S0/B5, root signal S3.5): the token is fetched
    // once, in memory only (deviceLocal.ts), from either entry the device serves - the canonical
    // root or the transition alias. The attempt's own gate is the address; its answer decides
    // whether the page is device-local.
    if (isDeviceLocalEntry(window.location.pathname)) {
      void fetchBootstrapPanelToken(window.location.pathname, bootFetch)
        // A bootstrap that never answered is "no local door", not a boot failure: the attempt is
        // bounded by the bootstrap deadline (`bootFetch`), and the page must mount either way.
        .catch(() => null)
        .finally(() => setLocalSettled(true));
    }
  }, [mode]);

  useEffect(() => {
    if (mode !== "legacy") return;
    let cancelled = false;
    void checkEntryIdentity({
      origin: window.location.origin,
      storage: browserEntryIdentityStorage(),
      fetchFn: bootFetch,
    })
      .then((result) => {
        if (!cancelled) setVerdict(result);
      })
      // Fail closed. `checkEntryIdentity` already answers a blocked verdict for an unreachable
      // endpoint; reaching this handler means the check itself threw (a wasm trap, storage
      // refusing, WebCrypto missing). Without it `verdict` stayed null forever and the page sat
      // on "Checking…" with no way forward.
      .catch((error: unknown) => {
        if (!cancelled) {
          setVerdict({
            status: "blocked",
            code: "entry_identity_unavailable",
            message: `entry_identity_unavailable: the identity check itself failed (${errorMessage(error)}), so this door is not trusted`,
            deviceId: null,
          });
        }
      });
    return () => {
      cancelled = true;
    };
  }, [mode]);

  // The local-first page is its own boot: the probed `/session` is handed to the app so it paints
  // the local shell without a second read, and the hub identity gate never runs on this origin.
  if (mode === "local" && localSession !== null) {
    return (
      <ErrorBoundary>
        <App initialSession={localSession} />
      </ErrorBoundary>
    );
  }

  if (verdict === null || !localSettled) {
    return (
      <main style={PANEL_STYLE}>
        <p role="status">Checking this console's identity…</p>
      </main>
    );
  }

  if (verdict.status === "blocked") {
    return (
      <main style={PANEL_STYLE} role="alert">
        <h1>This console's identity did not check out</h1>
        <p>{verdict.message}</p>
        {verdict.deviceId !== null && (
          <p>
            Presented machine id: <code style={CODE_STYLE}>{verdict.deviceId}</code>
          </p>
        )}
        <p>
          Do not sign in here.{" "}
          {verdict.deviceId !== null
            ? "Compare the machine id above against the machine list in the console on a trusted path, and treat a mismatch as a compromised address until it is explained."
            : "Check that you are on the address and network you meant, then reload the console."}
        </p>
      </main>
    );
  }

  if (verdict.status === "not-entry-origin") {
    return (
      <ErrorBoundary>
        <App />
      </ErrorBoundary>
    );
  }

  const showNotice = !noticeDismissed && (verdict.firstVisit || !verdict.signatureVerified);
  return (
    <>
      {showNotice && (
        <div role="status" style={{ padding: "0.75rem 1rem", lineHeight: 1.5 }}>
          <p style={{ margin: 0 }}>
            {verdict.firstVisit
              ? "First visit to this address: its identity is now pinned in this browser. Compare this machine id with the machine list in the console: "
              : "This browser could not verify this address's identity, so the identity below is pinned but unverified. Compare this machine id with the machine list in the console: "}
            <code style={CODE_STYLE}>{verdict.deviceId}</code>{" "}
            <button type="button" onClick={() => setNoticeDismissed(true)}>
              Got it
            </button>
          </p>
        </div>
      )}
      <ErrorBoundary>
        <App />
      </ErrorBoundary>
    </>
  );
}

// The page owns the mount point (index.html). Guarding it keeps this module importable by tests,
// which render components directly and have no #root; a served page always has one.
const mount = document.getElementById("root");
if (mount) {
  createRoot(mount).render(
    <StrictMode>
      <Boot />
    </StrictMode>,
  );
}
