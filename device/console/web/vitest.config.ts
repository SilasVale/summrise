import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";

// The tests run the components, not the single-file bundle: `vite.config.ts`'s plugin exists to
// inline everything into the one html the binary embeds, and applying it here would only slow a test
// run down. jsdom is the browser the page's own DOM code assumes; nothing in the suite needs a real
// layout.
export default defineConfig({
  plugins: [react()],
  test: {
    environment: "jsdom",
    setupFiles: ["./src/test/setup.ts"],
    restoreMocks: true,
    // Coverage is opt-in (`vitest run --coverage`): the plain suite is unchanged. No thresholds yet:
    // the baseline is measured first and a threshold is a later change with that number.
    coverage: {
      provider: "v8",
      reporter: ["text-summary", "json-summary"],
      include: ["src/**/*.{ts,tsx}"],
      // The measure is of the page, not of the tests: test files, the test helpers they run on and
      // fixture data are not shipping code. The wasm binding and its declaration are generated
      // artifacts (device/console-logic/build.sh), so they are not hand-written page code either.
      exclude: ["**/*.test.{ts,tsx}", "src/test/**", "src/opsFixture.ts", "src/wasm/**", "**/*.d.ts"]
    }
  }
});
