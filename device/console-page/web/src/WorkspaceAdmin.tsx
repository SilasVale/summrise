import { useCallback, useEffect, useId, useRef, useState, type FormEvent } from "react";
import { api, HttpError, NoAnswer, type Device, type WorkspaceView } from "./api";
import { shortId } from "./format";
import { useRequestGate } from "./requests";
import { Notice } from "./ui/Notice";

/**
 * The workspace's trust profile, and the two admin acts that change it.
 *
 * **THE PROFILE IS ONE FACT WITH A WIDE SHADOW.** Under `open` every principal of the workspace
 * reaches every enrolled device; under `strict` only the devices granted below are reachable. The
 * page therefore shows the profile IN FORCE (the server's effective value, not the stored one),
 * the principal count it may have been defaulted from, and the grants it applies to.
 *
 * **A SWITCH IS CONFIRMED, NOT CLICKED.** Moving to `open` widens access for everyone in the
 * workspace, so the control asks once, in a sentence that says what the change does, before it
 * writes. The answer to every write is the whole new view: the page replaces what it shows with
 * what the server says, and never keeps a policy it merely asked for.
 *
 * **A REFUSAL IS THE SERVER'S CODE, NOT A PARAPHRASE.** The console answers a refused write with a
 * stable machine code (`workspace_policy_denied`, `invalid_device_id`, `grant_limit_reached`, …);
 * the page prints that code beside its own sentence, so an operator can quote the fact rather than
 * a guess at it.
 */

/** The profile in force, in the page's words: a label and what it means for reach. */
function policyWords(policy: WorkspaceView["policy"]): { label: string; reach: string } {
  return policy === "open"
    ? {
        label: "Open",
        reach: "Anyone signed in to this workspace can reach every machine."
      }
    : {
        label: "Strict",
        reach: "Only the machines you allow below are reachable."
      };
}

/** What a failed call is, as the two things the page can honestly print: a code and a sentence. */
export function workspaceFailure(cause: unknown): { code: string; sentence: string } {
  if (cause instanceof HttpError) {
    return {
      code: cause.code,
      sentence:
        cause.code === "invalid_device_id"
          ? "That id is not a machine in this workspace. Paste the 64-character id from the Machines page."
          : cause.message === cause.code
            ? "The console refused this request."
            : cause.message
    };
  }
  if (cause instanceof NoAnswer) return { code: "no_answer", sentence: cause.message };
  return {
    code: "unreachable",
    sentence: cause instanceof Error ? cause.message : "The console did not answer."
  };
}

/** The refusal line: the stable code first, then the console's sentence when it wrote one. */
function Refusal({ what, failure }: { what: string; failure: { code: string; sentence: string } }) {
  return (
    <p className="error" role="alert" title={failure.code}>
      Could not {what}. Try again, or ask an owner for access.
      {failure.sentence !== failure.code ? ` The console said: ${failure.sentence}` : ""}
    </p>
  );
}

/** One granted device: its fleet name when the fleet read knows the id, and the id always. */
function grantedLabel(id: string, devices: Device[]): { name: string | null; short: string } {
  const known = devices.find((device) => device.id === id);
  return { name: known?.name ?? null, short: shortId(id) };
}

const DEVICE_ID = /^[0-9a-f]{64}$/i;

export function WorkspaceAdmin({
  devices = [],
  onPolicy,
  grantAsk = 0
}: {
  devices?: Device[];
  /** Report the policy in force to the page's status slot; null while unread or after a failure. */
  onPolicy?: (policy: WorkspaceView["policy"] | null) => void;
  /** The page's primary action asks for the grant form; a new value opens it. */
  grantAsk?: number;
}) {
  const [view, setView] = useState<WorkspaceView | null>(null);
  const [loading, setLoading] = useState(true);
  const [readFailure, setReadFailure] = useState<{ code: string; sentence: string } | null>(null);

  // The switch is a two-step act: `pending` is the policy a person asked for, not yet written.
  const [pending, setPending] = useState<WorkspaceView["policy"] | null>(null);
  const [savingPolicy, setSavingPolicy] = useState(false);
  const [policyFailure, setPolicyFailure] = useState<{ code: string; sentence: string } | null>(null);
  const [policyNotice, setPolicyNotice] = useState<string | null>(null);

  const [deviceId, setDeviceId] = useState("");
  // The grant form is a disclosure: an empty grant list draws the call to action instead, and
  // once there is something granted the form is part of the working area.
  const [grantOpen, setGrantOpen] = useState(false);
  const [granting, setGranting] = useState(false);
  const [grantFailure, setGrantFailure] = useState<{ code: string; sentence: string } | null>(null);
  const [grantNotice, setGrantNotice] = useState<string | null>(null);
  const grantInput = useRef<HTMLInputElement>(null);
  // The ask this mount has already seen: navigating away and back must not replay an old click.
  const seenAsk = useRef(grantAsk);

  const grantInputId = useId();
  const grantHintId = useId();
  const policyHeadingId = useId();
  const grantedHeadingId = useId();
  const gate = useRequestGate();

  const read = useCallback(async () => {
    const ticket = gate.begin();
    setLoading(true);
    setReadFailure(null);
    try {
      const next = await api.workspace();
      if (gate.stale(ticket)) return;
      setView(next);
    } catch (cause) {
      if (gate.stale(ticket)) return;
      setView(null);
      setReadFailure(workspaceFailure(cause));
    } finally {
      if (!gate.stale(ticket)) setLoading(false);
    }
  }, [gate]);

  useEffect(() => {
    void read();
    return () => {
      gate.begin();
    };
  }, [read, gate]);

  // The page's status slot is this read's answer, not a second read: report it up, and clear it
  // when the section goes away so a stale policy never outlives the page that showed it.
  useEffect(() => {
    onPolicy?.(view?.policy ?? null);
    return () => onPolicy?.(null);
  }, [view?.policy, onPolicy]);

  // The page's one primary action opens the grant form; only a NEW ask does, so a remount does
  // not replay a click from an earlier visit.
  useEffect(() => {
    if (grantAsk === seenAsk.current) return;
    seenAsk.current = grantAsk;
    setGrantOpen(true);
  }, [grantAsk]);

  // Opening the form is a disclosure, not just a flag: the field is where the next keystroke goes.
  useEffect(() => {
    if (grantOpen) grantInput.current?.focus();
  }, [grantOpen]);

  const switchPolicy = async (policy: WorkspaceView["policy"]) => {
    setSavingPolicy(true);
    setPolicyFailure(null);
    setPolicyNotice(null);
    try {
      const next = await api.setWorkspacePolicy(policy);
      setView(next);
      setPending(null);
      setPolicyNotice(`The workspace policy is now ${policyWords(next.policy).label}.`);
    } catch (cause) {
      setPolicyFailure(workspaceFailure(cause));
    } finally {
      setSavingPolicy(false);
    }
  };

  const grant = async (event: FormEvent) => {
    event.preventDefault();
    const id = deviceId.trim().toLowerCase();
    if (!DEVICE_ID.test(id)) return;
    setGranting(true);
    setGrantFailure(null);
    setGrantNotice(null);
    try {
      const next = await api.grantWorkspaceDevice(id);
      setView(next);
      setDeviceId("");
      setGrantNotice(`Allowed ${shortId(id)}.`);
    } catch (cause) {
      setGrantFailure(workspaceFailure(cause));
    } finally {
      setGranting(false);
    }
  };

  const typed = deviceId.trim();
  const grantable = DEVICE_ID.test(typed);
  const words = view ? policyWords(view.policy) : null;

  return (
    <section className="panel workspace-admin" aria-labelledby={policyHeadingId} data-slot="content">
      <header className="workspace-admin-head">
        <h2 id={policyHeadingId}>Workspace access</h2>
      </header>
      <p className="hint">
        Who can reach machines in this workspace, and which machines are allowed under the current
        setting.
      </p>

      {loading ? (
        <p className="hint" role="status">
          Reading the workspace policy…
        </p>
      ) : readFailure ? (
        <div data-slot="error">
          <Notice action={<button type="button" disabled={loading} onClick={() => void read()}>Retry</button>}>
            The workspace could not be read: <code>{readFailure.code}</code>
            {readFailure.sentence !== readFailure.code ? ` — ${readFailure.sentence}` : "."}
          </Notice>
        </div>
      ) : view && words ? (
        <div className="workspace-admin-body">
          <dl className="workspace-facts">
            <div>
              <dt>Current setting</dt>
              <dd>{words.label}</dd>
            </div>
            <div>
              <dt>People with access</dt>
              <dd>
                {view.principals} {view.principals === 1 ? "person" : "people"}
              </dd>
            </div>
            <div>
              <dt>Workspace</dt>
              <dd>{view.name || shortId(view.id)}</dd>
            </div>
          </dl>
          <p className="hint">{words.reach}</p>

          <div className="seg" role="group" aria-label="Workspace policy">
            {(["open", "strict"] as const).map((policy) => (
              <button
                key={policy}
                type="button"
                aria-pressed={view.policy === policy}
                disabled={savingPolicy}
                onClick={() => setPending(policy === view.policy ? null : policy)}
              >
                {policyWords(policy).label}
              </button>
            ))}
          </div>

          {pending !== null && pending !== view.policy && (
            <div className="notice" role="status">
              <span>
                Switch to {policyWords(pending).label}? {policyWords(pending).reach}
              </span>
              <button
                type="button"
                className="primary"
                disabled={savingPolicy}
                onClick={() => void switchPolicy(pending)}
              >
                {savingPolicy ? "Switching…" : "Confirm switch"}
              </button>
              <button type="button" disabled={savingPolicy} onClick={() => setPending(null)}>
                Cancel
              </button>
            </div>
          )}

          {policyFailure && <Refusal what="switch the policy" failure={policyFailure} />}
          {policyNotice && <p className="hint" role="status">{policyNotice}</p>}

          <section className="workspace-granted" aria-labelledby={grantedHeadingId}>
            <h3 id={grantedHeadingId}>Allowed machines</h3>
            {view.granted.length === 0 ? (
              <>
                <p className="hint" data-state="empty">
                  No machines allowed yet. Under Strict, no machine is reachable until you allow one.
                </p>
                <button type="button" onClick={() => setGrantOpen(true)}>
                  Allow a machine
                </button>
              </>
            ) : (
              <ul>
                {view.granted.map((id) => {
                  const label = grantedLabel(id, devices);
                  return (
                    <li key={id}>
                      <span className="mono">{label.short}</span>
                      {label.name !== null && <span>{label.name}</span>}
                      <span className="chip">Allowed</span>
                    </li>
                  );
                })}
              </ul>
            )}
          </section>

          {(grantOpen || view.granted.length > 0) && (
          <form className="workspace-grant-form" onSubmit={(event) => void grant(event)}>
            <div className="field">
              <label htmlFor={grantInputId}>Allow a machine</label>
              <input
                id={grantInputId}
                ref={grantInput}
                value={deviceId}
                // Bounded by the id's own length: the console refuses anything longer, and the
                // server only ever accepts a canonical 32-byte hex id.
                maxLength={64}
                spellCheck={false}
                autoComplete="off"
                placeholder="64 hexadecimal characters"
                aria-describedby={grantHintId}
                onChange={(event) => setDeviceId(event.target.value)}
              />
            </div>
            <p className="hint" id={grantHintId}>
              Paste the machine id the console enrolled: 64 hexadecimal characters ({typed.length}/64).
            </p>
            <div className="connect-actions">
              {/* Not .primary: Access's one primary action is the heading's Connect a client
                  (page-anatomy A3, exactly one .primary per destination). This panel's submit
                  keeps the plain button skin. */}
              <button type="submit" disabled={!grantable || granting}>
                {granting ? "Allowing…" : "Allow"}
              </button>
            </div>
          </form>
          )}

          {grantFailure && <Refusal what="allow the machine" failure={grantFailure} />}
          {grantNotice && <p className="hint" role="status">{grantNotice}</p>}
        </div>
      ) : null}
    </section>
  );
}
