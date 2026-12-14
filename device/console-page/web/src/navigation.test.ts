import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HISTORY_POLICY, navigate } from "./navigation";

/**
 * The policy is the product decision, so it is asserted as a table rather than only through one
 * call site: a future entry that changes a mode fails here first.
 */
describe("the console's address policy", () => {
  beforeEach(() => {
    window.history.replaceState(null, "", window.location.pathname);
  });

  afterEach(() => {
    vi.restoreAllMocks();
    window.history.replaceState(null, "", window.location.pathname);
  });

  it("pushes only for a door, and replaces for a switcher or a form", () => {
    window.history.replaceState(null, "", "#home");
    const push = vi.spyOn(window.history, "pushState");
    const replace = vi.spyOn(window.history, "replaceState");

    navigate("enter", "#device/overview");
    expect(push).toHaveBeenCalledTimes(1);
    expect(window.location.hash).toBe("#device/overview");

    navigate("switch", "#activity");
    navigate("form", "#device/tools/foo");
    expect(push).toHaveBeenCalledTimes(1);
    expect(replace).toHaveBeenCalledTimes(2);
    expect(window.location.hash).toBe("#device/tools/foo");
  });

  it("writes nothing when the address already is the target", () => {
    window.history.replaceState(null, "", "#device/files");
    const push = vi.spyOn(window.history, "pushState");
    const replace = vi.spyOn(window.history, "replaceState");
    navigate("enter", "#device/files");
    navigate("form", "#device/files");
    expect(push).not.toHaveBeenCalled();
    expect(replace).not.toHaveBeenCalled();
  });

  it("names a policy for every navigation decision the strategy ruled on", () => {
    // Doors push; persistent controls and in-position forms replace; overlays and deep links
    // write nothing.
    expect(HISTORY_POLICY.openMachine).toBe("enter");
    expect(HISTORY_POLICY.openRun).toBe("enter");
    expect(HISTORY_POLICY.activitySlice).toBe("enter");
    expect(HISTORY_POLICY.rail).toBe("switch");
    expect(HISTORY_POLICY.deviceTab).toBe("switch");
    expect(HISTORY_POLICY.machineScope).toBe("form");
    expect(HISTORY_POLICY.screenView).toBe("form");
    expect(HISTORY_POLICY.activityRange).toBe("form");
    expect(HISTORY_POLICY.sheet).toBe("none");
    expect(HISTORY_POLICY.deepLink).toBe("none");
  });
});
