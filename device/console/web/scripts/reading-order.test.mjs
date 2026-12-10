// The reading-order model's own tests: the geometry judgments that decide whether a tab order
// finding is real. They run on rectangles, not on a page, because the model is a pure function of
// what the page measured.
import { describe, expect, it } from 'vitest';
import { focusOrderInversions } from './reading-order.mjs';

/** One measured tab stop; `box` is [top, left, width, height] in document coordinates. */
const stop = (name, [top, left, width, height], extra = {}) => ({
  selector: `#${name.replace(/\s+/g, '-')}`,
  name,
  top,
  left,
  width,
  height,
  layout: null,
  table: null,
  ...extra
});

const names = (inversions) => inversions.map((entry) => entry.name);

describe('focusOrderInversions', () => {
  it('does not order one column against the other on a two-column page', () => {
    // The aside (right column) is reached before the main column's first control, and its last
    // control is higher on screen than the main column's first: row-major reading would call that
    // an inversion. The columns are independent streams, so it is not one.
    const stops = [
      stop('aside top', [100, 400, 200, 32]),
      stop('aside bottom', [300, 400, 200, 32]),
      stop('main top', [120, 0, 400, 32]),
      stop('main bottom', [320, 0, 400, 32])
    ];
    expect(focusOrderInversions(stops)).toEqual([]);
  });

  it('does not order one column against the other when the DOM reads the columns the other way', () => {
    // Same page, main column first: the two orders are both column-major, and either is a valid
    // reading order. Which column is read first is the page's choice, not a defect.
    const stops = [
      stop('main top', [120, 0, 400, 32]),
      stop('main bottom', [320, 0, 400, 32]),
      stop('aside top', [100, 400, 200, 32]),
      stop('aside bottom', [300, 400, 200, 32])
    ];
    expect(focusOrderInversions(stops)).toEqual([]);
  });

  it('reads wrapped text top to bottom, not left to right across the wrap', () => {
    // A long label wraps: the second line's control starts at the left margin, under a first-line
    // control that sits far right. Merging the two lines would sort the second-line control first.
    const stops = [
      stop('first line', [100, 300, 120, 32]),
      stop('second line', [140, 0, 320, 32]),
      stop('third line', [180, 0, 220, 32])
    ];
    expect(focusOrderInversions(stops)).toEqual([]);
  });

  it('keeps a wrapped inline form one line per visual row', () => {
    // A form row wraps into two rows: [timeout] on the first, [submit] under it at the left. The
    // submit is not "left of" the timeout: it is on the next line.
    const stops = [
      stop('timeout (ms)', [1294, 1133, 98, 32]),
      stop('test', [1334, 961, 51, 32])
    ];
    expect(focusOrderInversions(stops)).toEqual([]);
  });

  it('still fails a control reached before one above it in the same column', () => {
    const stops = [
      stop('lower', [300, 0, 300, 32]),
      stop('upper', [100, 0, 300, 32])
    ];
    const inversions = focusOrderInversions(stops);
    expect(names(inversions)).toEqual(['upper']);
    expect(inversions[0].detail).toContain('above');
    expect(inversions[0].detail).toContain('lower');
  });

  it('still fails a control reached before one left of it on the same line', () => {
    const row = { id: 7, oneLine: true };
    const stops = [
      stop('right', [100, 300, 100, 32], { layout: row }),
      stop('left', [100, 0, 100, 32], { layout: row })
    ];
    const inversions = focusOrderInversions(stops);
    expect(names(inversions)).toEqual(['left']);
    expect(inversions[0].detail).toContain('left of');
  });

  it('reads a table row left to right across its cells', () => {
    const stops = [
      stop('cell right', [100, 300, 100, 32], { table: { row: 1, cell: 2 } }),
      stop('cell left', [100, 0, 100, 32], { table: { row: 1, cell: 1 } })
    ];
    expect(names(focusOrderInversions(stops))).toEqual(['cell left']);
  });

  it('measures a reflowed table row instead of calling its cells one line', () => {
    // One <tr>, but at a narrow sheet its cells stack: the name is drawn above the actions. The
    // tab order reaching the actions first is an inversion - and the detail must say "above",
    // not "left of": the cells are not one line just because they are one row.
    const stops = [
      stop('cell actions', [200, 0, 100, 32], { table: { row: 1, cell: 3 } }),
      stop('cell name', [100, 0, 100, 32], { table: { row: 1, cell: 1 } })
    ];
    const inversions = focusOrderInversions(stops);
    expect(names(inversions)).toEqual(['cell name']);
    expect(inversions[0].detail).toContain('above');
  });
});
