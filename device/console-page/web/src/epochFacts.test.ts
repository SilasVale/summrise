import { describe, expect, it } from "vitest";
import {
  aggregateControl,
  confirmedText,
  controlPending,
  durationText,
  epochLine,
  epochNumber
} from "./epochFacts";

const NOW = 1_800_000_000_000;

describe("epoch facts", () => {
  it("names a whole non-negative epoch and refuses anything else", () => {
    expect(epochNumber(12)).toBe(12);
    expect(epochNumber(0)).toBe(0);
    expect(epochNumber(undefined)).toBeNull();
    expect(epochNumber(null)).toBeNull();
    expect(epochNumber(-1)).toBeNull();
    expect(epochNumber(1.5)).toBeNull();
    expect(epochNumber(Number.NaN)).toBeNull();
  });

  it("formats a duration in the page's one age spelling and refuses a non-duration", () => {
    // The two bounds /health serves: the presence window and the epoch credential's life.
    expect(durationText(150_000)).toBe("2m 30s");
    expect(durationText(600_000)).toBe("10m");
    expect(durationText(90_000)).toBe("1m 30s");
    expect(durationText(0)).toBeNull();
    expect(durationText(-5)).toBeNull();
    expect(durationText(undefined)).toBeNull();
    expect(durationText(Number.POSITIVE_INFINITY)).toBeNull();
  });

  it("ages a confirmation in words, never as raw milliseconds", () => {
    expect(confirmedText(NOW - 8_000, NOW)).toBe("8s ago");
    expect(confirmedText(NOW - 3 * 60_000, NOW)).toBe("3m ago");
    // A clock ahead of the console is zero old, not a negative age.
    expect(confirmedText(NOW + 5_000, NOW)).toBe("0s ago");
    expect(confirmedText(undefined, NOW)).toBeNull();
  });

  it("bounds the confirmation age at the credential life instead of counting forever", () => {
    expect(confirmedText(NOW - 20 * 60_000, NOW, 10 * 60_000)).toBe("more than 10m ago");
    expect(confirmedText(NOW - 2 * 60_000, NOW, 10 * 60_000)).toBe("2m ago");
    // An unusable bound is no bound: the age is still formatted, not dropped.
    expect(confirmedText(NOW - 20 * 60_000, NOW, 0)).toBe("20m ago");
    expect(confirmedText(NOW - 20 * 60_000, NOW, Number.NaN)).toBe("20m ago");
  });

  it("draws an epoch line only from a whole epoch, with the confirmation when it is known", () => {
    expect(epochLine({ epoch: 12, epoch_confirmed_at_ms: NOW - 8_000 }, NOW, 600_000)).toBe(
      "#12 · confirmed 8s ago"
    );
    expect(epochLine({ epoch: 12 }, NOW)).toBe("#12");
    expect(epochLine({ epoch_confirmed_at_ms: NOW - 8_000 }, NOW)).toBeNull();
    expect(epochLine({}, NOW)).toBeNull();
  });

  it("reads only a true control_pending as owed, never an absent field", () => {
    expect(controlPending({ control_pending: true })).toBe(true);
    expect(controlPending({ control_pending: false })).toBe(false);
    expect(controlPending({})).toBe(false);
  });

  it("states the aggregate control counts as sentences, and zero or absent as nothing", () => {
    expect(aggregateControl({ control_stuck: 2, control_pending: 5 })).toEqual([
      "2 epoch facts stuck past the delivery gate"
    ]);
    expect(aggregateControl({ control_stuck: 1 })).toEqual([
      "1 epoch fact stuck past the delivery gate"
    ]);
    expect(aggregateControl({ control_pending: 3 })).toEqual([
      "3 epoch facts still being delivered"
    ]);
    expect(aggregateControl({ control_pending: 0, control_stuck: 0 })).toEqual([]);
    expect(aggregateControl({})).toEqual([]);
    expect(aggregateControl(null)).toEqual([]);
  });
});
