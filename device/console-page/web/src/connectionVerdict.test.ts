import { describe, expect, it } from "vitest";
import { RECONNECT_MAX_MS } from "./reconnect";
import {
  STALLED_AFTER_MS,
  connectionVerdict,
  type MachineReachability,
  type StreamState
} from "./connectionVerdict";

const MACHINES: MachineReachability[] = ["online", "unknown", "offline"];
const STREAMS: StreamState[] = ["live", "reconnecting", "stalled", "closed"];
const PAIRS = MACHINES.flatMap((machine) => STREAMS.map((stream) => [machine, stream] as const));

/**
 * The priority table, every combination of machine reachability and stream state.
 *
 * Worst first, with the machine winning a tie against the stream: an offline machine is the cause
 * of a stopped stream, so it is the fact a reader can act on. `logic` failed outranks everything:
 * a page whose decisions did not load cannot honestly report anything else.
 */
const WORST: Record<string, { subject: string; level: string }> = {
  "online/live": { subject: "none", level: "ok" },
  "online/reconnecting": { subject: "stream", level: "warn" },
  "online/stalled": { subject: "stream", level: "warn" },
  "online/closed": { subject: "stream", level: "bad" },
  "unknown/live": { subject: "machine", level: "notice" },
  "unknown/reconnecting": { subject: "stream", level: "warn" },
  "unknown/stalled": { subject: "stream", level: "warn" },
  "unknown/closed": { subject: "stream", level: "bad" },
  "offline/live": { subject: "machine", level: "bad" },
  "offline/reconnecting": { subject: "machine", level: "bad" },
  "offline/stalled": { subject: "machine", level: "bad" },
  "offline/closed": { subject: "machine", level: "bad" }
};

describe("connectionVerdict — the worst fact first", () => {
  it.each(PAIRS)("%s machine, %s stream: the worst fact wins", (machine, stream) => {
    const verdict = connectionVerdict({ machine, stream, logic: "ready" });
    expect({ subject: verdict.subject, level: verdict.level }).toEqual(WORST[`${machine}/${stream}`]);
  });

  it.each(PAIRS)("logic failed outranks %s machine, %s stream", (machine, stream) => {
    const verdict = connectionVerdict({ machine, stream, logic: "failed" });
    expect(verdict.subject).toBe("logic");
    expect(verdict.level).toBe("bad");
  });

  it.each(PAIRS)("%s machine, %s stream always says something", (machine, stream) => {
    const verdict = connectionVerdict({ machine, stream });
    expect(verdict.label.trim()).not.toBe("");
    expect(verdict.sentence.trim()).not.toBe("");
  });

  it("never shows Online when the stream is down", () => {
    // The reported bug: a page that looked healthy while nothing could arrive. The machine being
    // online is the weaker fact; the stream's state is what the reader must see.
    const verdict = connectionVerdict({ machine: "online", stream: "reconnecting" });
    expect(verdict.label).not.toBe("Online");
    expect(verdict.label).toBe("Live updates paused, retrying");
  });
});

describe("connectionVerdict — wording", () => {
  it("names the stream's reconnect as paused, retrying", () => {
    const verdict = connectionVerdict({ machine: "online", stream: "reconnecting" });
    expect(verdict).toMatchObject({
      level: "warn",
      subject: "stream",
      assertive: false,
      retryable: true
    });
    expect(verdict.sentence).toContain("reconnecting");
    expect(verdict.sentence).toContain("paused");
  });

  it("reads a first connection as opening, not as a pause that never happened", () => {
    const verdict = connectionVerdict({ stream: "reconnecting", streamInitial: true });
    expect(verdict.label).toBe("Opening live updates");
    expect(verdict.sentence).toContain("nothing has arrived yet");
  });

  it("joins an offline machine to the paused stream instead of naming only one", () => {
    const verdict = connectionVerdict({ machine: "offline", stream: "reconnecting" });
    expect(verdict.label).toBe("Offline");
    expect(verdict.sentence).toBe("The machine is offline, so live updates are paused until it returns.");
    expect(verdict.assertive).toBe(true);
  });

  it("calls a closed stream stopped, and says it will not retry by itself", () => {
    const verdict = connectionVerdict({ machine: "online", stream: "closed" });
    expect(verdict).toMatchObject({ label: "Live updates stopped", level: "bad", assertive: true, retryable: true });
    expect(verdict.sentence).toContain("will not retry by itself");
  });

  it("calls a silent stream stalled and says the view may be out of date", () => {
    const verdict = connectionVerdict({ stream: "stalled" });
    expect(verdict).toMatchObject({ label: "Live updates stalled", level: "warn", assertive: false });
    expect(verdict.sentence).toContain("out of date");
  });

  it("does not claim a machine is offline when the fleet has no opinion", () => {
    const verdict = connectionVerdict({ machine: "unknown", stream: "live" });
    expect(verdict).toMatchObject({ label: "Reachability unknown", level: "notice" });
    expect(verdict.sentence).toContain("last known state");
  });

  it("says a failed logic load is the page's problem, not the machine's", () => {
    const verdict = connectionVerdict({ logic: "failed" });
    expect(verdict).toMatchObject({ label: "Logic failed", level: "bad", assertive: true, retryable: true });
    expect(verdict.sentence).toContain("Reload");
  });

  it("names the focused layer when everything is healthy", () => {
    expect(connectionVerdict({ machine: "online", stream: "live", about: "machine" })).toMatchObject({
      label: "Online",
      sentence: "This machine is reachable."
    });
    expect(connectionVerdict({ machine: "online", stream: "live", about: "stream" })).toMatchObject({
      label: "Live",
      sentence: "Live updates are flowing."
    });
    expect(connectionVerdict({ stream: "live", about: "logic" })).toMatchObject({
      label: "Ready",
      sentence: "This page's decisions are loaded."
    });
  });

  it("appends the source's own detail without inventing a second sentence", () => {
    const verdict = connectionVerdict({
      stream: "reconnecting",
      detail: "This is the last read."
    });
    expect(verdict.sentence.endsWith("This is the last read.")).toBe(true);
    expect(verdict.sentence).not.toContain("  ");
  });
});

describe("STALLED_AFTER_MS", () => {
  it("is the transport's own longest retry delay, not a new number", () => {
    // Past the longest backoff, the retry delay is no longer why nothing has arrived: the stream is
    // stalled, not merely reconnecting.
    expect(STALLED_AFTER_MS).toBe(RECONNECT_MAX_MS);
  });
});
