// jsdom implements neither DecompressionStream nor the web streams it is built from, and the page
// decompresses its inlined wasm with DecompressionStream("gzip") at import time. Node's own
// implementation is the same standard object a browser provides, so the page's code runs unmodified
// here instead of being mocked.
//
// This is the first setup file on purpose: setup.ts imports logic.ts, whose wasm initialization
// starts decompressing as soon as it is evaluated, so the constructor must already exist.
import { DecompressionStream } from "node:stream/web";

if (typeof globalThis.DecompressionStream === "undefined") {
  globalThis.DecompressionStream =
    DecompressionStream as unknown as typeof globalThis.DecompressionStream;
}
