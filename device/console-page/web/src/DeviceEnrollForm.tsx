import { useEffect, useRef, useState, type FormEvent } from "react";
import {
  deviceLocalPanelToken,
  fetchBootstrapPanelToken,
  isDeviceLocalPath,
  isLocalScope,
} from "./deviceLocal";
import { fetchWithTimeout } from "./net/timeouts";

/**
 * **ENROL THIS MACHINE, ON THE MACHINE'S OWN PAGE (panel-retirement G1).**
 *
 * The old panel's Machine view carried the only in-browser enrollment form: paste the console URL
 * and the one-time code, tick replace / allow-plaintext if those are the calls, press Enroll. The
 * React page printed only the CLI redeem command, which a browser standing on the device should
 * not need. This form restores the panel's four fields on the React Machine tab, in device-local
 * context only — the same endpoint (`POST /panel/enroll`), the same gates (loopback peer, this
 * boot's panel token), the same `enroll` call behind it. No new server logic and no new privilege:
 * the console-served copy of this bundle never receives a bootstrap token, so it never renders
 * this form and keeps printing the CLI command for the operator to run on the machine.
 *
 * **THE OUTCOME RIDES THE REDIRECT, READ HERE.** `/panel/enroll` answers a redirect to
 * `/console-app?enrolled=1` or `/console-app?error=<code>` so a reload cannot repeat the write. A fetch submit
 * follows that redirect itself; the final URL is the outcome, and this banner draws it with the
 * panel's own sentences (`failure_sentence` in `device/device/src/panel/view.rs`) — the operator
 * reads the device's words, in whichever shell the browser is standing in.
 *
 * **A SUPERVISED SUCCESS CAN EAT ITS OWN ANSWER.** When the launcher supervises the app, a good
 * enrollment restarts it to pick up the new console link; the redirect is built before the restart
 * hook fires, but the follow-up GET can still race the exit. A lost answer therefore draws the
 * unknown sentence, never a guessed success or failure — reload is the operator's next step either
 * way, exactly as the panel's banner already said.
 */
export function DeviceEnrollForm() {
  const pathname = window.location.pathname;
  // The local-first page has no console to enroll into and no panel bootstrap: the form is a
  // console-served (legacy) device-local surface only, so it neither renders nor asks for a token.
  const localFirst = isLocalScope();
  const [token, setToken] = useState<string | null>(() =>
    !localFirst && isDeviceLocalPath(pathname) ? deviceLocalPanelToken() : null,
  );
  const [consoleUrl, setConsoleUrl] = useState("");
  const [code, setCode] = useState("");
  const [force, setForce] = useState(false);
  const [allowPlaintext, setAllowPlaintext] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [banner, setBanner] = useState<{ kind: "ok" | "error" | "unknown"; text: string } | null>(
    null,
  );
  // The disabled button is the visible guard, but a second submit can arrive before the re-render
  // disables it; the ref is the real gate, so one press is one enrollment write.
  const submittingRef = useRef(false);

  // **BOOTSTRAP HERE TOO, NOT ONLY IN `main.tsx`.** The boot fetch is idempotent — concurrent
  // callers share one mint+redeem and later callers read the cache — so asking again costs nothing
  // when this tab mounts after the token landed, and rescues the visit where it had not.
  useEffect(() => {
    if (localFirst || !isDeviceLocalPath(pathname) || deviceLocalPanelToken() !== null) return;
    let live = true;
    void fetchBootstrapPanelToken(pathname).then((earned) => {
      if (live) setToken(earned);
    });
    return () => {
      live = false;
    };
  }, [pathname, localFirst]);

  if (localFirst || token === null) return null;

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (submittingRef.current) return;
    submittingRef.current = true;
    setSubmitting(true);
    setBanner(null);
    const body = new URLSearchParams({
      console_url: consoleUrl.trim(),
      code: code.trim(),
    });
    if (force) body.set("force", "on");
    if (allowPlaintext) body.set("allow_plaintext", "on");
    try {
      const response = await fetchWithTimeout("/panel/enroll", {
        method: "POST",
        headers: {
          "content-type": "application/x-www-form-urlencoded",
          "x-summrise-panel": token,
        },
        body: body.toString(),
      }, "write");
      setBanner(await outcomeOf(response));
    } catch {
      setBanner({ kind: "unknown", text: UNKNOWN_SENTENCE });
    } finally {
      submittingRef.current = false;
      setSubmitting(false);
    }
  };

  return (
    <section className="system-section" aria-labelledby="machine-enroll">
      <h3 id="machine-enroll">Enroll this machine</h3>
      <p className="hint">
        Paste the console URL and the one-time code from the console’s “New enrollment code”.
      </p>
      <form onSubmit={(event) => void submit(event)} autoComplete="off">
        <div className="system-field">
          <label htmlFor="machine-enroll-console">Console URL</label>
          <input
            id="machine-enroll-console"
            type="text"
            value={consoleUrl}
            onChange={(event) => setConsoleUrl(event.target.value)}
            placeholder="https://console.example"
            spellCheck={false}
            required
          />
        </div>
        <div className="system-field">
          <label htmlFor="machine-enroll-code">One-time code</label>
          <input
            id="machine-enroll-code"
            type="text"
            value={code}
            onChange={(event) => setCode(event.target.value)}
            autoComplete="off"
            spellCheck={false}
            required
          />
        </div>
        <label className="check">
          <input
            id="machine-enroll-force"
            type="checkbox"
            checked={force}
            onChange={(event) => setForce(event.target.checked)}
          />{" "}
          Replace an existing enrollment
        </label>
        <p className="hint">
          Replacing rotates this machine’s console token; the token the console issued before stops
          working.
        </p>
        <label className="check">
          <input
            id="machine-enroll-plaintext"
            type="checkbox"
            checked={allowPlaintext}
            onChange={(event) => setAllowPlaintext(event.target.checked)}
          />{" "}
          Allow plaintext HTTP to a console on a trusted tunnel
        </label>
        <p className="hint">
          Only for a console reached over a private tunnel (WireGuard, Tailscale, an SSH forward):
          the code and the returned token cross this connection.
        </p>
        <button type="submit" className="primary" disabled={submitting}>
          {submitting ? "Enrolling…" : "Enroll"}
        </button>
      </form>
      {banner?.kind === "ok" && <p role="status">{banner.text}</p>}
      {banner?.kind === "error" && (
        <p className="error" role="alert">
          {banner.text}
        </p>
      )}
      {banner?.kind === "unknown" && (
        <p className="hint" role="status">
          {banner.text}
        </p>
      )}
    </section>
  );
}

const ENROLLED_SENTENCE =
  "Enrolled. If the device is restarting to connect, reload this page in a few seconds; otherwise restart the SummriseLaunch service and reload.";

const UNKNOWN_SENTENCE =
  "The enrollment was sent but no answer came back — the device may be restarting to connect. Reload this page in a few seconds.";

/**
 * The redirect's query is the outcome (`?enrolled=1` / `?error=<code>`); a refusal before the
 * redirect (403 JSON) names its code in the body instead. Anything else is drawn as the device's
 * plain refusal, never dressed up as a specific cause the wire did not state.
 */
async function outcomeOf(
  response: Response,
): Promise<{ kind: "ok" | "error" | "unknown"; text: string }> {
  const params = finalUrlParams(response.url);
  if (params?.get("enrolled") === "1") return { kind: "ok", text: ENROLLED_SENTENCE };
  const code = params?.get("error") ?? (response.ok ? null : await errorCodeOf(response));
  if (code !== null) {
    return { kind: "error", text: `Enrollment failed (${code}): ${failureSentence(code)}` };
  }
  if (response.ok) return { kind: "unknown", text: UNKNOWN_SENTENCE };
  return { kind: "error", text: "Enrollment failed: the device refused the enrollment" };
}

function finalUrlParams(url: string): URLSearchParams | null {
  try {
    return new URL(url, window.location.origin).searchParams;
  } catch {
    return null;
  }
}

async function errorCodeOf(response: Response): Promise<string | null> {
  try {
    const body = (await response.json()) as { error?: unknown };
    return typeof body.error === "string" && body.error !== "" ? body.error : null;
  } catch {
    return null;
  }
}

/** The stable redirect code, in the operator's words — the panel's own table (`view.rs`). */
function failureSentence(code: string): string {
  switch (code) {
    case "bootstrap":
      return "console-bootstrap.json is not readable as a bootstrap";
    case "usage":
      return "the form is missing the console URL or the one-time code";
    case "bad_url":
      return "the console URL must be an absolute https URL (plain http only for a loopback host)";
    case "data_dir":
      return "the device could not create its data directory";
    case "identity":
      return "the device could not read or mint its identity";
    case "console_unreachable":
      return "the device could not reach the console";
    case "console_status":
      return "the console answered an unexpected status";
    case "console_refused":
      return "the console refused the one-time code or the signature";
    case "bad_response":
      return "the console answered a body the device could not read";
    case "console_file":
      return "the existing console link could not be read";
    case "token_conflict":
      return "a console token already exists; tick “Replace an existing enrollment” to rotate it";
    case "write":
      return "the device could not write the console link";
    case "protect":
      return "the device could not protect the token file";
    case "unauthorized":
      return "this page did not carry this boot's panel token";
    default:
      return "the device refused the enrollment";
  }
}
