import type { Device, Installer } from "./api";
import { copyText } from "./copy";
import { bytes } from "./runFormat";
import { fleetNewestVersion, versionBelow } from "./versions";

/** Whether any machine reports a build newer than the installer on this page. */
function fleetBehindInstaller(devices: readonly Device[], installerVersion: string): boolean {
  return devices.some((device) => versionBelow(installerVersion, device.version));
}

/**
 * Where to get the device runtime: a compact strip under the fleet, not the page's first card.
 *
 * Every value is the `/installer` answer: the filename and version are the console's staged file,
 * the size and short hash are over the bytes the link serves. An unavailable installer is one
 * sentence and no link — the page offers no download it cannot honour. The block sits after the
 * fleet because the fleet is the page's subject; the installer is the next step once a machine is
 * missing, and it keeps its sha256 line so the file can be checked after it lands.
 */
export function InstallerBlock(props: {
  installer: Installer;
  /** The fleet the strip is drawn beside: its newest build can already be past this file. */
  devices: readonly Device[];
  onNotice: (sentence: string) => void;
  /**
   * **BARE, AND WHY IT EXISTS (the fortieth list).** On a fleet of zero this block is the page's
   * NEXT STEP and not a footnote, so the first-run card hosts it. Hosting it framed would be a card
   * inside a card — the exact shape the thirty-eighth list removed from Settings — so the same
   * component draws its contents without its own box, and there is still only ONE place that knows
   * what the installer's three states look like.
   */
  bare?: boolean;
}) {
  if (!props.installer.available) {
    return (
      <p className="hint installer-missing">
        No installer is published for this console yet. Install it from the release, then add the
        machine for its enrollment command.
      </p>
    );
  }
  const installer = props.installer;
  // **AN INVITATION THE PAGE'S OWN NEXT LINE MAKES POINTLESS IS NOT AN INVITATION (the thirty-sixth
  // list).** Measured at 1440 on `0.3.273-ux137`: an accent-filled `Download Windows installer` sat
  // directly above `The fleet is already past this file: the newest build any machine reports is
  // 0.3.292.` — the page's loudest control inviting a press whose answer it had already given, and
  // the file could fix nothing on that fleet. The strip has TWO states now, and it says which one it
  // is in: a file the fleet is behind is an invitation (install it and the fleet catches up); a file
  // the fleet has outrun is a SPARE — what a machine that leaves and comes back, or a new one,
  // installs — and its download is a quiet secondary control rather than the page's call to action.
  // **A FLEET OF ZERO IS NEVER "STALE" (the fortieth list).** Measured on an empty fleet: the strip
  // said `Installer for a new or returning machine` and its note described a fleet already past the
  // file — about a fleet that does not exist. There is nothing to be behind.
  const stale = fleetBehindInstaller(props.devices, installer.version);
  const newest = fleetNewestVersion(props.devices);
  if (props.bare) {
    // The contents only: the first-run card owns the box, the heading and the sentence that names
    // the order. This is the same THREE-STATE body the strip draws everywhere else.
    return (
      <div className="first-run-door">
        <a className="btn" href="/installer/download" download>
          Download Windows installer
        </a>
        <p className="hint">
          {installer.filename} · {bytes(installer.size_bytes)} ·{" "}
          <span className="mono" title={installer.sha256}>
            sha256 {installer.sha256.slice(0, 8)}…
          </span>
        </p>
        <button
          type="button"
          className="mini installer-digest"
          onClick={() =>
            void copyText(installer.sha256).then((ok) =>
              props.onNotice(ok ? "Digest copied." : "Could not copy the digest: the browser blocked the clipboard. Allow clipboard access, then try again.")
            )
          }
        >
          Copy digest
        </button>
      </div>
    );
  }
  return (
    <section
      className="installer installer-strip"
      aria-label="Install the device runtime"
    >
      <h2>{stale ? "Installer for a new or returning machine" : "Install the device runtime"}</h2>
      <a
        className={stale ? "btn installer-spare" : "btn"}
        href="/installer/download"
        download
      >
        Download Windows installer
      </a>
      {/* **A STALE DOWNLOAD IS NOT THE TARGET (the thirty-third list).** The fleet ran 0.3.292
          while this staged installer was 0.3.291, and the attention block used to call that number
          "the release" — so the page's one downloadable file passed as the build everything should
          be measured against. When the machines are already past this file, its own line says so,
          AND what the file is still good for. */}
      {stale && (
        <p className="hint installer-stale">
          The fleet is already past this file: the newest build any machine reports is {newest}. It
          installs a machine that is not in the fleet yet, or one that comes back after being
          removed; a machine already running {newest} needs nothing from it.
        </p>
      )}
      <p className="hint">
        {installer.filename} · {bytes(installer.size_bytes)} ·{" "}
        {/* **THE DISPLAYED HASH IS A PREFIX; THE CHECK IS THE FULL DIGEST.** The strip showed
            `sha256 0adcbd7c…` with no title and no copy, so the one executable the console hands
            out could not be verified from the page. The full 64 hex is the title and one press
            away; `/installer` is no longer knowledge the operator has to have. */}
        <span className="mono" title={installer.sha256}>
          sha256 {installer.sha256.slice(0, 8)}…
        </span>
      </p>
      <button
        type="button"
        className="mini installer-digest"
        onClick={() =>
          void copyText(installer.sha256).then((ok) =>
            props.onNotice(ok ? "Digest copied." : "Could not copy the digest: the browser blocked the clipboard. Allow clipboard access, then try again.")
          )
        }
      >
        Copy digest
      </button>
    </section>
  );
}
