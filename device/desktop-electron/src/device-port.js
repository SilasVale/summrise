"use strict";
// Where the device says it listens.
//
// The device's canonical local-entry port is 7737 (`SUMMRISE_PORT`, fleet convention since
// 2026-11-04; canary 18090). The device writes the port it actually bound to two files:
// `%ProgramData%\SummriseHelper\device.port` (the narrow per-boot pointer the logged-in user can
// read) and `<data>\device.port` (SYSTEM/Administrators). New installs keep product data under
// `<install>\data`; an install that has not migrated yet keeps it under `%ProgramData%\Summrise`.
// This module reads that number in that order: public pointer, then `<install>\data` (or an
// explicit `SUMMRISE_DATA`), then the legacy root. The full precedence — `SUMMRISE_PORT` > this
// `device.port` > pre-first-run `config.yaml server.port` > 7737 — is resolved in `hub-entry.js`
// (`localEntryBase`), which is what `main.ts` and the G7 tests use. `18080` was the
// pre-1.3/legacy default and is not a fallback here.
const fs = require("fs");
const path = require("path");

const DEFAULT_PROGRAM_DATA = "C:\\ProgramData";

/**
 * The device's port: the user-readable public pointer first, then the data directory, then
 * undefined.
 *
 * `env` is a parameter so a test can point both roots at a temporary directory without touching the
 * real machine; `installRoot` supplies `<install>\data` (the desktop host passes its computed
 * install root). `SUMMRISE_HELPER_DATA`/`SUMMRISE_DATA` remain explicit overrides for tests and
 * non-default installs.
 */
function readDevicePort(env = process.env, installRoot) {
    const programData = env.ProgramData || env.PROGRAMDATA || DEFAULT_PROGRAM_DATA;
    const helperRoot = env.SUMMRISE_HELPER_DATA || path.join(programData, "SummriseHelper");
    const dataRoots = [
        env.SUMMRISE_DATA || (installRoot ? path.join(installRoot, "data") : undefined),
        path.join(programData, "Summrise"),
    ];
    const seen = new Set();
    for (const root of [helperRoot, ...dataRoots]) {
        if (!root) continue;
        const key = path.normalize(root);
        if (seen.has(key)) continue;
        seen.add(key);
        try {
            const text = fs.readFileSync(path.join(root, "device.port"), "utf8").trim();
            const port = Number.parseInt(text, 10);
            if (Number.isInteger(port) && port > 0 && port < 65536) return port;
        } catch {
            // no such file here; the next source
        }
    }
    return undefined;
}

module.exports = { readDevicePort };
