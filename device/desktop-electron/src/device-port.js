"use strict";
// Where the device says it listens.
//
// The device's canonical local-entry port is 7737 (`SUMMRISE_PORT`, fleet convention since
// 2026-11-04; canary 18090). The device writes the port it actually bound to two files:
// `%ProgramData%\SummriseHelper\device.port` (the copy the logged-in user can read) and
// `<data>\device.port` (SYSTEM/Administrators). This module reads that number; the full precedence
// — `SUMMRISE_PORT` > this `device.port` > pre-first-run `config.yaml server.port` > 7737 — is
// resolved in `hub-entry.js` (`localEntryBase`), which is what `main.ts` and the G7 tests use.
// `18080` was the pre-1.3/legacy default and is not a fallback here.
const fs = require("fs");
const path = require("path");

const DEFAULT_PROGRAM_DATA = "C:\\ProgramData";

/**
 * The device's port, from the user-readable copy first, then the data directory, then undefined.
 *
 * `env` is a parameter so a test can point both roots at a temporary directory without touching the
 * real machine.
 */
function readDevicePort(env = process.env) {
    const programData = env.ProgramData || env.PROGRAMDATA || DEFAULT_PROGRAM_DATA;
    const roots = [
        env.SUMMRISE_HELPER_DATA || path.join(programData, "SummriseHelper"),
        env.SUMMRISE_DATA || path.join(programData, "Summrise"),
    ];
    for (const root of roots) {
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
