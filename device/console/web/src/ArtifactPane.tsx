/**
 * The only place payloads are shown. Cards carry links and a thumbnail summary; the pane carries
 * viewport / screenshot / diff / log artifacts. One kind at a time, with a frame number when known.
 */
import type { ReactNode } from "react";
import type { OpsArtifact } from "./opsTypes";

export function ArtifactBody({ artifact }: { artifact?: OpsArtifact }) {
  if (!artifact) {
    return <p className="ops-artifact-empty">No artifact selected.</p>;
  }
  return (
    <div className="ops-artifact-body" data-artifact-kind={artifact.kind} data-artifact-id={artifact.id}>
      <p className="ops-artifact-kicker">{artifact.kind.toUpperCase()}{artifact.frame ? ` / FRAME ${artifact.frame.seq ?? artifact.frame.id}` : ""}</p>
      <h3 className="ops-artifact-title">{artifact.title}</h3>
      {artifact.summary && <p className="ops-artifact-summary">{artifact.summary}</p>}
      {artifact.kind === "diff" && (artifact.inserted != null || artifact.deleted != null) && (
        <p className="ops-artifact-diffstat" data-added={artifact.inserted ?? 0} data-removed={artifact.deleted ?? 0}>
          +{artifact.inserted ?? 0} −{artifact.deleted ?? 0}
        </p>
      )}
      {artifact.href && <a className="ops-artifact-open" href={artifact.href}>Open full artifact</a>}
    </div>
  );
}

export function ArtifactPane({
  artifact, viewport, anchor, picker
}: {
  artifact?: OpsArtifact;
  /** M1 flag-only slots. Absent means the legacy pane tree is rendered byte-for-byte. */
  viewport?: ReactNode;
  anchor?: ReactNode;
  /** Stage B target picker slot; absent keeps the legacy tree unchanged. */
  picker?: ReactNode;
}) {
  return (
    <aside className="ops-artifacts ops-artifact-pane" aria-label="Artifacts">
      <h2 className="ops-artifacts-heading">Artifacts</h2>
      {viewport}
      {picker}
      <ArtifactBody artifact={artifact} />
      {anchor}
    </aside>
  );
}
