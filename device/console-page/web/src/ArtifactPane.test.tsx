import { describe, expect, it } from "vitest";
import { render } from "@testing-library/react";
import { ArtifactBody } from "./ArtifactPane";
import type { OpsArtifact } from "./opsTypes";

const KINDS: readonly OpsArtifact["kind"][] = ["viewport", "screenshot", "terminal", "diff", "log", "frame"];
const LABELS = ["Live view", "Screenshot", "Terminal", "File change", "Log", "Frame"];

describe("ArtifactBody", () => {
  it("names each artifact kind in the operator's words, never the wire enum", () => {
    KINDS.forEach((kind, index) => {
      const { container, unmount } = render(<ArtifactBody artifact={{ id: "a1", kind, title: "t" }} />);
      const kicker = container.querySelector(".ops-artifact-kicker") as HTMLElement;
      expect(kicker.textContent).toBe(LABELS[index]);
      expect(kicker.textContent).not.toBe(kind.toUpperCase());
      unmount();
    });
  });

  it("keeps the frame number when the artifact has one", () => {
    const artifact: OpsArtifact = {
      id: "a:hf1", kind: "frame", title: "Screenshot · page",
      frame: { kind: "capture", id: "hf1", seq: 4, ts_ms: 1 }
    };
    const { container } = render(<ArtifactBody artifact={artifact} />);
    expect(container.querySelector(".ops-artifact-kicker")?.textContent).toBe("Frame / frame 4");
  });
});
