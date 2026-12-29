import { readFileSync } from "node:fs";
import { describe, expect, it, beforeEach, afterEach } from "vitest";
import { resetLocaleForTest } from "./local/locale";

// The shared test setup pins the legacy suite to Chinese; these English assertions pin English.
beforeEach(() => {
  resetLocaleForTest("en");
});

afterEach(() => {
  resetLocaleForTest("en");
});
import { RUN_LIMITATIONS, RUN_LIMIT_DETAILS, runLimitDetail, runLimitation } from "./runHonesty";

describe("client-facing run limitation copy", () => {
  it("accepted copy says the result is not durable", () => {
    expect(runLimitation("accepted")).toMatch(/not.*durable|not.*recorded/i);
  });

  it("unknown copy forbids a blind retry", () => {
    expect(runLimitation("unknown")).toMatch(/do not run it again/i);
    expect(runLimitation("unknown")).not.toMatch(/succeeded|failed|exit 0/i);
  });

  it("a final observed result does not carry a limitation", () => {
    expect(runLimitation("succeeded")).toBe("");
    expect(runLimitation("failed")).toBe("");
  });

  it("no_such_run carries copy that points at the durable record", () => {
    const copy = runLimitation("no_such_run");
    expect(copy.length).toBeGreaterThan(0);
    expect(copy).toMatch(/runs\.get/i);
  });

  it("the four fixed sentences state each limitation once", () => {
    expect(RUN_LIMITATIONS.accepted).toBe(runLimitation("accepted"));
    expect(RUN_LIMITATIONS.unknown).toBe(runLimitation("unknown"));
    expect(RUN_LIMITATIONS.replayed).toMatch(/original run/i);
    expect(RUN_LIMITATIONS.replayed).toMatch(/no exit code/i);
    expect(RUN_LIMITATIONS.finalRecord).toMatch(/runs\.get/i);
  });

  it("no limitation sentence repeats a command, a secret or a path", () => {
    const sentences = [
      ...Object.values(RUN_LIMITATIONS),
      ...(["accepted", "unknown", "no_such_run"] as const).map((s) => runLimitation(s))
    ];
    const leaks = ["/home/", "/tmp/", "C:\\", "Bearer ", "srm_", "token=", "secret=", "rm -", "sudo ", "$(", "`"];
    for (const sentence of sentences) {
      for (const leak of leaks) {
        expect(sentence.toLowerCase()).not.toContain(leak.toLowerCase());
      }
    }
  });

  // The resolved variants are the ones chosen by the files at this base:
  // runs_dedupe.rs / runs_pending.rs / runs_exit.rs are all present.
  // Literal path from this package's cwd (device/console-page/web), which is where vitest runs.
  const fixture = JSON.parse(
    readFileSync("../../../device/run-limits/v1.json", "utf8")
  ) as {
    stable: Record<string, string>;
    variants: Record<string, Record<string, string>>;
  };

  it("the_details_are_the_exact_contract_sentences", () => {
    expect(RUN_LIMIT_DETAILS.accepted).toBe(fixture.stable.accepted);
    expect(RUN_LIMIT_DETAILS.unknown).toBe(fixture.stable.unknown);
    expect(RUN_LIMIT_DETAILS.replayed).toBe(fixture.stable.replayed);
    expect(RUN_LIMIT_DETAILS.finalRecord).toBe(fixture.stable.finalRecord);
    expect(RUN_LIMIT_DETAILS.dedupe).toBe(fixture.variants.dedupe.durable512);
    expect(RUN_LIMIT_DETAILS.exit).toBe(fixture.variants.exit.supervisor);
    expect(RUN_LIMIT_DETAILS.worker).toBe(fixture.variants.worker.typedRefusal);
  });

  it("a_terminal_result_carries_no_detail", () => {
    expect(runLimitDetail("succeeded")).toBe("");
    expect(runLimitDetail("failed")).toBe("");
  });

  it("detail_never_borrows_an_exit_or_a_retry_instruction", () => {
    const all = Object.values(RUN_LIMIT_DETAILS).join(" ");
    expect(all).not.toContain("exit 0");
    expect(all).toContain("run it again");
    for (const [key, sentence] of Object.entries(RUN_LIMIT_DETAILS)) {
      if (key === "unknown") expect(sentence).toContain("run it again");
      else expect(sentence).not.toContain("run it again");
    }
    expect(runLimitDetail("unknown").match(/run it again/g)).toHaveLength(1);
  });
});
