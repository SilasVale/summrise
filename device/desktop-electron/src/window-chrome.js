"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
// Platform-native window chrome — the hand-maintained JS twin of `window-chrome.ts`.
// Electron RUNS this file; the .ts twin is the typed source. Keep the two in step.
const os = require("os");
const WIN11_BUILD = 22000;
const CANVAS = "#f3f0e8";
const INK = "#1d1c1a";
function win11() {
    const parts = os.release().split(".").map(Number);
    return parts[0] === 10 && (parts[2] ?? 0) >= WIN11_BUILD;
}
/** Whether the host page must draw its own min/max/close buttons in the 36px title bar. */
function customCaption(kind) {
    return process.platform === "win32" && kind === "host" &&
        (process.env.SUMMRISE_CUSTOM_CAPTION === "1" || !win11());
}
/** BrowserWindow options for this platform and window role. No preload, sandbox or policy change. */
function windowChrome(kind) {
    if (process.platform === "darwin") {
        return { titleBarStyle: "hiddenInset", trafficLightPosition: { x: 16, y: 12 } };
    }
    if (process.platform === "win32") {
        if (process.env.SUMMRISE_CUSTOM_CAPTION !== "1" && win11()) {
            return {
                titleBarStyle: "hidden",
                titleBarOverlay: { color: CANVAS, symbolColor: INK, height: 36 },
            };
        }
        // Only the preload-bearing host can drive DOM caption buttons.
        return kind === "host" ? { frame: false } : {};
    }
    return {};
}
/** What the renderer needs to lay out the header: OS and whether our caption cluster is live. */
function chromeMode(kind) {
    return { platform: process.platform, frameless: customCaption(kind) };
}
exports.windowChrome = windowChrome;
exports.customCaption = customCaption;
exports.chromeMode = chromeMode;
