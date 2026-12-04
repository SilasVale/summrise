import { afterEach, describe, expect, it } from "vitest";
import { clearOpsStream, opsStreamEnabled, setOpsStream } from "./opsFlag";

afterEach(() => clearOpsStream());

describe("SUMMRISE_OPS_STREAM", () => {
  it("defaults to off", () => {
    expect(opsStreamEnabled()).toBe(false);
  });
  it.each(["off", "OFF", "", "shadow", "0"])("stays off for %s", (value) => {
    setOpsStream(value);
    expect(opsStreamEnabled()).toBe(false);
  });
  it("turns on only for an explicit on", () => {
    setOpsStream("on");
    expect(opsStreamEnabled()).toBe(true);
    setOpsStream("ON");
    expect(opsStreamEnabled()).toBe(true);
  });
});
