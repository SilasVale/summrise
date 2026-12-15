import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";

// The tests run the components, not the single-file bundle: `vite.config.ts`'s plugin exists to
// inline everything into the one html the binary embeds, and applying it here would only slow a test
// run down. jsdom is the browser the page's own DOM code assumes; nothing in the suite needs a real
// layout.

// A TIMEOUT IS A HANG DETECTOR, NOT A PERFORMANCE BUDGET. The 5 s default assumes a quiet machine;
// this shared box is not one. Measured 2026-12-14 on 6 cores at load average 45-72 (many lanes
// running vitest/tsc/cargo at once): a fixed 1.3 s CPU loop took 7.4 s wall, i.e. a runnable thread
// gets about one core in six (a 5.8x slowdown). Under that, the heaviest single case here, the
// 1000-row ActivityTimeline render, took 15.1 s wall (about 2.6 s of CPU) and failed the 5 s default
// with TestTimeoutError; it passes at 30 s. That case is not disk-bound: the same run from tmpfs
// took 15.5 s, so the wall time is CPU contention, not /mnt/build IO. The environment phase (jsdom
// construction) is the same story: a two-test file spent 3.3 s of CPU across 30.8 s of wall.
//
// WHAT IS A HANG, THEN. A slow test still finishes and is named in the summary; before deciding
// anything, look at whether the case is heavy (big render, many rows) or suspicious (a bare await
// that never resolves). slowTestThreshold marks anything over 5 s in the reporter, so a case drifting
// upward is visible instead of silently consuming the cap. A hang is a test that hits the cap and
// fails with TestTimeoutError naming the test, or a worker that never starts (scripts/test-guard.mjs
// owns that separate 60 s hard-coded worker-start budget and refuses to report a partial run green).
// Do NOT raise a timeout for one test to make it pass, and do not read a green run as proof that a
// deadlock is gone: the cap is the same for every test on purpose.
//
// VITEST_TEST_TIMEOUT overrides both numbers, e.g. VITEST_TEST_TIMEOUT=5000 in CI to keep the tight
// default where the machine is quiet.
const testTimeout = Number(process.env.VITEST_TEST_TIMEOUT ?? (process.env.CI ? 5_000 : 30_000));

export default defineConfig({
  plugins: [react()],
  test: {
    environment: "jsdom",
    // web-streams.ts first: it installs the DecompressionStream that logic.ts uses at import time.
    setupFiles: ["./src/test/web-streams.ts", "./src/test/setup.ts"],
    restoreMocks: true,
    testTimeout,
    hookTimeout: testTimeout,
    slowTestThreshold: 5_000,
    // Coverage is opt-in (`vitest run --coverage`): the plain suite is unchanged.
    coverage: {
      provider: "v8",
      reporter: ["text-summary", "json-summary"],
      include: ["src/**/*.{ts,tsx}"],
      // The measure is of the page, not of the tests: test files, the test helpers they run on and
      // fixture data are not shipping code. The wasm binding and its declaration are generated
      // artifacts (device/console-logic/build.sh), so they are not hand-written page code either.
      exclude: ["**/*.test.{ts,tsx}", "src/test/**", "src/opsFixture.ts", "src/wasm/**", "**/*.d.ts"],
      // A RATCHET, NOT A TARGET. The floor sits ~2-3 points under the measured baseline at
      // `d90501c2` (135 files / 2407 tests): Statements 89.92, Branches 84.44, Functions 87.59,
      // Lines 92.57. Lower it only with a reason a reviewer can check; RAISE, NEVER LOWER SILENTLY.
      thresholds: {
        statements: 87,
        branches: 82,
        functions: 85,
        lines: 90
      }
    }
  }
});
