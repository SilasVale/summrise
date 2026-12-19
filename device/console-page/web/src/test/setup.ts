import "@testing-library/jest-dom/vitest";
import { cleanup, configure } from "@testing-library/react";
import { afterEach, beforeEach } from "vitest";
import { wasmReady } from "../logic";
import { resetLocaleForTest } from "../local/locale";

// The page's wasm initializes asynchronously now (logic.ts exports `wasmReady` instead of awaiting
// it at module scope, so the boot shell can paint first). Test files still compute wasm fixtures at
// module scope, and that evaluation happens before `beforeAll` hooks run, so the wait has to be a
// top-level await here: the runner imports setup files before it imports the test file.
await wasmReady;

// Vitest runs without globals (every test imports `describe`/`it` explicitly), so Testing Library
// cannot register its own automatic cleanup. Without this, a second test in the same file finds the
// first test's page still in the document and a query can pass against the wrong render. Registering
// it once here is the reason no test file has to remember; the explicit cleanups that remain are
// harmless.
afterEach(() => cleanup());

// The product default is English. The legacy page suite asserts the Chinese chrome this repository
// shipped before the bilingual switch; pin those cases to Chinese and let the local i18n/default
// tests explicitly exercise the English default (and the topbar switch).
beforeEach(() => {
  resetLocaleForTest("zh");
});

// A WAIT FOR DATA IS NOT A HANG. `findBy*`/`waitFor` give the DOM one second by default to catch up
// with an async answer. On this shared 6-core box (load average 50-70 while many lanes run) the
// first Screen Browser render waits on session + fleet + an MCP `browser.list` answer and takes
// several seconds of WALL time while costing milliseconds of CPU. Measured 2026-12-14 on 718fe1a2:
// AppDeviceContext.test.tsx failed 9 of 10 runs on the 1 s default, every time at
// `findByRole("option", { name: /Workshop page/ })` in stopWorkshopBrowser. Five seconds was still
// not enough (it missed once in 10 at load 50), and a 30 s probe at load 58 put the heaviest run at
// 9.5 s in that one test. Fifteen seconds is that worst case with room for a higher spike, and it
// still leaves the test-level timeout as the detector for a real hang.
//
// THE LONGER BUDGET IS LOCAL ONLY. CI keeps the 1 s default: on a quiet machine a wait that needs
// more than a second is a real finding (a slow render, or an element that never arrives), and the
// failure still names the role it could not find. What this can hide locally is a PERFORMANCE
// regression of up to fifteen seconds, never a missing element.
//
// WHEN A LONGER WAIT MAY BE RELIED ON: only for a wait whose completion depends on an async data
// source the test does not control (a mocked fetch/MCP answer, a timer the product owns). A
// synchronous assertion stays synchronous (`getBy*`, `queryBy*`); never use the longer wait to paper
// over a missing `await` or to keep an assertion green that is failing for a logic reason.
configure({ asyncUtilTimeout: process.env.CI ? 1000 : 15000 });
