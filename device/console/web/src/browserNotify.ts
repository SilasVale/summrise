/**
 * **OPTIONAL BROWSER NOTIFICATIONS, DEFAULT OFF (L3043).**
 *
 * The console never asks for the browser's Notification permission on its own: the permission
 * prompt is reachable only from the monitor chip's explicit Alerts toggle, fired notifications
 * require BOTH the stored opt-in and a `granted` permission, and every storage/permission read
 * fails closed to "off" (a throwing localStorage, an unsupported browser, a revoked permission).
 */
export const NOTIFY_PREF_KEY = "summrise.monitorChip.notify";

export type NotifyPermissionState = NotificationPermission | "unsupported";

function defaultStorage(): Storage | null {
  try {
    return globalThis.localStorage ?? null;
  } catch {
    return null;
  }
}

/** The stored opt-in. Anything but the exact opt-in marker — including a missing key — is off. */
export function readNotifyPref(
  storage: Pick<Storage, "getItem"> | null = defaultStorage()
): boolean {
  try {
    return storage?.getItem(NOTIFY_PREF_KEY) === "1";
  } catch {
    return false;
  }
}

export function writeNotifyPref(
  enabled: boolean,
  storage: Pick<Storage, "setItem" | "removeItem"> | null = defaultStorage()
): void {
  try {
    if (enabled) storage?.setItem(NOTIFY_PREF_KEY, "1");
    else storage?.removeItem(NOTIFY_PREF_KEY);
  } catch {
    // A storage that refuses writes leaves the in-memory toggle as the only truth; never throw.
  }
}

export function browserNotifyPermission(): NotifyPermissionState {
  try {
    return typeof Notification === "undefined" ? "unsupported" : Notification.permission;
  } catch {
    return "unsupported";
  }
}

/** Ask the browser. Call sites are the operator's toggle click and nothing else. */
export async function requestBrowserNotifyPermission(): Promise<NotifyPermissionState> {
  if (typeof Notification === "undefined") return "unsupported";
  try {
    return await Notification.requestPermission();
  } catch {
    return browserNotifyPermission();
  }
}

/**
 * Fire one notification iff the operator opted in AND the browser currently grants it.
 * Returns whether a notification was constructed, so callers and tests need not guess.
 */
export function notifyIfAllowed(options: {
  enabled: boolean;
  title: string;
  body: string;
  permission?: NotifyPermissionState;
  ctor?: typeof Notification | undefined;
}): boolean {
  if (!options.enabled) return false;
  const ctor =
    options.ctor === undefined
      ? typeof Notification === "undefined"
        ? undefined
        : Notification
      : options.ctor;
  if (ctor === undefined) return false;
  const permission = options.permission ?? ctor.permission;
  if (permission !== "granted") return false;
  try {
    new ctor(options.title, { body: options.body });
    return true;
  } catch {
    return false;
  }
}
