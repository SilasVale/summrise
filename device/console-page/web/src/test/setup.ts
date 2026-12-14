import "@testing-library/jest-dom/vitest";
import { cleanup } from "@testing-library/react";
import { afterEach } from "vitest";
import { wasmReady } from "../logic";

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
