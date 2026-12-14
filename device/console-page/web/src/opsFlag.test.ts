import { afterEach, describe, expect, it } from "vitest";
import { clearOpsStream, opsStreamEnabled, setOpsStream } from "./opsFlag";

function injectFlag(content: string): void {
  document.querySelectorAll('meta[name="ops-stream"]').forEach((node) => node.remove());
  const meta = document.createElement("meta");
  meta.setAttribute("name", "ops-stream");
  meta.setAttribute("content", content);
  document.head.appendChild(meta);
}

afterEach(() => {
  clearOpsStream();
  document.querySelectorAll('meta[name="ops-stream"]').forEach((node) => node.remove());
});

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
  it("reads the flag the console injected into the page, with the same strict parse", () => {
    injectFlag("local");
    expect(opsStreamEnabled()).toBe(true);
    // The injected value is the console's decision and wins over a host/test override.
    setOpsStream("local");
    injectFlag("off");
    expect(opsStreamEnabled()).toBe(false);
    // The unbuilt placeholder is not a claim: host overrides still apply.
    injectFlag("__OPS_STREAM__");
    expect(opsStreamEnabled()).toBe(true);
    // An empty injected value is no claim either, so clear the host override before the strict parse.
    clearOpsStream();
    // No case-fold, no trimming, and `on` is not a console ops stage.
    for (const value of [" local ", "Local", "on", "relay", ""]) {
      injectFlag(value);
      expect(opsStreamEnabled()).toBe(false);
    }
  });
});
