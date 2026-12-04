/** 390 carrier for the same artifact content: a bottom sheet, not a permanent occlusion. */
import { ArtifactBody } from "./ArtifactPane";
import type { OpsArtifact } from "./opsTypes";

export function ArtifactSheet({
  artifact,
  open,
  onClose
}: {
  artifact?: OpsArtifact;
  open?: boolean;
  onClose?: () => void;
}) {
  return (
    <div className="ops-artifact-sheet" data-open={open ? "true" : "false"} hidden={!open}>
      <div className="ops-sheet-inner" role="dialog" aria-label="Artifacts">
        <div className="ops-sheet-grip" aria-hidden="true" />
        <button type="button" className="ops-sheet-close" onClick={() => onClose?.()}>Close</button>
        <ArtifactBody artifact={artifact} />
      </div>
    </div>
  );
}
