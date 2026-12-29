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
import { act, fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi, beforeEach, afterEach } from "vitest";
import { resetLocaleForTest } from "./local/locale";

// The shared test setup pins the legacy suite to Chinese; these English assertions pin English.
beforeEach(() => {
  resetLocaleForTest("en");
});

afterEach(() => {
  resetLocaleForTest("en");
});
import type { SessionListEntry } from "./sessionActivity";
import { reconcileSessionRows, SessionPicker, sessionRowRev } from "./sessionRows";

function entry(id: string, startedAtMs: number, kind = "pty"): SessionListEntry {
  return { id, kind, started_at_ms: startedAtMs };
}

/** An entry whose `kind` read is counted: one read per row render, none when React bails out. */
function counted(
  id: string,
  startedAtMs: number,
  reads: Map<string, number>,
  kind = "pty",
  holder?: SessionListEntry["holder"]
): SessionListEntry {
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
    },
    ...(holder ? { holder } : {})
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

describe("session holder words", () => {
  const tokenNames = new Map([["token-1234", "gate-laptop"]]);

  it.each([
    {
      label: "token, named by the operator",
      holder: { kind: "token", token_id: "token-1234" },
      text: "owned by gate-laptop; only its owner can use it",
      clientOwned: true
    },
    {
      label: "token, unnamed",
      holder: { kind: "token", token_id: "tok-9" },
      text: "owned by tok-9; only its owner can use it",
      clientOwned: true
    },
    {
      label: "grant",
      holder: { kind: "grant" },
      text: "owned by a grant; only its owner can use it",
      clientOwned: true
    },
    {
      label: "mesh",
      holder: { kind: "mesh" },
      text: "owned by a paired machine; only its owner can use it",
      clientOwned: true
    },
    {
      label: "install",
      holder: { kind: "install" },
      text: "owned by the install door",
      clientOwned: false
    },
    {
      label: "console",
      holder: { kind: "console", token_id: "operator" },
      text: "owned by you",
      clientOwned: false
    },
    {
      label: "panel",
      holder: { kind: "panel" },
      text: "owned by the panel",
      clientOwned: false
    }
  ])("draws the holder in words for a $label session", ({ holder, text, clientOwned }) => {
    const rows: SessionListEntry[] = [{ id: "s1", kind: "pty", started_at_ms: 1_000, holder }];
    render(<SessionPicker entries={rows} onAttach={() => {}} tokenNames={tokenNames} />);
    const hint = screen.getByText(text);
    expect(hint).toBeInTheDocument();
    if (clientOwned) expect(hint).toHaveTextContent(/only its owner can use it/);
    else expect(hint).not.toHaveTextContent(/only its owner/);
    // The row stays attachable: the machine decides, and a manual attach names the refusal.
    expect(screen.getByRole("button", { name: "Attach" })).toBeEnabled();
  });

  it("draws nothing about a holder on an older device's row", () => {
    render(<SessionPicker entries={[entry("old", 1_000)]} onAttach={() => {}} />);
    expect(screen.queryByText(/owned by/)).not.toBeInTheDocument();
  });

  it("keeps Attach working for a client-held session", () => {
    const onAttach = vi.fn();
    const row: SessionListEntry = {
      id: "session-9",
      kind: "pty",
      started_at_ms: 1_234,
      holder: { kind: "mesh" }
    };
    render(<SessionPicker entries={[row]} onAttach={onAttach} tokenNames={tokenNames} />);
    const attach = screen.getByRole("button", { name: "Attach" });
    expect(attach).toBeEnabled();
    fireEvent.click(attach);
    expect(onAttach).toHaveBeenCalledWith("session-9", "pty", 1_234);
  });

  it("keeps the row memoized when the same token names are passed", () => {
    const reads = new Map<string, number>();
    const onAttach = () => {};
    const rows = [
      counted("a", 1, reads, "pty", { kind: "token", token_id: "token-1234" }),
      counted("b", 2, reads)
    ];
    const { rerender } = render(
      <SessionPicker entries={rows} onAttach={onAttach} tokenNames={tokenNames} />
    );
    expect(total(reads)).toBe(2);
    expect(screen.getByText("owned by gate-laptop; only its owner can use it")).toBeInTheDocument();
    reads.clear();
    // A poll hands over a new array of the same rows and the same names: no row renders.
    rerender(<SessionPicker entries={[...rows]} onAttach={onAttach} tokenNames={tokenNames} />);
    expect(total(reads)).toBe(0);
  });

  it("re-renders the rows when the operator renames a token", () => {
    const reads = new Map<string, number>();
    const onAttach = () => {};
    const rows = [counted("a", 1, reads, "pty", { kind: "token", token_id: "token-1234" })];
    const { rerender } = render(
      <SessionPicker entries={rows} onAttach={onAttach} tokenNames={tokenNames} />
    );
    reads.clear();
    rerender(
      <SessionPicker
        entries={rows}
        onAttach={onAttach}
        tokenNames={new Map([["token-1234", "laptop-renamed"]])}
      />
    );
    expect(total(reads)).toBe(1);
    expect(screen.getByText("owned by laptop-renamed; only its owner can use it")).toBeInTheDocument();
  });

  it("passes the token names through the windowed picker too", () => {
    const rows = longCorpus();
    rows[0] = { ...rows[0], holder: { kind: "token", token_id: "token-1234" } };
    render(<SessionPicker entries={rows} onAttach={() => {}} tokenNames={tokenNames} />);
    expect(screen.getByText("owned by gate-laptop; only its owner can use it")).toBeInTheDocument();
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

// The list at hundreds of rows must draw only the slice a person can see. These tests use the
// browser's own signals (a scroll offset, a container height, a row's offsetHeight) the way the
// page does; jsdom reports zero for layout, so each test sets exactly the one number it needs.
const LONG_ROWS = 400;

function longCorpus(count = LONG_ROWS): SessionListEntry[] {
  return Array.from({ length: count }, (_, index) => entry(`session-${index}`, 1_000 + index));
}

function pickerWindow(container: HTMLElement): HTMLElement {
  const el = container.querySelector<HTMLElement>(".picker-window");
  if (!el) throw new Error("the long picker did not draw its scroll window");
  return el;
}

/** The row positions the window actually put in the DOM, in order. */
function rowIndexes(container: HTMLElement): number[] {
  return [...container.querySelectorAll<HTMLElement>(".picker-window [data-row-index]")].map((row) =>
    Number(row.getAttribute("data-row-index"))
  );
}

function scrollWindow(container: HTMLElement, scrollTop: number, clientHeight = 200): void {
  const el = pickerWindow(container);
  Object.defineProperty(el, "clientHeight", { configurable: true, value: clientHeight });
  fireEvent.scroll(el, { target: { scrollTop } });
}

describe("windowed picker", () => {
  it("draws every row of a short list, with no window at all", () => {
    const { container } = render(<SessionPicker entries={longCorpus(3)} onAttach={() => {}} />);
    expect(container.querySelector(".picker-window")).toBeNull();
    expect(screen.getAllByRole("button", { name: "Attach" })).toHaveLength(3);
  });

  it("draws only the visible slice and its overscan for a long list", () => {
    const { container } = render(<SessionPicker entries={longCorpus()} onAttach={() => {}} />);
    const indexes = rowIndexes(container);
    expect(indexes[0]).toBe(0);
    expect(indexes.length).toBeGreaterThan(0);
    expect(indexes.length).toBeLessThan(LONG_ROWS / 4);
    // The drawn rows are one contiguous run from the top.
    expect(indexes).toEqual(indexes.map((_, position) => position));
    // The rows that are not drawn still hold their space, so the scroll range covers the list.
    const list = container.querySelector<HTMLElement>(".picker-window .picker");
    expect(list?.style.paddingBottom).not.toBe("0px");
  });

  it("moves the window when the list scrolls", () => {
    const { container } = render(<SessionPicker entries={longCorpus()} onAttach={() => {}} />);
    const before = rowIndexes(container)[0];
    scrollWindow(container, 4_400);
    const after = rowIndexes(container);
    expect(after[0]).toBeGreaterThan(before);
    expect(after[0]).toBeLessThanOrEqual(100);
    // The row at the top of the viewport is drawn...
    expect(after).toContain(100);
    // ...and the run stays contiguous.
    expect(after).toEqual(after.map((_, position) => after[0] + position));
  });

  it("keeps the focused row mounted when the window scrolls away from it", () => {
    const { container } = render(<SessionPicker entries={longCorpus()} onAttach={() => {}} />);
    const button = container.querySelectorAll<HTMLElement>(".picker-window button")[2];
    act(() => button.focus());
    expect(document.activeElement).toBe(button);
    scrollWindow(container, 8_800);
    expect(rowIndexes(container)).toContain(2);
    expect(container.querySelector('[data-row-index="2"]')).not.toBeNull();
    expect(document.activeElement).toBe(button);
  });

  it("renders no row again for an unchanged poll of a long list", () => {
    const reads = new Map<string, number>();
    const onAttach = () => {};
    const rows = longCorpus().map((row) => counted(row.id, row.started_at_ms ?? 0, reads, row.kind));
    const { rerender } = render(<SessionPicker entries={rows} onAttach={onAttach} />);
    expect(total(reads)).toBeGreaterThan(0);
    reads.clear();
    // The poll hands over a new array of the same reconciled rows: the page renders, no row does.
    rerender(<SessionPicker entries={[...rows]} onAttach={onAttach} />);
    expect(total(reads)).toBe(0);
  });

  it("windows by a row height measured from the rows it drew", () => {
    const { container } = render(<SessionPicker entries={longCorpus()} onAttach={() => {}} />);
    const before = rowIndexes(container).length;
    for (const row of container.querySelectorAll<HTMLElement>(".picker-window li")) {
      Object.defineProperty(row, "offsetHeight", { configurable: true, value: 100 });
    }
    scrollWindow(container, 100, 300);
    // A taller row means fewer rows fit, so the window shrinks after the measurement.
    expect(rowIndexes(container).length).toBeLessThan(before);
  });

  it("keeps the same row at the top of the window when rows are prepended", () => {
    const onAttach = () => {};
    const rows = longCorpus();
    const { container, rerender } = render(<SessionPicker entries={rows} onAttach={onAttach} />);
    scrollWindow(container, 4_400);
    const el = pickerWindow(container);
    const topBefore = el.scrollTop;
    expect(container.querySelector('[data-row-index="100"]')).not.toBeNull();
    rerender(
      <SessionPicker
        entries={[entry("fresh-a", 9_001), entry("fresh-b", 9_002), entry("fresh-c", 9_003), ...rows]}
        onAttach={onAttach}
      />
    );
    const anchor = container.querySelector('[data-row-index="103"]');
    expect(anchor?.textContent).toContain("session-100");
    expect(el.scrollTop).toBeGreaterThan(topBefore);
  });
});

describe("400-row window harness", () => {
  function PlainList({ entries }: { entries: readonly SessionListEntry[] }) {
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

  it("counts the DOM nodes and row renders 400 rows cost before and after the window", () => {
    const onAttach = () => {};
    const base = longCorpus();

    // BEFORE: every row drawn, no memo. One poll hands over new objects, so every row renders.
    const plainReads = new Map<string, number>();
    const plain = render(
      <PlainList entries={base.map((row) => counted(row.id, row.started_at_ms ?? 0, plainReads, row.kind))} />
    );
    const plainNodes = plain.container.querySelectorAll("*").length;
    plainReads.clear();
    plain.rerender(
      <PlainList entries={base.map((row) => counted(row.id, row.started_at_ms ?? 0, plainReads, row.kind))} />
    );
    const plainRenders = total(plainReads);

    // AFTER: reconciled by id+rev, then the windowed picker.
    const reads = new Map<string, number>();
    const rows = base.map((row) => counted(row.id, row.started_at_ms ?? 0, reads, row.kind));
    const windowed = render(<SessionPicker entries={rows} onAttach={onAttach} />);
    const windowNodes = windowed.container.querySelectorAll("*").length;
    const firstPaint = total(reads);
    const polled = reconcileSessionRows(
      rows,
      base.map((row) => counted(row.id, row.started_at_ms ?? 0, reads, row.kind))
    );
    reads.clear();
    windowed.rerender(<SessionPicker entries={polled} onAttach={onAttach} />);
    const pollRenders = total(reads);

    expect(windowNodes).toBeLessThan(plainNodes / 10);
    expect(pollRenders).toBe(0);
    console.log(
      `400 rows: DOM nodes before ${plainNodes}, after ${windowNodes}; row renders before ${plainRenders} (one poll), after ${pollRenders} (unchanged poll); first paint ${firstPaint}`
    );
  });
});
