/** 390 carrier for the same artifact content: a bottom sheet, not a permanent occlusion. */
import type { ReactNode } from "react";
import { ArtifactBody } from "./ArtifactPane";
import type { OpsArtifact } from "./opsTypes";

export function ArtifactSheet({
  artifact,
  open,
  onClose,
  viewport,
  anchor,
  picker
}: {
  artifact?: OpsArtifact;
  open?: boolean;
  onClose?: () => void;
  /** M1 flag-only slots; absent keeps the legacy sheet tree unchanged. */
  viewport?: ReactNode;
  anchor?: ReactNode;
  /** Stage B target picker slot; absent keeps the legacy tree unchanged. */
  picker?: ReactNode;
}) {
  return (
    <div className="ops-artifact-sheet" data-open={open ? "true" : "false"} hidden={!open}>
      <div className="ops-sheet-inner" role="dialog" aria-label="Artifacts">
        <div className="ops-sheet-grip" aria-hidden="true" />
        <button type="button" className="ops-sheet-close" onClick={() => onClose?.()}>Close</button>
        {viewport}
        {picker}
        <ArtifactBody artifact={artifact} />
        {anchor}
      </div>
    </div>
  );
}
