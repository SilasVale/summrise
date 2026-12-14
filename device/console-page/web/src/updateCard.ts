import type { DeviceUpdate, HostFacts } from "./api";
import { clockTimeSeconds, exactMoment, isoDate } from "./format";
import { updateCardRows } from "./logic";
import type { Release } from "./versions";

/** The target a version row measures against: the number and where it came from. */
type ReleaseTarget = Pick<Release, "version" | "from">;

/**
 * THE MACHINE TAB'S UPDATE STORY, IN THE DEVICE PANEL'S UPDATES SHAPE.
 *
 * The panel answers "did the update land, and is this machine current?" with a labelled grid —
 * `Last target`, `Last outcome`, `Last result`, `Last check` — and the console answered it with one
 * grey sentence: `running v0.3.290 · channel canary · last check 01:51 · last outcome applied to
 * 0.3.290 on 00:22`. The sentence made the applied answer its last clause, repeated the running
 * version, and said the target version twice; the operator read a paragraph to find the one fact
 * the page exists to state. This module builds the grid instead.
 *
 * ONE VERSION PER ROW, THE APPLIED VERSION FIRST WHEN IT IS THE RUNNING ONE. The device's own
 * `install.version` is what runs, and the updater's last `applied` target is a second field that
 * usually names the same release. When it does, the grid's first row is `Applied 0.3.290` — the
 * answer, and the one place that version is written (`Running` and `Last target` would each restate
 * it, so neither is drawn). When it does not, the running version and the target are different
 * facts and each gets its own row, so a machine behind its last target reads `Running 0.3.280`
 * beside `Last target 0.3.290` instead of a sentence that hides the gap. A rollback's
 * `Rolled back to` also replaces `Running` when the two name the same release.
 *
 * A RECORD FROM BEFORE THIS START IS HISTORY, NOT THE LAST OUTCOME. The newest entry in the host
 * frame's boot journal is when the running process began; an updater answer older than it belongs
 * to an earlier process. It stays on the grid — it is the device's own record — with `before this
 * start` beside it, so the 9VH's two-day-old apply cannot read as what the machine just did.
 *
 * NO INVENTED ROWS. Every row is a fact the fleet carries: the device's state document (running
 * version, last target, outcome, result, check), the boot journal or launcher sidecar (channel, the
 * start moment), and the device's own verdict sentence when no swap answer was ever folded in. The
 * console has no update phase, so the panel's `Phase` row is not drawn; nothing substitutes one.
 * A record the device did not report says `not recorded`, and a channel it never named says `not
 * reported` — the page's own absent words, never a guessed value.
 */
export type UpdateRow = {
  key: string;
  /** The panel's label for the fact, so the console's card reads like the device's own. */
  label: string;
  /** The value as text. For a moment this is the console's clock; `exact` carries the instant. */
  text: string;
  /** The exact instant behind a moment row, for its `<time>` title. */
  exact?: string;
  /** True for the page's absent words (`not recorded`, `not reported`), not a device fact. */
  absent?: boolean;
};

/** The fleet fields the update story reads; the same shape `Device` and the tests carry. */
export type UpdatePageDevice = {
  /** The version the surface's chip shows, for the verdict fallback's age. */
  version?: string | null;
  update?: DeviceUpdate | null;
  host?: Pick<HostFacts, "restarts" | "update"> | null;
};

/**
 * The rows of the Machine tab's update card, in reading order.
 *
 * The card is drawn only when the device sent an update story at all; a device that never sent one
 * keeps the page's one sentence instead of a grid of its own absence (`UpdateCard`).
 *
 * `release` is the staged installer's version — the one fact that turns the running number into the
 * page's answer. `undefined` is "not read yet" and adds no clause; `null` is a console that knows it
 * has no staging (or could not read one), which is stated as `release unknown` rather than left as
 * an unstated comparison. A known release is compared once, on the row that states the version, so
 * `0.3.292 · ahead of the release 0.3.291` is the whole answer and no other row repeats either
 * number.
 */
export function updateRows(
  device: UpdatePageDevice,
  nowMs = Date.now(),
  release: ReleaseTarget | null | undefined = undefined
): UpdateRow[] {
  const rows = updateCardRows(device, nowMs, release, release !== undefined);
  // The decisions are Rust's; the local calendar conversion a wasm module cannot do is here.
  return rows.map((row): UpdateRow => {
    if (row.atMs === undefined) {
      return {
        key: row.key,
        label: row.label,
        text: row.text ?? "",
        ...(row.exact !== undefined ? { exact: row.exact } : {}),
        ...(row.absent !== undefined ? { absent: row.absent } : {})
      };
    }
    const at = row.atMs;
    return {
      key: row.key,
      label: row.label,
      text: `${isoDate(at)} ${clockTimeSeconds(at)}`,
      exact: exactMoment(at)
    };
  });
}
