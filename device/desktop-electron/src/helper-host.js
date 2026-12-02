"use strict";
var __createBinding = (this && this.__createBinding) || (Object.create ? (function(o, m, k, k2) {
    if (k2 === undefined) k2 = k;
    var desc = Object.getOwnPropertyDescriptor(m, k);
    if (!desc || ("get" in desc ? !m.__esModule : desc.writable || desc.configurable)) {
      desc = { enumerable: true, get: function() { return m[k]; } };
    }
    Object.defineProperty(o, k2, desc);
}) : (function(o, m, k, k2) {
    if (k2 === undefined) k2 = k;
    o[k2] = m[k];
}));
var __setModuleDefault = (this && this.__setModuleDefault) || (Object.create ? (function(o, v) {
    Object.defineProperty(o, "default", { enumerable: true, value: v });
}) : function(o, v) {
    o["default"] = v;
});
var __importStar = (this && this.__importStar) || (function () {
    var ownKeys = function(o) {
        ownKeys = Object.getOwnPropertyNames || function (o) {
            var ar = [];
            for (var k in o) if (Object.prototype.hasOwnProperty.call(o, k)) ar[ar.length] = k;
            return ar;
        };
        return ownKeys(o);
    };
    return function (mod) {
        if (mod && mod.__esModule) return mod;
        var result = {};
        if (mod != null) for (var k = ownKeys(mod), i = 0; i < k.length; i++) if (k[i] !== "default") __createBinding(result, mod, k[i]);
        __setModuleDefault(result, mod);
        return result;
    };
})();
Object.defineProperty(exports, "__esModule", { value: true });
exports.startHelperHost = startHelperHost;
// Native child transport only. Rust owns identity, leases, credentials and helper business logic.
const child_process_1 = require("child_process");
const path = __importStar(require("path"));
function startHelperHost(options) {
    const log = options.log ?? ((line) => console.error(`[summrise] ${line}`));
    if ((options.platform ?? process.platform) !== "win32") {
        return { ready: Promise.resolve("unavailable"), stop: () => Promise.resolve() };
    }
    const command = path.win32.resolve(path.win32.dirname(options.execPath), "..", "summrise-helper.exe");
    let resolveReady;
    const ready = new Promise(resolve => { resolveReady = resolve; });
    let admitted = false;
    let settled = false;
    let exited = false;
    let child;
    let shutdown;
    let startup;
    let stopped;
    const settle = (state) => {
        if (settled)
            return;
        settled = true;
        admitted = state === "ready";
        clearTimeout(startup);
        resolveReady(state);
    };
    const stop = () => {
        if (shutdown)
            return shutdown;
        if (!child || exited) {
            settle("unavailable");
            return shutdown = Promise.resolve();
        }
        shutdown = new Promise(resolve => {
            const force = setTimeout(() => {
                if (!exited) {
                    log("summrise-helper.exe: stdin shutdown timed out; terminating retained child");
                    try {
                        child?.kill("SIGKILL");
                    }
                    catch {
                        log("summrise-helper.exe: child termination failed");
                    }
                }
            }, 4000);
            const deadline = setTimeout(() => { log("summrise-helper.exe: exit not observed within 5 seconds"); finish(); }, 5000);
            const finish = () => { clearTimeout(force); clearTimeout(deadline); stopped = undefined; resolve(); };
            stopped = finish;
            // Close this pipe immediately, before waiting for readiness or native registration I/O.
            child.stdin.on("error", () => { });
            child.stdin.end();
        });
        settle("unavailable");
        return shutdown;
    };
    const fail = (reason, state = "unavailable") => {
        log(`summrise-helper.exe: ${reason}`);
        settle(state);
        void stop();
    };
    try {
        child = (options.spawn ?? child_process_1.spawn)(command, [], { detached: false, windowsHide: true, stdio: ["pipe", "pipe", "pipe"] });
        child.on("error", error => {
            // ENOENT/EACCES may have no PID and no exit event; close still follows the error.
            if (!child?.pid) {
                exited = true;
                stopped?.();
            }
            fail(`unavailable at ${command}: ${error.message}`);
        });
        child.on("exit", (code, signal) => {
            exited = true;
            if (!settled)
                settle(code === 73 ? "owner-conflict" : "unavailable");
            if (admitted && !shutdown)
                log(`summrise-helper.exe: unexpected exit ${code ?? signal}; capability unavailable`);
            else
                log(`summrise-helper.exe: exit ${code ?? signal}`);
            stopped?.();
        });
        let stdout = Buffer.alloc(0);
        let stderrBytes = 0;
        child.stdout.on("data", (data) => {
            if (stdout.length + data.length > 64) {
                fail("invalid readiness output (over 64 bytes)");
                return;
            }
            stdout = Buffer.concat([stdout, data]);
            if (stdout.includes(10)) {
                if (stdout.equals(Buffer.from("ready\n")))
                    settle("ready");
                else
                    fail("invalid readiness output");
            }
        });
        child.stderr.on("data", (data) => {
            const available = Math.max(0, 8192 - stderrBytes);
            stderrBytes += data.length;
            if (available)
                log(`summrise-helper.exe: ${data.subarray(0, available).toString("utf8")}`);
        });
        startup = setTimeout(() => fail("readiness timed out after 10 seconds"), 10000);
    }
    catch (error) {
        exited = true;
        fail(`unavailable at ${command}: ${String(error)}`);
    }
    return { ready, stop };
}
