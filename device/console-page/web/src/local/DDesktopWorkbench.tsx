/**
 * 2.2.14 desktop AI workbench (A multi-task, B single-task, C failure/disconnect/idle).
 *
 * Same chrome as the existing D workbench (topbar + 68px labelled rail); the AI body is the new
 * read-only observation layout: the 320px operations sidebar (`DDesktopOps`) and the stage with
 * its main Run window, execution film, live strip and task-window Dock (`DDesktopStage`). The
 * operator observes and switches views only: no pause/resume, approval, takeover, end, retry or
 * cancel control is rendered here, and the AI is automatic.
 *
 * Inline pages (本机 / 群组 / 接入与策略) keep rendering through `DWorkbench`'s `pageContent` branch;
 * `LocalApp` chooses this component only for the AI workbench body.
 */
import { DTopbar, DRail } from "./DWorkbench";
import { DDesktopOps } from "./DDesktopOps";
import { DDesktopStage } from "./DDesktopStage";
import type { DDesktopProps } from "./dDesktopTypes";

export function DDesktopWorkbench(props: DDesktopProps) {
  return (
    <>
      <DTopbar {...props} desktopStatus={props.desktopStatus} />
      <div className="body dx-body" data-lf-body="true" data-lf-desktop="true">
        <DRail {...props} />
        <DDesktopOps {...props} />
        <DDesktopStage {...props} />
      </div>
    </>
  );
}
