import { describe, expect, it } from "vitest";
import { legacyAnsweredFailure, legacyMachineAnswer, legacyTransportFailure } from "./legacyReadFailure";
import { ToolError } from "./terminal";

describe("legacy read failure copy", () => {
  it("classifies only a device answer as the machine's reason", () => {
    expect(legacyMachineAnswer(new ToolError("the history file is unreadable", 200, null, true))).toBe(
      "the history file is unreadable"
    );
    expect(legacyMachineAnswer(new ToolError("connection refused", 0))).toBeNull();
    expect(legacyMachineAnswer(new Error("connection refused"))).toBeNull();
    expect(legacyMachineAnswer(new ToolError("  ", 200, null, true))).toBe(
      "the machine refused the read without giving a reason"
    );
  });

  it("quotes the machine's answer visibly and does not add online blame", () => {
    const failure = legacyAnsweredFailure("The process list", "system.process_list: access denied");
    expect(failure).toEqual({
      text: "The process list could not be read; the machine answered: system.process_list: access denied",
      answered: true
    });
    expect(failure.text).not.toContain("online");
    expect(legacyAnsweredFailure("The memory list", "").text).toContain("without giving a reason");
  });

  it("keeps the reachability sentence and raw detail for a failed link", () => {
    const failure = legacyTransportFailure("The watch list could not be read. Retry, or check that the machine is online.", " fetch failed ");
    expect(failure).toEqual({
      text: "The watch list could not be read. Retry, or check that the machine is online.",
      detail: "fetch failed",
      answered: false
    });
    expect(legacyTransportFailure("X", "  ").detail).toBeUndefined();
  });
});
