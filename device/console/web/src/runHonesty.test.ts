import { describe, expect, it } from "vitest";
import { RUN_LIMITATIONS, runLimitation } from "./runHonesty";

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
});
