// Vitest takes its file filters as alternatives, so a filter that matches nothing is silent, and one starting with a dash is read as an option.
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import {
  CONFORMANCE_FILTERS,
  ROOT_FILTERS,
} from "../scripts/whole-tree-tests.js";

const ROOT = fileURLToPath(new URL("..", import.meta.url));

const testFiles = execFileSync(
  "git",
  ["ls-files", "--cached", "--others", "--exclude-standard", "*.test.ts"],
  { cwd: ROOT, encoding: "utf8" },
)
  .split("\n")
  .filter(Boolean);

const rootFiles = testFiles.filter(
  (file) => file.startsWith("packages/") || file.startsWith("ci/"),
);
const conformanceFiles = testFiles
  .filter((file) => file.startsWith("conformance/"))
  .map((file) => file.slice("conformance/".length));

describe("the whole-tree tests that test:changed always runs", () => {
  it.each([
    ["the repository root", ROOT_FILTERS, rootFiles],
    ["the conformance suite", CONFORMANCE_FILTERS, conformanceFiles],
  ] as const)(
    "names a test file with every filter for %s",
    (_, filters, files) => {
      expect(files.length).toBeGreaterThan(0);
      expect(filters.length).toBeGreaterThan(0);
      for (const filter of filters) {
        expect(filter.startsWith("-"), `${filter} reads as an option`).toBe(
          false,
        );
        expect(
          files.some((file) => file.includes(filter)),
          `${filter} matches no test file`,
        ).toBe(true);
      }
    },
  );
});
