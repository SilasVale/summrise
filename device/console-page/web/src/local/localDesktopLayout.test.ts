import { describe, expect, it } from "vitest";
import type { AiWindowKind } from "./localAiModel";
import { dTileWindows, type DesktopBox } from "./localDesktopLayout";

const MARGIN = 20;
const BOTTOM = 84;
const GAP = 14;

function assertTiles(
  tiles: Partial<Record<AiWindowKind, DesktopBox>>,
  kinds: readonly AiWindowKind[],
  stageW: number,
  stageH: number
): void {
  const boxes = kinds.map((kind) => {
    const box = tiles[kind];
    expect(box, `${kind} has a tile`).toBeDefined();
    return { kind, ...box! };
  });
  for (const box of boxes) {
    expect(box.x, `${box.kind} left margin`).toBeGreaterThanOrEqual(MARGIN);
    expect(box.y, `${box.kind} top margin`).toBeGreaterThanOrEqual(MARGIN);
    expect(box.x + box.w, `${box.kind} right edge`).toBeLessThanOrEqual(stageW - MARGIN);
    expect(box.y + box.h, `${box.kind} bottom edge`).toBeLessThanOrEqual(stageH - BOTTOM);
    expect(box.w, `${box.kind} readable width`).toBeGreaterThanOrEqual(320);
    expect(box.h, `${box.kind} readable height`).toBeGreaterThanOrEqual(160);
  }
  for (let a = 0; a < boxes.length; a += 1) {
    for (let b = a + 1; b < boxes.length; b += 1) {
      const left = boxes[a]!;
      const right = boxes[b]!;
      const overlapX = Math.min(left.x + left.w, right.x + right.w) - Math.max(left.x, right.x);
      const overlapY = Math.min(left.y + left.h, right.y + right.h) - Math.max(left.y, right.y);
      expect(overlapX > 0 && overlapY > 0, `${left.kind} overlaps ${right.kind}`).toBe(false);
    }
  }
}

describe("dTileWindows", () => {
  it("keeps the accepted single-window and Browser + Terminal CSS layouts", () => {
    expect(dTileWindows(["files"], 2133, 1200)).toEqual({});
    expect(dTileWindows(["browser", "terminal"], 2133, 1200)).toEqual({});
    expect(dTileWindows(["browser", "terminal"], 1190, 770)).toEqual({});
  });

  it("stacks Browser over a full-width Terminal on a medium stage, and leaves the narrow deck to CSS", () => {
    const kinds: AiWindowKind[] = ["browser", "terminal"];
    const medium = dTileWindows(kinds, 800, 680);
    assertTiles(medium, kinds, 800, 680);
    expect(medium.browser!.w).toBe(760);
    expect(medium.terminal!.w).toBe(760);
    expect(medium.browser!.y + medium.browser!.h + 14).toBe(medium.terminal!.y);
    expect(medium.terminal!.y + medium.terminal!.h).toBe(680 - 84);
    expect(dTileWindows(kinds, 700, 438)).toEqual({});
  });

  it("keeps the CSS fallback when the stage is too narrow or too short to tile", () => {
    expect(dTileWindows(["files", "runs", "terminal"], 700, 600)).toEqual({});
    expect(dTileWindows(["files", "runs", "terminal"], 1190, 360)).toEqual({});
    expect(dTileWindows(["files", "runs"], 0, 0)).toEqual({});
  });

  it("tiles Files, Runs and Terminal into three full-height columns on a wide stage", () => {
    const kinds: AiWindowKind[] = ["files", "runs", "terminal"];
    const tiles = dTileWindows(kinds, 2133, 1200);
    assertTiles(tiles, kinds, 2133, 1200);
    const files = tiles.files!;
    const runs = tiles.runs!;
    const terminal = tiles.terminal!;
    expect(terminal.x).toBeGreaterThan(runs.x);
    expect(terminal.x).toBeGreaterThan(files.x);
    expect(terminal.w).toBe(480);
    expect(terminal.h).toBe(files.h);
    expect(files.w).toBeGreaterThanOrEqual(650);
    expect(runs.w).toBe(files.w);
    expect(files.x).toBe(MARGIN);
  });

  it("stacks Files and Runs left of a full-height Terminal on a 1600-wide page stage", () => {
    const kinds: AiWindowKind[] = ["files", "runs", "terminal"];
    const tiles = dTileWindows(kinds, 1190, 770);
    assertTiles(tiles, kinds, 1190, 770);
    const files = tiles.files!;
    const runs = tiles.runs!;
    const terminal = tiles.terminal!;
    expect(files.x).toBe(MARGIN);
    expect(runs.x).toBe(MARGIN);
    expect(runs.y).toBeGreaterThan(files.y + files.h);
    expect(runs.h).toBe(files.h);
    expect(terminal.x).toBeGreaterThan(files.x + files.w);
    expect(terminal.y).toBe(MARGIN);
    expect(terminal.h).toBe(files.h + GAP + runs.h);
    expect(terminal.w).toBeGreaterThanOrEqual(380);
  });

  it("puts two Files/Runs windows side by side instead of in the same CSS box", () => {
    const kinds: AiWindowKind[] = ["files", "runs"];
    const tiles = dTileWindows(kinds, 1190, 770);
    assertTiles(tiles, kinds, 1190, 770);
    expect(tiles.files!.w).toBe(tiles.runs!.w);
    expect(tiles.runs!.x).toBeGreaterThan(tiles.files!.x + tiles.files!.w);
  });

  it("gives Files and Terminal meaningful columns when no Runs window is open", () => {
    const kinds: AiWindowKind[] = ["files", "terminal"];
    const tiles = dTileWindows(kinds, 2093, 1200);
    assertTiles(tiles, kinds, 2093, 1200);
    expect(tiles.terminal!.w).toBe(520);
    expect(tiles.files!.w).toBeGreaterThanOrEqual(1500);
  });

  it("tiles three non-terminal windows into columns, or a 2-column grid when columns get thin", () => {
    const kinds: AiWindowKind[] = ["browser", "files", "runs"];
    const wide = dTileWindows(kinds, 1190, 770);
    assertTiles(wide, kinds, 1190, 770);
    expect(wide.runs!.y).toBe(wide.browser!.y);

    const narrow = dTileWindows(kinds, 940, 770);
    assertTiles(narrow, kinds, 940, 770);
    expect(narrow.files!.x).toBeGreaterThan(narrow.browser!.x);
    expect(narrow.runs!.y).toBeGreaterThan(narrow.browser!.y);
    expect(narrow.runs!.w).toBe(narrow.browser!.w + GAP + narrow.files!.w);
  });

  it("keeps four or more windows non-overlapping without starving the Terminal", () => {
    const kinds: AiWindowKind[] = ["browser", "files", "runs", "terminal"];
    const tiles = dTileWindows(kinds, 2093, 1200);
    assertTiles(tiles, kinds, 2093, 1200);
    expect(tiles.terminal!.x + tiles.terminal!.w).toBe(2093 - MARGIN);
    expect(tiles.terminal!.h).toBe(1200 - MARGIN - BOTTOM);

    const five: AiWindowKind[] = ["browser", "files", "runs", "screen", "terminal"];
    const fiveTiles = dTileWindows(five, 2093, 1200);
    assertTiles(fiveTiles, five, 2093, 1200);
    expect(fiveTiles.terminal!.x + fiveTiles.terminal!.w).toBe(2093 - MARGIN);
  });

  it("uses a spanning last row for a four-window grid without a Terminal", () => {
    const kinds: AiWindowKind[] = ["browser", "files", "runs", "screen"];
    const tiles = dTileWindows(kinds, 1190, 770);
    assertTiles(tiles, kinds, 1190, 770);
    expect(tiles.runs!.y).toBeGreaterThan(tiles.browser!.y);
    expect(tiles.screen!.y).toBeGreaterThan(tiles.browser!.y);
    expect(tiles.runs!.w).toBe(tiles.screen!.w);
  });
});
