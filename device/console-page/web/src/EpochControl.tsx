import type { ConsoleHealth } from "./api";
import { aggregateControl, controlPending, durationText, epochLine, type EpochView } from "./epochFacts";

/**
 * One machine's workspace-epoch delivery, as the Overview detail draws it.
 *
 * The epoch and its confirmation come from the machine's `/fleet` row; the two bounds and the
 * aggregate control counts come from the console's `/health`. Every member is optional: an older
 * console sends none of them, and this card then renders nothing at all. The bounds are stated in
 * the page's own age spelling, and the confirmation age is capped by the credential life, so a
 * stale epoch reads as stale rather than as an ever-growing millisecond count.
 */
export function EpochControl({
  device,
  health,
  now
}: {
  device: EpochView;
  health?: ConsoleHealth | null;
  now: number;
}) {
  const maxAge = health?.max_epoch_credential_age_ms;
  const epoch = epochLine(device, now, maxAge);
  const pending = controlPending(device);
  const presence = durationText(health?.presence_window_ms);
  const credential = durationText(maxAge);
  const aggregate = aggregateControl(health);
  // A stuck count is the one fact that must not be hidden by the pending chip: it is the same
  // delivery, but past the console's gate. Read the number, not the sentence that states it.
  const stuck = typeof health?.control_stuck === "number" && health.control_stuck > 0;
  const controlLines = stuck
    ? aggregate
    : pending && epoch === null
      ? ["An epoch fact is waiting for this machine's acknowledgement."]
      : pending
        ? []
        : aggregate;
  if (epoch === null && controlLines.length === 0 && presence === null && credential === null) {
    return null;
  }
  return (
    <section className="card overview-control" aria-label="Connection details">
      <header className="section-heading">
        <h3>Connection details</h3>
      </header>
      {(pending || stuck) && (
        <p className="hint">
          {stuck
            ? "The console has not delivered its latest setting to every machine. It keeps trying."
            : "This machine has not confirmed the workspace's latest setting yet."}
        </p>
      )}
      <details className="overview-control-details">
        <summary>What the console knows</summary>
        <dl className="facts overview-facts">
          {epoch !== null && (
            <div>
              <dt>Workspace epoch</dt>
              <dd>
                <span>{epoch}</span>
                {pending && <span className="chip chip-warn">pending</span>}
              </dd>
            </div>
          )}
          {controlLines.map((line) => (
            <div key={line}>
              <dt>Control delivery</dt>
              <dd>{line}</dd>
            </div>
          ))}
          {presence !== null && (
            <div>
              <dt>Presence window</dt>
              <dd>{presence}</dd>
            </div>
          )}
          {credential !== null && (
            <div>
              <dt>Epoch credential life</dt>
              <dd>{credential}</dd>
            </div>
          )}
        </dl>
      </details>
    </section>
  );
}
