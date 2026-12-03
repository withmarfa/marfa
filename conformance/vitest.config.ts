import "dotenv/config";
import { configDefaults, defineConfig } from "vitest/config";
import {
  ciReporters,
  ciRetry,
  oneFileAtATime,
  silenceTelemetry,
} from "../vitest.shared.js";
import WeightedShards from "./src/utils/shard-sequencer.js";

silenceTelemetry();
oneFileAtATime();

const exclude = (...own: string[]) => [...configDefaults.exclude, ...own];

// The run lists its run folders first, so it is the last to tear down and finds what the others missed.
const RUN_FOLDERS = "src/utils/temp-folder-run.ts";
const REMOVE_AFTER_FILE = "src/utils/temp-folder-teardown.ts";

export default defineConfig({
  test: {
    fileParallelism: false,
    reporters: ciReporters(),
    sequence: { sequencer: WeightedShards },
    projects: [
      {
        test: {
          name: "generators",
          globalSetup: [RUN_FOLDERS],
          setupFiles: [REMOVE_AFTER_FILE],
          ...ciRetry,
          // `*.decision.test.ts` is a pure verdict driven over inputs, so it belongs here; the suite projects exclude the same glob.
          include: [
            "src/generators/**/*.test.ts",
            "src/utils/**/*.test.ts",
            "src/suites/**/*.decision.test.ts",
          ],
          // Heavy enough that a loaded runner can take tens of seconds on the blob fixtures; 60s covers that without masking a real hang.
          testTimeout: 60_000,
          exclude: exclude("src/utils/**/*.harness.test.ts"),
        },
      },
      {
        test: {
          name: "harness",
          globalSetup: [RUN_FOLDERS],
          setupFiles: [REMOVE_AFTER_FILE],
          ...ciRetry,
          include: ["src/utils/**/*.harness.test.ts"],
          testTimeout: 60_000,
          hookTimeout: 60_000,
        },
      },
      {
        test: {
          name: "correctness",
          globalSetup: [RUN_FOLDERS],
          setupFiles: [REMOVE_AFTER_FILE],
          ...ciRetry,
          include: ["src/suites/correctness/**/*.test.ts"],
          exclude: exclude("src/suites/correctness/**/*.decision.test.ts"),
          // Budgeted for the heavy bodies: 100+ edge hydration, pagination and archives run slowly under a full serial run; a hung test still fails at 120s.
          testTimeout: 120_000,
          hookTimeout: 120_000,
        },
      },
      {
        test: {
          name: "performance",
          globalSetup: [RUN_FOLDERS],
          setupFiles: [REMOVE_AFTER_FILE],
          include: ["src/suites/performance/**/*.test.ts"],
          testTimeout: 120_000,
          hookTimeout: 120_000,
        },
      },
      {
        test: {
          name: "compliance",
          ...ciRetry,
          include: ["src/suites/compliance/**/*.test.ts"],
          exclude: exclude("src/suites/compliance/**/*.decision.test.ts"),
          globalSetup: [RUN_FOLDERS],
          setupFiles: [REMOVE_AFTER_FILE, "src/utils/fresh-server-teardown.ts"],
          testTimeout: 120_000,
          hookTimeout: 120_000,
        },
      },
      {
        test: {
          name: "sync",
          globalSetup: [RUN_FOLDERS],
          setupFiles: [REMOVE_AFTER_FILE],
          ...ciRetry,
          include: ["src/suites/sync/**/*.test.ts"],
          exclude: exclude("src/suites/sync/**/*.decision.test.ts"),
          // A body opens an event stream and waits for a frame its own write produces, so the budget covers a subscribe, a round trip and a delivery.
          testTimeout: 120_000,
          hookTimeout: 120_000,
        },
      },
      {
        test: {
          name: "device",
          setupFiles: [REMOVE_AFTER_FILE],
          ...ciRetry,
          include: ["src/suites/device/**/*.test.ts"],
          globalSetup: [
            RUN_FOLDERS,
            "src/utils/keychain.ts",
            "src/utils/registry.ts",
          ],
          exclude: exclude("src/suites/device/**/*.decision.test.ts"),
          // Process startup and engine calls need the same budget as the network suites.
          testTimeout: 120_000,
          hookTimeout: 120_000,
        },
      },
      {
        test: {
          name: "cli",
          setupFiles: [REMOVE_AFTER_FILE],
          ...ciRetry,
          include: ["src/suites/cli/**/*.test.ts"],
          exclude: exclude("src/suites/cli/**/*.decision.test.ts"),
          globalSetup: [
            RUN_FOLDERS,
            "src/utils/keychain.ts",
            "src/utils/registry.ts",
          ],
          testTimeout: 120_000,
          hookTimeout: 120_000,
        },
      },
      {
        test: {
          name: "hydration",
          setupFiles: [REMOVE_AFTER_FILE],
          include: ["src/suites/hydration/**/*.test.ts"],
          globalSetup: [RUN_FOLDERS, "src/utils/keychain.ts"],
          // A device fills a large image library from tens of thousands of items, so the budget is the run's, not a request's.
          testTimeout: 3_600_000,
          hookTimeout: 3_600_000,
        },
      },
      {
        test: {
          name: "load",
          globalSetup: [RUN_FOLDERS],
          setupFiles: [REMOVE_AFTER_FILE],
          include: ["src/suites/load/**/*.test.ts"],
          testTimeout: 1_800_000,
          hookTimeout: 600_000,
        },
      },
    ],
  },
});
