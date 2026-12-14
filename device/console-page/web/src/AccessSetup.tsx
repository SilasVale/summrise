import type { Device } from "./api";
import { InstallerBlock } from "./InstallerBlock";
import { useInstaller } from "./useInstaller";

/**
 * The installer, in the destination that owns "bring another machine in".
 *
 * Home carried this as a permanent aside card beside the fleet verdict: a second task with its
 * own download and digest controls, competing with the machines the page is about. Access is the
 * destination for connecting clients and enrolling machines, so the block lives here instead,
 * behind a disclosure: the common Access screen stays its two panels, and the install path is one
 * click away (the design constitution's C6, default-fold the uncommon).
 */
export function AccessSetupCard(props: {
  devices: Device[];
  onNotice: (sentence: string) => void;
}) {
  const installerRead = useInstaller();
  return (
    <details className="card access-setup">
      <summary>Install the device runtime</summary>
      <p className="hint">
        For a machine that is new or returning: install this file, then add the machine for its
        enrollment command.
      </p>
      {installerRead.state === "read" ? (
        <InstallerBlock
          installer={installerRead.installer}
          devices={props.devices}
          onNotice={props.onNotice}
        />
      ) : installerRead.state === "failed" ? (
        <section className="installer installer-strip" aria-label="Install the device runtime">
          <p className="hint installer-stale">
            The installer could not be read, so this page cannot offer the download or say which
            build it carries.{" "}
            <button type="button" className="mini" onClick={installerRead.retry}>
              Try the installer again
            </button>
          </p>
        </section>
      ) : (
        <p className="hint">Reading the installer…</p>
      )}
    </details>
  );
}
