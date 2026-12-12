import { afterEach, describe, expect, it, vi } from "vitest";
import {
  NOTIFY_PREF_KEY,
  notifyIfAllowed,
  readNotifyPref,
  writeNotifyPref
} from "./browserNotify";

afterEach(() => {
  vi.unstubAllGlobals();
  localStorage.removeItem(NOTIFY_PREF_KEY);
});

const memoryStorage = () => {
  const values = new Map<string, string>();
  return {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => void values.set(key, value),
    removeItem: (key: string) => void values.delete(key)
  };
};

class FakeNotification {
  static permission: NotificationPermission = "granted";
  static instances: Array<{ title: string; body: string | undefined }> = [];
  constructor(title: string, options?: NotificationOptions) {
    FakeNotification.instances.push({ title, body: options?.body });
  }
}

describe("the notify preference — default off", () => {
  it("reads off when nothing was stored, and only the exact opt-in marker reads on", () => {
    const storage = memoryStorage();
    expect(readNotifyPref(storage)).toBe(false);
    storage.setItem(NOTIFY_PREF_KEY, "yes");
    expect(readNotifyPref(storage)).toBe(false);
    writeNotifyPref(true, storage);
    expect(readNotifyPref(storage)).toBe(true);
    writeNotifyPref(false, storage);
    expect(readNotifyPref(storage)).toBe(false);
  });

  it("fails closed when storage throws", () => {
    const hostile = {
      getItem: () => {
        throw new Error("denied");
      },
      setItem: () => {
        throw new Error("denied");
      },
      removeItem: () => {
        throw new Error("denied");
      }
    };
    expect(readNotifyPref(hostile)).toBe(false);
    expect(() => writeNotifyPref(true, hostile)).not.toThrow();
  });
});

describe("notifyIfAllowed — the permission gate", () => {
  it("fires only when opted in and permission is granted", () => {
    FakeNotification.instances = [];
    const ctor = FakeNotification as unknown as typeof Notification;
    expect(
      notifyIfAllowed({ enabled: false, title: "t", body: "b", permission: "granted", ctor })
    ).toBe(false);
    expect(
      notifyIfAllowed({ enabled: true, title: "t", body: "b", permission: "default", ctor })
    ).toBe(false);
    expect(
      notifyIfAllowed({ enabled: true, title: "t", body: "b", permission: "denied", ctor })
    ).toBe(false);
    expect(FakeNotification.instances).toEqual([]);
    expect(
      notifyIfAllowed({ enabled: true, title: "Down", body: "a:1", permission: "granted", ctor })
    ).toBe(true);
    expect(FakeNotification.instances).toEqual([{ title: "Down", body: "a:1" }]);
  });

  it("never fires where Notification is unsupported", () => {
    expect(
      notifyIfAllowed({
        enabled: true,
        title: "t",
        body: "b",
        permission: "unsupported",
        ctor: undefined
      })
    ).toBe(false);
  });
});
