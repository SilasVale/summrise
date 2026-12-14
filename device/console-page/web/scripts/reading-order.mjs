// The console's reading-order model: given the tab stops a page measured, it names the ones the
// tab order reaches in an order a person reading the screen would not.
//
// WHY THIS IS NOT "SORT BY TOP, THEN LEFT". The console's pages are two-column workspaces (a main
// record and an inspector, a catalogue and a run panel, a page body and a rail). The DOM reads one
// column to its end and then the other: that is a valid reading order under WCAG 2.4.3, because
// each column keeps its own sequence and the meaning survives. A row-major sort (top, then left)
// instead interleaves the columns and calls the DOM wrong for every control in the second column
// that sits above a control in the first - 41 false findings on the 2026-12-08 audit.
//
// SO THE MODEL IS A PARTIAL ORDER, NOT A TOTAL ONE:
//   * controls on ONE VISUAL LINE read left to right;
//   * controls in ONE COLUMN read top to bottom;
//   * controls in DIFFERENT COLUMNS have no order between them - which column is read first is
//     the page's choice.
// A finding is raised only when the tab order contradicts one of those two relations.

const TOLERANCE = 8; // px: a control a hair below another still counts as "above" it

const overlap = (aStart, aSize, bStart, bSize) =>
  Math.max(0, Math.min(aStart + aSize, bStart + bSize) - Math.max(aStart, bStart));

const centre = (start, size) => start + size / 2;

/** Two boxes share a column when their horizontal spans substantially overlap. */
const sameColumn = (a, b) =>
  overlap(a.left, a.width, b.left, b.width) >= 0.5 * Math.min(a.width, b.width);

/** Two boxes sit on one visual line when their vertical spans substantially overlap. */
const oneVisualLine = (a, b) =>
  overlap(a.top, a.height, b.top, b.height) >= 0.5 * Math.min(a.height, b.height);

/**
 * Are two stops on the same line, so that reading them left to right is the only order?
 *
 * A line is a line of a layout, not a horizontal band across the whole page: two controls 400 px
 * apart in different columns can share a vertical band and still belong to different lines. The
 * page therefore tags every stop with the layout container that owns it (`layout.id`) and says
 * whether that container draws one line; a table row is the same idea for cells.
 */
const sameLine = (a, b) => {
  if (a.table !== null && b.table !== null) {
    if (a.table.row !== b.table.row) return false;
    if (a.table.cell === b.table.cell) return true;
    // A table row usually draws its cells on one line, but the token list reflows a row into a
    // grid card at a narrow sheet (name, scope/tools, actions, dates). Two cells of one row can
    // then sit on different visual lines; measure before calling them one.
    return (
      oneVisualLine(a, b) ||
      Math.abs(centre(a.top, a.height) - centre(b.top, b.height)) <= 16
    );
  }
  if (a.layout === null || b.layout === null || a.layout.id !== b.layout.id) return false;
  // A wrapped container is several lines: its children are ordered by the column rule instead.
  return a.layout.oneLine;
};

/**
 * The tab-order inversions a page shows.
 *
 * @param {Array<{
 *   selector: string,
 *   name: string,
 *   top: number, left: number, width: number, height: number,
 *   layout: ?{ id: number, oneLine: boolean },
 *   table: ?{ row: number, cell: ?number }
 * }>} stops the tabbable leaves in tab order (positive tabindex first, then DOM order)
 * @returns {Array<{ selector: string, name: string, comparedWith: string, detail: string }>}
 *   one entry per stop whose tab position contradicts the visual order
 */
export function focusOrderInversions(stops) {
  const inversions = [];
  const seen = new Set();
  for (let later = 1; later < stops.length; later += 1) {
    const b = stops[later];
    for (let earlier = 0; earlier < later; earlier += 1) {
      const a = stops[earlier];
      let detail = null;
      if (sameLine(a, b)) {
        if (b.left + TOLERANCE < a.left) {
          detail =
            `tab order reaches "${b.name}" after "${a.name}" but it reads left of it ` +
            `on the same line`;
        }
      } else if (sameColumn(a, b) && b.top + b.height <= a.top + TOLERANCE) {
        detail =
          `tab order reaches "${b.name}" after "${a.name}" but it reads above it ` +
          `in the same column`;
      }
      if (detail !== null) {
        if (!seen.has(b.selector)) {
          seen.add(b.selector);
          inversions.push({ selector: b.selector, name: b.name, comparedWith: a.name, detail });
        }
        break;
      }
    }
  }
  return inversions;
}
