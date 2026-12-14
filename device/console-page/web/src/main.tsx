import { StrictMode, useEffect, useState, type CSSProperties } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { ErrorBoundary } from "./ErrorBoundary";
import {
  browserEntryIdentityStorage,
  checkEntryIdentity,
  type EntryIdentityVerdict,
} from "./entryIdentity";
import { fetchBootstrapPanelToken, isDeviceLocalEntry } from "./deviceLocal";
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

function EntryGate() {
  const [verdict, setVerdict] = useState<EntryIdentityVerdict | null>(null);
  const [noticeDismissed, setNoticeDismissed] = useState(false);
  // **THE DEVICE-LOCAL TOKEN IS PART OF THE BOOT, NOT A LATE ARRIVAL.** G1-G7 read
  // `isDeviceLocalPath`/`deviceLocalPanelToken` synchronously on their first render to decide
  // whether to draw their local-only controls, so at an address the device may be serving the app
  // waits for the bootstrap attempt to settle before mounting. A refusal settles it too: the local
  // door stays closed and the page keeps the remote copy instead of a half-local one.
  const [localSettled, setLocalSettled] = useState(
    () => !isDeviceLocalEntry(window.location.pathname)
  );

  useEffect(() => {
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
    let cancelled = false;
    void checkEntryIdentity({
      origin: window.location.origin,
      storage: browserEntryIdentityStorage(),
      fetchFn: bootFetch,
    }).then((result) => {
      if (!cancelled) setVerdict(result);
    });
    return () => {
      cancelled = true;
    };
  }, []);

  if (verdict === null || !localSettled) {
    return (
      <main style={PANEL_STYLE}>
        <p role="status">Checking this door’s identity…</p>
      </main>
    );
  }

  if (verdict.status === "blocked") {
    return (
      <main style={PANEL_STYLE} role="alert">
        <h1>This door’s identity did not check out</h1>
        <p>{verdict.message}</p>
        {verdict.deviceId !== null && (
          <p>
            Presented device id: <code style={CODE_STYLE}>{verdict.deviceId}</code>
          </p>
        )}
        <p>
          Do not sign in here. Compare the device id above against the fleet list in the console on a
          trusted path, and treat a mismatch as a compromised door until it is explained.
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
              ? "First visit to this door: its device identity is now pinned in this browser. Compare this device id with the fleet list in the console: "
              : "This browser could not verify the door’s signature, so the identity below is pinned but unverified. Compare this device id with the fleet list in the console: "}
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

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <EntryGate />
  </StrictMode>,
);
