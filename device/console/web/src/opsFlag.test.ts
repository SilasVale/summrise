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
  it("mounts only for the literal local, matching the console's fail-closed parse", () => {
    setOpsStream("local");
    expect(opsStreamEnabled()).toBe(true);
    // `on` is a device wire stage, not a console ops stage (O1-L2 literal parse).
    for (const value of ["on", "ON", " LOCAL ", "Local"]) {
      setOpsStream(value);
      expect(opsStreamEnabled()).toBe(false);
    }
  });
  it("mounts the ops web for local, never for relay", () => {
    setOpsStream("local");
    expect(opsStreamEnabled()).toBe(true);
    setOpsStream("relay");
    expect(opsStreamEnabled()).toBe(false);
  });
});
