import { defineConfig } from "vitest/config";

// Live Swarm runs drive real CLI agents and take many minutes; they never run
// as part of the normal suite. See scripts/swarm-live/README.md.
export default defineConfig({
  test: {
    environment: "node",
    include: ["scripts/swarm-live/**/*.live.ts"],
    testTimeout: 3 * 60 * 60 * 1000,
    hookTimeout: 60_000,
  },
});
