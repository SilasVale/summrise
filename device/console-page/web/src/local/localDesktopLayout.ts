/**
 * Automatic desktop tiling for an active AI task's local operation windows.
 *
 * The CSS defaults remain the single-window layout and the accepted Browser + Terminal pair.
 * Files, Runs and additional operation windows used to share the same left-hand default box, so
 * opening more than one of them stacked them almost completely on top of each other. A local
 * task with any other multi-window set now gets an automatic tile; manual drag/resize still
 * wins because the desktop only uses these boxes while a window has no explicit box or offset.
 *
 * Layout rules (stage coordinates, bottom margin keeps the Dock and stage caption clear):
 *  - every tile stays inside `[margin, stage - margin]` and tiles never overlap;
 *  - a terminal gets a right-hand column of useful width; with Files/Runs it is paired with
 *    them side by side on very wide stages, and otherwise the other two are stacked in the
 *    left column so all three stay readable;
 *  - Browser + Terminal keeps the accepted CSS placement on a roomy stage; at a narrower
 *    stage width it stacks Browser above a full-width Terminal so the observed page gets the
 *    whole row instead of a cropped sliver, and on a short narrow stage CSS handles the deck;
 *  - two non-terminal windows sit side by side; three sit in equal columns when each is wide
 *    enough, otherwise a 2-column grid; four or more use a 2-column grid (last odd cell spans);
 *  - narrow stages without room for at least 320 px columns keep the CSS defaults, which the
 *    existing responsive rules handle.
 */
import type { AiWindowKind } from "./localAiModel";

export type DesktopBox = { x: number; y: number; w: number; h: number };
export type DesktopTileLayout = Partial<Record<AiWindowKind, DesktopBox>>;

/** Left-to-right order for tiled windows; Terminal stays on the right as the observation window. */
const TILE_ORDER: readonly AiWindowKind[] = ["browser", "files", "runs", "screen", "terminal"];
const MARGIN = 20;
const TOP = 20;
const BOTTOM = 84;
const GAP = 14;
const MIN_COL = 320;
const TERMINAL_MIN_W = 380;
const TERMINAL_MAX_W = 520;
/** Available width at which Files/Runs/Terminal can be three full-height columns at >= 650 px. */
const WIDE_THREE_COLUMNS = 1900;

function clamp(value: number, min: number, max: number): number {
  return Math.min(Math.max(value, min), max);
}

/**
 * One automatic box per visible window kind, or `{}` when the current window set should keep
 * the CSS layout (single window, the accepted Browser + Terminal pair, or a stage too narrow).
 */
export function dTileWindows(
  kinds: readonly AiWindowKind[],
  stageW: number,
  stageH: number
): DesktopTileLayout {
  const wanted = new Set<AiWindowKind>();
  for (const kind of kinds) if (TILE_ORDER.includes(kind)) wanted.add(kind);
  const order = TILE_ORDER.filter((kind) => wanted.has(kind));
  if (order.length < 2) return {};

  const width = Math.round(stageW);
  const height = Math.round(stageH);
  const availW = width - 2 * MARGIN;
  const availH = height - TOP - BOTTOM;

  const out: DesktopTileLayout = {};
  const put = (kind: AiWindowKind, x: number, y: number, w: number, h: number): void => {
    out[kind] = { x: Math.round(x), y: Math.round(y), w: Math.round(w), h: Math.round(h) };
  };

  // The accepted Browser + Terminal pair: roomy stages keep the floating CSS composition. On a
  // narrower stage, stack the Browser over a full-width Terminal; if the stacked narrow page has
  // no room for both, leave the CSS narrow deck (terminal above the browser) in charge.
  if (order.length === 2 && wanted.has("browser") && wanted.has("terminal")) {
    if (width >= 1150 || height < 520 || availW < 420 || availH < 360) return {};
    const termH = clamp(Math.round(availH * 0.3), 160, 190);
    const browserH = availH - GAP - termH;
    put("browser", MARGIN, TOP, availW, browserH);
    put("terminal", MARGIN, TOP + browserH + GAP, availW, termH);
    return out;
  }

  if (availW < 760 || availH < 320) return {};

  /** Fill `w x h` with a 2-column grid; a lone window or an odd last row spans the full width. */
  const grid = (items: readonly AiWindowKind[], x: number, y: number, w: number, h: number): void => {
    const cols = items.length === 1 ? 1 : 2;
    const rows = Math.ceil(items.length / cols);
    const cellW = cols === 1 ? w : (w - GAP) / 2;
    const cellH = (h - (rows - 1) * GAP) / rows;
    for (let index = 0; index < items.length; index += 1) {
      const row = Math.floor(index / cols);
      const col = index % cols;
      const rowCount = Math.min(cols, items.length - row * cols);
      const fullRow = rowCount === 1;
      put(
        items[index]!,
        x + (fullRow ? 0 : col * (cellW + GAP)),
        y + row * (cellH + GAP),
        fullRow ? w : cellW,
        cellH
      );
    }
  };

  const terminalW = (fraction: number, min: number, max: number): number =>
    clamp(Math.round(availW * fraction), min, max);

  if (order.length === 2) {
    if (wanted.has("terminal")) {
      const termW = terminalW(0.32, TERMINAL_MIN_W, TERMINAL_MAX_W);
      const leftKind = order.find((kind) => kind !== "terminal")!;
      const leftW = availW - GAP - termW;
      put(leftKind, MARGIN, TOP, leftW, availH);
      put("terminal", MARGIN + leftW + GAP, TOP, termW, availH);
    } else {
      const colW = (availW - GAP) / 2;
      put(order[0]!, MARGIN, TOP, colW, availH);
      put(order[1]!, MARGIN + colW + GAP, TOP, colW, availH);
    }
    return out;
  }

  if (order.length === 3) {
    const hasTerminal = wanted.has("terminal");
    if (!hasTerminal) {
      const colW = (availW - 2 * GAP) / 3;
      if (colW >= MIN_COL) {
        order.forEach((kind, index) => put(kind, MARGIN + index * (colW + GAP), TOP, colW, availH));
      } else {
        grid(order, MARGIN, TOP, availW, availH);
      }
      return out;
    }

    const termW = terminalW(0.27, 400, 480);
    const leftW = availW - GAP - termW;
    const others = order.filter((kind) => kind !== "terminal");
    if (availW >= WIDE_THREE_COLUMNS) {
      // Three full-height columns: Files and Runs each keep a readable editor/list width.
      const colW = (leftW - GAP) / 2;
      put(others[0]!, MARGIN, TOP, colW, availH);
      put(others[1]!, MARGIN + colW + GAP, TOP, colW, availH);
      put("terminal", MARGIN + leftW + GAP, TOP, termW, availH);
    } else {
      // Stack the two observation/auxiliary windows; give the terminal the full height.
      const rowH = (availH - GAP) / 2;
      put(others[0]!, MARGIN, TOP, leftW, rowH);
      put(others[1]!, MARGIN, TOP + rowH + GAP, leftW, rowH);
      put("terminal", MARGIN + leftW + GAP, TOP, termW, availH);
    }
    return out;
  }

  // Four or more visible windows.
  if (wanted.has("terminal")) {
    const termW = terminalW(0.25, 360, 480);
    const leftW = availW - GAP - termW;
    if (leftW < 2 * MIN_COL + GAP) return {};
    const others = order.filter((kind) => kind !== "terminal");
    grid(others, MARGIN, TOP, leftW, availH);
    put("terminal", MARGIN + leftW + GAP, TOP, termW, availH);
  } else {
    grid(order, MARGIN, TOP, availW, availH);
  }
  return out;
}
