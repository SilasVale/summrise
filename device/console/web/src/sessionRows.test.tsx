// The session picker at 371+ rows: one poll that changed nothing must not rebuild the list.
//
// Two properties carry that, and each is measured here in its own terms:
// - reconcileSessionRows keeps the previous entry objects when id+revision are unchanged, so a
//   full-list answer (new objects every poll) still hands React the same rows;
// - SessionPicker memoizes a row, so a parent re-render (the poll toggles `listing` twice) with the
//   same row props does not run the row's render at all.
//
// A row render is counted without a test-only hook: `kind` is read exactly once per rendered row,
// through a getter on the entry, so the number of getter reads IS the number of row renders.
import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { SessionListEntry } from "./sessionActivity";
import { reconcileSessionRows, SessionPicker, sessionRowRev } from "./sessionRows";

function entry(id: string, startedAtMs: number, kind = "pty"): SessionListEntry {
  return { id, kind, started_at_ms: startedAtMs };
}

/** An entry whose `kind` read is counted: one read per row render, none when React bails out. */
function counted(id: string, startedAtMs: number, reads: Map<string, number>, kind = "pty"): SessionListEntry {
  return {
    get id() {
      return id;
    },
    get kind() {
      reads.set(id, (reads.get(id) ?? 0) + 1);
      return kind;
    },
    get started_at_ms() {
      return startedAtMs;
    }
  };
}

function total(reads: Map<string, number>): number {
  let sum = 0;
  for (const count of reads.values()) sum += count;
  return sum;
}

describe("reconcileSessionRows", () => {
  it("keeps the whole array when a poll repeats the list", () => {
    const first = [entry("a", 1), entry("b", 2)];
    // A full-list answer is new objects with the same content.
    const second = first.map((row) => ({ ...row }));
    const rows = reconcileSessionRows(first, second);
    expect(rows).toBe(first);
    expect(rows[0]).toBe(first[0]);
    expect(rows[1]).toBe(first[1]);
  });

  it("rebuilds only the row whose revision changed", () => {
    const first = [entry("a", 1), entry("b", 2), entry("c", 3)];
    const rows = reconcileSessionRows(first, [entry("a", 1), entry("b", 20), entry("c", 3)]);
    expect(rows).not.toBe(first);
    expect(rows[0]).toBe(first[0]);
    expect(rows[1]).not.toBe(first[1]);
    expect(rows[1].started_at_ms).toBe(20);
    expect(rows[2]).toBe(first[2]);
  });

  it("keeps the next list's order and drops removed rows", () => {
    const first = [entry("a", 1), entry("b", 2), entry("c", 3)];
    const rows = reconcileSessionRows(first, [entry("c", 3), entry("a", 1)]);
    expect(rows.map((row) => row.id)).toEqual(["c", "a"]);
    expect(rows[0]).toBe(first[2]);
    expect(rows[1]).toBe(first[0]);
  });

  it("treats a changed kind as a new revision", () => {
    const first = [entry("a", 1, "pty")];
    const rows = reconcileSessionRows(first, [entry("a", 1, "ssh")]);
    expect(rows[0]).not.toBe(first[0]);
    expect(sessionRowRev(first[0])).not.toBe(sessionRowRev(rows[0]));
  });

  it("leaves a list with a new session for React to draw", () => {
    const first = [entry("a", 1)];
    const rows = reconcileSessionRows(first, [entry("a", 1), entry("b", 2)]);
    expect(rows).not.toBe(first);
    expect(rows[0]).toBe(first[0]);
    expect(rows[1]).toEqual(entry("b", 2));
  });
});

describe("SessionPicker", () => {
  it("does not render a row again when the poll returns the same list", () => {
    const reads = new Map<string, number>();
    const onAttach = () => {};
    const rows = [counted("a", 1, reads), counted("b", 2, reads), counted("c", 3, reads)];
    const { rerender } = render(<SessionPicker entries={rows} onAttach={onAttach} />);
    expect(total(reads)).toBe(3);
    expect(screen.getAllByRole("button", { name: "Attach" })).toHaveLength(3);
    reads.clear();
    // The poll hands over a new array of the same rows: the parent renders, the rows do not.
    rerender(<SessionPicker entries={[...rows]} onAttach={onAttach} />);
    expect(total(reads)).toBe(0);
  });

  it("renders exactly the row that changed", () => {
    const reads = new Map<string, number>();
    const onAttach = () => {};
    const rows = [counted("a", 1, reads), counted("b", 2, reads), counted("c", 3, reads)];
    const { rerender } = render(<SessionPicker entries={rows} onAttach={onAttach} />);
    reads.clear();
    const changed = counted("b", 2, reads, "ssh");
    rerender(<SessionPicker entries={[rows[0], changed, rows[2]]} onAttach={onAttach} />);
    expect([...reads.keys()]).toEqual(["b"]);
    expect(screen.getByText("ssh")).toBeInTheDocument();
    expect(screen.getAllByRole("button", { name: "Attach" })).toHaveLength(3);
  });

  it("keeps the modal's age line and refuses to render it without a start time", () => {
    const rows: SessionListEntry[] = [{ id: "a", kind: "pty" }, entry("b", Date.now() - 60_000)];
    render(<SessionPicker entries={rows} onAttach={() => {}} showAge />);
    expect(screen.getAllByText(/^opened /)).toHaveLength(1);
  });
});

describe("371-row poll harness", () => {
  const ROWS = 371;
  const POLLS = 5;

  /** The device's answer for row n: plain data, as it arrives from the list call. */
  function corpus(): SessionListEntry[] {
    return Array.from({ length: ROWS }, (_, index) => entry(`session-${index}`, 1_000 + index));
  }

  /** A full-list answer: new objects with the same content, on every poll. */
  function pollAnswer(reads: Map<string, number>): SessionListEntry[] {
    return corpus().map((row) => counted(row.id, row.started_at_ms ?? 0, reads, row.kind));
  }

  /** Today's markup with no memo: every poll with fresh objects redraws every row. */
  function PlainPicker({ entries }: { entries: readonly SessionListEntry[] }) {
    return (
      <ul className="picker">
        {entries.map((row) => (
          <li key={row.id}>
            <span className="mono">{row.kind}</span>
            <span className="mono muted">{row.id}</span>
            <button type="button" className="mini">
              Attach
            </button>
          </li>
        ))}
      </ul>
    );
  }

  it("counts the 371-row renders a repeated poll costs before and after reconciliation", () => {
    const onAttach = () => {};
    const base = corpus();

    // BEFORE: no reconciliation, no memo. Every poll hands over new objects, so every row renders.
    const plainReads = new Map<string, number>();
    const plainRows = base.map((row) => counted(row.id, row.started_at_ms ?? 0, plainReads, row.kind));
    const plain = render(<PlainPicker entries={plainRows} />);
    plainReads.clear();
    for (let poll = 0; poll < POLLS; poll += 1) {
      plain.rerender(<PlainPicker entries={pollAnswer(plainReads)} />);
    }
    const before = total(plainReads);
    expect(before).toBe(ROWS * POLLS);

    // AFTER: reconcile by id+revision, then the memoized picker.
    const reads = new Map<string, number>();
    const first = base.map((row) => counted(row.id, row.started_at_ms ?? 0, reads, row.kind));
    let rows = first;
    const picker = render(<SessionPicker entries={rows} onAttach={onAttach} />);
    const perPoll: number[] = [];
    for (let poll = 0; poll < POLLS; poll += 1) {
      rows = reconcileSessionRows(rows, pollAnswer(reads));
      reads.clear();
      picker.rerender(<SessionPicker entries={rows} onAttach={onAttach} />);
      perPoll.push(total(reads));
    }

    // The win is structural, not a timing accident: every unchanged poll reconciled to the same
    // array AND rendered no row at all.
    expect(rows).toBe(first);
    expect(perPoll).toEqual(Array.from({ length: POLLS }, () => 0));

    // One changed row: exactly one row object is new, and exactly one row renders.
    const changed = pollAnswer(reads);
    const changedReads = counted("session-7", 9_007, reads, "ssh");
    changed[7] = changedReads;
    rows = reconcileSessionRows(rows, changed);
    expect(rows.filter((row, index) => row !== first[index])).toHaveLength(1);
    reads.clear();
    picker.rerender(<SessionPicker entries={rows} onAttach={onAttach} />);
    expect(total(reads)).toBe(1);
    expect(screen.getByText("ssh")).toBeInTheDocument();

    console.log(
      `371 rows x ${POLLS} polls: before ${before} row renders, after ${perPoll.reduce((a, b) => a + b, 0)} (unchanged) + 1 (one changed row)`
    );
  });
});
