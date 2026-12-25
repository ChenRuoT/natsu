import { defineConfig } from "vitest/config";

/** Unit tests of the shared modules. They start no processes, so unlike the
 * host's own tests they run in parallel. */
export default defineConfig({
  test: {
    environment: "node",
    include: ["host/shared/**/*.test.ts"],
    setupFiles: ["host/shared/test-setup.ts"],
  },
});
