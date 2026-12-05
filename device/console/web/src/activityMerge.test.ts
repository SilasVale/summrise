// Copy expectation updated per ux-copy-audit.md #6 (one noun: call).
import { describe, expect, it } from "vitest";
import {
  capActivity,
  capSentence,
  hubWindowSentence,
  mergeActivity,
  mergeActivityWindow
} from "./activityMerge";

const audit = (ts_ms: number, tool: string, status = 200) => ({ ts_ms, kind: "mcp", tool, status });
const live = (ts_ms: number, tool: string, sentence: string, status = 200) => ({
  ts_ms, kind: "mcp", tool, status, sentence
});

describe("merging the fetched window with the live stream", () => {
  it("puts the live lines first and shows a line seen twice once", () => {
    const merged = mergeActivity(
      [audit(30, "terminal.list"), audit(20, "files.read")],
      [live(30, "terminal.list", "Listed the terminal sessions")]
    );
    expect(merged.map((line) => line.ts_ms)).toEqual([30, 20]);
  });

  it("keeps two different calls that share a millisecond", () => {
    const merged = mergeActivity([], [live(10, "files.read", "Read `a`"), live(10, "files.write", "Wrote `b`")]);
    expect(merged).toHaveLength(2);
  });

  it("is the fetched window when the stream has nothing", () => {
    expect(mergeActivity([audit(1, "files.read")], [])).toHaveLength(1);
  });

  it("keeps the newest 1000 and reports the cut when the merge exceeds the console's cap", () => {
    const fetched = Array.from({ length: 1000 }, (_, index) => audit(1_000 - index, "files.read"));
    const newer = Array.from({ length: 2 }, (_, index) => live(2_000 - index, "files.read", "Read"));
    const window = mergeActivityWindow(fetched, newer);

    expect(window.lines).toHaveLength(1000);
    expect(window.capped).toBe(true);
    // The tail dropped is the oldest end of the fetched window, not one of the live lines.
    expect(window.lines[0].ts_ms).toBe(2_000);
    expect(window.lines[999].ts_ms).toBe(3);
  });

  it("does not claim a cut when the list is exactly the cap", () => {
    const lines = Array.from({ length: 1000 }, (_, index) => audit(1_000 - index, "files.read"));
    const window = capActivity(lines);
    expect(window.lines).toHaveLength(1000);
    expect(window.capped).toBe(false);
  });

  it("describes the cut as a window, never as a day", () => {
    expect(capSentence()).toBe(
      "Showing the newest 1000 records; older ones are not on this page."
    );
  });

  it("names the machine whose window was cut, and only when the window is one machine's", () => {
    expect(capSentence(1000, "workshop")).toBe(
      "Showing the newest 1000 records from workshop; older ones are not on this page."
    );
    // The fleet's window has no machine to name; the sentence stays the one it has always used.
    expect(capSentence(1000, null)).toBe(
      "Showing the newest 1000 records; older ones are not on this page."
    );
  });

  it("says the window's limit without claiming a cut", () => {
    // The server answered with exactly the requested 1000. It cannot prove an older line exists, so
    // the sentence names the window's size and claims nothing about what is behind it. Nothing was
    // dropped from the list either, so the window has no machine to blame for a cut.
    expect(capSentence(1000, null, "at-limit")).toBe(
      "Showing the newest 1000 records — the window's limit."
    );
    expect(capSentence(1000, "workshop", "at-limit")).toBe(
      "Showing the newest 1000 records — the window's limit."
    );
  });

  it("reports a fetched window that filled the request", () => {
    const fetched = Array.from({ length: 1000 }, (_, index) => audit(1_000 - index, "files.read"));
    const window = mergeActivityWindow(fetched, []);
    expect(window.capped).toBe(false);
    expect(window.atLimit).toBe(true);

    const short = Array.from({ length: 999 }, (_, index) => audit(1_000 - index, "files.read"));
    expect(mergeActivityWindow(short, []).atLimit).toBe(false);
  });

  it("keeps the full-window fact when the merge dropped duplicate lines", () => {
    // 997 rows drawn from a full 1000-line answer: three lines the file wrote twice (same instant,
    // tool and status) collapse in the merge. Nothing was cut by the page's cap, but the request
    // still filled the server's window.
    const fetched = Array.from({ length: 1000 }, (_, index) => audit(2_000 - index, "files.read"));
    fetched[1] = { ...fetched[0] };
    fetched[2] = { ...fetched[0] };
    fetched[3] = { ...fetched[0] };
    const window = mergeActivityWindow(fetched, []);

    expect(window.lines).toHaveLength(997);
    expect(window.capped).toBe(false);
    expect(window.atLimit).toBe(true);
  });
});

describe("what the cap sentence counts", () => {
  /** The measured Activity window: 1000 fetched, 34 channel boundaries and 17 repeated keys. */
  function measuredWindow() {
    const lines = [];
    for (let index = 0; index < 34; index++) lines.push(audit(10_000 - index, "device.left"));
    for (let index = 0; index < 949; index++) lines.push(audit(9_000 - index, `tool.${index}`));
    // The same line written twice: same instant, tool and status, so the merge draws it once.
    for (let index = 0; index < 17; index++) lines.push({ ...lines[34 + index] });
    return lines;
  }

  it("reports how many lines were fetched and how many the merge withheld", () => {
    const window = mergeActivityWindow(measuredWindow(), []);

    expect(window.lines).toHaveLength(983);
    expect(window.fetched).toBe(1000);
    expect(window.boundaries).toBe(34);
    expect(window.repeats).toBe(17);
    expect(window.lines.filter((line) => line.tool !== "device.left")).toHaveLength(949);
  });

  it("names the drawn count, the fetched count and both kinds of withheld row", () => {
    // The measured sentence: 1000 fetched - 34 boundaries - 17 repeats = 949 drawn.
    expect(
      capSentence(1000, null, "at-limit", {
        fetched: 1000,
        drawn: 949,
        boundaries: 34,
        repeats: 17
      })
    ).toBe(
      "Showing the newest 949 records of 1000 fetched (34 channel events, 17 repeats not drawn)."
    );
  });

  it("names the machine and the cut when both are true", () => {
    // The measured hub: 1000 fetched, 6 boundaries and 17 repeats = 977 drawn from one machine.
    expect(
      capSentence(
        1000,
        "workshop",
        "capped",
        { fetched: 1000, drawn: 977, boundaries: 6, repeats: 17 }
      )
    ).toBe(
      "Showing the newest 977 records of 1000 fetched from workshop (6 channel events, 17 repeats not drawn); older ones are not on this page."
    );
  });

  it("counts one withheld row without inventing the other kind", () => {
    expect(
      capSentence(1000, null, "at-limit", {
        fetched: 1000,
        drawn: 999,
        boundaries: 1,
        repeats: 0
      })
    ).toBe("Showing the newest 999 records of 1000 fetched (1 channel event not drawn).");
    expect(
      capSentence(1000, null, "at-limit", {
        fetched: 1000,
        drawn: 999,
        boundaries: 0,
        repeats: 1
      })
    ).toBe("Showing the newest 999 records of 1000 fetched (1 repeat not drawn).");
  });

  it("keeps the simple sentence when nothing was withheld", () => {
    const nothing = { fetched: 1000, drawn: 1000, boundaries: 0, repeats: 0 };
    expect(capSentence(1000, null, "at-limit", nothing)).toBe(
      "Showing the newest 1000 records — the window's limit."
    );
    expect(capSentence(1000, null, "capped", nothing)).toBe(
      "Showing the newest 1000 records; older ones are not on this page."
    );
  });
});

describe("the hub's window sentence", () => {
  /**
   * The measured DESKTOP-14RJCR8 hub (2026-11-05): 1004 fetched lines become 974 the list can
   * draw — 283 client calls, 580 console reads and 111 rows whose caller was never recorded — after
   * 9 channel boundaries and 21 repeated keys are withheld. The fold draws 60 of them.
   */
  const measured = {
    client: 283,
    console: 580,
    unattributed: 111,
    polls: 0,
    boundaries: 9,
    repeats: 21,
    shown: 60
  };
  const drawable = measured.client + measured.console + measured.unattributed;

  it("counts the rows the hub's chips and fold can draw, never the fetched total", () => {
    const sentence = hubWindowSentence(measured);
    expect(sentence).toBe(
      "Showing the newest 60 of 974 records (283 client calls, 580 console reads, 111 callers not recorded; 9 channel events, 21 repeats not drawn); older ones are not on this page."
    );
    // The fetched window was 1004; the sentence must not claim a line its controls cannot draw.
    expect(sentence).not.toContain("1004");
    for (const digits of sentence.match(/\d+/g) ?? []) {
      expect(Number(digits)).toBeLessThanOrEqual(drawable);
    }
  });

  it("says all when every drawable row is on screen", () => {
    expect(hubWindowSentence({ ...measured, shown: drawable })).toBe(
      "Showing all 974 records (283 client calls, 580 console reads, 111 callers not recorded; 9 channel events, 21 repeats not drawn); older ones are not on this page."
    );
  });

  it("names the poll rows no hub control draws", () => {
    // A failed console poll is a row in the audit but not a read the console chip offers; naming it
    // as withheld keeps it out of the 974 while still accounting for the fetch.
    expect(hubWindowSentence({ ...measured, polls: 7, shown: drawable })).toBe(
      "Showing all 974 records (283 client calls, 580 console reads, 111 callers not recorded; 7 polls, 9 channel events, 21 repeats not drawn); older ones are not on this page."
    );
  });

  it("omits a bucket that has no rows", () => {
    expect(
      hubWindowSentence({
        client: 977,
        console: 0,
        unattributed: 0,
        polls: 0,
        boundaries: 6,
        repeats: 17,
        shown: 60
      })
    ).toBe(
      "Showing the newest 60 of 977 records (977 client calls; 6 channel events, 17 repeats not drawn); older ones are not on this page."
    );
  });

  it("counts one row of each kind without a plural it cannot keep", () => {
    expect(
      hubWindowSentence({
        client: 1,
        console: 1,
        unattributed: 1,
        polls: 1,
        boundaries: 1,
        repeats: 1,
        shown: 1
      })
    ).toBe(
      "Showing the newest 1 of 3 records (1 client call, 1 console read, 1 caller not recorded; 1 poll, 1 channel event, 1 repeat not drawn); older ones are not on this page."
    );
  });

  it("counts the rows a table filter kept, beside the window it kept them from", () => {
    // The measured Table: 44 failed rows under a sentence that stayed at 993. The window is still
    // 993; the filter is the reason only 44 are drawn, and the sentence says both.
    expect(
      capSentence(
        1000,
        "workshop",
        "capped",
        { fetched: 1040, drawn: 993, boundaries: 0, repeats: 47 },
        { matched: 44, drawn: 993 }
      )
    ).toBe(
      "Showing the newest 993 records of 1040 fetched from workshop (47 repeats not drawn); " +
        "older ones are not on this page. 44 of the 993 calls match the filters."
    );
  });

  it("says nothing extra when the filter kept every line", () => {
    expect(
      capSentence(1000, null, "at-limit", null, { matched: 1000, drawn: 1000 })
    ).toBe("Showing the newest 1000 records — the window's limit.");
  });

  it("names a filter that kept none of the window's lines", () => {
    // At 390 the measured page drew 0 rows and said `29 lines`; the line now says the window and
    // the empty state says no call matched.
    expect(
      capSentence(1000, null, "capped", null, { matched: 0, drawn: 29 })
    ).toBe(
      "Showing the newest 1000 records; older ones are not on this page. " +
        "0 of the 29 calls match the filters."
    );
  });
});
